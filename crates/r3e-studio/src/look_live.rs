//! 实时外观预览（瞳色 / 肤色）：从预处理副本抽取源图与皮肤材质清单，
//! 参数变化时即时重绘眼贴图 / 改写皮肤材质因子并推给视口。
//!
//! 瞳色与烘焙 `nh_io::bake_eye_texture` 共用 `EyePaint::shade_iris/shade_sclera`
//! 同一套着色函数，只是输出直接给视口当 RGBA 贴图、不编码不进 GLB。
//! 肤色走 `baseColorFactor` 乘法（线性空间与烘焙逐像素染色等价），不重解码大图。

use std::time::{Duration, Instant};

use glam::{Vec2, Vec3};
use nh_customize::{linear_to_srgb, srgb_to_linear, EyeFrame};
use nh_io::glb::GlbFile;
use nh_io::{EyeSlotRole, EyeSlotTarget, EyeTintSpec};
use r3e_tool_kit::eframe::egui;

use crate::eye_detect::{self, EyeSlot};

/// 贴图空间里虹膜包围盒的额外余量（与 `nh-io` 烘焙一致）。
const BOX_PAD: f32 = 1.40;

/// 实时瞳色所需的一张眼球源贴图 + 识别结果。
pub struct EyeLiveSource {
    /// 需要随贴图一起切换的材质名（与烘焙选中范围一致）。
    pub material_names: Vec<String>,
    pub width: u32,
    pub height: u32,
    /// RGB8 源图（已按 `restore_eye_source` 回指后的底图）。
    pub rgb: Vec<u8>,
    pub frame: EyeFrame,
    pub slots: Vec<EyeSlotTarget>,
}

impl EyeLiveSource {
    pub fn to_json(&self) -> serde_json::Value {
        let slots: Vec<serde_json::Value> = self
            .slots
            .iter()
            .map(|slot| {
                serde_json::json!({
                    "material": slot.material,
                    "role": slot.role.as_contract(),
                })
            })
            .collect();
        serde_json::json!({
            "materials": self.material_names,
            "width": self.width,
            "height": self.height,
            "frame": {
                "centers": self.frame.centers,
                "count": self.frame.count,
                "radius": self.frame.radius,
                "pupil_ratio": self.frame.pupil_ratio,
                "ref_lum": self.frame.ref_lum,
                "whole_eye": self.frame.whole_eye,
                "pupil_uv_limit": self.frame.pupil_uv_limit,
                "iris_uv_min": self.frame.iris_uv_min,
            },
            "slots": slots,
        })
    }

    /// 从侧车元数据 + 原始字节还原；尺寸或字节数对不上返回 `None`。
    pub fn from_json(meta: &serde_json::Value, rgb: Vec<u8>) -> Option<Self> {
        let width = meta.get("width")?.as_u64()? as u32;
        let height = meta.get("height")?.as_u64()? as u32;
        if rgb.len() != width as usize * height as usize * 3 {
            return None;
        }
        let material_names: Vec<String> = meta
            .get("materials")?
            .as_array()?
            .iter()
            .filter_map(|row| row.as_str().map(str::to_owned))
            .collect();
        let frame_json = meta.get("frame")?;
        let mut centers = [[0.0f32; 2]; 4];
        for (slot, pair) in centers
            .iter_mut()
            .zip(frame_json.get("centers")?.as_array()?.iter())
        {
            let pair = pair.as_array()?;
            if pair.len() >= 2 {
                slot[0] = pair[0].as_f64()? as f32;
                slot[1] = pair[1].as_f64()? as f32;
            }
        }
        let frame = EyeFrame {
            centers,
            count: frame_json.get("count")?.as_u64()? as u8,
            radius: frame_json.get("radius")?.as_f64()? as f32,
            pupil_ratio: frame_json.get("pupil_ratio")?.as_f64()? as f32,
            ref_lum: frame_json.get("ref_lum")?.as_f64()? as f32,
            whole_eye: frame_json.get("whole_eye")?.as_bool()?,
            pupil_uv_limit: frame_json
                .get("pupil_uv_limit")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
            iris_uv_min: frame_json
                .get("iris_uv_min")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32,
        };
        let mut slots = Vec::new();
        for row in meta.get("slots")?.as_array()? {
            let material = row.get("material")?.as_u64()? as usize;
            let role = match row.get("role")?.as_str()? {
                "iris" => EyeSlotRole::Iris,
                "sclera" => EyeSlotRole::Sclera,
                "pupil" => EyeSlotRole::Pupil,
                _ => return None,
            };
            slots.push(EyeSlotTarget { material, role });
        }
        Some(Self {
            material_names,
            width,
            height,
            rgb,
            frame,
            slots,
        })
    }
}

/// 一次抽取的实时外观源数据。
pub struct LiveLookSources {
    pub eye: Option<EyeLiveSource>,
    pub skin_materials: Vec<String>,
}

fn material_image(file: &GlbFile, material: usize) -> Option<usize> {
    let texture = file
        .array("materials")
        .get(material)?
        .get("pbrMetallicRoughness")?
        .get("baseColorTexture")?
        .get("index")?
        .as_u64()? as usize;
    file.array("textures")
        .get(texture)?
        .get("source")?
        .as_u64()
        .map(|value| value as usize)
}

fn material_name(file: &GlbFile, material: usize) -> String {
    file.array("materials")
        .get(material)
        .and_then(|m| m.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn role_of(slot: EyeSlot) -> EyeSlotRole {
    match slot {
        EyeSlot::Sclera => EyeSlotRole::Sclera,
        EyeSlot::Iris => EyeSlotRole::Iris,
        EyeSlot::Pupil => EyeSlotRole::Pupil,
    }
}

/// 从（预处理后的）模型抽取实时瞳色 / 肤色所需数据。
pub fn extract_sources(file: &GlbFile) -> LiveLookSources {
    let detect = eye_detect::detect(file);
    let eye = if detect.slots.is_empty() || !detect.frame.is_valid() {
        None
    } else {
        let targets: Vec<EyeSlotTarget> = detect
            .slots
            .iter()
            .map(|(material, slot)| EyeSlotTarget {
                material: usize::from(*material),
                role: role_of(*slot),
            })
            .collect();
        // 与烘焙 source_slot_image 同序：虹膜 → 眼白 → 瞳孔。
        let source_image = [EyeSlotRole::Iris, EyeSlotRole::Sclera, EyeSlotRole::Pupil]
            .into_iter()
            .find_map(|role| {
                targets
                    .iter()
                    .filter(|target| target.role == role)
                    .find_map(|target| material_image(file, target.material))
            });
        source_image.and_then(|image_index| {
            let decoded = eye_detect::decode_image(file, image_index).ok()?;
            let mut rgb = Vec::with_capacity(decoded.width * decoded.height * 3);
            for pixel in &decoded.pixels {
                rgb.extend_from_slice(pixel);
            }
            let material_names: Vec<String> = targets
                .iter()
                .filter(|target| material_image(file, target.material) == Some(image_index))
                .map(|target| material_name(file, target.material))
                .collect();
            if material_names.is_empty() {
                return None;
            }
            Some(EyeLiveSource {
                material_names,
                width: decoded.width as u32,
                height: decoded.height as u32,
                rgb,
                frame: detect.frame,
                slots: targets,
            })
        })
    };
    let exclude: Vec<usize> = detect
        .material_indices()
        .into_iter()
        .map(usize::from)
        .collect();
    let skin_materials = nh_io::classify_skin_materials(&file.json, &file.bin, &exclude)
        .map(|targets| targets.into_iter().map(|target| target.name).collect())
        .unwrap_or_default();
    LiveLookSources {
        eye,
        skin_materials,
    }
}

/// RGB8 → 不透明 RGBA8（关闭瞳色时还原原贴图）。
pub fn plain_rgba(rgb: &[u8]) -> Vec<u8> {
    crate::lip_bake::rgb_to_rgba_parallel(rgb)
}

/// 按瞳色配方重绘眼贴图 RGBA8（单采样；与烘焙的 `paint_eye_pixels` 同算法）。
pub fn paint_eye_rgba(source: &EyeLiveSource, spec: &EyeTintSpec) -> Vec<u8> {
    let (width, height) = (source.width, source.height);
    let frame = &source.frame;
    let paint = spec.paint();
    let wf = width as f32;
    let hf = height as f32;
    let mut boxes: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(frame.count as usize);
    for i in 0..frame.count as usize {
        let cx = frame.centers[i][0].rem_euclid(1.0) * wf;
        let cy = frame.centers[i][1].rem_euclid(1.0) * hf;
        let rx = frame.radius * wf * BOX_PAD;
        let ry = frame.radius * hf * BOX_PAD;
        boxes.push((
            (cx - rx).max(0.0),
            (cy - ry).max(0.0),
            (cx + rx).min(wf),
            (cy + ry).min(hf),
        ));
    }
    let tint_sclera = spec.sclera_mix > 1e-4;
    let out_stride = width as usize * 4;
    let workers = live_workers(height as usize);
    let rows_per = (height as usize).div_ceil(workers).max(1);
    let src = &source.rgb;
    let mut out = vec![0u8; source.rgb.len() / 3 * 4];
    std::thread::scope(|scope| {
        for (chunk_index, chunk) in out.chunks_mut(rows_per * out_stride).enumerate() {
            let y0 = chunk_index * rows_per;
            let boxes = &boxes;
            scope.spawn(move || {
                for (local_row, row) in chunk.chunks_exact_mut(out_stride).enumerate() {
                    let y = (y0 + local_row) as u32;
                    let py = y as f32 + 0.5;
                    let v = py / hf;
                    for x in 0..width {
                        let px = x as f32 + 0.5;
                        let i = ((y * width + x) * 3) as usize;
                        let o = x as usize * 4;
                        let in_box = boxes
                            .iter()
                            .any(|b| px >= b.0 && px <= b.2 && py >= b.1 && py <= b.3);
                        if !in_box && !tint_sclera {
                            row[o] = src[i];
                            row[o + 1] = src[i + 1];
                            row[o + 2] = src[i + 2];
                            row[o + 3] = 255;
                            continue;
                        }
                        let base = Vec3::new(
                            srgb_to_linear(src[i]),
                            srgb_to_linear(src[i + 1]),
                            srgb_to_linear(src[i + 2]),
                        );
                        let sclera = paint.shade_sclera(base);
                        let lin = if in_box {
                            paint.shade_iris(frame, Vec2::new(px / wf, v), sclera)
                        } else {
                            sclera
                        };
                        row[o] = linear_to_srgb(lin.x);
                        row[o + 1] = linear_to_srgb(lin.y);
                        row[o + 2] = linear_to_srgb(lin.z);
                        row[o + 3] = 255;
                    }
                }
            });
        }
    });
    out
}

/// 实时预览可用的并行度（按任务量决定，避免小图起线程）。
fn live_workers(tasks: usize) -> usize {
    if tasks <= 1 {
        return 1;
    }
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    cores.clamp(1, 16).min(tasks)
}

/// 按肤色逐像素染色（`shade_skin_srgb8`），按核数分块并行；4096² 脸皮也能及时响应。
pub fn tint_skin_rgb(rgb: &[u8], tint: nh_customize::SkinTint) -> Vec<u8> {
    let pixels = rgb.len() / 3;
    let workers = live_workers(pixels / 8192);
    if workers <= 1 {
        let mut out = Vec::with_capacity(rgb.len());
        for pixel in rgb.chunks_exact(3) {
            out.extend_from_slice(&nh_customize::shade_skin_srgb8(
                [pixel[0], pixel[1], pixel[2]],
                tint,
            ));
        }
        return out;
    }
    let chunk_pixels = pixels.div_ceil(workers);
    let mut out = vec![0u8; rgb.len()];
    std::thread::scope(|scope| {
        for (index, out_chunk) in out.chunks_mut(chunk_pixels * 3).enumerate() {
            let start = index * chunk_pixels * 3;
            let src = &rgb[start..start + out_chunk.len()];
            scope.spawn(move || {
                for (dst, pixel) in out_chunk.chunks_exact_mut(3).zip(src.chunks_exact(3)) {
                    let shaded =
                        nh_customize::shade_skin_srgb8([pixel[0], pixel[1], pixel[2]], tint);
                    dst.copy_from_slice(&shaded);
                }
            });
        }
    });
    out
}

use crate::app::StudioApp;

/// 外观贴图（眼 / 肤 / 唇）实时重绘的最小间隔：连续拖动色板时合并刷新，
/// 避免每帧重算 4K 贴图并整张回传 GPU 造成卡顿；松手/到达间隔后补上最终值。
const LOOK_LIVE_MIN_INTERVAL: Duration = Duration::from_millis(90);

impl StudioApp {
    /// 参数变化后调度外观实时刷新：距上次不足最小间隔时只在窗口结束后补刷一次。
    pub(crate) fn schedule_look_live(&mut self) {
        if self.live_suppressed {
            self.look_live_pending = false;
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.look_live_last {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < LOOK_LIVE_MIN_INTERVAL {
                self.look_live_pending = true;
                if let Some(ctx) = &self.ui_ctx {
                    ctx.request_repaint_after(LOOK_LIVE_MIN_INTERVAL - elapsed);
                }
                return;
            }
        }
        self.look_live_pending = false;
        self.look_live_last = Some(now);
        self.apply_look_live_now();
    }

    /// 每帧检查是否有被节流推迟的外观刷新（最后一帧参数不会丢）。
    pub(crate) fn flush_look_live(&mut self, ctx: &egui::Context) {
        if !self.look_live_pending || self.live_suppressed {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.look_live_last {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < LOOK_LIVE_MIN_INTERVAL {
                ctx.request_repaint_after(LOOK_LIVE_MIN_INTERVAL - elapsed);
                return;
            }
        }
        self.look_live_pending = false;
        self.look_live_last = Some(now);
        self.apply_look_live_now();
    }

    fn apply_look_live_now(&mut self) {
        self.apply_lip_live();
        self.apply_lip_shape_live();
        self.apply_eye_live();
        self.apply_skin_live();
    }

    /// 把当前瞳色配方实时画进眼贴图并替换视口贴图（与烘焙同一套 `EyePaint`）。
    pub(crate) fn apply_eye_live(&mut self) {
        if self.live_suppressed {
            return;
        }
        let Some(source) = self.eye_source.as_ref() else {
            return;
        };
        let iris_on = crate::detail_paint::iris_active(&self.detail_spec);
        let eye_on = self.recipe.eye.enabled || iris_on;
        let key = if eye_on {
            format!(
                "{:?}|{:?}|{:?}|{}|{:.4}|{}|{:.4}|{}|{:.4}|{:?}",
                self.recipe.eye.iris_srgb,
                self.recipe.eye.pupil_srgb,
                self.recipe.eye.sclera_srgb,
                self.recipe.eye.pupil_follow,
                self.recipe.eye.sclera_mix,
                self.recipe.eye.weave,
                self.recipe.eye.weave_strength,
                self.recipe.eye.form,
                self.recipe.eye.pupil_scale,
                self.detail_spec.iris,
            )
        } else {
            "off".to_owned()
        };
        if self.eye_live_key.as_deref() == Some(key.as_str()) {
            return;
        }
        let rgba = if eye_on {
            let mut spec = self.recipe.eye.tint_spec(source.slots.clone());
            crate::detail_paint::apply_detail_iris(&mut spec, &self.detail_spec);
            paint_eye_rgba(source, &spec)
        } else {
            plain_rgba(&source.rgb)
        };
        match self.viewport.set_material_base_color_rgba(
            &source.material_names,
            source.width,
            source.height,
            rgba,
        ) {
            Ok(updated) if updated > 0 => self.eye_live_key = Some(key),
            Ok(_) => {}
            Err(error) => self.status = format!("瞳色实时预览失败：{error}"),
        }
    }

    /// 实时肤色：把肤色比值乘进皮肤材质的本底色因子（脸皮交给唇色通路逐像素染色）。
    pub(crate) fn apply_skin_live(&mut self) {
        if self.live_suppressed {
            return;
        }
        if self.skin_materials.is_empty() || self.material_base_colors.is_empty() {
            return;
        }
        let tint = self.recipe.skin.tint();
        let key = match &tint {
            Some(tint) => format!(
                "{:?}|{:.4}|{:.4}|{:.4}",
                self.recipe.skin.srgb, tint.ratio[0], tint.ratio[1], tint.ratio[2]
            ),
            None => "default".to_owned(),
        };
        if self.skin_live_key.as_deref() == Some(key.as_str()) {
            return;
        }
        // 脸皮材质由 `apply_lip_live` 按烘焙同序「先肤色逐像素染色、再画唇色」写入贴图，
        // 这里不再乘因子，否则唇色会被肤色因子整体压暗。
        let face_names: Vec<String> = self
            .lip_source
            .as_ref()
            .map(|source| source.material_names.clone())
            .unwrap_or_default();
        let entries: Vec<(String, [f32; 4])> = self
            .skin_materials
            .iter()
            .filter(|name| {
                !face_names
                    .iter()
                    .any(|face| face.eq_ignore_ascii_case(name))
            })
            .filter_map(|name| {
                let (_, base) = self
                    .material_base_colors
                    .iter()
                    .find(|(other, _)| other.eq_ignore_ascii_case(name))?;
                let factor = match &tint {
                    Some(tint) => [
                        (base[0] * tint.ratio[0]).clamp(0.0, 8.0),
                        (base[1] * tint.ratio[1]).clamp(0.0, 8.0),
                        (base[2] * tint.ratio[2]).clamp(0.0, 8.0),
                        base[3],
                    ],
                    None => *base,
                };
                Some((name.clone(), factor))
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        match self.viewport.set_material_base_color_factors(&entries) {
            Ok(updated) if updated > 0 => self.skin_live_key = Some(key),
            Ok(_) => {}
            Err(error) => self.status = format!("肤色实时预览失败：{error}"),
        }
    }

    /// 把当前唇色/唇形实时画进脸皮贴图并替换视口贴图（与烘焙同一套 `LipPaint`）。
    ///
    /// 与烘焙同序：先按肤色逐像素染色（只按肤色缓存，调唇色不重算），再画唇色。
    pub(crate) fn apply_lip_live(&mut self) {
        if self.live_suppressed {
            return;
        }
        let Some(source) = self.lip_source.as_ref() else {
            return;
        };
        let material_names = source.material_names.clone();
        let (width, height) = (source.width, source.height);
        // 用配方原始值组 key（缺省项记 `-` 并带上性别/幅度），几何滑杆拖动时
        // 无需每帧重建整份 face_recipe 就能判定「唇形/唇色没变」。
        let raw = |id: &str| {
            self.recipe
                .face_shape
                .get(id)
                .map_or_else(|| "-".to_owned(), |v| format!("{v:.4}"))
        };
        let skin_key = format!("{:?}", self.recipe.skin.srgb);
        let key = format!(
            "{skin_key}|{:?}|{}|{}|{}|{}|{}|{}|{:.4}|{:?}",
            self.recipe.lip.srgb,
            raw("lip_color"),
            raw("mouth_width"),
            raw("lip_upper_thick"),
            raw("lip_lower_thick"),
            raw("lip_cupid_bow"),
            self.recipe.sex,
            self.recipe.amplitude,
            self.detail_spec,
        );
        if self.lip_live_key.as_deref() == Some(key.as_str()) {
            return;
        }
        let face_values = self.recipe.face_recipe(&self.face_catalog).values;
        if self.lip_tint_key.as_deref() != Some(skin_key.as_str()) || self.lip_tint_rgb.is_none() {
            let tint = self.recipe.skin.tint();
            let tinted: Vec<u8> = {
                let source = self.lip_source.as_ref().expect("已检查 lip_source 存在");
                match tint {
                    Some(tint) => tint_skin_rgb(&source.rgb, tint),
                    None => source.rgb.clone(),
                }
            };
            self.lip_tint_rgb = Some(tinted);
            self.lip_tint_key = Some(skin_key);
        }
        let rgb = self.lip_tint_rgb.as_deref().unwrap_or(&[]);
        let mut rgba = match crate::lip_bake::lip_paint_for(&self.recipe, &face_values) {
            Some(paint) => crate::lip_bake::paint_lips_rgb(width, height, rgb, &paint).rgba,
            // 强度归零：直接送未染色的底板（仍带肤色），撤销之前的实时唇色。
            None => crate::lip_bake::rgb_to_rgba_parallel(rgb),
        };
        let lip_frame = crate::lip_bake::lip_frame_for(&face_values);
        let map = self
            .detail_map
            .clone()
            .unwrap_or_else(crate::detail_map::FaceDetailMap::fallback);
        crate::detail_paint::paint_details_rgba(
            width,
            height,
            &mut rgba,
            &self.detail_spec,
            &map,
            lip_frame,
        );
        match self
            .viewport
            .set_material_base_color_rgba(&material_names, width, height, rgba)
        {
            Ok(updated) if updated > 0 => self.lip_live_key = Some(key),
            Ok(_) => {}
            Err(error) => self.status = format!("唇色/细节实时预览失败：{error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_rgba_expands_rgb_bytes() {
        let rgba = plain_rgba(&[10, 20, 30, 40, 50, 60]);
        assert_eq!(rgba, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn tint_skin_rgb_matches_serial_shading() {
        let tint = nh_customize::SkinTint::new([110, 80, 62], [209, 184, 168]);
        // 200×60 = 12000 像素，超过并行阈值 8192，会走分块路径。
        let rgb: Vec<u8> = (0..200 * 60 * 3)
            .map(|i| ((i * 37 + 11) % 251) as u8)
            .collect();
        let parallel = tint_skin_rgb(&rgb, tint);
        let mut serial = Vec::with_capacity(rgb.len());
        for pixel in rgb.chunks_exact(3) {
            serial.extend_from_slice(&nh_customize::shade_skin_srgb8(
                [pixel[0], pixel[1], pixel[2]],
                tint,
            ));
        }
        assert_eq!(parallel, serial);
    }

    #[test]
    fn eye_source_roundtrips_sidecar_json() {
        let source = EyeLiveSource {
            material_names: vec!["Tifa_Eyes_Simple".to_owned()],
            width: 2,
            height: 2,
            rgb: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            frame: EyeFrame {
                centers: [[0.25, 0.746], [0.75, 0.745], [0.0, 0.0], [0.0, 0.0]],
                count: 2,
                radius: 0.196,
                pupil_ratio: 0.16,
                ref_lum: 0.02,
                whole_eye: false,
                pupil_uv_limit: 0.169,
                iris_uv_min: 0.419,
            },
            slots: vec![EyeSlotTarget {
                material: 12,
                role: EyeSlotRole::Iris,
            }],
        };
        let json = source.to_json();
        let restored = EyeLiveSource::from_json(&json, source.rgb.clone()).expect("应能还原");
        assert_eq!(restored.material_names, source.material_names);
        assert_eq!(restored.frame, source.frame);
        assert_eq!(restored.slots, source.slots);
        assert_eq!((restored.width, restored.height), (2, 2));
    }
}
