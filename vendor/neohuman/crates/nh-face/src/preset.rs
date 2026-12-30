use crate::channel::FaceChannel;
use crate::mixer::{CorrectiveRule, FaceState};
use nh_core::Transform;

fn ch(name: &str) -> FaceChannel {
    FaceChannel::from_name(name).unwrap_or_else(|| panic!("unknown face channel: {name}"))
}

/// 表情预设：一组通道权重 + 可选 morph 权重 + 可选骨骼偏移。
#[derive(Clone, Debug, Default)]
pub struct ExpressionPreset {
    pub name: String,
    pub curves: Vec<(FaceChannel, f32)>,
    /// 与通道并行的 morph 目标（UE Blend Shape 名），用于高精度资产。
    pub morphs: Vec<(String, f32)>,
    /// 骨骼级偏移（捏脸/骨骼表情），按 `face_*` 骨骼名索引。
    pub bone_offsets: Vec<(String, Transform)>,
}

impl ExpressionPreset {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn curve(mut self, channel: &str, weight: f32) -> Self {
        self.curves.push((ch(channel), weight));
        self
    }

    pub fn curve_pair(mut self, left: &str, right: &str, weight: f32) -> Self {
        self.curves.push((ch(left), weight));
        self.curves.push((ch(right), weight));
        self
    }

    pub fn morph(mut self, name: &str, weight: f32) -> Self {
        self.morphs.push((name.to_string(), weight));
        self
    }

    pub fn bone(mut self, bone: &str, offset: Transform) -> Self {
        self.bone_offsets.push((bone.to_string(), offset));
        self
    }

    pub fn apply_to(&self, state: &mut FaceState, weight: f32) {
        state.apply_preset(self, weight);
    }

    pub fn has(&self, channel: FaceChannel) -> bool {
        self.curves.iter().any(|(c, _)| *c == channel)
    }
}

/// 内置表情库：表情名 + 通道权重。均为可直接使用的语义级预设。
pub fn builtin_presets() -> Vec<ExpressionPreset> {
    vec![
        ExpressionPreset::new("neutral"),
        ExpressionPreset::new("smile")
            .curve_pair("mouthSmileLeft", "mouthSmileRight", 0.75)
            .curve_pair("cheekSquintLeft", "cheekSquintRight", 0.30)
            .curve("eyeSquintLeft", 0.15)
            .curve("eyeSquintRight", 0.15),
        ExpressionPreset::new("grin")
            .curve_pair("mouthSmileLeft", "mouthSmileRight", 1.0)
            .curve_pair("cheekSquintLeft", "cheekSquintRight", 0.6)
            .curve("jawOpen", 0.25)
            .curve("mouthUpperUpLeft", 0.3)
            .curve("mouthUpperUpRight", 0.3),
        ExpressionPreset::new("laugh")
            .curve_pair("mouthSmileLeft", "mouthSmileRight", 1.0)
            .curve("jawOpen", 0.75)
            .curve_pair("eyeSquintLeft", "eyeSquintRight", 0.7)
            .curve_pair("cheekSquintLeft", "cheekSquintRight", 0.8),
        ExpressionPreset::new("sad")
            .curve("browInnerUp", 0.85)
            .curve_pair("mouthFrownLeft", "mouthFrownRight", 0.7)
            .curve("mouthShrugUpper", 0.35),
        ExpressionPreset::new("angry")
            .curve_pair("browDownLeft", "browDownRight", 0.9)
            .curve_pair("mouthPressLeft", "mouthPressRight", 0.55)
            .curve_pair("eyeSquintLeft", "eyeSquintRight", 0.45)
            .curve("jawForward", 0.15),
        ExpressionPreset::new("surprise")
            .curve("browInnerUp", 1.0)
            .curve_pair("browOuterUpLeft", "browOuterUpRight", 1.0)
            .curve_pair("eyeWideLeft", "eyeWideRight", 1.0)
            .curve("jawOpen", 0.5),
        ExpressionPreset::new("fear")
            .curve("browInnerUp", 1.0)
            .curve_pair("browOuterUpLeft", "browOuterUpRight", 0.75)
            .curve_pair("eyeWideLeft", "eyeWideRight", 0.9)
            .curve("jawOpen", 0.35)
            .curve_pair("mouthStretchLeft", "mouthStretchRight", 0.6),
        ExpressionPreset::new("disgust")
            .curve_pair("noseSneerLeft", "noseSneerRight", 0.85)
            .curve_pair("mouthUpperUpLeft", "mouthUpperUpRight", 0.6)
            .curve("browDownLeft", 0.5)
            .curve("browDownRight", 0.5),
        ExpressionPreset::new("blink").curve_pair("eyeBlinkLeft", "eyeBlinkRight", 1.0),
        ExpressionPreset::new("wink_l").curve("eyeBlinkLeft", 1.0),
        ExpressionPreset::new("kiss")
            .curve("mouthPucker", 0.9)
            .curve("mouthFunnel", 0.35)
            .curve_pair("mouthSmileLeft", "mouthSmileRight", 0.15),
        ExpressionPreset::new("jaw_open").curve("jawOpen", 1.0),
        ExpressionPreset::new("thinking")
            .curve("browInnerUp", 0.4)
            .curve("browDownLeft", 0.35)
            .curve("eyeLookUpLeft", 0.5)
            .curve("eyeLookUpRight", 0.5)
            .curve("mouthPressLeft", 0.3),
        ExpressionPreset::new("sleepy")
            .curve_pair("eyeBlinkLeft", "eyeBlinkRight", 0.55)
            .curve("jawOpen", 0.15)
            .curve("browInnerUp", 0.2),
        // ── 基础表情集补齐（喜/怒/哀/惊/厌/轻蔑 + 皱眉/挑眉/鼓腮/嘟嘴）──
        ExpressionPreset::new("contempt")
            .curve("mouthSmileLeft", 0.55)
            .curve("mouthDimpleLeft", 0.35)
            .curve("browDownRight", 0.30)
            .curve("eyeSquintLeft", 0.25)
            .curve("noseSneerLeft", 0.20),
        ExpressionPreset::new("frown")
            .curve_pair("browDownLeft", "browDownRight", 0.55)
            .curve_pair("mouthFrownLeft", "mouthFrownRight", 0.60)
            .curve("mouthShrugLower", 0.30)
            .curve("eyeSquintLeft", 0.20)
            .curve("eyeSquintRight", 0.20),
        ExpressionPreset::new("brow_raise")
            .curve_pair("browOuterUpLeft", "browOuterUpRight", 0.85)
            .curve("browInnerUp", 0.45)
            .curve_pair("eyeWideLeft", "eyeWideRight", 0.25),
        ExpressionPreset::new("cheek_puff")
            .curve("cheekPuff", 0.90)
            .curve("mouthClose", 0.25)
            .curve_pair("mouthPressLeft", "mouthPressRight", 0.30),
        ExpressionPreset::new("pout")
            .curve("mouthPucker", 0.75)
            .curve("mouthFunnel", 0.45)
            .curve("browInnerUp", 0.30)
            .curve_pair("mouthFrownLeft", "mouthFrownRight", 0.20),
    ]
}

/// 12 个基础表情的规范名（用于资产侧一致性检查、UI 枚举）。
pub const BASIC_EXPRESSIONS: [&str; 12] = [
    "smile",      // 喜
    "angry",      // 怒
    "sad",        // 哀
    "surprise",   // 惊
    "disgust",    // 厌
    "contempt",   // 轻蔑
    "blink",      // 眨眼
    "frown",      // 皱眉
    "brow_raise", // 挑眉
    "cheek_puff", // 鼓腮
    "pout",       // 嘟嘴
    "laugh",      // 大笑
];

/// 内置校正规则：线性叠加会让极端组合穿模，这里按 UE「Corrective」的思路补正。
///
/// 规则方向统一是「抑制」—— 因为穿模的根因是同一块肌肉被两条通道叠加。
pub fn builtin_correctives() -> Vec<CorrectiveRule> {
    let c = |n: &str| ch(n);
    vec![
        // 张嘴 + 笑 → 嘴角本来就该被拉薄，扣回一部分 smile
        CorrectiveRule::new(
            vec![(c("jawOpen"), 0.55), (c("mouthSmileLeft"), 0.45)],
            vec![(c("mouthSmileLeft"), -0.18), (c("cheekSquintLeft"), -0.08)],
        ),
        CorrectiveRule::new(
            vec![(c("jawOpen"), 0.55), (c("mouthSmileRight"), 0.45)],
            vec![
                (c("mouthSmileRight"), -0.18),
                (c("cheekSquintRight"), -0.08),
            ],
        ),
        // 撮口 + 张嘴 → 圆唇被拉开，抑制 funnel 防止口型过宽
        CorrectiveRule::new(
            vec![(c("mouthPucker"), 0.5), (c("jawOpen"), 0.5)],
            vec![(c("mouthFunnel"), -0.20)],
        ),
        // 闭嘴 + 张嘴是物理矛盾，以 mouthClose 为主、压回 jawOpen
        CorrectiveRule::new(
            vec![(c("mouthClose"), 0.5), (c("jawOpen"), 0.6)],
            vec![(c("jawOpen"), -0.15)],
        ),
        // 双侧挑眉过强时压住 innerUp，避免额头挤出硬褶
        CorrectiveRule::new(
            vec![(c("browOuterUpLeft"), 0.8), (c("browOuterUpRight"), 0.8)],
            vec![(c("browInnerUp"), -0.20)],
        ),
        // 鼓腮 + 抿嘴 → 嘴唇被挤压，抑制 press 防穿唇
        CorrectiveRule::new(
            vec![(c("cheekPuff"), 0.6), (c("mouthPressLeft"), 0.4)],
            vec![(c("mouthPressLeft"), -0.15)],
        ),
        // 睁大眼 + 眯眼矛盾：以 eyeWide 为准，压回 squint
        CorrectiveRule::new(
            vec![(c("eyeWideLeft"), 0.7), (c("eyeSquintLeft"), 0.6)],
            vec![(c("eyeSquintLeft"), -0.25)],
        ),
        CorrectiveRule::new(
            vec![(c("eyeWideRight"), 0.7), (c("eyeSquintRight"), 0.6)],
            vec![(c("eyeSquintRight"), -0.25)],
        ),
    ]
}

pub fn find_preset(name: &str) -> Option<ExpressionPreset> {
    builtin_presets()
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::apply_correctives;

    #[test]
    fn all_builtin_channels_are_valid() {
        // 构建即校验：ch() 遇到未知通道会 panic
        let presets = builtin_presets();
        assert!(presets.len() >= 12);
        for p in &presets {
            for (c, w) in &p.curves {
                assert!(
                    *w >= 0.0 && *w <= 1.0,
                    "{}:{} weight out of range",
                    p.name,
                    c
                );
            }
        }
    }

    #[test]
    fn basic_expression_set_is_complete() {
        let presets = builtin_presets();
        for name in BASIC_EXPRESSIONS {
            assert!(
                presets.iter().any(|p| p.name == name),
                "基础表情 {name} 缺失"
            );
        }
        // 12 个基础表情都必须是「非空驱动」，neutral 除外
        for name in BASIC_EXPRESSIONS {
            let p = find_preset(name).unwrap();
            assert!(!p.curves.is_empty(), "{name} 没有任何驱动通道");
        }
    }

    #[test]
    fn correctives_suppress_impossible_combinations() {
        let mut s = FaceState::neutral();
        s.set(ch("jawOpen"), 0.9);
        s.set(ch("mouthSmileLeft"), 0.9);
        let before = s.get(ch("mouthSmileLeft"));
        apply_correctives(&mut s, &builtin_correctives());
        assert!(
            s.get(ch("mouthSmileLeft")) < before,
            "张嘴大笑时嘴角应被扣回，实际 {} -> {}",
            before,
            s.get(ch("mouthSmileLeft"))
        );
    }

    #[test]
    fn correctives_do_not_touch_clean_pose() {
        let mut s = FaceState::neutral();
        s.set(ch("mouthSmileLeft"), 0.3);
        let snapshot = s.curves;
        apply_correctives(&mut s, &builtin_correctives());
        assert_eq!(s.curves, snapshot, "单一表情不应触发任何校正");
    }

    #[test]
    fn smile_preset_drives_smile_channels() {
        let p = find_preset("smile").unwrap();
        let mut s = FaceState::neutral();
        p.apply_to(&mut s, 1.0);
        assert!(s.get(ch("mouthSmileLeft")) > 0.5);
        assert!(s.get(ch("mouthSmileRight")) > 0.5);
    }
}
