//! `KHR_animation_pointer` → `KHR_node_visibility/visible` 的导入。
//!
//! 与 UV / 颜色两条 pointer 轨道的差别只有两点：
//!
//! 1. **寻址**：pointer 是 `/nodes/N/extensions/KHR_node_visibility/visible`，直接读
//!    `N` 当节点下标 —— 不需要像贴图那样反查槽位。
//! 2. **取值**：输出 accessor 是**布尔**（规范要求 `componentType` 为
//!    `UNSIGNED_BYTE` 且 `STEP` 采样），不是 `f32`。所以不能复用 UV 那条只认 `F32`
//!    的读取器，否则 `CubeVisibility` / `LightVisibility` 的通道会整条读成空。
//!
//! 采样语义固定按 STEP（见 [`r3e_core::visibility_anim::VisibilityTrack::sample`]），
//! 与 `sampler.interpolation` 无关：布尔量没法插一半，线性近似只会把跳变时刻挪半帧。

use gltf::accessor::DataType;
use r3e_core::{VisibilityKey, VisibilityTrack};

use crate::gltf_uv_anim::pointer_from_extras;

/// `/nodes/N/extensions/KHR_node_visibility/visible` → `N`。
///
/// 要求路径**以该属性结尾**：`KHR_node_visibility` 将来若再加别的属性（如
/// `castShadow`），不能被这里顺手当成可见性。
fn node_of_visibility_pointer(pointer: &str) -> Option<u32> {
    let rest = pointer.strip_prefix("/nodes/")?;
    let idx = rest.strip_suffix("/extensions/KHR_node_visibility/visible")?;
    idx.parse().ok()
}

/// 读一列标量（布尔 / 整数 / 浮点都认）。
///
/// 归一化口径：**非零即可见**。规范里布尔写成 `0/1`，但导出器偶尔会写成
/// `0/255`（`UNSIGNED_BYTE` 下把 `true` 当满量程），按 `!= 0` 判才两边都对。
fn read_flags(acc: gltf::Accessor<'_>, buffers: &[Vec<u8>]) -> Vec<bool> {
    let Some(view) = acc.view() else {
        return Vec::new();
    };
    let Some(buf) = buffers.get(view.buffer().index()) else {
        return Vec::new();
    };
    if !matches!(
        acc.dimensions(),
        gltf::accessor::Dimensions::Scalar | gltf::accessor::Dimensions::Vec2
    ) {
        // 可见性只能是标量；`Vec2` 只是把「CUBICSPLINE 三段」挡在门外之前多一层宽容，
        // 真正的三段判定在下面按 `count` 做。
        return Vec::new();
    }
    // `DataType` 只有这六种，宽度直接按类型分三档；布尔/字节统一按 1 字节读。
    let width = match acc.data_type() {
        DataType::F32 | DataType::U32 => 4,
        DataType::U16 | DataType::I16 => 2,
        _ => 1,
    };
    let stride = view.stride().unwrap_or(width);
    let base = view.offset() + acc.offset();
    let mut out = Vec::with_capacity(acc.count());
    for i in 0..acc.count() {
        let off = base + i * stride;
        if off + width > buf.len() {
            break;
        }
        let raw = match width {
            1 => buf[off] as u64,
            2 => u16::from_le_bytes([buf[off], buf[off + 1]]) as u64,
            _ => u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as u64,
        };
        out.push(raw != 0);
    }
    out
}

/// 扫描所有动画的 `KHR_node_visibility/visible` 通道。
pub(super) fn import_visibility_tracks(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Vec<VisibilityTrack> {
    // 同一节点可能被多条通道驱动（跨多个 animation）；按节点聚合，后写的覆盖先写的
    // —— 与「同一属性只有一条通道」的规范口径一致，真出现多条也有确定结果。
    let mut per_node: std::collections::BTreeMap<u32, VisibilityTrack> =
        std::collections::BTreeMap::new();

    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            let Some(node) = node_of_visibility_pointer(&pointer) else {
                continue;
            };
            let sampler = ch.sampler();
            let times: Vec<f32> = crate::gltf_uv_anim::read_scalar_f32(sampler.input(), buffers);
            let flags = read_flags(sampler.output(), buffers);
            // CUBICSPLINE 的布尔通道是「三个一段」，规范不允许；真遇到就只取顶点值
            // 这一半，别把切线当时间轴错位。
            let flags: Vec<bool> = if flags.len() == times.len() * 3 {
                flags.chunks(3).map(|c| c[1]).collect()
            } else {
                flags
            };
            if times.is_empty() || flags.len() != times.len() {
                log::warn!(
                    "glTF: 可见性动画 `{pointer}` 时间 {} 项 / 值 {} 项不匹配，跳过",
                    times.len(),
                    flags.len()
                );
                continue;
            }
            let keys: Vec<VisibilityKey> = times
                .iter()
                .zip(flags)
                .map(|(time, visible)| VisibilityKey {
                    time: *time,
                    visible,
                })
                .collect();
            per_node.insert(
                node,
                VisibilityTrack {
                    node_index: node,
                    keys,
                },
            );
        }
    }

    let mut tracks: Vec<VisibilityTrack> = per_node.into_values().collect();
    tracks.retain(|t| t.keys.len() >= 2); // 单关键帧的常量通道不参与播放
    tracks.sort_by_key(|t| t.node_index);
    for t in &tracks {
        log::info!(
            "glTF: 可见性动画 node#{}：{} 关键帧 / {:.2}s",
            t.node_index,
            t.keys.len(),
            t.duration()
        );
    }
    tracks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_to_node_index() {
        assert_eq!(
            node_of_visibility_pointer("/nodes/5/extensions/KHR_node_visibility/visible"),
            Some(5)
        );
        // 别的节点属性不能被误认成可见性。
        assert_eq!(
            node_of_visibility_pointer("/nodes/5/extensions/KHR_node_visibility/castShadow"),
            None
        );
        assert_eq!(node_of_visibility_pointer("/nodes/5/translation"), None);
        assert_eq!(node_of_visibility_pointer("/materials/0/alphaCutoff"), None);
    }
}
