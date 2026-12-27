//! P2 集成测试：动作运动模板宿主（模板扫描、绑定、Script/Host 写回、
//! 频道/视野同步、规则/属性覆盖、统计与清理）。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use glam::Quat;
use r3e_core::host::{
    ActionMotionHost, CharacterAttributesDto, CollisionFilterDto, MotionCommandDto, MotionRuleDto,
    WritebackModeDto,
};
use r3e_core::{CharacterSpec, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::port::{
    Capsule, CapsulePort, CastRay, GroundPort, GroundSample, PhysicsQueryPort, PortCaps, PortHit,
    RaycastPort,
};
use r3e_runtime::{load_default_templates, MotionHost, TemplateRegistry};

const BASIC_JSON: &str = include_str!("../../../assets/motion/basic_locomotion.json");
const GREATSWORD_JSON: &str = include_str!("../../../assets/motion/greatsword_hero.json");

/// 平地端口：地面 y=0，无其他刚体（用于写回/频道/规则等上层路径）。
struct FlatPort;

impl RaycastPort for FlatPort {
    fn cast_ray(&self, _ray: &CastRay) -> Option<PortHit> {
        None
    }
}

impl CapsulePort for FlatPort {
    fn capsule_overlap(&self, _capsule: &Capsule) -> Vec<PortHit> {
        Vec::new()
    }
}

impl GroundPort for FlatPort {
    fn sample_ground(&self, _x: f32, _z: f32) -> Option<GroundSample> {
        Some(GroundSample::flat(0.0))
    }
}

impl PhysicsQueryPort for FlatPort {
    fn port_caps(&self) -> PortCaps {
        PortCaps::FULL
    }
}

fn test_scene() -> Scene {
    let mut scene = Scene::new();
    let mut hero_char = CharacterSpec::default();
    hero_char.base_attributes.mass = 2.0;
    hero_char.base_attributes.strength = 3.0;
    let desc = ObjectDesc {
        name: "hero".to_string(),
        position: Some([1.0, 0.0, 2.0]),
        rotation: Some([0.0, 90.0, 0.0]),
        tags: Some(vec!["player".to_string()]),
        channels: Some(vec!["default".to_string(), "red".to_string()]),
        character: Some(hero_char),
        ..ObjectDesc::default()
    };
    scene.spawn(desc).expect("spawn hero");
    let _ = scene.spawn(ObjectDesc {
        name: "prop".to_string(),
        position: Some([5.0, 0.0, 0.0]),
        ..ObjectDesc::default()
    });
    scene
}

fn make_host(
    writeback: WritebackModeDto,
    contact_rotation: bool,
) -> (MotionHost, Rc<RefCell<Document>>) {
    let doc = Rc::new(RefCell::new(Document::new(test_scene())));
    let host = MotionHost::new(
        doc.clone(),
        Rc::new(FlatPort),
        load_default_templates(),
        writeback,
        contact_rotation,
    );
    (host, doc)
}

fn cmd(dt: f64) -> MotionCommandDto {
    MotionCommandDto {
        dt,
        ..MotionCommandDto::default()
    }
}

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-4, "期望 {b}，实际 {a}");
}

fn approx3(a: [f64; 3], b: [f64; 3]) {
    for i in 0..3 {
        assert!(
            (a[i] - b[i]).abs() < 1e-4,
            "轴 {i}: 期望 {:?}，实际 {:?}",
            b,
            a
        );
    }
}

#[test]
fn template_registry_scans_good_and_skips_bad_and_duplicate() {
    let dir = std::env::temp_dir().join(format!("r3e_motion_templates_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a_basic.json"), BASIC_JSON).unwrap();
    std::fs::write(dir.join("b_dup.json"), BASIC_JSON).unwrap();
    std::fs::write(dir.join("c_bad.json"), "{ not valid json").unwrap();
    std::fs::write(dir.join("d_sword.json"), GREATSWORD_JSON).unwrap();
    let mut reg = TemplateRegistry::new();
    assert_eq!(reg.load_dir(&dir), 2, "坏文件与重复 id 应跳过");
    assert_eq!(reg.ids(), vec!["basic_locomotion", "greatsword_hero"]);
    assert_eq!(reg.errors().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);

    // 启动装配从仓库 assets/motion 扫描到真实模板（含 P4 课程巡游代理模板）。
    let defaults = load_default_templates();
    let ids = defaults.ids();
    assert!(ids.contains(&"basic_locomotion".to_string()));
    assert!(ids.contains(&"greatsword_hero".to_string()));
}

#[test]
fn bind_requires_node_and_template_and_reads_node_attrs() {
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert!(!host.bind("ghost", "basic_locomotion"), "节点不存在应拒绝");
    assert!(!host.bind("hero", "no_such_template"), "模板不存在应拒绝");
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(host.has_actor("hero"));
    assert_eq!(host.actor_names(), vec!["hero".to_string()]);

    let state = host.state("hero").expect("绑定后应有状态");
    approx(state.output.facing_deg, 90.0);
    approx3(state.output.feet, [1.0, 0.0, 2.0]);
    assert!(state.output.ok);
    // C3=B + C11=C：几何以模板（半径 0.35）为准，基础属性仍读节点 CharacterSpec。
    assert_eq!(state.output.attributes.mass, 2.0);
    assert_eq!(state.output.attributes.strength, 3.0);
    // 模板缺省频道 default。
    assert!(state.output.channels.contains(&"default".to_string()));

    // 重复 Bind 幂等重建。
    assert!(host.bind("hero", "basic_locomotion"));
    assert_eq!(host.actor_names(), vec!["hero".to_string()]);
}

#[test]
fn writeback_modes_output_identical_and_host_writes_node() {
    let (script, script_doc) = make_host(WritebackModeDto::Script, false);
    let (hb, host_doc) = make_host(WritebackModeDto::Host, false);
    assert!(script.bind("hero", "basic_locomotion"));
    assert!(hb.bind("hero", "basic_locomotion"));

    let mut c = cmd(1.0 / 60.0);
    c.wish_dir = [1.0, 0.0, 0.0];
    c.tier = "run".to_string();
    let a = script.step("hero", &c);
    let b = hb.step("hero", &c);
    assert!(a.ok && b.ok);
    assert_eq!(a.writeback_mode, WritebackModeDto::Script);
    assert_eq!(b.writeback_mode, WritebackModeDto::Host);
    approx3(a.feet, b.feet);
    approx(a.facing_deg, b.facing_deg);
    approx(a.speed, b.speed);
    assert_eq!(a.orientation, b.orientation);
    assert_eq!(a.channels, b.channels);
    assert_eq!(a.grounded, b.grounded);
    assert!(a.speed > 0.0);

    // Script 模式不写节点；Host 模式把脚底位置与仅 yaw 写回 Transform。
    let script_node = script_doc.borrow().find("hero").unwrap().transform;
    approx3(
        [
            script_node.position.x as f64,
            script_node.position.y as f64,
            script_node.position.z as f64,
        ],
        [1.0, 0.0, 2.0],
    );
    let host_node = host_doc.borrow().find("hero").unwrap().transform;
    approx3(
        [
            host_node.position.x as f64,
            host_node.position.y as f64,
            host_node.position.z as f64,
        ],
        b.feet,
    );
    // 只有 yaw：四元数 x/z 分量为 0，且与 facing_deg 对应。
    assert!(host_node.rotation.x.abs() < 1e-5 && host_node.rotation.z.abs() < 1e-5);
    let expected_q = Quat::from_rotation_y((b.facing_deg as f32).to_radians());
    assert!((host_node.rotation.y - expected_q.y).abs() < 1e-3);
    assert!((host_node.rotation.w - expected_q.w).abs() < 1e-3);

    // teleport：Host 立即同步节点，Script 不动节点。
    assert!(script.teleport("hero", [3.0, 0.0, 4.0], 15.0));
    assert!(hb.teleport("hero", [3.0, 0.0, 4.0], 15.0));
    let script_node = script_doc.borrow().find("hero").unwrap().transform;
    approx3(
        [
            script_node.position.x as f64,
            script_node.position.y as f64,
            script_node.position.z as f64,
        ],
        [1.0, 0.0, 2.0],
    );
    let host_node = host_doc.borrow().find("hero").unwrap().transform;
    approx3(
        [
            host_node.position.x as f64,
            host_node.position.y as f64,
            host_node.position.z as f64,
        ],
        [3.0, 0.0, 4.0],
    );
    let st = hb.state("hero").expect("state");
    approx(st.output.facing_deg, 15.0);
    // teleport 清零速度。
    approx(st.output.speed, 0.0);
    assert!(st.output.action.is_none());
}

#[test]
fn teleport_invalid_values_rejected() {
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert!(!host.teleport("hero", [1.0, 0.0, 1.0], 0.0), "未绑定应拒绝");
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(!host.teleport("hero", [f64::NAN, 0.0, 0.0], 0.0));
    assert!(!host.teleport("hero", [0.0, 0.0, 0.0], f64::INFINITY));
}

#[test]
fn channels_view_channels_and_changed_event() {
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(
        !host.set_channels("hero", &["bad name!".to_string()]),
        "非法频道名应拒绝"
    );
    assert!(host.set_channels("hero", &["red".to_string()]));
    let out = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out.channels, vec!["red".to_string()]);
    assert!(out.channel_changed);
    let ev = out
        .events
        .iter()
        .find(|e| e.kind == "channel_changed")
        .expect("应产生 channel_changed 事件");
    assert_eq!(ev.channels.as_deref(), Some(&["red".to_string()][..]));

    // 视野频道独立于碰撞：默认跟随 active。
    assert_eq!(out.view_channels, vec!["red".to_string()]);
    let view_mask = host.primary_view_channels().expect("主视角视野掩码");
    assert!(view_mask.contains_any(out_mask(&["red"])));
    assert!(host.set_view_channels("hero", Some(&["default".to_string()])));
    let out2 = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out2.channels, vec!["red".to_string()]);
    assert_eq!(out2.view_channels, vec!["default".to_string()]);
    assert!(out2.channel_changed, "视野变化也应报告 channel_changed");

    // 清空视图覆盖 = 跟随 active；"*" = 全频道。
    assert!(host.set_view_channels("hero", None));
    let out3 = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out3.view_channels, vec!["red".to_string()]);
    assert!(host.set_channels("hero", &["*".to_string()]));
    let out4 = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out4.channels, vec!["*".to_string()]);
    assert_eq!(
        host.primary_view_channels(),
        Some(r3e_core::ChannelMask::ALL)
    );

    // 视图频道非法名同样拒绝，且不影响既有覆盖。
    assert!(!host.set_view_channels("hero", Some(&["bad name!".to_string()])));
}

fn out_mask(names: &[&str]) -> r3e_core::ChannelMask {
    let registry = r3e_core::ChannelRegistry::from_names(["default", "red"]).unwrap();
    let list: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    r3e_core::ChannelMask::from_names(&list, &registry).unwrap()
}

#[test]
fn rule_override_and_attributes_roundtrip() {
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert!(host.bind("hero", "basic_locomotion"));
    let rule = MotionRuleDto {
        filter: Some(CollisionFilterDto {
            pass_all: true,
            collide_tags: vec!["wall".to_string()],
            pass_tags: vec!["ghost".to_string()],
            sense_tags: vec!["trigger".to_string()],
            ignore_sensors: true,
        }),
        channels: Some(vec!["red".to_string()]),
        velocity_on_block: Some("preserve".to_string()),
        rotation: Some("resolve".to_string()),
        ignore_attributes: Some(true),
        gravity_scale: Some(0.5),
        keep_action_progress_on_block: Some(true),
        overlap_resolve: Some("allow_exit_only".to_string()),
    };
    assert!(host.set_rule_override("hero", Some(&rule)));
    let out = host.step("hero", &cmd(1.0 / 60.0));
    let r = &out.rule;
    let f = r.filter.as_ref().expect("filter 输出必填");
    assert!(f.pass_all && f.ignore_sensors);
    assert_eq!(f.collide_tags, vec!["wall".to_string()]);
    assert_eq!(f.pass_tags, vec!["ghost".to_string()]);
    assert_eq!(f.sense_tags, vec!["trigger".to_string()]);
    assert_eq!(r.channels, Some(vec!["red".to_string()]));
    assert_eq!(r.velocity_on_block.as_deref(), Some("preserve"));
    assert_eq!(r.rotation.as_deref(), Some("resolve"));
    assert_eq!(r.ignore_attributes, Some(true));
    assert_eq!(r.gravity_scale, Some(0.5));
    assert_eq!(r.keep_action_progress_on_block, Some(true));
    assert_eq!(r.overlap_resolve.as_deref(), Some("allow_exit_only"));

    // 非法频道名整条拒绝，旧覆盖保留。
    let bad = MotionRuleDto {
        channels: Some(vec!["bad name!".to_string()]),
        velocity_on_block: Some("zero".to_string()),
        ..MotionRuleDto::default()
    };
    assert!(!host.set_rule_override("hero", Some(&bad)));
    let out_kept = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out_kept.rule.velocity_on_block.as_deref(), Some("preserve"));

    // 清空频道覆盖（空数组 = 回退基础频道）与清除全部覆盖。
    let clear_channels = MotionRuleDto {
        channels: Some(Vec::new()),
        ..MotionRuleDto::default()
    };
    assert!(host.set_rule_override("hero", Some(&clear_channels)));
    let out_cleared_ch = host.step("hero", &cmd(1.0 / 60.0));
    assert!(out_cleared_ch.rule.channels.is_none());
    assert_eq!(out_cleared_ch.channels, vec!["default".to_string()]);

    assert!(host.set_rule_override("hero", None));
    let out_clear = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out_clear.rule.velocity_on_block.as_deref(), Some("clip"));
    assert_eq!(out_clear.rule.rotation.as_deref(), Some("off"));
    assert_eq!(out_clear.rule.gravity_scale, Some(1.0));
    assert!(!out_clear.rule.filter.unwrap().pass_all);

    // 属性覆盖：非法拒绝，合法生效并反映在输出。
    assert!(!host.set_attributes(
        "hero",
        &CharacterAttributesDto {
            mass: -1.0,
            strength: 1.0,
            extra: Vec::new(),
        }
    ));
    assert!(host.set_attributes(
        "hero",
        &CharacterAttributesDto {
            mass: 4.0,
            strength: 6.0,
            extra: Vec::new(),
        }
    ));
    let st = host.state("hero").expect("state");
    assert_eq!(st.output.attributes.mass, 4.0);
    assert_eq!(st.output.attributes.strength, 6.0);
}

#[test]
fn actions_external_stats_and_cleanup() {
    let (host, _doc) = make_host(WritebackModeDto::Host, false);
    assert!(
        !host.request_action("hero", "dodge", [0.0, 0.0], 1.0),
        "未绑定应失败"
    );
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(!host.request_action("hero", "no_such_action", [0.0, 0.0], 1.0));
    assert!(host.request_action("hero", "dodge", [1.0, 0.0], 1.0));
    let mut c = cmd(1.0 / 60.0);
    c.wish_dir = [0.0, 0.0, 1.0];
    let out = host.step("hero", &c);
    let action = out.action.expect("应报告动作");
    assert_eq!(action.id, "dodge");

    // 外力：推入后步进应产生位移。
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(host.push_external("hero", [1.0, 0.0, 0.0]));
    let before = host.state("hero").unwrap().output.feet;
    let moved = host.step("hero", &cmd(1.0 / 60.0));
    assert!(moved.feet[0] > before[0] + 0.5, "外力应推动角色");

    // 统计：步数累加且带写回模式。
    let stats = host.stats();
    assert!(stats.steps >= 1);
    assert_eq!(stats.writeback_mode, WritebackModeDto::Host);
    assert_eq!(host.writeback_mode(), WritebackModeDto::Host);

    // 未绑定 actor 的 step 返回 ok = false 零输出（写回模式如实）。
    let missing = host.step("ghost", &cmd(1.0 / 60.0));
    assert!(!missing.ok);
    assert_eq!(missing.writeback_mode, WritebackModeDto::Host);

    // Unbind / Clear：绑定消失，state 为 None，重复 unbind 为 false。
    assert!(host.unbind("hero"));
    assert!(host.state("hero").is_none());
    assert!(!host.unbind("hero"));
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(host.clear());
    assert!(host.state("hero").is_none());
    assert!(host.actor_names().is_empty());
    assert!(host.primary_view_channels().is_none());
}

#[test]
fn priority_actor_view_channels_and_stats_sum() {
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(host.set_view_channels("hero", Some(&["red".to_string()])));
    let stats = host.stats();
    assert_eq!(stats.steps, 0, "未步进前统计为零");
    let out = host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(out.view_channels, vec!["red".to_string()]);
    assert_eq!(host.primary_view_channels(), Some(out_mask(&["red"])));
    assert_eq!(host.stats().steps, 1);
}

#[test]
fn render_view_mask_syncs_actor_view_to_renderer_channel() {
    // 未绑定 / 未注入：回落 DEFAULT。
    let null = r3e_core::host::NullActionMotionHost::new();
    assert_eq!(
        r3e_runtime::motion_host::render_view_mask(&null),
        r3e_core::ChannelMask::DEFAULT
    );
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert_eq!(
        r3e_runtime::motion_host::render_view_mask(&host),
        r3e_core::ChannelMask::DEFAULT
    );
    assert!(host.bind("hero", "basic_locomotion"));
    // 默认 view_channels 跟随 active（模板默认 default）。
    host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(
        r3e_runtime::motion_host::render_view_mask(&host),
        r3e_core::ChannelMask::DEFAULT
    );
    assert!(host.set_view_channels("hero", Some(&["red".to_string()])));
    host.step("hero", &cmd(1.0 / 60.0));
    assert_eq!(
        r3e_runtime::motion_host::render_view_mask(&host),
        out_mask(&["red"])
    );
}

#[test]
fn render_view_masks_lists_each_actor_in_sorted_order() {
    let null = r3e_core::host::NullActionMotionHost::new();
    assert_eq!(
        r3e_runtime::motion_host::render_view_masks(&null),
        vec![r3e_core::ChannelMask::DEFAULT],
        "无宿主 actor 回落单视图缺省"
    );
    let (host, _doc) = make_host(WritebackModeDto::Script, false);
    assert!(host.bind("hero", "basic_locomotion"));
    assert!(host.bind("prop", "basic_locomotion"));
    assert!(host.set_view_channels("hero", Some(&["red".to_string()])));
    assert!(host.set_view_channels("prop", Some(&["default".to_string()])));
    host.step("hero", &cmd(1.0 / 60.0));
    host.step("prop", &cmd(1.0 / 60.0));
    // 字典序：hero(red) 在前、prop(default) 在后；单视图主视角读数保持不变。
    assert_eq!(
        r3e_runtime::motion_host::render_view_masks(&host),
        vec![out_mask(&["red"]), r3e_core::ChannelMask::DEFAULT]
    );
    assert_eq!(
        host.primary_view_channels(),
        Some(out_mask(&["red"])),
        "多视图列表不改变单视图主视角回落"
    );
}

#[test]
fn cli_parses_motion_switches() {
    let root = PathBuf::from(".");
    let parsed = r3e_runtime::parse(
        vec![
            "r3e".to_string(),
            "--motion-writeback".to_string(),
            "host".to_string(),
            "--motion-contact-rotation".to_string(),
            "off".to_string(),
        ],
        root.clone(),
    );
    assert_eq!(parsed.cli.motion_writeback.as_deref(), Some("host"));
    assert_eq!(parsed.cli.motion_contact_rotation, Some(false));

    let parsed = r3e_runtime::parse(
        vec!["r3e".to_string(), "--motion-contact-rotation".to_string()],
        root.clone(),
    );
    assert_eq!(parsed.cli.motion_contact_rotation, Some(true));

    let parsed = r3e_runtime::parse(
        vec![
            "r3e".to_string(),
            "--motion-writeback=script".to_string(),
            "--motion-contact-rotation=on".to_string(),
        ],
        root,
    );
    assert_eq!(parsed.cli.motion_writeback.as_deref(), Some("script"));
    assert_eq!(parsed.cli.motion_contact_rotation, Some(true));
}
