//! `CharacterHost` 的**实现**（M2-B01）：把 [`KinematicSolver`] 接成脚本 / 宿主侧能力面。
//!
//! 能力 trait 住在 `r3e-core::host`（公共契约层），本文件是唯一实现点：
//! 「场景配置 → 控制器」「意图 → 一帧位移」「属性面板 → 运行态快照」三处转换
//! 全部集中在这一个 `match` 里，`r3e-script` 因此不必认识 `CharacterConfig` /
//! `CharacterState` / `Physics` 等本 crate 与 physics 的类型。
//!
//! 三条纪律（与 crate 文档的边界一致，改之前先读）：
//!
//! 1. **本文件不写场景**：`step` 只回新的脚底位置，写回 `Transform` 是宿主的活
//!    （`r3e-editor-host` / `r3e-runtime`）。控制器一旦自己写场景，
//!    「拖拽角色后它自己弹回去」这类问题的责任就说不清了。
//! 2. **配置以场景为真值**：每次 `bind` / `step` 都比对 `Node::character`，
//!    不一致就按场景刷新 `CharacterConfig`，但**保留运行态**——编辑器里改个身高
//!    不该把正在跑的角色传回出发点。
//! 3. **只认端口、不认门面**：物理以 `Rc<dyn PhysicsQueryPort>` 注入。装配层手里
//!    那个共享槽位由 `r3e-physics` 侧 `impl PhysicsQueryPort for RefCell<Physics>`
//!    接成端口，本 crate 因此不认识 `Physics` 具体类型（`doc-gate` 规则 8 看守）。

use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use glam::Vec3;
use r3e_core::host::{
    CharReq, CharRsp, CharacterFlightDto, CharacterHost, CharacterStateDto, CharacterStatsDto,
    HoverDto,
};
use r3e_core::{CharacterSpec, Node};
use r3e_physics::port::{Capsule, CharacterPort, MoveIntent, MoveOutcome, PhysicsQueryPort};

use crate::config::{CharacterConfig, HoverConfig, MovementMode};
use crate::contract::CharacterSolver;
use crate::state::CharacterState;
use crate::step::{KinematicSolver, EXTERNAL_MAX_STEP};

/// 后端名：如实告诉调用方「接的是运动学求解器」。
const BACKEND: &str = "kinematic";

/// 查询胶囊的皮肤宽度占半径的比例（方案 §18.5.3 给的经验值 10%）。
///
/// 为什么不写进 [`CharacterConfig::default`]：默认值是**所有**调用方（含几十条
/// 几何判据）的基准，一处改动会让贴墙距离、起点重叠判定整体漂移 0.03 米，
/// 排查成本远大于收益。运行态需要这份余量（贴墙不抖、起点不误判成卡住），
/// 所以在「场景配置 → 求解器配置」这一层显式打开，改动范围只到真宿主。
const SKIN_RATIO: f32 = 0.1;

/// 场景配置 → 求解器配置。
///
/// 运动常量（速度 / 跳跃 / 重力）暂用 [`CharacterConfig::default`]：
/// B 系列只让几何参数可配置，把速度也放开会让「同一场景两次回放差一格」
/// 变成常态，先收在常量里（后续卡若要做参数化，从这里加字段）。
fn config_of(spec: &CharacterSpec) -> CharacterConfig {
    CharacterConfig {
        radius: spec.radius,
        height: spec.height,
        max_slope_deg: spec.slope_limit_deg,
        step_height: spec.step_height,
        snap_distance: spec.snap_distance,
        max_penetration: spec.max_penetration,
        ..CharacterConfig::default()
    }
    .with_skin_ratio(SKIN_RATIO)
}

/// 节点的出生脚底坐标。
///
/// `world` 是**缓存矩阵**：调用方没跑过 `update_world_transforms` 时它是
/// `IDENTITY`，`world_position()` 会返回原点 —— 症状是「角色永远出生在世界原点」，
/// 而且只在「先建角色、后刷新场景」的顺序下复现。所以这里做一次保守回退：
/// 根节点、或缓存明显没刷过（世界平移为 0、本地不为 0）时用本地位置。
fn feet_of(node: &Node) -> Vec3 {
    let local = node.transform.position;
    let world = node.world_position();
    if node.parent.is_none() || (world == Vec3::ZERO && local != Vec3::ZERO) {
        local
    } else {
        world
    }
}

/// 一个角色的控制器：配置 + 运行态。
struct Ctrl {
    /// 场景里那份配置的副本，用来判「编辑器改过没有」。
    spec: CharacterSpec,
    config: CharacterConfig,
    state: CharacterState,
}

/// 公共契约里的悬停参数 → 求解器配置。
///
/// 两层结构不是重复：`HoverDto` 住 `r3e-core`（脚本 / RPC 只认识它），
/// `HoverConfig` 住本 crate（求解器只认识它），中间这一跳是分层代价，
/// 换来 `r3e-script` 不必依赖 `r3e-character`。
fn hover_of(dto: HoverDto) -> HoverConfig {
    HoverConfig {
        target_height: dto.target_height as f32,
        tolerance: dto.tolerance as f32,
        min_height: dto.min_height as f32,
        max_height: dto.max_height as f32,
        stiff: dto.stiff as f32,
        max_rate: dto.max_rate as f32,
    }
}

/// 求解器配置 → 公共契约里的悬停参数（回读用）。
fn hover_dto_of(cfg: &HoverConfig, transition: f32) -> HoverDto {
    HoverDto {
        target_height: cfg.target_height as f64,
        tolerance: cfg.tolerance as f64,
        min_height: cfg.min_height as f64,
        max_height: cfg.max_height as f64,
        stiff: cfg.stiff as f64,
        max_rate: cfg.max_rate as f64,
        transition: transition as f64,
    }
}

/// 累计统计与全部控制器。
#[derive(Default)]
struct Inner {
    ctrls: BTreeMap<String, Ctrl>,
    /// 待消费的外力位移（按节点名），每帧取走一次。
    ///
    /// 用「累积 + 取走」而不是「每帧由调用方直接传」：击退 / 风 / 载具拖带的
    /// 生产者散落在脚本、战斗、物理多个子系统，它们手里不该有 `MoveIntent`；
    /// 攒到一次求解里叠加，也避免同一帧多次推动被扫掠重复裁剪。
    pending_external: BTreeMap<String, Vec3>,
    steps: u64,
    blocked: u64,
    step_ups: u64,
}

impl Inner {
    fn snapshot(ctrl: &Ctrl) -> CharacterStateDto {
        CharacterStateDto {
            position: [
                ctrl.state.feet.x as f64,
                ctrl.state.feet.y as f64,
                ctrl.state.feet.z as f64,
            ],
            vertical_speed: ctrl.state.velocity_y as f64,
            grounded: ctrl.state.grounded,
            blocked: ctrl.state.blocked,
        }
    }
}

/// 角色控制器门面：宿主与脚本共用的那一个「角色系统」。
///
/// 与 `r3e-physics` 的 `PhysicsFacade` 同一套路：与真门面共享同一个后端，
/// `Rc<RefCell<_>>` 里放运行态，`CharacterHost` 的方法全是 `&self`，
/// 所以内部可变性是必需的。物理侧只以端口形态持有，见文件头第 3 条。
pub struct CharacterRuntime {
    physics: Rc<dyn PhysicsQueryPort>,
    solver: KinematicSolver,
    inner: RefCell<Inner>,
}

impl CharacterRuntime {
    /// 用共享的物理槽位建一个角色系统。
    ///
    /// 装配层把 `Rc<RefCell<Physics>>` 直接传进来即可：`r3e-physics` 为
    /// `RefCell<Physics>` 实现了端口 trait，`Rc<P>` 到 `Rc<dyn PhysicsQueryPort>`
    /// 是自动强制转换。泛型 `P` 只受端口 trait 约束，本 crate 因此仍不认识
    /// `Physics` 具体类型。
    pub fn new<P: PhysicsQueryPort + 'static>(physics: Rc<P>) -> Self {
        let physics: Rc<dyn PhysicsQueryPort> = physics;
        Self {
            physics,
            solver: KinematicSolver,
            inner: RefCell::new(Inner::default()),
        }
    }

    /// 包成能力面。返回 `Rc<dyn CharacterHost>`，装配层只需要 trait。
    ///
    /// 名字不叫 `new`：返回的不是 `Self`，`clippy::new_ret_no_self` 会拦。
    pub fn wrap<P: PhysicsQueryPort + 'static>(physics: Rc<P>) -> Rc<dyn CharacterHost> {
        Rc::new(Self::new(physics))
    }

    /// 当前登记在册的角色数量（诊断用；`stats()` 也能拿到）。
    pub fn controller_count(&self) -> usize {
        self.inner.borrow().ctrls.len()
    }

    /// 给某个角色追加一次外力位移（世界空间，米），下一帧求解时消费。
    ///
    /// 累积语义：同一帧多次调用会相加；竖直分量同样走竖直结算，所以「向上击飞」
    /// 也会被顶棚挡住，不会穿出屋顶。返回 `false` 表示该名字没有控制器，
    /// 调用方（战斗 / 环境系统）据此判断是否算错了对象，而不是静默丢弃。
    pub fn push_external(&self, name: &str, delta: Vec3) -> bool {
        let mut inner = self.inner.borrow_mut();
        if !inner.ctrls.contains_key(name) {
            return false;
        }
        let slot = inner
            .pending_external
            .entry(name.to_string())
            .or_insert(Vec3::ZERO);
        *slot += delta;
        true
    }

    /// 按节点配置建立/刷新控制器。返回是否成功建立。
    fn bind(&self, node: &Node) -> bool {
        let Some(spec) = node.character.clone() else {
            return false;
        };
        // 非法配置不建控制器：宁可在编辑器里看到「建不起来」，
        // 也不要让一个半径为 0 的角色每帧算出 NaN 后污染整帧。
        if spec.validate().is_err() {
            return false;
        }
        let mut inner = self.inner.borrow_mut();
        match inner.ctrls.get_mut(&node.name) {
            // 幂等：重复 bind 只刷新配置，位置与速度不动。
            Some(ctrl) => {
                ctrl.config = config_of(&spec);
                ctrl.spec = spec;
            }
            None => {
                inner.ctrls.insert(
                    node.name.clone(),
                    Ctrl {
                        config: config_of(&spec),
                        spec,
                        // 初始脚底取节点的世界位置（缓存没刷新时回退本地位置，
                        // 理由见 [`feet_of`]）。
                        state: CharacterState::new(feet_of(node)),
                    },
                );
            }
        }
        true
    }

    /// 推进一帧；没有控制器返回 `None`（调用方据此提示「先 create」）。
    fn step(&self, node: &Node, wish: [f64; 2], jump: bool, dt: f64) -> Option<CharacterStateDto> {
        let mut inner = self.inner.borrow_mut();

        // 外力每帧取走一次：留在表里会变成「越滚越快」的隐形推力。
        let external = inner
            .pending_external
            .remove(&node.name)
            .unwrap_or(Vec3::ZERO);

        // 控制器只在这一块里可变借用：借完就把快照拿出来，统计字段才能再借一次。
        let (snapshot, blocked, step_up) = {
            let ctrl = inner.ctrls.get_mut(&node.name)?;

            // 配置漂移：以场景为准刷新，保留运行态。
            if let Some(spec) = node.character.clone() {
                if spec != ctrl.spec && spec.validate().is_ok() {
                    ctrl.config = config_of(&spec);
                    ctrl.spec = spec;
                }
            }

            let intent = MoveIntent {
                wish_dir: Vec3::new(wish[0] as f32, 0.0, wish[1] as f32),
                jump,
                external,
                ..Default::default()
            };
            let port: &dyn PhysicsQueryPort = &*self.physics;
            // TEMP-DIAG（定位真窗口不贴地，定位后删除）
            {
                use std::cell::Cell;
                thread_local!(static N: Cell<u32> = const { Cell::new(0) });
                N.with(|n| {
                    let i = n.get();
                    if i < 5 {
                        n.set(i + 1);
                        let f = ctrl.state.feet;
                        let g = r3e_physics::port::GroundPort::sample_ground(port, f.x, f.z);
                        eprintln!(
                            "[diag] i={i} feet={:?} vy={} ground_some={}",
                            f,
                            ctrl.state.velocity_y,
                            g.is_some()
                        );
                    }
                });
            }
            let outcome = self
                .solver
                .step(&ctrl.config, &mut ctrl.state, intent, dt as f32, port);
            (Inner::snapshot(ctrl), outcome.blocked, outcome.step_up)
        };

        // 位置与落地状态已由求解器写回 `CharacterState`，这里只补统计。
        inner.steps += 1;
        if blocked {
            inner.blocked += 1;
        }
        if step_up > 0.0 {
            inner.step_ups += 1;
        }
        Some(snapshot)
    }

    /// 按给定位移推进一次（§19 F08）：走与 [`Self::step`] 同一套水平扫掠与竖直结算，
    /// 但**不碰**竖直速度、运动模式包络与外力队列。
    ///
    /// 为什么不能直接复用 `step`（把位移塞进 `external`）：`step` 的竖直分支会先做
    /// 重力积分再结算，脚本 `set_pos(x, y, z)` 就会「落到 y 之后立刻再掉一截」；
    /// 而且 `external` 会被 [`EXTERNAL_MAX_STEP`] 截断成 8 米，`set_pos` 到 20 米外的
    /// 用法会静默变成只挪 8 米。这里的处理办法是**分段**推进（每段 ≤ 8 米），
    /// 段与段之间不积速度，位移总量因此完整，而穿墙概率仍按单段距离控制。
    ///
    /// 三个刻意关掉的能力，每个都对应一次具体症状：
    /// * **不跨台阶**（`max_step = 0`）：台阶是「脚下有实面时主动抬升」，格定位移没有
    ///   这个语义；放开会让贴墙的一帧位移莫名抬高一个台阶高度。
    /// * **不吸附**（`snap = 0`）：`move_by(y = -0.5)` 会被吸附吃掉，「想下沉却不下沉」。
    /// * **不写 `velocity_y`**：`set_pos` 不是「从这儿继续掉」，速度留给后续 `step` 解算。
    fn nudge(&self, name: &str, delta: Vec3, dt: f32) -> Option<CharacterStateDto> {
        let mut inner = self.inner.borrow_mut();
        let (snapshot, blocked_any, step_up_any) = {
            let ctrl = inner.ctrls.get_mut(name)?;
            let port: &dyn PhysicsQueryPort = &*self.physics;
            let dt = if dt.is_finite() && dt > 0.0 {
                dt.min(crate::MAX_DT)
            } else {
                crate::FIXED_DT
            };
            // 非有限位移整段丢弃：一帧 NaN 会把脚底坐标污染成永久 NaN，
            // 之后所有胶囊查询都回「不可站」，症状离调用点很远。
            let mut remaining = if delta.is_finite() { delta } else { Vec3::ZERO };
            let mut center = ctrl.state.center(&ctrl.config);
            let mut grounded = ctrl.state.grounded;
            let mut normal = ctrl.state.ground_normal;
            let mut blocked_any = false;
            let mut step_up_any = 0.0f32;

            while remaining.length_squared() > 0.0 {
                let len = remaining.length();
                let chunk = if len > EXTERNAL_MAX_STEP {
                    remaining * (EXTERNAL_MAX_STEP / len)
                } else {
                    remaining
                };
                remaining -= chunk;

                let capsule = ctrl.config.capsule(center);
                let horiz = Vec3::new(chunk.x, 0.0, chunk.z);
                let mut after_h = capsule;
                if horiz.length_squared() > 0.0 {
                    let (next, blocked, step_up) = port.move_horizontal(
                        &capsule,
                        horiz.normalize_or_zero(),
                        horiz.length(),
                        0.0,
                        ctrl.config.min_up_dot(),
                    );
                    after_h = Capsule::new(next, capsule.half_height, capsule.radius);
                    blocked_any |= blocked;
                    step_up_any = step_up_any.max(step_up);
                    // 贴墙即停：脚本挪 10 米撞墙就该停在墙面，不能把剩余位移
                    // 交给下一段「沿着墙滑」——那等于给脚本偷偷加了滑动语义。
                    if blocked {
                        center = next;
                        break;
                    }
                }
                if chunk.y == 0.0 {
                    // 竖直分量为 0 只做一次落地探测：位置不变，`grounded` 刷新到当下，
                    // 免得「脚本挪完角色还拿着 3 帧前的落地状态」。
                    let (next, g, n) = port.settle_vertical(&after_h, 0.0, dt, 0.0);
                    center = next;
                    grounded = g;
                    normal = n;
                } else {
                    // 手里是位移、端口要速度：`chunk.y / dt` 换算后 `settle_vertical`
                    // 内部再做 `速度 * dt` 正好还原成本段位移。
                    let speed = chunk.y / dt;
                    let (next, g, n) = port.settle_vertical(&after_h, speed, dt, 0.0);
                    center = next;
                    grounded = g;
                    normal = n;
                }
            }

            let grounded = grounded && ctrl.config.is_walkable(normal);
            ctrl.state.apply(
                &ctrl.config,
                &MoveOutcome {
                    position: center,
                    grounded,
                    ground_normal: if grounded { normal } else { Vec3::ZERO },
                    blocked: blocked_any,
                    step_up: step_up_any,
                    contacts: [r3e_physics::port::ContactHit::default(); 4],
                    contact_count: 0,
                    filter_unsupported: false,
                },
            );
            (Inner::snapshot(ctrl), blocked_any, step_up_any)
        };

        // 统计口径：`nudge` **不计** `steps`（那不是一帧物理推进，把它算进去会让
        // 「每秒步数」这条断言凭空变高），但被挡与台阶抬升如实记账 ——
        // 「脚本挪不动」要靠 `blocked` 计数才查得出来。
        if blocked_any {
            inner.blocked += 1;
        }
        if step_up_any > 0.0 {
            inner.step_ups += 1;
        }
        Some(snapshot)
    }
}

impl CharacterHost for CharacterRuntime {
    fn execute(&self, req: CharReq<'_>) -> CharRsp {
        match req {
            CharReq::Bind { node } => CharRsp::Bool(self.bind(node)),
            CharReq::Unbind { name } => {
                let mut inner = self.inner.borrow_mut();
                // 外力跟着控制器一起走：解绑后留着，同名新角色一上场就被上一轮
                // 的击退推一下，属于最难查的那种「只在复活瞬间出现」的位移。
                inner.pending_external.remove(name);
                CharRsp::Bool(inner.ctrls.remove(name).is_some())
            }
            CharReq::Step {
                node,
                wish,
                jump,
                dt,
            } => CharRsp::State(self.step(node, wish, jump, dt)),
            CharReq::State { name } => {
                let inner = self.inner.borrow();
                CharRsp::State(inner.ctrls.get(name).map(Inner::snapshot))
            }
            CharReq::Nudge { name, delta, dt } => CharRsp::State(self.nudge(
                name,
                Vec3::new(delta[0] as f32, delta[1] as f32, delta[2] as f32),
                dt as f32,
            )),
            CharReq::Teleport { name, position } => {
                let mut inner = self.inner.borrow_mut();
                match inner.ctrls.get_mut(name) {
                    Some(ctrl) => {
                        // 与 `CharacterState::teleport` 同义：速度与落地状态一并清零，
                        // 否则「传送到空中」会带着上一段的下坠速度立刻再落一截。
                        ctrl.state.teleport(Vec3::new(
                            position[0] as f32,
                            position[1] as f32,
                            position[2] as f32,
                        ));
                        CharRsp::Bool(true)
                    }
                    None => CharRsp::Bool(false),
                }
            }
            CharReq::Stats => {
                let inner = self.inner.borrow();
                CharRsp::Stats(CharacterStatsDto {
                    controllers: inner.ctrls.len() as u64,
                    steps: inner.steps,
                    blocked: inner.blocked,
                    step_ups: inner.step_ups,
                })
            }
            CharReq::SetMode { name, mode } => {
                // 解析失败与控制器不存在都回 `false`：词表是编译期常量，
                // 写错属于脚本 bug，不需要运行期另一种应答形态（见 trait 文档）。
                match MovementMode::parse(mode) {
                    Some(want) => {
                        let mut inner = self.inner.borrow_mut();
                        match inner.ctrls.get_mut(name) {
                            Some(ctrl) => {
                                // 只改终态，**不动** `state.mode_blend`：
                                // 包络从当前值出发推进，切回步行时不会一帧掉回地面。
                                ctrl.config.movement_mode = want;
                                CharRsp::Bool(true)
                            }
                            None => CharRsp::Bool(false),
                        }
                    }
                    None => CharRsp::Bool(false),
                }
            }
            CharReq::SetHover { name, hover } => {
                let cfg = hover_of(hover);
                let transition = hover.transition as f32;
                let mut inner = self.inner.borrow_mut();
                match inner.ctrls.get_mut(name) {
                    Some(ctrl) => {
                        // 先在副本上整体校验再落地：只让「本次参数非法」挡住本次设置，
                        // 不与控制器里其它历史字段连坐，也不会留下半生效的配置。
                        let mut probe = ctrl.config;
                        probe.hover = cfg;
                        probe.mode_transition = transition;
                        if probe.validate().is_err() {
                            CharRsp::Bool(false)
                        } else {
                            ctrl.config = probe;
                            CharRsp::Bool(true)
                        }
                    }
                    None => CharRsp::Bool(false),
                }
            }
            CharReq::Flight { name } => {
                let inner = self.inner.borrow();
                CharRsp::Flight(inner.ctrls.get(name).map(|ctrl| CharacterFlightDto {
                    mode: ctrl.config.movement_mode.as_str().to_string(),
                    blend: ctrl.state.mode_blend as f64,
                    hover: hover_dto_of(&ctrl.config.hover, ctrl.config.mode_transition),
                    hover_target_y: ctrl.state.hover_target_y.map(|y| y as f64),
                    hover_error: ctrl.state.hover_error as f64,
                }))
            }
            CharReq::Backend => CharRsp::Text(BACKEND.to_string()),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 空端口：本文件的用例只验「配置 / 运行态 / 统计」的搬运，不验几何，
    /// 所以后端一律「什么都扫不到」——这恰好是「站不住但也不崩」的最坏情况。
    struct NullPort;

    impl r3e_physics::port::RaycastPort for NullPort {
        fn cast_ray(
            &self,
            _ray: &r3e_physics::port::CastRay,
        ) -> Option<r3e_physics::port::PortHit> {
            None
        }
    }

    impl r3e_physics::port::CapsulePort for NullPort {
        fn capsule_overlap(
            &self,
            _c: &r3e_physics::port::Capsule,
        ) -> Vec<r3e_physics::port::PortHit> {
            Vec::new()
        }

        fn capsule_sweep(
            &self,
            _c: &r3e_physics::port::Capsule,
            _dir: glam::Vec3,
            _max: f32,
        ) -> Option<r3e_physics::port::PortHit> {
            None
        }
    }

    impl r3e_physics::port::GroundPort for NullPort {
        fn sample_ground(&self, _x: f32, _z: f32) -> Option<r3e_physics::port::GroundSample> {
            None
        }
    }

    impl r3e_physics::port::PhysicsQueryPort for NullPort {
        fn port_caps(&self) -> r3e_physics::port::PortCaps {
            r3e_physics::port::PortCaps::NONE
        }
    }

    fn runtime() -> CharacterRuntime {
        CharacterRuntime::new(Rc::new(NullPort))
    }

    fn hero(spec: CharacterSpec) -> Node {
        let mut n = Node::new(1, "hero");
        n.character = Some(spec);
        n
    }

    /// 没配置的节点建不起来；配置合法的能建，且起步位置取节点世界坐标。
    #[test]
    fn bind_requires_valid_spec() {
        let rt = runtime();
        let plain = Node::new(2, "box");
        assert!(!rt.bind(&plain));
        assert_eq!(rt.controller_count(), 0);

        let mut node = hero(CharacterSpec::new());
        node.transform.position = glam::Vec3::new(1.0, 2.0, 3.0);
        assert!(rt.bind(&node));
        assert_eq!(rt.controller_count(), 1);
        let st = rt.state("hero").expect("控制器已建立");
        assert_eq!(st.position, [1.0, 2.0, 3.0]);
        // 新角色第一帧必须自己踩一次地，不能凭「看起来在地面上」直接给跳跃许可。
        assert!(!st.grounded);
    }

    /// 重复 bind 幂等：只刷新配置，不重置位置。
    #[test]
    fn bind_is_idempotent_and_keeps_state() {
        let rt = runtime();
        let node = hero(CharacterSpec::new());
        assert!(rt.bind(&node));
        assert!(rt.teleport("hero", [5.0, 0.0, 0.0]));

        let mut taller = CharacterSpec::new();
        taller.height = 1.2;
        let node2 = hero(taller);
        assert!(rt.bind(&node2));
        assert_eq!(rt.controller_count(), 1);
        assert_eq!(rt.state("hero").unwrap().position, [5.0, 0.0, 0.0]);
    }

    /// 未 bind 就 step：回 `None`，不 panic、不偷偷建一个。
    #[test]
    fn step_without_controller_is_none() {
        let rt = runtime();
        let node = hero(CharacterSpec::new());
        assert!(rt.step(&node, [1.0, 0.0], false, 1.0 / 60.0).is_none());
        assert_eq!(rt.stats().steps, 0);
    }

    /// 推进一帧会计数；dt 非法时求解器原地不动，但仍算一次调用。
    #[test]
    fn step_counts_and_rejects_bad_dt() {
        let rt = runtime();
        let node = hero(CharacterSpec::new());
        assert!(rt.bind(&node));
        let before = rt.state("hero").unwrap().position;
        let st = rt.step(&node, [1.0, 0.0], false, 0.0).expect("已 bind");
        assert_eq!(st.position, before);
        assert_eq!(rt.stats().steps, 1);
    }

    /// 传送与解绑：传送清速度，解绑后一切查询回「没有」。
    #[test]
    fn teleport_and_unbind() {
        let rt = runtime();
        let node = hero(CharacterSpec::new());
        assert!(rt.bind(&node));
        assert!(rt.teleport("hero", [0.0, 4.0, 0.0]));
        let st = rt.state("hero").unwrap();
        assert_eq!(st.position, [0.0, 4.0, 0.0]);
        assert_eq!(st.vertical_speed, 0.0);
        assert!(!rt.teleport("nobody", [0.0; 3]));

        assert!(rt.unbind("hero"));
        assert!(!rt.unbind("hero"));
        assert!(rt.state("hero").is_none());
    }

    /// 后端名如实带出：统计全 0 时也得能分清「没动过」与「没接」。
    #[test]
    fn backend_is_reported() {
        let rt = runtime();
        assert_eq!(rt.backend(), "kinematic");
        assert_eq!(rt.stats().controllers, 0);
    }

    /// 外力：只认已注册角色、同帧累加、只消费一帧、解绑即丢弃。
    #[test]
    fn external_is_accumulated_consumed_once_and_dropped() {
        let rt = runtime();
        let node = hero(CharacterSpec::new());
        assert!(
            !rt.push_external("hero", glam::Vec3::new(1.0, 0.0, 0.0)),
            "没有控制器时必须返回 false，让调用方发现对象写错了"
        );
        assert!(rt.bind(&node));

        assert!(rt.push_external("hero", glam::Vec3::new(0.1, 0.0, 0.0)));
        assert!(rt.push_external("hero", glam::Vec3::new(0.1, 0.0, 0.0)));
        let s1 = rt
            .step(&node, [0.0, 0.0], false, 1.0 / 60.0)
            .expect("已 bind");
        assert!(
            (s1.position[0] - 0.2).abs() < 1e-4,
            "同帧两次推送应累加成 0.2，实得 {}",
            s1.position[0]
        );

        let s2 = rt
            .step(&node, [0.0, 0.0], false, 1.0 / 60.0)
            .expect("已 bind");
        assert!(
            (s2.position[0] - s1.position[0]).abs() < 1e-4,
            "外力只消费一帧，第二帧不该继续被推"
        );

        assert!(rt.push_external("hero", glam::Vec3::new(0.5, 0.0, 0.0)));
        assert!(rt.unbind("hero"));
        assert!(rt.bind(&node));
        let s3 = rt
            .step(&node, [0.0, 0.0], false, 1.0 / 60.0)
            .expect("已重绑");
        assert!(
            s3.position[0].abs() < 1e-4,
            "解绑应连未消费的外力一起丢掉，重生不该继承上一轮的击退"
        );
    }

    /// 宿主配置带皮肤宽度：胶囊比碰撞半径略细，总高不变（§18.5.3 的 10%）。
    #[test]
    fn host_config_enables_skin_width() {
        let spec = CharacterSpec::new();
        let cfg = config_of(&spec);
        assert!(
            cfg.query_radius() < cfg.radius,
            "宿主配置必须收缩查询半径，否则贴墙时会误判成起点重叠"
        );
        assert!(
            (cfg.radius - cfg.query_radius() - spec.radius * SKIN_RATIO).abs() < 1e-6,
            "皮肤宽度应为半径的 10%"
        );
        assert!(
            (cfg.height - spec.height).abs() < 1e-6,
            "横向收缩必须由竖直补偿，脚底与头顶口径不变"
        );
    }
}
