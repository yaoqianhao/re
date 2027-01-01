//! 物理后端契约：`PhysicsBackend` trait + 能力位构造 + 跨后端共用的择优规则。
//!
//! 后端实现（`rapier_backend` / `null_backend`）只实现这里的 trait，不反向依赖门面。

use super::*;

use crate::heightfield::HeightField;
use r3e_core::JointDesc;

impl BackendCaps {
    /// 什么都不做（`null` 后端）。
    pub const NONE: Self = Self {
        body_body_contacts: false,
        rotational_dynamics: false,
        joints: false,
        ccd: false,
        collision_events: false,
        raycast: false,
        overlap: false,
        shape_cast: false,
    };

    /// 内置后端：只有「刚体 vs 地面」这一条接触规则，无旋转、无事件、无 CCD，
    /// 但查询（射线 / 重叠）用解析法真实可查。
    pub const BASIC: Self = Self {
        body_body_contacts: false,
        rotational_dynamics: false,
        joints: false,
        ccd: false,
        collision_events: false,
        raycast: true,
        overlap: true,
        shape_cast: true,
    };

    /// 有真实约束求解器的档位：刚体互撞 + 旋转动力学 + 碰撞事件（Rapier 当前落在这一档）。
    pub const CONTACT: Self = Self {
        body_body_contacts: true,
        rotational_dynamics: true,
        joints: false,
        ccd: false,
        collision_events: true,
        raycast: true,
        overlap: true,
        shape_cast: true,
    };

    /// 在 [`BackendCaps::CONTACT`] 之上再点亮 CCD：高速刚体不穿透薄壁。
    ///
    /// 目前只有 Rapier 落在这一档（`ccd_solver` 每帧都参与 `pipeline.step`，
    /// 只差逐刚体的 `enable_ccd`）。
    pub const CONTACT_CCD: Self = Self {
        body_body_contacts: true,
        rotational_dynamics: true,
        joints: false,
        ccd: true,
        collision_events: true,
        raycast: true,
        overlap: true,
        shape_cast: true,
    };

    /// 完整能力：CONTACT_CCD 之上再点亮关节（D-1b 起，门面有 `create_joint` /
    /// `joint_count` / `destroy_joints_of` 三个入口，Rapier 真实实现）。
    pub const FULL: Self = Self {
        body_body_contacts: true,
        rotational_dynamics: true,
        joints: true,
        ccd: true,
        collision_events: true,
        raycast: true,
        overlap: true,
        shape_cast: true,
    };

    /// 门面（`PhysicsBackend` trait + 脚本 `physics_*` / `body_*`）当前真正暴露给上层的上限。
    ///
    /// D-1b 起关节门面已补齐（`create_joint` / `joint_count` / `destroy_joints_of`
    /// + 脚本 `create_joint` / `destroy_joint` / `joint_count`），Rapier 真实申报。
    pub const EXPOSED: Self = Self::FULL;

    /// 申报是否落在门面已暴露的能力范围内（越界即虚报）。
    ///
    /// D-1b 之前 `joints` 是唯一禁区；门面补齐后当前没有禁区，
    /// 函数保留是为了将来再加能力位时有个对账点。
    pub fn is_within_exposed(&self) -> bool {
        true
    }

    /// 能力键名（稳定标识，供日志与脚本消费）。
    pub fn enabled_keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        if self.body_body_contacts {
            keys.push("body_body");
        }
        if self.rotational_dynamics {
            keys.push("rotation");
        }
        if self.joints {
            keys.push("joints");
        }
        if self.ccd {
            keys.push("ccd");
        }
        if self.collision_events {
            keys.push("events");
        }
        if self.raycast {
            keys.push("raycast");
        }
        if self.overlap {
            keys.push("overlap");
        }
        if self.shape_cast {
            keys.push("shape_cast");
        }
        keys
    }

    /// 逗号分隔的能力摘要；全关时返回 `none`。
    pub fn summary(&self) -> String {
        let keys = self.enabled_keys();
        if keys.is_empty() {
            "none".to_string()
        } else {
            keys.join(",")
        }
    }

    /// 按能力名查询，未知键返回 false。
    pub fn has(&self, key: &str) -> bool {
        self.enabled_keys().contains(&key)
    }
}

/// 物理后端契约。实现者负责积分、碰撞与把结果写回场景。
pub trait PhysicsBackend {
    fn name(&self) -> &'static str;

    /// 为节点创建刚体。返回句柄，写入 `Node::body`。
    fn create_body(&mut self, node: NodeId, desc: BodyDesc) -> BodyHandle;

    fn destroy_body(&mut self, handle: BodyHandle);

    fn apply_impulse(&mut self, handle: BodyHandle, impulse: Vec3);

    /// 可选：对刚体施加世界空间角冲量（力矩 × dt），Phase 3 浮心力矩用。
    ///
    /// 默认实现什么都不做；支持旋转动力学的后端（Rapier）需要覆盖它，
    /// 否则浮心力矩在高层看来「算了但没生效」。
    fn apply_torque_impulse(&mut self, _handle: BodyHandle, _impulse: Vec3) {}

    fn set_gravity(&mut self, gravity: Vec3);

    /// 推进模拟。
    fn step(&mut self, dt: f32);

    /// 把物理解算结果同步回场景节点（位置 / 旋转）。
    fn sync_to_scene(&mut self, scene: &mut Scene);

    fn body_count(&self) -> usize;

    /// 可选：句柄在本后端是否仍然活着。
    ///
    /// [`Physics::bind_scene`] 的幂等判定全靠它：节点上记着 `body` 只是「上次绑过」的
    /// 痕迹，后端重建（切后端 / 清空刚体）之后同一个数字指向的已经是别人的刚体，
    /// 或者干脆什么都不指。默认 `false` 是有意的——**没自己实现的后端一律按「不知道
    /// 就当没有」处理，宁可重建一次，也不假装复用一条死句柄**。
    fn has_body(&self, _handle: BodyHandle) -> bool {
        false
    }

    /// 可选：返回所有现存句柄，便于整体清空。默认返回 `None`（后端自行管理）。
    fn take_all_handles(&self) -> Option<Vec<BodyHandle>> {
        None
    }

    /// 可选：step 之前从场景回收节点位置。
    /// 内置后端用它识别「脚本直接挪了节点」并唤醒刚体；外部后端可忽略。
    fn pull_from_scene(&mut self, _scene: &Scene) {}

    /// 可选：设置地面平面高度（仅内置后端消费）。
    fn set_ground(&mut self, _ground: f32) {}

    /// 可选：给单个刚体开关 CCD（连续碰撞检测）。
    ///
    /// 返回 `true` 表示真的改到了；不支持 CCD 的后端返回 `false`，
    /// 调用方（脚本 / IDE）据此如实回报，不要假装设置成功。
    fn set_ccd(&mut self, _handle: BodyHandle, _on: bool) -> bool {
        false
    }

    /// 可选：读回某刚体当前的 CCD 状态；不支持的后端返回 `None`。
    fn ccd_of(&self, _handle: BodyHandle) -> Option<bool> {
        None
    }

    /// 可选：设置「刚体没显式指定时」的 CCD 默认值（`BodyDesc::continuous = None`）。
    ///
    /// 不需要重建刚体：已有刚体由脚本 / 上层用 [`PhysicsBackend::set_ccd`] 逐个改。
    fn set_ccd_default(&mut self, _on: bool) {}

    /// 可选：当前 CCD 默认值。不支持 CCD 的后端恒为 `false`。
    fn ccd_default(&self) -> bool {
        false
    }

    /// 可选：在两个刚体之间创建关节（D-1b）。
    ///
    /// `child` 是声明约束的一方，`parent` 是对端；`desc` 携带类型与限位。
    /// 返回 `true` 表示真的建上了；不支持关节的后端返回 `false`，
    /// 调用方（装配 / 脚本）据此如实记账，不假装成功。
    ///
    /// 申报口径：实现它的后端必须同时把 `capabilities().joints` 置真。
    fn create_joint(&mut self, _child: BodyHandle, _parent: BodyHandle, _desc: JointDesc) -> bool {
        false
    }

    /// 可选：当前存活的关节数（报告 / 脚本查询用）。
    fn joint_count(&self) -> usize {
        0
    }

    /// 可选：销毁绑定在某个刚体上的全部关节。
    ///
    /// [`PhysicsBackend::destroy_body`] 的实现应当调用它，否则对端刚体上会留下
    /// 指向已销毁刚体的悬挂关节（rapier 会在 step 里 panic 或静默错解）。
    fn destroy_joints_of(&mut self, _handle: BodyHandle) {}

    /// 可选：如实申报本后端能做什么。默认「什么都不做」。
    ///
    /// 这是「可切换性」的关键位：上层按能力分支，不要按 `name()` 分支。
    fn capabilities(&self) -> BackendCaps {
        BackendCaps::NONE
    }

    /// 可选：取走自上次调用以来的碰撞事件（不清空刚体）。
    /// 默认后端不产生事件；支持事件的后端需在 `capabilities().collision_events` 里如实置位。
    fn drain_events(&mut self) -> Vec<PhysicsEvent> {
        Vec::new()
    }

    /// 可选：射线查询，返回 `max_distance` 内最近的命中体。
    ///
    /// 默认实现返回 `None`；能查的后端必须同时把 `capabilities().raycast` 置真，
    /// 否则脚本会拿到「申报能查、实际查不到」的假承诺。
    fn raycast(&self, _ray: Ray, _max_distance: f32) -> Option<RayHit> {
        None
    }

    /// 可选：球体重叠查询，返回球心 `center`、半径 `radius` 内相交的刚体。
    ///
    /// 结果按 `node` 升序，保证同一场景下多次查询顺序稳定。
    /// 默认实现返回空表；能查的后端需把 `capabilities().overlap` 置真。
    fn overlap_sphere(&self, _center: Vec3, _radius: f32) -> Vec<OverlapHit> {
        Vec::new()
    }

    /// 可选：扫掠查询（shape-cast），把 `shape` 从 `origin` 沿 `dir` 推 `max_distance`，
    /// 返回最近的一次接触。
    ///
    /// 三者（raycast / overlap / shape_cast）共用一套口径：`dir` 会归一化、
    /// `distance` 是世界距离、起点已重叠时距离为 0。默认实现返回 `None`；
    /// 能查的后端需把 `capabilities().shape_cast` 置真。
    fn shape_cast(
        &self,
        _shape: CastShape,
        _origin: Vec3,
        _dir: Vec3,
        _max_distance: f32,
    ) -> Option<ShapeCastHit> {
        None
    }

    /// 可选：胶囊与场景刚体的重叠查询（角色控制器的站姿 / 蹲姿判定入口）。
    ///
    /// 结果按 `node` 升序。默认实现返回空表。
    ///
    /// 申报口径与 `capabilities()` **刻意分开**：`BackendCaps` 描述「能模拟什么」，
    /// 端口能力 `PortCaps`（`port.rs`）描述「能查什么」。把胶囊查询塞进 `BackendCaps`
    /// 会牵动 `r3e-protocol` 的 DTO 映射与 `capabilities.json` 三源门，
    /// 而这里只是一条新的查询方法，不该有那个连带成本。
    fn overlap_capsule(&self, _capsule: Capsule) -> Vec<PortHit> {
        Vec::new()
    }

    /// 可选：把胶囊沿 `dir` 推 `max_distance`，返回最近一次接触（扫掠）。
    ///
    /// 起点已重叠时返回 `distance == 0` 且 `started_inside == true` 的命中。
    /// 默认实现返回 `None`。
    fn sweep_capsule(&self, _capsule: Capsule, _dir: Vec3, _max_distance: f32) -> Option<PortHit> {
        None
    }

    /// 可选：装 / 卸地形高度场（M2 · C04 / D13）。
    ///
    /// 地形是**独立通道**：它不是刚体，不进 `BodyDesc`、不进 `ColliderShape`，
    /// 也不占 `capabilities()` 的任何一位。装卸一次只换一块数据，
    /// 不重建任何刚体、不改变 `body_count()`。
    ///
    /// 默认实现什么都不做（`Null` 后端与将来「不支持地形」的后端据此天然拒绝），
    /// 门面用 [`PhysicsBackend::heightfield`] 的返回值如实回报是否装上。
    fn set_heightfield(&mut self, _field: Option<HeightField>) {}

    /// 可选：当前装着的地形场。默认 `None`。
    fn heightfield(&self) -> Option<&HeightField> {
        None
    }

    /// 可选：采样世界 `(x, z)` 处可站立的最高表面。
    ///
    /// 输入非有限值返回 `None`；后端自带的地面平面恒存在，正常情况下总能拿到样本。
    /// 默认实现返回 `None`（表示「本后端不提供地表采样」，不是「此处无地面」）。
    fn sample_ground(&self, _x: f32, _z: f32) -> Option<GroundSample> {
        None
    }

    /// 可选：设置频道注册表（C20），用于把 `BodyDesc::channels` 编译为掩码。
    fn set_channel_registry(&mut self, _registry: r3e_core::ChannelRegistry) {}

    /// 可选：带过滤条件的胶囊重叠（只返回阻挡类对象）。
    fn overlap_capsule_filtered(&self, capsule: Capsule, _filter: &QueryFilter) -> Vec<PortHit> {
        self.overlap_capsule(capsule)
    }

    /// 可选：带过滤条件的胶囊扫掠（只考虑阻挡类对象）。
    fn sweep_capsule_filtered(
        &self,
        capsule: Capsule,
        dir: Vec3,
        max_distance: f32,
        _filter: &QueryFilter,
    ) -> Option<PortHit> {
        self.sweep_capsule(capsule, dir, max_distance)
    }

    /// 可选：穿透查询（返回阻挡类对象的穿透深度与推出法线）。
    fn capsule_penetration(&self, _capsule: Capsule, _filter: &QueryFilter) -> Vec<PenetrationHit> {
        Vec::new()
    }

    /// 可选：传感器 / 额外感知重叠查询。
    fn sensor_overlap(&self, _capsule: Capsule, _filter: &QueryFilter) -> Vec<PortHit> {
        Vec::new()
    }

    /// 可选：带过滤条件的地表采样。
    fn sample_ground_filtered(
        &self,
        x: f32,
        z: f32,
        _filter: &QueryFilter,
    ) -> Option<GroundSample> {
        self.sample_ground(x, z)
    }

    /// 可选：带过滤条件的射线查询。
    fn raycast_filtered(&self, _ray: &CastRay, _filter: &QueryFilter) -> Option<PortHit> {
        None
    }

    /// 可选：某刚体的表面速度（米/秒）；默认 `ZERO`。
    fn surface_velocity(&self, _handle: BodyHandle) -> Vec3 {
        Vec3::ZERO
    }

    /// 可选：刚体当前线速度（米/秒，用于介质阻力）；默认 `ZERO`。
    fn body_linear_velocity(&self, _handle: BodyHandle) -> Vec3 {
        Vec3::ZERO
    }

    /// 可选：刚体当前世界位置（用于介质体积采样）；默认原点。
    fn body_position(&self, _handle: BodyHandle) -> Vec3 {
        Vec3::ZERO
    }

    /// 可选：刚体类型；默认 `None`（不参与介质受力）。
    fn body_kind(&self, _handle: BodyHandle) -> Option<BodyKind> {
        None
    }
}

/// 扫掠候选的择优规则，两个后端共用同一套，保证换后端不换「谁更近」的判定：
/// 初始重叠优先 → 距离更近优先 → `node` 升序兜底（后端内部表顺序不保证稳定）。
pub(crate) fn cast_candidate_better(cand: &ShapeCastHit, best: Option<&ShapeCastHit>) -> bool {
    let Some(best) = best else {
        return true;
    };
    if cand.started_inside != best.started_inside {
        return cand.started_inside;
    }
    if (cand.distance - best.distance).abs() > 1e-4 {
        return cand.distance < best.distance;
    }
    cand.node < best.node
}
