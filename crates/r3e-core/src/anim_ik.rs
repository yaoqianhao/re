//! 脚部两骨骼 IK 的**兼容再导出**：整套 IK 系统已迁出为独立 crate [`r3e_anim_ik`]。
//!
//! 本仓的边界：
//! * `r3e-anim-ik`：声明（`assets[].anim.ik`）、运行期状态与总开关、两骨骼解析解、脚掌
//!   贴坡对齐、地面 / 支撑盒采样、一帧一条腿的整段求解 [`solve_leg_frame`]；
//! * `r3e-core::scene::anim_ik`：只保留场景适配层（遍历实例、读节点 / 蒙皮 / 地形、写回
//!   旋转与姿态快照还原）；
//! * 这里按原公开路径 `r3e_core::anim_ik::*` 原样再导出，既有调用方与测试无需改动。
//!
//! 再把 core 的两项基础类型接到新 crate 的采样端口上：`TerrainPatch` → [`HeightField`]，
//! `Aabb` → [`SupportBox`]。方向是单向的（`r3e-core → r3e-anim-ik`），IK 模块本身不依赖
//! 任何引擎 crate。

pub use r3e_anim_ik::*;

use glam::Vec3;

impl HeightField for crate::terrain::TerrainPatch {
    fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        self.sample_height(x, z)
    }
}

impl SupportBox for crate::aabb::Aabb {
    fn support_bounds(&self) -> Option<(Vec3, Vec3)> {
        (!self.is_empty()).then_some((self.min, self.max))
    }
}
