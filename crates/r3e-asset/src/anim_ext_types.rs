//! AIR `notifies[]` / `motions[]` 转成的资产层动画扩展类型（P1b，方案 §6.3 / AIR-T01）。
//!
//! 从 `asset_types.rs` 拆出来，让后者守住 800 行阈值；`r3e-asset` 根仍按原名再导出。

/// AIR `notifies[]` 转成的片段通知（P1b，方案 §6.3 / AIR-T01）。
///
/// `clip` 保持 AIR 原始片段名（`spawn_asset_anim` 生成事件时用它锁片段）；
/// `time` 是秒，转场景事件时按 `decl.fps`（缺省 30）四舍五入到整数帧。
#[derive(Debug, Clone, PartialEq)]
pub struct AnimNotifyClip {
    pub clip: String,
    pub time: f32,
    pub name: String,
    pub payload: Option<String>,
}

/// 位移曲线采样点（`t` 秒，`d` 为空间内位移米）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimMotionSample {
    pub t: f32,
    pub d: [f32; 3],
}

/// AIR `motions[]` 转成的位移曲线元数据（P1b，方案 §6.3；对齐 M2_F_PLAN §18.14）。
///
/// 只落数据、不驱动位移：P3 由 notify 窗口 / 消费方取用。
#[derive(Debug, Clone, PartialEq)]
pub struct AnimMotionClip {
    pub clip: String,
    /// `entity_forward` / `entity_world` / `root_local`。
    pub space: String,
    /// 固定 `meter`。
    pub unit: String,
    pub duration: f32,
    pub total: Option<f32>,
    pub max_speed: Option<f32>,
    pub loop_safe: bool,
    /// `freeze` / `complete` / `decay`。
    pub cancel_policy: Option<String>,
    pub samples: Vec<AnimMotionSample>,
}
