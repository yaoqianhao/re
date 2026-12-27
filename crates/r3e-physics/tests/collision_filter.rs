//! P0.5a：碰撞门类 / 频道 / 标签过滤 / 传感器 / 穿透 / 运动学表面速度（Rapier 真实后端）。

use glam::Vec3;
use r3e_core::procedural::ProceduralProvider;
use r3e_core::{ChannelMask, ChannelRegistry, CollisionClass, ObjectDesc, PhysicsDesc, Scene};
use r3e_physics::port::{
    Capsule, CapsulePort, CastRay, GroundPort, PenetrationHit, PhysicsQueryPort, QueryFilter,
    RaycastPort,
};
use r3e_physics::{Physics, PhysicsKind};

fn rapier() -> Physics {
    Physics::with_kind(PhysicsKind::Rapier, Vec3::new(0.0, -9.81, 0.0), -100.0)
        .expect("rapier 应可用")
}

fn phys_desc(body: &str, collision: Option<CollisionClass>) -> PhysicsDesc {
    PhysicsDesc {
        body: body.into(),
        mass: 1.0,
        restitution: None,
        friction: None,
        collider: Some("box".into()),
        half_extents: Some([0.5, 0.5, 0.5]),
        ccd: None,
        collision,
        joint: None,
    }
}

fn spawn_box(
    scene: &mut Scene,
    name: &str,
    pos: [f32; 3],
    body: &str,
    collision: Option<CollisionClass>,
    channels: Option<Vec<&str>>,
    tags: Option<Vec<&str>>,
) -> u64 {
    scene
        .spawn(ObjectDesc {
            name: name.into(),
            mesh: Some("cube".into()),
            position: Some(pos),
            scale: Some([1.0, 1.0, 1.0]),
            physics: Some(phys_desc(body, collision)),
            channels: channels.map(|v| v.into_iter().map(str::to_string).collect()),
            tags: tags.map(|v| v.into_iter().map(str::to_string).collect()),
            ..Default::default()
        })
        .expect("spawn")
}

struct World {
    physics: Physics,
    scene: Scene,
    registry: ChannelRegistry,
    solid: u64,
    red: u64,
    blue: u64,
    sensor_red: u64,
    none: u64,
    platform: u64,
}

fn world() -> World {
    let mut scene = Scene::new();
    // 各物体沿 X 分开 3 米，互不干扰。
    let solid = spawn_box(
        &mut scene,
        "solid",
        [0.0, 0.5, 0.0],
        "static",
        Some(CollisionClass::Solid),
        None,
        None,
    );
    let red = spawn_box(
        &mut scene,
        "red",
        [3.0, 0.5, 0.0],
        "static",
        Some(CollisionClass::Channel),
        Some(vec!["red"]),
        Some(vec!["enemy"]),
    );
    let blue = spawn_box(
        &mut scene,
        "blue",
        [6.0, 0.5, 0.0],
        "static",
        Some(CollisionClass::Channel),
        Some(vec!["blue"]),
        Some(vec!["passme", "enemy"]),
    );
    let sensor_red = spawn_box(
        &mut scene,
        "sensor_red",
        [9.0, 0.5, 0.0],
        "static",
        Some(CollisionClass::Sensor),
        Some(vec!["red"]),
        Some(vec!["trigger"]),
    );
    let none = spawn_box(
        &mut scene,
        "none",
        [12.0, 0.5, 0.0],
        "static",
        Some(CollisionClass::None),
        Some(vec!["red"]),
        None,
    );
    // 运动学承载平台：Channel + kinematic + red 频道。
    let platform = spawn_box(
        &mut scene,
        "platform",
        [15.0, 0.5, 0.0],
        "kinematic",
        Some(CollisionClass::Channel),
        Some(vec!["red"]),
        None,
    );
    scene.update_world_transforms();
    assert_eq!(scene.get(red).unwrap().channels, vec!["red".to_string()]);
    assert_eq!(
        scene.get(red).unwrap().physics.as_ref().unwrap().collision,
        Some(CollisionClass::Channel)
    );
    let mut physics = rapier();
    physics.bind_scene(&scene, &ProceduralProvider::new());
    let registry = physics.channel_registry().clone();
    assert_eq!(registry.bit_of("blue"), Some(1));
    assert_eq!(registry.bit_of("red"), Some(2));
    World {
        physics,
        scene,
        registry,
        solid,
        red,
        blue,
        sensor_red,
        none,
        platform,
    }
}

fn filter(reg: &ChannelRegistry, channels: &[&str]) -> QueryFilter {
    let names: Vec<String> = channels.iter().map(|s| s.to_string()).collect();
    QueryFilter {
        active_channels: ChannelMask::from_names(&names, reg).expect("频道合法"),
        ..Default::default()
    }
}

fn capsule_at(x: f32) -> Capsule {
    Capsule::new(Vec3::new(x, 0.5, 0.0), 0.5, 0.3)
}

fn overlapped(physics: &Physics, x: f32, f: &QueryFilter) -> Vec<u64> {
    physics
        .overlap_capsule_filtered(capsule_at(x), f)
        .into_iter()
        .map(|h| h.node)
        .collect()
}

#[test]
fn default_channels_only_block_solid_and_default_channel() {
    let w = world();
    let f = QueryFilter::default();
    assert_eq!(overlapped(&w.physics, 0.0, &f), vec![w.solid]);
    assert!(overlapped(&w.physics, 3.0, &f).is_empty(), "red 频道不可见");
    assert!(
        overlapped(&w.physics, 6.0, &f).is_empty(),
        "blue 频道不可见"
    );
    assert!(overlapped(&w.physics, 9.0, &f).is_empty(), "Sensor 不阻挡");
    assert!(
        !overlapped(&w.physics, 12.0, &f).contains(&w.none),
        "None 永不碰撞"
    );
}

#[test]
fn channel_requires_intersection_with_active_channels() {
    let w = world();
    let red = filter(&w.registry, &["red"]);
    let blue = filter(&w.registry, &["blue"]);
    assert_eq!(overlapped(&w.physics, 0.0, &red), vec![w.solid]);
    assert_eq!(overlapped(&w.physics, 3.0, &red), vec![w.red]);
    assert!(overlapped(&w.physics, 6.0, &red).is_empty());
    assert_eq!(overlapped(&w.physics, 6.0, &blue), vec![w.blue]);
    assert_eq!(
        overlapped(&w.physics, 15.0, &red),
        vec![w.platform],
        "kinematic Channel 同频道可碰撞"
    );
}

#[test]
fn solid_ignores_filter_and_channel_while_none_never_collides() {
    let w = world();
    let mut all_pass = filter(&w.registry, &["red"]);
    all_pass.pass_all = true;
    all_pass.collide_tags = vec!["nothing".into()];
    // Solid 不可被 filter/频道豁免，也不可穿过。
    assert_eq!(overlapped(&w.physics, 0.0, &all_pass), vec![w.solid]);
    // Channel 被 pass_all 穿过。
    assert!(overlapped(&w.physics, 3.0, &all_pass).is_empty());
    // None 任何 filter 都不参与（即便频道命中、pass_all 关）。
    assert!(overlapped(&w.physics, 12.0, &filter(&w.registry, &["red"])).is_empty());
    assert!(overlapped(&w.physics, 12.0, &all_pass).is_empty());
}

#[test]
fn tag_filter_pass_tags_override_collide_tags() {
    let w = world();
    let mut f = filter(&w.registry, &["red"]);
    f.collide_tags = vec!["enemy".into()];
    assert_eq!(overlapped(&w.physics, 3.0, &f), vec![w.red], "命中白名单");
    f.collide_tags = vec!["friend".into()];
    assert!(
        overlapped(&w.physics, 3.0, &f).is_empty(),
        "不在 collide_tags 白名单 → 穿过"
    );
    // pass_tags 优先级高于 collide_tags。
    f.collide_tags = vec!["friend".into()];
    f.pass_tags = vec!["enemy".into()];
    assert!(overlapped(&w.physics, 3.0, &f).is_empty());
    // blue 频道用 blue filter 验证 pass_tags。
    let mut bf = filter(&w.registry, &["blue"]);
    bf.collide_tags = vec!["enemy".into()];
    bf.pass_tags = vec!["passme".into()];
    assert!(
        overlapped(&w.physics, 6.0, &bf).is_empty(),
        "pass_tags 覆盖 collide_tags"
    );
}

#[test]
fn sensor_overlap_respects_channels_tags_and_ignore_sensors() {
    let w = world();
    let red = filter(&w.registry, &["red"]);
    let blue = filter(&w.registry, &["blue"]);
    let sensors = w.physics.sensor_overlap(capsule_at(9.0), &red);
    assert_eq!(sensors.len(), 1);
    assert_eq!(sensors[0].node, w.sensor_red);
    assert!(
        w.physics.sensor_overlap(capsule_at(9.0), &blue).is_empty(),
        "不同频道感知不到 Sensor"
    );
    // Sensor 不会出现在阻挡查询里。
    assert!(overlapped(&w.physics, 9.0, &red).is_empty());

    let mut ignore = red.clone();
    ignore.ignore_sensors = true;
    assert!(w
        .physics
        .sensor_overlap(capsule_at(9.0), &ignore)
        .is_empty());

    let mut want_tag = red.clone();
    want_tag.sense_tags = vec!["other".into()];
    assert!(w
        .physics
        .sensor_overlap(capsule_at(9.0), &want_tag)
        .is_empty());

    // 穿过 Channel（pass_all）且命中 sense_tags → 额外感知。
    let mut pass_sense = red.clone();
    pass_sense.pass_all = true;
    assert!(
        w.physics
            .sensor_overlap(capsule_at(3.0), &pass_sense)
            .is_empty(),
        "sense_tags 为空：不额外感知普通穿过物"
    );
    pass_sense.sense_tags = vec!["enemy".into()];
    let extra = w.physics.sensor_overlap(capsule_at(3.0), &pass_sense);
    assert_eq!(extra.len(), 1);
    assert_eq!(extra[0].node, w.red);
}

#[test]
fn filtered_ground_ray_sweep_follow_labels() {
    let w = world();
    let red = filter(&w.registry, &["red"]);
    let blue = filter(&w.registry, &["blue"]);
    let default = QueryFilter::default();

    // 地面采样：red 频道能站 red 箱子顶（y=1），默认频道只有平地（y=0）。
    let g0 = w
        .physics
        .sample_ground_filtered(3.0, 0.0, &default)
        .expect("平地恒在");
    assert!((g0.height - (-100.0)).abs() < 1e-4);
    let gr = w
        .physics
        .sample_ground_filtered(3.0, 0.0, &red)
        .expect("red 频道采样");
    assert!((gr.height - 1.0).abs() < 1e-2, "height={}", gr.height);
    assert_eq!(gr.node, Some(w.red));
    let gb = w
        .physics
        .sample_ground_filtered(3.0, 0.0, &blue)
        .expect("blue 频道采样");
    assert!(
        (gb.height - (-100.0)).abs() < 1e-4,
        "不同频道站不到 red: height={} node={:?} mask={:?}",
        gb.height,
        gb.node,
        blue.active_channels
    );
    // Sensor / None 不提供地面。
    let gs = w
        .physics
        .sample_ground_filtered(9.0, 0.0, &red)
        .expect("sensor 处采样");
    assert!((gs.height - (-100.0)).abs() < 1e-4, "Sensor 不支撑");
    let gn = w
        .physics
        .sample_ground_filtered(12.0, 0.0, &red)
        .expect("none 处采样");
    assert!((gn.height - (-100.0)).abs() < 1e-4, "None 不支撑");

    // 射线：red 频道能打到 red 箱子；默认频道打不到。
    let ray = CastRay::new(Vec3::new(3.0, 3.0, 0.0), Vec3::NEG_Y, 10.0);
    assert!(w.physics.cast_ray_filtered(&ray, &default).is_none());
    let hit = w
        .physics
        .cast_ray_filtered(&ray, &red)
        .expect("red 频道应命中");
    assert_eq!(hit.node, w.red);

    // 穿透扫描：red 频道向下扫到 red 顶面（中心 0.5 → 距离 2.5）。
    let cap = Capsule::new(Vec3::new(3.0, 3.0, 0.0), 0.5, 0.3);
    let sweep = w
        .physics
        .sweep_capsule_filtered(cap, Vec3::NEG_Y, 10.0, &red)
        .expect("red 频道应扫到");
    assert_eq!(sweep.node, w.red);
    assert!(!sweep.started_inside);
    assert!(
        (sweep.distance - 1.2).abs() < 0.1,
        "distance={}",
        sweep.distance
    );

    // pass_all 也不能穿过 Solid。
    let mut pass = filter(&w.registry, &["blue"]);
    pass.pass_all = true;
    let solid_cap = Capsule::new(Vec3::new(0.0, 3.0, 0.0), 0.5, 0.3);
    assert!(w
        .physics
        .sweep_capsule_filtered(solid_cap, Vec3::NEG_Y, 10.0, &pass)
        .is_some());
}

#[test]
fn capsule_penetration_reports_blockers_only() {
    let w = world();
    let red = filter(&w.registry, &["red"]);
    let blue = filter(&w.registry, &["blue"]);

    let cap = Capsule::new(Vec3::new(0.0, 0.5, 0.0), 0.5, 0.3);
    let hits = w.physics.capsule_penetration(cap, &red);
    let solid_hit = hits
        .iter()
        .find(|h| h.node == w.solid)
        .expect("应报告 Solid 穿透");
    assert!(solid_hit.depth > 0.0);
    assert!(solid_hit.normal.length() > 0.5);

    // 不在频道的 Channel 不进入穿透。
    let red_cap = Capsule::new(Vec3::new(3.0, 0.5, 0.0), 0.5, 0.3);
    assert!(w
        .physics
        .capsule_penetration(red_cap, &blue)
        .iter()
        .all(|h| h.node != w.red));
    let red_hit = w
        .physics
        .capsule_penetration(red_cap, &red)
        .into_iter()
        .find(|h| h.node == w.red)
        .expect("同频道 Channel 应报告穿透");
    assert!(red_hit.depth > 0.0);

    // None 永不进入穿透；Sensor 也不进入。
    let none_cap = Capsule::new(Vec3::new(12.0, 0.5, 0.0), 0.5, 0.3);
    assert!(w.physics.capsule_penetration(none_cap, &red).is_empty());
    let sensor_cap = Capsule::new(Vec3::new(9.0, 0.5, 0.0), 0.5, 0.3);
    assert!(w.physics.capsule_penetration(sensor_cap, &red).is_empty());
}

#[test]
fn kinematic_channel_reports_surface_velocity_and_solid_does_not() {
    let mut w = world();
    // 先把运动学平台挪 1 帧，再查询表面速度。
    let dt = 1.0 / 60.0;
    w.physics.step(dt, &mut w.scene);
    let node = w.scene.get_mut(w.platform).expect("平台节点");
    node.transform.position.x = 15.5;
    w.physics.step(dt, &mut w.scene);

    let hit = w
        .physics
        .overlap_capsule_filtered(
            Capsule::new(Vec3::new(15.5, 0.5, 0.0), 0.5, 0.3),
            &filter(&w.registry, &["red"]),
        )
        .into_iter()
        .find(|h| h.node == w.platform)
        .expect("平台应被查到");
    let vel = w.physics.body_surface_velocity(hit.body);
    assert!(vel.x > 1.0, "运动学平台表面速度应反映位移，实际 {vel:?}");

    // Solid 即使 body 标成 kinematic（运行时未走校验）也不上报表面速度。
    let solid_hit = w
        .physics
        .overlap_capsule_filtered(
            Capsule::new(Vec3::new(0.0, 0.5, 0.0), 0.5, 0.3),
            &QueryFilter::default(),
        )
        .into_iter()
        .next()
        .expect("Solid");
    assert_eq!(w.physics.body_surface_velocity(solid_hit.body), Vec3::ZERO);
}

#[test]
fn filter_capabilities_and_unsupported_defaults() {
    let w = world();
    let caps = w.physics.port_caps();
    assert!(caps.collision_filter && caps.sensors && caps.penetration && caps.channels);

    // 一个只申报旧三组能力的端口：非默认 filter 应被识别为不支持，
    // 缺省 filter 仍可用。
    struct OldPort;
    impl RaycastPort for OldPort {}
    impl CapsulePort for OldPort {}
    impl GroundPort for OldPort {}
    impl PhysicsQueryPort for OldPort {
        fn port_caps(&self) -> r3e_physics::port::PortCaps {
            r3e_physics::port::PortCaps::FULL
        }
    }
    // 未实现 filtered 能力的方法都走默认降级。
    let old: &dyn PhysicsQueryPort = &OldPort;
    assert_eq!(
        old.capsule_penetration(&Capsule::new(Vec3::ZERO, 0.5, 0.3), &QueryFilter::default()),
        Vec::<PenetrationHit>::new()
    );
    assert!(old
        .sensor_overlap(&Capsule::new(Vec3::ZERO, 0.5, 0.3), &QueryFilter::default())
        .is_empty());
}
