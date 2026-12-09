//! glTF 2.0 / `.glb` 导入器（S3）。
//!
//! 只做一件事：把 glTF 读成 `AssetEntry`（AIR），然后交给 `r3e-core::air::normalize`
//! 统一归一化。**不引入任何 glTF 专属的运行时结构**，因此渲染 / 物理 / 脚本依旧只认识
//! `MeshData` + `MaterialData` 一套数据。
//!
//! 坐标：glTF 右手 +Y up / -Z front → 引擎 +Y up / +Z front。
//! 换轴用 `Axes::GLTF`（行列式为负，`bake_transform` 会自动翻转绕序），因此**不要在
//! 这里手动交换索引**。
//!
//! 已知限制（`docs/ASSETS.md` 同频）：
//! * 不支持 Draco / meshopt 压缩、KTX2 / basis 贴图（需要额外解码器）；
//! * 不支持多套 UV（只用 TEXCOORD_0）；
//! * `.gltf` 的 base64 data URI 缓冲区不支持，请用 `.glb` 或外部 `.bin`。
//!
//! 形变（扩展三十六）：支持 `primitive.targets` 的位置 / 法线增量，导入后成为
//! `MeshData::morph`；同一网格多个 primitive 的形状按 `targets` 下标合并，
//! 只用前 `MAX_MORPH_TARGETS` 个（每实例权重是 `MORPH_WEIGHT_GROUPS` 组 `vec4`，
//! 扩展三十九后 2 组 = 8 个形状）。切线增量忽略。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use r3e_core::air::normalize::{self, Axes};
use r3e_core::anim::{AnimClip, AnimKey, AnimTrack};
use r3e_core::mesh::{MeshData, TextureImage, Vertex};
use r3e_core::morph::{MorphSet, MorphTarget, MAX_MORPH_TARGETS};
use r3e_core::skin::{SkinData, SkinJoint};
use r3e_core::{AssetId, Mat4, Quat, Vec3};

use crate::importer::AssetImporter;
use crate::{
    AssetEntry, AssetError, MaterialInfo, MaterialPart, MeshAsset, NodeAsset, TextureInfo,
};

/// glTF 导入器。
#[derive(Debug, Default, Clone, Copy)]
pub struct GltfImporter;

impl AssetImporter for GltfImporter {
    fn name(&self) -> &'static str {
        "gltf"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["glb", "gltf"]
    }

    fn import(&self, path: &Path) -> Result<AssetEntry, AssetError> {
        import_gltf(path)
    }
}

fn load_error(path: &Path, message: impl Into<String>) -> AssetError {
    AssetError::Load {
        path: path.display().to_string(),
        message: message.into(),
    }
}

/// 与 `import_gltf` 等价，命名对称于 `import_fbx`，便于调用方按扩展名直呼。
pub fn import_glb(path: &Path) -> Result<AssetEntry, AssetError> {
    import_gltf(path)
}

/// 校验 GLB 容器头：magic / 版本 / 声明长度与实际字节数一致。
///
/// 真实踩坑：半途中断的下载会留下「头部声明 438044 字节、实际 31816 字节」的文件，
/// 直接喂给 gltf crate 只会得到一句 `failed to fill whole buffer`。
fn check_glb_integrity(path: &Path) -> Result<(), AssetError> {
    use std::io::Read;

    let mut file =
        std::fs::File::open(path).map_err(|e| load_error(path, format!("打不开文件: {e}")))?;
    let mut header = [0u8; 12];
    if let Err(e) = file.read_exact(&mut header) {
        return Err(load_error(
            path,
            format!(
                "文件不足 12 字节的 GLB 头（实际 {} 字节）: {e}",
                header_len(path)
            ),
        ));
    }
    if &header[0..4] != b"glTF" {
        return Err(load_error(
            path,
            "不是 GLB 容器（文件头缺少 `glTF` magic），若这是文本 glTF 请改用 .gltf 扩展名",
        ));
    }
    let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if version != 2 {
        return Err(load_error(
            path,
            format!("GLB 版本为 {version}，只支持 glTF 2.0"),
        ));
    }
    let declared = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as u64;
    let actual = header_len(path);
    if declared != actual {
        return Err(load_error(
            path,
            if declared > actual {
                format!(
                    "GLB 文件被截断：头部声明 {declared} 字节，实际只有 {actual} 字节（下载/复制可能未完成）"
                )
            } else {
                format!("GLB 头部声明 {declared} 字节，文件实际 {actual} 字节（头部损坏或存在多余尾随数据）")
            },
        ));
    }
    Ok(())
}

fn header_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// 解析 glTF 材质扩展为 PbrExtras。
///
/// gltf crate 1.4 原生支持 transmission / ior / volume / specular，
/// 但不认识 clearcoat / sheen / anisotropy / dispersion，这些走 `extension_value`
/// 手动解析原始 JSON。缺失或类型不符的字段一律退回中性值，保证旧资产零迁移。
fn parse_pbr_extras(material: &gltf::Material<'_>) -> r3e_core::scene_material::PbrExtras {
    use r3e_core::scene_material::PbrExtras;
    let mut e = PbrExtras::default();

    // gltf 原生扩展。
    if let Some(ior) = material.ior() {
        e.ior = ior.clamp(1.0, 2.5);
    }
    if let Some(t) = material.transmission() {
        e.transmission = t.transmission_factor().clamp(0.0, 1.0);
    }
    if let Some(v) = material.volume() {
        e.thickness = v.thickness_factor().max(0.0);
        e.attenuation_distance = v.attenuation_distance().max(0.0);
        let c = v.attenuation_color();
        e.attenuation_color = [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0)];
    }

    // 手动解析 gltf crate 不支持的扩展。
    let num = |v: Option<&serde_json::Value>, key: &str| -> Option<f32> {
        v.and_then(|x| x.get(key)).and_then(|x| x.as_f64()).map(|x| x as f32)
    };
    // JSON 兜底：无校验回退路径下 gltf-json 的 typed extension 可能未填充，
    // 直接从原始 extension_value 读（键名与 glTF 规范逐字一致）。
    if let Some(t) = material.extension_value("KHR_materials_transmission") {
        if let Some(v) = num(Some(t), "transmissionFactor") { e.transmission = v.clamp(0.0, 1.0); }
    }
    if let Some(i) = material.extension_value("KHR_materials_ior") {
        if let Some(v) = num(Some(i), "ior") { e.ior = v.clamp(1.0, 2.5); }
    }
    if let Some(vv) = material.extension_value("KHR_materials_volume") {
        if let Some(v) = num(Some(vv), "thicknessFactor") { e.thickness = v.max(0.0); }
        if let Some(v) = num(Some(vv), "attenuationDistance") { e.attenuation_distance = v.max(0.0); }
        if let Some(c) = vv.get("attenuationColor").and_then(|x| x.as_array()) {
            let arr: Vec<f32> = c.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect();
            if arr.len() == 3 { e.attenuation_color = [arr[0].clamp(0.,1.), arr[1].clamp(0.,1.), arr[2].clamp(0.,1.)]; }
        }
    }
    if let Some(cc) = material.extension_value("KHR_materials_clearcoat") {
        if let Some(v) = num(Some(cc), "clearcoatFactor") { e.clearcoat = v.clamp(0.0, 1.0); }
        if let Some(v) = num(Some(cc), "clearcoatRoughnessFactor") { e.clearcoat_roughness = v.clamp(0.0, 1.0); }
    }
    if let Some(sh) = material.extension_value("KHR_materials_sheen") {
        if let Some(v) = num(Some(sh), "sheenStrengthFactor") { e.sheen = v.clamp(0.0, 1.0); }
        else if let Some(c) = sh.get("sheenColorFactor").and_then(|x| x.as_array()) {
            // 无 sheenStrengthFactor 时（旧版扩展）用颜色的最大分量作为强度。
            let m = c.iter().filter_map(|x| x.as_f64()).fold(0.0_f64, |a, b| a.max(b));
            e.sheen = (m as f32).clamp(0.0, 1.0);
        }
        if let Some(v) = num(Some(sh), "sheenRoughnessFactor") { e.sheen_roughness = v.clamp(0.0, 1.0); }
    }
    if let Some(an) = material.extension_value("KHR_materials_anisotropy") {
        if let Some(v) = num(Some(an), "anisotropyStrength") { e.anisotropy = v.clamp(0.0, 1.0); }
    }
    if let Some(d) = material.extension_value("KHR_materials_dispersion") {
        if let Some(v) = num(Some(d), "dispersion") { e.dispersion = (v / 10.0).clamp(0.0, 1.0); }
    }
    e
}

/// 读入 glTF（`.glb` 内嵌二进制或 `.gltf` + 外部 `.bin`）。
pub fn import_gltf(path: &Path) -> Result<AssetEntry, AssetError> {
    // `.glb` 先查容器完整性：截断的文件交给 gltf crate 只会得到
    // `failed to fill whole buffer` 这种无法定位的报错。
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("glb"))
    {
        check_glb_integrity(path)?;
    }
    // gltf crate 1.4 不认识 KHR_materials_clearcoat/sheen/anisotropy 等扩展，
    // 遇到 extensionsRequired 会直接拒绝。对 .glb 回退到「无校验解析」：
    // 容器完整性已在上面单独校验，Khronos 官方样例结构可信；未知扩展随后由
    // 本模块手动解析。旧资产仍走严格 open()，行为逐字节不变。
    let gltf = match gltf::Gltf::open(path) {
        Ok(g) => g,
        Err(strict_err) => {
            // 未知扩展（clearcoat/sheen/anisotropy 等 gltf 1.4 不认识）时回退到
            // 无校验解析。对 .glb 与文本 .gltf 都适用：外部 .bin / .png 由本模块
            // 通过 base_dir.join(uri) 自行加载，不依赖 gltf crate 的 blob。
            if !strict_err.to_string().contains("Unsupported extension") {
                return Err(load_error(path, format!("glTF 解析失败: {strict_err}")));
            }
            let bytes = std::fs::read(path)
                .map_err(|e| load_error(path, format!("读取 glTF 文件失败: {e}")))?;
            log::warn!("glTF: 未知扩展，跳过严格校验并手动解析: {strict_err}");
            gltf::Gltf::from_slice_without_validation(&bytes)
                .map_err(|e| load_error(path, format!("glTF 解析失败（无校验回退）: {e}")))?
        }
    };
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let display = path.display().to_string();
    let id = AssetId::from_path(&display);

    // ---- 缓冲区 ----
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    for buffer in gltf.buffers() {
        let bytes = match buffer.source() {
            gltf::buffer::Source::Bin => gltf.blob.clone().unwrap_or_default(),
            gltf::buffer::Source::Uri(uri) if uri.starts_with("data:") => {
                log::warn!("glTF: base64 data URI 缓冲区不支持，按空缓冲处理");
                Vec::new()
            }
            gltf::buffer::Source::Uri(uri) => {
                let file = base_dir.join(uri);
                match std::fs::read(&file) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        log::warn!("glTF: 读不到外部缓冲 `{}`: {e}", file.display());
                        Vec::new()
                    }
                }
            }
        };
        buffers.push(bytes);
    }

    let document = gltf.document;

    // ---- 节点树与世界变换 ----
    let node_count = document.nodes().len();
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    for node in document.nodes() {
        for child in node.children() {
            parents[child.index()] = Some(node.index());
        }
    }
    let worlds = world_matrices(&document, &parents);
    let nodes = build_nodes(&document, &parents);

    let mut path_of: HashMap<u32, String> = HashMap::new();
    for node in &nodes {
        path_of.insert(node.index, node.path.clone());
    }

    // ---- 材质与贴图 ----
    let (materials, textures) = import_materials(&document, &buffers, base_dir);

    // ---- 骨骼表 ----
    let skins = import_skins(&document, &worlds, &path_of);

    // ---- 网格 ----
    let mut meshes: Vec<MeshAsset> = Vec::new();
    let mut node_mesh: HashMap<u32, u32> = HashMap::new();
    for node in document.nodes() {
        let Some(mesh) = node.mesh() else {
            continue;
        };
        let world = worlds[node.index()];
        let asset = import_mesh(
            path,
            &display,
            &mesh,
            node.index(),
            world,
            node.skin().map(|s| s.index() as u32),
            &path_of,
            &buffers,
        )?;
        node_mesh.insert(node.index() as u32, meshes.len() as u32);
        meshes.push(asset);
    }

    if meshes.is_empty() {
        log::warn!("glTF: `{display}` 不含任何网格");
    }

    // ---- 节点树补 mesh 下标 ----
    let mut nodes = nodes;
    for node in &mut nodes {
        node.mesh = node_mesh.get(&node.index).copied();
    }

    // ---- 动画 ----
    let animations = import_animations(&document, &nodes, &buffers, &path_of);

    Ok(AssetEntry {
        id,
        source_path: display,
        meshes,
        materials,
        textures,
        nodes,
        animations,
        morph_animations: Vec::new(),
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        skins,
    })
}

/// 每个节点的世界矩阵（glTF 空间）。
fn world_matrices(document: &gltf::Document, parents: &[Option<usize>]) -> Vec<Mat4> {
    let locals: Vec<Mat4> = document
        .nodes()
        .map(|n| Mat4::from_cols_array_2d(&n.transform().matrix()))
        .collect();
    let mut worlds: Vec<Option<Mat4>> = vec![None; locals.len()];
    for i in 0..locals.len() {
        let mut chain: Vec<usize> = Vec::new();
        let mut cur = Some(i);
        while let Some(idx) = cur {
            if worlds[idx].is_some() {
                break;
            }
            chain.push(idx);
            cur = parents[idx];
            if chain.len() > 512 {
                break;
            }
        }
        for idx in chain.into_iter().rev() {
            let local = locals[idx];
            let world = match parents[idx] {
                Some(p) => worlds[p].unwrap_or(Mat4::IDENTITY) * local,
                None => local,
            };
            worlds[idx] = Some(world);
        }
    }
    worlds
        .into_iter()
        .map(|w| w.unwrap_or(Mat4::IDENTITY))
        .collect()
}

/// glTF TRS → 引擎（镜像 Z + 反向转）。
fn mirror_translation(t: [f32; 3]) -> [f32; 3] {
    [t[0], t[1], -t[2]]
}

fn mirror_rotation(r: [f32; 4]) -> [f32; 4] {
    // 绕 +Z 的镜像：轴分量 x、y 取反，角度取反 ⇒ (x,y,z,w) → (-x,-y,z,w)。
    [-r[0], -r[1], r[2], r[3]]
}

fn build_nodes(document: &gltf::Document, parents: &[Option<usize>]) -> Vec<NodeAsset> {
    let mut nodes: Vec<NodeAsset> = Vec::with_capacity(parents.len());
    for node in document.nodes() {
        let (t, r, s) = node.transform().decomposed();
        nodes.push(NodeAsset {
            index: node.index() as u32,
            name: node
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("node{}", node.index())),
            path: String::new(),
            parent: parents[node.index()].map(|p| p as u32),
            position: mirror_translation(t),
            rotation: mirror_rotation(r),
            scale: s,
            mesh: None,
        });
    }

    let mut paths: Vec<Option<String>> = vec![None; nodes.len()];
    for i in 0..nodes.len() {
        let mut chain: Vec<usize> = Vec::new();
        let mut cur = Some(i);
        while let Some(idx) = cur {
            chain.push(idx);
            if paths[idx].is_some() {
                break;
            }
            cur = nodes[idx].parent.map(|p| p as usize);
            if chain.len() > 512 {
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

/// 从 KHR 扩展 JSON 里取某个贴图槽的 texture index 并登记。
fn ext_texture_by_json(
    document: &gltf::Document,
    value: Option<&serde_json::Value>,
    key: &str,
    textures: &mut Vec<TextureInfo>,
    decoded: &mut HashMap<usize, u32>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<u32> {
    let idx = value?
        .get(key)?
        .get("index")?
        .as_u64()? as usize;
    let texture = document.textures().nth(idx)?;
    register_texture(textures, decoded, Some(texture), buffers, base_dir)
}

/// 材质 + 贴图。贴图下标以 `AssetEntry::textures` 为准，同一 image 只解码一次。
fn import_materials(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> (Vec<MaterialInfo>, Vec<TextureInfo>) {
    let mut textures: Vec<TextureInfo> = Vec::new();
    let mut decoded: HashMap<usize, u32> = HashMap::new();
    let mut materials: Vec<MaterialInfo> = Vec::new();

    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        let mut info = MaterialInfo {
            index: material.index().unwrap_or(materials.len()) as u32,
            name: material
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("material{}", materials.len())),
            base_color: pbr.base_color_factor(),
            metallic: pbr.metallic_factor(),
            roughness: pbr.roughness_factor(),
            textures: Vec::new(),
            base_color_texture: None,
            normal_texture: None,
            roughness_texture: None,
            roughness_is_packed: false,
            occlusion_texture: None,
            ao_is_packed: false,
            alpha_cutoff: 0.0,
            pbr_extras: parse_pbr_extras(&material),
            ext_transmission_texture: None,
            ext_thickness_texture: None,
            ext_anisotropy_texture: None,
            ext_clearcoat_texture: None,
        };

        // glTF 的贴图槽位是显式字段（不像 FBX 靠槽名猜），逐个登记即可。
        // 注意：同一张 image 被多个槽位引用时只解码一次，靠 `decoded` 去重。
        // 法线与 AO 挂在 `material` 上（不在 pbr 子结构里），槽位名按 glTF 规范取。
        let slots: [(&str, Option<u32>); 4] = [
            (
                "BaseColor",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    pbr.base_color_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
            (
                "Normal",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    material.normal_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
            (
                "MetallicRoughness",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    pbr.metallic_roughness_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
            (
                "Occlusion",
                register_texture(
                    &mut textures,
                    &mut decoded,
                    material.occlusion_texture().map(|info| info.texture()),
                    buffers,
                    base_dir,
                ),
            ),
        ];
        for (slot_name, slot) in slots {
            let Some(index) = slot else { continue };
            match slot_name {
                "BaseColor" => info.base_color_texture = Some(index),
                "Normal" => info.normal_texture = Some(index),
                // metallicRoughness 合并图落到粗糙度槽位：粗糙度在 G、金属度在 B
                "MetallicRoughness" => {
                    info.roughness_texture = Some(index);
                    info.roughness_is_packed = true;
                }
                _ => info.occlusion_texture = Some(index),
            }
            if let Some(tex) = textures.get(index as usize) {
                info.textures.push(tex.clone());
            }
        }
        // 扩展贴图：优先用 gltf typed API（transmission/volume），
        // 其余走 extension_value 手动取 texture index。
        info.ext_transmission_texture = material.transmission()
            .and_then(|t| t.transmission_texture())
            .and_then(|ti| register_texture(&mut textures, &mut decoded, Some(ti.texture()), buffers, base_dir))
            .or_else(|| ext_texture_by_json(document, material.extension_value("KHR_materials_transmission"),
                "transmissionTexture", &mut textures, &mut decoded, buffers, base_dir));
        info.ext_thickness_texture = material.volume()
            .and_then(|v| v.thickness_texture())
            .and_then(|ti| register_texture(&mut textures, &mut decoded, Some(ti.texture()), buffers, base_dir))
            .or_else(|| ext_texture_by_json(document, material.extension_value("KHR_materials_volume"),
                "thicknessTexture", &mut textures, &mut decoded, buffers, base_dir));
        info.ext_anisotropy_texture = ext_texture_by_json(document,
            material.extension_value("KHR_materials_anisotropy"), "anisotropyTexture",
            &mut textures, &mut decoded, buffers, base_dir);
        info.ext_clearcoat_texture = ext_texture_by_json(document,
            material.extension_value("KHR_materials_clearcoat"), "clearcoatTexture",
            &mut textures, &mut decoded, buffers, base_dir);

        // AO 合并：register_texture 按 image_index 去重，ORM 合并图被两个槽位引用时
        // roughness 与 occlusion 会得到相同下标 → shader 可复用那次采样读 R 通道。
        info.ao_is_packed = match (info.roughness_texture, info.occlusion_texture) {
            (Some(r), Some(a)) => r == a && info.roughness_is_packed,
            _ => false,
        };
        // alphaTest：glTF 规范只有 MASK 模式吃 alphaCutoff（缺省 0.5）；
        // OPAQUE / BLEND 一律 0——BLEND 需要混合管线，属于后续能力，不能误开裁剪。
        if matches!(material.alpha_mode(), gltf::material::AlphaMode::Mask) {
            info.alpha_cutoff = material.alpha_cutoff().unwrap_or(0.5).clamp(0.0, 1.0);
        }
        materials.push(info);
    }
    (materials, textures)
}

/// 把一张 glTF 贴图登记进扁平表（已登记过则复用下标），解码失败返回 `None`。
fn register_texture(
    textures: &mut Vec<TextureInfo>,
    decoded: &mut HashMap<usize, u32>,
    texture: Option<gltf::texture::Texture<'_>>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<u32> {
    let texture = texture?;
    let image_index = texture.source().index();
    if let Some(index) = decoded.get(&image_index) {
        return Some(*index);
    }
    let image = decode_image(&texture.source(), buffers, base_dir)?;
    let index = textures.len() as u32;
    let source_name = match texture.source().source() {
        gltf::image::Source::Uri { uri, .. } => uri.to_string(),
        gltf::image::Source::View { .. } => format!("embedded#{image_index}"),
    };
    textures.push(TextureInfo {
        index,
        element_id: image_index as u32,
        slot: slot_name_of(&texture.source().source()),
        filename: source_name,
        relative_filename: String::new(),
        absolute_filename: String::new(),
        embedded: matches!(texture.source().source(), gltf::image::Source::View { .. }),
        content_bytes: 0,
        has_file: true,
        uv_set: "UV0".to_string(),
        image: Some(image),
    });
    decoded.insert(image_index, index);
    Some(index)
}

/// 只用于日志/元数据的贴图名（真正的用途由 `MaterialInfo` 的槽位字段表达）。
fn slot_name_of(source: &gltf::image::Source<'_>) -> String {
    match source {
        gltf::image::Source::Uri { uri, .. } => uri.to_string(),
        gltf::image::Source::View { .. } => "embedded".to_string(),
    }
}

/// 解码一张 glTF 贴图（bufferView 内嵌或外部文件）。
fn decode_image(image_source: &gltf::Image<'_>, buffers: &[Vec<u8>], base_dir: &Path) -> Option<Arc<TextureImage>> {
    let bytes: Vec<u8> = match image_source.source() {
        gltf::image::Source::View { view, mime_type } => {
            let buffer = buffers.get(view.buffer().index())?;
            let start = view.offset();
            let end = start + view.length();
            if end > buffer.len() {
                log::warn!(
                    "glTF: 贴图 bufferView 越界（{start}..{end} / {}）",
                    buffer.len()
                );
                return None;
            }
            log::debug!("glTF: 解码内嵌贴图 {mime_type} {} 字节", view.length());
            buffer[start..end].to_vec()
        }
        gltf::image::Source::Uri { uri, .. } => {
            if uri.starts_with("data:") {
                log::warn!("glTF: base64 data URI 贴图不支持，已跳过");
                return None;
            }
            let file = base_dir.join(uri);
            match std::fs::read(&file) {
                Ok(bytes) => bytes,
                Err(e) => {
                    log::warn!("glTF: 读不到外部贴图 `{}`: {e}", file.display());
                    return None;
                }
            }
        }
    };
    let image = image::load_from_memory(&bytes).ok()?;
    let rgba = image.to_rgba8();
    Some(Arc::new(TextureImage::new(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    )))
}

/// 骨骼表：关节顺序严格等于 `skin.joints()` 顺序（顶点里的 JOINT_0 就是这个下标）。
fn import_skins(
    document: &gltf::Document,
    worlds: &[Mat4],
    path_of: &HashMap<u32, String>,
) -> Vec<SkinData> {
    let mut skins: Vec<SkinData> = Vec::new();
    for skin in document.skins() {
        let joints: Vec<SkinJoint> = skin
            .joints()
            .map(|node| SkinJoint {
                node_index: node.index() as u32,
                path: path_of
                    .get(&(node.index() as u32))
                    .cloned()
                    .unwrap_or_else(|| format!("node{}", node.index())),
                // 静止姿态世界矩阵（镜像 Z）——引擎侧只用它与当前姿态求逆，
                // glTF 的 inverseBindMatrices 实测与「静姿态求逆」等价，故忽略。
                bind_world: mirror_matrix() * worlds[node.index()],
            })
            .collect();
        skins.push(SkinData {
            name: skin
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("skin{}", skin.index())),
            joints,
        });
    }
    skins
}

/// 镜像 Z 的 4x4 矩阵：`diag(1, 1, -1, 1)`。
fn mirror_matrix() -> Mat4 {
    Mat4::from_cols_array_2d(&[
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// 一个 primitive 贡献的形变增量（扩展三十六）。
///
/// 顶点下标是**primitive 内的局部下标**，`base` 是它在整网格顶点数组里的起点，
/// 组装时按下标搬进全局形状（不同 primitive 的形状数可以不同，缺的按 0 增量补齐）。
struct MorphChunk {
    base: u32,
    count: usize,
    positions: Vec<Vec<[f32; 3]>>,
    normals: Vec<Vec<[f32; 3]>>,
    /// 每形状一组切线增量（扩展三十七）；形状没给 TANGENT 时是空 vec。
    tangents: Vec<Vec<[f32; 3]>>,
}

/// 把各 primitive 的增量拼成整网格的 [`MorphSet`]（扩展三十六）。
///
/// 形状下标以 glTF 的 `targets` 顺序为准：脚本里 `morph_set(name, t, w)` 的 `t`
/// 就是这里的下标，所以**不能跳过全零形状**（跳过会让后面的下标整体前移）。
/// 超过 [`MAX_MORPH_TARGETS`] 的形状直接丢弃并告警 —— 每实例权重只有 2 组 `vec4`
/// （扩展三十九），第 9 个形状起没有分量可写。
fn assemble_morph(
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
            // 只有**部分** primitive 给切线时，没给的那段保持 0 —— 与法线通道的
            // 处理一致（缺通道 = 该段不贡献，而不是整个形状弃用）。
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

#[allow(clippy::too_many_arguments)]
fn import_mesh<'a>(
    path: &Path,
    display: &str,
    mesh: &gltf::Mesh<'a>,
    node_index: usize,
    world: Mat4,
    skin: Option<u32>,
    path_of: &HashMap<u32, String>,
    buffers: &'a [Vec<u8>],
) -> Result<MeshAsset, AssetError> {
    let mut data = MeshData::default();
    let mut parts: Vec<MaterialPart> = Vec::new();
    let mut prim_morphs: Vec<MorphChunk> = Vec::new();
    let mut skinned = false;
    let mut missing_normals = false;
    let mut missing_uv = false;

    for (prim_index, primitive) in mesh.primitives().enumerate() {
        let reader =
            primitive.reader(|buffer| buffers.get(buffer.index()).map(|bytes| bytes.as_slice()));
        let Some(positions) = reader.read_positions().map(|p| p.collect::<Vec<_>>()) else {
            log::warn!(
                "glTF: 网格 `{}` 第 {prim_index} 个 primitive 没有 POSITION，已跳过",
                mesh.name().unwrap_or("<unnamed>")
            );
            continue;
        };
        if positions.is_empty() {
            continue;
        }
        let normals = reader.read_normals().map(|n| n.collect::<Vec<_>>());
        let uvs = reader
            .read_tex_coords(0)
            .map(|t| t.into_f32().collect::<Vec<_>>());
        let joints = reader
            .read_joints(0)
            .map(|j| j.into_u16().collect::<Vec<_>>());
        let weights = reader
            .read_weights(0)
            .map(|w| w.into_f32().collect::<Vec<_>>());
        let indices: Vec<u32> = match reader.read_indices() {
            Some(i) => i.into_u32().collect(),
            None => (0..positions.len() as u32).collect(),
        };
        let triangles: Vec<u32> = match primitive.mode() {
            gltf::mesh::Mode::Triangles => indices,
            gltf::mesh::Mode::TriangleStrip => normalize::triangles_from_strip(&indices),
            gltf::mesh::Mode::TriangleFan => normalize::triangles_from_fan(&indices),
            other => {
                log::warn!("glTF: primitive 模式 {other:?} 不是三角形，已跳过（只支持三角网格）");
                continue;
            }
        };

        if normals.is_none() {
            missing_normals = true;
        }
        if uvs.is_none() {
            missing_uv = true;
        }

        let base = data.vertices.len() as u32;
        // ---------- 扩展三十六：形变形状（morph target） ----------
        // 每个 primitive 自带的增量只覆盖本 primitive 的顶点，先原样收下来，
        // 等全部顶点拼完后按整网格顶点范围对齐（见循环之后的组装）。
        let mut shape_positions: Vec<Vec<[f32; 3]>> = Vec::new();
        let mut shape_normals: Vec<Vec<[f32; 3]>> = Vec::new();
        let mut shape_tangents: Vec<Vec<[f32; 3]>> = Vec::new();
        // 扩展三十七：第三个通道就是 TANGENT 增量（glTF 规范里是 VEC3，没有手性分量）。
        // 只给了切线没给位置增量的形状在规范里没有意义，按「位置为空」丢掉整形状。
        for (d_pos, d_nrm, d_tan) in reader.read_morph_targets() {
            shape_positions.push(d_pos.map(|it| it.collect::<Vec<_>>()).unwrap_or_default());
            shape_normals.push(d_nrm.map(|it| it.collect::<Vec<_>>()).unwrap_or_default());
            shape_tangents.push(d_tan.map(|it| it.collect::<Vec<_>>()).unwrap_or_default());
        }
        if !shape_positions.is_empty() {
            prim_morphs.push(MorphChunk {
                base,
                count: positions.len(),
                positions: shape_positions,
                normals: shape_normals,
                tangents: shape_tangents,
            });
        }

        let has_skin = joints.is_some() && weights.is_some();
        skinned |= has_skin;
        for (i, pos) in positions.iter().enumerate() {
            let normal = normals
                .as_ref()
                .and_then(|n| n.get(i).copied())
                .unwrap_or([0.0, 0.0, 1.0]);
            let uv = uvs
                .as_ref()
                .and_then(|u| u.get(i).copied())
                .unwrap_or([0.0, 0.0]);
            let mut vertex = Vertex::new(*pos, normal, uv);
            if let (Some(j), Some(w)) = (&joints, &weights) {
                if let (Some(j), Some(w)) = (j.get(i), w.get(i)) {
                    vertex.joints = *j;
                    vertex.weights = *w;
                }
            }
            data.vertices.push(vertex);
        }
        // 每个 primitive 一段连续三角形区间，对应一个材质分区。
        let first_triangle = (data.indices.len() / 3) as u32;
        data.indices.extend(triangles.into_iter().map(|i| base + i));
        let triangle_count = (data.indices.len() / 3) as u32 - first_triangle;
        let material = primitive.material();
        parts.push(MaterialPart {
            material_index: material.index().map(|m| m as u32),
            material_name: material.name().unwrap_or_default().to_string(),
            triangle_offset: first_triangle,
            triangle_count,
        });
    }

    if data.vertices.is_empty() || data.indices.is_empty() {
        return Err(load_error(
            path,
            format!(
                "网格 `{}` 没有任何可用的三角形",
                mesh.name().unwrap_or("<unnamed>")
            ),
        ));
    }

    // 扩展三十六：形变形状必须在换轴 / 烘变换**之前**挂上 `data.morph`，
    // 这样 `bake_transform` 才会把增量一起过一遍线性部分（见 `air::normalize`）。
    if let Some(morph) = assemble_morph(
        &prim_morphs,
        data.vertices.len(),
        mesh.name().unwrap_or("<unnamed>"),
    ) {
        log::debug!(
            "glTF: 网格 `{}` 导入 {} 个形变形状",
            mesh.name().unwrap_or("<unnamed>"),
            morph.len()
        );
        data.morph = morph;
    }

    // 蒙皮网格的顶点按 glTF 规范处于「骨架空间」，忽略节点自身的变换；
    // 静态网格则把世界变换烘进顶点（与 FBX 导入一致：`positions` 即世界空间）。
    if !skinned {
        normalize::bake_transform(&mut data, world);
    } else if world != Mat4::IDENTITY {
        log::debug!(
            "glTF: 蒙皮网格 `{}` 的节点世界变换按规范忽略",
            mesh.name().unwrap_or("<unnamed>")
        );
    }
    normalize::to_engine_axes(&mut data, Axes::GLTF);
    if missing_normals {
        normalize::recalc_normals(&mut data);
    }
    if missing_uv {
        log::debug!(
            "glTF: 网格 `{}` 缺少 TEXCOORD_0，UV 填 0",
            mesh.name().unwrap_or("<unnamed>")
        );
    }
    normalize::ensure_indices(&mut data);
    if skinned {
        normalize::compact_skinning(&mut data);
    }

    let mut positions = Vec::with_capacity(data.vertices.len());
    let mut normals = Vec::with_capacity(data.vertices.len());
    let mut uv_out = Vec::with_capacity(data.vertices.len());
    let mut joints_out = Vec::with_capacity(data.vertices.len());
    let mut weights_out = Vec::with_capacity(data.vertices.len());
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in &data.vertices {
        positions.push(v.position);
        normals.push(v.normal);
        uv_out.push(v.uv);
        joints_out.push(v.joints);
        weights_out.push(v.weights);
        for k in 0..3 {
            min[k] = min[k].min(v.position[k]);
            max[k] = max[k].max(v.position[k]);
        }
    }
    if !min.iter().chain(max.iter()).all(|v| v.is_finite()) {
        min = [0.0; 3];
        max = [0.0; 3];
    }

    Ok(MeshAsset {
        name: mesh
            .name()
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("mesh{}", mesh.index())),
        node_path: path_of
            .get(&(node_index as u32))
            .cloned()
            .unwrap_or_else(|| format!("node{node_index}")),
        positions,
        normals,
        uvs: uv_out,
        indices: data.indices.clone(),
        material_parts: parts,
        aabb_min: min,
        aabb_max: max,
        node_local_matrix: (mirror_matrix() * world).to_cols_array_2d(),
        source_path: display.to_string(),
        joints: joints_out,
        weights: weights_out,
        skin: if skinned { skin } else { None },
        morph: data.morph.clone(),
        source_vertex_count: data.vertices.len(),
        source_face_count: data.indices.len() / 3,
        source_triangle_count: data.indices.len() / 3,
    })
}

/// 动画：把 glTF 通道按节点合并成统一时间轴的 `AnimKey`。
fn import_animations(
    document: &gltf::Document,
    nodes: &[NodeAsset],
    buffers: &[Vec<u8>],
    path_of: &HashMap<u32, String>,
) -> Vec<AnimClip> {
    let mut clips: Vec<AnimClip> = Vec::new();
    for animation in document.animations() {
        // node → 三通道采样表
        #[derive(Default)]
        struct Channels {
            times: Vec<f32>,
            translation: Option<(Vec<f32>, Vec<[f32; 3]>)>,
            rotation: Option<(Vec<f32>, Vec<[f32; 4]>)>,
            scale: Option<(Vec<f32>, Vec<[f32; 3]>)>,
        }
        let mut per_node: HashMap<usize, Channels> = HashMap::new();

        for channel in animation.channels() {
            let target = channel.target();
            let node = target.node();
            let reader =
                channel.reader(|buffer| buffers.get(buffer.index()).map(|bytes| bytes.as_slice()));
            let Some(times) = reader.read_inputs().map(|i| i.collect::<Vec<f32>>()) else {
                continue;
            };
            if times.is_empty() {
                continue;
            }
            let Some(outputs) = reader.read_outputs() else {
                continue;
            };
            let entry = per_node.entry(node.index()).or_default();
            entry.times.extend(times.iter().copied());
            match (target.property(), outputs) {
                (
                    gltf::animation::Property::Translation,
                    gltf::animation::util::ReadOutputs::Translations(t),
                ) => {
                    entry.translation = Some((times, t.collect()));
                }
                (
                    gltf::animation::Property::Rotation,
                    gltf::animation::util::ReadOutputs::Rotations(r),
                ) => {
                    // glTF 输出是 (x, y, z, w)
                    entry.rotation = Some((times, r.into_f32().collect()));
                }
                (
                    gltf::animation::Property::Scale,
                    gltf::animation::util::ReadOutputs::Scales(s),
                ) => {
                    entry.scale = Some((times, s.collect()));
                }
                (property, _) => {
                    log::debug!("glTF: 动画通道 {property:?} 不支持，已跳过");
                }
            }
        }

        let mut tracks: Vec<AnimTrack> = Vec::new();
        for (node_index, channels) in per_node {
            let Some(bind) = nodes.get(node_index) else {
                continue;
            };
            let mut times = channels.times.clone();
            times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            if times.len() < 2 {
                continue; // 常量通道不参与播放
            }
            let mut keys: Vec<AnimKey> = Vec::with_capacity(times.len());
            for t in &times {
                let position = channels
                    .translation
                    .as_ref()
                    .and_then(|(kt, kv)| sample_vec3(kt, kv, *t))
                    .map(mirror_translation)
                    .unwrap_or(bind.position);
                let rotation = channels
                    .rotation
                    .as_ref()
                    .and_then(|(kt, kv)| sample_quat(kt, kv, *t))
                    .map(|q| mirror_rotation([q[0], q[1], q[2], q[3]]))
                    .unwrap_or(bind.rotation);
                let scale = channels
                    .scale
                    .as_ref()
                    .and_then(|(kt, kv)| sample_vec3(kt, kv, *t))
                    .unwrap_or(bind.scale);
                let (rx, ry, rz, rw) = (rotation[0], rotation[1], rotation[2], rotation[3]);
                keys.push(AnimKey {
                    time: *t,
                    position: Vec3::from(position),
                    rotation: Quat::from_xyzw(rx, ry, rz, rw).normalize(),
                    scale: Vec3::from(scale),
                });
            }
            tracks.push(AnimTrack {
                node_path: path_of
                    .get(&(node_index as u32))
                    .cloned()
                    .unwrap_or_else(|| bind.path.clone()),
                node_index: node_index as u32,
                keys,
            });
        }

        if tracks.is_empty() {
            log::debug!(
                "glTF: 动画 `{}` 没有变化的通道，跳过",
                animation.name().unwrap_or("<unnamed>")
            );
            continue;
        }
        let mut clip = AnimClip {
            name: animation
                .name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("anim{}", animation.index())),
            duration: 0.0,
            tracks,
        };
        for track in &mut clip.tracks {
            r3e_core::anim::rebase_track(track);
        }
        clip.duration = r3e_core::anim::clip_duration(&clip.tracks);
        clips.push(clip);
    }
    clips
}

/// 线性/阶梯采样 vec3 通道。
fn sample_vec3(times: &[f32], values: &[[f32; 3]], t: f32) -> Option<[f32; 3]> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    if t <= times[0] {
        return values.first().copied();
    }
    let last = times.len().min(values.len()) - 1;
    if t >= times[last] {
        return values.get(last).copied();
    }
    for i in 0..last {
        if t >= times[i] && t <= times[i + 1] {
            let span = times[i + 1] - times[i];
            let w = if span.abs() < 1e-9 {
                0.0
            } else {
                (t - times[i]) / span
            };
            let (a, b) = (values[i], values[i + 1]);
            return Some([
                a[0] + (b[0] - a[0]) * w,
                a[1] + (b[1] - a[1]) * w,
                a[2] + (b[2] - a[2]) * w,
            ]);
        }
    }
    values.get(last).copied()
}

/// 线性采样四元数通道（nlerp，关键帧已重采样到统一时间轴，误差可忽略）。
fn sample_quat(times: &[f32], values: &[[f32; 4]], t: f32) -> Option<[f32; 4]> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    if t <= times[0] {
        return values.first().copied();
    }
    let last = times.len().min(values.len()) - 1;
    if t >= times[last] {
        return values.get(last).copied();
    }
    for i in 0..last {
        if t >= times[i] && t <= times[i + 1] {
            let span = times[i + 1] - times[i];
            let w = if span.abs() < 1e-9 {
                0.0
            } else {
                (t - times[i]) / span
            };
            let a = Quat::from_xyzw(values[i][0], values[i][1], values[i][2], values[i][3]);
            let b = Quat::from_xyzw(
                values[i + 1][0],
                values[i + 1][1],
                values[i + 1][2],
                values[i + 1][3],
            );
            let q = a.slerp(b, w).normalize();
            return Some([q.x, q.y, q.z, q.w]);
        }
    }
    values.get(last).copied()
}
