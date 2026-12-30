//! MorphSource 抽象层验收（P3-2 分叉前共同部分）。
//!
//! 三条不变式：
//! 1. **分发正确**：`MorphSourceKind` 解析 + `dyn MorphSource` 各自落到对应实现；
//! 2. **零改动**：`ProceduralSource` 的产物与直接调 `bake_arkit_morphs` + `bake_shape_keys`
//!    逐位相同（这才是「切抽象层不改产物」的证据，sha256 级复验在 CLI 侧另做）；
//! 3. **不静默降级**：`SculptSource` 拓扑不符必须报明确错误，并让 `bake` 不返回脏数据。
//!
//! 全部用合成场景（头部球面贴片 + 身体列），不依赖外部资产，保证无资产环境全绿。

use glam::Vec3;
use nh_core::Transform;
use nh_face::{
    audit, auto_weight_face, bake_arkit_morphs, bake_library_keys, bake_shape_keys,
    position_fingerprint, BakeOptions, FaceFrame, FaceRig, MorphCtx, MorphSource,
    MorphSourceErrorKind, MorphSourceKind, ProceduralSource, SculptSource, SculptTopology,
    ShapeFieldOptions, ARKIT_52, MORPHS, SHAPE_KEYS,
};
use nh_mesh::{MeshLod, MorphTarget, SkinWeights, Vertex};
use nh_skeleton::Skeleton;

/// 合成场景：头部前方贴片 + 身体干条，保证 face 权重非空、身体顶点恒 0。
struct Scene {
    mesh: MeshLod,
    skeleton: Skeleton,
    rig: FaceRig,
}

fn build_scene(scale: f32) -> Scene {
    let mut skeleton = Skeleton::new("test");
    skeleton
        .add_bone("root", None, Transform::IDENTITY)
        .expect("root bone");
    skeleton
        .add_bone(
            "head",
            Some(0),
            Transform::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        )
        .expect("head bone");
    let rig = FaceRig::install(&mut skeleton, "head", scale).expect("face rig");
    // 与 `shape_field::tests` 的 fixture 同理：合成骨架默认面骨偏移里眉低于眼，
    // 直接用锚点推坐标轴会歪，forehead_slope 这类梯度键会烘不出。把眉抬高、上唇压低，
    // 让锚点解剖一致（只改测试 fixture）。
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

    let mut vertices: Vec<Vertex> = Vec::new();
    // 面部：以 face_root 为中心的抛物面贴片（+Z 朝前）
    let step = 0.004f32 * scale;
    let span = 22i32;
    for i in -span..=span {
        for j in -span..=span {
            let x = i as f32 * step;
            let y = j as f32 * step;
            let z = origin.z + 0.075 * scale - 0.9 / scale * (x * x + y * y);
            vertices.push(Vertex {
                position: Vec3::new(origin.x + x, origin.y + y, z),
                normal: Vec3::new(-1.8 * x / scale, -1.8 * y / scale, 1.0).normalize(),
                ..Default::default()
            });
        }
    }
    // 身体：竖直一列，远离头部
    for k in 0..32 {
        let y = 0.2 + k as f32 * 0.02;
        vertices.push(Vertex {
            position: Vec3::new(0.12, y, 0.0),
            normal: Vec3::X,
            ..Default::default()
        });
    }

    let vertex_count = vertices.len();
    let mesh = MeshLod {
        vertices,
        weights: vec![SkinWeights::none(); vertex_count],
        sections: Vec::new(),
        morph_targets: Vec::new(),
    };
    Scene {
        mesh,
        skeleton,
        rig,
    }
}

/// 把位移逐位比较：结构相等不够，必须 f32 位模式一致才算「逐字节」。
fn assert_targets_bitwise_eq(a: &[MorphTarget], b: &[MorphTarget], what: &str) {
    assert_eq!(a.len(), b.len(), "{what}：target 数量不同");
    for (x, y) in a.iter().zip(b.iter()) {
        assert_eq!(x.name, y.name, "{what}：target 名称不同");
        assert_eq!(
            x.deltas.len(),
            y.deltas.len(),
            "{what}：{} delta 数不同",
            x.name
        );
        for (d1, d2) in x.deltas.iter().zip(y.deltas.iter()) {
            for (c1, c2) in [
                (d1.position.x, d2.position.x),
                (d1.position.y, d2.position.y),
                (d1.position.z, d2.position.z),
                (d1.normal.x, d2.normal.x),
                (d1.normal.y, d2.normal.y),
                (d1.normal.z, d2.normal.z),
                (d1.tangent.x, d2.tangent.x),
                (d1.tangent.y, d2.tangent.y),
                (d1.tangent.z, d2.tangent.z),
            ] {
                assert_eq!(
                    c1.to_bits(),
                    c2.to_bits(),
                    "{what}：{} 位移位模式不同（{c1} vs {c2}）",
                    x.name
                );
            }
        }
    }
}

#[test]
fn kind_parse_and_dispatch() {
    assert_eq!(
        MorphSourceKind::parse("procedural"),
        Some(MorphSourceKind::Procedural)
    );
    assert_eq!(
        MorphSourceKind::parse(" SCULPT "),
        Some(MorphSourceKind::Sculpt),
        "大小写与空白应被容忍"
    );
    assert_eq!(
        MorphSourceKind::parse("sculpt_v2"),
        None,
        "未知取值必须报 None"
    );
    assert_eq!(
        MorphSourceKind::default(),
        MorphSourceKind::Procedural,
        "缺省必须是 procedural"
    );

    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let ctx = MorphCtx::new(&scene.mesh, &scene.skeleton, &scene.rig, &bake, &shape);

    for (kind, expect_id, calibrate) in [
        (MorphSourceKind::Procedural, "procedural", true),
        (MorphSourceKind::Sculpt, "sculpt", false),
    ] {
        let source: Box<dyn MorphSource> = match kind {
            MorphSourceKind::Procedural => Box::new(ProceduralSource::new()),
            MorphSourceKind::Sculpt => Box::new(SculptSource::from_mesh(&scene.mesh)),
        };
        assert_eq!(source.id(), expect_id, "dyn 分发落到了错误的实现");
        let targets = source.bake(&ctx);
        let report = source.report();
        assert_eq!(report.id, expect_id, "report.id 与 id() 不一致");
        assert_eq!(
            report.calibrate_at_exit, calibrate,
            "{expect_id} 的出口标定口径不对"
        );
        if kind == MorphSourceKind::Procedural {
            assert!(!targets.is_empty(), "procedural 应产出 morph");
        } else {
            // 该合成网格本身没有 morph_targets：桩必须显式报错，而不是静默返回空
            assert!(targets.is_empty());
            let err = source.failure().expect("缺 morph 必须留 failure");
            assert_eq!(err.kind, MorphSourceErrorKind::MissingMorphs);
            assert!(
                err.to_string().contains("待美术交付"),
                "错误文案应写明待美术交付：{err}"
            );
        }
    }
}

#[test]
fn procedural_matches_direct_bake_bitwise() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let fw = auto_weight_face(&scene.mesh, &scene.skeleton, &scene.rig, &bake);

    // 直接调用路径（P3-2 之前 nh bake 的写法）
    let mut direct = bake_arkit_morphs(&scene.mesh, &scene.skeleton, &scene.rig, &fw, &bake);
    let channel_count = direct.len();
    let shape_bake = bake_shape_keys(&scene.mesh, &scene.skeleton, &scene.rig, &fw, &shape);
    direct.extend(shape_bake.targets);

    // 抽象层路径
    let source = ProceduralSource::new();
    let ctx = MorphCtx::new(&scene.mesh, &scene.skeleton, &scene.rig, &bake, &shape).with_face(&fw);
    let via_source = source.bake(&ctx);

    assert_targets_bitwise_eq(&via_source, &direct, "ProceduralSource vs 直接调用");

    let report = source.report();
    assert_eq!(report.target_count, direct.len());
    assert_eq!(
        report.channel_count,
        via_source.len() - report.shape_key_count,
        "通道切片边界 = 总数 - 形态键数"
    );
    assert_eq!(
        report.channel_count, channel_count,
        "通道切片边界必须等于 bake_arkit_morphs 的产出数"
    );
    assert_eq!(report.shape_key_count, SHAPE_KEYS.len());
    assert!(
        report.channel_count <= ARKIT_52.len(),
        "通道数不得超出 ARKIT_52"
    );
    assert!(report.calibrate_at_exit, "procedural 必须走出口口径标定");
    assert!(report.max_displacement_mm > 0.0, "程序化通道应有位移");
    assert!(
        report.notes.iter().any(|n| n.contains("bake_arkit_morphs")),
        "notes 应交代实现来源"
    );
}

#[test]
fn procedural_auto_face_path_is_equivalent() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();

    let with_face = ProceduralSource::new();
    let fw = auto_weight_face(&scene.mesh, &scene.skeleton, &scene.rig, &bake);
    let a = with_face.bake(
        &MorphCtx::new(&scene.mesh, &scene.skeleton, &scene.rig, &bake, &shape).with_face(&fw),
    );

    let auto = ProceduralSource::new();
    let b = auto.bake(&MorphCtx::new(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &bake,
        &shape,
    ));

    assert_targets_bitwise_eq(&a, &b, "复用外部权重 vs 内部现算");
}

#[test]
fn procedural_channel_prefix_is_arkit_order() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let source = ProceduralSource::new();
    let targets = source.bake(&MorphCtx::new(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &bake,
        &shape,
    ));
    let report = source.report();
    let (channels, shapes) = targets.split_at(report.channel_count);
    assert!(!channels.is_empty(), "合成场景应至少产出一个通道");
    assert!(channels.len() <= ARKIT_52.len());
    // 通道区必须是 ARKIT_52 的「保序子序列」：只允许缺通道，不允许乱序或混入非通道
    let mut cursor = 0usize;
    for t in channels {
        let pos = ARKIT_52
            .iter()
            .position(|n| *n == t.name.as_str())
            .unwrap_or_else(|| panic!("通道区出现了非 ARKit 通道：{}", t.name));
        assert!(
            pos >= cursor,
            "通道区顺序与 ARKIT_52 不一致：{} 位置回退（{pos} < {cursor}）",
            t.name
        );
        cursor = pos;
    }
    for t in shapes {
        assert!(
            SHAPE_KEYS.contains(&t.name.as_str()),
            "通道区之后只能是 shape_* 形态键，发现 {}",
            t.name
        );
    }
}

/// 合成一套「美术已交付」的 morph：52 通道 + 20 形态键，delta 全零但长度正确。
fn sculpt_morphs(vertex_count: usize) -> Vec<MorphTarget> {
    ARKIT_52
        .iter()
        .copied()
        .chain(SHAPE_KEYS.iter().copied())
        .map(|name| MorphTarget::new(name, vertex_count))
        .collect()
}

#[test]
fn sculpt_accepts_matching_topology() {
    let mut scene = build_scene(1.0);
    let n = scene.mesh.vertex_count();
    scene.mesh.morph_targets = sculpt_morphs(n);

    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let source = SculptSource::from_mesh(&scene.mesh);
    let targets = source.bake(&MorphCtx::new(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &bake,
        &shape,
    ));

    assert!(source.failure().is_none(), "拓扑一致不应报错");
    assert_eq!(targets.len(), SculptTopology::pipeline_target_count());
    let report = source.report();
    assert_eq!(report.id, "sculpt");
    assert_eq!(report.channel_count, ARKIT_52.len());
    assert!(!report.calibrate_at_exit, "美术量纲不做自证式标定");
    assert!(
        report.notes.iter().any(|n| n.contains("待美术交付")),
        "桩状态必须在 notes 里写明"
    );
    // 重排后仍需满足「通道在前」契约
    for (t, name) in targets.iter().zip(ARKIT_52.iter()) {
        assert_eq!(&t.name, name);
    }
}

#[test]
fn sculpt_rejects_missing_morphs() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let source = SculptSource::from_mesh(&scene.mesh);
    let targets = source.bake(&MorphCtx::new(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &bake,
        &shape,
    ));
    assert!(targets.is_empty(), "校验失败不得返回任何 morph");
    let err = source.failure().expect("必须留 failure");
    assert_eq!(err.kind, MorphSourceErrorKind::MissingMorphs);
    assert_eq!(err.source, "sculpt");
}

#[test]
fn sculpt_rejects_target_count_mismatch() {
    let mut scene = build_scene(1.0);
    let n = scene.mesh.vertex_count();
    let mut morphs = sculpt_morphs(n);
    morphs.pop(); // 少一个 target
    scene.mesh.morph_targets = morphs;

    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let source = SculptSource::from_mesh(&scene.mesh);
    let targets = source.bake(&MorphCtx::new(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &bake,
        &shape,
    ));
    assert!(targets.is_empty());
    let err = source.failure().expect("必须留 failure");
    assert_eq!(err.kind, MorphSourceErrorKind::TargetCountMismatch);
    assert!(err.to_string().contains("拓扑契约"), "{err}");
}

#[test]
fn sculpt_rejects_vertex_count_mismatch() {
    let mut scene = build_scene(1.0);
    let n = scene.mesh.vertex_count();
    scene.mesh.morph_targets = sculpt_morphs(n);

    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    // 契约里换一个顶点数：等价于「拿别人的 GLB 来喂」
    let expected = SculptTopology {
        vertex_count: n + 1,
        position_fingerprint: position_fingerprint(&scene.mesh),
        target_count: SculptTopology::pipeline_target_count(),
    };
    let source = SculptSource::new(expected);
    let ctx = MorphCtx::new(&scene.mesh, &scene.skeleton, &scene.rig, &bake, &shape);
    let err = source.validate(&ctx).expect_err("顶点数不符必须报错");
    assert_eq!(err.kind, MorphSourceErrorKind::VertexCountMismatch);
    assert!(err.to_string().contains("顶点数"), "{err}");
}

#[test]
fn sculpt_rejects_reordered_vertices() {
    let mut scene = build_scene(1.0);
    let n = scene.mesh.vertex_count();
    scene.mesh.morph_targets = sculpt_morphs(n);

    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    // 顶点数相同、只把前两个顶点换个位置：顶点数校验拦不住，必须靠顺序指纹
    let mut reordered = scene.mesh.clone();
    reordered.vertices.swap(0, 1);
    let source = SculptSource::from_mesh(&scene.mesh);
    let err = source
        .validate(&MorphCtx::new(
            &reordered,
            &scene.skeleton,
            &scene.rig,
            &bake,
            &shape,
        ))
        .expect_err("顶点顺序变了必须报错");
    assert_eq!(err.kind, MorphSourceErrorKind::OrderFingerprintMismatch);
    assert!(err.to_string().contains("指纹"), "{err}");
}

#[test]
fn sculpt_rejects_bad_delta_length_and_duplicate_names() {
    let mut scene = build_scene(1.0);
    let n = scene.mesh.vertex_count();
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();

    // delta 数不符
    let mut morphs = sculpt_morphs(n);
    morphs[7].deltas.truncate(n - 1);
    scene.mesh.morph_targets = morphs;
    let source = SculptSource::from_mesh(&scene.mesh);
    let err = source
        .validate(&MorphCtx::new(
            &scene.mesh,
            &scene.skeleton,
            &scene.rig,
            &bake,
            &shape,
        ))
        .expect_err("delta 长度不符必须报错");
    assert_eq!(err.kind, MorphSourceErrorKind::DeltaLengthMismatch);

    // 重名（大小写不敏感，UE / glTF 常混）
    let mut morphs = sculpt_morphs(n);
    morphs[9].name = morphs[8].name.to_ascii_uppercase();
    scene.mesh.morph_targets = morphs;
    let source = SculptSource::from_mesh(&scene.mesh);
    let err = source
        .validate(&MorphCtx::new(
            &scene.mesh,
            &scene.skeleton,
            &scene.rig,
            &bake,
            &shape,
        ))
        .expect_err("重名必须报错");
    assert_eq!(err.kind, MorphSourceErrorKind::DuplicateTarget);
}

#[test]
fn sculpt_failure_converts_to_pipeline_error() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let source = SculptSource::from_mesh(&scene.mesh);
    let _ = source.bake(&MorphCtx::new(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &bake,
        &shape,
    ));
    let err = source.failure().expect("必须留 failure");
    let pipeline = err.clone().into_pipeline_error();
    assert!(
        matches!(pipeline, nh_core::Error::Mesh(_)),
        "应转成 nh_core::Error::Mesh，便于 CLI 直接 ?"
    );
    assert!(pipeline.to_string().contains("sculpt"));
}

/// M0：形态键库的 12 条示范键必须在合成头上烘得出、峰值在预算内、且不泄漏到身体。
///
/// 这条守的是「库键 → 形变场」这条新通路：新键不该走 `shape_lobes` 的手写 match，
/// 而应由 `library::FieldSpec` 声明、再由同一套 lobe 核生成。任何一条键烘不出，
/// `nh face-library` 的输出就是「纸面参数」。
/// 部件定向：`bake_part_keys` 必须只动掩码内的顶点（牙/眼球没有面骨权重，
/// 走身体那套覆盖闸门会一条都烘不出；这里验证掩码隔离本身）。
#[test]
fn part_keys_only_touch_masked_vertices() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let fw = auto_weight_face(&scene.mesh, &scene.skeleton, &scene.rig, &bake);
    let frame =
        FaceFrame::from_scene(&scene.mesh, &scene.skeleton, &scene.rig, &fw).expect("frame");
    // 合成场景里骨锚点离贴片有一段距离，这里用「前 40 个贴片顶点」当牙段掩码：
    // 只为验证「掩码外严格为零」，不追求解剖位置。
    let mask: Vec<bool> = (0..scene.mesh.vertices.len()).map(|i| i < 40).collect();
    let targets = nh_face::bake_part_keys(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &fw,
        &shape,
        nh_face::PartTarget::Teeth,
        &mask,
    );
    // 合成场景的掩码只覆盖前 40 个贴片顶点，少数牙键的场落不到掩码内会自然烘空；
    // 这条用例只验证「烘出来的每一条都只动掩码内」，数量取一个下限即可。
    assert!(
        targets.len() >= 50,
        "牙键实际 {} 条，明显偏少",
        targets.len()
    );
    for target in &targets {
        let mut inside = 0usize;
        for (i, delta) in target.deltas.iter().enumerate() {
            if mask[i] {
                if delta.position.length() > 1e-6 {
                    inside += 1;
                }
            } else {
                assert_eq!(
                    delta.position,
                    Vec3::ZERO,
                    "{} 漏到掩码外顶点 {i}",
                    target.name
                );
            }
        }
        assert!(inside > 0, "{} 在掩码内应有位移", target.name);
    }
}

#[test]
fn library_keys_bake_within_budget() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let fw = auto_weight_face(&scene.mesh, &scene.skeleton, &scene.rig, &bake);
    let targets = bake_library_keys(&scene.mesh, &scene.skeleton, &scene.rig, &fw, &shape);

    let expected: Vec<&str> = MORPHS
        .iter()
        .filter(|m| m.target == nh_face::PartTarget::Body)
        .map(|m| m.id)
        .collect();
    let names: Vec<&str> = targets.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names, expected,
        "库键顺序与 MORPHS 一致，且每条都要烘出（镜像键也不例外）"
    );

    // 合成网格末尾 32 个顶点是「身体列」，面骨权重为空：任何库键都不得动它。
    let body_start = scene.mesh.vertices.len() - 32;
    for target in &targets {
        assert_eq!(target.deltas.len(), scene.mesh.vertices.len());
        let peak = target
            .deltas
            .iter()
            .map(|d| d.position.length())
            .fold(0.0f32, f32::max);
        assert!(
            peak > 0.0008,
            "{} 峰值 {:.4} mm 太弱（合成头也烘不出可见位移）",
            target.name,
            peak * 1000.0
        );
        assert!(
            peak <= 0.0065,
            "{} 峰值 {:.4} mm 超过 6mm 预算",
            target.name,
            peak * 1000.0
        );
        for (index, delta) in target.deltas.iter().enumerate().skip(body_start) {
            assert_eq!(
                delta.position,
                Vec3::ZERO,
                "{} 泄漏到身体顶点 {index}",
                target.name
            );
        }
    }

    // M1 闸门的入口：24 条（含 6 对镜像）必须过预算 / 可见性 / 方向隔离 / 左右对称。
    let frame =
        FaceFrame::from_scene(&scene.mesh, &scene.skeleton, &scene.rig, &fw).expect("frame");
    let report = audit(&targets, &frame);
    assert_eq!(report.checked, targets.len());
    assert!(
        report.is_clean(),
        "库体检不干净：预算{:?} 太弱{:?} 串扰{:?} 不对称{:?}",
        report.budget,
        report.weak,
        report.crosstalk,
        report.asymmetry
    );
}

/// 工作台按需烘焙走的是单条入口（`bake_key` / `bake_part_key`）：
/// 它必须与批量入口逐值一致，否则「面板拖出来的形变」与「导出批量烘的形变」
/// 会在没人报错的情况下分叉——预览看着对、产物却是另一张脸。
#[test]
fn single_key_bake_matches_batch_entry() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let fw = auto_weight_face(&scene.mesh, &scene.skeleton, &scene.rig, &bake);

    let batch = bake_library_keys(&scene.mesh, &scene.skeleton, &scene.rig, &fw, &shape);
    assert!(!batch.is_empty());
    for target in &batch {
        let one = nh_face::bake_key(
            &scene.mesh,
            &scene.skeleton,
            &scene.rig,
            &fw,
            &shape,
            &target.name,
        )
        .unwrap_or_else(|| panic!("{} 单条烘不出", target.name));
        assert_eq!(one.deltas.len(), target.deltas.len());
        for (index, (a, b)) in one.deltas.iter().zip(target.deltas.iter()).enumerate() {
            assert_eq!(
                a.position, b.position,
                "{} 顶点 {index} 位置不一致",
                target.name
            );
            assert_eq!(
                a.normal, b.normal,
                "{} 顶点 {index} 法线不一致",
                target.name
            );
        }
    }

    // 部件键不走身体域入口：它没有面骨权重，混进身体批量只会烘空。
    let part_id = "shape_part_teeth_upper_incisor_size_l";
    assert!(nh_face::bake_key(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &fw,
        &shape,
        part_id
    )
    .is_none());
    let mask: Vec<bool> = (0..scene.mesh.vertices.len()).map(|i| i < 40).collect();
    let one = nh_face::bake_part_key(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &fw,
        &shape,
        nh_face::PartTarget::Teeth,
        &mask,
        part_id,
    )
    .expect("部件键单条要能烘");
    assert_eq!(one.name, part_id);
}

/// `MORPH_PART_LEAK` 闸门：掩码外的位移必须能抓出来（不是只对着自己人打勾）。
#[test]
fn part_leak_audit_flags_escape() {
    let scene = build_scene(1.0);
    let bake = BakeOptions::default();
    let shape = ShapeFieldOptions::default();
    let fw = auto_weight_face(&scene.mesh, &scene.skeleton, &scene.rig, &bake);
    let mask: Vec<bool> = (0..scene.mesh.vertices.len()).map(|i| i < 40).collect();
    let mut targets = nh_face::bake_part_keys(
        &scene.mesh,
        &scene.skeleton,
        &scene.rig,
        &fw,
        &shape,
        nh_face::PartTarget::Teeth,
        &mask,
    );
    let masks = [(nh_face::PartTarget::Teeth, mask.as_slice())];
    assert!(
        nh_face::audit_part_leaks(&targets, &masks, 0.2).is_empty(),
        "掩码内烘焙不应报泄漏"
    );
    // 把一个掩码外顶点推 1mm：产物若把牙键错切进身体段，就是这个形状。
    targets[0].deltas[50].position = Vec3::new(0.001, 0.0, 0.0);
    let leaks = nh_face::audit_part_leaks(&targets, &masks, 0.2);
    assert_eq!(leaks.len(), 1, "掩码外 1mm 必须报一条：{leaks:?}");
    assert!((leaks[0].1 - 1.0).abs() < 1e-3, "泄漏量应报 1mm");
}
