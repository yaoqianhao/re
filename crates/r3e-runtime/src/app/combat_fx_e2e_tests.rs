//! H4 端到端（无头）：脚本显式激活 hitbox → CombatHost 结算 → 表现描述符 →
//! CombatFxRuntime 调度 → FxParticlePool 真资产生成 → 震屏采样 → 统计探针。

use super::*;
use r3e_core::host::CombatFxHost;

fn unique_tmp_dir(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "r3e_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&base).expect("temp dir");
    base
}

#[test]
fn headless_hit_triggers_particles_audio_shake_and_stats() {
    let dir = unique_tmp_dir("combat_fx_e2e");
    let scene_path = dir.join("fx_e2e.r3e.json");
    let script_path = dir.join("fx_e2e.rhai");
    std::fs::write(
        &scene_path,
        r#"{"name":"fx_e2e","objects":[
            {"name":"hero","position":[0.0,0.0,0.0]},
            {"name":"hero/root/ik_hand_r","parent":"hero","position":[0.0,1.1,0.0],"rotation":[0.0,-90.0,0.0],"visible":false},
            {"name":"dummy","position":[0.0,0.0,1.0]}
        ]}"#,
    )
    .expect("write scene");
    std::fs::write(
        &script_path,
        r#"
fn on_start() {
    combat_create("hero", "greatsword_hero");
    combat_create("dummy", "dummy_default");
    combat_activate("hero", "slash_1", "slash_1");
}
fn on_update(dt) {}
"#,
    )
    .expect("write script");

    let mut app = EngineApp::new(
        scene_path.clone(),
        script_path.clone(),
        CliOptions::default(),
        None,
    );
    let report = app.run_headless(2, 1.0 / 60.0);
    assert_eq!(report.frames, 2);

    let stats = app.combat_fx.stats();
    assert_eq!(stats.cues, 1, "应消费到 1 条命中描述符: {stats:?}");
    assert_eq!(stats.last_trigger, "hit");
    assert_eq!(stats.last_attacker, "hero");
    assert_eq!(stats.last_target, "dummy");
    assert_eq!(stats.vfx_spawned, 1);
    assert_eq!(stats.sfx_played, 1, "音效已派发（无设备时静默播放）");
    assert_eq!(stats.shake_triggered, 1);
    assert_eq!(stats.rumble_triggered, 1, "无手柄时静默记录");
    assert_eq!(stats.active_particles, 1, "命中火花粒子应已生成");
    assert!(!app.fx_particles.is_empty());
    assert_eq!(stats.audio_keys, 1);
    assert!(stats.shake_active, "命中当帧震屏应生效");
    assert!(stats.shake_offset[0].abs() + stats.shake_offset[1].abs() > 0.0);

    // 继续跑到 TTL 之后：命中粒子自动销毁，震屏衰减归零。
    let _ = app.run_headless(40, 1.0 / 60.0);
    let stats = app.combat_fx.stats();
    assert_eq!(stats.active_particles, 0, "TTL 到期应回收命中粒子");
    assert!(app.fx_particles.is_empty());
    assert!(!stats.shake_active, "震屏应按 trauma² 衰减归零");

    let _ = std::fs::remove_dir_all(&dir);
}
