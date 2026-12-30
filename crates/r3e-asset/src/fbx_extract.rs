//! FBX 提取辅助函数（从 lib.rs 拆出，pub use 保持路径）。

use super::*;

/// 由 ufbx 节点表构建节点树：父子下标、层级路径与绑定姿态局部变换。
pub(super) fn extract_nodes(scene: &ufbx::Scene, node_mesh: &HashMap<u32, u32>) -> Vec<NodeAsset> {
    let mut index_of: HashMap<u32, u32> = HashMap::with_capacity(scene.nodes.len());
    for i in 0..scene.nodes.len() {
        index_of.insert(scene.nodes[i].element.element_id, i as u32);
    }

    let mut nodes: Vec<NodeAsset> = Vec::with_capacity(scene.nodes.len());
    for i in 0..scene.nodes.len() {
        let node: &ufbx::Node = &scene.nodes[i];
        let lt = &node.local_transform;
        nodes.push(NodeAsset {
            index: i as u32,
            name: node.element.name.to_string(),
            path: String::new(),
            parent: node
                .parent
                .as_ref()
                .and_then(|p| index_of.get(&p.element.element_id).copied()),
            // FBX 的节点显隐不进引擎场景图（`Visibility` 属性在 ufbx 里也不是
            // 逐节点的强语义），一律按可见处理。
            visible: true,
            position: [
                lt.translation.x as f32,
                lt.translation.y as f32,
                lt.translation.z as f32,
            ],
            rotation: [
                lt.rotation.x as f32,
                lt.rotation.y as f32,
                lt.rotation.z as f32,
                lt.rotation.w as f32,
            ],
            scale: [lt.scale.x as f32, lt.scale.y as f32, lt.scale.z as f32],
            mesh: node_mesh.get(&node.element.element_id).copied(),
        });
    }

    // 路径自顶向下拼：先沿父链收集未知段，再回填，避免递归借用。
    let mut paths: Vec<Option<String>> = vec![None; nodes.len()];
    for i in 0..nodes.len() {
        let mut chain: Vec<usize> = Vec::new();
        let mut cur = Some(i);
        while let Some(idx) = cur {
            if let Some(known) = &paths[idx] {
                chain.push(idx);
                let _ = known;
                break;
            }
            chain.push(idx);
            cur = nodes[idx].parent.map(|p| p as usize);
            if chain.len() > 128 {
                break;
            }
        }
        let mut acc = chain
            .last()
            .and_then(|idx| paths[*idx].clone())
            .unwrap_or_default();
        for idx in chain.iter().rev() {
            if paths[*idx].is_some() {
                continue;
            }
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(&nodes[*idx].name);
            paths[*idx] = Some(acc.clone());
        }
    }
    for (i, p) in paths.into_iter().enumerate() {
        nodes[i].path = p.unwrap_or_else(|| nodes[i].name.clone());
    }
    nodes
}

/// 烘焙动画栈：把每个动画栈的节点 TRS 曲线抽成 `AnimClip`。
///
/// 用 ufbx 的 bake 而不是直接读曲线：一是不必在引擎里重实现贝塞尔/阶跃插值，
/// 二是烘焙结果已经把多个 layer 与 blend 结果合到了一起。采样率 30fps，
/// 并开启关键帧精简，避免常量通道产生冗长数据。
#[path = "fbx_anim.rs"]
mod fbx_anim;
pub(crate) use fbx_anim::*;
pub(super) fn extract_material(mat: &ufbx::Material, index: u32, base_dir: &Path) -> MaterialInfo {
    let pbr = &mat.pbr;
    // base_factor 在经典 Phong 材质下可能只携带 1 个分量（仅 x 有值），
    // 直接当 vec4 用会得到 (1,0,0) 这种假红色，因此仅在 3 分量时才采用。
    let mut base = if pbr.base_factor.has_value && pbr.base_factor.value_components >= 3 {
        pbr.base_factor.value_vec4
    } else if pbr.base_color.has_value {
        pbr.base_color.value_vec4
    } else {
        ufbx::Vec4 {
            x: 0.8,
            y: 0.8,
            z: 0.8,
            w: 1.0,
        }
    };
    if base.w <= 0.0 {
        base.w = 1.0;
    }

    MaterialInfo {
        // B3：FBX 的第二套 UV 暂不导入，全部走 TEXCOORD_0。
        uv_set_mask: 0,
        wrap_modes: [r3e_core::texture_wrap::WRAP_UNDECLARED; r3e_core::UV_SLOT_COUNT],
        // FBX 的采样器状态不进这条通道（与 wrap 同口径）。
        filter_modes: [r3e_core::texture_filter::FILTER_UNDECLARED; r3e_core::UV_SLOT_COUNT],
        index,
        name: mat.element.name.to_string(),
        base_color: [base.x as f32, base.y as f32, base.z as f32, base.w as f32],
        emissive_factor: [0.0, 0.0, 0.0],
        emissive_texture: None,
        uv_rotation: 0.0,
        slot_uv: [r3e_core::UvTransform::IDENTITY; r3e_core::UV_SLOT_COUNT],
        double_sided: false,
        // FBX 侧暂无 alphaMode / unlit 语义，恒 false（零迁移）。
        alpha_blend: false,
        unlit: false,
        metallic: map_scalar(&pbr.metalness).clamp(0.0, 1.0),
        roughness: map_scalar(&pbr.roughness).clamp(0.0, 1.0),
        textures: extract_textures(mat, base_dir),
        base_color_texture: None,
        normal_texture: None,
        // FBX 的贴图槽是位图集合，没有 glTF 那两个标量包装器属性。
        normal_scale: None,
        occlusion_strength: None,
        roughness_texture: None,
        roughness_is_packed: false,
        occlusion_texture: None,
        ao_is_packed: false,
        alpha_cutoff: 0.0,
        pbr_extras: r3e_core::scene_material::PbrExtras::default(),
        ext_transmission_texture: None,
        ext_thickness_texture: None,
        ext_anisotropy_texture: None,
        ext_clearcoat_texture: None,
        ext_specular_texture: None,
        ext_specular_color_texture: None,
        ext_sheen_color_texture: None,
        ext_sheen_roughness_texture: None,
        ext_iridescence_texture: None,
        ext_iridescence_thickness_texture: None,
        ext_diffuse_transmission_texture: None,
        ext_diffuse_transmission_color_texture: None,
        ext_retroreflection_texture: None,
        ext_scatter_strength_texture: None,
        ext_multiscatter_color_texture: None,
        ext_clearcoat_roughness_texture: None,
        ext_clearcoat_normal_texture: None,
        hair: None,
    }
}

/// FBX SDK 缺省 diffuse 因子 0.588（sRGB 近似），用来判断「材质没设颜色」。
pub(super) fn is_default_fbx_factor(color: [f32; 4]) -> bool {
    const DEFAULT: f32 = 0.588;
    (color[0] - DEFAULT).abs() < 0.01
        && (color[1] - DEFAULT).abs() < 0.01
        && (color[2] - DEFAULT).abs() < 0.01
}

pub(super) fn map_scalar(map: &ufbx::MaterialMap) -> f32 {
    if map.has_value {
        map.value_vec4.x as f32
    } else {
        0.0
    }
}

pub(super) fn extract_textures(mat: &ufbx::Material, base_dir: &Path) -> Vec<TextureInfo> {
    let mut out = Vec::new();
    for i in 0..mat.textures.len() {
        let slot: &ufbx::MaterialTexture = &mat.textures[i];
        let tex: &ufbx::Texture = &slot.texture;
        let slot_name = if slot.material_prop.is_empty() {
            slot.shader_prop.to_string()
        } else {
            slot.material_prop.to_string()
        };
        out.push(TextureInfo {
            index: 0,
            element_id: tex.element.element_id,
            slot: slot_name,
            filename: tex.filename.to_string(),
            relative_filename: tex.relative_filename.to_string(),
            absolute_filename: tex.absolute_filename.to_string(),
            embedded: !tex.content.is_empty(),
            content_bytes: tex.content.size,
            has_file: tex.has_file,
            uv_set: tex.uv_set.to_string(),
            image: decode_texture(tex, base_dir),
            // FBX 路径不带块直传（样本 0 用例）：字节只从 glTF 的 KTX2 分流里留。
            ktx2: None,
        });
    }
    out
}

impl TextureInfo {
    /// 复制一份并把扁平表下标写进去（像素是 `Arc`，不会重复占内存）。
    pub(super) fn clone_with_index(&self, index: u32) -> Self {
        let mut out = self.clone();
        out.index = index;
        out
    }
}

/// 贴图解码：内嵌内容优先 → ufbx 解析出的绝对路径 → 相对 FBX 目录的路径。
///
/// 三级回退全部失败时返回 `None`，由渲染层退化为「纯色 + 默认白图」，绝不 panic。
pub(super) fn decode_texture(tex: &ufbx::Texture, base_dir: &Path) -> Option<Arc<TextureImage>> {
    // 1) 内嵌在 FBX 里的二进制
    if !tex.content.is_empty() {
        let bytes: &[u8] = &tex.content;
        let name_hint = tex.filename.to_string();
        if let Some(image) = decode_image_bytes(bytes, Some(&name_hint)) {
            return Some(image);
        }
        log::warn!(
            "asset: 贴图 `{}` 内嵌数据（{} 字节）解码失败",
            tex.filename,
            tex.content.size
        );
    }

    // 2) 外部文件：绝对路径 → 相对 FBX 目录
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !tex.absolute_filename.is_empty() {
        candidates.push(PathBuf::from(tex.absolute_filename.to_string()));
    }
    for rel in [&tex.relative_filename, &tex.filename] {
        if !rel.is_empty() {
            // FBX 里常见 Windows 反斜杠分隔，先原样拼，再按 `/` 归一化拼一次。
            let raw = rel.to_string();
            candidates.push(base_dir.join(&raw));
            candidates.push(base_dir.join(raw.replace('\\', "/")));
        }
    }

    for path in candidates {
        if !path.is_file() {
            continue;
        }
        match std::fs::read(&path) {
            Ok(bytes) => match decode_image_bytes(&bytes, path.to_str()) {
                Some(image) => return Some(image),
                None => log::warn!("asset: 贴图 `{}` 不是可识别的图片格式", path.display()),
            },
            Err(err) => log::warn!("asset: 读取贴图 `{}` 失败：{err}", path.display()),
        }
    }
    None
}

/// 解码一张贴图。先按文件头嗅探；TGA / BMP 这类没有可靠 magic 的格式靠扩展名兜底。
/// 从磁盘直接加载一张贴图（png / jpg / tga / bmp）。
///
/// UI 图片这类「按路径取图」的场景复用同一条解码链路，省得再引一份 image 依赖；
/// 失败返回 `None`（调用方自行决定回退成纯色块还是报错）。
pub fn load_texture_image(path: impl AsRef<Path>) -> Option<TextureImage> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).ok()?;
    decode_image_bytes(&bytes, path.to_str()).map(|image| (*image).clone())
}

pub(crate) fn decode_image_bytes(
    bytes: &[u8],
    name_hint: Option<&str>,
) -> Option<Arc<TextureImage>> {
    if bytes.is_empty() {
        return None;
    }
    // 独立贴图通道同样要能吃 `.ktx2`（B7 后半）：判据是魔数，不是扩展名。
    if crate::gltf_ktx2::is_ktx2(bytes) {
        return match crate::gltf_ktx2::decode(bytes) {
            Ok(image) => Some(image),
            Err(err) => {
                log::warn!("贴图 KTX2 解码失败: {err}");
                None
            }
        };
    }
    let decoded = image::load_from_memory(bytes).or_else(|err| {
        let ext = name_hint
            .and_then(|name| std::path::Path::new(name).extension())
            .and_then(|ext| ext.to_str())
            .and_then(image::ImageFormat::from_extension);
        match ext {
            Some(format) => image::load_from_memory_with_format(bytes, format).map_err(|inner| {
                log::debug!("按扩展名 {format:?} 解码仍失败: {inner}（嗅探错误: {err}）");
                inner
            }),
            None => Err(err),
        }
    });
    let image = match decoded {
        Ok(image) => image,
        Err(err) => {
            log::debug!("贴图解码失败: {err}");
            return None;
        }
    }
    .to_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    Some(Arc::new(TextureImage::new(width, height, image.into_raw())))
}

/// 从材质槽位里挑一个当 base color：按常见命名优先级取第一个命中的。
pub(super) fn pick_base_color_texture(textures: &[TextureInfo]) -> Option<u32> {
    const PREFERRED: [&str; 5] = [
        "diffusecolor",
        "basecolor",
        "base_color",
        "albedo",
        "diffuse",
    ];
    for want in PREFERRED {
        if let Some(tex) = textures
            .iter()
            .find(|t| t.slot.to_ascii_lowercase().contains(want))
        {
            return Some(tex.index);
        }
    }
    // 兜底：命名里没有上面的常见词时，交给 core 的槽位分类统一判定
    // （扩展二十一加入，不改变上面几个命中优先级）。
    textures
        .iter()
        .find(|t| classify_slot(&t.slot) == TextureSlot::BaseColor)
        .map(|t| t.index)
}

/// 材质里挑出的 PBR 数据贴图（下标指向 `AssetEntry::textures`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PbrTextureSlots {
    pub normal: Option<u32>,
    pub roughness: Option<u32>,
    /// 选中的粗糙度图是否来自 `MetallicRoughness` 合并槽（B 通道有金属度）。
    pub roughness_is_packed: bool,
    pub occlusion: Option<u32>,
    /// AO 与粗糙度是否共用同一张图（两下标相等且来自合并槽）。
    pub ao_is_packed: bool,
}

/// 按槽位名挑出法线 / 粗糙度 / AO 贴图（扩展二十一）。
///
/// 槽位名五花八门（`NormalMap` / `Maya|normalCamera` / `Ambient_Occlusion` …
/// 也有只写 `AO`、`tex_roughness` 的），统一交给 [`classify_slot`] 判定，
/// 同一个用途只取扁平表里第一个命中的贴图。`bump`（高度图）**不**当法线用。
pub fn pick_pbr_textures(textures: &[TextureInfo]) -> PbrTextureSlots {
    let mut slots = PbrTextureSlots::default();
    for tex in textures {
        match classify_slot(&tex.slot) {
            TextureSlot::Normal if slots.normal.is_none() => slots.normal = Some(tex.index),
            TextureSlot::Roughness if slots.roughness.is_none() => {
                slots.roughness = Some(tex.index)
            }
            // 合并图也落到粗糙度槽位，但额外记下 B 通道有金属度，供 shader 读取。
            TextureSlot::MetallicRoughness if slots.roughness.is_none() => {
                slots.roughness = Some(tex.index);
                slots.roughness_is_packed = true;
            }
            TextureSlot::Occlusion if slots.occlusion.is_none() => {
                slots.occlusion = Some(tex.index)
            }
            _ => {}
        }
    }
    slots.ao_is_packed = match (slots.roughness, slots.occlusion) {
        (Some(r), Some(a)) => r == a && slots.roughness_is_packed,
        _ => false,
    };
    slots
}

#[allow(clippy::too_many_arguments)]
pub(super) fn extract_mesh(
    mesh: &ufbx::Mesh,
    node: &ufbx::Node,
    source_path: &str,
    materials: &[MaterialInfo],
    material_id_to_index: &HashMap<u32, u32>,
    parent_of: &HashMap<u32, u32>,
    name_of: &HashMap<u32, String>,
    node_index_of: &HashMap<u32, u32>,
) -> Result<(MeshAsset, Option<SkinData>), AssetError> {
    let world = mat4_from(&node.geometry_to_world);
    let normal_matrix = world.inverse().transpose();
    let has_normal = mesh.vertex_normal.exists;
    let has_uv = mesh.vertex_uv.exists;

    // ---- 顶点：必须按「角点（corner）」拆分，而不是按 ufbx 顶点号 ----
    //
    // ufbx 的 position/normal/uv 是三套独立的取值空间：mesh.vertex_indices[c] 把角点
    // 映射到位号数组，vertex_normal.indices[c] / vertex_uv.indices[c] 映射到法线/UV 数组。
    // 同一个位号在不同角点上可能带不同 UV（UV 接缝）或不同法线（硬边），
    // 因此这里以 (position, normal, uv) 三元组去重生成最终顶点，
    // 并由角点号反查输出顶点号，保证 GPU 侧拿到的是自洽的顶点缓冲。
    let corner_count = mesh.num_indices;
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut corner_to_vertex: Vec<u32> = vec![0; corner_count];
    // 输出顶点 → ufbx 顶点（控制点）号：蒙皮权重按 ufbx 顶点号索引，必须留映射（P4）
    let mut vertex_pos_index: Vec<u32> = Vec::new();
    let mut dedup: HashMap<(u32, u32, u32), u32> = HashMap::new();

    let mut aabb_min = Vec3::splat(f32::INFINITY);
    let mut aabb_max = Vec3::splat(f32::NEG_INFINITY);

    for (c, slot) in corner_to_vertex.iter_mut().enumerate() {
        let pos_ix = mesh.vertex_indices.get(c).copied().unwrap_or(0);
        let nrm_ix = if has_normal {
            mesh.vertex_normal.indices.get(c).copied().unwrap_or(0)
        } else {
            0
        };
        let uv_ix = if has_uv {
            mesh.vertex_uv.indices.get(c).copied().unwrap_or(0)
        } else {
            0
        };
        let key = (pos_ix, nrm_ix, uv_ix);
        if let Some(&out) = dedup.get(&key) {
            *slot = out;
            continue;
        }

        // 位置：geometry_to_world 承担单位换算与轴向转换（M0 探针结论）
        let p = mesh
            .vertex_position
            .values
            .get(pos_ix as usize)
            .copied()
            .unwrap_or(ufbx::Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            });
        let wp = ufbx::transform_position(&node.geometry_to_world, p);
        let wp = Vec3::new(wp.x as f32, wp.y as f32, wp.z as f32);
        aabb_min = aabb_min.min(wp);
        aabb_max = aabb_max.max(wp);

        // 法线：缺失时 ufbx 会生成 generated_normals，取不到则退化为 +Y
        let n_local = if has_normal {
            mesh.vertex_normal
                .values
                .get(nrm_ix as usize)
                .copied()
                .unwrap_or(ufbx::Vec3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                })
        } else {
            ufbx::Vec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            }
        };
        let n = normal_matrix.transform_vector3(Vec3::new(
            n_local.x as f32,
            n_local.y as f32,
            n_local.z as f32,
        ));
        let n = if n.length_squared() > 1e-12 {
            n.normalize()
        } else {
            Vec3::new(0.0, 1.0, 0.0)
        };

        // UV：FBX 原点在左下，引擎在左上 → v' = 1 - v
        let (u, v) = if has_uv {
            let uv = mesh
                .vertex_uv
                .values
                .get(uv_ix as usize)
                .copied()
                .unwrap_or(ufbx::Vec2 { x: 0.0, y: 0.0 });
            (uv.x as f32, 1.0 - uv.y as f32)
        } else {
            (0.0, 0.0)
        };

        let out = positions.len() as u32;
        vertex_pos_index.push(pos_ix);
        positions.push([wp.x, wp.y, wp.z]);
        normals.push([n.x, n.y, n.z]);
        uvs.push([u, v]);
        dedup.insert(key, out);
        *slot = out;
    }

    if !aabb_min.is_finite() || !aabb_max.is_finite() {
        aabb_min = Vec3::ZERO;
        aabb_max = Vec3::ZERO;
    }

    // ---- 索引：逐 face 三角化，禁止用 num_indices 直接拼 ----
    let mut indices: Vec<u32> = Vec::with_capacity(mesh.num_triangles * 3);
    let mut material_parts: Vec<MaterialPart> = Vec::new();
    let mut face_tris: Vec<u32> = Vec::new();

    let mut part_mat: Option<Option<u32>> = None; // Some(当前分区的材质下标)

    for fi in 0..mesh.num_faces {
        let face = mesh.faces[fi];
        ufbx::triangulate_face_vec(&mut face_tris, mesh, face);
        if face_tris.is_empty() {
            continue;
        }
        if mesh.reversed_winding {
            let tris = face_tris.len() / 3;
            for t in 0..tris {
                face_tris.swap(t * 3 + 1, t * 3 + 2);
            }
        }

        let raw_material = mesh.face_material.get(fi).copied().unwrap_or(0);
        let global_material = material_of(mesh, raw_material, material_id_to_index);
        let material_name = global_material
            .and_then(|idx| materials.get(idx as usize))
            .map(|m| m.name.clone())
            .unwrap_or_default();

        let tri_count = (face_tris.len() / 3) as u32;
        let tri_offset = (indices.len() / 3) as u32;
        // triangulate_face_vec 输出的是角点号，必须经 corner_to_vertex 转成顶点号
        indices.extend(
            face_tris
                .iter()
                .map(|&c| corner_to_vertex.get(c as usize).copied().unwrap_or(0)),
        );

        // 连续同材质 face 合并为一个分区
        let same_part = match part_mat {
            Some(prev) => prev == global_material,
            None => false,
        };
        if same_part {
            if let Some(last) = material_parts.last_mut() {
                last.triangle_count += tri_count;
            }
        } else {
            material_parts.push(MaterialPart {
                material_index: global_material,
                material_name: material_name.clone(),
                triangle_offset: tri_offset,
                triangle_count: tri_count,
                variant_materials: Vec::new(),
            });
            part_mat = Some(global_material);
        }
    }

    // ---- 蒙皮（P4）：关节表 + 每顶点 joint/weight ----
    let (skin_data, joints, weights) =
        extract_skinning(mesh, &vertex_pos_index, node_index_of, parent_of, name_of);

    Ok((
        MeshAsset {
            name: mesh.element.name.to_string(),
            node_path: node_path_of(node.element.element_id, parent_of, name_of),
            positions,
            normals,
            uvs,
            // B3：FBX 的顶点色（`LayerElementColor`）与第二套 UV 暂不导入，
            // 空数组表示「没有」——顶点侧保持缺省的恒等值（白 / 0）。
            uvs1: Vec::new(),
            colors: Vec::new(),
            indices,
            primitive_mode: 4,
            has_explicit_normals: true,
            instance_trs: Vec::new(),
            material_parts,
            aabb_min: [aabb_min.x, aabb_min.y, aabb_min.z],
            aabb_max: [aabb_max.x, aabb_max.y, aabb_max.z],
            joints,
            weights,
            // 真正下标由 import_fbx 在收集骨骼表时回填
            skin: skin_data.as_ref().map(|_| 0),
            // FBX 的 blend shape 暂不导入（扩展三十六只打通 glTF 形状）：
            // 空集即「没有形变」，渲染与脚本侧行为与扩展三十五一致。
            morph: MorphSet::default(),
            morph_weights: Vec::new(),
            // FBX 不导入 blend shape，自然也没有形变取景盒。
            morph_frame_aabb: None,
            node_local_matrix: world.to_cols_array_2d(),
            source_path: source_path.to_string(),
            source_vertex_count: mesh.num_vertices,
            source_face_count: mesh.num_faces,
            source_triangle_count: mesh.num_triangles,
        },
        skin_data,
    ))
}

/// 抽取一个网格的蒙皮（P4）。
///
/// ufbx 的权重是**按 ufbx 顶点号（控制点）聚集**的：
/// `deformer.vertices[v]` 给出该顶点在 `deformer.weights` 里的区间
/// `[weight_begin, weight_begin + num_weights)`，区间内每项是
/// `(cluster_index, weight)`。而引擎顶点是按角点拆分的，所以要用
/// `vertex_pos_index` 把每个输出顶点映射回 ufbx 顶点号。
///
/// 返回 `(骨骼表, 每顶点关节槽位, 每顶点权重)`；无蒙皮时返回 `(None, vec![], vec![])`。
pub(super) fn extract_skinning(
    mesh: &ufbx::Mesh,
    vertex_pos_index: &[u32],
    node_index_of: &HashMap<u32, u32>,
    parent_of: &HashMap<u32, u32>,
    name_of: &HashMap<u32, String>,
) -> (Option<SkinData>, Vec<[u16; 4]>, Vec<[f32; 4]>) {
    let Some(deformer) = mesh.skin_deformers.first() else {
        return (None, Vec::new(), Vec::new());
    };
    if mesh.skin_deformers.len() > 1 {
        log::warn!(
            "网格 `{}` 有 {} 个 skin deformer，只使用第一个",
            mesh.element.name,
            mesh.skin_deformers.len()
        );
    }

    // cluster 下标 → 关节槽位（骨骼表下标）；拿不到骨骼节点的 cluster 直接丢弃
    let mut slot_of_cluster: Vec<Option<u16>> = vec![None; deformer.clusters.len()];
    let mut joints: Vec<SkinJoint> = Vec::new();
    for (ci, cluster) in deformer.clusters.iter().enumerate() {
        let Some(bone) = cluster.bone_node.as_ref() else {
            continue;
        };
        let bone_id = bone.element.element_id;
        let Some(&node_index) = node_index_of.get(&bone_id) else {
            log::warn!(
                "蒙皮 cluster `{}` 的骨骼节点不在节点树里，已跳过",
                cluster.element.name
            );
            continue;
        };
        if joints.len() >= r3e_core::MAX_JOINT_MATRICES {
            log::warn!(
                "关节数超过上限 {}，后续关节被丢弃",
                r3e_core::MAX_JOINT_MATRICES
            );
            break;
        }
        slot_of_cluster[ci] = Some(joints.len() as u16);
        joints.push(SkinJoint {
            node_index,
            path: node_path_of(bone_id, parent_of, name_of),
            bind_world: mat4_from(&cluster.bind_to_world),
            inverse_bind: None,
        });
    }

    if joints.is_empty() {
        return (None, Vec::new(), Vec::new());
    }

    let mut joints_out: Vec<[u16; 4]> = Vec::with_capacity(vertex_pos_index.len());
    let mut weights_out: Vec<[f32; 4]> = Vec::with_capacity(vertex_pos_index.len());
    let mut overflow = 0usize;
    let mut orphan = 0usize;

    for &pos_ix in vertex_pos_index {
        let mut acc: Vec<(u16, f32)> = Vec::new();
        if let Some(sv) = deformer.vertices.get(pos_ix as usize) {
            let begin = sv.weight_begin as usize;
            let end = begin + sv.num_weights as usize;
            if sv.num_weights as usize > 4 {
                overflow += 1;
            }
            for k in begin..end.min(deformer.weights.len()) {
                let w = deformer.weights[k];
                let Some(Some(slot)) = slot_of_cluster.get(w.cluster_index as usize) else {
                    continue;
                };
                let weight = w.weight as f32;
                if weight > 0.0 {
                    acc.push((*slot, weight));
                }
            }
        }
        if acc.is_empty() {
            orphan += 1;
        }
        // 权重大的优先保留前 4 个，再归一化（保证着色器里 sum(weight)=1）
        acc.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        acc.truncate(4);
        let sum: f32 = acc.iter().map(|(_, w)| *w).sum();
        let mut j = [0u16; 4];
        let mut wt = [0.0f32; 4];
        if sum > 1e-6 {
            for (i, (slot, w)) in acc.iter().enumerate() {
                j[i] = *slot;
                wt[i] = w / sum;
            }
        }
        joints_out.push(j);
        weights_out.push(wt);
    }

    if overflow > 0 {
        log::warn!(
            "网格 `{}` 有 {overflow} 个顶点权重数超过 4，已截断",
            mesh.element.name
        );
    }
    if orphan > 0 {
        log::debug!(
            "网格 `{}` 有 {orphan} 个顶点没有有效权重（按静止位置绘制）",
            mesh.element.name
        );
    }

    let data = SkinData {
        name: if deformer.element.name.is_empty() {
            mesh.element.name.to_string()
        } else {
            deformer.element.name.to_string()
        },
        joints,
    };
    (Some(data), joints_out, weights_out)
}

pub(super) fn material_of(
    mesh: &ufbx::Mesh,
    raw_material: u32,
    material_id_to_index: &HashMap<u32, u32>,
) -> Option<u32> {
    if mesh.materials.is_empty() {
        return None;
    }
    let idx = raw_material as usize;
    if idx >= mesh.materials.len() {
        return Some(0);
    }
    let mat: &ufbx::Material = &mesh.materials[idx];
    material_id_to_index
        .get(&mat.element.element_id)
        .copied()
        .or(Some(raw_material))
}

pub(super) fn node_path_of(
    id: u32,
    parent_of: &HashMap<u32, u32>,
    name_of: &HashMap<u32, String>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = Some(id);
    for _ in 0..64 {
        let Some(c) = cur else { break };
        if let Some(name) = name_of.get(&c) {
            if !name.is_empty() {
                parts.push(name.clone());
            }
        }
        cur = parent_of.get(&c).copied();
    }
    parts.reverse();
    parts.join("/")
}
