//! AIR 资产动画声明解析与 notify → 场景事件表（P1b，方案 §6.3）。
//!
//! * [`pick_decl_clip`]：`assets[].anim.clip` 支持原始片段名与 canonical 动作 ID
//!   （`Common_Run_Loop` 这类写法换同动作集动作包不用改场景）；
//! * [`merge_events`]：把资产 `extensions.anim_notifies` 按 `decl.fps`（缺省 30，D21
//!   FP2=A）四舍五入成整数帧，**覆盖资产内全部片段**（事件 `clip` 锁原始片段名，
//!   之后 `set_anim_clip` 切到别的片段也能响）；手写 `anim.events` 优先，同片段
//!   同帧同名同载荷不重复入表。

use r3e_asset::AssetEntry;
use r3e_core::anim_canonical::pick_clip_index;
use r3e_core::{event_fps, AnimClip, AnimEventDecl};

/// 选初始片段：声明 `clip`（原始名 / canonical）优先，解析失败回落到资产首个片段。
pub(crate) fn pick_decl_clip<'a>(
    entry: &'a AssetEntry,
    want: Option<&str>,
) -> Option<&'a AnimClip> {
    let Some(want) = want.map(str::trim).filter(|s| !s.is_empty()) else {
        return entry.default_animation();
    };
    let names: Vec<&str> = entry.animations.iter().map(|a| a.name.as_str()).collect();
    pick_clip_index(&names, want)
        .map(|i| &entry.animations[i])
        .or_else(|| entry.default_animation())
}

/// 合并手写事件与 AIR notify 自动事件；手写优先，返回合并后的事件表。
pub(crate) fn merge_events(
    hand_written: &[AnimEventDecl],
    entry: &AssetEntry,
    current_clip: &str,
    fps: Option<u32>,
) -> Vec<AnimEventDecl> {
    let mut merged = hand_written.to_vec();
    if entry.extensions.anim_notifies.is_empty() {
        return merged;
    }
    let rate = event_fps(fps);
    let names: Vec<&str> = entry.animations.iter().map(|a| a.name.as_str()).collect();
    for notify in &entry.extensions.anim_notifies {
        let Some(index) = pick_clip_index(&names, &notify.clip) else {
            continue;
        };
        let clip_raw = names[index];
        let frame = (notify.time.max(0.0) * rate as f32).round() as u32;
        // 手写事件优先：`clip` 省略时按「跟随所在声明」= 当前片段算
        let duplicate = merged.iter().any(|event| {
            let effective_clip = event.clip.as_deref().unwrap_or(current_clip);
            event.frame == frame
                && event.name == notify.name
                && effective_clip.eq_ignore_ascii_case(clip_raw)
        });
        if duplicate {
            continue;
        }
        merged.push(AnimEventDecl {
            clip: Some(clip_raw.to_string()),
            frame,
            name: notify.name.clone(),
            payload: notify.payload.clone(),
            mode: None,
        });
    }
    merged
}
