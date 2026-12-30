//!
//! `shape_field` 的单元测试
//!
//! 覆盖四类不变量：
//! 1. 命名契约——全部形态键与 `FaceShapeCatalog` 逐字一致、不与 ARKit 52 冲突
//! 2. 局部性——每个键只动自己锚点附近的头部顶点；
//! 3. 调制——方向、幅度、左右镜像正确；
//! 4. 安全带——身体顶点恒 0、单键封顶、全套键同点叠加封顶且保向。

use glam::Vec3;
use nh_customize::FaceShapeCatalog;
use nh_mesh::{MeshLod, SkinWeights, Vertex};
use nh_skeleton::Skeleton;

use nh_core::Transform;

use super::*;
use crate::bake::FaceWeights;

/// 合成场景：球面贴片当脸 + 颈部「被刷到权重但在头部球外」的顶点 + 身体顶点。
struct Scene {
    mesh: MeshLod,
    skeleton: Skeleton,
    rig: FaceRig,
    face: FaceWeights,
    /// 脸贴片顶点在 `mesh.vertices` 中的索引范围。
    face_range: std::ops::Range<usize>,
    /// 颈部（有面骨权重、但在头部球外）顶点索引。
    neck_range: std::ops::Range<usize>,
    /// 身体（无面骨权重）顶点索引。
    body_range: std::ops::Range<usize>,
}

fn build_scene(scale: f32) -> Scene {
    let mut skeleton = Skeleton::new("test");
    let head = skeleton
        .add_bone(
            "head",
            None,
            Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        )
        .expect("head bone");
    let rig = FaceRig::install(&mut skeleton, "head", scale).expect("face rig");
    // 合成骨架的默认面骨偏移里「眉」在眼下方、且比上唇更靠后，直接拿锚点推坐标轴会歪约 40°。
    // 真实资产的头骨根是带旋转的，偏移到世界后是对的；这套合成骨架没有那层旋转，
    // 所以在这里把眉抬高、上唇压低，得到解剖上站得住的眉/眼/唇关系——
    // 这是**修 fixture**，不是改生产代码的坐标系。
    {
        let mut locals: Vec<Transform> = skeleton.bones().iter().map(|b| b.rest_local).collect();
        for bone in ["face_brow_l", "face_brow_r"] {
            if let Some(index) = skeleton.bones().iter().position(|b| b.name == bone) {
                locals[index].translation.y += 0.05 * scale;
            }
        }
        for bone in ["face_lip_upper_l", "face_lip_upper_r"] {
            if let Some(index) = skeleton.bones().iter().position(|b| b.name == bone) {
                locals[index].translation.y -= 0.01 * scale;
            }
        }
        skeleton
            .replace_rest_locals(&locals)
            .expect("fixture 面骨重定位");
    }
    let origin = skeleton.rest_global_of(rig.face_root).translation;
    let _ = head;

    let mut vertices: Vec<Vertex> = Vec::new();

    // ---- 脸贴片：以 face_root 为中心、前向（+Z）的抛物面 ----
    let face_start = vertices.len();
    let step = 0.004f32 * scale;
    let span = 22i32;
    for i in -span..=span {
        for j in -span..=span {
            let x = i as f32 * step;
            let y = j as f32 * step;
            // 抛物面：越靠外侧越向后（-Z），模仿额头 / 颧骨外扩
            let z = origin.z + 0.075 * scale - 0.9 / scale * (x * x + y * y);
            let normal = Vec3::new(1.8 * x / scale, 1.8 * y / scale, 1.0).normalize();
            vertices.push(Vertex {
                position: Vec3::new(origin.x + x, origin.y + y, z),
                normal,
                ..Default::default()
            });
        }
    }
    let face_end = vertices.len();

    // ---- 颈部：位置在头部球外（离 face_root 0.38m），但会被刷到面骨权重 ----
    let neck_start = vertices.len();
    for k in 0..SHAPE_KEYS.len() {
        let y = 1.30 + k as f32 * 0.004;
        vertices.push(Vertex {
            position: Vec3::new(0.0, y, 0.02),
            normal: Vec3::new(0.0, 0.0, 1.0),
            ..Default::default()
        });
    }
    let neck_end = vertices.len();

    // ---- 身体：躯干列，完全无面骨权重 ----
    let body_start = vertices.len();
    for k in 0..64 {
        let y = 0.2 + k as f32 * 0.02;
        vertices.push(Vertex {
            position: Vec3::new(0.12, y, 0.0),
            normal: Vec3::X,
            ..Default::default()
        });
    }
    let body_end = vertices.len();

    // ---- 权重：脸贴片刷给最近面骨；颈部固定刷给 face_jaw；身体为零 ----
    let jaw = rig
        .bindings
        .iter()
        .find(|b| b.name == "face_jaw")
        .expect("jaw binding")
        .bone;
    let anchors: Vec<(BoneIndexLike, Vec3)> = rig
        .bindings
        .iter()
        .map(|b| (b.bone, skeleton.rest_global_of(b.bone).translation))
        .collect();

    let mut weights: Vec<SkinWeights> = vec![SkinWeights::none(); vertices.len()];
    let mut covered = 0usize;
    for i in face_start..face_end {
        let p = vertices[i].position;
        let mut best: Option<(f32, BoneIndexLike)> = None;
        for (bone, anchor) in &anchors {
            let d = p.distance(*anchor);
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
    for w in weights.iter_mut().take(neck_end).skip(neck_start) {
        *w = SkinWeights::from_pairs(&[(jaw, 1.0)]);
        covered += 1;
    }

    let mesh = MeshLod {
        vertices,
        weights: weights.clone(),
        ..Default::default()
    };
    let face = FaceWeights {
        weights,
        covered,
        per_bone: Vec::new(),
        bones_used: anchors.len(),
    };

    Scene {
        mesh,
        skeleton,
        rig,
        face,
        face_range: face_start..face_end,
        neck_range: neck_start..neck_end,
        body_range: body_start..body_end,
    }
}

type BoneIndexLike = nh_core::BoneIndex;

fn bake(scene: &Scene, opts: &ShapeFieldOptions) -> ShapeKeyBake {
    bake_shape_keys(&scene.mesh, &scene.skeleton, &scene.rig, &scene.face, opts)
}

fn frame_of(scene: &Scene) -> FaceFrame {
    FaceFrame::from_scene(&scene.mesh, &scene.skeleton, &scene.rig, &scene.face).expect("frame")
}

// ---------------------------------------------------------------- 命名契约

#[test]
fn key_lists_are_consistent() {
    assert_eq!(SHAPE_KEYS.len(), SHAPE_KEY_COUNT);
    let mut expected: Vec<&str> = REQUIRED_SHAPE_KEYS
        .iter()
        .chain(OPTIONAL_SHAPE_KEYS.iter())
        .copied()
        .collect();
    let mut actual: Vec<&str> = SHAPE_KEYS.to_vec();
    expected.sort();
    actual.sort();
    assert_eq!(actual, expected, "SHAPE_KEYS 必须等于必须 + 可选全集");
    assert!(SHAPE_KEYS.iter().all(|k| k.starts_with("shape_")));
}

#[test]
fn keys_match_face_shape_catalog() {
    let catalog = FaceShapeCatalog::default_human();
    let required = catalog.required_shape_keys();
    let optional = catalog.optional_shape_keys();
    assert_eq!(required.len(), 5, "必须形态键应为 5 个");
    assert_eq!(optional.len(), 15, "可选形态键应为 15 个");

    for key in REQUIRED_SHAPE_KEYS {
        assert!(
            required.iter().any(|k| k == key),
            "catalog 必须项缺失 {key}（命名漂移）"
        );
    }
    for key in OPTIONAL_SHAPE_KEYS {
        assert!(
            optional.iter().any(|k| k == key),
            "catalog 可选项缺少 {key}（命名漂移）"
        );
    }
    // 反向：catalog 声明的每个 shape_* 都必须有人实现，否则滑杆是死的
    for key in required.iter().chain(optional.iter()) {
        assert!(
            SHAPE_KEYS.contains(&key.as_str()),
            "catalog 声明了 {key} 但生成器未实现",
        );
    }
}

#[test]
fn keys_never_collide_with_arkit() {
    assert_eq!(crate::channel::ARKIT_52.len(), 52);
    assert!(
        arkit_collisions().is_empty(),
        "shape_* 与 ARKit 52 通道重名：{:?}",
        arkit_collisions()
    );
    assert!(SHAPE_KEYS.iter().all(|k| !crate::channel::ARKIT_52
        .iter()
        .any(|a| a.eq_ignore_ascii_case(k))));
}

// ---------------------------------------------------------------- 生成完整集

#[test]
fn all_shape_keys_are_generated() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);

    let names: Vec<&str> = baked.targets.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        SHAPE_KEYS.to_vec(),
        "全部形态键必须生成且顺序对齐交付清单",
    );
    for target in &baked.targets {
        assert_eq!(
            target.len(),
            scene.mesh.vertices.len(),
            "morph 必须与顶点一一对应"
        );
    }

    let rows = summarize_shape_keys(&baked.targets);
    assert_eq!(rows.len(), SHAPE_KEYS.len());
    for (name, max_mm, touched) in rows {
        assert!(touched > 0, "{name} 没有影响任何顶点");
        assert!(max_mm > 0.0, "{name} 位移应 > 0");
    }
}

#[test]
fn baking_is_deterministic() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let a = bake(&scene, &opts);
    let b = bake(&scene, &opts);
    assert_eq!(a.targets.len(), b.targets.len());
    for (x, y) in a.targets.iter().zip(b.targets.iter()) {
        assert_eq!(x.name, y.name);
        for (dx, dy) in x.deltas.iter().zip(y.deltas.iter()) {
            assert_eq!(dx.position, dy.position);
            assert_eq!(dx.normal, dy.normal);
        }
    }
}

// ---------------------------------------------------------------- 安全带

#[test]
fn body_vertices_never_move() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);

    for target in &baked.targets {
        for i in scene.body_range.clone() {
            assert_eq!(
                target.deltas[i].position,
                Vec3::ZERO,
                "{} 动了身体顶点 #{i}",
                target.name
            );
            assert_eq!(target.deltas[i].normal, Vec3::ZERO);
        }
    }
    assert_eq!(baked.body_leak, 0.0, "身体顶点泄漏必须为 0");
}

#[test]
fn vertices_outside_head_sphere_never_move() {
    // 颈部顶点有面骨权重，但离 face_root 0.38m > 0.26m 头部球半径，必须不动
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);

    for target in &baked.targets {
        for i in scene.neck_range.clone() {
            assert_eq!(
                target.deltas[i].position,
                Vec3::ZERO,
                "{} 把形变带到了头部球外的颈部顶点 #{i}",
                target.name
            );
        }
    }
}

#[test]
fn single_key_respects_per_vertex_cap() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);
    let cap = opts.max_delta + 1e-6;
    for target in &baked.targets {
        for d in &target.deltas {
            assert!(
                d.position.length() <= cap,
                "{} 单顶点位移 {:.4}mm 超过单键上限",
                target.name,
                d.position.length() * 1000.0
            );
        }
    }
}

#[test]
fn every_baked_key_clears_visibility_floor() {
    // 可见性闸门：全部形态键烘完后，每个键的峰值都必须够看得见——「建了等于没建」是缺陷。
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);
    assert_eq!(baked.targets.len(), SHAPE_KEYS.len());
    for target in &baked.targets {
        let peak = target
            .deltas
            .iter()
            .map(|d| d.position.length())
            .fold(0.0f32, f32::max);
        let floor = opts.min_visible.min(opts.max_delta);
        assert!(
            peak >= floor - 1e-6,
            "{} 峰值 {:.2}mm 低于可见下限 {:.2}mm",
            target.name,
            peak * 1000.0,
            floor * 1000.0
        );
    }
}

#[test]
fn visibility_normalization_only_boosts_weak_keys() {
    let mut weak = nh_mesh::MorphTarget::new("weak", 2);
    weak.deltas[0].position = Vec3::new(0.0005, 0.0, 0.0);
    let mut strong = nh_mesh::MorphTarget::new("strong", 2);
    strong.deltas[0].position = Vec3::new(0.0042, 0.0, 0.0);
    let mut targets = vec![weak, strong];

    let gains = normalize_shape_visibility(&mut targets, 0.003, 0.006);
    assert_eq!(gains.len(), 1, "只应整形偏弱的键");
    assert_eq!(gains[0].0, "weak");
    assert!((targets[0].deltas[0].position.x - 0.003).abs() < 1e-6);
    assert_eq!(targets[1].deltas[0].position.x, 0.0042, "达标键不应被放大");
}

#[test]
fn visibility_normalization_respects_max_delta() {
    // 下限高于量级上限时（刻意传错参数），只能顶到 `max_delta`，不许把脸吹爆。
    let mut tiny = nh_mesh::MorphTarget::new("tiny", 1);
    tiny.deltas[0].position = Vec3::new(0.0005, 0.0, 0.0);
    let mut targets = vec![tiny];

    let gains = normalize_shape_visibility(&mut targets, 0.020, 0.006);
    assert_eq!(gains.len(), 1);
    assert!((gains[0].2 - 0.006).abs() < 1e-6);
    assert!(targets[0].deltas[0].position.length() <= 0.006 + 1e-6);
}

#[test]
fn stacked_amplitude_is_capped() {
    // 极端组合：全部形态键 1.0 同时开
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);

    let (max, index) = stacked_extremes(&baked.targets);
    assert!(
        max <= opts.max_stacked + 1e-6,
        "同顶点叠加 {:.2}mm 超过上限 {:.2}mm（顶点 #{index}）",
        max * 1000.0,
        opts.max_stacked * 1000.0
    );
    assert!(max > 0.0, "叠加幅度不应为 0");
    assert_eq!(baked.stacked_max, max);
}

#[test]
fn extreme_combination_never_bleeds_across_organs() {
    // 串扰闸门：全部形态键开到最大后，任一键的位移都必须落在 **自己的** 形变场里
    // 场权重在 `radius` 外恒 0（`Lobe::weight`），所以只要某个被推动的顶点离该键所属
    // 场中心都超过 `radius`，就说明权重串到了别的器官（例如捏鼻梁把眼球推走）。
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let frame = frame_of(&scene);
    let probe = SurfaceProbe::new(&frame, &scene.mesh, &scene.face, opts.snap_radius);
    let baked = bake(&scene, &opts);
    assert_eq!(baked.targets.len(), SHAPE_KEYS.len());

    for target in &baked.targets {
        let lobes = shape_lobes(&target.name, &probe)
            .unwrap_or_else(|| panic!("{} 必须有形变场定义", target.name));
        let reach = lobes.iter().map(|lobe| lobe.radius).fold(0.0f32, f32::max);
        let mut moved = 0usize;
        let mut centroid = Vec3::ZERO;
        for (vi, delta) in target.deltas.iter().enumerate() {
            let len = delta.position.length();
            if len <= 1e-6 {
                continue;
            }
            let p = scene.mesh.vertices[vi].position;
            let near = lobes
                .iter()
                .map(|lobe| p.distance(lobe.center))
                .fold(f32::MAX, f32::min);
            assert!(
                near <= reach + 1e-5,
                "{} 把顶点 #{vi} 推到离场心 {:.1}mm 处（场半径 {:.1}mm）：跨器官串扰",
                target.name,
                near * 1000.0,
                reach * 1000.0
            );
            moved += 1;
            centroid += p;
        }
        assert!(moved > 0, "{} 没有推动任何顶点", target.name);
        centroid /= moved as f32;
        // 多场键（双眼 / 双颊）的质心天然落在两场之间：只要求落在「场心包围球 + 半径」内。
        let mean = lobes.iter().map(|lobe| lobe.center).sum::<Vec3>() / lobes.len() as f32;
        let spread = lobes
            .iter()
            .map(|lobe| lobe.center.distance(mean))
            .fold(0.0f32, f32::max);
        let drift = centroid.distance(mean);
        assert!(
            drift <= reach + spread + 1e-5,
            "{} 的位移质心偏离场心包围球 {:.1}mm（允许 {:.1}mm）",
            target.name,
            drift * 1000.0,
            (reach + spread) * 1000.0
        );
    }
}

#[test]
fn stacked_budget_preserves_direction_ratio() {
    // 两个等长反向分量的合成会被压：压缩必须等比，不能只截其中一个
    let mut targets = vec![MorphTarget::new("a", 1), MorphTarget::new("b", 1)];
    targets[0].deltas[0].position = Vec3::new(0.02, 0.0, 0.0);
    targets[1].deltas[0].position = Vec3::new(0.0, 0.02, 0.0);

    let cap = 0.01f32;
    let report = enforce_stacked_budget(&mut targets, cap);
    assert_eq!(report.clamped, 1);
    assert!((report.before - (0.0008f32).sqrt()).abs() < 1e-6);
    assert!((report.after - cap).abs() < 1e-6);

    let a = targets[0].deltas[0].position;
    let b = targets[1].deltas[0].position;
    assert!(
        ((a.length() - b.length()) / a.length()).abs() < 1e-5,
        "两键压缩后长度必须仍相等（等比保向）"
    );
    assert!(((a + b).length() - cap).abs() < 1e-6);
    // 方向不变
    assert!(a.x > 0.0 && a.y == 0.0 && b.x == 0.0 && b.y > 0.0);
}

#[test]
fn empty_target_set_is_safe() {
    let mut empty: Vec<MorphTarget> = Vec::new();
    let report = enforce_stacked_budget(&mut empty, 0.02);
    assert_eq!(report.clamped, 0);
    assert_eq!(stacked_extremes(&empty).0, 0.0);
}

// ---------------------------------------------------------------- 调制正确性

#[test]
fn alar_width_pushes_outward_on_both_sides() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let frame = frame_of(&scene);
    let probe = SurfaceProbe::new(&frame, &scene.mesh, &scene.face, opts.snap_radius);
    let lobes = shape_lobes("shape_alar_width", &probe).expect("alar lobes");
    assert_eq!(lobes.len(), 2, "鼻翼应有左右两个");

    let target = shape_key_morph("shape_alar_width", &frame, &scene.mesh, &scene.face, &opts)
        .expect("alar morph");

    let mut sides: Vec<f32> = Vec::new();
    for lobe in &lobes {
        // 场中心必须落在皮肤上（吸附生效）：离最近顶点 < 1mm
        let (vi, dmin) = (0..scene.mesh.vertices.len())
            .map(|i| (i, scene.mesh.vertices[i].position.distance(lobe.center)))
            .fold(
                (0usize, f32::MAX),
                |acc, cur| {
                    if cur.1 < acc.1 {
                        cur
                    } else {
                        acc
                    }
                },
            );
        assert!(dmin < 1e-3, "场中心未吸附到皮肤表面：{dmin}");

        let vpos = scene.mesh.vertices[vi].position;
        let delta = target.deltas[vi].position;
        let unit = lobe.unit(vpos);
        assert!(
            delta.dot(unit) > lobe.amount * 0.95,
            "场中心位移应接近满幅：{:.4}mm vs {:.4}mm",
            delta.dot(unit) * 1000.0,
            lobe.amount * 1000.0
        );
        assert!(lobe.weight(vpos) > 0.99);
        sides.push((lobe.center - frame.origin).dot(frame.right));
    }
    // 左右各一个，且方向相反
    sides.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!(sides[0] < 0.0 && sides[1] > 0.0, "鼻翼场应左右对称分布");

    // 镜像幅度一致
    assert!(
        (lobes[0].amount - lobes[1].amount).abs() < 1e-9,
        "左右鼻翼幅度必须一致",
    );
    assert!(
        ((lobes[0].center - lobes[1].center).dot(frame.right)).abs() < 1e-6
            || (((lobes[0].center + lobes[1].center) * 0.5 - frame.origin).dot(frame.right)).abs()
                < 2e-3
    );
}

#[test]
fn eye_keys_are_symmetric_and_local() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);
    let frame = frame_of(&scene);

    // 双眼皮 / 卧蚕 / 眼睛大小 / 眼角上挑：左右各一半顶点，幅度相等
    for name in [
        "shape_double_eyelid",
        "shape_eye_bag",
        "shape_eye_size",
        "shape_eye_tilt",
    ] {
        let target = baked
            .targets
            .iter()
            .find(|t| t.name == name)
            .expect("target exists");
        let mut left = 0usize;
        let mut right = 0usize;
        let mut max_left = 0.0f32;
        let mut max_right = 0.0f32;
        for (i, d) in target.deltas.iter().enumerate() {
            let len = d.position.length();
            if len <= 1e-6 {
                continue;
            }
            let side = frame.side(scene.mesh.vertices[i].position);
            if side > 0.0 {
                right += 1;
                max_right = max_right.max(len);
            } else {
                left += 1;
                max_left = max_left.max(len);
            }
        }
        assert!(left > 0 && right > 0, "{name} 应同时作用于左右两侧");
        assert!(
            (max_left - max_right).abs() < max_left * 0.25,
            "{name} 左右幅度不对称：{:.4} vs {:.4}",
            max_left * 1000.0,
            max_right * 1000.0
        );
    }
}

#[test]
fn keys_are_local_not_global() {
    // 局部性：任一键影响的顶点数不超过脸贴片的 40%（否则就是全身变形）
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let baked = bake(&scene, &opts);
    let face_total = scene.face_range.len() as f32;

    for target in &baked.targets {
        let touched = target
            .deltas
            .iter()
            .filter(|d| d.position.length() > 1e-6)
            .count() as f32;
        assert!(
            touched / face_total <= 0.40,
            "{} 影响了 {:.0}% 的顶点，超出局部性上限",
            target.name,
            touched / face_total * 100.0
        );
    }
}

#[test]
fn chin_point_pulls_forward_and_narrows() {
    let scene = build_scene(1.0);
    let opts = ShapeFieldOptions::default();
    let frame = frame_of(&scene);
    let target = shape_key_morph("shape_chin_point", &frame, &scene.mesh, &scene.face, &opts)
        .expect("chin morph");

    // 中央场前推（+front），两侧场向中线收（-side * right）
    let forward = target
        .deltas
        .iter()
        .map(|d| d.position.dot(frame.front))
        .fold(0.0f32, f32::max);
    assert!(forward > 1e-3, "下巴应有前突，实测 {forward}");

    let mut lateral_in = 0usize;
    for (i, d) in target.deltas.iter().enumerate() {
        let len = d.position.length();
        if len <= 1e-6 {
            continue;
        }
        let p = scene.mesh.vertices[i].position;
        let side = frame.side(p);
        // 中线附近主要前推，两侧主要内收
        let lateral = d.position.dot(frame.right) * side;
        if lateral < -1e-4 {
            lateral_in += 1;
        }
    }
    assert!(lateral_in > 0, "颏部两侧应有内收分量");
}

#[test]
fn unknown_key_returns_none() {
    let scene = build_scene(1.0);
    let frame = frame_of(&scene);
    let opts = ShapeFieldOptions::default();
    assert!(
        shape_key_morph("shape_not_a_thing", &frame, &scene.mesh, &scene.face, &opts).is_none()
    );
}

#[test]
fn frame_derives_forward_without_hardcoding() {
    // 合成场景的前向是 +Z；坐标系必须从顶点法线推出来，而不是写死
    let scene = build_scene(1.0);
    let frame = frame_of(&scene);
    assert!(frame.front.dot(Vec3::Z) > 0.9, "front={:?}", frame.front);
    assert!(frame.up.dot(Vec3::Y) > 0.9, "up={:?}", frame.up);
    assert!(frame.right.dot(Vec3::X) > 0.9, "right={:?}", frame.right);
    // 正交归一：三轴两两点积为 0
    assert!(frame.right.dot(frame.up).abs() < 1e-4);
    assert!(frame.right.dot(frame.front).abs() < 1e-4);
    assert!(frame.up.dot(frame.front).abs() < 1e-4);
    // 解剖学右手约定：右 × 上 = 前（等价 上 × 右 = -前）
    assert!(
        (frame.right.cross(frame.up) - frame.front).length() < 1e-4,
        "right×up={:?} front={:?}",
        frame.right.cross(frame.up),
        frame.front
    );
    assert!(
        (frame.up.cross(frame.right) + frame.front).length() < 1e-4,
        "up×right={:?} front={:?}",
        frame.up.cross(frame.right),
        frame.front
    );
}

#[test]
fn scale_shrinks_offsets_proportionally() {
    let big = build_scene(1.0);
    let small = build_scene(0.5);
    let opts = ShapeFieldOptions::default();
    let big_bake = bake(&big, &opts);
    let small_bake = bake(&small, &opts);

    let big_max = summarize_shape_keys(&big_bake.targets)
        .iter()
        .map(|r| r.1)
        .fold(0.0f32, f32::max);
    let small_max = summarize_shape_keys(&small_bake.targets)
        .iter()
        .map(|r| r.1)
        .fold(0.0f32, f32::max);
    // 形变幅度与身体尺度线性相关（允许 20% 网格离散误差）
    assert!(
        (small_max / big_max - 0.5).abs() < 0.2,
        "缩放后幅度应约减半：{:.4} vs {:.4}",
        small_max,
        big_max
    );
}
