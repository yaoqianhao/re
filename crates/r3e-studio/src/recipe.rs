//! 角色配方（对齐 neohuman `nh-recipe/1`）：
//!
//! - 捏脸：`nh_customize::FaceShapeCatalog` 全量参数（真实区间/默认值/分组）+ 8 套预设；
//! - 体型：`nh_body::BodyCatalog` 36 项参数（真实区间/默认值/分组）；
//! - 光照 / 后期 / 外观色 / 表情片段：保持 r3e 视口驱动字段；
//! - 兼容读取旧版 `r3e-studio-recipe` v1（0..1 滑轨）与 neohuman 原生 `nh-recipe/1`。

use std::collections::BTreeMap;
use std::path::Path;

use nh_body::BodyCatalog;
use nh_customize::face_shape::{FaceSex, FaceShapeCatalog, FaceShapeRecipe};
use r3e_runtime::preview_host::PreviewLights;
use serde::{Deserialize, Serialize};

use crate::face_looks::{RecipeDimension, RecipeEye, RecipeLip, RecipeNails, RecipeSkin};

pub const RECIPE_FORMAT: &str = "r3e-studio-recipe";
pub const RECIPE_VERSION: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StudioRecipe {
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default, alias = "asset_name")]
    pub name: String,
    /// 角色基座模型（相对配方目录 / 资产目录或绝对路径）；兼容 neohuman 的 `source`。
    #[serde(default, alias = "source")]
    pub source_model: String,
    /// 捏脸性别域：unisex / female / male。
    #[serde(default = "default_sex")]
    pub sex: String,
    /// 捏脸整体幅度倍率。
    #[serde(default = "default_amplitude")]
    pub amplitude: f32,
    /// 捏脸参数：id → 真实值（区间见 FaceShapeCatalog）。
    #[serde(default)]
    pub face_shape: BTreeMap<String, f32>,
    /// 体型参数：id → 真实值（区间见 BodyCatalog）。
    #[serde(default)]
    pub body_shape: BTreeMap<String, f32>,
    /// 自定义 morph 权重覆盖（表情 / 细节微调）。
    #[serde(default)]
    pub morphs: BTreeMap<String, f32>,
    /// 默认表情（morph 片段名，驱动 r3e 视口动画实例）。
    #[serde(default)]
    pub expression_clip: Option<String>,
    /// 眼皮类型下标：0 自然 + 五种类型（`nh_customize::eyelid::choice_label`）。
    #[serde(default)]
    pub eyelid_type: usize,
    /// 瞳色 / 虹膜花纹 / 瞳孔形状。
    #[serde(default)]
    pub eye: RecipeEye,
    /// 肤色（贴图染色 + 材质标量）。
    #[serde(default)]
    pub skin: RecipeSkin,
    /// 唇色目标色 sRGB（混色强度仍走 `face_shape.lip_color`；预览替换贴图、烘焙回写贴图）。
    #[serde(default)]
    pub lip: RecipeLip,
    /// 指甲真彩色覆盖（底色 / 花纹色；`None` 走 `face_shape` 的标量色轴）。
    #[serde(default)]
    pub nails: RecipeNails,
    /// 细节层配方（`nh-customize` `appearance.detail` 的规范配方形式）。
    #[serde(default = "default_detail")]
    pub detail: serde_json::Value,
    /// 维度页（人种 / 年龄 / 基础预设）。
    #[serde(default)]
    pub dimension: RecipeDimension,
    /// 肤色 / 外观色（线性 RGB）。
    #[serde(default = "default_look")]
    pub look_color: [f32; 3],
    #[serde(default)]
    pub lights: RecipeLights,
    #[serde(default)]
    pub postfx: RecipePostFx,
    /// 旧版 v1 0..1 滑轨，只用于兼容读取，保存时不再写出。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub face_sliders: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub body_sliders: BTreeMap<String, f32>,
}

fn default_format() -> String {
    RECIPE_FORMAT.to_owned()
}
fn default_version() -> u32 {
    1
}
fn default_sex() -> String {
    "unisex".to_owned()
}
fn default_amplitude() -> f32 {
    1.0
}
fn default_look() -> [f32; 3] {
    [0.78, 0.64, 0.56]
}
fn default_detail() -> serde_json::Value {
    serde_json::json!({})
}
fn default_fill_intensity() -> f32 {
    0.7
}
fn default_rim_intensity() -> f32 {
    1.0
}

impl Default for StudioRecipe {
    fn default() -> Self {
        let catalog = FaceShapeCatalog::default_human();
        let face_shape = catalog.default_recipe_for(FaceSex::Unisex).values;
        Self {
            format: RECIPE_FORMAT.to_owned(),
            version: RECIPE_VERSION,
            name: "新角色".to_owned(),
            source_model: String::new(),
            sex: "unisex".to_owned(),
            amplitude: 1.0,
            face_shape,
            body_shape: BTreeMap::new(),
            morphs: BTreeMap::new(),
            expression_clip: None,
            eyelid_type: 0,
            eye: RecipeEye::default(),
            skin: RecipeSkin::default(),
            lip: RecipeLip::default(),
            nails: RecipeNails::default(),
            detail: default_detail(),
            dimension: RecipeDimension::default(),
            look_color: default_look(),
            lights: RecipeLights::default(),
            postfx: RecipePostFx::default(),
            face_sliders: BTreeMap::new(),
            body_sliders: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RecipeLights {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub sun_intensity: f32,
    pub warmth: f32,
    pub env_intensity: f32,
    pub ambient: f32,
    /// 棚拍辅光（正面补光）强度，0 = 关闭。
    #[serde(default = "default_fill_intensity")]
    pub fill_intensity: f32,
    /// 棚拍轮廓光（背光）强度，0 = 关闭。
    #[serde(default = "default_rim_intensity")]
    pub rim_intensity: f32,
}

impl Default for RecipeLights {
    fn default() -> Self {
        let lights = PreviewLights::default();
        Self {
            yaw_deg: lights.yaw_deg,
            pitch_deg: lights.pitch_deg,
            sun_intensity: lights.sun_intensity,
            warmth: lights.warmth,
            env_intensity: lights.env_intensity,
            ambient: lights.ambient,
            fill_intensity: default_fill_intensity(),
            rim_intensity: default_rim_intensity(),
        }
    }
}

impl From<RecipeLights> for PreviewLights {
    fn from(value: RecipeLights) -> Self {
        Self {
            yaw_deg: value.yaw_deg,
            pitch_deg: value.pitch_deg,
            sun_intensity: value.sun_intensity,
            warmth: value.warmth,
            env_intensity: value.env_intensity,
            ambient: value.ambient,
        }
    }
}

impl From<PreviewLights> for RecipeLights {
    fn from(value: PreviewLights) -> Self {
        Self {
            yaw_deg: value.yaw_deg,
            pitch_deg: value.pitch_deg,
            sun_intensity: value.sun_intensity,
            warmth: value.warmth,
            env_intensity: value.env_intensity,
            ambient: value.ambient,
            fill_intensity: default_fill_intensity(),
            rim_intensity: default_rim_intensity(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipePostFx {
    pub exposure: f32,
    /// none / reinhard / aces / neutral / agx
    pub tonemap: String,
    pub bloom_enabled: bool,
    pub bloom_threshold: f32,
    pub bloom_knee: f32,
    pub bloom_intensity: f32,
    pub fxaa: bool,
}

impl Default for RecipePostFx {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            tonemap: "none".to_owned(),
            bloom_enabled: false,
            bloom_threshold: 1.0,
            bloom_knee: 0.5,
            bloom_intensity: 0.18,
            fxaa: true,
        }
    }
}

/// 把配方后处理转成引擎的 `ScenePostFx`。
pub fn to_scene_postfx(postfx: &RecipePostFx) -> r3e_runtime::preview_host::ScenePostFx {
    use r3e_runtime::preview_host::{BloomSettings, ScenePostFx, TonemapMode};
    ScenePostFx {
        exposure: postfx.exposure,
        tonemap: TonemapMode::from_name(&postfx.tonemap).unwrap_or(TonemapMode::None),
        bloom: BloomSettings {
            enabled: postfx.bloom_enabled,
            threshold: postfx.bloom_threshold,
            knee: postfx.bloom_knee,
            intensity: postfx.bloom_intensity,
        },
        fxaa: postfx.fxaa,
        ..ScenePostFx::default()
    }
}

/// 面板用：捏脸参数值（缺省项回落到参数表默认/性别偏置）。
pub fn face_value(recipe: &StudioRecipe, id: &str, default: f32) -> f32 {
    recipe.face_shape.get(id).copied().unwrap_or(default)
}

/// 面板用：体型参数值（缺省项回落到参数表 default）。
pub fn body_value(recipe: &StudioRecipe, id: &str, default: f32) -> f32 {
    recipe.body_shape.get(id).copied().unwrap_or(default)
}

impl StudioRecipe {
    /// 兼容迁移：把旧版 0..1 滑轨映射到 neohuman 参数真实区间；清理越界值。
    pub fn normalize(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let face_catalog = FaceShapeCatalog::default_human();
        if !self.face_sliders.is_empty() {
            let legacy = std::mem::take(&mut self.face_sliders);
            for (id, value) in legacy {
                if let Some(param) = face_catalog.get(&id) {
                    let absolute = if (0.0..=1.0).contains(&value)
                        && !(param.min..=param.max).contains(&value)
                    {
                        param.min + value * (param.max - param.min)
                    } else {
                        value
                    };
                    self.face_shape.insert(id, param.clamp(absolute));
                } else {
                    notes.push(format!("旧版捏脸滑轨 `{id}` 不在参数表中，已忽略"));
                }
            }
            notes.push("已从旧版 0..1 捏脸滑轨迁移到 neohuman 参数区间".to_owned());
        }
        let body_catalog = BodyCatalog::default_human();
        if !self.body_sliders.is_empty() {
            let legacy = std::mem::take(&mut self.body_sliders);
            for (id, value) in legacy {
                if let Some(param) = body_catalog.param(&id) {
                    let absolute = if (0.0..=1.0).contains(&value)
                        && !(param.min..=param.max).contains(&value)
                    {
                        param.min + value * (param.max - param.min)
                    } else {
                        value
                    };
                    self.body_shape.insert(id.to_owned(), param.clamp(absolute));
                } else {
                    notes.push(format!("旧版体型滑轨 `{id}` 不在参数表中，已忽略"));
                }
            }
            notes.push("已从旧版 0..1 体型滑轨迁移到 neohuman 参数区间".to_owned());
        }
        // 清理参数表外的 id 并收敛越界值。
        let face_ids: Vec<String> = self.face_shape.keys().cloned().collect();
        for id in face_ids {
            match face_catalog.get(&id) {
                Some(param) => {
                    if let Some(value) = self.face_shape.get_mut(&id) {
                        if !value.is_finite() {
                            *value = param.default;
                        } else {
                            *value = param.clamp(*value);
                        }
                    }
                }
                None => {
                    self.face_shape.remove(&id);
                    notes.push(format!("捏脸参数 `{id}` 不存在，已移除"));
                }
            }
        }
        let body_ids: Vec<String> = self.body_shape.keys().cloned().collect();
        for id in body_ids {
            match body_catalog.param(&id) {
                Some(param) => {
                    if let Some(value) = self.body_shape.get_mut(&id) {
                        if !value.is_finite() {
                            *value = param.default;
                        } else {
                            *value = param.clamp(*value);
                        }
                    }
                }
                None => {
                    self.body_shape.remove(&id);
                    notes.push(format!("体型参数 `{id}` 不存在，已移除"));
                }
            }
        }
        if !self.amplitude.is_finite() {
            self.amplitude = 1.0;
        }
        self.amplitude = self.amplitude.clamp(0.0, 4.0);
        if FaceSex::parse(&self.sex).is_none() {
            self.sex = "unisex".to_owned();
        }
        // 外观段 / 细节段 / 维度段：收敛越界值与坏枚举，保证面板回读不炸。
        self.eyelid_type = self
            .eyelid_type
            .min(nh_customize::eyelid::CHOICE_COUNT.saturating_sub(1));
        self.eye.normalize();
        self.dimension.normalize();
        if !self.detail.is_object() {
            self.detail = default_detail();
            notes.push("细节段不是对象，已重置为空配方".to_owned());
        }
        // 清理形态键覆盖里的非有限值。
        for (name, weight) in self.morphs.iter_mut() {
            if !weight.is_finite() {
                *weight = 0.0;
                notes.push(format!("morph 覆盖 `{name}` 非有限值，已归零"));
            }
        }
        self.format = RECIPE_FORMAT.to_owned();
        self.version = RECIPE_VERSION;
        notes
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format != RECIPE_FORMAT {
            return Err(format!(
                "format 必须是 {RECIPE_FORMAT}，实际 {}",
                self.format
            ));
        }
        let face_catalog = FaceShapeCatalog::default_human();
        for (id, value) in &self.face_shape {
            let Some(param) = face_catalog.get(id) else {
                return Err(format!("未知捏脸参数：{id}"));
            };
            if !value.is_finite() || *value < param.min || *value > param.max {
                return Err(format!(
                    "捏脸参数 {id}={value} 超出区间 [{}..{}]",
                    param.min, param.max
                ));
            }
        }
        let body_catalog = BodyCatalog::default_human();
        for (id, value) in &self.body_shape {
            let Some(param) = body_catalog.param(id) else {
                return Err(format!("未知体型参数：{id}"));
            };
            if !value.is_finite() || *value < param.min || *value > param.max {
                return Err(format!(
                    "体型参数 {id}={value} 超出区间 [{}..{}]",
                    param.min, param.max
                ));
            }
        }
        for value in self.look_color {
            if !(0.0..=1.0).contains(&value) || !value.is_finite() {
                return Err(format!("外观色超出 0..1：{value}"));
            }
        }
        if self.eyelid_type >= nh_customize::eyelid::CHOICE_COUNT {
            return Err(format!(
                "眼皮类型下标 {} 超出 0..{}",
                self.eyelid_type,
                nh_customize::eyelid::CHOICE_COUNT - 1
            ));
        }
        if nh_customize::IrisWeave::parse(&self.eye.weave).is_none() {
            return Err(format!("未知虹膜花纹：{}", self.eye.weave));
        }
        if nh_customize::PupilForm::parse(&self.eye.form).is_none() {
            return Err(format!("未知瞳孔形状：{}", self.eye.form));
        }
        if !(0.0..=1.0).contains(&self.eye.weave_strength)
            || !(0.0..=1.0).contains(&self.eye.sclera_mix)
        {
            return Err("瞳色花纹/眼白强度超出 0..1".to_owned());
        }
        if !(0.5..=1.8).contains(&self.eye.pupil_scale) {
            return Err(format!(
                "瞳孔大小倍率 {} 超出 0.5..1.8",
                self.eye.pupil_scale
            ));
        }
        if let Some(age) = self.dimension.age_years {
            let (lo, hi) = nh_customize::AGE_YEARS_RANGE;
            if !age.is_finite() || !(lo..=hi).contains(&age) {
                return Err(format!("维度年龄 {age} 超出 {lo}..{hi}"));
            }
        }
        if let Some(ethnic) = self.dimension.ethnic.as_deref() {
            if nh_customize::ethnic_item(ethnic).is_none() {
                return Err(format!("未知人种维度：{ethnic}"));
            }
        }
        if let Some(preset) = self.dimension.base_preset.as_deref() {
            if !nh_customize::presets().iter().any(|p| p.id == preset) {
                return Err(format!("未知维度基础预设：{preset}"));
            }
        }
        Ok(())
    }

    pub fn from_str_compat(text: &str) -> Result<(Self, Vec<String>), String> {
        let mut recipe: Self =
            serde_json::from_str(text).map_err(|error| format!("解析配方失败：{error}"))?;
        let mut notes = recipe.normalize();
        if notes.is_empty() {
            notes.push("配方已按 neohuman 参数表对齐".to_owned());
        }
        Ok((recipe, notes))
    }

    pub fn load(path: &Path) -> Result<(Self, Vec<String>), String> {
        let text =
            std::fs::read_to_string(path).map_err(|error| format!("读取配方失败：{error}"))?;
        let (recipe, notes) = Self::from_str_compat(&text)?;
        recipe.validate()?;
        Ok((recipe, notes))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("创建目录失败：{error}"))?;
            }
        }
        let text =
            serde_json::to_string_pretty(self).map_err(|error| format!("序列化失败：{error}"))?;
        std::fs::write(path, text).map_err(|error| format!("写出配方失败：{error}"))
    }

    /// 构造 neohuman 捏脸求值配方（未写的参数用性别默认值补齐）。
    pub fn face_recipe(&self, catalog: &FaceShapeCatalog) -> FaceShapeRecipe {
        let sex = FaceSex::parse(&self.sex).unwrap_or(FaceSex::Unisex);
        let mut recipe = catalog.default_recipe_for(sex);
        for (id, value) in &self.face_shape {
            if let Some(param) = catalog.get(id) {
                recipe.set(id, param.clamp(*value));
            }
        }
        recipe.set_amplitude(self.amplitude);
        recipe
    }

    /// 套用 neohuman 内置捏脸预设（8 套）。
    pub fn apply_face_preset(
        &mut self,
        preset: &nh_customize::FacePreset,
        catalog: &FaceShapeCatalog,
    ) {
        let recipe = preset.recipe(catalog);
        self.face_shape = recipe.values;
        self.sex = preset.sex.as_str().to_owned();
        self.amplitude = recipe.amplitude;
    }

    /// 按 `--preset` 传入的规格套用捏脸预设：支持预设下标（0..7）、id 或 label。
    pub fn apply_face_preset_spec(
        &mut self,
        spec: &str,
        catalog: &FaceShapeCatalog,
    ) -> Result<String, String> {
        let presets = nh_customize::presets();
        let needle = spec.trim();
        let found = needle
            .parse::<usize>()
            .ok()
            .and_then(|index| presets.get(index))
            .or_else(|| {
                presets
                    .iter()
                    .find(|preset| preset.id.eq_ignore_ascii_case(needle))
            })
            .or_else(|| {
                presets
                    .iter()
                    .find(|preset| preset.label == needle || preset.style == needle)
            });
        let Some(preset) = found else {
            return Err(format!(
                "找不到捏脸预设 `{spec}`（可用下标 0..7 或预设 id）"
            ));
        };
        self.apply_face_preset(preset, catalog);
        Ok(format!(
            "{}（{} · {}）",
            preset.label, preset.id, preset.style
        ))
    }

    /// `--set id=value`：按参数 id 改捏脸或体型值，返回夹取后的实际值。
    pub fn set_param(
        &mut self,
        id: &str,
        value: f32,
        face: &FaceShapeCatalog,
        body: &nh_body::BodyCatalog,
    ) -> Result<f32, String> {
        if let Some(param) = face.get(id) {
            let applied = param.clamp(value);
            self.face_shape.insert(id.to_owned(), applied);
            return Ok(applied);
        }
        if let Some(param) = body.param(id) {
            let applied = param.clamp(value);
            self.body_shape.insert(id.to_owned(), applied);
            return Ok(applied);
        }
        if id == "eyelid_type" {
            let applied = value
                .round()
                .clamp(0.0, (nh_customize::eyelid::CHOICE_COUNT - 1) as f32);
            self.eyelid_type = applied as usize;
            return Ok(applied);
        }
        Err(format!("参数 `{id}` 不在捏脸/体型参数表里"))
    }

    /// 生成一份「冷白棚拍 / 暖色人像」灯光+后期预设（仅替换光照/后期）。
    pub fn apply_preset(&mut self, preset: Preset) {
        match preset {
            Preset::Neutral => {
                let defaults = Self::default();
                self.look_color = defaults.look_color;
                self.lights = defaults.lights;
                self.postfx = defaults.postfx;
            }
            Preset::CoolStudio => {
                self.lights = RecipeLights {
                    yaw_deg: 25.0,
                    pitch_deg: 55.0,
                    sun_intensity: 1.1,
                    warmth: 0.2,
                    env_intensity: 1.2,
                    ambient: 0.4,
                    fill_intensity: 0.8,
                    rim_intensity: 1.2,
                };
                self.postfx = RecipePostFx {
                    exposure: 0.2,
                    tonemap: "agx".to_owned(),
                    bloom_enabled: true,
                    bloom_threshold: 1.0,
                    bloom_knee: 0.5,
                    bloom_intensity: 0.15,
                    fxaa: true,
                };
            }
            Preset::WarmPortrait => {
                self.lights = RecipeLights {
                    yaw_deg: -40.0,
                    pitch_deg: 35.0,
                    sun_intensity: 1.6,
                    warmth: 0.85,
                    env_intensity: 0.9,
                    ambient: 0.25,
                    fill_intensity: 0.85,
                    rim_intensity: 0.8,
                };
                self.postfx = RecipePostFx {
                    exposure: 0.35,
                    tonemap: "aces".to_owned(),
                    bloom_enabled: true,
                    bloom_threshold: 0.9,
                    bloom_knee: 0.4,
                    bloom_intensity: 0.25,
                    fxaa: true,
                };
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Neutral,
    CoolStudio,
    WarmPortrait,
}

impl Preset {
    pub const ALL: [(Preset, &'static str); 3] = [
        (Preset::Neutral, "中性默认"),
        (Preset::CoolStudio, "冷白棚拍"),
        (Preset::WarmPortrait, "暖色人像"),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_recipe_validates() {
        let recipe = StudioRecipe::default();
        assert!(recipe.validate().is_ok());
        assert_eq!(
            recipe.face_shape.len(),
            FaceShapeCatalog::default_human().params().len()
        );
    }

    #[test]
    fn neohuman_recipe_loads_aligned() {
        let text = r#"{
            "schema": "nh-recipe/1",
            "asset_name": "hero_a",
            "source": "E:/share/squence/Bow_Attack_Seq.glb",
            "face_shape": {"face_width": 1.08, "jaw_width": 0.94, "skin_tone": 0.55},
            "body_shape": {"overall_height": 1.86, "shoulder_width": 0.72}
        }"#;
        let (recipe, _) = StudioRecipe::from_str_compat(text).expect("parse");
        assert_eq!(recipe.face_shape["face_width"], 1.08);
        assert_eq!(recipe.body_shape["shoulder_width"], 0.72);
        assert_eq!(recipe.source_model, "E:/share/squence/Bow_Attack_Seq.glb");
        assert!(recipe.validate().is_ok());
    }

    #[test]
    fn legacy_slider_recipe_migrates_to_ranges() {
        let text = r#"{
            "format": "r3e-studio-recipe",
            "version": 1,
            "name": "Old",
            "face_sliders": {"face_width": 0.5},
            "body_sliders": {"shoulder_width": 0.5}
        }"#;
        let (recipe, notes) = StudioRecipe::from_str_compat(text).expect("parse");
        assert!(!notes.is_empty());
        let face = recipe.face_shape["face_width"];
        assert!((0.85..=1.15).contains(&face));
        let body = recipe.body_shape["shoulder_width"];
        assert!((0.0..=1.0).contains(&body));
        assert!(recipe.face_sliders.is_empty());
    }

    #[test]
    fn face_preset_applies_from_nh_catalog() {
        let catalog = FaceShapeCatalog::default_human();
        let mut recipe = StudioRecipe::default();
        let preset = nh_customize::presets()
            .first()
            .expect("neohuman face presets");
        recipe.apply_face_preset(preset, &catalog);
        assert_eq!(recipe.sex, preset.sex.as_str());
        assert!(recipe.validate().is_ok());
        let output = catalog.evaluate(&recipe.face_recipe(&catalog));
        assert!(!output.bones.is_empty() || !output.morphs.is_empty());
    }

    #[test]
    fn out_of_range_slider_clamped() {
        let mut recipe = StudioRecipe::default();
        recipe.face_shape.insert("face_width".to_owned(), 9.0);
        let _ = recipe.normalize();
        assert!(recipe.validate().is_ok());
    }

    #[test]
    fn recipe_roundtrip_file() {
        let path = std::env::temp_dir().join(format!("r3e-studio-{}.json", std::process::id()));
        let mut recipe = StudioRecipe {
            name: "Alice".to_owned(),
            ..StudioRecipe::default()
        };
        recipe.apply_preset(Preset::CoolStudio);
        recipe.save(&path).expect("save");
        let (loaded, _) = StudioRecipe::load(&path).expect("load");
        assert_eq!(loaded.name, "Alice");
        assert_eq!(loaded.postfx.tonemap, "agx");
        assert_eq!(loaded.version, RECIPE_VERSION);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn preset_postfx_maps_to_engine() {
        let mut recipe = StudioRecipe::default();
        recipe.apply_preset(Preset::WarmPortrait);
        let scene = to_scene_postfx(&recipe.postfx);
        assert!(scene.bloom.enabled);
        assert_eq!(scene.tonemap.name(), "aces");
    }
}
