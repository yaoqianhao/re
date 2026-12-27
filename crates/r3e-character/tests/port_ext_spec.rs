//! P0.5a：角色移动端口扩展（`wish_speed` / 接触列表 / `filter_unsupported`）。

mod common;

use common::{Box3, World};
use glam::Vec3;
use r3e_character::{
    CharacterConfig, CharacterSolver, CharacterState, KinematicSolver, MoveIntent, FIXED_DT,
};
use r3e_core::ChannelMask;
use r3e_physics::port::{QueryFilter, MAX_CONTACTS};

fn step(
    config: &CharacterConfig,
    state: &mut CharacterState,
    world: &World,
    intent: MoveIntent,
) -> r3e_character::MoveOutcome {
    KinematicSolver.step(config, state, intent, FIXED_DT, world)
}

fn settle_floor(config: &CharacterConfig, state: &mut CharacterState, world: &World) {
    for _ in 0..60 {
        step(
            config,
            state,
            world,
            MoveIntent {
                wish_dir: Vec3::ZERO,
                jump: false,
                external: Vec3::ZERO,
                ..Default::default()
            },
        );
    }
}

#[test]
fn wish_speed_overrides_config_speed_and_rejects_invalid() {
    let config = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut state = CharacterState::new(Vec3::ZERO);
    settle_floor(&config, &mut state, &world);

    let x0 = state.feet.x;
    let out = step(
        &config,
        &mut state,
        &world,
        MoveIntent {
            wish_dir: Vec3::X,
            wish_speed: Some(1.5),
            ..Default::default()
        },
    );
    assert!(out.position.x > x0);
    let moved = state.feet.x - x0;
    let expect = 1.5 * FIXED_DT;
    assert!(
        (moved - expect).abs() < 1e-3,
        "wish_speed=1.5 应移动 {expect}，实际 {moved}"
    );

    // 非法值（负数 / NaN）回退配置 move_speed。
    for bad in [-1.0, f32::NAN, f32::INFINITY] {
        let x_before = state.feet.x;
        let out = step(
            &config,
            &mut state,
            &world,
            MoveIntent {
                wish_dir: Vec3::X,
                wish_speed: Some(bad),
                ..Default::default()
            },
        );
        assert!(!out.filter_unsupported);
        let moved = state.feet.x - x_before;
        let expect = config.move_speed * FIXED_DT;
        assert!(
            (moved - expect).abs() < 1e-3,
            "非法 wish_speed={bad} 应回退 {expect}，实际 {moved}"
        );
    }
}

#[test]
fn move_outcome_collects_bounded_contacts() {
    let config = CharacterConfig::default();
    // 一堵墙：左立面 x = 0.5，高 2 米。
    let world = World::flat(0.0).with(Box3::slab(1.0, 0.0, 0.5, 1.0, 2.0));
    let mut state = CharacterState::new(Vec3::ZERO);
    settle_floor(&config, &mut state, &world);

    let mut seen_contact = false;
    for _ in 0..30 {
        let out = step(
            &config,
            &mut state,
            &world,
            MoveIntent {
                wish_dir: Vec3::X,
                ..Default::default()
            },
        );
        assert!(out.contact_count as usize <= MAX_CONTACTS);
        assert!(out.contact_count as usize <= out.contacts.len());
        if out.blocked && out.contact_count > 0 {
            seen_contact = true;
            let hit = out.contacts[0];
            assert!(hit.normal.length() > 0.5, "接触法线应为单位向量");
            assert!(hit.point.is_finite());
        }
    }
    assert!(seen_contact, "顶墙后应至少收到一条接触记录");
}

#[test]
fn unsupported_filter_is_reported_and_never_silently_ignored() {
    let config = CharacterConfig::default();
    let world = World::flat(0.0);
    let mut state = CharacterState::new(Vec3::ZERO);
    settle_floor(&config, &mut state, &world);

    // 合成端口只申报 raycast/capsule/ground（无 collision_filter / channels）。
    let caps = r3e_physics::port::PhysicsQueryPort::port_caps(&world);
    assert!(!caps.collision_filter);
    assert!(!caps.channels);

    let x0 = state.feet.x;
    let non_default = QueryFilter {
        active_channels: ChannelMask::ALL,
        ..Default::default()
    };
    let out = step(
        &config,
        &mut state,
        &world,
        MoveIntent {
            wish_dir: Vec3::X,
            filter: non_default,
            ..Default::default()
        },
    );
    assert!(
        out.filter_unsupported,
        "不支持过滤的端口必须上报 filter_unsupported"
    );
    assert!(
        (state.feet.x - x0).abs() < 1e-6,
        "不支持过滤时不得静默按旧路径移动"
    );

    // 缺省 filter 不受影响。
    let out = step(
        &config,
        &mut state,
        &world,
        MoveIntent {
            wish_dir: Vec3::X,
            ..Default::default()
        },
    );
    assert!(!out.filter_unsupported);
    assert!(state.feet.x > x0);
}
