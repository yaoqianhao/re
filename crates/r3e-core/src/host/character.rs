//! 角色控制器能力面：脚本与宿主侧看到的角色接口（M2-B01）。
//!
//! 与 [`PhysicsHost`](super::physics::PhysicsHost) 同一套路：`r3e-core` 只声明
//! **诉求 / 应答 / 默认方法**，真实现落在 `r3e-character`，由装配层（运行时 /
//! 编辑器宿主）在构造 `ScriptHost` 时注入。这样 `r3e-script` 不会为了调角色而
//! 新增对 `r3e-character` 的依赖边（`xtask/dep_rules.json` 里 `r3e-script`
//! 的 allow 只有 `[core, doc, protocol]`）。
//!
//! 三条设计约束（改本文件前先读）：
//!
//! 1. **入参带 `&Node` 而不是只带名字**：配置的真值是场景里的
//!    [`Node::character`](crate::Node::character)，宿主内部只放配置的缓存副本。
//!    把 `&Node` 传进去，宿主就不会出现「场景改了配置、控制器还按旧的走」。
//! 2. **应答只用固定几种形态**：`Bool` / `State` / `Stats`，不返回
//!    `serde_json::Value`——`r3e-core` 不服侍协议层，序列化归 `r3e-protocol`。
//! 3. **默认实现永不解引用空指针也不 panic**：所有默认方法在「未接角色」
//!    时返回 `false` / `None` / 全零统计，脚本侧据此打印提示但流程不断。
//!    静默默认后端 [`NullCharacterHost`] 就是这条约束的落地形态。

use std::any::Any;

use crate::node::Node;

/// 角色控制器的运行态快照（只读、可复制、无句柄）。
///
/// 「位置」是**脚底**位置而非胶囊中心：步进结果直接拿去写 `Transform` 时不用再
/// 加减半个身高，少一类 off-by-half-height 的错。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharacterStateDto {
    /// 脚底世界坐标。
    pub position: [f64; 3],
    /// 竖直速度（上正下负）。
    pub vertical_speed: f64,
    /// 是否站在地面上（可用于决定能不能起跳）。
    pub grounded: bool,
    /// 最近一次步进是否被阻挡（撞墙）。
    pub blocked: bool,
}

/// 角色控制器的累计统计（诊断 / 门禁用）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharacterStatsDto {
    /// 当前登记在册的控制器数量。
    pub controllers: u64,
    /// 累计推进的步数。
    pub steps: u64,
    /// 累计被阻挡的步数（占 `steps` 的一部分）。
    pub blocked: u64,
    /// 累计跨过的台阶次数。
    pub step_ups: u64,
}

/// 悬停参数（M4 · P3=开放命令面的落点）。
///
/// 全部是「脚底离地高度」口径，不是胶囊中心也不是世界 y：地形起伏时目标高度
/// 跟着地表走，用世界 y 会让角色在斜坡上方越飞越低。
///
/// 为什么这组参数要在命令面开放而不是写成常量：§18.6 的验收带（0.15 m 阈值、
/// 容差内不振荡）在不同体型 / 不同扑翼幅度下取值差得多，冻成常量就得改代码重编；
/// 开放成命令，同一帧里脚本就能按当前资产调参，验收也不必为每个资产重出门禁版本。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoverDto {
    /// 悬停目标离地高度（米）。
    pub target_height: f64,
    /// 目标高度容差（米）：偏差落在容差内视为已到位，不再施加速度。
    pub tolerance: f64,
    /// 悬停高度下界（米），地形 / 高度场采样给出的 clamp 下限。
    pub min_height: f64,
    /// 悬停高度上界（米）。
    pub max_height: f64,
    /// 比例增益（1/秒）：偏差越大速度越大，无积分项，故不产生累积漂移。
    pub stiff: f64,
    /// 最大竖直速度（米/秒）：增益算出的速度按它封顶，避免远处瞬移贴位。
    pub max_rate: f64,
    /// 起降过渡时长（秒）。`0` 表示显式硬切。
    pub transition: f64,
}

impl Default for HoverDto {
    fn default() -> Self {
        Self {
            target_height: 0.9,
            tolerance: 0.005,
            min_height: 0.2,
            max_height: 3.0,
            stiff: 8.0,
            max_rate: 3.0,
            transition: 0.35,
        }
    }
}

/// 飞行状态的运行态快照（只读）。
///
/// `blend` 是过渡包络当前值：`0` 纯步行、`1` 纯飞行。对外暴露它而不是只报
/// `mode`，是因为「已经下令切飞行」和「已经切完」是两件事——断言起降无跳变要
/// 看的正是这段中间过程。
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterFlightDto {
    /// 目标模式名（`"walking"` / `"flying"`）。
    pub mode: String,
    /// 过渡包络当前值，`0..=1`。
    pub blend: f64,
    /// 当前悬停参数（回读，用于确认命令是否真的生效）。
    pub hover: HoverDto,
    /// 最近一帧的悬停目标脚底世界高度；未采样到地形且无锚点时为空。
    pub hover_target_y: Option<f64>,
    /// 最近一帧的悬停高度偏差（目标 - 实际，米）；步行态恒为 0。
    pub hover_error: f64,
}

/// 脚本对角色控制器的全部诉求。实现方只需给出 `execute`。
#[derive(Debug)]
pub enum CharReq<'a> {
    /// 按 `node` 里的配置建立或刷新控制器（幂等：同名重复调用只刷新配置）。
    Bind {
        /// 携带 [`crate::CharacterSpec`] 的节点。
        node: &'a Node,
    },
    /// 丢弃某个控制器的运行态。
    Unbind {
        /// 节点名。
        name: &'a str,
    },
    /// 推进一个固定步长。
    ///
    /// `wish` 是**水平**意图方向（世界 XY 对应引擎 XZ），长度会被归一化后当作
    /// 本步的完整步长处理；`jump` 只在着地时生效；`dt` 由调用方给（固定 1/60 是
    /// 运行时的口径，测试可自由缩短）。
    Step {
        /// 携带配置的节点（同时给出当前脚底位置与朝向）。
        node: &'a Node,
        /// 水平意图方向 `[x, z]`，长度 0 表示原地不动。
        wish: [f64; 2],
        /// 本步是否请求起跳。
        jump: bool,
        /// 步长（秒）。
        dt: f64,
    },
    /// 读取运行态。控制器不存在返回 `None`。
    State {
        /// 节点名。
        name: &'a str,
    },
    /// 直接落位（把竖直速度清零，用于传送/复活）。
    Teleport {
        /// 节点名。
        name: &'a str,
        /// 目标脚底位置。
        position: [f64; 3],
    },
    /// 按给定位移推进一次（脚本 `set_pos` / `move_by` 的执行层入口，§19 F08）。
    ///
    /// 与 [`Self::Teleport`] 的分界：`Teleport` 是「直接落位」，不看碰撞、不贴地，
    /// 归传送 / 复活这类合法越界用；`Nudge` 把 `delta` 当作本帧位移，走与
    /// [`Self::Step`] 完全相同的水平扫掠与竖直结算 —— 撞墙会被裁到贴面、
    /// 下落会被地形接住。脚本改位置必须走这条路，否则「脚本一挪就穿墙」无解。
    Nudge {
        /// 节点名。
        name: &'a str,
        /// 位移（世界空间，米）：水平与竖直分量都按执行层规则结算。
        delta: [f64; 3],
        /// 步长（秒）。仅用于竖直侧的时间换算，水平位移与它无关。
        dt: f64,
    },
    /// 读累计统计。
    Stats,
    /// 切换运动模式（M4 · P2=C 的落点）。`mode` 是文本，由实现方解析。
    ///
    /// 为什么走文本而不是枚举：`r3e-core` 不认识角色 crate 的 `MovementMode`，
    /// 而序列化归协议层；文本入口让脚本 / RPC / 动画通知三处共用同一条解析，
    /// 词表只维护在 `MovementMode::parse` 一处。
    SetMode {
        /// 节点名。
        name: &'a str,
        /// 目标模式文本（`walking` / `flying` 及同义词）。
        mode: &'a str,
    },
    /// 覆盖悬停参数（M4 · P3=开放命令面）。
    ///
    /// 全量覆盖而非增量：增量语义下「只想改目标高度」会把上一次设的容差留在
    /// 库里，跑两轮断言就对不上口径；全量给能让调用方把参数写成一行常量。
    SetHover {
        /// 节点名。
        name: &'a str,
        /// 新参数（全部字段生效）。
        hover: HoverDto,
    },
    /// 读飞行运行态（含过渡包络与悬停偏差）。
    Flight {
        /// 节点名。
        name: &'a str,
    },
    /// 读后端名（用于诊断「到底接没接真实现」）。
    Backend,
}

/// 诉求的应答。
#[derive(Debug, Clone, PartialEq)]
pub enum CharRsp {
    /// 成功 / 失败。
    Bool(bool),
    /// 运行态；`None` = 没有这个控制器。
    State(Option<CharacterStateDto>),
    /// 统计。
    Stats(CharacterStatsDto),
    /// 飞行运行态；`None` = 没有这个控制器。
    Flight(Option<CharacterFlightDto>),
    /// 文本（后端名）。
    Text(String),
}

/// 脚本与宿主侧看到的角色能力面。
///
/// 实现方只需要写 `execute` 与 `as_any`；下面全是默认方法，脚本 API 层与
/// 编辑器宿主统一走这些形态。
pub trait CharacterHost {
    /// 函数式适配器入口：`r3e-character` 用它把真实控制器接进来。
    fn execute(&self, req: CharReq<'_>) -> CharRsp;

    /// 让装配层能从 trait 背后取回自己的实现体（`as_any().downcast_ref()`）。
    fn as_any(&self) -> &dyn Any;

    /// 按节点的 `character` 配置建立/刷新控制器；节点没配置返回 `false`。
    fn bind(&self, node: &Node) -> bool {
        matches!(self.execute(CharReq::Bind { node }), CharRsp::Bool(true))
    }

    /// 丢弃控制器；不存在返回 `false`。
    fn unbind(&self, name: &str) -> bool {
        matches!(self.execute(CharReq::Unbind { name }), CharRsp::Bool(true))
    }

    /// 推进一步；控制器不存在返回 `None`（脚本侧据此提示「先 create」）。
    fn step(&self, node: &Node, wish: [f64; 2], jump: bool, dt: f64) -> Option<CharacterStateDto> {
        match self.execute(CharReq::Step {
            node,
            wish,
            jump,
            dt,
        }) {
            CharRsp::State(s) => s,
            _ => None,
        }
    }

    /// 读运行态。
    fn state(&self, name: &str) -> Option<CharacterStateDto> {
        match self.execute(CharReq::State { name }) {
            CharRsp::State(s) => s,
            _ => None,
        }
    }

    /// 直接落位；控制器不存在返回 `false`。
    fn teleport(&self, name: &str, position: [f64; 3]) -> bool {
        matches!(
            self.execute(CharReq::Teleport { name, position }),
            CharRsp::Bool(true)
        )
    }

    /// 按给定位移推进一次，返回结算后的运行态；控制器不存在返回 `None`。
    ///
    /// 返回的是**执行层结算后**的位置，不是调用方想要的落点：脚本侧必须用这个
    /// 返回值写回场景，否则「撞墙了但节点还在墙里」——把执行层的结论丢掉，
    /// 等于绕过了执行层。
    fn nudge(&self, name: &str, delta: [f64; 3], dt: f64) -> Option<CharacterStateDto> {
        match self.execute(CharReq::Nudge { name, delta, dt }) {
            CharRsp::State(s) => s,
            _ => None,
        }
    }

    /// 累计统计。
    fn stats(&self) -> CharacterStatsDto {
        match self.execute(CharReq::Stats) {
            CharRsp::Stats(s) => s,
            _ => CharacterStatsDto::default(),
        }
    }

    /// 切换运动模式；模式文本无法解析或控制器不存在返回 `false`。
    ///
    /// 注意「无法解析」与「不存在」在这里合并成同一个 `false`：脚本层靠先
    /// `character_state` 判断控制器在不在，模式词表则是编译期常量，写错属于
    /// 脚本 bug 而非运行期状况，不值得为它单开一种应答形态。
    fn set_mode(&self, name: &str, mode: &str) -> bool {
        matches!(
            self.execute(CharReq::SetMode { name, mode }),
            CharRsp::Bool(true)
        )
    }

    /// 覆盖悬停参数；参数非法（容差非正、下界大于上界等）返回 `false`。
    ///
    /// 非法参数不写进控制器：留着会让下一帧求解器算出 NaN 速度，整帧位置被污染，
    /// 且症状出现在离调用点很远的地方。宁可这一次设置失败。
    fn set_hover(&self, name: &str, hover: HoverDto) -> bool {
        matches!(
            self.execute(CharReq::SetHover { name, hover }),
            CharRsp::Bool(true)
        )
    }

    /// 读飞行运行态。
    fn flight(&self, name: &str) -> Option<CharacterFlightDto> {
        match self.execute(CharReq::Flight { name }) {
            CharRsp::Flight(f) => f,
            _ => None,
        }
    }

    /// 后端名；未接真实实现时为 `"none"`。
    fn backend(&self) -> String {
        match self.execute(CharReq::Backend) {
            CharRsp::Text(t) => t,
            _ => "none".to_string(),
        }
    }
}

/// 空实现：一切诉求都回「没有」，不报错、不 panic。
///
/// 用于三类场景：单测 / 编辑器不装配角色 / `r3e-script` 的三个便利构造函数
/// （`ScriptHost::new` 等不显式给角色的入口）。真装配走
/// `ScriptHost::new_with_character`。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullCharacterHost;

impl NullCharacterHost {
    /// 构造。
    pub const fn new() -> Self {
        Self
    }
}

impl CharacterHost for NullCharacterHost {
    fn execute(&self, req: CharReq<'_>) -> CharRsp {
        match req {
            CharReq::State { .. } => CharRsp::State(None),
            CharReq::Stats => CharRsp::Stats(CharacterStatsDto::default()),
            CharReq::Flight { .. } => CharRsp::Flight(None),
            CharReq::Backend => CharRsp::Text("none".to_string()),
            CharReq::Bind { .. }
            | CharReq::Unbind { .. }
            | CharReq::Step { .. }
            | CharReq::SetMode { .. }
            | CharReq::SetHover { .. } => CharRsp::Bool(false),
            CharReq::Teleport { .. } => CharRsp::Bool(false),
            // `Nudge` 走 `State` 应答（没有控制器时就是 `State(None)`）：
            // 空实现不能回 `Bool`，否则脚本侧分不清「挪了 0 米」和「压根没控制器」。
            CharReq::Nudge { .. } => CharRsp::State(None),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 闭包即适配器：`F: Fn(CharReq) -> CharRsp` 直接就是一个角色后端。
///
/// 与 [`PhysicsHost`](super::physics::PhysicsHost) / 音频同一约定，测试里写一个
/// 闭包就是一套后端，不必为每个用例建结构体。
impl<F> CharacterHost for F
where
    F: for<'a> Fn(CharReq<'a>) -> CharRsp + 'static,
{
    fn execute(&self, req: CharReq<'_>) -> CharRsp {
        self(req)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_with_spec() -> Node {
        let mut n = Node::new(1, "hero");
        n.character = Some(crate::CharacterSpec::default());
        n
    }

    #[test]
    fn 空实现一律回否且不panic() {
        let host = NullCharacterHost::new();
        let node = node_with_spec();
        assert!(!host.bind(&node));
        assert!(!host.unbind("hero"));
        assert!(host.step(&node, [1.0, 0.0], false, 1.0 / 60.0).is_none());
        assert!(host.state("hero").is_none());
        assert!(!host.teleport("hero", [0.0, 0.0, 0.0]));
        assert_eq!(host.stats(), CharacterStatsDto::default());
        assert_eq!(host.backend(), "none");
    }

    #[test]
    fn 空实现的飞行面一律回否() {
        let host = NullCharacterHost::new();
        assert!(!host.set_mode("hero", "flying"));
        assert!(!host.set_hover("hero", HoverDto::default()));
        assert!(host.flight("hero").is_none());
    }

    #[test]
    fn 悬停默认参数自身合法() {
        let h = HoverDto::default();
        assert!(h.min_height <= h.target_height && h.target_height <= h.max_height);
        assert!(h.tolerance > 0.0 && h.stiff > 0.0 && h.max_rate > 0.0);
        assert!(h.transition >= 0.0);
    }

    #[test]
    fn 空实现可以downcast() {
        let host = NullCharacterHost::new();
        assert!(host.as_any().downcast_ref::<NullCharacterHost>().is_some());
    }
}
