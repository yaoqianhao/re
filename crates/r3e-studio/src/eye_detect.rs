//! 眼球三槽识别 + 虹膜几何反算 + 皮肤槽识别（从 neohuman 工作台迁入）。
//!
//! 导出时 `apply_eye_tint` / `bake_eye_texture` 要知道「哪几个材质是眼白/虹膜/
//! 瞳孔」「虹膜圆盘在 UV 的哪儿、基准亮度多少」；`apply_skin_tint` 要知道「哪些
//! 槽是皮肤」。这些不能靠材质名硬编码（换一份导出流水号就变），只能从几何与
//! 贴图内容反推 —— 这里保持与源实现逐条同规则，避免「工作台看到 A、引擎产物
//! 是 B」的口径分叉。

use std::collections::HashMap;

use glam::{Vec2, Vec3};
use nh_customize::EyeFrame;
use nh_io::glb::GlbFile;
use nh_io::EyeSlotTarget;

/// 轻量材质事实：名字 + 底色贴图图像下标（`textures[i].source`）。
#[derive(Debug, Clone, Default)]
pub struct EyeMaterial {
    pub name: String,
    pub image: Option<usize>,
}

/// 来自源实现的槽角色（与 `nh_io` 的目标枚举一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EyeSlot {
    Sclera,
    Iris,
    Pupil,
}

impl EyeSlot {
    pub fn target(self, material: u16) -> EyeSlotTarget {
        let role = match self {
            EyeSlot::Sclera => nh_io::EyeSlotRole::Sclera,
            EyeSlot::Iris => nh_io::EyeSlotRole::Iris,
            EyeSlot::Pupil => nh_io::EyeSlotRole::Pupil,
        };
        EyeSlotTarget {
            material: usize::from(material),
            role,
        }
    }
}

/// 从 GLB 材质表读名字与底色贴图图像下标。
pub fn read_materials(glb: &GlbFile) -> Vec<EyeMaterial> {
    let textures = glb.array("textures");
    glb.array("materials")
        .iter()
        .map(|material| {
            let name = material
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            let texture_index = material
                .get("pbrMetallicRoughness")
                .and_then(|pbr| pbr.get("baseColorTexture"))
                .and_then(|tex| tex.get("index"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let image = texture_index
                .and_then(|index| textures.get(index))
                .and_then(|texture| texture.get("source"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            EyeMaterial { name, image }
        })
        .collect()
}

/// 已解码的底色贴图（sRGB 8 位像素 + 线性采样）。
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 3]>,
}

impl RgbImage {
    /// 双线性采样，返回线性 RGB；UV 按 REPEAT 折叠。
    pub fn sample_linear(&self, uv: Vec2) -> Vec3 {
        let (w, h) = (self.width as f32, self.height as f32);
        let x = uv.x * w - 0.5;
        let y = uv.y * h - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let texel = |ix: i64, iy: i64| -> Vec3 {
            let px = ix.rem_euclid(self.width as i64) as usize;
            let py = iy.rem_euclid(self.height as i64) as usize;
            srgb8_to_linear(self.pixels[py * self.width + px])
        };
        let top = texel(x0, y0).lerp(texel(x0 + 1, y0), fx);
        let bottom = texel(x0, y0 + 1).lerp(texel(x0 + 1, y0 + 1), fx);
        top.lerp(bottom, fy)
    }
}

fn srgb8_to_linear(srgb: [u8; 3]) -> Vec3 {
    Vec3::new(
        nh_customize::srgb_to_linear(srgb[0]),
        nh_customize::srgb_to_linear(srgb[1]),
        nh_customize::srgb_to_linear(srgb[2]),
    )
}

/// 解码 GLB 内嵌图像（按字节魔数分派 PNG / JPEG，不信任 mime）。
pub fn decode_image(glb: &GlbFile, image_index: usize) -> Result<RgbImage, String> {
    let images = glb.array("images");
    let image = images
        .get(image_index)
        .ok_or_else(|| format!("images[{image_index}] 不存在"))?;
    if let Some(uri) = image.get("uri").and_then(|v| v.as_str()) {
        let head: String = uri.chars().take(24).collect();
        return Err(format!("外部贴图 uri（{head}）不支持"));
    }
    let view_index = image
        .get("bufferView")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "图像缺 bufferView".to_string())? as usize;
    let views = glb.array("bufferViews");
    let view = views
        .get(view_index)
        .ok_or_else(|| format!("bufferViews[{view_index}] 不存在"))?;
    let offset = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let length = view
        .get("byteLength")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "bufferView 缺 byteLength".to_string())? as usize;
    let bytes = glb
        .bin
        .get(offset..offset + length)
        .ok_or_else(|| "bufferView 越出 BIN 块".to_string())?;
    let decoded = image::load_from_memory(bytes).map_err(|err| format!("解码贴图失败：{err}"))?;
    let rgba = decoded.to_rgba8();
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    let mut pixels = Vec::with_capacity(width * height);
    for pixel in rgba.pixels() {
        let [r, g, b, _] = pixel.0;
        pixels.push([r, g, b]);
    }
    Ok(RgbImage {
        width,
        height,
        pixels,
    })
}

/// 一个材质在模型里的外接包围盒（同材质多个 prim 取并集）。
#[derive(Clone, Copy, Debug)]
struct SlotBox {
    material: u16,
    image: Option<usize>,
    min: Vec3,
    max: Vec3,
}

impl SlotBox {
    fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// 三边长度升序：`[最短边, 次短边, 最长边]`。
    fn extents(self) -> [f32; 3] {
        let d = self.max - self.min;
        let mut e = [d.x, d.y, d.z];
        e.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        e
    }

    fn flatness(self) -> f32 {
        let e = self.extents();
        if e[1] <= f32::EPSILON {
            0.0
        } else {
            e[0] / e[1]
        }
    }
}

fn slot_boxes(glb: &GlbFile, materials: &[EyeMaterial]) -> Vec<SlotBox> {
    let accessors = glb.array("accessors");
    let mut boxes: Vec<SlotBox> = Vec::new();
    for mesh in glb.array("meshes") {
        let Some(primitives) = mesh.get("primitives").and_then(|v| v.as_array()) else {
            continue;
        };
        for prim in primitives {
            let Some(material) = prim
                .get("material")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
            else {
                continue;
            };
            let Some(pos) = prim
                .get("attributes")
                .and_then(|a| a.get("POSITION"))
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
            else {
                continue;
            };
            let Some(acc) = accessors.get(pos) else {
                continue;
            };
            let (Some(min), Some(max)) = (
                acc.get("min").and_then(|v| v.as_array()),
                acc.get("max").and_then(|v| v.as_array()),
            ) else {
                continue;
            };
            if min.len() < 3 || max.len() < 3 {
                continue;
            }
            let min = Vec3::new(
                min[0].as_f64().unwrap_or(0.0) as f32,
                min[1].as_f64().unwrap_or(0.0) as f32,
                min[2].as_f64().unwrap_or(0.0) as f32,
            );
            let max = Vec3::new(
                max[0].as_f64().unwrap_or(0.0) as f32,
                max[1].as_f64().unwrap_or(0.0) as f32,
                max[2].as_f64().unwrap_or(0.0) as f32,
            );
            let image = materials.get(material).and_then(|m| m.image);
            match boxes.iter_mut().find(|b| b.material as usize == material) {
                Some(existing) => {
                    existing.min = existing.min.min(min);
                    existing.max = existing.max.max(max);
                }
                None => boxes.push(SlotBox {
                    material: material as u16,
                    image,
                    min,
                    max,
                }),
            }
        }
    }
    boxes.retain(|b| b.image.is_some());
    boxes
}

/// 识别眼球槽：三槽聚类优先，凑不齐时回落到「单材质整颗眼球」。
pub fn classify_eye_slots(glb: &GlbFile, materials: &[EyeMaterial]) -> Vec<(u16, EyeSlot)> {
    let boxes = slot_boxes(glb, materials);
    let grouped = classify_boxes(&boxes);
    if !grouped.is_empty() {
        return grouped;
    }
    classify_whole_eyeballs(&boxes, materials)
}

fn classify_whole_eyeballs(boxes: &[SlotBox], materials: &[EyeMaterial]) -> Vec<(u16, EyeSlot)> {
    let mut out = Vec::new();
    for b in boxes {
        let name = materials
            .get(b.material as usize)
            .map(|m| m.name.to_ascii_lowercase())
            .unwrap_or_default();
        if !name.contains("eye")
            || name.contains("socket")
            || name.contains("lash")
            || name.contains("brow")
        {
            continue;
        }
        if b.extents()[2] >= 0.03 {
            out.push((b.material, EyeSlot::Iris));
        }
    }
    out.sort_by_key(|(m, _)| *m);
    out
}

fn classify_boxes(boxes: &[SlotBox]) -> Vec<(u16, EyeSlot)> {
    const SAME_EYE: f32 = 0.018;
    const EYE_MAX: f32 = 0.15;
    const PUPIL_MAX: f32 = 0.010;
    const IRIS_MAX: f32 = 0.028;
    const SCLERA_MIN: f32 = 0.02;
    const FLAT: f32 = 0.45;

    let mut parent: Vec<usize> = (0..boxes.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..boxes.len() {
        for j in (i + 1)..boxes.len() {
            if boxes[i].image != boxes[j].image {
                continue;
            }
            if boxes[i].center().distance(boxes[j].center()) <= SAME_EYE {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..boxes.len() {
        let root = find(&mut parent, i);
        groups.entry(root).or_default().push(i);
    }
    let mut out = Vec::new();
    for members in groups.values() {
        if members.len() < 3 {
            continue;
        }
        let mut lo = boxes[members[0]].min;
        let mut hi = boxes[members[0]].max;
        for &i in members {
            lo = lo.min(boxes[i].min);
            hi = hi.max(boxes[i].max);
        }
        if (hi - lo).max_element() > EYE_MAX {
            continue;
        }
        let mut found: Vec<(u16, EyeSlot)> = Vec::new();
        for &i in members {
            let b = boxes[i];
            let diameter = b.extents()[1];
            let role = if b.flatness() < FLAT {
                if diameter < PUPIL_MAX {
                    Some(EyeSlot::Pupil)
                } else if diameter <= IRIS_MAX {
                    Some(EyeSlot::Iris)
                } else {
                    None
                }
            } else if diameter >= SCLERA_MIN {
                Some(EyeSlot::Sclera)
            } else {
                None
            };
            if let Some(role) = role {
                found.push((b.material, role));
            }
        }
        let has = |r: EyeSlot| found.iter().any(|(_, role)| *role == r);
        if has(EyeSlot::Pupil) && has(EyeSlot::Iris) && has(EyeSlot::Sclera) {
            out.extend(found);
        }
    }
    out.sort_by_key(|(m, _)| *m);
    out
}

fn slot_uvs(glb: &GlbFile, material: u16) -> Vec<Vec2> {
    let mut out = Vec::new();
    for mesh in glb.array("meshes") {
        let Some(prims) = mesh.get("primitives").and_then(|v| v.as_array()) else {
            continue;
        };
        for prim in prims {
            if prim
                .get("material")
                .and_then(|v| v.as_u64())
                .map(|v| v as u16)
                != Some(material)
            {
                continue;
            }
            let Some(accessor) = prim
                .get("attributes")
                .and_then(|a| a.get("TEXCOORD_0"))
                .and_then(|v| v.as_u64())
            else {
                continue;
            };
            let Ok((_, data)) = glb.accessor_f32(accessor as usize) else {
                continue;
            };
            out.extend(data.chunks_exact(2).map(|c| Vec2::new(c[0], c[1])));
        }
    }
    out
}

fn disc_of(points: &[Vec2]) -> Option<(Vec2, f32)> {
    if points.is_empty() {
        return None;
    }
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    for p in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let extents = hi - lo;
    let radius = (extents.x + extents.y) * 0.25;
    (radius > 1e-3).then(|| ((lo + hi) * 0.5, radius))
}

/// 把左右眼的两簇 UV 按最大横向间隙拆开。
///
/// 不能直接拿 `x <= 中位数` 分组：中位数本身是顶点值，等于中位数的那些顶点（另一只眼
/// 最左侧的一列）会被整列划进左眼，左眼包围盒因此被拉宽到另一只眼边缘 —— 男基座
/// 就是这种情况（左右眼虹膜 u 分别约 0.25 / 0.75，但旧算法算出 0.305 / 0.754，
/// 左眼圆心与半径都偏掉，瞳孔形状因而左右不对称）。
fn split_two_discs(points: &[Vec2]) -> Option<(Vec<Vec2>, Vec<Vec2>)> {
    if points.len() < 8 {
        return None;
    }
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    let mut best_gap = 0.0f32;
    let mut split_at = 0usize;
    for index in 1..sorted.len() {
        let gap = sorted[index].x - sorted[index - 1].x;
        if gap > best_gap {
            best_gap = gap;
            split_at = index;
        }
    }
    // 单眼圆盘内部相邻顶点的 u 跨度远小于 0.05；左右眼之间相隔约 0.5。
    if best_gap < 0.05 || split_at < 2 || sorted.len() - split_at < 2 {
        return None;
    }
    Some((sorted[..split_at].to_vec(), sorted[split_at..].to_vec()))
}

fn texture_iris_disc(texture: &RgbImage) -> Option<(Vec2, f32)> {
    const STEPS: usize = 48;
    const ANGLES: usize = 64;
    const MIN_R: f32 = 0.01;
    const MAX_R: f32 = 0.48;
    let center = Vec2::new(0.5, 0.5);
    let mut profile = [0.0f32; STEPS];
    for (index, bucket) in profile.iter_mut().enumerate() {
        let radius = MIN_R + (MAX_R - MIN_R) * index as f32 / (STEPS - 1) as f32;
        let mut lums = [0.0f32; ANGLES];
        for (step, lum) in lums.iter_mut().enumerate() {
            let theta = step as f32 / ANGLES as f32 * std::f32::consts::TAU;
            let uv = center + Vec2::new(theta.cos(), theta.sin()) * radius;
            *lum = nh_customize::luma(texture.sample_linear(uv));
        }
        lums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        *bucket = lums[ANGLES / 2];
    }
    let sclera = profile[STEPS - 1];
    if sclera <= 0.02 {
        return None;
    }
    let threshold = sclera * 0.55;
    let radius_at = |index: usize| MIN_R + (MAX_R - MIN_R) * index as f32 / (STEPS - 1) as f32;
    for index in 2..STEPS - 2 {
        let bright = profile[index] > threshold
            && profile[index + 1] > threshold
            && profile[index + 2] > threshold;
        if bright {
            let radius = radius_at(index);
            return (0.04..=0.30).contains(&radius).then_some((center, radius));
        }
    }
    None
}

/// 贴图 UV 相对最近虹膜圆心的归一化半径（按 REPEAT 折回）。
fn iris_norm_radius(frame: &EyeFrame, uv: Vec2) -> f32 {
    let mut best = f32::INFINITY;
    for i in 0..frame.count as usize {
        let c = Vec2::new(frame.centers[i][0], frame.centers[i][1]);
        let dx = uv.x - c.x;
        let dx = dx - dx.round();
        let dy = uv.y - c.y;
        let dy = dy - dy.round();
        best = best.min(Vec2::new(dx, dy).length() / frame.radius);
    }
    best
}

/// 一次识别出的眼球槽位与虹膜几何（导出阶段复用）。
pub struct EyeDetect {
    pub slots: Vec<(u16, EyeSlot)>,
    pub frame: EyeFrame,
}

impl EyeDetect {
    pub fn targets(&self) -> Vec<EyeSlotTarget> {
        self.slots
            .iter()
            .map(|(material, role)| role.target(*material))
            .collect()
    }

    pub fn material_indices(&self) -> Vec<u16> {
        self.slots.iter().map(|(material, _)| *material).collect()
    }
}

/// 把基座自带的 `nh_eye_painted` 贴图引用回指到它的 `source_image`。
///
/// 打包基座可能已经在上一次导出里烘过眼球（image 名字 `nh_eye_painted`、
/// `extras.source_image` 指向原图）；`bake_eye_texture` 拒绝在同一条贴图链上
/// 再压一次花纹。重新导出前先把材质→贴图→源图接回原图，虹膜几何与基准亮度
/// 也才能在**原图**上反算。返回重新指向的贴图槽数。
pub fn restore_eye_source(glb: &mut GlbFile) -> usize {
    let remap: Vec<(u64, u64)> = glb
        .array("images")
        .iter()
        .enumerate()
        .filter_map(|(index, image)| {
            if image.get("name").and_then(|v| v.as_str()) != Some(nh_io::PAINTED_IMAGE_NAME) {
                return None;
            }
            let source = image
                .get("extras")
                .and_then(|extras| extras.get("source_image"))
                .and_then(|v| v.as_u64())?;
            // 男基座打包时原图已被覆写成 `nh_eye_painted`，其 `source_image` 指向自己：
            // 这种自指没有可恢复的源图，跳过（否则会误报恢复 1 张、随后回写仍被拒）。
            if source == index as u64 {
                return None;
            }
            (usize::try_from(source).ok()? < glb.array("images").len())
                .then_some((index as u64, source))
        })
        .collect();
    if remap.is_empty() {
        return 0;
    }
    let mut changed = 0usize;
    if let Some(textures) = glb.json.get_mut("textures").and_then(|v| v.as_array_mut()) {
        for texture in textures {
            let Some(source) = texture.get("source").and_then(|v| v.as_u64()) else {
                continue;
            };
            if let Some((_, original)) = remap.iter().find(|(painted, _)| *painted == source) {
                texture["source"] = serde_json::json!(original);
                changed += 1;
            }
        }
    }
    changed
}

/// 完整识别：眼球槽 + 虹膜几何。
pub fn detect(glb: &GlbFile) -> EyeDetect {
    let materials = read_materials(glb);
    let slots = classify_eye_slots(glb, &materials);
    let frame = frame_of(glb, &materials, &slots);
    EyeDetect { slots, frame }
}

/// 从顶点 UV 反算虹膜圆心/半径、瞳孔比例、基色亮度。
pub fn frame_of(
    glb: &GlbFile,
    materials: &[EyeMaterial],
    eye_slots: &[(u16, EyeSlot)],
) -> EyeFrame {
    let Some(iris_mat) = eye_slots
        .iter()
        .find(|(_, role)| *role == EyeSlot::Iris)
        .map(|(m, _)| *m)
    else {
        return EyeFrame::default();
    };
    let iris_uvs: Vec<Vec2> = slot_uvs(glb, iris_mat)
        .into_iter()
        .map(|uv| Vec2::new(uv.x.rem_euclid(1.0), uv.y.rem_euclid(1.0)))
        .collect();
    if iris_uvs.is_empty() {
        return EyeFrame::default();
    }
    let mut discs: Vec<(Vec2, f32)> = Vec::new();
    if let Some((left, right)) = split_two_discs(&iris_uvs) {
        if let (Some(a), Some(b)) = (disc_of(&left), disc_of(&right)) {
            if (a.0 - b.0).length() > 0.3 {
                discs.push(a);
                discs.push(b);
            }
        }
    }
    if discs.is_empty() {
        if let Some(one) = disc_of(&iris_uvs) {
            discs.push(one);
        }
    }
    if discs.is_empty() {
        return EyeFrame::default();
    }

    let mut frame = EyeFrame {
        count: discs.len().min(4) as u8,
        ..EyeFrame::default()
    };
    for (i, (center, _)) in discs.iter().take(4).enumerate() {
        frame.centers[i] = [center.x, center.y];
    }
    frame.radius = discs.iter().map(|(_, r)| *r).sum::<f32>() / discs.len() as f32;

    let iris_texture = materials
        .get(iris_mat as usize)
        .and_then(|m| m.image)
        .and_then(|image| decode_image(glb, image).ok());

    // 整颗眼球：顶点 UV 覆盖整张贴图（半径 ≈0.5），改从贴图找虹膜圆盘。
    if frame.radius > 0.33 {
        if let Some((center, radius)) = iris_texture.as_ref().and_then(texture_iris_disc) {
            frame.count = 1;
            frame.centers[0] = [center.x, center.y];
            frame.radius = radius;
            frame.whole_eye = true;
        }
    }

    // 三槽分体（男基座）：虹膜槽 UV 从内径 `iris_uv_min` 起，瞳孔槽只盖到
    // `pupil_uv_limit`，两槽 UV 不连续（瞳孔槽网格在 3D 上铺满虹膜内径圆盘）。
    // 记下边界，交给着色做径向映射，否则瞳孔形状会被瞳孔槽放大约 2.5 倍并截断。
    if !frame.whole_eye {
        let iris_in = iris_uvs
            .iter()
            .map(|uv| iris_norm_radius(&frame, *uv))
            .fold(f32::INFINITY, f32::min);
        if iris_in.is_finite() {
            frame.iris_uv_min = iris_in;
        }
    }

    if let Some(pupil_mat) = eye_slots
        .iter()
        .find(|(_, role)| *role == EyeSlot::Pupil)
        .map(|(m, _)| *m)
    {
        let pupil_uvs: Vec<Vec2> = slot_uvs(glb, pupil_mat)
            .into_iter()
            .map(|uv| Vec2::new(uv.x.rem_euclid(1.0), uv.y.rem_euclid(1.0)))
            .collect();
        let pupil_discs: Vec<(Vec2, f32)> = match split_two_discs(&pupil_uvs) {
            Some((left, right)) => [disc_of(&left), disc_of(&right)]
                .into_iter()
                .flatten()
                .collect(),
            None => disc_of(&pupil_uvs).into_iter().collect(),
        };
        if !pupil_discs.is_empty() {
            let pupil_radius = pupil_discs.iter().map(|(_, radius)| *radius).sum::<f32>()
                / pupil_discs.len() as f32;
            let ratio = pupil_radius / frame.radius;
            if (0.05..=0.6).contains(&ratio) {
                frame.pupil_ratio = ratio;
            }
        }
        let pupil_out = pupil_uvs
            .iter()
            .map(|uv| iris_norm_radius(&frame, *uv))
            .fold(0.0f32, f32::max);
        frame.pupil_uv_limit = pupil_out;
    }
    if frame.pupil_uv_limit <= 0.02 || frame.iris_uv_min <= frame.pupil_uv_limit + 0.01 {
        frame.pupil_uv_limit = 0.0;
        frame.iris_uv_min = 0.0;
    }

    if let Some(tex) = iris_texture.as_ref() {
        let mut lums: Vec<f32> = Vec::new();
        for ring in 0..6 {
            let r = 0.35 + 0.55 * (ring as f32 / 5.0);
            for step in 0..32 {
                let theta = step as f32 / 32.0 * std::f32::consts::TAU;
                let center = Vec2::from(frame.centers[0]);
                let uv = center + Vec2::new(theta.cos(), theta.sin()) * r * frame.radius;
                lums.push(nh_customize::luma(tex.sample_linear(uv)));
            }
        }
        lums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median = lums[lums.len() / 2];
        if median > 1e-4 {
            frame.ref_lum = median;
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_defaults_are_unset() {
        let frame = EyeFrame::default();
        assert!(!frame.is_valid());
        assert_eq!(frame.count, 0);
    }

    #[test]
    fn split_two_discs_keeps_duplicate_edge_vertices_in_their_eye() {
        let ring = |center: Vec2, radius: f32| -> Vec<Vec2> {
            (0..64)
                .map(|step| {
                    let theta = step as f32 / 64.0 * std::f32::consts::TAU;
                    Vec2::new(
                        (center.x + theta.cos() * radius).rem_euclid(1.0),
                        (center.y + theta.sin() * radius).rem_euclid(1.0),
                    )
                })
                .collect()
        };
        // 男基座虹膜 UV：两圆心 u≈0.250 / 0.748，半径≈0.195；右眼最左一列顶点
        // 与整体中位数同值，旧算法会把它们分进左眼，把左圆心推到 0.305。
        let mut points = ring(Vec2::new(0.2502, 0.7458), 0.195);
        points.extend(ring(Vec2::new(0.7482, 0.7448), 0.195));
        let (left, right) = split_two_discs(&points).expect("应拆成左右两簇");
        let a = disc_of(&left).unwrap();
        let b = disc_of(&right).unwrap();
        assert!((a.0.x - 0.2502).abs() < 0.005, "左圆心 {:?}", a.0);
        assert!((b.0.x - 0.7482).abs() < 0.005, "右圆心 {:?}", b.0);
        assert!((a.1 - 0.195).abs() < 0.01, "左半径 {}", a.1);
        assert!((b.1 - 0.195).abs() < 0.01, "右半径 {}", b.1);
        // 单眼圆盘不应被误拆。
        assert!(split_two_discs(&ring(Vec2::new(0.5, 0.5), 0.195)).is_none());
    }

    #[test]
    fn srgb8_linear_matches_palette_helper() {
        let linear = srgb8_to_linear([128, 64, 255]);
        assert!((linear.x - nh_customize::srgb_to_linear(128)).abs() < 1e-6);
        assert!((linear.y - nh_customize::srgb_to_linear(64)).abs() < 1e-6);
        assert!((linear.z - nh_customize::srgb_to_linear(255)).abs() < 1e-6);
    }
}
