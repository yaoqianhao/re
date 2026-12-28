//! 动作运动模板能力面（P2 契约 §4）：脚本与宿主侧看到的 `motion_*` 接口。
//!
//! 与 [`CharacterHost`](super::character::CharacterHost) 同一套路：`r3e-core`
//! 只声明诉求 / 应答 / 默认方法与扁平 DTO，真实现落在 `r3e-runtime` 的装配
//! 适配器里（模板扫描、写回、场景节点绑定都在那一侧），`r3e-script` 不依赖
//! `r3e-action-motion`。
//!
//! 硬约束（契约 §2.5）：
//! * DTO 只用 `f64` / `[f64; N]` / `bool` / `String` / 固定结构，不用
//!   `serde_json::Value`，不暴露 `glam` / `Rc` / 实体句柄；
//! * 默认实现永不解引用空指针也不 panic：未注入时返回 `false` / `None` /
//!   全零输出（`ok = false`）。

use std::any::Any;

use crate::channel::ChannelMask;

/// 写回模式（契约 §8.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WritebackModeDto {
    /// 脚本自行写节点（默认）。
    #[default]
    Script,
    /// 宿主装配层代写节点 `Transform`。
    Host,
}

impl WritebackModeDto {
    /// 脚本文本名（`"script"` / `"host"`）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Host => "host",
        }
    }

    /// 从文本解析（大小写不敏感；未知返回 `None`）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "script" => Some(Self::Script),
            "host" => Some(Self::Host),
            _ => None,
        }
    }
}

/// 基础属性 DTO（C11=C）：质量 / 力量 / 扩展键值。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterAttributesDto {
    /// 质量（> 0）。
    pub mass: f64,
    /// 力量（> 0）。
    pub strength: f64,
    /// 扩展属性（键值对，保持顺序）。
    pub extra: Vec<(String, f64)>,
}

impl Default for CharacterAttributesDto {
    fn default() -> Self {
        Self {
            mass: 1.0,
            strength: 1.0,
            extra: Vec::new(),
        }
    }
}

/// 碰撞过滤 DTO（契约 §4）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CollisionFilterDto {
    /// 关闭所有标签过滤（`Solid` 仍不可豁免）。
    pub pass_all: bool,
    /// 只与带这些标签的对象碰撞（空 = 不限制）。
    pub collide_tags: Vec<String>,
    /// 跳过带这些标签的对象。
    pub pass_tags: Vec<String>,
    /// 传感器额外感知标签（空 = 感知全部同频道传感器）。
    pub sense_tags: Vec<String>,
    /// 关闭传感器感知。
    pub ignore_sensors: bool,
}

/// 运动规则 DTO。
///
/// 作为 [`ActionMotionHost::set_rule_override`] 入参时是**部分覆盖**：
/// `None` 字段不动；`Some` 字段整体替换（`channels` 为 `Some(vec![])` 表示
/// 清除规则级频道覆盖，回退基础频道）。作为 `motion_step` / `motion_state`
/// 输出时各字段由宿主填满（`channels` 仅在存在规则级覆盖时 `Some`）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionRuleDto {
    /// 碰撞过滤（`Some` = 整体替换）。
    pub filter: Option<CollisionFilterDto>,
    /// 规则级频道覆盖（`Some([])` = 清除覆盖）。
    pub channels: Option<Vec<String>>,
    /// `"clip"` / `"preserve"` / `"zero"`。
    pub velocity_on_block: Option<String>,
    /// `"off"` / `"resolve"` / `"preserve"`。
    pub rotation: Option<String>,
    /// 忽略属性缩放。
    pub ignore_attributes: Option<bool>,
    /// 重力倍率（>= 0）。
    pub gravity_scale: Option<f64>,
    /// 撞墙不打断动作进度。
    pub keep_action_progress_on_block: Option<bool>,
    /// `"depenetrate_then_allow_exit"` / `"depenetrate_only"` / `"allow_exit_only"`。
    pub overlap_resolve: Option<String>,
}

/// 生效属性系数 DTO。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttributesEffDto {
    /// 加速度系数。
    pub accel_scale: f64,
    /// 击退系数。
    pub knockback_scale: f64,
    /// 输出力系数。
    pub outgoing_scale: f64,
    /// 跳跃初速度系数（起跳高度按 `jump_scale²` 缩放）。
    pub jump_scale: f64,
    /// 动画速率系数（力量/质量指数缩放；模型关闭或 `ignore_attributes` 时为 1.0）。
    pub anim_rate_scale: f64,
}

impl Default for AttributesEffDto {
    fn default() -> Self {
        Self {
            accel_scale: 1.0,
            knockback_scale: 1.0,
            outgoing_scale: 1.0,
            jump_scale: 1.0,
            anim_rate_scale: 1.0,
        }
    }
}

/// 动画 notify 输入 DTO。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MotionNotifyDto {
    /// 片段名。
    pub clip: String,
    /// 帧号。
    pub frame: u32,
    /// notify 名。
    pub name: String,
    /// 可选 payload（JSON 文本，由模板 cue 白名单解析）。
    pub payload: Option<String>,
}

/// `motion_step` 命令 DTO（契约 §5.2 输入）。
#[derive(Debug, Clone, PartialEq)]
pub struct MotionCommandDto {
    /// 水平意图方向 `[x, y, z]`（y 忽略）。
    pub wish_dir: [f64; 3],
    /// 档位：`"walk"` / `"run"` / `"sprint"` / `"none"`。
    pub tier: String,
    /// 档位速度覆盖（>= 0）。
    pub tier_speed: Option<f64>,
    /// 请求起跳。
    pub jump: bool,
    /// 请求动作 id。
    pub action: Option<String>,
    /// 动作方向提示 `[x, z]`（零 = 当前朝向）。
    pub action_dir: [f64; 2],
    /// 动作速度倍率（默认 1）。
    pub action_speed_scale: f64,
    /// 取消当前动作。
    pub cancel_action: bool,
    /// 朝向目标角（度，优先于 x/z）。
    pub face_target_deg: Option<f64>,
    /// 朝向目标点 x。
    pub face_target_x: Option<f64>,
    /// 朝向目标点 z。
    pub face_target_z: Option<f64>,
    /// 外力位移 `[x, y, z]`。
    pub external_delta: [f64; 3],
    /// 动画层传入的 notify 事件。
    pub notifies: Vec<MotionNotifyDto>,
    /// 片段基准速度（用于 `anim_rate_hint`）。
    pub clip_base_speed: Option<f64>,
    /// 频道命令（`Some` = 持久替换基础频道）。
    pub channels: Option<Vec<String>>,
    /// 步长（秒，必填；≤ 0 或非有限时零步进快照）。
    pub dt: f64,
}

impl Default for MotionCommandDto {
    fn default() -> Self {
        Self {
            wish_dir: [0.0; 3],
            tier: "walk".to_string(),
            tier_speed: None,
            jump: false,
            action: None,
            action_dir: [0.0; 2],
            action_speed_scale: 1.0,
            cancel_action: false,
            face_target_deg: None,
            face_target_x: None,
            face_target_z: None,
            external_delta: [0.0; 3],
            notifies: Vec::new(),
            clip_base_speed: None,
            channels: None,
            dt: 0.0,
        }
    }
}

/// 跳跃状态 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JumpDto {
    /// `"grounded"` / `"ascent"` / `"apex"` / `"fall"` / `"land"`。
    pub phase: String,
    /// 配置的跳跃高度。
    pub configured_height: f64,
    /// 当前离地高度。
    pub current_height: f64,
    /// 本次跳跃最大高度。
    pub max_height: f64,
    /// 起跳高度。
    pub takeoff_y: f64,
    /// 滞空时间。
    pub air_time: f64,
    /// 落地速度（落地帧给出）。
    pub land_speed: Option<f64>,
}

/// 动作执行快照 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ActionDto {
    /// 动作 id。
    pub id: String,
    /// 已执行时间。
    pub elapsed: f64,
    /// 总时长（0 = 瞬发/无时长）。
    pub duration: f64,
    /// 本帧自然结束。
    pub finished: bool,
    /// 本帧被取消。
    pub cancelled: bool,
}

/// 接触点 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContactDto {
    /// 接触点世界坐标。
    pub point: [f64; 3],
    /// 接触法线。
    pub normal: [f64; 3],
    /// `"ground"` / `"wall"` / `"ceiling"` / `"obstacle"` / `"slope"`。
    pub kind: String,
    /// 物理 body 句柄。
    pub body: i64,
    /// 场景节点 id。
    pub node: i64,
    /// 穿透深度。
    pub penetration: f64,
}

/// 碰撞报告 DTO。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionCollisionDto {
    /// 请求位移。
    pub requested_delta: [f64; 3],
    /// 实际位移。
    pub applied_delta: [f64; 3],
    /// 被阻挡后的残差。
    pub residual: [f64; 3],
    /// 贴面滑动位移。
    pub slide_delta: [f64; 3],
    /// 外力被裁剪部分。
    pub external_clipped: [f64; 3],
    /// 本帧被阻挡。
    pub blocked: bool,
    /// 跨过的台阶高度。
    pub step_up: f64,
    /// 接触点（≤ 4）。
    pub contacts: Vec<ContactDto>,
    /// 当前处于重叠态。
    pub overlapped: bool,
    /// 本帧发生了去穿。
    pub depenetrated: bool,
}

/// 骨骼接触 DTO（C15）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkeletalContactDto {
    /// 配置的骨骼名。
    pub bone: String,
    /// 接触点世界坐标。
    pub point: [f64; 3],
    /// 推离障碍的法线。
    pub normal: [f64; 3],
    /// 穿透深度。
    pub penetration: f64,
    /// 接触类别。
    pub kind: String,
    /// 障碍物理 body 句柄。
    pub body: u64,
    /// 障碍场景节点 id。
    pub node: u64,
}

/// 传感器引用 DTO。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct SensorDto {
    /// 场景节点 id。
    pub node: u64,
    /// 物理 body 句柄。
    pub body: u64,
}

/// 运动事件 DTO（输出 `events` 数组元素）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionEventDto {
    /// 事件类型：`takeoff` / `apex` / `land` / `blocked` / `action_start` /
    /// `action_end` / `action_cancelled` / `notify_cue` / `cue_expired` /
    /// `spin_clamped` / `sensor_enter` / `sensor_exit` / `depenetrated` /
    /// `overlap_stuck` / `channel_changed`。
    pub kind: String,
    /// `notify_cue` / `cue_expired` 的 cue id。
    pub cue_id: Option<String>,
    /// `sensor_enter` / `sensor_exit` 的节点 id。
    pub node: Option<u64>,
    /// `sensor_enter` / `sensor_exit` 的 body 句柄。
    pub body: Option<u64>,
    /// `depenetrated` 的去穿距离。
    pub distance: Option<f64>,
    /// `channel_changed` 事件的新生效频道名（以及 `motion_step` 输出的 `channels`）。
    pub channels: Option<Vec<String>>,
    /// `bone_contact` / `bone_contact_end` 的骨骼名。
    pub bone: Option<String>,
}

impl MotionEventDto {
    /// 构造只有类型的事件。
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            ..Self::default()
        }
    }
}

/// `motion_step` 输出 DTO（与 `motion_state` 同构，契约 §5.2）。
#[derive(Debug, Clone, PartialEq)]
pub struct MotionOutputDto {
    /// 是否找到并步进了绑定 actor。
    pub ok: bool,
    /// 写回模式。
    pub writeback_mode: WritebackModeDto,
    /// 脚底位置 `[x, y, z]`。
    pub feet: [f64; 3],
    /// 朝向角（度）。
    pub facing_deg: f64,
    /// 姿态四元数 `[x, y, z, w]`（仅 yaw 用于写回，pitch/roll 仅状态）。
    pub orientation: [f64; 4],
    /// 速度 `[x, y, z]`。
    pub velocity: [f64; 3],
    /// 水平速度 `[x, 0, z]`。
    pub velocity_xz: [f64; 3],
    /// 速度大小。
    pub speed: f64,
    /// 期望速度大小。
    pub desired_speed: f64,
    /// 竖直速度。
    pub vertical_speed: f64,
    /// 实际移动方向。
    pub move_dir: [f64; 3],
    /// 意图方向。
    pub wish_dir: [f64; 3],
    /// 是否着地。
    pub grounded: bool,
    /// 地面法线。
    pub ground_normal: [f64; 3],
    /// 跳跃状态。
    pub jump: JumpDto,
    /// 当前动作（本帧开始/进行中/结束/取消的报告）。
    pub action: Option<ActionDto>,
    /// 碰撞报告。
    pub collision: MotionCollisionDto,
    /// 本帧角度变化。
    pub rotation_delta: [f64; 3],
    /// 角速度。
    pub angular_velocity: [f64; 3],
    /// 当前感知到的传感器集合。
    pub sensors: Vec<SensorDto>,
    /// 当前骨骼接触集合（C15）。
    pub skeletal_contacts: Vec<SkeletalContactDto>,
    /// 本帧骨骼接触推根修正量（世界空间位移）。
    pub skeletal_correction: [f64; 3],
    /// 生效碰撞频道名。
    pub channels: Vec<String>,
    /// 生效光学可见性频道名。
    pub view_channels: Vec<String>,
    /// 本帧频道（碰撞或视野）发生变化。
    pub channel_changed: bool,
    /// 生效规则。
    pub rule: MotionRuleDto,
    /// 基础属性。
    pub attributes: CharacterAttributesDto,
    /// 生效属性系数。
    pub attributes_eff: AttributesEffDto,
    /// 动态动画速率提示（0 = 无片段基准速度）。
    pub anim_rate_hint: f64,
    /// 本帧事件。
    pub events: Vec<MotionEventDto>,
}

impl Default for MotionOutputDto {
    fn default() -> Self {
        Self {
            ok: false,
            writeback_mode: WritebackModeDto::Script,
            feet: [0.0; 3],
            facing_deg: 0.0,
            orientation: [0.0, 0.0, 0.0, 1.0],
            velocity: [0.0; 3],
            velocity_xz: [0.0; 3],
            speed: 0.0,
            desired_speed: 0.0,
            vertical_speed: 0.0,
            move_dir: [0.0; 3],
            wish_dir: [0.0; 3],
            grounded: false,
            ground_normal: [0.0; 3],
            jump: JumpDto::default(),
            action: None,
            collision: MotionCollisionDto::default(),
            rotation_delta: [0.0; 3],
            angular_velocity: [0.0; 3],
            sensors: Vec::new(),
            skeletal_contacts: Vec::new(),
            skeletal_correction: [0.0; 3],
            channels: Vec::new(),
            view_channels: Vec::new(),
            channel_changed: false,
            rule: MotionRuleDto::default(),
            attributes: CharacterAttributesDto::default(),
            attributes_eff: AttributesEffDto::default(),
            anim_rate_hint: 0.0,
            events: Vec::new(),
        }
    }
}

/// `motion_state` 返回 DTO：输出字段全集 + 运行态附加信息。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionStateDto {
    /// 与 `motion_step` 同构的输出快照（无本帧事件/碰撞增量）。
    pub output: MotionOutputDto,
    /// 持久基础频道名。
    pub base_channels: Vec<String>,
    /// 待应用外力。
    pub external_pending: [f64; 3],
    /// 击退速度。
    pub knockback_velocity: [f64; 3],
    /// 当前激活的 notify 窗口 cue id 列表。
    pub active_cues: Vec<String>,
}

/// 累计统计 DTO（全局汇总，含写回模式）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionStatsDto {
    /// 累计步数。
    pub steps: u64,
    /// 被阻挡步数。
    pub blocked: u64,
    /// 跨台阶次数。
    pub step_ups: u64,
    /// 起跳次数。
    pub jumps: u64,
    /// 动作取消次数。
    pub action_cancels: u64,
    /// cue 应用次数。
    pub cues_applied: u64,
    /// cue 拒绝次数。
    pub cues_rejected: u64,
    /// 旋转超限事件数。
    pub spin_events: u64,
    /// 去穿次数。
    pub depenetrations: u64,
    /// 重叠停留帧数。
    pub overlap_stuck_frames: u64,
    /// 端口不支持过滤的降级次数。
    pub filter_fallbacks: u64,
    /// 频道切换次数。
    pub channel_switches: u64,
    /// 骨骼接触进入事件累计数（C15）。
    pub skeletal_contacts: u64,
    /// 骨骼接触触发推根修正的帧数。
    pub skeletal_corrections: u64,
    /// 配置骨骼在姿态快照中缺失次数。
    pub skeletal_missing_bones: u64,
    /// 物理驱动姿态下跳过推根修正次数。
    pub skeletal_physics_skips: u64,
    /// 写回模式。
    pub writeback_mode: WritebackModeDto,
}

/// 脚本 / 宿主对运动模板运行时的全部诉求。
#[derive(Debug)]
pub enum ActionMotionReq<'a> {
    /// 按模板 id 绑定场景节点（同名重复绑定为幂等重建）。
    Bind { name: &'a str, template: &'a str },
    /// 丢弃运行态。
    Unbind { name: &'a str },
    /// 直接落位（清速度 / 动作 / cue，host 模式同步节点）。
    Teleport {
        name: &'a str,
        feet: [f64; 3],
        facing_deg: f64,
    },
    /// 推进一帧。
    Step {
        name: &'a str,
        cmd: &'a MotionCommandDto,
    },
    /// 请求动作。
    RequestAction {
        name: &'a str,
        action: &'a str,
        dir: [f64; 2],
        speed_scale: f64,
    },
    /// 取消动作。
    CancelAction { name: &'a str },
    /// 推入外力位移。
    PushExternal { name: &'a str, delta: [f64; 3] },
    /// 运行期覆盖基础属性。
    SetAttributes {
        name: &'a str,
        attrs: &'a CharacterAttributesDto,
    },
    /// 设置规则覆盖（`None` = 清除）。
    SetRuleOverride {
        name: &'a str,
        rule: Option<&'a MotionRuleDto>,
    },
    /// 设置持久基础频道（碰撞/感知 + 默认视野）。
    SetChannels {
        name: &'a str,
        channels: &'a [String],
    },
    /// 设置独立可见性频道（`None` / 空 = 跟随生效碰撞频道）。
    SetViewChannels {
        name: &'a str,
        channels: Option<&'a [String]>,
    },
    /// 读取运行态；未绑定返回 `None`。
    State { name: &'a str },
    /// 读取全局累计统计。
    Stats,
    /// 读取写回模式。
    WritebackMode,
    /// 丢弃全部绑定（场景重载 / 热重载时调用）。
    Clear,
}

/// 诉求的应答。
#[derive(Debug, Clone, PartialEq)]
pub enum ActionMotionRsp {
    /// 成功 / 失败。
    Bool(bool),
    /// 步进输出。
    Output(Box<MotionOutputDto>),
    /// 运行态。
    State(Box<MotionStateDto>),
    /// 统计。
    Stats(MotionStatsDto),
    /// 写回模式。
    WritebackMode(WritebackModeDto),
    /// 无返回。
    Unit,
}

/// 脚本与宿主侧看到的动作运动能力面。
pub trait ActionMotionHost {
    /// 函数式适配器入口：真实现（`r3e-runtime`）把模板运行时接进来。
    fn execute(&self, req: ActionMotionReq<'_>) -> ActionMotionRsp;

    /// 让装配层能从 trait 背后取回自己的实现体。
    fn as_any(&self) -> &dyn Any;

    /// 按模板绑定场景节点；失败（节点/模板不存在等）返回 `false` 并打印原因。
    fn bind(&self, name: &str, template: &str) -> bool {
        matches!(
            self.execute(ActionMotionReq::Bind { name, template }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 丢弃绑定；不存在返回 `false`。
    fn unbind(&self, name: &str) -> bool {
        matches!(
            self.execute(ActionMotionReq::Unbind { name }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 直接落位；未绑定返回 `false`。
    fn teleport(&self, name: &str, feet: [f64; 3], facing_deg: f64) -> bool {
        matches!(
            self.execute(ActionMotionReq::Teleport {
                name,
                feet,
                facing_deg
            }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 推进一帧；未绑定返回 `ok = false` 的零输出。
    fn step(&self, name: &str, cmd: &MotionCommandDto) -> MotionOutputDto {
        match self.execute(ActionMotionReq::Step { name, cmd }) {
            ActionMotionRsp::Output(o) => *o,
            _ => MotionOutputDto::default(),
        }
    }

    /// 请求动作；未绑定或动作 id 不存在返回 `false`。
    fn request_action(&self, name: &str, action: &str, dir: [f64; 2], speed_scale: f64) -> bool {
        matches!(
            self.execute(ActionMotionReq::RequestAction {
                name,
                action,
                dir,
                speed_scale
            }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 取消当前/排队动作。
    fn cancel_action(&self, name: &str) -> bool {
        matches!(
            self.execute(ActionMotionReq::CancelAction { name }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 推入外力位移。
    fn push_external(&self, name: &str, delta: [f64; 3]) -> bool {
        matches!(
            self.execute(ActionMotionReq::PushExternal { name, delta }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 运行期覆盖基础属性；非法值拒绝。
    fn set_attributes(&self, name: &str, attrs: &CharacterAttributesDto) -> bool {
        matches!(
            self.execute(ActionMotionReq::SetAttributes { name, attrs }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 设置规则覆盖（`None` = 清除）。
    fn set_rule_override(&self, name: &str, rule: Option<&MotionRuleDto>) -> bool {
        matches!(
            self.execute(ActionMotionReq::SetRuleOverride { name, rule }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 设置持久基础频道；非法 / 超 64 个拒绝。
    fn set_channels(&self, name: &str, channels: &[String]) -> bool {
        matches!(
            self.execute(ActionMotionReq::SetChannels { name, channels }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 设置独立可见性频道（`None` 或空 = 跟随生效碰撞频道）。
    fn set_view_channels(&self, name: &str, channels: Option<&[String]>) -> bool {
        matches!(
            self.execute(ActionMotionReq::SetViewChannels { name, channels }),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 是否有同名 actor 绑定（轻量查询，避免 legacy 冲突检查时构造完整状态）。
    fn has_actor(&self, name: &str) -> bool {
        self.state(name).is_some()
    }

    /// 丢弃全部绑定（场景重载 / 热重载时调用）。
    fn clear(&self) -> bool {
        matches!(
            self.execute(ActionMotionReq::Clear),
            ActionMotionRsp::Bool(true)
        )
    }

    /// 读取运行态；未绑定返回 `None`。
    fn state(&self, name: &str) -> Option<MotionStateDto> {
        match self.execute(ActionMotionReq::State { name }) {
            ActionMotionRsp::State(s) => Some(*s),
            _ => None,
        }
    }

    /// 全局累计统计。
    fn stats(&self) -> MotionStatsDto {
        match self.execute(ActionMotionReq::Stats) {
            ActionMotionRsp::Stats(s) => s,
            _ => MotionStatsDto::default(),
        }
    }

    /// 写回模式。
    fn writeback_mode(&self) -> WritebackModeDto {
        match self.execute(ActionMotionReq::WritebackMode) {
            ActionMotionRsp::WritebackMode(m) => m,
            _ => WritebackModeDto::default(),
        }
    }

    /// 主视角 actor 的生效视野频道（runtime → render 单视图同步用）。
    ///
    /// 未绑定 / 未注入时为 `None`，运行时回落到 `ChannelMask::DEFAULT`。
    fn primary_view_channels(&self) -> Option<ChannelMask> {
        None
    }

    /// 多视图/分屏：按 actor 名升序返回各绑定 actor 的生效视野频道（默认空）。
    fn actor_view_channels(&self) -> Vec<(String, ChannelMask)> {
        Vec::new()
    }
}

pub use super::action_motion_null::NullActionMotionHost;
