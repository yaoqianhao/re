//! 底图旧眉擦除通道（`brow_mask`）：把脸皮 `baseColorTexture` 上画死的眉毛擦成肤色。
//!
//! 为什么必须真擦贴图，而不能只写契约：`default_male_mote3` 的 `YangFaceD` 那张
//! 4096² 脸皮图上**已经画死了一对固定眉**。独立眉网格（[`crate::brow_write`]）叠上去
//! 只盖得住中间那一截，边缘必然露出旧眉的**发梢**——于是脸上同时出现「细碎旧眉 +
//! 一排新卡片」，也就是 `verify` 里点名披露的「双层眉」。几何解决不了这件事：
//! 旧眉是像素，只有像素能擦掉。
//!
//! 与 `detail_shade` 贴图层的分工：
//! - 那一层是**编辑器内**的实时预览（把细节图叠在底图上给面板看）；
//! - 这一层是**产物落盘**通道——emit 出去的 GLB 交给 UE / 第三方查看器时，
//!   没有任何一层会替我们做混合，所以必须把结果烘进 `baseColorTexture` 本身。
//!
//! 做法（全程在 UV 空间，不猜像素位置）：
//! 1. 眉卡片几何顶点是「眉带」的真值（它就是要盖住的那片区域），逐个投到脸皮
//!    三角形上量距离；
//! 2. 距离在带内（且法向朝脸外）的脸皮三角形，按 UV 栅格化成覆盖率图；
//! 3. 覆盖率图羽化后当权重，把带内像素按 `erase_base` 强度混向**邻近肤色**；
//! 4. 整张图重新编码（JPEG 质量 92）写回 GLB，作为新 image / 新 texture，
//!    并把所有引用原图的材质切过去。
//!
//! 为什么是「混向邻近肤色」而不是「把眉区像素删掉（alpha=0）」：脸皮材质是
//! `OPAQUE`，删像素只会得到一块黑洞。眉区周边的皮肤是连续的，取环带中位数当
//! 肤色是唯一不引入接缝的填法。
//!
//! 已知代价（诚实记账，不藏）：
//! - 整张 4096² 图会被**重编码一次**，即使只改了眉区那几万个像素：JPEG 是有损
//!   块编码，做不到「只改局部字节」。质量 92 下肉眼不可辨，但指纹会变；
//! - 旧 image 的 `bufferView` 原样留在 BIN 里（不重排 BIN 就无法回收），
//!   产物体积因此多出一张原图。要回收得做 BIN 压缩，属于另一件事。

use std::cmp::Ordering;

use glam::{Mat4, Vec3};
use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::brow_apply::BrowBuild;
use crate::glb::GlbFile;
use crate::lash_write::{arr, encode_png_rgba, push_blob_view};

/// 擦除后落到贴图上的图名（宿主据此识别「这张是擦过旧眉的脸皮图」）。
pub const ERASED_IMAGE_NAME: &str = "nh_face_base_erased";
/// 擦除后新增的纹理名。
pub const ERASED_TEXTURE_NAME: &str = "nh_face_base_erased";
/// 编码质量。92 是「肉眼无差」与「体积不明显膨胀」的折中：
/// 80 以下眉区周边的肤色渐变会出现色带，正好落在人脸最显眼的位置。
pub const DEFAULT_JPEG_QUALITY: u8 = 92;

/// 擦除参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowMaskOptions {
    /// 擦除强度 `[0,1]`，来自 `appearance.detail.brow.erase_base`。
    /// 0 = 不动贴图（调用方应直接跳过本通道）；1 = 眉区完全变肤色。
    pub erase: f32,
    /// 眉带外扩（米）。卡片顶点只到毛尖，旧眉比新眉通常宽一档，
    /// 所以必须往外放一圈，否则旧眉的上下沿会留一条深色描边。
    pub grow: f32,
    /// 羽化半径（**贴图像素**）。硬边会在擦除区留下肉眼可见的轮廓。
    pub feather: f32,
    /// 肤色采样环厚度（贴图像素）。
    pub ring: u32,
    /// mask 相对贴图的分辨率倒数：4 = mask 边长是贴图的 1/4。
    ///
    /// mask 只用来描述「这块该擦、那块不该擦」，不需要贴图级精度；
    /// 4096² 的 f32 mask 是 64 MB，1/4 分辨率降到 4 MB 且羽化更好做。
    pub mask_divisor: u32,
    /// 重编码质量 `1..=100`。
    pub quality: u8,
    /// 是否顺带返回一张 mask 灰度 PNG（验收/排查用，默认关：一张 1024² 的
    /// 无压缩 PNG 是 4 MB，不该默认塞进产物旁边）。
    pub emit_mask: bool,
}

impl Default for BrowMaskOptions {
    fn default() -> Self {
        Self {
            erase: 0.0,
            grow: 0.0022,
            feather: 8.0,
            ring: 10,
            mask_divisor: 4,
            quality: DEFAULT_JPEG_QUALITY,
            emit_mask: false,
        }
    }
}

impl BrowMaskOptions {
    /// 只有强度与参数都合法才值得跑：强度 0 / NaN 一律当作「不擦」。
    pub fn active(&self) -> bool {
        self.erase.is_finite() && self.erase > 0.0
    }
}

/// 擦除记账。
#[derive(Clone, Debug)]
pub struct BrowMaskReport {
    /// 被切到新图的材质（通常是 1 个，共享贴图时会更多）。
    pub material_indices: Vec<usize>,
    /// 选中的脸皮面片 `(mesh, primitive, material)`。
    pub face_surface: (usize, usize, usize),
    /// 原纹理 / 新纹理 / 新 image 下标。
    pub source_texture: usize,
    pub texture_index: usize,
    pub image_index: usize,
    /// 原图尺寸与 mask 尺寸。
    pub texture_size: (u32, u32),
    pub mask_size: (u32, u32),
    /// 带内像素数与占整图比例。
    pub masked_pixels: usize,
    pub masked_ratio: f32,
    /// 取到的邻近肤色（sRGB）。
    pub skin_srgb: [u8; 3],
    /// 实际使用强度。
    pub strength: f32,
    /// 新图字节数（与原图对比用）。
    pub image_bytes: usize,
    /// 可选 mask PNG（`emit_mask` 打开时）。
    pub mask_png: Option<Vec<u8>>,
    pub notes: Vec<String>,
}

impl BrowMaskReport {
    /// 一行摘要（emit 控制台直接打）。
    pub fn summary(&self) -> String {
        format!(
            "底图旧眉擦除 `{}`：{} 材质切到新图，带内 {:.2}% 像素按 {:.0}% 强度混向肤色 \
             rgb({},{},{})，重编码 {}×{}（{} KB）",
            ERASED_TEXTURE_NAME,
            self.material_indices.len(),
            self.masked_ratio * 100.0,
            self.strength * 100.0,
            self.skin_srgb[0],
            self.skin_srgb[1],
            self.skin_srgb[2],
            self.texture_size.0,
            self.texture_size.1,
            self.image_bytes / 1024,
        )
    }
}

/// 一张 UV 覆盖率图（`[0,1]`，行序自上而下，与 glTF 的 `v` 同向）。
struct UvMask {
    width: usize,
    height: usize,
    cov: Vec<f32>,
}

impl UvMask {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            cov: vec![0.0; width * height],
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.cov[y * self.width + x]
    }

    fn raise(&mut self, x: usize, y: usize, value: f32) {
        let slot = &mut self.cov[y * self.width + x];
        if value > *slot {
            *slot = value;
        }
    }

    /// 双线性采样（贴图像素 → mask 坐标）。
    fn sample(&self, x: f32, y: f32) -> f32 {
        let fx = x.clamp(0.0, (self.width - 1) as f32);
        let fy = y.clamp(0.0, (self.height - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let top = self.at(x0, y0) * (1.0 - tx) + self.at(x1, y0) * tx;
        let bottom = self.at(x0, y1) * (1.0 - tx) + self.at(x1, y1) * tx;
        top * (1.0 - ty) + bottom * ty
    }

    /// 覆盖率非零的像素包围盒 `(x0, y0, x1, y1)`（含端点）；全空返回 `None`。
    fn bounds(&self) -> Option<(usize, usize, usize, usize)> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for y in 0..self.height {
            for x in 0..self.width {
                if self.at(x, y) > 0.0 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        (x0 != usize::MAX).then_some((x0, y0, x1, y1))
    }
}

/// 脸皮面片：擦除要动的就是它背后那张贴图。
struct FaceSurface {
    mesh: usize,
    prim: usize,
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    material: usize,
    texture: usize,
    image: usize,
    blob: Vec<u8>,
    /// 解码后的 RGBA8 像素（`decode_rgba` 填）。
    rgba: Vec<u8>,
}

/// 擦除入口：把底图旧眉擦掉并写回产物。
///
/// 入参 `build` 是**已经决定好的眉几何**（[`BrowBuild`]）：擦除区跟着新眉走，
/// 而不是跟「眉骨周围一个椭圆」走——眉形改了，擦除区跟着改，这是唯一不会
/// 出现「新眉细、旧区宽」错配的做法。
///
/// 找不到脸皮贴图 / 眉区没落在这张贴图上时**硬报错**：静默跳过会产出一份
/// 「账上说擦了、图上没擦」的产物，比双层眉更难查。
pub fn erase_base_brows(
    file: &GlbFile,
    build: &BrowBuild,
    options: &BrowMaskOptions,
) -> Result<(GlbFile, BrowMaskReport)> {
    if !options.active() {
        return Err(Error::Gltf(
            "底图旧眉擦除：强度为 0（或非法），不该调用本通道".into(),
        ));
    }
    let points = brow_points(build);
    if points.is_empty() {
        return Err(Error::Gltf(
            "底图旧眉擦除：眉几何为空，擦除区无处可依".into(),
        ));
    }

    let mut surface = pick_face_surface(file, &points, options)?;
    let (tex_w, tex_h) = decode_rgba(&mut surface)?;
    let div = options.mask_divisor.max(1) as usize;
    let mask_w = (tex_w as usize / div).max(64);
    let mask_h = (tex_h as usize / div).max(64);

    let mut mask = UvMask::new(mask_w, mask_h);
    let tris = rasterize_band(&surface, &points, options, &mut mask)?;
    if tris == 0 {
        return Err(Error::Gltf(
            "底图旧眉擦除：眉区没有落在任何脸皮三角形上（UV 与几何对不上），拒绝产出空洞擦除"
                .into(),
        ));
    }
    // 先补洞再加宽：命中判定是「逐 mask 像素量到最近抽稀点」，带内难免留下
    // 一两像素的空洞，直接羽化会把峰值压到 0.5 上下，等于永远擦不干净。
    dilate(&mut mask, 1);
    feather(&mut mask, feather_radius(options, div));

    let (x0, y0, x1, y1) = mask
        .bounds()
        .ok_or_else(|| Error::Gltf("底图旧眉擦除：覆盖率图全空".into()))?;

    // mask 像素 → 贴图像素（mask 的一个像素覆盖 div×div 个贴图像素）。
    let px0 = x0 * div;
    let py0 = y0 * div;
    let px1 = ((x1 + 1) * div).min(tex_w as usize);
    let py1 = ((y1 + 1) * div).min(tex_h as usize);

    let (skin, low, high, samples) = skin_from_ring(&surface, &mask, options, div, tex_w, tex_h);
    if samples == 0 {
        return Err(Error::Gltf(
            "底图旧眉擦除：眉区周边取不到任何皮肤像素（整张图都被眉覆盖？），无法填肤色".into(),
        ));
    }

    let erase = options.erase.clamp(0.0, 1.0);
    let mut masked = 0usize;
    let mut px = vec![0u8; tex_w as usize * tex_h as usize * 3];
    let stride = tex_w as usize * 4;
    for y in py0..py1 {
        let my = (y as f32 + 0.5) / div as f32 - 0.5;
        for x in px0..px1 {
            let mx = (x as f32 + 0.5) / div as f32 - 0.5;
            let src = y * stride + x * 4;
            let dst = (y * tex_w as usize + x) * 3;
            let cov = mask.sample(mx, my).clamp(0.0, 1.0);
            if cov <= 0.0 {
                px[dst] = surface.rgba[src];
                px[dst + 1] = surface.rgba[src + 1];
                px[dst + 2] = surface.rgba[src + 2];
                continue;
            }
            let alpha = cov * erase;
            if alpha > 0.01 {
                masked += 1;
            }
            // 强度按像素线性插值：0.6 的语义是「旧眉还剩四成」，
            // 不是「要么全擦要么不动」。
            let mix = |c: u8, s: u8| -> u8 {
                let v = c as f32 * (1.0 - alpha) + s as f32 * alpha;
                v.round().clamp(0.0, 255.0) as u8
            };
            px[dst] = mix(surface.rgba[src], skin[0]);
            px[dst + 1] = mix(surface.rgba[src + 1], skin[1]);
            px[dst + 2] = mix(surface.rgba[src + 2], skin[2]);
        }
    }
    // 包围盒之外的像素原样拷贝（上面只处理了 bbox 内）。
    for y in 0..tex_h as usize {
        let row_out = y * tex_w as usize * 3;
        let row_in = y * stride;
        if y < py0 || y >= py1 {
            for x in 0..tex_w as usize {
                px[row_out + x * 3] = surface.rgba[row_in + x * 4];
                px[row_out + x * 3 + 1] = surface.rgba[row_in + x * 4 + 1];
                px[row_out + x * 3 + 2] = surface.rgba[row_in + x * 4 + 2];
            }
            continue;
        }
        for x in 0..tex_w as usize {
            if x >= px0 && x < px1 {
                continue;
            }
            px[row_out + x * 3] = surface.rgba[row_in + x * 4];
            px[row_out + x * 3 + 1] = surface.rgba[row_in + x * 4 + 1];
            px[row_out + x * 3 + 2] = surface.rgba[row_in + x * 4 + 2];
        }
    }

    let jpeg = encode_jpeg(&px, tex_w, tex_h, options.quality)?;
    if jpeg.is_empty() {
        return Err(Error::Gltf("底图旧眉擦除：重编码得到空图".into()));
    }

    let mut out = file.clone();
    let (image_index, texture_index, materials, notes) = {
        let json = &mut out.json;
        let bin = &mut out.bin;
        let view = push_blob_view(json, bin, &jpeg);
        let image_index = arr(json, "images").len();
        arr(json, "images").push(json!({
            "name": ERASED_IMAGE_NAME,
            "mimeType": "image/jpeg",
            "bufferView": view,
            "extras": { "generator": "neohuman::nh-io brow_mask" },
        }));
        // sampler 沿用原纹理的：换 sampler 会改掉 wrap/filter 语义，
        // 那不是「擦掉一张图的眉」，是顺手改了别人的采样行为。
        let sampler = file.json["textures"]
            .get(surface.texture)
            .and_then(|t| t["sampler"].as_u64());
        let texture_index = arr(json, "textures").len();
        let mut texture = json!({
            "name": ERASED_TEXTURE_NAME,
            "source": image_index,
            "extras": { "generator": "neohuman::nh-io brow_mask" },
        });
        if let Some(s) = sampler {
            texture["sampler"] = json!(s);
        }
        arr(json, "textures").push(texture);

        // 同一张 image 可能被多个 texture 引用（mote3 的 16 个材质槽只有 6 张图）。
        // 只有眉区那几个 UV 像素被改过，其余部位不受影响，所以**所有**指向这张
        // image 的 texture 都可以切到新图，不必逐材质判断。
        let shared: Vec<usize> = file
            .array("textures")
            .iter()
            .enumerate()
            .filter(|(_, t)| t["source"].as_u64() == Some(surface.image as u64))
            .map(|(i, _)| i)
            .collect();

        let mut materials = Vec::new();
        let mut notes = Vec::new();
        let mat_count = json["materials"].as_array().map_or(0, |m| m.len());
        for m in 0..mat_count {
            let mut hit = false;
            if let Some(obj) = json["materials"][m].as_object_mut() {
                for (_, value) in obj.iter_mut() {
                    hit |= retarget_texture(value, &shared, surface.texture, texture_index);
                }
            }
            if hit {
                materials.push(m);
            }
        }
        if materials.is_empty() {
            return Err(Error::Gltf(format!(
                "底图旧眉擦除：没有材质引用 texture {}，新图挂不上（资产结构变了？）",
                surface.texture
            )));
        }
        if shared.len() > 1 {
            notes.push(format!(
                "贴图被 {} 个纹理共享（同一张 image），全部切到擦除后的新图：\
                 只有眉区 UV 像素被改，其它部位不受影响",
                shared.len()
            ));
        }
        notes.push(format!(
            "旧 image {} 的 bufferView 原样留在 BIN 里（未回收，产物多 {} KB）",
            surface.image,
            surface.blob.len() / 1024
        ));
        notes.push(format!(
            "整张 {}×{} 图被重编码一次（JPEG 质量 {}）：局部改像素做不到不重编码，指纹会变",
            tex_w, tex_h, options.quality
        ));
        (image_index, texture_index, materials, notes)
    };

    let total = tex_w as usize * tex_h as usize;
    let mask_png = options.emit_mask.then(|| mask_png(&mask, low, high));

    Ok((
        out,
        BrowMaskReport {
            material_indices: materials,
            face_surface: (surface.mesh, surface.prim, surface.material),
            source_texture: surface.texture,
            texture_index,
            image_index,
            texture_size: (tex_w, tex_h),
            mask_size: (mask.width as u32, mask.height as u32),
            masked_pixels: masked,
            masked_ratio: masked as f32 / total as f32,
            skin_srgb: skin,
            strength: erase,
            image_bytes: jpeg.len(),
            mask_png,
            notes,
        },
    ))
}

/// 眉卡片顶点 + 指向脸外的法向。
fn brow_points(build: &BrowBuild) -> Vec<(Vec3, Vec3)> {
    build
        .geometry
        .vertices
        .iter()
        .filter(|v| v.position.is_finite() && v.normal.is_finite())
        .map(|v| (v.position, v.normal.normalize_or_zero()))
        .collect()
}

/// 找承载眉区的那张脸皮贴图。
///
/// 判定不看名字、不看材质序号，只看「哪个面片的三角形离眉卡片最近」：
/// 蒙皮资产的 mesh 划分随导出器变，名字就更不可靠（同一份资产里 mesh0 里塞了
/// 10 个 primitive 的情况很常见）。
fn pick_face_surface(
    file: &GlbFile,
    points: &[(Vec3, Vec3)],
    options: &BrowMaskOptions,
) -> Result<FaceSurface> {
    // 眉带自身的 3D 尺度：用来把「眉毛卡片/睫毛卡片」这类零厚度小面片挡在门外。
    // 它们同样贴着眉区（距离为 0，比任何脸皮都近），一旦被选中，UV 反投影会全空。
    let (points_lo, points_hi) = points_bounds(points);
    let band_extent = (points_hi - points_lo).length();

    let mut candidates: Vec<(f32, FaceSurface)> = Vec::new();
    let mesh_count = file.array("meshes").len();
    for mesh in 0..mesh_count {
        let name = file.json["meshes"][mesh]["name"].as_str().unwrap_or("");
        if name == crate::brow_write::BROW_MESH_NAME || name == crate::lash_write::LASH_MESH_NAME {
            continue;
        }
        let prim_count = file.json["meshes"][mesh]["primitives"]
            .as_array()
            .map_or(0, |p| p.len());
        for prim in 0..prim_count {
            let Some(surface) = read_surface(file, mesh, prim) else {
                eprintln!("[skip] mesh{mesh} prim{prim} read_surface=None");
                continue;
            };
            // 承载眉区的脸皮必然覆盖整张脸，尺度大于眉带；小于 1.6 倍眉带的
            // 面片只可能是五官局部（眼球、牙齿）或我们自己写进去的卡片。
            // 倍数不能取太大：mote3 的脸皮整片包围盒对角 0.32，眉带 0.13，
            // 用 2.5 倍会把脸皮自己筛掉，只剩躯干那块大皮，擦除就擦错了图。
            let (slo, shi) = positions_bounds(&surface.positions);
            if band_extent > 0.0 && (shi - slo).length() < band_extent * 1.6 {
                eprintln!(
                    "[skip] mesh{mesh} prim{prim} diag {:.3} < {:.3}",
                    (shi - slo).length(),
                    band_extent * 1.6
                );
                continue;
            }
            let gap = nearest_tri_distance(&surface, points);
            eprintln!(
                "[gap] mesh{mesh} prim{prim} diag {:.3} gap {:.4}",
                (shi - slo).length(),
                gap
            );
            if !gap.is_finite() {
                continue;
            }
            eprintln!(
                "[cand] mesh{} prim{} image{} diag {:.3} gap {:.2}mm",
                mesh,
                prim,
                surface.image,
                (shi - slo).length(),
                gap * 1000.0
            );
            candidates.push((gap, surface));
        }
    }
    if candidates.is_empty() {
        return Err(Error::Gltf(
            "底图旧眉擦除：资产里没有带 baseColorTexture 的脸皮面片".into(),
        ));
    }
    // 光靠「离眉区最近」不够：mote3 这类资产里脖子/躯干那块皮同样贴着眉区，
    // 面积还比脸皮更大，很容易在距离上胜出。实测就是这样把擦除做到了
    // `YangTorsoD` 上——贴图账面上擦了，渲染出来的脸一点没变。
    // 所以候选必须再过一关 UV 反投影：眉卡片真能投到这张图上的那个 prim，
    // 才是承载眉的那张皮。命中像素数就是判据。
    candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    candidates.truncate(6);
    let mut best: Option<(usize, f32, FaceSurface)> = None;
    for (gap, surface) in candidates {
        let mut probe = UvMask::new(1024, 1024);
        let covered = match rasterize_band(&surface, points, options, &mut probe) {
            Ok(_) => probe.cov.iter().filter(|c| **c > 0.5).count(),
            Err(_) => 0,
        };
        // 16 个 mask 像素已经是「一片能看见的带」；比这更少说明 UV 对不上。
        eprintln!(
            "[probe] mesh{} prim{} image{} gap {:.2}mm covered {}",
            surface.mesh,
            surface.prim,
            surface.image,
            gap * 1000.0,
            covered
        );
        if covered < 16 {
            continue;
        }
        if best.as_ref().map_or(true, |(b, _, _)| covered > *b) {
            best = Some((covered, gap, surface));
        }
    }
    let Some((covered, gap, surface)) = best else {
        return Err(Error::Gltf(
            "底图旧眉擦除：没有任何带贴图面片的 UV 能接住眉区（贴图布局与几何对不上）".into(),
        ));
    };
    let _ = covered;
    if gap > options.grow * 6.0 {
        return Err(Error::Gltf(format!(
            "底图旧眉擦除：最近的带贴图面片离眉区 {:.2} mm（阈值 {:.2} mm），\
             眉没有长在带贴图的脸皮上",
            gap * 1000.0,
            options.grow * 6.0 * 1000.0
        )));
    }
    Ok(surface)
}

/// 引用该 mesh 的节点的世界矩阵（根空间）；没有节点引用就返回 `None`。
fn mesh_owner_matrix(file: &GlbFile, mesh: usize) -> Option<Mat4> {
    let nodes = file.json["nodes"].as_array()?;
    let node = nodes
        .iter()
        .position(|n| n["mesh"].as_u64() == Some(mesh as u64))?;
    let m = crate::verify::world_matrices(nodes).get(node).copied()?;
    (m != Mat4::IDENTITY).then_some(m)
}

/// 读一个 primitive 的几何 + 贴图；缺任何一样都不是脸皮候选。
fn read_surface(file: &GlbFile, mesh: usize, prim: usize) -> Option<FaceSurface> {
    let p = file.json["meshes"][mesh]["primitives"].get(prim)?;
    let attrs = p.get("attributes")?;
    let pos_acc = attrs.get("POSITION")?.as_u64()? as usize;
    let uv_acc = attrs.get("TEXCOORD_0")?.as_u64()? as usize;
    let nrm_acc = attrs.get("NORMAL")?.as_u64()? as usize;
    let idx_acc = p.get("indices")?.as_u64()? as usize;
    let material = p.get("material")?.as_u64()? as usize;
    let tex_info = p.get("material")?;

    let (_, pos) = file.accessor_f32(pos_acc).ok()?;
    let (_, uv) = file.accessor_f32(uv_acc).ok()?;
    let (_, nrm) = file.accessor_f32(nrm_acc).ok()?;
    let (_, idx) = file.accessor_u32(idx_acc).ok()?;
    if pos.len() % 3 != 0 || pos.len() / 3 != uv.len() / 2 || idx.len() < 3 {
        return None;
    }
    let positions: Vec<Vec3> = pos
        .chunks_exact(3)
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .collect();
    let normals: Vec<Vec3> = nrm
        .chunks_exact(3)
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .collect();
    if normals.len() != positions.len() {
        return None;
    }
    // 顶点必须换到**根空间**再跟眉几何比距离：accessor 里是节点局部坐标，而眉卡片
    // 来自 `plan_brows` 的根空间轨迹。mote3 的 root 节点带 -5 mm 量级的对位平移，
    // 不换空间就等于把整条擦除带平移半厘米，带内一个像素都命中不了（实测 covered=1，
    // 擦除硬报错）。
    let (positions, normals) = match mesh_owner_matrix(file, mesh) {
        Some(m) => (
            positions.iter().map(|p| m.transform_point3(*p)).collect(),
            normals
                .iter()
                .map(|n| m.transform_vector3(*n).normalize_or_zero())
                .collect(),
        ),
        None => (positions, normals),
    };
    let uvs: Vec<[f32; 2]> = uv.chunks_exact(2).map(|c| [c[0], c[1]]).collect();

    // 只认 pbrMetallicRoughness.baseColorTexture：擦一张与可见颜色无关的图没有意义。
    let texture = file.json["materials"]
        .get(tex_info.as_u64()? as usize)?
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
    let blob = file.bin[offset..offset + len].to_vec();

    Some(FaceSurface {
        mesh,
        prim,
        positions,
        normals,
        uvs,
        indices: idx,
        material,
        texture,
        image,
        blob,
        rgba: Vec::new(),
    })
}

/// 点云包围盒。
fn points_bounds(points: &[(Vec3, Vec3)]) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for (p, _) in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    (lo, hi)
}

/// 顶点集合包围盒。
fn positions_bounds(positions: &[Vec3]) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for p in positions {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    (lo, hi)
}

/// 三角形质心到眉卡片点云的最近距离（越小越像「眉长在这张皮上」）。
fn nearest_tri_distance(surface: &FaceSurface, points: &[(Vec3, Vec3)]) -> f32 {
    // 先按包围盒粗筛：整张面片都离眉点云几十厘米时不必逐三角形算。
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for (p, _) in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let mut slo = Vec3::splat(f32::MAX);
    let mut shi = Vec3::splat(f32::MIN);
    for p in &surface.positions {
        slo = slo.min(*p);
        shi = shi.max(*p);
    }
    let margin = 0.02;
    if shi.x + margin < lo.x
        || slo.x - margin > hi.x
        || shi.y + margin < lo.y
        || slo.y - margin > hi.y
        || shi.z + margin < lo.z
        || slo.z - margin > hi.z
    {
        return f32::INFINITY;
    }

    let mut best = f32::INFINITY;
    for tri in surface.indices.chunks_exact(3) {
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if a >= surface.positions.len()
            || b >= surface.positions.len()
            || c >= surface.positions.len()
        {
            continue;
        }
        let centre = (surface.positions[a] + surface.positions[b] + surface.positions[c]) / 3.0;
        for (p, _) in points {
            let d = centre.distance_squared(*p);
            if d < best {
                best = d;
            }
        }
    }
    best.sqrt()
}

/// 把眉带所在的脸皮区域栅格化成 UV 覆盖率图。
///
/// **必须逐像素反投影，不能按顶点判定**。脸皮网格很稀（mote3 上整张脸 + 头只有
/// 3116 个顶点），眉区一带单个三角形边长就有十几毫米，而眉带只有 2～3 毫米宽。
/// 实测：距离眉带 6 mm 以内的脸皮顶点只有 8 个，其余都在 17 mm 以外——按顶点
/// 判定会得到一张全空的 mask。反过来若按「三角形离眉带近就整片擦」，又会把
/// 15 mm 见方的一大块皮肤一起抹平，眉骨结构直接糊掉。
///
/// 做法：对每个候选三角形，把 mask 像素中心映射回 UV、重心坐标插值出模型空间
/// 的皮表点，再量它到眉卡片点云的距离。这是唯一能精确到「眉带那条窄条」的算法。
fn rasterize_band(
    surface: &FaceSurface,
    points: &[(Vec3, Vec3)],
    options: &BrowMaskOptions,
    mask: &mut UvMask,
) -> Result<usize> {
    // 卡片顶点密集（上千个），抽稀到百来个再量距离：最坏误差 = 相邻点间距的一半
    // ≈ 0.3 mm，远小于 grow，但把逐像素的乘法量减了一个数量级。
    // 抽稀到 192 点：96 点时相邻理想点间距接近 `grow`，带内会出现「命中/不命中」
    // 交错的斑驳，羽化后覆盖率峰值只有 0.55（实测），擦除最多只到四成。
    let stride = (points.len() / 192).max(1);
    let sparse: Vec<Vec3> = points.iter().step_by(stride).map(|(p, _)| *p).collect();
    if sparse.is_empty() {
        return Err(Error::Gltf("底图旧眉擦除：眉点云抽稀后为空".into()));
    }
    // 卡片本身离皮表有一个抬升量（防 z-fighting），量距离时要把这一层算进去，
    // 否则「皮表点」永远差那么一层抬升，带内一个像素都命中不了。
    let lift = 0.0012f32;
    let limit = options.grow.max(0.0005) + lift;

    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for p in &sparse {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    lo -= Vec3::splat(limit);
    hi += Vec3::splat(limit);

    let (w, h) = (mask.width as f32, mask.height as f32);
    let mut tris = 0usize;
    for tri in surface.indices.chunks_exact(3) {
        let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if ia >= surface.positions.len()
            || ib >= surface.positions.len()
            || ic >= surface.positions.len()
        {
            continue;
        }
        // 3D 包围盒粗筛：眉带在脸上只是很小一片，绝大多数三角形在这一步就被挡掉。
        let (pa, pb, pc) = (
            surface.positions[ia],
            surface.positions[ib],
            surface.positions[ic],
        );
        let (na, nb, nc) = (
            surface.normals[ia],
            surface.normals[ib],
            surface.normals[ic],
        );
        let tlo = pa.min(pb).min(pc);
        let thi = pa.max(pb).max(pc);
        if thi.x < lo.x
            || tlo.x > hi.x
            || thi.y < lo.y
            || tlo.y > hi.y
            || thi.z < lo.z
            || tlo.z > hi.z
        {
            continue;
        }
        let Some((ua, ub, uc)) = wrap_tri_uv(surface.uvs[ia], surface.uvs[ib], surface.uvs[ic])
        else {
            continue;
        };

        // UV → mask 像素包围盒（像素中心判定，所以用 -0.5 偏移）。
        let min_x = (ua[0].min(ub[0]).min(uc[0]) * w - 0.5).floor().max(0.0) as usize;
        let max_x = ((ua[0].max(ub[0]).max(uc[0]) * w - 0.5).ceil() as isize)
            .clamp(0, mask.width as isize - 1) as usize;
        let min_y = (ua[1].min(ub[1]).min(uc[1]) * h - 0.5).floor().max(0.0) as usize;
        let max_y = ((ua[1].max(ub[1]).max(uc[1]) * h - 0.5).ceil() as isize)
            .clamp(0, mask.height as isize - 1) as usize;
        if min_x > max_x || min_y > max_y {
            continue;
        }
        let area = edge(ua, ub, uc);
        if area.abs() < 1e-12 {
            continue;
        }
        let mut hit = false;
        for y in min_y..=max_y {
            let v = (y as f32 + 0.5) / h;
            for x in min_x..=max_x {
                let u = (x as f32 + 0.5) / w;
                let p = [u, v];
                let w0 = edge(ub, uc, p) / area;
                let w1 = edge(uc, ua, p) / area;
                let w2 = edge(ua, ub, p) / area;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let skin = pa * w0 + pb * w1 + pc * w2;
                let mut best = f32::INFINITY;
                let mut best_point = skin;
                for bp in &sparse {
                    let d = skin.distance_squared(*bp);
                    if d < best {
                        best = d;
                        best_point = *bp;
                    }
                }
                let dist = best.sqrt();
                if dist > limit {
                    continue;
                }
                // 朝外判定：眉只能长在皮表**外侧**。没有这一条，`limit` 会把
                // 贴在眉带背后那一层（口腔内壁、眼球背侧）的像素一起擦成肤色，
                // 而它们在 UV 上可能就挨着眉区。
                let n = na * w0 + nb * w1 + nc * w2;
                let cos = n.normalize_or_zero().dot(best_point - skin) / dist.max(1e-6);
                if cos > -0.2 {
                    mask.raise(x, y, 1.0);
                    hit = true;
                }
            }
        }
        if hit {
            tris += 1;
        }
    }
    Ok(tris)
}

/// UV 平面上的有向二倍面积（叉积）：重心坐标就是三份这样的叉积之比。
fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// 三角形 UV 归一到 `[0,1)`；跨 seam（跨度大）的三角形直接放弃。
///
/// mote3 的脸皮 UV 存在 `u ≈ 1.5` 这种超出 1 的坐标（采样器是 REPEAT，实际
/// 平铺到 `0.5`）。不归一，这些三角形会被算到 mask 画布外；归一时三角形若跨
/// 接缝，三个顶点的 UV 会被拆到画布两端，围出一个横跨整张图的假三角形——
/// 与其糊一片，不如整片跳过（接缝处的三角形不在眉带中心，漏掉无可见影响）。
fn wrap_tri_uv(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> Option<([f32; 2], [f32; 2], [f32; 2])> {
    let wrap = |uv: [f32; 2]| -> Option<[f32; 2]> {
        let mut out = [0.0f32; 2];
        for (i, v) in uv.iter().enumerate() {
            if !v.is_finite() {
                return None;
            }
            out[i] = v - v.floor();
        }
        Some(out)
    };
    let (a, b, c) = (wrap(a)?, wrap(b)?, wrap(c)?);
    let span = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).abs().max((p[1] - q[1]).abs());
    if span(a, b) > 0.5 || span(b, c) > 0.5 || span(a, c) > 0.5 {
        return None;
    }
    Some((a, b, c))
}

/// 羽化半径（mask 像素），至少 1：0 半径的硬边会在擦除区留下一圈轮廓。
fn feather_radius(options: &BrowMaskOptions, div: usize) -> usize {
    let px = options.feather.max(0.0) / div.max(1) as f32;
    (px.round() as usize).max(1)
}

/// 方形最大值膨胀（`radius` 个 mask 像素）：填平覆盖率图里的空洞，并让带边缘
/// 各外扩一像素。只用 3×3 与 5×5 这种小核，代价可忽略。
fn dilate(mask: &mut UvMask, radius: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (mask.width, mask.height);
    let src = mask.cov.clone();
    let r = radius as isize;
    for y in 0..h {
        for x in 0..w {
            let mut best = 0.0f32;
            for dy in -r..=r {
                let yy = y as isize + dy;
                if yy < 0 || yy >= h as isize {
                    continue;
                }
                let row = yy as usize * w;
                for dx in -r..=r {
                    let xx = x as isize + dx;
                    if xx < 0 || xx >= w as isize {
                        continue;
                    }
                    let v = src[row + xx as usize];
                    if v > best {
                        best = v;
                    }
                }
            }
            mask.cov[y * w + x] = best;
        }
    }
}

/// 可分离盒式模糊，迭代 3 次近似高斯。
///
/// 不用真高斯：3 次盒式在半径 2～3 像素上的差别肉眼不可辨，而盒式可以整行累加，
/// 4096² 一遍也就十几毫秒。
fn feather(mask: &mut UvMask, radius: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (mask.width, mask.height);
    let mut tmp = vec![0.0f32; w * h];
    for _ in 0..3 {
        // 横向
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                let mut n = 0.0;
                let lo = x.saturating_sub(radius);
                let hi = (x + radius).min(w - 1);
                for xx in lo..=hi {
                    sum += mask.at(xx, y);
                    n += 1.0;
                }
                tmp[y * w + x] = sum / n;
            }
        }
        // 纵向
        for x in 0..w {
            for y in 0..h {
                let mut sum = 0.0;
                let mut n = 0.0;
                let lo = y.saturating_sub(radius);
                let hi = (y + radius).min(h - 1);
                for yy in lo..=hi {
                    sum += tmp[yy * w + x];
                    n += 1.0;
                }
                mask.cov[y * w + x] = sum / n;
            }
        }
    }
}

/// 从眉带**外圈**取肤色：切比雪夫距离场把「带外 1～3 环宽」的像素捞出来，
/// 按亮度排序掐掉两端 15% 再平均。
///
/// 为什么不用羽化中段（`0 < cov < 0.5`）当环带：那圈像素本身就是旧眉的抗锯齿边，
/// 颜色贴着眉色走，取出来的「肤色」比周围皮肤暗一截（实测 rgb(81,64,53) vs 皮肤
/// rgb(89,70,58)），混完等于没擦。必须跳到覆盖率确实为 0 的带外像素上取。
///
/// 为什么掐两端：环带里往上会碰到额头高光、往下会碰到睫毛与眼线，直接平均被极值拉脏。
fn skin_from_ring(
    surface: &FaceSurface,
    mask: &UvMask,
    options: &BrowMaskOptions,
    div: usize,
    tex_w: u32,
    tex_h: u32,
) -> ([u8; 3], f32, f32, usize) {
    let (w, h) = (mask.width, mask.height);
    let far = u32::MAX / 4;
    let mut dist = vec![far; w * h];
    for i in 0..w * h {
        if mask.cov[i] >= 0.5 {
            dist[i] = 0;
        }
    }
    // 两遍扫描的切比雪夫距离（8 邻域，步长 1）。
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if dist[i] == 0 {
                continue;
            }
            let mut d = dist[i];
            if x > 0 {
                d = d.min(dist[i - 1] + 1);
            }
            if y > 0 {
                d = d.min(dist[i - w] + 1);
                if x > 0 {
                    d = d.min(dist[i - w - 1] + 1);
                }
                if x + 1 < w {
                    d = d.min(dist[i - w + 1] + 1);
                }
            }
            dist[i] = d;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            if dist[i] == 0 {
                continue;
            }
            let mut d = dist[i];
            if x + 1 < w {
                d = d.min(dist[i + 1] + 1);
            }
            if y + 1 < h {
                d = d.min(dist[i + w] + 1);
                if x + 1 < w {
                    d = d.min(dist[i + w + 1] + 1);
                }
                if x > 0 {
                    d = d.min(dist[i + w - 1] + 1);
                }
            }
            dist[i] = d;
        }
    }

    // `options.ring` 是贴图像素，换算到 mask 像素；外圈再放三倍宽，
    // 这样细眉（环带本身只有几像素宽）也能凑够样本。
    let div = div.max(1);
    let inner = (options.ring.max(1) as usize).div_ceil(div).max(1);
    let outer = inner * 3 + 1;
    let stride = tex_w as usize * 4;
    let mut picked: Vec<(f32, [u8; 3])> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let d = dist[i] as usize;
            if d < inner || d > outer {
                continue;
            }
            if mask.cov[i] > 0.001 {
                continue;
            }
            let px = ((x * div + div / 2).min(tex_w as usize - 1)) * 4;
            let py = (y * div + div / 2).min(tex_h as usize - 1);
            let src = py * stride + px;
            let rgb = [
                surface.rgba[src],
                surface.rgba[src + 1],
                surface.rgba[src + 2],
            ];
            let luma = 0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32;
            picked.push((luma, rgb));
        }
    }
    // 退化兜底：小 mask（单测 divisor=16，带内像素被羽化到全 < 0.5）时距离场
    // 一个 0 都没有，上面一圈也就抓不到；此时退回「羽化中段」当环带，
    // 颜色虽偏暗，总比硬报错强。
    if picked.is_empty() {
        for y in 0..h {
            for x in 0..w {
                let cov = mask.cov[y * w + x];
                if cov <= 0.01 || cov >= 0.5 {
                    continue;
                }
                let px = ((x * div + div / 2).min(tex_w as usize - 1)) * 4;
                let py = (y * div + div / 2).min(tex_h as usize - 1);
                let src = py * stride + px;
                let rgb = [
                    surface.rgba[src],
                    surface.rgba[src + 1],
                    surface.rgba[src + 2],
                ];
                let luma = 0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32;
                picked.push((luma, rgb));
            }
        }
    }
    let n = picked.len();
    if n == 0 {
        return ([200, 170, 150], 0.0, 255.0, 0);
    }
    picked.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    // 掐掉偏低的三段：旧眉画得比新眉宽，环带紧挨带边的那一圈往往还是旧眉本体
    // （实测环带中位亮度比真皮肤低 6～8 阶），只留中上段才是干净皮肤。
    let lo = n * 45 / 100;
    let hi = (n * 95 / 100).max(lo + 1).min(n);
    let slice = &picked[lo..hi];
    let mut sum = [0f32; 3];
    for (_, rgb) in slice {
        for c in 0..3 {
            sum[c] += rgb[c] as f32;
        }
    }
    let count = slice.len() as f32;
    let skin = [
        (sum[0] / count).round().clamp(0.0, 255.0) as u8,
        (sum[1] / count).round().clamp(0.0, 255.0) as u8,
        (sum[2] / count).round().clamp(0.0, 255.0) as u8,
    ];
    (skin, picked[lo].0, picked[hi - 1].0, n)
}

/// 把纹理引用（`{"index": n}` 形式的任意字段）从旧纹理切到新纹理。
///
/// 递归扫一遍而不是逐字段点名校对：材质上还有 `emissiveTexture` /
/// `normalTexture` / KHR 扩展里的引用，写死字段名会漏。
fn retarget_texture(value: &mut Value, shared: &[usize], source: usize, target: usize) -> bool {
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

/// 解码原图到 RGBA8。只支持 JPEG / PNG（GLB 里 99% 就这两种）。
fn decode_rgba(surface: &mut FaceSurface) -> Result<(u32, u32)> {
    let img = image::load_from_memory(&surface.blob).map_err(|e| {
        Error::Gltf(format!(
            "底图旧眉擦除：贴图解码失败（image {}，{} 字节）：{e}",
            surface.image,
            surface.blob.len()
        ))
    })?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w < 16 || h < 16 {
        return Err(Error::Gltf(format!(
            "底图旧眉擦除：贴图尺寸异常 {w}×{h}，拒绝在这么小的图上做擦除"
        )));
    }
    surface.rgba = rgba.into_raw();
    Ok((w, h))
}

/// RGB8 → JPEG 字节。
fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100));
    encoder
        .encode(rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| Error::Gltf(format!("底图旧眉擦除：JPEG 重编码失败：{e}")))?;
    Ok(buf)
}

/// mask 覆盖率图 → 灰度 RGBA PNG（验收用）。
///
/// 1 的像素画白、0 画黑，与贴图 UV 同向：直接盖在贴图上就能看出擦除范围。
fn mask_png(mask: &UvMask, low: f32, high: f32) -> Vec<u8> {
    let mut rgba = vec![0u8; mask.width * mask.height * 4];
    for y in 0..mask.height {
        for x in 0..mask.width {
            let v = (mask.at(x, y).clamp(0.0, 1.0) * 255.0).round() as u8;
            let i = (y * mask.width + x) * 4;
            rgba[i] = v;
            rgba[i + 1] = v;
            rgba[i + 2] = v;
            rgba[i + 3] = 255;
        }
    }
    let _ = (low, high);
    encode_png_rgba(mask.width as u32, mask.height as u32, &rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brow_apply;
    use crate::brow_write::{self, BrowWriteOptions};
    use nh_customize::detail::{BrowShape, BrowSpec};

    fn spec() -> BrowSpec {
        BrowSpec {
            shape: BrowShape::GentleArch,
            thickness: 0.55,
            length: 0.6,
            height: 0.5,
            tilt: 0.45,
            density: 0.5,
            erase_base: 0.7,
            ..BrowSpec::default()
        }
    }

    fn asset() -> Option<GlbFile> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/default_male_mote3_facefix.glb");
        if !path.exists() {
            return None;
        }
        Some(GlbFile::from_path(&path).expect("读 mote3"))
    }

    /// 端到端：擦除后必须多出一个 image/texture，且所有引用旧图的材质都切到新图。
    ///
    /// 这是「擦除通道真落盘」的唯一凭据——没有新 image，产物里就还是那张画着
    /// 固定眉的贴图，独立眉网格再漂亮也是双层眉。
    #[test]
    fn erase_writes_a_new_base_texture_and_retargets_materials() {
        let Some(file) = asset() else {
            return;
        };
        let options = brow_apply::options_from_spec(&spec());
        let plan = brow_apply::plan_brows(&file, &options).expect("规划");
        let build = plan.build_geometry(&options);

        let images_before = file.len("images");
        let textures_before = file.len("textures");
        let mut mask_options = BrowMaskOptions {
            erase: spec().erase_base,
            ..BrowMaskOptions::default()
        };
        // 测试只关心「有没有真写」，把 mask 分辨率压到最低以少跑几个循环。
        mask_options.mask_divisor = 16;
        let (out, report) = erase_base_brows(&file, &build, &mask_options).expect("擦除");

        assert_eq!(out.len("images"), images_before + 1, "该多一张擦除后的贴图");
        assert_eq!(out.len("textures"), textures_before + 1);
        assert_eq!(
            out.json["images"][report.image_index]["mimeType"], "image/jpeg",
            "脸皮图原始是 JPEG，重编码后仍应是 JPEG（PNG 会让产物暴涨十倍）"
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
        assert!(report.masked_pixels > 0, "带内像素数为 0，等于没擦");
        assert!(
            report.masked_ratio > 0.0001 && report.masked_ratio < 0.2,
            "擦除比例 {:.4} 不合理（整张图被擦或几乎没擦）",
            report.masked_ratio
        );
    }

    /// 强度 0 必须被拒：静默返回原图会让调用方以为擦过了。
    #[test]
    fn zero_strength_is_rejected() {
        let Some(file) = asset() else {
            return;
        };
        let options = brow_apply::options_from_spec(&spec());
        let plan = brow_apply::plan_brows(&file, &options).expect("规划");
        let build = plan.build_geometry(&options);
        let err = erase_base_brows(
            &file,
            &build,
            &BrowMaskOptions {
                erase: 0.0,
                ..BrowMaskOptions::default()
            },
        )
        .expect_err("强度 0 该被拒");
        assert!(format!("{err}").contains("强度为 0"), "{err}");
    }

    /// 擦除与独立眉网格串起来跑：先写几何再擦贴图，两者互不破坏。
    #[test]
    fn geometry_and_erase_compose() {
        let Some(file) = asset() else {
            return;
        };
        let options = brow_apply::options_from_spec(&spec());
        let plan = brow_apply::plan_brows(&file, &options).expect("规划");
        let build = plan.build_geometry(&options);
        let (with_brow, _) =
            brow_write::write_brows(&file, &build, &BrowWriteOptions::default()).expect("写眉");
        let (out, report) = erase_base_brows(
            &with_brow,
            &build,
            &BrowMaskOptions {
                erase: 0.7,
                mask_divisor: 16,
                ..BrowMaskOptions::default()
            },
        )
        .expect("擦除");

        // 新眉网格不能被贴图改写冲掉。
        let names: Vec<&str> = out
            .array("meshes")
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(names.contains(&crate::brow_write::BROW_MESH_NAME));
        // 眉材质用的是自己那张 alpha 图，不该被切到脸皮图上。
        let brow_mat = out
            .array("materials")
            .iter()
            .position(|m| m["name"].as_str() == Some(crate::brow_write::BROW_MATERIAL_NAME))
            .expect("眉材质还在");
        assert!(
            !report.material_indices.contains(&brow_mat),
            "眉卡片材质被误切到脸皮贴图上了"
        );
    }
}
