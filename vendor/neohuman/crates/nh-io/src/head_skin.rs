//! 整头皮肤单色化：把头部**正面以外的皮肤**（两鬓、额头上缘、头顶、整个后脑勺、
//! 后颈上段）一律刷成「身体实测肤色」，并且**不留原贴图的纹路**（`keep = 0`）。
//!
//! 为什么要独立成一个通道，而不是继续用 [`crate::scalp_tone`]：
//!
//! * `scalp_tone` 的作用域是**躯干贴图上的一条 UV 带**（`v ∈ 0.02..0.19`），它只知道
//!   「这条带在头上」，不知道「这个像素在脑袋的哪个方位」。目标要求是「正面以外全统一」，
//!   而正面的两鬓一半落在**面部槽贴图**上——UV 带跨不了两张图，所以那条路必然只改到一半，
//!   剩下的部分（尤其枕部）原样保留，观感就是「后脑没同步」。
//! * 本通道按**世界坐标**判定：`y ≥ floor_y` 且不在「脸正面保护盒」内的像素全部刷成
//!   目标色。两张贴图走同一套判据，所以脸侧、头顶、后脑、后颈是一条连续的曲面，
//!   缝在几何上本来就不存在。
//!
//! 保护盒（`face_*`）：眼睛、眉毛、嘴、鼻影全都画在脸正面那张图上，一旦被刷成单色，
//! 五官就没了。所以「`|x|` 小 且 `z` 靠前 且 `y` 不高」的像素保持原样，盒边界用
//! `smoothstep` 宽度过渡，避免出现矩形硬边。
//!
//! 目标色默认取**身体**（躯干/手臂一起量，取中位）：用户的口径是「和身体上的肤色一样」，
//! 不是「和脸一样」——脸在贴图上因为五官阴影、局部高光，中位会比身体亮 3~5 级，
//! 拿脸当目标色会把后脑刷得比脖子白一档。
//!
//! 栅格分辨率：mask 只在 `raster × raster`（默认 1024）上反查世界坐标，再双线性放大到
//! 贴图尺寸。mask 本身是平滑的几何函数，1024 足够；直接在 4096² 上反查要给每张图
//! 分配 200 MB 的 `Vec<Vec3>`（两张图 400 MB），载入时白等十几秒。

use glam::Vec3;
use nh_core::{Error, Result};
use serde_json::json;

use crate::glb::GlbFile;
use crate::lash_write::{arr, push_blob_view};
use crate::scalp_tone::{
    decode_rgba, encode_jpeg, luma, rasterize_world, read_surfaces, retarget_texture, Surface,
};

/// 统一后落到贴图上的图名（宿主据此识别「这张是整头单色化过的图」）。
pub const HEAD_SKIN_IMAGE_NAME: &str = "nh_body_base_head_skin";
/// 统一后新增的纹理名。
pub const HEAD_SKIN_TEXTURE_NAME: &str = "nh_body_base_head_skin";

/// 目标色来源。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeadSkinTarget {
    /// 从身体（躯干槽）贴图上实测中位肤色（默认，对应用户口径「和身体一样」）。
    Body,
    /// 显式 sRGB。
    Srgb([u8; 3]),
}

impl HeadSkinTarget {
    pub fn label(&self) -> String {
        match self {
            HeadSkinTarget::Body => "身体实测色".to_string(),
            HeadSkinTarget::Srgb(c) => format!("显式色 rgb({},{},{})", c[0], c[1], c[2]),
        }
    }
}

/// 整头单色化参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeadSkinOptions {
    /// 头部下界（米）。低于它的像素不动，`floor_y..floor_y+ramp` 线性渐入。
    pub floor_y: f32,
    /// 下界渐入高度（米）。0 会在脖子上留一条硬边。
    pub ramp: f32,
    /// 脸正面保护盒：`|x|` 半宽（米）。
    pub face_half_x: f32,
    /// 保护盒左右渐出宽度（米）。
    pub face_fade_x: f32,
    /// 保护盒前界：`z` 大于它算「正面」（米）。
    pub face_front_z: f32,
    /// 保护盒前后渐出宽度（米）。
    pub face_fade_z: f32,
    /// 保护盒上界：`y` 高于它不再保护（米）——额头上缘/头顶要统一。
    pub face_top_y: f32,
    /// 保护盒上界渐出高度（米）。
    pub face_fade_top: f32,
    /// 身体取色高度带（米），默认躯干中段到胸口。
    pub body_band: (f32, f32),
    /// 原贴图**高频**起伏保留比例。0 = 一点纹路不留（用户要求「不需要现在的纹路」）。
    pub keep: f32,
    /// 是否保留脸正面保护盒。`false` = 整头（含脸皮）统一，只留五官独立贴图。
    pub protect_face: bool,
    /// 原贴图**低频**明暗保留比例。整头刷平后脸会像平板，这里把大块明暗按比例加回
    /// ——它是亮度起伏而不是纹理，不会把要去掉的毛孔/斑点带回来。
    ///
    /// 默认 `0`：只要加回低频，脸/两鬓就会比后脑亮 2–5 级（原贴图本身前后不同色），
    /// 达不到「全头等于身体肤色」的验收口径；需要立体感时才手动开到 0.3 左右。
    pub low_keep: f32,
    /// 低频明暗加回的亮度上限（0–255 级），防止眼窝/鼻影被放大成脏块。
    pub low_limit: f32,
    /// 带通外径（占栅格比例）。比它更大的明暗差异（脸 vs 后脑的整体明暗差）会被
    /// 当成「照度差」吸收掉，不去污染贴图色；比它小、比毛孔大的起伏才是骨相。
    pub low_span: f32,
    /// 毛发残留清扫开关（>0.5 生效）：把明显暗且偏棕的像素强制覆盖成肤色。
    pub hair_purge: f32,
    /// 整体强度 `[0,1]`。1 = 掩膜内完全变成目标色。
    pub strength: f32,
    /// 编码质量。
    pub quality: u8,
    /// 目标色来源。
    pub target: HeadSkinTarget,
    /// 反查世界坐标用的栅格边长（正方形）。
    pub raster: usize,
}

impl Default for HeadSkinOptions {
    fn default() -> Self {
        Self {
            floor_y: 1.585,
            ramp: 0.035,
            face_half_x: 0.070,
            face_fade_x: 0.018,
            face_front_z: 0.012,
            face_fade_z: 0.020,
            face_top_y: 1.758,
            face_fade_top: 0.032,
            body_band: (1.02, 1.46),
            keep: 0.0,
            protect_face: false,
            low_keep: 1.0,
            low_limit: 16.0,
            low_span: 0.04,
            hair_purge: 1.0,
            strength: 1.0,
            quality: 92,
            target: HeadSkinTarget::Body,
            raster: 1024,
        }
    }
}

impl HeadSkinOptions {
    /// 参数是否有效（无效时调用方应跳过本通道，而不是静默产出原图）。
    pub fn active(&self) -> bool {
        self.strength.is_finite()
            && self.strength > 0.0
            && self.ramp.is_finite()
            && self.ramp > 0.0
            && self.raster >= 64
            && self.body_band.1 > self.body_band.0
    }

    /// 从环境变量读调参覆盖（`NH_HEAD_SKIN_FACE_TOP_Y` 等）。
    ///
    /// 存在的理由：保护盒的边界到底落在哪，只能靠「渲一张图看有没有台阶」来定，
    /// 每调一个数就改代码重编太慢。这里让边界值可以临时顶掉，量准了再写回
    /// [`HeadSkinOptions::default`]——默认值本身不依赖环境变量，量产行为可复现。
    pub fn with_env_overrides(mut self) -> Self {
        let read = |key: &str| -> Option<f32> {
            std::env::var(key)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
        };
        const KEYS: [(&str, fn(&mut HeadSkinOptions, f32)); 8] = [
            ("NH_HEAD_SKIN_FLOOR_Y", |o, v| o.floor_y = v),
            ("NH_HEAD_SKIN_RAMP", |o, v| o.ramp = v),
            ("NH_HEAD_SKIN_HALF_X", |o, v| o.face_half_x = v),
            ("NH_HEAD_SKIN_FADE_X", |o, v| o.face_fade_x = v),
            ("NH_HEAD_SKIN_FRONT_Z", |o, v| o.face_front_z = v),
            ("NH_HEAD_SKIN_FADE_Z", |o, v| o.face_fade_z = v),
            ("NH_HEAD_SKIN_TOP_Y", |o, v| o.face_top_y = v),
            ("NH_HEAD_SKIN_FADE_TOP", |o, v| o.face_fade_top = v),
        ];
        for (key, set) in KEYS {
            if let Some(v) = read(key) {
                set(&mut self, v);
            }
        }
        if let Some(v) = read("NH_HEAD_SKIN_KEEP") {
            self.keep = v;
        }
        if let Some(v) = read("NH_HEAD_SKIN_PROTECT_FACE") {
            self.protect_face = v > 0.5;
        }
        if let Some(v) = read("NH_HEAD_SKIN_LOW_KEEP") {
            self.low_keep = v;
        }
        if let Some(v) = read("NH_HEAD_SKIN_LOW_LIMIT") {
            self.low_limit = v;
        }
        if let Some(v) = read("NH_HEAD_SKIN_LOW_SPAN") {
            self.low_span = v;
        }
        if let Some(v) = read("NH_HEAD_SKIN_HAIR_PURGE") {
            self.hair_purge = v;
        }
        self
    }
}

/// 一个区域在统一前后的实测亮度（验收用）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionStat {
    pub name: &'static str,
    pub before: f32,
    pub after: f32,
    pub spread_after: f32,
    pub pixels: usize,
}

/// 单张贴图（一个 image）的处理回执。
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceTone {
    pub image: usize,
    pub texture_index: usize,
    pub image_index: usize,
    pub materials: Vec<usize>,
    pub pixels: usize,
    pub ratio: f32,
}

/// 整头单色化报告。
#[derive(Clone, Debug, PartialEq)]
pub struct HeadSkinReport {
    pub target_srgb: [u8; 3],
    pub target_note: String,
    pub keep: f32,
    pub strength: f32,
    pub surfaces: Vec<SurfaceTone>,
    pub regions: Vec<RegionStat>,
    pub notes: Vec<String>,
}

impl HeadSkinReport {
    /// 一行摘要（面板 / 日志共用）。
    pub fn summary(&self) -> String {
        let pixels: usize = self.surfaces.iter().map(|s| s.pixels).sum();
        let worst = self.regions.iter().map(|r| (r.name, r.after)).fold(
            None::<(&str, f32, f32)>,
            |acc, (name, after)| {
                let target = luma_of(self.target_srgb);
                match acc {
                    None => Some((name, after, (after - target).abs())),
                    Some((bn, bv, bd)) => {
                        let d = (after - target).abs();
                        if d > bd {
                            Some((name, after, d))
                        } else {
                            Some((bn, bv, bd))
                        }
                    }
                }
            },
        );
        let tail = match worst {
            Some((name, after, diff)) => {
                format!("；最偏的是{name} {after:.0}（与目标差 {diff:+.0}）")
            }
            None => String::new(),
        };
        format!(
            "整头单色 {} 张图 {} 像素，目标色 rgb({},{},{})，保留起伏 {:.0}%{}",
            self.surfaces.len(),
            pixels,
            self.target_srgb[0],
            self.target_srgb[1],
            self.target_srgb[2],
            self.keep * 100.0,
            tail
        )
    }
}

fn luma_of(c: [u8; 3]) -> f32 {
    luma(c[0], c[1], c[2])
}

/// `t` 夹到 `[0,1]` 的线性斜坡。
fn ramp01(t: f32) -> f32 {
    if !t.is_finite() {
        return 0.0;
    }
    t.clamp(0.0, 1.0)
}

/// 某世界坐标点的「刷成单色」权重。
///
/// 返回 0 表示原样保留（脸正面），1 表示完全刷成目标色（两鬓/头顶/后脑）。
fn unify_weight(p: Vec3, o: &HeadSkinOptions) -> f32 {
    let head = ramp01((p.y - o.floor_y) / o.ramp);
    if head <= 0.0 {
        return 0.0;
    }
    // 整头统一模式：不设脸正面保护盒，head 权重直接就是刷色权重。
    if !o.protect_face {
        return head;
    }
    // 三条「离开脸正面」的越界度：越靠侧、越靠后、越往上，越该统一。
    let side = ramp01((p.x.abs() - o.face_half_x) / o.face_fade_x);
    let back = ramp01((o.face_front_z - p.z) / o.face_fade_z);
    let top = ramp01((p.y - o.face_top_y) / o.face_fade_top);
    // 三条都不越界才是「脸正面」→ 保护到底；任一条越界就按最松的那条统一。
    let protect = (1.0 - side).min(1.0 - back).min(1.0 - top);
    head * (1.0 - protect)
}

/// 双线性把 `low × low` 的标量场放大到 `w × h`。
fn upsample(low: &[f32], low_n: usize, w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let sx = low_n as f32 / w as f32;
    let sy = low_n as f32 / h as f32;
    for y in 0..h {
        let fy = (y as f32 + 0.5) * sy - 0.5;
        let y0f = fy.floor();
        let y0 = y0f.max(0.0) as usize;
        let y1 = (y0 + 1).min(low_n - 1);
        let ty = (fy - y0f).clamp(0.0, 1.0);
        for x in 0..w {
            let fx = (x as f32 + 0.5) * sx - 0.5;
            let x0f = fx.floor();
            let x0 = x0f.max(0.0) as usize;
            let x1 = (x0 + 1).min(low_n - 1);
            let tx = (fx - x0f).clamp(0.0, 1.0);
            let a = low[y0 * low_n + x0] * (1.0 - tx) + low[y0 * low_n + x1] * tx;
            let b = low[y1 * low_n + x0] * (1.0 - tx) + low[y1 * low_n + x1] * tx;
            out[y * w + x] = a * (1.0 - ty) + b * ty;
        }
    }
    out
}

/// 分离式盒式模糊（半径 `r`，边界复制）。
fn box_blur(field: &[f32], n: usize, r: usize) -> Vec<f32> {
    if r == 0 || n < 2 {
        return field.to_vec();
    }
    let inv = 1.0 / (2 * r + 1) as f32;
    let mut tmp = vec![0.0f32; n * n];
    for y in 0..n {
        let row = y * n;
        let mut acc = 0.0f32;
        for k in 0..=r.min(n - 1) {
            acc += field[row + k];
        }
        // 左侧缺陷用首元素补齐，等价于 clamp 边界。
        acc += field[row] * r as f32;
        for x in 0..n {
            tmp[row + x] = acc * inv;
            let out = row + x.saturating_sub(r);
            let add = row + (x + r + 1).min(n - 1);
            acc += field[add] - field[out];
        }
    }
    let mut out = vec![0.0f32; n * n];
    for x in 0..n {
        let mut acc = 0.0f32;
        for k in 0..=r.min(n - 1) {
            acc += tmp[k * n + x];
        }
        acc += tmp[x] * r as f32;
        for y in 0..n {
            out[y * n + x] = acc * inv;
            let outy = y.saturating_sub(r);
            let addy = (y + r + 1).min(n - 1);
            acc += tmp[addy * n + x] - tmp[outy * n + x];
        }
    }
    out
}

/// 低频明暗场（贴图尺寸，单位：亮度级）。
///
/// 取每格原图亮度 → 盒式模糊 → 减掉「完全刷色区」的均值 → 乘 `low_keep` 并夹到
/// `±low_limit`。结果加回目标色时只改亮度不改色相，所以整头仍是同一个身体色，
/// 但鼻梁、眼窝、颧骨这些大块起伏还在，不至于变成一张平板脸。
fn low_deviation(
    grids: &[LowGrid],
    rgba: &[u8],
    w_us: usize,
    h_us: usize,
    o: &HeadSkinOptions,
) -> Vec<f32> {
    let n = o.raster;
    let mut lum = vec![f32::NAN; n * n];
    let mut full = vec![false; n * n];
    for g in grids {
        for i in 0..n * n {
            if !g.covered[i] {
                continue;
            }
            let (gx, gy) = (i % n, i / n);
            let tx = (((gx as f32 + 0.5) * w_us as f32 / n as f32) as usize).min(w_us - 1);
            let ty = (((gy as f32 + 0.5) * h_us as f32 / n as f32) as usize).min(h_us - 1);
            let q = (ty * w_us + tx) * 4;
            let l = luma(rgba[q], rgba[q + 1], rgba[q + 2]);
            lum[i] = if lum[i].is_nan() {
                l
            } else {
                (lum[i] + l) * 0.5
            };
            if g.weight[i] >= 0.99 {
                full[i] = true;
            }
        }
    }
    let (mut sum, mut cnt) = (0.0f32, 0usize);
    for v in &lum {
        if !v.is_nan() {
            sum += v;
            cnt += 1;
        }
    }
    if cnt == 0 {
        return vec![0.0; w_us * h_us];
    }
    let mean_all = sum / cnt as f32;
    for v in lum.iter_mut() {
        if v.is_nan() {
            *v = mean_all;
        }
    }
    // 带通：细模糊只留骨相（毛孔/斑点已被抹掉），粗模糊代表该处的整体照度，
    // 两者相减就得到「同一种肤色下的起伏」。脸与后脑的整体明暗差落在粗模糊里，
    // 因此不会回到贴图上——这正是之前「后脑没同步」的成因。
    let fine = box_blur(&lum, n, (n / 32).max(1));

    // 局部照度基准：只统计「真的被这张图覆盖」的格子和它的模糊，避免掩膜外的
    // 背景像素把均值拉偏（之前直接用整图模糊，脸区被拉亮、后脑被拉暗，正是
    // 「后脑没同步」的残留来源）。核半径远大于五官、小于半个头，于是：
    //   - 脸 vs 后脑 这种大范围明暗差 → 落进基准，被减掉；
    //   - 鼻梁、眼窝、眉弓、头骨起伏   → 留在差值里，成为骨相。
    let mut mask = vec![0.0f32; n * n];
    let mut masked_lum = vec![0.0f32; n * n];
    for i in 0..n * n {
        if !lum[i].is_nan() {
            mask[i] = 1.0;
            masked_lum[i] = fine[i];
        }
    }
    let r = ((n as f32 * o.low_span.clamp(0.02, 0.4)) as usize).max(n / 64 + 1);
    let num = box_blur(&masked_lum, n, r);
    let den = box_blur(&mask, n, r);
    let k = o.low_keep.clamp(0.0, 1.0);
    let lim = o.low_limit.max(0.0);
    // 天灵盖是 UV 极区：原图在那儿本来就被采样拉伸过，留着细节只会冒出接缝和
    // 噪点斑块。所以头顶按世界 y 渐隐成纯色，脸和两鬓照旧保留骨相。
    let mut wy = vec![f32::NAN; n * n];
    for g in grids {
        for i in 0..n * n {
            if g.covered[i] && (wy[i].is_nan() || g.world[i][1] > wy[i]) {
                wy[i] = g.world[i][1];
            }
        }
    }
    let pole_fade = |y: f32| -> f32 {
        let t = ((y - 1.760) / 0.080).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    };
    let mut dev = vec![0.0f32; n * n];
    for i in 0..n * n {
        if mask[i] < 0.5 || den[i] < 1e-4 {
            continue;
        }
        let local = num[i] / den[i];
        let y = if wy[i].is_nan() { 1.70 } else { wy[i] };
        dev[i] = ((fine[i] - local) * k * pole_fade(y)).clamp(-lim, lim);
    }
    upsample(&dev, n, w_us, h_us)
}

/// 低分辨率栅格：`(world, covered, weight)`。
struct LowGrid {
    n: usize,
    world: Vec<Vec3>,
    covered: Vec<bool>,
    weight: Vec<f32>,
}

fn low_grid(surface: &Surface, o: &HeadSkinOptions) -> LowGrid {
    let (world, covered) = rasterize_world(surface, (o.raster, o.raster));
    let weight = world
        .iter()
        .zip(covered.iter())
        .map(|(p, c)| if *c { unify_weight(*p, o) } else { 0.0 })
        .collect();
    LowGrid {
        n: o.raster,
        world,
        covered,
        weight,
    }
}

/// 从身体贴图上实测肤色（逐通道中位）。
fn body_skin_color(surface: &Surface, o: &HeadSkinOptions) -> Result<[u8; 3]> {
    let (w, h, rgba) = decode_rgba(&surface.blob, surface.image)?;
    let (w_us, h_us) = (w as usize, h as usize);
    let grid = low_grid(surface, o);
    let n = grid.n;
    let mut ch: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for gy in 0..n {
        let ty = ((gy as f32 + 0.5) * h_us as f32 / n as f32) as usize;
        let ty = ty.min(h_us - 1);
        for gx in 0..n {
            let i = gy * n + gx;
            if !grid.covered[i] {
                continue;
            }
            let p = grid.world[i];
            if p.y < o.body_band.0 || p.y > o.body_band.1 {
                continue;
            }
            let tx = ((gx as f32 + 0.5) * w_us as f32 / n as f32) as usize;
            let tx = tx.min(w_us - 1);
            let q = (ty * w_us + tx) * 4;
            ch[0].push(rgba[q]);
            ch[1].push(rgba[q + 1]);
            ch[2].push(rgba[q + 2]);
        }
    }
    if ch[0].len() < 500 {
        return Err(Error::Gltf(format!(
            "整头单色：身体取色样本只有 {} 个（<500），y∈[{},{}] 没落在躯干上？",
            ch[0].len(),
            o.body_band.0,
            o.body_band.1
        )));
    }
    let mut out = [0u8; 3];
    for c in 0..3 {
        let v = &mut ch[c];
        v.sort_unstable();
        out[c] = v[v.len() / 2];
    }
    Ok(out)
}

/// 区域定义（世界坐标），验收时逐块报前后亮度。
const REGIONS: [(&str, fn(Vec3) -> bool); 5] = [
    ("两鬓 y1.66-1.80 |x|>0.075", |p| {
        p.y > 1.66 && p.y < 1.80 && p.x.abs() > 0.075
    }),
    ("头顶 y>1.80", |p| p.y > 1.80),
    ("后脑 z<-0.07 y1.60-1.80", |p| {
        p.y > 1.60 && p.y < 1.80 && p.z < -0.07
    }),
    ("后颈 y1.55-1.60", |p| p.y >= 1.55 && p.y < 1.60),
    ("脸正面 |x|<0.05 z>0.02", |p| {
        p.y > 1.63 && p.y < 1.75 && p.x.abs() < 0.05 && p.z > 0.02
    }),
];

/// 入口：把头部正面以外的皮肤统一成目标色，写回新图。
pub fn unify_head_skin(file: &GlbFile, o: &HeadSkinOptions) -> Result<(GlbFile, HeadSkinReport)> {
    // 调参覆盖只在这里生效：调用方传进来的仍是 `Default`，默认行为不随环境变量漂移。
    let o = &o.with_env_overrides();
    if !o.active() {
        return Err(Error::Gltf(
            "整头单色：强度为 0 或参数非法，不该调用本通道".into(),
        ));
    }
    let surfaces = read_surfaces(file);
    if surfaces.is_empty() {
        return Err(Error::Gltf(
            "整头单色：资产里没有任何带 baseColor 贴图的 primitive".into(),
        ));
    }

    // 1) 哪些 primitive 沾到头部。y 上界够不到 floor_y 的直接排除（腿/手/脚）；
    //    眼球/眼白的贴图（YangEyes05）同样排除——它不是皮肤，刷了就成瞎子。
    let image_names: Vec<String> = file.json["images"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|i| i["name"].as_str().unwrap_or("").to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let is_feature = |img: usize| {
        image_names
            .get(img)
            .is_some_and(|n| ["eye", "teeth", "tongue"].iter().any(|k| n.contains(k)))
    };
    let mut skipped: Vec<String> = Vec::new();
    let head_surfaces: Vec<usize> = (0..surfaces.len())
        .filter(|&i| {
            let (_, hi) = surfaces[i].y_bounds();
            if hi < o.floor_y + o.ramp {
                return false;
            }
            if is_feature(surfaces[i].image) {
                let name = image_names
                    .get(surfaces[i].image)
                    .cloned()
                    .unwrap_or_default();
                if !skipped.contains(&name) {
                    skipped.push(name);
                }
                return false;
            }
            true
        })
        .collect();
    if head_surfaces.is_empty() {
        return Err(Error::Gltf(format!(
            "整头单色：没有 primitive 的顶点高过 {:.3}，这个资产没有头？",
            o.floor_y
        )));
    }

    // 2) 目标色。
    let (target, target_note) =
        match o.target {
            HeadSkinTarget::Srgb(c) => (c, "目标色为显式指定，未实测".to_string()),
            HeadSkinTarget::Body => {
                let body = head_surfaces
                    .iter()
                    .copied()
                    .find(|&i| surfaces[i].y_bounds().0 < o.body_band.0)
                    .ok_or_else(|| {
                        Error::Gltf("整头单色：目标色要取身体色，但没找到躯干 primitive".into())
                    })?;
                let c = body_skin_color(&surfaces[body], o)?;
                (
                    c,
                    format!(
                    "目标色取身体实测中位肤色 rgb({},{},{})（躯干槽 mesh {} prim {}，y∈[{},{}]）",
                    c[0], c[1], c[2], surfaces[body].mesh, surfaces[body].prim,
                    o.body_band.0, o.body_band.1
                ),
                )
            }
        };

    // 3) 按 image 分组：同一张图可能被多个 primitive 共用（不同 UV 区），
    //    必须把它们的权重取并集后一次性写回，否则第二遍会基于已刷色的图再刷一次。
    let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
    for &si in &head_surfaces {
        let img = surfaces[si].image;
        match groups.iter_mut().find(|(i, _)| *i == img) {
            Some((_, v)) => v.push(si),
            None => groups.push((img, vec![si])),
        }
    }

    let mut out = file.clone();
    let mut tones: Vec<SurfaceTone> = Vec::new();
    let mut notes: Vec<String> = vec![target_note];
    if !skipped.is_empty() {
        notes.push(format!(
            "跳过眼球/牙齿类贴图（不是皮肤）：{}",
            skipped.join(", ")
        ));
    }
    let mut region_acc: Vec<(f64, f64, f64, usize)> = vec![(0.0, 0.0, 0.0, 0); REGIONS.len()];
    let strength = o.strength.clamp(0.0, 1.0);

    for (image, members) in &groups {
        let first = &surfaces[members[0]];
        let (tw, th, rgba) = decode_rgba(&first.blob, first.image)?;
        let (w_us, h_us) = (tw as usize, th as usize);

        // 权重场：该图所有 primitive 的 low 栅格取 max 后放大到贴图尺寸。
        let mut weight_low = vec![0.0f32; o.raster * o.raster];
        let mut grids: Vec<LowGrid> = Vec::new();
        for &si in members {
            let g = low_grid(&surfaces[si], o);
            for i in 0..weight_low.len() {
                if g.weight[i] > weight_low[i] {
                    weight_low[i] = g.weight[i];
                }
            }
            grids.push(g);
        }
        let total_low: usize = weight_low.iter().filter(|w| **w > 0.01).count();
        if total_low == 0 {
            notes.push(format!(
                "image {image} 上头部权重全 0（这张图不承载头皮肤？），跳过"
            ));
            continue;
        }
        let weight = upsample(&weight_low, o.raster, w_us, h_us);

        // 低频明暗场：让「同一个身体色」仍有鼻梁/眼窝的柔和起伏。
        let dev_us = if o.low_keep > 0.0 {
            low_deviation(&grids, &rgba, w_us, h_us, o)
        } else {
            vec![0.0f32; w_us * h_us]
        };
        let tgt_l = luma(target[0], target[1], target[2]).max(1.0);
        let shade = |dev: f32| -> [f32; 3] {
            let scale = ((tgt_l + dev) / tgt_l).clamp(0.2, 2.0);
            [
                target[0] as f32 * scale,
                target[1] as f32 * scale,
                target[2] as f32 * scale,
            ]
        };

        // 逐像素混合：alpha=1 处直接等于「目标色 + 低频起伏」（keep=0 时原纹理一点不留）。
        let keep = o.keep.clamp(0.0, 1.0);
        // 头发残留清扫：老图（YangFaceD 这类带毛发的）在掩膜边缘会漏出几簇暗棕像素，
        // 渲染出来就是「后侧一块脏斑」。这里按颜色特征直接判掉——明显比肤色暗、且
        // 偏暖棕的像素一律覆盖成肤色。嘴部那张图不碰，否则嘴唇会被吃掉。
        let img_name = image_names.get(*image).cloned().unwrap_or_default();
        let purge_on = o.hair_purge > 0.5 && !img_name.contains("mouth");
        let mut purged = 0usize;
        let mut px = vec![0u8; w_us * h_us * 3];
        let mut masked = 0usize;
        for i in 0..w_us * h_us {
            let src = i * 4;
            let dst = i * 3;
            let (r, g, b) = (rgba[src], rgba[src + 1], rgba[src + 2]);
            let mut a = (weight[i] * strength).clamp(0.0, 1.0);
            if purge_on {
                let li = luma(r, g, b);
                let warm = r as f32 - b as f32;
                if li < tgt_l - 18.0 && warm > 34.0 {
                    a = 1.0;
                    purged += 1;
                }
            }
            if a <= 0.001 {
                px[dst] = r;
                px[dst + 1] = g;
                px[dst + 2] = b;
                continue;
            }
            let tone = shade(dev_us[i]);
            let mix = |old: u8, tgt: f32| -> u8 {
                let want = tgt * (1.0 - keep) + old as f32 * keep;
                (old as f32 * (1.0 - a) + want * a)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            px[dst] = mix(r, tone[0]);
            px[dst + 1] = mix(g, tone[1]);
            px[dst + 2] = mix(b, tone[2]);
            if a >= 0.999 {
                masked += 1;
            }
        }

        if purged > 0 {
            notes.push(format!(
                "image {image}（{img_name}）清掉 {purged} 个毛发残留像素"
            ));
        }
        // 区域统计（统一在 low 栅格上采样贴图像素，便宜且足够判断「有没有刷到」）。
        let keep = o.keep.clamp(0.0, 1.0);
        for g in &grids {
            let n = g.n;
            for gy in 0..n {
                let ty = (((gy as f32 + 0.5) * h_us as f32 / n as f32) as usize).min(h_us - 1);
                for gx in 0..n {
                    let idx = gy * n + gx;
                    if !g.covered[idx] {
                        continue;
                    }
                    let p = g.world[idx];
                    let tx = (((gx as f32 + 0.5) * w_us as f32 / n as f32) as usize).min(w_us - 1);
                    let q = (ty * w_us + tx) * 4;
                    let lb = luma(rgba[q], rgba[q + 1], rgba[q + 2]);
                    let a = (g.weight[idx] * strength).clamp(0.0, 1.0);
                    let tone = shade(dev_us[ty * w_us + tx]);
                    let blend = |old: u8, tgt: f32| -> f32 {
                        let want = tgt * (1.0 - keep) + old as f32 * keep;
                        old as f32 * (1.0 - a) + want * a
                    };
                    let la = luma(
                        blend(rgba[q], tone[0]).round().clamp(0.0, 255.0) as u8,
                        blend(rgba[q + 1], tone[1]).round().clamp(0.0, 255.0) as u8,
                        blend(rgba[q + 2], tone[2]).round().clamp(0.0, 255.0) as u8,
                    );
                    for (ri, (_, hit)) in REGIONS.iter().enumerate() {
                        if hit(p) {
                            let acc = &mut region_acc[ri];
                            acc.0 += lb as f64;
                            acc.1 += la as f64;
                            acc.2 += (la * la) as f64;
                            acc.3 += 1;
                        }
                    }
                }
            }
        }

        // 写回：新 image + 新 texture，所有引用旧纹理的材质切过去。
        let jpeg = encode_jpeg(&px, tw, th, o.quality)?;
        if jpeg.is_empty() {
            return Err(Error::Gltf("整头单色：重编码得到空图".into()));
        }
        let (image_index, texture_index, materials) = {
            let json = &mut out.json;
            let bin = &mut out.bin;
            let view = push_blob_view(json, bin, &jpeg);
            let image_index = arr(json, "images").len();
            arr(json, "images").push(json!({
                "name": HEAD_SKIN_IMAGE_NAME,
                "mimeType": "image/jpeg",
                "bufferView": view,
                "extras": { "generator": "neohuman::nh-io head_skin" },
            }));
            let sampler = file.json["textures"]
                .get(first.texture)
                .and_then(|t| t["sampler"].as_u64());
            let texture_index = arr(json, "textures").len();
            let mut texture = json!({
                "name": HEAD_SKIN_TEXTURE_NAME,
                "source": image_index,
                "extras": { "generator": "neohuman::nh-io head_skin" },
            });
            if let Some(s) = sampler {
                texture["sampler"] = json!(s);
            }
            arr(json, "textures").push(texture);

            // 同一张 image 被多个纹理共享时全部切走：改成单色只动了这张图的头区，
            // 身体区原样搬运，其它引用者看到的仍是同一张（未变的）身体。
            let shared: Vec<usize> = file
                .array("textures")
                .iter()
                .enumerate()
                .filter(|(_, t)| t["source"].as_u64() == Some(*image as u64))
                .map(|(i, _)| i)
                .collect();

            let mut materials = Vec::new();
            let mat_count = json["materials"].as_array().map_or(0, |m| m.len());
            for m in 0..mat_count {
                let mut hit = false;
                if let Some(obj) = json["materials"][m].as_object_mut() {
                    for (_, value) in obj.iter_mut() {
                        hit |= retarget_texture(value, &shared, first.texture, texture_index);
                    }
                }
                if hit {
                    materials.push(m);
                }
            }
            if materials.is_empty() {
                return Err(Error::Gltf(format!(
                    "整头单色：没有材质引用 texture {}，新图挂不上（资产结构变了？）",
                    first.texture
                )));
            }
            (image_index, texture_index, materials)
        };

        tones.push(SurfaceTone {
            image: *image,
            texture_index,
            image_index,
            materials,
            pixels: masked,
            ratio: masked as f32 / (w_us * h_us) as f32,
        });
        notes.push(format!(
            "image {image} → 新 image {image_index}（{}×{}，JPEG 质量 {}，整图重编码一次）",
            tw, th, o.quality
        ));
    }

    if tones.is_empty() {
        return Err(Error::Gltf(
            "整头单色：一张图都没处理成功，等于没改（掩膜参数设错了？）".into(),
        ));
    }

    let regions: Vec<RegionStat> = REGIONS
        .iter()
        .enumerate()
        .filter_map(|(i, (name, _))| {
            let (bs, as_, ass, n) = region_acc[i];
            if n == 0 {
                return None;
            }
            let mean = as_ / n as f64;
            let var = (ass / n as f64 - mean * mean).max(0.0);
            Some(RegionStat {
                name,
                before: (bs / n as f64) as f32,
                after: mean as f32,
                spread_after: (var.sqrt()) as f32,
                pixels: n,
            })
        })
        .collect();

    Ok((
        out,
        HeadSkinReport {
            target_srgb: target,
            target_note: notes.first().cloned().unwrap_or_default(),
            keep: o.keep.clamp(0.0, 1.0),
            strength,
            surfaces: tones,
            regions,
            notes,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_box_is_protected_and_sides_are_not() {
        let o = HeadSkinOptions {
            protect_face: true,
            ..HeadSkinOptions::default()
        };
        assert_eq!(
            unify_weight(Vec3::new(0.0, 1.70, 0.06), &o),
            0.0,
            "脸正面必须保护"
        );
        assert!(
            unify_weight(Vec3::new(0.0, 1.70, -0.10), &o) > 0.99,
            "后脑必须刷"
        );
        assert!(
            unify_weight(Vec3::new(0.12, 1.70, 0.02), &o) > 0.99,
            "两鬓必须刷"
        );
        assert!(
            unify_weight(Vec3::new(0.0, 1.82, 0.0), &o) > 0.99,
            "头顶必须刷"
        );
        assert_eq!(
            unify_weight(Vec3::new(0.0, 1.40, 0.06), &o),
            0.0,
            "身体不能动"
        );
    }

    #[test]
    fn upsample_keeps_constant_field() {
        let low = vec![0.5f32; 8 * 8];
        let up = upsample(&low, 8, 16, 16);
        assert!(up.iter().all(|v| (*v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn disabled_options_are_rejected() {
        let mut o = HeadSkinOptions::default();
        o.strength = 0.0;
        assert!(!o.active());
        o = HeadSkinOptions::default();
        o.ramp = 0.0;
        assert!(!o.active(), "ramp=0 会在脖子上留硬边，必须当作非法参数");
    }
}
