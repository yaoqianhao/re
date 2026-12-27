//! 运动学求解器：一帧五步，顺序不能换。
//!
//! ```text
//!   ① 竖直速度积分（起跳 / 重力）
//!   ② 水平扫掠（直扫 → 台阶试探 → 贴墙停下）
//!   ③ 竖直结算（上升顶上 / 下落扫掠 / 吸附）
//!   ④ 撞头抽速
//!   ⑤ 坡度裁决（站不住的地面不算 grounded）
//! ```
//!
//! 顺序为什么是这样：先积竖直速度，才能让「落地当帧起跳」用上本帧的重力；
//! 先水平再竖直，台阶抬升才会在**同帧**被落地判据看见 —— 反过来会出现
//! 「先落地再抬升」，角色一帧悬空、下一帧才贴地，斜坡上表现为持续抖动。

use glam::Vec3;
use r3e_physics::port::{
    CharacterPort, ContactHit, MoveIntent, MoveOutcome, PhysicsQueryPort, QueryFilter, MAX_CONTACTS,
};

use crate::config::{CharacterConfig, MovementMode};
use crate::contract::CharacterSolver;
use crate::state::CharacterState;

/// 下坠速度上限（米/秒）：防止长距离坠落把单帧位移撑爆扫掠精度。
const TERMINAL_VELOCITY: f32 = -60.0;

/// 撞头判据的容差（米）：本帧上升不足这个量就当「撞到了」。
const HEAD_HIT_EPS: f32 = 1e-4;

/// 单帧外力位移的硬上限（米）。
///
/// 击退 / 风 / 载具拖带都在 1 米量级以内，传送由专用路径一次落位（不走本层）。
/// 超上限只可能是上层把速度当成了位移，或者算出了爆炸值：这时按长度截断，
/// 而不是把整张地图交给一次扫掠 —— 扫掠距离越长，薄墙被跨过去的概率越高。
pub const EXTERNAL_MAX_STEP: f32 = 8.0;

/// 外力位移的清洗：非有限整体丢弃，超长按方向截断。
///
/// 丢掉而不是钳到 `0`：`NaN` 一旦进了扫掠，`min/max` 会把它传染给整帧位置，
/// 下一帧的地形采样直接失效（角色穿地）。这类输入只可能是调用方算错，
/// 按「本帧无外力」处理，位置至少还是对的。
fn sanitize_external(v: Vec3) -> Vec3 {
    if !v.is_finite() {
        return Vec3::ZERO;
    }
    let len = v.length();
    if len > EXTERNAL_MAX_STEP {
        return v * (EXTERNAL_MAX_STEP / len);
    }
    v
}

/// 运动学角色求解器：无状态、`Copy`，可以按需克隆进多个角色。
#[derive(Debug, Clone, Copy, Default)]
pub struct KinematicSolver;

impl KinematicSolver {
    /// 步长的唯一入口：裁剪 + 非法值归零。
    fn sanitize_dt(dt: f32) -> f32 {
        if !dt.is_finite() || dt <= 0.0 {
            0.0
        } else {
            dt.min(crate::MAX_DT)
        }
    }

    /// 推进模式过渡包络，返回本帧的混合权重（`0` = 纯步行，`1` = 纯飞行）。
    ///
    /// 为什么用「包络 + 混合」而不是「切模式时把速度改一下」：改速度是在猜玩家想
    /// 怎么起降，猜错了就是一次可见的高度跳变。这里不改任何既有量，只是让「接下来
    /// 往哪收敛」在 [`CharacterConfig::mode_transition`] 秒内从重力线性换到悬停，
    /// 位置与速度**必然连续**，§18.6 的「起降无高度跳变」因此是结构保证，不是调参结果。
    ///
    /// 输出过一道 `smoothstep`：线性包络在起点终点的**加速度**是突变的，肉眼表现为
    /// 「起飞机头一顿」；`smoothstep` 一阶导在两端为 0，起降末端自然收平。
    fn step_mode_blend(config: &CharacterConfig, state: &mut CharacterState, dt: f32) -> f32 {
        let target = match config.movement_mode {
            MovementMode::Flying => 1.0,
            MovementMode::Walking => 0.0,
        };
        if config.mode_transition <= 0.0 {
            // 硬切：`0` 是显式配置的语义（调试 / 回放要确定性），不是「没设」。
            state.mode_blend = target;
        } else {
            let rate = 1.0 / config.mode_transition;
            if state.mode_blend < target {
                state.mode_blend = (state.mode_blend + rate * dt).min(target);
            } else if state.mode_blend > target {
                state.mode_blend = (state.mode_blend - rate * dt).max(target);
            }
        }
        let b = state.mode_blend.clamp(0.0, 1.0);
        b * b * (3.0 - 2.0 * b)
    }

    /// 悬停带：返回 `(期望竖直速度, 目标脚底 y, 高度偏差)`。
    ///
    /// 目标高度是**离地**高度，基准取脚下地表采样：
    /// * 采样命中 → `地面高度 + 目标离地高度`。每帧重算，因此地形起伏会被跟上，
    ///   也不存在「积分漂移」—— 偏差是绝对量，扑翼 N 圈后读到的仍是真实偏差。
    /// * 采样落空（纯天空场景 / 走出地形边界）→ 退到上一帧目标；从未进过飞行
    ///   则把目标定在「当前脚底 + 目标离地高度」，等于原地悬停，而不是掉回重力。
    ///
    /// 只读 `state`，不写：写状态集中在 `step` 末尾一处，便于回放时对齐。
    fn hover_vertical(
        config: &CharacterConfig,
        state: &CharacterState,
        center_h: Vec3,
        blend: f32,
        dt: f32,
        port: &dyn PhysicsQueryPort,
        filter: &QueryFilter,
    ) -> (f32, f32, f32) {
        let hover = &config.hover;
        let feet_h = center_h.y - config.height * 0.5;
        // 目标高度随包络插值到 0：起飞时它从「贴地」涨到「悬停高度」，降落时反向降回地面。
        //
        // 不插值（固定按 `target_height` 算）会出现一个死结：切回 `Walking` 时悬停带仍在
        // 把单位往 0.9 m 拉，下降全靠重力项，而重力项又被包络压着 —— 包络归零那一刻
        // 单位还悬在 0.3 m 上下，剩下的落差只能靠地面吸附一次吃掉，落地就成了一记瞬移。
        // 这里**不能**用 `clamp_height`：它会把下界按 `min_height` 抬到 0.2 m，
        // 降落末段就再也降不下去。插值后的目标只受上界与 0 约束。
        let want = (hover.target_height * blend).clamp(0.0, hover.max_height);
        let target_y = match port.sample_ground_filtered(center_h.x, center_h.z, filter) {
            Some(ground) => ground.height + want,
            None => state.hover_target_y.unwrap_or(feet_h + want),
        };
        let error = target_y - feet_h;
        // 速度来源分两种：
        //
        // * `blend == 1`（稳态飞行）走 P 控制：悬停带靠刚度把偏差压进容差，位置不被
        //   硬钉在目标上，风与外力才有地方生效。
        // * `0 < blend < 1`（起降过渡）走「跟随插值曲线」：期望速度就是 `该走但还没走`
        //   的距离，除以本帧时长，再被 `max_rate` 削顶。P 控制在这里不够用 —— 它天生
        //   有滞后（速度/刚度 ≈ 0.4 m），而轨迹曲线 0.35 s 就归零了，滞后会原样留在
        //   落地高度上，最后还是得靠吸附补刀。
        let velocity = if blend >= 1.0 {
            hover.velocity_for(error)
        } else {
            (error / dt).clamp(-hover.max_rate, hover.max_rate)
        };
        (velocity, target_y, error)
    }
}

impl CharacterSolver for KinematicSolver {
    fn step(
        &self,
        config: &CharacterConfig,
        state: &mut CharacterState,
        intent: MoveIntent,
        dt: f32,
        port: &dyn PhysicsQueryPort,
    ) -> MoveOutcome {
        let dt = Self::sanitize_dt(dt);
        if dt == 0.0 {
            // 本帧不动：位置原样返回，落地状态沿用上一次的结论。
            return MoveOutcome {
                position: state.center(config),
                grounded: state.grounded,
                ground_normal: state.ground_normal,
                blocked: false,
                step_up: 0.0,
                contacts: MoveOutcome::idle(state.center(config)).contacts,
                contact_count: 0,
                filter_unsupported: false,
            };
        }

        // ⓪ 过渡包络先推进一步：本帧「已经过渡到几成」。
        //
        // 放在最前面而不是竖直结算前：水平侧的台阶能力同样要按包络收缩（飞行中
        // 不该再迈台阶），两处必须读同一个 `blend`，否则过渡的那几帧里会出现
        // 「水平已按飞行、竖直还按步行」的错配。
        let blend = Self::step_mode_blend(config, state, dt);

        // ① 竖直速度：站稳时先清零再跳 / 再积重力，避免「站着一直加速」。
        if state.grounded {
            state.velocity_y = 0.0;
        }
        if state.grounded && intent.jump {
            state.velocity_y = config.jump_speed;
        } else {
            state.velocity_y = (state.velocity_y + config.gravity * dt).max(TERMINAL_VELOCITY);
        }

        // ② 水平扫掠：只有踩实才允许跨台阶，空中抬升等于穿墙。
        //
        // 外力（击退 / 风 / 载具拖带）在这一步与脚本意图**矢量相加**，之后走的是
        // 同一条扫掠：撞墙一样被裁到贴面、坡面一样按 `min_up_dot` 裁决、迈台阶一样
        // 走抬升分支。这是方案 §18.5.3 要求「唯一位置写入口」的落点 —— 外力若自己
        // 直接写 `Transform`，就会出现「被击退时穿过围栏」这类只在特效下复现的 bug。
        let center_before = state.center(config);
        let capsule_before = config.capsule(center_before);
        let external = sanitize_external(intent.external);
        let wish = Vec3::new(intent.wish_dir.x, 0.0, intent.wish_dir.z);
        let wish_len = wish.length();
        // `wish_speed`（D1）：有限且 >= 0 时覆盖水平速率；非法回退配置值。
        let effective_speed = match intent.wish_speed {
            Some(v) if v.is_finite() && v >= 0.0 => v,
            _ => config.move_speed,
        };
        let drive = effective_speed * dt * wish_len.min(1.0);
        // 与改造前逐位等价：`external` 为零时方向与距离仍是 (归一意图, drive)。
        let desired = wish.normalize_or_zero() * drive + Vec3::new(external.x, 0.0, external.z);
        let (dir, distance) = if desired.length_squared() > 0.0 {
            (desired.normalize_or_zero(), desired.length())
        } else {
            (Vec3::ZERO, 0.0)
        };
        let max_step = if state.grounded {
            // 台阶是「脚下有实面」才成立的能力：飞行侧按包络缩到 0，
            // 过渡结束后空中不跨台阶（空中跨台阶等于穿墙，见上一条注释）。
            config.step_height * (1.0 - blend)
        } else {
            0.0
        };
        let moved = port.move_horizontal_traced(
            &capsule_before,
            dir,
            distance,
            max_step,
            config.min_up_dot(),
            &intent.filter,
        );
        let pos_h = moved.position;
        let blocked = moved.blocked;
        let step_up = moved.step_up;

        // ③ 竖直结算：下落时才吸附，上升中吸附会把角色粘在天花板上。
        //
        // 竖直外力折成等效速度并入：`settle_vertical` 只认「本帧想升多高」，把
        // 位移换算成 `external.y / dt` 正好复用它已有的上升扫掠 / 下落扫掠 / 吸附
        // 三段逻辑，不必为外力再写一条竖直结算。注意**不写回** `state.velocity_y`：
        // 风与传送是位移，不是速度，写回会让重力把上一次的风一直背着。
        //
        // 飞行分叉放在这一步而不是别处：重力是竖直方向的事，只有这里知道「这一帧
        // 往下走多少」，插在别处都会变成两套力学互相覆盖。
        let external_vy = external.y / dt;
        let vertical_speed = if blend > 0.0 {
            // 飞行侧（含起降过渡）的竖直速度完全由悬停带给出，不再与重力项混合。
            //
            // 混合是上一版的写法，它有个结构性缺陷：`state.velocity_y` 在这 0.35 秒里
            // 仍在后台按重力累积（包络越小占比越大），降落末段已经攒到 ≈6 m/s，
            // 于是「过渡」和「自由落体」的差别只体现在权重上，落地照样是一记硬着陆。
            // 既然过渡期的位置由插值曲线决定，速度就该只由同一条曲线给出：
            // 这样起降是「一条已知轨迹的两端」，而不是两种力学在抢同一个自由度。
            // 纯步行（`blend == 0`）不进本分支，竖直速度与改造前逐位一致。
            let (hover_vy, target_y, error) =
                Self::hover_vertical(config, state, pos_h, blend, dt, port, &intent.filter);
            state.hover_target_y = Some(target_y);
            state.hover_error = error;
            // 写回真实竖直速度：否则飞行单位永远报告 0，HUD 与断言都会把它当成「没在动」。
            // 过渡期也写，UI 才能看到起降速度；纯步行路径不受影响。
            state.velocity_y = hover_vy;
            (hover_vy + external_vy).clamp(-config.hover.max_rate, config.hover.max_rate)
        } else {
            // 完全落回步行：清掉上次飞行的残留偏差，避免断言读到旧值。
            state.hover_error = 0.0;
            state.velocity_y + external_vy
        };
        let capsule_h = config.capsule(pos_h);
        // 吸附只在**纯步行、且正在下落**时启用。
        //
        // 原先写成 `snap_distance * (1 - blend)` 是错的：包络快归零时吸附距离接近满值
        // （0.35 m），而此单位还悬在 0.9 m 高度 —— `settle_vertical` 会把它一口气吸到
        // 地面，单帧竖直位移约「自由落体位移 + 0.35」，肉眼就是一次落地瞬移。
        // 吸附本来是「下小台阶别悬空」的步行能力，飞行过渡里它没有对应物，所以门槛
        // 放在 `blend` 归零之后：纯步行路径（`blend == 0`）与改造前逐位一致。
        let snap = if vertical_speed <= 0.0 && blend <= 0.0 {
            config.snap_distance
        } else {
            0.0
        };
        let settled =
            port.settle_vertical_traced(&capsule_h, vertical_speed, dt, snap, &intent.filter);
        let pos_v = settled.position;
        let grounded_raw = settled.grounded;
        let normal = settled.normal;

        // ④ 撞头抽速：想上升却没升高，说明头顶是实心的。
        // 判据用**合成后**的竖直速度：外力把人往上顶到顶棚时，`state.velocity_y`
        // 可能仍是负的，照原样判会把「被顶到天花板」当成「正常上升」放过去。
        if vertical_speed > 0.0 && pos_v.y <= center_before.y + HEAD_HIT_EPS {
            state.velocity_y = 0.0;
        }

        // ⑤ 坡度裁决：站不住的面不算落地，否则陡坡上能连跳。
        let grounded = grounded_raw && config.is_walkable(normal);
        // 接触按发生顺序合并：水平段先、竖直段后，最多 MAX_CONTACTS 条。
        let mut contacts: [ContactHit; MAX_CONTACTS] = [ContactHit::default(); MAX_CONTACTS];
        let mut contact_count = 0u8;
        let move_hits = &moved.contacts[..moved.contact_count.min(MAX_CONTACTS as u8) as usize];
        let settle_hits =
            &settled.contacts[..settled.contact_count.min(MAX_CONTACTS as u8) as usize];
        for hit in move_hits.iter().chain(settle_hits.iter()) {
            if contact_count as usize >= MAX_CONTACTS {
                break;
            }
            contacts[contact_count as usize] = *hit;
            contact_count += 1;
        }
        let outcome = MoveOutcome {
            position: pos_v,
            grounded,
            ground_normal: if grounded { normal } else { Vec3::ZERO },
            blocked,
            step_up,
            contacts,
            contact_count,
            filter_unsupported: moved.filter_unsupported || settled.filter_unsupported,
        };
        state.apply(config, &outcome);
        if state.grounded {
            // 踩实后立刻清零：否则下坠速度会一路累积，走出平台边缘的第一帧
            // 就带着「已经下落很久」的速度砸下去。
            state.velocity_y = 0.0;
        }
        outcome
    }
}
