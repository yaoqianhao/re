//! 预览组件管理：3D 资产的组件级显示 / 删除 / 贴图装载卸载。
//!
//! 「组件」= 资产里的一个网格（MeshAsset）及其引用的材质、贴图集合。
//! 组装预览时同一份合并条目里的基座网格与扩展网格都按来源分组，界面可以逐组件操作：
//! * 隐藏 / 显示：只改场景节点的 `visible`；
//! * 删除：把该组件对应的场景节点从场景里 despawn（重新导入 / 组装可恢复）；
//! * 卸载 / 装载贴图：清空 / 恢复组件引用贴图的 `image` / `ktx2`，渲染器重建材质时
//!   回退纯色（无贴图路径），显存与 CPU 解码数据一并释放。

use std::collections::BTreeSet;
use std::sync::Arc;

use r3e_asset::AssetEntry;
use r3e_core::{AssetId, MeshRef, TextureImage};

use crate::preview_host::PreviewHost;

/// 单张贴图的原始数据备份（装配期保存，卸载后可原样恢复）。
pub(crate) type TextureBackup = (Option<Arc<TextureImage>>, Option<Arc<[u8]>>);

/// 组装分组：每组来自一个源资产（基座或某个扩展），覆盖连续的网格下标区间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentGroup {
    /// 来源标签：`基座` / `hair` / `扩展`。
    pub source: String,
    /// 组标签：清单里的 `name` 或文件名。
    pub label: String,
    pub mesh_start: usize,
    pub mesh_end: usize,
}

/// 界面展示与操作所需的组件快照。
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewComponent {
    pub index: usize,
    pub asset: AssetId,
    pub name: String,
    pub source: String,
    pub mesh_indices: Vec<u32>,
    pub material_indices: Vec<u32>,
    pub texture_indices: Vec<u32>,
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub visible: bool,
    pub removed: bool,
    pub textures_loaded: bool,
}

fn push_slot(set: &mut BTreeSet<u32>, slot: Option<u32>) {
    if let Some(index) = slot {
        set.insert(index);
    }
}

fn material_textures(material: &r3e_asset::MaterialInfo) -> BTreeSet<u32> {
    let mut set = BTreeSet::new();
    for slot in [
        material.base_color_texture,
        material.normal_texture,
        material.roughness_texture,
        material.occlusion_texture,
        material.emissive_texture,
        material.ext_transmission_texture,
        material.ext_thickness_texture,
        material.ext_anisotropy_texture,
        material.ext_clearcoat_texture,
        material.ext_specular_texture,
        material.ext_specular_color_texture,
        material.ext_sheen_color_texture,
        material.ext_sheen_roughness_texture,
        material.ext_iridescence_texture,
        material.ext_iridescence_thickness_texture,
        material.ext_clearcoat_roughness_texture,
        material.ext_clearcoat_normal_texture,
        material.ext_diffuse_transmission_texture,
        material.ext_diffuse_transmission_color_texture,
        material.ext_retroreflection_texture,
        material.ext_scatter_strength_texture,
        material.ext_multiscatter_color_texture,
    ] {
        push_slot(&mut set, slot);
    }
    for texture in &material.textures {
        set.insert(texture.index);
    }
    set
}

fn build_components(
    entry: &AssetEntry,
    asset: AssetId,
    groups: &[ComponentGroup],
) -> Vec<PreviewComponent> {
    let mut components = Vec::new();
    for group in groups {
        let start = group.mesh_start.min(entry.meshes.len());
        let end = group.mesh_end.min(entry.meshes.len());
        for mesh_index in start..end {
            let mesh = &entry.meshes[mesh_index];
            let mut materials = BTreeSet::new();
            for part in &mesh.material_parts {
                push_slot(&mut materials, part.material_index);
                for variant in &part.variant_materials {
                    push_slot(&mut materials, *variant);
                }
            }
            let mut textures = BTreeSet::new();
            for material_index in &materials {
                if let Some(material) = entry.materials.get(*material_index as usize) {
                    textures.extend(material_textures(material));
                }
            }
            let base_name = if mesh.name.trim().is_empty() {
                if mesh.node_path.trim().is_empty() {
                    format!("mesh_{mesh_index}")
                } else {
                    mesh.node_path.clone()
                }
            } else {
                mesh.name.clone()
            };
            let name = if group.label.trim().is_empty() {
                base_name
            } else {
                format!("{} · {}", group.label.trim(), base_name)
            };
            components.push(PreviewComponent {
                index: components.len(),
                asset,
                name,
                source: if group.source.trim().is_empty() {
                    "资产".to_owned()
                } else {
                    group.source.clone()
                },
                mesh_indices: vec![mesh_index as u32],
                material_indices: materials.into_iter().collect(),
                texture_indices: textures.into_iter().collect(),
                vertex_count: mesh.positions.len(),
                triangle_count: mesh.indices.len() / 3,
                visible: true,
                removed: false,
                textures_loaded: true,
            });
        }
    }
    components
}

impl PreviewHost {
    /// 初始化组件表：`groups = None` 表示一个源（单模型 / 场景）按网格逐个列出。
    pub(crate) fn init_components(&mut self, asset: AssetId, groups: Option<&[ComponentGroup]>) {
        let default_groups;
        let groups = match groups {
            Some(groups) => groups,
            None => {
                let count = self
                    .library
                    .get(asset)
                    .map_or(0, |entry| entry.meshes.len());
                default_groups = vec![ComponentGroup {
                    source: "本模型".to_owned(),
                    label: String::new(),
                    mesh_start: 0,
                    mesh_end: count,
                }];
                &default_groups
            }
        };
        let Some(entry) = self.library.get(asset) else {
            return;
        };
        let components = build_components(entry, asset, groups);
        let backup = entry
            .textures
            .iter()
            .map(|texture| (texture.image.clone(), texture.ktx2.clone()))
            .collect();

        let mut component_nodes = vec![Vec::new(); components.len()];
        {
            let document = self.document.borrow();
            for node in document.as_scene().iter() {
                let MeshRef::Asset { asset: a, mesh } = &node.mesh else {
                    continue;
                };
                if *a != asset {
                    continue;
                }
                if let Some(index) = components
                    .iter()
                    .position(|c| c.mesh_indices.contains(mesh))
                {
                    component_nodes[index].push(node.id);
                }
            }
        }
        self.components = components;
        self.component_nodes = component_nodes;
        self.component_asset = Some(asset);
        self.texture_backup = backup;
    }

    /// 当前预览的组件快照。
    pub fn components(&self) -> Vec<PreviewComponent> {
        self.components.clone()
    }

    /// 隐藏 / 显示单个组件（只切场景节点可见性）。
    pub fn set_component_visible(&mut self, index: usize, visible: bool) -> bool {
        let Some(component) = self.components.get_mut(index) else {
            return false;
        };
        if component.removed {
            return false;
        }
        component.visible = visible;
        let nodes = self.component_nodes.get(index).cloned().unwrap_or_default();
        self.document.borrow_mut().write(|scene| {
            for id in nodes {
                if let Some(node) = scene.get_mut(id) {
                    node.visible = visible;
                }
            }
        });
        true
    }

    /// 从场景删除单个组件（despawn 其网格节点并清理蒙皮 / 形变 / 实例引用）。
    pub fn remove_component(&mut self, index: usize) -> bool {
        let Some(component) = self.components.get_mut(index) else {
            return false;
        };
        if component.removed {
            return false;
        }
        component.removed = true;
        component.visible = false;
        let nodes = self.component_nodes.get(index).cloned().unwrap_or_default();
        let mut removed_nodes = 0usize;
        self.document.borrow_mut().write(|scene| {
            for id in nodes {
                if scene.get(id).is_some() {
                    scene.despawn_id(id);
                    removed_nodes += 1;
                }
            }
        });
        if let Some(nodes) = self.component_nodes.get_mut(index) {
            nodes.clear();
        }
        self.spawned = self.spawned.saturating_sub(removed_nodes);
        true
    }

    /// 更新单个组件的贴图加载状态并立即应用到资产库（需要调用方先释放渲染器引用）。
    pub fn set_component_textures(&mut self, index: usize, loaded: bool) -> Result<(), String> {
        self.set_component_texture_flag(index, loaded)?;
        self.apply_texture_state()
    }

    /// 只更新状态位（不重建库），供先 detach 渲染器再 apply 的两段式调用。
    pub fn set_component_texture_flag(&mut self, index: usize, loaded: bool) -> Result<(), String> {
        let Some(component) = self.components.get_mut(index) else {
            return Err(format!("组件 #{index} 不存在"));
        };
        if component.removed {
            return Err(format!("组件 #{} 已删除", component.index));
        }
        component.textures_loaded = loaded;
        Ok(())
    }

    /// 按所有组件的 `textures_loaded` 状态重建贴图数据：未加载的贴图清空 image / ktx2，
    /// 其余从装配期备份恢复。要求 `self.library` 当前为唯一强引用。
    pub fn apply_texture_state(&mut self) -> Result<(), String> {
        let Some(asset) = self.component_asset else {
            return Ok(());
        };
        let mut unloaded = BTreeSet::new();
        for component in &self.components {
            if !component.textures_loaded {
                unloaded.extend(component.texture_indices.iter().copied());
            }
        }
        let Some(library) = Arc::get_mut(&mut self.library) else {
            return Err(
                "资产库仍被渲染器引用，无法切换贴图（请先调用 release_asset_library）".to_owned(),
            );
        };
        let Some(entry) = library.entry_mut(asset) else {
            return Err("组件所属资产条目已不存在".to_owned());
        };
        for (i, texture) in entry.textures.iter_mut().enumerate() {
            if unloaded.contains(&(i as u32)) {
                texture.image = None;
                texture.ktx2 = None;
            } else if let Some((image, ktx2)) = self.texture_backup.get(i) {
                texture.image = image.clone();
                texture.ktx2 = ktx2.clone();
            }
        }
        Ok(())
    }

    /// 按材质名把底色贴图替换成新像素（实时唇色预览等），返回改写的材质数。
    ///
    /// 要求 `self.library` 当前为唯一强引用（调用方先释放渲染器引用）。新贴图同步写进
    /// `texture_backup`，后续卸载/装载贴图时不会把替换结果回滚成旧图。
    pub fn set_material_base_color_rgba(
        &mut self,
        materials: &[String],
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<usize, String> {
        let Some(asset) = self.component_asset else {
            return Ok(0);
        };
        let Some(library) = Arc::get_mut(&mut self.library) else {
            return Err(
                "资产库仍被渲染器引用，无法替换贴图（请先调用 release_asset_library）".to_owned(),
            );
        };
        let Some(entry) = library.entry_mut(asset) else {
            return Err("组件所属资产条目已不存在".to_owned());
        };
        let image = Arc::new(TextureImage::new(width, height, rgba));
        let mut updated = 0usize;
        for material in &entry.materials {
            if !materials
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&material.name))
            {
                continue;
            }
            let Some(slot) = material.base_color_texture else {
                continue;
            };
            let Some(texture) = entry.textures.get_mut(slot as usize) else {
                continue;
            };
            texture.image = Some(image.clone());
            texture.ktx2 = None;
            if let Some(backup) = self.texture_backup.get_mut(slot as usize) {
                backup.0 = Some(image.clone());
                backup.1 = None;
            }
            updated += 1;
        }
        Ok(updated)
    }

    /// 当前资产库各材质的本底色因子（线性 RGBA；实时肤色预览还原基准用）。
    pub fn material_base_colors(&self) -> Vec<(String, [f32; 4])> {
        let Some(asset) = self.component_asset else {
            return Vec::new();
        };
        let Some(entry) = self.library.get(asset) else {
            return Vec::new();
        };
        entry
            .materials
            .iter()
            .map(|material| (material.name.clone(), material.base_color))
            .collect()
    }

    /// 按材质名写回本底色因子（实时肤色因子通路），返回改写的材质数。
    ///
    /// 要求 `self.library` 当前为唯一强引用（调用方先释放渲染器引用）。
    pub fn set_material_base_color_factors(
        &mut self,
        entries: &[(String, [f32; 4])],
    ) -> Result<usize, String> {
        let Some(asset) = self.component_asset else {
            return Ok(0);
        };
        let Some(library) = Arc::get_mut(&mut self.library) else {
            return Err(
                "资产库仍被渲染器引用，无法替换材质因子（请先调用 release_asset_library）"
                    .to_owned(),
            );
        };
        let Some(entry) = library.entry_mut(asset) else {
            return Err("组件所属资产条目已不存在".to_owned());
        };
        let mut updated = 0usize;
        for material in &mut entry.materials {
            if let Some((_, factor)) = entries
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&material.name))
            {
                material.base_color = *factor;
                updated += 1;
            }
        }
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use r3e_asset::{AssetLibrary, MaterialInfo, MaterialPart, TextureInfo};
    use r3e_core::Scene;
    use r3e_doc::Document;

    use crate::app::AssetSpec;

    #[test]
    fn component_visibility_removal_and_texture_toggle() {
        let path = "components-test.glb";
        let id = AssetId::from_path(path);
        let mut entry = crate::asset_scene_tests::synthetic_quadruped(path);
        entry.animations.clear();
        entry.nodes.clear();
        let mut mesh = crate::asset_scene_tests::empty_mesh("root");
        mesh.name = "hair_mesh".to_owned();
        mesh.positions = vec![[0.0; 3]; 3];
        mesh.indices = vec![0, 1, 2];
        mesh.material_parts = vec![MaterialPart {
            material_index: Some(0),
            material_name: "hair_mat".to_owned(),
            triangle_offset: 0,
            triangle_count: 1,
            variant_materials: Vec::new(),
        }];
        entry.meshes = vec![mesh];
        entry.materials = vec![MaterialInfo {
            index: 0,
            name: "hair_mat".to_owned(),
            base_color_texture: Some(0),
            ..Default::default()
        }];
        entry.textures = vec![TextureInfo {
            index: 0,
            filename: "hair.png".to_owned(),
            image: Some(Arc::new(TextureImage {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
                mips: Vec::new(),
            })),
            ..Default::default()
        }];

        let mut library = AssetLibrary::new();
        library.insert(entry);
        let library = Arc::new(library);

        let mut scene = Scene::new();
        let mut nodes = Vec::new();
        let specs = vec![AssetSpec {
            path: PathBuf::from(path),
            position: None,
            rotation: None,
            scale: None,
            spawn: true,
            anim: None,
        }];
        crate::asset_scene::spawn_asset_nodes(&mut scene, &library, &specs, &mut nodes, false);
        assert_eq!(nodes.len(), 1, "应 spawn 一个网格节点");
        let document = Document::new(scene);

        let mut host = PreviewHost {
            base_light: document.as_scene().light.clone(),
            base_environment: document.as_scene().environment,
            particles: None,
            document: Rc::new(RefCell::new(document)),
            library,
            scene_path: PathBuf::from(path),
            spawned: nodes.len(),
            components: Vec::new(),
            component_nodes: Vec::new(),
            component_asset: None,
            texture_backup: Vec::new(),
        };
        host.init_components(id, None);
        let components = host.components();
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].name, "hair_mesh");
        assert_eq!(components[0].texture_indices, vec![0]);
        assert_eq!(components[0].triangle_count, 1);

        // 隐藏 / 显示
        assert!(host.set_component_visible(0, false));
        assert!(
            !host
                .document
                .borrow()
                .as_scene()
                .get(nodes[0])
                .unwrap()
                .visible
        );
        assert!(host.set_component_visible(0, true));
        assert!(
            host.document
                .borrow()
                .as_scene()
                .get(nodes[0])
                .unwrap()
                .visible
        );

        // 卸载 / 装载贴图
        host.set_component_textures(0, false).unwrap();
        assert!(!host.components()[0].textures_loaded);
        assert!(host.library.get(id).unwrap().textures[0].image.is_none());
        host.set_component_textures(0, true).unwrap();
        assert!(host.library.get(id).unwrap().textures[0].image.is_some());

        // 删除组件
        assert!(host.remove_component(0));
        assert!(host.components()[0].removed);
        assert!(host.document.borrow().as_scene().get(nodes[0]).is_none());
        assert!(!host.set_component_visible(0, true));
        assert!(host.set_component_textures(0, false).is_err());
    }
}
