//! MDEX D4：动态材质通道的脚本控制。
//!
//! 全部走 [`SceneCommand`] 命令槽：脚本在 `on_start` / `on_update` 里"申请"，
//! 宿主帧首统一执行——与粒子控制同一套「意图信封」模式，脚本永远不在
//! 渲染中途直接改 GPU 资源。
//!
//! 槽位口径与 `MaterialAnimations` 一致：
//! 0 emissive / 1 metallic / 2 roughness / 3 alpha / 4 rim / 5 rim_power /
//! 6 dissolve / 7 dissolve_softness / 8 uv_u / 9 uv_v / 10 parallax / 11 tint_hue。

use super::*;

/// 注册「动态材质通道」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // 全参数版：一次设置指定槽的四个维度。
    // 返回 true 表示命令已登记（执行结果看宿主日志）；非法值直接拒绝，不占命令槽。
    let c = ctx.clone();
    engine.register_fn(
        "set_material_channel",
        move |material: &str, slot: i64, amp: f64, speed: f64, wave: i64, phase: f64| -> bool {
            if material.trim().is_empty()
                || !(0..=11).contains(&slot)
                || !amp.is_finite()
                || !speed.is_finite()
                || !(0..=5).contains(&wave)
                || !phase.is_finite()
            {
                return false;
            }
            queue_scene_cmd(
                &c,
                SceneCommand::material_set_channel(
                    material.trim(),
                    slot as u32,
                    Some(amp as f32),
                    Some(speed as f32),
                    Some(wave as u32),
                    Some(phase as f32),
                ),
            )
        },
    );

    // 简化版：只改振幅与速度，保留当前波形 / 相位。
    let c = ctx.clone();
    engine.register_fn(
        "set_material_channel_speed",
        move |material: &str, slot: i64, amp: f64, speed: f64| -> bool {
            if material.trim().is_empty()
                || !(0..=11).contains(&slot)
                || !amp.is_finite()
                || !speed.is_finite()
            {
                return false;
            }
            queue_scene_cmd(
                &c,
                SceneCommand::material_set_channel(
                    material.trim(),
                    slot as u32,
                    Some(amp as f32),
                    Some(speed as f32),
                    None,
                    None,
                ),
            )
        },
    );

    // envelope 一次性触发：波形固定为 5（exp(-4t) 衰减包络），
    // phase=0 让波从 t=0 开始 —— 受击闪白、蓄力爆发都走这条。
    let c = ctx.clone();
    engine.register_fn(
        "pulse_material",
        move |material: &str, slot: i64, amp: f64, speed: f64| -> bool {
            if material.trim().is_empty()
                || !(0..=11).contains(&slot)
                || !amp.is_finite()
                || !speed.is_finite()
                || speed <= 0.0
            {
                return false;
            }
            queue_scene_cmd(
                &c,
                SceneCommand::material_set_channel(
                    material.trim(),
                    slot as u32,
                    Some(amp as f32),
                    Some(speed as f32),
                    Some(5),
                    Some(0.0),
                ),
            )
        },
    );

    // 清除 runtime 覆盖，恢复场景 JSON 的静态声明。
    let c = ctx.clone();
    engine.register_fn("reset_material_channels", move |material: &str| -> bool {
        if material.trim().is_empty() {
            return false;
        }
        queue_scene_cmd(
            &c,
            SceneCommand::material_reset_channels(material.trim()),
        )
    });
}
