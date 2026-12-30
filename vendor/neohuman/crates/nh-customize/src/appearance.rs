//! 外观层（非几何）：瞳色色板 + 自由调色。
//!
//! 需求（`需求.txt` 三.1、决策三）：瞳色 **色板枚举 ≥200 + 自由调色，不做逐色贴图**。
//! 这一层只产出「最终颜色 + 可追溯的色板来源」，着色由宿主按参数化颜色处理——
//! 不给每档颜色做贴图，避免 200+ 张贴图与随之而来的合批灾难。
//!
//! 设计取舍：
//!
//! - **色板是程序化生成的固定表**：14 个色族 × 16 个明度档 = 224 档，`id` 由
//!   `族名_档位` 组成、顺序固定，因此 `id` 可稳定进配方 / 契约 / 脸码，跨版本可引用。
//!   不在代码里写 224 行常量：族基色 + 档位公式本身就是单一事实源，改一处即全族重算。
//! - **自由调色与色板同构**：`EyeColorSpec::Custom` 解析 `#RRGGBB` / `#RGB`，解析后
//!   仍会回查最近色板档（`nearest_swatch`），宿主可据此做「相近风格」提示或降级到贴图。
//! - **sRGB 与线性各给一份**：配方与契约写 sRGB（人读），渲染取线性（引擎用）；
//!   转换按 IEC 61966-2-1 分段函数，端点 0→0、1→1，不做 gamma 近似。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 外观层契约的 schema 标识。写在 `extras.neohuman.appearance.schema` 里，
/// 宿主据此决定是否按本版本的字段解读（瞳色语义变化必须升版本，不得静默改字段含义）。
pub const APPEARANCE_SCHEMA: &str = "nh-appearance/1";

/// 色板版本。改动族定义 / 档位数 / 生成公式即需升版——`id` 的语义随版本变化。
pub const EYE_PALETTE_VERSION: u32 = 1;

/// 每个色族的档位数。族数 × 档位数 = 色板总档位（需求要求 ≥200）。
pub const EYE_STEPS_PER_FAMILY: usize = 16;

/// 一个色族：`slug` 进 id（须小写、稳定、不随中文名改），`hue` 为基准色相（度），
/// `sat` 为基准饱和度，`name` 为中文名（只用于展示，改它不影响 id）。
struct Family {
    slug: &'static str,
    name: &'static str,
    hue: f32,
    sat: f32,
}

/// 14 个色族：从暖棕到冷灰，覆盖人类与幻想瞳色的常见区间。
///
/// 顺序即 id 的字典序分块顺序，改动会改变 `id` 集合 → 必须升 [`EYE_PALETTE_VERSION`]。
const FAMILIES: [Family; 14] = [
    Family {
        slug: "amber",
        name: "琥珀",
        hue: 38.0,
        sat: 0.72,
    },
    Family {
        slug: "honey",
        name: "蜜棕",
        hue: 30.0,
        sat: 0.55,
    },
    Family {
        slug: "chestnut",
        name: "栗棕",
        hue: 20.0,
        sat: 0.62,
    },
    Family {
        slug: "hazel",
        name: "榛绿",
        hue: 52.0,
        sat: 0.44,
    },
    Family {
        slug: "olive",
        name: "橄榄",
        hue: 74.0,
        sat: 0.40,
    },
    Family {
        slug: "moss",
        name: "苔绿",
        hue: 96.0,
        sat: 0.38,
    },
    Family {
        slug: "emerald",
        name: "翡翠",
        hue: 146.0,
        sat: 0.62,
    },
    Family {
        slug: "teal",
        name: "青碧",
        hue: 176.0,
        sat: 0.55,
    },
    Family {
        slug: "azure",
        name: "湖蓝",
        hue: 202.0,
        sat: 0.60,
    },
    Family {
        slug: "cobalt",
        name: "钴蓝",
        hue: 222.0,
        sat: 0.72,
    },
    Family {
        slug: "indigo",
        name: "靛青",
        hue: 246.0,
        sat: 0.60,
    },
    Family {
        slug: "violet",
        name: "紫罗兰",
        hue: 276.0,
        sat: 0.50,
    },
    Family {
        slug: "graphite",
        name: "石墨",
        hue: 210.0,
        sat: 0.07,
    },
    Family {
        slug: "onyx",
        name: "墨黑",
        hue: 220.0,
        sat: 0.12,
    },
];

/// 色板中的一档：`id` 稳定可引用，`srgb` 为 8 位通道值。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EyeSwatch {
    /// 稳定标识，形如 `amber_03`（族 01..16 由浅到深）。
    pub id: String,
    /// 展示名，形如 `琥珀 03`。
    pub name: String,
    /// 所属色族 slug。
    pub family: String,
    /// 档位（1-based，1 最浅）。
    pub step: u8,
    /// sRGB 8 位通道。
    pub srgb: [u8; 3],
}

impl EyeSwatch {
    /// 线性空间颜色（0..1），供引擎直接喂材质。
    pub fn linear(&self) -> [f32; 3] {
        [
            srgb_to_linear(self.srgb[0]),
            srgb_to_linear(self.srgb[1]),
            srgb_to_linear(self.srgb[2]),
        ]
    }

    /// `#RRGGBB` 形式（小写），便于写配方与贴给美术。
    pub fn hex(&self) -> String {
        format!(
            "#{:02x}{:02x}{:02x}",
            self.srgb[0], self.srgb[1], self.srgb[2]
        )
    }
}

/// 瞳色来源：色板枚举或自由调色。
///
/// 序列化为带标签对象 `{"kind":"swatch","value":"amber_03"}` /
/// `{"kind":"custom","value":"#3a7bd5"}`：两种写法底层都是字符串，
/// 若用 untagged 会退化成「永远是第一个变体」，反而丢信息。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum EyeColorSpec {
    /// 色板 id（大小写、连字符/下划线不敏感）。
    Swatch(String),
    /// 自由调色（`#RRGGBB` 字符串）。
    Custom(String),
}

/// 解析后的瞳色：既有最终颜色，也留下「它从哪来」的凭据。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResolvedEyeColor {
    /// 配方里的原始写法。
    pub input: String,
    /// 命中色板时的 id。
    pub swatch_id: Option<String>,
    /// 命中色板时的展示名。
    pub swatch_name: Option<String>,
    /// 是否为自由调色。
    pub custom: bool,
    /// 最终 sRGB。
    pub srgb: [u8; 3],
    /// 最终线性色。
    pub linear: [f32; 3],
    /// 自由调色时回查到的最近色板档（枚举时等于自身）。
    pub nearest_swatch: Option<String>,
}

/// 瞳色解析错误。全部携带「能怎么修」的信息，避免上位只报「解析失败」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EyeColorError {
    /// 空串。
    Empty,
    /// 颜色写法不合法（非 `#RGB` / `#RRGGBB` / 色板 id）。
    BadHex { got: String },
    /// 色板里没有这个 id。
    UnknownSwatch { got: String, count: usize },
}

impl std::fmt::Display for EyeColorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "瞳色为空"),
            Self::BadHex { got } => write!(
                f,
                "瞳色 `{got}` 既不是色板 id 也不是合法颜色（自由调色请写 #RRGGBB 或 #RGB）"
            ),
            Self::UnknownSwatch { got, count } => write!(
                f,
                "色板里没有 `{got}`（内置 {count} 档，`nh palette` 可列全部 id）"
            ),
        }
    }
}

impl std::error::Error for EyeColorError {}

/// 程序化色板。构造是纯计算（224 档），调用方可按需生成，无需全局单例。
#[derive(Clone, Debug, Default)]
pub struct EyePalette {
    swatches: Vec<EyeSwatch>,
}

impl EyePalette {
    /// 内置色板：14 族 × 16 档 = 224 档。
    pub fn builtin() -> Self {
        let mut swatches = Vec::with_capacity(FAMILIES.len() * EYE_STEPS_PER_FAMILY);
        for fam in FAMILIES.iter() {
            for step in 0..EYE_STEPS_PER_FAMILY {
                // t: 0（最浅）→ 1（最深）
                let t = step as f32 / (EYE_STEPS_PER_FAMILY - 1) as f32;
                // 明度线性下降；饱和随深度上升（浅色更接近灰白，深色更浓）。
                let v = lerp(0.94, 0.12, t);
                let s = (fam.sat * lerp(0.30, 1.00, t)).clamp(0.0, 1.0);
                // 色相在族内轻微摆动 ±4°，避免整族看起来像同一颜色的明度条。
                let h = fam.hue + lerp(-4.0, 4.0, t);
                let srgb = hsv_to_srgb(h, s, v);
                let n = step + 1;
                swatches.push(EyeSwatch {
                    id: format!("{}_{:02}", fam.slug, n),
                    name: format!("{} {:02}", fam.name, n),
                    family: fam.slug.to_string(),
                    step: n as u8,
                    srgb,
                });
            }
        }
        Self { swatches }
    }

    /// 全部档位（顺序固定：族序 × 档位序）。
    pub fn swatches(&self) -> &[EyeSwatch] {
        &self.swatches
    }

    /// 档位总数。
    pub fn len(&self) -> usize {
        self.swatches.len()
    }

    /// 是否为空（永远 false，仅为 clippy 的 `len_without_is_empty`）。
    pub fn is_empty(&self) -> bool {
        self.swatches.is_empty()
    }

    /// 按 id 取档（大小写、连字符/下划线不敏感）。
    pub fn get(&self, id: &str) -> Option<&EyeSwatch> {
        let key = normalize_id(id);
        self.swatches.iter().find(|s| s.id == key)
    }

    /// 色族列表（slug，按定义顺序去重）。
    pub fn families(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for s in &self.swatches {
            if !out.contains(&s.family.as_str()) {
                out.push(s.family.as_str());
            }
        }
        out
    }

    /// 色族中文名，按定义顺序。
    pub fn family_names(&self) -> Vec<&'static str> {
        FAMILIES.iter().map(|f| f.name).collect()
    }

    /// 精确匹配 sRGB。
    pub fn find_srgb(&self, srgb: [u8; 3]) -> Option<&EyeSwatch> {
        self.swatches.iter().find(|s| s.srgb == srgb)
    }

    /// 最近档位。距离用亮度加权 RGB 欧氏距离（0.30 / 0.59 / 0.11）——
    /// 比等权更贴近人眼对绿色敏感、对蓝色迟钝的观感，计算量可忽略。
    pub fn nearest(&self, srgb: [u8; 3]) -> &EyeSwatch {
        let mut best = &self.swatches[0];
        let mut best_d = f32::INFINITY;
        for s in &self.swatches {
            let d = weighted_dist2(s.srgb, srgb);
            if d < best_d {
                best_d = d;
                best = s;
            }
        }
        best
    }
}

/// 解析瞳色写法：先按色板 id 查，再按 `#RGB` / `#RRGGBB` 解析为自由色。
pub fn resolve_eye_color(
    input: &str,
    palette: &EyePalette,
) -> Result<ResolvedEyeColor, EyeColorError> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(EyeColorError::Empty);
    }
    if let Some(sw) = palette.get(raw) {
        return Ok(ResolvedEyeColor {
            input: raw.to_string(),
            swatch_id: Some(sw.id.clone()),
            swatch_name: Some(sw.name.clone()),
            custom: false,
            srgb: sw.srgb,
            linear: sw.linear(),
            nearest_swatch: Some(sw.id.clone()),
        });
    }
    if raw.starts_with('#') {
        let srgb = parse_hex(raw).ok_or_else(|| EyeColorError::BadHex {
            got: raw.to_string(),
        })?;
        let near = palette.nearest(srgb);
        return Ok(ResolvedEyeColor {
            input: raw.to_string(),
            swatch_id: None,
            swatch_name: None,
            custom: true,
            srgb,
            linear: [
                srgb_to_linear(srgb[0]),
                srgb_to_linear(srgb[1]),
                srgb_to_linear(srgb[2]),
            ],
            nearest_swatch: Some(near.id.clone()),
        });
    }
    Err(EyeColorError::UnknownSwatch {
        got: raw.to_string(),
        count: palette.len(),
    })
}

/// sRGB 8 位 → 线性（IEC 61966-2-1）。
pub fn srgb_to_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// 线性 → sRGB 8 位（往返用，量化到最近整数）。
pub fn linear_to_srgb(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// id 归一：小写、`-`/空格 → `_`，连续 `_` 折叠。
fn normalize_id(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_us = false;
    for ch in s.trim().to_ascii_lowercase().chars() {
        let c = if ch == '-' || ch == ' ' { '_' } else { ch };
        if c == '_' {
            if last_us {
                continue;
            }
            last_us = true;
        } else {
            last_us = false;
        }
        out.push(c);
    }
    out
}

/// 外观层契约的**公共外壳**（不含 `eye_color` / `detail` 这两个可选子节点）。
///
/// 为什么集中到 `nh-customize`：这段外壳原先只长在 `nh-cli::emit` 里，插件侧
/// （`nh-plugin`）要把细节层写回一个「还没有 `appearance` 段」的资产时只能再抄一遍。
/// 两处手抄的后果不是编译错误，而是体检第 10 段判 `APPEARANCE_SCHEMA` 时才暴露——
/// 一旦哪天色板族数、档位、`id_format` 措辞漂移，抄的那一份就会悄悄和真实色板脱节。
///
/// 因此：**任何需要「造一份合法外观段」的调用方都调这里**，`eye_color` / `detail`
/// 由调用方按需叠加（有没有这个键，是宿主判断要不要混算该层的唯一判据）。
pub fn base_section() -> Value {
    let palette = EyePalette::builtin();
    json!({
        "schema": APPEARANCE_SCHEMA,
        "eye_palette": {
            "version": EYE_PALETTE_VERSION,
            "count": palette.len(),
            "steps_per_family": EYE_STEPS_PER_FAMILY,
            "family_count": palette.families().len(),
            "id_format": "<族名>_<01..16>（01 最浅）",
            "families": palette
                .families()
                .iter()
                .zip(palette.family_names())
                .map(|(slug, name)| json!({ "slug": slug, "name": name }))
                .collect::<Vec<_>>(),
        },
        "custom_color_allowed": true,
        "color_space": {
            "recipe": "srgb8",
            "render": "linear",
            "note": "配方/契约写 8 位 sRGB 便于人读；linear 字段供引擎直接喂材质，转换按 IEC 61966-2-1",
        },
        "note": "瞳色走「色板枚举 + 自由调色」两条路，均以参数化颜色下发，不做逐色贴图（需求决策三）",
    })
}

/// `#RGB` / `#RRGGBB`（大小写均可）→ sRGB。
pub(crate) fn parse_hex(raw: &str) -> Option<[u8; 3]> {
    let body = raw.trim_start_matches('#');
    let chars: Vec<char> = body.chars().collect();
    match chars.len() {
        3 => {
            let mut out = [0u8; 3];
            for (i, c) in chars.iter().enumerate() {
                let v = c.to_digit(16)? as u8;
                out[i] = v * 17; // 0xF → 0xFF，保持与原意成比例
            }
            Some(out)
        }
        6 => {
            let mut out = [0u8; 3];
            for i in 0..3 {
                let hi = chars[i * 2].to_digit(16)? as u8;
                let lo = chars[i * 2 + 1].to_digit(16)? as u8;
                out[i] = hi * 16 + lo;
            }
            Some(out)
        }
        _ => None,
    }
}

fn weighted_dist2(a: [u8; 3], b: [u8; 3]) -> f32 {
    let dr = f32::from(a[0]) - f32::from(b[0]);
    let dg = f32::from(a[1]) - f32::from(b[1]);
    let db = f32::from(a[2]) - f32::from(b[2]);
    0.30 * dr * dr + 0.59 * dg * dg + 0.11 * db * db
}

/// HSV（h: 度，s/v: 0..1）→ sRGB 8 位。
fn hsv_to_srgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to8 = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to8(r), to8(g), to8(b)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> EyePalette {
        EyePalette::builtin()
    }

    #[test]
    fn palette_meets_two_hundred_requirement() {
        let p = palette();
        assert_eq!(p.len(), FAMILIES.len() * EYE_STEPS_PER_FAMILY);
        assert!(p.len() >= 200, "需求要求 ≥200 档，实得 {}", p.len());
        assert_eq!(p.families().len(), FAMILIES.len());
    }

    #[test]
    fn ids_and_names_are_unique_and_stable_shape() {
        let p = palette();
        let mut ids: Vec<&str> = p.swatches().iter().map(|s| s.id.as_str()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "色板 id 必须唯一");

        let mut names: Vec<&str> = p.swatches().iter().map(|s| s.name.as_str()).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "色板展示名必须唯一");

        // 每族 16 档，档位从浅到深：明度单调不增。
        for fam in p.families() {
            let steps: Vec<&EyeSwatch> = p.swatches().iter().filter(|s| s.family == fam).collect();
            assert_eq!(steps.len(), EYE_STEPS_PER_FAMILY);
            for w in steps.windows(2) {
                let prev = luma(w[0].srgb);
                let next = luma(w[1].srgb);
                assert!(
                    next <= prev + 1.0,
                    "{fam} 档位明度必须由浅到深：{prev} → {next}"
                );
            }
        }
    }

    #[test]
    fn swatch_lookup_is_forgiving_on_case_and_separator() {
        let p = palette();
        for probe in ["amber_03", "AMBER_03", "Amber-03", " amber 03 "] {
            let hit = p
                .get(probe)
                .unwrap_or_else(|| panic!("{probe} 应命中 amber_03"));
            assert_eq!(hit.id, "amber_03");
        }
        assert!(p.get("amber_17").is_none(), "档位越界不应命中");
        assert!(p.get("nope_01").is_none());
    }

    #[test]
    fn swatch_resolve_carries_source() {
        let p = palette();
        let r = resolve_eye_color("cobalt_12", &p).unwrap();
        assert!(!r.custom);
        assert_eq!(r.swatch_id.as_deref(), Some("cobalt_12"));
        assert_eq!(r.nearest_swatch.as_deref(), Some("cobalt_12"));
        assert!(r.swatch_name.is_some());
        assert_eq!(r.linear, p.get("cobalt_12").unwrap().linear());
    }

    #[test]
    fn custom_hex_resolves_and_reports_nearest_swatch() {
        let p = palette();
        let r = resolve_eye_color("#3A7BD5", &p).unwrap();
        assert!(r.custom, "自由调色必须标记 custom");
        assert!(r.swatch_id.is_none());
        assert_eq!(r.srgb, [0x3A, 0x7B, 0xD5]);
        // 蓝色系应落到 azure / cobalt / indigo 三族之一
        let near = r.nearest_swatch.clone().unwrap();
        let fam = near.split('_').next().unwrap();
        assert!(
            ["azure", "cobalt", "indigo", "graphite"].contains(&fam),
            "蓝色应回查蓝色系，实得 {near}"
        );

        // 短写法 #RGB 与长写法等价
        let short = resolve_eye_color("#3AD", &p).unwrap();
        assert_eq!(short.srgb, [0x33, 0xAA, 0xDD]);
    }

    #[test]
    fn bad_inputs_are_rejected_with_actionable_errors() {
        let p = palette();
        assert_eq!(resolve_eye_color("  ", &p), Err(EyeColorError::Empty));
        assert!(matches!(
            resolve_eye_color("#12345", &p),
            Err(EyeColorError::BadHex { .. })
        ));
        assert!(matches!(
            resolve_eye_color("#GGGGGG", &p),
            Err(EyeColorError::BadHex { .. })
        ));
        match resolve_eye_color("crimson_01", &p) {
            Err(EyeColorError::UnknownSwatch { count, .. }) => assert_eq!(count, p.len()),
            other => panic!("应报未知色板，实得 {other:?}"),
        }
        // 报错文案要能让上位照着修
        let msg = resolve_eye_color("crimson_01", &p).unwrap_err().to_string();
        assert!(msg.contains("nh palette"), "错误需指出列色板的命令：{msg}");
    }

    #[test]
    fn srgb_linear_round_trip_is_exact_after_quantization() {
        for v in 0u8..=255 {
            let back = linear_to_srgb(srgb_to_linear(v));
            assert_eq!(back, v, "sRGB {v} 往返失真为 {back}");
        }
        assert!((srgb_to_linear(0) - 0.0).abs() < 1e-9);
        assert!((srgb_to_linear(255) - 1.0).abs() < 1e-6);
        // 线性值必须单调
        let mut prev = -1.0;
        for v in 0u8..=255 {
            let cur = srgb_to_linear(v);
            assert!(cur > prev);
            prev = cur;
        }
    }

    #[test]
    fn nearest_is_exact_hit_on_palette_color() {
        let p = palette();
        for sw in p.swatches() {
            assert_eq!(p.nearest(sw.srgb).id, sw.id);
            assert_eq!(
                p.find_srgb(sw.srgb).map(|s| s.id.as_str()),
                Some(sw.id.as_str())
            );
        }
    }

    #[test]
    fn hex_formatter_round_trips_through_parser() {
        let p = palette();
        for sw in [p.get("emerald_05").unwrap(), p.get("onyx_16").unwrap()] {
            let hex = sw.hex();
            let parsed = parse_hex(&hex).expect("自身 hex 必可解析");
            assert_eq!(parsed, sw.srgb);
            assert_eq!(hex.len(), 7);
            assert!(hex.starts_with('#'));
        }
    }

    #[test]
    fn palette_generation_is_deterministic() {
        let a = palette();
        let b = palette();
        assert_eq!(a.swatches(), b.swatches(), "同版本色板必须逐字段一致");
        assert_eq!(EYE_PALETTE_VERSION, 1);
    }

    fn luma(srgb: [u8; 3]) -> f32 {
        0.2126 * f32::from(srgb[0]) + 0.7152 * f32::from(srgb[1]) + 0.0722 * f32::from(srgb[2])
    }
}
