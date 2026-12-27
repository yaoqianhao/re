//! 骨骼姿态查询端口（C15）。
//!
//! # 定位
//!
//! 动作运动模板、角色求解、未来的攻击/受击判定都需要「某个 actor 当前帧的骨骼 /
//! 挂点在哪」这一只读事实，但都不应该认识资产格式（AIR/FBX）、场景节点或动画实例。
//! 本模块只声明**纯数据快照**与只读 trait [`SkeletonPosePort`]：
//!
//! * 当前实现：`r3e-runtime::ScenePosePort` 从场景节点世界矩阵导出快照（关键帧、
//!   动画层、IK 采样后的结果）；
//! * 未来实现：骨骼约束求解器（[`PoseSource::Constraints`]）或物理模拟（[`PoseSource::Physics`]）
//!   可以提供同一份快照，调用方无需改动。
//!
//! # 确定性约定（骨骼接触 / 未来物理模拟共用）
//!
//! 1. 端口只读；每次调用返回完整快照，内部不得推进模拟时钟或有隐藏状态。
//! 2. 快照中的世界矩阵由调用方按固定步长采样；同一 `(pose, dt, port 应答)` 必须产出
//!    相同结果。
//! 3. `source == PoseSource::Physics` 表示姿态由物理模拟驱动：运动模板只报告骨骼接触，
//!    不直接推根（避免与物理解算器互相覆盖）；未来物理冲量由物理宿主消费接触事件。
//! 4. `frame` 用于对齐姿态来源（0 = 未提供）；未来固定步长物理/回放可用它判定姿态是否陈旧。
//!
//! # 边界
//!
//! 本文件不依赖 `r3e-asset` / `r3e-render` / `r3e-physics`，也不暴露场景节点句柄的具体
//! 容器类型——上层只看到名字与世界矩阵。骨骼接触的物理查询仍走既有
//! `r3e_physics::port::PhysicsQueryPort`，两个端口各自单一职责。

use glam::{Mat4, Quat, Vec3};

/// 骨骼姿态来源（供调用方判断可否回写根/发起运动学修正，以及诊断显示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PoseSource {
    /// 场景节点/关键帧/动画层/IK 采样结果（当前运行时实现）。
    #[default]
    SceneNodes,
    /// 骨骼约束 / 程序化姿态求解器（未来 C15 路线）。
    Constraints,
    /// 物理模拟（布娃娃 / 物理骨 / 动力学求解，未来）。
    Physics,
}

impl PoseSource {
    /// 稳定文本名（日志 / DTO / 测试断言用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SceneNodes => "scene_nodes",
            Self::Constraints => "constraints",
            Self::Physics => "physics",
        }
    }

    /// 是否由物理模拟驱动（运动模板不应再直接推根）。
    pub fn is_physics(self) -> bool {
        matches!(self, Self::Physics)
    }
}

/// 单根骨骼的姿态（世界空间）。
#[derive(Debug, Clone, PartialEq)]
pub struct BonePose {
    /// 相对 actor 根的路径名（如 `root/pelvis/spine_01`，与场景节点层级同源）。
    pub name: String,
    /// 末段短名（如 `spine_01`）；在快照内唯一时允许按短名查询。
    pub short_name: String,
    /// 世界矩阵（含 actor 根变换；骨骼局部空间原点 = 关节位置）。
    pub world: Mat4,
    /// 父骨骼在快照 `bones` 中的下标；根下第一层为 `None`。
    pub parent: Option<usize>,
}

impl BonePose {
    /// 骨骼世界位置（矩阵平移列）。
    pub fn position(&self) -> Vec3 {
        self.world.w_axis.truncate()
    }

    /// 骨骼世界旋转。
    pub fn rotation(&self) -> Quat {
        Quat::from_mat4(&self.world)
    }

    /// 将骨骼局部点变换到世界空间。
    pub fn transform_point(&self, local: Vec3) -> Vec3 {
        self.world.transform_point3(local)
    }

    /// 将骨骼局部向量变换到世界空间（忽略平移）。
    pub fn transform_vector(&self, local: Vec3) -> Vec3 {
        self.world.transform_vector3(local)
    }
}

/// 挂点姿态：由节点标签 `socket:<name>` 标记的命名挂点（世界矩阵）。
#[derive(Debug, Clone, PartialEq)]
pub struct SocketPose {
    /// 挂点名（去掉 `socket:` 前缀）。
    pub name: String,
    /// 世界矩阵（节点世界变换，可含独立偏移/旋转）。
    pub world: Mat4,
}

impl SocketPose {
    pub fn position(&self) -> Vec3 {
        self.world.w_axis.truncate()
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_mat4(&self.world)
    }
}

/// 一次姿态查询的完整只读快照（确定性、可缓存；不含任何可变句柄）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PoseSnapshot {
    /// actor 标识（与运动模板绑定名一致；如场景节点名）。
    pub actor: String,
    /// 姿态来源。
    pub source: PoseSource,
    /// actor 根节点世界矩阵。
    pub root_world: Mat4,
    /// 骨骼列表（按场景层级顺序；名字唯一）。
    pub bones: Vec<BonePose>,
    /// 挂点列表（按名字升序）。
    pub sockets: Vec<SocketPose>,
    /// 姿态帧号（0 = 未提供；未来固定步长物理/回放用于陈旧判定）。
    pub frame: u64,
}

impl PoseSnapshot {
    /// 空快照（actor 存在但没有骨骼/挂点）。
    pub fn empty(actor: impl Into<String>, source: PoseSource) -> Self {
        Self {
            actor: actor.into(),
            source,
            root_world: Mat4::IDENTITY,
            bones: Vec::new(),
            sockets: Vec::new(),
            frame: 0,
        }
    }

    /// 按名字查骨骼：先精确匹配相对路径，再匹配唯一短名；多义/缺失返回 `None`。
    pub fn bone(&self, name: &str) -> Option<&BonePose> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if let Some(b) = self.bones.iter().find(|b| b.name == name) {
            return Some(b);
        }
        let mut matches = self
            .bones
            .iter()
            .filter(|b| b.short_name == name || short_suffix(&b.name, name));
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(first)
    }

    /// 按名字查骨骼世界矩阵。
    pub fn bone_world(&self, name: &str) -> Option<Mat4> {
        self.bone(name).map(|b| b.world)
    }

    /// 按名字查骨骼世界位置。
    pub fn bone_position(&self, name: &str) -> Option<Vec3> {
        self.bone(name).map(|b| b.position())
    }

    /// 查找挂点（精确名）。
    pub fn socket(&self, name: &str) -> Option<&SocketPose> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        self.sockets.iter().find(|s| s.name == name)
    }

    /// 查找挂点世界矩阵。
    pub fn socket_world(&self, name: &str) -> Option<Mat4> {
        self.socket(name).map(|s| s.world)
    }

    /// 查找挂点世界位置。
    pub fn socket_position(&self, name: &str) -> Option<Vec3> {
        self.socket(name).map(|s| s.position())
    }

    /// 是否由物理模拟驱动姿态。
    pub fn is_physics_backed(&self) -> bool {
        self.source.is_physics()
    }
}

fn short_suffix(full: &str, name: &str) -> bool {
    full.len() > name.len()
        && full.ends_with(name)
        && full.as_bytes()[full.len() - name.len() - 1] == b'/'
}

/// 端口能力申报。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PosePortCaps {
    /// 提供骨骼世界矩阵。
    pub bones: bool,
    /// 提供命名挂点。
    pub sockets: bool,
    /// 具有物理来源身份（快照 `source` 可标记 Physics）。
    pub physics_source: bool,
}

impl PosePortCaps {
    /// 什么也没有。
    pub const NONE: Self = Self {
        bones: false,
        sockets: false,
        physics_source: false,
    };

    /// 完整姿态端口（骨骼 + 挂点）。
    pub const FULL: Self = Self {
        bones: true,
        sockets: true,
        physics_source: false,
    };
}

/// 骨骼姿态查询端口（对象安全、只读）。
///
/// 上层（`r3e-action-motion` 骨骼接触、未来 `r3e-combat` 的 Hitbox/Hurtbox 挂点、
/// 挂点特效/音频）只依赖本 trait；装配层注入具体实现。
pub trait SkeletonPosePort {
    /// 如实申报能力。
    fn pose_caps(&self) -> PosePortCaps {
        PosePortCaps::NONE
    }

    /// 查询某 actor 的当前姿态快照；actor 不存在时返回 `None`。
    fn pose_snapshot(&self, actor: &str) -> Option<PoseSnapshot>;

    /// 便捷查询：骨骼世界矩阵。
    fn bone_world(&self, actor: &str, bone: &str) -> Option<Mat4> {
        self.pose_snapshot(actor)?.bone_world(bone)
    }

    /// 便捷查询：骨骼世界位置。
    fn bone_position(&self, actor: &str, bone: &str) -> Option<Vec3> {
        self.pose_snapshot(actor)?.bone_position(bone)
    }

    /// 便捷查询：挂点世界矩阵。
    fn socket_world(&self, actor: &str, socket: &str) -> Option<Mat4> {
        self.pose_snapshot(actor)?.socket_world(socket)
    }

    /// 可查询的 actor 名列表（按名字升序；默认空 = 未实现枚举）。
    fn pose_actors(&self) -> Vec<String> {
        Vec::new()
    }
}

/// 空实现：未注入时全部查询返回 `None` / 空，不 panic。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullPosePort;

impl SkeletonPosePort for NullPosePort {
    fn pose_snapshot(&self, _actor: &str) -> Option<PoseSnapshot> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(name: &str, short: &str, x: f32) -> BonePose {
        BonePose {
            name: name.to_string(),
            short_name: short.to_string(),
            world: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
            parent: None,
        }
    }

    #[test]
    fn snapshot_resolves_exact_short_and_suffix_uniquely() {
        let mut snap = PoseSnapshot::empty("hero", PoseSource::SceneNodes);
        snap.bones
            .push(bone("root/pelvis/spine_01", "spine_01", 1.0));
        snap.bones.push(bone("root/pelvis/head", "head", 2.0));
        assert_eq!(
            snap.bone_position("root/pelvis/head"),
            Some(Vec3::new(2.0, 0.0, 0.0))
        );
        assert_eq!(snap.bone_position("head"), Some(Vec3::new(2.0, 0.0, 0.0)));
        assert_eq!(
            snap.bone_position("spine_01"),
            Some(Vec3::new(1.0, 0.0, 0.0))
        );
        assert_eq!(
            snap.bone_position("root/pelvis/head"),
            Some(Vec3::new(2.0, 0.0, 0.0))
        );
        assert!(snap.bone("pelvis").is_none());
        assert!(snap.bone_position("missing").is_none());
        assert!(snap.bone_position("").is_none());
    }

    #[test]
    fn ambiguous_short_name_is_rejected() {
        let mut snap = PoseSnapshot::empty("hero", PoseSource::SceneNodes);
        snap.bones.push(bone("root/l_arm/hand", "hand", 1.0));
        snap.bones.push(bone("root/r_arm/hand", "hand", 2.0));
        assert!(snap.bone("hand").is_none(), "短名多义必须不猜");
        assert_eq!(
            snap.bone_position("l_arm/hand"),
            Some(Vec3::new(1.0, 0.0, 0.0))
        );
        // 精确路径仍可用
        assert_eq!(
            snap.bone_position("root/r_arm/hand"),
            Some(Vec3::new(2.0, 0.0, 0.0))
        );
    }

    #[test]
    fn socket_and_physics_source_helpers() {
        let mut snap = PoseSnapshot::empty("hero", PoseSource::Physics);
        snap.sockets.push(SocketPose {
            name: "weapon_tip".into(),
            world: Mat4::from_translation(Vec3::new(0.0, 1.5, 2.0)),
        });
        assert_eq!(
            snap.socket_position("weapon_tip"),
            Some(Vec3::new(0.0, 1.5, 2.0))
        );
        assert!(snap.socket_world("nope").is_none());
        assert!(snap.is_physics_backed());
        assert_eq!(snap.source.as_str(), "physics");
    }

    #[test]
    fn null_port_returns_empty() {
        let port = NullPosePort;
        assert!(!port.pose_caps().bones);
        assert!(port.pose_snapshot("hero").is_none());
        assert!(port.bone_world("hero", "head").is_none());
        assert!(port.pose_actors().is_empty());
    }
}
