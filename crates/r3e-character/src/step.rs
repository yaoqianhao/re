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
use r3e_physics::port::{CharacterPort, MoveIntent, MoveOutcome, PhysicsQueryPort};

use crate::config::CharacterConfig;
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
            };
        }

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
        let drive = config.move_speed * dt * wish_len.min(1.0);
        // 与改造前逐位等价：`external` 为零时方向与距离仍是 (归一意图, drive)。
        let desired = wish.normalize_or_zero() * drive + Vec3::new(external.x, 0.0, external.z);
        let (dir, distance) = if desired.length_squared() > 0.0 {
            (desired.normalize_or_zero(), desired.length())
        } else {
            (Vec3::ZERO, 0.0)
        };
        let max_step = if state.grounded {
            config.step_height
        } else {
            0.0
        };
        let (pos_h, blocked, step_up) = port.move_horizontal(
            &capsule_before,
            dir,
            distance,
            max_step,
            config.min_up_dot(),
        );

        // ③ 竖直结算：下落时才吸附，上升中吸附会把角色粘在天花板上。
        //
        // 竖直外力折成等效速度并入：`settle_vertical` 只认「本帧想升多高」，把
        // 位移换算成 `external.y / dt` 正好复用它已有的上升扫掠 / 下落扫掠 / 吸附
        // 三段逻辑，不必为外力再写一条竖直结算。注意**不写回** `state.velocity_y`：
        // 风与传送是位移，不是速度，写回会让重力把上一次的风一直背着。
        let external_vy = external.y / dt;
        let vertical_speed = state.velocity_y + external_vy;
        let capsule_h = config.capsule(pos_h);
        let snap = if vertical_speed <= 0.0 {
            config.snap_distance
        } else {
            0.0
        };
        let (pos_v, grounded_raw, normal) =
            port.settle_vertical(&capsule_h, vertical_speed, dt, snap);

        // ④ 撞头抽速：想上升却没升高，说明头顶是实心的。
        // 判据用**合成后**的竖直速度：外力把人往上顶到顶棚时，`state.velocity_y`
        // 可能仍是负的，照原样判会把「被顶到天花板」当成「正常上升」放过去。
        if vertical_speed > 0.0 && pos_v.y <= center_before.y + HEAD_HIT_EPS {
            state.velocity_y = 0.0;
        }

        // ⑤ 坡度裁决：站不住的面不算落地，否则陡坡上能连跳。
        let grounded = grounded_raw && config.is_walkable(normal);
        let outcome = MoveOutcome {
            position: pos_v,
            grounded,
            ground_normal: if grounded { normal } else { Vec3::ZERO },
            blocked,
            step_up,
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
