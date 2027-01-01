//! r3e-physics —— 物理抽象层 + 可插拔后端（Rapier / 空转）。
//!
//! 设计分两层：
//!
//! * **抽象层**：`Physics` 门面持有 `Box<dyn PhysicsBackend>`，场景与脚本只认这套接口。
//!   后端名（`null` / `rapier`）只是实现细节，**能力由 [`BackendCaps`] 申报**，
//!   上层按能力分支而不是按后端名分支，因此换后端不牵动上层逻辑。
//! * **后端实现**：
//!   - `RapierBackend`（`feature = "rapier"`）：Rapier3D 真实物理，互撞 / 堆叠 / 旋转动力学 /
//!     碰撞事件，是**唯一**真正模拟的后端。默认编译，`--no-default-features` 下不可用。
//!   - `NullBackend`：空转，只登记句柄。
//!
//! 原 `BuiltinBackend`（零依赖的解析近似：轴对齐 AABB + 地面平面）已移除。
//! 它和真实物理会给出不同结论——同一场景换个后端就不是同一个答案，而它占一个槽位
//! 就得在能力申报、内容验证器、每个夹具里多维护一套口径。没有 rapier 的构建
//! 退到 `Null`（物理关闭），不再用近似模型顶替真物理。
//!
//! 物理默认**关闭**（`Physics::new()` 即 Null 后端 + enabled=false），三层任一入口可开：
//! 命令行 `--physics on` / 场景 `physics.enabled` / 脚本 `physics_set_enabled(true)`。
//! 关闭时不积分、`attach_body` 返 false、`body_count` 恒 0，物件全由脚本驱动（同旧行为）。
//!
//! **可切换性是硬约束**：`rapier3d` / `parry` 的类型只允许出现在 `rapier_backend.rs`，
//! 门面、`app`、脚本层只接触 `glam` 向量与本文件的契约类型。

use glam::Vec3;
use r3e_core::{Aabb, MeshData, Node, NodeId, PhysicsSceneDesc, Scene};

use crate::port::{Capsule, CastRay, GroundSample, PenetrationHit, PortHit, QueryFilter};
/// 契约类型（能力位、描述、事件、查询结果）。
mod types;
pub use types::*;

/// 后端契约 trait 与跨后端共用的择优工具。
mod backend;
pub(crate) use backend::cast_candidate_better;
pub use backend::*;

mod bind;
pub use bind::BindReport;

/// 空后端（零 rapier 依赖，`--no-default-features` 下唯一可用的实现）。
mod null_backend;
pub use null_backend::NullBackend;

mod host_adapter;
/// 物理查询端口：上层与具体后端的唯一查询边界（M2 · A03），拿 `&dyn PhysicsQueryPort` 即可。
pub mod port;

/// 能力面门面（M2-A03b）：把真门面适配成 `r3e_core::host` 契约。
pub use host_adapter::PhysicsFacade;
mod port_impl;
/// 端口适配：把 `PhysicsQueryPort` 三组查询接到门面上（纯字段搬运，无决策逻辑）。
mod slope;

/// 环境介质受力（Phase 1）：风 / 水体积 → 动态刚体冲量。
pub mod fluid;
/// CPU 网格水体求解器（Phase 3）：浅水方程 + 刚体双向耦合。
pub mod fluid_solver;
pub use fluid_solver::{FluidSolver, FluidStepReport};
/// 地形高度场：物理侧的**独立碰撞通道**（M2 · C04 / D13），不进 `ColliderShape`。
pub mod heightfield;
/// F13 几何穿透原语（点-三角面 / 点-盒实体），供角色穿模诊断使用。
pub mod penetration;
/// 端口层的地形合成（刚体候选 vs 地形候选择优）。
mod port_terrain;
/// 地形的解析查询（两套后端共用一份，换后端不换数值）。
mod terrain_query;
pub use heightfield::HeightField;

#[cfg(feature = "rapier")]
mod rapier_backend;
#[cfg(feature = "rapier")]
mod rapier_glue;

/// 刚体句柄，由后端分配。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BodyHandle(pub u64);

/// 后端能力位：回答「这个后端能做什么」，而不是「它叫什么」。
///
/// 上层（`app` / 脚本 / 编辑器）应当按能力分支：例如只有在
/// `collision_events` 为真时才有意义去消费碰撞事件，
/// 只有 `body_body_contacts` 为真时才指望球撞球。
/// 新增后端（Jolt / PhysX / 刚体树）只需如实申报一份位表。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackendCaps {
    /// 刚体之间互相碰撞（不止与地面相交）。
    pub body_body_contacts: bool,
    /// 旋转动力学（力矩、翻滚、角速度）。
    pub rotational_dynamics: bool,
    /// 关节与约束。
    pub joints: bool,
    /// 连续碰撞检测（高速物体不穿透）。
    pub ccd: bool,
    /// 碰撞事件（开始 / 结束）。
    pub collision_events: bool,
    /// 射线查询（`raycast`）：从一点朝一个方向打射线，拿到最近命中体。
    pub raycast: bool,
    /// 形状重叠查询（`overlap_sphere`）：给定球体覆盖范围内的刚体。
    pub overlap: bool,
    /// 扫掠查询（`shape_cast`）：把球 / 盒沿方向推过去，拿到最近的一次接触。
    pub shape_cast: bool,
}
// ---------------------------------------------------------------------------
// 门面
// ---------------------------------------------------------------------------

/// 物理世界门面：持有当前后端、开关与配置。
pub struct Physics {
    backend: Box<dyn PhysicsBackend>,
    pub gravity: Vec3,
    /// 总开关：关闭时 step 直接返回，也不接受新刚体。
    enabled: bool,
    kind: PhysicsKind,
    ground: f32,
    /// 高优先级强制项（命令行等）：每次 apply_config 都会覆盖到最终配置上。
    overrides: PhysicsConfig,
    /// 逐刚体 CCD 的缺省开关（`BodyDesc::continuous = None` 时生效），缺省开。
    ccd_default: bool,
    /// 配置世代号：开关 / 后端 / 刚体表的任何重置都会自增，
    /// 供上层（app）判断是否需要重新绑定场景里声明的刚体。
    generation: u64,
    /// 上一次 [`Physics::bind_scene`] 产出的「节点 → 句柄」表。
    ///
    /// 存在的唯一原因：让**只读**装配入口自己就能幂等。只读调用方（内容验证器）
    /// 不会把句柄写回场景，若幂等只能靠 `Node::body` 判断，它每调一次就会重建一批
    /// 刚体——同一个场景两次校验得到两套句柄，验证结果也就跟着漂。
    last_bindings: Vec<(NodeId, u64)>,
    /// 频道注册表（C20）：把命名频道编译为统一 bit 空间的掩码，bind_scene 从场景重建。
    channel_registry: r3e_core::ChannelRegistry,
    /// 网格水体求解器（Phase 3）：每帧随 `step` 推进，结果供渲染 / 脚本读取。
    fluid_solver: FluidSolver,
}

impl std::fmt::Debug for Physics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Physics")
            .field("backend", &self.backend.name())
            .field("kind", &self.kind.name())
            .field("enabled", &self.enabled)
            .field("gravity", &self.gravity)
            .field("ground", &self.ground)
            .field("bodies", &self.backend.body_count())
            .finish()
    }
}

impl Default for Physics {
    fn default() -> Self {
        Self::new()
    }
}

impl Physics {
    /// 默认：关闭 + null 后端。保持与「物理未接入」时完全一致的行为。
    pub fn new() -> Self {
        Self {
            backend: Box::new(NullBackend::new()),
            gravity: Vec3::new(0.0, -9.81, 0.0),
            enabled: false,
            kind: PhysicsKind::Null,
            ground: 0.0,
            overrides: PhysicsConfig::default(),
            ccd_default: true,
            generation: 1,
            last_bindings: Vec::new(),
            channel_registry: r3e_core::ChannelRegistry::default(),
            fluid_solver: FluidSolver::new(),
        }
    }

    /// 直接注入一个后端（测试与特殊装配用），`enabled = true`。
    ///
    /// `kind` 只是**标签**（日志、`set_kind` 短路判断用），能力一律以后端
    /// `capabilities()` 申报为准；注入非默认后端请用 [`Physics::with_backend_kind`]
    /// 把标签写准，否则日志里的后端名会与真实实现不符。
    pub fn with_backend(backend: Box<dyn PhysicsBackend>) -> Self {
        Self::with_backend_kind(backend, PhysicsKind::preferred_default())
    }

    /// 按后端种类构造一个**已开闸**的门面（测试、工具与内容验证器用）。
    ///
    /// 与 `Physics::new()` 只差「已启用」；与 `with_backend(Box::new(...))` 的差别是
    /// **不绕过** [`Physics::set_kind`] 的可用性校验：`--no-default-features` 下请求
    /// `rapier` 会返回 `Err`，调用方据此跳过用例，不会拿到一个假的「开着」。
    ///
    /// 顺序是「先开闸再设 kind」：`set_enabled(true)` 会把 `Null` 自动升级到当前构建的
    /// 默认后端，随后 `set_kind` 再显式设回请求值——这样 `with_kind(Null, ..)` 得到的
    /// 就是「显式选空转 + 开闸」，而不是被自动升级覆盖。
    pub fn with_kind(kind: PhysicsKind, gravity: Vec3, ground: f32) -> Result<Self, String> {
        let mut this = Self::new();
        this.gravity = gravity;
        this.ground = ground;
        this.set_enabled(true);
        this.set_kind(kind)?;
        Ok(this)
    }

    /// 同 [`Physics::with_backend`]，但显式指定标签。
    pub fn with_backend_kind(mut backend: Box<dyn PhysicsBackend>, kind: PhysicsKind) -> Self {
        backend.set_gravity(Vec3::new(0.0, -9.81, 0.0));
        Self {
            backend,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            enabled: true,
            kind,
            ground: 0.0,
            overrides: PhysicsConfig::default(),
            ccd_default: true,
            generation: 1,
            last_bindings: Vec::new(),
            channel_registry: r3e_core::ChannelRegistry::default(),
            fluid_solver: FluidSolver::new(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        // 「开物理」但后端仍是 null（默认）时自动升级到**当前构建的默认后端**，
        // 否则用户开了开关却什么都不会动。显式选 null 后端请用 set_kind。
        if enabled && self.kind == PhysicsKind::Null {
            let _ = self.set_kind(PhysicsKind::preferred_default());
        }
        if self.enabled != enabled {
            self.enabled = enabled;
            self.generation += 1;
        }
    }

    pub fn kind(&self) -> PhysicsKind {
        self.kind
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn ground(&self) -> f32 {
        self.ground
    }

    pub fn set_ground(&mut self, ground: f32) {
        self.ground = ground;
        self.backend.set_ground(ground);
    }

    /// 逐刚体 CCD 的缺省开关（场景 `physics.ccd` / 命令行 `--ccd` 落到这里）。
    ///
    /// 返回值是「当前后端是否支持 CCD」：`false` 表示这个开关在后端层面无效，
    /// 上层（脚本 / IDE）应如实告知用户，而不是假装生效。
    pub fn set_ccd_default(&mut self, on: bool) -> bool {
        self.ccd_default = on;
        self.backend.set_ccd_default(on);
        self.backend.capabilities().ccd
    }

    /// 当前 CCD 缺省开关。
    pub fn ccd_default(&self) -> bool {
        self.ccd_default
    }

    /// 给单个刚体开关 CCD；后端不支持时返回 `false`。
    pub fn set_ccd(&mut self, handle: BodyHandle, on: bool) -> bool {
        self.backend.set_ccd(handle, on)
    }

    /// 读回单个刚体当前 CCD 状态；后端不支持时返回 `None`。
    pub fn ccd_of(&self, handle: BodyHandle) -> Option<bool> {
        self.backend.ccd_of(handle)
    }

    /// 把 CCD 开关应用到**所有**现存刚体（脚本 `physics_set_ccd` 用）。
    ///
    /// 返回实际改到的刚体数：后端没有句柄表或不支持 CCD 时为 0。
    pub fn set_ccd_all(&mut self, on: bool) -> usize {
        let Some(handles) = self.backend.take_all_handles() else {
            return 0;
        };
        let mut n = 0;
        for h in handles {
            if self.backend.set_ccd(h, on) {
                n += 1;
            }
        }
        n
    }

    /// 运行时切换后端（会清空已有刚体、`generation` 自增，脚本需重新 attach）。
    pub fn set_kind(&mut self, kind: PhysicsKind) -> Result<(), String> {
        if !kind.is_available() {
            return Err(format!(
                "物理后端 `{}` 未编译进本构建（当前可用：{}）；带 Rapier 构建：cargo build --features rapier",
                kind.name(),
                PhysicsKind::available_names().join(" / ")
            ));
        }
        if kind == self.kind {
            return Ok(());
        }
        self.kind = kind;
        self.rebuild_backend();
        Ok(())
    }

    /// 应用一份配置（`None` 字段保持原值），并叠加高优先级强制项。
    pub fn apply_config(&mut self, cfg: PhysicsConfig) -> Result<(), String> {
        let merged = cfg.merge_over(&self.overrides);
        if let Some(kind) = merged.kind {
            self.set_kind(kind)?;
        }
        if let Some(g) = merged.gravity {
            self.set_gravity(g);
        }
        if let Some(gr) = merged.ground {
            self.set_ground(gr);
        }
        if let Some(e) = merged.enabled {
            self.set_enabled(e);
        }
        if let Some(ccd) = merged.ccd {
            // 只改「缺省值」：场景里显式写了 `physics.ccd` 的刚体仍以逐物件为准
            self.set_ccd_default(ccd);
        }
        Ok(())
    }

    /// 登记高优先级强制项（命令行参数），并立即生效。
    pub fn apply_override(&mut self, cfg: PhysicsConfig) -> Result<(), String> {
        self.overrides = self.overrides.merge_over(&cfg);
        self.apply_config(PhysicsConfig::default())
    }

    fn rebuild_backend(&mut self) {
        let terrain = self.backend.heightfield().cloned();
        self.backend = match self.kind {
            PhysicsKind::Rapier => Self::external_backend(self.gravity, self.ground),
            PhysicsKind::Null => Box::new(NullBackend::new()),
        };
        self.backend.set_gravity(self.gravity);
        self.backend.set_ground(self.ground);
        self.backend.set_ccd_default(self.ccd_default);
        self.backend
            .set_channel_registry(self.channel_registry.clone());
        // 地形场是纯数据（`r3e-terrain` 派生物），切后端只需搬到新后端，
        // 不参与「旧句柄失效」那套：搬不动就退化成没有地形，不会留死句柄。
        if let Some(field) = terrain {
            self.backend.set_heightfield(Some(field));
        }
        // 切后端后旧句柄在后端里全部失效，缓存必须跟着清，
        // 否则下一次装配会拿一批死句柄去「复用」。
        self.last_bindings.clear();
        self.generation += 1;
    }

    /// 外部后端工厂：唯一一处受 `feature` 影响的分支。
    /// 将来接 Jolt 等只需在这里加一个 `PhysicsKind` + 一句构造。
    #[cfg(feature = "rapier")]
    fn external_backend(gravity: Vec3, ground: f32) -> Box<dyn PhysicsBackend> {
        Box::new(rapier_backend::RapierBackend::new(gravity, ground))
    }

    /// 未编译外部后端时的兜底：`set_kind` 已经拦下，正常走不到这里。
    #[cfg(not(feature = "rapier"))]
    fn external_backend(_gravity: Vec3, _ground: f32) -> Box<dyn PhysicsBackend> {
        Box::new(NullBackend::new())
    }

    /// 装 / 卸地形高度场（M2 · C04 / D13）。
    ///
    /// 地形是**附加查询层**：不占 `capabilities()` 的任何一位，不进 `ColliderShape`，
    /// 所以装上去前后 `body_count()` / 能力位都不变。物理关闭时也可以先装好，
    /// 等 `set_enabled(true)` 后查询与模拟一起生效（配置先装配、后开闸的常态）。
    ///
    /// 换后端（`set_kind`）会把场原样搬到新后端；`Null` 后端装不上，
    /// 此时 [`Physics::heightfield`] 如实返回 `None`。
    pub fn set_heightfield(&mut self, field: Option<HeightField>) {
        self.backend.set_heightfield(field);
    }

    /// 当前装着的地形场（没装或后端不支持时返回 `None`）。
    pub fn heightfield(&self) -> Option<&HeightField> {
        self.backend.heightfield()
    }

    /// 当前后端的能力位。上层按能力分支，别按后端名分支。
    pub fn capabilities(&self) -> BackendCaps {
        self.backend.capabilities()
    }

    /// 取走碰撞事件（需要 `capabilities().collision_events`）。
    pub fn drain_events(&mut self) -> Vec<PhysicsEvent> {
        self.backend.drain_events()
    }

    /// 射线查询：物理关闭时返回 `None`；后端不申报 `raycast` 时仍可打到地形。
    ///
    /// `max_distance` 用世界单位；`handle` / `node` 可直接用来做拾取后的操作。
    /// 地形（装了的话）在这里与刚体候选**合并择优**，理由同 `sample_ground`：
    /// 合成只写在门面，否则「拿 `&Physics` 调」和「拿端口调」会给出两个答案。
    pub fn raycast(&self, ray: Ray, max_distance: f32) -> Option<RayHit> {
        if !self.enabled {
            return None;
        }
        let solid = if self.backend.capabilities().raycast {
            self.backend.raycast(ray, max_distance)
        } else {
            None
        };
        let Some(field) = self.backend.heightfield() else {
            return solid;
        };
        let cast = CastRay::new(ray.origin, ray.dir, max_distance);
        let terrain = terrain_query::raycast(field, &cast).map(|h| RayHit {
            handle: BodyHandle(h.body),
            node: h.node,
            distance: h.distance,
            point: h.point,
            normal: h.normal,
        });
        nearer_hit(solid, terrain)
    }

    /// 球体重叠查询：物理关闭或后端不申报 `overlap` 时返回空表。
    pub fn overlap_sphere(&self, center: Vec3, radius: f32) -> Vec<OverlapHit> {
        if !self.enabled || !self.backend.capabilities().overlap {
            return Vec::new();
        }
        self.backend.overlap_sphere(center, radius)
    }

    /// 扫掠查询：把 `shape` 从 `origin` 沿 `dir` 推 `max_distance`，返回最近的一次接触。
    ///
    /// 物理关闭或后端不申报 `shape_cast` 时返回 `None`。`dir` 自动归一化；
    /// 起点已与目标重叠时返回 `distance = 0` 且 `started_inside = true`。
    pub fn shape_cast(
        &self,
        shape: CastShape,
        origin: Vec3,
        dir: Vec3,
        max_distance: f32,
    ) -> Option<ShapeCastHit> {
        if !self.enabled || !self.backend.capabilities().shape_cast {
            return None;
        }
        self.backend.shape_cast(shape, origin, dir, max_distance)
    }

    /// `shape_cast` 的球体便捷版：脚本 / IDE 里最常用的一种（角色胶囊近似、推箱检测）。
    pub fn shape_cast_sphere(
        &self,
        center: Vec3,
        radius: f32,
        dir: Vec3,
        max_distance: f32,
    ) -> Option<ShapeCastHit> {
        self.shape_cast(CastShape::sphere(radius), center, dir, max_distance)
    }

    /// `shape_cast` 的盒体便捷版（AABB 平移检测）。
    pub fn shape_cast_box(
        &self,
        center: Vec3,
        half: Vec3,
        dir: Vec3,
        max_distance: f32,
    ) -> Option<ShapeCastHit> {
        self.shape_cast(CastShape::boxed(half), center, dir, max_distance)
    }

    /// 胶囊重叠查询（[`port::CapsulePort`] 的门面版）：物理关闭时返回空表。
    ///
    /// 走的是后端的 `overlap_capsule`，结果已按 `node` 升序；后端不支持时由
    /// 后端默认实现返回空表 —— 门面不额外造一套「不支持」的错误语义。
    /// 装了地形时在**末尾**追加最多一条地表命中（地形没有体积，只可能是地表
    /// 从胶囊中间穿过）：刚体在前是稳定顺序，调用方挑第一条不会换人。
    pub fn overlap_capsule(&self, capsule: Capsule) -> Vec<PortHit> {
        if !self.enabled {
            return Vec::new();
        }
        let mut hits = self.backend.overlap_capsule(capsule);
        if let Some(field) = self.backend.heightfield() {
            hits.extend(terrain_query::capsule_overlap(field, &capsule));
        }
        hits
    }

    /// 胶囊扫掠查询（[`port::CapsulePort`] 的门面版）：物理关闭时返回 `None`。
    ///
    /// 与 `raycast` 同口径：地形候选在门面合并，取更近的那个。
    pub fn sweep_capsule(&self, capsule: Capsule, dir: Vec3, max_distance: f32) -> Option<PortHit> {
        if !self.enabled {
            return None;
        }
        let solid = self.backend.sweep_capsule(capsule, dir, max_distance);
        let Some(field) = self.backend.heightfield() else {
            return solid;
        };
        let terrain = terrain_query::capsule_sweep(field, &capsule, dir, max_distance);
        nearer_port(solid, terrain)
    }

    /// 地表采样（[`port::GroundPort`] 的门面版）：物理关闭时返回 `None`。
    ///
    /// 与端口契约一致：开启时只要后端自带地面，正常情况下总能拿到样本。
    /// 地面采样：地形是附加通道（D13），装上后与后端样本取**更高**的那层地。
    ///
    /// 合成刻意放在门面而不是端口层：否则「直接拿 `&Physics` 调」走固有方法、
    /// 「拿 `&dyn GroundPort` 调」走端口实现，同一个问题会给出两个答案。
    /// 两种拿法现在都落到这里，端口只做转发。
    pub fn sample_ground(&self, x: f32, z: f32) -> Option<GroundSample> {
        if !self.enabled {
            return None;
        }
        let backend = self.backend.sample_ground(x, z);
        match self.backend.heightfield() {
            Some(field) => terrain_query::merge_ground(field, backend, x, z),
            None => backend,
        }
    }

    /// 当前频道注册表（C20）：外部编译 `QueryFilter.active_channels` 应与它同源。
    pub fn channel_registry(&self) -> &r3e_core::ChannelRegistry {
        &self.channel_registry
    }

    /// 设置频道注册表（装配层 / 测试用）；同步给后端，后续创建的刚体按它编译掩码。
    pub fn set_channel_registry(&mut self, registry: r3e_core::ChannelRegistry) {
        self.channel_registry = registry;
        self.backend
            .set_channel_registry(self.channel_registry.clone());
    }

    /// 带过滤条件的胶囊重叠（[`port::CapsulePort::capsule_overlap_filtered`] 门面版）。
    pub fn overlap_capsule_filtered(&self, capsule: Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        if !self.enabled {
            return Vec::new();
        }
        let mut hits = self.backend.overlap_capsule_filtered(capsule, filter);
        if let Some(field) = self.backend.heightfield() {
            // 地形隐式 Solid + channels ["*"] → 任何 filter 都阻挡。
            hits.extend(terrain_query::capsule_overlap(field, &capsule));
        }
        hits
    }

    /// 带过滤条件的胶囊扫掠。
    pub fn sweep_capsule_filtered(
        &self,
        capsule: Capsule,
        dir: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
    ) -> Option<PortHit> {
        if !self.enabled {
            return None;
        }
        let solid = self
            .backend
            .sweep_capsule_filtered(capsule, dir, max_distance, filter);
        let Some(field) = self.backend.heightfield() else {
            return solid;
        };
        let terrain = terrain_query::capsule_sweep(field, &capsule, dir, max_distance);
        nearer_port(solid, terrain)
    }

    /// 穿透查询：阻挡类对象的穿透深度与推出法线（含地形）。
    pub fn capsule_penetration(
        &self,
        capsule: Capsule,
        filter: &QueryFilter,
    ) -> Vec<PenetrationHit> {
        if !self.enabled {
            return Vec::new();
        }
        let mut hits = self.backend.capsule_penetration(capsule, filter);
        if let Some(field) = self.backend.heightfield() {
            if let Some(hit) = terrain_query::capsule_penetration(field, &capsule) {
                hits.push(hit);
            }
        }
        hits.sort_by(|a, b| {
            b.depth
                .partial_cmp(&a.depth)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.node.cmp(&b.node))
        });
        hits
    }

    /// 传感器 / 额外感知重叠（地形不是 sensor）。
    pub fn sensor_overlap(&self, capsule: Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        if !self.enabled {
            return Vec::new();
        }
        self.backend.sensor_overlap(capsule, filter)
    }

    /// 带过滤条件的地表采样。
    pub fn sample_ground_filtered(
        &self,
        x: f32,
        z: f32,
        filter: &QueryFilter,
    ) -> Option<GroundSample> {
        if !self.enabled {
            return None;
        }
        let backend = self.backend.sample_ground_filtered(x, z, filter);
        match self.backend.heightfield() {
            Some(field) => terrain_query::merge_ground(field, backend, x, z),
            None => backend,
        }
    }

    /// 带过滤条件的射线查询（门面已合并地形）。
    pub(crate) fn cast_ray_filtered_raw(
        &self,
        ray: &CastRay,
        filter: &QueryFilter,
    ) -> Option<PortHit> {
        if ray.is_degenerate() || !self.enabled {
            return None;
        }
        let solid = self.backend.raycast_filtered(ray, filter);
        let Some(field) = self.backend.heightfield() else {
            return solid;
        };
        let terrain = terrain_query::raycast(field, ray);
        nearer_port(solid, terrain)
    }

    /// 某刚体的表面速度（`Channel` + `body:"kinematic"` 返回其速度，其余零）。
    pub fn body_surface_velocity(&self, body: u64) -> Vec3 {
        if !self.enabled {
            return Vec3::ZERO;
        }
        self.backend.surface_velocity(BodyHandle(body))
    }

    /// 创建刚体；物理关闭时返回 `None`，由调用方决定如何提示。
    pub fn try_create_body(&mut self, node: NodeId, desc: BodyDesc) -> Option<BodyHandle> {
        if !self.enabled {
            return None;
        }
        Some(self.backend.create_body(node, desc))
    }

    pub fn create_body(&mut self, node: NodeId, desc: BodyDesc) -> BodyHandle {
        self.backend.create_body(node, desc)
    }

    pub fn destroy_body(&mut self, handle: BodyHandle) {
        self.backend.destroy_body(handle)
    }

    pub fn apply_impulse(&mut self, handle: BodyHandle, impulse: Vec3) {
        self.backend.apply_impulse(handle, impulse)
    }

    pub fn step(&mut self, dt: f32, scene: &mut Scene) {
        if !self.enabled {
            return;
        }
        self.backend.pull_from_scene(scene);
        fluid::apply_fluid_forces(self.backend.as_mut(), self.gravity, scene, dt);
        // Phase 3：网格水体求解（入水扰动 → 浅水推进 → 双向浮力/力矩）。
        self.fluid_solver
            .step(self.backend.as_mut(), self.gravity, scene, dt);
        self.backend.step(dt);
        self.backend.sync_to_scene(scene);
    }

    /// 当前所有网格水体的求解场快照（Phase 3；克隆供渲染 / 脚本消费）。
    pub fn fluid_fields(&self) -> Vec<r3e_core::FluidField> {
        self.fluid_solver.fields()
    }

    /// 按下标取网格水体场（只读）。
    pub fn fluid_field(&self, index: usize) -> Option<&r3e_core::FluidField> {
        self.fluid_solver.field(index)
    }

    /// 清空网格水体求解状态（切场景 / 重置时调用）。
    pub fn reset_fluid_solver(&mut self) {
        self.fluid_solver.reset();
    }

    pub fn body_count(&self) -> usize {
        if !self.enabled {
            return 0;
        }
        self.backend.body_count()
    }

    /// 当前存活的关节数（D-1b）。物理关闭或后端不支持时为 0。
    pub fn joint_count(&self) -> usize {
        if !self.enabled {
            return 0;
        }
        self.backend.joint_count()
    }

    /// 在两个刚体之间创建关节（D-1b）。`child` 是声明约束的一方。
    ///
    /// 返回 `true` 表示真的建上了；物理关闭、句柄失效或后端不支持时返回 `false`，
    /// 调用方（脚本 / 装配）据此如实回报，不假装成功。
    pub fn create_joint(
        &mut self,
        child: BodyHandle,
        parent: BodyHandle,
        desc: r3e_core::JointDesc,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        self.backend.create_joint(child, parent, desc)
    }

    /// 销毁绑定在某个刚体上的全部关节（D-1b）。
    pub fn destroy_joints_of(&mut self, handle: BodyHandle) {
        self.backend.destroy_joints_of(handle);
    }

    /// 清空所有刚体（脚本热重载时用）。
    pub fn clear_bodies(&mut self) {
        // 后端契约只给了单个销毁，这里用句柄表兜底：后端自己保证幂等。
        if let Some(list) = self.backend.take_all_handles() {
            for h in list {
                self.backend.destroy_body(h);
            }
        }
        self.generation += 1;
    }

    pub fn set_gravity(&mut self, gravity: Vec3) {
        self.gravity = gravity;
        self.backend.set_gravity(gravity);
    }
}

// ---------------------------------------------------------------------------
// 地形候选与刚体候选的择优（门面内部用）
//
// 规则从 `port_terrain` 迁来（合成收进门的必然结果）：**已重叠**（`started_inside`，
// 即 `distance <= 0`）优先于「远处才撞上」；其次比距离，1e-4 以内视为同一次接触；
// 同距按 `node` 升序取小，让两次相同查询拿到稳定结果（否则合并顺序一变，上层看到的目标就跳）。
// 刚体恒作 `a`、地形恒作 `b`，所以「恰好同距」时不会把原来打到的刚体换成地面。
// ---------------------------------------------------------------------------

/// 「起点就嵌在里面」：两个命中类型都靠 `distance <= 0` 表达这件事。
fn inside(distance: f32) -> bool {
    distance <= 0.0
}

/// 两个 `RayHit` 候选择优。
fn nearer_hit(a: Option<RayHit>, b: Option<RayHit>) -> Option<RayHit> {
    match (a, b) {
        (Some(a), Some(b)) => {
            if inside(a.distance) != inside(b.distance) {
                return Some(if inside(a.distance) { a } else { b });
            }
            if (a.distance - b.distance).abs() <= 1e-4 {
                return Some(if a.node <= b.node { a } else { b });
            }
            Some(if a.distance < b.distance { a } else { b })
        }
        (a, b) => a.or(b),
    }
}

/// 两个 `PortHit` 候选择优（规则同 [`nearer_hit`]）。
fn nearer_port(a: Option<PortHit>, b: Option<PortHit>) -> Option<PortHit> {
    match (a, b) {
        (Some(a), Some(b)) => {
            if a.started_inside != b.started_inside {
                return Some(if a.started_inside { a } else { b });
            }
            if (a.distance - b.distance).abs() <= 1e-4 {
                return Some(if a.node <= b.node { a } else { b });
            }
            Some(if a.distance < b.distance { a } else { b })
        }
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests;
