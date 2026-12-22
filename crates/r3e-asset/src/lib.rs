//! `r3e-asset` —— 外部资产（当前为 FBX）导入层。
//!
//! 职责边界：
//!
//! * 只依赖 `r3e-core` 的数据类型与 `ufbx`，**不依赖 wgpu**，也不认识场景图算法；
//! * 只做静态网格与材质/贴图元数据，不涉及动画、蒙皮求值结果之外的任何运行时；
//! * 输出 `AssetEntry`（一个文件）与 `MeshAsset`（文件内一个网格），渲染层通过
//!   `AssetLibrary::mesh_data` 取 CPU 顶点数据自行上传 GPU。
//!
//! 坐标与单位约定（与 `docs/ASSETS.md` 一致）：
//! 目标坐标系 +X right / +Y up / +Z front，单位米（`target_unit_meters = 1.0`）。
//! 顶点位置在导入时已经过 `node.geometry_to_world` 变换（因此 `positions` 即世界空间），
//! `aabb_min / aabb_max` 直接由这些世界空间顶点求得；`node_local_matrix` 仅作为元数据保留。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use r3e_core::anim::{AnimClip, AnimTrack};
use r3e_core::mesh::{MaterialData, MeshData, MeshPartData, TextureImage, Vertex};
use r3e_core::morph::MorphSet;
use r3e_core::skin::{SkinData, SkinJoint};
use r3e_core::texture_slot::{classify_slot, TextureSlot};
use r3e_core::{Mat4, MeshRef, Quat, Vec3, Vec4};
// 对外重新导出 `AssetId`：插件生成的加载器只依赖 `r3e-asset` 一个 crate，
// 不应该为了一个 id 类型再去 `use r3e_core`。纯新增导出，不改变既有 API。
pub use r3e_core::AssetId;
use thiserror::Error;

pub mod air_import;
pub(crate) mod air_textures;
pub mod extensions;
pub(crate) mod gltf_axes;
pub(crate) mod gltf_camera_anim;
pub(crate) mod gltf_cameras;
pub(crate) mod gltf_color_anim;
pub(crate) mod gltf_data_uri;
pub(crate) mod gltf_draco;
pub(crate) mod gltf_ext_import;
pub(crate) mod gltf_ext_json;
pub(crate) mod gltf_f64;
mod gltf_ibl;
pub mod gltf_import;
pub(crate) mod gltf_instancing;
pub(crate) mod gltf_intensity_anim;
pub(crate) mod gltf_interaction;
pub(crate) mod gltf_ktx2;
pub(crate) mod gltf_lights;
pub(crate) mod gltf_material_extras;
pub(crate) mod gltf_meshopt;
pub(crate) mod gltf_morph;
pub mod gltf_morph_stats;
pub(crate) mod gltf_node_visible;
pub(crate) mod gltf_physics;
pub(crate) mod gltf_physics_scene;
pub(crate) mod gltf_primitive;
pub(crate) mod gltf_quantization;
pub(crate) mod gltf_shapes;
pub(crate) mod gltf_splat;
pub(crate) mod gltf_strict_repair;
pub(crate) mod gltf_uv_anim;
pub(crate) mod gltf_variants;
pub(crate) mod gltf_visibility_anim;
pub(crate) mod gltf_xmp;
pub mod importer;
pub(crate) mod meshopt_index;
pub(crate) mod meshopt_vertex;
pub mod texture_import;
pub mod visual_metrics;
pub mod visual_regression;
// B-1：`MeshProvider` 的资产侧实现（从本文件拆出，压回 800 行门禁以内）。
pub(crate) mod mesh_provider;
pub use air_import::{
    import_air, load_air_bytes, load_air_file, AirAnimation, AirDoc, AirImporter, AirLoadError,
    AirMaterial, AirMaterialPart, AirMesh, AirNode, AirSkin, AirSource, AirStats, AirTexture,
    AirTrack, AirUnits, AirbMeta, MeshSpans, Span, AIRB_HEADER_LEN, AIRB_MAGIC, AIRB_VERSION,
    AIR_FORMAT_TAG, AIR_VERSION,
};
pub use gltf_import::{import_glb, import_gltf, GltfImporter};
pub use importer::{audit_entry, audit_issues, AssetImporter, FbxImporter, ImporterRegistry};
pub use texture_import::{import_texture, ImportedTexture};
pub use visual_metrics::{
    compare as compare_loose, features as visual_features, load_any, LooseMetrics, VisualFeatures,
};
pub use visual_regression::{
    assert_png_matches, compare, compare_png, DiffReport, PixelBox, PixelDiff, RgbaFrame,
    Tolerance, VisualDiffError, DEFAULT_BAD_PIXEL_RATIO, DEFAULT_CHANNEL_DELTA, WORST_LIMIT,
};

/// 目标单位：1.0 = 米。
pub const TARGET_UNIT_METERS: f64 = 1.0;

/// 把一帧 RGBA8 像素写成 PNG 文件（P0-4 截图落盘）。
///
/// 放在这里而不是渲染层：渲染层只产出像素，PNG 编码需要 `image`，而 `image`
/// 已经是本 crate 的依赖（贴图解码在用），不必为此再给 `r3e-render` 加包袱。
/// 目录不存在会自动创建；像素数与宽高不符时直接报错，绝不写出一张错位的图。
pub fn write_png_rgba(
    path: impl AsRef<Path>,
    width: u32,
    height: u32,
    rgba8: &[u8],
) -> Result<(), AssetError> {
    let path = path.as_ref();
    let expected = (width as usize) * (height as usize) * 4;
    let fail = |message: String| AssetError::Load {
        path: path.display().to_string(),
        message,
    };
    if width == 0 || height == 0 {
        return Err(fail(format!("尺寸不合法: {width}x{height}")));
    }
    if rgba8.len() != expected {
        return Err(fail(format!(
            "像素字节数 {} 与 {width}x{height} 不符（期望 {expected}）",
            rgba8.len()
        )));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|err| fail(format!("创建目录失败: {err}")))?;
        }
    }
    let image = image::RgbaImage::from_raw(width, height, rgba8.to_vec())
        .ok_or_else(|| fail("像素缓冲区尺寸不合法".to_string()))?;
    image
        .save(path)
        .map_err(|err| fail(format!("PNG 编码失败: {err}")))?;
    Ok(())
}

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("加载资产失败 `{path}`: {message}")]
    Load { path: String, message: String },
    #[error("资产 {0} 不存在")]
    Unknown(AssetId),
    #[error("资产 {asset} 不包含第 {mesh} 个网格")]
    MeshNotFound { asset: AssetId, mesh: u32 },
    #[error("没有可处理 `{extension}` 的导入器（`{path}`）；已注册：{supported:?}")]
    UnsupportedFormat {
        path: String,
        extension: String,
        supported: Vec<String>,
    },
    #[error("资产 `{path}` 违反 AIR 不变量 {count} 处，首条：{first}")]
    AirViolation {
        path: String,
        count: usize,
        first: String,
    },
}

/// 一张贴图的元数据与解码结果（P2 起带像素）。
// 数据结构拆到 asset_types.rs，pub use 保持调用方路径不变。
#[path = "asset_types.rs"]
mod asset_types;
pub use asset_types::AssetMeta;
pub use asset_types::GarmentGroup;
pub use asset_types::LightAsset;
pub use asset_types::LightAssetKind;
pub use asset_types::MaterialInfo;
pub use asset_types::MaterialPart;
pub use asset_types::MeshAsset;
pub use asset_types::NodeAsset;
pub use asset_types::PhysicsCollider;
pub use asset_types::SoftChain;
pub use asset_types::TextureInfo;
pub use asset_types::{AssetEntry, AssetExtensions};
pub use asset_types::{CameraAsset, CameraKind};
pub use asset_types::{SplatCloud, SplatColorSpace, SPLAT_SH_TOTAL};
/// 资产库：按  索引已导入的资产文件。
#[derive(Debug, Default)]
pub struct AssetLibrary {
    entries: HashMap<AssetId, AssetEntry>,
    order: Vec<AssetId>,
    /// 扩展名 → 导入器。所有来源都必须经此分派，库里不存在「格式专属」旁路。
    importers: ImporterRegistry,
}

impl AssetLibrary {
    /// 默认资产库：注册引擎内置的全部导入器。
    pub fn new() -> Self {
        Self {
            importers: ImporterRegistry::with_builtin(),
            ..Self::default()
        }
    }

    /// 导入器注册表（只读）。
    pub fn importers(&self) -> &ImporterRegistry {
        &self.importers
    }

    /// 导入器注册表（可变），用于注册自定义格式或开启 strict。
    pub fn importers_mut(&mut self) -> &mut ImporterRegistry {
        &mut self.importers
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn ids(&self) -> &[AssetId] {
        &self.order
    }

    pub fn get(&self, id: AssetId) -> Option<&AssetEntry> {
        self.entries.get(&id)
    }

    pub fn entries(&self) -> impl Iterator<Item = &AssetEntry> {
        self.order.iter().filter_map(move |id| self.entries.get(id))
    }

    /// 按 `MeshRef` 取网格资产；内置网格返回 `None`。
    pub fn mesh(&self, mesh: MeshRef) -> Option<&MeshAsset> {
        match mesh {
            MeshRef::Builtin(_) => None,
            MeshRef::Asset { asset, mesh } => self.entries.get(&asset)?.mesh(mesh),
        }
    }

    /// 按 `MeshRef` 取 CPU 网格数据（渲染层上传入口）。
    pub fn mesh_data(&self, mesh: MeshRef) -> Option<MeshData> {
        self.mesh(mesh).map(|m| m.to_mesh_data())
    }

    /// 按扩展名分派导入一个资产文件并登记到资产库。
    ///
    /// 这是**唯一**的入库入口：FBX、glb 以及未来任何格式都走这条路径，
    /// 上层不需要知道自己拿到的是哪种格式。
    pub fn load(&mut self, path: impl AsRef<Path>) -> Result<AssetId, AssetError> {
        let entry = self.importers.import(path.as_ref())?;
        Ok(self.insert(entry))
    }

    /// 按**内容**读取 AIR 落盘文件（`.air.json` / `.air.bin`）并入库。
    ///
    /// 为什么不走 [`Self::load`]：`.air.json` / `.air.bin` 的扩展名分别是 `json` / `bin`，
    /// 靠扩展名分派既不可靠、也会和普通 JSON 撞车，所以这条入口先用 `AIRB` magic /
    /// JSON 首字符嗅探再解析（见 [`air_import::parse_bytes`]）。
    ///
    /// 这是一条**新增**入口：`.fbx` / `.glb` / `.gltf` 的既有分派逻辑一字未动。
    pub fn load_air(&mut self, path: impl AsRef<Path>) -> Result<AssetId, AssetError> {
        let entry = air_import::load_air_file(path.as_ref())?;
        Ok(self.insert(entry))
    }

    /// 登记一个已导入的条目（供测试与自定义导入器使用）。
    pub fn insert(&mut self, entry: AssetEntry) -> AssetId {
        let id = entry.id;
        if self.entries.insert(id, entry).is_none() {
            self.order.push(id);
        }
        id
    }

    /// 导入一个 FBX 文件并登记到资产库（`load` 的便捷别名）。
    pub fn load_fbx(&mut self, path: impl AsRef<Path>) -> Result<AssetId, AssetError> {
        self.load(path)
    }

    /// 生成一份人类可读的资产报告（供 `--dump-asset` 使用）。
    pub fn dump(&self, id: AssetId) -> Result<String, AssetError> {
        let entry = self.entries.get(&id).ok_or(AssetError::Unknown(id))?;
        Ok(render_dump(entry))
    }
}
/// 一次性导入并输出报告（`--dump-asset` 的便捷入口）。
pub fn dump_fbx(path: impl AsRef<Path>) -> Result<String, AssetError> {
    let entry = import_fbx(path.as_ref())?;
    Ok(render_dump(&entry))
}

/// 按扩展名分派导入并输出报告（`--dump-asset` 的格式无关入口）。
pub fn dump_asset(path: impl AsRef<Path>) -> Result<String, AssetError> {
    let entry = ImporterRegistry::with_builtin().import(path.as_ref())?;
    Ok(render_dump(&entry))
}

/// 加载参数：坐标系、单位与各项求值开关。
pub fn load_opts() -> ufbx::LoadOpts<'static> {
    ufbx::LoadOpts {
        // +X right / +Y up / +Z front
        target_axes: ufbx::CoordinateAxes {
            right: ufbx::CoordinateAxis::PositiveX,
            up: ufbx::CoordinateAxis::PositiveY,
            front: ufbx::CoordinateAxis::PositiveZ,
        },
        target_unit_meters: TARGET_UNIT_METERS,
        load_external_files: true,
        ignore_missing_external_files: true,
        evaluate_skinning: true,
        use_blender_pbr_material: true,
        // 顶点法线缺失时由 ufbx 生成，避免下游拿到零向量
        generate_missing_normals: true,
        ..Default::default()
    }
}

/// 导入 FBX：解析 → 逐节点抽取网格 → 世界空间变换 → 材质分区。
pub fn import_fbx(path: &Path) -> Result<AssetEntry, AssetError> {
    let display = path.display().to_string();
    let scene = ufbx::load_file(&display, load_opts()).map_err(|e| AssetError::Load {
        path: display.clone(),
        message: format!("{:?}: {} {}", e.type_, e.description, e.info()),
    })?;

    let id = AssetId::from_path(&display);
    let base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();

    // ---- 1) 全局材质表 ----
    let mut materials: Vec<MaterialInfo> = Vec::with_capacity(scene.materials.len());
    let mut material_id_to_index: HashMap<u32, u32> = HashMap::new();
    for i in 0..scene.materials.len() {
        let mat: &ufbx::Material = &scene.materials[i];
        let info = extract_material(mat, i as u32, &base_dir);
        material_id_to_index.insert(mat.element.element_id, i as u32);
        materials.push(info);
    }

    // ---- 1b) 贴图去重 + 指定 base color 贴图 ----
    //
    // 同一张贴图常被多个材质引用，因此按 ufbx 贴图元素 id 去重成一张扁平表；
    // 材质里只保留「槽位元数据 + 扁平表下标」，渲染层据此建 bind group。
    let mut textures: Vec<TextureInfo> = Vec::new();
    let mut tex_index: HashMap<u32, u32> = HashMap::new();
    for mat in &mut materials {
        for tex in &mut mat.textures {
            let index = match tex_index.get(&tex.element_id) {
                Some(&existing) => existing,
                None => {
                    let index = textures.len() as u32;
                    tex_index.insert(tex.element_id, index);
                    textures.push(tex.clone_with_index(index));
                    index
                }
            };
            tex.index = index;
        }
        mat.base_color_texture = pick_base_color_texture(&mat.textures);
        let pbr_maps = pick_pbr_textures(&mat.textures);
        mat.normal_texture = pbr_maps.normal;
        mat.roughness_texture = pbr_maps.roughness;
        mat.roughness_is_packed = pbr_maps.roughness_is_packed;
        mat.occlusion_texture = pbr_maps.occlusion;
        mat.ao_is_packed = pbr_maps.ao_is_packed;
        // FBX SDK 把 0.588 当「未设置」的缺省 diffuse 因子；带贴图时若仍是该值，
        // 归一成白色，避免 0.588²·² 的二次压暗（真实外观由贴图决定）。
        if mat.base_color_texture.is_some() && is_default_fbx_factor(mat.base_color) {
            mat.base_color = [1.0, 1.0, 1.0, mat.base_color[3].max(1.0)];
        }
    }
    let decoded = textures.iter().filter(|t| t.image.is_some()).count();
    if !textures.is_empty() {
        log::debug!(
            "asset: `{display}` 贴图 {} 张（成功解码 {decoded} 张）",
            textures.len()
        );
    }

    // ---- 2) 节点父子索引（用于拼节点路径） ----
    let mut parent_of: HashMap<u32, u32> = HashMap::new();
    let mut name_of: HashMap<u32, String> = HashMap::new();
    for i in 0..scene.nodes.len() {
        let node: &ufbx::Node = &scene.nodes[i];
        let nid = node.element.element_id;
        name_of.insert(nid, node.element.name.to_string());
        if let Some(parent) = node.parent.as_ref() {
            parent_of.insert(nid, parent.element.element_id);
        }
    }

    // 节点 element_id → scene.nodes 下标（等于 `NodeAsset::index`），
    // 蒙皮关节要用它把 FBX 骨骼节点绑到动画轨道同一套下标上（P4）
    let mut node_index_of: HashMap<u32, u32> = HashMap::with_capacity(scene.nodes.len());
    for i in 0..scene.nodes.len() {
        node_index_of.insert(scene.nodes[i].element.element_id, i as u32);
    }

    // ---- 3) 逐节点抽取网格 ----
    let mut meshes: Vec<MeshAsset> = Vec::new();
    // 骨骼表（P4）：多个网格共用同一 deformation 时按 deformer 名复用
    let mut skins: Vec<SkinData> = Vec::new();
    // 节点 element_id -> 网格下标，供节点树记录「哪个节点挂着哪个网格」
    let mut node_mesh: HashMap<u32, u32> = HashMap::new();
    for i in 0..scene.nodes.len() {
        let node: &ufbx::Node = &scene.nodes[i];
        let Some(mesh_ref) = node.mesh.as_ref() else {
            continue;
        };
        let mesh: &ufbx::Mesh = mesh_ref;
        let (mut asset, skin_data) = extract_mesh(
            mesh,
            node,
            &display,
            &materials,
            &material_id_to_index,
            &parent_of,
            &name_of,
            &node_index_of,
        )?;
        if let Some(skin) = skin_data {
            let slot = match skins
                .iter()
                .position(|s| s.name == skin.name && s.joint_count() == skin.joint_count())
            {
                Some(existing) => existing as u32,
                None => {
                    skins.push(skin);
                    (skins.len() - 1) as u32
                }
            };
            asset.skin = Some(slot);
            log::debug!(
                "asset: {} -> 蒙皮 {} 关节",
                asset.node_path,
                skins[slot as usize].joint_count()
            );
        } else {
            asset.skin = None;
        }
        log::debug!(
            "asset: {} -> {} ({} 顶点 / {} 三角)",
            asset.node_path,
            asset.name,
            asset.vertex_count(),
            asset.triangle_count()
        );
        node_mesh.insert(node.element.element_id, meshes.len() as u32);
        meshes.push(asset);
    }

    if meshes.is_empty() {
        log::warn!("asset: `{display}` 不含任何网格节点");
    }

    // ---- 3b) 节点树（P3 起） ----
    let nodes = extract_nodes(&scene, &node_mesh);

    // ---- 3c) 动画烘焙（P3 起） ----
    let animations = extract_animations(&scene, &nodes);
    if !animations.is_empty() {
        let keys: usize = animations
            .iter()
            .map(|a| a.tracks.iter().map(|t| t.keys.len()).sum::<usize>())
            .sum();
        log::debug!(
            "asset: `{display}` 动画 {} 段 / 共 {keys} 个关键帧",
            animations.len()
        );
    }

    Ok(AssetEntry {
        id,
        source_path: display,
        meshes,
        materials,
        textures,
        nodes,
        lights: Vec::new(),
        cameras: Vec::new(),
        material_variants: Vec::new(),
        animations,
        morph_animations: Vec::new(),
        morph_stats: Default::default(),
        color_animations: Vec::new(),
        uv_animations: Vec::new(),
        visibility_animations: Vec::new(),
        intensity_animations: Vec::new(),
        camera_animations: Vec::new(),
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        skins,
        extensions: crate::AssetExtensions::default(),
    })
}

// FBX 提取函数拆到 fbx_extract.rs，pub use 保持调用方路径不变。
#[path = "fbx_extract.rs"]
mod fbx_extract;
pub use fbx_extract::load_texture_image;
pub use fbx_extract::pick_pbr_textures;
use fbx_extract::*;
/// ufbx 的 4x3 列主序矩阵 → glam 4x4。
pub fn mat4_from(m: &ufbx::Matrix) -> Mat4 {
    Mat4::from_cols(
        Vec4::new(m.m00 as f32, m.m10 as f32, m.m20 as f32, 0.0),
        Vec4::new(m.m01 as f32, m.m11 as f32, m.m21 as f32, 0.0),
        Vec4::new(m.m02 as f32, m.m12 as f32, m.m22 as f32, 0.0),
        Vec4::new(m.m03 as f32, m.m13 as f32, m.m23 as f32, 1.0),
    )
}

/// 把导入结果渲染成文本报告。
pub fn render_dump(entry: &AssetEntry) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(out, "===== 资产报告（AIR） =====");
    let _ = writeln!(out, "文件: {}", entry.source_path);
    let _ = writeln!(out, "AssetId: {}", entry.id);
    let _ = writeln!(
        out,
        "来源容器: {}",
        Path::new(&entry.source_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("<未知>")
    );
    let _ = writeln!(
        out,
        "网格数: {}  顶点合计: {}  三角合计: {}  材质数: {}  贴图数: {}",
        entry.meshes.len(),
        entry.vertex_total(),
        entry.triangle_total(),
        entry.materials.len(),
        entry.textures.len()
    );

    for (i, m) in entry.meshes.iter().enumerate() {
        let (uv_min, uv_max) = m.uv_bounds();
        let size = m.size();
        let _ = writeln!(out, "\n-- [{}] 节点路径: {}", i, m.node_path);
        let _ = writeln!(out, "   网格名: {}", m.name);
        let _ = writeln!(
            out,
            "   顶点: {} (源文件 {} 顶点)  三角: {} (源文件 {} 三角)  索引: {}",
            m.vertex_count(),
            m.source_vertex_count,
            m.triangle_count(),
            m.source_triangle_count,
            m.indices.len()
        );
        let _ = writeln!(out, "   源文件 face 数: {}", m.source_face_count);
        let _ = writeln!(
            out,
            "   AABB min: ({:.4}, {:.4}, {:.4})",
            m.aabb_min[0], m.aabb_min[1], m.aabb_min[2]
        );
        let _ = writeln!(
            out,
            "   AABB max: ({:.4}, {:.4}, {:.4})  尺寸: ({:.4}, {:.4}, {:.4})",
            m.aabb_max[0], m.aabb_max[1], m.aabb_max[2], size[0], size[1], size[2]
        );
        let _ = writeln!(
            out,
            "   UV: {} (u {:.3}..{:.3}, v {:.3}..{:.3})",
            if m.uv_valid() {
                "有效"
            } else {
                "无效/全零"
            },
            uv_min[0],
            uv_max[0],
            uv_min[1],
            uv_max[1]
        );
        let _ = writeln!(out, "   材质分区: {} 个", m.material_parts.len());
        for (pi, part) in m.material_parts.iter().enumerate() {
            let _ = writeln!(
                out,
                "     part {}: 材质 #{} \"{}\"  三角偏移 {}  三角数 {}",
                pi,
                part.material_index
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                part.material_name,
                part.triangle_offset,
                part.triangle_count
            );
        }
        let _ = writeln!(out, "   贴图:");
        if m.material_parts.is_empty() {
            let _ = writeln!(out, "     (无材质分区)");
        }
        for (pi, part) in m.material_parts.iter().enumerate() {
            let _ = writeln!(out, "     part {} -> {}", pi, part.material_name);
            let Some(mi) = part.material_index else {
                continue;
            };
            let Some(mat) = entry.materials.get(mi as usize) else {
                continue;
            };
            if mat.textures.is_empty() {
                let _ = writeln!(out, "       (该材质没有贴图)");
            }
            for tex in &mat.textures {
                let state = if tex.embedded {
                    format!("嵌入 {} 字节", tex.content_bytes)
                } else if tex.has_file {
                    "外部文件已解析".to_string()
                } else {
                    "外部文件缺失".to_string()
                };
                let decoded = match tex.image.as_deref() {
                    Some(img) => format!("已解码 {}x{}", img.width, img.height),
                    None => "未解码（渲染回退纯色）".to_string(),
                };
                let _ = writeln!(
                    out,
                    "       - [{}] {} ({}, {}) 原始引用: {}",
                    tex.slot,
                    if tex.filename.is_empty() {
                        "<未命名>"
                    } else {
                        tex.filename.as_str()
                    },
                    state,
                    decoded,
                    if tex.absolute_filename.is_empty() {
                        "-"
                    } else {
                        tex.absolute_filename.as_str()
                    }
                );
            }
        }
    }

    if !entry.materials.is_empty() {
        let _ = writeln!(out, "\n材质表:");
        for m in &entry.materials {
            let _ = writeln!(
                out,
                "  #{} \"{}\"  base_color=({:.3}, {:.3}, {:.3}, {:.3})  metallic={:.3}  roughness={:.3}  贴图 {} 张",
                m.index,
                m.name,
                m.base_color[0],
                m.base_color[1],
                m.base_color[2],
                m.base_color[3],
                m.metallic,
                m.roughness,
                m.textures.len()
            );
        }
    }

    if let Some((smin, smax)) = entry.static_skinned_aabb() {
        let _ = writeln!(
            out,
            "\n静态蒙皮包围盒（含 IBM 与节点静止世界变换，未动画）:"
        );
        let _ = writeln!(
            out,
            "   蒙皮 AABB min: ({:.4}, {:.4}, {:.4})",
            smin[0], smin[1], smin[2]
        );
        let _ = writeln!(
            out,
            "   蒙皮 AABB max: ({:.4}, {:.4}, {:.4})  尺寸: ({:.4}, {:.4}, {:.4})",
            smax[0],
            smax[1],
            smax[2],
            smax[0] - smin[0],
            smax[1] - smin[1],
            smax[2] - smin[2]
        );
    }

    if let Some((imin, imax)) = entry.instanced_aabb() {
        let _ = writeln!(
            out,
            "\n实例化包围盒（EXT_mesh_gpu_instancing：全部实例按 T·R·S 铺开后的并集）:"
        );
        let _ = writeln!(
            out,
            "   实例 AABB min: ({:.4}, {:.4}, {:.4})",
            imin[0], imin[1], imin[2]
        );
        let _ = writeln!(
            out,
            "   实例 AABB max: ({:.4}, {:.4}, {:.4})  尺寸: ({:.4}, {:.4}, {:.4})",
            imax[0],
            imax[1],
            imax[2],
            imax[0] - imin[0],
            imax[1] - imin[1],
            imax[2] - imin[2]
        );
    }

    if !entry.skins.is_empty() {
        let _ = writeln!(out, "\n骨骼表:");
        for (i, skin) in entry.skins.iter().enumerate() {
            let _ = writeln!(
                out,
                "  #{} \"{}\"  {} 关节",
                i,
                skin.name,
                skin.joint_count()
            );
        }
    }

    if !entry.animations.is_empty() {
        let _ = writeln!(out, "\n动画表:");
        for clip in &entry.animations {
            let keys: usize = clip.tracks.iter().map(|t| t.keys.len()).sum();
            let _ = writeln!(
                out,
                "  \"{}\"  {:.2}s  {} 条轨道 / {keys} 关键帧",
                clip.name,
                clip.duration,
                clip.tracks.len()
            );
        }
    }

    // morph 段（方案 §4.6 约定二的第一个出口）：形状 / 通道的「本应生效却被丢」
    // 只有在这里才看得见。行文用「条权重轨」而不是「条轨道」——R1 的
    // `parse_anim_duration` 按这两个标记分别认节点动画与权重动画。
    let morph = &entry.morph_stats;
    if morph.meshes > 0 || !entry.morph_animations.is_empty() {
        let _ = writeln!(out, "\n形变（morph）计数:");
        let _ = writeln!(
            out,
            "   {} 个网格 / 形状 {} 个（见 {}，截断 {}）  primitive 补齐 {}  dropped={}",
            morph.meshes,
            morph.targets_kept,
            morph.targets_seen,
            morph.targets_truncated,
            morph.primitives_padded,
            morph.dropped()
        );
        let _ = writeln!(
            out,
            "   weights 通道: 见 {} / 留 {} / 丢 {}  pointer 通道 {}",
            morph.channels_seen,
            morph.channels_kept,
            morph.channels_skipped,
            morph.pointer_channels
        );
        if !morph.notes.is_empty() {
            let _ = writeln!(out, "   补齐明细: {}", morph.notes.join("、"));
        }
        if !entry.morph_animations.is_empty() {
            let _ = writeln!(out, "   权重片段:");
            for clip in &entry.morph_animations {
                let keys: usize = clip.tracks.iter().map(|t| t.times.len()).sum();
                let targets = clip.tracks.iter().map(|t| t.target + 1).max().unwrap_or(0);
                let _ = writeln!(
                    out,
                    "     \"{}\"  {:.2}s  {} 条权重轨 / {keys} 关键帧（覆盖 {targets} 个目标）",
                    clip.name,
                    clip.duration,
                    clip.tracks.len()
                );
            }
        }
    }

    // 扩展段：只在真的读到扩展时出现，普通资产的报告保持原样。
    if let Some(text) = crate::extensions::render_report(entry) {
        out.push_str(&text);
    }

    // 统一审计段：无论来源格式是什么，报告末尾都给出同一套 AIR 结论。
    let issues = importer::audit_entry(entry);
    let _ = writeln!(out, "\nAIR 审计:");
    if issues.is_empty() {
        let _ = writeln!(
            out,
            "  通过（{} 个网格，不变量 0 违规）",
            entry.meshes.len()
        );
    } else {
        let _ = writeln!(out, "  {} 处违规:", issues.len());
        for issue in &issues {
            let _ = writeln!(out, "   - {issue}");
        }
    }

    out
}

/// 为渲染层构造顶点（供外部直接使用，避免重复实现 `MeshData::from_arrays`）。
pub fn vertices_of(mesh: &MeshAsset) -> Vec<Vertex> {
    let count = mesh
        .positions
        .len()
        .min(mesh.normals.len())
        .min(mesh.uvs.len());
    (0..count)
        .map(|i| {
            let mut v = Vertex::new(mesh.positions[i], mesh.normals[i], mesh.uvs[i]);
            // B3：与 `to_mesh_data` 同口径 —— 空数组即「资产没有这一项」。
            if let Some(c) = mesh.colors.get(i) {
                v.color = *c;
            }
            if let Some(u1) = mesh.uvs1.get(i) {
                v.uv1 = *u1;
            }
            if let (Some(j), Some(w)) = (mesh.joints.get(i), mesh.weights.get(i)) {
                v.joints = *j;
                v.weights = *w;
            }
            v
        })
        .collect()
}

#[cfg(test)]
#[path = "skin_tests.rs"]
mod skin_tests;
