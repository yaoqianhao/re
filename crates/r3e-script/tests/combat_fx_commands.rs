//! H4 脚本层测试：`fx_*` 命令参数搬运、开关 / 探针 Map 固定键与空宿主降级。

use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::host::{
    ActionMotionHost, CombatFxHost, CombatFxReq, CombatFxRsp, CombatFxStatsDto,
    NullActionMotionHost, NullAudioHost, NullCharacterHost, NullCombatFxHost, NullCombatHost,
    NullPhysicsHost, NullTerrainHost,
};
use r3e_core::InputState;
use r3e_doc::Document;
use r3e_script::ScriptHost;

type Log = Rc<RefCell<Vec<String>>>;

fn host_with_fx(fx: Rc<dyn CombatFxHost>) -> ScriptHost {
    let scene_src = r#"{"name":"fx_test","objects":[
        {"name":"hero","position":[0.0,0.0,0.0]}
    ]}"#;
    let doc = Rc::new(RefCell::new(
        Document::from_json_str(scene_src).expect("最小场景应解析成功"),
    ));
    let input = Rc::new(RefCell::new(InputState::default()));
    let motion: Rc<dyn ActionMotionHost> = Rc::new(NullActionMotionHost::new());
    ScriptHost::new_with_combat_fx(
        doc,
        Rc::new(NullPhysicsHost),
        input,
        Rc::new(NullAudioHost),
        Rc::new(NullCharacterHost::new()),
        Rc::new(NullTerrainHost::new()),
        motion,
        Rc::new(NullCombatHost::new()),
        fx,
    )
}

fn eval<T: 'static>(host: &mut ScriptHost, src: &str) -> T {
    let v = host
        .eval(src)
        .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"));
    v.try_cast::<T>()
        .unwrap_or_else(|| panic!("脚本返回类型不符: {src}"))
}

fn spy_fx(log: Log) -> Rc<dyn CombatFxHost> {
    Rc::new(move |req: CombatFxReq<'_>| match req {
        CombatFxReq::Shake {
            trauma,
            duration,
            frequency,
            fov_punch,
        } => {
            log.borrow_mut().push(format!(
                "shake {trauma:.2} {duration:.2} {frequency:.0} {fov_punch:.2}"
            ));
            CombatFxRsp::Bool(true)
        }
        CombatFxReq::Rumble {
            low,
            high,
            duration_ms,
        } => {
            log.borrow_mut()
                .push(format!("rumble {low:.2} {high:.2} {duration_ms}"));
            CombatFxRsp::Bool(true)
        }
        CombatFxReq::Vfx {
            effect,
            pos,
            backend,
            scale,
            tint,
        } => {
            let tint_text = tint
                .map(|t| format!(" tint={:.2}/{:.2}/{:.2}/{:.2}", t[0], t[1], t[2], t[3]))
                .unwrap_or_default();
            log.borrow_mut().push(format!(
                "vfx {effect} {} {} {} {} {scale:.2}{tint_text}",
                pos[0],
                pos[1],
                pos[2],
                backend.unwrap_or("-")
            ));
            CombatFxRsp::Bool(true)
        }
        CombatFxReq::Sfx {
            path,
            pos,
            volume,
            min_dist,
            max_dist,
        } => {
            log.borrow_mut().push(format!(
                "sfx {path} {} {} {} {volume:.2} {min_dist:.1} {max_dist:.1}",
                pos[0], pos[1], pos[2]
            ));
            CombatFxRsp::Bool(true)
        }
        CombatFxReq::SetEnabled { on } => {
            log.borrow_mut().push(format!("set_enabled {on}"));
            CombatFxRsp::Bool(true)
        }
        CombatFxReq::Enabled => CombatFxRsp::Bool(true),
        CombatFxReq::SetChannel { channel, on } => {
            log.borrow_mut().push(format!("set_channel {channel} {on}"));
            CombatFxRsp::Bool(
                channel == "vfx" || channel == "sfx" || channel == "shake" || channel == "rumble",
            )
        }
        CombatFxReq::ChannelEnabled { channel } => CombatFxRsp::Bool(channel == "vfx"),
        CombatFxReq::Stats => CombatFxRsp::Stats(Box::new(CombatFxStatsDto {
            enabled: true,
            vfx_enabled: true,
            sfx_enabled: false,
            shake_enabled: true,
            rumble_enabled: false,
            cues: 3,
            vfx_spawned: 2,
            vfx_suppressed: 1,
            sfx_played: 1,
            sfx_suppressed: 2,
            shake_triggered: 2,
            rumble_triggered: 1,
            manual_requests: 4,
            rejected: 1,
            active_particles: 1,
            audio_keys: 2,
            shake_active: true,
            shake_trauma: 0.5,
            shake_offset: [0.25, -0.125, 0.0],
            last_trigger: "crit".to_string(),
            last_attacker: "hero".to_string(),
            last_target: "dummy".to_string(),
            last_point: [0.0, 1.0, 1.0],
        })),
        CombatFxReq::Clear => {
            log.borrow_mut().push("clear".to_string());
            CombatFxRsp::Bool(true)
        }
    })
}

#[test]
fn fx_commands_forward_and_expose_fixed_map_keys() {
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_fx(spy_fx(log.clone()));

    assert!(eval::<bool>(&mut host, r#"fx_shake(0.4)"#));
    assert!(eval::<bool>(&mut host, r#"fx_shake(0.4, 0.3)"#));
    assert!(eval::<bool>(&mut host, r#"fx_rumble(0.6, 0.3, 90)"#));
    assert!(eval::<bool>(
        &mut host,
        r#"fx_particle("a.ron", 1.0, 2.0, 3.0)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"fx_particle_ex("b.ron", 0.0, 1.0, 2.0, "wgpu", 1.5)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"fx_particle_ex("c.ron", 0.0, 1.0, 2.0, "cpu", 1.2, 1.0, 0.32, 0.08, 1.0)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"fx_sound("s.wav", 1.0, 1.0, 1.0)"#
    ));
    assert!(eval::<bool>(
        &mut host,
        r#"fx_sound_ex("t.wav", 0.0, 1.0, 2.0, 0.7, 2.0, 40.0)"#
    ));
    assert!(eval::<bool>(&mut host, r#"fx_enabled()"#));
    assert!(eval::<bool>(&mut host, r#"fx_set_enabled(false)"#));
    assert!(eval::<bool>(&mut host, r#"fx_set_channel("vfx", false)"#));
    assert!(!eval::<bool>(&mut host, r#"fx_set_channel("nope", true)"#));
    assert!(eval::<bool>(&mut host, r#"fx_clear()"#));

    let lines = log.borrow().clone();
    assert!(
        lines.contains(&"shake 0.40 0.18 28 0.00".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"shake 0.40 0.30 28 0.00".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"rumble 0.60 0.30 90".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"vfx a.ron 1 2 3 - 1.00".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"vfx b.ron 0 1 2 wgpu 1.50".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"vfx c.ron 0 1 2 cpu 1.20 tint=1.00/0.32/0.08/1.00".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"sfx s.wav 1 1 1 1.00 1.0 30.0".to_string()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"sfx t.wav 0 1 2 0.70 2.0 40.0".to_string()),
        "{lines:?}"
    );
    assert!(lines.contains(&"set_enabled false".to_string()));
    assert!(lines.contains(&"set_channel vfx false".to_string()));
    assert!(lines.contains(&"clear".to_string()));

    // 统计 Map 键集合固定齐全且值正确搬运。
    let stats = eval::<rhai::Map>(&mut host, r#"fx_stats()"#);
    for key in [
        "enabled",
        "vfx_enabled",
        "sfx_enabled",
        "shake_enabled",
        "rumble_enabled",
        "cues",
        "vfx_spawned",
        "vfx_suppressed",
        "sfx_played",
        "sfx_suppressed",
        "shake_triggered",
        "rumble_triggered",
        "manual_requests",
        "rejected",
        "active_particles",
        "audio_keys",
        "shake_active",
        "shake_trauma",
        "shake_offset",
        "last_trigger",
        "last_attacker",
        "last_target",
        "last_point",
    ] {
        assert!(stats.contains_key(key), "fx_stats 缺键 `{key}`");
    }
    assert!(stats["enabled"].as_bool().unwrap());
    assert_eq!(stats["cues"].as_int().unwrap(), 3);
    assert_eq!(stats["vfx_spawned"].as_int().unwrap(), 2);
    assert_eq!(stats["sfx_suppressed"].as_int().unwrap(), 2);
    assert_eq!(stats["last_trigger"].clone().into_string().unwrap(), "crit");
    let off = stats["shake_offset"].clone().into_array().unwrap();
    assert_eq!(off.len(), 3);
    assert!((off[0].as_float().unwrap() - 0.25).abs() < 1e-9);
}

#[test]
fn fx_commands_degrade_safely_with_null_host() {
    let mut host = host_with_fx(Rc::new(NullCombatFxHost::new()));
    assert!(!eval::<bool>(&mut host, r#"fx_shake(0.4)"#));
    assert!(!eval::<bool>(&mut host, r#"fx_rumble(0.5, 0.2, 80)"#));
    assert!(!eval::<bool>(
        &mut host,
        r#"fx_particle("a.ron", 0.0, 0.0, 0.0)"#
    ));
    assert!(!eval::<bool>(
        &mut host,
        r#"fx_sound("a.wav", 0.0, 0.0, 0.0)"#
    ));
    assert!(!eval::<bool>(&mut host, r#"fx_enabled()"#));
    assert!(!eval::<bool>(&mut host, r#"fx_set_enabled(true)"#));
    assert!(!eval::<bool>(&mut host, r#"fx_set_channel("vfx", true)"#));
    assert!(!eval::<bool>(&mut host, r#"fx_clear()"#));
    let stats = eval::<rhai::Map>(&mut host, r#"fx_stats()"#);
    assert!(!stats["enabled"].as_bool().unwrap());
    assert_eq!(stats["cues"].as_int().unwrap(), 0);
    assert_eq!(stats["last_trigger"].clone().into_string().unwrap(), "");
}
