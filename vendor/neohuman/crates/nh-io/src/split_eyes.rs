//! 眼球拆分：把「眼球并进脸皮」的单 mesh 资产拆出独立眼球 primitive set。
//!
//! 为什么需要这一步：睫毛、视线、眨眼都要求眼球是**能被单独指认**的东西。原始
//! `mote3` 是多 mesh 资产，眼球有自己的节点（`eye_l1` / `eye_r1`），探针按名字就能认；
//! 而 `mote3_rigged` 被导出成**单 mesh / 20 primitive**，眼球那份顶点混在同一个
//! primitive 列表里、节点名也不含 `eye`，于是所有「按节点认眼球」的逻辑一起失灵，
//! emit 只能走「无独立眼球」的降级分支。
//!
//! 这一层只搬字节、不改字节：把选中的 primitive 从原 mesh 摘出来放进新 mesh、新节点，
//! accessor / bufferView / 蒙皮 / 权重一个都不动。于是拆分后的资产在结构上等价于
//! 原始多 mesh 形态，下游不需要为它加任何特例。
//!
//! 认眼球的依据是**几何**而不是名字（名字恰恰是缺失的那一环）：
//! 1. 单个 primitive 的包围盒三边近似相等且半径落在人眼区间 → 球形候选（巩膜球）；
//! 2. 球心邻域内的其它小 primitive 一并归入（虹膜片、高光片都是贴着球面的薄片，
//!    单独看只是「一片薄壳」，跟着球走才不会拆出半个眼睛）；
//! 3. 必须**成对**且关于头部中轴镜像——只有一只眼睛的资产不做猜测，直接跳过。

use serde_json::{json, Value};

use nh_core::{Error, Result};

use crate::glb::GlbFile;

/// 眼球判定阈值。默认值取自 mote3 实测口径（眼球半径约 17mm），与睫毛探针的
/// [`crate::lash_apply::LashOptions::eye_radius`] 保持同一区间，避免「拆出来的眼睛
/// 探针又不认」。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitEyesOptions {
    /// 球形候选的半径下限（米）。
    pub min_radius: f32,
    /// 球形候选的半径上限（米）。
    pub max_radius: f32,
    /// 球体判定：包围盒最长边 / 最短边。真球约 1.0，椭球放宽到 1.6。
    pub sphere_ratio: f32,
    /// 邻域吞并半径 = 球半径 × 本值（虹膜/高光片贴在球面前方，必然落在球内）。
    pub cluster_scale: f32,
    /// 被吞并片的尺寸上限 = 球半径 × 本值（防止把整张脸皮一起吞进来）。
    pub part_scale: f32,
    /// 是否要求成对。为真时找不到镜像的另一只就整体跳过。
    pub require_pair: bool,
}

impl Default for SplitEyesOptions {
    fn default() -> Self {
        Self {
            min_radius: 0.004,
            max_radius: 0.03,
            sphere_ratio: 1.6,
            cluster_scale: 1.25,
            part_scale: 2.4,
            require_pair: true,
        }
    }
}

/// 拆出来的一只眼：源 mesh 里的哪些 primitive 归它、球心与半径。
#[derive(Clone, Debug)]
pub struct EyeGroup {
    /// 新节点/新 mesh 的名字（`eye_l` / `eye_r`）。
    pub name: String,
    /// 源 mesh 序号。
    pub source_mesh: usize,
    /// 归入本眼的 primitive 序号（源 mesh 内的原编号，升序）。
    pub primitives: Vec<usize>,
    /// 巩膜球中心（节点局部空间）。
    pub center: [f32; 3],
    /// 巩膜球半径（米）。
    pub radius: f32,
    pub vertices: usize,
    pub triangles: usize,
}

/// 拆分记账。
#[derive(Clone, Debug, Default)]
pub struct SplitEyesReport {
    /// 资产本来就有独立眼球节点时的节点名（此时不做任何改动）。
    pub already_separate: Vec<String>,
    /// 本次拆出来的眼。
    pub groups: Vec<EyeGroup>,
    /// 新建的节点序号。
    pub new_nodes: Vec<usize>,
    /// 留在原 mesh 里的 primitive 数（按 mesh 计，求和）。
    pub kept_primitives: usize,
    /// 过程说明：为什么跳过某个 mesh、为什么某组不算眼球。
    pub notes: Vec<String>,
}

impl SplitEyesReport {
    /// 是否真的改了资产。
    pub fn changed(&self) -> bool {
        !self.groups.is_empty()
    }
}

/// 资产里的一个「带网格的节点」。
#[derive(Clone, Debug)]
struct MeshNode {
    node: usize,
    mesh: usize,
    name: String,
}

fn mesh_nodes(file: &GlbFile) -> Vec<MeshNode> {
    let Some(nodes) = file.json["nodes"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Some(mesh) = n["mesh"].as_u64() else {
            continue;
        };
        if !n["mesh"].is_number() {
            continue;
        }
        out.push(MeshNode {
            node: i,
            mesh: mesh as usize,
            name: n["name"].as_str().unwrap_or_default().to_string(),
        });
    }
    out
}

/// 单个 primitive 的包围盒读数。
#[derive(Clone, Copy, Debug)]
struct PrimBox {
    index: usize,
    min: [f32; 3],
    max: [f32; 3],
    vertices: usize,
    triangles: usize,
}

impl PrimBox {
    fn center(&self) -> [f32; 3] {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
            (self.min[2] + self.max[2]) * 0.5,
        ]
    }

    fn extent(&self) -> [f32; 3] {
        [
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
            self.max[2] - self.min[2],
        ]
    }

    fn max_extent(&self) -> f32 {
        let e = self.extent();
        e[0].max(e[1]).max(e[2])
    }

    fn min_extent(&self) -> f32 {
        let e = self.extent();
        e[0].min(e[1]).min(e[2])
    }

    /// 半径取三向平均半边长：球体三个方向都等于半径，薄片会被自己的最短边拖小，
    /// 正好让「薄」这件事显式地反映在球体判定里。
    fn radius(&self) -> f32 {
        let e = self.extent();
        (e[0] + e[1] + e[2]) / 6.0
    }
}

fn prim_boxes(file: &GlbFile, mesh: usize) -> Result<Vec<PrimBox>> {
    let prims = file.json["meshes"]
        .get(mesh)
        .and_then(|m| m["primitives"].as_array())
        .ok_or_else(|| Error::Gltf(format!("mesh {mesh} 缺少 primitives 数组")))?;
    let mut out = Vec::with_capacity(prims.len());
    for (i, p) in prims.iter().enumerate() {
        let pos = p["attributes"]["POSITION"]
            .as_u64()
            .ok_or_else(|| Error::Gltf(format!("mesh {mesh} primitive {i} 缺少 POSITION")))?
            as usize;
        let acc = file.json["accessors"]
            .get(pos)
            .ok_or_else(|| Error::Gltf(format!("POSITION accessor {pos} 越界")))?;
        let vertices = acc["count"].as_u64().unwrap_or(0) as usize;
        let (min, max) = match (acc["min"].as_array(), acc["max"].as_array()) {
            (Some(a), Some(b)) if a.len() >= 3 && b.len() >= 3 => {
                let read = |v: &Value| -> [f32; 3] {
                    [
                        v[0].as_f64().unwrap_or(0.0) as f32,
                        v[1].as_f64().unwrap_or(0.0) as f32,
                        v[2].as_f64().unwrap_or(0.0) as f32,
                    ]
                };
                (
                    read(&Value::Array(a.clone())),
                    read(&Value::Array(b.clone())),
                )
            }
            // 规范要求 POSITION 必须带 min/max，但老导出器会漏；漏了就自己算。
            _ => compute_bounds(file, pos)?,
        };
        let triangles = match p["indices"].as_u64() {
            Some(idx) => {
                file.json["accessors"]
                    .get(idx as usize)
                    .and_then(|a| a["count"].as_u64())
                    .unwrap_or(0) as usize
                    / 3
            }
            None => vertices / 3,
        };
        out.push(PrimBox {
            index: i,
            min,
            max,
            vertices,
            triangles,
        });
    }
    Ok(out)
}

fn compute_bounds(file: &GlbFile, accessor: usize) -> Result<([f32; 3], [f32; 3])> {
    let (comp, data) = file.accessor_f32(accessor)?;
    if comp < 3 || data.is_empty() {
        return Err(Error::Gltf(format!(
            "POSITION accessor {accessor} 无法读取"
        )));
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in data.chunks_exact(comp) {
        for k in 0..3 {
            min[k] = min[k].min(v[k]);
            max[k] = max[k].max(v[k]);
        }
    }
    Ok((min, max))
}

/// 一只待拆的眼（内部形态）。
#[derive(Clone, Debug)]
struct Detected {
    primitives: Vec<usize>,
    center: [f32; 3],
    radius: f32,
    vertices: usize,
    triangles: usize,
}

/// 在一个 mesh 的 primitive 集合里认眼睛。
///
/// 返回值三种情况：`Ok(两只)` = 可以拆；`Ok(空)` = 这个 mesh 没有眼睛；
/// `Err` 只用于「看到了可疑的两只却镜像对不上」这种需要人看的异常——
/// 其它不确定一律以 `notes` 记录后跳过，不打断整条流水线。
fn detect_eyes(
    boxes: &[PrimBox],
    options: &SplitEyesOptions,
    notes: &mut Vec<String>,
) -> Vec<Detected> {
    let mut balls: Vec<&PrimBox> = Vec::new();
    for b in boxes {
        let (min_e, max_e) = (b.min_extent(), b.max_extent());
        if min_e <= f32::EPSILON {
            continue;
        }
        let ratio = max_e / min_e;
        let r = b.radius();
        if ratio <= options.sphere_ratio && r >= options.min_radius && r <= options.max_radius {
            balls.push(b);
        }
    }
    if balls.is_empty() {
        return Vec::new();
    }
    if balls.len() != 2 {
        notes.push(format!(
            "球体候选 {} 个（prim {:?}），不成对，跳过",
            balls.len(),
            balls.iter().map(|b| b.index).collect::<Vec<_>>()
        ));
        return Vec::new();
    }
    let (a, b) = (balls[0], balls[1]);
    let (ca, cb) = (a.center(), b.center());
    let (ra, rb) = (a.radius(), b.radius());
    let tol = ra.max(rb) * 0.35;
    let mirror_ok = (ca[1] - cb[1]).abs() <= tol
        && (ca[2] - cb[2]).abs() <= tol
        && ((ra / rb) - 1.0).abs() <= 0.35;
    if !mirror_ok && options.require_pair {
        notes.push(format!(
            "球体候选 {:?} / {:?} 未通过镜像校验（半径 {ra:.4} / {rb:.4}），跳过",
            a.index, b.index
        ));
        return Vec::new();
    }

    let mut groups = Vec::new();
    for ball in [a, b] {
        let (c, r) = (ball.center(), ball.radius());
        let reach = r * options.cluster_scale;
        let part_max = r * options.part_scale;
        let mut prims = vec![ball.index];
        let (mut verts, mut tris) = (ball.vertices, ball.triangles);
        for p in boxes {
            if p.index == ball.index {
                continue;
            }
            let pc = p.center();
            let dist =
                ((pc[0] - c[0]).powi(2) + (pc[1] - c[1]).powi(2) + (pc[2] - c[2]).powi(2)).sqrt();
            if dist <= reach && p.max_extent() <= part_max {
                prims.push(p.index);
                verts += p.vertices;
                tris += p.triangles;
            }
        }
        prims.sort_unstable();
        groups.push(Detected {
            primitives: prims,
            center: c,
            radius: r,
            vertices: verts,
            triangles: tris,
        });
    }
    // 归组可能发生重叠（两球太近时会互相吞并），重叠即视为不可信。
    let (g0, g1) = (&groups[0], &groups[1]);
    if g0.primitives.iter().any(|p| g1.primitives.contains(p)) {
        notes.push("两只眼的 primitive 归组有重叠，跳过".to_string());
        return Vec::new();
    }
    groups
}

fn array_mut<'a>(json: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    json.get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Error::Gltf(format!("glTF 缺少 `{key}` 数组")))
}

/// 节点的父节点序号（优先父节点 children，其次场景根）。
fn parent_of(json: &Value, node: usize) -> Option<usize> {
    if let Some(nodes) = json["nodes"].as_array() {
        for (i, n) in nodes.iter().enumerate() {
            if let Some(children) = n["children"].as_array() {
                if children.iter().any(|c| c.as_u64() == Some(node as u64)) {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// 把新节点挂到与原节点同级的位置。
fn attach_sibling(json: &mut Value, original: usize, new_node: usize) -> Result<()> {
    if let Some(parent) = parent_of(json, original) {
        let nodes = array_mut(json, "nodes")?;
        let p = nodes
            .get_mut(parent)
            .ok_or_else(|| Error::Gltf(format!("父节点 {parent} 越界")))?;
        match p.get_mut("children").and_then(Value::as_array_mut) {
            Some(children) => {
                children.push(json!(new_node));
                return Ok(());
            }
            None => {
                p["children"] = json!([new_node]);
                return Ok(());
            }
        }
    }
    let scenes = array_mut(json, "scenes")?;
    let scene = scenes
        .first_mut()
        .ok_or_else(|| Error::Gltf("glTF 没有 scenes，无法挂载新节点".to_string()))?;
    match scene.get_mut("nodes").and_then(Value::as_array_mut) {
        Some(nodes) => nodes.push(json!(new_node)),
        None => scene["nodes"] = json!([new_node]),
    }
    Ok(())
}

/// 新 mesh 的 `extras.targetNames`：按新 mesh 实际带上的 morph 数裁剪。
fn trimmed_target_names(mesh: &Value, prims: &[Value]) -> Option<Value> {
    let names = mesh["extras"]["targetNames"].as_array()?;
    let mut n: Option<usize> = None;
    for p in prims {
        let len = p["targets"].as_array().map(|t| t.len()).unwrap_or(0);
        match n {
            None => n = Some(len),
            Some(prev) if prev == len => {}
            // morph 数不一致的新 mesh 不能沿用同一份 targetNames。
            Some(_) => return None,
        }
    }
    let n = n?;
    if n == 0 || n > names.len() {
        return None;
    }
    Some(Value::Array(names[..n].to_vec()))
}

/// 执行拆分。返回（新资产，记账）；资产本来就有独立眼球时原样返回并记在
/// [`SplitEyesReport::already_separate`] 里（幂等，可重复跑）。
pub fn split_eyes(
    file: &GlbFile,
    options: &SplitEyesOptions,
) -> Result<(GlbFile, SplitEyesReport)> {
    let mut report = SplitEyesReport::default();

    let existing: Vec<String> = mesh_nodes(file)
        .into_iter()
        .filter(|n| crate::lash_apply::is_eye_node(&n.name))
        .map(|n| n.name)
        .collect();
    if !existing.is_empty() {
        report
            .notes
            .push("资产已有独立眼球节点，无需拆分（原样返回）".to_string());
        report.already_separate = existing;
        return Ok((file.clone(), report));
    }

    let mut out = file.clone();
    let nodes = mesh_nodes(file);
    if nodes.is_empty() {
        report.notes.push("资产没有网格节点".to_string());
        return Ok((out, report));
    }

    for node in nodes {
        let prims = match out.json["meshes"]
            .get(node.mesh)
            .and_then(|m| m["primitives"].as_array())
        {
            Some(p) => p.clone(),
            None => continue,
        };
        if prims.len() < 2 {
            continue;
        }
        let boxes = prim_boxes(file, node.mesh)?;
        let groups = detect_eyes(&boxes, options, &mut report.notes);
        if groups.is_empty() {
            continue;
        }

        // 左右按「相对 mesh 包围盒中点的 X 符号」命名，与 mote3 的 eye_l1(+X) / eye_r1(-X) 对齐。
        let mid_x = {
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for b in &boxes {
                lo = lo.min(b.min[0]);
                hi = hi.max(b.max[0]);
            }
            (lo + hi) * 0.5
        };
        let mut named: Vec<(String, Detected)> = groups
            .into_iter()
            .map(|g| {
                let side = if g.center[0] >= mid_x { "l" } else { "r" };
                (format!("eye_{side}"), g)
            })
            .collect();
        named.sort_by(|a, b| a.0.cmp(&b.0));

        let selected: Vec<usize> = named
            .iter()
            .flat_map(|(_, g)| g.primitives.iter().copied())
            .collect();
        let kept: Vec<Value> = prims
            .iter()
            .enumerate()
            .filter(|(i, _)| !selected.contains(i))
            .map(|(_, p)| p.clone())
            .collect();
        if kept.is_empty() {
            return Err(Error::Gltf(format!(
                "mesh {} 的 primitive 全是眼球，拆完就没有身体了——拒绝执行",
                node.mesh
            )));
        }

        let source_mesh = out.json["meshes"]
            .get(node.mesh)
            .cloned()
            .ok_or_else(|| Error::Gltf(format!("mesh {} 越界", node.mesh)))?;

        for (name, group) in named {
            let prim_values: Vec<Value> = group
                .primitives
                .iter()
                .filter_map(|i| prims.get(*i).cloned())
                .collect();
            let mut mesh = json!({ "name": name, "primitives": prim_values });
            if let Some(targets) = trimmed_target_names(&source_mesh, &prim_values) {
                mesh["extras"] = json!({ "targetNames": targets });
            }
            let new_mesh = {
                let meshes = array_mut(&mut out.json, "meshes")?;
                meshes.push(mesh);
                meshes.len() - 1
            };

            let mut new_node_value = out.json["nodes"]
                .get(node.node)
                .cloned()
                .ok_or_else(|| Error::Gltf(format!("节点 {} 越界", node.node)))?;
            if let Some(obj) = new_node_value.as_object_mut() {
                obj.insert("name".to_string(), json!(name));
                obj.insert("mesh".to_string(), json!(new_mesh));
                // 眼球的骨骼子树不复刻：原节点带着的 children 是身体的一部分。
                obj.remove("children");
            }
            let new_node = {
                let nodes = array_mut(&mut out.json, "nodes")?;
                nodes.push(new_node_value);
                nodes.len() - 1
            };
            attach_sibling(&mut out.json, node.node, new_node)?;
            report.new_nodes.push(new_node);
            report.groups.push(EyeGroup {
                name,
                source_mesh: node.mesh,
                primitives: group.primitives,
                center: group.center,
                radius: group.radius,
                vertices: group.vertices,
                triangles: group.triangles,
            });
        }

        // 原 mesh 就地瘦身：节点引用不变，只能改 mesh 自己。
        let meshes = array_mut(&mut out.json, "meshes")?;
        let mesh = meshes
            .get_mut(node.mesh)
            .ok_or_else(|| Error::Gltf(format!("mesh {} 越界", node.mesh)))?;
        mesh["primitives"] = Value::Array(kept.clone());
        report.kept_primitives += kept.len();
        report.notes.push(format!(
            "mesh {}（节点 `{}`）拆出 {} 只眼，保留 {} 个 primitive；原节点名不变，\
             新节点挂在同一父级下",
            node.mesh,
            node.name,
            report.groups.len(),
            kept.len()
        ));
    }

    if report.groups.is_empty() && report.notes.is_empty() {
        report
            .notes
            .push("没有找到成对的球形眼球 primitive，资产保持原样".to_string());
    }
    Ok((out, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glb_write;

    /// 合成资产的构建器：按块往同一个 BIN 里追加顶点，顺手登记 bufferView / accessor。
    #[derive(Default)]
    struct Synth {
        bin: Vec<u8>,
        accessors: Vec<Value>,
        views: Vec<Value>,
    }

    impl Synth {
        fn push(&mut self, verts: &[[f32; 3]]) -> usize {
            let view = self.views.len();
            let offset = self.bin.len();
            for v in verts {
                for c in v {
                    self.bin.extend_from_slice(&c.to_le_bytes());
                }
            }
            self.views.push(json!({
                "buffer": 0, "byteOffset": offset,
                "byteLength": self.bin.len() - offset
            }));
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for v in verts {
                for k in 0..3 {
                    min[k] = min[k].min(v[k]);
                    max[k] = max[k].max(v[k]);
                }
            }
            let acc = self.accessors.len();
            self.accessors.push(json!({
                "bufferView": view, "componentType": 5126, "count": verts.len(),
                "type": "VEC3", "min": min, "max": max
            }));
            acc
        }

        /// 8 顶点立方体近似球：包围盒三向相等，球体判据会认下它。
        fn ball(&mut self, cx: f32, r: f32) -> usize {
            let pts: Vec<[f32; 3]> = (0..8)
                .map(|i| {
                    [
                        cx + if i & 1 == 0 { -r } else { r },
                        1.705 + if i & 2 == 0 { -r } else { r },
                        0.066 + if i & 4 == 0 { -r } else { r },
                    ]
                })
                .collect();
            self.push(&pts)
        }
    }

    /// 造一个「单 mesh 多 primitive」的最小资产：两个球形眼球（各带一张虹膜薄片）+ 一块身体。
    fn synth_asset() -> GlbFile {
        let mut s = Synth::default();
        let eye_r = s.ball(0.034, 0.017);
        let iris_r = s.push(&[
            [0.0272, 1.698, 0.081],
            [0.0408, 1.698, 0.081],
            [0.0408, 1.711, 0.081],
            [0.0272, 1.711, 0.081],
        ]);
        let eye_l = s.ball(-0.034, 0.017);
        let iris_l = s.push(&[
            [-0.0408, 1.698, 0.081],
            [-0.0272, 1.698, 0.081],
            [-0.0272, 1.711, 0.081],
            [-0.0408, 1.711, 0.081],
        ]);
        let body = s.push(&[
            [-0.25, 0.8, -0.15],
            [0.25, 0.8, -0.15],
            [0.25, 1.82, 0.12],
            [-0.25, 1.82, 0.12],
        ]);

        let prim = |acc: usize, mat: usize| {
            json!({
                "attributes": { "POSITION": acc }, "material": mat
            })
        };
        let json = json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [ { "nodes": [0] } ],
            "nodes": [ { "name": "merged_mesh", "mesh": 0, "skin": 0 } ],
            "meshes": [ { "name": "merged", "primitives": [
                prim(body, 0),
                prim(eye_r, 1),
                prim(iris_r, 2),
                prim(eye_l, 1),
                prim(iris_l, 2),
            ] } ],
            "accessors": s.accessors,
            "bufferViews": s.views,
            "buffers": [ { "byteLength": s.bin.len() } ],
        });
        GlbFile {
            json,
            bin: s.bin,
            version: 2,
        }
    }

    #[test]
    fn splits_paired_eyes_and_keeps_the_rest() {
        let file = synth_asset();
        let (out, report) = split_eyes(&file, &SplitEyesOptions::default()).expect("拆分");
        assert!(report.changed());
        assert_eq!(report.groups.len(), 2, "两只眼: {:?}", report.groups);
        assert_eq!(report.kept_primitives, 1, "身体那块必须留在原 mesh");

        let meshes = out.json["meshes"].as_array().expect("meshes");
        assert_eq!(meshes.len(), 3);
        assert_eq!(meshes[0]["primitives"].as_array().map(|p| p.len()), Some(1));
        // 眼球组必须把贴在球面的虹膜片一起带走，不能只拆巩膜球。
        for (i, g) in report.groups.iter().enumerate() {
            assert_eq!(g.primitives.len(), 2, "第 {i} 组: {:?}", g.primitives);
            assert_eq!(
                meshes[i + 1]["primitives"].as_array().map(|p| p.len()),
                Some(2)
            );
        }
        let names: Vec<&str> = report.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["eye_l", "eye_r"]);
        // 左眼在 +X，与 mote3 的命名口径一致。
        let left = report
            .groups
            .iter()
            .find(|g| g.name == "eye_l")
            .expect("左眼");
        assert!(left.center[0] > 0.0);
    }

    #[test]
    fn new_nodes_carry_skin_and_land_under_the_same_parent() {
        let file = synth_asset();
        let (out, report) = split_eyes(&file, &SplitEyesOptions::default()).expect("拆分");
        for n in &report.new_nodes {
            let node = &out.json["nodes"][*n];
            assert_eq!(node["skin"].as_u64(), Some(0), "眼球必须继承蒙皮");
            assert!(node["children"].is_null(), "不该复刻原节点的骨骼子树");
        }
        // 新节点挂在场景根（原节点就是根）。
        let scene_nodes = out.json["scenes"][0]["nodes"].as_array().expect("scenes");
        for n in &report.new_nodes {
            assert!(scene_nodes.iter().any(|v| v.as_u64() == Some(*n as u64)));
        }
        // 产物必须仍能被重新读写（JSON 结构没被写坏）。
        let bytes = glb_write::to_bytes(&out.json, &out.bin).expect("重打包");
        let back = GlbFile::from_bytes(&bytes).expect("回读");
        assert_eq!(back.json["meshes"].as_array().map(|m| m.len()), Some(3));
    }

    #[test]
    fn already_separate_asset_is_left_alone() {
        let mut file = synth_asset();
        file.json["nodes"][0]["name"] = json!("eye_l1");
        let (out, report) = split_eyes(&file, &SplitEyesOptions::default()).expect("幂等");
        assert!(!report.changed());
        assert_eq!(report.already_separate, vec!["eye_l1".to_string()]);
        assert_eq!(
            out.json["meshes"].as_array().map(|m| m.len()),
            Some(1),
            "已有独立眼球时不该动结构"
        );
    }

    #[test]
    fn single_ball_is_not_a_pair_and_is_skipped() {
        let mut file = synth_asset();
        // 抹掉左眼那颗球：只剩一颗球时不许猜。
        let meshes = file.json["meshes"][0]["primitives"]
            .as_array()
            .cloned()
            .expect("prims");
        file.json["meshes"][0]["primitives"] =
            json!([meshes[0].clone(), meshes[1].clone(), meshes[2].clone(),]);
        let (out, report) = split_eyes(&file, &SplitEyesOptions::default()).expect("跳过");
        assert!(!report.changed());
        assert!(
            report.notes.iter().any(|n| n.contains("不成对")),
            "得说明为什么没拆: {:?}",
            report.notes
        );
        assert_eq!(out.json["meshes"].as_array().map(|m| m.len()), Some(1));
    }

    #[test]
    fn all_primitives_being_eyes_is_refused() {
        let mut file = synth_asset();
        let meshes = file.json["meshes"][0]["primitives"]
            .as_array()
            .cloned()
            .expect("prims");
        file.json["meshes"][0]["primitives"] = json!([
            meshes[1].clone(),
            meshes[2].clone(),
            meshes[3].clone(),
            meshes[4].clone(),
        ]);
        let err = split_eyes(&file, &SplitEyesOptions::default()).expect_err("必须拒绝");
        assert!(err.to_string().contains("全是眼球"), "err = {err}");
    }
}
