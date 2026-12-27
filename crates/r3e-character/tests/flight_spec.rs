//! M4 飞行专项判据：悬停带、扑翼循环漂移、起降无跳变、地面行为零回归。
//!
//! 四条判据都对着 `docs/未完成/M2_F_PLAN.md` §18.6 的验收口径写：
//!
//! 1. 悬停高度软约束 —— 稳定后脚底落在「目标高度 ± 容差」带内；
//! 2. 扑翼循环 N 圈后实体高度漂移 < 0.01 m —— 取两段稳态高度的差，不看单帧；
//! 3. 起降无跳变 —— 单帧竖直位移不许超过悬停速率上限给出的物理上限；
//! 4. 地面行为零回归 —— 同一条走法在 `Walking` 下与 M4 之前的位移一致。
//!
//! 用解析世界（[`World`]）而不是真后端：这里验的是**竖直控制律**，不是扫掠/接触，
//! 解析地面能算到 1e-6，也不会因为接触容差让「漂移 < 0.01」这种紧判据变成有时绿有时红。

mod common;

use common::*;
use glam::Vec3;
use r3e_character::{
    CharacterConfig, CharacterSolver, CharacterState, KinematicSolver, MoveIntent, MovementMode,
    FIXED_DT,
};

/// 判据用的悬停目标高度（米）：与 `HoverConfig::default()` 一致。
const TARGET: f32 = 0.9;

fn flying() -> CharacterConfig {
    CharacterConfig {
        movement_mode: MovementMode::Flying,
        ..Default::default()
    }
}

fn walking() -> CharacterConfig {
    CharacterConfig::default()
}

fn step(
    port: &dyn r3e_physics::port::PhysicsQueryPort,
    config: &CharacterConfig,
    state: &mut CharacterState,
) {
    KinematicSolver.step(
        config,
        state,
        MoveIntent {
            wish_dir: Vec3::ZERO,
            jump: false,
            external: Vec3::ZERO,
            filter: Default::default(),
            wish_speed: None,
        },
        FIXED_DT,
        port,
    );
}

fn spawned() -> CharacterState {
    // 脚底贴地起步：起飞的起点必须是干净的「站得住」，否则第 3 条判据会把
    // 「从地面弹起」和「从半空落下」混在一起，最大单帧位移就失去意义。
    CharacterState::new(Vec3::ZERO)
}

/// 跑 `frames` 帧，返回每帧脚底 y（下标 0 是起步状态）。
fn run(
    port: &dyn r3e_physics::port::PhysicsQueryPort,
    config: &CharacterConfig,
    frames: usize,
) -> Vec<f32> {
    let mut state = spawned();
    let mut ys = Vec::with_capacity(frames + 1);
    ys.push(state.feet.y);
    for _ in 0..frames {
        step(port, config, &mut state);
        ys.push(state.feet.y);
    }
    ys
}

/// 判据 1：`Flying` 下稳定后脚底落在目标带内，且包络已经推满（纯飞行，不再是混合态）。
#[test]
fn flying_actor_holds_hover_band() {
    let world = World::flat(0.0);
    let config = flying();
    let mut state = spawned();
    for _ in 0..240 {
        step(&world, &config, &mut state);
    }
    let band = config.hover.tolerance + 1e-3;
    assert!(
        (state.feet.y - TARGET).abs() <= band,
        "悬停没有落在目标带内：feet.y = {}，目标 = {TARGET}，容差 = {}",
        state.feet.y,
        config.hover.tolerance
    );
    assert!(
        state.mode_blend >= 0.999,
        "过渡包络应已推满，实际 blend = {}",
        state.mode_blend
    );
    // 悬停中不该被判定为「踩在地上」：`grounded` 一旦为真，台阶/跳跃逻辑会重新接管。
    assert!(!state.grounded, "悬停单位不应报告 grounded");
}

/// 判据 2：扑翼循环 N 圈后高度漂移 < 0.01 m。
///
/// 两个采样点都取在**已经稳态**之后（第 10 圈 vs 第 40 圈）：拿第 1 圈比会把
/// 「还在爬升」算成「漂移」，量到的是起飞快慢而不是漂移。P 控制没有积分项，
/// 任何真实漂移都会在 30 圈跨度里显形；等价地，它也排除「缓慢下沉」这种慢漏。
#[test]
fn flapping_loop_does_not_drift() {
    let world = World::flat(0.0);
    let config = flying();
    let ys = run(&world, &config, 30 * 40);
    let settled = ys[30 * 10];
    let last = ys[30 * 40];
    assert!(
        (last - settled).abs() < 0.01,
        "扑翼循环后高度漂移超限：第 10 圈 = {settled}，第 40 圈 = {last}，差 = {}",
        (last - settled).abs()
    );
}

/// 判据 3：起飞无跳变 —— 每帧竖直位移不超过悬停速率上限给出的物理上限。
///
/// 上限不是拍脑袋：`max_rate` 是那一帧允许的最大竖直速度，乘 `dt` 就是单帧位移天花板，
/// 留 5% 余量给「包络混合下两条路径叠加」。一帧翻转模式的实现会在这里以「≈0.9 m 单帧」
/// 直接失败 —— 这正是这条判据要抓的东西。
#[test]
fn takeoff_has_no_height_jump() {
    let world = World::flat(0.0);
    let config = flying();
    let ys = run(&world, &config, 120);
    let ceiling = config.hover.max_rate * FIXED_DT * 1.05;
    for (i, pair) in ys.windows(2).enumerate() {
        let dy = pair[1] - pair[0];
        assert!(
            dy.abs() <= ceiling,
            "起飞第 {i} 帧竖直跳变：dy = {dy}，上限 = {ceiling}"
        );
    }
    assert!(ys[120] > TARGET - config.hover.tolerance - 1e-3);
}

/// 判据 3（落地半边）：`Flying` → `Walking` 不许一帧落地。
///
/// 阈值与起飞**不同**：起飞受悬停速率上限约束，而落地走的是重力路径，单帧速度由
/// `g·dt` 累加决定，套用 `max_rate` 会把合法的自由落体判成跳变。所以这里抓的是
/// 「**有没有经过中间高度**」——一帧翻转模式的实现会把 0.9 m 直接抹成 0，
/// 中间高度一帧都不停；按重力下落则必然在带里停若干帧。
#[test]
fn landing_has_no_height_jump() {
    let world = World::flat(0.0);
    let mut config = flying();
    let mut state = spawned();
    for _ in 0..240 {
        step(&world, &config, &mut state);
    }
    let high = state.feet.y;

    config.movement_mode = MovementMode::Walking;
    // 自由落体的单帧位移天花板：末速被 `TERMINAL_VELOCITY` 夹住，0.1 m 是它的安全上界。
    let ceiling = 0.1f32;
    let mut prev = high;
    let mut mid_frames = 0usize;
    for i in 0..240 {
        step(&world, &config, &mut state);
        let dy = (state.feet.y - prev).abs();
        assert!(
            dy <= ceiling,
            "落地第 {i} 帧竖直跳变：dy = {dy}，上限 = {ceiling}"
        );
        if state.feet.y > 0.05 && state.feet.y < high - 0.05 {
            mid_frames += 1;
        }
        prev = state.feet.y;
    }
    assert!(
        mid_frames >= 5,
        "落地没有经过中间高度（只有 {mid_frames} 帧），看起来像瞬移"
    );
    assert!(
        state.feet.y.abs() < 1e-3,
        "落地后没有回到地面：feet.y = {}",
        state.feet.y
    );
    assert!(state.grounded, "落地后应报告 grounded");
}

/// 判据 4：`Walking` 下水平位移与「没有飞行字段之前」完全一致（P1=B 的零回归底线）。
#[test]
fn walking_is_unaffected_by_flight_fields() {
    let world = World::flat(0.0);
    let config = walking();
    let mut a = spawned();
    for _ in 0..60 {
        step(&world, &config, &mut a);
    }
    let mut b = spawned();
    for _ in 0..60 {
        KinematicSolver.step(
            &config,
            &mut b,
            MoveIntent {
                wish_dir: Vec3::new(1.0, 0.0, 0.0),
                jump: false,
                external: Vec3::ZERO,
                filter: Default::default(),
                wish_speed: None,
            },
            FIXED_DT,
            &world,
        );
    }
    // 走满一秒应当是 `move_speed × 1s`，误差只允许单帧量化（一帧位移的量级）。
    let expected = config.move_speed;
    assert!(
        (b.feet.x - expected).abs() <= config.move_speed * FIXED_DT,
        "步行位移没有对上额定时速：x = {}，期望 ≈ {expected}",
        b.feet.x
    );
    assert!(
        a.feet.y.abs() < 1e-3,
        "站着不动时脚底不许浮动：y = {}",
        a.feet.y
    );
}

/// 飞行包络归零后必须完全回到步行：残留的 `blend` 会让「落地后仍不迈台阶」这种 bug 永久存在。
#[test]
fn blend_returns_to_zero_after_landing() {
    let world = World::flat(0.0);
    let mut config = flying();
    let mut state = spawned();
    for _ in 0..240 {
        step(&world, &config, &mut state);
    }
    assert!(state.mode_blend >= 0.999);
    config.movement_mode = MovementMode::Walking;
    for _ in 0..240 {
        step(&world, &config, &mut state);
    }
    assert!(
        state.mode_blend <= 1e-6,
        "包络没有回到 0：blend = {}",
        state.mode_blend
    );
    assert_eq!(state.hover_error, 0.0, "步行时不该残留悬停误差");
}

/// 悬停参数非法时必须整次拒绝，且**当前帧不崩**：`validate()` 是把关点，不是事后检查。
#[test]
fn invalid_hover_window_is_rejected() {
    let mut config = flying();
    config.hover.min_height = 2.0;
    config.hover.max_height = 0.5;
    assert!(config.validate().is_err(), "上界小于下界必须被拒");

    let mut config = flying();
    config.hover.target_height = 5.0;
    assert!(config.validate().is_err(), "目标高度越出窗口必须被拒");

    let mut config = flying();
    config.mode_transition = -1.0;
    assert!(config.validate().is_err(), "负过渡时长必须被拒");

    // `0.0` 是合法的：它表示「硬切」，是调试与回放对齐时要用的显式选择。
    let mut config = flying();
    config.mode_transition = 0.0;
    assert!(config.validate().is_ok());
}

/// 词表解析：脚本/协议传的是文本，大小写与常见同义词都要认，拼错必须回 `None` 而不是猜。
#[test]
fn movement_mode_parses_and_round_trips() {
    for text in ["flying", "Flying", "FLY", "hover", "air"] {
        assert_eq!(
            MovementMode::parse(text),
            Some(MovementMode::Flying),
            "{text}"
        );
    }
    for text in ["walking", "Walk", "ground", "grounded"] {
        assert_eq!(
            MovementMode::parse(text),
            Some(MovementMode::Walking),
            "{text}"
        );
    }
    assert_eq!(MovementMode::parse("飞"), None);
    assert_eq!(MovementMode::parse(""), None);
    for mode in [MovementMode::Walking, MovementMode::Flying] {
        assert_eq!(MovementMode::parse(mode.as_str()), Some(mode));
    }
}
