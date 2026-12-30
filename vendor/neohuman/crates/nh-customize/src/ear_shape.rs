//! 耳形预设：把「一组耳部捏脸参数 → 一组值」打包成可点选的档案（P5）。
//!
//! 与 `eye_shape` / `lip_shape` 同一个套路：参数表回答「有哪些轴可调」，
//! 这一层回答「常见耳形长什么样」。新加的 5 根原料（`ear_point` / `ear_length` /
//! `ear_spread` / `ear_lobe` / `ear_helix`）全部落在 `face_shape` 的「耳」组里，
//! 由 `face_ear_l` / `face_ear_r` 两根骨驱动——**不新开权重通道**，也就不会出现
//! 「拖了不动但面板上有滑杆」的死轴。
//!
//! ## 耳形页 = 8 根轴的聚合入口
//!
//! 「耳位 / 耳大小 / 耳外翻」这三根既有轴一直在「耳」组里，但混在捏脸页的长表中
//! 翻不到，也不成体系。耳形页按 [`EAR_SHAPE_PARAMS`] 白名单把这 3 根既有轴与
//! 5 根新轴聚成一页，参数只有一份存储，捏脸页与耳形页读的是同一条 `live` 记录。
//!
//! 预设只写这 8 根，绝不碰脸型/下颌/颧骨——点「精灵尖耳」期待的是耳朵变形，
//! 不是整张脸被顺手改掉。
//!
//! 数值区间与参数表一致（除 `ear_position` 是 0.85..1.15 外，其余都是 0.8..1.2），
//! 所以套完预设再手调，滑杆不会跳档。

use std::collections::BTreeMap;

/// 耳形页包含的参数 id（顺序即面板展示顺序）。
///
/// 前 3 项是「耳」组里既有的轴，后 5 项是 P5 新增的细化轴；分组名统一为「耳」，
/// 捏脸页也能看到，两处入口共用一份值。
///
/// 这份清单是预设与参数表之间的契约：`preset_ids_are_all_in_catalog` 会逐个回查
/// `FaceShapeCatalog`，改名/删参数而忘了改预设会在测试里立刻炸出来。
pub const EAR_SHAPE_PARAMS: [&str; 8] = [
    "ear_position",
    "ear_size",
    "ear_flare",
    "ear_point",
    "ear_length",
    "ear_spread",
    "ear_lobe",
    "ear_helix",
];

/// 一种耳形：id 供配方/管道引用，label 供面板显示，values 只含耳形页那 8 项。
#[derive(Clone, Copy, Debug)]
pub struct EarShapePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub values: [f32; 8],
}

impl EarShapePreset {
    /// 该预设对应的「参数 id → 值」表（可直接喂给 `FaceShapeLive::set`）。
    pub fn pairs(&self) -> Vec<(&'static str, f32)> {
        EAR_SHAPE_PARAMS.iter().copied().zip(self.values).collect()
    }

    pub fn map(&self) -> BTreeMap<String, f32> {
        self.pairs()
            .into_iter()
            .map(|(id, v)| (id.to_string(), v))
            .collect()
    }
}

/// 三档耳形。第一档「标准」值全 1.0，是复位入口而不是装饰：
/// 用户在别的档上折腾完想回原厂，点它比逐根拖八条滑杆靠谱。
pub const PRESETS: &[EarShapePreset] = &[
    //                     耳位   大小   外翻   耳尖   耳长   外张   耳垂   耳轮
    EarShapePreset {
        id: "standard",
        label: "标准",
        values: [1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00, 1.00],
    },
    // 精灵尖耳：整体拉长、外张、耳尖收到最尖，耳垂收窄、耳轮向后展——
    // 八根轴里"尖锐"的那一侧全部推高，圆钝的一侧压下去。
    EarShapePreset {
        id: "elf",
        label: "精灵尖耳",
        values: [1.06, 1.10, 1.12, 1.18, 1.14, 1.06, 0.90, 0.92],
    },
    // 圆润耳：尖度压低、长度收回、耳垂放大、外翻略收——幼儿/柔和脸型更搭。
    EarShapePreset {
        id: "round",
        label: "圆润耳",
        values: [1.00, 1.02, 0.96, 0.86, 0.92, 0.98, 1.12, 1.04],
    },
];

pub fn presets() -> &'static [EarShapePreset] {
    PRESETS
}

/// 按 id 或下标找预设（管道 / 命令行 / 配方里两种写法都常见）。
///
/// 下标越界与 id 不认识都返回 `None`，错误文案由调用方拼——这一层不写中文提示，
/// 免得同一句话在命令行和面板里说成两种口径。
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
/// 逐项相等而不是"最接近"：差 0.01 就已经不是那一档了，此时还亮着「精灵尖耳」
/// 会让人误以为点一下就能回去。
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
        for id in EAR_SHAPE_PARAMS {
            let param = catalog
                .get(id)
                .unwrap_or_else(|| panic!("耳形参数 `{id}` 不在捏脸参数表里"));
            assert_eq!(
                param.group, "耳",
                "`{id}` 归在「{}」组，不是「耳」",
                param.group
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
        assert_eq!(find("不存在的耳形"), None);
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
            assert_eq!(matching(|id| map.get(id).copied()), find(preset.id));
        }
        let mut map = PRESETS[1].map();
        map.insert("ear_helix".to_string(), 1.07);
        assert_eq!(
            matching(|id| map.get(id).copied()),
            None,
            "手改一格就不再命中"
        );
    }
}
