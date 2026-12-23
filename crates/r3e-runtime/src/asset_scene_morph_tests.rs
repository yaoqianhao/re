//! B1 / B2 的装配层判据（方案 §15.2 P3-1 / P3-2 / P3-3）。
//!
//! 拆成独立文件：`asset_scene_morph.rs` 只放登记逻辑，判据用合成资产写在这里，
//! 不依赖任何外部资产（D5=A：`assets/Animation/` 不入仓，CI 上没有真文件）。
//!
//! 三条判据各自能独立红：
//!
//! 1. **B1**：weights-only 资产一条实例 + 可切换片段表，`set_morph_clip` 之后权重按
//!    片段变化、`stop_anim` 之后冻结（全部在脚本可调的方法上，不靠像素/GIF）；
//! 2. **B2 直连**：实例化资产（`EXT_mesh_gpu_instancing`）的**每个**场景节点都被同一条
//!    权重动画驱动；1:1 资产 60 帧写回与旧的「mesh → 拍平序第 N 个节点」逐位相等；
//! 3. **空名语义**：空名只解析第一个节点动画实例，不回落 morph（避免「有动画」与
//!    「只有 morph」两类资产在同一次调用上作用到不同种类的对象）。

use r3e_asset::{AssetEntry, AssetLibrary, MeshAsset, NodeAsset};
use r3e_core::{
    AnimDecl, MeshRef, MorphChannel, MorphClip, MorphInterp, MorphSet, MorphTarget, NodeId, Scene,
};

use crate::app::AssetSpec;
use crate::asset_scene::spawn_asset_nodes;
use crate::asset_scene_morph::register;
use crate::asset_scene_tests::synthetic_quadruped;

const PATH: &str = "models/two_clips.gltf";

fn node(index: u32, name: &str, mesh: Option<u32>) -> NodeAsset {
    NodeAsset {
        index,
        name: name.to_string(),
        path: name.to_string(),
        parent: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh,
        visible: true,
    }
}

/// 带 `targets` 个形变形状的最小网格（顶点数固定 3，形状增量长度与之对齐）。
fn mesh_with_targets(name: &str, targets: usize) -> MeshAsset {
    let positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let shapes = (0..targets)
        .map(|i| MorphTarget::new(format!("t{i}"), vec![[0.0, 0.1, 0.0]; 3]))
        .collect();
    MeshAsset {
        name: name.to_string(),
        node_path: name.to_string(),
        positions: positions.clone(),
        normals: vec![[0.0, 0.0, 1.0]; 3],
        uvs: vec![[0.0, 0.0]; 3],
        uvs1: Vec::new(),
        colors: Vec::new(),
        indices: vec![0, 1, 2],
        primitive_mode: 4,
        has_explicit_normals: true,
        instance_trs: Vec::new(),
        material_parts: Vec::new(),
        aabb_min: [0.0, 0.0, 0.0],
        aabb_max: [1.0, 1.0, 0.0],
        node_local_matrix: r3e_core::Mat4::IDENTITY.to_cols_array_2d(),
        source_path: "synthetic.gltf".to_string(),
        joints: Vec::new(),
        weights: Vec::new(),
        skin: None,
        morph: MorphSet::new(shapes),
        morph_weights: Vec::new(),
        morph_frame_aabb: None,
        source_vertex_count: 3,
        source_face_count: 1,
        source_triangle_count: 1,
    }
}

/// 一条线性权重通道：`values[target]` 与 `times` 等长。
fn channel(node: u32, mesh: u32, times: Vec<f32>, values: Vec<Vec<f32>>) -> MorphChannel {
    MorphChannel {
        node,
        mesh,
        times,
        values,
        in_tangents: Vec::new(),
        out_tangents: Vec::new(),
        interp: MorphInterp::Linear,
    }
}

fn clip(name: &str, duration: f32, channels: Vec<MorphChannel>) -> MorphClip {
    MorphClip {
        name: name.to_string(),
        duration,
        channels,
    }
}

/// 合成一个只带权重片段的资产（`animations` 为空 = weights-only）。
fn weights_only_asset(
    meshes: Vec<MeshAsset>,
    nodes: Vec<NodeAsset>,
    clips: Vec<MorphClip>,
) -> AssetEntry {
    let mut entry = synthetic_quadruped(PATH);
    entry.animations.clear();
    entry.meshes = meshes;
    entry.nodes = nodes;
    entry.morph_animations = clips;
    entry
}

fn spawn(entry: AssetEntry, anim: Option<AnimDecl>) -> (Scene, Vec<NodeId>) {
    let mut library = AssetLibrary::new();
    library.insert(entry);
    let mut scene = Scene::new();
    let mut out: Vec<NodeId> = Vec::new();
    let spec = AssetSpec {
        path: std::path::PathBuf::from(PATH),
        position: None,
        rotation: None,
        scale: None,
        spawn: true,
        anim,
    };
    spawn_asset_nodes(&mut scene, &library, &[spec], &mut out, false);
    // 生产路径在 `app_init` 里做这件事（`attach_morph_bindings`）；这里直接给每个网格
    // 绑 2 个形状，覆盖测试只关心「权重写到了哪个节点」。
    let bound = crate::asset_scene::attach_morph_bindings_defaults(
        &mut scene,
        |mesh| match mesh {
            MeshRef::Asset { .. } => Some(2),
            _ => None,
        },
        |_| None,
    );
    assert_eq!(bound, out.len(), "每个网格节点都应绑上形变");
    (scene, out)
}

fn weight(scene: &Scene, node: NodeId, target: usize) -> f32 {
    scene
        .morph_of(node)
        .and_then(|m| m.weight_of(target))
        .expect("该节点应已绑定形变")
}

/// B1：weights-only 资产的片段表可见、可切，切完权重按片段变化。
#[test]
fn weights_only_asset_exposes_switchable_clips() {
    let entry = weights_only_asset(
        vec![mesh_with_targets("M", 2)],
        vec![node(0, "M", Some(0))],
        vec![
            // A：target0 0→1、target1 恒 0；B：target0 1→0、target1 0→1。
            clip(
                "A",
                2.0,
                vec![channel(
                    0,
                    0,
                    vec![0.0, 2.0],
                    vec![vec![0.0, 1.0], vec![0.0, 0.0]],
                )],
            ),
            clip(
                "B",
                2.0,
                vec![channel(
                    0,
                    0,
                    vec![0.0, 2.0],
                    vec![vec![1.0, 0.0], vec![0.0, 1.0]],
                )],
            ),
        ],
    );
    let (mut scene, out) = spawn(entry, None);
    let mesh_node = out[0];

    assert!(
        scene.animations.is_empty(),
        "前提：weights-only 资产没有节点 TRS 动画"
    );
    assert_eq!(
        scene.morph_anims.len(),
        1,
        "一个资产前缀只登记一条 morph 实例（多片段进可切换表）"
    );
    let inst = scene.morph_anims[0].name.clone();
    assert_eq!(inst, "two_clips/A", "默认片段 = 第一条非空片段");
    assert_eq!(
        scene.morph_clip_names("two_clips"),
        vec!["A".to_string(), "B".to_string()],
        "morph_clips 要列出该资产全部权重片段"
    );
    assert!(
        scene.anim_names().iter().any(|n| n == &inst),
        "anims() 必须看得见 morph 实例，否则脚本无从下手"
    );

    // 切片段：大小写不敏感，时间归零（B 在 t=0 是 1.0）。
    assert!(scene.set_morph_clip(&inst, "b"));
    assert_eq!(scene.anim_clip_name(&inst), "B");
    scene.update_animations(0.0);
    assert_eq!(weight(&scene, mesh_node, 0), 1.0);
    assert_eq!(weight(&scene, mesh_node, 1), 0.0);

    // 切回 A：同一时刻取到的是另一条片段的值（0.0）—— 这就是「按片段变化」。
    assert!(scene.set_morph_clip(&inst, "A"));
    scene.update_animations(0.0);
    assert_eq!(weight(&scene, mesh_node, 0), 0.0);

    // 不存在的片段名：拒绝，且不改当前片段。
    assert!(!scene.set_morph_clip(&inst, "没有这条"));
    assert_eq!(scene.anim_clip_name(&inst), "A");

    // weights-only 资产不能走 set_anim_clip（它经 anim_instance 解析，恒 false）。
    assert!(!scene.set_anim_clip(&inst, "B"));
}

/// B1：`stop_anim` 之后权重冻结、`play_anim` 之后继续推进。
#[test]
fn stop_anim_freezes_morph_weights() {
    let entry = weights_only_asset(
        vec![mesh_with_targets("M", 1)],
        vec![node(0, "M", Some(0))],
        vec![clip(
            "A",
            2.0,
            vec![channel(0, 0, vec![0.0, 2.0], vec![vec![0.0, 1.0]])],
        )],
    );
    let (mut scene, out) = spawn(entry, None);
    let inst = scene.morph_anims[0].name.clone();
    let mesh_node = out[0];

    scene.update_animations(0.5);
    let frozen = weight(&scene, mesh_node, 0);
    assert!(
        (frozen - 0.25).abs() < 1e-6,
        "t=0.5 时权重应为 0.25，实际 {frozen}"
    );

    assert!(scene.stop_anim(&inst), "stop_anim 必须命中 morph 实例");
    assert!(!scene.anim_playing(&inst));
    for _ in 0..10 {
        scene.update_animations(0.1);
    }
    assert_eq!(
        weight(&scene, mesh_node, 0),
        frozen,
        "暂停后权重必须冻结（不再推进时间），否则「停」没有任何意义"
    );

    assert!(scene.play_anim(&inst));
    scene.update_animations(0.1);
    assert!(weight(&scene, mesh_node, 0) > frozen, "恢复播放后继续推进");
}

/// B1：空名只解析节点动画实例 —— 不回落 morph。
///
/// 这条钉的是「同一句 `play_anim("")` 在两类资产上作用到不同种类对象」的分叉：
/// 只有 morph 的场景里空名必须**什么也不做**，而不是去操作权重实例。
#[test]
fn empty_name_never_resolves_to_morph() {
    let entry = weights_only_asset(
        vec![mesh_with_targets("M", 1)],
        vec![node(0, "M", Some(0))],
        vec![clip(
            "A",
            2.0,
            vec![channel(0, 0, vec![0.0, 2.0], vec![vec![0.0, 1.0]])],
        )],
    );
    let (mut scene, _out) = spawn(entry, None);
    assert!(
        !scene.play_anim("") && !scene.stop_anim(""),
        "只有 morph 的场景里，空名不该命中任何实例"
    );
    assert!(scene.morph_anims[0].playing, "权重实例也不该被空名改状态");
    assert!(!scene.anim_playing(""));
}

/// B2（P3-3）：实例化资产的**每个**场景节点都被同一条权重动画驱动。
///
/// 旧实现按「mesh 下标 → 拍平序第 N 个节点」取节点，3 个实例只驱动第 1 个；
/// 这条用例在旧的 `mesh_nodes_by_index` 上必红。
#[test]
fn every_instanced_node_is_driven() {
    let mut mesh = mesh_with_targets("IM", 1);
    mesh.instance_trs = vec![
        ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
        ([2.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
        ([4.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
    ];
    let entry = weights_only_asset(
        vec![mesh],
        vec![node(0, "IM", Some(0))],
        vec![clip(
            "Wide",
            1.0,
            vec![channel(0, 0, vec![0.0, 1.0], vec![vec![0.0, 1.0]])],
        )],
    );
    let (mut scene, out) = spawn(entry, None);
    assert_eq!(out.len(), 3, "前提：三个实例各一个场景节点");
    assert_eq!(scene.morphs.len(), 3, "前提：三个节点各一条形变绑定");

    scene.update_animations(0.5);
    for (i, node) in out.iter().enumerate() {
        let w = weight(&scene, *node, 0);
        assert!(
            (w - 0.5).abs() < 1e-5,
            "第 {i} 个实例的权重应为 0.5，实际 {w}（旧实现只驱动第 1 个）"
        );
    }
}

/// B2（P3-2a）：1:1 资产 60 帧写回与旧的「mesh → 节点」映射**逐位相等**。
///
/// 参考实现就是旧算法：`sample_all` 给 `(mesh, target, weight)`，节点取「拍平序第
/// `mesh` 个」（每 mesh 恰好一个节点时两者等价）。逐位比较 `to_bits`，因此这条
/// 用例对「换了一套采样顺序」也是敏感的。
#[test]
fn node_writeback_is_bit_identical_to_mesh_mapping() {
    let entry = weights_only_asset(
        vec![mesh_with_targets("A", 2), mesh_with_targets("B", 2)],
        vec![node(0, "A", Some(0)), node(1, "B", Some(1))],
        vec![clip(
            "Mix",
            1.5,
            vec![
                channel(
                    0,
                    0,
                    vec![0.0, 0.7, 1.5],
                    vec![vec![0.0, 0.6, 0.2], vec![0.3, 0.0, 1.0]],
                ),
                channel(1, 1, vec![0.0, 1.5], vec![vec![1.0, 0.0], vec![0.0, 0.9]]),
            ],
        )],
    );
    let (mut scene, out) = spawn(entry, None);
    assert_eq!(out.len(), 2, "前提：两个网格各一个节点");
    let clip = scene.morph_anims[0].clip.clone();

    let mut time = 0.0f32;
    for frame in 0..60 {
        scene.update_animations(1.0 / 60.0);
        time = (time + 1.0 / 60.0).rem_euclid(clip.duration.max(1e-4));
        // 旧算法参考值：mesh 下标直接索引拍平序（1:1 资产下二者同序）。
        let mut want = [[f32::NAN; 2]; 2];
        for (mesh, target, value) in clip.sample_all(time) {
            want[mesh as usize][target as usize] = value;
        }
        for (mesh, node) in out.iter().enumerate() {
            for (target, expect) in want[mesh].iter().enumerate() {
                let got = weight(&scene, *node, target).to_bits();
                assert_eq!(
                    got,
                    expect.to_bits(),
                    "第 {frame} 帧 mesh {mesh} target {target} 写回不一致（to_bits）"
                );
            }
        }
    }
}

/// B2：`register` 自身只登记一条实例，且片段表覆盖全部非空片段。
///
/// 与上面的装配级用例分开：这条不经过 `spawn_asset_nodes`，防止「装配流程改了」
/// 掩盖「登记口径改了」。
#[test]
fn register_keeps_one_instance_with_all_clips() {
    let entry = weights_only_asset(
        vec![mesh_with_targets("M", 1)],
        vec![node(0, "M", Some(0))],
        vec![
            clip(
                "One",
                1.0,
                vec![channel(0, 0, vec![0.0, 1.0], vec![vec![0.0, 1.0]])],
            ),
            clip(
                "Two",
                2.0,
                vec![channel(0, 0, vec![0.0, 2.0], vec![vec![1.0, 0.0]])],
            ),
        ],
    );
    let mut anims = Vec::new();
    let decl = AnimDecl {
        clip: Some("Two".to_string()),
        ..AnimDecl::default()
    };
    register(&mut anims, "prefix", &entry, &[vec![7]], &[vec![7]], &decl);
    assert_eq!(anims.len(), 1);
    assert_eq!(anims[0].name, "prefix/Two", "声明里的 clip 决定默认片段");
    assert_eq!(anims[0].clips.len(), 2, "可切换表带全部片段");
    assert_eq!(anims[0].clip.duration, 2.0);
    assert_eq!(anims[0].node_instances, vec![vec![7]]);
    assert_eq!(anims[0].mesh_instances, vec![vec![7]]);

    // 空名声明：取第一条。
    let mut anims = Vec::new();
    register(&mut anims, "prefix", &entry, &[], &[], &AnimDecl::default());
    assert_eq!(anims[0].name, "prefix/One");
}
