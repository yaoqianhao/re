/// 面部驱动通道，共 52 条，名称与 Apple ARKit `ARFaceAnchor.BlendShapeLocation` 完全一致。
/// 这样可以直接吃「iPhone 面捕 / Live Link Face / MetaHuman」的下游数据。
pub const ARKIT_52: [&str; FACE_CHANNEL_COUNT] = [
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
];

pub const FACE_CHANNEL_COUNT: usize = 52;

/// 通道句柄（索引进 `[f32; 52]`），零成本 newtype。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceChannel(pub u16);

impl FaceChannel {
    pub const COUNT: usize = FACE_CHANNEL_COUNT;

    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub fn name(self) -> &'static str {
        ARKIT_52.get(self.0 as usize).copied().unwrap_or("unknown")
    }

    /// 大小写与下划线不敏感：`jawOpen` / `Jaw_Open` / `jaw_open` 都能命中。
    pub fn from_name(name: &str) -> Option<Self> {
        let needle = normalize(name);
        ARKIT_52
            .iter()
            .position(|n| normalize(n) == needle)
            .map(|i| FaceChannel(i as u16))
    }

    pub fn all() -> impl Iterator<Item = FaceChannel> {
        (0..FACE_CHANNEL_COUNT as u16).map(FaceChannel)
    }
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '_' && *c != '-' && *c != ' ')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

impl std::fmt::Display for FaceChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_no_duplicates_and_52_entries() {
        assert_eq!(ARKIT_52.len(), 52);
        let mut seen = std::collections::HashSet::new();
        for n in ARKIT_52 {
            assert!(seen.insert(n.to_ascii_lowercase()), "duplicate {n}");
        }
    }

    #[test]
    fn name_lookup_is_flexible() {
        assert_eq!(FaceChannel::from_name("jawOpen"), Some(FaceChannel(24)));
        assert_eq!(FaceChannel::from_name("Jaw_Open"), Some(FaceChannel(24)));
        assert_eq!(FaceChannel::from_name("eyeBlinkLeft"), Some(FaceChannel(8)));
        assert_eq!(FaceChannel::from_name("nope"), None);
    }
}
