//! 导入：glTF/GLB → 内部 `SkeletalMesh` + `Skeleton` + `AnimSequence`。
//!
//! 关键点（UE 兼容性）：
//! 1. **骨骼索引按父先子后重排**。glTF 的 `skin.joints` 顺序由导出器决定，
//!    未必父先子后；UE 的 `FReferenceSkeleton` 依赖该顺序做单趟求值。
//!    因此这里做拓扑排序，并维护 `skin joint index → BoneIndex` 映射，
//!    蒙皮权重与动画通道全部重映射。
//! 2. **保留 glTF 空间（Y-up、米）**，不在此处转 UE 空间。跨引擎转换放在导出/
//!    打包阶段做，避免"导入转一次、导出再转一次"导致的漂移。
//! 3. **多 primitive 合并为一个 LOD 的多个 section**，与 UE 的材质槽/section 同构。

use crate::glb::GlbFile;
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use nh_anim::{AnimSequence, BoneTrack, Interpolation, MorphTrack, QuatKey, ScalarKey, Vec3Key};
use nh_core::{BoneIndex, Error, Result, Transform};
use nh_face::FaceRig;
use nh_mesh::{Material, MeshLod, MeshSection, MorphTarget, SkeletalMesh, SkinWeights, Vertex};
use nh_skeleton::{BoneBuilder, Skeleton};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

/// 外部图片引用（贴图解码交给渲染后端）。
#[derive(Clone, Debug, Default)]
pub struct ImageRef {
    pub name: String,
    pub mime: Option<String>,
    pub uri: Option<String>,
    pub buffer_view: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct ImportOptions {
    pub import_animations: bool,
    /// 导入后立即挂载 `face_*` 面部骨骼子树。
    pub install_face: bool,
    pub head_bone: String,
    /// 面部骨骼偏移缩放（按头骨尺寸调整）。
    pub face_scale: f32,
    /// 自动生成 UE 常用 socket（weapon_r / camera / backpack 等）。
    pub install_sockets: bool,
    /// 允许导入完全没有 `skins` 的静态网格（骨架为空）。
    ///
    /// 为 "先载入静态人形网格、再自动绑预设骨骼" 这条流程开的口子；默认关闭，
    /// 普通导入路径仍然把"没有 skin"当成错误，避免误把静态道具当骨骼资产。
    pub allow_static: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            import_animations: true,
            install_face: false,
            head_bone: "head".into(),
            face_scale: 1.0,
            install_sockets: false,
            allow_static: false,
        }
    }
}

/// 一次导入的完整结果。
/// 导入侧合并域的权威布局条目：`(glTF mesh 序号, 在合并顶点域里的起点, 顶点数)`。
///
/// glTF 的 morph 是 per-mesh 的，而捏脸/体型烘焙是在导入侧**合并后的 LOD**上做的，
/// 这层布局就是两者之间唯一的换算表，写盘时按它分段注入。
pub type MeshDomainSegment = (usize, usize, usize);

/// [`import_mesh`] 的产出：合并网格 + morph 键名 + 顶点域布局。
type MeshImport = (SkeletalMesh, Vec<String>, Vec<MeshDomainSegment>);

pub struct ImportedAsset {
    pub skeleton: Skeleton,
    pub mesh: SkeletalMesh,
    pub animations: Vec<AnimSequence>,
    pub images: Vec<ImageRef>,
    pub face_rig: Option<FaceRig>,
    pub generator: Option<String>,
    /// 各源 mesh 在合并后的 LOD 顶点域中的位置：`(gltf mesh 索引, 起始顶点, 顶点数)`，
    /// 按**实际拼接顺序**排列（= 带 skin 的节点顺序，不等于 mesh 索引序）。
    ///
    /// 存在的意义：bake 出来的 morph target 顶点序是这条合并域（mote3 = 7 个 mesh 共
    /// 66114 顶点），而注入只能落在单个 mesh 上（body 15916）。有这张表，写盘侧就能精确
    /// 切段，不必靠「mesh 索引升序累加」这种在节点顺序不同的资产上会错位的假设。
    pub mesh_domain: Vec<MeshDomainSegment>,
}

impl ImportedAsset {
    /// 指定源 mesh 在合并顶点域中的 `(起始顶点, 顶点数)`。
    pub fn mesh_domain_of(&self, gltf_mesh: usize) -> Option<(usize, usize)> {
        self.mesh_domain
            .iter()
            .find(|(m, _, _)| *m == gltf_mesh)
            .map(|(_, start, count)| (*start, *count))
    }

    pub fn summary(&self) -> String {
        format!(
            "skeleton={} bones={} | mesh={} verts={} tris={} sections={} morphs={} materials={} | anims={} | images={}",
            self.skeleton.name(),
            self.skeleton.len(),
            self.mesh.name,
            self.mesh.vertex_count(),
            self.mesh.triangle_count(),
            self.mesh.lod0().sections.len(),
            self.mesh.lod0().morph_targets.len(),
            self.mesh.materials.len(),
            self.animations.len(),
            self.images.len()
        )
    }
}

pub fn import_path(path: impl AsRef<Path>, options: ImportOptions) -> Result<ImportedAsset> {
    let glb = GlbFile::from_path(path)?;
    import_glb(&glb, options)
}

pub fn import_glb(glb: &GlbFile, options: ImportOptions) -> Result<ImportedAsset> {
    let nodes = glb.array("nodes");
    if nodes.is_empty() {
        return Err(Error::Gltf("no nodes in file".into()));
    }

    // ---- 节点父子关系 ----
    let mut parent_of: HashMap<usize, usize> = HashMap::new();
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        if let Some(list) = n["children"].as_array() {
            for c in list {
                if let Some(ci) = c.as_u64() {
                    parent_of.insert(ci as usize, i);
                    children.entry(i).or_default().push(ci as usize);
                }
            }
        }
    }

    // ---- skin ----
    // 静态网格（没有任何 `skins`）在 `allow_static` 下也放行：骨架为空，属于
    // "先捏脸 / 后绑骨" 的合法中间态。默认仍然拒绝，免得普通导入路径把静态物件
    // 当成骨骼资产吃进去。
    let skin = glb.array("skins").first();
    if skin.is_none() && !options.allow_static {
        return Err(Error::Gltf("no skin in file (not a skeletal mesh)".into()));
    }
    let joints: Vec<usize> = skin
        .and_then(|skin| skin["joints"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_u64().map(|x| x as usize))
                .collect()
        })
        .unwrap_or_default();
    if joints.is_empty() && !options.allow_static {
        return Err(Error::Gltf("skin has no joints".into()));
    }
    let joint_set: HashSet<usize> = joints.iter().copied().collect();

    // ---- 拓扑排序（父先子后） ----
    let mut order: Vec<usize> = Vec::with_capacity(joints.len());
    let mut visited: HashSet<usize> = HashSet::new();
    let mut queue: VecDeque<usize> = joints
        .iter()
        .copied()
        .filter(|j| match parent_of.get(j) {
            Some(p) => !joint_set.contains(p),
            None => true,
        })
        .collect();
    while let Some(j) = queue.pop_front() {
        if !visited.insert(j) {
            continue;
        }
        order.push(j);
        if let Some(ch) = children.get(&j) {
            for &c in ch {
                if joint_set.contains(&c) && !visited.contains(&c) {
                    queue.push_back(c);
                }
            }
        }
    }
    if order.len() != joints.len() {
        return Err(Error::Gltf(format!(
            "skeleton graph is not a tree: ordered {} of {} joints (cycle?)",
            order.len(),
            joints.len()
        )));
    }

    // ---- 建骨 ----
    let skeleton_name = skin
        .and_then(|skin| skin["name"].as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "Skeleton".to_string());
    let mut builder = BoneBuilder::new();
    let mut bone_of_node: HashMap<usize, BoneIndex> = HashMap::new();
    for &node in &order {
        let local = node_local(&nodes[node])?;
        let parent = parent_of
            .get(&node)
            .filter(|p| joint_set.contains(p))
            .and_then(|p| bone_of_node.get(p).copied());
        let name = nodes[node]["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("joint_{node}"));
        let idx = builder.push(name, parent.map(|p| p as usize), local);
        bone_of_node.insert(node, idx as BoneIndex);
    }
    let mut skeleton = builder.build(&skeleton_name)?;

    // skin joint 顺序 → BoneIndex
    let mut bone_of_joint: HashMap<usize, BoneIndex> = HashMap::new();
    for (ji, &node) in joints.iter().enumerate() {
        if let Some(&bone) = bone_of_node.get(&node) {
            bone_of_joint.insert(ji, bone);
        }
    }

    // ---- 网格 ----
    let (mesh, morph_names, mesh_domain) = import_mesh(glb, nodes, &bone_of_joint, &skeleton_name)?;

    // ---- 动画 ----
    // 静态网格没有骨骼，动画通道无从落地；直接跳过，避免下游拿到空骨架动画。
    let animations = if options.import_animations && !skeleton.is_empty() {
        import_animations(glb, &skeleton, &bone_of_node, &joint_set, morph_names.len())?
    } else {
        Vec::new()
    };

    // ---- 贴图引用 ----
    let images = glb
        .array("images")
        .iter()
        .enumerate()
        .map(|(i, img)| ImageRef {
            name: img["name"]
                .as_str()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("image_{i}")),
            mime: img["mimeType"].as_str().map(|s| s.to_string()),
            uri: img["uri"].as_str().map(|s| s.to_string()),
            buffer_view: img["bufferView"].as_u64().map(|v| v as usize),
        })
        .collect();

    // ---- 面部装置 ----
    let face_rig = if options.install_face {
        match skeleton.find(&options.head_bone) {
            Some(_) => Some(FaceRig::install(
                &mut skeleton,
                &options.head_bone,
                options.face_scale,
            )?),
            None => None,
        }
    } else {
        None
    };

    if options.install_sockets {
        skeleton.install_default_sockets();
    }

    Ok(ImportedAsset {
        skeleton,
        mesh,
        animations,
        images,
        face_rig,
        generator: glb.generator().map(|s| s.to_string()),
        mesh_domain,
    })
}

fn node_local(node: &Value) -> Result<Transform> {
    if let Some(m) = node["matrix"].as_array() {
        if m.len() == 16 {
            let mut arr = [0.0f32; 16];
            for (i, v) in m.iter().enumerate() {
                arr[i] = v.as_f64().unwrap_or(0.0) as f32;
            }
            return Ok(Transform::from_mat4(&Mat4::from_cols_array(&arr)));
        }
        return Err(Error::Gltf("node.matrix must have 16 elements".into()));
    }
    let t = read_vec3_json(&node["translation"]).unwrap_or(Vec3::ZERO);
    let mut s = Vec3::ONE;
    if let Some(v) = read_vec3_json(&node["scale"]) {
        // 0 缩放会让后续求逆炸掉，做下限保护
        s = Vec3::new(
            v.x.abs().max(1e-6),
            v.y.abs().max(1e-6),
            v.z.abs().max(1e-6),
        );
    }
    let r = node["rotation"]
        .as_array()
        .filter(|a| a.len() == 4)
        .map(|a| {
            Quat::from_xyzw(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
                a[3].as_f64().unwrap_or(1.0) as f32,
            )
            .normalize()
        })
        .unwrap_or(Quat::IDENTITY);
    Ok(Transform::new(t, r, s))
}

fn read_vec3_json(v: &Value) -> Option<Vec3> {
    let a = v.as_array()?;
    if a.len() != 3 {
        return None;
    }
    Some(Vec3::new(
        a[0].as_f64()? as f32,
        a[1].as_f64()? as f32,
        a[2].as_f64()? as f32,
    ))
}

fn attr(prim: &Value, key: &str) -> Option<usize> {
    prim["attributes"][key].as_u64().map(|v| v as usize)
}

fn read_vec3(glb: &GlbFile, index: usize) -> Result<Vec<Vec3>> {
    let (comps, data) = glb.accessor_f32(index)?;
    if comps != 3 {
        return Err(Error::Gltf(format!(
            "accessor {index}: expected VEC3, got {comps} components"
        )));
    }
    Ok(data
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .collect())
}

fn read_vec2(glb: &GlbFile, index: usize) -> Result<Vec<Vec2>> {
    let (comps, data) = glb.accessor_f32(index)?;
    if comps != 2 {
        return Err(Error::Gltf(format!(
            "accessor {index}: expected VEC2, got {comps} components"
        )));
    }
    Ok(data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| Vec2::new(c[0], c[1]))
        .collect())
}

fn import_mesh(
    glb: &GlbFile,
    nodes: &[Value],
    bone_of_joint: &HashMap<usize, BoneIndex>,
    skeleton_name: &str,
) -> Result<MeshImport> {
    let mesh_index = nodes
        .iter()
        .position(|n| !n["mesh"].is_null())
        .ok_or_else(|| Error::Gltf("no mesh attached to any node".into()))?;
    let mesh_node = &nodes[mesh_index];
    let primary_def = glb
        .array("meshes")
        .get(mesh_node["mesh"].as_u64().unwrap_or(0) as usize)
        .cloned()
        .ok_or_else(|| Error::Gltf("mesh index out of range".into()))?;

    let mesh_name = mesh_node["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| primary_def["name"].as_str())
        .unwrap_or("SkeletalMesh")
        .to_string();

    // 同一副 skin 往往拆成多个 mesh 节点：默认男模 mote3 就是 body / eye_l1 / eye_r1 /
    // yachishang / yachixia / daizi / duanku 七个节点共用 skin 0。只吃第一个节点，
    // 脸上就没有眼球和牙齿、身上没有衣饰 —— 皮肤贴图再准也救不回来。
    //
    // 合并是安全的：glTF 的 `materials` 是文件级全局表，各节点 `primitive.material`
    // 直接就是这张表的下标，不需要重映射；权重也指向同一批 joints，按节点顺序累积
    // 到同一条 LOD 即可。按规范，带 skin 的节点其自身 transform 被忽略（顶点由蒙皮
    // 矩阵决定），所以这里也不需要乘节点变换。
    let mesh_nodes: Vec<usize> = {
        let skin = nodes[mesh_index]["skin"].as_u64();
        nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| {
                !n["mesh"].is_null() && (*i == mesh_index || n["skin"].as_u64() == skin)
            })
            .map(|(i, _)| i)
            .collect()
    };
    let mesh_defs: Vec<Value> = mesh_nodes
        .iter()
        .map(|&ni| {
            glb.array("meshes")
                .get(nodes[ni]["mesh"].as_u64().unwrap_or(0) as usize)
                .cloned()
                .ok_or_else(|| Error::Gltf("mesh index out of range".into()))
        })
        .collect::<Result<Vec<_>>>()?;

    // morph target 只存在于主体网格（眼球、牙齿、衣饰没有形态键），单独记住主体段长度。
    let primary_prims = mesh_defs[0]["primitives"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    let mut primitives: Vec<&Value> = Vec::new();
    for def in &mesh_defs {
        if let Some(list) = def["primitives"].as_array() {
            primitives.extend(list.iter());
        }
    }
    if primitives.is_empty() {
        return Err(Error::Gltf("mesh has no primitives".into()));
    }

    let mut lod = MeshLod::new();
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(primitives.len());

    // ---- pass 1: 顶点 ----
    for prim in &primitives {
        let pos_index = attr(prim, "POSITION")
            .ok_or_else(|| Error::Gltf("primitive without POSITION".into()))?;
        let positions = read_vec3(glb, pos_index)?;
        let normals = attr(prim, "NORMAL")
            .map(|i| read_vec3(glb, i))
            .transpose()?;
        let tangents = attr(prim, "TANGENT")
            .map(|i| glb.accessor_f32(i))
            .transpose()?;
        let uvs = attr(prim, "TEXCOORD_0")
            .map(|i| read_vec2(glb, i))
            .transpose()?;
        let joints_attr = attr(prim, "JOINTS_0")
            .map(|i| glb.accessor_u32(i))
            .transpose()?;
        let weights_attr = attr(prim, "WEIGHTS_0")
            .map(|i| glb.accessor_f32(i))
            .transpose()?;

        let start = lod.vertices.len();
        for (i, p) in positions.iter().enumerate() {
            let mut v = Vertex {
                position: *p,
                ..Default::default()
            };
            if let Some(n) = &normals {
                v.normal = n.get(i).copied().unwrap_or(Vec3::Y).normalize_or(Vec3::Y);
            }
            if let Some((comps, data)) = &tangents {
                if *comps == 4 && i * 4 + 3 < data.len() {
                    v.tangent = Vec4::new(
                        data[i * 4],
                        data[i * 4 + 1],
                        data[i * 4 + 2],
                        data[i * 4 + 3],
                    );
                }
            }
            if let Some(uv) = &uvs {
                v.uv = uv.get(i).copied().unwrap_or(Vec2::ZERO);
            }
            lod.vertices.push(v);

            // 权重：joints 是 skin 局部索引，需要映射到重排后的 BoneIndex
            let mut pairs: Vec<(BoneIndex, f32)> = Vec::with_capacity(4);
            if let (Some((jc, jd)), Some((wc, wd))) = (&joints_attr, &weights_attr) {
                let n = (*jc).min(*wc);
                for k in 0..n {
                    let j = jd.get(i * jc + k).copied().unwrap_or(u32::MAX);
                    let w = wd.get(i * wc + k).copied().unwrap_or(0.0);
                    if j == u32::MAX {
                        continue;
                    }
                    if let Some(&bone) = bone_of_joint.get(&(j as usize)) {
                        pairs.push((bone, w));
                    }
                }
            }
            lod.weights.push(SkinWeights::from_pairs(&pairs));
        }
        ranges.push((start, positions.len()));
    }

    // ---- pass 2: section ----
    for (pi, prim) in primitives.iter().enumerate() {
        let (start, count) = ranges[pi];
        let indices = match prim["indices"].as_u64() {
            Some(idx) => {
                let (_, data) = glb.accessor_u32(idx as usize)?;
                data.into_iter().map(|i| i + start as u32).collect()
            }
            None => (0..count as u32).map(|i| i + start as u32).collect(),
        };
        let mut section = MeshSection {
            material: prim["material"].as_u64().unwrap_or(0) as u16,
            indices,
            bone_map: Vec::new(),
        };
        section.rebuild_bone_map(&lod.weights);
        lod.sections.push(section);
    }

    // ---- morph target ----
    let total = lod.vertices.len();
    let primary_prims = primary_prims.min(primitives.len());
    let target_count = primitives
        .iter()
        .take(primary_prims)
        .map(|p| p["targets"].as_array().map(|a| a.len()).unwrap_or(0))
        .max()
        .unwrap_or(0);

    let names: Vec<String> = mesh_defs[0]["extras"]["targetNames"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    for t in 0..target_count {
        let name = names
            .get(t)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("morph_{t}"));
        let mut mt = MorphTarget::new(name, total);
        for (pi, prim) in primitives.iter().take(primary_prims).enumerate() {
            let (start, _) = ranges[pi];
            let Some(target) = prim["targets"].get(t) else {
                continue;
            };
            if let Some(p_idx) = target["POSITION"].as_u64() {
                let deltas = read_vec3(glb, p_idx as usize)?;
                for (i, d) in deltas.iter().enumerate() {
                    if let Some(slot) = mt.deltas.get_mut(start + i) {
                        slot.position = *d;
                    }
                }
            }
            if let Some(n_idx) = target["NORMAL"].as_u64() {
                let deltas = read_vec3(glb, n_idx as usize)?;
                for (i, d) in deltas.iter().enumerate() {
                    if let Some(slot) = mt.deltas.get_mut(start + i) {
                        slot.normal = *d;
                    }
                }
            }
            if let Some(t_idx) = target["TANGENT"].as_u64() {
                let (comps, data) = glb.accessor_f32(t_idx as usize)?;
                if comps >= 3 {
                    for i in 0..(data.len() / comps) {
                        if let Some(slot) = mt.deltas.get_mut(start + i) {
                            slot.tangent = Vec3::new(
                                data[i * comps],
                                data[i * comps + 1],
                                data[i * comps + 2],
                            );
                        }
                    }
                }
            }
        }
        lod.morph_targets.push(mt);
    }

    // ---- 顶点域布局：每个源 mesh 在合并域中的 [start, count) ----
    // 拼接顺序 = mesh_defs 顺序 = 带 skin 的节点顺序，硬算不靠 mesh 索引猜测。
    let mut domain: Vec<(usize, usize, usize)> = Vec::with_capacity(mesh_defs.len());
    {
        let mut pi = 0usize;
        for (mi, def) in mesh_defs.iter().enumerate() {
            let n = def["primitives"].as_array().map(Vec::len).unwrap_or(0);
            let start = ranges
                .get(pi)
                .map(|(s, _)| *s)
                .unwrap_or(lod.vertices.len());
            let count: usize = ranges[pi..(pi + n).min(ranges.len())]
                .iter()
                .map(|(_, c)| *c)
                .sum();
            let gltf_mesh = nodes
                .get(mesh_nodes[mi])
                .and_then(|node| node["mesh"].as_u64())
                .unwrap_or(mi as u64) as usize;
            domain.push((gltf_mesh, start, count));
            pi += n;
        }
    }

    let mut mesh = SkeletalMesh::new(mesh_name, skeleton_name);
    mesh.lods = vec![lod];
    mesh.materials = import_materials(glb);
    Ok((mesh, names, domain))
}

fn import_materials(glb: &GlbFile) -> Vec<Material> {
    glb.array("materials")
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let pbr = &m["pbrMetallicRoughness"];
            let base_color_factor = pbr["baseColorFactor"]
                .as_array()
                .filter(|a| a.len() == 4)
                .map(|a| {
                    [
                        a[0].as_f64().unwrap_or(1.0) as f32,
                        a[1].as_f64().unwrap_or(1.0) as f32,
                        a[2].as_f64().unwrap_or(1.0) as f32,
                        a[3].as_f64().unwrap_or(1.0) as f32,
                    ]
                })
                .unwrap_or([1.0; 4]);
            // glTF 的 `texture.index` 是贴图槽下标，真正的图片在 `textures[].source`。
            // `nh_mesh::Material` 的契约是**图片索引**（见 `mesh.rs`：贴图以「图片索引」
            // 引用，解码留给后端），所以这里必须多走一跳。原先直接透传槽下标，在一对一
            // 的资产上碰巧正确；mote3 是 16 个槽指向 6 张图，透传会把 `images[6..13]`
            // 全部解成空，界面上 10 个材质退回常色。
            let tex = |v: &Value| -> Option<usize> {
                let slot = v["index"].as_u64()? as usize;
                glb.array("textures")
                    .get(slot)?
                    .get("source")?
                    .as_u64()
                    .map(|s| s as usize)
            };
            let specular = &m["extensions"]["KHR_materials_specular"];
            Material {
                name: m["name"]
                    .as_str()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("material_{i}")),
                base_color_factor,
                base_color_texture: tex(&pbr["baseColorTexture"]),
                normal_texture: tex(&m["normalTexture"]),
                metallic_roughness_texture: tex(&pbr["metallicRoughnessTexture"]),
                specular_texture: tex(&specular["specularTexture"]),
                specular_factor: specular["specularFactor"]
                    .as_f64()
                    .map(|v| v as f32)
                    .unwrap_or(1.0),
                double_sided: m["doubleSided"].as_bool().unwrap_or(false),
            }
        })
        .collect()
}

fn ensure_track(seq: &mut AnimSequence, bone: BoneIndex, interp: Interpolation) -> &mut BoneTrack {
    if let Some(i) = seq.tracks.iter().position(|t| t.bone == bone) {
        &mut seq.tracks[i]
    } else {
        seq.tracks.push(BoneTrack::new(bone, interp));
        seq.tracks.last_mut().expect("just pushed")
    }
}

fn import_animations(
    glb: &GlbFile,
    skeleton: &Skeleton,
    bone_of_node: &HashMap<usize, BoneIndex>,
    joint_set: &HashSet<usize>,
    morph_count: usize,
) -> Result<Vec<AnimSequence>> {
    let mut out = Vec::new();
    for (ai, anim) in glb.array("animations").iter().enumerate() {
        let name = anim["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("anim_{ai}"));
        let mut seq = AnimSequence::new(name);
        let samplers: &[Value] = anim["samplers"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or(&[]);
        let mut duration = 0.0f32;
        let mut morph_tracks: HashMap<usize, MorphTrack> = HashMap::new();

        for ch in anim["channels"].as_array().cloned().unwrap_or_default() {
            let Some(si) = ch["sampler"].as_u64() else {
                continue;
            };
            let Some(sampler) = samplers.get(si as usize) else {
                continue;
            };
            let Some(input) = sampler["input"].as_u64() else {
                continue;
            };
            let Some(output) = sampler["output"].as_u64() else {
                continue;
            };
            let (_, times) = glb.accessor_f32(input as usize)?;
            if let Some(&last) = times.last() {
                duration = duration.max(last);
            }
            let interp = match sampler["interpolation"].as_str().unwrap_or("LINEAR") {
                "STEP" => Interpolation::Step,
                _ => Interpolation::Linear,
            };
            let Some(node) = ch["target"]["node"].as_u64() else {
                continue;
            };
            let node = node as usize;
            let path = ch["target"]["path"].as_str().unwrap_or("");

            // "weights" 通道的目标节点是网格节点（不在 skin.joints 内）
            if path == "weights" {
                let (_, values) = glb.accessor_f32(output as usize)?;
                let frames = times.len();
                if frames == 0 {
                    continue;
                }
                let targets = values.len() / frames;
                let targets = targets.max(1).min(morph_count.max(1));
                for t in 0..targets {
                    let entry = morph_tracks.entry(t).or_insert_with(|| MorphTrack {
                        index: t as u16,
                        keys: Vec::new(),
                    });
                    for (f, time) in times.iter().enumerate().take(frames) {
                        let v = values.get(f * targets + t).copied().unwrap_or(0.0);
                        entry.keys.push(ScalarKey {
                            time: *time,
                            value: v,
                        });
                    }
                }
                continue;
            }

            if !joint_set.contains(&node) {
                continue;
            }
            let Some(&bone) = bone_of_node.get(&node) else {
                continue;
            };

            match path {
                "translation" => {
                    let (comps, values) = glb.accessor_f32(output as usize)?;
                    if comps != 3 {
                        continue;
                    }
                    let track = ensure_track(&mut seq, bone, interp);
                    track.translations = (0..times.len().min(values.len() / 3))
                        .map(|i| Vec3Key {
                            time: times[i],
                            value: Vec3::new(values[i * 3], values[i * 3 + 1], values[i * 3 + 2]),
                        })
                        .collect();
                }
                "rotation" => {
                    let (comps, values) = glb.accessor_f32(output as usize)?;
                    if comps != 4 {
                        continue;
                    }
                    let track = ensure_track(&mut seq, bone, interp);
                    track.rotations = (0..times.len().min(values.len() / 4))
                        .map(|i| QuatKey {
                            time: times[i],
                            value: Quat::from_xyzw(
                                values[i * 4],
                                values[i * 4 + 1],
                                values[i * 4 + 2],
                                values[i * 4 + 3],
                            )
                            .normalize(),
                        })
                        .collect();
                }
                "scale" => {
                    let (comps, values) = glb.accessor_f32(output as usize)?;
                    if comps != 3 {
                        continue;
                    }
                    let track = ensure_track(&mut seq, bone, interp);
                    track.scales = (0..times.len().min(values.len() / 3))
                        .map(|i| Vec3Key {
                            time: times[i],
                            value: Vec3::new(values[i * 3], values[i * 3 + 1], values[i * 3 + 2]),
                        })
                        .collect();
                }
                _ => {}
            }
        }

        seq.duration = duration;
        seq.morph_tracks = {
            let mut v: Vec<MorphTrack> = morph_tracks.into_values().collect();
            v.sort_by_key(|m| m.index);
            v
        };
        // 根运动判定：根骨骼平移存在非零变化即认为带根运动
        seq.root_motion = skeleton
            .root_bones()
            .first()
            .and_then(|&root| seq.track(root))
            .map(|t| {
                let first = t.translations.first().map(|k| k.value);
                t.translations.iter().any(|k| match first {
                    Some(f) => (k.value - f).length() > 1e-4,
                    None => false,
                })
            })
            .unwrap_or(false);
        out.push(seq);
    }
    Ok(out)
}

/// 便捷入口：导入并挂载面部装置。
pub fn import_with_face(
    path: impl AsRef<Path>,
    head_bone: &str,
    face_scale: f32,
) -> Result<ImportedAsset> {
    import_path(
        path,
        ImportOptions {
            install_face: true,
            head_bone: head_bone.to_string(),
            face_scale,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glb::GlbFile;

    /// 构造一个最小可用的 GLB：父节点 + 子节点 + 1 三角形 + 1 skin。
    fn build_minimal_glb() -> Vec<u8> {
        // 顶点：3 个 VEC3 位置；索引：3 个 u16
        let mut bin: Vec<u8> = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        // joints: u16 x 4 per vertex (all bone 1 = skin joint 1)
        let joints_offset = bin.len();
        for _ in 0..3 {
            for j in [1u16, 0, 0, 0] {
                bin.extend_from_slice(&j.to_le_bytes());
            }
        }
        let weights_offset = bin.len();
        for _ in 0..3 {
            for w in [1.0f32, 0.0, 0.0, 0.0] {
                bin.extend_from_slice(&w.to_le_bytes());
            }
        }
        let index_offset = bin.len();
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }

        let json = serde_json::json!({
            "asset": {"version": "2.0", "generator": "nh-test"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer":0,"byteOffset":0,"byteLength":36},
                {"buffer":0,"byteOffset":joints_offset,"byteLength":24},
                {"buffer":0,"byteOffset":weights_offset,"byteLength":48},
                {"buffer":0,"byteOffset":index_offset,"byteLength":6}
            ],
            "accessors": [
                {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
                {"bufferView":1,"componentType":5123,"count":3,"type":"VEC4"},
                {"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"},
                {"bufferView":3,"componentType":5123,"count":3,"type":"SCALAR"}
            ],
            "materials": [{"name": "M0", "pbrMetallicRoughness": {"baseColorFactor": [1,1,1,1]}}],
            "meshes": [{"name": "Body", "primitives": [{
                "attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2},
                "indices": 3, "material": 0
            }]}],
            "skins": [{"name": "SK_Test", "joints": [0, 1], "inverseBindMatrices": 0}],
            "nodes": [
                {"name": "root", "children": [1, 2], "translation": [0, 0, 0]},
                {"name": "head", "translation": [0, 1.6, 0]},
                {"name": "body", "mesh": 0}
            ],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        })
        .to_string();

        let mut jb = json.as_bytes().to_vec();
        while !jb.len().is_multiple_of(4) {
            jb.push(b' ');
        }
        let total = 12 + 8 + jb.len() + 8 + bin.len();
        let mut out = Vec::new();
        out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&jb);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
        out
    }

    #[test]
    fn imports_minimal_asset_and_adds_face() {
        let glb = GlbFile::from_bytes(&build_minimal_glb()).unwrap();
        let asset = import_glb(
            &glb,
            ImportOptions {
                install_face: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(asset.skeleton.name(), "SK_Test");
        assert_eq!(asset.mesh.vertex_count(), 3);
        assert_eq!(asset.mesh.triangle_count(), 1);
        assert_eq!(asset.mesh.materials.len(), 1);
        let rig = asset.face_rig.expect("face rig installed");
        assert!(rig.bindings.len() >= 20);
        // 面部骨骼追加在原骨骼之后，原索引不变
        assert_eq!(asset.skeleton.len(), 2 + rig.bindings.len());
        assert_eq!(asset.skeleton.bone(0).name, "root");
        assert_eq!(asset.skeleton.bone(1).name, "head");
    }

    #[test]
    fn weights_are_normalized_and_mapped() {
        let glb = GlbFile::from_bytes(&build_minimal_glb()).unwrap();
        let asset = import_glb(&glb, ImportOptions::default()).unwrap();
        let w = asset.mesh.lod0().weights[0];
        assert!((w.sum() - 1.0).abs() < 1e-4);
        assert_eq!(w.dominant(), Some(1));
    }
}
