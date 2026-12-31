//! 组装预览：基座 GLB + 若干扩展 GLB（nh-extension/1）→ 单一内存资产 → 视口。
//!
//! 不需要先把合并结果落盘：两个资产都通过引擎统一导入器读成 `AssetEntry`，
//! 在内存里合并成一个条目后直接入库并 spawn，渲染器看到的与普通单模型完全一致。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use r3e_asset::assemble::{assemble_entries, NHExtensionManifest};
use r3e_asset::{AssetEntry, AssetLibrary, ImporterRegistry};
use r3e_core::{AssetId, Scene};
use r3e_doc::Document;

use crate::app::AssetSpec;
use crate::preview_components::ComponentGroup;
use crate::preview_host::PreviewHost;

/// 把归一化缩放 / 位移作用到场景的**所有顶层根**。
///
/// 蒙皮网格的实体根（骨架实例根）与网格节点都是顶层根，只缩网格节点时
/// `entity_now · entity_bind⁻¹ · mesh_bind` 仍按原尺寸绘制。
fn normalize_roots(scene: &mut Scene, scale: f32, center: [f32; 3]) {
    let roots: Vec<_> = scene
        .iter()
        .filter(|n| n.parent.is_none())
        .map(|n| n.id)
        .collect();
    for id in roots {
        if let Some(node) = scene.get_mut(id) {
            node.transform.scale = glam::Vec3::splat(scale);
            node.transform.position =
                glam::Vec3::new(-center[0] * scale, -center[1] * scale, -center[2] * scale);
        }
    }
    scene.update_world_transforms();
}

struct PreviewSpec {
    id: AssetId,
    spec_path: PathBuf,
    scene_path: PathBuf,
    base_dir: PathBuf,
    name: String,
    camera_pos: glam::Vec3,
    camera_target: glam::Vec3,
}

/// 把单个资产条目装配成预览宿主（组装 / AIR 内存预览共用一份写点）。
fn build_host(
    entry: AssetEntry,
    spec: PreviewSpec,
    groups: Option<&[ComponentGroup]>,
    empty_error: String,
) -> Result<PreviewHost, String> {
    let mut library = AssetLibrary::new();
    library.insert(entry);
    let library = Arc::new(library);

    let mut scene = Scene::new();
    scene.set_texture_base_dir(Some(spec.base_dir));
    scene.light.color = glam::Vec3::new(1.0, 0.97, 0.94);
    scene.light.intensity = 1.5;
    scene.light.ambient = glam::Vec3::new(0.3, 0.3, 0.34);
    scene.environment = Some(r3e_core::EnvironmentSettings {
        sky_zenith: [0.35, 0.45, 0.65],
        sky_horizon: [0.6, 0.62, 0.68],
        ground: [0.2, 0.18, 0.16],
        ..Default::default()
    });
    scene.background = r3e_core::Vec4::new(0.08, 0.1, 0.15, 1.0);

    let specs = vec![AssetSpec {
        path: spec.spec_path.clone(),
        position: None,
        rotation: None,
        scale: None,
        spawn: true,
        anim: None,
    }];
    let mut document = Document::new(scene);
    let mut nodes = Vec::new();
    let spawned = document.write(|scene| {
        crate::asset_scene::spawn_asset_nodes(scene, &library, &specs, &mut nodes, false);
        crate::asset_scene::attach_morph_bindings(scene, &library);
        // 与单模型预览同口径：按网格 AABB 归一化，再把人形镜头拉远以容纳头发。
        if let Some((min, max)) = crate::preview_host::mesh_bounds(scene, &library) {
            let extent = (0..3)
                .map(|axis| max[axis] - min[axis])
                .fold(0.0f32, f32::max);
            if extent > 1e-6 {
                let scale = 1.0 / extent;
                let center = [
                    (min[0] + max[0]) * 0.5,
                    (min[1] + max[1]) * 0.5,
                    (min[2] + max[2]) * 0.5,
                ];
                normalize_roots(scene, scale, center);
            }
        }
        scene.camera.position = spec.camera_pos;
        scene.camera.target = spec.camera_target;
        scene.name = spec.name.clone();
        scene.update_world_transforms();
        nodes.len()
    });
    if spawned == 0 {
        return Err(empty_error);
    }
    let mut host = PreviewHost {
        base_light: document.as_scene().light.clone(),
        base_environment: document.as_scene().environment,
        particles: None,
        document: std::rc::Rc::new(std::cell::RefCell::new(document)),
        library,
        scene_path: spec.scene_path,
        spawned,
        components: Vec::new(),
        component_nodes: Vec::new(),
        component_asset: None,
        texture_backup: Vec::new(),
    };
    host.init_components(spec.id, groups);
    Ok(host)
}

/// 读基座与扩展、合并并装配成预览场景。
pub fn load(base: &Path, extensions: &[PathBuf]) -> Result<PreviewHost, String> {
    crate::scene_material_import::validate_model_format(base)?;
    let registry = ImporterRegistry::with_builtin();
    let base_entry = registry
        .import(base)
        .map_err(|error| format!("导入基座 {} 失败：{error}", base.display()))?;
    let mut ext_entries = Vec::with_capacity(extensions.len());
    for path in extensions {
        crate::scene_material_import::validate_model_format(path)?;
        let entry = registry
            .import(path)
            .map_err(|error| format!("导入扩展 {} 失败：{error}", path.display()))?;
        let manifest = NHExtensionManifest::discover(path);
        ext_entries.push((entry, manifest));
    }

    // 组装前记录每个源资产的网格区间，装配后用于组件面板分组（基座 / 各扩展）。
    let mut groups = vec![ComponentGroup {
        source: "基座".to_owned(),
        label: base
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
        mesh_start: 0,
        mesh_end: base_entry.meshes.len(),
    }];
    let mut next_mesh = base_entry.meshes.len();
    for (index, (entry, manifest)) in ext_entries.iter().enumerate() {
        let count = entry.meshes.len();
        let fallback_label = extensions
            .get(index)
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("扩展{}", index + 1));
        let (source, label) = manifest
            .as_ref()
            .map(|m| {
                (
                    if m.kind.is_empty() {
                        "扩展".to_owned()
                    } else {
                        m.kind.clone()
                    },
                    if m.name.is_empty() {
                        fallback_label.clone()
                    } else {
                        m.name.clone()
                    },
                )
            })
            .unwrap_or_else(|| ("扩展".to_owned(), fallback_label.clone()));
        groups.push(ComponentGroup {
            source,
            label,
            mesh_start: next_mesh,
            mesh_end: next_mesh + count,
        });
        next_mesh += count;
    }

    let synthetic_str = format!("{}#assembled", base.display());
    let synthetic = PathBuf::from(&synthetic_str);
    let id = AssetId::from_path(&synthetic_str);
    let assembled = assemble_entries(id, base_entry, ext_entries);
    let name = base
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "assembled".to_owned());
    let base_dir = base
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let spec = PreviewSpec {
        id,
        spec_path: synthetic.clone(),
        scene_path: synthetic,
        base_dir,
        name,
        camera_pos: glam::Vec3::new(0.0, 0.25, 3.6),
        camera_target: glam::Vec3::new(0.0, 0.05, 0.0),
    };
    let host = build_host(
        assembled,
        spec,
        Some(&groups),
        format!("组装结果 {} 里没有可加载的网格", base.display()),
    )?;
    log::info!(
        "组装预览装配完成：{} 个节点（{} + {} 个扩展）",
        host.spawned,
        base.display(),
        extensions.len()
    );
    Ok(host)
}

/// 以内存里的 AIR 字节起预览（不落临时文件）：毛发组装面板「组装预览」走这条。
///
/// 解析与投影直接复用引擎 AIR 导入（`r3e_asset::load_air_bytes`），
/// 因此预览看到的材质 / 贴图 / 毛发契约与引擎读同一份 `.air` 完全一致。
pub fn load_air_bytes(bytes: &[u8], label: &Path) -> Result<PreviewHost, String> {
    let source = label.display().to_string();
    let id = AssetId::from_path(&source);
    let base_dir = label
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let entry = r3e_asset::load_air_bytes(bytes, id, &source, Some(&base_dir))
        .map_err(|error| format!("解析 AIR 失败：{error}"))?;
    let name = label
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "assembled".to_owned());
    let spec = PreviewSpec {
        id,
        spec_path: label.to_path_buf(),
        scene_path: label.to_path_buf(),
        base_dir,
        name,
        camera_pos: glam::Vec3::new(0.0, 0.2, 2.4),
        camera_target: glam::Vec3::new(0.0, 0.02, 0.0),
    };
    build_host(
        entry,
        spec,
        None,
        format!("AIR 资产 {} 里没有可加载的网格", label.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_asset::air_import::{
        encode_bin, AirDoc, AirHairProfile, AirMaterial, AirMaterialExtension, AirMesh, AirTexture,
    };

    /// 构造一份「单三角 + 毛发材质 + 内嵌贴图」的最小 AIR 字节。
    fn hair_air_bytes() -> Vec<u8> {
        let mut doc = AirDoc::new("obj", "hair-test");
        doc.meshes.push(AirMesh {
            name: "card".to_owned(),
            node: "card".to_owned(),
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]],
            indices: vec![0, 1, 2],
            material_parts: vec![r3e_asset::AirMaterialPart {
                material: Some(0),
                material_name: "hair".to_owned(),
                triangle_offset: 0,
                triangle_count: 1,
            }],
            aabb_min: [0.0, 0.0, 0.0],
            aabb_max: [1.0, 1.0, 0.0],
            source_vertex_count: 3,
            source_face_count: 1,
            source_triangle_count: 1,
            ..Default::default()
        });
        doc.materials.push(AirMaterial {
            index: 0,
            name: "hair".to_owned(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            roughness: 0.6,
            double_sided: true,
            base_color_texture: Some(0),
            ..Default::default()
        });
        doc.textures.push(AirTexture {
            index: 0,
            name: "tiny.png".to_owned(),
            slot: "baseColorTexture".to_owned(),
            mime_type: "image/png".to_owned(),
            width: Some(2),
            height: Some(2),
            bytes: 0,
            embedded: true,
            data_base64: Some(
                "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGP4z8DwH4QZYAwAR8oH+WdZbrcAAAAASUVORK5CYII="
                    .to_owned(),
            ),
            source_path: None,
        });
        doc.material_extensions.push(AirMaterialExtension {
            material: 0,
            alpha_mask: true,
            alpha_cutoff: 0.35,
            specular_factor: 1.0,
            specular_color_factor: [1.0; 3],
            attenuation_color: [1.0; 3],
            diffuse_transmission_color_factor: [1.0; 3],
            emissive_strength: 1.0,
            hair: Some(AirHairProfile {
                kind: "card".to_owned(),
                specular_strength: 0.65,
                roughness: 0.32,
                transmission: 0.22,
                root_darkening: 0.35,
                root_at_v0: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        doc.finalize();
        encode_bin(&doc).expect("AIR 编码自检必须通过")
    }

    #[test]
    fn air_bytes_with_hair_material_loads_into_preview_scene() {
        let bytes = hair_air_bytes();
        let host = load_air_bytes(&bytes, Path::new("hair_preview")).expect("AIR 预览装配");
        assert_eq!(host.spawned, 1, "应生成 1 个网格节点");
        assert_eq!(host.components.len(), 1);
        assert!(host.components[0].textures_loaded);
        host.with_scene(|scene| {
            let mesh_nodes = scene
                .iter()
                .filter(|n| matches!(n.mesh, r3e_core::MeshRef::Asset { .. }))
                .count();
            assert_eq!(mesh_nodes, 1);
        });
        // 引擎代理材质也必须保留毛发契约。
        let entry = host.library.entries().next().expect("资产条目");
        assert!(entry.materials[0].hair.is_some());
        assert_eq!(
            entry.textures[0]
                .image
                .as_ref()
                .map(|i| (i.width, i.height)),
            Some((2, 2))
        );
    }
}
