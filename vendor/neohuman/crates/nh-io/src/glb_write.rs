//! GLB 写回 + 面部骨骼子树注入。
//!
//! 设计目标：**不重建网格**，只在原 GLB 的 JSON 树上做「加点、加骨、换 IBM」三类手术，
//! 这样 23k 顶点、蒙皮权重、材质、贴图、原动画轨道全部字节级原样保留，
//! 导入 UE 后身体部分与原始资产完全一致（重定向、动画、LOD 都不受影响）。

use glam::{Mat4, Quat, Vec2, Vec3};
use nh_core::{Error, Result, Transform};
use nh_face::{FaceRig, FACE_BONES};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::glb::GlbFile;

const MAGIC_GLTF: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;

/// 把 JSON 树 + BIN 块重新打包成合法 GLB（**全量内存**）。
///
/// ⚠️ 落盘**不要**用本函数：返回值本身就是一份全尺寸 GLB 缓冲，24 MB 资产会额外
/// 压上一次 24 MB 的连续分配——这正是 P3-0 ① `memory allocation of 24522536 bytes
/// failed` 的直接来源。需要写文件时一律走 [`save`]（按块流式写出，峰值只有 JSON
/// 文本 + 64 KB 写缓冲）。本函数只保留给「必须拿到字节流」的场景：插件进程内传输、
/// 单元测试逐字节比对。
pub fn to_bytes(json: &Value, bin: &[u8]) -> Result<Vec<u8>> {
    // 不再 `bin.to_vec()`：输出缓冲已经按总长预留，直接追加原切片即可，
    // 否则 BIN 会同时存在「副本 + 输出」两份全尺寸占用。
    let mut text = serde_json::to_vec(json)?;
    let json_pad = (4 - text.len() % 4) % 4;
    text.extend(std::iter::repeat_n(b' ', json_pad));

    let bin_pad = (4 - bin.len() % 4) % 4;

    let mut total = 12 + 8 + text.len();
    if !bin.is_empty() {
        total += 8 + bin.len() + bin_pad;
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&MAGIC_GLTF.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&text);
    if !bin.is_empty() {
        out.extend_from_slice(&((bin.len() + bin_pad) as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(bin);
        if bin_pad > 0 {
            out.extend_from_slice(&[0u8; 4][..bin_pad]);
        }
    }
    Ok(out)
}

/// 落盘 GLB，**不构造整文件 `Vec`**：JSON 块与小段头直接写出，BIN 块从原缓冲流式拷贝。
///
/// P3-0 ①：`to_bytes` 会为「BIN 副本 + 输出缓冲」各分配一份全尺寸内存，
/// 24 MB 资产每次落盘就多出 48 MB 峰值；本函数把峰值压到「JSON 文本 + 64 KB 写缓冲」。
pub fn save(file: &GlbFile, path: impl AsRef<Path>) -> Result<()> {
    use std::io::Write;
    let mut text = serde_json::to_vec(&file.json)?;
    let json_pad = (4 - text.len() % 4) % 4;
    text.extend(std::iter::repeat_n(b' ', json_pad));

    let bin_len = file.bin.len();
    let bin_pad = (4 - bin_len % 4) % 4;
    let mut total = 12 + 8 + text.len();
    if bin_len > 0 {
        total += 8 + bin_len + bin_pad;
    }

    let mut f = std::io::BufWriter::with_capacity(64 * 1024, std::fs::File::create(path.as_ref())?);
    f.write_all(&MAGIC_GLTF.to_le_bytes())?;
    f.write_all(&2u32.to_le_bytes())?;
    f.write_all(&(total as u32).to_le_bytes())?;
    f.write_all(&(text.len() as u32).to_le_bytes())?;
    f.write_all(&CHUNK_JSON.to_le_bytes())?;
    f.write_all(&text)?;
    if bin_len > 0 {
        f.write_all(&((bin_len + bin_pad) as u32).to_le_bytes())?;
        f.write_all(&CHUNK_BIN.to_le_bytes())?;
        f.write_all(&file.bin)?;
        if bin_pad > 0 {
            f.write_all(&[0u8; 4][..bin_pad])?;
        }
    }
    f.flush()?;
    Ok(())
}

pub(crate) fn node_local(node: &Value) -> Transform {
    if let Some(m) = node.get("matrix").and_then(|v| v.as_array()) {
        if m.len() == 16 {
            let mut arr = [0f32; 16];
            for (i, v) in m.iter().enumerate() {
                arr[i] = v.as_f64().unwrap_or(0.0) as f32;
            }
            let m = Mat4::from_cols_array(&arr);
            let (scale, rot, trans) = m.to_scale_rotation_translation();
            return Transform {
                translation: trans,
                rotation: rot,
                scale,
            };
        }
    }
    let t = node.get("translation").and_then(|v| v.as_array());
    let r = node.get("rotation").and_then(|v| v.as_array());
    let s = node.get("scale").and_then(|v| v.as_array());
    let f = |v: Option<&Vec<Value>>, d: [f32; 3]| -> [f32; 3] {
        match v {
            Some(a) if a.len() == 3 => [
                a[0].as_f64().unwrap_or(d[0] as f64) as f32,
                a[1].as_f64().unwrap_or(d[1] as f64) as f32,
                a[2].as_f64().unwrap_or(d[2] as f64) as f32,
            ],
            _ => d,
        }
    };
    let tt = f(t, [0.0, 0.0, 0.0]);
    let ss = f(s, [1.0, 1.0, 1.0]);
    let rot = match r {
        Some(a) if a.len() == 4 => Quat::from_xyzw(
            a[0].as_f64().unwrap_or(0.0) as f32,
            a[1].as_f64().unwrap_or(0.0) as f32,
            a[2].as_f64().unwrap_or(0.0) as f32,
            a[3].as_f64().unwrap_or(1.0) as f32,
        )
        .normalize(),
        _ => Quat::IDENTITY,
    };
    Transform {
        translation: Vec3::new(tt[0], tt[1], tt[2]),
        rotation: rot,
        scale: Vec3::new(ss[0], ss[1], ss[2]),
    }
}

pub(crate) fn parent_map(nodes: &[Value]) -> Vec<Option<usize>> {
    let mut parent = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(children) = n.get("children").and_then(|c| c.as_array()) {
            for c in children {
                if let Some(ci) = c.as_u64() {
                    if (ci as usize) < nodes.len() {
                        parent[ci as usize] = Some(i);
                    }
                }
            }
        }
    }
    parent
}

pub(crate) fn global_of(nodes: &[Value], parent: &[Option<usize>], index: usize) -> Transform {
    let mut chain = vec![index];
    let mut cur = index;
    while let Some(p) = parent[cur] {
        chain.push(p);
        cur = p;
    }
    let mut g = Transform::IDENTITY;
    for i in chain.iter().rev() {
        g = g.composed(&node_local(&nodes[*i]));
    }
    g
}

/// 在原 GLB 上注入 `face_*` 面部骨骼子树，返回新的 GLB 内容。
///
/// 关键约束：
/// 1. 原有节点索引不变（动画通道按索引寻址，不能重排）；
/// 2. 新节点只追加在尾部，且全部挂在 `head` 之下；
/// 3. `skin.joints` 尾部追加面部节点，`inverseBindMatrices` 重建为 91 个矩阵，
///    前 N 个沿用原文件字节，保证身体蒙皮完全不变。
pub fn inject_face_subtree(file: &GlbFile, rig: &FaceRig) -> Result<GlbFile> {
    let mut json = file.json.clone();
    let mut bin = file.bin.clone();

    let nodes_len = json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    if nodes_len == 0 {
        return Err(Error::Gltf("glb has no nodes".into()));
    }

    let head_name = {
        let skel = &json["skins"][0];
        let _ = skel;
        "head".to_string()
    };

    // ---- 1. 现有节点名 → 索引
    let (mut name_to_node, parent, head_global) = {
        let nodes = json["nodes"].as_array().unwrap().clone();
        let parent = parent_map(&nodes);
        let mut map: HashMap<String, usize> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            if let Some(nm) = n.get("name").and_then(|v| v.as_str()) {
                map.insert(nm.to_string(), i);
            }
        }
        let head_index = *map
            .get(&head_name)
            .ok_or_else(|| Error::Gltf(format!("glb: `{head_name}` node not found")))?;
        let head_global = global_of(&nodes, &parent, head_index);
        (map, parent, head_global)
    };
    let _ = parent;

    // ---- 2. 逐根追加面部骨骼节点（FACE_BONES 本身父先子后）
    let mut world: HashMap<&'static str, Transform> = HashMap::new();
    world.insert("head", head_global);

    let mut new_nodes: Vec<(usize, String)> = Vec::new(); // (node index, bone name)，本函数新建
    let mut reused_nodes: Vec<(usize, String)> = Vec::new(); // 文件里已存在的面部骨（幂等复跑）
    for def in FACE_BONES {
        // 本资产上被剪除的面骨（零覆盖：该资产没有对应几何，如无口腔的 `face_tongue_*`）：
        // 既不新建节点、也不登记进 skin.joints —— 否则"剪了又被注入加回来"。
        if rig.pruned.iter().any(|p| p.eq_ignore_ascii_case(def.name)) {
            continue;
        }
        if let Some(existing) = name_to_node.get(def.name) {
            // 已存在：只登记 world，不当作新建骨。是否要追加进 skin.joints 见下方按
            // `old_joints` 成员判定——重复登记会让 skin.joints 膨胀（91→114）并写出重复 IBM。
            reused_nodes.push((*existing, def.name.to_string()));
            let nodes = json["nodes"].as_array().unwrap().clone();
            let p = parent_map(&nodes);
            world.insert(def.name, global_of(&nodes, &p, *existing));
            continue;
        }
        let parent_world = *world
            .get(def.parent)
            .ok_or_else(|| Error::Gltf(format!("face inject: parent `{}` missing", def.parent)))?;
        let offset_world = def.offset * rig.scale;
        let local_t = parent_world.rotation.inverse() * offset_world;
        let face_world = Transform {
            translation: parent_world.translation + offset_world,
            rotation: parent_world.rotation,
            scale: parent_world.scale,
        };
        world.insert(def.name, face_world);

        let parent_index = *name_to_node.get(def.parent).ok_or_else(|| {
            Error::Gltf(format!("face inject: parent node `{}` missing", def.parent))
        })?;
        let index = json["nodes"].as_array().unwrap().len();
        {
            let nodes = json["nodes"].as_array_mut().unwrap();
            nodes.push(json!({
                "name": def.name,
                "translation": [local_t.x, local_t.y, local_t.z],
            }));
        }
        // 挂到父节点的 children
        {
            let nodes = json["nodes"].as_array_mut().unwrap();
            let parent_node = &mut nodes[parent_index];
            if parent_node.get("children").is_none() {
                parent_node["children"] = json!([]);
            }
            let children = parent_node["children"].as_array_mut().unwrap();
            children.push(json!(index));
        }
        name_to_node.insert(def.name.to_string(), index);
        new_nodes.push((index, def.name.to_string()));
    }

    // ---- 3. skin.joints 追加面部节点 + 重建 IBM
    let skin_index = 0usize;
    let old_joints: Vec<usize> = json["skins"][skin_index]["joints"]
        .as_array()
        .ok_or_else(|| Error::Gltf("skin.joints missing".into()))?
        .iter()
        .filter_map(|v| v.as_u64().map(|x| x as usize))
        .collect();
    let old_ibm_accessor = json["skins"][skin_index]["inverseBindMatrices"]
        .as_u64()
        .map(|x| x as usize);

    let mut ibm: Vec<f32> = match old_ibm_accessor {
        Some(acc) => {
            let (_, data) = file.accessor_f32(acc)?;
            data
        }
        None => Vec::new(),
    };
    if ibm.len() != old_joints.len() * 16 {
        // 文件里没给 IBM 或格式异常：全部按骨架静止姿态重算。
        ibm = vec![0.0; old_joints.len() * 16];
        let nodes = json["nodes"].as_array().unwrap().clone();
        let parent = parent_map(&nodes);
        for (k, node) in old_joints.iter().enumerate() {
            let g = global_of(&nodes, &parent, *node);
            let m =
                Mat4::from_scale_rotation_translation(g.scale, g.rotation, g.translation).inverse();
            ibm[k * 16..k * 16 + 16].copy_from_slice(&m.to_cols_array());
        }
    }

    let mut joints = old_joints.clone();
    // 已存在的面部骨：只有在它还没进过 skin.joints 时才补登（老文件自带 face_* 节点
    // 但没进骨列表的情形），已在列表里就原样保留，避免重复索引 + 重复 IBM。
    for (node, name) in &reused_nodes {
        if joints.contains(node) {
            continue;
        }
        joints.push(*node);
        let g = *world
            .get(name.as_str())
            .ok_or_else(|| Error::Gltf(format!("face inject: no world for `{name}`")))?;
        let m = Mat4::from_scale_rotation_translation(g.scale, g.rotation, g.translation).inverse();
        ibm.extend_from_slice(&m.to_cols_array());
    }
    for (node, name) in &new_nodes {
        joints.push(*node);
        let g = *world
            .get(name.as_str())
            .ok_or_else(|| Error::Gltf(format!("face inject: no world for `{name}`")))?;
        let m = Mat4::from_scale_rotation_translation(g.scale, g.rotation, g.translation).inverse();
        ibm.extend_from_slice(&m.to_cols_array());
    }

    // ---- 4. 新的 bufferView / accessor 追加到 BIN 尾部
    // 幂等复跑（资产本来就装过面骨）时 joints 与 IBM 一模一样：这时**不重写 IBM**。
    // 否则每次重烘都往 BIN 尾部再挂一份 91×64B 的重复矩阵，增量会脱离「只补 morph」的口径。
    let ibm_reused = old_ibm_accessor.is_some() && ibm.len() == old_joints.len() * 16;
    if ibm_reused {
        json["skins"][skin_index]["joints"] = json!(joints);
        json["skins"][skin_index]["skeleton"] = json!(old_joints.first().copied().unwrap_or(0));
    } else {
        let aligned = (bin.len() + 3) & !3;
        bin.resize(aligned, 0);
        for v in &ibm {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let byte_len = ibm.len() * 4;

        let buffer_view_index = json["bufferViews"].as_array().unwrap().len();
        json["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0,
            "byteOffset": aligned,
            "byteLength": byte_len,
        }));
        let accessor_index = json["accessors"].as_array().unwrap().len();
        json["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": buffer_view_index,
            "componentType": 5126,
            "count": ibm.len() / 16,
            "type": "MAT4",
            "extras": { "generator": "neohuman::nh-io glb_write" },
        }));

        json["buffers"][0]["byteLength"] = json!(bin.len());

        json["skins"][skin_index]["joints"] = json!(joints);
        json["skins"][skin_index]["inverseBindMatrices"] = json!(accessor_index);
        json["skins"][skin_index]["skeleton"] = json!(old_joints.first().copied().unwrap_or(0));
    }

    // ---- 5. 记录注入元信息，方便 UE 侧核对
    json["extras"]
        .as_object_mut()
        .map(|_| ())
        .unwrap_or_else(|| json["extras"] = json!({}));
    // 只写本通道的 4 个键，绝不整体替换 `extras.neohuman`：
    // 体型（nh_body_*）、换装（nh_wardrobe）等其它通道的子键必须原样保留。
    crate::extras::set_many(
        &mut json,
        [
            // 面骨总数 = 本次新建 + 文件里原有并复用的；幂等复跑时新建数为 0，
            // 若只记 new_nodes.len() 会把资产上的 23 根面骨写成 0。
            ("face_bones", json!(new_nodes.len() + reused_nodes.len())),
            ("total_joints", json!(joints.len())),
            ("arkit_channels", json!(rig.mapped_channels().len())),
            ("schema", json!("nh-face/1")),
        ],
    );

    Ok(GlbFile {
        json,
        bin,
        version: file.version,
    })
}

/// 把烘焙好的 morph target 注入 GLB 的 mesh.primitives。
///
/// glTF 的 morph target 是「按 primitive 顶点序」的增量数组，而 `MorphTarget` 用的是
/// 整个 `MeshLod` 的全局顶点序；这里按各 primitive 的 `POSITION` 顶点数顺序切段
/// （与 `import` 的拼装顺序一致），因此**不需要重排任何索引**。
///
/// 只写 `POSITION` 增量：法线增量在 UE 导入时由引擎按切线空间重建，
/// 写进 glTF 反而会被重复叠加，导致光照发花。
///
/// # 对既有 morph 的处置：只追加，同名原位刷新
///
/// `bake_morphs` 的常态用法是「在已经烘过 morph 的资产上再烘一次」，因此本函数
/// **不得重建 morph 索引空间**：存量动作包里 drive morph 的动画通道按
/// `morphTargetIndex` 寻址，索引空间（= target 数、顺序）一旦变化，原 weights 动画
/// 就会整体错指。
///
/// 具体规则：
/// 1. 既有 target 的槽位一个不挪，`mesh.weights` / 节点 `weights` 原值原样保留；
/// 2. 同名 target 在原槽位刷新 `POSITION` 增量（重烘参数能生效，索引不变）；
/// 3. 新 target 一律 append 到尾部，`weights` / `targetNames` 也在尾部补；
/// 4. 既有 `path == "weights"` 的动画通道：arity 必须跟着 target 数一起扩
///    （glTF 规定 output 是「帧 × target 数」扁平数组，CUBICSPLINE 为「帧 × 3 ×
///    target 数」）。这里按帧重排到新 arity，既有 target 的采样值逐帧逐值保留、
///    新增 target 补 0；原 output accessor 不就地改写（可能被其他通道共享），
///    改为新写一个 accessor 并只改 `sampler.output` 指针。通道数、`sampler.input`
///    时间轴、`target.node` / `target.path` 全部不动；
/// 5. 无法保证「只追加」的资产（各 primitive 的 target 数不一致、`weights` 或
///    `targetNames` 长度与既有 target 数对不上、weights 通道数据长度与
///    「帧 × target 数」对不上）直接报错，绝不静默重建。
pub fn inject_morph_targets(file: &GlbFile, targets: &[nh_mesh::MorphTarget]) -> Result<GlbFile> {
    inject_morph_targets_scoped(file, targets, None)
}

/// 只往**指定 mesh** 注入形态键（换装后给单件服装补体型键用）。
///
/// targets 的顶点序只需覆盖该 mesh 的全部 primitive，与 `mesh` 内顶点顺序一致；
/// 其余网格的 morph 索引空间、权重、动画通道一律不动。
pub fn inject_morph_targets_for_mesh(
    file: &GlbFile,
    mesh: usize,
    targets: &[nh_mesh::MorphTarget],
) -> Result<GlbFile> {
    let count = file.json["meshes"]
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| Error::Gltf("morph inject: 缺少 meshes".into()))?;
    if mesh >= count {
        return Err(Error::Gltf(format!(
            "morph inject: mesh 索引 {mesh} 越界（共 {count} 个网格）"
        )));
    }
    inject_morph_targets_scoped(file, targets, Some(mesh))
}

/// 单个 mesh 全部 primitive 的顶点合计（morph 注入的顶点口径单位）。
pub fn mesh_vertex_total(file: &GlbFile, mesh: usize) -> Option<usize> {
    let def = file.json["meshes"].as_array()?.get(mesh)?;
    let accessors = file.json["accessors"].as_array()?;
    let mut total = 0usize;
    for prim in def["primitives"].as_array()? {
        let acc = prim["attributes"]["POSITION"].as_u64()? as usize;
        total += accessors.get(acc)?["count"].as_u64()? as usize;
    }
    Some(total)
}

/// 每个 mesh 在「全资产顶点域」中的起始偏移（按 mesh 索引升序累加）。
///
/// 这是**兜底假设**：导入侧 `import::import_mesh` 是按 glTF 节点顺序把同一副 skin 的
/// 多个 mesh 拼成一条 LOD 的，节点顺序与 mesh 索引顺序不保证一致。真正落点由
/// [`inject_morph_targets_for_mesh_from_domain`] 用 delta 的实际非零区间反查，本表只提供候选。
pub fn mesh_vertex_offsets(file: &GlbFile) -> Vec<(usize, usize)> {
    let count = file.json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    let mut out = Vec::with_capacity(count);
    let mut acc = 0usize;
    for m in 0..count {
        out.push((m, acc));
        acc += mesh_vertex_total(file, m).unwrap_or(0);
    }
    out
}

/// 按**全资产顶点域**注入指定 mesh 的形态键：`targets` 的顶点序是整条 LOD（全资产合并后）
/// 的顶点序，本函数按 mesh 顶点口径切段后落到 `mesh` 上。
///
/// 为什么需要它：`bake_shape_keys` / `bake_body_shape_keys` 的输入是导入侧的 `MeshLod`，
/// 而 mote3 这类资产把身体/眼球/牙齿/衣饰拆成 7 个共用 skin 的 mesh 节点，LOD 顶点数是
/// 全资产合计（66114），被注入的 body mesh 只有 15916 —— 直接走
/// [`inject_morph_targets_for_mesh`] 必然报「primitive 顶点合计与 morph 长度不一致」。
///
/// 切段位置**不依赖** mesh 索引顺序：先扫出所有 target 非零 delta 的实际区间，再要求该区间
/// 完整落在某个 mesh 段内。非零 delta 一旦跨 mesh 边界（例如身体键渗到眼球），说明全资产域
/// 与 mesh 顶点口径对不上，直接报错而不是错位注入。
pub fn inject_morph_targets_for_mesh_from_domain(
    file: &GlbFile,
    mesh: usize,
    targets: &[nh_mesh::MorphTarget],
) -> Result<GlbFile> {
    let count = file.json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    if mesh >= count {
        return Err(Error::Gltf(format!(
            "morph inject: mesh 索引 {mesh} 越界（共 {count} 个网格）"
        )));
    }
    let total = mesh_vertex_total(file, mesh)
        .ok_or_else(|| Error::Gltf(format!("morph inject: mesh{mesh} 顶点数读取失败")))?;
    let Some(domain) = targets.first().map(|t| t.len()) else {
        return inject_morph_targets_scoped(file, targets, Some(mesh));
    };
    if domain == total {
        return inject_morph_targets_scoped(file, targets, Some(mesh));
    }
    if domain < total {
        return Err(Error::Gltf(format!(
            "morph inject: morph 长度 {domain} 少于 mesh{mesh} 顶点数 {total}，无法注入"
        )));
    }
    for t in targets {
        if t.len() != domain {
            return Err(Error::Gltf(format!(
                "morph inject: {} 长度 {} 与全资产域 {domain} 不一致",
                t.name,
                t.len()
            )));
        }
    }

    // 非零 delta 的实际落点区间（全零 target 不参与定位）
    let mut lo = usize::MAX;
    let mut hi = 0usize;
    for t in targets {
        for (i, d) in t.deltas.iter().enumerate() {
            if d.position == Vec3::ZERO && d.normal == Vec3::ZERO && d.tangent == Vec3::ZERO {
                continue;
            }
            lo = lo.min(i);
            hi = hi.max(i);
        }
    }
    if lo == usize::MAX {
        // 全零键：顶点口径已对上，按 mesh 域补零，保留 target 名与槽位
        let zero: Vec<nh_mesh::MorphTarget> = targets
            .iter()
            .map(|t| nh_mesh::MorphTarget::new(t.name.clone(), total))
            .collect();
        return inject_morph_targets_scoped(file, &zero, Some(mesh));
    }

    let picked = mesh_vertex_offsets(file)
        .into_iter()
        .find(|(m, off)| *m == mesh && *off <= lo && hi < *off + total);
    let Some((_, offset)) = picked else {
        return Err(Error::Gltf(format!(
            "morph inject: 非零 delta 落在 [{lo}, {hi}]，超出 mesh{mesh}（{total} 顶点）在全资产域中的任何候选段 —— \
             全资产顶点序与 mesh 顶点口径不一致，拒绝错位注入"
        )));
    };
    if offset + total > domain {
        return Err(Error::Gltf(format!(
            "morph inject: 切段 [{offset}, {end}) 越出全资产域 {domain}",
            end = offset + total
        )));
    }

    inject_morph_targets_for_mesh_in_domain(file, mesh, targets, offset)
}

/// 显式给定 `offset` 的版本：`targets` 是全资产顶点域，本函数取
/// `[offset, offset + mesh 顶点数)` 这一段注入 `mesh`。
///
/// 调用方通常从导入侧拿权威偏移（`ImportedAsset::mesh_domain_of`）——那比
/// [`inject_morph_targets_for_mesh_from_domain`] 的「按非零 delta 反查」更可靠：
/// 反查只能保证不越界，显式偏移配合段外全零校验才能证明切段真的对上了。
pub fn inject_morph_targets_for_mesh_in_domain(
    file: &GlbFile,
    mesh: usize,
    targets: &[nh_mesh::MorphTarget],
    offset: usize,
) -> Result<GlbFile> {
    let count = file.json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    if mesh >= count {
        return Err(Error::Gltf(format!(
            "morph inject: mesh 索引 {mesh} 越界（共 {count} 个网格）"
        )));
    }
    let total = mesh_vertex_total(file, mesh)
        .ok_or_else(|| Error::Gltf(format!("morph inject: mesh{mesh} 顶点数读取失败")))?;
    let Some(domain) = targets.first().map(|t| t.len()) else {
        return inject_morph_targets_scoped(file, targets, Some(mesh));
    };
    if domain == total && offset == 0 {
        return inject_morph_targets_scoped(file, targets, Some(mesh));
    }
    for t in targets {
        if t.len() != domain {
            return Err(Error::Gltf(format!(
                "morph inject: {} 长度 {} 与全资产域 {domain} 不一致",
                t.name,
                t.len()
            )));
        }
    }
    if offset + total > domain {
        return Err(Error::Gltf(format!(
            "morph inject: 切段 [{offset}, {end}) 越出全资产域 {domain}",
            end = offset + total
        )));
    }

    // 段外必须全零：任何落在 `[offset, offset+total)` 之外的增量都意味着这段不属于本 mesh，
    // 一旦放任就变成「错位注入」——顶点被按别人的位移拉动，比直接报错难查得多。
    let mut leaked = 0usize;
    let mut first_leak: Option<(String, usize)> = None;
    for t in targets {
        for (i, d) in t.deltas.iter().enumerate() {
            if i >= offset && i < offset + total {
                continue;
            }
            if d.position == Vec3::ZERO && d.normal == Vec3::ZERO && d.tangent == Vec3::ZERO {
                continue;
            }
            leaked += 1;
            if first_leak.is_none() {
                first_leak = Some((t.name.clone(), i));
            }
        }
    }
    if leaked > 0 {
        let (name, idx) = first_leak.unwrap_or_default();
        return Err(Error::Gltf(format!(
            "morph inject: 切段 [{offset}, {end}) 之外仍有 {leaked} 个非零 delta（首个：{name} @ {idx}） —— \
             mesh{mesh} 的顶点域起点给错了，拒绝错位注入",
            end = offset + total
        )));
    }

    let sliced: Vec<nh_mesh::MorphTarget> = targets
        .iter()
        .map(|t| nh_mesh::MorphTarget {
            name: t.name.clone(),
            deltas: t.deltas[offset..offset + total].to_vec(),
        })
        .collect();
    inject_morph_targets_scoped(file, &sliced, Some(mesh))
}

/// 把导入侧权威顶点域里的 morph 位移**原地写回**已有 target 访问器。
///
/// 只覆盖 `indices` 指定的 target（按名字挑出来的几条），不增删 accessor、不改文件大小，
/// 所以调用方可以在导出末尾放心调用。顶点域布局 `domain` 来自 `nh_io::import_path`
/// 的 `mesh_domain`（mesh 下标 / 全资产偏移 / 顶点数），与导入时同一份顺序。
pub fn write_morph_target_positions_in_place(
    file: &mut GlbFile,
    targets: &[nh_mesh::MorphTarget],
    indices: &[usize],
    domain: &[(usize, usize, usize)],
) -> Result<usize> {
    let accessors = file
        .json
        .get("accessors")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let buffer_views = file
        .json
        .get("bufferViews")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let meshes = file
        .json
        .get("meshes")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let bin = &mut file.bin;
    let mut written = 0usize;
    for (mesh_index, offset, count) in domain {
        let Some(mesh) = meshes.get(*mesh_index) else {
            continue;
        };
        let Some(prims) = mesh["primitives"].as_array() else {
            continue;
        };
        let mut cursor = *offset;
        for prim in prims {
            let Some(position) = prim["attributes"]["POSITION"].as_u64() else {
                continue;
            };
            let vertex_count = accessors
                .get(position as usize)
                .and_then(|accessor| accessor["count"].as_u64())
                .unwrap_or(0) as usize;
            let Some(prim_targets) = prim["targets"].as_array() else {
                cursor += vertex_count;
                continue;
            };
            for &target_index in indices {
                let Some(target) = targets.get(target_index) else {
                    continue;
                };
                if target.deltas.len() < cursor + vertex_count {
                    continue;
                }
                let Some(accessor_index) = prim_targets
                    .get(target_index)
                    .and_then(|target| target["POSITION"].as_u64())
                else {
                    continue;
                };
                let accessor = &accessors[accessor_index as usize];
                if accessor["type"].as_str() != Some("VEC3")
                    || accessor["componentType"].as_u64() != Some(5126)
                    || accessor.get("sparse").is_some()
                {
                    continue;
                }
                let Some(buffer_view) = accessor["bufferView"].as_u64() else {
                    continue;
                };
                let view = &buffer_views[buffer_view as usize];
                let base = view
                    .get("byteOffset")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0) as usize
                    + accessor
                        .get("byteOffset")
                        .and_then(|value| value.as_u64())
                        .unwrap_or(0) as usize;
                let stride = view
                    .get("byteStride")
                    .and_then(|value| value.as_u64())
                    .map(|value| value as usize)
                    .unwrap_or(12);
                for i in 0..vertex_count {
                    let position = target.deltas[cursor + i].position;
                    let at = base + i * stride;
                    if at + 12 > bin.len() {
                        continue;
                    }
                    bin[at..at + 4].copy_from_slice(&position.x.to_le_bytes());
                    bin[at + 4..at + 8].copy_from_slice(&position.y.to_le_bytes());
                    bin[at + 8..at + 12].copy_from_slice(&position.z.to_le_bytes());
                }
                written += 1;
            }
            cursor += vertex_count;
        }
        if cursor != offset + count {
            return Err(Error::Gltf(format!(
                "morph 写回：mesh {mesh_index} 顶点域对不上（期望 {}，实际 {}）",
                offset + count,
                cursor
            )));
        }
    }
    Ok(written)
}

/// 按导入侧权威顶点域布局（`ImportedAsset::mesh_domain`），把**全资产域**的 morph 增量
/// 分段注入到每一个源 mesh。
///
/// 为什么要分段注入而不是只注入 body：glTF 的 morph 是 per-mesh 的，而
/// `bake_shape_keys` / `bake_body_shape_keys` 在导入侧合并后的 LOD 上烘焙，
/// 顶点序是**全资产域**（mote3 = body/daizi/duanku/eye_l/eye_r/牙齿×2 共 66114）。
/// 捏脸键（`shape_*`）确实全落在 body 段，但体型键（`nh_body_*`）会合法地渗进
/// 服装 / 眼球 / 牙齿段——腿长要拉裤脚、头身比要带走眼球——所以「只注 body + 段外必须全零」
/// 在多 mesh 资产上必然报错，正确做法是每个 mesh 各拿自己那段。
///
/// `domain` 必须无缝覆盖 `[0, targets[0].len())`，且每段长度等于该 mesh 的顶点合计。
/// 某 mesh 段内全零的 target 默认跳过（全量键 × 66k 顶点会烘出上百 MB）；
/// 资产若带 `path == "weights"` 的动画通道则退化为不跳过——同一 arity 的重采样
/// 要求所有 mesh 持有同一套键，否则索引空间互相打架。
pub fn inject_morph_targets_by_mesh_domain(
    file: &GlbFile,
    targets: &[nh_mesh::MorphTarget],
    domain: &[(usize, usize, usize)],
) -> Result<GlbFile> {
    if targets.is_empty() {
        return Ok(GlbFile {
            json: file.json.clone(),
            bin: file.bin.clone(),
            version: file.version,
        });
    }
    let expect = targets[0].len();
    for t in targets {
        if t.len() != expect {
            return Err(Error::Gltf(format!(
                "morph inject: {} 长度 {} 与全资产域 {expect} 不一致",
                t.name,
                t.len()
            )));
        }
    }
    if domain.is_empty() {
        return Err(Error::Gltf(
            "morph inject: 顶点域布局为空，无法分段注入".into(),
        ));
    }

    // ---- 1. 布局必须无缝覆盖 [0, expect)
    let mut layout: Vec<(usize, usize, usize)> = domain.to_vec();
    layout.sort_by_key(|(_, start, _)| *start);
    let mut cursor = 0usize;
    for (mesh, start, count) in &layout {
        if *start != cursor {
            return Err(Error::Gltf(format!(
                "morph inject: 顶点域布局在 mesh{mesh} 处断裂（期望起于 {cursor}，实际 {start}）"
            )));
        }
        cursor += count;
    }
    if cursor != expect {
        return Err(Error::Gltf(format!(
            "morph inject: 顶点域布局合计 {cursor} 与全资产域 {expect} 不一致"
        )));
    }

    // ---- 2. 每段的顶点口径必须与布局对上，否则切段就是错位注入
    for (mesh, _, count) in &layout {
        let total = mesh_vertex_total(file, *mesh)
            .ok_or_else(|| Error::Gltf(format!("morph inject: mesh{mesh} 顶点数读取失败")))?;
        if total != *count {
            return Err(Error::Gltf(format!(
                "morph inject: mesh{mesh} 顶点数 {total} 与顶点域布局 {count} 不一致"
            )));
        }
    }

    // ---- 3. 逐 mesh 切段注入
    let keep_all = has_weights_animation(file);
    let mut out = GlbFile {
        json: file.json.clone(),
        bin: file.bin.clone(),
        version: file.version,
    };
    for (mesh, start, count) in layout {
        let end = start + count;
        let sliced: Vec<nh_mesh::MorphTarget> = targets
            .iter()
            .filter(|t| {
                keep_all
                    || t.deltas[start..end].iter().any(|d| {
                        d.position != Vec3::ZERO
                            || d.normal != Vec3::ZERO
                            || d.tangent != Vec3::ZERO
                    })
            })
            .map(|t| nh_mesh::MorphTarget {
                name: t.name.clone(),
                deltas: t.deltas[start..end].to_vec(),
            })
            .collect();
        if sliced.is_empty() {
            continue;
        }
        out = inject_morph_targets_scoped(&out, &sliced, Some(mesh))?;
    }
    Ok(out)
}

/// 资产是否带 `path == "weights"` 的动画通道（morph 权重轨）。
fn has_weights_animation(file: &GlbFile) -> bool {
    file.json["animations"]
        .as_array()
        .map(|list| {
            list.iter().any(|a| {
                a["channels"].as_array().is_some_and(|ch| {
                    ch.iter()
                        .any(|c| c["target"]["path"].as_str() == Some("weights"))
                })
            })
        })
        .unwrap_or(false)
}

fn inject_morph_targets_scoped(
    file: &GlbFile,
    targets: &[nh_mesh::MorphTarget],
    only: Option<usize>,
) -> Result<GlbFile> {
    let mut json = file.json.clone();
    let mut bin = file.bin.clone();
    if targets.is_empty() {
        return Ok(GlbFile {
            json,
            bin,
            version: file.version,
        });
    }

    // ---- 1. 每个 primitive 的顶点数（决定 morph 增量如何切段）
    let mut prims: Vec<(usize, usize, usize)> = Vec::new(); // (mesh, prim, vertex_count)
    let mut total = 0usize;
    let meshes = json["meshes"]
        .as_array()
        .ok_or_else(|| Error::Gltf("morph inject: 缺少 meshes".into()))?
        .clone();
    for (mi, mesh) in meshes.iter().enumerate() {
        if only.is_some_and(|o| o != mi) {
            continue;
        }
        for (pi, prim) in mesh["primitives"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let acc = prim["attributes"]["POSITION"].as_u64().ok_or_else(|| {
                Error::Gltf(format!("morph inject: mesh{mi} prim{pi} 无 POSITION"))
            })? as usize;
            let count = json["accessors"][acc]["count"]
                .as_u64()
                .ok_or_else(|| Error::Gltf("morph inject: accessor 缺 count".into()))?
                as usize;
            prims.push((mi, pi, count));
            total += count;
        }
    }
    let expect = targets[0].len();
    if total != expect {
        return Err(Error::Gltf(format!(
            "morph inject: primitive 顶点合计 {total} 与 morph 长度 {expect} 不一致"
        )));
    }

    for t in targets {
        if t.len() != expect {
            return Err(Error::Gltf(format!(
                "morph inject: {} 长度 {} 与顶点数 {expect} 不一致",
                t.name,
                t.len()
            )));
        }
    }

    // ---- 2. 摸清每个 mesh 既有的 morph 索引空间（原槽位不动，只追加新名）
    let mesh_count = meshes.len();
    let mut old_counts = vec![0usize; mesh_count];
    let mut mesh_totals = vec![0usize; mesh_count];
    let mut existing_names: Vec<Vec<String>> = vec![Vec::new(); mesh_count];
    // refresh[mi][slot] = Some(targets 下标) 表示该原槽位要原位刷新增量
    let mut refresh: Vec<Vec<Option<usize>>> = vec![Vec::new(); mesh_count];
    // append[mi] = 需要追加到尾部的新 target 下标（保持入参顺序）
    let mut append: Vec<Vec<usize>> = vec![Vec::new(); mesh_count];

    for mi in 0..mesh_count {
        if only.is_some_and(|o| o != mi) {
            continue;
        }
        let prim_list = meshes[mi]["primitives"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if prim_list.is_empty() {
            // 无 primitive 的网格不参与 morph 注入，也不写 extras（避免污染无关网格）
            continue;
        }
        let counts: Vec<usize> = prim_list
            .iter()
            .map(|p| p["targets"].as_array().map(|a| a.len()).unwrap_or(0))
            .collect();
        let old = counts.first().copied().unwrap_or(0);
        if counts.iter().any(|c| *c != old) {
            return Err(Error::Gltf(format!(
                "morph inject: mesh{mi} 各 primitive 的 target 数不一致（{counts:?}），无法保证只追加 morph 索引空间"
            )));
        }
        if let Some(w) = json["meshes"][mi].get("weights").and_then(|w| w.as_array()) {
            if w.len() != old {
                return Err(Error::Gltf(format!(
                    "morph inject: mesh{mi} weights 数 {} 与既有 target 数 {old} 不一致，拒绝重建索引空间",
                    w.len()
                )));
            }
        }
        let names: Vec<String> = json["meshes"][mi]["extras"]["targetNames"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        if !names.is_empty() && names.len() != old {
            return Err(Error::Gltf(format!(
                "morph inject: mesh{mi} targetNames 数 {} 与既有 target 数 {old} 不一致，拒绝重建索引空间",
                names.len()
            )));
        }
        // 有 target 但没名表：用引擎侧缺省名占位，保证新名只能落在尾部
        let names: Vec<String> = if names.is_empty() {
            (0..old).map(|i| format!("MorphTarget_{i}")).collect()
        } else {
            names
        };

        let mut slots: Vec<Option<usize>> = vec![None; old];
        let mut tail: Vec<usize> = Vec::new();
        for (ti, t) in targets.iter().enumerate() {
            match names.iter().position(|n| *n == t.name) {
                // 同名：原位刷新，不新增槽位
                Some(slot) if slots[slot].is_none() => slots[slot] = Some(ti),
                // 同名但本批里重复出现：只认第一个，避免同批写出两条同名通道
                Some(_) => {}
                None => {
                    if !tail.iter().any(|k| targets[*k].name == t.name) {
                        tail.push(ti);
                    }
                }
            }
        }

        old_counts[mi] = old;
        mesh_totals[mi] = old + tail.len();
        existing_names[mi] = names;
        refresh[mi] = slots;
        append[mi] = tail;
    }

    // ---- 3. 逐 primitive 写增量：原槽位原位刷新，新槽位追加在尾部
    // 原位刷新的前提是「该 target 的 POSITION accessor 独占一个 bufferView」。
    // 先扫一遍 accessor → bufferView 的复用关系，被多个 accessor 指到的 bufferView 不能覆写。
    let mut shared_views: HashSet<usize> = HashSet::new();
    {
        let mut seen: HashSet<usize> = HashSet::new();
        if let Some(accs) = json["accessors"].as_array() {
            for a in accs {
                if let Some(bv) = a["bufferView"].as_u64() {
                    if !seen.insert(bv as usize) {
                        shared_views.insert(bv as usize);
                    }
                }
            }
        }
    }
    let mut cursor = 0usize;
    for (mi, pi, count) in prims {
        let old = old_counts[mi];
        let mut slots: Vec<Value> = json["meshes"][mi]["primitives"][pi]["targets"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        debug_assert_eq!(slots.len(), old);

        for (slot, source) in refresh[mi].iter().enumerate() {
            let Some(ti) = *source else { continue };
            let t = &targets[ti];
            // 只换 POSITION 增量；原 target 上其它通道（法线/切线增量）原样保留
            let mut obj = slots[slot].as_object().cloned().unwrap_or_default();
            // 已有槽位：字节数对得上就**原地覆写**（不新增 bufferView / accessor / BIN 字节），
            // 否则退回追加路径，避免把 24 MB 资产按「全量重写 72 个 target」烘成 44 MB。
            if let Some(acc) = obj.get("POSITION").and_then(|v| v.as_u64()) {
                if refresh_vec3_in_place(
                    &mut json,
                    bin.as_mut_slice(),
                    &shared_views,
                    acc as usize,
                    t.deltas[cursor..cursor + count].iter().map(|d| d.position),
                ) {
                    slots[slot] = Value::Object(obj);
                    continue;
                }
            }
            let acc = push_vec3_accessor(
                &mut json,
                &mut bin,
                t.deltas[cursor..cursor + count].iter().map(|d| d.position),
            )?;
            obj.insert("POSITION".to_string(), json!(acc));
            slots[slot] = Value::Object(obj);
        }
        for ti in append[mi].clone() {
            let t = &targets[ti];
            let acc = push_vec3_accessor(
                &mut json,
                &mut bin,
                t.deltas[cursor..cursor + count].iter().map(|d| d.position),
            )?;
            slots.push(json!({ "POSITION": acc }));
        }

        json["meshes"][mi]["primitives"][pi]["targets"] = json!(slots);
        cursor += count;
    }

    // ---- 4. 权重与名表：原值保留，只在尾部补 0 / 补名
    for mi in 0..mesh_count {
        if mesh_totals[mi] == 0 {
            continue;
        }
        let old = old_counts[mi];
        let total = mesh_totals[mi];
        let mut weights: Vec<f32> = json["meshes"][mi]
            .get("weights")
            .and_then(|w| w.as_array())
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
            .unwrap_or_else(|| vec![0.0; old]);
        // 新增 target 的默认权重为 0：导入 UE 后仍是中性 pose，不会一进引擎就五官错位
        weights.resize(total, 0.0);
        json["meshes"][mi]["weights"] = json!(weights);

        let mut names = existing_names[mi].clone();
        for ti in append[mi].clone() {
            names.push(targets[ti].name.clone());
        }
        if json["meshes"][mi].get("extras").is_none() {
            json["meshes"][mi]["extras"] = json!({});
        }
        json["meshes"][mi]["extras"]["targetNames"] = json!(names);
    }

    // ---- 5. 引用该 mesh 的节点权重：既有的原值保留、尾部补 0；缺省时不强行写 0
    // （节点级 weights 会覆盖 mesh 级默认值，凭空写 0 会把已交付资产的开箱脸型抹掉）
    if let Some(nodes) = json["nodes"].as_array().cloned() {
        for (ni, node) in nodes.iter().enumerate() {
            let Some(mi) = node["mesh"].as_u64().map(|m| m as usize) else {
                continue;
            };
            let Some(&total) = mesh_totals.get(mi) else {
                continue;
            };
            if total == 0 {
                continue;
            }
            match node.get("weights").and_then(|w| w.as_array()) {
                Some(w) => {
                    if w.len() != old_counts[mi] {
                        return Err(Error::Gltf(format!(
                            "morph inject: node{ni} weights 数 {} 与 mesh{mi} 既有 target 数 {} 不一致，拒绝重建索引空间",
                            w.len(),
                            old_counts[mi]
                        )));
                    }
                    let mut v: Vec<f32> =
                        w.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
                    v.resize(total, 0.0);
                    json["nodes"][ni]["weights"] = json!(v);
                }
                None => {
                    if old_counts[mi] == 0 {
                        json["nodes"][ni]["weights"] = json!(vec![0.0f32; total]);
                    }
                }
            }
        }
    }

    // ---- 5c. weights 动画通道：arity 必须跟着 target 数一起扩，否则导入端判 arity 不匹配
    // glTF 规定 `path == "weights"` 的 output 是「帧 × target 数」扁平数组
    // （CUBICSPLINE 为「帧 × 3 × target 数」）。追加 target 后不扩 arity，
    // UE 侧会判 arity 不匹配，要么丢通道要么整段表情动画失效。
    // 做法：按帧重排到新 arity，既有 target 的采样值逐帧逐值保留、新增 target 补 0；
    // 原 output accessor 不就地改写（可能被其他通道共享），改为新写一个并只改 sampler.output 指针。
    let node_mesh: Vec<Option<usize>> = json["nodes"]
        .as_array()
        .map(|ns| {
            ns.iter()
                .map(|n| n["mesh"].as_u64().map(|m| m as usize))
                .collect()
        })
        .unwrap_or_default();
    if let Some(anims) = json["animations"].as_array().cloned() {
        for (ai, anim) in anims.iter().enumerate() {
            let Some(channels) = anim["channels"].as_array().cloned() else {
                continue;
            };
            let mut patched: Vec<usize> = Vec::new();
            for ch in &channels {
                if ch["target"]["path"].as_str() != Some("weights") {
                    continue;
                }
                let Some(ni) = ch["target"]["node"].as_u64().map(|v| v as usize) else {
                    continue;
                };
                let Some(Some(mi)) = node_mesh.get(ni) else {
                    continue;
                };
                let (old, total) = (old_counts[*mi], mesh_totals[*mi]);
                if total == old {
                    continue;
                }
                let Some(si) = ch["sampler"].as_u64().map(|v| v as usize) else {
                    continue;
                };
                if patched.contains(&si) {
                    continue;
                }
                patched.push(si);

                let sampler = &anim["samplers"][si];
                let in_idx = sampler["input"]
                    .as_u64()
                    .ok_or_else(|| Error::Gltf("weights 通道缺 sampler.input".into()))?
                    as usize;
                let out_idx = sampler["output"]
                    .as_u64()
                    .ok_or_else(|| Error::Gltf("weights 通道缺 sampler.output".into()))?
                    as usize;
                let frames = file.json["accessors"][in_idx]["count"]
                    .as_u64()
                    .ok_or_else(|| Error::Gltf("weights 通道 input 缺 count".into()))?
                    as usize;
                let mult = if sampler["interpolation"].as_str() == Some("CUBICSPLINE") {
                    3
                } else {
                    1
                };
                let old_data = read_scalar_f32(&file.json, &file.bin, out_idx)?;
                if old_data.len() != frames * mult * old {
                    return Err(Error::Gltf(format!(
                        "morph inject: 动画 {ai} 的 weights 输出 {} 个值与 {} 帧 × {mult} × {old} target 不匹配，拒绝猜测重排",
                        old_data.len(),
                        frames
                    )));
                }
                let mut new_data: Vec<f32> = Vec::with_capacity(frames * mult * total);
                for f in 0..frames {
                    for e in 0..mult {
                        let base = (f * mult + e) * old;
                        new_data.extend_from_slice(&old_data[base..base + old]);
                        new_data.extend(std::iter::repeat_n(0.0, total - old));
                    }
                }
                let new_idx = push_scalar_accessor(&mut json, &mut bin, &new_data)?;
                json["animations"][ai]["samplers"][si]["output"] = json!(new_idx);
            }
        }
    }

    // ---- 6. 元信息 + 通道名（UE 侧靠这个对齐 ARKit 曲线命名）
    // 以「第一个带 morph 的 mesh」为准（惯例单 mesh），口径与 mesh.extras.targetNames 完全一致
    json["extras"]
        .as_object_mut()
        .map(|_| ())
        .unwrap_or_else(|| json["extras"] = json!({}));
    let primary = (0..mesh_count).find(|&mi| mesh_totals[mi] > 0);
    let (total_targets, final_names): (usize, Vec<String>) = match primary {
        Some(mi) => {
            let mut names = existing_names[mi].clone();
            for ti in append[mi].clone() {
                names.push(targets[ti].name.clone());
            }
            (mesh_totals[mi], names)
        }
        None => (
            targets.len(),
            targets.iter().map(|t| t.name.clone()).collect(),
        ),
    };
    // 只写本通道的 3 个键，走 extras 统一读-改-写入口，
    // 保证 face_shape / body_shape / wardrobe 等其它通道的子键原样保留。
    crate::extras::set_many(
        &mut json,
        [
            ("morph_targets", json!(total_targets)),
            ("morph_names", json!(final_names)),
            ("morph_schema", json!("nh-morph/1")),
        ],
    );

    Ok(GlbFile {
        json,
        bin,
        version: file.version,
    })
}

/// 原位覆写一个既有 VEC3 morph 增量 accessor，**不新增** bufferView / accessor / BIN 字节。
///
/// 只在「独占 bufferView + byteOffset 为 0 + 长度恰为 count×12 + 无 stride/sparse」时接管；
/// 任一条件不满足就返回 false，由调用方退回追加路径（正确性优先，避免踩到共享视图）。
fn refresh_vec3_in_place(
    json: &mut Value,
    bin: &mut [u8],
    shared_views: &HashSet<usize>,
    acc_index: usize,
    values: impl Iterator<Item = Vec3>,
) -> bool {
    let Some(acc) = json["accessors"].get(acc_index).cloned() else {
        return false;
    };
    if acc["componentType"].as_u64() != Some(5126) || acc["type"].as_str() != Some("VEC3") {
        return false;
    }
    if acc.get("sparse").is_some() {
        return false;
    }
    let (Some(count), Some(bv_index)) = (
        acc["count"].as_u64().map(|v| v as usize),
        acc["bufferView"].as_u64().map(|v| v as usize),
    ) else {
        return false;
    };
    if shared_views.contains(&bv_index) {
        return false;
    }
    let Some(bv) = json["bufferViews"].get(bv_index) else {
        return false;
    };
    if bv.get("byteStride").is_some() {
        return false;
    }
    let acc_off = acc["byteOffset"].as_u64().unwrap_or(0) as usize;
    let bv_off = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
    let need = count * 12;
    if acc_off != 0 || bv["byteLength"].as_u64().map(|v| v as usize) != Some(need) {
        return false;
    }
    let Some(end) = bv_off.checked_add(need) else {
        return false;
    };
    if end > bin.len() {
        return false;
    }

    // 先把增量收齐再落字节：数量对不上时不能留下写了一半的脏数据。
    let vals: Vec<Vec3> = values.collect();
    if vals.len() != count {
        return false;
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for (i, v) in vals.iter().enumerate() {
        let o = bv_off + i * 12;
        bin[o..o + 4].copy_from_slice(&v.x.to_le_bytes());
        bin[o + 4..o + 8].copy_from_slice(&v.y.to_le_bytes());
        bin[o + 8..o + 12].copy_from_slice(&v.z.to_le_bytes());
        min = min.min(*v);
        max = max.max(*v);
    }
    // min/max 是 glTF 对 POSITION 类 accessor 的硬要求，覆写字节后必须同步，
    // 否则 UE / 校验器会读到与新数据不符的包围盒。
    json["accessors"][acc_index]["min"] = json!([min.x, min.y, min.z]);
    json["accessors"][acc_index]["max"] = json!([max.x, max.y, max.z]);
    true
}

/// 追加一个 VEC3 float accessor（带 min/max，glTF 对 POSITION 类 accessor 的硬要求）。
pub(crate) fn push_vec3_accessor(
    json: &mut Value,
    bin: &mut Vec<u8>,
    values: impl Iterator<Item = Vec3>,
) -> Result<usize> {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut count = 0usize;
    for v in values {
        bin.extend_from_slice(&v.x.to_le_bytes());
        bin.extend_from_slice(&v.y.to_le_bytes());
        bin.extend_from_slice(&v.z.to_le_bytes());
        min = min.min(v);
        max = max.max(v);
        count += 1;
    }
    let byte_len = count * 12;
    let views = json["bufferViews"].as_array().unwrap().len();
    json["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": byte_len,
        "target": 34962,
    }));
    let index = json["accessors"].as_array().unwrap().len();
    json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": views,
        "componentType": 5126,
        "count": count,
        "type": "VEC3",
        "min": [min.x, min.y, min.z],
        "max": [max.x, max.y, max.z],
        "extras": { "generator": "neohuman::nh-io glb_write" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    Ok(index)
}

/// 追加一个 VEC2 float accessor（供 UV 通道使用；glTF 不要求 UV 带 min/max）。
pub(crate) fn push_vec2_accessor(
    json: &mut Value,
    bin: &mut Vec<u8>,
    values: &[[f32; 2]],
) -> Result<usize> {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for [u, v] in values {
        bin.extend_from_slice(&u.to_le_bytes());
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let byte_len = values.len() * 8;
    let views = json["bufferViews"].as_array().unwrap().len();
    json["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": byte_len,
        "target": 34962,
    }));
    let index = json["accessors"].as_array().unwrap().len();
    json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": views,
        "componentType": 5126,
        "count": values.len(),
        "type": "VEC2",
        "extras": { "generator": "neohuman::nh-io glb_write" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    Ok(index)
}

/// 产物里是否已经有细节独立 UV（任一 primitive 带 `TEXCOORD_1` 即为真）。
///
/// 判据是「属性表里有这一路」而不是「有数据」：注入是原子的，只要写进去就必须
/// 逐 primitive 全写，半套 UV 比没有更糟（宿主会按有 UV 去采样）。
pub fn glb_has_detail_uv(file: &GlbFile) -> bool {
    file.json["meshes"]
        .as_array()
        .map(|meshes| {
            meshes.iter().any(|m| {
                m["primitives"]
                    .as_array()
                    .map(|prims| {
                        prims
                            .iter()
                            .any(|p| p["attributes"].get(crate::DETAIL_UV_SET).is_some())
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// `front_planar_v1` 的单点求值：把模型空间点投影成 `TEXCOORD_1`。
///
/// 单独抽出来是为了「预览与产物同一套坐标」：studio 的细节着色通道要在**不导出**的
/// 前提下画出贴花，如果它自己另写一份投影，预览里痣落在左脸、产物里落在右脸这种事
/// 迟早会发生。`min`/`span` 是全模型 X/Y 包围盒（跨 mesh 统一，宿主可共用一张贴图）。
///
/// 量化到 1e-5：与 `uv_hash` 的 1e-4 量化同量级，避免浮点噪声让「同一份几何两次注入」
/// 算出不同指纹。
pub fn front_planar_uv(p: Vec3, min: Vec2, span: Vec2) -> [f32; 2] {
    let u = ((p.x - min.x) / span.x.max(1e-6)).clamp(0.0, 1.0);
    let v = ((p.y - min.y) / span.y.max(1e-6)).clamp(0.0, 1.0);
    [
        (u * 100_000.0).round() / 100_000.0,
        (v * 100_000.0).round() / 100_000.0,
    ]
}

/// `front_planar_v1` 的 UV 域：**全模型** POSITION 的 X/Y 包围盒（跨 mesh 统一，宿主可共用一张贴图）。
///
/// 这是「预览与产物同一套坐标」的唯一出处：[`inject_detail_uv`] 用它落 `TEXCOORD_1`，
/// studio 的细节着色通道也用它算每顶点 UV。两边各求一份包围盒没有意义 —— 只要有一侧
/// 换了取域口径（比如只取某个 mesh、或先蒙皮再取包围盒），同一张贴图在两处就会被
/// 映射到不同位置，而这种错位在出图上表现为「痣挪了几毫米」，很难被发现。
///
/// 已带 `TEXCOORD_1` 的 primitive 不参与（它的 UV 早已定死，不属于本次注入）；
/// 全部 primitive 都带了就返回 `None` —— 没有需要注入的几何，也就没有域。
pub fn detail_uv_domain(file: &GlbFile) -> Result<Option<(Vec2, Vec2)>> {
    let json = &file.json;
    let mesh_count = json["meshes"].as_array().map_or(0, Vec::len);
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for mi in 0..mesh_count {
        let prims = json["meshes"][mi]["primitives"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (pi, prim) in prims.iter().enumerate() {
            if prim["attributes"].get(crate::DETAIL_UV_SET).is_some() {
                continue;
            }
            let pos = prim["attributes"]["POSITION"].as_u64().ok_or_else(|| {
                Error::Gltf(format!(
                    "detail_uv_domain: mesh[{mi}].primitive[{pi}] 没有 POSITION，无法生成细节 UV"
                ))
            })?;
            for p in read_vec3_accessor(json, &file.bin, pos as usize)? {
                min_x = min_x.min(p.x);
                max_x = max_x.max(p.x);
                min_y = min_y.min(p.y);
                max_y = max_y.max(p.y);
            }
        }
    }
    if !min_x.is_finite() || !min_y.is_finite() {
        return Ok(None);
    }
    let span = Vec2::new((max_x - min_x).max(1e-6), (max_y - min_y).max(1e-6));
    Ok(Some((Vec2::new(min_x, min_y), span)))
}

/// 给产物注入**细节独立 UV**（`TEXCOORD_1`），供面纹 / 纹身的贴花空间使用。
///
/// 为什么必须有独立一路：基线资产只有 `TEXCOORD_0`，且 94.7% 的 UV 格在左右镜像部位
/// 复用（见 `p1-detail-layer-plan.md` §1.3）。在原 UV 上贴图，左脸有痣右脸必有；
/// 手臂纹身会镜像到另一条手臂。这不是精度问题，是拓扑事实，只能在 CPU 侧另开一路。
///
/// 生成算法（`DETAIL_UV_GENERATOR = front_planar_v1`）：全模型 POSITION 的
/// X/Y 包围盒 → 归一化到 `[0,1]²` 的**正向平面投影**。选它而不是柱面展开，是因为
/// ① 平面投影对左右两侧的 x 天然不同值，镜像部位不会串色（本需求的关键）；
/// ② 结果与顶点数、索引、形态键完全无关，纯函数、可复现、可哈希。
/// 已知局限（写进契约由宿主判断）：背面与侧面会被压缩，贴花在这些区域有拉伸；
/// 换算法时只改 `generator` 标识，指纹自然变化，不冒充同源。
///
/// 已存在 `TEXCOORD_1` 的 primitive 直接复用，不重复追加（幂等）。
pub fn inject_detail_uv(file: &GlbFile) -> Result<GlbFile> {
    let mut out = file.clone();
    let mesh_count = out.json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    if mesh_count == 0 {
        return Err(Error::Gltf("inject_detail_uv: 资产没有 mesh".into()));
    }

    // ---- 1. 域：全模型 POSITION 的 X/Y 包围盒，与 studio 预览走同一个入口
    //
    // 域只在这里求一次，且与 [`detail_uv_domain`] 共用实现：预览与产物各写一份包围盒，
    // 迟早出现「预览里痣在左、产物里在右」这种没法靠肉眼发现的分叉。
    let Some((uv_min, uv_span)) = detail_uv_domain(&out)? else {
        // 每个 primitive 都已带 `TEXCOORD_1`：没有要注入的几何，域也就不存在。
        // 直接原样返回（幂等），不重算一遍没人用的包围盒。
        return Ok(out);
    };

    // ---- 2. 逐 primitive 落 TEXCOORD_1
    for mi in 0..mesh_count {
        let prim_count = out.json["meshes"][mi]["primitives"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        for pi in 0..prim_count {
            if out.json["meshes"][mi]["primitives"][pi]["attributes"]
                .get(crate::DETAIL_UV_SET)
                .is_some()
            {
                continue;
            }
            let pos = out.json["meshes"][mi]["primitives"][pi]["attributes"]["POSITION"]
                .as_u64()
                .ok_or_else(|| {
                    Error::Gltf(format!(
                        "inject_detail_uv: mesh[{mi}].primitive[{pi}] 没有 POSITION，无法生成细节 UV"
                    ))
                })?;
            let pts = read_vec3_accessor(&out.json, &out.bin, pos as usize)?;
            let uvs: Vec<[f32; 2]> = pts
                .iter()
                .map(|p| front_planar_uv(*p, uv_min, uv_span))
                .collect();
            let acc = push_vec2_accessor(&mut out.json, &mut out.bin, &uvs)?;
            out.json["meshes"][mi]["primitives"][pi]["attributes"]["TEXCOORD_1"] = json!(acc);
        }
    }

    Ok(out)
}

/// 产物里是否已经有 **head 专用子域 UV**（任一 primitive 带 `TEXCOORD_2` 即为真）。
///
/// 判据与 [`glb_has_detail_uv`] 同构：注入是原子的，属性表里有这一路就说明全写过了。
pub fn glb_has_head_uv(file: &GlbFile) -> bool {
    file.json["meshes"]
        .as_array()
        .map(|meshes| {
            meshes.iter().any(|m| {
                m["primitives"]
                    .as_array()
                    .map(|prims| {
                        prims
                            .iter()
                            .any(|p| p["attributes"].get(crate::HEAD_UV_SET).is_some())
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// head 影响权重阈值：head 权重合计不低于该值的顶点才算「头部专用顶点」。
///
/// 取 0.5 而不是「head 为最大影响」：脖子根部存在 head/neck 近乎等权的过渡带，
/// 用主导骨判定会让这条带随浮点噪声抖动，域边长每次烤图都可能差几毫米。
pub const HEAD_DOMINANT_WEIGHT: f32 = 0.5;

/// head 子域四周留白（相对边长比例）。
///
/// 为什么必须留白：`TEXCOORD_2` 的用途是把眼球像素从 ~39 px 提到 ~148 px，
/// 眼睑 / 眼角皮肤若正好压在 [0,1] 边界上，采样一开双线性就会吃到邻边像素。
pub const HEAD_UV_PADDING: f32 = 0.06;

/// `skin.joints` 里属于 head 骨骼的下标（找不到 head 时为空）。
///
/// 走 [`crate::rest_bake::skeleton_from_glb`] 而不是在节点名里直查 `"head"`：
/// 骨架还原时允许 `joints` 非拓扑序并做内部补序，骨骼名查找必须与全仓同一口径
/// （大小写不敏感、容忍 UE / glTF 命名差异），否则换个导出器就找不到 head。
fn head_joint_slots(file: &GlbFile) -> Result<Vec<usize>> {
    let joints: Vec<usize> = file.json["skins"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|s| s["joints"].as_array())
        .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as usize).collect())
        .unwrap_or_default();
    if joints.is_empty() {
        return Ok(Vec::new());
    }
    let Ok((skeleton, joint_nodes)) = crate::rest_bake::skeleton_from_glb(file) else {
        return Ok(Vec::new());
    };
    let Some(bone) = skeleton.find("head") else {
        return Ok(Vec::new());
    };
    let Some(node) = joint_nodes.get(bone as usize) else {
        return Ok(Vec::new());
    };
    Ok(joints
        .iter()
        .enumerate()
        .filter(|(_, n)| *n == node)
        .map(|(i, _)| i)
        .collect())
}

/// `head_planar_v1` 的 UV 域：**head 主导顶点**的 X/Y 包围盒（带 [`HEAD_UV_PADDING`] 留白）。
///
/// 与 [`detail_uv_domain`]（全模型包围盒，眼球只有 ~39 px）的分工：这一路只服务
/// 头部细节（虹膜花纹 / 眼白 / 瞳孔高光 / 睫毛），域越小每像素覆盖面积越小。
/// head 域边长约 0.35 m，1024² 下眼球直径约 1.2 cm 对应 ~148 px，
/// 正好是「能画出虹膜放射纹」的量级。
///
/// 返回 `None` 的两种情况：产物没有 skin / 没有 head 骨（域无从定义），
/// 或所有 primitive 都已有 `TEXCOORD_2`（幂等，无需再算）。
pub fn head_uv_domain(file: &GlbFile) -> Result<Option<(Vec2, Vec2)>> {
    let json = &file.json;
    let slots = head_joint_slots(file)?;
    if slots.is_empty() {
        return Ok(None);
    }
    let mesh_count = json["meshes"].as_array().map_or(0, Vec::len);
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut dominant = 0usize;
    for mi in 0..mesh_count {
        let prims = json["meshes"][mi]["primitives"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (pi, prim) in prims.iter().enumerate() {
            if prim["attributes"].get(crate::HEAD_UV_SET).is_some() {
                continue;
            }
            let attrs = &prim["attributes"];
            let (Some(pos), Some(joints_acc), Some(weights_acc)) = (
                attrs["POSITION"].as_u64(),
                attrs["JOINTS_0"].as_u64(),
                attrs["WEIGHTS_0"].as_u64(),
            ) else {
                // 没有蒙皮的 primitive（道具 / 附件）不参与头部定域：
                // 它的顶点压根没有 head 权重，硬算只会把域撑大。
                continue;
            };
            let pts = read_vec3_accessor(json, &file.bin, pos as usize)?;
            let (jc, joints) = file.accessor_u32(joints_acc as usize)?;
            let (wc, weights) = file.accessor_f32(weights_acc as usize)?;
            if jc == 0 || wc == 0 {
                continue;
            }
            let verts = pts.len();
            if joints.len() / jc < verts || weights.len() / wc < verts {
                return Err(Error::Gltf(format!(
                    "head_uv_domain: mesh[{mi}].primitive[{pi}] 蒙皮属性条数少于 POSITION（{} 顶点 / {} joints / {} weights）",
                    verts,
                    joints.len() / jc,
                    weights.len() / wc
                )));
            }
            for i in 0..verts {
                let mut head_w = 0.0f32;
                for k in 0..jc.min(wc) {
                    let j = joints[i * jc + k] as usize;
                    if slots.contains(&j) {
                        head_w += weights[i * wc + k];
                    }
                }
                if head_w < HEAD_DOMINANT_WEIGHT {
                    continue;
                }
                dominant += 1;
                let p = pts[i];
                min_x = min_x.min(p.x);
                max_x = max_x.max(p.x);
                min_y = min_y.min(p.y);
                max_y = max_y.max(p.y);
            }
        }
    }
    if dominant == 0 || !min_x.is_finite() || !min_y.is_finite() {
        return Ok(None);
    }
    // 留白按「向外扩 6% 边长」给：先在中心上对称扩张，保证眼球仍在域中心附近，
    // 而不是把域整体推向一侧。
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let half_w = ((max_x - min_x) * 0.5).max(1e-6);
    let half_h = ((max_y - min_y) * 0.5).max(1e-6);
    let grow = 1.0 + HEAD_UV_PADDING;
    let ha = Vec2::new(half_w * grow, half_h * grow);
    Ok(Some((Vec2::new(cx - ha.x, cy - ha.y), ha * 2.0)))
}

/// `head_planar_v1` 的单点求值：把模型空间点投影成 `TEXCOORD_2`。
///
/// 复用 [`front_planar_uv`] 的算式（同一套量化、同一套 X/Y 投影），只换域：
/// 两路 UV 的**唯一**差别就是包围盒来源，算法不许各写一份——否则将来调量化步长
/// 时必然漏掉一路，产物里两路 UV 会以 1e-5 量级的差异互相打架。
pub fn head_planar_uv(p: Vec3, min: Vec2, span: Vec2) -> [f32; 2] {
    front_planar_uv(p, min, span)
}

/// 给产物注入 **head 专用子域 UV**（`TEXCOORD_2`）。
///
/// 与 [`inject_detail_uv`] 的差别只有三点：域来自 [`head_uv_domain`]（head 主导顶点
/// 的包围盒）、写进 `TEXCOORD_2`、无 head 骨时**原样返回**而不是报错（无骨骼资产
/// 本来就没有头部子域，这与「参数写错」不是一类事）。
///
/// 已存在 `TEXCOORD_2` 的 primitive 直接复用，整副产物都带时原样返回（幂等）。
pub fn inject_head_uv(file: &GlbFile) -> Result<GlbFile> {
    let mut out = file.clone();
    let mesh_count = out.json["meshes"].as_array().map(Vec::len).unwrap_or(0);
    if mesh_count == 0 {
        return Err(Error::Gltf("inject_head_uv: 资产没有 mesh".into()));
    }
    let Some((uv_min, uv_span)) = head_uv_domain(&out)? else {
        return Ok(out);
    };
    for mi in 0..mesh_count {
        let prim_count = out.json["meshes"][mi]["primitives"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        for pi in 0..prim_count {
            if out.json["meshes"][mi]["primitives"][pi]["attributes"]
                .get(crate::HEAD_UV_SET)
                .is_some()
            {
                continue;
            }
            let Some(pos) =
                out.json["meshes"][mi]["primitives"][pi]["attributes"]["POSITION"].as_u64()
            else {
                return Err(Error::Gltf(format!(
                    "inject_head_uv: mesh[{mi}].primitive[{pi}] 没有 POSITION，无法生成头部子域 UV"
                )));
            };
            let pts = read_vec3_accessor(&out.json, &out.bin, pos as usize)?;
            let uvs: Vec<[f32; 2]> = pts
                .iter()
                .map(|p| head_planar_uv(*p, uv_min, uv_span))
                .collect();
            let acc = push_vec2_accessor(&mut out.json, &mut out.bin, &uvs)?;
            out.json["meshes"][mi]["primitives"][pi]["attributes"]["TEXCOORD_2"] = json!(acc);
        }
    }
    Ok(out)
}

/// 读取某个 mesh 全部 primitive 的三角索引（已按各 primitive 的顶点基址偏移拼接）。
///
/// 只服务于「把身体当实体去查有符号距离」这类几何体检，所以不强求法线/切线一致性，
/// 但必须按 primitive 各自基址偏移，否则第二个 primitive 的索引会指到第一个的顶点上。
pub fn read_mesh_indices(file: &GlbFile, mesh: usize) -> Result<Vec<u32>> {
    let json = &file.json;
    let prims = json["meshes"]
        .get(mesh)
        .ok_or_else(|| Error::Gltf(format!("read_mesh_indices: mesh {mesh} 越界")))?
        .get("primitives")
        .and_then(|p| p.as_array())
        .ok_or_else(|| Error::Gltf(format!("read_mesh_indices: mesh {mesh} 无 primitives")))?;
    let accessors = json["accessors"]
        .as_array()
        .ok_or_else(|| Error::Gltf("缺 accessors".into()))?;
    let views = json["bufferViews"]
        .as_array()
        .ok_or_else(|| Error::Gltf("缺 bufferViews".into()))?;
    let mut out: Vec<u32> = Vec::new();
    let mut base: u32 = 0;
    for prim in prims {
        let count = prim["attributes"]["POSITION"]
            .as_u64()
            .and_then(|a| accessors.get(a as usize))
            .and_then(|a| a["count"].as_u64())
            .unwrap_or(0) as u32;
        match prim["indices"].as_u64() {
            Some(ai) => {
                let acc = accessors
                    .get(ai as usize)
                    .ok_or_else(|| Error::Gltf(format!("indices accessor {ai} 越界")))?;
                let view = views
                    .get(acc["bufferView"].as_u64().unwrap_or(0) as usize)
                    .ok_or_else(|| Error::Gltf("indices bufferView 越界".into()))?;
                let offset = view["byteOffset"].as_u64().unwrap_or(0)
                    + acc["byteOffset"].as_u64().unwrap_or(0);
                let stride = view["byteStride"].as_u64().unwrap_or(0);
                let n = acc["count"].as_u64().unwrap_or(0) as usize;
                let ctype = acc["componentType"].as_u64().unwrap_or(5123);
                let size = match ctype {
                    5121 => 1usize,
                    5123 => 2,
                    5125 => 4,
                    other => {
                        return Err(Error::Gltf(format!(
                            "read_mesh_indices: 不支持的索引类型 {other}"
                        )))
                    }
                };
                let step = if stride > 0 { stride as usize } else { size };
                for i in 0..n {
                    let at = offset as usize + i * step;
                    if at + size > file.bin.len() {
                        return Err(Error::Gltf("read_mesh_indices: 索引越出二进制块".into()));
                    }
                    let v = match size {
                        1 => file.bin[at] as u32,
                        2 => u16::from_le_bytes([file.bin[at], file.bin[at + 1]]) as u32,
                        _ => u32::from_le_bytes([
                            file.bin[at],
                            file.bin[at + 1],
                            file.bin[at + 2],
                            file.bin[at + 3],
                        ]),
                    };
                    out.push(v + base);
                }
            }
            None => {
                // 无索引 = 顺序三角面
                let tris = count / 3;
                for t in 0..tris {
                    for k in 0..3 {
                        out.push(base + t * 3 + k);
                    }
                }
            }
        }
        base += count;
    }
    Ok(out)
}

/// 读某个 mesh 的形态键槽位顺序（下标即 `weights` 数组下标）。
///
/// 名字来源是注入时写入的 `meshes[i].extras.targetNames`——glTF 规范本身不存 target 名，
/// 靠 accessor 下标猜名字毫无意义，所以这里只认自家 extras，没有就返回空表。
pub fn read_mesh_target_names(file: &GlbFile, mesh: usize) -> Vec<String> {
    file.json["meshes"]
        .get(mesh)
        .and_then(|m| m["extras"]["targetNames"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 读全模型出现过的形态键名（去重、保持首次出现顺序）。
///
/// 用途是「代码声称会驱动哪些 morph」对「资产里真的有哪几把 key」的核对：
/// 参数表配了 `morph:shape_forehead_width`，资产没有同名 target 时滑杆推到底也不动，
/// 这类死滑杆只看代码幅度表查不出来。
pub fn read_all_target_names(file: &GlbFile) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(meshes) = file.json["meshes"].as_array() else {
        return out;
    };
    for mi in 0..meshes.len() {
        for n in read_mesh_target_names(file, mi) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// 口径标定标记在 GLB 根 `extras` 里的键名（P3-0 ②）。
pub const MORPH_CALIBRATION_KEY: &str = "nh_morph_calibration";

/// 口径来源：通道幅度由 nh 的重烘按资产同名 target 对齐（需要标定）。
pub const MORPH_BASIS_ASSET_TARGETS: &str = "asset_morph_targets";

/// 口径来源：通道幅度原样来自美术资产，nh 只做搬运（不需要标定）。
pub const MORPH_BASIS_ART_AUTHORED: &str = "art_authored";

/// 在 GLB 根 `extras` 写口径来源标记（内部实现）。
fn write_morph_basis(file: &mut GlbFile, entry: Value) {
    if file.json.get("extras").is_none() {
        file.json["extras"] = json!({});
    }
    // 同键重复打标以本次为准，不叠加历史值
    file.json["extras"][MORPH_CALIBRATION_KEY] = entry;
}

/// 在 GLB 根 `extras` 打上「morph 幅度原样来自美术资产」的标记。
///
/// `emit` 这类只搬运不改幅度的产物需要它：源资产的 ARKit 通道 + 注入的 `face_*` 骨子树
/// 会让 `verify` 认成「nh 重烘产物」，若不打标记就会被误判成未对齐、报
/// `MORPH_SCALE_UNALIGNED`。打上 `art_authored` 即声明「毫米数就是美术口径」。
pub fn stamp_art_morphs(file: &mut GlbFile, channels: usize) {
    write_morph_basis(
        file,
        json!({
            "basis": MORPH_BASIS_ART_AUTHORED,
            "order": ["as_is"],
            "aligned": 0,
            "floored": 0,
            "channels": channels,
            "unit": "meter",
            "version": 1,
        }),
    );
}

/// 在 GLB 根 `extras` 打上「morph 幅度已按资产口径标定」的标记。
///
/// `verify` 靠这个标记区分「nh 重烘产物」和「美术原资产」：前者必须带标记才能让绝对
/// 毫米阈值（`MORPH_TOO_WEAK` / `MORPH_OVERDRIVE`）生效，否则那些数是骨投影量纲，
/// 阈值毫无意义。见 `crate::verify`。
pub fn stamp_morph_calibration(
    file: &mut GlbFile,
    aligned: usize,
    floored: usize,
    channels: usize,
) {
    write_morph_basis(
        file,
        json!({
            "basis": MORPH_BASIS_ASSET_TARGETS,
            "order": ["align_to_asset_reference", "visibility_floor"],
            "aligned": aligned,
            "floored": floored,
            "channels": channels,
            "unit": "meter",
            "version": 1,
        }),
    );
}

/// 读 GLB 根 `extras` 里的口径标定标记（不存在则 `None`）。
pub fn read_morph_calibration(file: &GlbFile) -> Option<Value> {
    file.json["extras"]
        .get(MORPH_CALIBRATION_KEY)
        .filter(|v| !v.is_null())
        .cloned()
}

/// 读某个 mesh 的形态键权重：节点级 `weights` 覆盖 mesh 级，前者存在就用前者。
pub fn read_mesh_weights(file: &GlbFile, node: Option<usize>, mesh: usize) -> Vec<f32> {
    let json = &file.json;
    let from = |v: &serde_json::Value| -> Option<Vec<f32>> {
        v.as_array()
            .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
    };
    if let Some(n) = node {
        if let Some(w) = json["nodes"].get(n).and_then(|x| from(&x["weights"])) {
            return w;
        }
    }
    json["meshes"]
        .get(mesh)
        .and_then(|m| from(&m["weights"]))
        .unwrap_or_default()
}

/// 把某个 mesh 上指定形态键的**默认权重**设成给定值（含引用它的节点级 weights）。
///
/// 常驻外扩层 [`nh_body::GARMENT_OFFSET_MORPH`] 需要默认 1 才生效：注入时统一补 0
/// 是为了不破坏开箱造型，但"恒开"的外扩层必须显式抬到 1，否则穿模保护形同虚设。
/// glTF 语义是节点级 `weights` 覆盖 mesh 级，所以两处都要改（节点没有就不凭空建，
/// 让它继续继承 mesh 级）。
pub fn set_morph_weight(file: &GlbFile, mesh: usize, name: &str, value: f32) -> Result<GlbFile> {
    let mut json = file.json.clone();
    let bin = file.bin.clone();
    let names: Vec<String> = json["meshes"]
        .get(mesh)
        .ok_or_else(|| Error::Gltf(format!("set_morph_weight: mesh {mesh} 越界")))?
        .get("extras")
        .and_then(|e| e.get("targetNames"))
        .and_then(|n| n.as_array())
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    let slot = names
        .iter()
        .position(|n| n == name)
        .ok_or_else(|| Error::Gltf(format!("set_morph_weight: mesh{mesh} 上没有形态键 {name}")))?;
    let total = names.len();

    let mut weights: Vec<f32> = json["meshes"][mesh]
        .get("weights")
        .and_then(|w| w.as_array())
        .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
        .unwrap_or_else(|| vec![0.0; total]);
    if weights.len() != total {
        return Err(Error::Gltf(format!(
            "set_morph_weight: mesh{mesh} weights 数 {} 与形态键数 {total} 不一致",
            weights.len()
        )));
    }
    weights[slot] = value;
    json["meshes"][mesh]["weights"] = json!(weights);

    if let Some(nodes) = json["nodes"].as_array().cloned() {
        for (ni, node) in nodes.iter().enumerate() {
            if node["mesh"].as_u64().map(|m| m as usize) != Some(mesh) {
                continue;
            }
            let Some(w) = node.get("weights").and_then(|w| w.as_array()) else {
                continue;
            };
            if w.len() != total {
                return Err(Error::Gltf(format!(
                    "set_morph_weight: node{ni} weights 数 {} 与 mesh{mesh} 形态键数 {total} 不一致",
                    w.len()
                )));
            }
            let mut v: Vec<f32> = w.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
            v[slot] = value;
            json["nodes"][ni]["weights"] = json!(v);
        }
    }
    Ok(GlbFile {
        json,
        bin,
        version: file.version,
    })
}

/// 批量版 [`set_morph_weight`]：一次克隆写出多个键的权重。
///
/// 存在意义是性能与原子性：服装重塑要同时把 21 个同源体型键写成与身体一致的权重，
/// 逐个调用会把整份 GLB（数十 MB 的 bin）克隆 21 次，且中途失败会留下「半套权重」的状态。
/// 名字在网格上不存在时静默跳过（服装只覆盖部分部位，键被 cull 掉是正常情况），
/// 与 [`set_morph_weight`] 的「名字不存在即报错」刻意区分。
pub fn set_morph_weights(file: &GlbFile, mesh: usize, values: &[(String, f32)]) -> Result<GlbFile> {
    if values.is_empty() {
        return Ok(file.clone());
    }
    let mut json = file.json.clone();
    let bin = file.bin.clone();
    let names: Vec<String> = json["meshes"]
        .get(mesh)
        .ok_or_else(|| Error::Gltf(format!("set_morph_weights: mesh {mesh} 越界")))?
        .get("extras")
        .and_then(|e| e.get("targetNames"))
        .and_then(|n| n.as_array())
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    let total = names.len();
    if total == 0 {
        return Ok(file.clone());
    }

    let mut weights: Vec<f32> = json["meshes"][mesh]
        .get("weights")
        .and_then(|w| w.as_array())
        .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
        .unwrap_or_else(|| vec![0.0; total]);
    if weights.len() != total {
        return Err(Error::Gltf(format!(
            "set_morph_weights: mesh{mesh} weights 数 {} 与形态键数 {total} 不一致",
            weights.len()
        )));
    }
    let mut touched = false;
    for (name, value) in values {
        if let Some(slot) = names.iter().position(|n| n == name) {
            weights[slot] = *value;
            touched = true;
        }
    }
    if !touched {
        return Ok(file.clone());
    }
    json["meshes"][mesh]["weights"] = json!(weights);

    if let Some(nodes) = json["nodes"].as_array().cloned() {
        for (ni, node) in nodes.iter().enumerate() {
            if node["mesh"].as_u64().map(|m| m as usize) != Some(mesh) {
                continue;
            }
            let Some(w) = node.get("weights").and_then(|w| w.as_array()) else {
                continue;
            };
            if w.len() != total {
                return Err(Error::Gltf(format!(
                    "set_morph_weights: node{ni} weights 数 {} 与 mesh{mesh} 形态键数 {total} 不一致",
                    w.len()
                )));
            }
            let mut v: Vec<f32> = w.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect();
            for (name, value) in values {
                if let Some(slot) = names.iter().position(|n| n == name) {
                    v[slot] = *value;
                }
            }
            json["nodes"][ni]["weights"] = json!(v);
        }
    }
    Ok(GlbFile {
        json,
        bin,
        version: file.version,
    })
}

/// 计算 `node` 相对 `ref_node` 变换的**线性部分**（旋转 × 缩放，不含平移）。
///
/// 取数口与 [`read_mesh_vertices_in_node_space`] 同源，用于把「在参考节点空间算出的
/// 位移场」换回网格本地空间：morph delta 写进 accessor 时是本地量，若服装节点带
/// `scale`（fit 缩放），直接注入会让位移被整体放大若干倍。找不到节点时退回单位矩阵。
pub fn node_linear(file: &GlbFile, node: usize, ref_node: Option<usize>) -> glam::Mat3 {
    let nodes = match file.json["nodes"].as_array() {
        Some(n) => n.clone(),
        None => return glam::Mat3::IDENTITY,
    };
    let world = crate::verify::world_matrices(&nodes);
    let Some(m) = world.get(node).copied() else {
        return glam::Mat3::IDENTITY;
    };
    let m = match ref_node.and_then(|r| world.get(r).copied()) {
        Some(refm) => refm.inverse() * m,
        None => m,
    };
    glam::Mat3::from_mat4(m)
}

/// 读取某个网格全部 primitive 的顶点（POSITION + NORMAL，按 primitive 顺序拼接）。
///
/// 顶点序与 [`inject_morph_targets_for_mesh`] 要求的 morph 增量顺序完全一致，
/// 是「读回服装网格 → 烘同源键 → 写回注入」链路的取数口。
/// 只读 POSITION/NORMAL：换装装配不改 UV/切线，读回来只是为了算位移场。
pub fn read_mesh_vertices(file: &GlbFile, mesh: usize) -> Result<Vec<nh_mesh::Vertex>> {
    read_mesh_vertices_into(file, mesh, None, None)
}

/// 找到「身体网格节点」：带 skin 且引用 mesh 的第一个节点（找不到退化到 nodes[0]）。
///
/// 服装顶点必须在**这个节点的空间**里算位移场，否则拿挂点局部坐标去比身高会整体错位。
pub fn find_body_node(file: &GlbFile) -> Option<usize> {
    let nodes = file.json["nodes"].as_array()?;
    let mut fallback = None;
    for (i, n) in nodes.iter().enumerate() {
        if n.get("mesh").is_none() {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(i);
        }
        if n.get("skin").is_some() {
            return Some(i);
        }
    }
    fallback
}

/// 找到「身体网格」的 **mesh 索引**（= `find_body_node` 命中的节点所引用的 `mesh`）。
///
/// 顶点域注入（捏脸 / 体型 morph）必须落到这个网格：全资产注入会把所有 primitive
/// 的顶点数一起累加校验，多网格资产（身体 + 衣服 + 眼牙）必然长度不匹配。
pub fn find_body_mesh(file: &GlbFile) -> Option<usize> {
    let node = find_body_node(file)?;
    file.json["nodes"]
        .get(node)?
        .get("mesh")?
        .as_u64()
        .map(|m| m as usize)
}

/// 读取 `node` 所引用网格的顶点，并变换到 `ref_node` 的节点空间（`ref_node=None` 用根空间）。
///
/// 装配出来的服装节点几乎都带 `translation`（fit 对位）甚至 `scale`（fit 缩放），
/// 直接把局部顶点当身体坐标算高度，位移场会整体错层——衣服不是原地不动，而是乱飞。
pub fn read_mesh_vertices_in_node_space(
    file: &GlbFile,
    node: usize,
    mesh: usize,
    ref_node: Option<usize>,
) -> Result<Vec<nh_mesh::Vertex>> {
    read_mesh_vertices_into(file, mesh, Some(node), ref_node)
}

fn read_mesh_vertices_into(
    file: &GlbFile,
    mesh: usize,
    node: Option<usize>,
    ref_node: Option<usize>,
) -> Result<Vec<nh_mesh::Vertex>> {
    let json = &file.json;
    let bin = &file.bin;
    let mesh_obj = json["meshes"]
        .get(mesh)
        .ok_or_else(|| Error::Gltf(format!("read_mesh_vertices: mesh {mesh} 越界")))?;
    let prims = mesh_obj["primitives"]
        .as_array()
        .ok_or_else(|| Error::Gltf(format!("read_mesh_vertices: mesh {mesh} 缺 primitives")))?;
    let mut out: Vec<nh_mesh::Vertex> = Vec::new();
    for (pi, prim) in prims.iter().enumerate() {
        let pos_acc = prim["attributes"]["POSITION"].as_u64().ok_or_else(|| {
            Error::Gltf(format!(
                "read_mesh_vertices: mesh{mesh} prim{pi} 无 POSITION"
            ))
        })? as usize;
        let positions = read_vec3_accessor(json, bin, pos_acc)?;
        let normals = match prim["attributes"].get("NORMAL").and_then(|v| v.as_u64()) {
            Some(a) => Some(read_vec3_accessor(json, bin, a as usize)?),
            None => None,
        };
        for (i, position) in positions.iter().enumerate() {
            let v = nh_mesh::Vertex {
                position: *position,
                normal: normals
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .copied()
                    .unwrap_or_default(),
                ..Default::default()
            };
            out.push(v);
        }
    }

    // 局部顶点 → 参考节点空间（服饰节点普遍带 fit 平移/缩放，不换算就会整体错层）
    let xform: Option<(glam::Mat4, glam::Mat3)> = {
        let nodes = json["nodes"].as_array().cloned().unwrap_or_default();
        let world = crate::verify::world_matrices(&nodes)
            .into_iter()
            .collect::<Vec<_>>();
        match node.and_then(|n| world.get(n).copied()) {
            Some(m) => {
                let m = match ref_node.and_then(|r| world.get(r).copied()) {
                    Some(refm) => refm.inverse() * m,
                    None => m,
                };
                let nm = glam::Mat3::from_mat4(m).inverse().transpose();
                Some((m, nm))
            }
            None => None,
        }
    };
    if let Some((m, nm)) = xform {
        for v in &mut out {
            v.position = m.transform_point3(v.position);
            let n = nm * v.normal;
            if n.length_squared() > 1e-12 {
                v.normal = n.normalize();
            }
        }
    }
    Ok(out)
}

/// 读取一个 VEC3 float accessor（支持 interleaved 的 bufferView.byteStride）。
pub(crate) fn read_vec3_accessor(json: &Value, bin: &[u8], acc: usize) -> Result<Vec<Vec3>> {
    let a = json["accessors"]
        .get(acc)
        .ok_or_else(|| Error::Gltf(format!("accessor {acc} out of range")))?;
    if a["componentType"].as_u64() != Some(5126) {
        return Err(Error::Gltf(format!(
            "accessor {acc} 不是 FLOAT，顶点读取只支持 float"
        )));
    }
    if a["type"].as_str() != Some("VEC3") {
        return Err(Error::Gltf(format!(
            "accessor {acc} 不是 VEC3，顶点读取只支持 VEC3"
        )));
    }
    if a["normalized"].as_bool() == Some(true) || a.get("sparse").is_some() {
        return Err(Error::Gltf(format!(
            "accessor {acc} 带 normalized/sparse，顶点读取不支持"
        )));
    }
    let count = a["count"]
        .as_u64()
        .ok_or_else(|| Error::Gltf(format!("accessor {acc} 缺 count")))? as usize;
    let bv = a["bufferView"]
        .as_u64()
        .ok_or_else(|| Error::Gltf(format!("accessor {acc} 缺 bufferView")))? as usize;
    let view = json["bufferViews"]
        .get(bv)
        .ok_or_else(|| Error::Gltf(format!("bufferView {bv} out of range")))?;
    let base = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + a["byteOffset"].as_u64().unwrap_or(0) as usize;
    let stride = view["byteStride"]
        .as_u64()
        .map(|s| s as usize)
        .unwrap_or(12)
        .max(12);
    if count > 0 {
        let need = base + stride * (count - 1) + 12;
        if need > bin.len() {
            return Err(Error::Gltf(format!(
                "accessor {acc} 越界：需要 {need} 字节，bin 仅 {} 字节",
                bin.len()
            )));
        }
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = base + i * stride;
        let x = f32::from_le_bytes(bin[o..o + 4].try_into().unwrap());
        let y = f32::from_le_bytes(bin[o + 4..o + 8].try_into().unwrap());
        let z = f32::from_le_bytes(bin[o + 8..o + 12].try_into().unwrap());
        out.push(Vec3::new(x, y, z));
    }
    Ok(out)
}

/// 读取一个 SCALAR / float accessor 的全部值（用于 weights 动画通道的重排）。
fn read_scalar_f32(json: &Value, bin: &[u8], acc: usize) -> Result<Vec<f32>> {
    let a = json["accessors"]
        .get(acc)
        .ok_or_else(|| Error::Gltf(format!("accessor {acc} out of range")))?;
    if a["componentType"].as_u64() != Some(5126) {
        return Err(Error::Gltf(format!(
            "accessor {acc} 不是 FLOAT，weights 通道重排只支持 float"
        )));
    }
    if a["type"].as_str() != Some("SCALAR") {
        return Err(Error::Gltf(format!(
            "accessor {acc} 不是 SCALAR，weights 通道输出必须是标量数组"
        )));
    }
    if a["normalized"].as_bool() == Some(true) || a.get("sparse").is_some() {
        return Err(Error::Gltf(format!(
            "accessor {acc} 带 normalized/sparse，weights 通道重排不支持"
        )));
    }
    let count = a["count"]
        .as_u64()
        .ok_or_else(|| Error::Gltf(format!("accessor {acc} 缺 count")))? as usize;
    let bv = a["bufferView"]
        .as_u64()
        .ok_or_else(|| Error::Gltf(format!("accessor {acc} 缺 bufferView")))? as usize;
    let view = json["bufferViews"]
        .get(bv)
        .ok_or_else(|| Error::Gltf(format!("bufferView {bv} out of range")))?;
    let base = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + a["byteOffset"].as_u64().unwrap_or(0) as usize;
    let byte_len = count * 4;
    if base + byte_len > bin.len() {
        return Err(Error::Gltf(format!(
            "accessor {acc} 越界：需要 {} 字节，bin 仅 {} 字节",
            base + byte_len,
            bin.len()
        )));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = base + i * 4;
        out.push(f32::from_le_bytes([
            bin[o],
            bin[o + 1],
            bin[o + 2],
            bin[o + 3],
        ]));
    }
    Ok(out)
}

/// 追加一个 SCALAR float accessor（动画 output 用，按 glTF 规范不得带 `target`）。
pub(crate) fn push_scalar_accessor(
    json: &mut Value,
    bin: &mut Vec<u8>,
    values: &[f32],
) -> Result<usize> {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for v in values {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let views = json["bufferViews"].as_array().unwrap().len();
    json["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": values.len() * 4,
    }));
    let index = json["accessors"].as_array().unwrap().len();
    json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView": views,
        "componentType": 5126,
        "count": values.len(),
        "type": "SCALAR",
        "extras": { "generator": "neohuman::nh-io glb_write" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    Ok(index)
}

/// 把一行（≤4 个）浮点权重量化成定点整数，并保证整行**恰好**加到 `full`
/// （u8 → 255、u16 → 65535）。
///
/// 逐项独立 `round` 会让整行和落到 254 或 256：宿主/工具回读后常按行和归一化，
/// 于是最大项被等比例抬回去（实测 217/254 = 0.8543 > 声称的上限 0.85）。这里用
/// "先取整、再按小数余量最大项补差"的最大余数法，行和严格等于 `full`，回读归一化
/// 即变成空操作。
fn quantize_weight_row(vals: &[f32; 4], full: u32) -> [u32; 4] {
    let mut out = [0u32; 4];
    let mut frac = [0f32; 4];
    let mut sum = 0u32;
    for i in 0..4 {
        let x = vals[i].clamp(0.0, 1.0) * full as f32;
        let base = x.floor();
        out[i] = base as u32;
        frac[i] = x - base;
        sum += out[i];
    }
    if sum == full {
        return out;
    }
    if sum > full {
        // 浮点误差导致超量：从最小项里扣（扣完即止），保证不出现和 > full
        let mut over = sum - full;
        while over > 0 {
            let (mut mi, mut mv) = (0usize, 0u32);
            for (i, &o) in out.iter().enumerate() {
                if o > mv {
                    mi = i;
                    mv = o;
                }
            }
            if mv == 0 {
                break;
            }
            out[mi] -= 1;
            over -= 1;
        }
        return out;
    }
    let mut need = full - sum;
    while need > 0 {
        let (mut bi, mut bf) = (0usize, -1.0f32);
        for (i, &f) in frac.iter().enumerate() {
            if f > bf {
                bi = i;
                bf = f;
            }
        }
        out[bi] += 1;
        frac[bi] = -1.0;
        need -= 1;
    }
    out
}

/// 把合并后的蒙皮权重写回 `JOINTS_0` / `WEIGHTS_0`（GLB 里唯一真正决定"绑到哪根骨"的数据）。
///
/// 入参：
/// - `weights`：按顶点顺序排列（各 primitive 依次拼接），长度必须等于全部 primitive 顶点数之和；
/// - `bone_names`：内部骨骼索引 → 骨骼名（`Skeleton::bones()` 顺序）。
///
/// 为什么要按名字对齐：导入时骨骼被重排成「父先子后」，内部 `BoneIndex` 与 GLB 的
/// `skin.joints` 下标不是一回事；而 `JOINTS_0` 存的就是 `skin.joints` 下标。
/// 这里按骨骼名做反向映射，避免把脸绑到别的骨上。
pub fn patch_skin_weights(
    file: &GlbFile,
    weights: &[nh_mesh::SkinWeights],
    bone_names: &[String],
) -> Result<GlbFile> {
    let mut out = file.clone();
    patch_skin_weights_in_place(&mut out, weights, bone_names)?;
    Ok(out)
}

/// 物理删除若干节点，并按旧→新重排所有"按节点索引寻址"的引用。
///
/// glTF 里节点索引被 `nodes[].children` / `scenes[].nodes` / `skins[].joints` /
/// `skins[].skeleton` / `animations[].channels[].target.node` 引用，删一个必须全量重映射，
/// 否则动画与蒙皮会整体错位。只用于"这根骨在本资产上确定要消失"的场景（零覆盖面骨）。
///
/// 被删节点的存活子节点会上提到最近的存活祖先，不会被静默丢弃。
///
/// 返回实际删除的节点数。**调用方此前缓存的节点索引全部作废**，须按名字重新解析。
pub fn drop_nodes(file: &mut GlbFile, drop: &[usize]) -> Result<usize> {
    let json = &mut file.json;
    let nodes_arr = json["nodes"]
        .as_array()
        .cloned()
        .ok_or_else(|| Error::Gltf("drop nodes: 缺少 nodes".into()))?;
    let n = nodes_arr.len();
    let drop_set: HashSet<usize> = drop.iter().copied().filter(|i| *i < n).collect();
    if drop_set.is_empty() {
        return Ok(0);
    }

    let mut parent = vec![usize::MAX; n];
    for (i, nd) in nodes_arr.iter().enumerate() {
        for c in nd["children"].as_array().into_iter().flatten() {
            if let Some(ci) = c.as_u64() {
                if (ci as usize) < n {
                    parent[ci as usize] = i;
                }
            }
        }
    }
    let nearest_alive = |mut i: usize| -> usize {
        let mut guard = 0usize;
        while i != usize::MAX && drop_set.contains(&i) && guard <= n {
            i = parent[i];
            guard += 1;
        }
        i
    };

    let mut map = vec![usize::MAX; n];
    let mut next = 0usize;
    for (i, slot) in map.iter_mut().enumerate() {
        if !drop_set.contains(&i) {
            *slot = next;
            next += 1;
        }
    }

    let mut out: Vec<serde_json::Value> = Vec::with_capacity(next);
    for (i, node) in nodes_arr.iter().enumerate() {
        if drop_set.contains(&i) {
            continue;
        }
        let mut nd = node.clone();
        let mut kids: Vec<usize> = node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_u64().map(|x| x as usize))
            .filter(|ci| *ci < n && !drop_set.contains(ci))
            .collect();
        // 上提：原本挂在被删骨下、最近存活祖先正好是本节点的节点，接进来
        for (j, pj) in parent.iter().enumerate() {
            if drop_set.contains(&j) || j == i || *pj == usize::MAX {
                continue;
            }
            if !drop_set.contains(pj) {
                continue;
            }
            if nearest_alive(*pj) == i && !kids.contains(&j) {
                kids.push(j);
            }
        }
        if !kids.is_empty() {
            let mapped: Vec<usize> = kids
                .iter()
                .map(|k| map[*k])
                .filter(|m| *m != usize::MAX)
                .collect();
            nd["children"] = json!(mapped);
        } else if nd.get("children").is_some() {
            if let Some(o) = nd.as_object_mut() {
                o.remove("children");
            }
        }
        out.push(nd);
    }
    json["nodes"] = json!(out);

    // ---- 场景根：映射保留下来的根，被删掉的根换成年纪最大的存活子节点
    let mut roots: Vec<usize> = Vec::new();
    for i in 0..n {
        if drop_set.contains(&i) {
            continue;
        }
        let p = parent[i];
        if p == usize::MAX || nearest_alive(p) == usize::MAX {
            roots.push(map[i]);
        }
    }
    if let Some(scenes) = json["scenes"].as_array_mut() {
        for sc in scenes.iter_mut() {
            let old: Vec<usize> = sc["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_u64().map(|x| x as usize))
                .filter(|x| *x < n)
                .collect();
            let mut fresh: Vec<usize> = old
                .iter()
                .map(|x| map[*x])
                .filter(|m| *m != usize::MAX)
                .collect();
            for r in &roots {
                if !fresh.contains(r) {
                    fresh.push(*r);
                }
            }
            sc["nodes"] = json!(fresh);
        }
    }

    // ---- 骨架：joints / skeleton 同步映射
    if let Some(skins) = json["skins"].as_array_mut() {
        for sk in skins.iter_mut() {
            let joints: Vec<usize> = sk["joints"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_u64().map(|x| x as usize))
                .filter(|x| *x < n)
                .map(|x| map[x])
                .filter(|m| *m != usize::MAX)
                .collect();
            sk["joints"] = json!(joints);
            if let Some(s) = sk["skeleton"].as_u64().map(|x| x as usize) {
                if s < n && map[s] != usize::MAX {
                    sk["skeleton"] = json!(map[s]);
                } else if let Some(first) = joints.first() {
                    sk["skeleton"] = json!(*first);
                } else if let Some(o) = sk.as_object_mut() {
                    o.remove("skeleton");
                }
            }
        }
    }

    // ---- 动画通道：指向已删节点的通道丢掉（samplers 多留几条不引用是合法的）
    if let Some(anims) = json["animations"].as_array_mut() {
        for a in anims.iter_mut() {
            let Some(chs) = a["channels"].as_array_mut() else {
                continue;
            };
            let kept: Vec<serde_json::Value> = std::mem::take(chs)
                .into_iter()
                .filter_map(|mut c| {
                    match c["target"]["node"].as_u64().map(|x| x as usize) {
                        Some(x) if x < n && map[x] != usize::MAX => {
                            c["target"]["node"] = json!(map[x]);
                            Some(c)
                        }
                        Some(x) if x < n => None, // 指向被删骨
                        _ => Some(c),
                    }
                })
                .collect();
            a["channels"] = json!(kept);
        }
    }
    Ok(drop_set.len())
}

/// 从 `skins[0].joints` 里剔除指定骨名的节点，并把节点本身从 `nodes` 里物理删掉。
///
/// 用途：剪除"本资产上没有对应几何"的骨（`nh-face::prune_dead_face_bones` 的产物）。
/// 三条约束：
/// ① `inverseBindMatrices` 必须与 `joints` 同步剔除——长度不一致会按错行的逆绑定矩阵蒙皮，
///    身体整片塌陷（verify 的 `IBM_COUNT` / `BIND_REST_MISMATCH` 会直接拦下）；
/// ② 节点本体也要消失（[`drop_nodes`]）：光退 joints 会留下挂在 `face_jaw` 下的游离骨节点，
///    UE 里照样出现"拖不动的空转参数"，verify 的 `FACE_BONE_ORPHAN` 也会报错；
/// ③ 必须在 [`patch_skin_weights_in_place`] **之前**调用：补权重时按新的 `joints` 顺序
///    重新计算每个顶点的 `JOINTS_0` 下标，两边的偏移才能对上。
///
/// 返回实际剔除的骨名。
pub fn drop_skin_joints(file: &mut GlbFile, names: &[&str]) -> Result<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    // ---- 0. 旧 joints 逐项判定，保留项按原顺序记住名字（节点索引马上就作废了）
    let (old_names, old_ibm): (Vec<Option<String>>, Option<Vec<f32>>) = {
        let json = &file.json;
        let name_of: HashMap<usize, String> = json["nodes"]
            .as_array()
            .ok_or_else(|| Error::Gltf("drop joints: 缺少 nodes".into()))?
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n["name"].as_str().map(|nm| (i, nm.to_string())))
            .collect();
        let joints: Vec<usize> = json["skins"]
            .as_array()
            .and_then(|s| s.first())
            .and_then(|s| s["joints"].as_array())
            .ok_or_else(|| Error::Gltf("drop joints: 缺少 skins[0].joints".into()))?
            .iter()
            .map(|v| v.as_u64().unwrap_or(0) as usize)
            .collect();
        let ibm = json["skins"]
            .as_array()
            .and_then(|s| s.first())
            .and_then(|s| s["inverseBindMatrices"].as_u64())
            .map(|x| x as usize);
        let data = match ibm {
            Some(acc) => Some(file.accessor_f32(acc)?.1),
            None => None,
        };
        (
            joints.iter().map(|i| name_of.get(i).cloned()).collect(),
            data,
        )
    };

    let mut removed: Vec<String> = Vec::new();
    let mut kept_names: Vec<Option<String>> = Vec::new();
    let mut kept_pos: Vec<usize> = Vec::new();
    for (pos, nm) in old_names.iter().enumerate() {
        let hit = nm
            .as_ref()
            .map(|s| names.iter().any(|t| t.eq_ignore_ascii_case(s)))
            .unwrap_or(false);
        if hit {
            removed.push(nm.clone().unwrap_or_default());
        } else {
            kept_names.push(nm.clone());
            kept_pos.push(pos);
        }
    }
    if removed.is_empty() {
        return Ok(Vec::new());
    }

    // ---- 1. 逆绑定矩阵按同一组位置剔除，保证与 joints 一一对应
    let ibm: Vec<f32> = match &old_ibm {
        Some(old) if old.len() == old_names.len() * 16 => kept_pos
            .iter()
            .flat_map(|p| old[p * 16..p * 16 + 16].iter().copied())
            .collect(),
        _ => {
            // 原文件没给 IBM 或长度异常：按节点全局变换重算（与 inject_face_subtree 同口径）
            let json = &file.json;
            let nodes = json["nodes"].as_array().cloned().unwrap_or_default();
            let parent = parent_map(&nodes);
            let name_to_node: HashMap<&str, usize> = nodes
                .iter()
                .enumerate()
                .filter_map(|(i, n)| n["name"].as_str().map(|nm| (nm, i)))
                .collect();
            kept_names
                .iter()
                .filter_map(|nm| nm.as_deref().and_then(|s| name_to_node.get(s).copied()))
                .flat_map(|node| {
                    let g = global_of(&nodes, &parent, node);
                    Mat4::from_scale_rotation_translation(g.scale, g.rotation, g.translation)
                        .inverse()
                        .to_cols_array()
                })
                .collect()
        }
    };

    // ---- 2. 节点本体物理删除（索引全量重排，动画/场景/骨架一起改）
    let drop_idx: Vec<usize> = old_names
        .iter()
        .enumerate()
        .filter(|(pos, _)| !kept_pos.contains(pos))
        .filter_map(|(_, nm)| nm.clone())
        .flat_map(|nm| {
            file.json["nodes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .enumerate()
                        .filter(|(_, n)| n["name"].as_str() == Some(nm.as_str()))
                        .map(|(i, _)| i)
                        .collect::<Vec<usize>>()
                })
                .unwrap_or_default()
        })
        .collect();
    drop_nodes(file, &drop_idx)?;

    let json = &mut file.json;
    let bin = &mut file.bin;
    let name_to_node: HashMap<String, usize> = json["nodes"]
        .as_array()
        .map(|a| {
            a.iter()
                .enumerate()
                .filter_map(|(i, n)| n["name"].as_str().map(|nm| (nm.to_string(), i)))
                .collect()
        })
        .unwrap_or_default();
    let joints: Vec<usize> = kept_names
        .iter()
        .filter_map(|nm| nm.as_ref().and_then(|s| name_to_node.get(s).copied()))
        .collect();
    if joints.len() != kept_names.len() || ibm.len() != joints.len() * 16 {
        return Err(Error::Gltf(format!(
            "drop joints: 剪骨后不一致（joints {} / 期望 {} / ibm {}）",
            joints.len(),
            kept_names.len(),
            ibm.len() / 16
        )));
    }
    json["skins"][0]["joints"] = json!(joints);

    // ---- 3. 新 bufferView / accessor 写 IBM
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for v in &ibm {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let buffer_view_index = json["bufferViews"].as_array().map(|a| a.len()).unwrap_or(0);
    json["bufferViews"]
        .as_array_mut()
        .ok_or_else(|| Error::Gltf("drop joints: 缺少 bufferViews".into()))?
        .push(json!({
            "buffer": 0,
            "byteOffset": aligned,
            "byteLength": ibm.len() * 4,
        }));
    let accessor_index = json["accessors"].as_array().map(|a| a.len()).unwrap_or(0);
    json["accessors"]
        .as_array_mut()
        .ok_or_else(|| Error::Gltf("drop joints: 缺少 accessors".into()))?
        .push(json!({
            "bufferView": buffer_view_index,
            "componentType": 5126,
            "count": ibm.len() / 16,
            "type": "MAT4",
            "extras": { "generator": "neohuman::nh-io glb_write" },
        }));
    json["skins"][0]["inverseBindMatrices"] = json!(accessor_index);
    json["buffers"][0]["byteLength"] = json!(bin.len());
    Ok(removed)
}

/// [`patch_skin_weights`] 的原地版本：直接改 `file` 的 JSON 树并往 BIN 尾部追加新 bufferView。
///
/// P3-0 ①：旧实现先 `clone` 整份 `json` + `bin` 再返回新 `GlbFile`，调用方那份还得留着，
/// 24 MB 资产在补权重阶段就要叠三份 BIN（原 + 克隆 + 输出）。原地写入把这一阶段压到一份。
pub fn patch_skin_weights_in_place(
    file: &mut GlbFile,
    weights: &[nh_mesh::SkinWeights],
    bone_names: &[String],
) -> Result<()> {
    let json = &mut file.json;
    let bin = &mut file.bin;

    // ---- 1. skin.joints 下标 → 骨骼名
    let joints: Vec<usize> = json["skins"]
        .as_array()
        .and_then(|s| s.first())
        .and_then(|s| s["joints"].as_array())
        .ok_or_else(|| Error::Gltf("weight patch: 缺少 skins[0].joints".into()))?
        .iter()
        .map(|v| v.as_u64().unwrap_or(0) as usize)
        .collect();
    if joints.is_empty() {
        return Err(Error::Gltf("weight patch: skin.joints 为空".into()));
    }
    let nodes = json["nodes"]
        .as_array()
        .ok_or_else(|| Error::Gltf("weight patch: 缺少 nodes".into()))?;
    let mut joint_of_name: HashMap<String, usize> = HashMap::with_capacity(joints.len());
    for (ji, node) in joints.iter().enumerate() {
        let name = nodes
            .get(*node)
            .and_then(|n| n["name"].as_str())
            .unwrap_or_default()
            .to_string();
        joint_of_name.entry(name).or_insert(ji);
    }

    let mut bone_to_joint = vec![0u16; bone_names.len()];
    let mut unmapped: std::collections::HashSet<u16> = std::collections::HashSet::new();
    for (bi, name) in bone_names.iter().enumerate() {
        match joint_of_name.get(name) {
            Some(j) => bone_to_joint[bi] = *j as u16,
            None => {
                unmapped.insert(bi as u16);
            }
        }
    }

    // ---- 2. 逐 primitive 收集顶点数与现有属性 accessor
    //
    // 口径必须与 `nh_io::import` 完全一致：import 会把同一副 skin 上的所有 mesh 节点
    // （mote3：body / daizi / duanku / eye_l1 / eye_r1 / yachishang / yachixia 共 7 张）
    // 按节点顺序累进同一条 LOD，所以这里也必须逐 mesh 累加，只统计真正带 JOINTS_0 /
    // WEIGHTS_0 的 primitive。少算/漏算都会变成「顶点合计 N 与权重条数 M 不一致」的硬报错。
    let mut prims: Vec<(usize, usize, usize, usize, usize)> = Vec::new(); // (mesh, prim, count, joints_acc, weights_acc)
    let mut total = 0usize;
    let mesh_count = json["meshes"].as_array().map(|m| m.len()).unwrap_or(0);
    for mi in 0..mesh_count {
        let prim_count = json["meshes"][mi]["primitives"]
            .as_array()
            .map(|p| p.len())
            .unwrap_or(0);
        for pi in 0..prim_count {
            let attrs = &json["meshes"][mi]["primitives"][pi]["attributes"];
            let (Some(ja), Some(wa)) = (attrs["JOINTS_0"].as_u64(), attrs["WEIGHTS_0"].as_u64())
            else {
                // 无蒙皮属性的 primitive（道具/眼睛片）不参与
                continue;
            };
            let count = json["accessors"][ja as usize]["count"]
                .as_u64()
                .ok_or_else(|| Error::Gltf("weight patch: JOINTS_0 accessor 缺 count".into()))?
                as usize;
            prims.push((mi, pi, count, ja as usize, wa as usize));
            total += count;
        }
    }
    if prims.is_empty() {
        return Err(Error::Gltf(
            "weight patch: 资产没有 JOINTS_0/WEIGHTS_0".into(),
        ));
    }
    if total != weights.len() {
        return Err(Error::Gltf(format!(
            "weight patch: primitive 顶点合计 {total} 与权重条数 {} 不一致",
            weights.len()
        )));
    }

    // 只有真正被权重引用到的骨缺映射才算致命
    let mut cursor = 0usize;
    for (_, _, count, _, _) in &prims {
        for w in &weights[cursor..cursor + *count] {
            for inf in w.iter() {
                if unmapped.contains(&inf.bone) {
                    return Err(Error::Gltf(format!(
                        "weight patch: 骨骼 `{}` 在 skin.joints 里找不到同名节点",
                        bone_names
                            .get(inf.bone as usize)
                            .cloned()
                            .unwrap_or_default()
                    )));
                }
            }
        }
        cursor += *count;
    }

    // ---- 3. 逐 primitive 写新 JOINTS_0 / WEIGHTS_0（原数据不动，追加新 bufferView）
    cursor = 0usize;
    for (mi, pi, count, jacc, wacc) in prims {
        let jct = json["accessors"][jacc]["componentType"]
            .as_u64()
            .unwrap_or(5123);
        let wct = json["accessors"][wacc]["componentType"]
            .as_u64()
            .unwrap_or(5126);
        let jnorm = json["accessors"][jacc]["normalized"].as_bool() == Some(true);
        let wnorm = json["accessors"][wacc]["normalized"].as_bool() == Some(true);
        let slice = &weights[cursor..cursor + count];
        cursor += count;

        // joints：UNSIGNED_BYTE / UNSIGNED_SHORT 都支持，其它类型一律升到 SHORT
        let (jct, jbytes) = match jct {
            5121 => (5121u64, 1usize),
            _ => (5123u64, 2usize),
        };
        let aligned = (bin.len() + 3) & !3;
        bin.resize(aligned, 0);
        let j_off = bin.len();
        for w in slice {
            let mut slots = [0u16; 4];
            for (k, inf) in w.iter().take(4).enumerate() {
                slots[k] = bone_to_joint.get(inf.bone as usize).copied().unwrap_or(0);
            }
            for j in slots {
                if jbytes == 1 {
                    bin.push(j.min(255) as u8);
                } else {
                    bin.extend_from_slice(&j.to_le_bytes());
                }
            }
        }
        let j_len = bin.len() - j_off;

        let aligned = (bin.len() + 3) & !3;
        bin.resize(aligned, 0);
        let w_off = bin.len();
        for w in slice {
            let mut vals = [0f32; 4];
            for (k, inf) in w.iter().take(4).enumerate() {
                vals[k] = inf.weight;
            }
            match wct {
                5126 => {
                    for v in vals {
                        bin.extend_from_slice(&v.to_le_bytes());
                    }
                }
                5121 => {
                    for q in quantize_weight_row(&vals, 255) {
                        bin.push(q as u8);
                    }
                }
                5123 => {
                    for q in quantize_weight_row(&vals, 65535) {
                        bin.extend_from_slice(&(q as u16).to_le_bytes());
                    }
                }
                _ => {
                    return Err(Error::Gltf(format!(
                        "weight patch: WEIGHTS_0 的 componentType {wct} 不支持"
                    )))
                }
            }
        }
        let w_len = bin.len() - w_off;

        let views = json["bufferViews"].as_array().unwrap().len();
        {
            let list = json["bufferViews"].as_array_mut().unwrap();
            list.push(json!({
                "buffer": 0,
                "byteOffset": j_off,
                "byteLength": j_len,
                "target": 34962,
            }));
            list.push(json!({
                "buffer": 0,
                "byteOffset": w_off,
                "byteLength": w_len,
                "target": 34962,
            }));
        }

        // 换 bufferView，清掉旧的 byteOffset / min / max（值域变了，留着会误导校验器）
        for (acc, view, ct, norm) in [(jacc, views, jct, jnorm), (wacc, views + 1, wct, wnorm)] {
            let a = &mut json["accessors"][acc];
            a["bufferView"] = json!(view);
            a["componentType"] = json!(ct);
            if norm {
                a["normalized"] = json!(true);
            }
            if let Some(obj) = a.as_object_mut() {
                obj.remove("byteOffset");
                obj.remove("min");
                obj.remove("max");
                obj.remove("sparse");
            }
        }

        json["meshes"][mi]["primitives"][pi]["attributes"]["JOINTS_0"] = json!(jacc);
        json["meshes"][mi]["primitives"][pi]["attributes"]["WEIGHTS_0"] = json!(wacc);
    }

    json["buffers"][0]["byteLength"] = json!(bin.len());
    Ok(())
}

#[cfg(test)]
#[path = "glb_write_tests.rs"]
mod tests;

/// head 子域 UV（`TEXCOORD_2`）的定域 / 注入回归测试。
// 只在测试构建里挂进来：这些用例用的是本模块的私有构造函数与 `#[test]` 函数，
// 非测试构建时整文件只剩 fixture，会按死代码报警告。
#[cfg(test)]
#[path = "head_uv_tests.rs"]
mod head_uv_tests;
