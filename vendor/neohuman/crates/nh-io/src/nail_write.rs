//! 指甲贴图回写（`nail_write`）：把 P6 指甲 tile 真正画进 `baseColorTexture`。
//!
//! 为什么非要有这一步：面板上的「底色 / 花纹 / 花纹色 / 尺度 / 光泽」目前只算出一张
//! 128² 的小图，落在 `<stem>_nail_tile.png` 旁边，并在配方里记一笔——那是给
//! **认识 `nh-nail/1` 契约的宿主**用的。Blender / UE / 任何通用查看器打开
//! `<stem>_shape.glb` 看到的仍然是那张原封不动的皮肤图集，指甲还是原色。
//! 用户交付的是 GLB，不是「GLB + 一份待实现的说明」，所以花纹必须进像素。
//!
//! 结构事实（实测 mote3 资产，这也是本模块敢直接改贴图的前提）：
//! - 手指甲 = 材质 `lambert19`（@image 4 `YangArmsD`），脚趾甲 = `lambert26`
//!   （@image 2 `YangLegsD`），**与手臂 / 腿部皮肤不是同一个材质**；
//! - 两个材质的几何各自是 **10 个互不连通的块**（10 片指甲，每片 68 / 50 顶点），
//!   每块在 UV 图集上占一个小矩形，互不重叠。
//!
//! 所以做法是「按连通块求 UV 包围盒，只在盒内重绘」，而不是「把材质贴图整个换成
//! tile」——后者会把整只手 / 整条腿刷成花纹，那是事故不是功能。
//!
//! 已知代价（诚实记账）：
//! - 图集是 4096² JPEG，改局部像素也做不到不重编码：每张图会被重编码一次
//!   （质量 92），肉眼不可辨但指纹会变，产物体积 +4 MB 级；
//! - 旧 image 的 `bufferView` 原样留在 BIN 里（不重排 BIN 无法回收），
//!   导出包因此多出一张原图。

use std::collections::BTreeMap;

use nh_core::{Error, Result};
use nh_customize::nail_style::{NailPaint, NailPatch};
use serde_json::json;

use crate::glb::GlbFile;
use crate::lash_write::push_blob_view;

/// 报告 schema。
pub const NAIL_WRITE_SCHEMA: &str = "nh-nail-write/1";
/// 指甲材质名（手指甲 / 脚趾甲）。名字来自资产的 `lambertXX` 命名，不按槽号猜：
/// 槽号是 UV 图集分区，材质索引会随其它通道（眼球拆分等）变动。
pub const NAIL_MATERIAL_NAMES: [&str; 4] = ["lambert19", "lambert26", "fingernail", "toenail"];
/// 新图 / 新纹理的命名后缀。
pub const PAINTED_SUFFIX: &str = "_nail";
/// 默认 JPEG 质量，与 `brow_mask` 保持一致。
pub const DEFAULT_QUALITY: u8 = 92;

/// 回写参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NailWriteOptions {
    /// 重编码质量 `1..=100`。
    pub quality: u8,
    /// 包围盒边缘羽化（**贴图像素**）。0 = 硬边（片与片之间的贴图缝会露黑边）。
    pub feather_px: f32,
    /// 一片指甲上平铺几个 tile。1.0 = 整片铺一张（花纹尺度由 tile 内部的
    /// `pattern_scale` 决定，这里再乘一层会让面板滑杆和产物对不上）。
    pub tiles_per_nail: f32,
}

impl Default for NailWriteOptions {
    fn default() -> Self {
        Self {
            quality: DEFAULT_QUALITY,
            feather_px: 1.5,
            tiles_per_nail: 1.0,
        }
    }
}

/// 回写报告。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NailWriteReport {
    /// 被重指向的材质索引。
    pub materials: Vec<usize>,
    /// 对应材质名，便于回执直接念给人听。
    pub material_names: Vec<String>,
    /// 实际重绘的指甲片数（手 10 + 脚 10 = 20 是常态）。
    pub patches: usize,
    /// 重绘像素总数（含羽化边缘）。
    pub pixels: usize,
    /// 新增的纹理索引。
    pub textures: Vec<usize>,
    /// 新增的图片索引。
    pub images: Vec<usize>,
    /// 被派生的源图片索引（与 `images` 一一对应，验收时用来比对像素）。
    pub source_images: Vec<usize>,
    /// 派生图尺寸。
    pub texture_size: (u32, u32),
    /// 未做处理的原因 / 代价说明。
    pub notes: Vec<String>,
}

impl NailWriteReport {
    /// 是否真的动过产物。false 表示资产里没有指甲材质，或参数不成立。
    pub fn painted(&self) -> bool {
        !self.textures.is_empty()
    }

    /// 回执用的一行摘要。
    pub fn summary(&self) -> String {
        if !self.painted() {
            return format!(
                "指甲贴图未回写（{}）",
                self.notes.first().cloned().unwrap_or_default()
            );
        }
        format!(
            "指甲贴图已画进 {} 片指甲（{} 张 {}×{} 派生图，重绘 {} 像素）",
            self.patches,
            self.images.len(),
            self.texture_size.0,
            self.texture_size.1,
            self.pixels
        )
    }
}

/// 把一个材质下的所有连通块求成 UV 包围盒。
///
/// 只读 `TEXCOORD_0` 与 `indices`，不碰顶点位置：指甲是**贴图**问题，
/// 不是几何问题（P6 已经把形状位移做完了）。
///
/// 公开是为了让宿主侧的视口预览用同一份包围盒：视口按 UV 混算时若自己再求一遍，
/// 迟早会和导出回写画到不同位置（一边改了折回规则，另一边不知道）。
pub fn nail_patches(file: &GlbFile, material: usize) -> Result<Vec<NailPatch>> {
    let mut patches = Vec::new();
    let meshes = file.array("meshes");
    for mesh in meshes {
        let Some(prims) = mesh["primitives"].as_array() else {
            continue;
        };
        for prim in prims {
            if prim["material"].as_u64() != Some(material as u64) {
                continue;
            }
            let Some(uv_index) = prim["attributes"]["TEXCOORD_0"].as_u64() else {
                continue;
            };
            let (comps, uvs) = file.accessor_f32(uv_index as usize)?;
            if comps < 2 {
                return Err(Error::Gltf(format!(
                    "指甲贴图回写：TEXCOORD_0 只有 {comps} 个分量，读不出 UV"
                )));
            }
            let verts = uvs.len() / comps;
            let indices: Vec<u32> = match prim["indices"].as_u64() {
                Some(i) => {
                    let (_, data) = file.accessor_u32(i as usize)?;
                    data
                }
                // 无索引 = 顺次三角形。
                None => (0..verts as u32).collect(),
            };
            if indices.len() < 3 {
                continue;
            }
            let mut parent: Vec<u32> = (0..verts as u32).collect();
            fn find(parent: &mut Vec<u32>, mut x: u32) -> u32 {
                while parent[x as usize] != x {
                    parent[x as usize] = parent[parent[x as usize] as usize];
                    x = parent[x as usize];
                }
                x
            }
            for tri in indices.chunks_exact(3) {
                for pair in [(tri[0], tri[1]), (tri[1], tri[2])] {
                    let (ra, rb) = (find(&mut parent, pair.0), find(&mut parent, pair.1));
                    if ra != rb {
                        parent[ra as usize] = rb;
                    }
                }
            }
            // 按根聚合成块。
            let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for tri in indices.chunks_exact(3) {
                for v in tri {
                    let root = find(&mut parent, *v);
                    groups.entry(root).or_default().push(*v);
                }
            }
            for (_, verts_in_block) in groups {
                let mut u0 = f32::INFINITY;
                let mut u1 = f32::NEG_INFINITY;
                let mut v0 = f32::INFINITY;
                let mut v1 = f32::NEG_INFINITY;
                for v in verts_in_block {
                    let base = v as usize * comps;
                    // 图集里 U 是 3.x / 2.x 这种越界值（材质带 repeat），
                    // 采样时才有意义，比包围盒前先折回 [0,1)。
                    let u = uvs[base].rem_euclid(1.0);
                    let w = uvs[base + 1].rem_euclid(1.0);
                    u0 = u0.min(u);
                    u1 = u1.max(u);
                    v0 = v0.min(w);
                    v1 = v1.max(w);
                }
                if !u0.is_finite() || u1 <= u0 || v1 <= v0 {
                    continue;
                }
                // 折回后跨度超过半张图，说明这块跨了 U/V 接缝，包围盒会圈错区域。
                // 宁可跳过并记账，也不要在别人的皮肤上刷一块花纹。
                if u1 - u0 > 0.5 || v1 - v0 > 0.5 {
                    continue;
                }
                patches.push(NailPatch::new(u0, u1, v0, v1));
            }
        }
    }
    Ok(patches)
}

/// 取 image 的原始字节（只支持内嵌 `bufferView`）。
fn image_blob(file: &GlbFile, image: usize) -> Result<Vec<u8>> {
    let view = file
        .array("images")
        .get(image)
        .and_then(|i| i["bufferView"].as_u64())
        .ok_or_else(|| {
            Error::Gltf(format!(
                "指甲贴图回写：image {image} 没有 bufferView（外部图片引用？）"
            ))
        })? as usize;
    let bv = file.array("bufferViews").get(view).ok_or_else(|| {
        Error::Gltf(format!(
            "指甲贴图回写：image {image} 的 bufferView {view} 越界"
        ))
    })?;
    let offset = bv["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = bv["byteLength"].as_u64().unwrap_or(0) as usize;
    let end = offset
        .checked_add(len)
        .ok_or_else(|| Error::Gltf("指甲贴图回写：bufferView 偏移溢出".into()))?;
    if end > file.bin.len() {
        return Err(Error::Gltf(format!(
            "指甲贴图回写：image {image} 越过 BIN 末尾（{end} > {}）",
            file.bin.len()
        )));
    }
    Ok(file.bin[offset..end].to_vec())
}

/// 把一片指甲的包围盒画上 tile 花纹，返回覆盖的像素数。
///
/// 采样与羽化都走 [`NailPaint`]（与视口预览同一份实现），这里只负责"遍历像素"：
/// 像素索引 → 片内归一化坐标 → tile 取样。像素重绘不能跳过的原因见模块文档
/// （导出物要脱离宿主也能看见花纹）。
fn paint_patch(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    patch: &NailPatch,
    paint: &NailPaint<'_>,
) -> usize {
    let x0 = (patch.u0 * width as f32).floor() as i64;
    let x1 = (patch.u1 * width as f32).ceil() as i64;
    let y0 = (patch.v0 * height as f32).floor() as i64;
    let y1 = (patch.v1 * height as f32).ceil() as i64;
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(width as i64);
    let y1 = y1.min(height as i64);
    if x1 <= x0 || y1 <= y0 {
        return 0;
    }
    let span_x = (x1 - x0) as f32;
    let span_y = (y1 - y0) as f32;
    let mut painted = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            // 边缘羽化：距包围盒边界的距离，避免片与片之间出现硬接缝。
            let edge = (x - x0).min(x1 - 1 - x).min(y - y0).min(y1 - 1 - y) as f32;
            let weight = paint.weight(edge);
            if weight <= 0.0 {
                continue;
            }
            // 片内归一化坐标 → tile 采样（tile 自己负责花纹尺度）。
            let px = paint.texel((x - x0) as f32 / span_x, (y - y0) as f32 / span_y);
            let pi = (y as usize * width + x as usize) * 4;
            for c in 0..3 {
                let src = rgba[pi + c] as f32;
                let dst = px[c] as f32;
                rgba[pi + c] = (src * (1.0 - weight) + dst * weight).round() as u8;
            }
            rgba[pi + 3] = 255;
            painted += 1;
        }
    }
    painted
}

/// 把 tile 画进指甲材质的贴图，派生新 image / texture 并重指向材质。
///
/// 入参 `tile_rgba` 是 `nh_customize::nail_style::pattern_tile` 的输出（RGBA8，
/// 边长 `tile_side`）。指甲油不透明，alpha 会被强制写成 255。
///
/// 返回新的 `GlbFile`（不修改入参，调用方决定落不落盘）与报告。
pub fn paint_nail_textures(
    file: &GlbFile,
    tile_rgba: &[u8],
    tile_side: u32,
    options: &NailWriteOptions,
) -> Result<(GlbFile, NailWriteReport)> {
    let side = tile_side as usize;
    // 采样器是所有指甲共用的：tile 与平铺/羽化规则一次性校验，后面只搬像素。
    let paint = NailPaint::new(tile_rgba, side, options.tiles_per_nail, options.feather_px)
        .ok_or_else(|| {
            Error::Gltf(format!(
                "指甲贴图回写：tile 尺寸不成立（边长 {tile_side}，字节 {}，应为 {}）",
                tile_rgba.len(),
                side * side * 4
            ))
        })?;
    let mut report = NailWriteReport::default();

    // 1. 收集目标材质：材质名匹配 → image 分组（两个材质在 mote3 上分属两张图）。
    let mut groups: BTreeMap<usize, Vec<(usize, String)>> = BTreeMap::new();
    for (index, mat) in file.array("materials").iter().enumerate() {
        let name = mat["name"].as_str().unwrap_or_default().to_string();
        let lower = name.to_ascii_lowercase();
        if !NAIL_MATERIAL_NAMES
            .iter()
            .any(|hint| lower.contains(&hint.to_ascii_lowercase()))
        {
            continue;
        }
        let Some(tex) = mat["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64() else {
            report
                .notes
                .push(format!("材质 `{name}` 没有 baseColorTexture，跳过"));
            continue;
        };
        let Some(image) = file
            .array("textures")
            .get(tex as usize)
            .and_then(|t| t["source"].as_u64())
        else {
            report
                .notes
                .push(format!("材质 `{name}` 的纹理 {tex} 没有 source，跳过"));
            continue;
        };
        groups
            .entry(image as usize)
            .or_default()
            .push((index, name));
    }

    if groups.is_empty() {
        report.notes.push(format!(
            "资产里没找到指甲材质（{}）",
            NAIL_MATERIAL_NAMES.join(" / ")
        ));
        return Ok((file.clone(), report));
    }

    // 2. 逐张图派生。
    let mut out = file.clone();
    for (image, mats) in groups {
        let blob = image_blob(file, image)?;
        let decoded = image::load_from_memory(&blob).map_err(|e| {
            Error::Gltf(format!(
                "指甲贴图回写：image {image} 解码失败（{} 字节）：{e}",
                blob.len()
            ))
        })?;
        let rgba_image = decoded.to_rgba8();
        let (width, height) = (rgba_image.width(), rgba_image.height());
        if width < 64 || height < 64 {
            report.notes.push(format!(
                "image {image} 只有 {width}×{height}，太小不利手绘，跳过"
            ));
            continue;
        }
        let mut rgba = rgba_image.into_raw();

        let mut patches = 0usize;
        let mut pixels = 0usize;
        for (mat, _) in &mats {
            for patch in nail_patches(file, *mat)? {
                let p = paint_patch(&mut rgba, width as usize, height as usize, &patch, &paint);
                if p > 0 {
                    patches += 1;
                    pixels += p;
                }
            }
        }
        if patches == 0 {
            report.notes.push(format!(
                "image {image} 上没算出一片指甲的 UV 包围盒（几何结构变了？），未回写"
            ));
            continue;
        }

        // 3. RGB → JPEG，追加 image / texture，重指向材质。
        let rgb: Vec<u8> = rgba
            .chunks_exact(4)
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect();
        let mut buf = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut buf,
            options.quality.clamp(1, 100),
        );
        encoder
            .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
            .map_err(|e| Error::Gltf(format!("指甲贴图回写：JPEG 重编码失败：{e}")))?;
        if buf.is_empty() {
            return Err(Error::Gltf("指甲贴图回写：重编码得到空图".into()));
        }

        let base_name = file
            .array("images")
            .get(image)
            .and_then(|i| i["name"].as_str())
            .unwrap_or("nail_base")
            .to_string();
        let new_image_name = format!("{base_name}{PAINTED_SUFFIX}");

        let (image_index, texture_index) = {
            let json = &mut out.json;
            let bin = &mut out.bin;
            let view = push_blob_view(json, bin, &buf);
            let image_index = json["images"].as_array().map_or(0, |a| a.len());
            json["images"]
                .as_array_mut()
                .ok_or_else(|| Error::Gltf("指甲贴图回写：GLB 没有 images 数组".into()))?
                .push(json!({
                    "name": new_image_name,
                    "mimeType": "image/jpeg",
                    "bufferView": view,
                    "extras": {
                        "generator": "neohuman::nh-io nail_write",
                        "schema": NAIL_WRITE_SCHEMA,
                        "sourceImage": image,
                        "sourceName": base_name,
                    },
                }));
            // sampler 沿用原纹理：换 sampler 等于顺手改了别人的 wrap / filter。
            let sampler = file
                .array("textures")
                .iter()
                .find(|t| t["source"].as_u64() == Some(image as u64))
                .and_then(|t| t["sampler"].as_u64());
            let texture_index = json["textures"].as_array().map_or(0, |a| a.len());
            let mut texture = json!({
                "name": new_image_name,
                "source": image_index,
                "extras": { "generator": "neohuman::nh-io nail_write" },
            });
            if let Some(s) = sampler {
                texture["sampler"] = json!(s);
            }
            json["textures"]
                .as_array_mut()
                .ok_or_else(|| Error::Gltf("指甲贴图回写：GLB 没有 textures 数组".into()))?
                .push(texture);
            (image_index, texture_index)
        };

        for (mat, name) in mats {
            let slot = &mut out.json["materials"][mat];
            if !slot["pbrMetallicRoughness"].is_object() {
                slot["pbrMetallicRoughness"] = json!({});
            }
            // 保留原 texCoord（指甲在 TEXCOORD_0 上，但别顺手改掉宿主的选择）。
            let tex_coord = slot["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"]
                .as_u64()
                .unwrap_or(0);
            slot["pbrMetallicRoughness"]["baseColorTexture"] = json!({
                "index": texture_index,
                "texCoord": tex_coord,
            });
            slot["extras"]["neohuman"]["nail_painted"] = json!(true);
            report.materials.push(mat);
            report.material_names.push(name);
        }
        report.textures.push(texture_index);
        report.images.push(image_index);
        report.source_images.push(image);
        report.patches += patches;
        report.pixels += pixels;
        report.texture_size = (width, height);

        report.notes.push(format!(
            "image {image}（{base_name}）派生为 {}：{} 片指甲、{pixels} 像素被重绘；\
             旧 image 的 bufferView 原样留在 BIN 里（未回收，产物多 {} KB）",
            new_image_name,
            patches,
            blob.len() / 1024
        ));
        report.notes.push(format!(
            "整张 {width}×{height} 图被重编码一次（JPEG 质量 {}）：局部改像素做不到不重编码，指纹会变",
            options.quality
        ));
    }

    if report.textures.is_empty() && report.notes.is_empty() {
        report
            .notes
            .push("没有任何指甲材质拿到可绘制的 UV 包围盒".into());
    }
    Ok((out, report))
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

    /// 一张纯色 tile，足以验证「像素有没有被改」。
    fn solid_tile(side: usize, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity(side * side * 4);
        for _ in 0..side * side {
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        out
    }

    fn material_param_index(file: &GlbFile, hint: &str) -> Option<usize> {
        file.array("materials")
            .iter()
            .position(|m| m["name"].as_str().unwrap_or_default().contains(hint))
    }

    fn material_image(file: &GlbFile, material: usize) -> Option<usize> {
        let tex = file.array("materials").get(material)?["pbrMetallicRoughness"]["baseColorTexture"]
            ["index"]
            .as_u64()? as usize;
        file.array("textures").get(tex)?["source"]
            .as_u64()
            .map(|s| s as usize)
    }

    /// 端到端：两张图各派生一张新图，两个指甲材质都切到新纹理。
    #[test]
    fn paint_derives_new_images_and_retargets_nail_materials() {
        let Some(file) = asset() else {
            return;
        };
        let side = nh_customize::nail_style::TILE_SIZE;
        let tile = solid_tile(side, [230, 120, 140]);
        let (out, report) =
            paint_nail_textures(&file, &tile, side as u32, &NailWriteOptions::default())
                .expect("回写");

        assert!(report.painted(), "应当真派生出新图：{:?}", report.notes);
        assert_eq!(
            out.len("images"),
            file.len("images") + 2,
            "手指甲 / 脚趾甲分属两张图集，应各派生一张"
        );
        assert_eq!(out.len("textures"), file.len("textures") + 2);
        assert_eq!(report.materials.len(), 2, "两个指甲材质都要切过去");
        assert_eq!(report.patches, 20, "手 10 片 + 脚 10 片");
        assert!(report.pixels > 0);

        for mat in &report.materials {
            let tex = out.json["materials"][*mat]["pbrMetallicRoughness"]["baseColorTexture"]
                ["index"]
                .as_u64()
                .expect("材质仍有 baseColorTexture");
            assert!(
                report.textures.contains(&(tex as usize)),
                "材质 {mat} 没切到派生纹理（tex={tex}）"
            );
            assert_eq!(
                out.json["materials"][*mat]["extras"]["neohuman"]["nail_painted"],
                json!(true)
            );
        }
        for image in &report.images {
            assert_eq!(out.json["images"][*image]["mimeType"], "image/jpeg");
        }
    }

    /// 派生图只在指甲包围盒内变化，皮肤其余区域必须保持原样（允许 JPEG 噪声）。
    #[test]
    fn painted_pixels_stay_inside_nail_uv_boxes() {
        let Some(file) = asset() else {
            return;
        };
        let side = nh_customize::nail_style::TILE_SIZE;
        let tile = solid_tile(side, [12, 240, 12]);
        let (out, report) =
            paint_nail_textures(&file, &tile, side as u32, &NailWriteOptions::default())
                .expect("回写");
        assert!(report.painted());

        let mat = material_param_index(&file, "lambert19").expect("手指甲材质");
        let patches = nail_patches(&file, mat).expect("包围盒");
        assert_eq!(patches.len(), 10, "手指甲应为 10 个独立块");

        // 手指甲与脚趾甲分属两张图集（image 4 / image 2），派生图按 image 升序排列；
        // 必须挑**手指甲那张**来比，否则等于拿脚的图去验手的包围盒。
        let arms_image = material_image(&file, mat).expect("手指甲材质的贴图");
        let slot = report
            .source_images
            .iter()
            .position(|i| *i == arms_image)
            .expect("手指甲图集应被派生");
        let source = report.source_images[slot];
        let painted_image = report.images[slot];
        let before = image::load_from_memory(&image_blob(&file, source).unwrap())
            .unwrap()
            .to_rgba8();
        let after = image::load_from_memory(&image_blob(&out, painted_image).unwrap())
            .unwrap()
            .to_rgba8();
        let (w, h) = (before.width() as usize, before.height() as usize);

        let inside = |x: usize, y: usize| {
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            patches
                .iter()
                .any(|p| u >= p.u0 && u <= p.u1 && v >= p.v0 && v <= p.v1)
        };
        // 判据用「强差异像素占比」而不是平均差：整张 4096² 图会被 JPEG 重编码一次，
        // 全图都带 ~4 级噪声，平均差被噪声淹没（实测指甲 5.2 vs 其它 3.7）。
        // 花纹改的是 200 级以上的跳变，噪声不会到那儿。
        let (mut inside_hit, mut inside_n) = (0usize, 0usize);
        let (mut outside_hit, mut outside_n) = (0usize, 0usize);
        // 全图 1600 万像素太慢，按步长采样。
        for y in (0..h).step_by(7) {
            for x in (0..w).step_by(7) {
                let a = before.get_pixel(x as u32, y as u32);
                let b = after.get_pixel(x as u32, y as u32);
                let diff = (0..3)
                    .map(|c| (a[c] as i32 - b[c] as i32).abs())
                    .max()
                    .unwrap_or(0);
                let strong = diff > 60;
                if inside(x, y) {
                    inside_n += 1;
                    inside_hit += strong as usize;
                } else {
                    outside_n += 1;
                    outside_hit += strong as usize;
                }
            }
        }
        assert!(inside_n > 0 && outside_n > 0);
        let inside_ratio = inside_hit as f64 / inside_n as f64;
        let outside_ratio = outside_hit as f64 / outside_n as f64;
        assert!(
            inside_ratio > 0.5,
            "指甲包围盒内强差异像素只占 {:.1}%，花纹没画进去",
            inside_ratio * 100.0
        );
        assert!(
            outside_ratio < 0.01,
            "包围盒外有 {:.2}% 像素被强改，说明刷到了指甲以外的皮肤",
            outside_ratio * 100.0
        );
    }

    /// 没有指甲材质时必须老实返回、不 panic、不产出新图。
    #[test]
    fn missing_nail_material_is_reported_untouched() {
        let Some(file) = asset() else {
            return;
        };
        let mut stripped = file.clone();
        for mat in stripped.json["materials"].as_array_mut().unwrap() {
            if let Some(name) = mat["name"].as_str().map(str::to_string) {
                mat["name"] = json!(name.replace("lambert19", "x").replace("lambert26", "y"));
            }
        }
        let side = nh_customize::nail_style::TILE_SIZE;
        let tile = solid_tile(side, [0, 0, 0]);
        let (out, report) =
            paint_nail_textures(&stripped, &tile, side as u32, &NailWriteOptions::default())
                .expect("不该报错");
        assert!(!report.painted());
        assert_eq!(out.len("images"), stripped.len("images"));
        assert!(report.notes.join(" ").contains("指甲材质"));
    }

    /// tile 尺寸与字节数不符必须报错：静默按 0 画等于悄悄不出花纹。
    #[test]
    fn tile_size_mismatch_is_rejected() {
        let Some(file) = asset() else {
            return;
        };
        let err = paint_nail_textures(&file, &[0u8; 16], 128, &NailWriteOptions::default())
            .expect_err("应当报错");
        assert!(err.to_string().contains("tile 尺寸不成立"), "实际：{err}");
    }
}
