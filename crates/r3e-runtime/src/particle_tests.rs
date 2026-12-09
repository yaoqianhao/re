use super::*;
use particle_core::{EmitterAsset, EmitterTrack, ModuleAsset, ModuleStage};

#[allow(clippy::field_reassign_with_default)] // 测试夹具逐字段构造非法/边界值，可读性优先
fn trail_effect(lifetime: f32, max_samples: usize) -> EffectAsset {
    let mut effect = EffectAsset::default();
    // EffectAsset::default() 自带 2 个 emitter（第二个 rate 缺省 150）——
    // 拖尾测试只留一个可控 emitter。
    effect.emitters.clear();
    let mut emitter = EmitterAsset::default();
    emitter.track = EmitterTrack::Cpu;
    emitter.initial_color = [1.0, 0.4, 0.85, 1.0];
    effect.emitters.push(emitter);
    for module in &mut effect.emitters[0].modules {
        module.parameters.insert("rate".into(), 0.0);
        module.parameters.insert("speed".into(), 0.0);
        module.parameters.insert("life".into(), 100.0);
    }
    // 单粒子：一次性 burst 1 个（delay 0 首帧即出生），之后 rate=0 不再发。
    effect.emitters[0].modules.push(ModuleAsset {
        id: "spawn_burst".into(),
        enabled: true,
        stage: ModuleStage::EmitterUpdate,
        parameters: std::collections::BTreeMap::from([("count".into(), 1.0)]),
        curve: None,
        color_gradient: None,
        curve_is_absolute: false,
        force_region: None,
    });
    // 拖尾是独立 renderer kind（FX-22 新格式）：默认 renderer 是 sprite
    // 本体，另加一个 kind=="trail" 的 renderer 承载拖尾配置。
    effect.emitters[0].renderers.push({
        let mut trail_renderer = particle_core::RendererAsset::default();
        trail_renderer.kind = "trail".to_owned();
        trail_renderer.trail_lifetime = lifetime;
        trail_renderer.trail_max_samples = max_samples;
        // 时间条件放到极小（validate 要求 >0）：测试里每帧都记样本，
        // 确定性由固定 dt 保证。
        trail_renderer.trail_sample_interval = 1e-6;
        trail_renderer.trail_min_distance = 0.0;
        trail_renderer
    });
    effect
}

// 测试按主题拆分到子模块，避免单文件超 800 行。
#[path = "particle_tests/particle_tests_g1.rs"]
mod particle_tests_g1;
#[path = "particle_tests/particle_tests_g2.rs"]
mod particle_tests_g2;
