//! `character.*` 六条命令的参数承载（M2-B01）。
//!
//! 协议层**零引擎依赖**，所以这里不出现 `CharacterSpec` / `Node`：五个参数各自
//! `Option<f32>`，由宿主决定「没给 = 缺省值」还是「保持现值」——
//! `character.create` 与 `character.config` 用的是同一个结构，**语义差别只在宿主**：
//!
//! * `create`：控制器不存在就按「给了的字段 + 缺省值」建，已存在则等价于 `config`。
//! * `config`：**只改给了的字段**，没给的保持现值（脚本调参不必回读再回写全量）。
//!
//! # M4 三条的回包契约与拒绝口径
//!
//! `character.mode` / `character.hover` / `character.flight` 共用一份回包骨架：
//! `{ "node": String, "mode": String, "blend": f32, "hoverTargetY": f32 | null,
//! "hoverError": f32, "hover": { ... 七个悬停参数 } }`。因此切完模式 / 改完悬停
//! 顺手就把生效后的运行态回给调用方，省掉一次往返读。
//!
//! 三条共同的三处刻意为：
//!
//! * **只动宿主侧运行态**，场景与 `state_hash` 前后必须一致——模式不是场景属性。
//! * `mode` 回的是宿主**实际生效**的规范名（`"walking"` / `"flying"`），不是入参
//!   原样：传 `"fly"` 要能看出它归一到 `"flying"`。
//! * `character.hover` 参数非法（容差非正、窗口倒挂、目标越界）时**整次拒绝**回
//!   `INVALID_PARAMS`，不做「能用的部分先用上」：七个值互相约束，半生效的窗口会让
//!   求解器算出互相打架的修正，症状出现在几帧之后，追不回这次调用。
//! * `hoverTargetY` 显式给 `null` 而不是 0：悬停锚点只在飞行时才有意义，用 0 冒充
//!   会被读成「锚在世界原点」。
//!
//! //! 参数名一律 camelCase（`slopeLimitDeg` / `stepHeight` / `snapDistance`），与
//! `physics.*` 的 `maxDistance` 同一口径；Rust 侧 snake_case。两边不做自动映射，
//! 由 dispatch 层显式取名——协议字段名是要写进文档给人看的，隐式映射只会让
//! 「为什么我的参数没生效」多一种解释不清的可能。

/// `character.create` / `character.config` 的入参。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterBindQuery {
    /// 节点名（配置的真源是 `Node::character`）。
    pub node: String,
    /// 五个几何 / 手感参数；`None` = 按字段语义走缺省或保持现值。
    pub body: CharacterBodyParams,
}

/// 角色的五个可配参数（全 `Option`：缺省与否由宿主裁决）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharacterBodyParams {
    /// 胶囊半径（米）。
    pub radius: Option<f32>,
    /// 站高（米，脚底到头顶）。
    pub height: Option<f32>,
    /// 可行走坡度上限（度）。
    pub slope_limit_deg: Option<f32>,
    /// 可直接抬腿跨上的台阶高度（米）。
    pub step_height: Option<f32>,
    /// 下坡时贴地吸附的最大距离（米）。
    pub snap_distance: Option<f32>,
}

/// `character.step` 的入参：一步的意图与步长。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterStepQuery {
    /// 节点名。
    pub node: String,
    /// 水平意图方向（`[x, z]`，长度 0 = 原地）；缺省 = 原地。
    pub wish: [f32; 2],
    /// 是否请求起跳（只在着地时生效）。
    pub jump: bool,
    /// 步长（秒）；`None` = 宿主按固定帧长（1/60）走。
    pub dt: Option<f32>,
}

/// `character.state` 的入参：只有一个名字。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterNameQuery {
    /// 节点名。
    pub node: String,
}

/// `character.teleport` 的入参：落到一个脚底位置。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterTeleportQuery {
    /// 节点名。
    pub node: String,
    /// 目标**脚底**世界坐标（不是胶囊中心；换算由宿主按配置做）。
    pub position: [f32; 3],
}

/// `character.mode` 的入参：把某个控制器切到步行或飞行。
///
/// `mode` 是**文本**而不是枚举：协议层零引擎依赖，不能引 `r3e-character::MovementMode`；
/// 词表由宿主解析，写错就是一次参数错误。这一个入口同时服务两条轨——
/// 脚本显式调用（P2=C）与动画事件通知帧（P2=A），两者不该各有一套词表。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterModeQuery {
    /// 节点名。
    pub node: String,
    /// `"walking"` / `"flying"`（宿主侧大小写不敏感，允许 walk/fly 等简写）。
    pub mode: String,
}

/// `character.hover` 的入参：**全量**覆盖悬停与过渡参数。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterHoverQuery {
    /// 节点名。
    pub node: String,
    /// 七个参数一起给（理由同 `CharacterBindQuery`：半套悬停配置比写错更难查）。
    pub hover: CharacterHoverParams,
}

/// 悬停参数七个字段；全部必填。
///
/// 为什么不像几何参数那样 `Option`：几何字段的缺省值是**场景该有的样子**，
/// 只改一项很自然；悬停窗口的七个值互相约束（`min <= target <= max`），
/// 只给一半就算不出一个合法的窗口，`Option` 只会把「参数缺失」伪装成「保持现值」。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterHoverParams {
    /// 目标离地高度（米，脚底到地面）。
    pub target_height: f32,
    /// 容差（米）：偏差在带内不施加竖直修正。
    pub tolerance: f32,
    /// 窗口下界（米）。
    pub min_height: f32,
    /// 窗口上界（米）。
    pub max_height: f32,
    /// 位置误差 → 速度的比例刚度。
    pub stiff: f32,
    /// 竖直修正速度上限（米/秒）。
    pub max_rate: f32,
    /// 起降过渡时长（秒）；`0` = 硬切（不推荐，起降会跳变）。
    pub transition: f32,
}
