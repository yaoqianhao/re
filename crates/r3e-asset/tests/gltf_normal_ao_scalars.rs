//! 两个曾被静默忽略的 glTF 标量包装器属性：`normalTexture.scale` 与
//! `occlusionTexture.strength`。
//!
//! 这两个字段一直没读过，表现是「字段写了但画面不动」——不会报错、不会崩，
//! 只是 19 个模型的法线强度错了、3 个模型的遮蔽强度错了（`CarConcept` 的
//! 6 个材质写 `strength = 0`，规范语义是「完全不遮蔽」，我们却按全强度压暗）。
//!
//! 本文件锁四件事：
//! 1. 两个字段都从 glTF 落进 `MaterialInfo`，且一路传到渲染层直吃的 `MaterialData`；
//! 2. 没写这两个字段时取规范缺省 **1.0**（不是 0.0）；
//! 3. `occlusionStrength = 0` **原样保留** —— 它是合法值，不能被「未声明」归一吞掉；
//! 4. 没挂 `normalTexture` 时资产层是 `None`（装配成 1.0），语义可区分。

use std::path::{Path, PathBuf};

use r3e_asset::{import_glb, AssetLibrary};
use r3e_core::mesh::MeshProvider;

fn push_bytes(bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    (offset, bytes.len())
}

fn push_f32(bin: &mut Vec<u8>, values: &[f32]) -> (usize, usize) {
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    push_bytes(bin, &bytes)
}

fn png_bytes() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 120, 60, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("编码 PNG 失败");
    out.into_inner()
}

/// 两个可选标量：`None` 表示该字段整体不写（走规范缺省）。
///
/// `Default` 直接 derive：三项的零值（`None` / `None` / `false`）正好就是
/// 「什么都不写、正常挂图」，手写一遍只会多一段和 derive 逐字相同的东西。
#[derive(Clone, Copy, Default)]
struct Scalars {
    normal_scale: Option<f32>,
    ao_strength: Option<f32>,
    /// 完全不写 `normalTexture` 键（用来区分「没挂图」与「挂了但没写 scale」）。
    omit_normal: bool,
}

/// 拼一个单三角形 + 四张贴图的 `.glb`，包装器属性按 `s` 决定写不写。
fn write_glb(dir: &Path, name: &str, s: Scalars) -> PathBuf {
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0]; 3];
    let uvs: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let indices: [u16; 3] = [0, 1, 2];

    let mut bin: Vec<u8> = Vec::new();
    let pos: Vec<f32> = positions.iter().flatten().copied().collect();
    let nor: Vec<f32> = normals.iter().flatten().copied().collect();
    let uv: Vec<f32> = uvs.iter().flatten().copied().collect();
    let (pos_off, pos_len) = push_f32(&mut bin, &pos);
    let (nor_off, nor_len) = push_f32(&mut bin, &nor);
    let (uv_off, uv_len) = push_f32(&mut bin, &uv);
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (idx_off, idx_len) = push_bytes(&mut bin, &idx_bytes);

    let png = png_bytes();
    let mut views: Vec<(usize, usize)> = Vec::new();
    for _ in 0..4 {
        views.push(push_bytes(&mut bin, &png));
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let bin_len = bin.len();

    // 包装器属性：只有 Some 时才追加对应键，`None` 时该材质**不出现**该字段。
    let normal_entry = if s.omit_normal {
        String::new()
    } else {
        match s.normal_scale {
            Some(v) => format!("\"normalTexture\": {{ \"index\": 2, \"scale\": {v} }},"),
            None => String::from("\"normalTexture\": { \"index\": 2 },"),
        }
    };
    let occl_ext = match s.ao_strength {
        Some(v) => format!(", \"strength\": {v}"),
        None => String::new(),
    };
    let views_json = views
        .iter()
        .enumerate()
        .map(|(i, (off, len))| {
            let _ = i;
            format!("{{ \"buffer\": 0, \"byteOffset\": {off}, \"byteLength\": {len} }}")
        })
        .collect::<Vec<_>>()
        .join(",\n    ");

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-test" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "name": "Tri", "mesh": 0 }}],
  "meshes": [
    {{
      "name": "Tri",
      "primitives": [
        {{
          "attributes": {{ "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }},
          "indices": 3,
          "material": 0
        }}
      ]
    }}
  ],
  "materials": [
    {{
      "name": "ScalarMat",
      "pbrMetallicRoughness": {{
        "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
        "metallicFactor": 0.0,
        "roughnessFactor": 0.5,
        "baseColorTexture": {{ "index": 0 }}
      }},
      {normal_entry}
      "occlusionTexture": {{ "index": 3{occl_ext} }}    }}
  ],
  "textures": [
    {{ "sampler": 0, "source": 0 }},
    {{ "sampler": 0, "source": 1 }},
    {{ "sampler": 0, "source": 2 }},
    {{ "sampler": 0, "source": 3 }}
  ],
  "samplers": [{{ "magFilter": 9728, "minFilter": 9728 }}],
  "images": [
    {{ "bufferView": 4, "mimeType": "image/png" }},
    {{ "bufferView": 5, "mimeType": "image/png" }},
    {{ "bufferView": 6, "mimeType": "image/png" }},
    {{ "bufferView": 7, "mimeType": "image/png" }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
       "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2" }},
    {{ "bufferView": 3, "componentType": 5123, "count": 3, "type": "SCALAR" }}
  ],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nor_off}, "byteLength": {nor_len} }},
    {{ "buffer": 0, "byteOffset": {uv_off}, "byteLength": {uv_len} }},
    {{ "buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len} }},
    {views_json}
  ],
  "buffers": [{{ "byteLength": {bin_len} }}]
}}"#
    );

    let mut glb: Vec<u8> = Vec::new();
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    let json_bytes = json.as_bytes();
    let json_pad = (4 - json_bytes.len() % 4) % 4;
    let total = 12 + 8 + json_bytes.len() + json_pad + 8 + bin.len();
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&((json_bytes.len() + json_pad) as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(json_bytes);
    glb.resize(glb.len() + json_pad, b' ');
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);

    let path = dir.join(name);
    std::fs::write(&path, &glb).expect("写 glb 失败");
    path
}

fn fixture_dir(case: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(case);
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    dir
}

/// 把 `.glb` 载入 `AssetLibrary`，返回 `(AssetEntry 的材质下标 0, 装配后的 MaterialData)`。
fn import(
    dir: &Path,
    name: &str,
    s: Scalars,
) -> (r3e_asset::MaterialInfo, r3e_core::mesh::MaterialData) {
    let path = write_glb(dir, name, s);
    let entry = import_glb(&path).expect("导入 glb 失败");
    let info = entry.materials.first().expect("材质丢失").clone();
    let mut lib = AssetLibrary::new();
    let id = lib.insert(entry);
    let data = lib.material(id, 0).expect("装配 MaterialData 失败");
    (info, data)
}

/// 写了的两个标量必须一路传到 `MaterialData`（渲染层只认后者）。
#[test]
fn scalars_land_in_material_info_and_material_data() {
    let dir = fixture_dir("scalars_land");
    let (info, data) = import(
        &dir,
        "scalars.glb",
        Scalars {
            normal_scale: Some(0.5),
            ao_strength: Some(0.35),
            ..Scalars::default()
        },
    );
    assert_eq!(
        info.normal_scale,
        Some(0.5),
        "normalTexture.scale 没进 MaterialInfo"
    );
    assert_eq!(
        info.occlusion_strength,
        Some(0.35),
        "occlusionTexture.strength 没进 MaterialInfo"
    );
    assert_eq!(data.normal_scale, 0.5, "scale 没传到 MaterialData");
    assert_eq!(
        data.occlusion_strength, 0.35,
        "strength 没传到 MaterialData"
    );
}

/// 不写这两个字段时取规范缺省 **1.0**，而不是 `f32` 的 0.0。
///
/// 这条是零迁移的核心：19 个模型里大多数只写 `"scale": ...` 的少数派，
/// 其余全走缺省。若装配点是 derive 出来的 `Default`，法线会被抹平（乘 0）。
#[test]
fn absent_scalars_default_to_one() {
    let dir = fixture_dir("scalars_absent");
    let (info, data) = import(&dir, "absent.glb", Scalars::default());
    // gltf crate 会把缺省填好（1.0），所以资产层是 Some(1.0) 而不是 None —— 有意义的是最终值。
    assert_eq!(info.normal_scale, Some(1.0));
    assert_eq!(info.occlusion_strength, Some(1.0));
    assert_eq!(data.normal_scale, 1.0, "缺省必须是 1.0，否则法线被抹平");
    assert_eq!(data.occlusion_strength, 1.0, "缺省必须是 1.0");
}

/// `occlusionStrength = 0` 是**合法值**（完全不遮蔽），不能被归一吞成 1.0。
///
/// `CarConcept` 的 6 个材质就是 0：先前按全强度压暗，锅体阴影明显偏脏。
#[test]
fn zero_ao_strength_survives_assembly() {
    let dir = fixture_dir("scalars_zero");
    let (_, data) = import(
        &dir,
        "zero.glb",
        Scalars {
            ao_strength: Some(0.0),
            ..Scalars::default()
        },
    );
    assert_eq!(
        data.occlusion_strength, 0.0,
        "strength=0 必须原样保留（语义是完全不遮蔽）"
    );
    // 反向对照：同一份资产的法线缺省仍是 1.0，说明归一没有「一律置 1」
    assert_eq!(data.normal_scale, 1.0);
}

/// 没挂 `normalTexture` 时资产层是 `None`，装配成 1.0；挂上但没写 scale 是 `Some(1.0)`。
///
/// 两者最终值相同（零迁移），但资产层的可区分性是判据自身要盯的：
/// 如果把「没挂图」也写成 `Some(1.0)`，将来想区分「贴图缺失」与「强度为 1」就没依据了。
#[test]
fn missing_normal_texture_is_none_at_asset_layer() {
    let dir = fixture_dir("scalars_no_normal");
    let (info, data) = import(
        &dir,
        "no_normal.glb",
        Scalars {
            omit_normal: true,
            ..Scalars::default()
        },
    );
    assert_eq!(
        info.normal_scale, None,
        "没有 normalTexture 时资产层必须是 None"
    );
    assert_eq!(info.normal_texture, None, "顺带确认贴图槽位也没了");
    assert_eq!(data.normal_scale, 1.0, "None 归一成规范缺省 1.0");

    // 对照组：挂了图但没写 scale → 资产层是 Some(1.0)，最终值同样是 1.0。
    let (with_info, with_data) = import(&dir, "with_normal.glb", Scalars::default());
    assert_eq!(
        with_info.normal_scale,
        Some(1.0),
        "挂着图但没写 scale 应归一成 1.0"
    );
    assert_eq!(with_data.normal_scale, 1.0);
}
