//! glTF 2.0 / `.glb` 导入器（S3）。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use r3e_core::air::normalize::{self, Axes};
use r3e_core::anim::{AnimClip, AnimKey, AnimTrack};
use r3e_core::mesh::{MeshData, TextureImage, Vertex};
use r3e_core::skin::{SkinData, SkinJoint};
use r3e_core::{AssetId, Mat4, Quat, Vec3};

use crate::gltf_axes::{to_engine_matrix, to_engine_rotation, to_engine_translation};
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

pub(super) fn load_error(path: &Path, message: impl Into<String>) -> AssetError {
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
        e.ior = ior.clamp(1.0, 3.0);
    }
    if let Some(t) = material.transmission() {
        e.transmission = t.transmission_factor().clamp(0.0, 1.0);
    }
    if let Some(v) = material.volume() {
        e.thickness = v.thickness_factor().max(0.0);
        e.attenuation_distance = v.attenuation_distance().max(0.0);
        let c = v.attenuation_color();
        e.attenuation_color = [
            c[0].clamp(0.0, 1.0),
            c[1].clamp(0.0, 1.0),
            c[2].clamp(0.0, 1.0),
        ];
    }

    // 手动解析 gltf crate 不支持的扩展。
    let num = |v: Option<&serde_json::Value>, key: &str| -> Option<f32> {
        v.and_then(|x| x.get(key))
            .and_then(|x| x.as_f64())
            .map(|x| x as f32)
    };
    // JSON 兜底：无校验回退路径下 gltf-json 的 typed extension 可能未填充，
    // 直接从原始 extension_value 读（键名与 glTF 规范逐字一致）。
    if let Some(t) = material.extension_value("KHR_materials_transmission") {
        if let Some(v) = num(Some(t), "transmissionFactor") {
            e.transmission = v.clamp(0.0, 1.0);
        }
    }
    if let Some(i) = material.extension_value("KHR_materials_ior") {
        if let Some(v) = num(Some(i), "ior") {
            e.ior = v.clamp(1.0, 3.0);
        }
    }
    if let Some(vv) = material.extension_value("KHR_materials_volume") {
        if let Some(v) = num(Some(vv), "thicknessFactor") {
            e.thickness = v.max(0.0);
        }
        if let Some(v) = num(Some(vv), "attenuationDistance") {
            e.attenuation_distance = v.max(0.0);
        }
        if let Some(c) = vv.get("attenuationColor").and_then(|x| x.as_array()) {
            let arr: Vec<f32> = c
                .iter()
                .filter_map(|x| x.as_f64())
                .map(|x| x as f32)
                .collect();
            if arr.len() == 3 {
                e.attenuation_color = [
                    arr[0].clamp(0., 1.),
                    arr[1].clamp(0., 1.),
                    arr[2].clamp(0., 1.),
                ];
            }
        }
    }
    if let Some(cc) = material.extension_value("KHR_materials_clearcoat") {
        if let Some(v) = num(Some(cc), "clearcoatFactor") {
            e.clearcoat = v.clamp(0.0, 1.0);
        }
        if let Some(v) = num(Some(cc), "clearcoatRoughnessFactor") {
            e.clearcoat_roughness = v.clamp(0.0, 1.0);
        }
    }
    if let Some(an) = material.extension_value("KHR_materials_anisotropy") {
        if let Some(v) = num(Some(an), "anisotropyStrength") {
            e.anisotropy = v.clamp(0.0, 1.0);
        }
    }
    if let Some(d) = material.extension_value("KHR_materials_dispersion") {
        if let Some(v) = num(Some(d), "dispersion") {
            // 规范 dispersion 无上界，参考实现直接用原始值。
            // 旧代码 (v/10).clamp(0,1) 让所有样例色散恒弱 10 倍。
            e.dispersion = v.max(0.0);
        }
    }
    crate::gltf_material_extras::apply_phase_b_extras(material, &mut e);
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
        gltf_glb::check_integrity(path)?;
    }
    // B7：meshopt 压缩的 bufferView 先展开成普通 view（详见 `gltf_meshopt` 的模块注释）。
    // 只有真的用了这个扩展才走展开分支：其余资产的解析路径与之前逐字节相同。
    let meshopt = match crate::gltf_meshopt::expand(path) {
        Ok(expanded) => expanded,
        Err(e) => {
            log::warn!("glTF: meshopt 展开失败（{e}），退回未压缩解析");
            None
        }
    };
    // gltf crate 1.4 不认识 KHR_materials_clearcoat/sheen/anisotropy 等扩展，
    let gltf = match &meshopt {
        // 展开后的字节同样可能撞严格校验的扩展白名单（meshopt 样本一律 `extensionsRequired`
        // 里写着 `KHR_mesh_quantization`，而 gltf-json 的登记表里没有它 —— 我们其实支持，
        // 见 `gltf_quantization`），所以走与非展开分支**同一套**「修好再免校验解析」流程。
        Some(expanded) => match gltf::Gltf::from_slice(&expanded.bytes) {
            Ok(g) => g,
            Err(strict_err) => crate::gltf_strict_repair::open_after_strict_failure(
                expanded.bytes.clone(),
                path,
                &strict_err.to_string(),
            )
            .map_err(|e| load_error(path, e))?,
        },
        None => match gltf::Gltf::open(path) {
            Ok(g) => g,
            Err(strict_err) => {
                crate::gltf_strict_repair::load_after_strict_failure(path, &strict_err.to_string())
                    .map_err(|e| load_error(path, e))?
            }
        },
    };
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let display = path.display().to_string();
    let id = AssetId::from_path(&display);

    // ---- 缓冲区 ----
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    for buffer in gltf.buffers() {
        // meshopt 展开出来的 fallback 缓冲：内容是解压得到的，不落盘也不 base64。
        if let gltf::buffer::Source::Uri(uri) = buffer.source() {
            if let Some(bytes) = meshopt.as_ref().and_then(|e| e.virtual_buffers.get(uri)) {
                buffers.push(bytes.clone());
                continue;
            }
        }
        let bytes = match buffer.source() {
            gltf::buffer::Source::Bin => gltf.blob.clone().unwrap_or_default(),
            gltf::buffer::Source::Uri(uri) if uri.starts_with("data:") => {
                crate::gltf_data_uri::decode_buffer_uri(uri)
            }
            gltf::buffer::Source::Uri(uri) => {
                // uri 是 URI 引用：`%20` 之类必须还原成真实文件名
                let file = crate::gltf_data_uri::resolve_uri(base_dir, uri);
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

    // 五个「gltf crate 表达不了」的扩展（行为图 / 物理 / 隐式形状 / 交互标志 /
    // float64 accessor）都从原始 JSON 读，见 `gltf_ext_import` 的模块注释。
    let ext_src = crate::gltf_ext_import::ExtensionsSource::load(path);
    let f64_table = ext_src.float64();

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

    // ---- 场景灯（P1-C）----
    // 放在节点世界矩阵之后：灯的位置/朝向就是节点世界变换作用于「本地 -Z」的结果。
    let lights = crate::gltf_lights::import_lights(&document, &worlds, &path_of);
    let cameras = crate::gltf_cameras::import_cameras(&document, &worlds, &path_of);

    // ---- 材质与贴图 ----
    let (materials, textures) = import_materials(&document, &buffers, base_dir);

    // ---- 骨骼表 ----
    // 轴约定（Z_UP）的蒙皮网格顶点在 `import_mesh` 里被烘了 `world`（见其
    // `is_axis_convention(world)` 分支），而参考渲染器的蒙皮顶点处于原始骨架空间
    // （`world = B_now · IBM · v`）。引擎渲染是 `world = B_now · inverse_bind · p`，
    // 这里 `p = Q · v`，故需 `inverse_bind = IBM · Q⁻¹` 把多烘的轴约定除回去。
    let mut skin_axis_correction: HashMap<u32, Mat4> = HashMap::new();
    for node in document.nodes() {
        let (Some(_mesh), Some(skin)) = (node.mesh(), node.skin()) else {
            continue;
        };
        let world = worlds[node.index()];
        if crate::gltf_axes::is_axis_convention(world) {
            skin_axis_correction
                .entry(skin.index() as u32)
                .or_insert_with(|| world.inverse());
        }
    }
    let skins = import_skins(
        &document,
        &worlds,
        &path_of,
        &buffers,
        &skin_axis_correction,
    );

    // ---- 网格 ----
    // 材质变体（KHR_materials_variants）：gltf-json 没有类型，从原始 JSON 读。
    let variants = crate::gltf_variants::Variants::parse(ext_src.json());
    let mut meshes: Vec<MeshAsset> = Vec::new();
    let mut node_mesh: HashMap<u32, u32> = HashMap::new();
    // 方案 §4.6：morph 的唯一机读计数。形状 / primitive 在 `import_mesh` 里累加，
    // weights 通道在 `import_morph_animations` 里累加，末尾统一出口（dump / 一条告警）。
    let mut morph_stats = crate::gltf_morph_stats::MorphImportStats::default();
    for node in document.nodes() {
        let Some(mesh) = node.mesh() else {
            continue;
        };
        let world = worlds[node.index()];
        let instance_trs = crate::gltf_instancing::read_instances(&node, &document, &buffers);
        let mut asset = import_mesh(
            path,
            &display,
            &document,
            &mesh,
            node.index(),
            world,
            node.skin().map(|s| s.index() as u32),
            &path_of,
            &buffers,
            f64_table,
            &variants,
            // 规范：节点没写 `weights` 时退回 `mesh.weights`
            node.weights().or_else(|| mesh.weights()),
            &mut morph_stats,
        )?;
        asset.instance_trs = instance_trs;
        node_mesh.insert(node.index() as u32, meshes.len() as u32);
        meshes.push(asset);
    }

    // ---- B8-a：`KHR_gaussian_splatting` ----
    // 独立扫描一遍，**不动 `import_mesh`** —— 那些 primitive 的 `POSITION` 是标准语义，
    // 已经在上面被当成点云导入了（规范要求的回退形态），所以这里只补一份带位姿的属性表。
    // 零迁移由构造保证：没有这个扩展的资产 `collect` 恒返回空表，渲染侧不进入 splat 分支。
    let mut splats: Vec<crate::SplatCloud> = Vec::new();
    for node in document.nodes() {
        let Some(mesh) = node.mesh() else {
            continue;
        };
        let path = path_of
            .get(&(node.index() as u32))
            .cloned()
            .unwrap_or_default();
        splats.extend(crate::gltf_splat::collect(
            ext_src.json(),
            &document,
            mesh.index(),
            &mesh,
            worlds[node.index()],
            &path,
            &buffers,
        ));
    }
    // 按 mesh 下标**稳定**排序（B8-b）：渲染侧用 `partition_point` 二分取出某个
    // mesh 的那一段 `&[SplatCloud]`，没有这一段就只能在每帧热路径上分配。
    // 稳定排序保住「同一 mesh 被多个节点引用时」各团从节点来的先后。
    splats.sort_by_key(|cloud| cloud.mesh);

    if meshes.is_empty() {
        log::warn!("glTF: `{display}` 不含任何网格");
    }

    // ---- 节点树补 mesh 下标 ----
    let mut nodes = nodes;
    for node in &mut nodes {
        node.mesh = node_mesh.get(&node.index).copied();
    }

    // ---- 交互 / 物理 / 形状 / float64 扩展 ----
    let mut extensions = ext_src.collect();
    extensions.splats = splats;
    extensions.ibl = ext_src
        .json()
        .and_then(|doc| crate::gltf_ibl::import(doc, &buffers, base_dir));

    // ---- 动画 ----
    let animations = import_animations(&document, &nodes, &buffers, &path_of);
    let morph_animations =
        gltf_anim::import_morph_animations(&document, &node_mesh, &buffers, &mut morph_stats);
    // 方案 §4.6 约定二：dropped > 0 时**恰好一条**告警，带资产名与三类计数。
    morph_stats.warn_if_dropped(&display);
    let color_animations = crate::gltf_color_anim::import_color_tracks(&document, &buffers);
    // UV 动画要拿材质静态 `slot_uv` 当基线，所以必须在 materials 之后。
    let uv_animations = import_uv_tracks(&document, &buffers, &materials);
    let visibility_animations =
        crate::gltf_visibility_anim::import_visibility_tracks(&document, &buffers);
    // 灯强度动画（`KHR_animation_pointer` → `lights/*/intensity`）：按灯**定义**下标
    // 建轨道，运行时再展开成「所有挂了这盏灯的节点」。
    let intensity_animations =
        crate::gltf_intensity_anim::import_intensity_tracks(&document, &buffers);
    // 相机投影动画（`KHR_animation_pointer` → `cameras/*/…`）：按相机**定义**下标
    // 建轨道（C-8），运行时按已接管的相机名展开。
    let camera_animations = crate::gltf_camera_anim::import_camera_tracks(&document, &buffers);
    Ok(AssetEntry {
        id,
        source_path: display,
        meshes,
        materials,
        textures,
        nodes,
        lights,
        cameras,
        material_variants: variants.names().to_vec(),
        animations,
        morph_animations,
        morph_stats,
        color_animations,
        uv_animations,
        visibility_animations,
        intensity_animations,
        camera_animations,
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        skins,
        extensions,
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
            position: to_engine_translation(t),
            rotation: to_engine_rotation(r),
            scale: s,
            mesh: None,
            // 先填本节点自己的声明，父链继承在下面统一算（父节点下标一定先于子节点处理）。
            visible: crate::gltf_node_visible::node_visible_self(&node),
        });
    }
    // `KHR_node_visibility`：不可见会传给后代，继承规则见该模块文档。
    crate::gltf_node_visible::inherit_visibility(&mut nodes, parents);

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
fn import_skins(
    document: &gltf::Document,
    worlds: &[Mat4],
    path_of: &HashMap<u32, String>,
    buffers: &[Vec<u8>],
    axis_correction: &HashMap<u32, Mat4>,
) -> Vec<SkinData> {
    let mut skins: Vec<SkinData> = Vec::new();
    for skin in document.skins() {
        // 资产自带的 inverseBindMatrices（glTF 列主序 → 引擎矩阵）。
        // 绝大多数模型的 IBM 与「静止姿态求逆」等价，但 ScatterAnemone 这类的
        // IBM 嵌了独立的绑定姿态（与节点默认 TRS 不等价），忽略它会得到错误形态。
        // 轴约定蒙皮网格的顶点多烘了 `world`，乘 `Q⁻¹` 抵消（见调用处注释）。
        let correction = axis_correction.get(&(skin.index() as u32)).copied();
        let ibms: Option<Vec<Mat4>> = skin
            .reader(|buffer| buffers.get(buffer.index()).map(|b| b.as_slice()))
            .read_inverse_bind_matrices()
            .map(|iter| {
                iter.map(|m| {
                    let ibm = to_engine_matrix() * Mat4::from_cols_array_2d(&m);
                    match correction {
                        Some(q) => ibm * q,
                        None => ibm,
                    }
                })
                .collect()
            });
        let joints: Vec<SkinJoint> = skin
            .joints()
            .enumerate()
            .map(|(slot, node)| SkinJoint {
                node_index: node.index() as u32,
                path: path_of
                    .get(&(node.index() as u32))
                    .cloned()
                    .unwrap_or_else(|| format!("node{}", node.index())),
                // 静止姿态世界矩阵（glTF→引擎同向）——元数据保留。
                bind_world: to_engine_matrix() * worlds[node.index()],
                inverse_bind: ibms
                    .as_ref()
                    .and_then(|v| v.get(slot).copied())
                    .filter(|m| m.is_finite()),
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

#[allow(clippy::too_many_arguments)]
fn import_mesh<'a>(
    path: &Path,
    display: &str,
    document: &gltf::Document,
    mesh: &gltf::Mesh<'a>,
    node_index: usize,
    world: Mat4,
    skin: Option<u32>,
    path_of: &HashMap<u32, String>,
    buffers: &'a [Vec<u8>],
    f64: &crate::gltf_f64::Float64Accessors,
    variants: &crate::gltf_variants::Variants,
    node_weights: Option<&'a [f32]>,
    // 形变形状的计数出口（方案 §4.6）：形状截断 / primitive 补齐都在这里累加。
    stats: &mut crate::gltf_morph_stats::MorphImportStats,
) -> Result<MeshAsset, AssetError> {
    let mut data = MeshData::default();
    let mut mesh_mode: Option<u8> = None;
    let mut parts: Vec<MaterialPart> = Vec::new();
    let mut prim_morphs: Vec<crate::gltf_morph::MorphChunk> = Vec::new();
    let mut skinned = false;
    let mut missing_normals = false;
    let mut missing_uv = false;
    // B3：这两项是**逐 primitive 可选**的，一个网格可能只有部分分段带 COLOR_0 /
    // TEXCOORD_1。整网格只要有一处声明就导出整列数组（缺的分段用顶点缺省值填），
    // 这样 `MeshAsset` 的两个数组要么全空（没有）要么与 positions 等长。
    let mut has_colors = false;
    let mut has_uv1 = false;

    for (prim_index, primitive) in mesh.primitives().enumerate() {
        let reader =
            primitive.reader(|buffer| buffers.get(buffer.index()).map(|bytes| bytes.as_slice()));
        // 阶段 D3 + B0 + B3：属性解码整块搬进 `gltf_primitive`（Draco / 量化 /
        // float64 / COLOR_0 / TEXCOORD_1 四条分流的判断与日志都在那里）。
        // 这里只认「解不出来就跳过这一段」这一个结论。
        let Some((positions, normals, uvs, uvs1, colors, joints, weights, indices)) =
            crate::gltf_primitive::decode_primitive(
                document,
                &primitive,
                &reader,
                buffers,
                f64,
                &format!("{}#{prim_index}", mesh.name().unwrap_or("<unnamed>")),
            )
        else {
            continue;
        };
        if positions.is_empty() {
            continue;
        }
        let mode_byte = crate::gltf_primitive::mode_byte(primitive.mode());
        // 一个 mesh 理论上可含不同 mode 的 primitive；渲染层按 mesh 选一条
        // pipeline，所以取首个 primitive 的 mode，其余不同 mode 给出警告。
        // 用 Option 记录"是否已定"，避免与 mode=0(POINTS) 混淆。
        match mesh_mode {
            None => {
                mesh_mode = Some(mode_byte);
                data.primitive_mode = mode_byte;
            }
            Some(first) if first != mode_byte => {
                log::warn!(
                    "glTF: 网格 `{}` 混合 primitive mode（{} 与 {}），按首个 {} 渲染",
                    mesh.name().unwrap_or("<unnamed>"),
                    first,
                    mode_byte,
                    first
                );
            }
            _ => {}
        }
        let triangles = crate::gltf_primitive::indices_for_mode(primitive.mode(), indices);

        if normals.is_none() {
            missing_normals = true;
        }
        if uvs.is_none() {
            missing_uv = true;
        }
        has_colors |= colors.is_some();
        has_uv1 |= uvs1.is_some();

        let base = data.vertices.len() as u32;
        // ---------- 扩展三十六：形变形状（morph target） ----------
        let mut shape_positions: Vec<Vec<[f32; 3]>> = Vec::new();
        let mut shape_normals: Vec<Vec<[f32; 3]>> = Vec::new();
        let mut shape_tangents: Vec<Vec<[f32; 3]>> = Vec::new();
        // 扩展三十七：第三个通道就是 TANGENT 增量（glTF 规范里是 VEC3，没有手性分量）。
        // 只给了切线没给位置增量的形状在规范里没有意义，按「位置为空」丢掉整形状。
        // 量化资产的形变增量同样是整型 accessor，由 `read_morph_targets` 分流到自建解码。
        for (shape_pos, shape_nrm, shape_tan) in
            crate::gltf_primitive::read_morph_targets(&primitive, &reader, buffers, f64)
        {
            shape_positions.push(shape_pos);
            shape_normals.push(shape_nrm);
            shape_tangents.push(shape_tan);
        }
        if !shape_positions.is_empty() {
            prim_morphs.push(crate::gltf_morph::MorphChunk {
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
            // glTF 的纹理坐标原点与引擎一致（u=0 是图像左边缘、v=0 是上边缘），
            // 这里**不做任何翻转**。曾经为了"让 logo 正向"加过 `1 - u`，那是个误判：
            // 它把每个资产的 UV 在 atlas 上做了水平镜像 —— 贴图是整张环绕的独立图
            // 时看不出问题，但 atlas 材质（如 DiffuseTransmissionPlant 的 pot/dirt 共用
            // 一张图集）会把盆身采到图集里的另一块区域（实测采到黑色颗粒区，视觉上
            // 花盆像被切掉一半）。以 Khronos 官方参考图为判据的 BoxTextured 对照也
            // 证实：翻转后 Cesium logo 镜像、白点跑到右侧，不翻才与官方一致。
            let mut vertex = Vertex::new(*pos, normal, uv);
            if let (Some(j), Some(w)) = (&joints, &weights) {
                if let (Some(j), Some(w)) = (j.get(i), w.get(i)) {
                    vertex.joints = *j;
                    vertex.weights = *w;
                }
            }
            // B3：顶点色与第二套 UV。缺省值分别是「白」与 0，都是渲染上的恒等值，
            // 所以没声明这两项属性的资产上传的顶点字节里不带任何可见差异。
            if let Some(c) = colors.as_ref().and_then(|c| c.get(i).copied()) {
                vertex.color = c;
            }
            if let Some(u1) = uvs1.as_ref().and_then(|u| u.get(i).copied()) {
                vertex.uv1 = u1;
            }
            data.vertices.push(vertex);
        }
        // 每个 primitive 一段连续三角形区间，对应一个材质分区。
        // 三角形按 3 个索引一组换算；点/线直接用索引数（GpuPart 的 first_index
        // /index_count 单位随 primitive_mode 变化，见 importer::mesh_parts）。
        let unit = if data.primitive_mode >= 4 { 3 } else { 1 };
        let first_triangle = (data.indices.len() / unit) as u32;
        data.indices.extend(triangles.into_iter().map(|i| base + i));
        let triangle_count = (data.indices.len() / unit) as u32 - first_triangle;
        let material = primitive.material();
        parts.push(MaterialPart {
            material_index: material.index().map(|m| m as u32),
            material_name: material.name().unwrap_or_default().to_string(),
            triangle_offset: first_triangle,
            triangle_count,
            variant_materials: if variants.is_empty() {
                Vec::new()
            } else {
                variants.part(mesh.index(), prim_index)
            },
        });
    }

    if data.vertices.is_empty() || data.indices.is_empty() {
        return Err(load_error(
            path,
            format!(
                "网格 `{}` 没有可用的顶点或索引",
                mesh.name().unwrap_or("<unnamed>")
            ),
        ));
    }

    // 扩展三十六：形变形状必须在换轴 / 烘变换**之前**挂上 `data.morph`，
    // 这样 `bake_transform` 才会把增量一起过一遍线性部分（见 `air::normalize`）。
    if let Some(assembled) = crate::gltf_morph::assemble(
        &prim_morphs,
        data.vertices.len(),
        mesh.name().unwrap_or("<unnamed>"),
    ) {
        let kept = assembled.set.len() as u32;
        stats.record_mesh(assembled.seen, kept);
        if assembled.padded > 0 {
            stats.record_padded(
                mesh.name().unwrap_or("<unnamed>"),
                assembled.primitives,
                assembled.padded,
                assembled.min,
                assembled.seen,
            );
        }
        log::debug!(
            "glTF: 网格 `{}` 导入 {} 个形变形状",
            mesh.name().unwrap_or("<unnamed>"),
            kept
        );
        data.morph = assembled.set;
    }

    // 形变权默认值（glTF `node.weights ?? mesh.weights`）：参考渲染器
    // `renderer.js` 用 `node.getWeights(gltf)` 取值并直接写进 `u_morphWeights`，
    // 所以「默认权重为 0」在参考里并不成立。`MorphPrimitivesTest` 的基形是
    // y=0 的平面、权重写的是 `[0.5]`，丢掉它几何会整片消失。
    // 长度不足按 0 补齐、超出按形状数截断（规范允许只写一部分）。
    let morph_weights: Vec<f32> = match node_weights {
        Some(w) if !data.morph.is_empty() => {
            let n = data.morph.len();
            let mut out = vec![0.0f32; n];
            for (i, v) in w.iter().take(n).enumerate() {
                if v.is_finite() {
                    out[i] = *v;
                }
            }
            out
        }
        _ => Vec::new(),
    };

    // 蒙皮网格的顶点按 glTF 规范处于「骨架空间」，忽略节点自身的变换；
    // 静态网格则把世界变换烘进顶点（与 FBX 导入一致：`positions` 即世界空间）。
    // 轴约定矩阵必须同样烘进蒙皮顶点，否则与骨骼 bind 空间错位。
    if !skinned || crate::gltf_axes::is_axis_convention(world) {
        normalize::bake_transform(&mut data, world);
    } else if world != Mat4::IDENTITY {
        log::debug!(
            "glTF: 蒙皮网格 `{}` 的节点世界变换按规范忽略",
            mesh.name().unwrap_or("<unnamed>")
        );
    }
    normalize::to_engine_axes(&mut data, Axes::GLTF);
    // C-5：记下法线是否真的来自资产。参考渲染器对「非三角图元 + 无法线」
    // 跳过光照只吐 baseColor（`pbr.frag` 的 NOT_TRIANGLE && !HAS_NORMAL_VEC3）。
    // 这里必须在 `recalc_normals` **之前**落值 —— 那一步会补出法线，
    // 补完之后就再也分不出「资产给的」与「我们补的」。
    data.has_explicit_normals = !missing_normals;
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
    // B3：只有真声明过的才导出整列（否则留空，`MeshAsset` 侧即「没有这一项」）。
    let colors_out: Vec<[f32; 4]> = if has_colors {
        data.vertices.iter().map(|v| v.color).collect()
    } else {
        Vec::new()
    };
    let uvs1_out: Vec<[f32; 2]> = if has_uv1 {
        data.vertices.iter().map(|v| v.uv1).collect()
    } else {
        Vec::new()
    };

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
        uvs1: uvs1_out,
        colors: colors_out,
        indices: data.indices.clone(),
        primitive_mode: data.primitive_mode,
        has_explicit_normals: data.has_explicit_normals,
        instance_trs: Vec::new(),
        material_parts: parts,
        aabb_min: min,
        aabb_max: max,
        node_local_matrix: (to_engine_matrix() * world).to_cols_array_2d(),
        source_path: display.to_string(),
        joints: joints_out,
        weights: weights_out,
        skin: if skinned { skin } else { None },
        morph: data.morph.clone(),
        morph_weights,
        source_vertex_count: data.vertices.len(),
        source_face_count: data.indices.len() / 3,
        source_triangle_count: data.indices.len() / 3,
    })
}

#[path = "gltf_anim.rs"]
mod gltf_anim;
use crate::gltf_uv_anim::import_uv_tracks;
use gltf_anim::import_animations;

/// 骨骼表：关节顺序严格等于 `skin.joints()` 顺序（顶点里的 JOINT_0 就是这个下标）。
#[path = "gltf_material.rs"]
mod gltf_material;
use gltf_material::import_materials;
// B2：`KHR_materials_pbrSpecularGlossiness` 导入期转换（与 `gltf_material` 同级，
// 因为它要复用那边的贴图解码与登记）。
#[path = "gltf_spec_gloss.rs"]
mod gltf_spec_gloss;

#[path = "gltf_glb.rs"]
mod gltf_glb;
