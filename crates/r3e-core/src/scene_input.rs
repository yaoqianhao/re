//! 场景级输入设置（FP5-B / 方案 §6.5）：`input.camera = "engine" | "script"`。
//!
//! 从 `scene.rs` 拆出（守 800 行阈值）；`r3e-core` 根同名再导出。

use serde::{Deserialize, Serialize};

/// 场景级输入设置（FP5-B / 方案 §6.5）。缺省 = 引擎内置相机输入，旧场景行为不变。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct InputSettings {
    /// 相机输入归属：`engine`（默认，内置键鼠/手柄/触屏）或 `script`（脚本独占 `camera(...)`）。
    #[serde(default)]
    pub camera: CameraInputMode,
}

/// 相机输入归属（`input.camera`）。
///
/// 反序列化只认 `engine` / `script`，其它取值直接报错（不静默回退）；schema 里
/// 派生为 `enum: ["engine", "script"]`，`assets/scene.schema.json` 由 dump 同步。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum CameraInputMode {
    /// 默认：内置相机输入（WASD / 方向键 / 手柄 / 鼠标拖拽 / 滚轮 / 触屏手势）。
    #[default]
    Engine,
    /// 脚本接管：关闭全部内置相机输入，输入快照（`mouse_dx/dy`、`scroll()` 等）仍可读。
    Script,
}
