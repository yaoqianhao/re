//! 真实资产上的权重烘焙验收。
//!
//! 这些测试跑在 UE 导出的真实骨骼网格体上（`E:\share\Bow_Attack_Seq.glb`），
//! 目的是把「权重不越界、形变不串器官、morph 长度对齐顶点数」变成可自动回归的契约。
//! 资产缺失时直接跳过，保证在无资产环境下 `cargo test --workspace` 依然全绿。

use std::path::Path;

use nh_face::{
    auto_weight_face, bake_arkit_morphs, merge_weights, morph_centroid, summarize, BakeOptions,
    FaceChannel, ARKIT_52,
};
use nh_io::{import_path, ImportOptions, ImportedAsset};

const REAL_GLB: &str = r"E:\share\Bow_Attack_Seq.glb";

fn load() -> Option<(ImportedAsset, BakeOptions)> {
    if !Path::new(REAL_GLB).exists() {
        eprintln!("跳过：未找到真实资产 {REAL_GLB}");
        return None;
    }
    let opts = ImportOptions {
        import_animations: false,
        install_face: true,
        head_bone: "head".into(),
        face_scale: 1.0,
        install_sockets: false,
        ..Default::default()
    };
    let asset = import_path(REAL_GLB, opts).expect("读取真实资产失败");
    Some((asset, BakeOptions::default()))
}

#[test]
fn real_asset_bakes_all_52_channels() {
    let Some((asset, opts)) = load() else { return };
    let rig = asset.face_rig.as_ref().expect("真实资产应已安装面部骨");
    let lod = asset.mesh.lod0();
    let fw = auto_weight_face(lod, &asset.skeleton, rig, &opts);
    let targets = bake_arkit_morphs(lod, &asset.skeleton, rig, &fw, &opts);
    assert_eq!(targets.len(), ARKIT_52.len(), "52 通道应全部产出 morph");
    for t in &targets {
        assert_eq!(t.len(), lod.vertex_count(), "{} morph 顶点数不一致", t.name);
    }
}

#[test]
fn real_asset_weights_stay_inside_head() {
    let Some((asset, opts)) = load() else { return };
    let rig = asset.face_rig.as_ref().unwrap();
    let lod = asset.mesh.lod0();
    let fw = auto_weight_face(lod, &asset.skeleton, rig, &opts);

    // 覆盖率的合理性区间：太少说明半径不够，太多说明糊到脖子肩膀
    let cov = fw.coverage();
    assert!(cov > 0.02, "权重覆盖率过低 {cov:.3}，面部几乎没刷到");
    assert!(cov < 0.35, "权重覆盖率过高 {cov:.3}，疑似扩散到躯干");
    assert_eq!(fw.bones_used, rig.bindings.len(), "应每根面骨都被用到");

    // 每根骨的引用顶点数需要为正
    for (name, count) in &fw.per_bone {
        assert!(*count > 0, "{name} 没刷到任何顶点");
    }
}

#[test]
fn real_asset_body_vertices_are_untouched() {
    let Some((asset, opts)) = load() else { return };
    let rig = asset.face_rig.as_ref().unwrap();
    let lod = asset.mesh.lod0();
    let fw = auto_weight_face(lod, &asset.skeleton, rig, &opts);
    let targets = bake_arkit_morphs(lod, &asset.skeleton, rig, &fw, &opts);

    // 挑一个明显在身体上的顶点（最低点），任何 morph 都不该把它挪走
    let lowest = lod
        .vertices
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.position.y.partial_cmp(&b.1.position.y).unwrap())
        .map(|(i, _)| i)
        .unwrap();
    for t in &targets {
        assert!(
            t.deltas[lowest].position.length() < 1e-6,
            "{} 移动了身体最低点",
            t.name
        );
    }
}

#[test]
fn real_asset_morphs_land_on_their_own_organ() {
    let Some((asset, opts)) = load() else { return };
    let rig = asset.face_rig.as_ref().unwrap();
    let lod = asset.mesh.lod0();
    let fw = auto_weight_face(lod, &asset.skeleton, rig, &opts);
    let targets = bake_arkit_morphs(lod, &asset.skeleton, rig, &fw, &opts);

    let mut checked = 0;
    for t in &targets {
        let centroid = match morph_centroid(t, &lod.vertices) {
            Some(c) => c,
            None => continue,
        };
        let ch = FaceChannel::from_name(&t.name).expect("通道名应可解析");
        // 通道可能由主通道骨驱动，也可能只由辅通道（aux）骨驱动
        let bone = rig
            .bindings
            .iter()
            .find(|b| b.channel == Some(ch))
            .map(|b| b.bone)
            .or_else(|| {
                rig.bindings
                    .iter()
                    .find(|b| b.aux.iter().any(|a| a.channel == ch))
                    .map(|b| b.bone)
            });
        if let Some(bone) = bone {
            let bone_pos = asset.skeleton.rest_global_of(bone).translation;
            let d = bone_pos.distance(centroid);
            assert!(d < 0.12, "{} 位移中心偏离驱动骨 {:.3}m", t.name, d);
            checked += 1;
        }
    }
    assert!(checked >= 40, "只有 {checked} 个通道做了质心校验");
}

#[test]
fn real_asset_merged_weights_respect_ue_limit() {
    let Some((asset, opts)) = load() else { return };
    let rig = asset.face_rig.as_ref().unwrap();
    let lod = asset.mesh.lod0();
    let fw = auto_weight_face(lod, &asset.skeleton, rig, &opts);
    let face_bones: Vec<u16> = rig.bindings.iter().map(|b| b.bone).collect();
    let merged = merge_weights(&lod.weights, &fw, &face_bones, 2);

    assert_eq!(merged.len(), lod.vertex_count());
    for (i, w) in merged.iter().enumerate() {
        assert!(w.iter().count() <= 4, "顶点 {i} 超过 4 影响");
        let sum: f32 = w.iter().map(|inf| inf.weight).sum();
        assert!(
            (sum - 1.0).abs() < 1e-3 || sum == 0.0,
            "顶点 {i} 权重和 {sum}"
        );
    }

    // 幂等性：把合并结果再当成"原始权重"重跑一次，面骨影响不应重复堆叠
    let twice = merge_weights(&merged, &fw, &face_bones, 2);
    for (i, w) in twice.iter().enumerate() {
        assert!(w.iter().count() <= 4, "二次合并后顶点 {i} 超过 4 影响");
    }
}

#[test]
fn real_asset_morph_magnitudes_are_plausible() {
    let Some((asset, opts)) = load() else { return };
    let rig = asset.face_rig.as_ref().unwrap();
    let lod = asset.mesh.lod0();
    let fw = auto_weight_face(lod, &asset.skeleton, rig, &opts);
    let targets = bake_arkit_morphs(lod, &asset.skeleton, rig, &fw, &opts);
    let rows = summarize(&targets);

    for (name, mm, touched) in &rows {
        assert!(*mm < 40.0, "{name} 位移 {mm}mm 过大，疑似骨骼位置错误");
        assert!(*mm > 0.5, "{name} 位移 {mm}mm 过小，等于没做");
        assert!(*touched > 0, "{name} 没有受影响顶点");
    }
}

/// 默认基座：紧参数下眼骨会被挤出 top-N，保底补绑必须把它们拉回来。
const BASE_GLB: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/default_male_mote3_facefix.glb"
);

#[test]
fn guarantee_brings_uncovered_eye_bones_back() {
    if !Path::new(BASE_GLB).exists() {
        eprintln!("跳过：未找到默认基座 {BASE_GLB}");
        return;
    }
    let opts = ImportOptions {
        import_animations: false,
        install_face: true,
        head_bone: "head".into(),
        face_scale: 1.0,
        install_sockets: false,
        ..Default::default()
    };
    let asset = import_path(BASE_GLB, opts).expect("读取默认基座失败");
    let rig = asset.face_rig.as_ref().expect("基座应已安装面部骨");
    let lod = asset.mesh.lod0();

    // 基座实际用的紧参数：半径小，眼睛骨排不进 top-4
    let tight = BakeOptions {
        falloff: 2.0,
        min_radius: 0.005,
        ..Default::default()
    };
    let mut fw = auto_weight_face(lod, &asset.skeleton, rig, &tight);
    let blind: Vec<String> = fw
        .per_bone
        .iter()
        .filter(|(_, c)| *c == 0)
        .map(|(n, _)| n.clone())
        .collect();

    assert!(
        !blind.is_empty(),
        "紧参数下眼骨本应落空，若为空说明参数已失效、本用例失去意义"
    );
    let filled = nh_face::guarantee_bone_coverage(lod, &asset.skeleton, rig, &mut fw, 48, 0.35);
    assert_eq!(
        filled, blind,
        "保底补绑应正好覆盖那些 0 权重的骨（{blind:?}）"
    );
    assert_eq!(
        fw.bones_used,
        rig.bindings.len(),
        "补绑后 23 根面骨应全部有权重"
    );
    for (name, count) in &fw.per_bone {
        assert!(*count > 0, "{name} 补绑后仍为 0");
    }
    // 补绑后权重仍须归一
    for (i, w) in fw.weights.iter().enumerate() {
        let sum: f32 = w.iter().map(|inf| inf.weight).sum();
        if sum > 0.0 {
            assert!((sum - 1.0).abs() < 1e-3, "顶点 {i} 权重和 {sum}");
        }
    }
}

// ============================================================================
// P3-1 面骨分区重建（`rebuild_face_weights` + `RebuildOptions` + `partition`）
//
// 与上面的真实资产用例相对：这里用合成的最小头部网格逐条钉住
// `docs/p3-expression-selfhosted-plan.md` §4 的六条验收阈值，不依赖外部资产，
// 因此在无 `E:\share` 的机器上也会真跑而不是跳过。
// ============================================================================
// P3-1 面骨分区重建的集成验收：`rebuild_face_weights` + `RebuildOptions` +
// `partition::{FaceZone, PartitionMask}`。
//
// 七条用例逐条钉住 `docs/p3-expression-selfhosted-plan.md` §4 的验收线：
//
// | 用例 | 验收项 |
// |------|--------|
// | `zone_classification_matches_anatomical_regions` | 分区归属：8 区按解剖矩形竞争，ROI 口径 |
// | `ear_and_tongue_guards_confine_influence` | 解剖守卫：耳骨只吃侧颅、舌骨只吃口腔盒内顶点 |
// | `partition_mask_zeroes_cross_zone_weights` | 分区 mask：只放行本区 + 邻区，跨区权重严格 0 |
// | `head_redistribution_respects_head_max` | head 再分配：head 中位 ≤ `head_max`，面骨总和 = 1 − head |
// | `single_cap_holds_after_u8_quantization` | 单骨上限 0.85 + u8 行和严格 255（回读不得抬到 0.854） |
// | `smoothing_produces_transition_band` | 过渡带：平滑后不出现"全有全无"，(0.05,0.95) 占比达标 |
// | `min_bone_verts_guarantees_per_bone_coverage` | 每骨保底 ≥8 顶点，ROI 覆盖 / 净核心 / strong85 |
//
// 场景是一张最小头部网格：`head` 骨挂 23 根 `face_*` 面骨 + 椭圆面片（约 1.08k 顶点）+ 3 个身体
// 顶点。面骨位置全部来自 `FaceRig::install` 的默认词典与 `rebuild_face_weights` 的骨段核，
// 测试只造几何、只读公开报告字段，不复制算法内部参数。

use glam::Vec3;
use nh_core::{BoneIndex, Transform};
use nh_face::partition::{zone_of_bone, AnatomyAnchors, FaceZone, PartitionMask};
use nh_face::{rebuild_face_weights, FaceRig, PartitionedWeights, RebuildOptions, RebuildStats};
use nh_mesh::{MeshLod, MeshSection, SkinWeights, Vertex};
use nh_skeleton::Skeleton;

/// 面片半宽 / 半高 / 中心高度（米），覆盖眼—鼻—口—颏整段。
const PATCH_RX: f32 = 0.075;
const PATCH_RY: f32 = 0.115;
const PATCH_CY: f32 = 1.665;
const GRID: f32 = 0.005;

/// 单骨上限与 u8 量化契约的常量：`glb_write::quantize_weight_row` 按行和 255 分配。
const QUANT_FULL: u32 = 255;

struct Scene {
    mesh: MeshLod,
    skeleton: Skeleton,
    rig: FaceRig,
    /// 闸门中心（`head` 骨静息位置），场景里固定在 `(0, 1.60, 0)`。
    head_origin: Vec3,
}

fn scene() -> Scene {
    let mut skeleton = Skeleton::new("face_bake_tests");
    let neck = skeleton
        .add_bone(
            "neck",
            None,
            Transform::from_translation(Vec3::new(0.0, 1.45, 0.0)),
        )
        .unwrap();
    // `FaceRig::install` 把 23 根 `face_*` 面骨挂在 head 之下，位置由词典给定；
    // head 的 rest_local 决定面骨世界的落点，这里让它正好落在面片后方 15cm。
    let head = skeleton
        .add_bone(
            "head",
            Some(neck),
            Transform::from_translation(Vec3::new(0.0, 0.15, 0.0)),
        )
        .unwrap();
    let rig = FaceRig::install(&mut skeleton, "head", 1.0).unwrap();
    let head_origin = skeleton.rest_global_of(head).translation;

    // 椭圆面片：z 随椭圆度内凹，模拟面部曲面。
    let cols = ((2.0 * PATCH_RX) / GRID).round() as usize + 1;
    let rows = ((2.0 * PATCH_RY) / GRID).round() as usize + 1;
    let mut positions: Vec<Vec3> = Vec::new();
    let mut grid: Vec<Vec<Option<u32>>> = vec![vec![None; cols]; rows];
    for (r, row) in grid.iter_mut().enumerate() {
        let y = PATCH_CY - PATCH_RY + r as f32 * GRID;
        for (c, cell) in row.iter_mut().enumerate() {
            let x = -PATCH_RX + c as f32 * GRID;
            let e = (x / PATCH_RX).powi(2) + ((y - PATCH_CY) / PATCH_RY).powi(2);
            if e > 1.0 {
                continue;
            }
            // 脸朝 +Z：中心最前（z 最大），边缘后收。面片整体贴在唇骨**前方** 12mm
            // 的皮肤表面上（唇骨 z≈0.127），不落进口腔/舌骨作用区。
            let z = 0.130 - 0.020 * (1.0 - e);
            *cell = Some(positions.len() as u32);
            positions.push(Vec3::new(x, y, z));
        }
    }
    let mut indices: Vec<u32> = Vec::new();
    for r in 0..rows.saturating_sub(1) {
        for c in 0..cols.saturating_sub(1) {
            if let (Some(a), Some(b), Some(d), Some(e)) = (
                grid[r][c],
                grid[r][c + 1],
                grid[r + 1][c],
                grid[r + 1][c + 1],
            ) {
                indices.extend_from_slice(&[a, b, e, a, e, d]);
            }
        }
    }
    // 口腔内腔小面片：舌骨（z≈0.040）前方 27mm 的内腔面，不与外脸皮肤连通，
    // 用来让「舌区」在合成场景里真实存在（否则舌区/舌骨守卫会空转）。
    let cavity_origin = positions.len() as u32;
    let (c_cols, c_rows) = (5usize, 5usize);
    for r in 0..c_rows {
        for c in 0..c_cols {
            let x = -0.018 + c as f32 * 0.009;
            let y = 1.617 + r as f32 * 0.006;
            positions.push(Vec3::new(x, y, 0.067));
        }
    }
    for r in 0..c_rows - 1 {
        for c in 0..c_cols - 1 {
            let a = cavity_origin + (r * c_cols + c) as u32;
            let b = a + 1;
            let d = a + c_cols as u32;
            let e = d + 1;
            indices.extend_from_slice(&[a, b, e, a, e, d]);
        }
    }

    // 3 个身体顶点：闸门外的"不得被动到"对照。
    for p in [
        Vec3::new(0.0, 1.30, 0.0),
        Vec3::new(0.40, 1.60, 0.0),
        Vec3::new(0.0, 1.10, -0.30),
    ] {
        positions.push(p);
    }

    let mut mesh = MeshLod::new();
    for p in &positions {
        mesh.vertices.push(Vertex {
            position: *p,
            ..Default::default()
        });
        mesh.weights.push(SkinWeights::from_pairs(&[(head, 1.0)]));
    }
    mesh.sections.push(MeshSection {
        material: 0,
        indices,
        bone_map: Vec::new(),
    });
    Scene {
        mesh,
        skeleton,
        rig,
        head_origin,
    }
}

fn rebuild(scene: &Scene, opts: &RebuildOptions) -> PartitionedWeights {
    rebuild_face_weights(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &scene.mesh.weights,
        opts,
    )
}

fn anchors_of(pw: &PartitionedWeights) -> AnatomyAnchors {
    AnatomyAnchors::from_bones(pw.kernels.iter().map(|k| (k.name.as_str(), k.start)))
        .expect("23 根面骨齐备时解剖锚点必须能推出")
}

fn bone_zones(pw: &PartitionedWeights) -> Vec<FaceZone> {
    pw.kernels
        .iter()
        .map(|k| zone_of_bone(&k.name).expect("每根面骨都必须进分区词典"))
        .collect()
}

/// 诊断用：kernel 下标 → 骨名。
fn pw_kernel_name(pw: &PartitionedWeights, i: usize) -> String {
    pw.kernels
        .get(i)
        .map(|k| k.name.clone())
        .unwrap_or_default()
}

/// 一行权重里属于面骨的部分：`(kernel 下标, 权重)`。
fn face_influences(row: &SkinWeights, pw: &PartitionedWeights) -> Vec<(usize, f32)> {
    let mut out = Vec::new();
    for inf in row.iter() {
        if let Some(i) = pw.kernels.iter().position(|k| k.bone == inf.bone) {
            out.push((i, inf.weight));
        }
    }
    out
}

fn max_face_weight(row: &SkinWeights, pw: &PartitionedWeights) -> f32 {
    face_influences(row, pw)
        .into_iter()
        .map(|(_, w)| w)
        .fold(0.0f32, f32::max)
}

/// §6.5 眼球刚性顶点：`face_eye_l/r` 是唯一没有 morph 通道的眼参数（mote3 的 morph target
/// 数为 0），`eye_spacing` 只能靠骨平移眼球。这类顶点被提纯成眼骨独占 1.0，`single_cap`
/// 对它不适用 —— 留 0.15 给 head 就等于"骨推 5.4mm、皮肤只走 4.6mm"，眼珠还是在眶里滑。
/// 判据取"单影响 + 权重 1.0 + 骨名 face_eye*"，避免把它当成可以绕开上限的口子。
fn is_rigid_eye_row(row: &SkinWeights, pw: &PartitionedWeights) -> bool {
    let inf = face_influences(row, pw);
    // 生产端的刚性顶点包含「眼球核心 + 眼睑刚性」（§6.5 / §6.5b），判定口径必须一致：
    // 只看 face_eye 会把脸眼睑顶点误判成普通顶点，然后拿 cap 去卡一个本来允许 1.0 的行。
    inf.len() == 1
        && inf[0].1 >= 0.999
        && (pw_kernel_name(pw, inf[0].0).starts_with("face_eye")
            || pw_kernel_name(pw, inf[0].0).starts_with("face_lid"))
}

fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values[values.len() / 2]
}

/// 复刻 `glb_write::quantize_weight_row` 的分配口径（最大余数 + 大值削减），
/// 用于断言"回读不会把 0.85 抬到 0.854"。
fn quantize_row(vals: &[f32; 4]) -> [u32; 4] {
    let mut out = [0u32; 4];
    let mut frac = [0f32; 4];
    let mut sum = 0u32;
    for (i, v) in vals.iter().enumerate() {
        let x = v.clamp(0.0, 1.0) * QUANT_FULL as f32;
        let base = x.floor();
        out[i] = base as u32;
        frac[i] = x - base;
        sum += out[i];
    }
    if sum == QUANT_FULL {
        return out;
    }
    if sum > QUANT_FULL {
        let mut over = sum - QUANT_FULL;
        while over > 0 {
            let mut idx = 0usize;
            let mut best = 0u32;
            for (i, &o) in out.iter().enumerate() {
                if o > best {
                    idx = i;
                    best = o;
                }
            }
            if best == 0 {
                break;
            }
            out[idx] -= 1;
            over -= 1;
        }
        return out;
    }
    let mut need = QUANT_FULL - sum;
    while need > 0 {
        let mut idx = 0usize;
        let mut best = -1.0f32;
        for (i, &f) in frac.iter().enumerate() {
            if f > best {
                idx = i;
                best = f;
            }
        }
        out[idx] += 1;
        frac[idx] = -1.0;
        need -= 1;
    }
    out
}

/// 行内 4 个影响按 `SkinWeights` 顺序摊成量化输入（u8 四影响预算）。
fn quantize_skin(row: &SkinWeights) -> ([u32; 4], u32) {
    let mut vals = [0.0f32; 4];
    for (i, inf) in row.iter().take(4).enumerate() {
        vals[i] = inf.weight;
    }
    let q = quantize_row(&vals);
    (q, q.iter().sum())
}

fn zone_count(stats: &RebuildStats, zone: FaceZone) -> usize {
    stats
        .roi_zone_counts
        .iter()
        .find(|(name, _)| name == zone.name())
        .map(|(_, n)| *n)
        .unwrap_or(0)
}

fn close(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

/// ① 分区归属正确性：`AnatomyAnchors::classify` 按解剖矩形竞争，8 个面区都在 ROI 里
/// 拿到符合解剖量级的顶点，`in_roi` / `in_shell` 的边界与 `tools/face_measure.py` 同源。
#[test]
fn zone_classification_matches_anatomical_regions() {
    let scene = scene();
    let opts = RebuildOptions::default();
    let pw = rebuild(&scene, &opts);
    let anchors = anchors_of(&pw);
    let stats = &pw.stats;

    // 分区不退化：8 个面区全部有顶点（首轮"lip 吃 76% 头部顶点"的失败模式）。
    let mut total = 0usize;
    for zone in FaceZone::EXPRESSION {
        let n = zone_count(stats, zone);
        assert!(
            n > 0,
            "面区 {} 在 ROI 内一个顶点都没有，分区退化了",
            zone.name()
        );
        total += n;
    }
    assert_eq!(
        total, stats.roi_vertices,
        "各区顶点数之和必须等于 ROI 顶点数（{total} vs {}）",
        stats.roi_vertices
    );

    // 解剖量级：颊 / 颌 / 眉是"面广"的区，耳与舌是"面窄"的区，不允许倒挂。
    let cheek = zone_count(stats, FaceZone::Cheek);
    let brow = zone_count(stats, FaceZone::Brow);
    let lid = zone_count(stats, FaceZone::Lid);
    let ear = zone_count(stats, FaceZone::Ear);
    let tongue = zone_count(stats, FaceZone::Tongue);
    let lip = zone_count(stats, FaceZone::Lip);
    assert!(
        cheek > brow && cheek > lid && cheek > ear,
        "颊区应当是本场景最大的面区：cheek={cheek} brow={brow} lid={lid} ear={ear}"
    );
    assert!(
        ear < lid && ear < cheek,
        "耳区只该覆盖侧颅一条窄带：ear={ear} lid={lid} cheek={cheek}"
    );
    assert!(
        tongue > 0 && tongue < total / 3,
        "舌区（口内）不该吞掉整张脸：tongue={tongue} / {total}"
    );
    assert!(lip > 0, "口唇区必须有顶点，否则口型通道无骨可用");

    // classify 与骨骼所在面区一致：面骨起点就在自己区的矩形里竞争，不允许跨到非邻区。
    // `face_root` 这类锚点骨（Root 区）不参与分区竞争，跳过。
    for kernel in &pw.kernels {
        if kernel.zone == FaceZone::Root {
            continue;
        }
        let zone = anchors.classify(kernel.start);
        assert!(
            zone == kernel.zone || zone.is_adjacent(kernel.zone),
            "骨 {} 的起点被判成 {}（自身区 {}，且不相邻）",
            kernel.name,
            zone.name(),
            kernel.zone.name()
        );
    }

    // ROI / 面壳口径必须与 tools/face_measure.py 同源（|x|≤0.078、1.60≤y≤1.85、z≥0.02）。
    assert!(
        nh_face::partition::in_roi(Vec3::new(0.0, 1.70, 0.10)),
        "面部中心点必须在 ROI 内"
    );
    assert!(
        !nh_face::partition::in_roi(Vec3::new(0.0, 1.70, -0.10)),
        "z < 0.02 的后脑不该算进 ROI"
    );
    assert!(
        !nh_face::partition::in_roi(Vec3::new(0.090, 1.70, 0.10)),
        "|x| > 0.078 的侧颅不该算进 ROI"
    );
    assert!(
        anchors.in_shell(Vec3::new(0.0, 1.66, 0.07)),
        "面中皮肤必须在面壳内"
    );
    assert!(
        !anchors.in_shell(Vec3::new(0.30, 1.66, -0.10)),
        "侧颅外 + 后脑不该进面壳"
    );
}

/// ② 解剖守卫：`allows_at` 让耳骨只影响侧颅、舌骨只影响口腔盒内顶点，
/// 且端到端成立——落盘权重里不存在一个"面中被耳骨影响"或"口外被舌骨影响"的顶点。
#[test]
fn ear_and_tongue_guards_confine_influence() {
    let scene = scene();
    // 平滑会把权重沿邻接边扩散，守卫是**分区阶段**的硬约束，这里在平滑前取基准场。
    let opts = RebuildOptions {
        smooth_rounds: 0,
        ..RebuildOptions::default()
    };
    let pw = rebuild(&scene, &opts);
    let anchors = anchors_of(&pw);
    let bone_zone = bone_zones(&pw);
    let merged = pw.merge_capped(&scene.mesh.weights, opts.keep_body, opts.single_cap);

    let side = Vec3::new(0.070, anchors.ear_y, 0.060);
    let center = Vec3::new(0.0, anchors.ear_y, 0.070);
    // 口腔内腔点：口内前界（唇平面后 20mm）之内、舌骨作用盒之中。
    let in_mouth = Vec3::new(
        0.010,
        (anchors.mouth_box[0] + anchors.mouth_box[1]) * 0.5,
        anchors.mouth_box[2] - 0.016,
    );
    let out_mouth = Vec3::new(0.010, anchors.mouth_box[1] + 0.060, 0.060);

    // 耳骨：侧颅放行，面中 / 面中被拒。
    assert!(
        anchors.allows_at(FaceZone::Cheek, FaceZone::Ear, side),
        "耳侧的颊区顶点必须允许耳骨影响（|x|={}）",
        side.x.abs()
    );
    assert!(
        !anchors.allows_at(FaceZone::Cheek, FaceZone::Ear, center),
        "面中的颊区顶点不允许被耳骨影响"
    );
    assert!(
        !anchors.allows_at(FaceZone::Lid, FaceZone::Ear, side),
        "眼睑区与耳区不相邻，即使 |x| 够大也必须拒绝"
    );

    // 舌骨：口腔盒内放行，口外 / 深部 / 头顶拒绝。
    assert!(
        anchors.allows_at(FaceZone::Lip, FaceZone::Tongue, in_mouth),
        "口腔盒内的唇区顶点必须允许舌骨影响"
    );
    assert!(
        !anchors.allows_at(FaceZone::Lip, FaceZone::Tongue, out_mouth),
        "口腔盒上方的顶点不允许被舌骨影响"
    );
    assert!(
        !anchors.allows_at(
            FaceZone::Lip,
            FaceZone::Tongue,
            Vec3::new(
                0.010,
                anchors.mouth_box[0] - 0.050,
                anchors.mouth_box[2] - 0.016
            )
        ),
        "口裂下方的颏部顶点不属于舌骨作用面"
    );

    // 端到端：落盘场里耳骨 / 舌骨的每一次影响都满足守卫。
    let (mut ear_rows, mut tongue_rows) = (0usize, 0usize);
    for (v, row) in merged.iter().enumerate() {
        let pos = scene.mesh.vertices[v].position;
        for (i, weight) in face_influences(row, &pw) {
            if weight <= 0.0 {
                continue;
            }
            match bone_zone[i] {
                FaceZone::Ear => {
                    ear_rows += 1;
                    assert!(
                        pos.x.abs() >= anchors.ear_guard_x_min,
                        "{} 在 |x|={:.3} < 守卫线 {:.3} 处拿到了耳骨权重 {:.3}",
                        pw.kernels[i].name,
                        pos.x.abs(),
                        anchors.ear_guard_x_min,
                        weight
                    );
                }
                FaceZone::Tongue => {
                    tongue_rows += 1;
                    let [ymin, ymax, zmax] = anchors.mouth_box;
                    assert!(
                        pos.y >= ymin && pos.y <= ymax && pos.z <= zmax,
                        "{} 在口腔盒外（y={:.3} z={:.3}）拿到了舌骨权重 {:.3}",
                        pw.kernels[i].name,
                        pos.y,
                        pos.z,
                        weight
                    );
                }
                _ => {}
            }
        }
    }
    assert!(
        ear_rows > 0 && tongue_rows > 0,
        "守卫断言不能空转：耳骨 {ear_rows} 次影响、舌骨 {tongue_rows} 次影响"
    );
}

/// ③ 分区 mask：`PartitionMask` 只放行"本区 + 邻区"的骨，跨区骨权重严格为 0；
/// 闸门外的顶点逐字节保留原值。
#[test]
fn partition_mask_zeroes_cross_zone_weights() {
    let scene = scene();
    let opts = RebuildOptions {
        smooth_rounds: 0,
        ..RebuildOptions::default()
    };
    let pw = rebuild(&scene, &opts);
    let anchors = anchors_of(&pw);
    let bone_zone = bone_zones(&pw);
    let names: Vec<String> = pw.kernels.iter().map(|k| k.name.clone()).collect();
    let vertex_zone: Vec<FaceZone> = scene
        .mesh
        .vertices
        .iter()
        .map(|v| anchors.classify(v.position))
        .collect();
    let mask = PartitionMask::new(&names, vertex_zone.clone());

    assert_eq!(mask.len(), scene.mesh.vertex_count(), "mask 必须逐顶点覆盖");
    let counted: usize = mask.zone_counts().iter().map(|(_, n)| *n).sum();
    assert_eq!(counted, mask.len(), "zone_counts 之和必须等于顶点数");
    for (bone, allowed) in mask.allow_counts() {
        assert!(allowed > 0, "面骨 {bone} 被 mask 全量拒绝，等于把它静音了");
    }

    // 每根面骨都有"被拒"的顶点：否则 mask 等于没生效。
    let mut denied_pairs = 0usize;
    for (v, zone) in vertex_zone.iter().enumerate() {
        for (i, zone_b) in bone_zone.iter().enumerate() {
            if *zone_b == FaceZone::Root {
                continue;
            }
            assert_eq!(
                mask.allows(v, i),
                zone.allows(*zone_b),
                "mask.allows 必须与 FaceZone::allows 同义（顶点 {v} 骨 {i}）"
            );
            if !mask.allows(v, i) {
                denied_pairs += 1;
            }
        }
    }
    assert!(denied_pairs > 0, "mask 应当拒绝一批跨区组合");

    // 落盘场：跨区组合权重严格 0，所有非零影响都在 mask 与守卫的允许集合内。
    let merged = pw.merge_capped(&scene.mesh.weights, opts.keep_body, opts.single_cap);
    let mut pairs = 0usize;
    for (v, row) in merged.iter().enumerate() {
        let pos = scene.mesh.vertices[v].position;
        let zone = vertex_zone[v];
        for (i, weight) in face_influences(row, &pw) {
            if weight <= 0.0 {
                continue;
            }
            pairs += 1;
            assert!(
                mask.allows(v, i),
                "顶点 {v}（{}）拿到了非邻区骨 {} 的权重 {weight:.3}",
                zone.name(),
                names[i]
            );
            if bone_zone[i] != FaceZone::Root {
                assert!(
                    anchors.allows_at(zone, bone_zone[i], pos),
                    "顶点 {v}（{}）拿到了守卫之外的 {} 权重 {weight:.3}",
                    zone.name(),
                    names[i]
                );
            }
        }
    }
    assert!(pairs > 1000, "跨区断言不能空转，实测只 {pairs} 条影响");

    // 眼睑区顶点：耳骨 / 舌骨 / 颌骨权重必须是 0（不相邻的显式样例）。
    let lid_vertices = vertex_zone
        .iter()
        .enumerate()
        .filter(|(_, z)| **z == FaceZone::Lid)
        .map(|(v, _)| v)
        .collect::<Vec<_>>();
    assert!(!lid_vertices.is_empty(), "眼睑区必须有顶点");
    for v in lid_vertices {
        for (i, weight) in face_influences(&merged[v], &pw) {
            let zone = bone_zone[i];
            if matches!(zone, FaceZone::Ear | FaceZone::Tongue | FaceZone::Jaw) {
                assert_eq!(
                    weight,
                    0.0,
                    "眼睑区顶点 {v} 不该受 {}（{} 区）影响",
                    names[i],
                    zone.name()
                );
            }
        }
    }

    // 闸门外 / 面壳外：逐字节保留（`merge_capped` 不碰这些顶点）。
    let mut touched_outside = 0usize;
    for (v, row) in merged.iter().enumerate() {
        let pos = scene.mesh.vertices[v].position;
        if pos.distance(scene.head_origin) <= opts.gate_radius && anchors.in_shell(pos) {
            continue;
        }
        let original = &scene.mesh.weights[v];
        let same = original.iter().count() == row.iter().count()
            && original
                .iter()
                .zip(row.iter())
                .all(|(a, b)| a.bone == b.bone && a.weight.to_bits() == b.weight.to_bits());
        if !same {
            touched_outside += 1;
        }
    }
    assert_eq!(
        touched_outside, 0,
        "闸门外的 {touched_outside} 个顶点被改动了，P3-1 要求逐字节不变"
    );
}

/// ④ head 再分配：`head_max` 生效后 head 权重中位 ≤ 上限，面骨总和 = 1 − head 分得部分，
/// 且 face 内部仍归一到 1（morph 幅度不因 head 再分配而变化）。
#[test]
fn head_redistribution_respects_head_max() {
    let scene = scene();
    let default_opts = RebuildOptions::default();
    let pw = rebuild(&scene, &default_opts);
    let merged = pw.merge_capped(
        &scene.mesh.weights,
        default_opts.keep_body,
        default_opts.single_cap,
    );

    let mut head_shares = Vec::new();
    let mut face_sums = Vec::new();
    let mut capped_rows = 0usize;
    let mut head_dropped = 0usize;
    for (v, row) in merged.iter().enumerate() {
        let influences = face_influences(row, &pw);
        if influences.is_empty() {
            continue;
        }
        let face_sum: f32 = influences.iter().map(|(_, w)| w).sum();
        // 分配层面：head 拿走的份额 = 1 − face_total（中位/分位口径的收敛见循环之后）。
        let head_share = 1.0 - pw.face_total[v];
        head_shares.push(head_share);
        face_sums.push(face_sum);

        // face 内部归一：直接喂 morph 的那份权重必须 Σ=1。
        let normalized: f32 = pw.face.weights[v].iter().map(|inf| inf.weight).sum();
        assert!(
            close(normalized, 1.0, 1e-5),
            "顶点 {v} 的 face 权重归一和 {normalized:.5} ≠ 1"
        );

        // 落盘行必须归一：面骨 + head = 1（蒙皮与 morph 都依赖这条）。
        let head_weight: f32 = row
            .iter()
            .filter(|inf| !pw.kernels.iter().any(|k| k.bone == inf.bone))
            .map(|inf| inf.weight)
            .sum();
        assert!(
            close(face_sum + head_weight, 1.0, 1e-4),
            "顶点 {v}：面骨 {face_sum:.5} + head {head_weight:.5} ≠ 1"
        );

        // 落盘行里 head 拿到的份额必须贴着分配值：允许两条损耗——UE 4 影响上限挤掉
        // 第 5 名、以及 u8 下限（<1/255）被裁切后整行重新归一；实测偏差 ≈2%。
        // head 恰好排在第 5 位时会被整体挤掉（head_weight = 0），这类行必须是少数，
        // 否则表情头就彻底没了。
        if influences.len() >= 4 {
            capped_rows += 1;
            if head_weight <= 1e-6 {
                // §6.5b 眼睑刚性化把眼睑顶点的 head 分配份额压到 ≤0.12（刚性区为 0），
                // 这批行 head 排到第 5 位被挤掉属于设计目标（head 不再稀释眼睑位移），
                // 不是"表情头失效"，只有仍有 >5% 分配份额的行才计入风险。
                if head_share > 0.05 {
                    head_dropped += 1;
                }
                assert!(
                    face_sum > 1.0 - 1e-4,
                    "顶点 {v} 的 head 被挤掉，但面骨总和 {face_sum:.5} 没有补满整行"
                );
                continue;
            }
        }
        assert!(
            (head_weight - head_share).abs() <= 0.05,
            "顶点 {v} 的 head 落盘份额 {head_weight:.5} 偏离分配值 {head_share:.5} 超过 5%"
        );
        // head 实到权重同样不得越过上限（被裁剪时只会更小）。
        assert!(
            head_weight <= default_opts.head_max + 0.05,
            "顶点 {v} 的 head 实到权重 {head_weight:.4} 超出上限附近区间"
        );
    }
    assert!(
        head_shares.len() > 900,
        "head 再分配断言不能空转（{} 个覆盖顶点）",
        head_shares.len()
    );

    assert!(
        head_dropped * 10 <= head_shares.len(),
        "{head_dropped}/{} 个顶点的 head 被 4 影响上限挤掉，超过 10% 会让表情驱动失效",
        head_shares.len()
    );

    assert!(
        capped_rows > 0,
        "本场景应当出现被 UE 4 影响上限挤掉面骨的行，否则这条口径没被覆盖"
    );

    // 中位口径（与 `face_measure.py` 同一条验收线）：
    // head 份额的中位、以及 90 分位都必须压在 head_max 以内。
    let head_median = median(head_shares.clone());
    assert!(
        head_median <= default_opts.head_max,
        "head 权重中位 {head_median:.4} 超过 {:.2}",
        default_opts.head_max
    );
    assert!(
        pw.stats.head_median <= default_opts.head_max,
        "stats.head_median {:.4} 超过 {:.2}",
        pw.stats.head_median,
        default_opts.head_max
    );
    assert!(
        pw.stats.roi_head_median <= default_opts.head_max,
        "ROI 内 head 中位 {:.4} 超过验收线 {:.2}",
        pw.stats.roi_head_median,
        default_opts.head_max
    );
    let mut sorted = head_shares.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let p90 = sorted[sorted.len() / 10];
    assert!(
        p90 <= default_opts.head_max,
        "head 份额 90 分位 {p90:.4} 超过 {:.2}",
        default_opts.head_max
    );

    // 越过上限的只允许是面壳软边界的"让权到底"顶点（face_total→0），数量必须是个位数级。
    let over = head_shares
        .iter()
        .filter(|h| **h > default_opts.head_max + 1e-5)
        .count();
    assert!(
        over * 100 <= head_shares.len(),
        "{over}/{} 个顶点的 head 份额超过 {:.2}，软边界让权不该扩散到这个规模",
        head_shares.len(),
        default_opts.head_max
    );
    for (v, row) in merged.iter().enumerate() {
        let influences = face_influences(row, &pw);
        if influences.is_empty() {
            continue;
        }
        if 1.0 - pw.face_total[v] <= default_opts.head_max + 1e-5 {
            continue;
        }
        assert!(
            pw.face_total[v] < 0.70,
            "顶点 {v} 的 face_total {:.4} 仍很高，head 份额却越过了 {:.2}",
            pw.face_total[v],
            default_opts.head_max
        );
    }

    // head 不能"一压到底"：面骨只占一半的话口型就没驱动了。
    assert!(
        median(face_sums.clone()) > 0.7,
        "面骨总和中位 {:.4} 过低，head 被反向吞掉了",
        median(face_sums)
    );

    // 上限收紧：head 份额随之下降（`--head-max 0.10` 的效果）。
    // 注意 head_max 与 single_cap 互相制约：单骨被夹在 0.85 时 face_total 最多 0.85，
    // 于是 head 份额的下界就是 1 − single_cap，收紧 head_max 只会压低下界之上的那部分。
    let tight = RebuildOptions {
        head_max: 0.10,
        ..RebuildOptions::default()
    };
    let pw_tight = rebuild(&scene, &tight);
    let mut tight_heads = Vec::new();
    let mut tight_faces = Vec::new();
    for v in 0..scene.mesh.vertex_count() {
        if pw.face_total[v] <= 0.0 {
            continue;
        }
        tight_heads.push(1.0 - pw_tight.face_total[v]);
        tight_faces.push(pw_tight.face_total[v]);
    }
    assert!(!tight_heads.is_empty(), "tight 场景必须有覆盖顶点");
    let tight_median = median(tight_heads);
    assert!(
        tight_median < head_median,
        "收紧 head_max 后中位 {tight_median:.4} 反而没低于 {head_median:.4}"
    );
    assert!(
        pw_tight.stats.roi_head_median <= 0.10,
        "ROI head 中位 {:.4} 未跟上 head_max=0.10",
        pw_tight.stats.roi_head_median
    );
    // head_max 收紧把份额让给面骨：面骨总和的中位必须抬高。
    assert!(
        median(tight_faces.clone()) > median(face_sums.clone()),
        "收紧 head_max 后面骨总和中位没有抬高：{:.4} vs {:.4}",
        median(tight_faces),
        median(face_sums)
    );
    assert!(
        pw_tight.stats.head_median <= default_opts.head_max,
        "tightened stats.head_median {:.4} 不该高于默认 head_max {:.2}",
        pw_tight.stats.head_median,
        default_opts.head_max
    );
}

/// ⑤ 单骨上限：`single_cap` 生效后单骨最大权重 ≤ cap，且 u8 量化行和严格 255，
/// 回读最大权重不超过 0.854（否则 `quantize_weight_row` 会把 0.85 抬到 0.854）。
#[test]
fn single_cap_holds_after_u8_quantization() {
    let scene = scene();
    for cap in [0.85f32, 0.60] {
        let opts = RebuildOptions {
            single_cap: cap,
            ..RebuildOptions::default()
        };
        let pw = rebuild(&scene, &opts);
        let merged = pw.merge_capped(&scene.mesh.weights, opts.keep_body, cap);
        let mut covered = 0usize;
        let mut at_cap = 0usize;
        let mut quant_max = 0u32;
        for (v, row) in merged.iter().enumerate() {
            if face_influences(row, &pw).is_empty() {
                continue;
            }
            covered += 1;
            let worst = max_face_weight(row, &pw);
            // 眼球刚性顶点（§6.5）是 `single_cap` 的显式例外：眼骨独占 1.0 才能与眼球同步平移。
            if !is_rigid_eye_row(row, &pw) {
                assert!(
                    worst <= cap + 1e-3,
                    "cap={cap} 时顶点 {v} 的单骨权重 {worst:.4} 越界"
                );
            }
            if close(worst, cap, 1e-3) {
                at_cap += 1;
            }
            let (quantized, sum) = quantize_skin(row);
            assert_eq!(
                sum, QUANT_FULL,
                "cap={cap} 顶点 {v} 的 u8 行和 {sum} ≠ 255，回读会被重新归一化"
            );
            let qmax = quantized.iter().copied().max().unwrap_or(0);
            // 0.854 × 255 = 217.77 —— 量化结果必须落在这条线以下。
            // 眼球刚性顶点落盘就是 255/255（0.85 上限对它不适用），不参与这条口径。
            if !is_rigid_eye_row(row, &pw) {
                assert!(
                    qmax <= 217,
                    "cap={cap} 顶点 {v} 量化后最大 {qmax}/255 = {:.4} 超过 0.854",
                    qmax as f32 / QUANT_FULL as f32
                );
                quant_max = quant_max.max(qmax);
            }
        }
        assert!(covered > 900, "cap={cap} 覆盖顶点只有 {covered}");
        assert!(
            at_cap * 10 >= covered,
            "cap={cap} 只有 {at_cap}/{covered} 个顶点压在上限上，夹取等于没生效"
        );
        let expect = (cap * QUANT_FULL as f32).ceil() as u32;
        assert!(
            quant_max <= expect,
            "cap={cap} 量化峰值 {quant_max} 超过对齐上限 {expect}"
        );
    }
}

/// ⑥ 过渡带与平滑：8 轮 Laplacian 后不再出现"全有全无"的二值分布，
/// 主骨权重落在 (0.05, 0.95) 的顶点占比达标，且平滑不会把权重扩散出允许集合太多。
#[test]
fn smoothing_produces_transition_band() {
    let scene = scene();
    let raw_opts = RebuildOptions {
        smooth_rounds: 0,
        ..RebuildOptions::default()
    };
    let smooth_opts = RebuildOptions::default();

    let raw = rebuild(&scene, &raw_opts);
    let raw_merged = raw.merge_capped(&scene.mesh.weights, raw_opts.keep_body, raw_opts.single_cap);
    let smooth = rebuild(&scene, &smooth_opts);
    let smooth_merged = smooth.merge_capped(
        &scene.mesh.weights,
        smooth_opts.keep_body,
        smooth_opts.single_cap,
    );
    assert_eq!(smooth.stats.smooth_rounds, smooth_opts.smooth_rounds);
    assert_eq!(raw.stats.smooth_rounds, 0);

    let profile = |pw: &PartitionedWeights, merged: &[SkinWeights]| {
        let (mut single, mut multi, mut band, mut covered) = (0usize, 0usize, 0usize, 0usize);
        for row in merged {
            let influences = face_influences(row, pw);
            if influences.is_empty() {
                continue;
            }
            covered += 1;
            let worst = influences.iter().map(|(_, w)| *w).fold(0.0f32, f32::max);
            if worst > 0.05 && worst < 0.95 {
                band += 1;
            }
            match influences.len() {
                0..=1 => single += 1,
                _ => multi += 1,
            }
        }
        (single, multi, band, covered)
    };

    let (raw_single, raw_multi, _raw_band, covered) = profile(&raw, &raw_merged);
    let (smooth_single, smooth_multi, smooth_band, covered2) = profile(&smooth, &smooth_merged);
    assert_eq!(covered, covered2, "两次重建的覆盖顶点数必须一致");
    assert_eq!(raw_single + raw_multi, covered);

    // 平滑把"单骨独占"的硬边摊成多骨混合。
    assert!(
        raw_single * 10 >= covered * 8,
        "平滑前应当以单骨独占为主：{raw_single}/{covered}"
    );
    assert!(
        smooth_multi * 2 >= covered,
        "8 轮平滑后多骨混合顶点只有 {smooth_multi}/{covered}"
    );
    assert!(
        smooth_multi > raw_multi * 5,
        "平滑没起作用：raw {raw_multi} → smooth {smooth_multi}"
    );
    assert!(
        smooth_single * 5 <= covered,
        "平滑后仍有 {smooth_single}/{covered} 个顶点被单骨独占"
    );

    // 过渡带：主骨权重落在 (0.05, 0.95) 的占比必须高于 40% 验收线。
    let band_share = smooth_band as f32 / covered as f32;
    assert!(
        band_share > 0.40,
        "过渡带占比 {band_share:.3} 低于验收线 0.40"
    );
    assert!(
        smooth.stats.band_share > 0.0 && smooth.stats.roi_band_share > 0.40,
        "stats 过渡带 {:.4} / ROI {:.4} 未达验收线",
        smooth.stats.band_share,
        smooth.stats.roi_band_share
    );
    // 低权区间 [0.01, 0.30] 的样本由面壳软边界（fade）产生，必须有真实顶点。
    assert!(
        smooth.stats.fade_vertices > 0,
        "面壳软边界没有产生降权顶点，低权样本无从谈起"
    );
    assert!(
        smooth.stats.band_low_share > 0.0,
        "主骨权重落在 band 区间内的占比为 0"
    );
    // 强绑定占比：平滑应当把"≥cap 的顶点"摊薄。
    assert!(
        smooth.stats.strong_share < raw.stats.strong_share,
        "平滑后强绑定占比 {:.3} 没有低于平滑前 {:.3}",
        smooth.stats.strong_share,
        raw.stats.strong_share
    );

    // 平滑会沿邻接边在区界处产生微量跨区扩散；规模必须受控，不能整片搬进禁区。
    let anchors = anchors_of(&smooth);
    let bone_zone = bone_zones(&smooth);
    let (mut pairs, mut leaked) = (0usize, 0usize);
    let mut leak_detail: std::collections::BTreeMap<String, usize> = Default::default();
    for (v, row) in smooth_merged.iter().enumerate() {
        let pos = scene.mesh.vertices[v].position;
        let zone = anchors.classify(pos);
        for (i, weight) in face_influences(row, &smooth) {
            if weight <= 0.0 {
                continue;
            }
            pairs += 1;
            if bone_zone[i] != FaceZone::Root && !anchors.allows_at(zone, bone_zone[i], pos) {
                leaked += 1;
                *leak_detail
                    .entry(format!(
                        "顶点区{}=>骨区{}",
                        zone.name(),
                        bone_zone[i].name()
                    ))
                    .or_default() += 1;
                if leaked < 8 {
                    eprintln!(
                        "LEAK v={v} pos={pos:?} w={weight:.3} bone={:?}",
                        pw_kernel_name(&smooth, i)
                    );
                }
            }
        }
    }
    let mut detail: Vec<_> = leak_detail.into_iter().collect();
    detail.sort_by_key(|a| std::cmp::Reverse(a.1));
    assert!(
        leaked * 20 <= pairs,
        "平滑后跨区泄漏 {leaked}/{pairs} 条影响，超过 5% 上限；明细 {detail:?}"
    );
}

/// ⑦ 每骨保底：`min_bone_verts` 让每根面骨至少 8 个顶点受其影响（阈值 1/255），
/// 保底不破 `single_cap`；同时守住 ROI 覆盖 ≥500、净核心 ≥450、strong85 ≥100。
#[test]
fn min_bone_verts_guarantees_per_bone_coverage() {
    let scene = scene();
    let opts = RebuildOptions::default();
    let pw = rebuild(&scene, &opts);

    assert!(
        pw.stats.unmapped_bones.is_empty(),
        "有面骨没进分区词典：{:?}",
        pw.stats.unmapped_bones
    );
    assert_eq!(
        pw.stats.per_bone.len(),
        pw.kernels.len(),
        "per_bone 必须逐骨汇报"
    );
    // 保底生效：默认 min_bone_verts=8 时一轮都不用保底，说明核 + 扩散已经铺满。
    assert!(
        pw.stats.guarantee_rounds <= 1,
        "保底轮数 {} 过多，说明核覆盖严重不足",
        pw.stats.guarantee_rounds
    );
    for (bone, count) in &pw.stats.per_bone {
        assert!(
            *count >= opts.min_bone_verts,
            "面骨 {bone} 只影响 {count} 个顶点，低于保底 {}",
            opts.min_bone_verts
        );
    }

    // 保底不破上限：带保底的重建结果仍满足 single_cap。
    let merged = pw.merge_capped(&scene.mesh.weights, opts.keep_body, opts.single_cap);
    for (v, row) in merged.iter().enumerate() {
        let worst = max_face_weight(row, &pw);
        // 眼球刚性顶点（§6.5）不走上限：眼骨独占 1.0 才能跟住眼球平移。
        if is_rigid_eye_row(row, &pw) {
            continue;
        }
        assert!(
            worst <= opts.single_cap + 1e-3,
            "保底把顶点 {v} 的单骨权重顶到 {worst:.4}，破了下限之外的 {:.2} 上限",
            opts.single_cap
        );
        assert!(
            worst <= 0.854,
            "顶点 {v} 单骨权重 {worst:.4} 超过 u8 回读上限 0.854"
        );
    }

    // 关掉保底：确实有一批面骨一个顶点都吃不到（保底不是装饰）。
    let bare = RebuildOptions {
        min_bone_verts: 0,
        ..RebuildOptions::default()
    };
    let pw_bare = rebuild(&scene, &bare);
    assert_eq!(
        pw_bare.stats.guarantee_rounds, 0,
        "min_bone_verts=0 时不该跑保底"
    );
    let starved: Vec<&String> = pw_bare
        .stats
        .per_bone
        .iter()
        .filter(|(_, n)| *n == 0)
        .map(|(b, _)| b)
        .collect();
    assert!(
        !starved.is_empty(),
        "关掉保底后没有任何面骨挨饿，说明保底步骤没有实际作用"
    );
    for bone in &starved {
        assert!(
            pw.stats
                .per_bone
                .iter()
                .any(|(b, n)| b == *bone && *n >= opts.min_bone_verts),
            "保底没能把 {bone} 从 0 顶点拉回"
        );
    }

    // ROI 口径的三条硬验收线。
    assert!(
        pw.stats.roi_covered >= 500,
        "ROI 覆盖 {} < 500",
        pw.stats.roi_covered
    );
    assert!(
        pw.stats.roi_covered <= pw.stats.roi_vertices,
        "ROI 覆盖数不能超过 ROI 顶点数"
    );
    assert!(
        pw.stats.roi_net_core >= 450,
        "ROI 净核心 {} < 450",
        pw.stats.roi_net_core
    );
    assert!(
        pw.stats.roi_strong85 >= 100,
        "ROI 内单骨 ≥0.85 的顶点 {} < 100",
        pw.stats.roi_strong85
    );

    // 面骨名到 BoneIndex 的映射必须齐备，避免"权重写到不存在的骨"。
    let head: BoneIndex = scene.skeleton.find("head").expect("场景里必须有 head 骨");
    for (bone, _) in &pw.stats.per_bone {
        let idx = scene
            .skeleton
            .find(bone)
            .unwrap_or_else(|| panic!("面骨 {bone} 不在骨架里"));
        assert_ne!(idx, head, "面骨不能是 head 本体");
    }
}
