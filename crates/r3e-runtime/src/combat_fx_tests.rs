use super::*;

fn profile(id: &str) -> FxProfileDto {
    FxProfileDto {
        id: id.to_string(),
        vfx: Some(FxVfxDto {
            effect: "assets/combat/fx/hit_spark.ron".to_string(),
            backend: "cpu".to_string(),
            ttl_sec: 0.22,
            max_active: 2,
            scale: 1.0,
            tint: Some([0.12, 0.52, 1.0, 1.0]),
        }),
        sfx: Some(FxSfxDto {
            path: "assets/audio/blip.wav".to_string(),
            volume: 0.8,
            min_dist: 1.0,
            max_dist: 20.0,
            max_concurrent: 2,
            cooldown_sec: 0.1,
        }),
        camera_shake: Some(FxShakeDto {
            trauma: 0.4,
            duration: 0.2,
            frequency: 30.0,
            directional: false,
            fov_punch: 1.0,
        }),
        rumble: Some(FxRumbleDto {
            low: 0.6,
            high: 0.3,
            duration_ms: 90,
        }),
    }
}

fn cue(trigger: &str, point: [f64; 3]) -> FxCueDto {
    FxCueDto {
        trigger: trigger.to_string(),
        attacker: "hero".to_string(),
        target: "dummy".to_string(),
        hitbox_id: "slash_1".to_string(),
        hurtbox_id: "body".to_string(),
        point,
        normal: [0.0, 0.0, 1.0],
        damage_type: "slash".to_string(),
        element: "fire".to_string(),
        amount: 24.0,
        combo_hits: 1,
        profile: profile("slash_hit"),
        ..FxCueDto::default()
    }
}

#[test]
fn automatic_cue_dispatches_all_channels_and_tracks_stats() {
    let queue = Rc::new(RefCell::new(vec![cue("hit", [0.0, 1.0, 2.0])]));
    let fx = CombatFxRuntime::new(queue.clone());
    let d = fx.step(1.0 / 60.0);
    assert_eq!(d.particles.len(), 1);
    assert_eq!(d.particles[0].effect, "assets/combat/fx/hit_spark.ron");
    assert_eq!(d.particles[0].pos, [0.0, 1.0, 2.0]);
    assert_eq!(d.particles[0].tint, Some([0.12, 0.52, 1.0, 1.0]));
    assert_eq!(d.sounds.len(), 1);
    assert_eq!(d.sounds[0].key, "combat_fx/slash_hit#0");
    assert_eq!(d.sounds[0].pos, [0.0, 1.0, 2.0]);
    assert_eq!(d.rumbles.len(), 1);
    assert!(d.shake.active && d.shake.magnitude > 0.0);
    let s = fx.stats();
    assert_eq!(s.cues, 1);
    assert_eq!(s.vfx_spawned, 1);
    assert_eq!(s.sfx_played, 1);
    assert_eq!(s.shake_triggered, 1);
    assert_eq!(s.rumble_triggered, 1);
    assert_eq!(s.last_trigger, "hit");
    assert_eq!(s.last_attacker, "hero");
    assert_eq!(s.last_point, [0.0, 1.0, 2.0]);
    assert_eq!(s.audio_keys, 1);
    // 震屏随时间衰减并归零（确定性，不读墙钟）。
    let mut last_amp = d.shake.magnitude;
    for _ in 0..30 {
        let step = fx.step(1.0 / 60.0);
        assert!(step.shake.magnitude <= last_amp);
        last_amp = step.shake.magnitude;
    }
    assert!(!fx.camera_shake_sample().active);
    assert!(!fx.stats().shake_active);
}

#[test]
fn sfx_cooldown_slots_and_channel_switches_suppress() {
    let queue = Rc::new(RefCell::new(Vec::new()));
    let fx = CombatFxRuntime::new(queue.clone());
    let dt = 1.0 / 60.0;
    queue.borrow_mut().push(cue("hit", [0.0; 3]));
    let d1 = fx.step(dt);
    assert_eq!(d1.sounds.len(), 1);
    assert_eq!(d1.sounds[0].key, "combat_fx/slash_hit#0");
    // 冷却期内（0.1s）同档第二击被抑制。
    queue.borrow_mut().push(cue("hit", [0.0; 3]));
    let d2 = fx.step(dt);
    assert!(d2.sounds.is_empty());
    assert_eq!(fx.stats().sfx_suppressed, 1);
    // 冷却结束后轮到下一个槽（#1）。
    for _ in 0..8 {
        let _ = fx.step(dt);
    }
    queue.borrow_mut().push(cue("hit", [0.0; 3]));
    let d3 = fx.step(dt);
    assert_eq!(d3.sounds[0].key, "combat_fx/slash_hit#1");
    // 关掉 vfx 通道：只抑制粒子，音效照常。
    assert!(fx.set_channel("vfx", false));
    for _ in 0..8 {
        let _ = fx.step(dt);
    }
    queue.borrow_mut().push(cue("hit", [0.0; 3]));
    let d4 = fx.step(dt);
    assert!(d4.particles.is_empty());
    assert_eq!(d4.sounds.len(), 1);
    assert_eq!(fx.stats().vfx_suppressed, 1);
    // 总开关关闭：全部通道抑制。
    assert!(fx.set_enabled(false));
    queue.borrow_mut().push(cue("hit", [0.0; 3]));
    let d5 = fx.step(dt);
    assert!(d5.particles.is_empty() && d5.sounds.is_empty() && d5.rumbles.is_empty());
    assert_eq!(fx.stats().vfx_suppressed, 2);
    assert!(!fx.enabled());
}

#[test]
fn manual_requests_validate_and_dispatch() {
    let fx = CombatFxRuntime::new(Rc::new(RefCell::new(Vec::new())));
    assert!(!fx.shake(1.5, 0.2, 30.0, 0.0), "trauma 越界应被拒");
    assert!(!fx.rumble(0.0, 0.0, 100), "low/high 同时为 0 应被拒");
    assert!(!fx.vfx("", [0.0; 3], None, 1.0), "空路径应被拒");
    assert!(
        !fx.vfx("a.ron", [0.0; 3], Some("metal"), 1.0),
        "未知后端应被拒"
    );
    assert!(
        !fx.sfx("a.wav", [0.0; 3], 1.0, 10.0, 5.0),
        "max<=min 应被拒"
    );
    assert_eq!(fx.stats().rejected, 5);
    assert!(
        !fx.vfx_tinted("a.ron", [0.0; 3], None, 1.0, Some([3.0, 0.0, 0.0, 1.0])),
        "tint 越界应被拒"
    );
    assert_eq!(fx.stats().rejected, 6);
    assert!(fx.shake(0.5, 0.25, 26.0, 2.0));
    assert!(fx.rumble(0.5, 0.2, 120));
    assert!(fx.vfx("assets/combat/fx/hit_spark.ron", [1.0, 2.0, 3.0], None, 1.5));
    assert!(fx.vfx_tinted(
        "assets/combat/fx/hit_spark.ron",
        [1.0, 2.0, 3.0],
        None,
        1.0,
        Some([0.1, 0.5, 0.9, 1.0])
    ));
    assert!(fx.sfx("a.wav", [0.5, 0.5, 0.5], 0.7, 1.0, 15.0));
    let d = fx.step(1.0 / 60.0);
    assert_eq!(d.particles.len(), 2);
    assert_eq!(d.particles[0].scale, 1.5);
    assert_eq!(d.particles[1].tint, Some([0.1, 0.5, 0.9, 1.0]));
    assert_eq!(d.sounds.len(), 1);
    assert_eq!(d.rumbles.len(), 1);
    assert!(d.shake.active);
    assert_eq!(fx.stats().manual_requests, 5);
    assert!(!fx.set_channel("unknown", true));
    assert!(!fx.channel_enabled("unknown"));
    assert!(fx.clear());
    let s = fx.stats();
    assert_eq!(s.cues, 0);
    assert_eq!(s.manual_requests, 0);
    assert!(!s.shake_active);
}

#[test]
fn directional_shake_keeps_normal_and_stronger_shake_is_not_restarted() {
    let fx = CombatFxRuntime::new(Rc::new(RefCell::new(Vec::new())));
    assert!(fx.shake(0.6, 0.3, 25.0, 0.0));
    let _ = fx.step(0.05);
    // 更弱的第二次请求不重启衰减。
    assert!(fx.shake(0.08, 0.3, 25.0, 0.0));
    let sample = fx.camera_shake_sample();
    assert!(sample.active);
    let amp_before = sample.magnitude;
    let _ = fx.step(0.05);
    assert!(fx.camera_shake_sample().magnitude < amp_before);
}
