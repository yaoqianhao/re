//! `KHR_animation_pointer` → morph `weights` 的导入（方案 §4.2.5，P2）。
//!
//! 扩展允许两种寻址：
//!
//! * `/nodes/{n}/weights/{t}`：只驱动节点 `n` 的第 `t` 个目标；
//! * `/meshes/{m}/weights/{t}`：驱动**每个**引用网格 `m` 的节点的第 `t` 个目标
//!   （本仓「一个节点一份 `MeshAsset`」，所以展开成多条绑定）。
//!
//! 输出 accessor 是 SCALAR，长度 = 关键帧数（CUBICSPLINE 时 ×3，布局与 `weights`
//! 通道的 `[in, value, out]` 相同）。与 `gltf_uv_anim` / `gltf_visibility_anim` 同构：
//! pointer 字符串由 `gltf_strict_repair` 抄进通道 extras，这里用
//! [`crate::gltf_uv_anim::pointer_from_extras`] 取回。
//!
//! **不在这里聚合成 `MorphChannel`**：pointer 是逐 target 的，而 `MorphChannel`
//! 以 target 下标为行号，聚合必须按节点与 `path="weights"` 一起做（见
//! `gltf_morph_anim::merge_node_channel`）。本模块只产出「节点 × 目标」的绑定。

use std::collections::HashMap;

use r3e_core::MorphInterp;

use crate::gltf_uv_anim::{pointer_from_extras, read_scalar_f32};

/// 一条 pointer 权重绑定：`(animation, node, target)` 的一条标量时间序列。
pub(super) struct Binding {
    pub(super) animation: usize,
    pub(super) node: u32,
    pub(super) mesh: u32,
    pub(super) target: u32,
    pub(super) times: Vec<f32>,
    pub(super) values: Vec<f32>,
    /// 仅 CUBICSPLINE 非空；与 `values` 等长。
    pub(super) in_tangents: Vec<f32>,
    pub(super) out_tangents: Vec<f32>,
    pub(super) interp: MorphInterp,
}

/// 一次扫描的产物（统计已就地写进 `MorphImportStats`）。
pub(super) struct Scan {
    pub(super) bindings: Vec<Binding>,
}

/// pointer 的寻址对象。
enum Address {
    Node(u32),
    Mesh(u32),
}

/// 解析 `/nodes/{n}/weights/{t}` 或 `/meshes/{m}/weights/{t}`。
///
/// 严格要求恰好三段，且第二段是字面量 `weights`：扩展将来若增加
/// `/nodes/0/weights/0/foo` 这类子路径，不能被这里顺手认成权重。
fn parse_weight_pointer(pointer: &str) -> Option<(Address, u32)> {
    let (rest, is_node) = pointer
        .strip_prefix("/nodes/")
        .map(|r| (r, true))
        .or_else(|| pointer.strip_prefix("/meshes/").map(|r| (r, false)))?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() != 3 || parts[1] != "weights" {
        return None;
    }
    let index: u32 = parts[0].parse().ok()?;
    let target: u32 = parts[2].parse().ok()?;
    Some((
        if is_node {
            Address::Node(index)
        } else {
            Address::Mesh(index)
        },
        target,
    ))
}

/// 扫描全部动画的 pointer 通道，产出逐 (node,target) 的权重绑定。
///
/// 计数口径（方案 §4.6）：
/// * `channels_seen` / `channels_kept` / `channels_skipped` 按 **glTF 通道**计；
/// * `pointer_channels` 按**产出的 (node,target) 绑定数**计 —— `/meshes/{m}` 展开成
///   多条绑定后，读数才等于「实际驱动了几条权重轨」。
pub(super) fn scan(
    document: &gltf::Document,
    node_mesh: &HashMap<u32, u32>,
    target_counts: &[u32],
    buffers: &[Vec<u8>],
    stats: &mut crate::gltf_morph_stats::MorphImportStats,
    asset: &str,
) -> Scan {
    // glTF 网格下标 → 引用它的节点（`node_mesh` 是「节点 → 本仓 MeshAsset 下标」）。
    let mut mesh_nodes: HashMap<u32, Vec<u32>> = HashMap::new();
    for node in document.nodes() {
        if let Some(mesh) = node.mesh() {
            let index = node.index() as u32;
            if node_mesh.contains_key(&index) {
                mesh_nodes
                    .entry(mesh.index() as u32)
                    .or_default()
                    .push(index);
            }
        }
    }

    let mut bindings = Vec::new();
    for anim in document.animations() {
        for ch in anim.channels() {
            let Some(pointer) = pointer_from_extras(&ch) else {
                continue;
            };
            let Some((address, target)) = parse_weight_pointer(&pointer) else {
                continue;
            };
            stats.channels_seen += 1;
            let label = format!(
                "pointer animation=`{}` `{pointer}`",
                anim.name().unwrap_or("<unnamed>")
            );
            // 目标节点（`/meshes/{m}` 展开成多个）。
            let nodes: Vec<u32> = match address {
                Address::Node(node) => match node_mesh.contains_key(&node) {
                    true => vec![node],
                    false => {
                        stats.record_channel_skipped(format!("{label} 指向无网格节点 {node}"));
                        continue;
                    }
                },
                Address::Mesh(mesh) => match mesh_nodes.get(&mesh) {
                    Some(nodes) if !nodes.is_empty() => nodes.clone(),
                    _ => {
                        stats.record_channel_skipped(format!(
                            "{label} 指向的网格 {mesh} 没有挂载它的节点"
                        ));
                        continue;
                    }
                },
            };
            // 目标下标必须落在该网格的形状数之内。同一 glTF 网格的各节点形状数相同。
            let first_mesh = node_mesh.get(&nodes[0]).copied().unwrap_or(u32::MAX);
            let target_count = target_counts.get(first_mesh as usize).copied().unwrap_or(0);
            if target_count == 0 {
                // 节点网格没有形状：这条 pointer 无意义，按规范 debug 后跳过，不计数。
                log::debug!("glTF: `{asset}` 的 {label} 指向无形变形状的网格，已跳过");
                stats.channels_seen -= 1;
                continue;
            }
            if target >= target_count {
                stats.record_channel_skipped(format!(
                    "{label} 的目标下标 {target} 超出形状数 {target_count}"
                ));
                continue;
            }

            let sampler = ch.sampler();
            let times = read_scalar_f32(sampler.input(), buffers);
            let interp = match sampler.interpolation() {
                gltf::animation::Interpolation::Linear => MorphInterp::Linear,
                gltf::animation::Interpolation::Step => MorphInterp::Step,
                gltf::animation::Interpolation::CubicSpline => MorphInterp::Cubic,
            };
            let raw = read_scalar_f32(sampler.output(), buffers);
            let stride = if interp == MorphInterp::Cubic { 3 } else { 1 };
            if times.is_empty() || raw.len() != times.len() * stride {
                stats.record_channel_skipped(format!(
                    "{label} 时间 {} 项 / 值 {} 项不符（期望 {}）",
                    times.len(),
                    raw.len(),
                    times.len() * stride
                ));
                continue;
            }
            let (values, in_tangents, out_tangents) = if stride == 3 {
                let mut values = Vec::with_capacity(times.len());
                let mut ins = Vec::with_capacity(times.len());
                let mut outs = Vec::with_capacity(times.len());
                for k in 0..times.len() {
                    ins.push(raw[k * 3]);
                    values.push(raw[k * 3 + 1]);
                    outs.push(raw[k * 3 + 2]);
                }
                (values, ins, outs)
            } else {
                (raw, Vec::new(), Vec::new())
            };
            stats.channels_kept += 1;
            // 同一节点的网格下标（各节点各有一份 MeshAsset，形状数一致）。
            for node in nodes {
                let mesh = node_mesh.get(&node).copied().unwrap_or(first_mesh);
                stats.pointer_channels += 1;
                bindings.push(Binding {
                    animation: anim.index(),
                    node,
                    mesh,
                    target,
                    times: times.clone(),
                    values: values.clone(),
                    in_tangents: in_tangents.clone(),
                    out_tangents: out_tangents.clone(),
                    interp,
                });
            }
        }
    }
    Scan { bindings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_pointers_parse() {
        assert!(matches!(
            parse_weight_pointer("/nodes/0/weights/0"),
            Some((Address::Node(0), 0))
        ));
        assert!(matches!(
            parse_weight_pointer("/meshes/12/weights/3"),
            Some((Address::Mesh(12), 3))
        ));
        // 别的 pointer 一律不认。
        assert!(parse_weight_pointer("/nodes/0/translation").is_none());
        assert!(parse_weight_pointer("/nodes/0/weights").is_none());
        assert!(parse_weight_pointer("/nodes/0/weights/0/extra").is_none());
        assert!(
            parse_weight_pointer("/materials/0/pbrMetallicRoughness/baseColorFactor").is_none()
        );
        // `weights` 段必须是字面量，别把什么三段路径都当权重。
        assert!(parse_weight_pointer("/nodes/0/scales/0").is_none());
    }
}
