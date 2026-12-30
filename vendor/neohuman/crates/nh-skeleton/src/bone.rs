use nh_core::{BoneIndex, Transform};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
    Center,
}

impl Side {
    pub fn suffix(self) -> &'static str {
        match self {
            Side::Left => "_l",
            Side::Right => "_r",
            Side::Center => "",
        }
    }

    pub fn from_suffix(name: &str) -> Option<Side> {
        if name.ends_with("_l") {
            Some(Side::Left)
        } else if name.ends_with("_r") {
            Some(Side::Right)
        } else {
            None
        }
    }

    pub fn mirrored(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Center => Side::Center,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FingerKind {
    Thumb,
    Index,
    Middle,
    Ring,
    Pinky,
}

/// 骨骼语义标签。用于三件事：面部/装备挂点寻址、镜像、以及在非 UE 资产上
/// 自动推断 Mannequin 等价骨架。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoneKind {
    Root,
    Pelvis,
    Spine(u8),
    Neck(u8),
    Head,
    Clavicle(Side),
    UpperArm(Side),
    LowerArm(Side),
    Hand(Side),
    Finger {
        finger: FingerKind,
        segment: u8,
        side: Side,
    },
    Thigh(Side),
    Calf(Side),
    Foot(Side),
    Ball(Side),
    Twist(Side),
    Ik,
    /// 面部骨骼（`face_*` 前缀）。
    Face,
    Other,
}

impl BoneKind {
    pub fn is_face(self) -> bool {
        matches!(self, BoneKind::Face)
    }

    pub fn is_finger(self) -> bool {
        matches!(self, BoneKind::Finger { .. })
    }

    /// 从 UE Mannequin 命名风格推断语义。
    pub fn from_name(name: &str) -> BoneKind {
        let n = name.to_ascii_lowercase();
        let side = Side::from_suffix(&n).unwrap_or(Side::Center);

        if n == "root" {
            return BoneKind::Root;
        }
        if n == "pelvis" || n == "hips" {
            return BoneKind::Pelvis;
        }
        if n.starts_with("spine_") {
            return BoneKind::Spine(trailing_number(&n).unwrap_or(1) as u8);
        }
        if n.starts_with("neck_") {
            return BoneKind::Neck(trailing_number(&n).unwrap_or(1) as u8);
        }
        if n == "head" {
            return BoneKind::Head;
        }
        if n.starts_with("clavicle") || n.starts_with("shoulder") {
            return BoneKind::Clavicle(side);
        }
        // 扭转骨（lowerarm_twist_01_l / thigh_twist_02_r）必须先于肢体主干规则判定
        if n.contains("twist") {
            return BoneKind::Twist(side);
        }
        if n.starts_with("upperarm") {
            return BoneKind::UpperArm(side);
        }
        if n.starts_with("lowerarm") || n.starts_with("forearm") {
            return BoneKind::LowerArm(side);
        }
        if n.starts_with("hand") && !n.starts_with("hand_") {
            return BoneKind::Hand(side);
        }
        if n.starts_with("hand_") && !n.starts_with("hand_root") {
            return BoneKind::Hand(side);
        }
        if n.starts_with("thigh") {
            return BoneKind::Thigh(side);
        }
        if n.starts_with("calf") || n.starts_with("shin") {
            return BoneKind::Calf(side);
        }
        if n.starts_with("foot") {
            return BoneKind::Foot(side);
        }
        if n.starts_with("ball") {
            return BoneKind::Ball(side);
        }
        if n.starts_with("ik_") {
            return BoneKind::Ik;
        }
        if n.starts_with("face_") || n.starts_with("facial_") {
            return BoneKind::Face;
        }
        if n.contains("twist") {
            return BoneKind::Twist(side);
        }
        // 手指：index_01_l / thumb_03_r ...
        for (prefix, kind) in [
            ("thumb", FingerKind::Thumb),
            ("index", FingerKind::Index),
            ("middle", FingerKind::Middle),
            ("ring", FingerKind::Ring),
            ("pinky", FingerKind::Pinky),
        ] {
            if n.starts_with(prefix) {
                return BoneKind::Finger {
                    finger: kind,
                    segment: trailing_number(&n).unwrap_or(1) as u8,
                    side,
                };
            }
        }
        BoneKind::Other
    }
}

fn trailing_number(s: &str) -> Option<u32> {
    // 取名字中以 `_` 分段后第一个纯数字段，兼容 `spine_02`、`index_02_r`、
    // `lowerarm_twist_01_l` 这类「数字不在末尾」的 UE 命名。
    if let Some(n) = s.split('_').find_map(|seg| {
        if !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()) {
            seg.parse::<u32>().ok()
        } else {
            None
        }
    }) {
        return Some(n);
    }
    let digits: String = s
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bone {
    pub name: String,
    pub parent: Option<BoneIndex>,
    /// 相对父骨骼的静止局部变换（UE `RefBonePose`）。
    pub rest_local: Transform,
    pub kind: BoneKind,
}

impl Bone {
    pub fn new(name: impl Into<String>, parent: Option<BoneIndex>, rest_local: Transform) -> Self {
        let name = name.into();
        let kind = BoneKind::from_name(&name);
        Self {
            name,
            parent,
            rest_local,
            kind,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mannequin_names() {
        assert_eq!(BoneKind::from_name("root"), BoneKind::Root);
        assert_eq!(BoneKind::from_name("pelvis"), BoneKind::Pelvis);
        assert_eq!(BoneKind::from_name("spine_02"), BoneKind::Spine(2));
        assert_eq!(
            BoneKind::from_name("upperarm_l"),
            BoneKind::UpperArm(Side::Left)
        );
        assert_eq!(
            BoneKind::from_name("lowerarm_r"),
            BoneKind::LowerArm(Side::Right)
        );
        assert_eq!(
            BoneKind::from_name("index_02_r"),
            BoneKind::Finger {
                finger: FingerKind::Index,
                segment: 2,
                side: Side::Right
            }
        );
        assert_eq!(
            BoneKind::from_name("lowerarm_twist_01_l"),
            BoneKind::Twist(Side::Left)
        );
        assert_eq!(BoneKind::from_name("ik_hand_gun"), BoneKind::Ik);
        assert_eq!(BoneKind::from_name("face_jaw"), BoneKind::Face);
        assert_eq!(BoneKind::from_name("head"), BoneKind::Head);
        assert_eq!(BoneKind::from_name("thigh_r"), BoneKind::Thigh(Side::Right));
    }
}
