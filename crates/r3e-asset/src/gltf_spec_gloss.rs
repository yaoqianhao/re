//! `KHR_materials_pbrSpecularGlossiness` 导入期转换（B2）。
//!
//! 这个扩展已被 Khronos 归档（由 `KHR_materials_specular` 接替），但
//! `SpecGlossVsMetalRough` 把它写进了 `extensionsRequired` —— 不认就等于加载失败。
//! 本仓只有一套 metal-rough 管线，与其再养一套 specular-glossiness 光照，不如
//! 在导入期按规范附录转成 metal-rough。
//!
//! 三条转换式（规范原文，线性空间）：
//!
//! - `cdiff = diffuse.rgb * (1 - max(specular.r, specular.g, specular.b))`
//! - `metallic = clamp((max(specular) - 0.04) / (1 - 0.04), 0, 1)`，其中 0.04 是
//!   介电体的 F0 基准（`dielectricSpecular`）。**这一步不能省**：只知道扣 diffuse
//!   会把 `specular = 1`（纯金属）的材质转成纯黑 —— 它的 diffuse 本来就是 0，
//!   扣完还是 0，光全丢了；
//! - `baseColor = cdiff + specular * metallic`（金属那部分靠 baseColor 承载 F0）
//! - `roughness = clamp(1 - glossiness, 0.04, 1.0)`（`alpha = (1-glossiness)^2` 与
//!   `alpha = roughness^2` 同构，两边取平方前的量；0.04 下限与 Khronos 示例一致）
//!
//! 贴图必须合成：`diffuseTexture` 与 `specularGlossinessTexture` 是两张独立的图，
//! 而 metal-rough 要的是「RGB=cdiff / A=alpha」的 baseColor 图与
//! 「G=粗糙度 / B=金属度」的合并图。合成结果直接塞进 [`TextureInfo::image`]，
//! 渲染侧照旧走 `MeshProvider::texture` 取图，**取图路径一行不改**。
//!
//! 为什么不把两张原图多绑到 shader 里算：那等于原生实现 specular-glossiness 光照
//! （`glTF-Sample-Renderer` 就是这么干的），要多一个槽位、一条变体、一段 BRDF，
//! 而全样本只有 1 个模型用这个废弃扩展 —— 不划算。
//!
//! 未做（样本无此组合）：`diffuseTexture` 缺 A 通道时的 alphaMode 推断、
//! 以及把 `specular` 偏离 0.04 的权重转成 `KHR_materials_specular`。

use std::path::Path;
use std::sync::Arc;

use gltf::Document;
use r3e_core::mesh::TextureImage;

use crate::{MaterialInfo, TextureInfo};

/// 合成贴图的 `element_id` 哨兵：真贴图用它所属的 image 下标（来自 glTF），
/// 合成图没有 image，用一个不可能撞上的高位数区分开。它只是元数据，
/// 去重靠的是 `import_materials` 里的 `decoded: HashMap<image_index, tex_index>`。
const SYNTHETIC_ELEMENT_ID: u32 = u32::MAX;

/// 介电体的正入射反射率基准（`dielectricSpecular`）。低于它的 specular 视为纯介电，
/// 高于它的部分按线性映射成金属度 —— 与 Khronos 的 `convert-between-workflows`
/// 示例、`gltf-pipeline` 的 `convertToMetalRough` 同一口径。
const DIELECTRIC_SPECULAR: f32 = 0.04;

/// 若材质带 `KHR_materials_pbrSpecularGlossiness`，把 `info` 就地改写成等价的
/// metal-rough，并在需要时把合成贴图追加进 `textures`。返回是否发生了转换。
pub(super) fn apply(
    info: &mut MaterialInfo,
    material: &gltf::Material<'_>,
    document: &Document,
    textures: &mut Vec<TextureInfo>,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> bool {
    let Some(sg) = material.extension_value("KHR_materials_pbrSpecularGlossiness") else {
        return false;
    };

    let diffuse_factor = array_n(sg.get("diffuseFactor"), 4).unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let specular_n = array_n(sg.get("specularFactor"), 3).unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let specular_factor = [specular_n[0], specular_n[1], specular_n[2]];
    let glossiness_factor = sg
        .get("glossinessFactor")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);

    // 强度（specular）取三分量最大值，再映射成金属度：
    // specular-glossiness 没有「金属度」这个标量，金属只能靠「specular 高、
    // diffuse 低」间接表达，转过来就是「高出介电基准 0.04 的部分」。
    let spec_max = specular_factor
        .iter()
        .fold(0.0_f32, |m, v| m.max(v.clamp(0.0, 1.0)));
    let metallic = metallic_of(spec_max);

    let diffuse_tex = texture_index(sg, "diffuseTexture");
    let sg_tex = texture_index(sg, "specularGlossinessTexture");

    // `cdiff + specular * metallic`：介电部分是「扣掉镜面权重后的漫反射」，
    // 金属部分是 specular 自己（metal-rough 里金属的 baseColor 就是 F0）。
    let take = 1.0 - spec_max;
    info.base_color = [
        diffuse_factor[0].clamp(0.0, 1.0) * take + specular_factor[0].clamp(0.0, 1.0) * metallic,
        diffuse_factor[1].clamp(0.0, 1.0) * take + specular_factor[1].clamp(0.0, 1.0) * metallic,
        diffuse_factor[2].clamp(0.0, 1.0) * take + specular_factor[2].clamp(0.0, 1.0) * metallic,
        diffuse_factor[3],
    ];
    info.metallic = metallic;
    info.roughness = roughness_of(glossiness_factor);

    match (diffuse_tex, sg_tex) {
        // 两张图都没有：标量已经算完。
        (None, None) => true,

        // 只有 diffuse：直接复用，`(1 - max3)` 那份权重已经在 `base_color` 里。
        (Some(d), None) => {
            info.base_color_texture =
                register(document, textures, d, buffers, base_dir).or(info.base_color_texture);
            true
        }

        // 有 specularGlossiness（可能同时有 diffuse）：必须合成。
        (d, Some(s)) => {
            let diffuse_img = d.and_then(|i| load(document, textures, i, buffers, base_dir));
            let sg_img = load(document, textures, s, buffers, base_dir);
            let Some(sg_img) = sg_img else {
                // SG 图读不到就没法还原粗糙度，退回标量（至少 metallic/roughness 对）。
                return true;
            };
            let Some((base_img, mr_img)) = synthesize(
                diffuse_img.as_deref(),
                &sg_img,
                diffuse_factor,
                specular_factor,
                glossiness_factor,
            ) else {
                return true;
            };
            // 贴图已经把 factor 烘进去了，标量统一回到 `1.0`（glTF 规定
            // `metallic = factor * tex.b`、`roughness = factor * tex.g`），
            // 否则会乘两次。alpha 仍按 `diffuseFactor.a` 走，它没进贴图。
            info.base_color = [1.0, 1.0, 1.0, diffuse_factor[3]];
            info.metallic = 1.0;
            info.roughness = 1.0;
            info.base_color_texture = Some(push_synthetic(
                textures,
                "baseColor",
                base_img,
                "synthesized",
            ));
            info.roughness_texture = Some(push_synthetic(
                textures,
                "metallicRoughness",
                mr_img,
                "synthesized",
            ));
            // 粗糙度在合并图的 G 通道（glTF 约定），渲染层据此选通道。
            info.roughness_is_packed = true;
            true
        }
    }
}

/// 取扩展里某个 textureInfo 的 `index`（不注册）。
fn texture_index(sg: &serde_json::Value, key: &str) -> Option<usize> {
    sg.get(key)?.get("index")?.as_u64().map(|v| v as usize)
}

/// 解析并登记一张源贴图（复用 `gltf_material::register_texture` 的解码去重）。
fn register(
    document: &Document,
    textures: &mut Vec<TextureInfo>,
    idx: usize,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<u32> {
    let texture = document.textures().nth(idx)?;
    super::gltf_material::register_texture_for_spec_gloss(textures, texture, buffers, base_dir)
}

/// 取一张已登记贴图的像素（合成用）。
fn load(
    document: &Document,
    textures: &mut Vec<TextureInfo>,
    idx: usize,
    buffers: &[Vec<u8>],
    base_dir: &Path,
) -> Option<Arc<TextureImage>> {
    let tex_index = register(document, textures, idx, buffers, base_dir)?;
    textures
        .get(tex_index as usize)
        .and_then(|t| t.image.as_ref())
        .cloned()
}

/// 逐像素合成 baseColor 与 metallicRoughness 两张贴图。
///
/// - `baseColor.rgb = linear_to_srgb( linear(diffuse.rgb) * (1 - max3(lin_s)) + lin_s * metallic )`
/// - `baseColor.a   = diffuse.a`（alpha 是线性量，不参与编解码）
/// - `mr.g = 255 * roughness`、`mr.b = 255 * metallic`
///
/// 尺寸不一致时按目标像素中心映射到源图（最近邻）。样本里两张图同尺寸，
/// 但 glTF 不保证这一点，硬假设会读到越界。
fn synthesize(
    diffuse: Option<&TextureImage>,
    sg: &TextureImage,
    diffuse_factor: [f32; 4],
    specular_factor: [f32; 3],
    glossiness_factor: f32,
) -> Option<(TextureImage, TextureImage)> {
    let (w, h) = match diffuse {
        Some(d) if d.is_valid() => (d.width, d.height),
        _ => (sg.width, sg.height),
    };
    if w == 0 || h == 0 || !sg.is_valid() {
        return None;
    }
    let mut base = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut mr = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let s = texel(sg, x, y, w, h);
            let lin_s = [
                srgb_to_linear(s[0] as f32 / 255.0) * specular_factor[0].clamp(0.0, 1.0),
                srgb_to_linear(s[1] as f32 / 255.0) * specular_factor[1].clamp(0.0, 1.0),
                srgb_to_linear(s[2] as f32 / 255.0) * specular_factor[2].clamp(0.0, 1.0),
            ];
            let spec_max = lin_s[0].max(lin_s[1]).max(lin_s[2]);
            let metallic = metallic_of(spec_max);
            let take = 1.0 - spec_max;
            let (d, alpha) = match diffuse {
                Some(img) if img.is_valid() => {
                    let d = texel(img, x, y, w, h);
                    (d, d[3])
                }
                // 没 diffuse 图：漫反射视为纯白（规范里缺省 factor 就是 1）。
                _ => ([255u8, 255, 255, 255], 255u8),
            };
            let i = ((y as usize) * (w as usize) + x as usize) * 4;
            for c in 0..3 {
                let lin = srgb_to_linear(d[c] as f32 / 255.0) * diffuse_factor[c].clamp(0.0, 1.0);
                // 介电部分让位给镜面（`take`），金属部分由 specular 自己顶上。
                let mixed = lin * take + lin_s[c] * metallic;
                base[i + c] = to_u8(linear_to_srgb(mixed.clamp(0.0, 1.0)));
            }
            base[i + 3] = alpha;
            // 粗糙度在 G、金属度在 B（glTF metallicRoughness 约定）；R 与 A 无定义。
            let gloss = (s[3] as f32 / 255.0) * glossiness_factor;
            mr[i + 1] = to_u8(roughness_of(gloss));
            mr[i + 2] = to_u8(metallic);
            mr[i] = 255;
            mr[i + 3] = 255;
        }
    }
    Some((TextureImage::new(w, h, base), TextureImage::new(w, h, mr)))
}

/// 按目标分辨率把 `(x, y)` 映射回源图的最近邻像素。
fn texel(img: &TextureImage, x: u32, y: u32, w: u32, h: u32) -> [u8; 4] {
    let sx = ((x as u64 * img.width as u64) / w as u64).min(img.width as u64 - 1) as usize;
    let sy = ((y as u64 * img.height as u64) / h as u64).min(img.height as u64 - 1) as usize;
    let i = (sy * img.width as usize + sx) * 4;
    [
        img.rgba[i],
        img.rgba[i + 1],
        img.rgba[i + 2],
        img.rgba[i + 3],
    ]
}

/// 把合成图登记进 `textures` 表（渲染侧照旧按 `(asset, index)` 取）。
fn push_synthetic(
    textures: &mut Vec<TextureInfo>,
    slot: &str,
    image: TextureImage,
    tag: &str,
) -> u32 {
    let index = textures.len() as u32;
    textures.push(TextureInfo {
        index,
        element_id: SYNTHETIC_ELEMENT_ID,
        slot: slot.to_string(),
        filename: format!("<{tag} {slot}>"),
        relative_filename: String::new(),
        absolute_filename: String::new(),
        embedded: true,
        content_bytes: 0,
        has_file: false,
        uv_set: "UV0".to_string(),
        image: Some(Arc::new(image)),
        // 合成图（spec/gloss → metal/rough）没有容器字节可直传。
        ktx2: None,
    });
    index
}

/// `max3(specular)` → 金属度。`0.04` 以下算纯介电，以上线性映射到 0..1。
fn metallic_of(spec_max: f32) -> f32 {
    if spec_max <= DIELECTRIC_SPECULAR {
        return 0.0;
    }
    ((spec_max - DIELECTRIC_SPECULAR) / (1.0 - DIELECTRIC_SPECULAR)).clamp(0.0, 1.0)
}

/// `glossiness` → `roughness`。0.04 下限与 Khronos 示例的
/// `clamp(1.0 - glossinessFactor, 0.04, 1.0)` 一致 —— 完全光滑的镜面在
/// metal-rough 里也没有无损表达，留一点粗糙度避免数值上退化。
fn roughness_of(glossiness: f32) -> f32 {
    (1.0 - glossiness.clamp(0.0, 1.0)).clamp(0.04, 1.0)
}

/// 读 JSON 里的定长浮点数组（长度不足返回 `None`，交给缺省值兜底）。
fn array_n(value: Option<&serde_json::Value>, n: usize) -> Option<[f32; 4]> {
    let arr = value?.as_array()?;
    if arr.len() < n {
        return None;
    }
    let mut out = [0.0_f32; 4];
    for i in 0..n {
        out[i] = arr[i].as_f64()? as f32;
    }
    Some(out)
}

fn to_u8(v: f32) -> u8 {
    (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// sRGB 传输函数的解码端（与 `r3e-core/src/mesh.rs` 的 mip 生成同式）。
fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}
