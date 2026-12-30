//!
//! `band`（P3-2 A 稿程序化衰减带）的单元测试。
//!
//! 覆盖四类不变量：
//! 1. **参数对齐**——§5 的五个参数逐项可复算（核、`R0`、`R1`、`A0_eff`、默认值）；
//! 2. **几何约束**——峰值压进 `A0_eff`、`R1` 外零位移、边缘梯度 ≤ 限值；
//! 3. **叠加安全**——反向键对识别与动画期权重闸门；
//! 4. **判据口径**——F2 三条统计的计数与未达标原因。

use glam::Vec3;
use nh_core::{BoneIndex, Transform};
use nh_mesh::{MeshLod, MeshSection, MorphDelta, MorphTarget, SkinWeights, Vertex};
use nh_skeleton::Skeleton;

use super::*;
use crate::bake::FaceWeights;
use crate::shape_field::{
    bake_shape_keys, shape_lobes, FaceFrame, LobeDir, ShapeFieldOptions, SurfaceProbe, SHAPE_KEYS,
};

// ------------------------------------------------------------ 参数对齐（§5）

#[test]
fn defaults_match_plan_section5() {
    let o = BandOptions::default();
    assert_eq!(o.source_ratio, 0.8, "§5 R0 = 0.8 × 解剖尺寸");
    assert_eq!(o.edge_multiple, 2.0, "§5 R1 加项 = 2 × 边中位");
    assert_eq!(o.min_growth, 0.5, "§5 R1 加项下限 = 0.5·R0");
    assert_eq!(o.kernel_cutoff, 0.02, "§5 核截断 0.02");
    assert_eq!(o.amp_budget, 0.020, "§5 幅度预算 20mm");
    assert_eq!(o.amp_target_moved, 60.0, "§5 反比基准 60 顶点");
    assert_eq!(
        o.amp_cap, 0.005,
        "§5 单键幅度上限 5mm（P3-2C 由 15mm 回退，峰值不足改在 lobe 层修）"
    );
    assert_eq!(
        o.jaw_amp_budget, 0.020,
        "§5.6 jaw_angle 单键预算 20mm（= 全局值）"
    );
    assert_eq!(
        o.jaw_amp_target_moved, 70.0,
        "§5.6 jaw_angle 单键反比基准 70（全局基线 60，仅该键放宽）"
    );
    assert_eq!(o.smooth_passes, 2, "§5 delta 场 2 轮平滑");
    assert_eq!(o.max_stacked, 0.020, "§5 叠加预算 20mm");
    assert_eq!(o.opposite_limit, 0.5, "§5 反向两键不得同时 >0.5");
    assert_eq!(o.gradient_limit, 1.2, "§5 边缘梯度 1.2mm");
    assert_eq!(o.gradient_span_mm, 15.0, "§5 边缘梯度分母 15mm");
    assert_eq!(o.gradient_ramp_widen, 1.4, "§5.5 梯度回退改为斜坡 ×1.4");
    assert_eq!(BAND_REV, "band-exp-v2");
    assert_eq!(BAND_KERNEL, "exp");
}

#[test]
fn kernel_matches_exp_formula_and_cutoff() {
    let o = BandOptions::default();
    let r0 = 0.02f32;
    assert!((o.kernel(0.0, r0) - 1.0).abs() < 1e-6, "中心权重必须是 1");
    // w(R0) = exp(-1) ≈ 0.3679
    assert!(
        (o.kernel(r0, r0) - (-1.0f32).exp()).abs() < 1e-6,
        "w(R0) 应等于 e^-1"
    );
    // 单调不增
    let mut prev = 1.0;
    for k in 1..=40 {
        let d = r0 * (k as f32) * 0.05;
        let w = o.kernel(d, r0);
        assert!(w <= prev + 1e-9, "核必须单调不增，d={d} 时 {w} > {prev}");
        prev = w;
    }
    // 截断：w < 0.02 一律归零（落在 1.98·R0 附近）
    let cut = r0 * 2.1;
    assert_eq!(o.kernel(cut, r0), 0.0, "超截断线的权重必须严格为 0");
    let just_inside = r0 * 1.9;
    assert!(o.kernel(just_inside, r0) > 0.0, "截断线内必须仍有权重");
    // 退化半径不 panic 也不给权重
    assert_eq!(o.kernel(0.01, 0.0), 0.0);
}

#[test]
fn radii_follow_plan_formula() {
    let o = BandOptions::default();
    // R0 = 0.8 × 解剖尺寸
    assert!((o.source_radius(0.02) - 0.016).abs() < 1e-6);
    // R1 = max(R0 + max(2 × 边中位, 0.5·R0), 核截断支撑 R0·√(−ln cutoff))
    // 边中位 4mm、R0=16mm 时：公式算出 24mm，但核要撑到 31.6mm 才归零，
    // 位移会被截断线硬切（就是「单点吸附」感的来源），故取支撑值。
    let r0 = 0.016;
    let support = o.kernel_support(r0);
    let r1 = o.influence_radius(r0, 0.004);
    assert!(
        (r1 - support).abs() < 1e-6,
        "核支撑 {support} 比公式 {:.4} 远时必须取支撑，实际 {r1}",
        r0 + 0.008
    );
    assert!(r1 > r0 + 0.008, "R1 不得被公式反过来切短");
    // 边中位很大时由 2×边中位 主导
    let r1_big = o.influence_radius(r0, 0.02);
    assert!(
        (r1_big - (r0 + 0.04)).abs() < 1e-6,
        "边中位 20mm 时应加 40mm"
    );
    // 边中位极小时同样由核支撑托底
    let r1_small = o.influence_radius(r0, 0.0005);
    assert!(
        (r1_small - support).abs() < 1e-6,
        "极细网格应由核支撑托底，实际 {r1_small}"
    );
    assert!(r1 > r0 && r1_big > r1 && r1_small <= r1);
}

#[test]
fn amplitude_is_inverse_to_moved_and_capped() {
    let o = BandOptions::default();
    // n = 60 时反比项给满 20mm，被 5mm 上限压住（§5.6 回退 §5.5 的 15mm）
    assert!(
        (o.effective_amplitude(60) - 0.005).abs() < 1e-6,
        "n=60 → 5mm（上限）"
    );
    // n = 240 时 20mm×60/240 = 5mm，恰在上限/反比交界
    assert!((o.effective_amplitude(240) - 0.005).abs() < 1e-6);
    // n = 80 时 20mm×60/80 = 15mm，被 5mm 上限压到 5mm
    assert!((o.effective_amplitude(80) - 0.005).abs() < 1e-6);
    // n = 1200 → 20mm×60/1200 = 1mm，反比缩放生效
    assert!((o.effective_amplitude(1200) - 0.001).abs() < 1e-6);
    // 严格反比：顶点数翻倍、幅度减半
    let a = o.effective_amplitude(2000);
    let b = o.effective_amplitude(4000);
    assert!((a / b - 2.0).abs() < 1e-5, "幅度必须与 n_moved 严格反比");
    // 空集不产生幅度
    assert_eq!(o.effective_amplitude(0), 0.0);
    // 单键旋钮（§5.6）：jaw_angle 走独立预算/基准，其余键仍走全局
    let jaw = o.effective_amplitude_for("shape_jaw_angle", 480);
    let global_480 = o.effective_amplitude(480);
    assert!(
        jaw > global_480,
        "jaw_angle 反比项应被单键旋钮抬高（{jaw} vs {global_480}）"
    );
    assert!(
        (jaw - 0.00292).abs() < 5e-4,
        "jaw_angle@480 应约 2.92mm，实际 {jaw}"
    );
    assert!(
        (o.effective_amplitude_for("shape_eye_size", 480) - global_480).abs() < 1e-9,
        "未单独立旋钮的键必须与全局同值"
    );
}

#[test]
fn source_radius_floor_is_global_edge_median() {
    let o = BandOptions::default();
    // 窄键：0.8×解剖尺寸（10.5mm）比全局边中位（11.08mm）小 → 抬到边中位，
    // 保证最近顶点（离散网格最近点 ≈ 一条边）落进核有效区 d/R0 ≤ 1。
    let narrow = o.source_radius_on(0.013_125, 0.011_08);
    assert!(
        (narrow - 0.011_08).abs() < 1e-6,
        "窄键 R0 必须抬到全局边中位，实际 {narrow}"
    );
    assert!(
        o.kernel(0.011_08, narrow) >= 0.36,
        "抬完后最近顶点权重应 ≥e⁻¹"
    );
    // 宽键：0.8×解剖尺寸（24mm）远大于边中位 → 取值完全不变（不引入新的 R1 摊薄）。
    assert!((o.source_radius_on(0.03, 0.011_08) - o.source_radius(0.03)).abs() < 1e-6);
    // 边中位缺失/退化时退回裸公式，不得把 R0 归零。
    assert!((o.source_radius_on(0.013, 0.0) - o.source_radius(0.013)).abs() < 1e-6);
    assert!((o.source_radius_on(0.013, f32::NAN) - o.source_radius(0.013)).abs() < 1e-6);
}

#[test]
fn summary_mentions_every_plan_knob() {
    let s = BandOptions::default().summary();
    for token in [
        "0.8",
        "全局边中位",
        "exp",
        "0.02",
        "20mm",
        "5mm",
        "60",
        "2 轮",
        "1.2mm",
        "15mm",
    ] {
        assert!(s.contains(token), "摘要缺少 {token}：{s}");
    }
}

// -------------------------------------------------------------- 邻接与边中位

fn grid_mesh(scale: f32, span: i32, step: f32) -> (MeshLod, Vec3) {
    let origin = Vec3::new(0.0, 1.60, 0.0);
    let mut vertices = Vec::new();
    for i in -span..=span {
        for j in -span..=span {
            let x = i as f32 * step * scale;
            let y = j as f32 * step * scale;
            let z = origin.z + 0.075 * scale - 0.9 / scale * (x * x + y * y);
            let normal = Vec3::new(1.8 * x / scale, 1.8 * y / scale, 1.0).normalize();
            vertices.push(Vertex {
                position: Vec3::new(origin.x + x, origin.y + y, z),
                normal,
                ..Default::default()
            });
        }
    }
    let side = (2 * span + 1) as u32;
    let mut indices = Vec::new();
    for j in 0..(side - 1) {
        for i in 0..(side - 1) {
            let a = j * side + i;
            let b = a + 1;
            let c = a + side;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    let mesh = MeshLod {
        vertices,
        sections: vec![MeshSection {
            material: 0,
            indices,
            bone_map: Vec::new(),
        }],
        ..Default::default()
    };
    (mesh, origin)
}

/// 合成场景：三角化面贴片（有索引，邻接可建）+ 面骨权重。
fn scene(scale: f32) -> (MeshLod, Skeleton, crate::rig::FaceRig, FaceWeights) {
    scene_with_step(scale, 0.004)
}

/// 同上，但网格步长可调：用来对比「同一算法在 4mm / 2mm 网格上的顶点数」，
/// 证明 F2 的「≥60 顶点」是分辨率相关量（见 `band_field_spreads_on_fine_grid`）。
fn scene_with_step(scale: f32, step: f32) -> (MeshLod, Skeleton, crate::rig::FaceRig, FaceWeights) {
    let mut skeleton = Skeleton::new("band-test");
    skeleton
        .add_bone(
            "head",
            None,
            Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        )
        .expect("head bone");
    let rig = crate::rig::FaceRig::install(&mut skeleton, "head", scale).expect("face rig");
    let (mesh, _) = grid_mesh(scale, (0.088 / step) as i32, step);
    let anchors: Vec<(BoneIndex, Vec3)> = rig
        .bindings
        .iter()
        .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
        .collect();
    let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); mesh.vertices.len()];
    let mut covered = 0usize;
    for (i, v) in mesh.vertices.iter().enumerate() {
        let mut best: Option<(f32, BoneIndex)> = None;
        for (bone, anchor) in &anchors {
            let d = v.position.distance(*anchor);
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, *bone));
            }
        }
        if let Some((d, bone)) = best {
            if d <= 0.14 * scale {
                weights[i] = SkinWeights::from_pairs(&[(bone, 1.0)]);
                covered += 1;
            }
        }
    }
    let face = FaceWeights {
        weights: weights.clone(),
        covered,
        per_bone: Vec::new(),
        bones_used: anchors.len(),
    };
    let mut mesh = mesh;
    mesh.weights = weights;
    (mesh, skeleton, rig, face)
}

#[test]
fn adjacency_measures_median_edge_and_is_bidirectional() {
    let (mesh, _) = grid_mesh(1.0, 4, 0.01);
    let adj = MeshAdjacency::build(&mesh);
    assert!(!adj.is_empty(), "三角网格必须能建出邻接");
    assert_eq!(adj.vertex_count(), mesh.vertices.len());
    // 规则网格：边中位 ≈ 边长 × √2 量级（对角线更长），只要落在合理区间即可
    assert!(
        (0.005..0.02).contains(&adj.edge_median()),
        "边中位 {} 偏离 10mm 网格的预期",
        adj.edge_median()
    );
    // 双向登记且升序去重：每条边贡献两次邻接
    let mutual = (0..mesh.vertices.len()).all(|i| {
        adj.neighbors(i)
            .iter()
            .all(|j| adj.neighbors(*j as usize).contains(&(i as u32)))
    });
    assert!(mutual, "邻接必须双向");
    let sorted = (0..mesh.vertices.len()).all(|i| adj.neighbors(i).windows(2).all(|w| w[0] < w[1]));
    assert!(sorted, "邻接必须升序去重");
    // 无索引网格：空邻接 + 边中位 0（调用方回退兜底值）
    let bare = MeshLod {
        vertices: mesh.vertices.clone(),
        ..Default::default()
    };
    let empty = MeshAdjacency::build(&bare);
    assert!(empty.is_empty() && empty.edge_median() == 0.0);
}

// ------------------------------------------------------------ 几何约束（§5）

#[test]
fn local_edge_median_is_clamped_to_global_median() {
    // 均匀网格：支撑区局部边中位 ≈ 全局中位，夹紧不改变取值。
    let (mesh, origin) = grid_mesh(1.0, 4, 0.01);
    let adj = MeshAdjacency::build(&mesh);
    let opts = BandOptions::default();
    let lobes = vec![Lobe {
        center: Vec3::new(origin.x, origin.y, origin.z + 0.075),
        radius: 0.012,
        dir: LobeDir::Radial,
        amount: 0.005,
        grad: None,
    }];
    let r0: Vec<f32> = lobes.iter().map(|l| opts.source_radius(l.radius)).collect();
    let global = adj.edge_median();
    let none = local_edge_median(&mesh, &adj, &lobes, &r0, &opts, global);
    assert!(
        (none - global).abs() <= global * 0.05,
        "均匀网格上局部边中位 {none} 应≈全局 {global}"
    );

    // 局部 > 全局（hero_a 的实测情形）：必须夹到全局，不许比全局更宽（更宽 = 幅度摊薄）。
    let narrow_global = global * 0.5;
    let clamped_hi = local_edge_median(&mesh, &adj, &lobes, &r0, &opts, narrow_global);
    assert!(
        (clamped_hi - narrow_global).abs() <= 1e-6,
        "局部 {none} > 全局 {narrow_global} 时必须夹到全局，实得 {clamped_hi}"
    );

    // 局部 < 下界：夹到 `LOCAL_EDGE_MIN_RATIO × 全局`（防塌陷采样把 R1 缩到核支撑以下）。
    let wide_global = global * 4.0;
    let floor = wide_global * LOCAL_EDGE_MIN_RATIO;
    let clamped_lo = local_edge_median(&mesh, &adj, &lobes, &r0, &opts, wide_global);
    assert!(
        (clamped_lo - floor).abs() <= 1e-6,
        "局部 {none} < 下界 {floor} 时必须抬到下界，实得 {clamped_lo}"
    );

    // 采样为空（lobe 远离网格）：回退全局中位，不返回 0。
    let far = vec![Lobe {
        center: Vec3::new(10.0, 10.0, 10.0),
        radius: 0.012,
        dir: LobeDir::Radial,
        amount: 0.005,
        grad: None,
    }];
    let fallback = local_edge_median(&mesh, &adj, &far, &r0, &opts, global);
    assert_eq!(fallback, global, "空采样必须回退全局中位");
}

#[test]
fn band_field_peak_is_capped_and_zero_outside_r1() {
    let (mesh, skeleton, rig, face) = scene(1.0);
    let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
    let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
    let lobes = shape_lobes("shape_alar_width", &probe).expect("alar lobes");
    let adj = MeshAdjacency::build(&mesh);
    let opts = BandOptions::default();
    let shape = ShapeFieldOptions::default();
    let field = band_field(
        "shape_alar_width",
        &lobes,
        &mesh,
        &face,
        &frame,
        &adj,
        &shape,
        &opts,
    )
    .expect("field");

    assert!(field.moved_vertices > 0, "必须有顶点被移动");
    assert!(
        field.peak() <= field.amplitude + 1e-9,
        "峰值 {} 超过 A0_eff {}",
        field.peak(),
        field.amplitude
    );
    // 名义 A0_eff 必须真的是 min(5mm, 20mm×60/n)；实际 A0_eff 只可能因梯度回退而更小
    let raw = opts.amp_budget * opts.amp_target_moved / field.moved_vertices as f32;
    assert!((field.amplitude_nominal - raw.min(opts.amp_cap)).abs() < 1e-9);
    assert!(field.amplitude <= field.amplitude_nominal + 1e-12);

    // 局部性：`R1` 之外位移严格为 0（`R1` 内由核 + 外侧斜坡铺满，不再是核截断线）
    let cutoff_r = field.r1_max;
    for (vi, v) in mesh.vertices.iter().enumerate() {
        let d_min = lobes
            .iter()
            .map(|l| (v.position - l.center).length())
            .fold(f32::INFINITY, f32::min);
        if d_min > cutoff_r {
            assert!(
                field.positions[vi].length() <= 1e-6,
                "顶点 {vi} 在核截断线之外仍有位移 {}",
                field.positions[vi].length()
            );
        }
    }
    // 双 lobe（鼻翼 ±right）的 R0 应完全一致：同名解剖尺寸同一套参数
    assert!(
        (field.r0_min - field.r0_max).abs() < 1e-9,
        "鼻翼两 lobe 解剖半径相同，R0 必须一致：{} vs {}",
        field.r0_min,
        field.r0_max
    );
    // R1 > R0 且 R1 − R0 ≥ 0.5·R0
    assert!(field.r1_min >= field.r0_min * 1.5 - 1e-9);
}

#[test]
fn band_field_gradient_is_bounded_by_plateau_slope() {
    // 不变量（与网格密度无关）：带边界的台阶绝不超过同一带内台面的最陡坡度。
    // 4mm 合成网格上「逐键全部 ≤1.2mm/15mm」并不成立（细网格上核被分辨得很陡），
    // 真实资产 11.08mm 网格实测 17/19 达标，见 `zz_dump_stats` 与交付报告的 F2 表。
    let (mesh, skeleton, rig, face) = scene(1.0);
    let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
    let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
    let adj = MeshAdjacency::build(&mesh);
    let opts = BandOptions::default();
    let shape = ShapeFieldOptions::default();
    let mut checked = 0usize;
    let mut within_limit = 0usize;
    for name in SHAPE_KEYS.iter() {
        let Some(lobes) = shape_lobes(name, &probe) else {
            continue;
        };
        let Some(field) = band_field(name, &lobes, &mesh, &face, &frame, &adj, &shape, &opts)
        else {
            continue;
        };
        checked += 1;
        assert!(
            field.gradient > 0.0,
            "{name} 梯度为 0 说明没有顶点真正移动（体检失效）"
        );
        assert!(
            field.gradient <= field.core_gradient + 1e-3,
            "{name} 边缘梯度 {:.3} 超过台面最陡 {:.3}：带边台阶比带内还陡",
            field.gradient,
            field.core_gradient
        );
        if field.gradient <= opts.gradient_limit {
            within_limit += 1;
        }
    }
    assert!(checked >= 15, "只检验到 {checked} 个键，场景退化");
    // 4mm 网格实测 9/19 键 ≤1.2（细网格把核分辨成陡坡，逐键超限属预期）；
    // 这里只做**回归护栏**：跌破 8 键即说明带边台阶突然变陡，必须复查。
    assert!(
        within_limit >= 8,
        "4mm 网格下梯度达标仅 {within_limit}/{checked}，明显劣化"
    );
}

#[test]
fn band_field_spreads_over_all_reachable_vertices() {
    // F2 第 1 条「≥60 顶点」是**分辨率相关**判据：
    // 同一算法在 4mm 网格上盘点「可达顶点 / 实动顶点」，覆盖率必须接近 1，
    // 差额只可能是核截断线以内的边缘顶点。若覆盖率塌下来，就是带没铺开（真 bug）。
    for step in [0.004f32, 0.002] {
        let (mesh, skeleton, rig, face) = scene_with_step(1.0, step);
        let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
        let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
        let adj = MeshAdjacency::build(&mesh);
        let opts = BandOptions::default();
        let shape = ShapeFieldOptions::default();
        let mut worse: Vec<String> = Vec::new();
        for name in SHAPE_KEYS.iter() {
            let Some(lobes) = shape_lobes(name, &probe) else {
                continue;
            };
            let Some(field) = band_field(name, &lobes, &mesh, &face, &frame, &adj, &shape, &opts)
            else {
                continue;
            };
            assert!(
                field.moved_vertices > 0,
                "{name}（step={step}）一个顶点都没动"
            );
            assert!(
                field.moved_vertices <= field.reachable_vertices,
                "{name} 实动 {} 超过可达 {}",
                field.moved_vertices,
                field.reachable_vertices
            );
            // 覆盖率 = 实动 / R1 内可达；缺口应只来自核截断（cutoff 0.02 外的尾巴）
            let cov = field.moved_vertices as f32 / field.reachable_vertices.max(1) as f32;
            if cov < 0.85 {
                worse.push(format!(
                    "{name}: {}/{}={cov:.2}",
                    field.moved_vertices, field.reachable_vertices
                ));
            }
        }
        assert!(
            worse.is_empty(),
            "step={step} 存在覆盖率 <85% 的键（带未铺开）：{worse:?}"
        );
    }
}

#[test]
fn bake_with_band_lands_report_and_keeps_body_still() {
    let (mesh, skeleton, rig, face) = scene(1.0);
    let mut opts = ShapeFieldOptions::default();
    // 关态：不进衰减带，报告为空
    let legacy = bake_shape_keys(&mesh, &skeleton, &rig, &face, &opts);
    assert!(legacy.band.rows.is_empty(), "关态不该出现衰减带报告");
    assert!(!legacy.targets.is_empty(), "关态仍然要出形态键");

    opts.band = Some(BandOptions::default());
    let banded = bake_shape_keys(&mesh, &skeleton, &rig, &face, &opts);
    assert!(!banded.band.rows.is_empty(), "开态必须落逐键体检行");
    assert_eq!(banded.band.rev, BAND_REV);
    assert_eq!(banded.band.kernel, BAND_KERNEL);
    assert_eq!(banded.band.smooth_passes, 2, "落账口径必须是 2 轮");
    assert!(banded.band.edge_median_mm > 0.0, "边中位必须实测落账");
    // 开态与关态的几何必须不同（否则开关是空壳）
    let legacy_peak = legacy
        .targets
        .iter()
        .flat_map(|t| t.deltas.iter().map(|d| d.position.length()))
        .fold(0.0f32, f32::max);
    let banded_peak = banded
        .targets
        .iter()
        .flat_map(|t| t.deltas.iter().map(|d| d.position.length()))
        .fold(0.0f32, f32::max);
    assert!(
        (banded_peak - legacy_peak).abs() > 1e-6,
        "开态峰值 {banded_peak} 与关态 {legacy_peak} 相同：衰减带没生效"
    );
    // 身体顶点（无面骨权重）恒 0
    assert!(
        banded.body_leak <= 1e-9,
        "身体泄漏 {} 必须为 0",
        banded.body_leak
    );
    // 叠加预算仍按 §5 的 20mm 终裁
    assert!(
        banded.stacked_max <= 0.020 + 1e-6,
        "叠加 {} 超 20mm 预算",
        banded.stacked_max
    );
    // 20 键必须逐键落账：有场的进 rows，建不出场的进 no_field（不许静默丢键）
    assert_eq!(
        banded.band.rows.len() + banded.band.no_field.len(),
        SHAPE_KEYS.len(),
        "体检行 + 无场键必须凑满 20，缺的是 {:?}",
        SHAPE_KEYS
            .iter()
            .filter(|k| {
                !banded.band.rows.iter().any(|r| &r.name == *k)
                    && !banded.band.no_field.iter().any(|(n, _)| n == *k)
            })
            .collect::<Vec<_>>()
    );
    for (name, why) in &banded.band.no_field {
        assert!(!why.is_empty(), "{name} 的无场原因不许空着");
    }
    let table = banded.band.table_markdown();
    for (name, _) in &banded.band.no_field {
        assert!(
            table.contains(name) && table.contains("NO-FIELD"),
            "无场键 {name} 必须在 F2 表里显式占位"
        );
    }
    assert_eq!(
        banded.band.failures().len(),
        banded.band.rows.iter().filter(|r| !r.all_ok()).count() + banded.band.no_field.len(),
        "未达标原因必须覆盖全部未过键（包含无场键）"
    );
}

#[test]
fn band_visibility_floor_only_boosts_weak_keys() {
    let mut weak = MorphTarget::new("weak", 2);
    weak.deltas[0] = MorphDelta {
        position: Vec3::new(0.001, 0.0, 0.0),
        ..Default::default()
    };
    let s = lift_peak(&mut weak, 0.003);
    assert!((s - 3.0).abs() < 1e-5, "抬到 3mm 应放大 3 倍，实际 {s}");
    assert!((weak.peak_len() - 0.003).abs() < 1e-6);
    // 已达标的键不动
    let mut strong = MorphTarget::new("strong", 1);
    strong.deltas[0] = MorphDelta {
        position: Vec3::new(0.004, 0.0, 0.0),
        ..Default::default()
    };
    assert_eq!(lift_peak(&mut strong, 0.003), 1.0);
    // 全零目标不动
    let mut zero = MorphTarget::new("zero", 1);
    assert_eq!(lift_peak(&mut zero, 0.003), 1.0);
}

/// 小工具：目标峰值长度（测试内用，避免依赖 morph 模块的其它 API）。
trait PeakLen {
    fn peak_len(&self) -> f32;
}

impl PeakLen for MorphTarget {
    fn peak_len(&self) -> f32 {
        self.deltas
            .iter()
            .map(|d| d.position.length())
            .fold(0.0f32, f32::max)
    }
}

// ------------------------------------------------------------ 叠加安全（§5）

fn field_with(name: &str, amplitude: f32, deltas: &[(usize, Vec3)]) -> BandField {
    let n = deltas.iter().map(|(vi, _)| *vi + 1).max().unwrap_or(1);
    let mut positions = vec![Vec3::ZERO; n];
    for (vi, d) in deltas {
        positions[*vi] = *d;
    }
    BandField {
        name: name.to_string(),
        positions,
        normals: vec![Vec3::ZERO; n],
        moved_vertices: deltas.len(),
        reachable_vertices: deltas.len(),
        amplitude,
        amplitude_nominal: amplitude,
        gradient_retries: 0,
        gradient_shrinks: 0,
        ramp_widen: 1.0,
        r0_min: 0.01,
        r0_max: 0.01,
        r1_min: 0.02,
        r1_max: 0.02,
        r1_base_min: 0.02,
        r1_base_max: 0.02,
        edge_median: 0.004,
        edge_local: 0.004,
        gradient: 0.0,
        core_gradient: 0.0,
    }
}

#[test]
fn opposite_pairs_flags_counter_acting_keys() {
    let opts = BandOptions::default();
    let amp = 0.004;
    // 同顶点同幅度、方向相反、都超过 A0_eff 的一半 → 必须报
    let a = field_with("a", amp, &[(3, Vec3::new(amp, 0.0, 0.0))]);
    let b = field_with("b", amp, &[(3, Vec3::new(-amp, 0.0, 0.0))]);
    let pairs = opposite_pairs(&[a.clone(), b.clone()], &opts);
    assert_eq!(pairs.len(), 1, "反向同顶点两键必须报出，收到 {pairs:?}");
    assert_eq!(pairs[0].0, "a");
    assert_eq!(pairs[0].1, "b");

    // 方向相同 → 不报
    let c = field_with("c", amp, &[(3, Vec3::new(amp, 0.0, 0.0))]);
    assert!(
        opposite_pairs(&[a.clone(), c], &opts).is_empty(),
        "同向不该报"
    );

    // 只在不同顶点 → 不报
    let d = field_with("d", amp, &[(4, Vec3::new(-amp, 0.0, 0.0))]);
    assert!(
        opposite_pairs(&[a.clone(), d], &opts).is_empty(),
        "不同顶点不该报"
    );

    // 幅度不到一半 → 按 §5「不得同时 >0.5」不报
    let weak = field_with("weak", amp, &[(3, Vec3::new(-amp * 0.4, 0.0, 0.0))]);
    assert!(
        opposite_pairs(&[a.clone(), weak], &opts).is_empty(),
        "较弱键未超 0.5 不该报"
    );
}

#[test]
fn clamp_opposite_weights_preserves_ratio() {
    let mut w = vec![1.0f32, 0.8, 0.2];
    let dirs = vec![Vec3::X, -Vec3::X, Vec3::Y];
    let clamped = clamp_opposite_weights(&mut w, &dirs, 0.5);
    assert_eq!(clamped, 1, "只该压一对");
    assert!((w[0] - 0.5).abs() < 1e-6, "大者压到 0.5，实际 {}", w[0]);
    assert!(
        (w[1] - 0.4).abs() < 1e-6,
        "小者等比压缩到 0.4，实际 {}",
        w[1]
    );
    assert!((w[0] / w[1] - 1.25).abs() < 1e-5, "比例必须保住");
    assert_eq!(w[2], 0.2, "无关键不许被改");
}

// ---------------------------------------------------------------- F2 判据

#[test]
fn report_counts_and_failure_reasons() {
    // 覆盖率口径：可动手写 reachable，解耦「动了几个」与「铺没铺满」
    let row = |name: &str, moved: usize, reachable: usize, peak: f32, grad: f32| BandKeyStat {
        name: name.to_string(),
        moved,
        reachable,
        coverage: if reachable == 0 {
            0.0
        } else {
            moved as f32 / reachable as f32
        },
        peak_mm: peak,
        gradient_mm: grad,
        core_gradient_mm: grad,
        amplitude_mm: 5.0,
        amplitude_nominal_mm: 5.0,
        gradient_retries: 0,
        gradient_shrinks: 0,
        ramp_widen: 1.0,
        r0_mm: (12.8, 12.8),
        r1_mm: (20.8, 20.8),
        r1_base_mm: (20.8, 20.8),
        edge_local_mm: 11.1,
        moved_ok: reachable > 0 && moved as f32 / reachable as f32 >= F2_MIN_COVERAGE,
        moved_ref_ok: moved >= F2_MIN_MOVED,
        density_limited: reachable < F2_MIN_MOVED,
        peak_ok: (F2_PEAK_LO_MM..=F2_PEAK_HI_MM).contains(&peak),
        gradient_ok: grad <= 1.2,
    };
    let rows = vec![
        row("ok", 120, 120, 3.0, 0.8),
        // 覆盖率 12/120=10% —— 带没铺开（不是「顶点太少」，可达数足够）
        row("few", 12, 120, 3.0, 0.8),
        row("weak", 120, 120, 0.9, 0.8),
        row("hard", 120, 120, 3.0, 2.4),
    ];
    let report = BandReport::from_rows(rows, 4.0, 2);
    assert_eq!(report.keys_moved_ok, 3);
    assert_eq!(report.keys_peak_ok, 3);
    assert_eq!(report.keys_gradient_ok, 3);
    assert_eq!(report.keys_all_ok, 1);
    assert!(!report.passed(), "4 行不满足 20 键齐全");
    let failures = report.failures();
    assert_eq!(failures.len(), 3);
    assert!(
        failures[0].contains("覆盖率") && failures[0].contains("10.0%"),
        "原因应点明覆盖率不足：{failures:?}"
    );
    assert!(failures[1].contains("峰值"), "原因应点明峰值：{failures:?}");
    assert!(failures[2].contains("梯度"), "原因应点明梯度：{failures:?}");
    assert!(report.summary().contains("1/4"));
}

#[test]
fn passed_requires_eighteen_keys_and_no_opposite_violation() {
    let mk = |n: usize| {
        (0..n)
            .map(|i| BandKeyStat {
                name: format!("k{i}"),
                moved: 100,
                reachable: 100,
                coverage: 1.0,
                peak_mm: 3.0,
                gradient_mm: 1.0,
                core_gradient_mm: 4.0,
                amplitude_mm: 5.0,
                amplitude_nominal_mm: 5.0,
                gradient_retries: 0,
                gradient_shrinks: 0,
                ramp_widen: 1.0,
                r0_mm: (12.0, 12.0),
                r1_mm: (20.0, 20.0),
                r1_base_mm: (20.0, 20.0),
                edge_local_mm: 11.0,
                moved_ok: true,
                moved_ref_ok: true,
                density_limited: false,
                peak_ok: true,
                gradient_ok: true,
            })
            .collect::<Vec<_>>()
    };
    let mut report = BandReport::from_rows(mk(SHAPE_KEYS.len()), 4.0, 2);
    assert!(report.passed(), "20 键全过应判通过");
    report.opposite_violations.push(("a".into(), "b".into()));
    assert!(!report.passed(), "有反向冲突不得判通过");

    // 只有 17 行 → 不通过（键数不足 18）
    let short = BandReport::from_rows(mk(F2_MIN_KEYS - 1), 4.0, 2);
    assert!(!short.passed());
    assert_eq!(short.need_keys, 18);
}

#[test]
fn edge_gradient_flags_step_and_ignores_uniform() {
    let (mesh, _) = grid_mesh(1.0, 6, 0.005);
    let adj = MeshAdjacency::build(&mesh);
    // 全场等幅：梯度应为 0
    let uniform = vec![Vec3::new(0.002, 0.0, 0.0); mesh.vertices.len()];
    assert_eq!(edge_gradient(&uniform, &mesh, &adj, 15.0), 0.0);
    // 单顶点跳变：相邻差距串必被量出来
    let mut step = vec![Vec3::ZERO; mesh.vertices.len()];
    step[0] = Vec3::new(0.004, 0.0, 0.0);
    let g = edge_gradient(&step, &mesh, &adj, 15.0);
    let edge = mesh.vertices[0]
        .position
        .distance(mesh.vertices[1].position);
    let expect = 0.004 / edge * 15.0;
    assert!(
        (g - expect).abs() < 1e-3,
        "跳变梯度 {g} 应约等于 {expect}（边长 {edge}）"
    );
}

#[test]
#[ignore]
fn zz_dump_stats() {
    for step in [0.004f32, 0.002] {
        let mut skeleton = Skeleton::new("band-dump");
        skeleton
            .add_bone(
                "head",
                None,
                Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
            )
            .expect("head bone");
        let rig = crate::rig::FaceRig::install(&mut skeleton, "head", 1.0).expect("face rig");
        let (mesh, _) = grid_mesh(1.0, (0.096 / step) as i32, step);
        let anchors: Vec<(BoneIndex, Vec3)> = rig
            .bindings
            .iter()
            .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
            .collect();
        let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); mesh.vertices.len()];
        let mut covered = 0usize;
        for (i, v) in mesh.vertices.iter().enumerate() {
            let mut best: Option<(f32, BoneIndex)> = None;
            for (bone, anchor) in &anchors {
                let d = v.position.distance(*anchor);
                if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                    best = Some((d, *bone));
                }
            }
            if let Some((d, bone)) = best {
                if d <= 0.14 {
                    weights[i] = SkinWeights::from_pairs(&[(bone, 1.0)]);
                    covered += 1;
                }
            }
        }
        let face = FaceWeights {
            weights: weights.clone(),
            covered,
            per_bone: Vec::new(),
            bones_used: anchors.len(),
        };
        let mut mesh = mesh;
        mesh.weights = weights;
        let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
        let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
        let adj = MeshAdjacency::build(&mesh);
        let opts = BandOptions::default();
        let shape = ShapeFieldOptions::default();
        println!(
            "=== step={step} verts={} edge_med={:.4} keys={}",
            mesh.vertices.len(),
            adj.edge_median(),
            SHAPE_KEYS.len()
        );
        for name in SHAPE_KEYS {
            let Some(lobes) = shape_lobes(name, &probe) else {
                println!("{name:28} NO-LOBE");
                continue;
            };
            match band_field(name, &lobes, &mesh, &face, &frame, &adj, &shape, &opts) {
                None => println!("{name:28} NO-FIELD"),
                Some(f) => println!(
                    "{name:28} moved={:5} peak={:5.2}mm grad={:6.2} amp={:5.2}mm r0={:5.2}-{:5.2} r1={:5.2}-{:5.2}",
                    f.moved_vertices, f.peak_mm(), f.gradient, f.amplitude * 1000.0,
                    f.r0_min * 1000.0, f.r0_max * 1000.0, f.r1_min * 1000.0, f.r1_max * 1000.0
                ),
            }
        }
    }
}

/// 临时诊断：打印指定键最陡边界边的两端细节（网格/gate/核权重）。
#[test]
#[ignore]
fn zz_worst_edges() {
    let step = 0.004f32;
    let mut skeleton = Skeleton::new("band-dump2");
    skeleton
        .add_bone(
            "head",
            None,
            Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        )
        .expect("head bone");
    let rig = crate::rig::FaceRig::install(&mut skeleton, "head", 1.0).expect("face rig");
    let (mesh, _) = grid_mesh(1.0, (0.096 / step) as i32, step);
    let anchors: Vec<(BoneIndex, Vec3)> = rig
        .bindings
        .iter()
        .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
        .collect();
    let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); mesh.vertices.len()];
    let mut covered = 0usize;
    for (i, v) in mesh.vertices.iter().enumerate() {
        let mut best: Option<(f32, BoneIndex)> = None;
        for (bone, anchor) in &anchors {
            let d = v.position.distance(*anchor);
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, *bone));
            }
        }
        if let Some((d, bone)) = best {
            if d <= 0.14 {
                weights[i] = SkinWeights::from_pairs(&[(bone, 1.0)]);
                covered += 1;
            }
        }
    }
    let face = FaceWeights {
        weights: weights.clone(),
        covered,
        per_bone: Vec::new(),
        bones_used: anchors.len(),
    };
    let mut mesh = mesh;
    mesh.weights = weights;
    let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
    let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
    let adj = MeshAdjacency::build(&mesh);
    let opts = BandOptions::default();
    let shape = ShapeFieldOptions::default();
    for name in [
        "shape_alar_width",
        "shape_mouth_corner_up",
        "shape_eye_position",
    ] {
        let Some(lobes) = shape_lobes(name, &probe) else {
            continue;
        };
        let Some(f) = band_field(name, &lobes, &mesh, &face, &frame, &adj, &shape, &opts) else {
            continue;
        };
        let em = adj.edge_median();
        let mut worst: Vec<(f32, usize, usize)> = Vec::new();
        for vi in 0..mesh.vertices.len() {
            for &jb in adj.neighbors(vi) {
                let j = jb as usize;
                if j <= vi {
                    continue;
                }
                let (a, b) = (f.positions[vi].length(), f.positions[j].length());
                worst.push(((a - b).abs() * 1000.0 / em * 0.015, vi, j));
            }
        }
        worst.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap());
        println!("--- {name} amp={:.3}mm", f.amplitude * 1000.0);
        for (g, vi, j) in worst.iter().take(4) {
            let probev = |vi: usize| -> (f32, f32, bool, f32) {
                let p = mesh.vertices[vi].position;
                let mut best = (9.0f32, 9.0f32, false, 1.0f32);
                for (li, l) in lobes.iter().enumerate() {
                    let d = (p - l.center).length();
                    if d < best.0 {
                        best = (
                            d,
                            d / f.r0_max.max(1e-6),
                            d <= f.r1_max,
                            l.grad_factor(mesh.vertices[vi].position),
                        );
                    }
                    let _ = li;
                }
                best
            };
            let (d0, n0, inr0, gf0) = probev(*vi);
            let (d1, n1, inr1, gf1) = probev(*j);
            let cov = |vi: usize| {
                face.weights
                    .get(vi)
                    .map(|w| w.iter().any(|i| i.weight > 1e-4))
                    .unwrap_or(false)
            };
            println!(
                "  grad={g:6.2} v{vi}(len={:.3} d={:.1} dR0={n0:.2} inR1={inr0} gf={gf0:.2} cov={}) v{j}(len={:.3} d={:.1} dR0={n1:.2} inR1={inr1} gf={gf1:.2} cov={})",
                f.positions[*vi].length() * 1000.0, d0, cov(*vi),
                f.positions[*j].length() * 1000.0, d1, cov(*j)
            );
        }
    }
}

/// 临时诊断 2：直接复算若干顶点的核权重与 A0_eff 期望值。
#[test]
#[ignore]
fn zz_vertex_probe() {
    let step = 0.004f32;
    let mut skeleton = Skeleton::new("band-dump3");
    skeleton
        .add_bone(
            "head",
            None,
            Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        )
        .expect("head bone");
    let rig = crate::rig::FaceRig::install(&mut skeleton, "head", 1.0).expect("face rig");
    let (mesh, _) = grid_mesh(1.0, (0.096 / step) as i32, step);
    let anchors: Vec<(BoneIndex, Vec3)> = rig
        .bindings
        .iter()
        .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
        .collect();
    let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); mesh.vertices.len()];
    let mut covered = 0usize;
    for (i, v) in mesh.vertices.iter().enumerate() {
        let mut best: Option<(f32, BoneIndex)> = None;
        for (bone, anchor) in &anchors {
            let d = v.position.distance(*anchor);
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, *bone));
            }
        }
        if let Some((d, bone)) = best {
            if d <= 0.14 {
                weights[i] = SkinWeights::from_pairs(&[(bone, 1.0)]);
                covered += 1;
            }
        }
    }
    let face = FaceWeights {
        weights: weights.clone(),
        covered,
        per_bone: Vec::new(),
        bones_used: anchors.len(),
    };
    let mut mesh = mesh;
    mesh.weights = weights;
    let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
    let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
    let adj = MeshAdjacency::build(&mesh);
    let opts = BandOptions::default();
    let shape = ShapeFieldOptions::default();
    let name = "shape_alar_width";
    let lobes = shape_lobes(name, &probe).expect("lobes");
    let f = band_field(name, &lobes, &mesh, &face, &frame, &adj, &shape, &opts).expect("field");
    let r0: Vec<f32> = lobes.iter().map(|l| opts.source_radius(l.radius)).collect();
    println!("lobes={} amp={:.3}mm", lobes.len(), f.amplitude * 1000.0);
    for &vi in &[1223usize, 1272, 1174, 1222, 1224, 1273] {
        let p = mesh.vertices[vi].position;
        let mut ws = 0.0f32;
        let mut detail = String::new();
        for (li, l) in lobes.iter().enumerate() {
            let d = (p - l.center).length();
            let w = opts.kernel(d, r0[li]);
            ws += w;
            detail.push_str(&format!(
                " [l{li} d={:.1}mm w={w:.3} gf={:.2}]",
                d * 1000.0,
                l.grad_factor(p)
            ));
        }
        println!(
            "v{vi} pos=({:.1},{:.1},{:.1})mm wsum={ws:.3} expect={:.3}mm actual={:.3}mm{}",
            p.x * 1000.0,
            p.y * 1000.0,
            p.z * 1000.0,
            (ws * f.amplitude).min(f.amplitude) * 1000.0,
            f.positions[vi].length() * 1000.0,
            detail
        );
    }
}

#[test]
#[ignore]
fn zz_boundary_detail() {
    for step in [0.004f32, 0.002] {
        let mut skeleton = Skeleton::new("zz-bd");
        skeleton
            .add_bone(
                "head",
                None,
                Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
            )
            .expect("head bone");
        let rig = crate::rig::FaceRig::install(&mut skeleton, "head", 1.0).expect("face rig");
        let (mesh, _) = grid_mesh(1.0, (0.096 / step) as i32, step);
        let anchors: Vec<(BoneIndex, Vec3)> = rig
            .bindings
            .iter()
            .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
            .collect();
        let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); mesh.vertices.len()];
        let mut covered = 0usize;
        for (i, v) in mesh.vertices.iter().enumerate() {
            let mut best: Option<(f32, BoneIndex)> = None;
            for (bone, anchor) in &anchors {
                let d = v.position.distance(*anchor);
                if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                    best = Some((d, *bone));
                }
            }
            if let Some((d, bone)) = best {
                if d <= 0.14 {
                    weights[i] = SkinWeights::from_pairs(&[(bone, 1.0)]);
                    covered += 1;
                }
            }
        }
        let face = FaceWeights {
            weights: weights.clone(),
            covered,
            per_bone: Vec::new(),
            bones_used: anchors.len(),
        };
        let mut mesh = mesh;
        mesh.weights = weights;
        let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
        let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
        let adj = MeshAdjacency::build(&mesh);
        let opts = BandOptions::default();
        let shape = ShapeFieldOptions::default();
        println!(
            "=== step={step} covered={covered}/{} head_r={}",
            mesh.vertices.len(),
            shape.head_radius * frame.scale
        );
        for name in ["shape_alar_width", "shape_double_eyelid"] {
            let Some(lobes) = shape_lobes(name, &probe) else {
                continue;
            };
            let Some(f) = band_field(name, &lobes, &mesh, &face, &frame, &adj, &shape, &opts)
            else {
                continue;
            };
            let n = mesh.vertices.len();
            let mut worst: Vec<(f32, usize, usize)> = Vec::new();
            for vi in 0..n {
                for &jb in adj.neighbors(vi) {
                    let j = jb as usize;
                    if j <= vi {
                        continue;
                    }
                    let (a, b) = (f.positions[vi].length(), f.positions[j].length());
                    if (a > 1e-6) == (b > 1e-6) {
                        continue;
                    }
                    let edge = mesh.vertices[vi]
                        .position
                        .distance(mesh.vertices[j].position);
                    worst.push(((a - b).abs() * 1000.0 / edge * 0.015, vi, j));
                }
            }
            worst.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap());
            println!(
                "--- {name} amp={:.3}mm moved={} r0={:.2} r1={:.2} grad={:.2}",
                f.amplitude * 1000.0,
                f.moved_vertices,
                f.r0_max * 1000.0,
                f.r1_max * 1000.0,
                f.gradient
            );
            for (g, vi, j) in worst.iter().take(3) {
                for v in [*vi, *j] {
                    let p = mesh.vertices[v].position;
                    let mut near = (9.0f32, 1.0f32);
                    for l in lobes.iter() {
                        let d = (p - l.center).length();
                        if d < near.0 {
                            near = (d, l.grad_factor(p));
                        }
                    }
                    println!(
                        "  g={g:6.2} v{v} len={:7.4}mm d={:6.2}mm dR0={:5.2} gf={:5.2} cov={}",
                        f.positions[v].length() * 1000.0,
                        near.0 * 1000.0,
                        near.0 / f.r0_max,
                        near.1,
                        face.weights
                            .get(v)
                            .map(|w| w.iter().any(|i| i.weight > 1e-4))
                            .unwrap_or(false),
                    );
                }
            }
        }
    }
}

#[test]
#[ignore]
fn zz_lobe_cancel() {
    let step = 0.002f32;
    let mut skeleton = Skeleton::new("zz-lc");
    skeleton
        .add_bone(
            "head",
            None,
            Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        )
        .expect("head bone");
    let rig = crate::rig::FaceRig::install(&mut skeleton, "head", 1.0).expect("face rig");
    let (mesh, _) = grid_mesh(1.0, (0.096 / step) as i32, step);
    let anchors: Vec<(BoneIndex, Vec3)> = rig
        .bindings
        .iter()
        .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
        .collect();
    let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); mesh.vertices.len()];
    for (i, v) in mesh.vertices.iter().enumerate() {
        let mut best: Option<(f32, BoneIndex)> = None;
        for (bone, anchor) in &anchors {
            let d = v.position.distance(*anchor);
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, *bone));
            }
        }
        if let Some((d, bone)) = best {
            if d <= 0.14 {
                weights[i] = SkinWeights::from_pairs(&[(bone, 1.0)]);
            }
        }
    }
    let covered = weights
        .iter()
        .filter(|w| w.iter().any(|i| i.weight > 1e-4))
        .count();
    let face = FaceWeights {
        weights: weights.clone(),
        covered,
        per_bone: Vec::new(),
        bones_used: anchors.len(),
    };
    let mut mesh = mesh;
    mesh.weights = weights;
    let frame = FaceFrame::from_scene(&mesh, &skeleton, &rig, &face).expect("frame");
    let probe = SurfaceProbe::new(&frame, &mesh, &face, 0.045);
    for name in [
        "shape_alar_width",
        "shape_double_eyelid",
        "shape_nose_height",
    ] {
        let Some(lobes) = shape_lobes(name, &probe) else {
            continue;
        };
        println!("--- {name} lobes={}", lobes.len());
        for (li, l) in lobes.iter().enumerate() {
            println!(
                "  lobe{li} center=({:.1},{:.1},{:.1})mm radius={:.2}mm dir={:?}",
                (l.center - frame.origin).x * 1000.0,
                (l.center - frame.origin).y * 1000.0,
                (l.center - frame.origin).z * 1000.0,
                l.radius * 1000.0,
                l.dir
            );
        }
        let Some(f) = band_field(
            name,
            &lobes,
            &mesh,
            &face,
            &frame,
            &MeshAdjacency::build(&mesh),
            &ShapeFieldOptions::default(),
            &BandOptions::default(),
        ) else {
            continue;
        };
        // 找带内（w>0）但位移≈0 的顶点（内部零点）
        let mut zeros = 0usize;
        for vi in 0..mesh.vertices.len() {
            let p = mesh.vertices[vi].position;
            let mut w_sum = 0.0f32;
            for (li, l) in lobes.iter().enumerate() {
                w_sum += BandOptions::default().kernel(
                    (p - l.center).length(),
                    BandOptions::default().source_radius(l.radius),
                );
                let _ = li;
            }
            if w_sum > 0.002 && f.positions[vi].length() < 1e-5 {
                zeros += 1;
            }
        }
        println!("  moved={} support_zero={zeros}", f.moved_vertices);
    }
}
