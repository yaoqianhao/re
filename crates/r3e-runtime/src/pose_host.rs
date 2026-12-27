//! 场景节点骨骼姿态查询端口（C15 当前实现）。
//!
//! 把场景里 actor 根节点之下的节点树导出为 [`PoseSnapshot`]：
//! * 骨骼 = 子孙节点的世界矩阵（动画/IK/蒙皮采样后的结果，名称取相对根路径）；
//! * 挂点 = 带 `socket:<name>` 标签的子孙节点（其世界矩阵即挂点世界矩阵）；
//! * 只读：不改场景、不推进动画、不持有可变引用。
//!
//! 调用时机约定（契约 C1）：姿态快照反映**最近一次**
//! `Scene::update_animations` + `Scene::update_world_transforms` 的结果；脚本在
//! `on_update` 里触发骨骼接触时读到的是上一帧姿态，最多延后 1 帧，这是允许且确定的。
//!
//! 未来物理模拟只需另实现 [`SkeletonPosePort`]（快照 `source = PoseSource::Physics`），
//! 运动模板与战斗判定不需要改代码。

use std::cell::RefCell;
use std::rc::Rc;

use glam::Mat4;
use r3e_core::{
    BonePose, PosePortCaps, PoseSnapshot, PoseSource, Scene, SkeletonPosePort, SocketPose,
};
use r3e_doc::Document;

/// 场景节点姿态端口：按 actor 名（= 场景节点名）查根，导出其下节点树。
pub struct ScenePosePort {
    doc: Rc<RefCell<Document>>,
}

impl ScenePosePort {
    pub fn new(doc: Rc<RefCell<Document>>) -> Self {
        Self { doc }
    }

    /// 从只读场景构造快照（纯函数，便于单测）。
    pub fn snapshot_from_scene(scene: &Scene, actor: &str) -> Option<PoseSnapshot> {
        let root = scene.find(actor)?;
        let root_world = root.world;
        let prefix = format!("{actor}/");
        let mut bones: Vec<BonePose> = Vec::new();
        let mut sockets: Vec<SocketPose> = Vec::new();
        let mut seen_bones: Vec<String> = Vec::new();
        let mut seen_sockets: Vec<String> = Vec::new();
        let mut stack: Vec<(u64, usize)> = Vec::new();
        // 根的直接子节点：父骨骼下标 None（用 usize::MAX 作哨兵）。
        for &child in root.children.iter().rev() {
            stack.push((child, usize::MAX));
        }
        let mut steps = 0usize;
        while let Some((id, parent_bone)) = stack.pop() {
            steps += 1;
            if steps > 4096 {
                break;
            }
            let Some(node) = scene.get(id) else {
                continue;
            };
            let rel = node
                .name
                .strip_prefix(&prefix)
                .unwrap_or(node.name.as_str())
                .to_string();
            let socket_name = node.tags.iter().find_map(|t| {
                t.strip_prefix("socket:")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
            let mut next_parent = if parent_bone == usize::MAX {
                None
            } else {
                Some(parent_bone)
            };
            if let Some(sname) = socket_name {
                let unique = unique_name(sname, &mut seen_sockets);
                sockets.push(SocketPose {
                    name: unique,
                    world: node.world,
                });
            } else if !rel.is_empty() {
                let unique = unique_name(&rel, &mut seen_bones);
                let short = unique.rsplit('/').next().unwrap_or(&unique).to_string();
                let idx = bones.len();
                bones.push(BonePose {
                    name: unique,
                    short_name: short,
                    world: node.world,
                    parent: next_parent,
                });
                next_parent = Some(idx);
            }
            for &child in node.children.iter().rev() {
                stack.push((child, next_parent.unwrap_or(usize::MAX)));
            }
        }
        sockets.sort_by(|a, b| a.name.cmp(&b.name));
        Some(PoseSnapshot {
            actor: actor.to_string(),
            source: PoseSource::SceneNodes,
            root_world,
            bones,
            sockets,
            frame: 0,
        })
    }
}

fn unique_name(raw: &str, seen: &mut Vec<String>) -> String {
    if !seen.iter().any(|x| x == raw) {
        seen.push(raw.to_string());
        return raw.to_string();
    }
    let mut n = 2usize;
    loop {
        let cand = format!("{raw}#{n}");
        if !seen.iter().any(|x| x == &cand) {
            seen.push(cand.clone());
            return cand;
        }
        n += 1;
    }
}

impl SkeletonPosePort for ScenePosePort {
    fn pose_caps(&self) -> PosePortCaps {
        PosePortCaps::FULL
    }

    fn pose_snapshot(&self, actor: &str) -> Option<PoseSnapshot> {
        let doc = self.doc.borrow();
        Self::snapshot_from_scene(doc.as_scene(), actor)
    }

    fn bone_world(&self, actor: &str, bone: &str) -> Option<Mat4> {
        self.pose_snapshot(actor)?.bone_world(bone)
    }

    fn socket_world(&self, actor: &str, socket: &str) -> Option<Mat4> {
        self.pose_snapshot(actor)?.socket_world(socket)
    }

    fn pose_actors(&self) -> Vec<String> {
        let doc = self.doc.borrow();
        let scene = doc.as_scene();
        let mut names: Vec<String> = scene
            .iter()
            .filter(|n| !n.children.is_empty())
            .map(|n| n.name.clone())
            .collect();
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use r3e_core::Scene;

    fn scene_with_skeleton() -> Rc<RefCell<Document>> {
        let mut scene = Scene::new();
        // 根 → pelvis → spine_01 / head；head 节点带 socket:hat 标签。
        let root = scene
            .spawn(r3e_core::ObjectDesc {
                name: "hero".into(),
                position: Some([1.0, 0.0, 0.0]),
                ..Default::default()
            })
            .unwrap();
        let pelvis = scene
            .spawn(r3e_core::ObjectDesc {
                name: "hero/root/pelvis".into(),
                parent: Some("hero".into()),
                position: Some([0.0, 1.0, 0.0]),
                ..Default::default()
            })
            .unwrap();
        let spine = scene
            .spawn(r3e_core::ObjectDesc {
                name: "hero/root/pelvis/spine_01".into(),
                parent: Some("hero/root/pelvis".into()),
                position: Some([0.0, 0.5, 0.0]),
                ..Default::default()
            })
            .unwrap();
        let head = scene
            .spawn(r3e_core::ObjectDesc {
                name: "hero/root/pelvis/head".into(),
                parent: Some("hero/root/pelvis".into()),
                position: Some([0.0, 0.8, 0.0]),
                ..Default::default()
            })
            .unwrap();
        let socket = scene
            .spawn(r3e_core::ObjectDesc {
                name: "hero/socket_hat".into(),
                parent: Some("hero/root/pelvis/head".into()),
                position: Some([0.0, 0.25, 0.0]),
                ..Default::default()
            })
            .unwrap();
        let _ = (root, spine, head);
        scene.get_mut(socket).unwrap().tags = vec!["socket:hat".into()];
        let _ = pelvis;
        scene.update_world_transforms();
        Rc::new(RefCell::new(Document::new(scene)))
    }

    #[test]
    fn snapshot_exports_hierarchy_world_positions_and_socket() {
        let doc = scene_with_skeleton();
        let port = ScenePosePort::new(doc);
        let snap = port.pose_snapshot("hero").expect("actor exists");
        assert_eq!(snap.source, PoseSource::SceneNodes);
        assert_eq!(
            snap.bones.len(),
            3,
            "root/pelvis/spine_01/head 中的骨骼节点"
        );
        let pelvis = snap.bone("root/pelvis").expect("pelvis");
        assert!((pelvis.position() - Vec3::new(1.0, 1.0, 0.0)).length() < 1e-6);
        let head = snap.bone("head").expect("short name head");
        assert!((head.position() - Vec3::new(1.0, 1.8, 0.0)).length() < 1e-6);
        assert!(
            (port
                .bone_world("hero", "spine_01")
                .unwrap()
                .w_axis
                .truncate()
                - Vec3::new(1.0, 1.5, 0.0))
            .length()
                < 1e-6
        );
        assert!(
            (port.bone_position("hero", "root/pelvis/head").unwrap() - Vec3::new(1.0, 1.8, 0.0))
                .length()
                < 1e-6
        );
        let hat = snap.socket("hat").expect("socket:hat");
        assert!((hat.position() - Vec3::new(1.0, 2.05, 0.0)).length() < 1e-6);
        assert!(snap.bone("socket_hat").is_none(), "挂点不混入骨骼列表");
        assert_eq!(port.pose_caps(), PosePortCaps::FULL);
    }

    #[test]
    fn snapshot_reflects_node_transform_update() {
        let doc = scene_with_skeleton();
        let port = ScenePosePort::new(doc.clone());
        assert!((port.bone_position("hero", "head").unwrap().x - 1.0).abs() < 1e-6);
        doc.borrow_mut().write(|s| {
            if let Some(n) = s.find_mut("hero") {
                n.transform.position.x = 5.0;
            }
            s.update_world_transforms();
        });
        let head = port.bone_position("hero", "head").unwrap();
        assert!((head.x - 5.0).abs() < 1e-6, "端口读取最新场景世界矩阵");
    }

    #[test]
    fn missing_actor_returns_none_and_empty_player() {
        let doc = scene_with_skeleton();
        let port = ScenePosePort::new(doc);
        assert!(port.pose_snapshot("nobody").is_none());
        assert!(port.bone_world("nobody", "head").is_none());
        let actors = port.pose_actors();
        assert!(actors.contains(&"hero".to_string()));
    }

    #[test]
    fn plain_node_yields_empty_skeleton_snapshot() {
        let doc = scene_with_skeleton();
        let port = ScenePosePort::new(doc);
        let snap = port.pose_snapshot("hero").unwrap();
        assert!(snap
            .bones
            .iter()
            .all(|b| b.parent.is_none() || b.parent.unwrap() < snap.bones.len()));
        // 仅查根节点叶子：没有子节点时 bones 为空但快照有效。
        doc_write_add_leaf(&port);
        let snap = port.pose_snapshot("lonely").expect("root exists");
        assert!(snap.bones.is_empty());
        assert!(snap.sockets.is_empty());
    }

    fn doc_write_add_leaf(port: &ScenePosePort) {
        port.doc.borrow_mut().write(|s| {
            s.spawn(r3e_core::ObjectDesc {
                name: "lonely".into(),
                ..Default::default()
            })
            .unwrap();
        });
    }
}
