//! 组装预览：基座 GLB + 若干扩展 GLB（nh-extension/1）→ 单一内存资产 → 视口。
//!
//! 不需要先把合并结果落盘：两个资产都通过引擎统一导入器读成 `AssetEntry`，
//! 在内存里合并成一个条目后直接入库并 spawn，渲染器看到的与普通单模型完全一致。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use r3e_asset::assemble::{assemble_entries, NHExtensionManifest};
use r3e_asset::{AssetLibrary, ImporterRegistry};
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
    let mut library = AssetLibrary::new();
    library.insert(assembled);
    let library = Arc::new(library);

    let name = base
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "assembled".to_owned());
    let base_dir = base
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    let mut scene = Scene::new();
    scene.set_texture_base_dir(Some(base_dir));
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
        path: synthetic.clone(),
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
        scene.camera.position = glam::Vec3::new(0.0, 0.25, 3.6);
        scene.camera.target = glam::Vec3::new(0.0, 0.05, 0.0);
        scene.name = name;
        scene.update_world_transforms();
        nodes.len()
    });
    if spawned == 0 {
        return Err(format!("组装结果 {} 里没有可加载的网格", base.display()));
    }
    log::info!(
        "组装预览装配完成：{} 个节点（{} + {} 个扩展）",
        spawned,
        base.display(),
        extensions.len()
    );
    let mut host = PreviewHost {
        base_light: document.as_scene().light.clone(),
        base_environment: document.as_scene().environment,
        particles: None,
        document: std::rc::Rc::new(std::cell::RefCell::new(document)),
        library,
        scene_path: synthetic,
        spawned,
        components: Vec::new(),
        component_nodes: Vec::new(),
        component_asset: None,
        texture_backup: Vec::new(),
    };
    host.init_components(id, Some(&groups));
    Ok(host)
}
