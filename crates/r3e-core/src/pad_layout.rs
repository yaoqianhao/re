//! 手柄按键布局：决定物理按键 → 逻辑按键的映射。
//!
//! 物理索引沿用 Xbox 位置（South/East/West/North）。PlayStation 的 ✕/○/□/△ 与
//! Xbox 的 A/B/X/Y 位置一一对应，映射为恒等；Nintendo Switch 的 A/B、X/Y 位置
//! 相反，需要把逻辑 A/B/X/Y 对调读取，否则确认键会落到「取消」位置。

use crate::input::{PAD_A, PAD_B, PAD_X, PAD_Y};

/// 手柄按键布局。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PadLayout {
    #[default]
    Xbox,
    PlayStation,
    Nintendo,
}

impl PadLayout {
    /// 全部布局名（设置页 / 校验的候选值）。
    pub const NAMES: [&'static str; 3] = ["xbox", "playstation", "nintendo"];

    /// 按名字解析布局；常见别名（ps / switch 等）一并接受，未知名字返回 `None`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "xbox" | "xinput" => Some(Self::Xbox),
            "playstation" | "ps" | "ps4" | "ps5" | "dualshock" | "dualsense" => {
                Some(Self::PlayStation)
            }
            "nintendo" | "switch" | "pro" => Some(Self::Nintendo),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Xbox => "xbox",
            Self::PlayStation => "playstation",
            Self::Nintendo => "nintendo",
        }
    }

    /// 逻辑按键索引 → 物理按键索引（`PAD_BUTTON_NAMES` 顺序）。
    pub fn remap(self, logical: usize) -> usize {
        match self {
            Self::Xbox | Self::PlayStation => logical,
            Self::Nintendo => match logical {
                PAD_A => PAD_B,
                PAD_B => PAD_A,
                PAD_X => PAD_Y,
                PAD_Y => PAD_X,
                other => other,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputState, PAD_BUTTON_COUNT, PAD_DPAD_UP, PAD_START};

    /// 手柄布局：默认 xbox；Nintendo 对调 A/B 与 X/Y，其余按键恒等；别名可解析。
    #[test]
    fn pad_layout_remaps_face_buttons() {
        assert_eq!(InputState::default().pad_layout, PadLayout::Xbox);
        for logical in 0..PAD_BUTTON_COUNT {
            assert_eq!(PadLayout::Xbox.remap(logical), logical);
            assert_eq!(PadLayout::PlayStation.remap(logical), logical);
        }
        let n = PadLayout::Nintendo;
        assert_eq!(n.remap(PAD_A), PAD_B);
        assert_eq!(n.remap(PAD_B), PAD_A);
        assert_eq!(n.remap(PAD_X), PAD_Y);
        assert_eq!(n.remap(PAD_Y), PAD_X);
        assert_eq!(n.remap(PAD_START), PAD_START);
        assert_eq!(n.remap(PAD_DPAD_UP), PAD_DPAD_UP);
        assert_eq!(PadLayout::from_name(" Switch "), Some(PadLayout::Nintendo));
        assert_eq!(PadLayout::from_name("ps5"), Some(PadLayout::PlayStation));
        assert_eq!(PadLayout::from_name("xbox"), Some(PadLayout::Xbox));
        assert_eq!(PadLayout::from_name("unknown"), None);
        for name in PadLayout::NAMES {
            assert_eq!(PadLayout::from_name(name).map(PadLayout::name), Some(name));
        }
    }
}
