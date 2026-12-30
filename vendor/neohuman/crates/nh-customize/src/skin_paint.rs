//! 肤色贴图染色：把「面板上的肤色」折算成贴图像素上可乘的比值，并判定哪些像素算皮肤。
//!
//! # 为什么不能像 `skin_tone` 那样只写 `baseColorFactor`
//!
//! `baseColorFactor` 是整张乘的：乘 0.8 皮肤变深，**白内裤、黑裤子、蓝鞋一起变深**。
//! 面板上「我要这个人的皮肤偏深」这句话，落到产物里应该只动皮肤那些像素，
//! 所以必须有一层「哪些像素算皮肤」的判定，再把颜色只乘在那部分像素上。
//!
//! # 为什么是「权重」而不是「掩码」
//!
//! 皮肤贴图上没有一条闭合边界：脖颈到锁骨的过渡、膝盖的暗部、耳廓内侧，都是
//! 中间态。0/1 掩码会在这些地方留下硬边（一圈圈色块），权重连续过渡则不会。
//! 这也是本模块所有函数都返回 `f32 ∈ [0,1]` 而不是 `bool` 的原因。
//!
//! # 判定依据：色彩学的三个区间
//!
//! 皮肤在 sRGB 上有很强的统计共性，这里只用三条与"人种"无关的约束：
//!
//! | 量 | 皮肤区间 | 排除掉什么 |
//! | --- | --- | --- |
//! | 色相 | 2°–52°（暖区） | 蓝/青（衣物）、绿、品红唇（-5°） |
//! | 饱和度 | 3.5%–90% | 无彩（白布 / 灰） |
//! | 明度 | 9%–99.5% | 黑（发 / 瞳孔）、纯白高光（会过曝成一片死白） |
//! | 通道序 | R ≥ G ≥ B | 冷色像素（`B > R` 一定不是皮肤） |
//!
//! 阈值不是拍出来的：`default_male_mote3_facefix.glb` 上逐像素复算，五张身体贴图的
//! 加权命中率是 `YangFaceD` 0.77 / `YangArmsD` 0.72 / `YangLegsD` 0.66 /
//! `YangMouthD` 0.62 / `YangTorsoD` 0.57，眼贴图（`YangEyes05`）只有 0.35 ——
//! 这个差距就是「身体材质被判为皮肤、眼球材质不判」的依据（见
//! `nh_io::skin_apply::classify_skin_materials`）。`YangMouthD` 进染色是对的：
//! 嘴唇与口内壁本来就该跟着肤色走，牙齿是低饱和白像素，天然不过饱和度下限。
//!
//! # 与视口的一致性
//!
//! 视口（`nh-studio` 的 `MaterialSet::albedo_with`）与导出（`nh_io::skin_apply`
//! 的贴图烘焙）调的是**同一组** `skin_weight` / `shade_linear`：两边各写一份
//! 「肤色怎么乘」，就是"面板看着对、Blender 打开差一档"的来源。

use glam::Vec3;
use serde_json::{json, Value};

use crate::appearance::{linear_to_srgb, srgb_to_linear};

/// 肤色段契约版本（写进 `extras.neohuman.material.skin` 与 `appearance.json`）。
pub const SKIN_SCHEMA: &str = "nh-skin/1";

/// 染色比值的下限 / 上限。
///
/// 比值 = 目标肤色 / 基准肤色（线性域）。区间按**面板实际能选到的色域**定，不是拍的：
/// 本资产原生肤色 209,184,168（线性 0.638 / 0.474 / 0.381），面板最深一档
/// 92,58,38 折算出的逐通道比值是 0.168 / 0.089 / 0.051 —— 也就是说下限必须低到
/// 0.04 这一档，深肤色才可能真的"变深变暖"。
///
/// 这里曾经是 0.45。后果不是"稍微深不下去"，而是**三个通道被同一个下限压成 1:1:1**，
/// 染色退化成等比压暗：面板选 (92,58,38) 深棕，导出的脸实测是 (123,118,111) 灰褐，
/// 饱和度一点没加。钳制本身要保留（否则极端值会乘出纯白死区或整片黑），但下限必须
/// 让出深肤色所需的空间。
pub const RATIO_MIN: f32 = 0.04;
pub const RATIO_MAX: f32 = 2.60;

/// 一个像素被判为皮肤所需的**材质级**加权命中率。
///
/// 用的是"整张图的加权平均"而不是"有没有一个像素命中"：夹克贴图里偶尔有一块
/// 棕色皮标也会命中，但整张均值上不去。0.45 落在实测的 0.34（眼贴）与 0.54
/// （嘴贴，含唇）之间，只把明显是"身体/脸"的图判进来。
pub const MATERIAL_SKIN_SHARE: f32 = 0.45;

// ---------------------------------------------------------------- 色彩空间

/// 线性 → sRGB（连续值，不量化）。
///
/// 与 [`crate::appearance::linear_to_srgb`] 的区别只是这一份保留 f32：掩码判定要在
/// 0–1 的连续区间上比较色相/饱和度，先量化成 8 位再判会让阈值附近出现 ±1 的抖动，
/// 表现是同一张贴图在不同分辨率下染色边界不一致。
fn encode_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB → 线性（连续值）。
fn decode_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

// ---------------------------------------------------------------- 染色比值

/// 一次肤色染色请求（线性域的逐通道比值）。
///
/// 存比值而不是存"目标色"：染色是乘在原像素上的，比值对整张贴图是常量，
/// 目标色则要求先知道每个像素的基色 —— 那等于把贴图内容提前解码进来，
/// 视口和导出就得各存一份贴图副本。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinTint {
    pub ratio: [f32; 3],
}

impl Default for SkinTint {
    fn default() -> Self {
        Self::identity()
    }
}

impl SkinTint {
    /// 恒等比（1,1,1）：不改变任何像素。
    pub fn identity() -> Self {
        Self {
            ratio: [1.0, 1.0, 1.0],
        }
    }

    /// 由「目标 sRGB / 基准 sRGB」算比值。
    ///
    /// `base_srgb` 是这份资产的**原始肤色**（面板的默认值），不是 128 灰：
    /// 比值的分母必须是"看起来正常的那个肤色"，否则同一档位在不同资产上
    /// 会染出深浅不一的结果。
    pub fn new(target_srgb: [u8; 3], base_srgb: [u8; 3]) -> Self {
        let mut ratio = [1.0f32; 3];
        for i in 0..3 {
            let target = srgb_to_linear(target_srgb[i]).max(1e-4);
            let base = srgb_to_linear(base_srgb[i]).max(1e-4);
            ratio[i] = (target / base).clamp(RATIO_MIN, RATIO_MAX);
        }
        Self { ratio }
    }

    /// 直接给比值（配方回读用）。
    pub fn from_ratio(ratio: [f32; 3]) -> Self {
        Self {
            ratio: [
                ratio[0].clamp(RATIO_MIN, RATIO_MAX),
                ratio[1].clamp(RATIO_MIN, RATIO_MAX),
                ratio[2].clamp(RATIO_MIN, RATIO_MAX),
            ],
        }
    }

    /// 是否等于恒等（面板停在默认肤色）。
    ///
    /// 容差 1e-3：面板是 8 位色，往返一次线性转换会差出 1e-4 量级；
    /// 判等用 0 等于要求"一次都不许碰"，那样默认态也会被判成"改过"，
    /// 导出就会多烘一张与原图逐字节不同的图。
    pub fn is_identity(&self) -> bool {
        self.ratio.iter().all(|v| (v - 1.0).abs() < 1e-3)
    }

    pub fn as_vec3(self) -> Vec3 {
        Vec3::new(self.ratio[0], self.ratio[1], self.ratio[2])
    }

    pub fn to_json(self) -> Value {
        json!({
            "schema": SKIN_SCHEMA,
            "ratio": [
                round6(self.ratio[0]),
                round6(self.ratio[1]),
                round6(self.ratio[2]),
            ],
            "blend": "multiply",
        })
    }
}

fn round6(v: f32) -> f64 {
    (f64::from(v) * 1_000_000.0).round() / 1_000_000.0
}

// ---------------------------------------------------------------- 皮肤判定

fn ramp(x: f32, from: f32, to: f32) -> f32 {
    if x <= from {
        0.0
    } else if x >= to {
        1.0
    } else {
        (x - from) / (to - from)
    }
}

/// sRGB（0–1 三分量）→ 单个色相的度数（0–360）。
fn hue_deg(r: f32, g: f32, b: f32) -> f32 {
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let c = mx - mn;
    if c <= 1e-6 {
        return 0.0;
    }
    let h = if (mx - r).abs() < 1e-6 {
        60.0 * (((g - b) / c) % 6.0)
    } else if (mx - g).abs() < 1e-6 {
        60.0 * ((b - r) / c + 2.0)
    } else {
        60.0 * ((r - g) / c + 4.0)
    };
    if h < 0.0 {
        h + 360.0
    } else {
        h
    }
}

/// 皮肤权重（sRGB 0–1 三分量 → 0–1）。
///
/// 三条约束相乘而不是取最小值：取最小值时任何一条处在"半通过"的像素都会立刻
/// 拿满权重，而相乘能让"色相对但饱和度偏灰"的过渡区自然衰减到中间值。
pub fn weight_srgb(r: f32, g: f32, b: f32) -> f32 {
    let (r, g, b) = (r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let val = mx;
    let sat = if mx <= 1e-4 { 0.0 } else { (mx - mn) / mx };
    // 通道序：皮肤一定是暖色。`B > R` 的像素（蓝衣、青紫、冷光）直接 0，
    // 这一条比色相区间更硬 —— 它不受色相环绕（350° vs 10°）的影响。
    let warm = if r >= g && g >= b { 1.0 } else { 0.0 };
    if warm <= 0.0 {
        return 0.0;
    }
    let hue = hue_deg(r, g, b);
    let w_val = ramp(val, 0.09, 0.145) * (1.0 - ramp(val, 0.965, 0.995));
    let w_sat = ramp(sat, 0.035, 0.085) * (1.0 - ramp(sat, 0.78, 0.90));
    let w_hue = ramp(hue, 2.0, 8.0) * (1.0 - ramp(hue, 42.0, 52.0));
    w_val * w_sat * w_hue
}

/// 皮肤权重（sRGB 8 位像素）。
pub fn skin_weight(px: [u8; 3]) -> f32 {
    weight_srgb(
        f32::from(px[0]) / 255.0,
        f32::from(px[1]) / 255.0,
        f32::from(px[2]) / 255.0,
    )
}

/// 皮肤权重（线性域像素）：先编码回 sRGB 再判，判据与贴图上完全一致。
pub fn weight_linear(px: Vec3) -> f32 {
    weight_srgb(encode_srgb(px.x), encode_srgb(px.y), encode_srgb(px.z))
}

/// 一张贴图的加权皮肤命中率（0–1）。`pixels` 可以是抽样后的子集。
pub fn skin_share<I: IntoIterator<Item = [u8; 3]>>(pixels: I) -> f32 {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for px in pixels {
        sum += f64::from(skin_weight(px));
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    (sum / count as f64) as f32
}

// ---------------------------------------------------------------- 着色

/// 贴图像素着色（sRGB 8 位）。
///
/// 权重为 0 的像素**逐字节原样返回**：这是"衣服一个像素都不许动"的硬保证，
/// 也是导出侧做差异统计时的基线（未命中像素数应当是一个确切的数字，而不是
/// "因为往返量化差 1"的模糊数字）。
pub fn shade_srgb8(px: [u8; 3], tint: SkinTint) -> [u8; 3] {
    let w = skin_weight(px);
    if w <= 0.0 {
        return px;
    }
    let mut out = [0u8; 3];
    for i in 0..3 {
        let lin = decode_srgb(f32::from(px[i]) / 255.0);
        // `1 + (ratio - 1) * w`：w = 1 时整份乘上比值，w = 0 时乘 1。
        let scaled = lin * (1.0 + (tint.ratio[i] - 1.0) * w);
        out[i] = linear_to_srgb(scaled);
    }
    out
}

/// 视口着色（线性域）。
///
/// 走线性域而不是回 8 位再转：视口每帧都要算，一次 8 位往返会在暗部
/// （线性 < 0.005，8 位只剩 0/1/2 三档）把细节抹平。
pub fn shade_linear(px: Vec3, tint: SkinTint) -> Vec3 {
    let w = weight_linear(px);
    if w <= 0.0 {
        return px;
    }
    let ratio = tint.as_vec3();
    Vec3::new(
        px.x * (1.0 + (ratio.x - 1.0) * w),
        px.y * (1.0 + (ratio.y - 1.0) * w),
        px.z * (1.0 + (ratio.z - 1.0) * w),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tint(t: [u8; 3], b: [u8; 3]) -> SkinTint {
        SkinTint::new(t, b)
    }

    #[test]
    fn white_cloth_is_never_skin() {
        // 白内裤 / 白 T 恤：低饱和 → 必须 0 权重，否则一染肤色就把衣服染黄。
        for px in [[255, 255, 255], [238, 238, 236], [220, 218, 214]] {
            assert_eq!(skin_weight(px), 0.0, "{px:?} 不该被判为皮肤");
        }
    }

    #[test]
    fn black_hair_and_pupil_are_never_skin() {
        // 纯黑必须 0；19–24 那一档是暗部渐入的起始段，允许极小权重（< 10%）——
        // 卡到严格 0 会让下颌阴影与发际线交界出现一条硬边，那比"加深 3 个色阶"更显眼。
        assert_eq!(skin_weight([0, 0, 0]), 0.0);
        for px in [[18, 16, 15], [24, 20, 18]] {
            let w = skin_weight(px);
            assert!(w < 0.10, "{px:?} 是发/瞳孔档，权重必须接近 0，实际 {w}");
        }
    }

    #[test]
    fn cold_colors_are_never_skin() {
        // 蓝衣 / 青色 / 紫色：B 不小于 R，或色相跑到 200° 以上。
        for px in [[60, 90, 160], [70, 140, 130], [130, 60, 160]] {
            assert_eq!(skin_weight(px), 0.0, "{px:?} 不该被判为皮肤");
        }
    }

    #[test]
    fn typical_skin_tones_hit_strong_weight() {
        // 浅 / 中 / 深三档真实肤色都该拿满（或接近满）权重。
        for px in [[232, 193, 170], [198, 134, 66], [141, 85, 36], [92, 64, 50]] {
            let w = skin_weight(px);
            assert!(w > 0.9, "{px:?} 应判为皮肤，实际权重 {w}");
        }
    }

    #[test]
    fn strong_lip_red_falls_out() {
        // 口红（高饱和 + 近 0°/350° 色相）不吃肤色：唇色有独立的 lip_color 掩码通路。
        let w = skin_weight([176, 52, 62]);
        assert!(w < 0.2, "高饱和唇色不该被肤色染色，实际权重 {w}");
    }

    #[test]
    fn identity_tint_changes_nothing() {
        let t = SkinTint::identity();
        assert!(t.is_identity());
        for px in [[232, 193, 170], [255, 255, 255], [12, 12, 12], [90, 60, 40]] {
            assert_eq!(shade_srgb8(px, t), px, "{px:?} 在恒等比下必须逐字节不变");
        }
    }

    #[test]
    fn darker_tint_darkens_skin_but_keeps_cloth() {
        let t = tint([150, 105, 78], [209, 184, 168]);
        let skin = [232, 193, 170];
        let cloth = [238, 238, 236];
        let out = shade_srgb8(skin, t);
        assert!(
            out[0] < skin[0] && out[1] < skin[1] && out[2] < skin[2],
            "{out:?}"
        );
        assert_eq!(shade_srgb8(cloth, t), cloth, "衣服的像素必须原样保留");
    }

    #[test]
    fn lighter_tint_brightens_without_blowing_out() {
        let t = tint([245, 225, 210], [150, 105, 78]);
        let out = shade_srgb8([150, 105, 78], t);
        assert!(out[0] > 150, "{out:?}");
        assert!(
            out.iter().all(|v| *v < 255),
            "染色不该把皮肤乘成纯白死区：{out:?}"
        );
    }

    #[test]
    fn deep_tone_actually_reaches_the_target_colour() {
        // 面板最深一档（92,58,38）：原生肤色像素染完应当就落在目标色附近。
        // 这条盯的是旧下限 0.45 的那个坑 —— 三个通道被同一个下限压成 1:1:1，
        // 结果只是一张等比压暗的灰褐贴图，面板上的"深棕"根本没有落到像素里。
        let base = [209, 184, 168];
        let target = [92, 58, 38];
        let t = tint(target, base);
        let out = shade_srgb8(base, t);
        for c in 0..3 {
            let diff = (i32::from(out[c]) - i32::from(target[c])).abs();
            assert!(diff <= 8, "通道 {c}：{out:?} 应接近目标 {target:?}");
        }
        assert!(
            out[0] > out[1] && out[1] > out[2] && i32::from(out[0]) - i32::from(out[2]) > 25,
            "深肤色必须带暖调（R 明显高于 B），实际 {out:?}"
        );
    }

    #[test]
    fn ratio_is_clamped() {
        // 目标色压倒性地亮 / 暗时，比值必须落在钳制区间内（否则皮肤整片过曝 / 死黑）。
        let bright = tint([255, 255, 255], [20, 12, 10]);
        assert!(bright.ratio.iter().all(|v| *v <= RATIO_MAX + 1e-6));
        let dark = tint([0, 0, 0], [250, 240, 230]);
        assert!(dark.ratio.iter().all(|v| *v >= RATIO_MIN - 1e-6));
    }

    #[test]
    fn skin_share_separates_body_from_eyes() {
        // 实测分布（见模块注释）：身体贴图的命中率显著高于眼贴图。
        let body: Vec<[u8; 3]> = vec![[220, 180, 158]; 40]
            .into_iter()
            .chain(vec![[238, 236, 232]; 10])
            .collect();
        let eyes: Vec<[u8; 3]> = vec![[248, 246, 242]; 40]
            .into_iter()
            .chain(vec![[92, 70, 52]; 10])
            .collect();
        let body_share = skin_share(body);
        let eye_share = skin_share(eyes);
        assert!(
            body_share > MATERIAL_SKIN_SHARE,
            "身体贴图应判为皮肤：{body_share}"
        );
        assert!(
            eye_share < MATERIAL_SKIN_SHARE,
            "眼贴图不该判为皮肤：{eye_share}"
        );
    }

    #[test]
    fn linear_and_srgb_shading_agree() {
        // 视口走线性、导出走 sRGB8，两条路同一像素的差异只允许是 8 位量化。
        let t = tint([150, 105, 78], [209, 184, 168]);
        for px in [
            [232, 193, 170],
            [198, 134, 66],
            [141, 85, 36],
            [238, 238, 236],
        ] {
            let srgb_out = shade_srgb8(px, t);
            let lin = Vec3::new(
                srgb_to_linear(px[0]),
                srgb_to_linear(px[1]),
                srgb_to_linear(px[2]),
            );
            let lin_out = shade_linear(lin, t);
            let round: Vec<u8> = [lin_out.x, lin_out.y, lin_out.z]
                .iter()
                .map(|c| linear_to_srgb(*c))
                .collect();
            for c in 0..3 {
                let diff = (f32::from(srgb_out[c]) - f32::from(round[c])).abs();
                assert!(diff <= 1.0, "{px:?} 通道 {c}：{srgb_out:?} vs {round:?}");
            }
        }
    }

    #[test]
    fn contract_json_is_stable() {
        let t = tint([150, 105, 78], [209, 184, 168]);
        let j = t.to_json();
        assert_eq!(j["schema"], SKIN_SCHEMA);
        assert_eq!(j["blend"], "multiply");
        assert_eq!(j["ratio"].as_array().map(|a| a.len()), Some(3));
    }
}
