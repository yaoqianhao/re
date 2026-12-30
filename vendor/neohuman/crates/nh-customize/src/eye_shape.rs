//! 眼型预设：把「一组捏脸参数 → 一组值」打包成可点选的档案。
//!
//! 为什么单开一个模块而不是塞回 `face_shape`：参数表回答「有哪些轴可调」，
//! 预设表回答「常见眼型长什么样」。前者是数据结构，后者是产品知识，改动频率
//! 与验收口径都不同——加一项参数要过穿模契约，调一格预设只是视觉调参。
//!
//! ## 眼型页 = 形状轴的聚合入口，不是第七套独立参数
//!
//! 「眼睛能不能改形状」这件事在参数表里其实一直有轴：`eye_height`（眼裂高度）、
//! `eye_width`（眼裂宽度）、`eye_tilt`（眼角上挑），只是它们和眼距、眼睛高低、
//! 眼窝深这些**位置类**轴混在「眼」组里，用户翻不到、也不成体系。所以这一轮的
//! 做法是：
//!
//! 1. **新增原料**——`canthus_inner` / `canthus_outer`（内外眦分别抬压）、
//!    `lid_upper_arc` / `lid_lower_arc`（上下睑各自拱塌），以及 `orbit_width` /
//!    `orbit_height`（眼眶宽高独立缩放），都是原来的单根 `eye_tilt` / `eye_size`
//!    表达不了的细化自由度；
//! 2. 眼型页把这 3 项既有轴 + 6 项新增轴**聚到一页**展示（见 `EYE_SHAPE_PARAMS`），
//!    参数只有一份存储，页面上两处入口读的是同一个值，不存在两套数据漂移。
//!
//! 不做「再来一根高宽比滑杆」那种更省事的写法：`eye_height` 与 `eye_width`
//! 已经在描述高宽，再加一根 `eye_roundness` 就是两条轴写同一件事，用户拖其中
//! 一根、另一根静默失配，属于最典型的死滑杆来源。
//!
//! 预设会写这 9 根轴，但**仍然只碰形状**：`eye_size` / `eye_spacing` /
//! `eye_position` / `eye_depth` / `eye_bag` 一律不动——点「丹凤」期待的是眼角
//! 翘起来，不是整只眼睛被顺手放大或挪位。想改大小位置，用户自己再拖「眼」组的
//! 那几根，两类轴互不覆盖。
//!
//! 数值区间与参数表保持一致（0.8..1.2 / 0.85..1.15），全部落在可拖范围内，
//! 所以套完预设再手动微调，滑杆不会跳档。

use std::collections::BTreeMap;

/// 眼型组包含的参数 id（顺序即面板上的展示顺序）。
///
/// 前 3 项是「眼」组里既有的形状轴，后 4 项是本轮新增的细化轴——**分组名不改**，
/// 免得捏脸页「眼」组少一截让人找不到；眼型页只按这份白名单聚合，不看 `group`。
///
/// 这份清单是预设与参数表之间的契约：`tests` 里的
/// `preset_ids_are_all_in_catalog` 会拿它逐个回查 `FaceShapeCatalog`，
/// 改名/删参数而忘了改预设，会在测试里立刻炸出来，而不是等到面板点了没反应。
pub const EYE_SHAPE_PARAMS: [&str; 9] = [
    "eye_height",
    "eye_width",
    "eye_tilt",
    "canthus_inner",
    "canthus_outer",
    "lid_upper_arc",
    "lid_lower_arc",
    "orbit_width",
    "orbit_height",
];

/// 一种眼型：id 供配方/管道引用，label 供面板显示，values 只含眼型页那九项。
#[derive(Clone, Copy, Debug)]
pub struct EyeShapePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub values: [f32; 9],
}

impl EyeShapePreset {
    /// 该预设对应的「参数 id → 值」表（可直接喂给 `FaceShapeLive::set`）。
    pub fn pairs(&self) -> Vec<(&'static str, f32)> {
        EYE_SHAPE_PARAMS.iter().copied().zip(self.values).collect()
    }

    pub fn map(&self) -> BTreeMap<String, f32> {
        self.pairs()
            .into_iter()
            .map(|(id, v)| (id.to_string(), v))
            .collect()
    }
}

/// 八档眼型，从最中性到最有风格。
///
/// 排在第一的是「标准」，值全为 1.0——它不是装饰，而是**复位入口**：
/// 用户在别的预设上折腾完想回到原厂，点它比逐个拖七根滑杆回中位靠谱。
pub const PRESETS: &[EyeShapePreset] = &[
    //                     裂高   裂宽   上挑   内眦   外眦   上睑   下睑
    EyeShapePreset {
        id: "standard",
        label: "标准",
        values: [1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00],
    },
    // 杏眼：略高略圆，内外眦都微微上扬，最不容易出错的「好看」默认。
    EyeShapePreset {
        id: "almond",
        label: "杏眼",
        values: [1.05, 1.02, 1.03, 1.03, 1.02, 1.04, 1.00, 1.00, 1.00],
    },
    // 圆眼：眼裂拉高、宽度不放大，上睑拱起、下睑微垂，显幼态。
    EyeShapePreset {
        id: "round",
        label: "圆眼",
        values: [1.12, 1.00, 1.00, 1.00, 0.98, 1.08, 1.05, 1.00, 1.00],
    },
    // 细长：压扁 + 拉长，上睑压低，偏冷峻。
    EyeShapePreset {
        id: "slender",
        label: "细长",
        values: [0.90, 1.10, 1.02, 0.98, 1.03, 0.92, 0.96, 1.00, 1.00],
    },
    // 丹凤：外眦明显上挑、内眦略沉，窄而不小的东方眼型。
    EyeShapePreset {
        id: "phoenix",
        label: "丹凤",
        values: [0.96, 1.06, 1.12, 0.96, 1.14, 0.98, 0.97, 1.00, 1.00],
    },
    // 下垂：内眦抬、外眦沉，天生委屈感。
    EyeShapePreset {
        id: "droop",
        label: "下垂",
        values: [0.98, 1.02, 0.88, 1.12, 0.87, 1.00, 0.96, 1.00, 1.00],
    },
    // 猫眼：外眦与整体上挑都推到最高，上睑拱起。
    EyeShapePreset {
        id: "cat",
        label: "猫眼",
        values: [1.02, 1.05, 1.15, 1.00, 1.15, 1.04, 0.97, 1.00, 1.00],
    },
    // 鹿眼：又圆又大又开，上下睑都拱，外眦微挑。
    EyeShapePreset {
        id: "doe",
        label: "鹿眼",
        values: [1.12, 1.06, 1.04, 1.05, 1.06, 1.09, 1.07, 1.00, 1.00],
    },
];

pub fn presets() -> &'static [EyeShapePreset] {
    PRESETS
}

/// 按 id 或下标找预设（管道 / 命令行 / 配方里两种写法都常见）。
///
/// 下标越界与 id 不认识都返回 `None`，由调用方给出带原始输入的错误文案——
/// 这一层不拼中文提示，避免同一句话在命令行和面板里说成两种口径。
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

/// 读当前值，判断它是否**完全等于**某一档预设（面板据此点亮选中项）。
///
/// 要求逐项相等（容差 1e-4，抵消浮点往返）：滑杆哪怕被拖了 0.01，也不再显示
/// 「丹凤」亮着——否则用户会以为选中的预设还在，实际早就不是那档了。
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
        for id in EYE_SHAPE_PARAMS {
            let param = catalog
                .get(id)
                .unwrap_or_else(|| panic!("眼型参数 `{id}` 不在捏脸参数表里"));
            // 前 3 项留在「眼」组供捏脸页用，后 4 项归「眼型」组；两边都是形状轴。
            assert!(
                param.group == "眼" || param.group == "眼型",
                "`{id}` 归在「{}」组，既不是「眼」也不是「眼型」",
                param.group
            );
        }
    }

    /// 形状轴只归这两组：眼型页白名单里出现位置类参数（眼距/眼睛高低/眼窝深）就说明
    /// 手滑抄错了 id，套预设会把人脸整体挪位。
    #[test]
    fn eye_shape_params_are_all_shape_axes() {
        let catalog = FaceShapeCatalog::default_human();
        for id in EYE_SHAPE_PARAMS {
            let param = catalog.get(id).expect(id);
            assert!(
                param.group == "眼型" || param.group == "眼",
                "`{id}` 不属于眼的形状轴"
            );
        }
        for position_axis in [
            "eye_size",
            "eye_spacing",
            "eye_position",
            "eye_depth",
            "eye_bag",
        ] {
            assert!(
                !EYE_SHAPE_PARAMS.contains(&position_axis),
                "{position_axis} 是位置/大小类轴，不该进眼型预设"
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
                    (param.min - 1e-6..=param.max + 1e-6).contains(&value),
                    "预设 `{}` 把 `{id}` 设成 {value}，超出滑杆区间 {}..{}",
                    preset.id,
                    param.min,
                    param.max
                );
            }
        }
    }

    #[test]
    fn preset_ids_are_unique_and_findable() {
        let mut seen = std::collections::BTreeSet::new();
        for (index, preset) in PRESETS.iter().enumerate() {
            assert!(seen.insert(preset.id), "预设 id 重复：{}", preset.id);
            assert_eq!(find(preset.id), Some(index));
            assert_eq!(find(&index.to_string()), Some(index));
        }
        assert_eq!(find("不存在的眼型"), None);
        assert_eq!(find("99"), None);
    }

    #[test]
    fn standard_preset_is_identity() {
        let standard = &PRESETS[0];
        assert_eq!(standard.id, "standard");
        for (id, value) in standard.pairs() {
            assert!((value - 1.0).abs() < 1e-6, "标准档 `{id}` 应为 1.0");
        }
    }

    #[test]
    fn matching_reads_back_the_preset_it_wrote() {
        for preset in PRESETS {
            let map = preset.map();
            let got = matching(|id| map.get(id).copied());
            // 两个预设值完全相同时才会命中别的档；当前八档各不相同。
            assert_eq!(got, find(preset.id));
        }
        // 手改一格就不再命中任何预设。
        let mut map = PRESETS[1].map();
        map.insert("canthus_outer".to_string(), 1.07);
        assert_eq!(matching(|id| map.get(id).copied()), None);
    }
}
