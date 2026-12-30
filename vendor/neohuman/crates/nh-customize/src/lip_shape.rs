//! 唇形预设：把「一组嘴部捏脸参数 → 一组值」打包成可点选的档案。
//!
//! 与 `eye_shape` 同构，理由也一样：参数表回答「有哪些轴可调」，预设表回答
//! 「常见唇形长什么样」，两者的改动频率与验收口径不同，不该塞进一个模块。
//!
//! ## 唇部页 = 嘴部形状轴的聚合入口
//!
//! 「嘴唇能不能改形状」在参数表里本来就有半套轴：`lip_thickness`（唇厚）、
//! `lip_upper_thick` / `lip_lower_thick`（上/下唇厚）、`mouth_width`（嘴宽）、
//! `mouth_corner_up`（嘴角上翘）。缺的是**唇峰与两条唇弧**：原来的单根
//! `lip_thickness` 只能整体加减厚度，表达不了「中间凹、两端翘」的 M 形上唇。
//! 所以这一轮：
//!
//! 1. 新增 4 项原料——`lip_cupid_bow`（唇峰聚拢）、`lip_upper_arc` /
//!    `lip_lower_arc`（上/下唇各自拱塌）、`lip_pout`（唇前突）；
//! 2. 唇部页把 5 项既有轴 + 4 项新轴聚到一页（见 [`LIP_SHAPE_PARAMS`]），
//!    另把材质轴 `lip_color` 一起放进面板（见 [`LIP_PARAMS`]），参数只存一份。
//!
//! 不做「再来一根唇宽/唇高比」那种更省事的写法：`mouth_width` 与
//! `lip_*_thick` 已经在描述宽与厚，再造一根同义轴就是两条轴写同一件事，
//! 拖一根另一根静默失配——眼型那一轮踩过的死滑杆原样会再来一次。
//!
//! 预设只写形状轴，**不碰 `lip_color`**：点「樱桃」期待的是唇形变，不是唇色
//! 被顺手改掉。颜色属于材质，用户在唇部页单独拖。

/// 唇部页面板参数顺序 = 形状轴（前 9 项）+ 唇色（材质轴，末位）。
pub const LIP_PARAMS: [&str; 10] = [
    "mouth_width",
    "lip_thickness",
    "lip_upper_thick",
    "lip_lower_thick",
    "mouth_corner_up",
    "lip_cupid_bow",
    "lip_upper_arc",
    "lip_lower_arc",
    "lip_pout",
    "lip_color",
];

/// 形状轴白名单（预设只写这 9 项）。
pub const LIP_SHAPE_PARAMS: [&str; 9] = [
    "mouth_width",
    "lip_thickness",
    "lip_upper_thick",
    "lip_lower_thick",
    "mouth_corner_up",
    "lip_cupid_bow",
    "lip_upper_arc",
    "lip_lower_arc",
    "lip_pout",
];

/// 一种唇形：id 供配方/管道引用，label 供面板显示，values 逐项对应
/// [`LIP_SHAPE_PARAMS`]。
#[derive(Clone, Copy, Debug)]
pub struct LipShapePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub values: [f32; 9],
}

impl LipShapePreset {
    /// 该预设对应的「参数 id → 值」表（可直接喂给 `FaceShapeLive::set`）。
    pub fn pairs(&self) -> Vec<(&'static str, f32)> {
        LIP_SHAPE_PARAMS.iter().copied().zip(self.values).collect()
    }
}

/// 八档唇形，从最中性到最有风格。
///
/// 排第一的「标准」全 1.0，是**复位入口**：比起把九根滑杆逐个拖回中位，
/// 点它一次更靠谱，也保证预设表自身有一档"什么都没改"的基线。
pub const PRESETS: &[LipShapePreset] = &[
    //                     嘴宽  唇厚  上厚  下厚  角翘  唇峰  上弧  下弧  前突
    LipShapePreset {
        id: "standard",
        label: "标准",
        values: [1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00],
    },
    // 樱桃：小口、唇厚、唇峰聚拢，最"漫画"的一档。
    LipShapePreset {
        id: "cherry",
        label: "樱桃",
        values: [0.86, 1.18, 1.15, 1.20, 1.04, 1.15, 1.08, 1.10, 1.06],
    },
    // 丰唇：厚而饱满，宽度不动，唇峰略弱（饱满唇的唇峰本来就不锐）。
    LipShapePreset {
        id: "full",
        label: "丰唇",
        values: [1.00, 1.26, 1.18, 1.20, 0.98, 0.92, 1.02, 1.12, 1.10],
    },
    // 薄唇：整体压薄、下唇尤其，唇峰清晰，偏冷。
    LipShapePreset {
        id: "thin",
        label: "薄唇",
        values: [1.02, 0.80, 0.84, 0.82, 0.96, 1.10, 0.94, 0.90, 0.94],
    },
    // 微笑：嘴角上翘拉满，上唇弧上拱，不放大不增厚。
    LipShapePreset {
        id: "smile",
        label: "微笑",
        values: [1.04, 1.02, 1.02, 1.02, 1.18, 1.04, 1.10, 1.04, 1.00],
    },
    // 冷峻：嘴角略沉、唇薄、上唇弧压平，一线抿唇的感觉。
    LipShapePreset {
        id: "stern",
        label: "冷峻",
        values: [1.06, 0.86, 0.90, 0.84, 0.86, 0.94, 0.88, 0.92, 0.96],
    },
    // 微翘：前突推到最高、下唇饱满，其余接近标准。
    LipShapePreset {
        id: "pouty",
        label: "微翘",
        values: [0.96, 1.10, 1.06, 1.14, 1.02, 1.06, 1.04, 1.08, 1.18],
    },
    // 阔口：嘴宽拉大、厚度略减，配合下颌宽的方形脸型。
    LipShapePreset {
        id: "wide",
        label: "阔口",
        values: [1.16, 0.94, 0.96, 0.94, 1.02, 1.00, 0.98, 0.98, 1.00],
    },
];

pub fn presets() -> &'static [LipShapePreset] {
    PRESETS
}

/// 按 id 或下标找预设（管道 / 命令行 / 配方里两种写法都常见）。
pub fn find(spec: &str) -> Option<usize> {
    let spec = spec.trim();
    if let Some(index) = PRESETS.iter().position(|item| item.id == spec) {
        return Some(index);
    }
    spec.parse::<usize>().ok().filter(|i| *i < PRESETS.len())
}

/// 面板上的标签行（顺序与 `PRESETS` 一致）。
pub fn labels() -> Vec<&'static str> {
    PRESETS.iter().map(|item| item.label).collect()
}

/// 读当前值，判断是否**完全等于**某一档预设（面板据此点亮选中项）。
///
/// 逐项相等、容差 1e-4：滑杆被拖过 0.01 就不再显示选中，否则用户会以为
/// 还在那档预设上。
pub fn matching<F>(get: F) -> Option<usize>
where
    F: Fn(&str) -> Option<f32>,
{
    PRESETS.iter().position(|preset| {
        preset
            .pairs()
            .into_iter()
            .all(|(id, want)| get(id).map(|v| (v - want).abs() < 1e-4).unwrap_or(false))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_shape::FaceShapeCatalog;

    #[test]
    fn preset_ids_are_all_in_catalog() {
        let catalog = FaceShapeCatalog::default_human();
        for id in LIP_PARAMS {
            let param = catalog
                .get(id)
                .unwrap_or_else(|| panic!("唇部参数 `{id}` 不在捏脸参数表里"));
            assert!(
                param.group == "嘴" || param.group == "材质",
                "`{id}` 归在「{}」组，既不是「嘴」也不是「材质」",
                param.group
            );
        }
    }

    /// 形状轴只归「嘴」组，且不许与位置/大小类轴混：唇部页白名单里出现
    /// 人中长度（`philtrum_length`，改的是鼻底到唇的距离）就说明手滑抄错，
    /// 套预设会把人中一起改掉。
    #[test]
    fn lip_shape_params_are_all_mouth_axes() {
        let catalog = FaceShapeCatalog::default_human();
        for id in LIP_SHAPE_PARAMS {
            let param = catalog.get(id).expect(id);
            assert_eq!(param.group, "嘴", "`{id}` 不属于嘴部形状轴");
        }
        for other in ["philtrum_length", "lip_color"] {
            assert!(
                !LIP_SHAPE_PARAMS.contains(&other),
                "{other} 不该进唇形预设（前者是人中长度，后者是材质）"
            );
        }
    }

    #[test]
    fn presets_stay_inside_slider_range() {
        let catalog = FaceShapeCatalog::default_human();
        for preset in PRESETS {
            for (id, value) in preset.pairs() {
                let param = catalog.get(id).expect(id);
                assert!(
                    value >= param.min && value <= param.max,
                    "预设 {} 的 `{id}` = {value} 超出滑杆范围 {}..{}",
                    preset.id,
                    param.min,
                    param.max
                );
            }
        }
    }

    #[test]
    fn standard_preset_is_all_neutral() {
        let standard = &PRESETS[0];
        assert_eq!(standard.id, "standard");
        assert!(standard.values.iter().all(|v| (*v - 1.0).abs() < 1e-6));
    }

    #[test]
    fn presets_have_unique_ids_and_labels() {
        let mut ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "预设 id 有重复");
        assert!(find("cherry").is_some());
        assert!(find("3").is_some());
        assert!(find("不存在的唇形").is_none());
    }

    #[test]
    fn matching_round_trips() {
        let index = find("full").unwrap();
        let preset = &PRESETS[index];
        let got = matching(|id| {
            preset
                .pairs()
                .into_iter()
                .find(|(k, _)| *k == id)
                .map(|(_, v)| v)
        });
        assert_eq!(got, Some(index));
        // 任意一项被拖走就不再匹配。
        let got = matching(|id| {
            preset
                .pairs()
                .into_iter()
                .find(|(k, _)| *k == id)
                .map(|(_, v)| if id == "lip_pout" { v + 0.05 } else { v })
        });
        assert_eq!(got, None);
    }
}
