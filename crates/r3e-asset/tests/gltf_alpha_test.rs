//! glTF `alphaMode=MASK` 导入测试：验证 alphaCutoff 贯通到 `MaterialInfo`。
//!
//! 夹具按 glTF 2.0 规范在测试内拼最小 GLB（单三角形 + 一个材质），不依赖外部样本。
//! OPAQUE / BLEND 必须保持 0，避免把需要混合管线的材质误开裁剪。

use std::path::{Path, PathBuf};

use r3e_asset::import_glb;

fn fixture_dir(case: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(case);
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    dir
}

/// 按 4 字节对齐写一段二进制块，返回 `(offset, length)`。
fn push_bytes(bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    (offset, bytes.len())
}

fn write_glb(dir: &Path, material_extra: &str) -> PathBuf {
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];
    let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0]; 3];
    let indices: [u16; 3] = [0, 1, 2];

    let mut bin = Vec::new();
    let pos_bytes: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let nor_bytes: Vec<u8> = normals
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (pos_off, pos_len) = push_bytes(&mut bin, &pos_bytes);
    let (nor_off, nor_len) = push_bytes(&mut bin, &nor_bytes);
    let (idx_off, idx_len) = push_bytes(&mut bin, &idx_bytes);
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let bin_len = bin.len();

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-alpha-test" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "name": "Tri", "mesh": 0 }}],
  "meshes": [{{
    "name": "Tri",
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1 }},
      "indices": 2,
      "material": 0
    }}]
  }}],
  "materials": [{{
    "name": "Cutout",
    "pbrMetallicRoughness": {{
      "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
      "metallicFactor": 0.0,
      "roughnessFactor": 0.9
    }}{material_extra}
  }}],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
       "min": [0.0, 0.0, 1.0], "max": [1.0, 1.0, 1.0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR" }}
  ],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nor_off}, "byteLength": {nor_len} }},
    {{ "buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len} }}
  ],
  "buffers": [{{ "byteLength": {bin_len} }}]
}}"#
    );

    let mut json_bytes = json.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin_len;
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin_len as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);

    let path = dir.join("alpha.glb");
    std::fs::write(&path, &glb).expect("写 glb 失败");
    path
}

#[test]
fn mask_mode_reads_alpha_cutoff() {
    let path = write_glb(
        &fixture_dir("mask_mode_reads_alpha_cutoff"),
        r#", "alphaMode": "MASK", "alphaCutoff": 0.25"#,
    );
    let entry = import_glb(&path).expect("导入 glb 失败");
    let material = entry.materials.first().expect("应有 1 个材质");
    assert_eq!(
        material.alpha_cutoff, 0.25,
        "MASK 模式的 alphaCutoff 必须贯通到 MaterialInfo"
    );
}

#[test]
fn mask_mode_without_cutoff_uses_gltf_default() {
    let path = write_glb(
        &fixture_dir("mask_mode_without_cutoff"),
        r#", "alphaMode": "MASK""#,
    );
    let entry = import_glb(&path).expect("导入 glb 失败");
    assert_eq!(
        entry.materials[0].alpha_cutoff, 0.5,
        "glTF 规范缺省 alphaCutoff = 0.5"
    );
}

#[test]
fn opaque_and_blend_leave_cutoff_disabled() {
    for (case, mode) in [
        ("opaque", r#", "alphaMode": "OPAQUE""#),
        ("blend", r#", "alphaMode": "BLEND""#),
    ] {
        let path = write_glb(&fixture_dir(case), mode);
        let entry = import_glb(&path).expect("导入 glb 失败");
        assert_eq!(
            entry.materials[0].alpha_cutoff, 0.0,
            "{case} 模式不得开启裁剪（BLEND 需要混合管线，属后续能力）"
        );
    }
}

#[test]
fn double_sided_true_reads_from_gltf() {
    let path = write_glb(
        &fixture_dir("double_sided_true"),
        r#", "doubleSided": true"#,
    );
    let entry = import_glb(&path).expect("导入 glb 失败");
    assert!(
        entry.materials[0].double_sided,
        "glTF doubleSided=true 必须贯通到 MaterialInfo"
    );
}

#[test]
fn double_sided_absent_defaults_false() {
    let path = write_glb(&fixture_dir("double_sided_absent"), "");
    let entry = import_glb(&path).expect("导入 glb 失败");
    assert!(
        !entry.materials[0].double_sided,
        "glTF 缺省 doubleSided=false（零迁移）"
    );
}

#[test]
fn blend_mode_sets_alpha_blend_flag() {
    let path = write_glb(
        &fixture_dir("blend_mode_sets_alpha_blend"),
        r#", "alphaMode": "BLEND""#,
    );
    let entry = import_glb(&path).expect("导入 glb 失败");
    assert!(
        entry.materials[0].alpha_blend,
        "alphaMode=BLEND 必须记进 MaterialInfo.alpha_blend：它的透明度常来自贴图 alpha，\n\
         染色因子恒 1，只看 base_color.a 会把它误判成不透明件"
    );
    assert!(!entry.materials[0].unlit, "BLEND 与 unlit 无关");
}

#[test]
fn opaque_mode_keeps_alpha_blend_off() {
    let path = write_glb(&fixture_dir("opaque_mode_keeps_blend_off"), "");
    let entry = import_glb(&path).expect("导入 glb 失败");
    assert!(
        !entry.materials[0].alpha_blend,
        "缺省 OPAQUE 不得置位 alpha_blend（零迁移）"
    );
}

#[test]
fn unlit_extension_sets_flag() {
    let path = write_glb(
        &fixture_dir("unlit_extension_sets_flag"),
        r#", "extensions": { "KHR_materials_unlit": {} }"#,
    );
    let entry = import_glb(&path).expect("导入 glb 失败");
    assert!(
        entry.materials[0].unlit,
        "KHR_materials_unlit 必须贯通到 MaterialInfo.unlit"
    );
    assert!(!entry.materials[0].alpha_blend, "unlit 不改 alphaMode 语义");
}
