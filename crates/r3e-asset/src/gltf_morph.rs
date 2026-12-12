//! glTF 形变目标（morph targets）的整网格组装。
//!
//! 从 `gltf_import.rs` 里搬出来的一块：它只吃「每个 primitive 的增量 + 顶点数」，
//! 不碰文档、不碰缓冲，是**可整体删除**的纯函数，正该独立成文件（也给 `import_mesh`
//! 的体量留出余量 —— 那个文件贴着 800 行门禁）。

use r3e_core::morph::{MorphSet, MorphTarget, MAX_MORPH_TARGETS};

/// 一个 primitive 贡献的形变增量（扩展三十六）。
///
/// 顶点下标是**primitive 内的局部下标**，`base` 是它在整网格顶点数组里的起点，
/// 组装时按下标搬进全局形状（不同 primitive 的形状数可以不同，缺的按 0 增量补齐）。
pub(crate) struct MorphChunk {
    pub(crate) base: u32,
    pub(crate) count: usize,
    pub(crate) positions: Vec<Vec<[f32; 3]>>,
    pub(crate) normals: Vec<Vec<[f32; 3]>>,
    /// 每形状一组切线增量（扩展三十七）；形状没给 TANGENT 时是空 vec。
    pub(crate) tangents: Vec<Vec<[f32; 3]>>,
}

/// 把各 primitive 的增量拼成整网格的 [`MorphSet`]（扩展三十六）。
///
/// 形状下标以 glTF 的 `targets` 顺序为准：脚本里 `morph_set(name, t, w)` 的 `t`
/// 就是这里的下标，所以**不能跳过全零形状**（跳过会让后面的下标整体前移）。
/// 超过 [`MAX_MORPH_TARGETS`] 的形状直接丢弃并告警 —— 每实例权重只有 2 组 `vec4`
/// （扩展三十九），第 9 个形状起没有分量可写。
pub(crate) fn assemble(
    prim_morphs: &[MorphChunk],
    vertex_count: usize,
    mesh_name: &str,
) -> Option<MorphSet> {
    let target_count = prim_morphs
        .iter()
        .map(|chunk| chunk.positions.len())
        .max()?;
    if target_count > MAX_MORPH_TARGETS {
        log::warn!(
            "glTF: 网格 `{mesh_name}` 有 {target_count} 个形变形状，只取前 {MAX_MORPH_TARGETS} 个",
        );
    }
    let count = target_count.min(MAX_MORPH_TARGETS);
    let mut targets = Vec::with_capacity(count);
    for t in 0..count {
        let mut positions = vec![[0.0f32; 3]; vertex_count];
        let mut normals = vec![[0.0f32; 3]; vertex_count];
        let mut tangents = vec![[0.0f32; 3]; vertex_count];
        let mut has_normals = false;
        let mut has_tangents = false;
        for chunk in prim_morphs {
            if let Some(deltas) = chunk.positions.get(t) {
                // 长度短于顶点数的坏资产按 0 补齐，绝不让越界写进缓冲。
                for (i, d) in deltas.iter().take(chunk.count).enumerate() {
                    positions[chunk.base as usize + i] = *d;
                }
            }
            if let Some(deltas) = chunk.normals.get(t) {
                if !deltas.is_empty() {
                    has_normals = true;
                    for (i, d) in deltas.iter().take(chunk.count).enumerate() {
                        normals[chunk.base as usize + i] = *d;
                    }
                }
            }
            // 扩展三十七：切线增量同样按 primitive 范围搬进整网格形状。
            if let Some(deltas) = chunk.tangents.get(t) {
                if !deltas.is_empty() {
                    has_tangents = true;
                    for (i, d) in deltas.iter().take(chunk.count).enumerate() {
                        tangents[chunk.base as usize + i] = *d;
                    }
                }
            }
        }
        let mut target = MorphTarget::new(format!("target{t}"), positions);
        if has_normals {
            target.normals = normals;
        }
        if has_tangents {
            target.tangents = tangents;
        }
        targets.push(target);
    }
    Some(MorphSet::new(targets))
}
