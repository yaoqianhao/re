//! 形态键烘平：把形态键权重乘进顶点，让「捏完的样子」成为几何本身。
//!
//! ## 为什么需要它
//!
//! 捏脸 / 体型的产物是两条通道：
//!
//! | 通道 | 落地方式 | 打开 GLB 就能看到吗 |
//! |---|---|---|
//! | 骨（捏脸的面部偏移） | 烘进 rest：改 `POSITION` + 重算 IBM | 能，几何已变 |
//! | 形态键（`shape_*` / `nh_body_*` / ARKit 52） | 只写在 `mesh.weights` / 节点 `weights` 里，由宿主按 glTF 语义施加 | **不一定** |
//!
//! 第二条正是「面板上调了、导出打开没变」的来源：Blender / three.js 会按默认权重显示，
//! 但 UE 的 GLB 导入、不少 DCC 与轻量查看器只把 morph 建出来、权重留 0。定稿交付
//! （截图、打印、游戏里不需要滑块的角色）要的是「打开就是捏完的样子」，不能赌宿主认不认。
//!
//! 本模块把权重按当前值**乘进 `POSITION`**（可选 `NORMAL`），随后删掉全部 morph 槽位、
//! 节点权重与 `weights` 动画通道，得到一个静态定稿资产。它不再响应宿主侧形态键 ——
//! 这是定稿，不是可交互资产；要保留滑块请直接交付未烘平的产物。
//!
//! ## 边界
//!
//! - 只烘 `POSITION` / `NORMAL` 增量；`TANGENT` 增量（罕见）不烘，遇到记一条 note；
//! - **蒙皮不动**：morph 增量是网格（物体）空间的，与 `POSITION` 同空间，先烘后蒙皮等价；
//! - **身高不是形态键**：`overall_height` 走的是根外部缩放（`extras.body_shape.root_scale`，
//!   宿主运行时施加），不是 morph。本函数**不**把它烘进几何：等比缩放关节而不重算
//!   绑定矩阵会让 `B·IBM` 不再等于单位阵（体检 `BIND_REST_MISMATCH`），那是 A 方案
//!   rest 重建的活，不属于形态键烘平。定稿资产仍保留 `root_scale` 段落，身高照旧交给宿主。
//!   烘平后 `body_shape.morphs` 清空、改记 `morphs_baked` + `baked_into_geometry: true`，
//!   保证契约与几何不再互相矛盾。
//! - 归一化 / 交错的 `POSITION` 不能原地写（[`GlbFile::write_accessor_f32`] 硬拒绝），
//!   遇到就报错而不是产出一份错位网格。

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::extras;
use crate::glb::GlbFile;

/// 静态烘平的记账 schema。
pub const MORPH_BAKE_SCHEMA: &str = "nh-morph-bake/1";

/// 权重绝对值低于它就算「这条键没启用」（滑块的像素精度在 1e-3 量级）。
const WEIGHT_EPS: f32 = 1e-6;

/// 烘平选项。
#[derive(Clone, Copy, Debug)]
pub struct MorphBakeOptions {
    /// 是否把 `NORMAL` 增量也烘进去（默认开；没有 NORMAL 增量的资产不受影响）。
    pub bake_normals: bool,
}

impl Default for MorphBakeOptions {
    fn default() -> Self {
        Self { bake_normals: true }
    }
}

/// 烘平回执。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MorphBakeReport {
    /// 实际改动几何的 mesh 数。
    pub meshes: usize,
    /// 实际改动几何的 primitive 数。
    pub primitives: usize,
    /// 命中的形态键名与权重（按名去重，权重取首次出现的值）。
    pub morphs: Vec<(String, f32)>,
    /// 参与烘平的顶点数。
    pub vertices: usize,
    /// 被改写的顶点数（权重非零且命中的顶点，按 primitive 去重前累加）。
    pub positions_baked: usize,
    /// 被改写的法线数（没有 NORMAL 增量时为 0）。
    pub normals_baked: usize,
    /// 删掉的 target 槽位数（按 primitive 累加，不是键名数）。
    pub dropped_targets: usize,
    /// 删掉的 `weights` 动画通道数。
    pub dropped_weight_channels: usize,
    /// 从 BIN 尾部裁掉的死字节数（形态键增量数据）。
    ///
    /// 删 `targets` 只是让数据「不再被引用」；那批 bufferView 通常是在注入时**追加到
    /// BIN 末尾**的，所以能从尾部整段截掉。条件不满足（数据夹在中间 / 被别的 accessor
    /// 共用）时不动 BIN，宁可留着也不重建索引空间。
    pub freed_bytes: usize,
    pub notes: Vec<String>,
}

impl MorphBakeReport {
    /// 几何是否真的变了（权重全零 = 只删了槽位，几何没动）。
    pub fn changed(&self) -> bool {
        self.positions_baked > 0
    }

    /// 一行回执（CLI / 工作台共用）。
    pub fn summary(&self) -> String {
        if !self.changed() {
            return if self.dropped_targets > 0 {
                format!(
                    "形态键槽位已清空 {} 个（权重全为 0，几何未变）",
                    self.dropped_targets
                )
            } else {
                "没有可烘平的形态键（资产几何未变）".to_string()
            };
        }
        let mut text = format!(
            "形态键已烘进顶点：{} 条键 / {} 个顶点",
            self.morphs.len(),
            self.positions_baked
        );
        if self.normals_baked > 0 {
            text.push_str(&format!(" / 法线 {} 个", self.normals_baked));
        }
        if self.freed_bytes > 0 {
            text.push_str(&format!(
                " / 删掉形态键数据 {:.1} MB",
                self.freed_bytes as f64 / (1024.0 * 1024.0)
            ));
        }
        text
    }
}

/// 把一个 primitive 的全部非零形态键增量按权重累加好（读阶段，不改文件）。
#[derive(Default)]
struct Accumulated {
    /// `3 × 顶点数` 的位置增量。
    position: Option<Vec<f32>>,
    /// `3 × 顶点数` 的法线增量（未开 `bake_normals` 时恒为 `None`）。
    normal: Option<Vec<f32>>,
}

/// 把形态键权重烘进几何，返回新文档 + 回执。原 `file` 不被修改。
///
/// 权重来源：`meshes[i].weights` 优先，缺失时退回引用该 mesh 的节点 `weights`；
/// 同一 mesh 被多个节点以**不同**权重引用时直接报错 —— 几何只有一份，没法同时满足两套权重。
pub fn bake_morphs(file: &GlbFile, opts: &MorphBakeOptions) -> Result<(GlbFile, MorphBakeReport)> {
    let mut out = file.clone();
    let mut report = MorphBakeReport::default();

    let mesh_count = out.json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    let mut weights: Vec<Vec<f32>> = Vec::with_capacity(mesh_count);
    for mi in 0..mesh_count {
        weights.push(mesh_weights(&out.json, mi)?);
    }

    // 同一个 POSITION accessor 被两个 primitive 共用时，各自按自己的权重累加会叠两次；
    // 这种资产（极罕见）直接拒绝，比产出错位几何便宜得多。
    let mut baked_position_accessors: BTreeSet<usize> = BTreeSet::new();

    for mi in 0..mesh_count {
        if weights[mi].iter().all(|w| w.abs() <= WEIGHT_EPS) {
            continue;
        }
        let prim_count = out.json["meshes"][mi]["primitives"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        let names = target_names(&out.json, mi);
        for pi in 0..prim_count {
            let prim = out.json["meshes"][mi]["primitives"][pi].clone();
            let Some(pos_acc) = prim["attributes"]["POSITION"].as_u64().map(|v| v as usize) else {
                continue;
            };
            let count = out.json["accessors"][pos_acc]["count"]
                .as_u64()
                .unwrap_or(0) as usize;
            let acc =
                accumulate_targets(&out, &prim, &weights[mi], &names, count, opts, &mut report)?;
            if acc.position.is_none() && acc.normal.is_none() {
                continue;
            }

            // ---------- POSITION：读 base → 叠加增量 → 原位写回 → 更新 min/max
            if let Some(delta) = acc.position {
                if !baked_position_accessors.insert(pos_acc) {
                    return Err(Error::Gltf(format!(
                        "morph bake: POSITION accessor {pos_acc} 被多个 primitive 共用，\
                         无法按各自权重分别烘平"
                    )));
                }
                ensure_float_vec3(&out.json, pos_acc, "POSITION")?;
                let (_, mut base) = out.accessor_f32(pos_acc)?;
                if base.len() != delta.len() {
                    return Err(Error::Gltf(format!(
                        "morph bake: POSITION accessor {pos_acc} 有 {} 个分量，增量 {} 个 —— 顶点映射不一致",
                        base.len(),
                        delta.len()
                    )));
                }
                let mut moved = 0usize;
                for (index, chunk) in base.chunks_exact_mut(3).enumerate() {
                    let add = &delta[index * 3..index * 3 + 3];
                    if add.iter().any(|value| value.abs() > 1e-9) {
                        for (dst, extra) in chunk.iter_mut().zip(add.iter()) {
                            *dst += *extra;
                        }
                        moved += 1;
                    }
                }
                out.write_accessor_f32(pos_acc, &base)?;
                refresh_min_max(&mut out.json, pos_acc, &base)?;
                report.positions_baked += moved;
                report.vertices += count;
            }

            // ---------- NORMAL：叠加增量后归一化（不归一化会让着色在低模上发脏）
            if let Some(delta) = acc.normal {
                if let Some(norm_acc) = prim["attributes"]["NORMAL"].as_u64().map(|v| v as usize) {
                    ensure_float_vec3(&out.json, norm_acc, "NORMAL")?;
                    let (_, mut base) = out.accessor_f32(norm_acc)?;
                    if base.len() == delta.len() {
                        for (dst, add) in base.iter_mut().zip(delta.iter()) {
                            *dst += *add;
                        }
                        for chunk in base.chunks_exact_mut(3) {
                            let v = Vec3::new(chunk[0], chunk[1], chunk[2]);
                            let len = v.length();
                            if len > 1e-9 {
                                let n = v / len;
                                chunk[0] = n.x;
                                chunk[1] = n.y;
                                chunk[2] = n.z;
                            }
                        }
                        out.write_accessor_f32(norm_acc, &base)?;
                        report.normals_baked += base.len() / 3;
                    }
                }
            }

            report.primitives += 1;
        }
        if report.primitives > 0 {
            report.meshes += 1;
        }
    }

    // ---------- 删形态键：槽位、名表、节点权重、morph 记账
    for mi in 0..mesh_count {
        if let Some(mesh) = out.json["meshes"][mi].as_object_mut() {
            mesh.remove("weights");
            let extras_empty = mesh
                .get_mut("extras")
                .and_then(|v| v.as_object_mut())
                .map(|extras_obj| {
                    extras_obj.remove("targetNames");
                    extras_obj.is_empty()
                })
                .unwrap_or(false);
            if extras_empty {
                mesh.remove("extras");
            }
            if let Some(prims) = mesh.get_mut("primitives").and_then(|v| v.as_array_mut()) {
                for prim in prims {
                    let dropped = prim
                        .get_mut("targets")
                        .and_then(|v| v.as_array_mut())
                        .map(|targets| {
                            let count = targets.len();
                            targets.clear();
                            count
                        })
                        .unwrap_or(0);
                    report.dropped_targets += dropped;
                    if let Some(obj) = prim.as_object_mut() {
                        obj.remove("targets");
                    }
                }
            }
        }
    }
    if let Some(nodes) = out.json["nodes"].as_array_mut() {
        for node in nodes {
            if let Some(obj) = node.as_object_mut() {
                obj.remove("weights");
            }
        }
    }
    for key in ["morph_targets", "morph_names", "morph_schema"] {
        if extras::get(&out.json, key).is_some() {
            let mut table = extras::read(&out.json);
            table.remove(key);
            extras::write(&mut out.json, table);
        }
    }

    // ---------- 删 weights 动画通道（目标已不存在，留着会把宿主拖回旧值）
    report.dropped_weight_channels = drop_weight_animations(&mut out.json);

    // ---------- 裁 BIN 尾部：形态键增量数据通常是在注入时追加到末尾的
    let (compact, freed) = compact_tail_morph_data(&mut out.json, &mut out.bin);
    if compact {
        report.freed_bytes = freed;
    } else if report.dropped_targets > 0 {
        report.notes.push(
            "形态键数据不在 BIN 尾部（或与其它属性共用 bufferView）：为保住字节布局没有裁剪，\
             文件体积不会随槽位删除而缩小"
                .to_string(),
        );
    }

    // ---------- 记账
    //
    // `body_shape` 段**保留**：身高走的是根外部缩放（宿主运行时施加），本函数没动它，
    // 删掉反而会让宿主丢掉身高系数。但其中 `morphs` 列表必须清空 —— 那些键已经被
    // 乘进顶点、槽位也没了，继续挂着就是「契约说有、资产里没有」。烘了哪些改记在
    // `morphs_baked` 与 `morph_bake` 里，宿主/美术能对上账。
    let baked_morphs: Vec<Value> = report
        .morphs
        .iter()
        .map(|(name, weight)| json!({ "name": name, "weight": round6(*weight) }))
        .collect();
    let mut table = extras::read(&out.json);
    if let Some(body) = table.get_mut("body_shape").and_then(|v| v.as_object_mut()) {
        body.insert("morphs".to_string(), json!([]));
        body.insert("morphs_baked".to_string(), json!(baked_morphs.clone()));
        body.insert("baked_into_geometry".to_string(), json!(true));
    }
    table.insert(
        "morph_bake".to_string(),
        json!({
            "schema": MORPH_BAKE_SCHEMA,
            "mode": "static",
            "morphs": baked_morphs,
            "vertices": report.vertices,
            "positions_baked": report.positions_baked,
            "normals_baked": report.normals_baked,
            "dropped_targets": report.dropped_targets,
            "dropped_weight_channels": report.dropped_weight_channels,
            "freed_bytes": report.freed_bytes,
            "note": "形态键已乘进顶点：打开即所见；本资产不再响应宿主侧 morph 权重。\
                     身高仍按 body_shape.root_scale 由宿主运行时施加",
        }),
    );
    extras::write(&mut out.json, table);

    Ok((out, report))
}

/// 读某个 mesh 的默认权重（`mesh.weights` 优先，节点权重兜底）。
fn mesh_weights(json: &Value, mesh: usize) -> Result<Vec<f32>> {
    let parse = |value: &Value| -> Vec<f32> {
        value
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mesh_weights = json["meshes"][mesh]["weights"]
        .as_array()
        .map(|_| parse(&json["meshes"][mesh]["weights"]));

    // 引用该 mesh 的节点：glTF 允许节点级 weights 覆盖 mesh 级
    let mut node_weights: Vec<Vec<f32>> = Vec::new();
    for node in json["nodes"].as_array().into_iter().flatten() {
        if node["mesh"].as_u64() != Some(mesh as u64) {
            continue;
        }
        if node["weights"].as_array().is_some() {
            node_weights.push(parse(&node["weights"]));
        }
    }
    let mut chosen =
        mesh_weights.unwrap_or_else(|| node_weights.first().cloned().unwrap_or_default());
    if chosen.is_empty() {
        chosen = node_weights.first().cloned().unwrap_or_default();
    }
    // 几何只有一份：多个节点给出不同权重时无法同时满足，直接拒绝。
    for other in &node_weights {
        if !other.is_empty()
            && !chosen.is_empty()
            && (other.len() != chosen.len()
                || other
                    .iter()
                    .zip(chosen.iter())
                    .any(|(a, b)| (a - b).abs() > WEIGHT_EPS))
        {
            return Err(Error::Gltf(format!(
                "morph bake: mesh{mesh} 被多个节点以不同 weights 引用，\
                 无法烘平成一份几何（请先在源资产里统一权重）"
            )));
        }
    }
    if chosen.is_empty() {
        // 没有 weights 但 primitives 有 targets：按 0 处理（槽位稍后被删掉）
        let targets = json["meshes"][mesh]["primitives"]
            .as_array()
            .and_then(|prims| prims.first())
            .and_then(|prim| prim["targets"].as_array())
            .map(Vec::len)
            .unwrap_or(0);
        chosen = vec![0.0; targets];
    }
    Ok(chosen)
}

/// mesh 的形态键名表（没有 `extras.targetNames` 时按引擎缺省名占位）。
fn target_names(json: &Value, mesh: usize) -> Vec<String> {
    if let Some(names) = json["meshes"][mesh]["extras"]["targetNames"].as_array() {
        return names
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_string())
            .collect();
    }
    let count = json["meshes"][mesh]["primitives"]
        .as_array()
        .and_then(|prims| prims.first())
        .and_then(|prim| prim["targets"].as_array())
        .map(Vec::len)
        .unwrap_or(0);
    (0..count).map(|i| format!("MorphTarget_{i}")).collect()
}

/// 一个 primitive 的全部非零增量按权重累加（只读）。
fn accumulate_targets(
    file: &GlbFile,
    prim: &Value,
    weights: &[f32],
    names: &[String],
    vertex_count: usize,
    opts: &MorphBakeOptions,
    report: &mut MorphBakeReport,
) -> Result<Accumulated> {
    let Some(targets) = prim["targets"].as_array() else {
        return Ok(Accumulated::default());
    };
    let mut acc = Accumulated::default();
    for (ti, target) in targets.iter().enumerate() {
        let weight = weights.get(ti).copied().unwrap_or(0.0);
        if weight.abs() <= WEIGHT_EPS {
            continue;
        }
        if target["TANGENT"].as_u64().is_some()
            && !report.notes.iter().any(|n| n.contains("TANGENT"))
        {
            report
                .notes
                .push("资产带 TANGENT 形态键增量：本工具不烘切线，切线按基础网格保留".to_string());
        }
        let name = names
            .get(ti)
            .cloned()
            .unwrap_or_else(|| format!("MorphTarget_{ti}"));
        if !report.morphs.iter().any(|(n, _)| n == &name) {
            report.morphs.push((name, weight));
        }

        if let Some(acc_index) = target["POSITION"].as_u64().map(|v| v as usize) {
            let (comps, deltas) = file.accessor_f32(acc_index)?;
            if comps != 3 || deltas.len() != vertex_count * 3 {
                return Err(Error::Gltf(format!(
                    "morph bake: {} 的 POSITION 增量口径不对（{comps} 分量 / {} 个值，顶点数 {vertex_count}）",
                    names.get(ti).cloned().unwrap_or_default(),
                    deltas.len()
                )));
            }
            let slot = acc
                .position
                .get_or_insert_with(|| vec![0.0; vertex_count * 3]);
            for (dst, delta) in slot.iter_mut().zip(deltas.iter()) {
                *dst += weight * delta;
            }
        }
        if opts.bake_normals {
            if let Some(acc_index) = target["NORMAL"].as_u64().map(|v| v as usize) {
                let (comps, deltas) = file.accessor_f32(acc_index)?;
                if comps == 3 && deltas.len() == vertex_count * 3 {
                    let slot = acc
                        .normal
                        .get_or_insert_with(|| vec![0.0; vertex_count * 3]);
                    for (dst, delta) in slot.iter_mut().zip(deltas.iter()) {
                        *dst += weight * delta;
                    }
                }
            }
        }
    }
    Ok(acc)
}

/// `write_accessor_f32` 只接受 FLOAT/VEC3；先给出可读的拒绝理由。
fn ensure_float_vec3(json: &Value, accessor: usize, label: &str) -> Result<()> {
    let acc = &json["accessors"][accessor];
    let component = acc["componentType"].as_u64().unwrap_or(5126);
    let kind = acc["type"].as_str().unwrap_or("VEC3");
    let normalized = acc["normalized"].as_bool().unwrap_or(false);
    if component != 5126 || kind != "VEC3" || normalized || !acc["sparse"].is_null() {
        return Err(Error::Gltf(format!(
            "morph bake: {label} accessor {accessor} 不是可写 FLOAT VEC3\
             （componentType={component}, type={kind}, normalized={normalized}, sparse={}）",
            !acc["sparse"].is_null()
        )));
    }
    Ok(())
}

/// 重算 accessor 的 `min` / `max`：不更新的话查看器会按旧包围盒裁剪，模型边缘会被切掉。
fn refresh_min_max(json: &mut Value, accessor: usize, data: &[f32]) -> Result<()> {
    let count = json["accessors"][accessor]["count"].as_u64().unwrap_or(0) as usize;
    if count == 0 || data.len() != count * 3 {
        return Ok(());
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for chunk in data.chunks_exact(3) {
        for axis in 0..3 {
            min[axis] = min[axis].min(chunk[axis]);
            max[axis] = max[axis].max(chunk[axis]);
        }
    }
    json["accessors"][accessor]["min"] = json!(min);
    json["accessors"][accessor]["max"] = json!(max);
    Ok(())
}

/// 把「只被已删形态键引用」的尾部 bufferView / accessor 从 BIN 末尾整段裁掉。
///
/// 前提（任一不满足就原样返回 `(false, 0)`，只留一条 note）：
/// 1. 未被引用的 accessor 恰好是数组的**连续尾部**；
/// 2. 这些 accessor 用到的 bufferView 恰好是 bufferViews 的**连续尾部**，且没被别的
///    accessor / image 引用；
/// 3. 全部在 buffer 0 上，且切点之前没有任何数据越界。
///
/// 只做「截尾巴」，不重排任何索引：早于切点的 accessor / bufferView 编号原样不变，
/// 引用它们的 primitive / skin / animation 一个字节都不用改 —— 这也是宁可放弃裁剪、
/// 也不重建索引空间的原因。
fn compact_tail_morph_data(json: &mut Value, bin: &mut Vec<u8>) -> (bool, usize) {
    let Some(accessors) = json["accessors"].as_array().cloned() else {
        return (false, 0);
    };
    let Some(views) = json["bufferViews"].as_array().cloned() else {
        return (false, 0);
    };
    if accessors.is_empty() || views.is_empty() {
        return (false, 0);
    }

    // ---- 1. 仍被引用的 accessor
    let mut used_accessors: BTreeSet<usize> = BTreeSet::new();
    for mesh in json["meshes"].as_array().into_iter().flatten() {
        for prim in mesh["primitives"].as_array().into_iter().flatten() {
            for value in prim["attributes"].as_object().into_iter().flatten() {
                if let Some(index) = value.1.as_u64() {
                    used_accessors.insert(index as usize);
                }
            }
            if let Some(index) = prim["indices"].as_u64() {
                used_accessors.insert(index as usize);
            }
        }
    }
    for skin in json["skins"].as_array().into_iter().flatten() {
        if let Some(index) = skin["inverseBindMatrices"].as_u64() {
            used_accessors.insert(index as usize);
        }
    }
    for animation in json["animations"].as_array().into_iter().flatten() {
        for sampler in animation["samplers"].as_array().into_iter().flatten() {
            for key in ["input", "output"] {
                if let Some(index) = sampler[key].as_u64() {
                    used_accessors.insert(index as usize);
                }
            }
        }
    }

    // ---- 2. 未被引用的必须是连续尾部（中间夹一个活 accessor 就放弃）
    let first_dead = (0..accessors.len()).find(|index| !used_accessors.contains(index));
    let Some(first_dead) = first_dead else {
        return (false, 0);
    };
    if (first_dead..accessors.len()).any(|index| used_accessors.contains(&index)) {
        return (false, 0);
    }

    // ---- 3. 尾部 accessor 用到的 bufferView 也必须只被它们用
    let mut tail_views: BTreeSet<usize> = BTreeSet::new();
    for accessor in &accessors[first_dead..] {
        if let Some(view) = accessor["bufferView"].as_u64() {
            tail_views.insert(view as usize);
        }
    }
    let mut used_views: BTreeSet<usize> = BTreeSet::new();
    for index in &used_accessors {
        if let Some(view) = accessors[*index]["bufferView"].as_u64() {
            used_views.insert(view as usize);
        }
    }
    for image in json["images"].as_array().into_iter().flatten() {
        if let Some(view) = image["bufferView"].as_u64() {
            used_views.insert(view as usize);
        }
    }
    if tail_views.iter().any(|view| used_views.contains(view)) {
        return (false, 0);
    }

    // 尾部视图必须是 bufferViews 的连续后缀
    let view_start = if tail_views.is_empty() {
        views.len()
    } else {
        tail_views.iter().next().copied().unwrap_or(0)
    };
    if tail_views.iter().any(|view| *view < view_start) {
        return (false, 0);
    }
    if (view_start..views.len()).any(|index| !tail_views.contains(&index)) {
        return (false, 0);
    }
    // 没有任何尾部视图（例如死 accessor 全是零填充）：只删 accessor，不动 BIN。
    if tail_views.is_empty() {
        if let Some(list) = json["accessors"].as_array_mut() {
            list.truncate(first_dead);
        }
        return (true, 0);
    }

    // ---- 4. 单 buffer + 切点校验
    let mut cut = bin.len();
    for (index, view) in views.iter().enumerate() {
        if view["buffer"].as_u64().unwrap_or(0) != 0 {
            return (false, 0);
        }
        if index < view_start {
            let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
            if offset.saturating_add(length) > cut {
                return (false, 0);
            }
        } else if let Some(offset) = view["byteOffset"].as_u64() {
            cut = cut.min(offset as usize);
        }
    }
    if cut >= bin.len() && first_dead == accessors.len() {
        return (false, 0);
    }

    let old_len = bin.len();
    bin.truncate(cut);
    if let Some(buffer) = json["buffers"].get_mut(0).and_then(|b| b.as_object_mut()) {
        buffer.insert("byteLength".to_string(), json!(cut));
    }
    if let Some(list) = json["bufferViews"].as_array_mut() {
        list.truncate(view_start);
    }
    if let Some(list) = json["accessors"].as_array_mut() {
        list.truncate(first_dead);
    }
    (true, old_len.saturating_sub(cut))
}

/// 删掉 `path == "weights"` 的动画通道；通道删空的动画整条移除。
fn drop_weight_animations(json: &mut Value) -> usize {
    let dropped;
    let empty;
    {
        let Some(animations) = json["animations"].as_array_mut() else {
            return 0;
        };
        let mut count = 0usize;
        for animation in animations.iter_mut() {
            let Some(channels) = animation["channels"].as_array_mut() else {
                continue;
            };
            let before = channels.len();
            channels.retain(|channel| channel["target"]["path"].as_str() != Some("weights"));
            count += before - channels.len();
        }
        animations.retain(|animation| {
            animation["channels"]
                .as_array()
                .map(|channels| !channels.is_empty())
                .unwrap_or(true)
        });
        dropped = count;
        empty = animations.is_empty();
    }
    if empty {
        if let Some(obj) = json.as_object_mut() {
            obj.remove("animations");
        }
    }
    dropped
}

/// 数值统一保留六位小数，与配方 / 契约侧同口径。
fn round6(value: f32) -> f64 {
    (f64::from(value) * 1e6).round() / 1e6
}

/// 供调用方打印：权重表（名字 → 权重）按名排序。
pub fn weight_table(report: &MorphBakeReport) -> BTreeMap<&str, f32> {
    report
        .morphs
        .iter()
        .map(|(name, weight)| (name.as_str(), *weight))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 最小资产：1 mesh / 1 primitive / 3 顶点 + 1 条形态键 + 1 条 weights 动画 + 身高 1.5×。
    fn fixture() -> GlbFile {
        // 顶点： (0,0,0) (1,0,0) (0,1,0)；增量： (0,0.5,0) (0,0.25,0) (0,0,0.5)
        let base = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let delta = [0.0f32, 0.5, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.5];
        let mut bin = Vec::new();
        for value in base.iter().chain(delta.iter()) {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let json = json!({
            "asset": { "version": "2.0", "generator": "test" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [
                { "name": "root", "children": [1] },
                { "name": "body", "mesh": 0 }
            ],
            "meshes": [{
                "name": "body",
                "weights": [0.5],
                "primitives": [{
                    "attributes": { "POSITION": 0 },
                    "targets": [{ "POSITION": 1 }]
                }],
                "extras": { "targetNames": ["nh_body_chest_girth"] }
            }],
            "accessors": [
                { "bufferView": 0, "byteOffset": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                  "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] },
                { "bufferView": 0, "byteOffset": 36, "componentType": 5126, "count": 3, "type": "VEC3" }
            ],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
            "buffers": [{ "byteLength": bin.len() }],
            "animations": [{
                "channels": [{ "sampler": 0, "target": { "node": 1, "path": "weights" } }],
                "samplers": [{ "input": 0, "output": 1, "interpolation": "LINEAR" }]
            }],
            "extras": { "neohuman": {
                "morph_targets": 1,
                "morph_names": ["nh_body_chest_girth"],
                "morph_schema": "nh-morph/1",
                "body_shape": {
                    "schema": "nh-body/2",
                    "bones": [], "bone_writes": 0,
                    "root_scale": { "factor": 1.5, "pivot": [0.0, 0.0, 0.0], "applied_by": "runtime" },
                    "morphs": [{ "name": "nh_body_chest_girth", "weight": 0.5 }]
                }
            }}
        });
        GlbFile {
            json,
            bin,
            version: 2,
        }
    }

    #[test]
    fn bakes_weighted_deltas_into_positions() {
        let file = fixture();
        let (out, report) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert!(report.changed());
        assert_eq!(
            report.morphs,
            vec![("nh_body_chest_girth".to_string(), 0.5)]
        );
        assert_eq!(report.positions_baked, 3);

        let (comps, data) = out.accessor_f32(0).unwrap();
        assert_eq!(comps, 3);
        // 权重 0.5：增量一半
        assert!(
            (data[1] - 0.25).abs() < 1e-6,
            "顶点 0 的 y 应 +0.25，实际 {}",
            data[1]
        );
        assert!(
            (data[4] - 0.125).abs() < 1e-6,
            "顶点 1 的 y 应 +0.125，实际 {}",
            data[4]
        );
        assert!(
            (data[8] - 0.25).abs() < 1e-6,
            "顶点 2 的 z 应 +0.25，实际 {}",
            data[8]
        );
        // min/max 必须跟着更新，否则查看器按旧包围盒裁
        // max：x 仍 1.0，y 仍是顶点 2 的 1.0，z 被顶点 2 的增量抬到 0.25
        assert_eq!(out.json["accessors"][0]["max"], json!([1.0, 1.0, 0.25]));
    }

    #[test]
    fn strips_every_morph_slot_and_weight_animation() {
        let file = fixture();
        let (out, report) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert_eq!(report.dropped_targets, 1);
        assert_eq!(report.dropped_weight_channels, 1);
        assert!(out.json["meshes"][0]["primitives"][0]["targets"].is_null());
        assert!(out.json["meshes"][0]["weights"].is_null());
        assert!(out.json["meshes"][0]["extras"]["targetNames"].is_null());
        assert!(
            out.json["animations"].is_null(),
            "只剩 weights 通道的动画要整条删除"
        );
        assert!(extras::get(&out.json, "morph_targets").is_none());
        assert_eq!(
            extras::get(&out.json, "morph_bake").expect("必须写 morph_bake 记账")["schema"]
                .as_str(),
            Some(MORPH_BAKE_SCHEMA)
        );
        assert!(
            extras::get(&out.json, "body_shape").is_some(),
            "身高契约要留着：根外部缩放仍由宿主运行时施加"
        );
        let body = extras::get(&out.json, "body_shape").expect("body_shape");
        assert_eq!(
            body["morphs"],
            json!([]),
            "形态键已烘进顶点，契约里不能再挂着这些键"
        );
        assert_eq!(
            body["morphs_baked"].as_array().map(Vec::len),
            Some(1),
            "烘了哪些键要记进 body_shape.morphs_baked"
        );
        assert_eq!(body["baked_into_geometry"], json!(true));
        assert_eq!(
            body["root_scale"]["factor"].as_f64(),
            Some(1.5),
            "身高系数原样保留，烘平不改根缩放契约"
        );
    }

    /// 身高不是形态键：不许为了「打开就变高」去缩放根节点 ——
    /// 那样会让 `B·IBM` 不再等于单位阵（体检 `BIND_REST_MISMATCH`）。
    #[test]
    fn leaves_scene_roots_untouched() {
        let file = fixture();
        let (out, _) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert!(
            out.json["nodes"][0].get("scale").is_none(),
            "不许给根节点加 scale"
        );
        assert!(
            out.json["nodes"][0].get("translation").is_none(),
            "不许挪根节点"
        );
        assert_eq!(
            extras::get(&out.json, "body_shape").expect("body_shape")["root_scale"]["applied_by"]
                .as_str(),
            Some("runtime")
        );
    }

    /// 形态键增量通常是在注入时**追加到 BIN 末尾**的：删掉槽位后要能把这段尾巴裁掉，
    /// 否则文件会白背十几 MB 的死数据。夹在中间时宁可不动（见下一条）。
    #[test]
    fn compacts_tail_morph_data() {
        let base = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let delta = [0.0f32, 0.5, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.5];
        let mut bin = Vec::new();
        for value in base.iter().chain(delta.iter()) {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let file = GlbFile {
            json: json!({
                "asset": { "version": "2.0", "generator": "test" },
                "scene": 0,
                "scenes": [{ "nodes": [0] }],
                "nodes": [{ "name": "body", "mesh": 0 }],
                "meshes": [{
                    "name": "body",
                    "weights": [0.5],
                    "primitives": [{ "attributes": { "POSITION": 0 }, "targets": [{ "POSITION": 1 }] }],
                    "extras": { "targetNames": ["nh_body_chest_girth"] }
                }],
                "bufferViews": [
                    { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
                    { "buffer": 0, "byteOffset": 36, "byteLength": 36 }
                ],
                "accessors": [
                    { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
                    { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }
                ],
                "buffers": [{ "byteLength": 72 }]
            }),
            bin,
            version: 2,
        };
        let (out, report) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert_eq!(report.freed_bytes, 36, "尾部 36 字节是纯 morph 数据");
        assert_eq!(out.bin.len(), 36, "BIN 应截到切点");
        assert_eq!(out.json["bufferViews"].as_array().map(Vec::len), Some(1));
        assert_eq!(out.json["accessors"].as_array().map(Vec::len), Some(1));
        assert_eq!(out.json["buffers"][0]["byteLength"], json!(36));
        // 截断 BIN 不能动已经烘进 POSITION 的数据
        let positions = out.accessor_f32(0).unwrap().1;
        assert!((positions[1] - 0.25).abs() < 1e-6, "顶点 y 应仍是 0.25");
    }

    /// 形态键数据夹在中间（尾部还有别的 bufferView）时不许乱截：
    /// 宁可留着也不破坏字节布局。
    #[test]
    fn skips_when_morph_views_are_not_a_clean_tail() {
        let mut file = fixture();
        // 追加一个尾部 bufferView（不是 morph 数据）→ 尾部不再是「纯 morph 后缀」
        file.json["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "buffer": 0, "byteOffset": 72, "byteLength": 4 }));
        let (_, report) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert_eq!(report.freed_bytes, 0, "不该裁 BIN");
        assert!(
            report.notes.iter().any(|n| n.contains("BIN 尾部")),
            "放弃裁剪要留一条说明：{:?}",
            report.notes
        );
    }

    #[test]
    fn zero_weights_drop_slots_without_touching_geometry() {
        let mut file = fixture();
        file.json["meshes"][0]["weights"] = json!([0.0]);
        let before = file.accessor_f32(0).unwrap().1;
        let (out, report) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert!(
            !report.changed(),
            "零权重不该算几何变化：{}",
            report.summary()
        );
        assert_eq!(report.dropped_targets, 1);
        assert_eq!(
            out.accessor_f32(0).unwrap().1,
            before,
            "几何必须一个字节都不动"
        );
    }

    #[test]
    fn normal_deltas_are_baked_and_renormalized() {
        let mut file = fixture();
        // 给 target 加 NORMAL 增量，并给 primitive 加基础 NORMAL
        let base_normal = [0.0f32, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0];
        let normal_delta = [0.3f32, 0.0, 0.0, 0.3, 0.0, 0.0, 0.3, 0.0, 0.0];
        let offset = file.bin.len();
        for value in base_normal.iter().chain(normal_delta.iter()) {
            file.bin.extend_from_slice(&value.to_le_bytes());
        }
        file.json["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": base_normal.len() * 4 + normal_delta.len() * 4 }));
        let view = file.json["bufferViews"].as_array().unwrap().len() - 1;
        file.json["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "bufferView": view, "byteOffset": 0, "componentType": 5126, "count": 3, "type": "VEC3" }));
        let normal_acc = file.json["accessors"].as_array().unwrap().len() - 1;
        file.json["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "bufferView": view, "byteOffset": base_normal.len() * 4, "componentType": 5126, "count": 3, "type": "VEC3" }));
        let delta_acc = file.json["accessors"].as_array().unwrap().len() - 1;
        file.json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"] = json!(normal_acc);
        file.json["meshes"][0]["primitives"][0]["targets"][0]["NORMAL"] = json!(delta_acc);

        let (out, report) = bake_morphs(&file, &MorphBakeOptions::default()).unwrap();
        assert_eq!(report.normals_baked, 3, "法线要跟着烘");
        let (_, normals) = out.accessor_f32(normal_acc).unwrap();
        for chunk in normals.chunks_exact(3) {
            let len = (chunk[0] * chunk[0] + chunk[1] * chunk[1] + chunk[2] * chunk[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-4, "烘完必须归一化，实际长度 {len}");
        }
        assert!(
            (normals[0] - 0.1483).abs() < 2e-3,
            "x 分量应≈0.148（0.5×0.3 的增量叠加后归一化），实际 {}",
            normals[0]
        );
    }
}
