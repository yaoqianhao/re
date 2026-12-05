//! 角色状态：脚底位置 + 竖直速度 + 落地状态。
//!
//! 这是 B 系列里唯一「可被存档」的角色数据。设计上有两条硬约束：
//!
//! 1. **脚底是真值**：`feet` 而不是胶囊中心。理由见 crate 文档。
//! 2. **落地状态只能由求解器写**：宿主可以 `teleport`（一次性重置），
//!    但不该手改 `grounded` —— 那种「看起来站住了」的假状态会让跳跃判据放行，
//!    症状是「空中二段跳」，且只在特定地图上复现。

use glam::Vec3;
use r3e_physics::port::{Capsule, MoveOutcome};

use crate::config::{CharacterConfig, MovementMode};

/// 角色的运行期状态。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterState {
    /// 脚底世界坐标（角色真值）。
    pub feet: Vec3,
    /// 竖直速度（米/秒，向上为正）。水平速度不进状态：它由输入意图每帧给出。
    pub velocity_y: f32,
    /// 上一帧是否踩实。
    pub grounded: bool,
    /// 踩实处的表面法线；没踩实时为 [`Vec3::ZERO`]。
    pub ground_normal: Vec3,
    /// 上一帧水平移动是否被挡住。
    pub blocked: bool,
    /// 上一帧靠台阶抬升吃掉的高度差。
    pub step_up: f32,
    /// 过渡包络当前值：`0` = 完全按步行解算，`1` = 完全按飞行解算。
    ///
    /// 单独存一个「已经过渡到几成」，而不是直接看 [`CharacterConfig::movement_mode`]：
    /// 模式是**终态**，包络是**过程**。切模式那一帧包络仍是 0，竖直解算与上一帧
    /// 逐位连续，所以 §18.6 「起降无高度跳变」不是靠调参凑出来的，而是结构上不可能跳。
    pub mode_blend: f32,
    /// 最近一帧算出的悬停目标脚底世界高度；从未进过飞行时为 `None`。
    ///
    /// 存在两个理由：① 脚下没有地形时（纯天空场景）用它当锚点，把「离地高度」
    /// 退化成「相对起飞高度」，而不是掉回重力；② 悬停带断言与 HUD 要读它。
    pub hover_target_y: Option<f32>,
    /// 上一帧的悬停高度偏差（目标离地高度 − 实际离地高度，米）。
    ///
    /// §18.6 的「漂移 < 0.01 m」判据直接读这个值：它是**绝对误差**，
    /// 不是累计量，因此 N 圈扑翼后读到的就是当时的真实偏差，不会被历史污染。
    pub hover_error: f32,
}

impl CharacterState {
    /// 从脚底位置建一个「静止、悬空、无历史」的状态。
    ///
    /// `grounded` 初始为 `false`：新角色第一帧必须自己踩一次地，
    /// 不能凭「看起来在地面上」就直接给一个跳跃许可。
    pub fn new(feet: Vec3) -> Self {
        Self {
            feet,
            velocity_y: 0.0,
            grounded: false,
            ground_normal: Vec3::ZERO,
            blocked: false,
            step_up: 0.0,
            mode_blend: 0.0,
            hover_target_y: None,
            hover_error: 0.0,
        }
    }

    /// 把角色瞬移到某个脚底位置：速度与落地状态一并清空。
    ///
    /// 保留旧速度的「传送」会让角色带着下坠速度出现在目标点，
    /// 落地判定还没跑就已经位移一截，观感与断言都会漂。
    ///
    /// 过渡包络与悬停锚点同样清空：传送到新位置后，旧的锚点是另一个地方的高度，
    /// 留着会让角色先冲着旧目标飞一段再折回来。
    pub fn teleport(&mut self, feet: Vec3) {
        self.feet = feet;
        self.velocity_y = 0.0;
        self.grounded = false;
        self.ground_normal = Vec3::ZERO;
        self.blocked = false;
        self.step_up = 0.0;
        self.mode_blend = 0.0;
        self.hover_target_y = None;
        self.hover_error = 0.0;
    }

    /// 当前生效的运动模式：看**包络是否已经收敛到飞行**。
    ///
    /// 与 [`CharacterConfig::movement_mode`] 的区别：后者是目标，这里是「此刻实际用哪套解算」。
    /// 过渡中（`0 < mode_blend < 1`）两套力学在混合，对外一律报**目标模式**，
    /// 因为玩家按下起飞的那一刻，这个角色就已经「是飞行单位」了。
    pub fn mode(&self, config: &CharacterConfig) -> MovementMode {
        config.movement_mode
    }

    /// 当前胶囊中心（脚底 + height/2）。
    pub fn center(&self, config: &CharacterConfig) -> Vec3 {
        config.center(self.feet)
    }

    /// 当前查询胶囊。
    pub fn capsule(&self, config: &CharacterConfig) -> Capsule {
        config.capsule(self.center(config))
    }

    /// 用一次求解结果推进状态。
    ///
    /// 只改「位置 + 落地相关」四个字段，**不动 `velocity_y`**：
    /// 速度的积分与清零属于求解器的职责（撞头要清零、落地要清零、
    /// 起跳要置正），混在这里会让「为什么我的角色跳不起来」变成猜谜。
    pub fn apply(&mut self, config: &CharacterConfig, outcome: &MoveOutcome) {
        self.feet = config.feet(outcome.position);
        self.grounded = outcome.grounded;
        self.ground_normal = outcome.ground_normal;
        self.blocked = outcome.blocked;
        self.step_up = outcome.step_up;
    }
}
