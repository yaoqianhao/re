//! morph 权重动画实例的登记（从 `asset_scene.rs` 拆出）。
//!
//! 拆出的原因：`asset_scene.rs` 已到 800 行上限，而这段是「按片段选择 + 逐条登记」，
//! 不碰骨骼 / 蒙皮 / 相机，独立成文件后调用点只剩一句。

use std::sync::Arc;

use r3e_core::anim::MorphAnimInstance;
use r3e_core::{AnimDecl, MorphClip, NodeId};

use r3e_asset::AssetEntry;

/// 把资产的权重片段登记成运行期实例（由 `Scene::update_animations` 逐帧采样写回）。
///
/// 只收 `Vec<MorphAnimInstance>` 而不是 `&mut Scene`：登记动作只往这个列表里追加，
/// 收窄借用面既让「这里会改场景的哪些部分」一目了然，也满足 doc-gate 规则 2
/// （公开 API 不得泄漏可变场景借用）。
///
/// 片段选择口径（方案 §4.3.1 的前半段，P0 只做「选中哪一条」）：`clip` 与某个权重
/// 片段同名（大小写不敏感）时**只登记那一条**；没有同名片段（例如 `clip` 指的是节点
/// 动画）时维持旧行为 —— 全部登记，多条同时写同一组权重时由写回顺序决定。
/// R1 的逐片段 GIF 正是靠这一条选片段。
///
/// `mesh_nodes_by_index` 与 `entry.meshes` 同序：`None` 表示该网格没有可写的节点，
/// 采样时直接跳过（不是错误 —— 合并后的网格可能只挂在部分节点上）。
pub(crate) fn register(
    morph_anims: &mut Vec<MorphAnimInstance>,
    prefix: &str,
    entry: &AssetEntry,
    mesh_nodes_by_index: &[Option<NodeId>],
    decl: &AnimDecl,
) {
    if entry.morph_animations.is_empty() {
        return;
    }
    for clip in pick(entry, decl) {
        if clip.is_empty() {
            continue;
        }
        let name = format!("{prefix}/{}", clip.name);
        morph_anims.push(MorphAnimInstance {
            name: name.clone(),
            clip: Arc::new(clip.clone()),
            mesh_nodes: mesh_nodes_by_index.to_vec(),
            time: decl.time.unwrap_or(0.0),
            speed: decl.speed.unwrap_or(1.0),
            looping: decl.looping.unwrap_or(true),
            playing: decl.play.unwrap_or(true),
        });
        log::info!(
            "morph 动画实例 `{name}`：{} 条权重轨 / {:.2}s",
            clip.track_count(),
            clip.duration
        );
    }
}

/// 该资产是否需要「骨架节点树 + 播放器」这一套（`asset_scene::spawn_asset_nodes` 的
/// 进门条件）。
///
/// 为什么 `morph_animations` 也算：G-11 修掉「weights 通道顺带造节点轨」之后，
/// weights-only 资产（`MorphStressTest` 的三条片段、`SimpleMorph` 的 `weights`、
/// `AnimatedMorphCube` 的 `Square`）的 `animations` **是空的**。只认 `animations` /
/// `skins` 会把这类资产整条挡在门外 —— morph 实例永远不登记，画面退化成静态
/// （症状：R1 的 `__morph_*.gif` 三份一模一样）。
pub(crate) fn needs_skeleton(entry: &AssetEntry) -> bool {
    !entry.animations.is_empty() || !entry.skins.is_empty() || !entry.morph_animations.is_empty()
}

/// 本次该登记哪几条片段：`clip` 命中同名片段就只留那几条，否则取**第一条**。
///
/// 「否则取第一条」与节点动画的 `default_animation()` 同口径。旧行为是「全部登记」，
/// 但多条片段写同一组权重时只有最后一条生效 —— 那既不是「全部播放」也不是「第一条」，
/// 而是按资产里片段的书写顺序撞运气。`MorphStressTest` 的静态图就是这么撞出来的，
/// 选片段后才有确定画面。
fn pick<'a>(entry: &'a AssetEntry, decl: &AnimDecl) -> Vec<&'a MorphClip> {
    let wanted = decl
        .clip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match wanted {
        Some(w)
            if entry
                .morph_animations
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(w)) =>
        {
            entry
                .morph_animations
                .iter()
                .filter(|c| c.name.eq_ignore_ascii_case(w))
                .collect()
        }
        _ => entry.morph_animations.iter().take(1).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../r3e-asset/tests/fixtures/morph")
            .join(name);
        assert!(
            path.is_file(),
            "缺夹具 {path:?}：请先跑 `python scripts/gen_morph_fixtures.py`"
        );
        path
    }

    /// weights-only 资产（`animations` 为空）必须进门，否则 morph 实例永不登记。
    ///
    /// 这条直接钉 G-11 的连带坑：修掉「weights 通道造节点轨」之后，`MorphStressTest`
    /// 一类资产的 `animations` 变空，进门条件只认它就会让 GIF 退化成静态。
    #[test]
    fn morph_only_asset_needs_skeleton() {
        let entry = r3e_asset::import_gltf(&fixture("mismatch_len.gltf")).expect("导入失败");
        assert!(!entry.nodes.is_empty(), "前提：资产有节点树");
        assert!(
            entry.animations.is_empty(),
            "前提：weights-only 不动节点 TRS"
        );
        assert!(!entry.morph_animations.is_empty(), "前提：权重片段在");
        assert!(
            needs_skeleton(&entry),
            "weights-only 资产必须建骨架，否则 morph 动画实例永不登记"
        );

        let plain = r3e_asset::import_gltf(&fixture("partial_channels_3.gltf")).expect("导入失败");
        assert!(
            !needs_skeleton(&plain),
            "只有形状、没有任何轨道的资产不该额外造骨架"
        );
    }
}
