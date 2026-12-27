//! 端口 trait 的适配实现（M2 · A03 / D1=B）。
//!
//! 本文件只做一件事：把 [`PhysicsQueryPort`](crate::port::PhysicsQueryPort) 的三组
//! 查询接到 [`Physics`](crate::Physics) 门面上，并在两种 DTO 之间搬运字段。
//!
//! ## 为什么不把 impl 直接写在 lib.rs
//!
//! 门面 `lib.rs` 已经 1400+ 行（size_debt 上限 800，靠白名单兜着），端口适配是
//! **纯机械转发**，塞回门面只会继续推高债务。独立成文件后：端口契约在 `port.rs`、
//! 适配在 `port_impl.rs`、门面在 `lib.rs`，三块各自可读。
//!
//! ## 适配只搬字段，不做决策
//!
//! 是否降级、能力怎么申报、命中如何排序——全部由后端与 `port.rs` 的契约决定。
//! 这里唯一的「翻译」是 [`RayHit`] → [`PortHit`]：射线结果没有 `started_inside`
//! 字段，用 `distance == 0` 反推（起点与目标重叠时后端返回的正是 0）。
//! 这条规则必须在三套后端上一致，否则上层拿到的 `started_inside` 会随后端漂移。

use std::cell::RefCell;

use glam::Vec3;

use crate::port::{
    Capsule, CapsulePort, CastRay, GroundPort, GroundSample, PenetrationHit, PhysicsQueryPort,
    PortCaps, PortHit, QueryFilter, RaycastPort,
};
use crate::{port_terrain, Physics};

impl RaycastPort for Physics {
    /// 射线查询：物理关闭时门面已返回 `None`，这里不再重复判断。
    ///
    /// 刚体 / 地形的合成在 [`port_terrain::cast_ray`]：这里只转发。
    fn cast_ray(&self, ray: &CastRay) -> Option<PortHit> {
        port_terrain::cast_ray(self, ray)
    }

    fn cast_ray_filtered(&self, ray: &CastRay, filter: &QueryFilter) -> Option<PortHit> {
        port_terrain::cast_ray_filtered(self, ray, filter)
    }
}

impl CapsulePort for Physics {
    fn capsule_overlap(&self, capsule: &Capsule) -> Vec<PortHit> {
        port_terrain::capsule_overlap(self, capsule)
    }

    fn capsule_sweep(&self, capsule: &Capsule, dir: Vec3, max_distance: f32) -> Option<PortHit> {
        port_terrain::capsule_sweep(self, capsule, dir, max_distance)
    }

    fn capsule_overlap_filtered(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        Physics::overlap_capsule_filtered(self, *capsule, filter)
    }

    fn capsule_sweep_filtered(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
    ) -> Option<PortHit> {
        Physics::sweep_capsule_filtered(self, *capsule, dir, max_distance, filter)
    }

    fn capsule_penetration(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PenetrationHit> {
        Physics::capsule_penetration(self, *capsule, filter)
    }

    fn sensor_overlap(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        Physics::sensor_overlap(self, *capsule, filter)
    }
}

impl GroundPort for Physics {
    /// 地面采样：地形 / 地面平面的择优（取更高者）已经在门面
    /// [`Physics::sample_ground`] 里做完，端口只做转发。
    ///
    /// 这里故意不重复合成：一旦端口自己再合一次，`&Physics` 与 `&dyn GroundPort`
    /// 两条调用路径就会各自算一遍，日后改一边漏一边，症状是「角色直接调用比
    /// 端口调用低一截」这种极难定位的偏差。
    fn sample_ground(&self, x: f32, z: f32) -> Option<GroundSample> {
        Physics::sample_ground(self, x, z)
    }

    fn sample_ground_filtered(&self, x: f32, z: f32, filter: &QueryFilter) -> Option<GroundSample> {
        Physics::sample_ground_filtered(self, x, z, filter)
    }
}

impl PhysicsQueryPort for Physics {
    /// 门面的能力申报：后端能力全空（NullBackend / `--no-default-features` 退空）时
    /// 如实申报 [`PortCaps::NONE`]；Rapier 接线全开申报 [`PortCaps::FULL`]。
    ///
    /// 物理被关掉时门面一律返回空，能力位仍报注册表层面的接线事实。
    fn port_caps(&self) -> PortCaps {
        if self.capabilities().enabled_keys().is_empty() {
            PortCaps::NONE
        } else {
            PortCaps::FULL
        }
    }

    fn surface_velocity(&self, body: u64) -> Vec3 {
        Physics::body_surface_velocity(self, body)
    }
}

/// 共享槽位本身就是查询端口（M2-B01）。
///
/// 装配层手里是 `Rc<RefCell<Physics>>`（脚本 / 编辑器 / 角色系统共用一个后端），
/// 而 `r3e-character` 只许认端口 trait、不许认 [`Physics`] 具体类型（`doc-gate`
/// 规则 8 看守）。实现落在**内层** `RefCell<Physics>` 上，于是
/// `Rc<RefCell<Physics>>` 能直接强制转换成 `Rc<dyn PhysicsQueryPort>`，
/// 装配层不必包一层转接头。
///
/// 借用期只覆盖单次查询：不在端口里缓存 `Ref`，也不跨查询持有，避免
/// 「角色推进时物理正被脚本改」这类重入 panic —— 重入时 `borrow()` 会当场
/// 报错而不是给出半旧的结果，这是想要的失败方式。
impl RaycastPort for RefCell<Physics> {
    fn cast_ray(&self, ray: &CastRay) -> Option<PortHit> {
        self.borrow().cast_ray(ray)
    }

    fn cast_ray_filtered(&self, ray: &CastRay, filter: &QueryFilter) -> Option<PortHit> {
        self.borrow().cast_ray_filtered(ray, filter)
    }
}

impl CapsulePort for RefCell<Physics> {
    fn capsule_overlap(&self, capsule: &Capsule) -> Vec<PortHit> {
        self.borrow().capsule_overlap(capsule)
    }

    fn capsule_sweep(&self, capsule: &Capsule, dir: Vec3, max_distance: f32) -> Option<PortHit> {
        self.borrow().capsule_sweep(capsule, dir, max_distance)
    }

    fn capsule_overlap_filtered(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        self.borrow().capsule_overlap_filtered(capsule, filter)
    }

    fn capsule_sweep_filtered(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
    ) -> Option<PortHit> {
        self.borrow()
            .capsule_sweep_filtered(capsule, dir, max_distance, filter)
    }

    fn capsule_penetration(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PenetrationHit> {
        self.borrow().capsule_penetration(*capsule, filter)
    }

    fn sensor_overlap(&self, capsule: &Capsule, filter: &QueryFilter) -> Vec<PortHit> {
        self.borrow().sensor_overlap(*capsule, filter)
    }
}

impl GroundPort for RefCell<Physics> {
    fn sample_ground(&self, x: f32, z: f32) -> Option<GroundSample> {
        self.borrow().sample_ground(x, z)
    }

    fn sample_ground_filtered(&self, x: f32, z: f32, filter: &QueryFilter) -> Option<GroundSample> {
        self.borrow().sample_ground_filtered(x, z, filter)
    }
}

impl PhysicsQueryPort for RefCell<Physics> {
    fn port_caps(&self) -> PortCaps {
        self.borrow().port_caps()
    }

    fn surface_velocity(&self, body: u64) -> Vec3 {
        self.borrow().surface_velocity(body)
    }
}

#[cfg(test)]
#[path = "port_impl_tests.rs"]
mod port_impl_tests;
