//! 捏脸实时预览的纯求值桥：配方 + 参数表 → 引擎的形变下发参数。
//!
//! 与烘焙共用同一份 [`FaceShapeCatalog::evaluate`]，所以「拖动时看到的脸」和
//! 「烘焙出来的脸」不会分叉：骨骼 38 轴走局部 TRS 偏移，形态键 5 轴 + 表情
//! 覆盖走 morph 权重；唇形 4 轴走视口实时顶点位移（详见 `lip_shape_live`），
//! 材质 10 轴与程序化 2 轴（内外眦）由烘焙落地。
//!
//! 视图端口径是**全量覆盖**：每次下发都给出完整权重与完整骨骼表，未列出的
//! 形态键清零、骨骼回 rest——所以参数复位/删覆盖不需要额外清理调用。

use std::collections::BTreeMap;

use nh_customize::face_shape::FaceShapeCatalog;
use r3e_runtime::preview_deform::BoneDelta;

use crate::recipe::StudioRecipe;

/// 一次捏脸求值的结果：可直接喂给 `ToolViewport::apply_deform`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FacePreview {
    /// 形态键名 → 权重（仅保留非零项；其余会被引擎清零）。
    pub morphs: Vec<(String, f32)>,
    /// 骨骼名 → 局部 TRS 偏移（仅保留非单位项）。
    pub bones: Vec<(String, BoneDelta)>,
    /// 求值输出的材质标量（只用于面板提示；落地在烘焙阶段）。
    pub materials: Vec<(String, f32)>,
}

#[cfg(test)]
impl FacePreview {
    /// 默认配方（所有轴回到中位）不会产生非单位形变。
    pub fn is_default_like(&self) -> bool {
        self.bones.is_empty() && self.morphs.is_empty()
    }
}

/// 把配方求值成实时预览参数。
///
/// 形态键取「参数表求值结果」再叠加 `recipe.morphs` 覆盖（覆盖优先，可用于
/// ARKit 52 表情或手工微调）；骨骼来自 `FaceShapeOutput.bones`。
pub fn evaluate_face_preview(recipe: &StudioRecipe, catalog: &FaceShapeCatalog) -> FacePreview {
    let face_recipe = recipe.face_recipe(catalog);
    let output = catalog.evaluate(&face_recipe);

    let mut morphs: BTreeMap<String, f32> = BTreeMap::new();
    for (name, weight) in &output.morphs {
        // 眼部按骨骼偏移驱动（与导出口径一致）：`shape_eye_*` 不参与权重，
        // 否则会出现「眼皮动了、眼球跟着 morph 再动一次」的双重形变。
        if name.starts_with("shape_eye") {
            continue;
        }
        if weight.is_finite() && weight.abs() > 1e-6 {
            morphs.insert(name.clone(), *weight);
        }
    }
    for (name, weight) in &recipe.morphs {
        if !weight.is_finite() {
            continue;
        }
        if weight.abs() <= 1e-6 {
            morphs.remove(name);
        } else {
            morphs.insert(name.clone(), *weight);
        }
    }

    let mut bones: Vec<(String, BoneDelta)> = Vec::with_capacity(output.bones.len());
    for (bone, transform) in &output.bones {
        let delta = BoneDelta {
            translation: transform.translation.to_array(),
            rotation: transform.rotation.to_array(),
            scale: transform.scale.to_array(),
        };
        if !delta.is_identity() {
            bones.push((bone.clone(), delta));
        }
    }

    FacePreview {
        morphs: morphs.into_iter().collect(),
        bones,
        materials: output.materials.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_follows_face_params_and_morph_overrides() {
        let catalog = FaceShapeCatalog::default_human();
        let mut recipe = StudioRecipe::default();
        let base = evaluate_face_preview(&recipe, &catalog);
        assert!(
            base.is_default_like(),
            "默认配方应输出单位骨骼/零 morph 的过滤结果"
        );

        recipe.face_shape.insert("face_width".to_owned(), 1.12);
        let moved = evaluate_face_preview(&recipe, &catalog);
        assert!(
            !moved.bones.is_empty() || !moved.morphs.is_empty(),
            "捏脸参数必须产生实时形变输出"
        );
        assert_ne!(base, moved, "捏脸参数必须改变实时形变输出");

        recipe.morphs.insert("mouthSmileLeft".to_owned(), 0.75);
        let overridden = evaluate_face_preview(&recipe, &catalog);
        assert!(overridden
            .morphs
            .iter()
            .any(|(name, weight)| name == "mouthSmileLeft" && (*weight - 0.75).abs() < 1e-6));

        recipe.morphs.insert("mouthSmileLeft".to_owned(), 0.0);
        let cleared = evaluate_face_preview(&recipe, &catalog);
        assert!(!cleared
            .morphs
            .iter()
            .any(|(name, _)| name == "mouthSmileLeft"));
    }

    #[test]
    fn preview_is_deterministic_and_finite() {
        let catalog = FaceShapeCatalog::default_human();
        let recipe = StudioRecipe::default();
        let a = evaluate_face_preview(&recipe, &catalog);
        let b = evaluate_face_preview(&recipe, &catalog);
        assert_eq!(a, b);
        assert!(a.morphs.iter().all(|(_, w)| w.is_finite()));
        assert!(a
            .bones
            .iter()
            .all(|(_, d)| d.translation.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn face_code_roundtrip_keeps_face_shape_and_amplitude() {
        let catalog = FaceShapeCatalog::default_human();
        let mut recipe = StudioRecipe::default();
        recipe.face_shape.insert("face_width".to_owned(), 1.08);
        recipe.face_shape.insert("jaw_width".to_owned(), 0.90);
        recipe.amplitude = 1.25;
        let face = recipe.face_recipe(&catalog);
        let code = nh_customize::encode_face_code_auto(&face, &catalog, &[], &[], None)
            .expect("脸码编码应成功");
        let decoded =
            nh_customize::decode_face_code_any(&code, &catalog, &[], None).expect("脸码解码应成功");
        assert!(
            decoded.extras.is_empty(),
            "无形态键库覆盖时 extras 必须为空"
        );
        assert!(
            (decoded.recipe.amplitude - face.amplitude).abs() < 1e-2,
            "幅度应随脸码往返"
        );
        for param in catalog.params() {
            let (Some(before), Some(after)) = (face.get(&param.id), decoded.recipe.get(&param.id))
            else {
                continue;
            };
            assert!(
                (before - after).abs() < 2e-3,
                "参数 {} 脸码往返偏差过大：{before} -> {after}",
                param.id
            );
        }
    }
}
