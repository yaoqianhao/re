//! 灯强度动画的运行时注册（`KHR_animation_pointer` → `lights/*/intensity`）。
//!
//! 与可见性那条的分工：
//!
//! * **可见性** `KHR_node_visibility/visible` → 挂在**节点**上，一个节点一条；
//! * **强度** `lights/N/intensity` → 挂在**灯定义**上，一个定义一条、可以被多个
//!   节点引用（`LightVisibility` 就把一盏灯挂到三个节点上）。
//!
//! 所以这里要先把「灯定义下标」展开成「场景里所有引用它的灯的 key」。key 的构造
//! 规则与装配期完全同源（`{路径}@{位置}#{灯名}`），并且**先按 key 在场景里找到
//! 那盏灯再登记** —— 装配阶段因缺 range / 非法强度被拒掉的灯不该留下一条永远
//! 驱动不到任何东西的实例。
//!
//! 相位 / 播放状态跟着实例的 `AnimDecl` 走，与颜色、UV、可见性三条 pointer 轨道
//! 一致（抓图工具用 `anim: { time, play: false }` 逐帧钉住相位）。

use r3e_core::Scene;

use crate::app::AssetSpec;

/// 为一次资产实例注册全部灯强度轨道。
pub(crate) fn register_intensity_anims(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    spec: &AssetSpec,
    path_str: &str,
    decl: &r3e_core::AnimDecl,
) {
    if entry.intensity_animations.is_empty() {
        return;
    }
    let tag = crate::asset_lights::instance_tag(spec);
    let mut dangling = 0usize;
    for track in &entry.intensity_animations {
        // 一个灯定义 → 所有被它照亮的节点上的场景灯
        let mut keys: Vec<String> = Vec::new();
        for light in entry
            .lights
            .iter()
            .filter(|l| l.light_index == track.light_index)
        {
            let key = format!("{path_str}@{tag}#{}", light.name);
            // 只登记真的落进场景的灯：装配期被拒掉的灯不该留空实例
            if scene.lights.iter().any(|l| l.key == key) && !keys.contains(&key) {
                keys.push(key);
            }
        }
        if keys.is_empty() {
            dangling += 1;
            continue;
        }
        let name = format!("{}/lights#{}/intensity", stem(path_str), track.light_index);
        log::info!(
            "灯强度动画实例 `{name}`：{} 关键帧 / {:.2}s（驱动 {} 盏灯）",
            track.keys.len(),
            track.duration(),
            keys.len()
        );
        scene
            .intensity_anims
            .push(r3e_core::anim::IntensityAnimInstance {
                name,
                track: std::sync::Arc::new(track.clone()),
                light_keys: keys,
                time: decl.time.unwrap_or(0.0),
                speed: decl.speed.unwrap_or(1.0),
                looping: decl.looping.unwrap_or(true),
                playing: decl.play.unwrap_or(true),
            });
    }
    if dangling > 0 {
        log::warn!(
            "资产 `{path_str}` 有 {dangling} 条灯强度轨道没有落到任何场景灯（定义没被引用 / 灯被拒），未建实例"
        );
    }
}

/// 实例名前缀：资产路径的 file stem（与材质动画 / 可见性动画同口径）。
fn stem(path_str: &str) -> String {
    std::path::Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string()
}
