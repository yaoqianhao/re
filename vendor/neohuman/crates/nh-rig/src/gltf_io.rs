//! GLB 侧的唯一收口：静态网格读入 + 带 skin 的 GLB 写出。
//!
//! 这两件事原本写在 `nh-studio` 的 `--rig` 模块里，只有 GUI 用得到；现在搬到 `nh-rig`，
//! CLI（`nh bind`）、GUI、批处理脚本共用同一份实现，避免「读法一处、写法一处」漂移。
//!
//! - [`load_static_mesh`]：只认 `POSITION / NORMAL / TEXCOORD_0 / indices`，`skins` /
//!   `JOINTS_0` / `WEIGHTS_0` 全部无视（从零绑定）；静态网格按节点世界矩阵把顶点搬到世界空间，
//!   带 `skin` 的网格则保持原样（glTF 2.0 规定顶点与 `inverseBindMatrices` 同处 skin 空间）。
//! - [`export_rigged`]：网格顶点原样 + 91 骨节点（bone 索引 == 节点索引）+ `skins/joints/
//!   inverseBindMatrices` + `JOINTS_0/WEIGHTS_0`，材质用中性单色（材质/贴图不迁移）。

use glam::{Mat4, Vec2, Vec3, Vec4};
use nh_io::GlbFile;
use nh_mesh::{MeshLod, MeshSection, SkeletalMesh, Vertex};
use nh_skeleton::Skeleton;
use serde_json::{json, Value};

/// 静态网格的读取统计。
#[derive(Debug, Clone, Copy, Default)]
pub struct StaticStats {
    pub primitives: usize,
    pub morphs: usize,
}

/// 读静态人形网格：只认 POSITION / NORMAL / TEXCOORD_0 / indices，
/// 遇到 `skins` / `JOINTS_0` / `WEIGHTS_0` 全部无视（本模式从零绑定）。
pub fn load_static_mesh(
    glb: &GlbFile,
    asset_name: &str,
) -> Result<(SkeletalMesh, StaticStats), String> {
    let nodes = glb.array("nodes");
    let meshes = glb.array("meshes");
    if meshes.is_empty() {
        return Err("输入 GLB 没有 meshes，不是网格资产".to_string());
    }

    // 网格节点：取第一个挂着 mesh 的节点。带 `skin` 的网格按 glTF 2.0 规定忽略节点变换
    // （顶点与 inverseBindMatrices 同处 skin 空间，再乘一次世界矩阵会把整个模型搬歪）；
    // 只有静态网格才按节点（含祖先）的世界变换把顶点搬到世界空间，
    // 这样骨架（在顶点所处的空间里拟合）与网格不会错位。
    let mut parent: Vec<Option<usize>> = vec![None; nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        if let Some(children) = node["children"].as_array() {
            for child in children {
                if let Some(slot) = child.as_u64().map(|v| v as usize) {
                    if slot < parent.len() {
                        parent[slot] = Some(index);
                    }
                }
            }
        }
    }
    let mut lod = MeshLod::new();
    let mut stats = StaticStats::default();

    // 网格节点：不止第一个。人形资产常把一个角色拆成 body / 眼 / 齿 / 衣物 多个
    // 节点共用一套 skin，只取第一个会只剩躯干（实测 mote3 丢了眼睛、牙齿和两件
    // 衣物，绑完的脸就是块光板）。共用 skin 时顶点都在同一 skin 空间，按 glTF 2.0
    // 规定忽略节点变换；只有静态网格才按节点（含祖先）的世界变换把顶点搬到世界
    // 空间，这样骨架（在顶点所处的空间里拟合）与网格不会错位。
    let mut targets: Vec<(usize, Mat4)> = Vec::new();
    let mut skin_seen: Option<usize> = None;
    for (node_index, node) in nodes.iter().enumerate() {
        if node["mesh"].is_null() {
            continue;
        }
        let skin = node["skin"].as_u64().map(|v| v as usize);
        match (skin, skin_seen) {
            (Some(first), None) => skin_seen = Some(first),
            (Some(other), Some(first)) if other != first => continue,
            _ => {}
        }
        let mesh_index = node["mesh"].as_u64().unwrap_or(0) as usize;
        // 混入第二套 skin 的空间会把那批顶点搬歪，直接跳过。
        if skin.is_some() && skin_seen != skin {
            continue;
        }
        let world = if skin.is_some() {
            Mat4::IDENTITY
        } else {
            node_world_matrix(nodes, &parent, node_index)
        };
        targets.push((mesh_index, world));
    }
    if targets.is_empty() {
        targets.push((0, Mat4::IDENTITY));
    }

    for (mesh_index, world) in targets {
        let mesh_def = meshes.get(mesh_index).ok_or_else(|| {
            format!(
                "GLB 的 node.mesh = {mesh_index} 超出 meshes 范围 {}",
                meshes.len()
            )
        })?;

        let identity = world.abs_diff_eq(Mat4::IDENTITY, 1e-6);
        let normal_matrix = world.inverse().transpose();

        let primitives = mesh_def["primitives"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if primitives.is_empty() {
            return Err("mesh[0] 没有任何 primitive".to_string());
        }

        for (prim_index, prim) in primitives.iter().enumerate() {
            let Some(pos_accessor) = prim["attributes"]["POSITION"].as_u64() else {
                return Err(format!("primitive[{prim_index}] 缺 POSITION 属性"));
            };
            let (pos_components, positions) = glb
                .accessor_f32(pos_accessor as usize)
                .map_err(|err| format!("读 primitive[{prim_index}] 的 POSITION 失败：{err}"))?;
            if pos_components != 3 {
                return Err(format!(
                    "primitive[{prim_index}] 的 POSITION 分量是 {pos_components}，应为 3"
                ));
            }
            let count = positions.len() / 3;

            // NORMAL / TEXCOORD_0 缺失时给默认值（自动权重只看位置，法线只影响预览光照）。
            let normals = prim["attributes"]["NORMAL"]
                .as_u64()
                .and_then(|acc| glb.accessor_f32(acc as usize).ok())
                .filter(|(components, _)| *components == 3)
                .map(|(_, data)| data);
            let uvs = prim["attributes"]["TEXCOORD_0"]
                .as_u64()
                .and_then(|acc| glb.accessor_f32(acc as usize).ok())
                .filter(|(components, _)| *components == 2)
                .map(|(_, data)| data);

            let start = lod.vertices.len();
            for vertex_index in 0..count {
                let local = Vec3::new(
                    positions[vertex_index * 3],
                    positions[vertex_index * 3 + 1],
                    positions[vertex_index * 3 + 2],
                );
                let position = if identity {
                    local
                } else {
                    world.transform_point3(local)
                };
                let normal = match normals.as_ref() {
                    Some(data) if data.len() >= vertex_index * 3 + 3 => {
                        let n = Vec3::new(
                            data[vertex_index * 3],
                            data[vertex_index * 3 + 1],
                            data[vertex_index * 3 + 2],
                        );
                        let n = if identity {
                            n
                        } else {
                            normal_matrix.transform_vector3(n)
                        };
                        if n.length_squared() > 1e-12 {
                            n.normalize()
                        } else {
                            Vec3::Y
                        }
                    }
                    _ => Vec3::Y,
                };
                let uv = match uvs.as_ref() {
                    Some(data) if data.len() >= vertex_index * 2 + 2 => {
                        Vec2::new(data[vertex_index * 2], data[vertex_index * 2 + 1])
                    }
                    _ => Vec2::ZERO,
                };
                lod.vertices.push(Vertex {
                    position,
                    normal,
                    tangent: Vec4::new(1.0, 0.0, 0.0, 1.0),
                    uv,
                });
            }

            // 索引统一成「以整个 LOD 为基准的全局索引」，与 nh-io 的 import 保持一致。
            let indices: Vec<u32> = match prim["indices"].as_u64() {
                Some(acc) => {
                    let data = glb
                        .accessor_u32(acc as usize)
                        .map_err(|err| {
                            format!("读 primitive[{prim_index}] 的 indices 失败：{err}")
                        })?
                        .1;
                    data.into_iter().map(|v| v + start as u32).collect()
                }
                None => (0..count as u32).map(|v| v + start as u32).collect(),
            };
            lod.sections.push(MeshSection {
                material: prim["material"].as_u64().unwrap_or(0) as u16,
                indices,
                bone_map: Vec::new(),
            });

            stats.primitives += 1;
            stats.morphs += prim["targets"].as_array().map_or(0, Vec::len);
        }
    }

    if lod.vertices.is_empty() {
        return Err("输入 GLB 的网格没有任何顶点".to_string());
    }

    let mut mesh = SkeletalMesh::new(asset_name.to_string(), asset_name.to_string());
    lod.weights = vec![Default::default(); lod.vertices.len()];
    mesh.lods = vec![lod];
    Ok((mesh, stats))
}

/// 节点世界变换：沿父链从根往自身乘。
fn node_world_matrix(nodes: &[Value], parent: &[Option<usize>], index: usize) -> Mat4 {
    let mut chain = vec![index];
    let mut cursor = index;
    let mut guard = 0usize;
    while let Some(up) = parent.get(cursor).copied().flatten() {
        chain.push(up);
        cursor = up;
        guard += 1;
        if guard > nodes.len() {
            break;
        }
    }
    let mut matrix = Mat4::IDENTITY;
    for &node_index in chain.iter().rev() {
        let node = &nodes[node_index];
        let local = match node["matrix"].as_array() {
            Some(values) if values.len() == 16 => {
                let mut cols = [0.0f32; 16];
                for (slot, value) in cols.iter_mut().zip(values.iter()) {
                    *slot = value.as_f64().unwrap_or(0.0) as f32;
                }
                Mat4::from_cols_array(&cols)
            }
            _ => {
                let translation = read_f32x3(&node["translation"]).unwrap_or(Vec3::ZERO);
                let scale = read_f32x3(&node["scale"]).unwrap_or(Vec3::ONE);
                let rotation = match node["rotation"].as_array() {
                    Some(values) if values.len() == 4 => glam::Quat::from_xyzw(
                        values[0].as_f64().unwrap_or(0.0) as f32,
                        values[1].as_f64().unwrap_or(0.0) as f32,
                        values[2].as_f64().unwrap_or(0.0) as f32,
                        values[3].as_f64().unwrap_or(1.0) as f32,
                    )
                    .normalize(),
                    _ => glam::Quat::IDENTITY,
                };
                Mat4::from_scale_rotation_translation(scale, rotation, translation)
            }
        };
        matrix *= local;
    }
    matrix
}

fn read_f32x3(value: &Value) -> Option<Vec3> {
    let array = value.as_array()?;
    if array.len() != 3 {
        return None;
    }
    Some(Vec3::new(
        array[0].as_f64()? as f32,
        array[1].as_f64()? as f32,
        array[2].as_f64()? as f32,
    ))
}

/// 拼 GLB：bin 块按 4 字节对齐，accessor / bufferView 一一对应。
pub struct Builder {
    /// 二进制块（各 bufferView 依次追加，已按 4 字节对齐）。
    pub bin: Vec<u8>,
    /// 已登记的 bufferView。
    pub views: Vec<Value>,
    /// 已登记的 accessor。
    pub accessors: Vec<Value>,
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    pub fn new() -> Self {
        Self {
            bin: Vec::new(),
            views: Vec::new(),
            accessors: Vec::new(),
        }
    }

    pub fn push_view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut view = json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": bytes.len(),
        });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.views.push(view);
        self.views.len() - 1
    }

    pub fn push_accessor(
        &mut self,
        view: usize,
        component_type: u32,
        count: usize,
        kind: &str,
        min: Option<Value>,
        max: Option<Value>,
    ) -> usize {
        let mut accessor = json!({
            "bufferView": view,
            "componentType": component_type,
            "count": count,
            "type": kind,
        });
        if let Some(min) = min {
            accessor["min"] = min;
        }
        if let Some(max) = max {
            accessor["max"] = max;
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    pub fn push_f32(
        &mut self,
        data: &[f32],
        components: usize,
        kind: &str,
        with_bounds: bool,
    ) -> usize {
        let mut bytes = Vec::with_capacity(data.len() * 4);
        for value in data {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let view = self.push_view(&bytes, Some(34962));
        let count = data.len() / components.max(1);
        let (min, max) = if with_bounds {
            let mut min = vec![f32::INFINITY; components];
            let mut max = vec![f32::NEG_INFINITY; components];
            for chunk in data.chunks_exact(components.max(1)) {
                for (slot, value) in chunk.iter().enumerate() {
                    min[slot] = min[slot].min(*value);
                    max[slot] = max[slot].max(*value);
                }
            }
            (
                Some(json!(min.iter().map(|v| *v as f64).collect::<Vec<_>>())),
                Some(json!(max.iter().map(|v| *v as f64).collect::<Vec<_>>())),
            )
        } else {
            (None, None)
        };
        self.push_accessor(view, 5126, count, kind, min, max)
    }

    fn push_mat4(&mut self, matrices: &[Mat4]) -> usize {
        let mut data = Vec::with_capacity(matrices.len() * 16);
        for matrix in matrices {
            data.extend_from_slice(&matrix.to_cols_array());
        }
        let mut bytes = Vec::with_capacity(data.len() * 4);
        for value in &data {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let view = self.push_view(&bytes, None);
        self.push_accessor(view, 5126, matrices.len(), "MAT4", None, None)
    }

    pub fn push_u16x4(&mut self, data: &[[u16; 4]]) -> usize {
        let mut bytes = Vec::with_capacity(data.len() * 8);
        for quad in data {
            for value in quad {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        let view = self.push_view(&bytes, Some(34962));
        self.push_accessor(view, 5123, data.len(), "VEC4", None, None)
    }

    pub fn push_indices(&mut self, data: &[u32]) -> usize {
        let mut bytes = Vec::with_capacity(data.len() * 4);
        for value in data {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let view = self.push_view(&bytes, Some(34963));
        self.push_accessor(view, 5125, data.len(), "SCALAR", None, None)
    }
}

/// 把绑定结果写成 GLB 字节：网格（原样顶点）+ 91 骨节点 + skin/IBM。
///
/// 这一版**只带一张单色材质**：适合「从零绑一具无贴图网格」。源资产自带贴图时请用
/// [`export_rigged_textured`]，否则绑完就成了白模（脸、衣服的真实颜色全丢）。
pub fn export_rigged(mesh: &SkeletalMesh, skeleton: &Skeleton) -> Result<Vec<u8>, String> {
    let lod = mesh
        .lods
        .first()
        .ok_or_else(|| "网格没有 LOD0，无法导出".to_string())?;
    if lod.vertices.len() != lod.weights.len() {
        return Err(format!(
            "权重数与顶点数不一致（{} vs {}），绑定没有完整落地",
            lod.weights.len(),
            lod.vertices.len()
        ));
    }

    let mut positions = Vec::with_capacity(lod.vertices.len() * 3);
    let mut normals = Vec::with_capacity(lod.vertices.len() * 3);
    let mut uvs = Vec::with_capacity(lod.vertices.len() * 2);
    for vertex in &lod.vertices {
        positions.extend_from_slice(&[vertex.position.x, vertex.position.y, vertex.position.z]);
        normals.extend_from_slice(&[vertex.normal.x, vertex.normal.y, vertex.normal.z]);
        uvs.extend_from_slice(&[vertex.uv.x, vertex.uv.y]);
    }

    let mut joints: Vec<[u16; 4]> = Vec::with_capacity(lod.weights.len());
    let mut weights: Vec<f32> = Vec::with_capacity(lod.weights.len() * 4);
    for slot in &lod.weights {
        let mut bone_slots = [0u16; 4];
        let mut weight_slots = [0.0f32; 4];
        for (index, influence) in slot.iter().take(4).enumerate() {
            bone_slots[index] = influence.bone;
            weight_slots[index] = influence.weight;
        }
        joints.push(bone_slots);
        weights.extend_from_slice(&weight_slots);
    }

    let mut indices: Vec<u32> = Vec::new();
    for section in &lod.sections {
        indices.extend_from_slice(&section.indices);
    }

    let mut builder = Builder::new();
    let position_accessor = builder.push_f32(&positions, 3, "VEC3", true);
    let normal_accessor = builder.push_f32(&normals, 3, "VEC3", false);
    let uv_accessor = builder.push_f32(&uvs, 2, "VEC2", false);
    let joints_accessor = builder.push_u16x4(&joints);
    let weights_accessor = builder.push_f32(&weights, 4, "VEC4", false);
    let index_accessor = builder.push_indices(&indices);
    let ibm_accessor = builder.push_mat4(skeleton.inverse_bind());

    // 骨骼节点：bone 索引 == 节点索引，于是 JOINTS_0 里的骨号可直接当节点号用。
    let bones = skeleton.bones();
    let mut node_json: Vec<Value> = Vec::with_capacity(bones.len() + 1);
    for (index, bone) in bones.iter().enumerate() {
        let index = index as u16;
        let children: Vec<usize> = bones
            .iter()
            .enumerate()
            .filter(|(_, other)| other.parent == Some(index))
            .map(|(child_index, _)| child_index)
            .collect();
        let mut node = json!({
            "name": bone.name,
            "translation": [
                bone.rest_local.translation.x,
                bone.rest_local.translation.y,
                bone.rest_local.translation.z,
            ],
            "rotation": [
                bone.rest_local.rotation.x,
                bone.rest_local.rotation.y,
                bone.rest_local.rotation.z,
                bone.rest_local.rotation.w,
            ],
            "scale": [
                bone.rest_local.scale.x,
                bone.rest_local.scale.y,
                bone.rest_local.scale.z,
            ],
        });
        if !children.is_empty() {
            node["children"] = json!(children);
        }
        node_json.push(node);
    }
    let mesh_node_index = bones.len();
    node_json.push(json!({
        "name": format!("{}_mesh", mesh.name),
        "mesh": 0,
        "skin": 0,
    }));

    let mut scene_nodes: Vec<usize> = skeleton
        .root_bones()
        .into_iter()
        .map(|index| index as usize)
        .collect();
    scene_nodes.push(mesh_node_index);
    let joints: Vec<usize> = (0..bones.len()).collect();
    let skeleton_root = scene_nodes.first().copied().unwrap_or(0);

    let json_tree = json!({
        "asset": { "version": "2.0", "generator": "neohuman-studio --rig" },
        "scene": 0,
        "scenes": [ { "name": "rigged", "nodes": scene_nodes } ],
        "nodes": node_json,
        "meshes": [ {
            "name": format!("{}_rigged", mesh.name),
            "primitives": [ {
                "attributes": {
                    "POSITION": position_accessor,
                    "NORMAL": normal_accessor,
                    "TEXCOORD_0": uv_accessor,
                    "JOINTS_0": joints_accessor,
                    "WEIGHTS_0": weights_accessor,
                },
                "indices": index_accessor,
                "material": 0,
                "mode": 4,
            } ],
        } ],
        "materials": [ {
            "name": "rigged_default",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.82, 0.84, 0.88, 1.0],
                "metallicFactor": 0.0,
                "roughnessFactor": 0.6,
            },
            "doubleSided": true,
        } ],
        "skins": [ {
            "name": skeleton.name(),
            "joints": joints,
            "skeleton": skeleton_root,
            "inverseBindMatrices": ibm_accessor,
        } ],
        "accessors": builder.accessors,
        "bufferViews": builder.views,
        "buffers": [ { "byteLength": builder.bin.len() } ],
    });

    let file = GlbFile {
        json: json_tree,
        bin: builder.bin,
        version: 2,
    };
    nh_io::glb_to_bytes(&file.json, &file.bin).map_err(|err| format!("打包 GLB 失败：{err}"))
}

/// 把绑定结果写成 GLB 字节，并**沿用源资产的材质与贴图**。
///
/// `--rig` 的常规产物只有一个灰色材质，于是任何自带贴图的外部资产（mote3 这种
/// 16 材质 / 6 张 JPEG 的写实男模）绑完就成白模。这里把源 GLB 的
/// `materials / textures / images / samplers` 整表搬到产物里，贴图字节重新落到
/// 新的 BIN，UV 是原样搬过来的，所以颜色一一对上。
///
/// 每个 mesh section 出一个 primitive（按 section 的材质槽），不再把所有面糊进
/// 一个单材质 primitive。
pub fn export_rigged_textured(
    mesh: &SkeletalMesh,
    skeleton: &Skeleton,
    source: &GlbFile,
) -> Result<Vec<u8>, String> {
    if source.array("materials").is_empty() {
        return export_rigged(mesh, skeleton);
    }
    let lod = mesh
        .lods
        .first()
        .ok_or_else(|| "网格没有 LOD0，无法导出".to_string())?;
    if lod.vertices.len() != lod.weights.len() {
        return Err(format!(
            "权重数与顶点数不一致（{} vs {}），绑定没有完整落地",
            lod.weights.len(),
            lod.vertices.len()
        ));
    }

    let mut builder = Builder::new();
    let ibm_accessor = builder.push_mat4(skeleton.inverse_bind());

    // 顶点按 section 切片：每个 primitive 只能引用自己那份 POSITION。
    // 把 20 个 primitive 全指向同一份 66114 顶点，导入端按 primitive 读 POSITION 会
    // 把顶点复制 20 份（实测 1,322,280 顶点 = 66114×20），几何重复绘制、权重也乱。
    let mut sections: Vec<(u16, Vec<u32>, Vec<u32>)> = Vec::new();
    for section in &lod.sections {
        if section.indices.is_empty() {
            continue;
        }
        let mut remap: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let mut local_vertices: Vec<u32> = Vec::new();
        let mut local_indices: Vec<u32> = Vec::with_capacity(section.indices.len());
        for &global in &section.indices {
            let slot = *remap.entry(global).or_insert_with(|| {
                local_vertices.push(global);
                (local_vertices.len() - 1) as u32
            });
            local_indices.push(slot);
        }
        sections.push((section.material, local_vertices, local_indices));
    }

    // 贴图字节搬到新 BIN：源 GLB 的 bufferView 偏移只对源 BIN 有意义。
    let source_views = source.array("bufferViews").to_vec();
    let mut images = source.array("images").to_vec();
    for image in images.iter_mut() {
        let Some(view_index) = image["bufferView"].as_u64() else {
            continue;
        };
        let Some(view) = source_views.get(view_index as usize) else {
            continue;
        };
        let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
        if length == 0 || offset.saturating_add(length) > source.bin.len() {
            continue;
        }
        let view_index = builder.push_view(&source.bin[offset..offset + length], None);
        image["bufferView"] = json!(view_index);
    }
    let textures = source.array("textures").to_vec();
    let samplers = source.array("samplers").to_vec();

    // 每个 section 一个 primitive，材质槽沿用源表（导入时材质索引就是全局的）。
    let mut primitives: Vec<Value> = Vec::new();
    for (material, local_vertices, local_indices) in &sections {
        let mut positions: Vec<f32> = Vec::with_capacity(local_vertices.len() * 3);
        for &v in local_vertices {
            let vertex = &lod.vertices[v as usize];
            positions.extend_from_slice(&[vertex.position.x, vertex.position.y, vertex.position.z]);
        }
        let mut normals: Vec<f32> = Vec::with_capacity(local_vertices.len() * 3);
        for &v in local_vertices {
            let vertex = &lod.vertices[v as usize];
            normals.extend_from_slice(&[vertex.normal.x, vertex.normal.y, vertex.normal.z]);
        }
        let mut uvs: Vec<f32> = Vec::with_capacity(local_vertices.len() * 2);
        for &v in local_vertices {
            let vertex = &lod.vertices[v as usize];
            uvs.extend_from_slice(&[vertex.uv.x, vertex.uv.y]);
        }
        let mut joints: Vec<[u16; 4]> = Vec::with_capacity(local_vertices.len());
        let mut weights: Vec<f32> = Vec::with_capacity(local_vertices.len() * 4);
        for &v in local_vertices {
            let slot = &lod.weights[v as usize];
            let mut bones = [0u16; 4];
            let mut values = [0.0f32; 4];
            for (index, influence) in slot.iter().take(4).enumerate() {
                bones[index] = influence.bone;
                values[index] = influence.weight;
            }
            joints.push(bones);
            weights.extend_from_slice(&values);
        }
        let position_accessor = builder.push_f32(&positions, 3, "VEC3", true);
        let normal_accessor = builder.push_f32(&normals, 3, "VEC3", false);
        let uv_accessor = builder.push_f32(&uvs, 2, "VEC2", false);
        let joints_accessor = builder.push_u16x4(&joints);
        let weights_accessor = builder.push_f32(&weights, 4, "VEC4", false);
        let index_accessor = builder.push_indices(local_indices);
        primitives.push(json!({
            "attributes": {
                "POSITION": position_accessor,
                "NORMAL": normal_accessor,
                "TEXCOORD_0": uv_accessor,
                "JOINTS_0": joints_accessor,
                "WEIGHTS_0": weights_accessor,
            },
            "indices": index_accessor,
            "material": material,
            "mode": 4,
        }));
    }
    if primitives.is_empty() {
        return Err("网格没有任何 section，无法导出".to_string());
    }

    let bones = skeleton.bones();
    let mut node_json: Vec<Value> = Vec::with_capacity(bones.len() + 1);
    for (index, bone) in bones.iter().enumerate() {
        let index_u16 = index as u16;
        let children: Vec<usize> = bones
            .iter()
            .enumerate()
            .filter(|(_, other)| other.parent == Some(index_u16))
            .map(|(child_index, _)| child_index)
            .collect();
        let mut node = json!({
            "name": bone.name,
            "translation": [
                bone.rest_local.translation.x,
                bone.rest_local.translation.y,
                bone.rest_local.translation.z,
            ],
            "rotation": [
                bone.rest_local.rotation.x,
                bone.rest_local.rotation.y,
                bone.rest_local.rotation.z,
                bone.rest_local.rotation.w,
            ],
            "scale": [
                bone.rest_local.scale.x,
                bone.rest_local.scale.y,
                bone.rest_local.scale.z,
            ],
        });
        if !children.is_empty() {
            node["children"] = json!(children);
        }
        node_json.push(node);
    }
    let mesh_node_index = bones.len();
    node_json.push(json!({
        "name": format!("{}_mesh", mesh.name),
        "mesh": 0,
        "skin": 0,
    }));

    let mut scene_nodes: Vec<usize> = skeleton
        .root_bones()
        .into_iter()
        .map(|index| index as usize)
        .collect();
    scene_nodes.push(mesh_node_index);
    let joints: Vec<usize> = (0..bones.len()).collect();
    let skeleton_root = scene_nodes.first().copied().unwrap_or(0);

    let mut json_tree = json!({
        "asset": { "version": "2.0", "generator": "neohuman-studio --rig" },
        "scene": 0,
        "scenes": [ { "name": "rigged", "nodes": scene_nodes } ],
        "nodes": node_json,
        "meshes": [ {
            "name": format!("{}_rigged", mesh.name),
            "primitives": primitives,
        } ],
        "materials": source.array("materials").to_vec(),
        "textures": textures,
        "images": images,
        "skins": [ {
            "name": skeleton.name(),
            "joints": joints,
            "skeleton": skeleton_root,
            "inverseBindMatrices": ibm_accessor,
        } ],
        "accessors": builder.accessors,
        "bufferViews": builder.views,
        "buffers": [ { "byteLength": builder.bin.len() } ],
    });
    if !samplers.is_empty() {
        json_tree["samplers"] = json!(samplers);
    }
    if let Some(used) = source.json.get("extensionsUsed") {
        json_tree["extensionsUsed"] = used.clone();
    }

    let file = GlbFile {
        json: json_tree,
        bin: builder.bin,
        version: 2,
    };
    nh_io::glb_to_bytes(&file.json, &file.bin).map_err(|err| format!("打包 GLB 失败：{err}"))
}
