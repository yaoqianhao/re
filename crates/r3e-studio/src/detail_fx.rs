//! 面部细节贴图层（后半）：眼影 / 眼线 / 眉毛 / 睫毛。
//!
//! 眉眼区域按眼裂 UV 几何（[`FaceDetailMap`]）程序化绘制；眉毛按契约 A 方案画进
//! 头部贴图，睫毛在眼睑皮肤上绘制毛发笔触。

use nh_customize::detail::LashStyle;
use nh_customize::{BrowShape, DetailRegion, DetailSpec, EyelinerStyle, EyeshadowShape};

use crate::detail_draw::{hash01, Canvas};
use crate::detail_layers::{clamp_uv, color_of, load_texture, region_spots};
use crate::detail_map::FaceDetailMap;

pub(super) fn paint_fx_layers(
    canvas: &mut Canvas<'_>,
    spec: &DetailSpec,
    map: &FaceDetailMap,
    applied: &mut Vec<&'static str>,
) {
    macro_rules! layer {
        ($key:literal, $call:expr) => {
            if $call {
                applied.push($key);
            }
        };
    }
    layer!("eyeshadow", paint_eyeshadow(canvas, spec, map));
    layer!("eyeliner", paint_eyeliner(canvas, spec, map));
    layer!("brow", paint_brow(canvas, spec, map));
    layer!("lashes", paint_lashes(canvas, spec, map));
}
fn paint_eyeshadow(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(es) = spec.eyeshadow.as_ref() else {
        return false;
    };
    if es.shape == EyeshadowShape::None || es.intensity <= 1e-4 {
        return false;
    }
    let color = color_of(es.tint, [126, 86, 112]);
    let alpha = es.intensity.clamp(0.0, 1.0) * 0.62;
    let spots = region_spots(&es.regions, &[DetailRegion::Eye], map);
    for (side, region, center, rx, ry) in spots {
        let (eye_like, side_rx, side_ry) = (
            region == DetailRegion::Eye,
            map.eye_half[0].max(0.025),
            map.eye_half[1].max(0.003),
        );
        let eye_outer = if map.eye_uv[side][0] < 0.5 { -1.0 } else { 1.0 };
        if eye_like {
            match es.shape {
                EyeshadowShape::None => {}
                EyeshadowShape::Round => {
                    canvas.ellipse(
                        [center[0], center[1] - side_ry * 2.2],
                        side_rx * 1.15,
                        0.026,
                        color,
                        alpha,
                        0.85,
                    );
                }
                EyeshadowShape::Long => {
                    canvas.ellipse(
                        [center[0], center[1] - 0.012],
                        side_rx * 1.55,
                        0.017,
                        color,
                        alpha,
                        0.8,
                    );
                }
                EyeshadowShape::Wing => {
                    canvas.ellipse(center, side_rx * 1.45, 0.016, color, alpha, 0.8);
                    canvas.ellipse(
                        [center[0] + eye_outer * side_rx * 1.55, center[1] - 0.022],
                        0.026,
                        0.011,
                        color,
                        alpha * 0.9,
                        0.7,
                    );
                }
                EyeshadowShape::AllAround => {
                    canvas.ellipse(center, side_rx * 1.22, 0.034, color, alpha, 0.95);
                }
            }
        } else {
            match es.shape {
                EyeshadowShape::None => {}
                EyeshadowShape::Round => {
                    canvas.ellipse(center, rx * 0.55, ry * 0.55, color, alpha, 0.8);
                }
                EyeshadowShape::Long => {
                    canvas.ellipse(center, rx * 0.85, ry * 0.32, color, alpha, 0.8);
                }
                EyeshadowShape::Wing => {
                    canvas.ellipse(center, rx * 0.7, ry * 0.45, color, alpha, 0.8);
                    canvas.ellipse(
                        [center[0] + rx * 0.75, center[1] - ry * 0.55],
                        rx * 0.4,
                        ry * 0.28,
                        color,
                        alpha * 0.9,
                        0.8,
                    );
                }
                EyeshadowShape::AllAround => {
                    canvas.ellipse(center, rx * 0.75, ry * 0.7, color, alpha, 0.95);
                }
            }
        }
    }
    true
}

fn paint_eyeliner(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(liner) = spec.eyeliner.as_ref() else {
        return false;
    };
    if liner.style == EyelinerStyle::None || liner.intensity <= 1e-4 {
        return false;
    }
    let color = color_of(liner.tint, [20, 17, 19]);
    let alpha = liner.intensity.clamp(0.0, 1.0) * 0.92;
    let width = 0.0012 + liner.intensity.clamp(0.0, 1.0) * 0.0028;
    let length = liner.length.clamp(0.0, 1.0);
    for side in 0..2 {
        let center = map.eye_uv[side];
        let half_w = map.eye_half[0].max(0.03);
        let half_h = map.eye_half[1].max(0.002);
        let outer = if center[0] < 0.5 { -1.0 } else { 1.0 };
        let mut upper = Vec::with_capacity(17);
        for i in 0..=16 {
            let s = i as f32 / 8.0 - 1.0;
            let u = center[0] + s * half_w;
            let v = center[1] - half_h * (1.0 - 0.25 * s * s);
            upper.push([u, v]);
        }
        canvas.polyline(&upper, width, color, alpha);
        let corner = upper[16];
        match liner.style {
            EyelinerStyle::None => {}
            EyelinerStyle::Line => {
                let extra = 0.006 + length * 0.016;
                canvas.capsule(
                    corner,
                    [corner[0] + outer * extra, corner[1] - extra * 0.18],
                    width,
                    color,
                    alpha,
                );
            }
            EyelinerStyle::LongTail => {
                let tail = 0.018 + length * 0.040;
                canvas.capsule(
                    corner,
                    [corner[0] + outer * tail, corner[1] - tail * 0.10],
                    width * 0.9,
                    color,
                    alpha,
                );
            }
            EyelinerStyle::CatEye => {
                let tail = 0.018 + length * 0.040;
                canvas.capsule(
                    corner,
                    [corner[0] + outer * tail, corner[1] - tail * 0.55],
                    width,
                    color,
                    alpha,
                );
            }
            EyelinerStyle::Double => {
                let extra = 0.004 + length * 0.010;
                canvas.capsule(
                    corner,
                    [corner[0] + outer * extra, corner[1] - extra * 0.12],
                    width,
                    color,
                    alpha,
                );
                let mut lower = Vec::with_capacity(13);
                for i in 0..=12 {
                    let s = i as f32 / 6.0 - 1.0;
                    lower.push([
                        center[0] + s * half_w * 0.95,
                        center[1] + half_h * (1.0 - 0.25 * s * s),
                    ]);
                }
                canvas.polyline(&lower, width * 0.8, color, alpha * 0.85);
            }
        }
    }
    true
}

struct BrowShapeProfile {
    arch: f32,
    peak: f32,
    tail_drop: f32,
}

fn brow_profile(shape: BrowShape) -> BrowShapeProfile {
    match shape {
        BrowShape::None | BrowShape::Straight => BrowShapeProfile {
            arch: 0.004,
            peak: 0.55,
            tail_drop: 0.0,
        },
        BrowShape::Arch => BrowShapeProfile {
            arch: 0.016,
            peak: 0.62,
            tail_drop: 0.002,
        },
        BrowShape::GentleArch => BrowShapeProfile {
            arch: 0.010,
            peak: 0.58,
            tail_drop: 0.001,
        },
        BrowShape::Round => BrowShapeProfile {
            arch: 0.014,
            peak: 0.50,
            tail_drop: 0.003,
        },
        BrowShape::Angled => BrowShapeProfile {
            arch: 0.012,
            peak: 0.72,
            tail_drop: -0.004,
        },
        BrowShape::Flat => BrowShapeProfile {
            arch: 0.002,
            peak: 0.55,
            tail_drop: 0.0,
        },
        BrowShape::Willow => BrowShapeProfile {
            arch: 0.011,
            peak: 0.44,
            tail_drop: 0.004,
        },
        BrowShape::Sword => BrowShapeProfile {
            arch: 0.009,
            peak: 0.74,
            tail_drop: -0.005,
        },
        BrowShape::Crescent => BrowShapeProfile {
            arch: 0.013,
            peak: 0.50,
            tail_drop: 0.007,
        },
    }
}

fn paint_brow(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(brow) = spec.brow.as_ref() else {
        return false;
    };
    if brow.shape == BrowShape::None {
        return false;
    }
    let profile = brow_profile(brow.shape);
    let color = color_of(brow.tint, [46, 32, 28]);
    let skin = {
        let samples = [map.nose_uv, map.forehead_uv, map.cheek_uv[0]];
        let mut sum = [0.0f32; 3];
        for s in samples {
            let c = canvas.sample(s);
            for k in 0..3 {
                sum[k] += c[k] / 3.0;
            }
        }
        sum
    };
    let texture = brow.texture.as_deref().and_then(load_texture);
    let half_len_base = 0.030 + brow.length.clamp(0.0, 1.0) * 0.045;
    let height_shift = (brow.height.clamp(0.0, 1.0) - 0.5) * 0.050;
    let off_y_shift = (brow.off_y.clamp(0.0, 1.0) - 0.5) * 0.040;
    let gap_shift = (brow.gap.clamp(0.0, 1.0) - 0.5) * 0.050;
    let tilt = (brow.tilt.clamp(0.0, 1.0) - 0.5) * 0.042;
    let peak_shift = (brow.peak.clamp(0.0, 1.0) - 0.5) * 0.60;
    let density = brow.density.clamp(0.0, 1.0);
    let off_z = brow.off_z.clamp(0.0, 1.0);
    let erase = brow.erase_base.clamp(0.0, 1.0);
    let radius = (0.0020 + brow.thickness.clamp(0.0, 1.0) * 0.010) * (1.0 + (off_z - 0.5) * 0.5);
    let alpha_base = (0.45 + 0.55 * density) * (1.0 + (off_z - 0.5) * 0.35);
    for (side, center) in map.brow_uv.iter().enumerate() {
        let center = *center;
        let outer = if center[0] < 0.5 { -1.0 } else { 1.0 };
        let base_u = center[0] + outer * gap_shift;
        let base_v = center[1] - height_shift - off_y_shift;
        if erase > 1e-4 {
            let rx = half_len_base * 1.25 + 0.012;
            let ry = radius * 2.6 + 0.008;
            let x0 = (((base_u - rx) * canvas.width_f()).floor().max(0.0)) as usize;
            let x1 = (((base_u + rx) * canvas.width_f())
                .ceil()
                .min(canvas.w as f32) as usize)
                .min(canvas.w);
            let y0 = (((base_v - ry) * canvas.height_f()).floor().max(0.0)) as usize;
            let y1 = (((base_v + ry) * canvas.height_f())
                .ceil()
                .min(canvas.h as f32) as usize)
                .min(canvas.h);
            for y in y0..y1 {
                let v = (y as f32 + 0.5) / canvas.height_f();
                let dv = (v - base_v) / ry;
                for x in x0..x1 {
                    let u = (x as f32 + 0.5) / canvas.width_f();
                    let du = (u - base_u) / rx;
                    let d = (du * du + dv * dv).sqrt();
                    if d >= 1.0 {
                        continue;
                    }
                    let mask = (1.0 - d).min(1.0) * 0.9;
                    canvas.blend_at(x, y, skin, erase * mask);
                }
            }
        }
        let samples = 96usize;
        for i in 0..samples {
            let t = (i as f32 + 0.5) / samples as f32 * 2.0 - 1.0;
            let s = (t + 1.0) * 0.5;
            let hash = hash01(s * 97.3, side as f32, 13);
            if density < 0.95 && hash > 0.25 + density * 0.75 {
                continue;
            }
            let peak_s = (profile.peak + peak_shift).clamp(0.1, 0.9);
            let width_s = if brow.shape == BrowShape::Round {
                0.34
            } else {
                0.26
            };
            let arch = profile.arch * (-((s - peak_s).abs() / width_s).powf(1.6)).exp();
            let tail = profile.tail_drop * (s - 0.6).max(0.0) * 2.0;
            let u = base_u + outer * t * half_len_base;
            let v = base_v - arch + tilt * t * outer + tail;
            let taper = (1.0 - (t.abs()).powi(3)).max(0.18);
            let mut r = radius * taper;
            let mut alpha = alpha_base * (0.55 + 0.45 * hash);
            if let Some((tw, th, tex)) = texture.as_ref() {
                let tx = (s * (*tw as f32 - 1.0)) as usize;
                let ty = ((0.5 + 0.1 * t) * (*th as f32 - 1.0)) as usize;
                let p = tex[ty.min(*th - 1) * *tw + tx.min(*tw - 1)];
                let luma = (p[0] + p[1] + p[2]) / 3.0;
                alpha *= 0.45 + 0.55 * luma * p[3];
                r *= 0.85 + 0.30 * luma;
            }
            canvas.ellipse(clamp_uv([u, v]), r, r * 0.78, color, alpha, 0.65);
        }
    }
    true
}

fn paint_lashes(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(lash) = spec.lashes.as_ref() else {
        return false;
    };
    if lash.style == LashStyle::None {
        return false;
    }
    let (style_len, style_curl, style_count, lower) = match lash.style {
        LashStyle::None => return false,
        LashStyle::Natural => (1.0f32, 0.55f32, 1.0f32, false),
        LashStyle::Long => (1.38, 0.48, 0.95, false),
        LashStyle::Curl => (1.08, 1.20, 0.90, false),
        LashStyle::Doll => (1.25, 0.95, 1.15, true),
        LashStyle::Anime => (1.55, 0.90, 1.35, true),
    };
    let color = color_of(lash.tint, [18, 15, 16]);
    let density = lash.density.clamp(0.0, 1.0);
    let count = ((8.0 + density * 26.0) * style_count).round().max(4.0) as usize;
    let base_len = (0.006 + lash.length.clamp(0.0, 1.0) * 0.016) * style_len;
    let curl = (lash.curl.clamp(0.0, 1.0) * style_curl).clamp(0.0, 1.5);
    let width = 0.0005 + lash.thickness.clamp(0.0, 1.0) * 0.0014;
    for side in 0..2 {
        let center = map.eye_uv[side];
        let half_w = map.eye_half[0].max(0.03);
        let half_h = map.eye_half[1].max(0.002);
        let outer = if center[0] < 0.5 { -1.0 } else { 1.0 };
        for i in 0..count {
            let s = (i as f32 + 0.5) / count as f32 * 2.0 - 1.0;
            let root = [
                center[0] + s * half_w * 0.96,
                center[1] - half_h * (1.0 - 0.25 * s * s),
            ];
            let fan = s * 0.75 + outer * 0.15;
            let length = base_len * (0.72 + 0.4 * (1.0 - s * s));
            let mid = [root[0] + fan * length * 0.10, root[1] - length * 0.55];
            let tip = [
                root[0] + fan * length * (0.28 + 0.45 * curl),
                root[1] - length * (0.85 - 0.22 * curl),
            ];
            let mut prev = root;
            for step in 1..=5 {
                let t = step as f32 / 5.0;
                let omt = 1.0 - t;
                let q = [
                    omt * omt * root[0] + 2.0 * omt * t * mid[0] + t * t * tip[0],
                    omt * omt * root[1] + 2.0 * omt * t * mid[1] + t * t * tip[1],
                ];
                canvas.capsule(prev, q, width * (1.0 - 0.5 * t), color, 0.88);
                prev = q;
            }
        }
        if lower {
            for i in 0..4 {
                let s = (i as f32 + 0.5) / 4.0 * 2.0 - 1.0;
                let root = [
                    center[0] + s * half_w * 0.85,
                    center[1] + half_h * (1.0 - 0.25 * s * s),
                ];
                let tip = [root[0] + s * 0.004, root[1] + base_len * 0.35];
                canvas.capsule(root, tip, width * 0.7, color, 0.72);
            }
        }
    }
    true
}
