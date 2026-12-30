//! 粒子特效文档操作：只改 `EffectAsset`，不开窗口、不碰 GPU，可无头单测。

use std::collections::BTreeMap;
use std::path::Path;

use particle_core::{
    module_stage, ColorGradientAsset, ColorGradientPoint, CurveAsset, CurvePoint, EffectAsset,
    EmitterAsset, EmitterTrack, MaterialAsset, ModuleAsset, ModuleStage, RendererAsset,
};

/// 一份打开的特效：当前路径 + 内存文档。
#[derive(Clone, Default)]
pub struct EffectDocument {
    pub path: Option<std::path::PathBuf>,
    pub effect: EffectAsset,
    pub dirty: bool,
}

impl EffectDocument {
    pub fn open(path: &Path) -> Result<Self, String> {
        let effect =
            particle_core::load_effect(path).map_err(|error| format!("读取失败：{error}"))?;
        Ok(Self {
            path: Some(path.to_path_buf()),
            effect,
            dirty: false,
        })
    }

    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        particle_core::validate_effect(&self.effect)
            .map_err(|error| format!("校验失败：{error}"))?;
        particle_core::save_effect(path, &self.effect)
            .map_err(|error| format!("保存失败：{error}"))?;
        self.path = Some(path.to_path_buf());
        self.dirty = false;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        particle_core::validate_effect(&self.effect).map_err(|error| error.to_string())
    }

    /// 写成供预览器读取的临时 RON，并返回路径。
    pub fn write_preview(&self, path: &Path) -> Result<(), String> {
        particle_core::save_effect(path, &self.effect)
            .map_err(|error| format!("写入预览失败：{error}"))
    }

    pub fn to_ron_text(&self) -> Result<String, String> {
        let config = ron::ser::PrettyConfig::new()
            .new_line("\n".to_owned())
            .indentor("  ".to_owned());
        ron::ser::to_string_pretty(&self.effect, config)
            .map_err(|error| format!("导出 RON 失败：{error}"))
    }

    pub fn replace_from_ron(&mut self, text: &str) -> Result<(), String> {
        let effect: EffectAsset =
            ron::from_str(text).map_err(|error| format!("RON 解析失败：{error}"))?;
        particle_core::validate_effect(&effect).map_err(|error| format!("校验失败：{error}"))?;
        self.effect = effect;
        self.dirty = true;
        Ok(())
    }
}

/// 新增一组默认 emitter 并返回其下标。
pub fn add_emitter(effect: &mut EffectAsset) -> usize {
    let emitter = EmitterAsset {
        name: format!("Emitter {}", effect.emitters.len() + 1),
        ..EmitterAsset::default()
    };
    effect.emitters.push(emitter);
    effect.emitters.len() - 1
}

/// 删除 emitter；至少保留一组，越界返回 `None`。
pub fn remove_emitter(effect: &mut EffectAsset, index: usize) -> Option<EmitterAsset> {
    if effect.emitters.len() <= 1 || index >= effect.emitters.len() {
        return None;
    }
    Some(effect.emitters.remove(index))
}

/// 复制 emitter 并追加到列表末尾。
pub fn duplicate_emitter(effect: &mut EffectAsset, index: usize) -> Option<usize> {
    let mut copy = effect.emitters.get(index)?.clone();
    copy.id = format!("{}-copy{}", copy.id, effect.emitters.len());
    copy.name = format!("{} 副本", copy.name);
    effect.emitters.push(copy);
    Some(effect.emitters.len() - 1)
}

/// 为 emitter 追加一个内置模块（按注册表推断 stage）。
pub fn add_module(emitter: &mut EmitterAsset, module_id: &str) -> usize {
    let id = if module_id.trim().is_empty() {
        "spawn_rate"
    } else {
        module_id.trim()
    };
    let mut parameters = BTreeMap::new();
    match id {
        "spawn_rate" => {
            parameters.insert("rate".to_owned(), 100.0);
        }
        "gravity" => {
            parameters.insert("amount".to_owned(), -1.5);
        }
        "initialize_particle" => {
            parameters.insert("speed".to_owned(), 2.0);
            parameters.insert("life".to_owned(), 2.0);
            parameters.insert("direction_y".to_owned(), 1.0);
        }
        _ => {
            parameters.insert("strength".to_owned(), 1.0);
        }
    }
    emitter.modules.push(ModuleAsset {
        id: id.to_owned(),
        enabled: true,
        stage: module_stage(id).unwrap_or(ModuleStage::ParticleUpdate),
        parameters,
        curve: None,
        color_gradient: None,
        curve_is_absolute: false,
        force_region: None,
    });
    emitter.modules.len() - 1
}

pub fn remove_module(emitter: &mut EmitterAsset, index: usize) -> bool {
    if index >= emitter.modules.len() {
        return false;
    }
    emitter.modules.remove(index);
    true
}

/// 为 emitter 追加一个默认 RendererAsset（sprite）。
pub fn add_renderer(emitter: &mut EmitterAsset) -> usize {
    let mut renderer = RendererAsset::default();
    renderer.id = format!("renderer-{}", emitter.renderers.len() + 1);
    emitter.renderers.push(renderer);
    emitter.renderers.len() - 1
}

pub fn remove_renderer(emitter: &mut EmitterAsset, index: usize) -> Option<RendererAsset> {
    if emitter.renderers.len() <= 1 || index >= emitter.renderers.len() {
        return None;
    }
    Some(emitter.renderers.remove(index))
}

/// 确保 renderer 上挂一份可编辑的 sprite_material，并返回可变引用。
pub fn ensure_sprite_material(renderer: &mut RendererAsset) -> &mut MaterialAsset {
    if renderer.sprite_material.is_none() {
        renderer.sprite_material = Some(MaterialAsset::default());
    }
    renderer.sprite_material.as_mut().expect("just inserted")
}

/// 在 effect.materials 中追加一份默认材质并返回名字。
pub fn add_effect_material(effect: &mut EffectAsset) -> String {
    let mut index = effect.materials.len();
    let name = loop {
        let candidate = format!("material_{index}");
        if !effect.materials.contains_key(&candidate) {
            break candidate;
        }
        index += 1;
    };
    effect
        .materials
        .insert(name.clone(), MaterialAsset::default());
    name
}

/// 在 effect.curves 中追加默认曲线并返回名字。
pub fn add_curve(effect: &mut EffectAsset) -> String {
    let mut index = effect.curves.len();
    let name = loop {
        let candidate = format!("curve_{index}");
        if !effect.curves.contains_key(&candidate) {
            break candidate;
        }
        index += 1;
    };
    effect.curves.insert(name.clone(), CurveAsset::default());
    name
}

/// 在 effect.color_gradients 中追加默认渐变并返回名字。
pub fn add_color_gradient(effect: &mut EffectAsset) -> String {
    let mut index = effect.color_gradients.len();
    let name = loop {
        let candidate = format!("gradient_{index}");
        if !effect.color_gradients.contains_key(&candidate) {
            break candidate;
        }
        index += 1;
    };
    effect
        .color_gradients
        .insert(name.clone(), ColorGradientAsset::from_start_color([1.0; 4]));
    name
}

/// 曲线加一个点（按时间排序）；时间夹在 0..=1。
pub fn add_curve_point(curve: &mut CurveAsset) {
    let time = (curve.points.last().map(|point| point.time).unwrap_or(0.0) + 0.25).min(1.0);
    let value = curve.evaluate(time);
    curve.points.push(CurvePoint::new(time, value));
    curve.points.sort_by(|a, b| a.time.total_cmp(&b.time));
}

pub fn remove_curve_point(curve: &mut CurveAsset, index: usize) -> bool {
    if curve.points.len() <= 1 || index >= curve.points.len() {
        return false;
    }
    curve.points.remove(index);
    true
}

/// 渐变加一个点（按时间排序）。
pub fn add_gradient_point(gradient: &mut ColorGradientAsset) {
    let time = (gradient
        .points
        .last()
        .map(|point| point.time)
        .unwrap_or(0.0)
        + 0.25)
        .min(1.0);
    let color = gradient.evaluate(time);
    gradient.points.push(ColorGradientPoint::new(time, color));
    gradient.points.sort_by(|a, b| a.time.total_cmp(&b.time));
}

pub fn remove_gradient_point(gradient: &mut ColorGradientAsset, index: usize) -> bool {
    if gradient.points.len() <= 1 || index >= gradient.points.len() {
        return false;
    }
    gradient.points.remove(index);
    true
}

/// 可添加的内置模块候选（给面板下拉用）。
pub const MODULE_PRESETS: &[&str] = &[
    "spawn_rate",
    "initialize_particle",
    "gravity",
    "color_over_life",
    "size_over_life",
    "velocity_over_life",
    "noise",
    "vortex",
    "attractor",
];

/// 轨道标签。
pub fn track_label(track: EmitterTrack) -> &'static str {
    match track {
        EmitterTrack::Gpu => "GPU",
        EmitterTrack::Cpu => "CPU",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_document_validates() {
        let document = EffectDocument::default();
        assert!(document.validate().is_ok());
    }

    #[test]
    fn emitter_add_remove_keeps_minimum_one() {
        let mut effect = EffectAsset::default();
        let index = add_emitter(&mut effect);
        assert_eq!(effect.emitters.len(), 2);
        assert!(remove_emitter(&mut effect, index).is_some());
        assert_eq!(effect.emitters.len(), 1);
        assert!(remove_emitter(&mut effect, 0).is_none());
        assert_eq!(effect.emitters.len(), 1);
    }

    #[test]
    fn module_add_uses_registry_stage() {
        let mut emitter = EmitterAsset::default();
        let index = add_module(&mut emitter, "gravity");
        assert_eq!(emitter.modules[index].stage, ModuleStage::ParticleUpdate);
        assert!(remove_module(&mut emitter, index));
    }

    #[test]
    fn ron_text_roundtrip_preserves_effect() {
        let mut document = EffectDocument::default();
        document.effect.name = "Roundtrip".to_owned();
        add_emitter(&mut document.effect);
        let text = document.to_ron_text().expect("serialize");
        let mut loaded = EffectDocument::default();
        loaded.replace_from_ron(&text).expect("parse");
        assert_eq!(loaded.effect.name, "Roundtrip");
        assert_eq!(loaded.effect.emitters.len(), 2);
    }

    #[test]
    fn file_save_open_roundtrip() {
        let path =
            std::env::temp_dir().join(format!("r3e-particle-editor-{}.ron", std::process::id()));
        let mut document = EffectDocument::default();
        document.effect.name = "FileRoundtrip".to_owned();
        document.save(&path).expect("save");
        let loaded = EffectDocument::open(&path).expect("open");
        assert_eq!(loaded.effect.name, "FileRoundtrip");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn curve_and_gradient_point_edit() {
        let mut curve = CurveAsset::default();
        let before = curve.points.len();
        add_curve_point(&mut curve);
        assert_eq!(curve.points.len(), before + 1);
        assert!(remove_curve_point(&mut curve, 0));
        let mut gradient = ColorGradientAsset::from_start_color([1.0, 0.0, 0.0, 1.0]);
        let before = gradient.points.len();
        add_gradient_point(&mut gradient);
        assert_eq!(gradient.points.len(), before + 1);
    }
}
