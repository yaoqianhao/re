//! 现有素材组装（nh-extension/1）：把可选扩展 GLB 合并进基座 `AssetEntry`。
//!
//! 只做「同一坐标系下的资产级合并」，不引入新格式：
//! * 贴图 / 材质 / 网格 / 骨骼 / 节点整表追加并重映射下标；
//! * 按清单 `alignment`（scale + translate）对齐扩展网格；
//! * 按 `base_parent` 把扩展根骨挂到基座对应节点下（保持静止姿态世界矩阵不变）；
//! * `kind = "hair"` 的扩展材质写入显式 [`r3e_core::hair::HairProfile`]，供独立毛发管线分流。

use std::path::Path;

use r3e_core::hair::HairProfile;
use r3e_core::{AssetId, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{AssetEntry, MaterialInfo, MeshAsset, NodeAsset};

/// `nh-extension/1` 清单。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NHExtensionManifest {
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub asset: String,
    #[serde(default)]
    pub base_parent: Option<String>,
    #[serde(default)]
    pub root_bone: Option<String>,
    #[serde(default)]
    pub joint_count: Option<u32>,
    #[serde(default)]
    pub mesh_count: Option<u32>,
    #[serde(default)]
    pub alignment: Option<Alignment>,
    #[serde(default)]
    pub notes: String,
    /// 显式毛发材质名名单（忽略大小写）；空 = 整包材质都按毛发处理（兼容旧清单）。
    #[serde(default)]
    pub hair_materials: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Alignment {
    #[serde(default = "one")]
    pub scale: f32,
    #[serde(default)]
    pub translate: [f32; 3],
}

fn one() -> f32 {
    1.0
}

impl Default for Alignment {
    fn default() -> Self {
        Self {
            scale: 1.0,
            translate: [0.0; 3],
        }
    }
}

impl NHExtensionManifest {
    /// 从 GLB 旁边的同名 `.json` 读取清单（不存在或不是 nh-extension 返回 `None`）。
    pub fn discover(glb_path: &Path) -> Option<Self> {
        let json_path = glb_path.with_extension("json");
        let bytes = std::fs::read(json_path).ok()?;
        let manifest: Self = serde_json::from_slice(&bytes).ok()?;
        if manifest.schema.is_empty()
            || manifest.schema.starts_with("nh-extension")
            || !manifest.kind.is_empty()
        {
            Some(manifest)
        } else {
            None
        }
    }

    /// 该扩展是否是毛发（决定是否打毛发契约）。
    pub fn is_hair(&self) -> bool {
        self.kind.eq_ignore_ascii_case("hair")
    }

    /// 该扩展里的某个材质是否应打毛发契约：名单为空时整包材质都算（旧清单兼容）。
    pub fn tags_material(&self, name: &str) -> bool {
        self.is_hair()
            && (self.hair_materials.is_empty()
                || self
                    .hair_materials
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(name)))
    }

    /// 清单里的对齐参数（缺省恒等）。
    pub fn alignment_or_default(&self) -> Alignment {
        self.alignment.unwrap_or_default()
    }
}

/// 把若干扩展合并进基座，返回可直接入库 / 预览的单一 `AssetEntry`。
///
/// 调用方负责先导入好基座与各扩展（`ImporterRegistry::import`）；本函数不碰文件系统。
pub fn assemble_entries(
    id: AssetId,
    base: AssetEntry,
    extensions: Vec<(AssetEntry, Option<NHExtensionManifest>)>,
) -> AssetEntry {
    let mut out = base;
    for (ext, manifest) in extensions {
        merge_one(&mut out, ext, manifest.as_ref());
    }
    out.id = id;
    out
}

fn node_local_trs(node: &NodeAsset) -> Mat4 {
    let q = Quat::from_array(node.rotation);
    let q = if q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    };
    Mat4::from_scale_rotation_translation(
        Vec3::from_array(node.scale),
        q,
        Vec3::from_array(node.position),
    )
}

fn node_world_rest(nodes: &[NodeAsset], index: usize) -> Mat4 {
    let mut m = node_local_trs(&nodes[index]);
    let mut parent = nodes[index].parent;
    let mut depth = 0;
    while let Some(p) = parent {
        let p = p as usize;
        if p >= nodes.len() || depth > 256 {
            break;
        }
        m = node_local_trs(&nodes[p]) * m;
        parent = nodes[p].parent;
        depth += 1;
    }
    m
}

fn merge_one(out: &mut AssetEntry, ext: AssetEntry, manifest: Option<&NHExtensionManifest>) {
    let tex_offset = out.textures.len() as u32;
    let mat_offset = out.materials.len() as u32;
    let mesh_offset = out.meshes.len() as u32;
    let node_offset = out.nodes.len() as u32;
    let skin_offset = out.skins.len() as u32;

    // 1) 贴图：直接追加（像素已解码，无需重新读盘）。
    out.textures.extend(ext.textures.iter().cloned());

    // 2) 材质：追加并重映射贴图下标；毛发扩展写显式 HairProfile。
    for material in &ext.materials {
        let mut converted = remap_material_textures(material, tex_offset);
        converted.index += mat_offset;
        if manifest.is_some_and(|m| m.tags_material(&converted.name)) && converted.hair.is_none() {
            converted.hair = Some(HairProfile::card());
        }
        out.materials.push(converted);
    }

    // 3) 网格：对齐 → 追加 → 重映射材质分区 / 蒙皮下标。
    let alignment = manifest.map_or_else(
        Alignment::default,
        NHExtensionManifest::alignment_or_default,
    );
    for mesh in &ext.meshes {
        let mut converted = remap_mesh(mesh, tex_offset, mat_offset, skin_offset);
        if manifest.is_some() {
            apply_alignment(&mut converted, alignment);
        }
        let _ = mesh_offset;
        out.meshes.push(converted);
    }

    // 4) 节点：追加、重映射父子与网格下标，并把扩展根节点挂到基座 base_parent 下。
    let base_parent_idx = manifest
        .and_then(|m| m.base_parent.as_deref())
        .and_then(|name| find_node(&out.nodes, name));
    let parent_world = base_parent_idx.map(|idx| node_world_rest(&out.nodes, idx as usize));
    let ext_parent = base_parent_idx.map(|idx| idx as i64);
    let ext_root_world: Vec<Option<Mat4>> = ext
        .nodes
        .iter()
        .map(|node| {
            if node.parent.is_none() {
                Some(node_local_trs(node))
            } else {
                None
            }
        })
        .collect();
    for (i, node) in ext.nodes.iter().enumerate() {
        let mut converted = node.clone();
        converted.index = node_offset + i as u32;
        converted.parent = match node.parent {
            Some(p) => Some(node_offset + p),
            None => ext_parent.map(|p| p as u32),
        };
        // 挂到基座父节点下时，把根节点局部矩阵换算成父节点局部坐标，
        // 保证静止姿态世界矩阵不变（否则会被基座父骨的世界变换二次平移）。
        if let (Some(parent_world), Some(old_world)) = (parent_world, ext_root_world[i]) {
            let local = parent_world.inverse() * old_world;
            let (scale, rot, pos) = local.to_scale_rotation_translation();
            converted.position = pos.to_array();
            converted.rotation = rot.to_array();
            converted.scale = scale.to_array();
        }
        converted.mesh = node.mesh.map(|m| m + mesh_offset);
        let _ = &ext_parent;
        out.nodes.push(converted);
    }

    // 5) 骨骼：关节节点下标平移，路径加前缀便于诊断。
    for skin in &ext.skins {
        let mut converted = skin.clone();
        for joint in &mut converted.joints {
            joint.node_index += node_offset;
            joint.path = format!("{}#{}", converted.name, joint.path);
        }
        out.skins.push(converted);
    }

    // 6) 动画：扩展到节点下标平移后追加（本组素材多为静态，保留扩展性）。
    for clip in &ext.animations {
        let mut converted = clip.clone();
        for track in &mut converted.tracks {
            track.node_index += node_offset;
        }
        out.animations.push(converted);
    }
    let _ = skin_offset;
    if !ext.source_path.is_empty() {
        out.source_path = format!("{} + {}", out.source_path, ext.source_path);
    }
}

fn find_node(nodes: &[NodeAsset], name: &str) -> Option<u32> {
    nodes
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            nodes.iter().find(|n| {
                n.path
                    .rsplit('/')
                    .next()
                    .is_some_and(|leaf| leaf.eq_ignore_ascii_case(name))
            })
        })
        .map(|n| n.index)
}

fn remap_opt_tex(slot: &mut Option<u32>, offset: u32) {
    if let Some(v) = slot {
        *v += offset;
    }
}

fn remap_material_textures(info: &MaterialInfo, offset: u32) -> MaterialInfo {
    let mut m = info.clone();
    remap_opt_tex(&mut m.base_color_texture, offset);
    remap_opt_tex(&mut m.normal_texture, offset);
    remap_opt_tex(&mut m.roughness_texture, offset);
    remap_opt_tex(&mut m.occlusion_texture, offset);
    remap_opt_tex(&mut m.emissive_texture, offset);
    remap_opt_tex(&mut m.ext_transmission_texture, offset);
    remap_opt_tex(&mut m.ext_thickness_texture, offset);
    remap_opt_tex(&mut m.ext_anisotropy_texture, offset);
    remap_opt_tex(&mut m.ext_clearcoat_texture, offset);
    remap_opt_tex(&mut m.ext_specular_texture, offset);
    remap_opt_tex(&mut m.ext_specular_color_texture, offset);
    remap_opt_tex(&mut m.ext_sheen_color_texture, offset);
    remap_opt_tex(&mut m.ext_sheen_roughness_texture, offset);
    remap_opt_tex(&mut m.ext_iridescence_texture, offset);
    remap_opt_tex(&mut m.ext_iridescence_thickness_texture, offset);
    remap_opt_tex(&mut m.ext_clearcoat_roughness_texture, offset);
    remap_opt_tex(&mut m.ext_clearcoat_normal_texture, offset);
    remap_opt_tex(&mut m.ext_diffuse_transmission_texture, offset);
    remap_opt_tex(&mut m.ext_diffuse_transmission_color_texture, offset);
    remap_opt_tex(&mut m.ext_retroreflection_texture, offset);
    remap_opt_tex(&mut m.ext_scatter_strength_texture, offset);
    remap_opt_tex(&mut m.ext_multiscatter_color_texture, offset);
    for tex in &mut m.textures {
        tex.index += offset;
    }
    m
}

fn remap_mesh(mesh: &MeshAsset, tex_offset: u32, mat_offset: u32, skin_offset: u32) -> MeshAsset {
    let mut m = mesh.clone();
    for part in &mut m.material_parts {
        if let Some(idx) = &mut part.material_index {
            *idx += mat_offset;
        }
        for idx in part.variant_materials.iter_mut().flatten() {
            *idx += mat_offset;
        }
    }
    if let Some(skin) = &mut m.skin {
        *skin += skin_offset;
    }
    let _ = tex_offset;
    m
}

fn apply_alignment(mesh: &mut MeshAsset, alignment: Alignment) {
    let s = alignment.scale;
    let t = alignment.translate;
    if !s.is_finite() || !t.iter().all(|v| v.is_finite()) {
        return;
    }
    if (s - 1.0).abs() <= 1e-9 && t.iter().all(|v| v.abs() <= 1e-9) {
        return;
    }
    for p in &mut mesh.positions {
        p[0] = p[0] * s + t[0];
        p[1] = p[1] * s + t[1];
        p[2] = p[2] * s + t[2];
    }
    // 正均匀缩放不改变法线方向；平移也不影响。
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &mesh.positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(p[axis]);
            max[axis] = max[axis].max(p[axis]);
        }
    }
    if min[0].is_finite() {
        mesh.aabb_min = min;
        mesh.aabb_max = max;
    }
}
