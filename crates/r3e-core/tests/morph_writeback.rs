//! B2：morph 写回的两条分支（`channel.node` 直连 / AIR 的 `NO_NODE` → mesh 兜底）。
//!
//! 方案 §15.2 P3-2 的风险项要求「AIR 兜底必须继续走 mesh 分支」：AIR v2 的权重轨道
//! 没有节点下标（`air_morph.rs` 一律写 `NO_NODE`），如果写回端只认 `node`，AIR 的
//! morph 动画会**静默**停写 —— 画面只是不动了，没有任何报错。
//!
//! 仓内没有 `.air` 资产（资产不入库），所以这里按 AIR 转换后的**模型**造夹具：
//! 一条 `node = NO_NODE` 的通道 + `mesh_instances`，与 `air_morph::convert` 的产物同构。

use std::sync::Arc;

use r3e_core::anim::MorphAnimInstance;
use r3e_core::{MorphChannel, MorphClip, MorphInstance, MorphInterp, ObjectDesc, Scene, NO_NODE};

fn spawn_named(scene: &mut Scene, name: &str) -> r3e_core::NodeId {
    scene
        .spawn(ObjectDesc {
            name: name.to_string(),
            ..Default::default()
        })
        .expect("spawn 应成功")
}

fn linear_channel(node: u32, mesh: u32, values: Vec<f32>) -> MorphChannel {
    MorphChannel {
        node,
        mesh,
        times: vec![0.0, 2.0],
        values: vec![values],
        in_tangents: Vec::new(),
        out_tangents: Vec::new(),
        interp: MorphInterp::Linear,
    }
}

fn morph_instance(
    name: &str,
    channels: Vec<MorphChannel>,
    node_instances: Vec<Vec<r3e_core::NodeId>>,
    mesh_instances: Vec<Vec<r3e_core::NodeId>>,
) -> MorphAnimInstance {
    let clip = Arc::new(MorphClip {
        name: name.to_string(),
        duration: 2.0,
        channels,
    });
    MorphAnimInstance {
        name: format!("asset/{name}"),
        clip: clip.clone(),
        clips: vec![clip],
        node_instances,
        mesh_instances,
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    }
}

fn weight(scene: &Scene, node: r3e_core::NodeId) -> f32 {
    scene
        .morph_of(node)
        .and_then(|m| m.weight_of(0))
        .expect("节点应已绑定形变")
}

/// AIR 兜底：`node == NO_NODE` 的通道按 `mesh → 场景节点` 写回。
#[test]
fn air_channel_writes_through_mesh_branch() {
    let mut scene = Scene::new();
    let node = spawn_named(&mut scene, "air_mesh");
    scene.add_morph(MorphInstance::new(node, 1));
    scene.morph_anims.push(morph_instance(
        "Air",
        vec![linear_channel(NO_NODE, 0, vec![0.0, 1.0])],
        // AIR 没有节点下标：这一份必须是空的，命中它才算「按 node 直连」。
        Vec::new(),
        vec![vec![node]],
    ));

    scene.update_animations(1.0);
    let half = weight(&scene, node);
    assert!(
        (half - 0.5).abs() < 1e-6,
        "AIR 通道在 t=1（时长 2）应写 0.5，实际 {half}"
    );

    scene.update_animations(0.5);
    assert!(
        (weight(&scene, node) - 0.75).abs() < 1e-6,
        "AIR 兜底要随时间继续推进（t=1.5 / 时长 2 → 0.75），不能只写一帧"
    );
}

/// `node` 有效时**不走** mesh 分支：`mesh_instances` 指向的另一个节点必须保持 0。
///
/// 这条钉住「直连优先」：两种映射同时存在时，多写一个节点就是「权重写到别人身上」，
/// 画面上表现为另一个物件乱形变，比不写更难查。
#[test]
fn node_channel_takes_precedence_over_mesh_branch() {
    let mut scene = Scene::new();
    let direct = spawn_named(&mut scene, "direct");
    let by_mesh = spawn_named(&mut scene, "by_mesh");
    scene.add_morph(MorphInstance::new(direct, 1));
    scene.add_morph(MorphInstance::new(by_mesh, 1));
    scene.morph_anims.push(morph_instance(
        "Ptr",
        vec![linear_channel(0, 0, vec![0.0, 1.0])],
        vec![vec![direct]],
        vec![vec![by_mesh]],
    ));

    scene.update_animations(1.0);
    assert!(
        (weight(&scene, direct) - 0.5).abs() < 1e-6,
        "node 下标命中的节点必须被写"
    );
    assert_eq!(
        weight(&scene, by_mesh),
        0.0,
        "node 有效时不该再按 mesh 写第二个节点"
    );
}

/// 一个资产节点对应多个场景节点（实例化）时，每一个都要写。
///
/// 与 runtime 的装配级用例互补：这里直接把 `node_instances[0]` 填成三个节点，
/// 不经过 `spawn_asset_nodes`，防止装配流程的改动掩盖写回端的遗漏。
#[test]
fn all_instances_of_one_node_are_written() {
    let mut scene = Scene::new();
    let ids: Vec<r3e_core::NodeId> = (0..3)
        .map(|i| spawn_named(&mut scene, &format!("inst{i}")))
        .collect();
    for id in &ids {
        scene.add_morph(MorphInstance::new(*id, 1));
    }
    scene.morph_anims.push(morph_instance(
        "Inst",
        vec![linear_channel(0, 0, vec![0.0, 1.0])],
        vec![ids.clone()],
        vec![Vec::new()],
    ));

    scene.update_animations(1.0);
    for (i, id) in ids.iter().enumerate() {
        let w = weight(&scene, *id);
        assert!((w - 0.5).abs() < 1e-6, "第 {i} 个实例应被写 0.5，实际 {w}");
    }
}
