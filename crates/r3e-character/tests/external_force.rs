//! 外力叠加层与碰撞皮肤宽度的判据（M2 · 方案 §18.5.3 补齐）。
//!
//! 这一组只盯两件事：
//!
//! 1. **外力不是第二条位置写入口**：击退 / 风 / 载具拖带的位移必须和脚本意图
//!    矢量相加后走同一套扫掠，因此撞墙要被裁剪、撞顶要被挡住、超出上限要截断、
//!    `NaN` 要被丢弃。任何一条退化，都会以「只在特效播放时复现的穿墙」形式漏到线上。
//! 2. **皮肤宽度只收缩横向**：`skin_width` 让查询胶囊比几何细一圈（方案给的
//!    经验值是半径的 10%），但**总高不变** —— 一旦连竖直方向一起缩，脚底口径就与
//!    `CharacterConfig::feet` 对不上，贴地判据会整体漂移 `skin_width` 那么多。

mod common;

use common::{Box3, World};
use glam::Vec3;
use r3e_character::{
    CharacterConfig, CharacterSolver, CharacterState, KinematicSolver, MoveIntent, FIXED_DT,
};

/// 落地一帧：让状态从「悬空」变成「踩实」，后续判据才有干净的起点。
fn settle(world: &World, cfg: &CharacterConfig, st: &mut CharacterState) {
    KinematicSolver.step(cfg, st, MoveIntent::default(), FIXED_DT, world);
    assert!(st.grounded, "夹具前提：静止一帧就该踩实");
}

/// 只给外力、不给脚本意图的一帧。
fn step_external(
    world: &World,
    cfg: &CharacterConfig,
    st: &mut CharacterState,
    external: Vec3,
) -> r3e_character::MoveOutcome {
    KinematicSolver.step(
        cfg,
        st,
        MoveIntent {
            wish_dir: Vec3::ZERO,
            jump: false,
            external,
            filter: Default::default(),
            wish_speed: None,
        },
        FIXED_DT,
        world,
    )
}

#[test]
fn pure_external_moves_character_without_input() {
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    let out = step_external(&world, &cfg, &mut st, Vec3::new(0.2, 0.0, 0.0));

    assert!(
        (st.feet.x - 0.2).abs() < 1e-4,
        "无输入时外力应原样推动，实际 x={}",
        st.feet.x
    );
    assert!(st.feet.y.abs() < 1e-4, "平地横向外力不该改变高度");
    assert!(!out.blocked, "空地上不该被判定阻挡");
}

#[test]
fn external_is_clipped_by_wall() {
    // 墙面在 x = 0.5；胶囊半径 0.35，理论上最多走 0.15 就被裁到贴面。
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0).with(Box3::new(
        Vec3::new(0.5, 0.0, -5.0),
        Vec3::new(1.5, 2.0, 5.0),
    ));
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    let out = step_external(&world, &cfg, &mut st, Vec3::new(1.0, 0.0, 0.0));

    assert!(out.blocked, "被墙挡住应报 blocked");
    assert!(
        st.feet.x > 0.1 && st.feet.x < 0.16,
        "击退位移应被裁到贴面（期望 ≈0.15），实际 x={}",
        st.feet.x
    );
    assert!(st.feet.x < 1.0, "外力绝不能整段穿过墙");
}

#[test]
fn external_upward_is_stopped_by_ceiling() {
    // 天花板下沿 y = 1.85；胶囊头顶在 feet + 1.8，所以最多升 0.05。
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0).with(Box3::new(
        Vec3::new(-5.0, 1.85, -5.0),
        Vec3::new(5.0, 2.2, 5.0),
    ));
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    step_external(&world, &cfg, &mut st, Vec3::new(0.0, 1.0, 0.0));

    assert!(
        st.feet.y > 0.0 && st.feet.y < 0.1,
        "向上外力应被天花板挡住（期望 <0.1），实际 y={}",
        st.feet.y
    );
}

#[test]
fn non_finite_external_is_dropped() {
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    step_external(&world, &cfg, &mut st, Vec3::new(f32::NAN, 0.0, 0.0));

    assert!(
        st.feet.is_finite(),
        "NaN 不该污染位置，实际 feet={:?}",
        st.feet
    );
    assert!(st.feet.x.abs() < 1e-6, "NaN 外力按「本帧无外力」处理");
}

#[test]
fn huge_external_is_clamped_to_max_step() {
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    step_external(&world, &cfg, &mut st, Vec3::new(100.0, 0.0, 0.0));

    let max = r3e_character::EXTERNAL_MAX_STEP;
    assert!(
        (st.feet.x - max).abs() < 1e-3,
        "超长外力应截断到 {max} 米，实际 x={}",
        st.feet.x
    );
}

#[test]
fn external_and_wish_are_summed() {
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    let drive = cfg.move_speed * FIXED_DT; // 0.075
    KinematicSolver.step(
        &cfg,
        &mut st,
        MoveIntent {
            wish_dir: Vec3::X,
            jump: false,
            external: Vec3::new(0.0, 0.0, 0.2),
            filter: Default::default(),
            wish_speed: None,
        },
        FIXED_DT,
        &world,
    );

    assert!(
        (st.feet.x - drive).abs() < 1e-4,
        "意图分量应保留，实际 x={}",
        st.feet.x
    );
    assert!(
        (st.feet.z - 0.2).abs() < 1e-4,
        "外力分量应保留，实际 z={}",
        st.feet.z
    );
}

#[test]
fn external_does_not_leak_into_vertical_velocity() {
    // 外力是位移不是速度：上抛一帧后不该在 `velocity_y` 里留下残余，
    // 否则「风停之后人还在往上飘」。
    let cfg = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut st = CharacterState::new(Vec3::ZERO);
    settle(&world, &cfg, &mut st);

    step_external(&world, &cfg, &mut st, Vec3::new(0.0, 0.3, 0.0));
    assert!(
        st.velocity_y <= 0.0,
        "外力不该写进竖直速度，实际 velocity_y={}",
        st.velocity_y
    );
}

#[test]
fn skin_zero_keeps_capsule_identical() {
    let cfg = CharacterConfig::default();
    let center = Vec3::new(1.0, 2.0, 3.0);
    let capsule = cfg.capsule(center);

    assert!((capsule.radius - cfg.radius).abs() < 1e-6);
    assert!((capsule.half_height - cfg.half_height()).abs() < 1e-6);
    assert!(
        (capsule.height() - cfg.height).abs() < 1e-5,
        "零皮肤时胶囊总高应等于配置身高"
    );
}

#[test]
fn skin_shrinks_radius_but_keeps_height() {
    let cfg = CharacterConfig::default().with_skin_ratio(0.1);
    let center = Vec3::new(0.0, 0.9, 0.0);
    let capsule = cfg.capsule(center);

    assert!(
        (cfg.skin_width - cfg.radius * 0.1).abs() < 1e-6,
        "10% 比例应换算成 0.035 米，实际 {}",
        cfg.skin_width
    );
    assert!(
        (capsule.radius - (cfg.radius - cfg.skin_width)).abs() < 1e-6,
        "查询半径应扣掉皮肤宽度"
    );
    assert!(
        (capsule.half_height - (cfg.half_height() + cfg.skin_width)).abs() < 1e-6,
        "圆柱段应补偿皮肤宽度，否则总高会缩"
    );
    assert!(
        (capsule.height() - cfg.height).abs() < 1e-5,
        "总高必须不随皮肤宽度变化"
    );
    assert!(cfg.validate().is_ok(), "10% 皮肤宽度是合法配置");
}

#[test]
fn skin_width_not_less_than_radius_is_rejected() {
    let mut cfg = CharacterConfig::default();
    cfg.skin_width = cfg.radius;
    assert!(
        matches!(
            cfg.validate(),
            Err(r3e_character::ConfigError::SkinTooLarge { .. })
        ),
        "皮肤宽度等于半径应被拒（查询胶囊退化）"
    );

    cfg.skin_width = -0.1;
    assert!(cfg.validate().is_err(), "负皮肤宽度应被拒");
}
