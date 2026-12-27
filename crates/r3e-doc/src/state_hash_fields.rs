//! 状态哈希的节点扩展段（P0.5a 从 `state_hash.rs` 拆出，守住 800 行阈值）。
//!
//! 覆盖 C19 碰撞门类、C20 频道与 C11 基础属性；全部沿用「缺省不混」口径，
//! 保证旧场景金标不漂移。

use super::{mix_f32, mix_str, mix_u64};
use r3e_core::{CharacterAttributes, CharacterSpec, Node, PhysicsDesc};

/// 节点碰撞门类段的域标签（仅显式声明 collision 时混入）。
const COLLISION_SEGMENT_TAG: u64 = 0x636f_6c6c;
/// 场景节点频道段的域标签（仅非缺省频道时混入）。
const CHANNEL_SEGMENT_TAG: u64 = 0x6368_6e6c;
/// 节点角色配置段的域标签（仅 Some 时混入）。
const CHARACTER_SEGMENT_TAG: u64 = 0x6368_6172;
/// 方向光频道段的域标签（仅非缺省频道时混入）。
const LIGHT_CHANNEL_SEGMENT_TAG: u64 = 0x6c68_636e;
/// 局部光频道段的域标签（仅非缺省频道时混入）。
const LOCAL_LIGHT_CHANNEL_SEGMENT_TAG: u64 = 0x6c6c_636e;

pub(super) fn mix_node_tail(h: &mut u64, n: &Node) {
    // 语义标签：先混条数再逐条混，`["a","b"]` 与 `["ab"]` 不会撞车
    mix_u64(h, n.tags.len() as u64);
    for t in &n.tags {
        mix_str(h, t);
    }
    // 可交互半径：`None` 与 `Some(0.0)` 语义不同，用判别位区分
    match n.interact_radius {
        Some(r) => {
            mix_u64(h, 1);
            mix_f32(h, r);
        }
        None => mix_u64(h, 0),
    }
    // 频道（C20）：缺省 ["default"] 一个位都不混，旧场景金标不漂。
    if !r3e_core::is_default_channels(&n.channels) {
        mix_u64(h, CHANNEL_SEGMENT_TAG);
        mix_u64(h, n.channels.len() as u64);
        for c in &n.channels {
            mix_str(h, c);
        }
    }
    // 碰撞门类（C19）：仅显式声明时混入，旧场景（None）金标不漂。
    if let Some(c) = n.physics.as_ref().and_then(|p| p.collision) {
        mix_u64(h, COLLISION_SEGMENT_TAG);
        mix_str(h, c.as_str());
    }
    // 角色配置（含基础属性 C11=C）：仅 Some 时混入，旧场景（None）金标不漂。
    if let Some(spec) = &n.character {
        mix_u64(h, CHARACTER_SEGMENT_TAG);
        mix_character(h, spec);
    }
}

pub(super) fn mix_physics_collision(h: &mut u64, p: &PhysicsDesc) {
    // 碰撞门类（C19）：仅显式声明时混入，旧场景（None）金标不漂。
    if let Some(c) = p.collision {
        mix_u64(h, 1);
        mix_str(h, c.as_str());
    }
}

pub(super) fn mix_channels_value(h: &mut u64, v: &Vec<String>) {
    mix_u64(h, v.len() as u64);
    for c in v {
        mix_str(h, c);
    }
}

/// 灯光等非节点对象的可选频道段：缺省 `["default"]` 不混，旧金标不漂。
fn mix_optional_channels(h: &mut u64, channels: &[String], tag: u64) {
    if !r3e_core::is_default_channels(channels) {
        mix_u64(h, tag);
        mix_u64(h, channels.len() as u64);
        for c in channels {
            mix_str(h, c);
        }
    }
}

pub(super) fn mix_light_channels(h: &mut u64, channels: &[String]) {
    mix_optional_channels(h, channels, LIGHT_CHANNEL_SEGMENT_TAG);
}

pub(super) fn mix_local_light_channels(h: &mut u64, channels: &[String]) {
    mix_optional_channels(h, channels, LOCAL_LIGHT_CHANNEL_SEGMENT_TAG);
}

fn mix_character_attributes(h: &mut u64, a: &CharacterAttributes) {
    mix_f32(h, a.mass);
    mix_f32(h, a.strength);
    mix_u64(h, a.extra.len() as u64);
    // BTreeMap 迭代顺序即键字典序，天然稳定。
    for (k, v) in &a.extra {
        mix_str(h, k);
        mix_f32(h, *v);
    }
}

pub(super) fn mix_character(h: &mut u64, s: &CharacterSpec) {
    mix_f32(h, s.radius);
    mix_f32(h, s.height);
    mix_f32(h, s.slope_limit_deg);
    mix_f32(h, s.step_height);
    mix_f32(h, s.snap_distance);
    mix_f32(h, s.max_penetration);
    mix_u64(h, u64::from(!s.base_attributes.is_default()));
    if !s.base_attributes.is_default() {
        mix_character_attributes(h, &s.base_attributes);
    }
}
