use crate::skeleton::Skeleton;

/// 骨架画像：决定能否直接吃 UE 资产、以及面部/装备挂点如何寻址。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkeletonProfile {
    /// UE4/UE5 Mannequin（`root/pelvis/spine_0x/neck_01/head/...`）。
    UnrealMannequin,
    /// 其他标准人形（按语义标签尽力对齐）。
    GenericHumanoid,
    /// 非人形或无法识别。
    Unknown,
}

impl SkeletonProfile {
    pub fn label(self) -> &'static str {
        match self {
            SkeletonProfile::UnrealMannequin => "Unreal Mannequin",
            SkeletonProfile::GenericHumanoid => "Generic Humanoid",
            SkeletonProfile::Unknown => "Unknown",
        }
    }
}

/// UE Mannequin 的关键骨骼抽查表。缺一根就不认定为 Mannequin。
pub const MANNEQUIN_PROBE: [&str; 16] = [
    "root",
    "pelvis",
    "spine_01",
    "spine_02",
    "spine_03",
    "neck_01",
    "head",
    "clavicle_l",
    "upperarm_l",
    "lowerarm_l",
    "hand_r",
    "thigh_l",
    "calf_r",
    "foot_l",
    "ball_r",
    "index_02_l",
];

pub fn detect_profile(skeleton: &Skeleton) -> SkeletonProfile {
    let hits = MANNEQUIN_PROBE
        .iter()
        .filter(|n| skeleton.find(n).is_some())
        .count();
    if hits == MANNEQUIN_PROBE.len() {
        return SkeletonProfile::UnrealMannequin;
    }
    // 人形判定：要有头 + 任一侧手臂 + 任一侧腿
    let has_head = skeleton.find("head").is_some();
    let has_arm = skeleton.find("upperarm_l").is_some() || skeleton.find("upperarm_r").is_some();
    let has_leg = skeleton.find("thigh_l").is_some() || skeleton.find("thigh_r").is_some();
    if has_head && has_arm && has_leg {
        SkeletonProfile::GenericHumanoid
    } else {
        SkeletonProfile::Unknown
    }
}
