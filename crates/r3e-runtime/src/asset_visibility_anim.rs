//! `KHR_node_visibility` 动画的运行时注册。
//!
//! 静态部分在导入期就折算进 `NodeAsset::visible`（祖先链取与），装配网格 / 灯时直接
//! 用；这里只处理**被动画驱动**的那一个节点：`CubeVisibility`（网格）与
//! `LightVisibility`（灯）各一条 11 帧的 STEP 通道。
//!
//! 两个出口的解析方式不同：
//!
//! - **网格** → `AssetEntry::nodes[N].mesh` 拿到 mesh 下标，再取装配期收集的
//!   `mesh_nodes`。不走名字查找：`EXT_mesh_gpu_instancing` 会一个 mesh 出多个节点、
//!   重名还会加 `#N` 后缀，按名字反而容易撞。
//! - **灯** → 该节点挂的 `KHR_lights_punctual`，按装配时的 key 规则复原
//!   （`{路径}@{位置}#{灯名}`）。key 复原失败就跳过，不能让「灯没装配」变成 panic。
//!
//! 强度基线取**装配后场景里那盏灯**的强度（已经过 `sanitized()`），而不是资产原值
//! —— 否则隐藏再恢复会把灯从夹过的值跳回越界值。

use r3e_core::Scene;

use crate::app::AssetSpec;

/// 为一次资产实例注册全部节点可见性轨道。
pub(crate) fn register_visibility_anims(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    spec: &AssetSpec,
    path_str: &str,
    mesh_nodes: &[r3e_core::NodeId],
    decl: &r3e_core::AnimDecl,
) {
    if entry.visibility_animations.is_empty() {
        return;
    }
    let mut dangling = 0usize;
    for track in &entry.visibility_animations {
        // 按 `index` 反查而不是按下标取：glTF 路径两者相同，但 AIR / FBX 的节点表
        // 未必与下标对齐，按下标取会在列表被裁剪过的资产上静默错位。
        let Some(node) = entry.nodes.iter().find(|n| n.index == track.node_index) else {
            dangling += 1;
            continue;
        };
        let target = node.mesh.and_then(|m| mesh_nodes.get(m as usize)).copied();
        let light_key = entry
            .lights
            .iter()
            .find(|l| l.node_index == track.node_index)
            .map(|l| {
                format!(
                    "{path_str}@{}#{}",
                    crate::asset_lights::instance_tag(spec),
                    l.name
                )
            });
        let light_base = light_key
            .as_ref()
            .and_then(|k| scene.lights.iter().find(|l| &l.key == k))
            .map(|l| l.intensity);
        if target.is_none() && light_base.is_none() {
            // 节点既没网格也没（可见的）灯：动画无处落地。真发生就是资产/装配口径
            // 走样了，报出来而不是静默建一条空实例。
            dangling += 1;
            continue;
        }
        let name = format!("{}/node#{}/visible", stem(path_str), track.node_index);
        scene
            .visibility_anims
            .push(r3e_core::anim::VisibilityAnimInstance {
                name: name.clone(),
                track: std::sync::Arc::new(track.clone()),
                node: target,
                light_key,
                light_base: light_base.unwrap_or(0.0),
                // 相位 / 播放状态跟着实例的 `AnimDecl` 走（与颜色 / UV 两条 pointer
                // 轨道一致）：抓图工具用 `anim: { time, play: false }` 逐帧钉住相位，
                // 这里若写死「从 0 开始、一直播」，GIF 里就不会出现翻转。
                time: decl.time.unwrap_or(0.0),
                speed: decl.speed.unwrap_or(1.0),
                looping: decl.looping.unwrap_or(true),
                playing: decl.play.unwrap_or(true),
            });
        log::info!(
            "节点可见性动画实例 `{name}`：{} 关键帧 / {:.2}s（{}{}）",
            track.keys.len(),
            track.duration(),
            if target.is_some() { "网格" } else { "" },
            if light_base.is_some() { "灯" } else { "" }
        );
    }
    if dangling > 0 {
        log::warn!(
            "资产 `{path_str}` 有 {dangling} 条节点可见性轨道没有可驱动的对象（节点无网格、无灯或下标越界），未建实例"
        );
    }
}

/// 实例名前缀：资产路径的 file stem（与材质动画同口径）。
fn stem(path_str: &str) -> String {
    std::path::Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string()
}
