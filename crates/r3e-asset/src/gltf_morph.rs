//! glTF 形变目标（morph targets）的整网格组装。
//!
//! 从 `gltf_import.rs` 里搬出来的一块：它只吃「每个 primitive 的增量 + 顶点数」，
//! 不碰文档、不碰缓冲，是**可整体删除**的纯函数，正该独立成文件（也给 `import_mesh`
//! 的体量留出余量 —— 那个文件贴着 800 行门禁）。

use crate::gltf_morph_stats::MorphImportStats;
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

/// 一次组装的产物：形状集 + 计数（计数进 `MorphImportStats`，见方案 §4.6）。
///
/// 为什么把计数放在返回值里而不是就地 `log::warn!`：方案 §4.6 约定二要求「每个
/// 资产恰好一条告警」，就地打会变成「每网格一条」，144 网格的资产直接刷屏。
pub(crate) struct AssembledMorph {
    pub(crate) set: MorphSet,
    /// 截断前的目标数（各 primitive 的最大值）。
    pub(crate) seen: u32,
    /// 目标数少于最大值的 primitive 个数（被按 0 补齐的那批）。
    pub(crate) padded: u32,
    /// 目标数最少的 primitive 的目标数（补 0 告警里的下界）。
    pub(crate) min: u32,
    /// primitive 总数（补 0 告警里与其目标数一起出场）。
    pub(crate) primitives: usize,
}

/// 形变权默认值（glTF `node.weights ?? mesh.weights`）→ 等长权重向量。
///
/// 参考渲染器的 `renderer.js` 用 `node.getWeights(gltf)` 取值并直接写进
/// `u_morphWeights`，所以「缺省权重为 0」在参考里**并不成立**：
/// `MorphPrimitivesTest` 的基形是 y=0 的平面、权重写 `[0.5]`，丢掉它几何整片消失。
///
/// 长度不足按 0 补齐、超出按形状数截断（规范允许只写一部分）；
/// 非有限值当 0（与着色器「非法权重当 0」同口径），避免 NaN 传到 GPU。
pub(crate) fn default_weights(node_weights: Option<&[f32]>, targets: usize) -> Vec<f32> {
    let Some(w) = node_weights else {
        return Vec::new();
    };
    if targets == 0 {
        return Vec::new();
    }
    let mut out = vec![0.0f32; targets];
    for (i, v) in w.iter().take(targets).enumerate() {
        if v.is_finite() {
            out[i] = *v;
        }
    }
    out
}

/// 从 glTF `extras.targetNames` 读取形态键名称（先看 mesh，再看 primitive）。
///
/// 规范把 `targetNames` 放在 `mesh.extras`，但 Blender / 部分导出器写在
/// `primitive.extras`，两处都认；内容不是字符串数组时直接忽略（回落到 `target{t}`）。
pub(crate) fn target_names(mesh: &gltf::Mesh<'_>) -> Vec<String> {
    fn names_of(raw: Option<&serde_json::value::RawValue>) -> Vec<String> {
        let Some(raw) = raw else {
            return Vec::new();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw.get()) else {
            return Vec::new();
        };
        value
            .get("targetNames")
            .and_then(|names| names.as_array())
            .map(|names| {
                names
                    .iter()
                    .map(|name| name.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
    let mesh_names = names_of(mesh.extras().as_deref());
    if !mesh_names.is_empty() {
        return mesh_names;
    }
    mesh.primitives()
        .next()
        .map(|primitive| names_of(primitive.extras().as_deref()))
        .unwrap_or_default()
}

/// 把组装结果挂到网格数据上，并把计数记进 `stats`（方案 §4.6 的导入期出口）。
///
/// 调用点必须在换轴 / 烘变换**之前**（`bake_transform` 要连增量一起过线性部分）。
pub(crate) fn attach(
    data: &mut r3e_core::MeshData,
    prim_morphs: &[MorphChunk],
    mesh_name: &str,
    target_names: &[String],
    stats: &mut crate::gltf_morph_stats::MorphImportStats,
) {
    let Some(assembled) = assemble(prim_morphs, data.vertices.len(), mesh_name, target_names)
    else {
        return;
    };
    let kept = assembled.set.len() as u32;
    stats.record_mesh(assembled.seen, kept);
    if assembled.padded > 0 {
        stats.record_padded(
            mesh_name,
            assembled.primitives,
            assembled.padded,
            assembled.min,
            assembled.seen,
        );
    }
    log::debug!("glTF: 网格 `{mesh_name}` 导入 {kept} 个形变形状");
    data.morph = assembled.set;
}

/// 形变取景盒（方案 §4.2.7）：按默认权重做一次 CPU 形变，求顶点位置的 AABB，
/// 同时并进资产级统计（`--dump-asset` 与 R1 取景读的都是那一份）。
///
/// 调用点必须在**换轴 / 烘变换之后**（那时 `morph.targets` 的增量与 `vertices`
/// 在同一个坐标系里，`MorphSet::apply` 才等于着色器算出来的形状）。
///
/// 没有形状时返回 `None`：`morph_frame_aabb` 的 `None` 就代表「取景盒只有静止盒」，
/// 消费方不必再判空集。权重按 `MAX_MORPH_TARGETS` 截断、非有限值当 0
/// （与 `MorphSet::apply` 同口径）。
pub(crate) fn frame_aabb(
    data: &r3e_core::MeshData,
    weights: &[f32],
    stats: &mut MorphImportStats,
) -> Option<([f32; 3], [f32; 3])> {
    if data.morph.is_empty() {
        return None;
    }
    let mut w = [0.0f32; r3e_core::MAX_MORPH_TARGETS];
    for (i, v) in weights.iter().take(w.len()).enumerate() {
        if v.is_finite() {
            w[i] = *v;
        }
    }
    let deformed = data.morph.apply(data, &w);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &deformed.vertices {
        for k in 0..3 {
            min[k] = min[k].min(v.position[k]);
            max[k] = max[k].max(v.position[k]);
        }
    }
    if !min.iter().chain(max.iter()).all(|v| v.is_finite()) {
        return None;
    }
    stats.record_frame_aabb(min, max);
    Some((min, max))
}

/// 把各 primitive 的增量拼成整网格的 [`MorphSet`]（扩展三十六）。
///
/// 形状下标以 glTF 的 `targets` 顺序为准：脚本里 `morph_set(name, t, w)` 的 `t`
/// 就是这里的下标，所以**不能跳过全零形状**（跳过会让后面的下标整体前移）。
/// 超过 [`MAX_MORPH_TARGETS`] 的形状直接丢弃 —— 每实例最多启用 32 组 `vec4`
/// 权重 = 128 个形状槽（`MORPH_SLOT_CAPACITY`），第 129 个形状起没有槽位可写；
/// 丢弃数量由调用方记进 `MorphImportStats::targets_truncated`（这里只报数，不打日志）。
pub(crate) fn assemble(
    prim_morphs: &[MorphChunk],
    vertex_count: usize,
    _mesh_name: &str,
    target_names: &[String],
) -> Option<AssembledMorph> {
    let seen = prim_morphs
        .iter()
        .map(|chunk| chunk.positions.len())
        .max()?;
    let min = prim_morphs
        .iter()
        .map(|chunk| chunk.positions.len())
        .min()
        .unwrap_or(seen);
    let padded = prim_morphs
        .iter()
        .filter(|chunk| chunk.positions.len() < seen)
        .count() as u32;
    let count = seen.min(MAX_MORPH_TARGETS);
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
        // 资产在 `mesh.extras.targetNames` / `primitive.extras.targetNames` 里声明的名字
        // 必须保留：捏脸/表情互斥都按名字寻址（`shape_*` / `nh_body_*` / ARKit 52 通道），
        // 只留 `target{t}` 等于把可读语义丢掉。没声明名字时沿用旧的下标名。
        let name = target_names
            .get(t)
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("target{t}"));
        let mut target = MorphTarget::new(name, positions);
        if has_normals {
            target.normals = normals;
        }
        if has_tangents {
            target.tangents = tangents;
        }
        targets.push(target);
    }
    Some(AssembledMorph {
        set: MorphSet::new(targets),
        seen: seen as u32,
        padded,
        min: min as u32,
        primitives: prim_morphs.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assemble_keeps_declared_target_names_and_falls_back_to_index() {
        let chunk = MorphChunk {
            base: 0,
            count: 1,
            positions: vec![vec![[0.1, 0.0, 0.0]], vec![[0.0, 0.2, 0.0]]],
            normals: Vec::new(),
            tangents: Vec::new(),
        };
        let declared = vec!["shape_face_width".to_owned(), String::new()];
        let assembled = assemble(&[chunk], 1, "mesh", &declared).unwrap();
        assert_eq!(assembled.set.len(), 2);
        assert_eq!(assembled.set.targets[0].name, "shape_face_width");
        assert_eq!(assembled.set.targets[1].name, "target1");

        let chunk = MorphChunk {
            base: 0,
            count: 1,
            positions: vec![vec![[0.1, 0.0, 0.0]]],
            normals: Vec::new(),
            tangents: Vec::new(),
        };
        let assembled = assemble(&[chunk], 1, "mesh", &[]).unwrap();
        assert_eq!(assembled.set.targets[0].name, "target0");
    }
}
