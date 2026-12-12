//! `anim_blend` 单元测试的轨道夹具。
//!
//! 抽出来只为一件事：`anim_blend.rs` 在 `xtask/size_debt.json` 的大文件债务白名单里，
//! 行数只许降不许涨。两个夹具各 20 行，留在主文件里会让任何一次字段扩张都过不了门禁。

use crate::anim::{AnimKey, AnimTrack};
use glam::{Quat, Vec3};

/// 关键帧铺满 `duration` 的线性轨道（0 → `end`）。
pub(super) fn track_span(node_index: u32, path: &str, end: Vec3, duration: f32) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            AnimKey {
                time: duration,
                position: end,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        ],
        step: false,
    }
}

/// 一段双关键帧轨道：位置 / 旋转 / 缩放各自从 `from` 走到 `to`。
pub(super) fn ramp_track(
    index: u32,
    path: &str,
    from: (Vec3, Quat, Vec3),
    to: (Vec3, Quat, Vec3),
) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index: index,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: from.0,
                rotation: from.1,
                scale: from.2,
            },
            AnimKey {
                time: 1.0,
                position: to.0,
                rotation: to.1,
                scale: to.2,
            },
        ],
        step: false,
    }
}
