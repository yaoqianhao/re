//! 眼皮类型：单眼皮 / 双眼皮 / 内双 / 多层眼皮 / 肿泡眼。
//!
//! 这五种是「上睑皮肤形态」的互斥选项，不是连续滑杆：用选项块点击切换。
//! 0 = 自然（默认，不加任何程序化位移），1..=5 对应五种类型；几何位移在
//! `nh_face::eyelid` 里按每侧实测眼眶框（`CanthusSide`）算出，男女基座共用同一套
//! 剖面，预览与导出也共用同一个 [`nh_face::eyelid::eyelid_offset_axes`] 实现。

/// 面板素材条目的固定顺序：0 = 自然（默认），1..=5 = 五种眼皮类型。
pub const CHOICE_COUNT: usize = 6;

pub const TYPE_IDS: [&str; 5] = ["monolid", "double", "inner_double", "multiple", "puffy"];

pub const TYPE_LABELS: [&str; 5] = ["单眼皮", "双眼皮", "内双", "多层眼皮", "肿泡眼"];

/// 下标语义：0=自然（默认），1..=5=单眼皮/双眼皮/内双/多层眼皮/肿泡眼。
pub fn choice_label(choice: usize) -> &'static str {
    if choice == 0 {
        "自然（默认）"
    } else {
        TYPE_LABELS.get(choice - 1).copied().unwrap_or("未知类型")
    }
}

pub fn type_label(choice: usize) -> Option<&'static str> {
    if (1..=TYPE_LABELS.len()).contains(&choice) {
        Some(TYPE_LABELS[choice - 1])
    } else {
        None
    }
}

/// 按昵称 / id / 中文名 / 数字找选项（命令行、管道、无界面验收共用）。
pub fn find(spec: &str) -> Option<usize> {
    let raw = spec.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(index) = raw.parse::<usize>() {
        return (index < CHOICE_COUNT).then_some(index);
    }
    let key = raw.to_ascii_lowercase();
    if matches!(
        key.as_str(),
        "natural" | "default" | "none" | "off" | "自然" | "默认"
    ) {
        return Some(0);
    }
    if let Some(index) = TYPE_IDS.iter().position(|id| *id == key) {
        return Some(index + 1);
    }
    if let Some(index) = TYPE_LABELS.iter().position(|label| *label == raw) {
        return Some(index + 1);
    }
    // 常用别名：单/双/内双/多层/肿泡
    match raw {
        "单" | "单眼皮" => Some(1),
        "双" | "双眼皮" => Some(2),
        "内双" => Some(3),
        "多层" | "多层眼皮" => Some(4),
        "肿泡" | "肿眼泡" | "泡泡眼" | "肿泡眼" => Some(5),
        _ => None,
    }
}

/// 5 种类型对应的下标（1..=5）。
pub fn type_choices() -> impl Iterator<Item = usize> {
    1..=TYPE_LABELS.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_find_cover_all_five_types() {
        assert_eq!(CHOICE_COUNT, 6);
        assert_eq!(choice_label(0), "自然（默认）");
        assert_eq!(choice_label(1), "单眼皮");
        assert_eq!(choice_label(2), "双眼皮");
        assert_eq!(choice_label(3), "内双");
        assert_eq!(choice_label(4), "多层眼皮");
        assert_eq!(choice_label(5), "肿泡眼");
        for (index, label) in TYPE_LABELS.iter().enumerate() {
            assert_eq!(find(label), Some(index + 1));
            assert_eq!(find(TYPE_IDS[index]), Some(index + 1));
            assert_eq!(find(&(index + 1).to_string()), Some(index + 1));
            assert_eq!(type_label(index + 1), Some(*label));
        }
        assert_eq!(find("自然"), Some(0));
        assert_eq!(find("double"), Some(2));
        assert_eq!(find("5"), Some(5));
        assert_eq!(find("6"), None);
        assert_eq!(find("不存在"), None);
        assert_eq!(type_label(0), None);
        assert_eq!(type_choices().collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);
    }
}
