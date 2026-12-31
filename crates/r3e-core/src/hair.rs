//! 毛发材质契约（H0）：显式声明「哪些材质走独立毛发渲染管线」。
//!
//! 判定不靠材质名 / 节点名猜，只认资产层的显式标记：
//! * glTF：材质 `extensions.NH_hair` 或 `extras.hair`；
//! * AIR：`material_extensions[].hair`；
//! * 组装器：按 `nh-extension/1` 清单的 `kind = "hair"` 写入。
//!
//! 渲染层只消费 [`crate::mesh::MaterialData::hair`]，`None` 表示普通 PBR，
//! 保证未标记资产（以及全部旧基线）走既有主通道，逐像素不变。

use serde::{Deserialize, Serialize};

/// 毛发几何形态。发卡（Card）是带 alpha 的条带面片；发丝（Strand）是细条几何。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HairKind {
    /// 发卡：渲染为带 alpha-to-coverage 的双面条带，使用各向异性高光。
    #[default]
    Card,
    /// 发丝：细条几何，同样走毛发管线，但保留更窄的高光与更强透射。
    Strand,
}

/// 毛发着色参数（独立前向毛发管线消费）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HairProfile {
    pub kind: HairKind,
    /// 主高光（R/TT 反射）强度。
    pub specular_strength: f32,
    /// 高光粗糙度（控制 Kajiya-Kay 指数，0 锐利、1 柔和）。
    pub roughness: f32,
    /// 透射 / 边缘光强度（背光发丝透亮感）。
    pub transmission: f32,
    /// 根梢压暗强度（0 = 不压暗；按 UV 的 v 做根梢渐变）。
    pub root_darkening: f32,
    /// `true` 表示 UV 的 v=0 是发根（否则 v=1 是发根）。
    pub root_at_v0: bool,
    /// 深度贴图（资产贴图表索引）：模拟发束层间深浅 / 自遮蔽。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_texture: Option<u32>,
    /// 发根贴图（资产贴图表索引）：按发根遮罩细化根梢压暗。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_texture: Option<u32>,
    /// 发束 ID 贴图（资产贴图表索引）：逐发束随机明暗变化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_texture: Option<u32>,
}

impl Default for HairProfile {
    fn default() -> Self {
        Self {
            kind: HairKind::Card,
            specular_strength: 0.65,
            roughness: 0.32,
            transmission: 0.22,
            root_darkening: 0.35,
            root_at_v0: true,
            depth_texture: None,
            root_texture: None,
            id_texture: None,
        }
    }
}

impl HairProfile {
    /// 发卡默认参数（Tifa / 常见 hair card 的显式标记入口）。
    pub fn card() -> Self {
        Self::default()
    }

    /// 发丝默认参数：更窄高光、更强透射。
    pub fn strand() -> Self {
        Self {
            kind: HairKind::Strand,
            specular_strength: 0.55,
            roughness: 0.22,
            transmission: 0.35,
            root_darkening: 0.3,
            root_at_v0: true,
            depth_texture: None,
            root_texture: None,
            id_texture: None,
        }
    }

    /// 收敛到合法范围，避免外部资产写入 NaN / 越界参数污染着色器。
    pub fn sanitized(self) -> Self {
        let fin = |v: f32, lo: f32, hi: f32, fallback: f32| -> f32 {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        Self {
            kind: self.kind,
            specular_strength: fin(self.specular_strength, 0.0, 4.0, 0.65),
            roughness: fin(self.roughness, 0.02, 1.0, 0.32),
            transmission: fin(self.transmission, 0.0, 2.0, 0.22),
            root_darkening: fin(self.root_darkening, 0.0, 1.0, 0.35),
            root_at_v0: self.root_at_v0,
            depth_texture: self.depth_texture,
            root_texture: self.root_texture,
            id_texture: self.id_texture,
        }
    }
}
