//! `anim` 测试跨前后两半共用的构造 helper：轨道、图层场景、攻击片段。

use super::*;

use crate::anim::{AnimClip, AnimKey, AnimTrack};

/// 一条 0 → `end` 的直线轨道，用于混合树断言。
pub(super) fn line_track(index: u32, path: &str, end: Vec3) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index: index,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            AnimKey {
                time: 1.0,
                position: end,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        ],
        step: false,
    }
}

/// M1 夹具：建一个静止骨架根 `<name>_root`，再把 `name` 作为它的子节点建出来。
///
/// 返回 `(根节点 id, 骨骼 id)`，调用方把根节点写进实例的
/// [`crate::AnimInstance::root_nodes`]。
///
/// 为什么需要它：M1 之后**骨架根的采样平移恒置零**（实体才是位置来源），
/// 若夹具里骨骼自己就是根，那些「位移随片段推进」的断言会一律读成 0。
/// 把骨骼挂到静止根下面正是真实骨架的形状（髋 / 脊椎之上还有根），
/// 断言口径因此与 M1 之前逐位一致。「根平移恒置零」本身由
/// `crates/r3e-core/tests/anim_entity_drive.rs` 单独钉住。
macro_rules! rooted_bone {
    ($scene:expr, $name:expr) => {{
        let name: &str = $name;
        let root_name = format!("{name}_root");
        let root = $scene
            .spawn(ObjectDesc {
                name: root_name.clone(),
                ..Default::default()
            })
            .unwrap();
        let bone = $scene
            .spawn(ObjectDesc {
                name: name.to_string(),
                parent: Some(root_name),
                ..Default::default()
            })
            .unwrap();
        (root, bone)
    }};
}

// doc-gate 规则 2 口径：`&mut Scene` 不进任何**函数签名**的公开面（含 `pub(super)`）。
// 夹具要跨 `tests_anim_a` / `tests_anim_b` 复用，故改用宏：宏在调用点就地展开，
// 不外泄可变场景借用，也不必为此新增白名单条目。
pub(super) use rooted_bone;

/// arm（下标 1）+ leg（下标 2）；主片段 walk 把两者都推到 x=10。
///
/// M1：两根骨骼各挂一个静止根，两个根都写进 `root_nodes` —— 骨骼本身不是根，
/// 平移照旧按片段写回。
pub(super) fn layer_scene() -> (Scene, NodeId, NodeId) {
    let mut scene = Scene::new();
    let (arm_root, arm) = rooted_bone!(&mut scene, "arm");
    let (leg_root, leg) = rooted_bone!(&mut scene, "leg");

    let walk = AnimClip {
        name: "walk".to_string(),
        duration: 1.0,
        tracks: vec![
            line_track(1, "root/arm", Vec3::new(10.0, 0.0, 0.0)),
            line_track(2, "root/leg", Vec3::new(10.0, 0.0, 0.0)),
        ],
    };

    let mut inst = AnimInstance::new("demo/walk", std::sync::Arc::new(walk));
    inst.bindings = vec![
        crate::anim::AnimBinding {
            node: arm,
            node_index: 1,
            path: "root/arm".to_string(),
            track: 0,
        },
        crate::anim::AnimBinding {
            node: leg,
            node_index: 2,
            path: "root/leg".to_string(),
            track: 1,
        },
    ];
    // M1：显式声明骨架根（两个静止父节点），骨骼因此是「非根绑定」，平移照写。
    inst.root_nodes = vec![arm_root, leg_root];
    scene.add_anim_instance(inst);
    (scene, arm, leg)
}

pub(super) fn atk_clip() -> AnimClip {
    AnimClip {
        name: "atk".to_string(),
        duration: 1.0,
        tracks: vec![line_track(1, "root/arm", Vec3::new(100.0, 0.0, 0.0))],
    }
}
