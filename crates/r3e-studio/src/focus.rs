//! 右侧工作条 → 预览视口聚焦区域映射。
//!
//! 工作台约定「右边改哪里，预览镜头就对准哪里」：页签 / 捏脸子页切换按页语义聚焦，
//! 具体滑杆与细节字段按所属部位（眼 / 鼻 / 唇 / 耳 / 手 / 躯干 / 四肢）聚焦。

use r3e_tool_kit::ViewPreset;

use crate::face_looks::FaceSubTab;
use crate::panels::Tab;

/// 切换右侧一级页签时要聚焦的区域；配方 / 基座页不动镜头。
pub(crate) fn tab_region(tab: Tab, face_subtab: FaceSubTab) -> Option<ViewPreset> {
    match tab {
        Tab::Recipe | Tab::Base => None,
        Tab::Face => face_subtab_region(face_subtab),
        Tab::Body => Some(ViewPreset::FullBody),
        Tab::Expression => Some(ViewPreset::Head),
        Tab::Lights | Tab::PostFx => Some(ViewPreset::FullBody),
    }
}

/// 捏脸二级子页对应的观察区域。
pub(crate) fn face_subtab_region(tab: FaceSubTab) -> Option<ViewPreset> {
    match tab {
        FaceSubTab::Shape => Some(ViewPreset::Head),
        FaceSubTab::Eyes | FaceSubTab::EyeColor => Some(ViewPreset::Eyes),
        FaceSubTab::Lips => Some(ViewPreset::Lips),
        FaceSubTab::Ears => Some(ViewPreset::Ears),
        FaceSubTab::Nails => Some(ViewPreset::Hands),
        FaceSubTab::Skin | FaceSubTab::Detail => Some(ViewPreset::Face),
        FaceSubTab::Dimension => Some(ViewPreset::Head),
        FaceSubTab::Check | FaceSubTab::Code => None,
    }
}

/// 捏脸参数（分组 + id）对应的观察区域；同名分组里的跨部位轴按 id 单独修正。
pub(crate) fn face_param_region(group: &str, id: &str) -> ViewPreset {
    match id {
        "face_fullness" => return ViewPreset::Face,
        "lip_color" => return ViewPreset::Lips,
        "brow_density" => return ViewPreset::Eyes,
        "skin_tone" | "skin_roughness" => return ViewPreset::Face,
        _ => {}
    }
    match group {
        "嘴" => ViewPreset::Lips,
        "指甲" => ViewPreset::Hands,
        "鼻" => ViewPreset::Nose,
        "眼" | "眼型" | "眉骨" => ViewPreset::Eyes,
        "耳" => ViewPreset::Ears,
        "轮廓" | "材质" => ViewPreset::Face,
        _ => ViewPreset::Face,
    }
}

/// 体型参数 id 对应的观察区域。
pub(crate) fn body_param_region(id: &str) -> ViewPreset {
    match id {
        "overall_height" | "muscle_mass" | "body_fat" | "head_ratio" => ViewPreset::FullBody,
        "leg_length" | "calf_length" | "thigh_girth" | "calf_girth" | "quad_cut"
        | "hamstring_curve" | "calf_diamond" | "shin_line" => ViewPreset::Legs,
        "torso_length" | "waist_girth" | "hip_width" | "hip_shape" | "abdomen" | "abs_ridge"
        | "oblique_cut" => ViewPreset::Torso,
        "neck_length" => ViewPreset::Head,
        "upper_arm_length" | "arm_span" | "delt_cap" | "bicep_peak" | "tricep_line"
        | "forearm_ridge" => ViewPreset::Arms,
        "hand_length" => ViewPreset::Hands,
        "foot_length" => ViewPreset::Feet,
        "shoulder_width" | "shoulder_slope" | "chest_girth" | "chest_shape" | "pec_mass"
        | "pec_cleft" | "lat_spread" | "trap_mass" => ViewPreset::UpperBody,
        _ => ViewPreset::FullBody,
    }
}

/// 细节层键对应的观察区域。
pub(crate) fn detail_layer_region(layer: &str) -> ViewPreset {
    match layer {
        "eyeshadow" | "eyeliner" | "brow" | "iris" | "lashes" => ViewPreset::Eyes,
        "lip_lines" => ViewPreset::Lips,
        _ => ViewPreset::Face,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_groups_map_to_regions() {
        assert_eq!(face_param_region("眼", "eye_size"), ViewPreset::Eyes);
        assert_eq!(face_param_region("眼型", "orbit_width"), ViewPreset::Eyes);
        assert_eq!(
            face_param_region("眉骨", "brow_ridge_height"),
            ViewPreset::Eyes
        );
        assert_eq!(face_param_region("鼻", "nose_width"), ViewPreset::Nose);
        assert_eq!(face_param_region("嘴", "lip_thickness"), ViewPreset::Lips);
        assert_eq!(face_param_region("耳", "ear_size"), ViewPreset::Ears);
        assert_eq!(face_param_region("指甲", "nail_base"), ViewPreset::Hands);
        assert_eq!(face_param_region("轮廓", "face_width"), ViewPreset::Face);
        // 同组跨部位轴按 id 修正
        assert_eq!(face_param_region("耳", "face_fullness"), ViewPreset::Face);
        assert_eq!(face_param_region("材质", "lip_color"), ViewPreset::Lips);
        assert_eq!(face_param_region("材质", "brow_density"), ViewPreset::Eyes);
        assert_eq!(face_param_region("材质", "skin_tone"), ViewPreset::Face);
    }

    #[test]
    fn body_params_map_to_regions() {
        let cases = [
            ("overall_height", ViewPreset::FullBody),
            ("leg_length", ViewPreset::Legs),
            ("torso_length", ViewPreset::Torso),
            ("neck_length", ViewPreset::Head),
            ("upper_arm_length", ViewPreset::Arms),
            ("arm_span", ViewPreset::Arms),
            ("shoulder_width", ViewPreset::UpperBody),
            ("waist_girth", ViewPreset::Torso),
            ("hip_shape", ViewPreset::Torso),
            ("thigh_girth", ViewPreset::Legs),
            ("pec_mass", ViewPreset::UpperBody),
            ("abs_ridge", ViewPreset::Torso),
            ("delt_cap", ViewPreset::Arms),
            ("quad_cut", ViewPreset::Legs),
            ("hand_length", ViewPreset::Hands),
            ("foot_length", ViewPreset::Feet),
            ("shoulder_slope", ViewPreset::UpperBody),
        ];
        for (id, want) in cases {
            assert_eq!(body_param_region(id), want, "体型参数 {id} 映射错误");
        }
    }

    #[test]
    fn subtabs_and_detail_layers_cover_regions() {
        assert_eq!(face_subtab_region(FaceSubTab::Eyes), Some(ViewPreset::Eyes));
        assert_eq!(
            face_subtab_region(FaceSubTab::EyeColor),
            Some(ViewPreset::Eyes)
        );
        assert_eq!(face_subtab_region(FaceSubTab::Lips), Some(ViewPreset::Lips));
        assert_eq!(face_subtab_region(FaceSubTab::Ears), Some(ViewPreset::Ears));
        assert_eq!(
            face_subtab_region(FaceSubTab::Nails),
            Some(ViewPreset::Hands)
        );
        assert_eq!(
            face_subtab_region(FaceSubTab::Detail),
            Some(ViewPreset::Face)
        );
        assert_eq!(face_subtab_region(FaceSubTab::Check), None);
        assert_eq!(
            tab_region(Tab::Body, FaceSubTab::Shape),
            Some(ViewPreset::FullBody)
        );
        assert_eq!(tab_region(Tab::Recipe, FaceSubTab::Shape), None);
        assert_eq!(detail_layer_region("lip_lines"), ViewPreset::Lips);
        assert_eq!(detail_layer_region("eyeshadow"), ViewPreset::Eyes);
        assert_eq!(detail_layer_region("iris"), ViewPreset::Eyes);
        assert_eq!(detail_layer_region("freckles"), ViewPreset::Face);
    }
}
