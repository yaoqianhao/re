//! 捏脸系统的外观子状态：瞳色 / 肤色 / 唇色 / 维度（对齐 neohuman 配方里的
//! `eye` / `skin` / `lip` / `dimensions` 段）。
//!
//! 这些字段与 `face_shape`（63 项参数表）分开存：参数表管「一根轴拖到多少」，
//! 外观段管「颜色 / 花纹 / 烘焙开关」——后者不是参数轴，塞进 `face_shape`
//! 会污染参数表校验（越界/hash/脸码）。序列化形状与 neohuman `nh-recipe/1`
//! 的对应块保持同名同义，方便旧配方直接载入。

use nh_customize::{EyePalette, IrisWeave, LipSwatch, PupilForm, SkinTint, LIP_SWATCHES};
use nh_io::EyeTintSpec;
use serde::{Deserialize, Serialize};

/// ARKit 52 条面部通道名（与 Apple `ARFaceAnchor.BlendShapeLocation` 一致，
/// Tifa 基座已带同名 morph target；这里内联避免工作台为一张字符串表拖入
/// 整个 nh-face 依赖树）。
pub const ARKIT_52: [&str; 52] = [
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
];

/// 捏脸页内的二级子页（对应 neohuman 工作台的「脸部 / 身体」页组）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FaceSubTab {
    Shape,
    Eyes,
    Lips,
    Ears,
    EyeColor,
    Skin,
    Detail,
    Nails,
    Dimension,
    Check,
    Code,
}

impl FaceSubTab {
    pub const ALL: [FaceSubTab; 11] = [
        FaceSubTab::Shape,
        FaceSubTab::Eyes,
        FaceSubTab::Lips,
        FaceSubTab::Ears,
        FaceSubTab::EyeColor,
        FaceSubTab::Skin,
        FaceSubTab::Detail,
        FaceSubTab::Nails,
        FaceSubTab::Dimension,
        FaceSubTab::Check,
        FaceSubTab::Code,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FaceSubTab::Shape => "捏脸",
            FaceSubTab::Eyes => "眼型",
            FaceSubTab::Lips => "唇部",
            FaceSubTab::Ears => "耳朵",
            FaceSubTab::EyeColor => "瞳色",
            FaceSubTab::Skin => "肤色",
            FaceSubTab::Detail => "细节",
            FaceSubTab::Nails => "指甲",
            FaceSubTab::Dimension => "维度",
            FaceSubTab::Check => "体检",
            FaceSubTab::Code => "脸码",
        }
    }
}

/// 瞳色 / 虹膜花纹 / 瞳孔形状（对齐 neohuman `EyeState`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeEye {
    /// 总开关：关 = 眼球材质原样直出。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 虹膜 sRGB（默认墨黑最深档）。
    #[serde(default = "default_iris_srgb")]
    pub iris_srgb: [u8; 3],
    /// 瞳孔 sRGB。
    #[serde(default = "default_pupil_srgb")]
    pub pupil_srgb: [u8; 3],
    /// 眼白 sRGB：选了非默认眼白色时自动启用染色（`sclera_mix` 归一化为 1）。
    #[serde(default = "default_sclera_srgb")]
    pub sclera_srgb: [u8; 3],
    /// 瞳孔是否跟随虹膜颜色（联动）。
    #[serde(default)]
    pub pupil_follow: bool,
    /// 眼白混入强度 0..1（「整球染色」；0 = 保持资产原眼白）。
    #[serde(default)]
    pub sclera_mix: f32,
    /// 虹膜花纹：solid / radial / ring / starburst / fleck / spiral。
    #[serde(default = "default_weave")]
    pub weave: String,
    /// 花纹强度 0..1。
    #[serde(default = "default_weave_strength")]
    pub weave_strength: f32,
    /// 瞳孔形状：round / slit / horizontal / star / diamond / ring。
    #[serde(default = "default_pupil_form")]
    pub form: String,
    /// 瞳孔大小倍率。
    #[serde(default = "default_one")]
    pub pupil_scale: f32,
    /// 导出时把花纹与瞳孔形状烘进贴图。
    #[serde(default = "default_true")]
    pub bake_texture: bool,
}

fn default_true() -> bool {
    true
}
fn default_one() -> f32 {
    1.0
}
fn default_iris_srgb() -> [u8; 3] {
    [28, 27, 31]
}
fn default_pupil_srgb() -> [u8; 3] {
    [8, 8, 9]
}
pub fn default_sclera_srgb() -> [u8; 3] {
    [236, 232, 226]
}
fn default_weave() -> String {
    "solid".to_owned()
}
fn default_weave_strength() -> f32 {
    0.55
}
fn default_pupil_form() -> String {
    "round".to_owned()
}

impl Default for RecipeEye {
    fn default() -> Self {
        Self {
            enabled: true,
            iris_srgb: default_iris_srgb(),
            pupil_srgb: default_pupil_srgb(),
            sclera_srgb: default_sclera_srgb(),
            pupil_follow: false,
            sclera_mix: 0.0,
            weave: default_weave(),
            weave_strength: default_weave_strength(),
            form: default_pupil_form(),
            pupil_scale: 1.0,
            bake_texture: true,
        }
    }
}

impl RecipeEye {
    pub fn weave_enum(&self) -> IrisWeave {
        IrisWeave::parse(&self.weave).unwrap_or(IrisWeave::Solid)
    }

    pub fn pupil_form_enum(&self) -> PupilForm {
        PupilForm::parse(&self.form).unwrap_or(PupilForm::Round)
    }

    /// 归一化非法值（越界 / 非有限 / 无法识别的枚举名）。
    pub fn normalize(&mut self) {
        self.weave = self.weave_enum().as_str().to_owned();
        self.form = self.pupil_form_enum().as_str().to_owned();
        if !self.weave_strength.is_finite() {
            self.weave_strength = default_weave_strength();
        }
        self.weave_strength = self.weave_strength.clamp(0.0, 1.0);
        if !self.pupil_scale.is_finite() {
            self.pupil_scale = 1.0;
        }
        self.pupil_scale = self.pupil_scale.clamp(0.5, 1.8);
        if !self.sclera_mix.is_finite() {
            self.sclera_mix = 0.0;
        }
        self.sclera_mix = self.sclera_mix.clamp(0.0, 1.0);
        // 旧配方 / CLI 配方只写了非默认眼白色、沿用默认 `sclera_mix = 0`：
        // 自动按满强度生效，否则眼白调色在预览与烘焙里看起来都「没实装」。
        if self.sclera_mix <= 1e-4 && self.sclera_srgb != default_sclera_srgb() {
            self.sclera_mix = 1.0;
        }
    }

    /// 构造落地用的 `EyeTintSpec`（线性色 + 槽位随资产识别结果传进来）。
    pub fn tint_spec(&self, slots: Vec<nh_io::EyeSlotTarget>) -> EyeTintSpec {
        EyeTintSpec {
            iris: srgb_to_linear3(self.iris_srgb),
            pupil: srgb_to_linear3(self.pupil_srgb),
            sclera: srgb_to_linear3(self.sclera_srgb),
            pupil_mix: 1.0,
            sclera_mix: self.sclera_mix,
            pupil_follow: self.pupil_follow,
            weave: self.weave_enum(),
            weave_strength: self.weave_strength,
            form: self.pupil_form_enum(),
            pupil_scale: self.pupil_scale,
            highlight: 0.0,
            slots,
        }
    }
}

/// 肤色（贴图染色 / 材质标量）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeSkin {
    /// 面板 sRGB 8 位。
    #[serde(default = "default_skin_srgb")]
    pub srgb: [u8; 3],
    /// 是否同时写材质标量。
    #[serde(default = "default_true")]
    pub use_material: bool,
    /// 导出时把肤色烘进贴图像素。
    #[serde(default = "default_true")]
    pub bake_texture: bool,
}

/// 默认肤色 = `nh_customize::SkinTint::new` 的基准色（自然）。
#[allow(non_snake_case)]
fn default_skin_srgb() -> [u8; 3] {
    [209, 184, 168]
}

impl Default for RecipeSkin {
    fn default() -> Self {
        Self {
            srgb: default_skin_srgb(),
            use_material: true,
            bake_texture: true,
        }
    }
}

impl RecipeSkin {
    /// 用户有没有真的改过肤色（停在默认肤色时返回 `None`，导出不动贴图）。
    pub fn tint(&self) -> Option<SkinTint> {
        let tint = SkinTint::new(self.srgb, default_skin_srgb());
        if tint.is_identity() {
            None
        } else {
            Some(tint)
        }
    }
}

/// 指甲真彩色：`None` = 继续用 `face_shape` 的标量色轴（`nail_base` /
/// `nail_pattern_color`）；`Some` = 真彩调色板指定的任意 sRGB，烘焙时直接采用。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RecipeNails {
    #[serde(default)]
    pub base_srgb: Option<[u8; 3]>,
    #[serde(default)]
    pub pattern_srgb: Option<[u8; 3]>,
}

/// 唇色（配方记录目标 sRGB；实时预览替换脸皮贴图，烘焙按同一 `LipPaint` 回写贴图，
/// 同时保留 `lip_color` 材质轴）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecipeLip {
    #[serde(default = "default_lip_srgb")]
    pub srgb: [u8; 3],
    /// 选中的命名色档（自由调色时为 `None`）。
    #[serde(default)]
    pub swatch: Option<String>,
}

fn default_lip_srgb() -> [u8; 3] {
    LIP_SWATCHES[0].srgb
}

impl Default for RecipeLip {
    fn default() -> Self {
        Self {
            srgb: default_lip_srgb(),
            swatch: Some(LIP_SWATCHES[0].id.to_owned()),
        }
    }
}

impl RecipeLip {
    pub fn swatch_index(&self) -> Option<usize> {
        self.swatch
            .as_deref()
            .and_then(|id| LIP_SWATCHES.iter().position(|s| s.id == id))
    }

    pub fn set_swatch(&mut self, index: usize) {
        if let Some(swatch) = LIP_SWATCHES.get(index) {
            self.srgb = swatch.srgb;
            self.swatch = Some(swatch.id.to_owned());
        }
    }

    pub fn set_custom(&mut self, srgb: [u8; 3]) {
        self.srgb = srgb;
        self.swatch = LIP_SWATCHES
            .iter()
            .find(|s| s.srgb == srgb)
            .map(|s| s.id.to_owned());
    }

    pub fn label(&self) -> &'static str {
        self.swatch_index()
            .map(|index| LIP_SWATCHES[index].label)
            .unwrap_or("自定义")
    }
}

/// 维度页状态：人种 + 连续年龄 + 套用所基于的捏脸预设。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RecipeDimension {
    /// 人种轴取值 id（`None` = 不套人种层）。
    #[serde(default)]
    pub ethnic: Option<String>,
    /// 连续年龄（岁，14..70；`None` = 不套年龄层）。
    #[serde(default)]
    pub age_years: Option<f32>,
    /// 叠加在哪个捏脸预设上（预设 id，默认第一套）。
    #[serde(default)]
    pub base_preset: Option<String>,
}

impl RecipeDimension {
    pub fn normalize(&mut self) {
        if let Some(age) = self.age_years {
            if !age.is_finite() {
                self.age_years = None;
            } else {
                let (lo, hi) = nh_customize::AGE_YEARS_RANGE;
                self.age_years = Some(age.clamp(lo, hi));
            }
        }
        if let Some(id) = self.ethnic.as_deref() {
            if nh_customize::ethnic_item(id.trim()).is_none() {
                self.ethnic = None;
            }
        }
        if let Some(id) = self.base_preset.as_deref() {
            if !nh_customize::presets().iter().any(|p| p.id == id) {
                self.base_preset = None;
            }
        }
    }
}

/// sRGB 8 位三通道 → 线性 `[f32;3]`。
pub fn srgb_to_linear3(srgb: [u8; 3]) -> [f32; 3] {
    [
        nh_customize::srgb_to_linear(srgb[0]),
        nh_customize::srgb_to_linear(srgb[1]),
        nh_customize::srgb_to_linear(srgb[2]),
    ]
}

/// `#rrggbb` → sRGB；接受 `#rgb` 缩写。解析失败返回 `None`。
pub fn parse_hex_color(text: &str) -> Option<[u8; 3]> {
    let raw = text.trim().trim_start_matches('#');
    let hex = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let bytes = raw.as_bytes();
    match bytes.len() {
        6 => {
            let mut out = [0u8; 3];
            for i in 0..3 {
                out[i] = hex(bytes[i * 2])? * 16 + hex(bytes[i * 2 + 1])?;
            }
            Some(out)
        }
        3 => {
            let mut out = [0u8; 3];
            for i in 0..3 {
                let v = hex(bytes[i])?;
                out[i] = v * 16 + v;
            }
            Some(out)
        }
        _ => None,
    }
}

pub fn hex_of_srgb(srgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", srgb[0], srgb[1], srgb[2])
}

/// 命名的唇色列表（面板色块直接遍历）。
pub fn lip_swatches() -> &'static [LipSwatch] {
    &LIP_SWATCHES
}

/// 内置眼瞳色板（224 档）。
pub fn eye_palette() -> EyePalette {
    EyePalette::builtin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_normalize_cleanly() {
        let mut eye = RecipeEye {
            weave: "radial".to_owned(),
            form: "slit".to_owned(),
            pupil_scale: 99.0,
            ..RecipeEye::default()
        };
        eye.normalize();
        assert_eq!(eye.weave_enum(), IrisWeave::Radial);
        assert_eq!(eye.pupil_form_enum(), PupilForm::Slit);
        assert_eq!(eye.pupil_scale, 1.8);
        assert_eq!(eye.sclera_mix, 0.0, "默认眼白色不应启用染色");
        // 只写非默认眼白色、沿用默认 mix=0 的旧配方要自动启用满强度染色。
        let mut custom = RecipeEye {
            sclera_srgb: [40, 120, 220],
            ..RecipeEye::default()
        };
        custom.normalize();
        assert_eq!(custom.sclera_mix, 1.0);
        // 显式拖过强度滑块（>0）时保留用户档位。
        let mut half = RecipeEye {
            sclera_srgb: [40, 120, 220],
            sclera_mix: 0.4,
            ..RecipeEye::default()
        };
        half.normalize();
        assert!((half.sclera_mix - 0.4).abs() < 1e-6);
        let mut dim = RecipeDimension {
            ethnic: Some("不存在".to_owned()),
            age_years: Some(200.0),
            base_preset: Some("nope".to_owned()),
        };
        dim.normalize();
        assert!(dim.ethnic.is_none());
        assert_eq!(dim.age_years, Some(70.0));
        assert!(dim.base_preset.is_none());
    }

    #[test]
    fn hex_roundtrip() {
        for srgb in [[0u8, 0, 0], [255, 128, 7], [28, 27, 31]] {
            let hex = hex_of_srgb(srgb);
            assert_eq!(parse_hex_color(&hex), Some(srgb));
        }
        assert_eq!(parse_hex_color("#abc"), Some([0xaa, 0xbb, 0xcc]));
        assert_eq!(parse_hex_color("zzzzzz"), None);
    }

    #[test]
    fn default_skin_is_noop_tint() {
        let skin = RecipeSkin::default();
        assert!(skin.tint().is_none());
        let mut darker = skin.clone();
        darker.srgb = [150, 110, 90];
        assert!(darker.tint().is_some());
    }

    #[test]
    fn lip_swatch_roundtrip() {
        let mut lip = RecipeLip::default();
        assert_eq!(lip.label(), LIP_SWATCHES[0].label);
        lip.set_swatch(4);
        assert_eq!(lip.srgb, LIP_SWATCHES[4].srgb);
        assert_eq!(lip.swatch_index(), Some(4));
        lip.set_custom([1, 2, 3]);
        assert!(lip.swatch.is_none());
        assert_eq!(lip.label(), "自定义");
    }

    #[test]
    fn arkit_names_and_subtabs_are_complete() {
        let mut names = ARKIT_52.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ARKIT_52.len(), "ARKit 52 条通道名必须互不重复");
        assert!(ARKIT_52.iter().all(|name| !name.is_empty()));
        assert_eq!(FaceSubTab::ALL.len(), 11);
        let mut labels: Vec<&str> = FaceSubTab::ALL.iter().map(|tab| tab.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), FaceSubTab::ALL.len(), "子页标签必须互不重复");
    }
}
