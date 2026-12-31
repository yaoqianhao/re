//! 毛发资产组装：OBJ 发卡 + 手动指定贴图 → 带毛发契约的 AIR 文档。
//!
//! 组装结果只在内存里形成 [`AirDoc`]；预览与导出都走引擎同一套 AIR 编解码，
//! 保证「面板里看到的」与「引擎读到的」是同一份毛发材质（`material_extensions[].hair`）。
//! 引擎侧消费口径：AIR 导入 → `MaterialInfo.hair = Some(HairProfile)` →
//! `MaterialData.hair` → 独立前向毛发管线（`hair.wgsl`）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use r3e_asset::air_import::{
    self, slot as air_slot, AirDoc, AirHairProfile, AirMaterial, AirMaterialExtension,
    AirMaterialPart, AirMesh, AirTexture,
};
use r3e_asset::obj_import::import_obj;
use r3e_asset::{decode_image_rgba, encode_png_rgba, image_dimensions, sniff_mime};

#[path = "hair_scan.rs"]
mod hair_scan;
pub use hair_scan::{apply_autofill, autofill_slots};
use hair_scan::{encode_base64, relative_path_string};

/// 毛发材质可手动指定的贴图槽位（顺序即界面与自动匹配顺序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HairSlot {
    /// 基础色（RGB；若 PNG 自带 alpha 通道则直接作为发卡透明蒙版）。
    BaseColor = 0,
    /// 独立透明蒙版（灰度/R 通道）；指定后合并进基础色贴图的 A 通道。
    Alpha = 1,
    /// 切线空间法线贴图。
    Normal = 2,
    /// 高光强度贴图（毛发管线的 `t_specular_map.r`）。
    Specular = 3,
    /// 环境光遮蔽贴图（AIR `occlusionTexture`）。
    Occlusion = 4,
    /// 深度贴图：层间自遮蔽（AIR 毛发契约 `depthTexture`）。
    Depth = 5,
    /// 发根贴图：细化根梢压暗（AIR 毛发契约 `rootTexture`）。
    Root = 6,
    /// 发束 ID 贴图：逐发束明暗变化（AIR 毛发契约 `idTexture`）。
    Id = 7,
}

impl HairSlot {
    pub const ALL: [HairSlot; 8] = [
        HairSlot::BaseColor,
        HairSlot::Alpha,
        HairSlot::Normal,
        HairSlot::Specular,
        HairSlot::Occlusion,
        HairSlot::Depth,
        HairSlot::Root,
        HairSlot::Id,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            HairSlot::BaseColor => "基础色（颜色）",
            HairSlot::Alpha => "透明通道（Alpha）",
            HairSlot::Normal => "法线",
            HairSlot::Specular => "高光（Specular）",
            HairSlot::Occlusion => "AO（遮蔽）",
            HairSlot::Depth => "深度（Depth）",
            HairSlot::Root => "发根（Root）",
            HairSlot::Id => "发束 ID（ID）",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            HairSlot::BaseColor => "color / diffuse / albedo（PNG 自带 alpha 可直接用）",
            HairSlot::Alpha => "可选：单独 Alpha 贴图（会合并进基础色 A 通道）",
            HairSlot::Normal => "normals 贴图",
            HairSlot::Specular => "SPECULAR 贴图（取 R 通道）",
            HairSlot::Occlusion => "可选：AO / occlusion 贴图",
            HairSlot::Depth => "DEPTH 贴图（层间自遮蔽，取 R 通道）",
            HairSlot::Root => "ROOT 贴图（发根压暗遮罩，取 R 通道）",
            HairSlot::Id => "ID 贴图（逐发束随机明暗，取 R 通道）",
        }
    }
}

/// 毛发几何形态选项（写入 AIR 毛发契约的 `kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HairKindOption {
    Card,
    Strand,
}

impl HairKindOption {
    pub fn label(self) -> &'static str {
        match self {
            HairKindOption::Card => "发卡（Card）",
            HairKindOption::Strand => "发丝（Strand）",
        }
    }

    pub fn as_air_str(self) -> &'static str {
        match self {
            HairKindOption::Card => "card",
            HairKindOption::Strand => "strand",
        }
    }
}

/// 毛发组装参数（与 `HairProfile` 字段对齐，附带导出开关）。
#[derive(Debug, Clone, Copy)]
pub struct HairOptions {
    /// 几何单位缩放（OBJ 无单位；素材为 mm 时可填 0.001）。
    pub scale: f32,
    pub kind: HairKindOption,
    pub specular_strength: f32,
    pub roughness: f32,
    pub transmission: f32,
    pub root_darkening: f32,
    pub root_at_v0: bool,
    /// 发卡 alpha 裁剪阈值（0 = 仅 A2C，不硬裁）。
    pub alpha_cutoff: f32,
    /// AIR 导出时是否把贴图 base64 内嵌（预览路径始终内嵌）。
    pub embed_textures: bool,
}

impl Default for HairOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            kind: HairKindOption::Card,
            specular_strength: 0.65,
            roughness: 0.32,
            transmission: 0.22,
            root_darkening: 0.35,
            root_at_v0: true,
            alpha_cutoff: 0.35,
            embed_textures: true,
        }
    }
}

/// 一个待组装的毛发部件：一个 OBJ + 各槽位贴图。
#[derive(Debug, Clone)]
pub struct HairPart {
    pub obj: PathBuf,
    /// 空 = 用 OBJ 文件名作为材质 / 部件名。
    pub name: String,
    pub textures: [Option<PathBuf>; 8],
}

impl HairPart {
    pub fn from_obj(obj: PathBuf) -> Self {
        Self {
            obj,
            name: String::new(),
            textures: std::array::from_fn(|_| None),
        }
    }

    pub fn texture(&self, slot: HairSlot) -> Option<&Path> {
        self.textures[slot.index()].as_deref()
    }
}

/// AIR 写盘格式选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HairExportFormat {
    Bin,
    Json,
    Both,
}

impl HairExportFormat {
    pub const ALL: [HairExportFormat; 3] = [
        HairExportFormat::Bin,
        HairExportFormat::Json,
        HairExportFormat::Both,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HairExportFormat::Bin => "AIRB 二进制（.air.bin）",
            HairExportFormat::Json => "AIR JSON（.air.json）",
            HairExportFormat::Both => "两者都写（.air.bin + .air.json）",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            HairExportFormat::Bin => "bin",
            HairExportFormat::Json => "json",
            HairExportFormat::Both => "both",
        }
    }
}

// ---------------------------------------------------------------------------
// 组装 / 预览 / 导出
// ---------------------------------------------------------------------------

fn unique_material_name(doc: &AirDoc, base: &str) -> String {
    let exists = |name: &str| doc.materials.iter().any(|m| m.name == name);
    if !exists(base) {
        return base.to_owned();
    }
    for n in 2.. {
        let candidate = format!("{base}#{n}");
        if !exists(&candidate) {
            return candidate;
        }
    }
    base.to_owned()
}

#[allow(clippy::too_many_arguments)]
fn add_texture(
    doc: &mut AirDoc,
    cache: &mut HashMap<String, u32>,
    path: &Path,
    slot_name: &str,
    merge_alpha: Option<&Path>,
    options: &HairOptions,
    output_dir: Option<&Path>,
) -> Result<u32, String> {
    if !path.is_file() {
        return Err(format!("贴图不存在：{}", path.display()));
    }
    let key = format!(
        "{}|{}",
        path.display(),
        merge_alpha
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    );
    if let Some(&index) = cache.get(&key) {
        return Ok(index);
    }
    // merge_alpha 存在时需要新像素（颜色 RGB + alpha 掩码），该贴图强制内嵌。
    let (bytes, width, height, force_embed) = match merge_alpha {
        Some(alpha_path) => {
            if !alpha_path.is_file() {
                return Err(format!("Alpha 贴图不存在：{}", alpha_path.display()));
            }
            let color_bytes = std::fs::read(path)
                .map_err(|err| format!("读取颜色贴图 {} 失败：{err}", path.display()))?;
            let alpha_bytes = std::fs::read(alpha_path)
                .map_err(|err| format!("读取 Alpha 贴图 {} 失败：{err}", alpha_path.display()))?;
            let (w, h, mut rgba) = decode_image_rgba(&color_bytes)
                .map_err(|err| format!("解码颜色贴图 {} 失败：{err}", path.display()))?;
            let (aw, ah, alpha) = decode_image_rgba(&alpha_bytes)
                .map_err(|err| format!("解码 Alpha 贴图 {} 失败：{err}", alpha_path.display()))?;
            if (w, h) != (aw, ah) {
                return Err(format!(
                    "Alpha 贴图 {} 尺寸 {aw}x{ah} 与颜色贴图 {} 尺寸 {w}x{h} 不一致",
                    alpha_path.display(),
                    path.display()
                ));
            }
            for (pixel, mask) in rgba.chunks_exact_mut(4).zip(alpha.chunks_exact(4)) {
                pixel[3] = mask[0];
            }
            let png = encode_png_rgba(w, h, &rgba)?;
            (png, w, h, true)
        }
        None => {
            let bytes = std::fs::read(path)
                .map_err(|err| format!("读取贴图 {} 失败：{err}", path.display()))?;
            let (w, h) = image_dimensions(&bytes).unwrap_or((0, 0));
            (bytes, w, h, false)
        }
    };
    let embed = options.embed_textures || force_embed;
    let (data_base64, source_path) = if embed {
        (Some(encode_base64(&bytes)), None)
    } else {
        let rel = match output_dir {
            Some(dir) => relative_path_string(path, dir),
            None => path.display().to_string().replace('\\', "/"),
        };
        (None, Some(rel))
    };
    let (out_w, out_h) = if width == 0 || height == 0 {
        (None, None)
    } else {
        (Some(width), Some(height))
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("texture")
        .to_owned();
    let index = doc.textures.len() as u32;
    doc.textures.push(AirTexture {
        index,
        name,
        slot: slot_name.to_owned(),
        mime_type: sniff_mime(&bytes).to_owned(),
        width: out_w,
        height: out_h,
        bytes: bytes.len() as u64,
        embedded: embed,
        data_base64,
        source_path,
    });
    if out_w.is_none() {
        doc.note(format!(
            "贴图 `{}` 未能读出头尺寸（可能不是 PNG / JPEG 等常见格式）",
            path.display()
        ));
    }
    cache.insert(key, index);
    Ok(index)
}

/// 把若干「OBJ + 贴图」部件组装成 AIR 文档（已完成校验与统计）。
///
/// `output_label` 写进 `source.path`；`output_dir` 仅在 `embed_textures = false`
/// 时用于计算贴图相对路径。
pub fn build_doc(
    parts: &[HairPart],
    options: &HairOptions,
    output_label: &str,
    output_dir: Option<&Path>,
) -> Result<AirDoc, String> {
    if parts.is_empty() {
        return Err("请至少添加一个毛发 OBJ".to_owned());
    }
    if !options.scale.is_finite() || options.scale <= 0.0 {
        return Err(format!("单位缩放必须是正数，当前 {}", options.scale));
    }
    let mut doc = AirDoc::new("obj", output_label);
    doc.generator = "r3e asset3d hair assembly".to_owned();
    doc.source.container = "obj".to_owned();
    let mut texture_cache: HashMap<String, u32> = HashMap::new();
    let mut total_source_bytes = 0u64;

    for part in parts {
        if part.obj.as_os_str().is_empty() {
            return Err("存在未填写 OBJ 路径的毛发部件".to_owned());
        }
        total_source_bytes += std::fs::metadata(&part.obj).map(|m| m.len()).unwrap_or(0);
        let entry = import_obj(&part.obj).map_err(|err| format!("导入 OBJ 失败：{err}"))?;
        let base_name = if part.name.trim().is_empty() {
            part.obj
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("hair")
                .to_owned()
        } else {
            part.name.trim().to_owned()
        };
        let name = unique_material_name(&doc, &base_name);

        if part.textures[HairSlot::Alpha.index()].is_some()
            && part.textures[HairSlot::BaseColor.index()].is_none()
        {
            return Err(format!(
                "部件 `{name}` 指定了 Alpha 贴图但没有基础色贴图（请先指定基础色）"
            ));
        }
        let color = match part.texture(HairSlot::BaseColor) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                air_slot::BASE_COLOR,
                part.texture(HairSlot::Alpha),
                options,
                output_dir,
            )?),
            None => None,
        };
        let normal = match part.texture(HairSlot::Normal) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                air_slot::NORMAL,
                None,
                options,
                output_dir,
            )?),
            None => None,
        };
        let specular = match part.texture(HairSlot::Specular) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                "specularTexture",
                None,
                options,
                output_dir,
            )?),
            None => None,
        };
        let occlusion = match part.texture(HairSlot::Occlusion) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                air_slot::OCCLUSION,
                None,
                options,
                output_dir,
            )?),
            None => None,
        };
        let depth = match part.texture(HairSlot::Depth) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                air_slot::HAIR_DEPTH,
                None,
                options,
                output_dir,
            )?),
            None => None,
        };
        let root = match part.texture(HairSlot::Root) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                air_slot::HAIR_ROOT,
                None,
                options,
                output_dir,
            )?),
            None => None,
        };
        let id = match part.texture(HairSlot::Id) {
            Some(path) => Some(add_texture(
                &mut doc,
                &mut texture_cache,
                path,
                air_slot::HAIR_ID,
                None,
                options,
                output_dir,
            )?),
            None => None,
        };

        let material_index = doc.materials.len() as u32;
        doc.materials.push(AirMaterial {
            index: material_index,
            name: name.clone(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: options.roughness,
            base_color_texture: color,
            normal_texture: normal,
            occlusion_texture: occlusion,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            double_sided: true,
            ..Default::default()
        });
        doc.material_extensions.push(AirMaterialExtension {
            material: material_index,
            alpha_mask: true,
            alpha_cutoff: options.alpha_cutoff.clamp(0.0, 1.0),
            specular_texture: specular,
            hair: Some(AirHairProfile {
                kind: options.kind.as_air_str().to_owned(),
                specular_strength: options.specular_strength,
                roughness: options.roughness,
                transmission: options.transmission,
                root_darkening: options.root_darkening,
                root_at_v0: options.root_at_v0,
                depth_texture: depth,
                root_texture: root,
                id_texture: id,
            }),
            ..AirMaterialExtension::new(material_index)
        });

        for mesh in &entry.meshes {
            if mesh.positions.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            let s = options.scale;
            let positions: Vec<[f32; 3]> = mesh
                .positions
                .iter()
                .map(|p| [p[0] * s, p[1] * s, p[2] * s])
                .collect();
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for p in &positions {
                for axis in 0..3 {
                    min[axis] = min[axis].min(p[axis]);
                    max[axis] = max[axis].max(p[axis]);
                }
            }
            let mesh_name = if mesh.name.trim().is_empty() {
                name.clone()
            } else {
                mesh.name.clone()
            };
            let node = if mesh.node_path.trim().is_empty() {
                name.clone()
            } else {
                mesh.node_path.clone()
            };
            let triangles = (mesh.indices.len() / 3) as u32;
            doc.meshes.push(AirMesh {
                name: mesh_name,
                node,
                positions,
                normals: mesh.normals.clone(),
                uvs: mesh.uvs.clone(),
                indices: mesh.indices.clone(),
                material_parts: vec![AirMaterialPart {
                    material: Some(material_index),
                    material_name: name.clone(),
                    triangle_offset: 0,
                    triangle_count: triangles,
                }],
                aabb_min: min,
                aabb_max: max,
                source_vertex_count: mesh.source_vertex_count as u32,
                source_face_count: mesh.source_face_count as u32,
                source_triangle_count: mesh.source_triangle_count as u32,
                ..Default::default()
            });
        }
    }
    if doc.meshes.is_empty() {
        return Err("所选 OBJ 里没有可用的网格".to_owned());
    }
    doc.source.path = output_label.to_owned();
    doc.source.bytes = total_source_bytes;
    doc.finalize();
    Ok(doc)
}

/// 预编码成 AIRB 字节（供视口 `start_air_bytes` 走引擎 AIR 导入预览）。
pub fn preview_bytes(doc: &AirDoc) -> Result<Vec<u8>, String> {
    air_import::encode_bin(doc)
}

/// 把输出基路径规范化后按格式派生 `.air.bin` / `.air.json` 路径。
pub fn export_paths(base: &str, format: HairExportFormat) -> (Option<PathBuf>, Option<PathBuf>) {
    let raw = base.trim();
    let raw = if raw.is_empty() {
        "assembled_hair"
    } else {
        raw
    };
    let stripped = raw
        .strip_suffix(".air.bin")
        .or_else(|| raw.strip_suffix(".air.json"))
        .or_else(|| raw.strip_suffix(".airb"))
        .or_else(|| raw.strip_suffix(".air"))
        .unwrap_or(raw);
    let stem = if stripped.is_empty() { raw } else { stripped };
    let bin = matches!(format, HairExportFormat::Bin | HairExportFormat::Both)
        .then(|| PathBuf::from(format!("{stem}.air.bin")));
    let json = matches!(format, HairExportFormat::Json | HairExportFormat::Both)
        .then(|| PathBuf::from(format!("{stem}.air.json")));
    (bin, json)
}

/// 导出 AIR（编码后回读自检；阻断级问题拒绝落盘），返回写出的路径与字节数。
pub fn export_hair(
    doc: &AirDoc,
    base: &str,
    format: HairExportFormat,
) -> Result<Vec<(PathBuf, u64)>, String> {
    let (bin, json) = export_paths(base, format);
    air_import::write_air_doc(doc, format.as_str(), bin.as_deref(), json.as_deref())
}

/// 导出前计算相对路径用的输出目录（仅 `embed_textures = false` 时用到）。
pub fn export_dir(base: &str, format: HairExportFormat) -> PathBuf {
    let (bin, json) = export_paths(base, format);
    bin.or(json)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_asset::AssetId;

    fn scratch(tag: &str) -> PathBuf {
        let base = std::env::var("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("r3e-hair-tests");
        let dir = base.join(tag);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    const OBJ_QUAD: &str = "\
o card
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
f 1/1 2/2 3/3 4/4
";

    fn png(path: &Path, rgba: [u8; 4]) {
        let pixels: Vec<u8> = rgba.repeat(4);
        let bytes = encode_png_rgba(2, 2, &pixels).expect("encode png");
        std::fs::write(path, bytes).expect("write png");
    }

    fn sample_part(dir: &Path) -> HairPart {
        let obj = dir.join("card.obj");
        std::fs::write(&obj, OBJ_QUAD).expect("write obj");
        let color = dir.join("card-color.png");
        let alpha = dir.join("card-alpha.png");
        let normal = dir.join("card-normal.png");
        let spec = dir.join("card-specular.png");
        let ao = dir.join("card-ao.png");
        let depth = dir.join("card-depth.png");
        let root = dir.join("card-root.png");
        let id = dir.join("card-id.png");
        // 颜色贴图原 alpha 为 0；独立 Alpha 为 255，合并后应变成不透明。
        png(&color, [20, 40, 60, 0]);
        png(&alpha, [255, 255, 255, 255]);
        png(&normal, [128, 128, 255, 255]);
        png(&spec, [200, 200, 200, 255]);
        png(&ao, [250, 250, 250, 255]);
        png(&depth, [180, 180, 180, 255]);
        png(&root, [90, 90, 90, 255]);
        png(&id, [220, 220, 220, 255]);
        let mut part = HairPart::from_obj(obj);
        part.textures[HairSlot::BaseColor.index()] = Some(color);
        part.textures[HairSlot::Alpha.index()] = Some(alpha);
        part.textures[HairSlot::Normal.index()] = Some(normal);
        part.textures[HairSlot::Specular.index()] = Some(spec);
        part.textures[HairSlot::Occlusion.index()] = Some(ao);
        part.textures[HairSlot::Depth.index()] = Some(depth);
        part.textures[HairSlot::Root.index()] = Some(root);
        part.textures[HairSlot::Id.index()] = Some(id);
        part
    }

    #[test]
    fn assembled_hair_roundtrips_through_engine_air_import() {
        let dir = scratch("roundtrip");
        let part = sample_part(&dir);
        let options = HairOptions {
            scale: 0.01,
            ..Default::default()
        };
        let doc = build_doc(&[part], &options, "hair_test", Some(&dir)).expect("build doc");
        assert_eq!(doc.materials.len(), 1);
        assert_eq!(doc.meshes.len(), 1);
        assert_eq!(
            doc.textures.len(),
            7,
            "基础色 + 合并 Alpha 共 7 张：color/normal/spec/ao/depth/root/id"
        );
        let hair = doc.material_extensions[0]
            .hair
            .as_ref()
            .expect("毛发契约必须写入 material_extensions");
        assert_eq!(hair.kind, "card");
        assert!((hair.specular_strength - 0.65).abs() < 1e-6);
        assert!(doc.material_extensions[0].alpha_mask);
        assert_eq!(doc.material_extensions[0].specular_texture, Some(2));
        assert_eq!(hair.depth_texture, Some(4));
        assert_eq!(hair.root_texture, Some(5));
        assert_eq!(hair.id_texture, Some(6));

        // 与引擎同一路径：AIRB 编码 → 引擎 AIR 导入。
        let bytes = preview_bytes(&doc).expect("AIRB 编码自检");
        let id = AssetId::from_path("hair_test");
        let entry =
            r3e_asset::load_air_bytes(&bytes, id, "hair_test", Some(&dir)).expect("引擎 AIR 导入");
        assert_eq!(entry.meshes.len(), 1);
        let mesh = &entry.meshes[0];
        assert_eq!(mesh.triangle_count(), 2);
        // 单位缩放 0.01 已施加。
        assert!(
            (mesh.aabb_max[0] - 0.01).abs() < 1e-6,
            "{:?}",
            mesh.aabb_max
        );
        let mat = &entry.materials[0];
        let profile = mat.hair.expect("引擎材质必须带 HairProfile");
        assert_eq!(format!("{:?}", profile.kind), "Card");
        assert!((profile.root_darkening - 0.35).abs() < 1e-6);
        assert!(mat.alpha_cutoff > 0.0, "alpha 裁剪阈值应写入");
        assert_eq!(mat.base_color_texture, Some(0));
        assert_eq!(mat.normal_texture, Some(1));
        assert_eq!(mat.ext_specular_texture, Some(2));
        assert_eq!(mat.occlusion_texture, Some(3));
        assert_eq!(profile.depth_texture, Some(4));
        assert_eq!(profile.root_texture, Some(5));
        assert_eq!(profile.id_texture, Some(6));
        assert_eq!(entry.textures.len(), 7);
        assert_eq!(
            entry.textures[6].slot, "hairIdTexture",
            "毛发专用槽名随 AIR 保留"
        );
        // 颜色 + Alpha 合并：A 通道从 0 变成 255。
        let image = entry.textures[0].image.as_ref().expect("颜色贴图已解码");
        assert_eq!(image.rgba[3], 255);
    }

    #[test]
    fn exports_air_bin_and_json_that_reload() {
        let dir = scratch("export");
        let part = sample_part(&dir);
        let options = HairOptions::default();
        let base = dir.join("out\\hair").display().to_string();
        let doc = build_doc(&[part], &options, &base, Some(&dir)).expect("build doc");
        let written = export_hair(&doc, &base, HairExportFormat::Both).expect("export both");
        assert_eq!(written.len(), 2, "应写出 bin 与 json 两个文件");
        let bin_path = dir.join("out").join("hair.air.bin");
        let json_path = dir.join("out").join("hair.air.json");
        assert!(bin_path.is_file() && json_path.is_file());
        for path in [&bin_path, &json_path] {
            let entry = r3e_asset::load_air_file(path).expect("导出文件可被引擎重新读入");
            assert!(entry.materials[0].hair.is_some());
            assert!(entry.textures[0].image.is_some());
        }
        assert_eq!(
            export_paths("assets/hair/x.air.json", HairExportFormat::Bin),
            (Some(PathBuf::from("assets/hair/x.air.bin")), None)
        );
    }

    #[test]
    fn autofill_matches_textures_and_skips_alpha_when_color_is_rgba() {
        let dir = scratch("autofill");
        let obj = dir.join("card.obj");
        std::fs::write(&obj, OBJ_QUAD).expect("write obj");
        png(&dir.join("card-color.png"), [1, 2, 3, 0]);
        png(&dir.join("card-Alpha.png"), [255, 255, 255, 255]);
        png(&dir.join("card-normals.png"), [128, 128, 255, 255]);
        png(&dir.join("card-SPECULAR.png"), [200, 200, 200, 255]);
        png(&dir.join("card-AO.png"), [250, 250, 250, 255]);
        png(&dir.join("card-DEPTH.png"), [180, 180, 180, 255]);
        png(&dir.join("card-ROOT.png"), [90, 90, 90, 255]);
        png(&dir.join("card-ID.png"), [220, 220, 220, 255]);
        let slots = autofill_slots(&obj);
        assert!(slots[HairSlot::BaseColor.index()].is_some());
        assert!(
            slots[HairSlot::Alpha.index()].is_none(),
            "RGBA 颜色贴图自带 alpha 时不应自动填 Alpha"
        );
        assert!(slots[HairSlot::Normal.index()].is_some());
        assert!(slots[HairSlot::Specular.index()].is_some());
        assert!(slots[HairSlot::Occlusion.index()].is_some());
        assert!(slots[HairSlot::Depth.index()].is_some());
        assert!(slots[HairSlot::Root.index()].is_some());
        assert!(slots[HairSlot::Id.index()].is_some());
    }

    #[test]
    fn base64_encoder_matches_known_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            air_import::decode_base64(&encode_base64(&[0, 1, 2, 255])).unwrap(),
            vec![0, 1, 2, 255]
        );
    }
}
