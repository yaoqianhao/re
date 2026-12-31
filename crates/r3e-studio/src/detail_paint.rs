//! 捏脸「细节」13 层 / 58 字段的程序化贴图合成入口。
//!
//! 实时预览（`look_live::apply_lip_live`）与烘焙（`bake_looks`）共用本模块：
//! 12 个贴图层按 `nh_customize::DETAIL_LAYERS` 的渲染序画进脸皮底色贴图（前半
//! 贴图层在 `detail_layers`，眉眼层在 `detail_fx`），虹膜层则通过
//! [`apply_detail_iris`] 映射到现有 `EyePaint`（花纹 / 瞳孔 / 高光 / 尺寸）。

use nh_customize::{DetailSpec, IrisPattern, IrisWeave, LipFrame, PupilForm};
use nh_io::glb::GlbFile;

use crate::detail_draw::Canvas;
use crate::detail_map::FaceDetailMap;

/// 一次细节合成的结果。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DetailPaintReport {
    pub applied: Vec<&'static str>,
    pub notes: Vec<String>,
}

/// 虹膜层是否处于生效状态（`pattern != none`）。
pub(crate) fn iris_active(spec: &DetailSpec) -> bool {
    spec.iris
        .as_ref()
        .is_some_and(|iris| iris.pattern != IrisPattern::None)
}

/// 把细节虹膜层覆盖进 `EyeTintSpec`（图案 → 花纹/瞳孔，色 → 虹膜色，高光/尺寸直接映射）。
pub(crate) fn apply_detail_iris(tint: &mut nh_io::EyeTintSpec, spec: &DetailSpec) -> bool {
    let Some(iris) = spec.iris.as_ref() else {
        return false;
    };
    let (weave, form) = match iris.pattern {
        IrisPattern::None => return false,
        IrisPattern::Ring => (IrisWeave::Ring, None),
        IrisPattern::Radial => (IrisWeave::Radial, None),
        IrisPattern::Starburst => (IrisWeave::Starburst, None),
        IrisPattern::Cat => (IrisWeave::Starburst, Some(PupilForm::Slit)),
        IrisPattern::Custom => (IrisWeave::Spiral, None),
    };
    tint.weave = weave;
    tint.weave_strength = tint.weave_strength.max(0.55);
    if let Some(form) = form {
        tint.form = form;
    }
    if let Some(tint_srgb) = iris.tint {
        tint.iris = [
            srgb_to_linear(tint_srgb[0]),
            srgb_to_linear(tint_srgb[1]),
            srgb_to_linear(tint_srgb[2]),
        ];
    }
    tint.highlight = iris.highlight.clamp(0.0, 1.0);
    if (iris.size - 0.5).abs() > 1e-4 {
        let factor = 0.6 + iris.size.clamp(0.0, 1.0) * 0.8;
        tint.pupil_scale = (tint.pupil_scale * factor).clamp(0.5, 1.8);
    }
    true
}

fn srgb_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// 贴图层总入口：按渲染序把 12 个非虹膜层画进 RGBA 脸皮贴图。
pub(crate) fn paint_details_rgba(
    width: u32,
    height: u32,
    rgba: &mut [u8],
    spec: &DetailSpec,
    map: &FaceDetailMap,
    lip_frame: LipFrame,
) -> DetailPaintReport {
    let mut report = DetailPaintReport::default();
    if width == 0 || height == 0 || rgba.len() < width as usize * height as usize * 4 {
        return report;
    }
    let mut canvas = Canvas::new(width as usize, height as usize, rgba);
    crate::detail_layers::paint_base_layers(&mut canvas, spec, map, lip_frame, &mut report.applied);
    crate::detail_fx::paint_fx_layers(&mut canvas, spec, map, &mut report.applied);
    report
}
/// 烘焙：把当前细节层画进 GLB 的脸皮贴图（在肤色 / 唇色之后调用）。
pub(crate) fn bake_detail_texture(
    file: &mut GlbFile,
    spec: &DetailSpec,
    map: &FaceDetailMap,
    lip_frame: LipFrame,
) -> Result<(usize, DetailPaintReport), String> {
    let Some(source) = crate::lip_bake::extract_lip_source(file) else {
        let mut report = DetailPaintReport::default();
        if !spec_is_empty_for_face(spec) {
            report.notes.push("未找到可绘制细节的脸皮贴图".to_owned());
        }
        return Ok((0, report));
    };
    let mut rgba = crate::lip_bake::rgb_to_rgba_parallel(&source.rgb);
    let report = paint_details_rgba(source.width, source.height, &mut rgba, spec, map, lip_frame);
    if report.applied.is_empty() {
        return Ok((0, report));
    }
    crate::lip_bake::replace_face_image_rgba(
        file,
        source.image_index,
        source.width,
        source.height,
        &rgba,
        "detail_painted",
    )?;
    Ok((1, report))
}

fn spec_is_empty_for_face(spec: &DetailSpec) -> bool {
    spec.skin_texture.is_none()
        && spec.freckles.is_none()
        && spec.mole.is_none()
        && spec.lip_lines.is_none()
        && spec.blush.is_none()
        && spec.face_mark.is_none()
        && spec.tattoo.is_none()
        && spec.scar.is_none()
        && spec.eyeshadow.is_none()
        && spec.eyeliner.is_none()
        && spec.brow.is_none()
        && spec.lashes.is_none()
}
