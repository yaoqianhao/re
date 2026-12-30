//! 头皮色阶统一通道（`scalp_tone`）：把躯干贴图上**被画暗的头顶带**拉回面部肤色。
//!
//! # 为什么必须真改贴图
//!
//! `default_male_mote3` 的躯干槽（槽 2，躯干 + 头顶 + 后脑共用一张 `baseColorTexture`）
//! 在 UV `v ≈ 0.02..0.19` 那一条上画了一段**更暗的「发际/头皮」渐变**。这段像素在
//! 模型上正好落在头顶与后脑——于是同一颗头，脸是 188、头顶是 157，亮度差 19%，
//! 渲染出来就是一条肉眼可见的暗箍。
//!
//! 三条路都不通：
//!
//! | 手段 | 为什么不行 |
//! | --- | --- |
//! | `pbrMetallicRoughness.baseColorFactor` | 它是**整槽**乘子。提亮到头顶对，躯干就一起过曝——躯干与头顶共用同一张图、同一个材质。 |
//! | 几何（顶点色 / 法线） | 暗带是贴图烘焙出来的，顶点上没有这条信息，改几何只会让形状变形。 |
//! | 只在编辑器里叠一层 | 交给 UE / 第三方查看器的产物里没有任何一层替我们混，产物必须自带结果。 |
//!
//! 所以只能改像素：把**带内**像素按掩码混向目标肤色，整张图重编码写回。
//!
//! # 目标色为什么取「面部色」而不是「躯干色」
//!
//! 头顶与脸在成品上是**连续可见**的同一块皮，中间只隔一条发际；躯干被衣服盖住。
//! 统一到躯干色（193）会比脸亮 5，统一到面部色（188）则与脸完全同色。用户已拍板：
//! 目标色取面部色。因此默认 `ScalpTarget::Face`——从面部槽贴图上**实测**取中位肤色，
//! 而不是写死一个 188：换资产、换肤色调色都会自动跟着走。
//!
//! # 与 `brow_mask` 的分工
//!
//! 两者是同一套「UV 空间判定 → 像素混合 → 重编码写回」管线，但**对象不同**：
//! - `brow_mask` 动的是脸皮图（槽 0），掩码来自**眉卡片几何投影**；
//! - 这一层动的是躯干图（槽 2），掩码来自**UV 条带**（头顶带在 UV 上就是一条 v 区间，
//!   没有对应几何可投——头顶是一整片球面，投不出「带」）。
//!
//! 两者写的是两张不同的图，互不覆盖，可以任意先后调用。
//!
//! # 已知代价（诚实记账）
//!
//! - 整张躯干图被重编码一次（JPEG 质量 92），即使只改了带内像素；指纹会变；
//! - 旧 image 的 `bufferView` 原样留在 BIN 里（不重排 BIN 就回收不了），产物多一张图；
//! - 目标色是**单一颜色**混合，带内原有的细小渐变（若有）会被压平——这正是本通道
//!   想要的（「统一」），但也意味着带内细节不可恢复。

use glam::{Mat4, Vec3};
use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::glb::GlbFile;
use crate::lash_write::{arr, push_blob_view};

/// 统一后落到贴图上的图名（宿主据此识别「这张是统一过头皮色阶的躯干图」）。
pub const SCALP_IMAGE_NAME: &str = "nh_body_base_scalp";
/// 统一后新增的纹理名。
pub const SCALP_TEXTURE_NAME: &str = "nh_body_base_scalp";
/// 编码质量：与 `brow_mask` 保持同一口径（92）。
pub const DEFAULT_JPEG_QUALITY: u8 = 92;
/// 头顶 UV 带默认值（实测 `v ∈ 0.02..0.19` 是那段暗带）。
pub const DEFAULT_BAND: (f32, f32) = (0.02, 0.19);

/// 脸部边缘「发际线环带」的高度下界（模型米）。
///
/// 面部贴图沿这一圈原本画着发际/鬓角毛发，擦除之后往往停在「中间灰」而不是肤色，
/// 于是脸缘会留一圈比脸中暗的 U 形带。取色时**必须排除**这一圈，否则量出来的
/// 「整张脸什么色」被这支暗带拉低（实测把 191 拉成 178，头皮跟着被压暗）。
pub const FACE_RIM_TOP_Y: f32 = 1.745;
/// 环带在左右两侧（太阳穴/鬓角上方）的 `|x|` 下界。
pub const FACE_RIM_SIDE_X: f32 = 0.062;
/// 环带在左右两侧的高度下界：再往下就是耳根与下颌，属于正常皮肤。
pub const FACE_RIM_SIDE_Y: f32 = 1.660;

/// 该世界坐标点是否落在「发际线环带」内（额头一带 + 左右太阳穴一带）。
pub fn in_face_rim(p: Vec3) -> bool {
    p.y >= FACE_RIM_TOP_Y || (p.x.abs() >= FACE_RIM_SIDE_X && p.y >= FACE_RIM_SIDE_Y)
}

/// 目标色来源。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScalpTarget {
    /// 从面部槽贴图上实测中位肤色（默认；用户拍板「目标色取面部色」）。
    Face,
    /// 显式 sRGB。给「客户要求某个具体肤色」的场景用，不做任何测量。
    Srgb([u8; 3]),
}

impl ScalpTarget {
    pub fn label(&self) -> String {
        match self {
            ScalpTarget::Face => "面部实测色".to_string(),
            ScalpTarget::Srgb(c) => format!("显式色 rgb({},{},{})", c[0], c[1], c[2]),
        }
    }
}

/// 统一参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScalpToneOptions {
    /// 头顶带的 UV `v` 区间（fract 之后）。带内像素是待统一的对象。
    pub band: (f32, f32),
    /// 带边缘羽化（UV 单位）。0 = 硬边，会在发际线上留一圈接缝。
    pub feather: f32,
    /// 统一强度 `[0,1]`。1 = 带内完全变成目标色。
    pub strength: f32,
    /// 目标色来源。
    pub target: ScalpTarget,
    /// 编码质量。
    pub quality: u8,
    /// 显式指定头皮 primitive `(mesh, prim)`；`None` = 自动识别。
    pub scalp_surface: Option<(usize, usize)>,
    /// 显式指定面部 primitive `(mesh, prim)`；`None` = 自动识别。
    pub face_surface: Option<(usize, usize)>,
    /// 落一张 mask PNG 到 report（验收用）。
    pub emit_mask: bool,
}

impl Default for ScalpToneOptions {
    fn default() -> Self {
        Self {
            band: DEFAULT_BAND,
            feather: 0.015,
            strength: 1.0,
            target: ScalpTarget::Face,
            quality: DEFAULT_JPEG_QUALITY,
            scalp_surface: None,
            face_surface: None,
            emit_mask: false,
        }
    }
}

impl ScalpToneOptions {
    /// 参数是否有效（无效时调用方应直接跳过本通道，而不是静默产出原图）。
    pub fn active(&self) -> bool {
        self.strength.is_finite()
            && self.strength > 0.0
            && self.band.0.is_finite()
            && self.band.1.is_finite()
            && self.band.1 > self.band.0
    }
}

/// 一个 primitive 的几何 + 它背后那张 baseColor 贴图。
pub(crate) struct Surface {
    pub(crate) mesh: usize,
    pub(crate) prim: usize,
    pub(crate) material: usize,
    /// 顶点位置（已换到**根空间**，与骨架/其它 primitive 同一坐标系）。
    pub(crate) positions: Vec<Vec3>,
    pub(crate) uvs: Vec<[f32; 2]>,
    pub(crate) indices: Vec<u32>,
    pub(crate) texture: usize,
    pub(crate) image: usize,
    pub(crate) blob: Vec<u8>,
}

impl Surface {
    fn tri_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub(crate) fn y_bounds(&self) -> (f32, f32) {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for p in &self.positions {
            if p.y < lo {
                lo = p.y;
            }
            if p.y > hi {
                hi = p.y;
            }
        }
        (lo, hi)
    }

    /// 带内三角形数 + 这些三角形的平均世界高度（判断「这条 UV 带到底在身体哪儿」）。
    fn band_tris(&self, band: (f32, f32), _y_floor: f32) -> (usize, f32) {
        let mut n = 0usize;
        let mut sum = 0.0f32;
        for tri in self.indices.chunks_exact(3) {
            let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if ia >= self.uvs.len() || ib >= self.uvs.len() || ic >= self.uvs.len() {
                continue;
            }
            let in_band = [self.uvs[ia], self.uvs[ib], self.uvs[ic]]
                .iter()
                .all(|uv| fract_v(*uv).map_or(false, |v| v >= band.0 && v <= band.1));
            if !in_band {
                continue;
            }
            n += 1;
            if ia < self.positions.len() && ib < self.positions.len() && ic < self.positions.len() {
                sum += (self.positions[ia].y + self.positions[ib].y + self.positions[ic].y) / 3.0;
            }
        }
        (n, if n == 0 { 0.0 } else { sum / n as f32 })
    }

    /// 带内 UV 覆盖像素的实测亮度（平均值 + 像素数 + 贴图尺寸）。
    fn band_luma(&self, band: (f32, f32)) -> Result<(f32, usize, u32, u32)> {
        let (w, h, rgba) = decode_rgba(&self.blob, self.image)?;
        let (w_us, h_us) = (w as usize, h as usize);
        let mut cov = vec![0.0f32; w_us * h_us];
        rasterize_band(self, band, (w_us, h_us), &mut cov);
        let mut sum = 0.0f64;
        let mut n = 0usize;
        for y in 0..h_us {
            for x in 0..w_us {
                if cov[y * w_us + x] <= 0.0 {
                    continue;
                }
                let i = (y * w_us + x) * 4;
                sum += luma(rgba[i], rgba[i + 1], rgba[i + 2]) as f64;
                n += 1;
            }
        }
        Ok((if n == 0 { 0.0 } else { (sum / n as f64) as f32 }, n, w, h))
    }

    /// 顶点落在 `y_floor` 以上的比例：面部 primitive 几乎 100%，躯干 primitive 很低。
    fn head_ratio(&self, y_floor: f32) -> f32 {
        if self.positions.is_empty() {
            return 0.0;
        }
        let n = self.positions.iter().filter(|p| p.y >= y_floor).count();
        n as f32 / self.positions.len() as f32
    }
}

/// UV 的 `v` 取小数部分（与采样器 REPEAT 的实际取值一致）。
fn fract_v(uv: [f32; 2]) -> Option<f32> {
    if !uv[0].is_finite() || !uv[1].is_finite() {
        return None;
    }
    let v = uv[1] - uv[1].floor();
    Some(v)
}

/// UV 归一到 `[0,1)`；跨 seam 的三角形放弃（理由同 `brow_mask::wrap_tri_uv`）。
pub(crate) fn wrap_tri_uv(
    a: [f32; 2],
    b: [f32; 2],
    c: [f32; 2],
) -> Option<([f32; 2], [f32; 2], [f32; 2])> {
    let wrap = |uv: [f32; 2]| -> Option<[f32; 2]> {
        if !uv[0].is_finite() || !uv[1].is_finite() {
            return None;
        }
        Some([uv[0] - uv[0].floor(), uv[1] - uv[1].floor()])
    };
    let (a, b, c) = (wrap(a)?, wrap(b)?, wrap(c)?);
    let span = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).abs().max((p[1] - q[1]).abs());
    if span(a, b) > 0.5 || span(b, c) > 0.5 || span(a, c) > 0.5 {
        return None;
    }
    Some((a, b, c))
}

/// UV 平面有向二倍面积（叉积）。
pub(crate) fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// 统一报告。
#[derive(Clone, Debug, PartialEq)]
pub struct ScalpToneReport {
    /// 被切到新图的材质索引
    pub material_indices: Vec<usize>,
    /// 头皮 primitive `(mesh, prim, material)`
    pub scalp_surface: (usize, usize, usize),
    /// 取色用的面部 primitive `(mesh, prim, material)`
    pub face_surface: Option<(usize, usize, usize)>,
    pub source_texture: usize,
    pub texture_index: usize,
    pub image_index: usize,
    pub texture_size: (u32, u32),
    pub masked_pixels: usize,
    pub masked_ratio: f32,
    /// 实际用的目标色（sRGB）
    pub target_srgb: [u8; 3],
    /// 带内平均亮度（统一前 / 统一后）
    pub band_luma_before: f32,
    pub band_luma_after: f32,
    /// 带内「明显暗于目标色」的像素占比（统一前 / 统一后）。
    /// 这是「暗箍有没有被抹掉」的直接指标：平均亮度会被带内大片正常肤色稀释，
    /// 而暗箍本身只占带内一小部分——必须单看暗像素。
    pub dark_ratio_before: f32,
    pub dark_ratio_after: f32,
    /// 只算**核心区**（距带边界超过一个羽化宽度）的同类比例。
    ///
    /// 为什么要单独算：带边缘那一圈是**刻意保留**的羽化过渡（发际线不能硬切，
    /// 否则贴图上会出现一条水平硬边），那里的像素本来就是「由暗渐变到正常」的中间态。
    /// 核心区才是真正该被抹平的暗箍——它的残留比例必须接近 0。
    pub core_dark_ratio_before: f32,
    pub core_dark_ratio_after: f32,
    pub strength: f32,
    pub image_bytes: usize,
    pub mask_png: Option<Vec<u8>>,
    pub notes: Vec<String>,
}

impl ScalpToneReport {
    /// 一行摘要（面板 / CLI / 日志共用）。
    pub fn summary(&self) -> String {
        format!(
            "头皮色阶统一：{} 材质切新图，带内 {:.2}% 像素，目标色 rgb({},{},{})，\
             带内亮度 {:.0} → {:.0}，暗于目标 12 以内的像素 {:.1}% → {:.1}%",
            self.material_indices.len(),
            self.masked_ratio * 100.0,
            self.target_srgb[0],
            self.target_srgb[1],
            self.target_srgb[2],
            self.band_luma_before,
            self.band_luma_after,
            self.dark_ratio_before * 100.0,
            self.dark_ratio_after * 100.0
        )
    }
}

/// 统一入口：找到躯干槽的 `baseColorTexture`，把头顶带混向目标色，写回新图。
///
/// 找不到躯干槽 / 带内像素为 0 / 取不到目标色时**硬报错**：静默返回原图会产出
/// 一份「账上说统一了、头上还是那条暗箍」的产物，比不统一更难查。
pub fn unify_scalp_tone(
    file: &GlbFile,
    options: &ScalpToneOptions,
) -> Result<(GlbFile, ScalpToneReport)> {
    if !options.active() {
        return Err(Error::Gltf(
            "头皮色阶统一：强度为 0 或 UV 带非法，不该调用本通道".into(),
        ));
    }
    let surfaces = read_surfaces(file);
    if surfaces.is_empty() {
        return Err(Error::Gltf(
            "头皮色阶统一：资产里没有任何带 baseColor 贴图的 primitive".into(),
        ));
    }

    let (scalp_idx, face_idx, notes) = pick_surfaces(&surfaces, file, options)?;
    let scalp = &surfaces[scalp_idx];

    let (tex_w, tex_h, rgba) = decode_rgba(&scalp.blob, scalp.image)?;
    let (w_us, h_us) = (tex_w as usize, tex_h as usize);

    // 1) 带内覆盖率：先把「顶点 v 落在带（含羽化余量）内」的三角形栅格化，
    //    再按 v 到带边界的距离做羽化。只扫这几千个三角形的包围盒，不动整张图。
    let pad = options.feather.abs() + 1.0 / h_us as f32;
    let lo_v = (options.band.0 - pad).max(0.0);
    let hi_v = (options.band.1 + pad).min(1.0);
    let mut cov = vec![0.0f32; w_us * h_us];
    let tris = rasterize_band(scalp, (lo_v, hi_v), (w_us, h_us), &mut cov);
    if tris == 0 {
        return Err(Error::Gltf(format!(
            "头皮色阶统一：UV 带 {:?} 内没有落在任何躯干三角形上（UV 与几何对不上？）",
            options.band
        )));
    }
    // 2) 纵向羽化：带中心 1，带外侧 0，中间按 feather 线性过渡。
    let feather = options.feather.max(1e-4);
    for y in 0..h_us {
        let v = (y as f32 + 0.5) / h_us as f32;
        let inside_hi = (options.band.1 - v) / feather;
        let inside_lo = (v - options.band.0) / feather;
        let ramp = inside_hi.min(inside_lo).clamp(0.0, 1.0);
        for x in 0..w_us {
            let i = y * w_us + x;
            if cov[i] > 0.0 {
                cov[i] *= ramp;
            }
        }
    }

    // 3) 目标色：面部实测（或显式）。
    let (target, face_report, face_note) = match options.target {
        ScalpTarget::Srgb(c) => (c, None, "目标色为显式指定，未取面部实测色".to_string()),
        ScalpTarget::Face => {
            let face = &surfaces[face_idx.ok_or_else(|| {
                Error::Gltf(
                    "头皮色阶统一：目标色要取面部色，但没找到面部 primitive（换资产了？）".into(),
                )
            })?];
            let color = face_skin_color(face, options.band)?;
            (
                color,
                Some((face.mesh, face.prim, face.material)),
                format!(
                    "目标色取面部槽（mesh {} prim {}）实测中位肤色 rgb({},{},{})",
                    face.mesh, face.prim, color[0], color[1], color[2]
                ),
            )
        }
    };

    // 4) 逐像素混合（只在覆盖率非零处动手，其余像素原样搬运）。
    let strength = options.strength.clamp(0.0, 1.0);
    let mut masked = 0usize;
    let mut before_sum = 0.0f64;
    let mut after_sum = 0.0f64;
    let mut dark_before = 0usize;
    let mut dark_after = 0usize;
    let mut core_total = 0usize;
    let mut core_dark_before = 0usize;
    let mut core_dark_after = 0usize;
    let core_lo = options.band.0 + feather;
    let core_hi = options.band.1 - feather;
    // 「暗」的判据：比目标色暗 12 以上（≈ 5% 亮度差，肉眼可辨的那条暗箍就落在这区间）。
    let dark_line = luma(target[0], target[1], target[2]) - 12.0;
    let mut px = vec![0u8; w_us * h_us * 3];
    for y in 0..h_us {
        for x in 0..w_us {
            let src = (y * w_us + x) * 4;
            let dst = (y * w_us + x) * 3;
            let (r, g, b) = (rgba[src], rgba[src + 1], rgba[src + 2]);
            let c = cov[y * w_us + x];
            if c <= 0.001 {
                px[dst] = r;
                px[dst + 1] = g;
                px[dst + 2] = b;
                continue;
            }
            let alpha = (c * strength).clamp(0.0, 1.0);
            masked += 1;
            let lb = luma(r, g, b);
            before_sum += lb as f64;
            let dark = lb < dark_line;
            if dark {
                dark_before += 1;
            }
            let v = (y as f32 + 0.5) / h_us as f32;
            let in_core = v >= core_lo && v <= core_hi;
            if in_core {
                core_total += 1;
                if dark {
                    core_dark_before += 1;
                }
            }
            let mix = |old: u8, new: u8| -> u8 {
                (old as f32 * (1.0 - alpha) + new as f32 * alpha)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            let (nr, ng, nb) = (mix(r, target[0]), mix(g, target[1]), mix(b, target[2]));
            let la = luma(nr, ng, nb);
            after_sum += la as f64;
            let dark = la < dark_line;
            if dark {
                dark_after += 1;
            }
            if in_core && dark {
                core_dark_after += 1;
            }
            px[dst] = nr;
            px[dst + 1] = ng;
            px[dst + 2] = nb;
        }
    }
    if masked == 0 {
        return Err(Error::Gltf(
            "头皮色阶统一：带内像素覆盖率为 0，等于没统一（UV 带设错了？）".into(),
        ));
    }

    let jpeg = encode_jpeg(&px, tex_w, tex_h, options.quality)?;
    if jpeg.is_empty() {
        return Err(Error::Gltf("头皮色阶统一：重编码得到空图".into()));
    }

    // 5) 写回：新 image + 新 texture，所有引用旧图的材质切过去。
    let mut out = file.clone();
    let mut notes = notes;
    let (image_index, texture_index, materials) = {
        let json = &mut out.json;
        let bin = &mut out.bin;
        let view = push_blob_view(json, bin, &jpeg);
        let image_index = arr(json, "images").len();
        arr(json, "images").push(json!({
            "name": SCALP_IMAGE_NAME,
            "mimeType": "image/jpeg",
            "bufferView": view,
            "extras": { "generator": "neohuman::nh-io scalp_tone" },
        }));
        // sampler 沿用原纹理：换 sampler 会顺手改掉 wrap/filter 语义。
        let sampler = file.json["textures"]
            .get(scalp.texture)
            .and_then(|t| t["sampler"].as_u64());
        let texture_index = arr(json, "textures").len();
        let mut texture = json!({
            "name": SCALP_TEXTURE_NAME,
            "source": image_index,
            "extras": { "generator": "neohuman::nh-io scalp_tone" },
        });
        if let Some(s) = sampler {
            texture["sampler"] = json!(s);
        }
        arr(json, "textures").push(texture);

        // 同一张 image 可能被多个 texture 引用；只有带内像素被改，其它部位不受影响，
        // 所以指向这张 image 的纹理可以整体切到新图。
        let shared: Vec<usize> = file
            .array("textures")
            .iter()
            .enumerate()
            .filter(|(_, t)| t["source"].as_u64() == Some(scalp.image as u64))
            .map(|(i, _)| i)
            .collect();

        let mut materials = Vec::new();
        let mat_count = json["materials"].as_array().map_or(0, |m| m.len());
        for m in 0..mat_count {
            let mut hit = false;
            if let Some(obj) = json["materials"][m].as_object_mut() {
                for (_, value) in obj.iter_mut() {
                    hit |= retarget_texture(value, &shared, scalp.texture, texture_index);
                }
            }
            if hit {
                materials.push(m);
            }
        }
        if materials.is_empty() {
            return Err(Error::Gltf(format!(
                "头皮色阶统一：没有材质引用 texture {}，新图挂不上（资产结构变了？）",
                scalp.texture
            )));
        }
        notes.push(face_note);
        if shared.len() > 1 {
            notes.push(format!(
                "躯干图被 {} 个纹理共享（同一张 image），全部切到统一后的新图：\
                 只有头顶带 UV 像素被改，其它部位不受影响",
                shared.len()
            ));
        }
        notes.push(format!(
            "旧 image {} 的 bufferView 原样留在 BIN 里（未回收，产物多 {} KB）",
            scalp.image,
            scalp.blob.len() / 1024
        ));
        notes.push(format!(
            "整张 {}×{} 躯干图被重编码一次（JPEG 质量 {}）：局部改像素做不到不重编码，指纹会变",
            tex_w, tex_h, options.quality
        ));
        (image_index, texture_index, materials)
    };

    let total = w_us * h_us;
    let mask_png = options.emit_mask.then(|| mask_png_gray(&cov, tex_w, tex_h));

    Ok((
        out,
        ScalpToneReport {
            material_indices: materials,
            scalp_surface: (scalp.mesh, scalp.prim, scalp.material),
            face_surface: face_report,
            source_texture: scalp.texture,
            texture_index,
            image_index,
            texture_size: (tex_w, tex_h),
            masked_pixels: masked,
            masked_ratio: masked as f32 / total as f32,
            target_srgb: target,
            band_luma_before: (before_sum / masked as f64) as f32,
            band_luma_after: (after_sum / masked as f64) as f32,
            dark_ratio_before: dark_before as f32 / masked as f32,
            dark_ratio_after: dark_after as f32 / masked as f32,
            core_dark_ratio_before: if core_total == 0 {
                0.0
            } else {
                core_dark_before as f32 / core_total as f32
            },
            core_dark_ratio_after: if core_total == 0 {
                0.0
            } else {
                core_dark_after as f32 / core_total as f32
            },
            strength,
            image_bytes: jpeg.len(),
            mask_png,
            notes,
        },
    ))
}

/// sRGB 亮度（Rec.601 系数，与体检口径一致）。
pub(crate) fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// 读资产里所有「有 POSITION + TEXCOORD_0 + indices + material + baseColorTexture」的
/// primitive。缺任何一样都不是本通道的候选。
pub(crate) fn read_surfaces(file: &GlbFile) -> Vec<Surface> {
    let matrices = mesh_matrices(file);
    let mut out = Vec::new();
    let mesh_count = file.array("meshes").len();
    for mesh in 0..mesh_count {
        let prim_count = file.json["meshes"][mesh]["primitives"]
            .as_array()
            .map_or(0, |p| p.len());
        for prim in 0..prim_count {
            if let Some(surface) =
                read_surface(file, mesh, prim, matrices.get(mesh).copied().flatten())
            {
                out.push(surface);
            }
        }
    }
    out
}

/// mesh 索引 → 该网格所属节点的根空间矩阵（`None` = 单位阵 / 找不到节点）。
fn mesh_matrices(file: &GlbFile) -> Vec<Option<Mat4>> {
    let nodes = match file.json["nodes"].as_array() {
        Some(n) => n,
        None => return Vec::new(),
    };
    let worlds = crate::verify::world_matrices(nodes);
    let mut out = vec![None; file.array("meshes").len()];
    for (i, node) in nodes.iter().enumerate() {
        if let Some(mesh) = node["mesh"].as_u64() {
            let mesh = mesh as usize;
            if mesh < out.len() {
                let m = worlds.get(i).copied().unwrap_or(Mat4::IDENTITY);
                out[mesh] = (m != Mat4::IDENTITY).then_some(m);
            }
        }
    }
    out
}

fn read_surface(file: &GlbFile, mesh: usize, prim: usize, matrix: Option<Mat4>) -> Option<Surface> {
    let p = file.json["meshes"][mesh]["primitives"].get(prim)?;
    let attrs = p.get("attributes")?;
    let pos_acc = attrs.get("POSITION")?.as_u64()? as usize;
    let uv_acc = attrs.get("TEXCOORD_0")?.as_u64()? as usize;
    let idx_acc = p.get("indices")?.as_u64()? as usize;
    let material = p.get("material")?.as_u64()? as usize;

    let (_, pos) = file.accessor_f32(pos_acc).ok()?;
    let (_, uv) = file.accessor_f32(uv_acc).ok()?;
    let (_, idx) = file.accessor_u32(idx_acc).ok()?;
    if pos.len() % 3 != 0 || pos.len() / 3 != uv.len() / 2 || idx.len() < 3 {
        return None;
    }
    let mut positions: Vec<Vec3> = pos
        .chunks_exact(3)
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .collect();
    if let Some(m) = matrix {
        // 换到根空间：不同 primitive 可能挂在不同节点下，不换空间就没有可比的高度。
        for v in positions.iter_mut() {
            *v = m.transform_point3(*v);
        }
    }
    let uvs: Vec<[f32; 2]> = uv.chunks_exact(2).map(|c| [c[0], c[1]]).collect();

    let texture = file.json["materials"]
        .get(material)?
        .get("pbrMetallicRoughness")?
        .get("baseColorTexture")?
        .get("index")?
        .as_u64()? as usize;
    let image = file.json["textures"]
        .get(texture)?
        .get("source")?
        .as_u64()? as usize;
    let view = file.json["images"]
        .get(image)?
        .get("bufferView")?
        .as_u64()? as usize;
    let bv = file.json["bufferViews"].get(view)?;
    let offset = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let len = bv.get("byteLength")?.as_u64()? as usize;
    if offset + len > file.bin.len() {
        return None;
    }

    Some(Surface {
        mesh,
        prim,
        material,
        positions,
        uvs,
        indices: idx,
        texture,
        image,
        blob: file.bin[offset..offset + len].to_vec(),
    })
}

/// 选出（头皮, 面部）两个 primitive。
///
/// - 头皮 = UV 带内三角形最多的 primitive（头顶带只在那张图的 UV 上）；
/// - 面部 = 顶点几乎全在头部高度、且不是头皮的那个 primitive 里三角形最多的一个。
///
/// 两个都不靠硬编码槽序：换资产、换槽位顺序都不用改代码。
pub(crate) fn pick_surfaces(
    surfaces: &[Surface],
    file: &GlbFile,
    options: &ScalpToneOptions,
) -> Result<(usize, Option<usize>, Vec<String>)> {
    let mut notes = Vec::new();
    let find = |mesh: usize, prim: usize| {
        surfaces
            .iter()
            .position(|s| s.mesh == mesh && s.prim == prim)
    };

    let scalp_idx = match options.scalp_surface {
        Some((mesh, prim)) => find(mesh, prim).ok_or_else(|| {
            Error::Gltf(format!(
                "头皮色阶统一：指定的头皮 primitive mesh {mesh} prim {prim} 不存在或缺 baseColor 贴图"
            ))
        })?,
        None => {
            let y_top = surfaces
                .iter()
                .map(|s| s.y_bounds().1)
                .fold(f32::NEG_INFINITY, f32::max);
            // 两条硬条件，缺一不可：
            // 1) 该 primitive 的几何要**够到头顶**（否则它不可能承载头顶带；这条把耳朵、
            //    口腔、指甲这些「UV 带内三角形更多」的小件全部排除）；
            // 2) 带内要有三角形，且这些三角形实际落在头顶（均高离最高点不远）。
            let mut best: Option<(usize, usize, f32)> = None;
            let mut rejected: Vec<String> = Vec::new();
            for (i, s) in surfaces.iter().enumerate() {
                let (_, y1) = s.y_bounds();
                if y1 < y_top - 0.02 {
                    continue;
                }
                let (n, mean_y) = s.band_tris(options.band, y_top);
                if n == 0 {
                    rejected.push(format!("mesh {} prim {}", s.mesh, s.prim));
                    continue;
                }
                let better = best.map_or(true, |(_, bn, bm)| {
                    n > bn || (n == bn && mean_y > bm)
                });
                if better {
                    best = Some((i, n, mean_y));
                }
            }
            let (idx, n, mean_y) = best.ok_or_else(|| {
                Error::Gltf(format!(
                    "头皮色阶统一：够到头顶的 primitive 里没有三角形落在 UV 带 {:?} 内\
                     （无法定位躯干槽；band 设错了？够到头顶但带内为空：{}）",
                    options.band,
                    rejected.join(", ")
                ))
            })?;
            if mean_y < y_top - 0.10 {
                notes.push(format!(
                    "警告：选中的头皮槽带内三角形平均高度 {:.3} m 离头顶 {:.3} m 有 {:.3} m，\
                     这条 UV 带可能没盖住头顶",
                    mean_y,
                    y_top,
                    y_top - mean_y
                ));
            }
            notes.push(format!(
                "头皮槽自动识别：mesh {} prim {}（带内 {n} 个三角形，均高 {:.3} m / 头顶 {:.3} m）",
                surfaces[idx].mesh, surfaces[idx].prim, mean_y, y_top
            ));
            idx
        }
    };

    let face_idx = match options.face_surface {
        Some((mesh, prim)) => Some(find(mesh, prim).ok_or_else(|| {
            Error::Gltf(format!(
                "头皮色阶统一：指定的面部 primitive mesh {mesh} prim {prim} 不存在或缺 baseColor 贴图"
            ))
        })?),
        None => {
            let y_top = surfaces
                .iter()
                .map(|s| s.y_bounds().1)
                .fold(f32::NEG_INFINITY, f32::max);
            // 头部高度带：头顶往下 28 cm（含颈）。mote3 静高 ≈ 1.75 m，头高 ≈ 0.23 m。
            let y_floor = y_top - 0.28;
            let mut best: Option<(usize, f32, usize)> = None;
            for (i, s) in surfaces.iter().enumerate() {
                if i == scalp_idx {
                    continue;
                }
                let ratio = s.head_ratio(y_floor);
                if ratio < 0.5 {
                    continue;
                }
                let tris = s.tri_count();
                let better = best.map_or(true, |(_, br, bt)| {
                    ratio > br + 0.01 || ((ratio - br).abs() <= 0.01 && tris > bt)
                });
                if better {
                    best = Some((i, ratio, tris));
                }
            }
            let picked = best.map(|(i, ratio, _)| {
                notes.push(format!(
                    "面部槽按高度带自动识别：mesh {} prim {}（头部顶点占比 {:.0}%）",
                    surfaces[i].mesh,
                    surfaces[i].prim,
                    ratio * 100.0
                ));
                i
            });
            if picked.is_none() && matches!(options.target, ScalpTarget::Face) {
                notes.push(
                    "没找到头部顶点占比 ≥ 50% 的面部 primitive：目标色无法实测".to_string(),
                );
            }
            picked
        }
    };
    let _ = file;
    Ok((scalp_idx, face_idx, notes))
}

/// 在 `[lo_v, hi_v]` 内栅格化头皮 primitive 的三角形到覆盖率图（1 = 覆盖）。
/// 返回被覆盖到的三角形数。
fn rasterize_band(
    surface: &Surface,
    band: (f32, f32),
    size: (usize, usize),
    cov: &mut [f32],
) -> usize {
    let (w, hgt) = size;
    debug_assert_eq!(cov.len(), w * hgt);
    let mut tris = 0usize;
    for tri in surface.indices.chunks_exact(3) {
        let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if ia >= surface.uvs.len() || ib >= surface.uvs.len() || ic >= surface.uvs.len() {
            continue;
        }
        let Some((ua, ub, uc)) = wrap_tri_uv(surface.uvs[ia], surface.uvs[ib], surface.uvs[ic])
        else {
            continue;
        };
        let v_min = ua[1].min(ub[1]).min(uc[1]);
        let v_max = ua[1].max(ub[1]).max(uc[1]);
        if v_max < band.0 || v_min > band.1 {
            continue;
        }
        let area = edge(ua, ub, uc);
        if area.abs() < 1e-12 {
            continue;
        }
        let min_x = (ua[0].min(ub[0]).min(uc[0]) * w as f32 - 0.5)
            .floor()
            .max(0.0) as usize;
        let max_x = ((ua[0].max(ub[0]).max(uc[0]) * w as f32 - 0.5).ceil() as isize)
            .clamp(0, w as isize - 1) as usize;
        let min_y = (v_min * hgt as f32 - 0.5).floor().max(0.0) as usize;
        let max_y =
            ((v_max * hgt as f32 - 0.5).ceil() as isize).clamp(0, hgt as isize - 1) as usize;
        if min_x > max_x || min_y > max_y {
            continue;
        }
        let mut hit = false;
        for y in min_y..=max_y {
            let v = (y as f32 + 0.5) / hgt as f32;
            if v < band.0 || v > band.1 {
                continue;
            }
            for x in min_x..=max_x {
                let u = (x as f32 + 0.5) / w as f32;
                let p = [u, v];
                let w0 = edge(ub, uc, p) / area;
                let w1 = edge(uc, ua, p) / area;
                let w2 = edge(ua, ub, p) / area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let slot = &mut cov[y * w + x];
                if *slot < 1.0 {
                    *slot = 1.0;
                }
                hit = true;
            }
        }
        if hit {
            tris += 1;
        }
    }
    tris
}

/// 把贴图每个 UV 像素反查回世界坐标（三角形重心插值）。
///
/// 返回 `(world, covered)`：`covered[i]` 为真表示该像素落在某个三角形的 UV 覆盖内，
/// `world[i]` 是它对应的模型坐标。发丝清除、脸缘收敛、取色排除都靠它把「贴图像素」
/// 与「脑袋上的位置」对上——只认 UV 常量的话，换张图/换个 UV 布局就全废。
pub(crate) fn rasterize_world(surface: &Surface, size: (usize, usize)) -> (Vec<Vec3>, Vec<bool>) {
    let (w, h) = size;
    let mut world = vec![Vec3::ZERO; w * h];
    let mut covered = vec![false; w * h];
    for tri in surface.indices.chunks_exact(3) {
        let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if ia >= surface.uvs.len() || ib >= surface.uvs.len() || ic >= surface.uvs.len() {
            continue;
        }
        if ia >= surface.positions.len()
            || ib >= surface.positions.len()
            || ic >= surface.positions.len()
        {
            continue;
        }
        let Some((ua, ub, uc)) = wrap_tri_uv(surface.uvs[ia], surface.uvs[ib], surface.uvs[ic])
        else {
            continue;
        };
        let area = edge(ua, ub, uc);
        if area.abs() < 1e-12 {
            continue;
        }
        let min_x = (ua[0].min(ub[0]).min(uc[0]) * w as f32 - 0.5)
            .floor()
            .max(0.0) as usize;
        let max_x = ((ua[0].max(ub[0]).max(uc[0]) * w as f32 - 0.5).ceil() as isize)
            .clamp(0, w as isize - 1) as usize;
        let min_y = (ua[1].min(ub[1]).min(uc[1]) * h as f32 - 0.5)
            .floor()
            .max(0.0) as usize;
        let max_y = ((ua[1].max(ub[1]).max(uc[1]) * h as f32 - 0.5).ceil() as isize)
            .clamp(0, h as isize - 1) as usize;
        if min_x > max_x || min_y > max_y {
            continue;
        }
        let (pa, pb, pc) = (
            surface.positions[ia],
            surface.positions[ib],
            surface.positions[ic],
        );
        for y in min_y..=max_y {
            let v = (y as f32 + 0.5) / h as f32;
            for x in min_x..=max_x {
                let i = y * w + x;
                if covered[i] {
                    continue;
                }
                let u = (x as f32 + 0.5) / w as f32;
                let p = [u, v];
                let w0 = edge(ub, uc, p) / area;
                let w1 = edge(uc, ua, p) / area;
                let w2 = edge(ua, ub, p) / area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                covered[i] = true;
                world[i] = pa * w0 + pb * w1 + pc * w2;
            }
        }
    }
    (world, covered)
}

/// 逐通道中位数（不改动入参顺序的副本）。
fn median_rgb(samples: &[[u8; 3]]) -> [u8; 3] {
    let mid = samples.len() / 2;
    let mut out = [0u8; 3];
    for c in 0..3 {
        let mut v: Vec<u8> = samples.iter().map(|s| s[c]).collect();
        v.sort_unstable();
        out[c] = v[mid];
    }
    out
}

/// 从面部 primitive 的贴图上取**皮肤主色**（逐通道中位）。
///
/// 采样规则三条，缺一条就会量出偏暗的目标色：
/// 1. 只采该 primitive 的 UV 覆盖区；
/// 2. **排除**头顶 UV 带（那条带在躯干图上是暗箍，脸图上若有同样不能当肤色）；
/// 3. **排除发际线环带**（[`in_face_rim`]）——这一圈贴图上画着发际/鬓角毛发，
///    擦除后通常停在中间灰，亮度比脸中低 20~30。混进样本来会把「整张脸什么色」
///    量低十几级（实测中位 191 → 178），于是头皮和脸缘统一到 178、脸中央 192 不动，
///    暗箍只是换了个位置继续存在。
///
/// 口径取**中位**而不是掐头去尾的均值：均值会被额头高光（贴图上最亮的一片）拉高，
/// 实测均值 199 比脸中 195 还亮，照它统一会把头皮刷白。
pub(crate) fn face_skin_color(surface: &Surface, band: (f32, f32)) -> Result<[u8; 3]> {
    let (w, h, rgba) = decode_rgba(&surface.blob, surface.image)?;
    let (w_us, h_us) = (w as usize, h as usize);
    let (world, covered) = rasterize_world(surface, (w_us, h_us));
    // 排除带时留一点余量，避免边界像素被算进「带内肤色」。
    let margin = 0.01;
    let (band_lo, band_hi) = (band.0 - margin, band.1 + margin);
    let mut samples: Vec<[u8; 3]> = Vec::new();
    let mut rim_skipped = 0usize;
    for i in 0..w_us * h_us {
        if !covered[i] {
            continue;
        }
        let v = ((i / w_us) as f32 + 0.5) / h_us as f32;
        if v >= band_lo && v <= band_hi {
            continue;
        }
        if in_face_rim(world[i]) {
            rim_skipped += 1;
            continue;
        }
        let q = i * 4;
        samples.push([rgba[q], rgba[q + 1], rgba[q + 2]]);
    }
    if samples.is_empty() {
        return Err(Error::Gltf(format!(
            "头皮色阶统一：面部图（image {}）上一像素都没采到，无法实测目标色",
            surface.image
        )));
    }
    let _ = rim_skipped;
    Ok(median_rgb(&samples))
}

/// 解码贴图到 RGBA8。
pub(crate) fn decode_rgba(blob: &[u8], image: usize) -> Result<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(blob).map_err(|e| {
        Error::Gltf(format!(
            "头皮色阶统一：贴图解码失败（image {image}，{} 字节）：{e}",
            blob.len()
        ))
    })?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w < 16 || h < 16 {
        return Err(Error::Gltf(format!(
            "头皮色阶统一：贴图尺寸异常 {w}×{h}，拒绝在这么小的图上做统一"
        )));
    }
    Ok((w, h, rgba.into_raw()))
}

/// RGB8 → JPEG 字节。
pub(crate) fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100));
    encoder
        .encode(rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| Error::Gltf(format!("头皮色阶统一：JPEG 重编码失败：{e}")))?;
    Ok(buf)
}

/// 覆盖率 → 灰度 PNG（验收用）。
fn mask_png_gray(cov: &[f32], width: u32, height: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; cov.len() * 4];
    for (i, c) in cov.iter().enumerate() {
        let v = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        rgba[i * 4] = v;
        rgba[i * 4 + 1] = v;
        rgba[i * 4 + 2] = v;
        rgba[i * 4 + 3] = 255;
    }
    crate::lash_write::encode_png_rgba(width, height, &rgba)
}

/// 把纹理引用（`{"index": n}` 形式的任意字段）从旧纹理切到新纹理。
pub(crate) fn retarget_texture(
    value: &mut Value,
    shared: &[usize],
    source: usize,
    target: usize,
) -> bool {
    let mut hit = false;
    match value {
        Value::Object(map) => {
            if let Some(index) = map.get("index").and_then(|v| v.as_u64()) {
                let index = index as usize;
                if index == source || shared.contains(&index) {
                    map.insert("index".to_string(), json!(target));
                    hit = true;
                }
            }
            for (_, child) in map.iter_mut() {
                hit |= retarget_texture(child, shared, source, target);
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                hit |= retarget_texture(item, shared, source, target);
            }
        }
        _ => {}
    }
    hit
}

/// 暗像素的世界坐标分布（用于给「清除残留毛发」划区）。
#[derive(Default)]
struct DarkStats {
    dark: usize,
    covered: usize,
    x_bins: [usize; 16],
    y_bins: [usize; 16],
    z_bins: [usize; 16],
    x_range: (f32, f32),
    y_range: (f32, f32),
    z_range: (f32, f32),
    covered_y: (f32, f32),
}

/// 遍历面部三角形，把像素反查回世界坐标，统计暗像素落在哪儿。
///
/// 为什么要反查到世界坐标：残留毛发在**模型上**是鬓角那一片，在 UV 上是贴图角落；
/// 按 UV 常量划区换一张贴图就废了，按世界坐标划区才是跟着模型走的。
fn dark_world_stats(
    face: &Surface,
    rgba: &[u8],
    size: (usize, usize),
    dark_line: f32,
) -> DarkStats {
    let (w, h) = size;
    let mut st = DarkStats {
        x_range: (f32::INFINITY, f32::NEG_INFINITY),
        y_range: (f32::INFINITY, f32::NEG_INFINITY),
        z_range: (f32::INFINITY, f32::NEG_INFINITY),
        covered_y: (f32::INFINITY, f32::NEG_INFINITY),
        ..Default::default()
    };
    let bin = |v: f32, lo: f32, hi: f32| -> usize {
        let t = ((v - lo) / (hi - lo) * 16.0).clamp(0.0, 15.0);
        t as usize
    };
    let mut seen = vec![false; w * h];
    for tri in face.indices.chunks_exact(3) {
        let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if ia >= face.uvs.len() || ib >= face.uvs.len() || ic >= face.uvs.len() {
            continue;
        }
        if ia >= face.positions.len() || ib >= face.positions.len() || ic >= face.positions.len() {
            continue;
        }
        let Some((ua, ub, uc)) = wrap_tri_uv(face.uvs[ia], face.uvs[ib], face.uvs[ic]) else {
            continue;
        };
        let area = edge(ua, ub, uc);
        if area.abs() < 1e-12 {
            continue;
        }
        let min_x = (ua[0].min(ub[0]).min(uc[0]) * w as f32 - 0.5)
            .floor()
            .max(0.0) as usize;
        let max_x = ((ua[0].max(ub[0]).max(uc[0]) * w as f32 - 0.5).ceil() as isize)
            .clamp(0, w as isize - 1) as usize;
        let min_y = (ua[1].min(ub[1]).min(uc[1]) * h as f32 - 0.5)
            .floor()
            .max(0.0) as usize;
        let max_y = ((ua[1].max(ub[1]).max(uc[1]) * h as f32 - 0.5).ceil() as isize)
            .clamp(0, h as isize - 1) as usize;
        if min_x > max_x || min_y > max_y {
            continue;
        }
        let (pa, pb, pc) = (face.positions[ia], face.positions[ib], face.positions[ic]);
        for y in min_y..=max_y {
            let v = (y as f32 + 0.5) / h as f32;
            for x in min_x..=max_x {
                let i = y * w + x;
                if seen[i] {
                    continue;
                }
                let u = (x as f32 + 0.5) / w as f32;
                let p = [u, v];
                let w0 = edge(ub, uc, p) / area;
                let w1 = edge(uc, ua, p) / area;
                let w2 = edge(ua, ub, p) / area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                seen[i] = true;
                st.covered += 1;
                let world = pa * w0 + pb * w1 + pc * w2;
                st.covered_y.0 = st.covered_y.0.min(world.y);
                st.covered_y.1 = st.covered_y.1.max(world.y);
                let px = i * 4;
                let l = luma(rgba[px], rgba[px + 1], rgba[px + 2]);
                if l >= dark_line {
                    continue;
                }
                st.dark += 1;
                st.x_range.0 = st.x_range.0.min(world.x);
                st.x_range.1 = st.x_range.1.max(world.x);
                st.y_range.0 = st.y_range.0.min(world.y);
                st.y_range.1 = st.y_range.1.max(world.y);
                st.z_range.0 = st.z_range.0.min(world.z);
                st.z_range.1 = st.z_range.1.max(world.z);
                st.x_bins[bin(world.x.abs(), 0.0, 0.12)] += 1;
                st.y_bins[bin(world.y, 1.60, 1.84)] += 1;
                st.z_bins[bin(world.z, -0.12, 0.12)] += 1;
            }
        }
    }
    st
}

/// 面部贴图诊断：导出面部 baseColor 原图 + 暗像素（疑似残留毛发）标红图，
/// 并给出亮度直方图与暗像素在 UV 空间的分块分布。
///
/// 用途是给「清除残留毛发」定算法边界：先看清暗像素到底落在脸的哪个部位、有多暗、
/// 是细条还是整块，再决定用「邻域肤色替换」还是别的写法；不然一刀切很容易把
/// 眉毛、眼线、鼻孔阴影一起抹掉。
pub fn face_probe(file: &GlbFile, out_dir: &std::path::Path) -> Result<String> {
    let surfaces = read_surfaces(file);
    let opts = ScalpToneOptions::default();
    let (_, face_idx, _) = pick_surfaces(&surfaces, file, &opts)?;
    let face_idx = face_idx.ok_or_else(|| Error::Gltf("面部诊断：没识别到面部槽".into()))?;
    let face = &surfaces[face_idx];
    let (w, h, rgba) = decode_rgba(&face.blob, face.image)?;
    let (w_us, h_us) = (w as usize, h as usize);

    let mut cov = vec![0.0f32; w_us * h_us];
    let tris = rasterize_band(face, (0.0, 1.0), (w_us, h_us), &mut cov);

    std::fs::create_dir_all(out_dir).ok();
    let _ = std::fs::write(
        out_dir.join("face_base.png"),
        crate::lash_write::encode_png_rgba(w, h, &rgba),
    );

    let mut hist = [0usize; 16];
    let mut covered = 0usize;
    let mut dark = 0usize;
    let mut marked = rgba.clone();
    // 暗阈值 135：实测正常肤色 182、头顶暗带 154；低于 135 基本只能是毛发/眉/眼线。
    let dark_line = 135.0f32;
    let mut blocks = vec![0usize; 8 * 8];
    for y in 0..h_us {
        for x in 0..w_us {
            let i = y * w_us + x;
            if cov[i] <= 0.0 {
                continue;
            }
            covered += 1;
            let p = i * 4;
            let l = luma(rgba[p], rgba[p + 1], rgba[p + 2]);
            hist[((l / 16.0) as usize).min(15)] += 1;
            let bx = (x * 8 / w_us).min(7);
            let by = (y * 8 / h_us).min(7);
            blocks[by * 8 + bx] += 1;
            if l < dark_line {
                dark += 1;
                marked[p] = 255;
                marked[p + 1] = 0;
                marked[p + 2] = 0;
            }
        }
    }
    let _ = std::fs::write(
        out_dir.join("face_dark.png"),
        crate::lash_write::encode_png_rgba(w, h, &marked),
    );

    let mut out = format!(
        "面部槽 mesh {} prim {}（材质 {}），贴图 {}×{}，UV 覆盖 {} 个三角形 / {} 像素（占全图 {:.1}%）\n\
         暗于 {} 的像素：{}（占覆盖区 {:.2}%）\n亮度直方图：\n",
        face.mesh,
        face.prim,
        face.material,
        w,
        h,
        tris,
        covered,
        covered as f32 / (w_us * h_us) as f32 * 100.0,
        dark_line,
        dark,
        dark as f32 / covered as f32 * 100.0
    );
    for (bin, n) in hist.iter().enumerate() {
        if *n == 0 {
            continue;
        }
        out.push_str(&format!(
            "  [{:>3}..{:>3}) {:>9}  {:>5.1}%\n",
            bin * 16,
            bin * 16 + 16,
            n,
            *n as f32 / covered as f32 * 100.0
        ));
    }
    let st = dark_world_stats(face, &rgba, (w_us, h_us), dark_line);
    out.push_str(&format!(
        "\n暗像素世界坐标：{} / 覆盖 {} 像素\n  x {:+.3}..{:+.3}  y {:+.3}..{:+.3}  z {:+.3}..{:+.3}\n\
         覆盖区 y 跨度 {:+.3}..{:+.3}\n",
        st.dark,
        st.covered,
        st.x_range.0,
        st.x_range.1,
        st.y_range.0,
        st.y_range.1,
        st.z_range.0,
        st.z_range.1,
        st.covered_y.0,
        st.covered_y.1
    ));
    out.push_str("  |x| 直方图（0..0.12，每 0.0075 一档）：\n   ");
    for (i, n) in st.x_bins.iter().enumerate() {
        out.push_str(&format!(" {:.3}:{}", i as f32 * 0.0075, n));
    }
    out.push_str("\n  y 直方图（1.60..1.84，每 0.015 一档）：\n   ");
    for (i, n) in st.y_bins.iter().enumerate() {
        out.push_str(&format!(" {:.2}:{}", 1.60 + i as f32 * 0.015, n));
    }
    out.push_str("\n  z 直方图（-0.12..0.12，每 0.015 一档，+z 为脸正面）：\n   ");
    for (i, n) in st.z_bins.iter().enumerate() {
        out.push_str(&format!(" {:+.2}:{}", -0.12 + i as f32 * 0.015, n));
    }
    out.push('\n');
    out.push_str("UV 8×8 分块覆盖像素数（行=v 升序，列=u 升序）：\n");
    for by in 0..8 {
        out.push_str("  ");
        for bx in 0..8 {
            out.push_str(&format!("{:>8}", blocks[by * 8 + bx]));
        }
        out.push('\n');
    }
    let _ = std::fs::write(out_dir.join("face_probe.txt"), &out);
    Ok(out)
}

/// 沿 UV `v` 方向的亮度剖面：每 0.01 一档统计该行上被头皮 UV 覆盖像素的平均亮度。
///
/// 用途是**定 band**：头顶暗箍到底从哪个 v 起、到哪个 v 止、有多暗，一条剖面就看清了，
/// 不用靠猜历史记录里的 `0.02..0.19`。
pub fn v_profile(file: &GlbFile, options: &ScalpToneOptions) -> Result<String> {
    let surfaces = read_surfaces(file);
    let (scalp_idx, ..) = pick_surfaces(&surfaces, file, options)?;
    let s = &surfaces[scalp_idx];
    let (w, h, rgba) = decode_rgba(&s.blob, s.image)?;
    let (w_us, h_us) = (w as usize, h as usize);
    let mut cov = vec![0.0f32; w_us * h_us];
    rasterize_band(s, (0.0, 0.30), (w_us, h_us), &mut cov);
    let mut out = format!(
        "头皮 primitive mesh {} prim {}（材质 {}），贴图 {}×{}\n\
         v区间       覆盖像素   平均亮度   p10    p50    p90  估计世界高度(中位)\n",
        s.mesh, s.prim, s.material, w, h
    );
    let bucket = 0.01f32;
    let rows = 30;
    for r in 0..rows {
        let v0 = r as f32 * bucket;
        let v1 = v0 + bucket;
        let y0 = (v0 * h_us as f32) as usize;
        let y1 = ((v1 * h_us as f32) as usize).min(h_us);
        let mut vals: Vec<f32> = Vec::new();
        for y in y0..y1 {
            for x in 0..w_us {
                if cov[y * w_us + x] > 0.0 {
                    let i = (y * w_us + x) * 4;
                    vals.push(luma(rgba[i], rgba[i + 1], rgba[i + 2]));
                }
            }
        }
        if vals.is_empty() {
            continue;
        }
        let n = vals.len();
        vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mean: f32 = vals.iter().sum::<f32>() / n as f32;
        let q = |p: f32| vals[((n as f32 - 1.0) * p) as usize];
        out.push_str(&format!(
            "{v0:.2}..{v1:.2}  {n:>8}  {mean:>8.1}  {q10:>5.0}  {q50:>5.0}  {q90:>5.0}\n",
            v0 = v0,
            v1 = v1,
            n = n,
            mean = mean,
            q10 = q(0.10),
            q50 = q(0.50),
            q90 = q(0.90),
        ));
    }
    Ok(out)
}

/// 实测探针：把每个 primitive 的「带内三角形数 / 头部占比 / 带内三角形平均高度 /
/// 带内像素实测亮度」打成一张表，用于校准 UV 带与槽位识别。
///
/// 为什么要在产线里留一个诊断口：头顶暗带的位置是**美术贴图给的事实**，换资产就会变。
/// 出问题时要能一眼看出是「槽选错了」「带设错了」还是「图里本来就不暗」，
/// 而不是靠肉眼盯着渲染图猜。
pub fn probe(file: &GlbFile, band: (f32, f32)) -> Result<String> {
    let surfaces = read_surfaces(file);
    let y_top = surfaces
        .iter()
        .map(|s| s.y_bounds().1)
        .fold(f32::NEG_INFINITY, f32::max);
    let y_floor = y_top - 0.28;
    let mut out = String::new();
    out.push_str(&format!(
        "资产：{} 个带 baseColor 贴图的 primitive；头顶 y = {:.3} m\n",
        surfaces.len(),
        y_top
    ));
    out.push_str("idx  mesh prim mat  材质名                    y范围(m)            带内三角  带内均高(m)  头部占比  带内亮度  尺寸\n");
    for (i, s) in surfaces.iter().enumerate() {
        let (y0, y1) = s.y_bounds();
        let (band_tris, mean_y) = s.band_tris(band, y_top);
        let mat_name = file.json["materials"][s.material]["name"]
            .as_str()
            .unwrap_or("(无名)")
            .to_string();
        let (luma_txt, size_txt) = match s.band_luma(band) {
            Ok((l, n, w, h)) => (format!("{l:5.1}({n})"), format!("{w}x{h}")),
            Err(_) => ("—".to_string(), "—".to_string()),
        };
        out.push_str(&format!(
            "{i:>3}  {mesh:>4} {prim:>4} {mat:>3}  {name:<24} {y0:>7.3}..{y1:<7.3}  {bt:>7}  {my:>10.3}  {hr:>7.0}%  {luma_txt:<12} {size_txt}\n",
            i = i,
            mesh = s.mesh,
            prim = s.prim,
            mat = s.material,
            name = mat_name.chars().take(24).collect::<String>(),
            y0 = y0,
            y1 = y1,
            bt = band_tris,
            my = mean_y,
            hr = s.head_ratio(y_floor) * 100.0,
            luma_txt = luma_txt,
            size_txt = size_txt,
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset() -> Option<GlbFile> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/default_male_mote3_facefix.glb");
        if !path.exists() {
            return None;
        }
        Some(GlbFile::from_path(&path).expect("读 mote3"))
    }

    /// 端到端：统一后必须多出一个 image/texture，且引用旧图的材质都切到新图。
    ///
    /// 这是「头皮统一真落盘」的唯一凭据——没有新 image，产物里还是那张带暗箍的躯干图。
    #[test]
    fn unify_writes_a_new_base_texture_and_retargets_materials() {
        let Some(file) = asset() else {
            return;
        };
        let images_before = file.len("images");
        let textures_before = file.len("textures");
        let (out, report) = unify_scalp_tone(&file, &ScalpToneOptions::default()).expect("统一");

        assert_eq!(out.len("images"), images_before + 1, "该多一张统一后的贴图");
        assert_eq!(out.len("textures"), textures_before + 1);
        assert_eq!(
            out.json["images"][report.image_index]["mimeType"], "image/jpeg",
            "躯干图原始是 JPEG，重编码后仍应是 JPEG"
        );
        assert!(
            !report.material_indices.is_empty(),
            "至少要有一个材质切到新图"
        );
        for m in &report.material_indices {
            let idx = out.json["materials"][*m]["pbrMetallicRoughness"]["baseColorTexture"]
                ["index"]
                .as_u64()
                .expect("材质仍有 baseColorTexture");
            assert_eq!(idx as usize, report.texture_index, "材质 {m} 没切到新图");
        }
        assert!(report.masked_pixels > 0, "带内像素数为 0，等于没统一");
        assert!(
            report.masked_ratio > 0.0001 && report.masked_ratio < 0.3,
            "带内比例 {:.4} 不合理（整张图被改或几乎没改）",
            report.masked_ratio
        );
    }

    /// 核心语义：带内亮度必须被抬到面部色附近。
    ///
    /// 实测躯干图头顶带亮度 157、面部 188；统一后带内亮度应显著上升且逼近目标色。
    #[test]
    fn band_luma_rises_toward_face_color() {
        let Some(file) = asset() else {
            return;
        };
        let (_, report) = unify_scalp_tone(&file, &ScalpToneOptions::default()).expect("统一");
        println!("{}", report.summary());
        println!("notes: {:#?}", report.notes);
        // 关键指标不是「带内平均亮度涨了多少」——带里大部分是正常肤色，平均会被稀释；
        // 而是「暗于目标色的那批像素还剩多少」。
        println!(
            "核心区暗像素 {:.1}% → {:.2}%；整带 {:.1}% → {:.1}%",
            report.core_dark_ratio_before * 100.0,
            report.core_dark_ratio_after * 100.0,
            report.dark_ratio_before * 100.0,
            report.dark_ratio_after * 100.0
        );
        assert!(
            report.core_dark_ratio_before > 0.5,
            "统一前核心区暗像素只占 {:.1}%，本来就没什么可修（band 或槽选错了？）",
            report.core_dark_ratio_before * 100.0
        );
        assert!(
            report.core_dark_ratio_after <= 0.002,
            "核心区仍有 {:.2}% 像素暗于目标色 12 以上，暗箍没被抹平",
            report.core_dark_ratio_after * 100.0
        );
        assert!(
            report.dark_ratio_after <= 0.05,
            "整带仍有 {:.1}% 像素暗于目标色，连羽化区都不该这么多",
            report.dark_ratio_after * 100.0
        );
        let target_luma = luma(
            report.target_srgb[0],
            report.target_srgb[1],
            report.target_srgb[2],
        );
        assert!(
            (report.band_luma_after - target_luma).abs() <= 6.0,
            "统一后带内亮度 {:.1} 离目标色 {:.1} 太远（强度 1 该基本贴合）",
            report.band_luma_after,
            target_luma
        );
        assert!(
            report.band_luma_after > report.band_luma_before,
            "带内平均亮度没上升（{:.1} → {:.1}）",
            report.band_luma_before,
            report.band_luma_after
        );
    }

    /// 强度 0 必须被拒：静默返回原图会让调用方以为统一过了。
    #[test]
    fn zero_strength_is_rejected() {
        let Some(file) = asset() else {
            return;
        };
        let err = unify_scalp_tone(
            &file,
            &ScalpToneOptions {
                strength: 0.0,
                ..ScalpToneOptions::default()
            },
        )
        .expect_err("强度 0 该被拒");
        assert!(format!("{err}").contains("强度为 0"), "{err}");
    }

    /// 显式目标色 + 显式槽位：不依赖自动识别也能跑，且不要求存在面部槽。
    #[test]
    fn explicit_target_and_slot_skip_face_detection() {
        let Some(file) = asset() else {
            return;
        };
        let surfaces = read_surfaces(&file);
        let scalp = surfaces
            .iter()
            .enumerate()
            .max_by_key(|(_, s)| s.band_tris(DEFAULT_BAND, 0.0).0)
            .expect("有带内三角形")
            .1;
        let (_, report) = unify_scalp_tone(
            &file,
            &ScalpToneOptions {
                target: ScalpTarget::Srgb([200, 170, 150]),
                scalp_surface: Some((scalp.mesh, scalp.prim)),
                ..ScalpToneOptions::default()
            },
        )
        .expect("统一");
        assert_eq!(report.target_srgb, [200, 170, 150]);
        assert!(
            report.face_surface.is_none(),
            "显式目标色不该再去识别面部槽"
        );
    }

    /// 面部取色通道：必须在面部图上采到样本，且色值落在合理肤色区间。
    #[test]
    fn face_skin_color_is_sampled_from_face_surface() {
        let Some(file) = asset() else {
            return;
        };
        let surfaces = read_surfaces(&file);
        let (_, face_idx, _) =
            pick_surfaces(&surfaces, &file, &ScalpToneOptions::default()).expect("识别");
        let face = &surfaces[face_idx.expect("有面部槽")];
        let color = face_skin_color(face, DEFAULT_BAND).expect("取色");
        let l = luma(color[0], color[1], color[2]);
        println!("面部实测色 rgb{color:?} 亮度 {l:.1}");
        assert!(
            (150.0..=215.0).contains(&l),
            "面部实测肤色亮度 {l:.1} 不在合理肤色区间（取色可能采到了眉/唇/眼）"
        );
        assert!(
            color[0] >= color[1] && color[1] >= color[2],
            "面部实测色 rgb{color:?} 通道顺序不像肤色"
        );
    }
}
