//! 根运动（root motion）—— **M2 起为弃用残骸，只剩落盘数据形状**。
//!
//! # 现状
//!
//! 方案 v2.0（`docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md` §0 / §4.2）定稿：
//! 位置权威**收敛为实体**，动画根平移在采样阶段**恒置零**（见
//! [`crate::Scene::update_animations`](crate::Scene)）。因此 F03 引入的这套机制——
//! 「从轨道提取根位移 → 累积 → 直写实体位置 → 姿态侧剥离平移」——**代码路径已整段删除**：
//!
//! | 已删除 | 原因 |
//! | --- | --- |
//! | `RootMotionState`（声明 + 累积器 + 上一帧采样点） | 累积位移 = 第二条位置来源 |
//! | `RootMotionFrame`（本帧 delta / yaw / stripped 绑定下标） | 姿态剥离改由「根平移恒置零」统一承担 |
//! | 回绕拼接 / `yaw_only` 分解 / 轨道解析 | 随提取路径一并消失，不留 `#[cfg]` 死代码 |
//! | `r3e-runtime::anim_root_motion::RootMotionDriver` | 直写实体 `transform.position` 的积分器 |
//!
//! 留下 [`RootMotionDecl`] 的唯一理由：`assets[].anim.root_motion` 是按 schema 落盘的
//! 场景数据，删结构体就等于让既有场景反序列化失败。它现在是**只读的历史声明**——
//! 装配期读一次、打一条 `warn!`、**不设置到任何运行期状态、不产生任何位移**。
//!
//! # 想恢复怎么办
//!
//! 不要重新打开这条路径。按方案 §4.5① 走「曲线即配置」：把动画师调的根位移曲线
//! **离线导出成 clip 元数据**，由 M3 的位移执行层按时间采样成 delta 施加给实体，
//! 位置权威仍归实体，且撞墙 / 被取消时执行层可裁剪。这**不构成第二条路线**。

use serde::{Deserialize, Serialize};

/// 根运动缩放的缺省值（1.0 = 轨道单位即米）。
///
/// 随 [`RootMotionDecl`] 一起保留，只为让既有场景数据能按原样读进来。
pub const DEFAULT_ROOT_SCALE: f32 = 1.0;

/// 场景侧声明的根运动（`assets[].anim.root_motion`）—— **仅数据形状，运行期不解析**。
///
/// 字段顺序即落盘顺序：`path` 必填，`scale` / `yaw_only` 取缺省时不输出，
/// 因此既有场景重存后逐字节不变（M2 之前定下的落盘契约照旧成立）。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct RootMotionDecl {
    /// 根轨道的节点路径（大小写不敏感，与 `AnimClip::track_index` 同口径）。
    ///
    /// 必须是**轨道路径**而不是场景节点名：绑定发生在导入期，轨道是资产的原始视图。
    pub path: String,
    /// 位移缩放，缺省 1.0。FBX 以厘米建模时填 0.01 即可换回米。
    ///
    /// 弃用后无消费者：M1 起根平移恒置零，位移由实体承担（缩放请写在实体变换上）。
    #[serde(default = "default_scale", skip_serializing_if = "is_default_scale")]
    pub scale: f32,
    /// 是否只取绕 Y 的偏航（丢弃俯仰 / 滚转），缺省 false。
    ///
    /// 弃用后无消费者，仅保留字段使旧场景不报错。
    #[serde(default, skip_serializing_if = "is_false")]
    pub yaw_only: bool,
}

fn default_scale() -> f32 {
    DEFAULT_ROOT_SCALE
}

fn is_default_scale(v: &f32) -> bool {
    (*v - DEFAULT_ROOT_SCALE).abs() < 1e-6
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl Default for RootMotionDecl {
    fn default() -> Self {
        Self {
            path: String::new(),
            scale: DEFAULT_ROOT_SCALE,
            yaw_only: false,
        }
    }
}

impl RootMotionDecl {
    /// 声明一条根轨道（缺省缩放 1.0、全旋转参与）。
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            ..Self::default()
        }
    }

    /// 改缩放（链式，序列化契约测试用）。
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// 只取偏航（链式）。
    pub fn with_yaw_only(mut self, yaw_only: bool) -> Self {
        self.yaw_only = yaw_only;
        self
    }
}

/// 装配期对「场景里还写着 `root_motion`」的处置口径：**认数据、不认行为**。
///
/// 返回 `true` 表示本次声明被**忽略**（永远为 `true`）。调用方据此决定是否打日志：
/// 数据在，行为不在——这句话必须能在日志里被检索到，否则半年后又会被当成「没生效的开关」。
pub fn is_ignored_at_runtime(decl: &Option<RootMotionDecl>) -> bool {
    decl.is_some()
}
