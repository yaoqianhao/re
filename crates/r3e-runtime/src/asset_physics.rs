//! `KHR_physics_rigid_bodies` → 场景节点的 `physics` 段（装配期搬一次）。
//!
//! 分工与 [`crate::asset_interaction`] 同构：映射算法与「谁代表哪个网格」的判定都在
//! `r3e_asset::gltf_physics_scene`（`--dump-asset` 与装配共用一份），本模块只把
//! 「第 `mesh` 个网格该拿哪份描述」交出去，并把「哪些声明没落地」汇成一行日志。
//! 真正的建刚体仍由 `r3e_physics::Physics::bind_scene` 一次完成 ——
//! **唯一装配入口不分裂**，否则「编辑器里看到的碰撞体」与「运行时撞到的东西」
//! 迟早不是同一个。
//!
//! 三条口径：
//!
//! * **只写一次**：资产在 spawn 时把描述写进节点，之后不再回写。脚本 `attach_body`
//!   绑的刚体靠 `bind_scene` 的「句柄还活着就复用」活下来，不会被这里覆盖。
//! * **按网格取首个声明者**：同一网格被多个 glTF 节点引用时取第一个（与
//!   `KHR_node_visibility` / 交互标志同口径）。
//! * **零迁移**：没有物理扩展的资产 `physics.is_none()` → 表全空 → `mesh_desc`
//!   恒 `None`，节点上不写 `physics`，装配候选数与接入前逐位相同。

use r3e_asset::extensions::{coverage, scene_body, Coverage, Mapping, MeshRoles};
use r3e_asset::AssetEntry;
use r3e_core::PhysicsDesc;

/// 一个资产的物理装配视图（`mesh → 描述`）。
pub(crate) struct PhysicsLookup<'a> {
    entry: &'a AssetEntry,
    /// 「谁代表哪个网格」「哪个节点被动画驱动」——与 `--dump-asset` 共用同一份判定。
    roles: MeshRoles<'a>,
}

impl<'a> PhysicsLookup<'a> {
    /// 建表。没有任何物理扩展时两张表都为空，后续一行都不写。
    pub(crate) fn new(entry: &'a AssetEntry) -> Self {
        Self {
            entry,
            roles: MeshRoles::new(&entry.nodes, entry.meshes.len(), &entry.animations),
        }
    }

    /// 第 `mesh` 个网格在该**实例缩放**下的刚体描述；不该有刚体时 `None`。
    ///
    /// 每实例现算而不是缓存模板：`half_extents` 与「按体积估的质量」都随实例缩放变，
    /// 缓存一份单位缩放的模板再乘系数会漏掉体积的三次方项。
    pub(crate) fn mesh_desc(&self, mesh: usize, scale: [f32; 3]) -> Option<PhysicsDesc> {
        let node = self.roles.mesh_node(mesh)?;
        let physics = self.entry.extensions.physics.as_ref()?;
        let spec = physics.body(node)?;
        match scene_body(
            spec,
            physics,
            &self.entry.extensions.shapes,
            scale,
            self.roles.is_animated(node),
        ) {
            Mapping::Body { desc, .. } => Some(desc),
            Mapping::Dropped(_) => None,
        }
    }

    /// 记账：装配了几个、跳过几个（按原因）、近似了什么。
    pub(crate) fn report(&self) -> Coverage {
        let Some(physics) = self.entry.extensions.physics.as_ref() else {
            return Coverage::default();
        };
        coverage(physics, &self.entry.extensions.shapes, |node| {
            self.roles.role(node)
        })
    }

    /// 有内容才返回一行日志；空报告返回 `None`（零迁移：没有物理扩展时一个字不打）。
    pub(crate) fn log_line(&self) -> Option<String> {
        let report = self.report();
        (!report.is_empty()).then(|| report.summary())
    }
}
