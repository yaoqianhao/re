//! AIR / AIRB 读取层：把插件落盘的中间格式读回 `AssetEntry`。
//!
//! 数据模型、解析、几何校验、AIRB 解码与写出统一由引擎 [`r3e_air`] 提供；本模块只保留
//! 引擎口径的后处理（并入 `animations[].notifies` 到顶层、元数据校验）和 `AirDoc` →
//! `AssetEntry` 投影。`tests/fixtures/air/` 里的插件真实导出样本继续锁住两端口径。
//!
//! 校验口径：
//! * magic（`AIRB`）、`format`（`air` / `airb`）、`air_version`、`airb_version`
//!   全部硬校验，不认识就报错，绝不「猜着读」；
//! * 必填字段缺失交给 `serde` 报 `missing field`，统一转成 [`AirLoadError::MetaJson`]；
//! * 几何不变量（数组长度一致、索引不越界、材质分区不越界、骨骼槽位合法）
//!   在解析完成后统一校验，失败即 [`AirLoadError::Invalid`]。
//!
//! 输出同样是 `AssetEntry`，渲染 / 物理 / 脚本拿到的结构与 `.fbx` / `.glb` 完全一致
//! （顶点已是世界空间、右手系 +Y up、UV 左上原点、CCW），因此不需要任何格式分支。

use r3e_core::anim::{AnimClip, AnimKey, AnimTrack};
use r3e_core::skin::{SkinData, SkinJoint};
use r3e_core::{AssetId, Mat4, Quat, Vec3};
use std::collections::BTreeMap;
use std::path::Path;

use crate::air_textures::convert_textures;
use crate::importer::AssetImporter;
use crate::{
    AssetEntry, AssetError, AssetMeta, GarmentGroup, MaterialInfo,
    MaterialPart as AssetMaterialPart, MeshAsset, NodeAsset, PhysicsCollider, SoftChain,
    TextureInfo,
};
// ---------------------------------------------------------------------------
// 统一编解码：解析/校验/写出全部实现在引擎 `r3e-air`
// ---------------------------------------------------------------------------

pub use r3e_air::*;

/// 把 [`AirLoadError`] 包装成资产层错误，保持既有调用方签名不变。
pub trait AirLoadErrorExt {
    fn into_asset_error(self, path: &Path) -> AssetError;
}

impl AirLoadErrorExt for AirLoadError {
    fn into_asset_error(self, path: &Path) -> AssetError {
        AssetError::Load {
            path: path.display().to_string(),
            message: self.to_string(),
        }
    }
}

fn finish_engine_doc(mut doc: AirDoc) -> Result<AirDoc, AirLoadError> {
    doc.absorb_animation_notifies();
    crate::air_metadata::validate(&doc)?;
    Ok(doc)
}

/// 按内容（不是扩展名）判定 AIR / AIRB 并解析：引擎口径（并入 notify + 元数据校验）。
pub fn parse_bytes(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    finish_engine_doc(r3e_air::parse_bytes(bytes)?)
}

/// 解析 `.air.json` 文本（引擎口径）。
pub fn parse_json_doc(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    finish_engine_doc(r3e_air::parse_json_doc(bytes)?)
}

/// 解析 `.air.bin`（AIRB v1，引擎口径）。
pub fn parse_airb(bytes: &[u8]) -> Result<AirDoc, AirLoadError> {
    finish_engine_doc(r3e_air::parse_airb(bytes)?)
}

/// 几何校验 + notify 归并 + 元数据校验（保持引擎侧原调用语义）。
pub fn validate_doc(doc: &mut AirDoc) -> Result<(), AirLoadError> {
    r3e_air::validate_doc(doc)?;
    doc.absorb_animation_notifies();
    crate::air_metadata::validate(doc)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 转换：AIR → AssetEntry
// ---------------------------------------------------------------------------

/// 把已解析的 AIR 文档转成引擎的 [`AssetEntry`]。`base_dir` 用于外部贴图
/// （`data_base64` 缺失且 `source_path` 是相对路径）的回查找，`None` 表示不碰文件系统。
pub fn to_asset_entry(
    doc: &AirDoc,
    id: AssetId,
    source_path: &str,
    base_dir: Option<&Path>,
) -> AssetEntry {
    // G1：单位 / 轴向自检与规范化（只读计划；AirDoc 原数据不改，只转产物）
    let plan = crate::air_normalize::analyze(doc);
    crate::air_normalize::log_report(source_path, &plan);
    let textures = convert_textures(doc, base_dir);
    let materials = convert_materials(doc, &textures);
    let meshes = convert_meshes(doc, &plan);
    let nodes = convert_nodes(doc, &plan);
    let skins = convert_skins(doc, &nodes, &plan);
    let animations = convert_animations(doc, &nodes, &plan);
    let morph_animations = convert_morph_animations(doc);
    let soft_chains = convert_soft_chains(doc);
    let colliders = convert_colliders(doc, &plan);
    let garment_groups = convert_garment_groups(doc);
    let meta = convert_meta(doc);

    if !doc.issues.is_empty() {
        for issue in &doc.issues {
            log::warn!("AIR `{source_path}` 导入期问题：{issue}");
        }
    }

    AssetEntry {
        id,
        source_path: source_path.to_string(),
        meshes,
        materials,
        textures,
        nodes,
        lights: Vec::new(),
        cameras: Vec::new(),
        material_variants: Vec::new(),
        animations,
        morph_animations,
        morph_stats: Default::default(),
        color_animations: Vec::new(),
        uv_animations: Vec::new(),
        visibility_animations: Vec::new(),
        intensity_animations: Vec::new(),
        camera_animations: Vec::new(),
        soft_chains,
        colliders,
        garment_groups,
        meta,
        skins,
        extensions: crate::air_metadata::extensions(doc),
    }
}

fn convert_soft_chains(doc: &AirDoc) -> Vec<SoftChain> {
    doc.soft_chains
        .iter()
        .map(|chain| SoftChain {
            wearable: chain.wearable.clone(),
            group: chain.group,
            segments: chain.segments,
            bones: chain.bones.clone(),
            stiffness: chain.stiffness,
            damping: chain.damping,
            gravity: chain.gravity,
            collider_groups: chain.collider_groups.clone(),
        })
        .collect()
}

fn convert_colliders(
    doc: &AirDoc,
    plan: &crate::air_normalize::AirNormalizePlan,
) -> Vec<PhysicsCollider> {
    doc.colliders
        .iter()
        .map(|collider| PhysicsCollider {
            bone: collider.bone,
            shape: collider.shape.clone(),
            radius: collider.radius,
            tail: plan.collider_tail(collider.tail),
            group: collider.group.clone(),
        })
        .collect()
}

fn convert_garment_groups(doc: &AirDoc) -> Vec<GarmentGroup> {
    doc.garment_groups
        .iter()
        .map(|group| GarmentGroup {
            name: group.name.clone(),
            materials: group.materials.clone(),
            default_worn: group.default_worn,
            category: group.category.clone(),
        })
        .collect()
}

fn convert_meta(doc: &AirDoc) -> Option<AssetMeta> {
    doc.meta.as_ref().map(|meta| AssetMeta {
        generator: meta.generator.clone(),
        source_hash: meta.source_hash.clone(),
        morph_calibration: meta.morph_calibration.clone(),
        notes: meta.notes.clone(),
    })
}

fn convert_morph_animations(doc: &AirDoc) -> Vec<r3e_core::MorphClip> {
    crate::air_morph::convert(doc)
}

fn convert_materials(doc: &AirDoc, textures: &[TextureInfo]) -> Vec<MaterialInfo> {
    let extensions: BTreeMap<u32, &AirMaterialExtension> = doc
        .material_extensions
        .iter()
        .map(|ext| (ext.material, ext))
        .collect();
    let mut out = Vec::with_capacity(doc.materials.len());
    for material in &doc.materials {
        let ext = extensions.get(&material.index).copied();
        let mut pbr_extras = r3e_core::scene_material::PbrExtras::default();
        if let Some(ext) = ext {
            pbr_extras.transmission = ext.transmission;
            pbr_extras.thickness = ext.thickness;
            pbr_extras.attenuation_color = ext.attenuation_color;
            pbr_extras.attenuation_distance = ext.attenuation_distance;
            pbr_extras.ior = if ext.ior > 0.0 { ext.ior } else { 1.5 };
            pbr_extras.dispersion = ext.dispersion;
            pbr_extras.anisotropy = ext.anisotropy_strength;
            pbr_extras.anisotropy_rotation = ext.anisotropy_rotation;
            pbr_extras.clearcoat = ext.clearcoat_factor;
            pbr_extras.clearcoat_roughness = ext.clearcoat_roughness_factor;
            pbr_extras.clearcoat_normal_scale = ext.clearcoat_normal_scale;
            pbr_extras.sheen_color = ext.sheen_color_factor;
            pbr_extras.sheen_roughness = ext.sheen_roughness_factor;
            pbr_extras.sheen = ext.sheen_color_factor[0]
                .max(ext.sheen_color_factor[1])
                .max(ext.sheen_color_factor[2]);
            pbr_extras.specular_factor = ext.specular_factor;
            pbr_extras.specular_color = ext.specular_color_factor;
            pbr_extras.iridescence = ext.iridescence_factor;
            pbr_extras.iridescence_ior = ext.iridescence_ior;
            pbr_extras.iridescence_thickness = ext.iridescence_thickness_max;
            pbr_extras.iridescence_thickness_min = ext.iridescence_thickness_min;
            pbr_extras.diffuse_transmission = ext.diffuse_transmission_factor;
            pbr_extras.diffuse_transmission_color = ext.diffuse_transmission_color_factor;
            pbr_extras.retroreflection = ext.retroreflection_factor;
            pbr_extras.scatter_strength = ext.scatter;
            pbr_extras.scatter_anisotropy = ext.scatter_anisotropy;
            pbr_extras.multiscatter_color = ext.scatter_color;
            pbr_extras.emissive_strength = ext.emissive_strength;
        }
        let mut info = MaterialInfo {
            // B3：AIR 没有逐贴图 texCoord 通道，也没有 wrapS/wrapT，两项都取缺省。
            uv_set_mask: 0,
            index: material.index,
            name: material.name.clone(),
            base_color: material.base_color,
            emissive_texture: material.emissive_texture,
            emissive_factor: material.emissive_factor,
            slot_uv: [r3e_core::UvTransform::IDENTITY; r3e_core::UV_SLOT_COUNT],
            double_sided: material.double_sided,
            alpha_blend: ext.is_some_and(|e| e.alpha_blend),
            unlit: ext.is_some_and(|e| e.unlit),
            metallic: material.metallic,
            roughness: material.roughness,
            base_color_texture: material.base_color_texture,
            normal_texture: material.normal_texture,
            normal_scale: Some(material.normal_scale),
            occlusion_strength: Some(material.occlusion_strength),
            roughness_texture: material.roughness_texture,
            roughness_is_packed: false,
            occlusion_texture: material.occlusion_texture,
            ao_is_packed: false,
            alpha_cutoff: match ext {
                Some(ext) if ext.alpha_mask && !ext.alpha_blend => ext.alpha_cutoff.clamp(0.0, 1.0),
                _ => 0.0,
            },
            pbr_extras,
            ext_transmission_texture: ext.and_then(|e| e.transmission_texture),
            ext_thickness_texture: ext.and_then(|e| e.thickness_texture),
            ext_anisotropy_texture: ext.and_then(|e| e.anisotropy_texture),
            ext_clearcoat_texture: ext.and_then(|e| e.clearcoat_texture),
            ext_specular_texture: ext.and_then(|e| e.specular_texture),
            ext_specular_color_texture: ext.and_then(|e| e.specular_color_texture),
            ext_sheen_color_texture: ext.and_then(|e| e.sheen_color_texture),
            ext_sheen_roughness_texture: ext.and_then(|e| e.sheen_roughness_texture),
            ext_iridescence_texture: ext.and_then(|e| e.iridescence_texture),
            ext_iridescence_thickness_texture: ext.and_then(|e| e.iridescence_thickness_texture),
            ext_diffuse_transmission_texture: ext.and_then(|e| e.diffuse_transmission_texture),
            ext_diffuse_transmission_color_texture: ext
                .and_then(|e| e.diffuse_transmission_color_texture),
            ext_retroreflection_texture: ext.and_then(|e| e.retroreflection_texture),
            ext_scatter_strength_texture: None,
            ext_multiscatter_color_texture: None,
            ext_clearcoat_roughness_texture: ext.and_then(|e| e.clearcoat_roughness_texture),
            ext_clearcoat_normal_texture: ext.and_then(|e| e.clearcoat_normal_texture),
            hair: ext.and_then(|e| e.hair.clone()).map(|hair| {
                let mut profile = match hair.kind.as_str() {
                    "strand" => r3e_core::hair::HairProfile::strand(),
                    _ => r3e_core::hair::HairProfile::card(),
                };
                if hair.specular_strength > 0.0 || hair.roughness > 0.0 {
                    profile.specular_strength = hair.specular_strength;
                    profile.roughness = hair.roughness;
                    profile.transmission = hair.transmission;
                    profile.root_darkening = hair.root_darkening;
                    profile.root_at_v0 = hair.root_at_v0;
                }
                profile.depth_texture = hair.depth_texture;
                profile.root_texture = hair.root_texture;
                profile.id_texture = hair.id_texture;
                profile.sanitized()
            }),
            ..Default::default()
        };
        for slot in [
            material.base_color_texture,
            material.normal_texture,
            material.roughness_texture,
            material.occlusion_texture,
            material.emissive_texture,
            material.metallic_roughness_texture,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(texture) = textures.get(slot as usize) {
                info.textures.push(texture.clone());
            }
        }
        out.push(info);
    }
    out
}

fn convert_meshes(doc: &AirDoc, plan: &crate::air_normalize::AirNormalizePlan) -> Vec<MeshAsset> {
    let mut out = Vec::with_capacity(doc.meshes.len());
    for (mi, mesh) in doc.meshes.iter().enumerate() {
        // 节点局部矩阵只是元数据（顶点已是世界空间，与 FBX / glTF 一致）：
        // 优先用「反向引用」（node.mesh == mi），退化为按路径匹配，再退化单位阵。
        let owner = doc
            .nodes
            .iter()
            .find(|node| node.mesh == Some(mi as u32))
            .or_else(|| doc.nodes.iter().find(|node| node.path == mesh.node));
        let node_local_matrix = owner
            .map(|node| plan.node_local_matrix(node))
            .unwrap_or(Mat4::IDENTITY)
            .to_cols_array_2d();

        // G1：网格几何（顶点 / 法线 / AABB / morph）按校正计划转到引擎约定
        let geo = plan.geometry(mesh);

        out.push(MeshAsset {
            name: mesh.name.clone(),
            node_path: mesh.node.clone(),
            positions: geo.positions,
            normals: geo.normals,
            uvs: mesh.uvs.clone(),
            // B3：AIR 文件格式暂无 TEXCOORD_1 / COLOR_0 通道，空数组即「没有」。
            uvs1: Vec::new(),
            colors: Vec::new(),
            indices: mesh.indices.clone(),
            primitive_mode: 4,
            has_explicit_normals: true,
            instance_trs: Vec::new(),
            material_parts: mesh
                .material_parts
                .iter()
                .map(|part| AssetMaterialPart {
                    material_index: part.material,
                    material_name: part.material_name.clone(),
                    triangle_offset: part.triangle_offset,
                    triangle_count: part.triangle_count,
                    variant_materials: Vec::new(),
                })
                .collect(),
            aabb_min: geo.aabb_min,
            aabb_max: geo.aabb_max,
            node_local_matrix,
            source_path: doc.source.path.clone(),
            joints: mesh.joints.clone(),
            weights: mesh.weights.clone(),
            skin: mesh.skin,
            // AIR v1 尚未定义形变目标字段：读取侧留空集，等 ai_ide 侧写出后再补。
            morph: plan.morph_set(doc, mi),
            // AIR 的形变默认权重：`morph_sets` 里没有这一项定义（AIR v1/v2 只存形状增量），
            // 因此留空 = 全 0（与 glTF 侧缺省 `weights` 同口径）。
            morph_weights: Vec::new(),
            // AIR 侧暂不产出取景盒（方案 §4.2.7 先落 glTF 导入面）：`None` =
            // 取景只有静止盒，与本次改动前的行为一致。
            morph_frame_aabb: None,
            source_vertex_count: mesh.source_vertex_count as usize,
            source_face_count: mesh.source_face_count as usize,
            source_triangle_count: mesh.source_triangle_count as usize,
        });
    }
    out
}

fn convert_nodes(doc: &AirDoc, plan: &crate::air_normalize::AirNormalizePlan) -> Vec<NodeAsset> {
    doc.nodes
        .iter()
        .map(|node| {
            let (position, rotation) = plan.node_parts(node);
            NodeAsset {
                index: node.index,
                name: node.name.clone(),
                path: node.path.clone(),
                parent: node.parent,
                position,
                rotation,
                scale: node.scale,
                mesh: node.mesh,
                // AIR 没有可见性概念（`AssetEntry` 的默认值），一律可见。
                visible: true,
            }
        })
        .collect()
}

fn sanitized_quat(rotation: [f32; 4]) -> Quat {
    let quat = Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]);
    if quat.is_finite() && quat.length_squared() > 1e-12 {
        quat.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn convert_skins(
    doc: &AirDoc,
    nodes: &[NodeAsset],
    plan: &crate::air_normalize::AirNormalizePlan,
) -> Vec<SkinData> {
    let mut out = Vec::with_capacity(doc.skins.len());
    for (si, skin) in doc.skins.iter().enumerate() {
        let mut joints = Vec::with_capacity(skin.joints.len());
        for (ji, node_index) in skin.joints.iter().enumerate() {
            // AIR 给的是 world → bind 的逆绑定矩阵，引擎要的是 bind 世界矩阵，
            // 两者互为逆；数值病态时退回单位阵并告警（引擎实际只用静止姿态，不影响求解）。
            // 插件里是列主序平铺的 16 个 f32，`from_cols_array` 正是这个布局。
            let inverse_bind = Mat4::from_cols_array(&skin.inverse_bind_matrices[ji]);
            let bind_world = inverse_bind.inverse();
            let bind_world = if bind_world.is_finite() {
                bind_world
            } else {
                log::warn!(
                    "AIR: 骨骼表 #{si} `{}` 的第 {ji} 个逆绑定矩阵不可逆，bind_world 退化为单位阵",
                    skin.name
                );
                Mat4::IDENTITY
            };
            // G1：整包都在源空间时，bind 世界矩阵随骨架侧同乘相似变换
            let bind_world = plan.bind_world(bind_world);
            joints.push(SkinJoint {
                node_index: *node_index,
                path: nodes
                    .get(*node_index as usize)
                    .map(|node| node.path.clone())
                    .unwrap_or_else(|| format!("node{node_index}")),
                bind_world,
                inverse_bind: None,
            });
        }
        out.push(SkinData {
            name: skin.name.clone(),
            joints,
        });
    }
    out
}

fn convert_animations(
    doc: &AirDoc,
    nodes: &[NodeAsset],
    plan: &crate::air_normalize::AirNormalizePlan,
) -> Vec<AnimClip> {
    let mut out = Vec::with_capacity(doc.animations.len());
    for anim in &doc.animations {
        // node → (translation, rotation, scale) 三条轨道分组
        let mut grouped: BTreeMap<u32, AnimTracks> = BTreeMap::new();
        for track in &anim.tracks {
            let entry = grouped.entry(track.node).or_default();
            match track.property.as_str() {
                "translation" => entry.translation = Some(track),
                "rotation" => entry.rotation = Some(track),
                "scale" => entry.scale = Some(track),
                // validate_doc 已挡掉未知属性，这里只是防御。
                other => log::debug!("AIR: 动画轨道属性 `{other}` 已被校验阶段拒绝"),
            }
        }

        let mut tracks = Vec::with_capacity(grouped.len());
        for (node_index, group) in grouped {
            let bind = nodes.get(node_index as usize);
            let default_position = bind.map(|n| n.position).unwrap_or([0.0; 3]);
            let default_rotation = bind.map(|n| n.rotation).unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let default_scale = bind.map(|n| n.scale).unwrap_or([1.0; 3]);

            // 时间轴取三条轨道的并集：任一属性缺关键帧时用绑定姿态补齐，避免抖动。
            let mut times: Vec<f32> = Vec::new();
            for track in [group.translation, group.rotation, group.scale]
                .into_iter()
                .flatten()
            {
                times.extend(track.times.iter().copied().filter(|t| t.is_finite()));
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            times.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);

            let mut keys = Vec::with_capacity(times.len());
            for time in times {
                // G1：整包源空间校正时局部平移 / 旋转随骨架侧同乘；缺轨用已转换的默认值
                let (position, rotation) = plan.local_trs(
                    group.translation.and_then(|track| sample_vec3(track, time)),
                    group
                        .rotation
                        .and_then(|track| sample_quat(track, time))
                        .map(|q| [q.x, q.y, q.z, q.w]),
                    default_position,
                    default_rotation,
                );
                let scale = group
                    .scale
                    .and_then(|track| sample_vec3(track, time))
                    .unwrap_or(default_scale);
                keys.push(AnimKey {
                    time,
                    position: Vec3::from(position),
                    rotation: sanitized_quat(rotation),
                    scale: Vec3::from(scale),
                });
            }

            tracks.push(AnimTrack {
                node_path: bind.map(|n| n.path.clone()).unwrap_or_default(),
                node_index,
                keys,
                step: false,
            });
        }

        out.push(AnimClip {
            name: anim.name.clone(),
            duration: anim.duration,
            tracks,
        });
    }
    out
}

#[derive(Default, Clone, Copy)]
struct AnimTracks<'a> {
    translation: Option<&'a AirTrack>,
    rotation: Option<&'a AirTrack>,
    scale: Option<&'a AirTrack>,
}

/// 定位 `time` 落在哪两个关键帧之间，返回 `(左, 右, 插值权重)`。
fn bracket(times: &[f32], time: f32) -> Option<(usize, usize, f32)> {
    if times.is_empty() {
        return None;
    }
    let last = times.len() - 1;
    if time <= times[0] {
        return Some((0, 0, 0.0));
    }
    if time >= times[last] {
        return Some((last, last, 0.0));
    }
    let mut lo = 0usize;
    let mut hi = last;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if times[mid] <= time {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let span = times[hi] - times[lo];
    let weight = if span > 1e-6 {
        ((time - times[lo]) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some((lo, hi, weight))
}

fn sample_vec3(track: &AirTrack, time: f32) -> Option<[f32; 3]> {
    let (lo, hi, weight) = bracket(&track.times, time)?;
    let a = track.values.get(lo)?;
    let b = track.values.get(hi)?;
    Some([
        a[0] * (1.0 - weight) + b[0] * weight,
        a[1] * (1.0 - weight) + b[1] * weight,
        a[2] * (1.0 - weight) + b[2] * weight,
    ])
}

fn sample_quat(track: &AirTrack, time: f32) -> Option<Quat> {
    let (lo, hi, weight) = bracket(&track.times, time)?;
    let a = track.values.get(lo)?;
    let b = track.values.get(hi)?;
    let qa = Quat::from_xyzw(a[0], a[1], a[2], a[3]);
    let qb = Quat::from_xyzw(b[0], b[1], b[2], b[3]);
    if !qa.is_finite() || !qb.is_finite() {
        return None;
    }
    let qa = if qa.length_squared() > 1e-12 {
        qa.normalize()
    } else {
        Quat::IDENTITY
    };
    let qb = if qb.length_squared() > 1e-12 {
        qb.normalize()
    } else {
        Quat::IDENTITY
    };
    Some(qa.slerp(qb, weight))
}

// ---------------------------------------------------------------------------
// 贴图 base64
// ---------------------------------------------------------------------------

/// 标准 base64 解码（含 URL-safe 与缺省 padding 容错）。
///
/// 不引第三方 crate：AIR 的贴图块是标准 base64，这点代码足够，且避免给
/// `r3e-asset` 再加一个只为解码贴图的依赖。
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for ch in input.bytes() {
        let value = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\n' | b'\r' | b'\t' | b' ' => continue,
            other => return Err(format!("base64 出现非法字符 0x{other:02x}")),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 导入器 / 文件入口
// ---------------------------------------------------------------------------

/// 按内容读取一份 AIR 文件（`.air.json` 或 `.air.bin`，不看扩展名）。
pub fn load_air_file(path: &Path) -> Result<AssetEntry, AssetError> {
    let display = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|err| AssetError::Load {
        path: display.clone(),
        message: format!("读取失败：{err}"),
    })?;
    let doc = parse_bytes(&bytes).map_err(|err| err.into_asset_error(path))?;
    Ok(to_asset_entry(
        &doc,
        AssetId::from_path(&display),
        &display,
        path.parent(),
    ))
}

/// 从内存字节读一份 AIR（测试与插件回传场景用）。
pub fn load_air_bytes(
    bytes: &[u8],
    id: AssetId,
    source_path: &str,
    base_dir: Option<&Path>,
) -> Result<AssetEntry, AirLoadError> {
    let doc = parse_bytes(bytes)?;
    Ok(to_asset_entry(&doc, id, source_path, base_dir))
}

/// 便捷别名：`load_air_file` 的短名。
pub fn import_air(path: &Path) -> Result<AssetEntry, AssetError> {
    load_air_file(path)
}

/// AIR 导入器：让 `.air` / `.airb` 这类「已经改好名」的文件也能走
/// [`crate::ImporterRegistry`] 的统一分派。
///
/// 注意：插件默认导出的是 `.air.json` / `.air.bin`，扩展名分别是 `json` / `bin`，
/// 靠扩展名无法分派——那两个必须走 [`crate::AssetLibrary::load_air`]（按内容嗅探）。
#[derive(Debug, Default, Clone, Copy)]
pub struct AirImporter;

impl AssetImporter for AirImporter {
    fn name(&self) -> &'static str {
        "air"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["air", "airb"]
    }

    fn import(&self, path: &Path) -> Result<AssetEntry, AssetError> {
        load_air_file(path)
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "air_import_tests.rs"]
mod tests;
