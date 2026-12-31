//! 面部细节贴图层（前半）：皮肤纹理 / 雀斑 / 泪痣 / 唇纹 / 腮红 / 面纹 / 纹身 / 伤痕。
//!
//! 所有绘制都在 [`FaceDetailMap`] 给出的归一化 UV 锚点上完成，与脸皮贴图分辨率无关。

use glam::Vec2;
use nh_customize::{
    DetailRegion, DetailSpec, FaceMarkPreset, LipFrame, MoleAnchor, MoleSide, ScarPreset,
    TattooPreset,
};

use crate::detail_draw::{hash01, value_noise, Canvas};
use crate::detail_map::FaceDetailMap;

pub(super) fn color_of(tint: Option<[u8; 3]>, default: [u8; 3]) -> [f32; 3] {
    let c = tint.unwrap_or(default);
    [f32::from(c[0]), f32::from(c[1]), f32::from(c[2])]
}

pub(super) fn clamp_uv(uv: [f32; 2]) -> [f32; 2] {
    [uv[0].clamp(0.0, 1.0), uv[1].clamp(0.0, 1.0)]
}

pub(super) fn paint_base_layers(
    canvas: &mut Canvas<'_>,
    spec: &DetailSpec,
    map: &FaceDetailMap,
    lip_frame: LipFrame,
    applied: &mut Vec<&'static str>,
) {
    macro_rules! layer {
        ($key:literal, $call:expr) => {
            if $call {
                applied.push($key);
            }
        };
    }
    layer!("skin_texture", paint_skin_texture(canvas, spec, map));
    layer!("freckles", paint_freckles(canvas, spec, map));
    layer!("mole", paint_mole(canvas, spec, map, lip_frame));
    layer!("lip_lines", paint_lip_lines(canvas, spec, lip_frame));
    layer!("blush", paint_blush(canvas, spec, map));
    layer!("face_mark", paint_face_mark(canvas, spec, map));
    layer!("tattoo", paint_tattoo(canvas, spec, map));
    layer!("scar", paint_scar(canvas, spec, map));
}
fn face_bounds(map: &FaceDetailMap, lip_frame: LipFrame) -> (f32, f32, f32, f32) {
    let eye_v = (map.eye_uv[0][1] + map.eye_uv[1][1]) * 0.5;
    let top = (eye_v - 0.30).max(0.0);
    let bottom = (lip_frame.center.y + lip_frame.lower + 0.16).min(1.0);
    (0.20, 0.80, top, bottom)
}

fn paint_skin_texture(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(st) = spec.skin_texture else {
        return false;
    };
    if st.intensity <= 1e-4 {
        return false;
    }
    let scale = st.scale.clamp(0.01, 100.0);
    let (u0, u1, v0, v1) = face_bounds(map, LipFrame::base());
    let x0 = (u0 * canvas.width_f()) as usize;
    let x1 = ((u1 * canvas.width_f()) as usize).min(canvas.w);
    let y0 = (v0 * canvas.height_f()) as usize;
    let y1 = ((v1 * canvas.height_f()) as usize).min(canvas.h);
    let freq = 6.0 + scale * 3.0;
    for y in y0..y1 {
        let v = (y as f32 + 0.5) / canvas.height_f();
        for x in x0..x1 {
            let u = (x as f32 + 0.5) / canvas.width_f();
            let n = value_noise(u * freq, v * freq, 7);
            let delta = (n - 0.5) * 2.0 * st.intensity * 22.0;
            let i = canvas.index(x, y);
            for c in 0..3 {
                let value = canvas.rgba[i + c] as f32 + delta;
                canvas.rgba[i + c] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    true
}

pub(super) fn region_spots(
    regions: &[DetailRegion],
    defaults: &[DetailRegion],
    map: &FaceDetailMap,
) -> Vec<(usize, DetailRegion, [f32; 2], f32, f32)> {
    let chosen: &[DetailRegion] = if regions.is_empty() {
        defaults
    } else {
        regions
    };
    let mut out = Vec::new();
    for region in chosen {
        match region {
            DetailRegion::Cheek => {
                for (side, center) in map.cheek_uv.iter().enumerate() {
                    out.push((side, *region, *center, 0.075, 0.055));
                }
            }
            DetailRegion::Nose => out.push((0, *region, map.nose_uv, 0.035, 0.03)),
            DetailRegion::Forehead => out.push((0, *region, map.forehead_uv, 0.16, 0.065)),
            DetailRegion::FullFace => {
                let eye_v = (map.eye_uv[0][1] + map.eye_uv[1][1]) * 0.5;
                out.push((0, *region, [0.5, eye_v + 0.05], 0.24, 0.25));
            }
            DetailRegion::Eye => {
                for (side, center) in map.eye_uv.iter().enumerate() {
                    out.push((side, *region, *center, 0.06, 0.035));
                }
            }
        }
    }
    out
}

fn paint_freckles(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(f) = spec.freckles.as_ref() else {
        return false;
    };
    if f.density <= 1e-4 {
        return false;
    }
    let color = color_of(f.tint, [124, 78, 58]);
    let size = f.size.clamp(0.0, 1.0);
    let spacing = 0.026 - 0.012 * size;
    let radius = 0.0012 + size * 0.0038;
    let spots = region_spots(&f.regions, &[DetailRegion::Cheek, DetailRegion::Nose], map);
    for (side, _, center, rx, ry) in spots {
        let seed_base = if f.asymmetry > 1e-4 && side == 1 {
            100 + (f.asymmetry.clamp(0.0, 1.0) * 4096.0) as u32
        } else {
            100
        };
        let nx = (rx / spacing).ceil() as i32;
        let ny = (ry / spacing).ceil() as i32;
        for gy in -ny..=ny {
            for gx in -nx..=nx {
                let presence = hash01(gx as f32, gy as f32, seed_base + 1);
                if presence >= f.density {
                    continue;
                }
                let jx = hash01(gx as f32 + 0.37, gy as f32 + 0.11, seed_base + 2) - 0.5;
                let jy = hash01(gx as f32 + 0.71, gy as f32 + 0.53, seed_base + 3) - 0.5;
                let du = (gx as f32 + jx * 0.8) * spacing;
                let dv = (gy as f32 + jy * 0.8) * spacing;
                if (du / rx).powi(2) + (dv / ry).powi(2) > 1.0 {
                    continue;
                }
                let r = radius * (0.7 + 0.6 * hash01(gx as f32, gy as f32, seed_base + 4));
                let pos = clamp_uv([center[0] + du, center[1] + dv]);
                canvas.ellipse(pos, r, r, color, 0.62, 0.55);
            }
        }
    }
    true
}

fn paint_mole(
    canvas: &mut Canvas<'_>,
    spec: &DetailSpec,
    map: &FaceDetailMap,
    lip: LipFrame,
) -> bool {
    let Some(m) = spec.mole else {
        return false;
    };
    let color = color_of(m.tint, [70, 42, 34]);
    let sides: Vec<usize> = match m.side {
        MoleSide::Left => vec![0],
        MoleSide::Right => vec![1],
        MoleSide::Both => vec![0, 1],
    };
    let radius = 0.0025 + m.size.clamp(0.0, 1.0) * 0.006;
    for side in sides {
        let outer = if map.eye_uv[side][0] < 0.5 { -1.0 } else { 1.0 };
        let uv = match m.anchor {
            MoleAnchor::UnderEye => [
                map.eye_uv[side][0] + outer * 0.018,
                map.eye_uv[side][1] + 0.024,
            ],
            MoleAnchor::Cheek => map.cheek_uv[side],
            MoleAnchor::LipCorner => [
                lip.center.x + outer * lip.half_width * 1.06,
                lip.center.y + 0.004,
            ],
            MoleAnchor::BrowTail => [
                map.brow_uv[side][0] + outer * 0.052,
                map.brow_uv[side][1] + 0.004,
            ],
        };
        canvas.ellipse(clamp_uv(uv), radius, radius, color, 0.92, 0.35);
    }
    true
}

fn paint_lip_lines(canvas: &mut Canvas<'_>, spec: &DetailSpec, lip: LipFrame) -> bool {
    let Some(lines) = spec.lip_lines.as_ref() else {
        return false;
    };
    if lines.intensity <= 1e-4 || !lip.is_valid() {
        return false;
    }
    let color = color_of(lines.tint, [128, 56, 62]);
    let rx = lip.half_width + 0.004;
    let ry = lip.upper.max(lip.lower) + 0.006;
    let x0 = ((lip.center.x - rx) * canvas.width_f()).floor().max(0.0) as usize;
    let x1 = (((lip.center.x + rx) * canvas.width_f())
        .ceil()
        .min(canvas.w as f32) as usize)
        .min(canvas.w);
    let y0 = ((lip.center.y - ry) * canvas.height_f()).floor().max(0.0) as usize;
    let y1 = (((lip.center.y + ry) * canvas.height_f())
        .ceil()
        .min(canvas.h as f32) as usize)
        .min(canvas.h);
    for y in y0..y1 {
        let v = (y as f32 + 0.5) / canvas.height_f();
        for x in x0..x1 {
            let u = (x as f32 + 0.5) / canvas.width_f();
            let weight = lip.weight(Vec2::new(u, v));
            if weight <= 0.01 {
                continue;
            }
            let wave = (u * 2200.0 + (v * 90.0).sin() * 0.6).sin() * 0.5 + 0.5;
            let fine = value_noise(u * 380.0, v * 110.0, 31);
            let alpha = lines.intensity.clamp(0.0, 1.0)
                * weight
                * (0.25 + 0.50 * wave * wave)
                * (0.6 + 0.4 * fine);
            canvas.blend_at(x, y, color, alpha);
        }
    }
    true
}

fn paint_blush(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(b) = spec.blush.as_ref() else {
        return false;
    };
    if b.intensity <= 1e-4 {
        return false;
    }
    let color = color_of(b.tint, [228, 132, 126]);
    let spots = region_spots(&b.regions, &[DetailRegion::Cheek], map);
    for (_, _, center, rx, ry) in spots {
        canvas.ellipse(
            center,
            rx * 1.15,
            ry * 1.15,
            color,
            b.intensity.clamp(0.0, 1.0) * 0.52,
            0.95,
        );
    }
    true
}

/// 读取自定义贴图并转成 (宽, 高, 每像素 RGBA 0..1)；路径无效返回 `None`。
pub(super) fn load_texture(path: &str) -> Option<(usize, usize, Vec<[f32; 4]>)> {
    let image = image::open(path).ok()?.to_rgba8();
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for p in image.pixels() {
        let [r, g, b, a] = p.0;
        pixels.push([
            r as f32 / 255.0,
            g as f32 / 255.0,
            b as f32 / 255.0,
            a as f32 / 255.0,
        ]);
    }
    Some((w as usize, h as usize, pixels))
}

/// 把自定义贴图按中心 + 半宽/半高贴到 UV 区域；透明度乘 `opacity`。
fn stamp_texture(
    canvas: &mut Canvas<'_>,
    center: [f32; 2],
    rx: f32,
    ry: f32,
    opacity: f32,
    tex: &(usize, usize, Vec<[f32; 4]>),
) {
    let (tw, th, pixels) = tex;
    if *tw == 0 || *th == 0 || opacity <= 1.0 / 512.0 {
        return;
    }
    let x0 = ((center[0] - rx) * canvas.width_f()).floor().max(0.0) as usize;
    let x1 = (((center[0] + rx) * canvas.width_f())
        .ceil()
        .min(canvas.w as f32) as usize)
        .min(canvas.w);
    let y0 = ((center[1] - ry) * canvas.height_f()).floor().max(0.0) as usize;
    let y1 = (((center[1] + ry) * canvas.height_f())
        .ceil()
        .min(canvas.h as f32) as usize)
        .min(canvas.h);
    for y in y0..y1 {
        let v = (y as f32 + 0.5) / canvas.height_f();
        let ty = ((v - (center[1] - ry)) / (2.0 * ry) * *th as f32) as isize;
        if ty < 0 || ty >= *th as isize {
            continue;
        }
        for x in x0..x1 {
            let u = (x as f32 + 0.5) / canvas.width_f();
            let tx = ((u - (center[0] - rx)) / (2.0 * rx) * *tw as f32) as isize;
            if tx < 0 || tx >= *tw as isize {
                continue;
            }
            let p = pixels[ty as usize * *tw + tx as usize];
            canvas.blend_at(
                x,
                y,
                [p[0] * 255.0, p[1] * 255.0, p[2] * 255.0],
                p[3] * opacity,
            );
        }
    }
}

fn paint_face_mark(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(mark) = spec.face_mark.as_ref() else {
        return false;
    };
    if mark.preset == FaceMarkPreset::None || mark.opacity <= 1e-4 {
        return false;
    }
    let center = map.cheek_uv[1];
    let opacity = mark.opacity.clamp(0.0, 1.0);
    let color = [58.0, 34.0, 30.0];
    match mark.preset {
        FaceMarkPreset::None => return false,
        FaceMarkPreset::Tribal => {
            let rx = 0.052;
            let ry = 0.046;
            for k in 0..4 {
                let t = k as f32 / 3.0 - 0.5;
                let a = [center[0] - rx * 0.8, center[1] + t * ry * 1.4];
                let b = [center[0] + rx * 0.8, center[1] + t * ry * 1.4 - 0.010];
                canvas.capsule(a, b, 0.0032, color, opacity * 0.82);
            }
            canvas.polyline(
                &[
                    [center[0] - rx * 0.6, center[1] + ry * 0.7],
                    [center[0] - rx * 0.2, center[1] + ry * 0.25],
                    [center[0] + rx * 0.25, center[1] + ry * 0.55],
                    [center[0] + rx * 0.7, center[1] + ry * 0.05],
                ],
                0.0026,
                color,
                opacity * 0.8,
            );
        }
        FaceMarkPreset::Flame => {
            let rx = 0.050;
            let ry = 0.056;
            let x0 = ((center[0] - rx) * canvas.width_f()).floor().max(0.0) as usize;
            let x1 = (((center[0] + rx) * canvas.width_f())
                .ceil()
                .min(canvas.w as f32) as usize)
                .min(canvas.w);
            let y0 = ((center[1] - ry) * canvas.height_f()).floor().max(0.0) as usize;
            let y1 = (((center[1] + ry) * canvas.height_f())
                .ceil()
                .min(canvas.h as f32) as usize)
                .min(canvas.h);
            for y in y0..y1 {
                let v = (y as f32 + 0.5) / canvas.height_f();
                let dv = (v - center[1]) / ry;
                for x in x0..x1 {
                    let u = (x as f32 + 0.5) / canvas.width_f();
                    let du = (u - center[0]) / rx;
                    if du * du + dv * dv >= 1.0 {
                        continue;
                    }
                    let angle = du.atan2(dv + 0.35);
                    let tongue = (angle * 5.0).sin() * 0.5 + 0.5;
                    let radial = 1.0 - (du * du + dv * dv).sqrt();
                    if tongue * radial > 0.18 {
                        canvas.blend_at(x, y, color, opacity * 0.78 * radial.min(1.0));
                    }
                }
            }
        }
        FaceMarkPreset::Custom => {
            if let Some(tex) = mark.texture.as_deref().and_then(load_texture) {
                stamp_texture(canvas, center, 0.055, 0.060, opacity, &tex);
            } else {
                canvas.ellipse(center, 0.035, 0.04, color, opacity * 0.45, 0.8);
            }
        }
    }
    true
}

fn paint_tattoo(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(t) = spec.tattoo.as_ref() else {
        return false;
    };
    if t.preset == TattooPreset::None || t.opacity <= 1e-4 {
        return false;
    }
    let opacity = t.opacity.clamp(0.0, 1.0);
    let coverage = t.coverage.clamp(0.0, 1.0);
    let scale = 0.45 + 0.75 * coverage;
    let color = [44.0, 48.0, 62.0];
    let center = map.cheek_uv[1];
    let rx = 0.058 * scale + 0.015;
    let ry = 0.050 * scale + 0.015;
    match t.preset {
        TattooPreset::None => return false,
        TattooPreset::Tribal => {
            for k in 0..5 {
                let t0 = k as f32 / 4.0 - 0.5;
                let a = [center[0] - rx, center[1] + t0 * ry * 1.5];
                let b = [center[0] + rx, center[1] + t0 * ry * 1.1 - 0.012];
                canvas.capsule(a, b, 0.0028, color, opacity * 0.78);
                let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5 + (t0 * 0.015)];
                canvas.capsule(
                    mid,
                    [mid[0] + rx * 0.45, mid[1] - 0.018],
                    0.002,
                    color,
                    opacity * 0.7,
                );
            }
        }
        TattooPreset::Sleeve => {
            let x0 = ((center[0] - rx) * canvas.width_f()).floor().max(0.0) as usize;
            let x1 = (((center[0] + rx) * canvas.width_f())
                .ceil()
                .min(canvas.w as f32) as usize)
                .min(canvas.w);
            let y0 = ((center[1] - ry) * canvas.height_f()).floor().max(0.0) as usize;
            let y1 = (((center[1] + ry) * canvas.height_f())
                .ceil()
                .min(canvas.h as f32) as usize)
                .min(canvas.h);
            let freq = 220.0 / scale;
            for y in y0..y1 {
                let v = (y as f32 + 0.5) / canvas.height_f();
                let dv = (v - center[1]) / ry;
                for x in x0..x1 {
                    let u = (x as f32 + 0.5) / canvas.width_f();
                    let du = (u - center[0]) / rx;
                    let r = (du * du + dv * dv).sqrt();
                    if r >= 1.0 {
                        continue;
                    }
                    let swirl = ((du * freq).sin() * (dv * freq).cos()).abs();
                    if swirl > 0.35 && ((u * 2.0 + v * 3.0) * 26.0).sin() > -0.65 {
                        canvas.blend_at(x, y, color, opacity * 0.68 * (1.0 - r));
                    }
                }
            }
        }
        TattooPreset::Script => {
            let rows = 3usize + (coverage * 3.0) as usize;
            let x0 = ((center[0] - rx) * canvas.width_f()).floor().max(0.0) as usize;
            let x1 = (((center[0] + rx) * canvas.width_f())
                .ceil()
                .min(canvas.w as f32) as usize)
                .min(canvas.w);
            for row in 0..rows {
                let y = center[1] - ry * 0.7 + (row as f32 / rows.max(1) as f32) * ry * 1.4;
                let mut x = x0;
                while x + 2 < x1 {
                    let u = (x as f32 + 0.5) / canvas.width_f();
                    let w = (0.012 + hash01(row as f32, u * 100.0, 51) * 0.018) * scale;
                    let glyph_end = x + (w * canvas.width_f()) as usize;
                    let glyph_end = glyph_end.min(x1);
                    let accent = hash01(row as f32, u * 73.0, 53) > 0.4;
                    if accent {
                        canvas.capsule(
                            [u, y - 0.010],
                            [
                                u + w * 0.5,
                                y - 0.010 + 0.021 * hash01(row as f32, u * 37.0, 55),
                            ],
                            0.0018,
                            color,
                            opacity * 0.72,
                        );
                    }
                    x = glyph_end + (0.008 * canvas.width_f() * scale) as usize;
                }
            }
        }
        TattooPreset::Custom => {
            if let Some(tex) = t.texture.as_deref().and_then(load_texture) {
                stamp_texture(canvas, center, rx, ry, opacity, &tex);
            } else {
                for k in 0..3 {
                    let off = (k as f32 - 1.0) * 0.018 * scale;
                    canvas.capsule(
                        [center[0] - rx, center[1] + off],
                        [center[0] + rx, center[1] - off * 0.6],
                        0.0026,
                        color,
                        opacity * 0.7,
                    );
                }
            }
        }
    }
    true
}

fn paint_scar(canvas: &mut Canvas<'_>, spec: &DetailSpec, map: &FaceDetailMap) -> bool {
    let Some(scar) = spec.scar.as_ref() else {
        return false;
    };
    if scar.preset == ScarPreset::None || scar.opacity <= 1e-4 {
        return false;
    }
    let opacity = scar.opacity.clamp(0.0, 1.0);
    let (default_color,) = match scar.preset {
        ScarPreset::Burn => ([136, 82, 104],),
        _ => ([152, 72, 66],),
    };
    let color = color_of(scar.tint, default_color);
    let spots = region_spots(&scar.regions, &[DetailRegion::Cheek], map);
    for (_, _, center, rx, ry) in spots {
        match scar.preset {
            ScarPreset::None => return false,
            ScarPreset::Cut => {
                canvas.capsule(
                    [center[0] - rx * 0.4, center[1] - ry * 0.35],
                    [center[0] + rx * 0.38, center[1] + ry * 0.32],
                    0.0013,
                    color,
                    opacity * 0.9,
                );
            }
            ScarPreset::Slash => {
                canvas.capsule(
                    [center[0] - rx * 0.55, center[1] - ry * 0.5],
                    [center[0] + rx * 0.55, center[1] + ry * 0.45],
                    0.0030,
                    color,
                    opacity * 0.86,
                );
                canvas.capsule(
                    [center[0] - rx * 0.5, center[1] - ry * 0.42],
                    [center[0] + rx * 0.5, center[1] + ry * 0.38],
                    0.0011,
                    [
                        min_channel(color[0] * 1.12),
                        color[1] * 1.1,
                        color[2] * 1.08,
                    ],
                    opacity * 0.7,
                );
            }
            ScarPreset::Cross => {
                canvas.capsule(
                    [center[0] - rx * 0.38, center[1] - ry * 0.35],
                    [center[0] + rx * 0.38, center[1] + ry * 0.35],
                    0.0018,
                    color,
                    opacity * 0.88,
                );
                canvas.capsule(
                    [center[0] + rx * 0.38, center[1] - ry * 0.35],
                    [center[0] - rx * 0.38, center[1] + ry * 0.35],
                    0.0018,
                    color,
                    opacity * 0.88,
                );
            }
            ScarPreset::Burn => {
                let x0 = ((center[0] - rx * 0.8) * canvas.width_f()).floor().max(0.0) as usize;
                let x1 = (((center[0] + rx * 0.8) * canvas.width_f())
                    .ceil()
                    .min(canvas.w as f32) as usize)
                    .min(canvas.w);
                let y0 = ((center[1] - ry * 0.8) * canvas.height_f())
                    .floor()
                    .max(0.0) as usize;
                let y1 = (((center[1] + ry * 0.8) * canvas.height_f())
                    .ceil()
                    .min(canvas.h as f32) as usize)
                    .min(canvas.h);
                for y in y0..y1 {
                    let v = (y as f32 + 0.5) / canvas.height_f();
                    for x in x0..x1 {
                        let u = (x as f32 + 0.5) / canvas.width_f();
                        let du = (u - center[0]) / (rx * 0.8);
                        let dv = (v - center[1]) / (ry * 0.8);
                        let n = value_noise(u * 180.0, v * 180.0, 71);
                        let edge = 1.0 - (du * du + dv * dv).sqrt();
                        if edge > 0.0 && n > 0.38 {
                            canvas.blend_at(x, y, color, opacity * 0.75 * edge.min(1.0));
                        }
                    }
                }
            }
            ScarPreset::Custom => {
                if let Some(tex) = scar.texture.as_deref().and_then(load_texture) {
                    stamp_texture(canvas, center, rx * 0.8, ry * 0.8, opacity, &tex);
                } else {
                    canvas.capsule(
                        [center[0] - rx * 0.3, center[1]],
                        [center[0] + rx * 0.3, center[1]],
                        0.0024,
                        color,
                        opacity * 0.8,
                    );
                }
            }
        }
    }
    true
}

fn min_channel(v: f32) -> f32 {
    v.min(255.0)
}
