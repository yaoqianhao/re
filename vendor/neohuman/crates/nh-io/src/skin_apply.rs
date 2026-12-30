//! 肤色贴图落地（`nh-skin/1`）：把面板上的肤色作用到「皮肤那些像素」上。
//!
//! # 两条通路，一个入口
//!
//! | `spec.bake` | 做法 | 宿主看到什么 |
//! | --- | --- | --- |
//! | `true`（默认） | 逐像素染色后**追加新贴图**，材质切过去、因子置白 | 任何查看器都是面板里的肤色 |
//! | `false` | 只把比值乘进 `baseColorFactor` | 认识 `nh-skin/1` 的宿主按因子算；通用查看器看到的仍是原肤色 |
//!
//! 默认烘焙的理由与眼球回写一致：Blender / UE 不读 `extras`，不烘就等于
//! "面板上是深肤色、别人打开还是原样"。而因子通路留给"我要保留自己染色的贴图"
//! 这种场合 —— 它不改像素，所以可以反复叠加。
//!
//! # 与 `skin_tone` 的关系（不是替代）
//!
//! `nh-material/1` 的 `skin_tone` 是**整张乘**的标量通路（一个因子染全身所有
//! 材质，含衣服）。本模块是**逐像素**通路：只有被判为皮肤的像素被染。
//! 两者可以同时存在，烘焙时会把现有因子一并乘进像素再置白，
//! 所以「先拖 `skin_tone` 再调肤色」不会丢掉前一步。
//!
//! # 为什么必须识别材质
//!
//! 一个身体资产有 5 张底色贴图（脸 / 躯干 / 腿 / 手臂 / 嘴），全是"皮肤材质"，
//! 但也有眼球、口腔、衣装片。把所有材质一律染 = 眼球变成肤色、白 T 变黄。
//! 识别用 [`nh_customize::skin_share`] 的加权命中率（同一套判据，
//! 视口与导出不会各判一套）。

use std::collections::HashMap;

use nh_core::{Error, Result};
use nh_customize::{shade_skin_srgb8, skin_share, SkinTint, MATERIAL_SKIN_SHARE, SKIN_SCHEMA};
use serde_json::{json, Value};

use crate::eye_bake::{image_blob, texture_source};
use crate::glb::GlbFile;
use crate::lash_write::{arr, push_blob_view};

/// 烘焙产物的贴图名。第二次烘焙靠它识别"这已经是我染过的图"。
pub const TINTED_IMAGE_NAME: &str = "nh_skin_tinted";

/// 识别时的像素抽样步长。
///
/// 4096² 的贴图逐像素统计是 1600 万次权重运算，导出会白白多花一秒；
/// 每 4 像素取一个（约 100 万样本）对 0.45 这个阈值已经足够稳
/// —— 实测该资产上抽样与全量的命中率差异小于 0.005。
const SAMPLE_STEP: usize = 4;

/// 识别出的一个皮肤材质。
#[derive(Clone, Debug, PartialEq)]
pub struct SkinMaterialTarget {
    pub material: usize,
    pub name: String,
    pub image: Option<usize>,
    /// 该贴图的加权皮肤命中率（0–1）。
    pub share: f32,
}

/// 一次肤色染色请求。
#[derive(Clone, Debug, PartialEq)]
pub struct SkinTintSpec {
    /// 目标肤色（面板上的 sRGB 8 位）。
    pub target_srgb: [u8; 3],
    /// 基准肤色（资产原始肤色，面板默认值）。
    ///
    /// 分母必须是"这份资产本来的肤色"而不是固定灰：同一档位换到不同资产上，
    /// 用固定灰做分母会染出深浅差一档的结果。
    pub base_srgb: [u8; 3],
    /// `true` = 烘进贴图（默认）；`false` = 只写 `baseColorFactor`。
    pub bake: bool,
    /// 显式指定的材质；空 = 按贴图像素自动识别。
    pub materials: Vec<usize>,
    /// 绝不染色的材质（眼球 / 睫毛这类有独立通路的槽）。
    pub exclude: Vec<usize>,
}

impl SkinTintSpec {
    /// 由目标 / 基色构造（烘焙通路的常用写法）。
    pub fn new(target_srgb: [u8; 3], base_srgb: [u8; 3]) -> Self {
        Self {
            target_srgb,
            base_srgb,
            bake: true,
            materials: Vec::new(),
            exclude: Vec::new(),
        }
    }

    pub fn tint(&self) -> SkinTint {
        SkinTint::new(self.target_srgb, self.base_srgb)
    }
}

/// 烘焙参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkinBakeOptions {
    /// JPEG 源的质量（PNG 源忽略）。默认 95：皮肤是低频大色块，95 已经看不出
    /// 有损痕迹，而质量 100 的体积是 95 的三倍。
    pub quality: u8,
}

impl Default for SkinBakeOptions {
    fn default() -> Self {
        Self { quality: 95 }
    }
}

/// 单个材质的落地记录。
#[derive(Clone, Debug, PartialEq)]
pub struct SkinMaterialWrite {
    pub material: usize,
    pub name: String,
    pub share: f32,
    pub factor_before: [f32; 3],
    pub factor_after: [f32; 3],
}

/// 一张烘出来的贴图。
#[derive(Clone, Debug, PartialEq)]
pub struct SkinBakedImage {
    pub source_image: usize,
    pub image: usize,
    pub texture: usize,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub format: &'static str,
    /// 颜色真的变了的像素数（判"到底有没有染上"用这个，不要用尺寸）。
    pub changed: u32,
}

/// 一次肤色落地的报告（进 `extras` 与命令行回执）。
#[derive(Clone, Debug, Default)]
pub struct SkinApplyReport {
    pub baked: bool,
    pub tint: SkinTint,
    pub materials: Vec<SkinMaterialWrite>,
    pub images: Vec<SkinBakedImage>,
    /// 被判为"不像皮肤"而跳过的材质，带命中率（排查"为什么这件衣服也被染了"用）。
    pub skipped: Vec<String>,
}

impl SkinApplyReport {
    pub fn is_empty(&self) -> bool {
        self.materials.is_empty()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": SKIN_SCHEMA,
            "baked": self.baked,
            "ratio": [
                round6(self.tint.ratio[0]),
                round6(self.tint.ratio[1]),
                round6(self.tint.ratio[2]),
            ],
            "blend": "multiply",
            "materials": self
                .materials
                .iter()
                .map(|w| {
                    json!({
                        "material": w.material,
                        "name": w.name,
                        "share": round6(w.share),
                        "factor_before": [round6(w.factor_before[0]), round6(w.factor_before[1]), round6(w.factor_before[2])],
                        "factor_after": [round6(w.factor_after[0]), round6(w.factor_after[1]), round6(w.factor_after[2])],
                    })
                })
                .collect::<Vec<_>>(),
            "images": self
                .images
                .iter()
                .map(|b| {
                    json!({
                        "source_image": b.source_image,
                        "image": b.image,
                        "texture": b.texture,
                        "size": [b.width, b.height],
                        "bytes": b.bytes,
                        "format": b.format,
                        "changed_pixels": b.changed,
                    })
                })
                .collect::<Vec<_>>(),
            "skipped": &self.skipped,
            "note": "baked=true 时颜色已进像素、factor 置白；baked=false 时宿主须把 ratio 乘在 baseColorTexture 上",
        })
    }

    /// 一行回执。
    pub fn summary(&self) -> String {
        if self.materials.is_empty() {
            return "肤色：没有材质被判为皮肤，未改动".to_string();
        }
        if self.baked {
            let changed: u64 = self.images.iter().map(|b| u64::from(b.changed)).sum();
            format!(
                "肤色：烘进 {} 张贴图（改 {} px），{} 个材质换图，因子置白",
                self.images.len(),
                changed,
                self.materials.len()
            )
        } else {
            format!(
                "肤色：写入 {} 个材质的 baseColorFactor（比值 {:.2}/{:.2}/{:.2}）",
                self.materials.len(),
                self.tint.ratio[0],
                self.tint.ratio[1],
                self.tint.ratio[2]
            )
        }
    }
}

fn round6(v: f32) -> f64 {
    (f64::from(v) * 1_000_000.0).round() / 1_000_000.0
}

fn base_texture(json: &Value, material: usize) -> Option<usize> {
    json["materials"]
        .get(material)?
        .get("pbrMetallicRoughness")?
        .get("baseColorTexture")?
        .get("index")?
        .as_u64()
        .map(|v| v as usize)
}

fn base_factor(json: &Value, material: usize) -> [f32; 4] {
    let raw = json["materials"]
        .get(material)
        .and_then(|m| m.get("pbrMetallicRoughness"))
        .and_then(|p| p.get("baseColorFactor"))
        .and_then(|v| v.as_array());
    match raw {
        Some(items) if items.len() >= 4 => [
            items[0].as_f64().unwrap_or(1.0) as f32,
            items[1].as_f64().unwrap_or(1.0) as f32,
            items[2].as_f64().unwrap_or(1.0) as f32,
            items[3].as_f64().unwrap_or(1.0) as f32,
        ],
        _ => [1.0, 1.0, 1.0, 1.0],
    }
}

/// 一张贴图的加权皮肤命中率。解码失败返回 `None`（当作不识别，不是报错：
/// 某张 ktx2 / webp 解不出来不该让整个导出失败）。
fn image_share(json: &Value, bin: &[u8], image: usize) -> Option<f32> {
    let blob = image_blob(json, bin, image).ok()?;
    let img = image::load_from_memory(&blob).ok()?.to_rgba8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let raw = img.as_raw();
    let mut samples: Vec<[u8; 3]> =
        Vec::with_capacity((w / SAMPLE_STEP + 1) * (h / SAMPLE_STEP + 1));
    for y in (0..h).step_by(SAMPLE_STEP) {
        for x in (0..w).step_by(SAMPLE_STEP) {
            let i = (y * w + x) * 4;
            // 全透明像素不投票：UV 岛外的空白区常常是纯色填充（黑或白），
            // 计进去会把一张纯皮肤贴图的命中率稀释到阈值以下。
            if raw[i + 3] < 8 {
                continue;
            }
            samples.push([raw[i], raw[i + 1], raw[i + 2]]);
        }
    }
    Some(skin_share(samples))
}

/// 识别哪些材质是皮肤（按贴图像素）。
///
/// `exclude` 里的材质（眼球槽等）不参与识别：眼贴图里有一段虹膜的暖色，
/// 命中率能达到 0.35，"差一点就过阈值"的场合不该由它决定结果。
pub fn classify_skin_materials(
    json: &Value,
    bin: &[u8],
    exclude: &[usize],
) -> Result<Vec<SkinMaterialTarget>> {
    let count = json["materials"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut cache: HashMap<usize, f32> = HashMap::new();
    let mut out = Vec::new();
    for material in 0..count {
        if exclude.contains(&material) {
            continue;
        }
        let Some(texture) = base_texture(json, material) else {
            continue;
        };
        let Some(image) = texture_source(json, texture) else {
            continue;
        };
        let share = *cache
            .entry(image)
            .or_insert_with(|| image_share(json, bin, image).unwrap_or(0.0));
        if share < MATERIAL_SKIN_SHARE {
            continue;
        }
        let name = json["materials"][material]
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        out.push(SkinMaterialTarget {
            material,
            name,
            image: Some(image),
            share,
        });
    }
    Ok(out)
}

/// 把肤色落到 GLB 上（按 `spec.bake` 选通路），返回新文件与报告。
///
/// 原文件不动：GLB 是不可变语义，写盘由调用方决定。
pub fn apply_skin_tint(
    file: &GlbFile,
    spec: &SkinTintSpec,
    options: &SkinBakeOptions,
) -> Result<(GlbFile, SkinApplyReport)> {
    let tint = spec.tint();
    let mut json = file.json.clone();
    let mut bin = file.bin.clone();
    let mut report = SkinApplyReport {
        baked: spec.bake,
        tint,
        ..SkinApplyReport::default()
    };

    // 1) 定材质：显式列表优先，否则按像素识别。
    let classified = classify_skin_materials(&json, &bin, &spec.exclude)?;
    let targets: Vec<SkinMaterialTarget> = if spec.materials.is_empty() {
        classified.clone()
    } else {
        let by_material: HashMap<usize, &SkinMaterialTarget> =
            classified.iter().map(|t| (t.material, t)).collect();
        spec.materials
            .iter()
            .filter(|m| !spec.exclude.contains(m))
            .map(|m| {
                by_material
                    .get(m)
                    .map(|t| (*t).clone())
                    .unwrap_or(SkinMaterialTarget {
                        material: *m,
                        name: json["materials"][*m]
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        image: base_texture(&json, *m).and_then(|t| texture_source(&json, t)),
                        share: 1.0,
                    })
            })
            .collect()
    };
    if targets.is_empty() {
        return Err(Error::Gltf(
            "肤色：没有任何材质被判为皮肤（贴图命中率都低于阈值），没有可染的材质".to_string(),
        ));
    }

    if !spec.bake {
        // 因子通路：只乘 factor，一个像素都不改。
        for target in &targets {
            let before = base_factor(&json, target.material);
            let after = [
                (before[0] * tint.ratio[0]).clamp(0.0, 8.0),
                (before[1] * tint.ratio[1]).clamp(0.0, 8.0),
                (before[2] * tint.ratio[2]).clamp(0.0, 8.0),
            ];
            json["materials"][target.material]["pbrMetallicRoughness"]["baseColorFactor"] =
                json!([after[0], after[1], after[2], before[3]]);
            write_extras(&mut json, target.material, &report, None);
            report.materials.push(SkinMaterialWrite {
                material: target.material,
                name: target.name.clone(),
                share: target.share,
                factor_before: [before[0], before[1], before[2]],
                factor_after: after,
            });
        }
        report.skipped = skipped_notes(&json, &classified, &targets);
        return Ok((
            GlbFile {
                json,
                bin,
                version: file.version,
            },
            report,
        ));
    }

    // 2) 烘焙通路：按（源图, 现有因子）分组，每组烘一张。
    //
    // 为什么要带因子分组：同一张躯干贴图可能被两个材质共享，而其中一个带
    // `skin_tone` 写下的因子。因子不同就不能共用同一张烘出来的图，
    // 否则要么丢掉因子、要么给没有因子的材质凭空加上。
    struct Group {
        source_image: usize,
        source_texture: usize,
        factor: [f32; 3],
        materials: Vec<usize>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for target in &targets {
        let Some(texture) = base_texture(&json, target.material) else {
            continue;
        };
        let Some(source_image) = texture_source(&json, texture) else {
            continue;
        };
        let factor = base_factor(&json, target.material);
        let key = [factor[0], factor[1], factor[2]].map(|v| (v * 1000.0).round() as i64);
        match groups.iter_mut().find(|g| {
            g.source_image == source_image
                && [g.factor[0], g.factor[1], g.factor[2]].map(|v| (v * 1000.0).round() as i64)
                    == key
        }) {
            Some(group) => group.materials.push(target.material),
            None => groups.push(Group {
                source_image,
                source_texture: texture,
                factor: [factor[0], factor[1], factor[2]],
                materials: vec![target.material],
            }),
        }
    }

    for group in &groups {
        if json["images"][group.source_image]
            .get("name")
            .and_then(|v| v.as_str())
            == Some(TINTED_IMAGE_NAME)
        {
            return Err(Error::Gltf(format!(
                "肤色烘焙：image {} 已经是烘焙产物（{TINTED_IMAGE_NAME}），再烘一次会把染色叠第二遍；\
                 请从原始资产导出",
                group.source_image
            )));
        }
        let blob = image_blob(&json, &bin, group.source_image)?;
        let decoded = image::load_from_memory(&blob).map_err(|e| {
            Error::Gltf(format!(
                "肤色烘焙：贴图解码失败（image {}，{} 字节）：{e}",
                group.source_image,
                blob.len()
            ))
        })?;
        let (width, height) = (decoded.width(), decoded.height());
        let mime = json["images"][group.source_image]
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("image/png")
            .to_string();
        // 通道数跟源图走，不统一补 alpha：给 RGB 源补一层全 255 的 alpha 会让
        // 体积涨三分之一，而 `alphaMode` 缺省（OPAQUE）的材质根本用不到它。
        let has_alpha = decoded.color().has_alpha();
        let raw_pixels: Vec<u8> = if has_alpha {
            decoded.to_rgba8().into_raw()
        } else {
            decoded.to_rgb8().into_raw()
        };

        // 现有因子折进比值：因子本来就是线性的逐通道乘法，可以与本模块的比值合并，
        // 合并之后因子必须置白，否则同一份颜色会被乘两次。
        let combined = SkinTint {
            ratio: [
                (tint.ratio[0] * group.factor[0]).clamp(0.0, 8.0),
                (tint.ratio[1] * group.factor[1]).clamp(0.0, 8.0),
                (tint.ratio[2] * group.factor[2]).clamp(0.0, 8.0),
            ],
        };
        let (pixels, changed) = paint_skin_pixels(&raw_pixels, combined, has_alpha);
        let bytes = encode_image(&pixels, width, height, has_alpha, &mime, options)?;
        let view = push_blob_view(&mut json, &mut bin, &bytes);
        let image = arr(&mut json, "images").len();
        arr(&mut json, "images").push(json!({
            "name": TINTED_IMAGE_NAME,
            "mimeType": mime,
            "bufferView": view,
            "extras": {
                "generator": "neohuman::nh-io skin_apply",
                "source_image": group.source_image,
                "ratio": [round6(combined.ratio[0]), round6(combined.ratio[1]), round6(combined.ratio[2])],
            },
        }));
        // sampler 跟着旧纹理走（wrap / filter 是资产作者的设定）。
        let sampler = json["textures"][group.source_texture]
            .get("sampler")
            .cloned();
        let texture = arr(&mut json, "textures").len();
        let mut entry = json!({ "source": image });
        if let Some(sampler) = sampler {
            entry["sampler"] = sampler;
        }
        arr(&mut json, "textures").push(entry);

        for material in &group.materials {
            json["materials"][*material]["pbrMetallicRoughness"]["baseColorTexture"]["index"] =
                json!(texture);
            json["materials"][*material]["pbrMetallicRoughness"]["baseColorFactor"] =
                json!([1.0, 1.0, 1.0, base_factor(&json, *material)[3]]);
        }
        let format: &'static str = if mime.contains("jpeg") || mime.contains("jpg") {
            "jpeg"
        } else {
            "png"
        };
        report.images.push(SkinBakedImage {
            source_image: group.source_image,
            image,
            texture,
            width,
            height,
            bytes: bytes.len(),
            format,
            changed,
        });
        for material in &group.materials {
            let before = base_factor(&json, *material);
            let share = targets
                .iter()
                .find(|t| t.material == *material)
                .map(|t| t.share)
                .unwrap_or(1.0);
            let name = json["materials"][*material]
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            report.materials.push(SkinMaterialWrite {
                material: *material,
                name,
                share,
                factor_before: group.factor,
                factor_after: [before[0], before[1], before[2]],
            });
        }
    }

    if report.materials.is_empty() {
        return Err(Error::Gltf(
            "肤色烘焙：被判为皮肤的材质都没有 baseColorTexture，没有可染的像素".to_string(),
        ));
    }
    report.materials.sort_by_key(|m| m.material);
    for write in &report.materials {
        let baked = report
            .images
            .iter()
            .find(|b| {
                json["materials"][write.material]["pbrMetallicRoughness"]["baseColorTexture"]
                    ["index"]
                    .as_u64()
                    .map(|v| v as usize)
                    == Some(b.texture)
            })
            .cloned();
        write_extras(&mut json, write.material, &report, baked);
    }
    report.skipped = skipped_notes(&json, &classified, &targets);
    Ok((
        GlbFile {
            json,
            bin,
            version: file.version,
        },
        report,
    ))
}

fn write_extras(
    json: &mut Value,
    material: usize,
    report: &SkinApplyReport,
    baked: Option<SkinBakedImage>,
) {
    let mut entry = report.tint.to_json();
    entry["baked"] = json!(baked.is_some());
    if let Some(image) = &baked {
        entry["image"] = json!(image.image);
        entry["texture"] = json!(image.texture);
        entry["source_image"] = json!(image.source_image);
        entry["changed_pixels"] = json!(image.changed);
    }
    json["materials"][material]["extras"]["neohuman"]["material"]["skin"] = entry;
}

fn skipped_notes(
    json: &Value,
    classified: &[SkinMaterialTarget],
    targets: &[SkinMaterialTarget],
) -> Vec<String> {
    let picked: Vec<usize> = targets.iter().map(|t| t.material).collect();
    let count = json["materials"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut notes = Vec::new();
    for material in 0..count {
        if picked.contains(&material) {
            continue;
        }
        let name = json["materials"][material]
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if classified.iter().any(|t| t.material == material) {
            notes.push(format!("材质 {material}（{name}）被判为皮肤但未被选中"));
        } else if base_texture(json, material).is_some() {
            notes.push(format!("材质 {material}（{name}）不像皮肤，未染色"));
        }
    }
    notes
}

/// 逐像素染色。返回新像素与"变了多少像素"。
///
/// 通道数按源图保持：RGBA 源保留 alpha（`alphaMode: MASK` 的洞口裁剪依赖它），
/// RGB 源不凭空多出 alpha 通道 —— 多出来的 255 会让某些宿主把材质当半透明处理。
fn paint_skin_pixels(src: &[u8], tint: SkinTint, has_alpha: bool) -> (Vec<u8>, u32) {
    let channels = if has_alpha { 4 } else { 3 };
    let count = src.len() / channels;
    let mut out = Vec::with_capacity(src.len());
    let mut changed = 0u32;
    for i in 0..count {
        let base = i * channels;
        let px = [src[base], src[base + 1], src[base + 2]];
        let tinted = shade_skin_srgb8(px, tint);
        if tinted != px {
            changed += 1;
        }
        out.extend_from_slice(&tinted);
        if has_alpha {
            out.push(src[base + 3]);
        }
    }
    (out, changed)
}

/// 按源格式编码（PNG 原样写 PNG，JPEG 用 `quality` 重压）。
///
/// 不统一转 PNG：4096² 的皮肤贴图存 PNG 会从 1.2 MB 涨到 20 MB 以上，
/// 而皮肤是低频大色块，JPEG 95 看不出来 —— 这是"体积换无损"里没必要的那一半。
fn encode_image(
    pixels: &[u8],
    width: u32,
    height: u32,
    has_alpha: bool,
    mime: &str,
    options: &SkinBakeOptions,
) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let jpeg = mime.contains("jpeg") || mime.contains("jpg");
    if jpeg {
        let stripped: Vec<u8> = if has_alpha {
            pixels
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect()
        } else {
            pixels.to_vec()
        };
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut buf,
            options.quality.clamp(1, 100),
        );
        encoder
            .encode(&stripped, width, height, image::ExtendedColorType::Rgb8)
            .map_err(|e| Error::Gltf(format!("肤色烘焙：JPEG 编码失败：{e}")))?;
    } else {
        use image::ImageEncoder;
        let color = if has_alpha {
            image::ExtendedColorType::Rgba8
        } else {
            image::ExtendedColorType::Rgb8
        };
        image::codecs::png::PngEncoder::new(&mut buf)
            .write_image(pixels, width, height, color)
            .map_err(|e| Error::Gltf(format!("肤色烘焙：PNG 编码失败：{e}")))?;
    }
    Ok(buf)
}

#[cfg(test)]
#[path = "skin_apply_tests.rs"]
mod skin_apply_tests;
