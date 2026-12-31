//! 捏脸落地链的后半段：程序化几何（眼眶贴合 / 内外眦 / 眼皮 / 唇形）、
//! 形态键覆盖、瞳色（因子 + 贴图回写）、肤色贴图回写、指甲花纹回写。
//!
//! 顺序对齐 neohuman 工作台的导出链（并修掉两处基座遗留）：
//! `apply_face_shape` → 眼球贴图回指原图 → 眼裂补到目标开度 → 唇骨权重重塑（男基座）→
//! `apply_canthus_shape` → `apply_eyelid_shape` → `apply_lip_shape` →
//! `apply_morph_weights` → 眼球识别/染色/贴图回写 → 肤色贴图回写 → 唇色贴图回写 →
//! 指甲花纹回写。
//!
//! 所有「可选段」失败都不吞掉：几何类错误直接返回（避免「面板动了、产物没变」），
//! 贴图类（眼球贴图 / 肤色 / 指甲）按段兜底并把原因写进 `notes`，因为因子 + extras
//! 仍然有效，整包失败反而更糟。

use std::collections::BTreeMap;

use nh_customize::face_shape::FaceShapeCatalog;
use nh_customize::nail_style::{accent_rgb, base_rgb, pattern_tile, NailPattern, TILE_SIZE};
use nh_io::glb::GlbFile;

use crate::eye_detect;
use crate::recipe::StudioRecipe;

/// 外观/程序化段落地回执。
#[derive(Debug, Clone, Default)]
pub struct LookBakeSummary {
    pub canthus_changed: usize,
    pub eyelid_changed: usize,
    pub lip_changed: usize,
    pub morph_overrides: usize,
    pub morph_overrides_pending: usize,
    pub eye_slots: usize,
    pub eye_tinted: bool,
    pub eye_baked: bool,
    pub skin_materials: usize,
    pub skin_baked: usize,
    pub lip_textures_baked: usize,
    pub detail_textures_baked: usize,
    pub detail_layers: usize,
    pub lip_weights_reshaped: usize,
    pub nail_patches: usize,
    pub notes: Vec<String>,
}

/// 当前值，缺省回落到参数表默认值（`1.0` 是等比中位）。
fn face_value(values: &BTreeMap<String, f32>, id: &str, fallback: f32) -> f32 {
    values.get(id).copied().unwrap_or(fallback)
}

/// 指甲底色 / 花纹色：真彩覆盖优先，否则按五轴标量色轴换算。
fn nail_colors(recipe: &StudioRecipe, values: &[f32; 5]) -> ([u8; 3], [u8; 3]) {
    (
        recipe
            .nails
            .base_srgb
            .unwrap_or_else(|| base_rgb(values[0])),
        recipe
            .nails
            .pattern_srgb
            .unwrap_or_else(|| accent_rgb(values[2])),
    )
}

/// 取指甲五轴（顺序 `NAIL_PARAMS`：底色 / 花纹 / 花纹色 / 密度 / 光泽）。
fn nail_values(recipe: &StudioRecipe, catalog: &FaceShapeCatalog) -> [f32; 5] {
    let face = recipe.face_recipe(catalog);
    let mut values = [0.0f32; 5];
    for (slot, id) in nh_customize::NAIL_PARAMS.iter().enumerate() {
        if let Some(cell) = values.get_mut(slot) {
            *cell = face.values.get(*id).copied().unwrap_or(0.0);
        }
    }
    values
}

/// 在 `apply_face_shape` 之后运行：程序化段 + 形态键覆盖 + 瞳色/肤色/指甲。
pub fn apply_look_pipeline(
    mut file: GlbFile,
    recipe: &StudioRecipe,
    face_values: &BTreeMap<String, f32>,
) -> Result<(GlbFile, LookBakeSummary), String> {
    let mut summary = LookBakeSummary::default();
    let detail_spec = nh_customize::parse_detail(&recipe.detail, &|_| true)
        .map(|parsed| parsed.spec)
        .unwrap_or_default();

    // 基座遗留 1：打包时烘过的 `nh_eye_painted`（深色虹膜）先回指原图；即便本次不烘
    // 瞳色贴图，产物也应显示基座原本的虹膜颜色。
    let restored = eye_detect::restore_eye_source(&mut file);
    if restored > 0 {
        summary
            .notes
            .push(format!("眼球贴图回指原图 {restored} 槽"));
    }

    // 基座遗留 2：女基座眼裂过小（26 mm 级眼球配 20 mm 级开口）；不再像旧导出那样
    // 每烘一次就收一轮 `apply_eye_fit`，改为把开口补到目标开度（只放大、幂等）。
    match nh_io::expand_eye_opening(
        &mut file,
        crate::model_prep::EYE_TARGET_WIDTH,
        crate::model_prep::EYE_TARGET_HEIGHT,
    ) {
        Ok(report) if report.changed > 0 => {
            summary.notes.push(format!(
                "眼裂 {:.1}×{:.1} → {:.1}×{:.1} mm（{} 顶点）",
                report.width_before * 1000.0,
                report.height_before * 1000.0,
                report.width_after * 1000.0,
                report.height_after * 1000.0,
                report.changed
            ));
        }
        Ok(_) => {}
        Err(error) => summary.notes.push(format!("眼裂开度调整失败：{error}")),
    }

    // 基座遗留 3：旧打包男基座六根唇骨权重全在下巴（嘴裂环 136 点被旧 96 点上限拒掉），
    // 唇形骨轴拖的是下巴。重塑后 5 根骨轴才会真正落在嘴唇上。
    if crate::model_prep::file_needs_lip_weight_fix(&file) {
        match nh_io::apply_lip_weights(&mut file) {
            Ok(report) => summary.lip_weights_reshaped = report.adjusted,
            Err(error) => summary
                .notes
                .push(format!("唇骨权重重塑失败（唇形骨轴可能仍偏位）：{error}")),
        }
    }

    let canthus_inner = face_value(face_values, "canthus_inner", 1.0);
    let canthus_outer = face_value(face_values, "canthus_outer", 1.0);
    if (canthus_inner - 1.0).abs() > 1e-4 || (canthus_outer - 1.0).abs() > 1e-4 {
        summary.canthus_changed =
            nh_io::apply_canthus_shape(&mut file, canthus_inner, canthus_outer)
                .map_err(|error| format!("写入内外眼角位移失败：{error}"))?;
    }

    if recipe.eyelid_type > 0 {
        summary.eyelid_changed = nh_io::apply_eyelid_shape(&mut file, recipe.eyelid_type)
            .map_err(|error| format!("写入眼皮类型位移失败：{error}"))?;
    }

    let lip_cupid = face_value(face_values, "lip_cupid_bow", 1.0);
    let lip_upper = face_value(face_values, "lip_upper_arc", 1.0);
    let lip_lower = face_value(face_values, "lip_lower_arc", 1.0);
    let lip_pout = face_value(face_values, "lip_pout", 1.0);
    if (lip_cupid - 1.0).abs() > 1e-4
        || (lip_upper - 1.0).abs() > 1e-4
        || (lip_lower - 1.0).abs() > 1e-4
        || (lip_pout - 1.0).abs() > 1e-4
    {
        summary.lip_changed =
            nh_io::apply_lip_shape(&mut file, lip_cupid, lip_upper, lip_lower, lip_pout)
                .map_err(|error| format!("写入唇形位移失败：{error}"))?;
    }

    // 形态键覆盖（ARKit 52 / 手工 morph 覆盖）：在脸部形态键写完之后落权重，覆盖优先。
    let overrides: Vec<(String, f32)> = recipe
        .morphs
        .iter()
        .filter(|(_, weight)| weight.is_finite())
        .map(|(name, weight)| (name.clone(), *weight))
        .collect();
    if !overrides.is_empty() {
        let (next, report) = nh_io::apply_morph_weights(&file, &overrides)
            .map_err(|error| format!("写入形态键覆盖失败：{error}"))?;
        file = next;
        summary.morph_overrides = report.applied.len();
        summary.morph_overrides_pending = report.pending.len();
    }

    let detect = eye_detect::detect(&file);
    summary.eye_slots = detect.slots.len();

    // 瞳色：先写因子 + extras，再按需把花纹/瞳孔形状烘进贴图。
    // 细节虹膜层（pattern != none）也会启用这条链路并覆盖花纹 / 颜色 / 高光 / 尺寸。
    let detail_iris_on = crate::detail_paint::iris_active(&detail_spec);
    if recipe.eye.enabled || detail_iris_on {
        if detect.slots.is_empty() {
            summary
                .notes
                .push("当前基座未识别到眼球槽，瞳色段跳过".to_owned());
        } else {
            let mut spec = recipe.eye.tint_spec(detect.targets());
            crate::detail_paint::apply_detail_iris(&mut spec, &detail_spec);
            let _ = nh_io::apply_eye_tint(&mut file.json, &spec);
            summary.eye_tinted = true;
            if recipe.eye.bake_texture {
                if detect.frame.is_valid() {
                    match nh_io::bake_eye_texture(
                        &file,
                        &spec,
                        &detect.frame,
                        &nh_io::EyeBakeOptions::default(),
                    ) {
                        Ok((baked, report)) => {
                            file = baked;
                            summary.eye_baked = true;
                            summary.notes.push(format!(
                                "眼球贴图回写 {}×{}（材质 {:?}）",
                                report.width, report.height, report.materials
                            ));
                        }
                        Err(error) => summary
                            .notes
                            .push(format!("眼球贴图回写失败（因子仍有效）：{error}")),
                    }
                } else {
                    summary
                        .notes
                        .push("虹膜几何无效（未找到虹膜 UV 圆盘），跳过贴图回写".to_owned());
                }
            }
        }
    }

    // 肤色贴图回写：排除眼球槽，只染皮肤像素。
    if let Some(_tint) = recipe.skin.tint() {
        let mut spec = nh_io::SkinTintSpec::new(recipe.skin.srgb, [209, 184, 168]);
        spec.bake = recipe.skin.bake_texture;
        spec.exclude = detect
            .material_indices()
            .into_iter()
            .map(usize::from)
            .collect();
        match nh_io::apply_skin_tint(&file, &spec, &nh_io::SkinBakeOptions::default()) {
            Ok((tinted, report)) => {
                file = tinted;
                summary.skin_materials = report.materials.len();
                summary.skin_baked = report.images.len();
                if summary.skin_baked == 0 && recipe.skin.bake_texture {
                    summary
                        .notes
                        .push("肤色已写材质因子，但没有皮肤贴图被回写".to_owned());
                }
            }
            Err(error) => summary
                .notes
                .push(format!("肤色落地失败（已跳过）：{error}")),
        }
    }

    // 唇色：与 neohuman 视口同一条 `LipPaint` 曲线，按唇形 UV 遮罩混进脸皮贴图。
    // 放在肤色之后，避免肤色整体染色把唇色盖淡；男基座贴图本来没画唇色，靠这段上色。
    if let Some(paint) = crate::lip_bake::lip_paint_for(recipe, face_values) {
        match crate::lip_bake::extract_lip_source(&file) {
            Some(source) => match crate::lip_bake::bake_lip_texture(&mut file, &source, &paint) {
                Ok(images) => summary.lip_textures_baked = images,
                Err(error) => summary
                    .notes
                    .push(format!("唇色贴图回写失败（已跳过）：{error}")),
            },
            None => summary
                .notes
                .push("未找到可染唇的脸皮贴图，唇色保留材质轴".to_owned()),
        }
    }

    // 面部细节（13 层里除虹膜外的 12 层）：与实时预览同一套程序化绘制，画进脸皮贴图。
    if !detail_spec.is_empty() {
        let map = crate::detail_map::FaceDetailMap::extract(&file)
            .unwrap_or_else(crate::detail_map::FaceDetailMap::fallback);
        let lip_frame = crate::lip_bake::lip_frame_for(face_values);
        match crate::detail_paint::bake_detail_texture(&mut file, &detail_spec, &map, lip_frame) {
            Ok((images, report)) => {
                summary.detail_textures_baked = images;
                summary.detail_layers = report.applied.len();
                if !report.applied.is_empty() {
                    summary.notes.push(format!(
                        "细节贴图回写：{} 层（{}）",
                        report.applied.len(),
                        report.applied.join("/")
                    ));
                }
                summary.notes.extend(report.notes);
            }
            Err(error) => summary
                .notes
                .push(format!("细节贴图回写失败（已跳过）：{error}")),
        }
    }

    // 指甲花纹：五轴 → 小图 → 按指甲 UV 包围盒回写进模型底色贴图。
    let catalog = FaceShapeCatalog::default_human();
    let values = nail_values(recipe, &catalog);
    let pattern = NailPattern::from_value(values[1]);
    let side = TILE_SIZE;
    let (base_color, accent_color) = nail_colors(recipe, &values);
    let rgba = pattern_tile(
        pattern,
        base_color,
        accent_color,
        values[3],
        values[4],
        side,
    );
    match nh_io::paint_nail_textures(
        &file,
        &rgba,
        side as u32,
        &nh_io::NailWriteOptions::default(),
    ) {
        Ok((painted, report)) => {
            file = painted;
            summary.nail_patches = report.patches;
            summary.notes.extend(report.notes);
        }
        Err(error) => summary
            .notes
            .push(format!("指甲花纹回写失败（已跳过）：{error}")),
    }

    Ok((file, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nail_values_follow_catalog_defaults() {
        let catalog = FaceShapeCatalog::default_human();
        let recipe = StudioRecipe::default();
        let values = nail_values(&recipe, &catalog);
        let face = recipe.face_recipe(&catalog);
        for (slot, id) in nh_customize::NAIL_PARAMS.iter().enumerate() {
            assert_eq!(
                values[slot],
                face.values.get(*id).copied().unwrap_or(0.0),
                "指甲轴 {id} 应取参数表默认值"
            );
        }
    }

    #[test]
    fn nail_true_color_overrides_axis_colors() {
        let catalog = FaceShapeCatalog::default_human();
        let mut recipe = StudioRecipe::default();
        let values = nail_values(&recipe, &catalog);
        assert_eq!(
            nail_colors(&recipe, &values),
            (base_rgb(values[0]), accent_rgb(values[2]))
        );
        recipe.nails.base_srgb = Some([12, 34, 56]);
        recipe.nails.pattern_srgb = Some([200, 100, 50]);
        assert_eq!(
            nail_colors(&recipe, &values),
            ([12, 34, 56], [200, 100, 50])
        );
    }

    #[test]
    fn procedural_defaults_are_neutral() {
        let values = BTreeMap::new();
        assert_eq!(face_value(&values, "canthus_inner", 1.0), 1.0);
        assert_eq!(face_value(&values, "lip_pout", 1.0), 1.0);
    }
}
