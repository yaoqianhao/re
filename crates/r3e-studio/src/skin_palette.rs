//! 肤色调色板：10 族 × 9 档 = 90 个程序化肤色档位（男女基座通用）。
//!
//! 每族给出「最浅 / 最深」两个 sRGB 锚点，档位在**线性空间**里插值得到（与肤色
//! 染色同一空间，明度变化更均匀，不会在中段发灰）。选档位只是把 sRGB 写进
//! `recipe.skin.srgb`，实时预览 / 烘焙走同一条肤色通路；自由取色仍走 hex 与
//! 调色器。

use nh_customize::{linear_to_srgb, srgb_to_linear};

/// 每族档位数（01 最浅 → 09 最深）。
pub const SKIN_STEPS_PER_FAMILY: usize = 9;

/// 一个肤色档位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkinSwatch {
    pub id: String,
    pub name: String,
    pub family: &'static str,
    pub step: u8,
    pub srgb: [u8; 3],
}

struct Family {
    slug: &'static str,
    name: &'static str,
    light: [u8; 3],
    deep: [u8; 3],
}

/// 色族定义：覆盖冷/中性/暖底与浅到深全部常见肤色。
const FAMILIES: [Family; 10] = [
    Family {
        slug: "porcelain",
        name: "瓷白",
        light: [248, 237, 228],
        deep: [199, 167, 149],
    },
    Family {
        slug: "ivory",
        name: "象牙",
        light: [245, 228, 211],
        deep: [187, 154, 128],
    },
    Family {
        slug: "peach",
        name: "蜜桃",
        light: [247, 220, 200],
        deep: [192, 144, 112],
    },
    Family {
        slug: "natural",
        name: "自然",
        light: [237, 214, 195],
        deep: [168, 122, 93],
    },
    Family {
        slug: "honey",
        name: "暖金",
        light: [237, 207, 159],
        deep: [165, 117, 74],
    },
    Family {
        slug: "wheat",
        name: "小麦",
        light: [226, 192, 148],
        deep: [141, 96, 60],
    },
    Family {
        slug: "olive",
        name: "橄榄",
        light: [216, 195, 156],
        deep: [126, 104, 72],
    },
    Family {
        slug: "bronze",
        name: "古铜",
        light: [217, 173, 132],
        deep: [125, 79, 50],
    },
    Family {
        slug: "russet",
        name: "红褐",
        light: [217, 166, 141],
        deep: [110, 59, 44],
    },
    Family {
        slug: "ebony",
        name: "乌木",
        light: [201, 164, 137],
        deep: [61, 38, 27],
    },
];

/// 程序化色板。构造是纯计算（90 档），面板可每次按需取用。
#[derive(Clone, Debug, Default)]
pub struct SkinPalette {
    swatches: Vec<SkinSwatch>,
}

impl SkinPalette {
    /// 内置色板：10 族 × 9 档 = 90 档。
    pub fn builtin() -> Self {
        let mut swatches = Vec::with_capacity(FAMILIES.len() * SKIN_STEPS_PER_FAMILY);
        for family in &FAMILIES {
            for step in 0..SKIN_STEPS_PER_FAMILY {
                // t: 0（最浅）→ 1（最深）
                let t = step as f32 / (SKIN_STEPS_PER_FAMILY - 1) as f32;
                let srgb = lerp_srgb(family.light, family.deep, t);
                let number = step + 1;
                swatches.push(SkinSwatch {
                    id: format!("{}_{:02}", family.slug, number),
                    name: format!("{} {:02}", family.name, number),
                    family: family.slug,
                    step: number as u8,
                    srgb,
                });
            }
        }
        Self { swatches }
    }

    pub fn swatches(&self) -> &[SkinSwatch] {
        &self.swatches
    }

    pub fn len(&self) -> usize {
        self.swatches.len()
    }

    /// 色族列表（slug，按定义顺序）。
    pub fn families(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for swatch in &self.swatches {
            if !out.contains(&swatch.family) {
                out.push(swatch.family);
            }
        }
        out
    }

    /// 色族中文名，按定义顺序。
    pub fn family_names(&self) -> Vec<&'static str> {
        FAMILIES.iter().map(|family| family.name).collect()
    }

    /// 精确匹配 sRGB。
    pub fn find_srgb(&self, srgb: [u8; 3]) -> Option<&SkinSwatch> {
        self.swatches.iter().find(|swatch| swatch.srgb == srgb)
    }
}

/// 两个 sRGB 锚点按 `t` 在线性空间插值。
fn lerp_srgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let mix = |i: usize| {
        let l = srgb_to_linear(a[i]) + (srgb_to_linear(b[i]) - srgb_to_linear(a[i])) * t;
        linear_to_srgb(l)
    };
    [mix(0), mix(1), mix(2)]
}

/// 全局单例色板（纯计算 90 档，首次取用时构造一次）。
pub fn palette() -> &'static SkinPalette {
    static PALETTE: std::sync::OnceLock<SkinPalette> = std::sync::OnceLock::new();
    PALETTE.get_or_init(SkinPalette::builtin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_covers_all_families_and_steps() {
        let palette = SkinPalette::builtin();
        assert_eq!(palette.len(), FAMILIES.len() * SKIN_STEPS_PER_FAMILY);
        assert_eq!(palette.families().len(), FAMILIES.len());
        assert_eq!(palette.family_names().len(), FAMILIES.len());
        let mut ids: Vec<&str> = palette.swatches().iter().map(|s| s.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), palette.len(), "档位 id 必须唯一");
    }

    #[test]
    fn every_family_runs_light_to_deep_and_stays_warm() {
        let palette = SkinPalette::builtin();
        for slug in palette.families() {
            let steps: Vec<&SkinSwatch> = palette
                .swatches()
                .iter()
                .filter(|s| s.family == slug)
                .collect();
            assert_eq!(steps.len(), SKIN_STEPS_PER_FAMILY);
            let luma = |srgb: [u8; 3]| {
                0.2126 * srgb_to_linear(srgb[0])
                    + 0.7152 * srgb_to_linear(srgb[1])
                    + 0.0722 * srgb_to_linear(srgb[2])
            };
            for pair in steps.windows(2) {
                assert!(
                    luma(pair[1].srgb) < luma(pair[0].srgb),
                    "{} 档位应由浅到深：{:?} -> {:?}",
                    slug,
                    pair[0].srgb,
                    pair[1].srgb
                );
            }
            for swatch in steps {
                let [r, _, b] = swatch.srgb;
                assert!(r >= b, "肤色应偏暖（R>B）：{} {:?}", swatch.id, swatch.srgb);
            }
        }
    }

    #[test]
    fn find_srgb_hits_known_swatch() {
        let palette = SkinPalette::builtin();
        let first = &palette.swatches()[0];
        assert_eq!(
            palette.find_srgb(first.srgb).map(|s| s.id.as_str()),
            Some(first.id.as_str())
        );
        assert!(palette.find_srgb([1, 2, 3]).is_none());
    }
}
