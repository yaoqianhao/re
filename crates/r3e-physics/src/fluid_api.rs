//! 网格水体求解器的门面访问器（Phase 3/4）：从 `Physics` 读取场快照与逐帧报告。
//!
//! 拆到独立小文件是为了让 `lib.rs` 保持在 800 行门禁以内；字段可见性由
//! 「子模块可访问父模块私有字段」保证，不额外暴露内部状态。

use crate::{FluidStepReport, Physics};

impl Physics {
    /// 当前所有网格水体的求解场快照（克隆供渲染 / 脚本消费）。
    pub fn fluid_fields(&self) -> Vec<r3e_core::FluidField> {
        self.fluid_solver.fields()
    }

    /// 按下标取网格水体场（只读）。
    pub fn fluid_field(&self, index: usize) -> Option<&r3e_core::FluidField> {
        self.fluid_solver.field(index)
    }

    /// 最近一帧网格水体求解报告（含入水扰动事件）。
    pub fn fluid_step_report(&self) -> &FluidStepReport {
        &self.last_fluid_report
    }

    /// 清空网格水体求解状态（切场景 / 重置时调用）。
    pub fn reset_fluid_solver(&mut self) {
        self.fluid_solver.reset();
        self.last_fluid_report = FluidStepReport::default();
    }
}
