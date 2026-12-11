//! glTF UV 导入契约：**导入必须原样保留 UV，不做任何翻转**。
//!
//! 这条契约是被一次真实缺陷逼出来的：为了让 `KHRONOS` 字样"看起来正向"，
//! 导入器曾对 glTF 的 `u` 做 `1 - u`。对整张贴图的模型它只是把图案水平镜像，
//! 肉眼很难分辨；但**图集材质**（多个网格共用一张 atlas）会因此把每个网格的
//! UV 搬到图集里的另一块区域 —— `DiffuseTransmissionPlant` 的花盆就是这样采到了
//! 土壤颗粒区，渲染出来像"花盆被切掉一半"。
//!
//! 判据用 Khronos 官方参考图：`BoxTextured` 的 Cesium logo 在翻 `u` 之后白点
//! 从左上跑到中间、山谷形变山峰形，与官方截图相反。所以这里锁死「零变换」。

use std::path::{Path, PathBuf};

use r3e_asset::import_glb;

fn fixture_dir(case: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(case);
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    dir
}

fn push_bytes(bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    (offset, bytes.len())
}

/// 单三角形 GLB，UV 取一组**不对称**的值：
/// 只要任一轴被翻转，`0.25` 和 `0.75` 就会互换，测试立刻失败。
fn write_uv_glb(dir: &Path) -> PathBuf {
    let positions: [[f32; 3]; 3] = [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];
    let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0]; 3];
    let uvs: [[f32; 2]; 3] = [[0.25, 0.125], [0.75, 0.125], [0.25, 0.875]];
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
    let uv_bytes: Vec<u8> = uvs.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (pos_off, pos_len) = push_bytes(&mut bin, &pos_bytes);
    let (nor_off, nor_len) = push_bytes(&mut bin, &nor_bytes);
    let (uv_off, uv_len) = push_bytes(&mut bin, &uv_bytes);
    let (idx_off, idx_len) = push_bytes(&mut bin, &idx_bytes);
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let bin_len = bin.len();

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-uv-contract" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "name": "Tri", "mesh": 0 }}],
  "meshes": [{{
    "name": "Tri",
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }},
      "indices": 3
    }}]
  }}],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
       "min": [0.0, 0.0, 1.0], "max": [1.0, 1.0, 1.0] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2" }},
    {{ "bufferView": 3, "componentType": 5123, "count": 3, "type": "SCALAR" }}
  ],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }},
    {{ "buffer": 0, "byteOffset": {nor_off}, "byteLength": {nor_len} }},
    {{ "buffer": 0, "byteOffset": {uv_off}, "byteLength": {uv_len} }},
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

    let path = dir.join("uv.glb");
    std::fs::write(&path, &glb).expect("写 glb 失败");
    path
}

#[test]
fn gltf_uv_is_imported_verbatim() {
    let path = write_uv_glb(&fixture_dir("gltf_uv_is_imported_verbatim"));
    let entry = import_glb(&path).expect("导入 glb 失败");
    let mesh = entry.meshes.first().expect("应有 1 个网格");
    assert_eq!(mesh.uvs.len(), 3, "UV 数量应与顶点数一致");
    let want = [[0.25f32, 0.125], [0.75, 0.125], [0.25, 0.875]];
    for (i, (got, want)) in mesh.uvs.iter().zip(want.iter()).enumerate() {
        assert!(
            (got[0] - want[0]).abs() < 1e-6 && (got[1] - want[1]).abs() < 1e-6,
            "顶点 {i} 的 UV 被改写了：期望 {want:?}，实得 {got:?}。\
             glTF 的 UV 原点与引擎一致，导入不得翻转任一轴 —— 翻转会让图集材质\
             （多个网格共用一张贴图）采到别的区域。"
        );
    }
}

#[test]
fn gltf_import_source_does_not_flip_uv() {
    // 源码级兜底：数值测试只覆盖一条路径，这里的断言防止有人再加一次翻转
    // （Draco / 量化等旁路如果自己翻 UV，同样会命中这条）。
    let src = include_str!("../src/gltf_import.rs");
    for bad in ["1.0 - uv[0]", "1.0 - uv[1]", "1.0 - uv.x", "1.0 - uv.y"] {
        assert!(
            !src.contains(bad),
            "gltf_import.rs 里出现了 UV 翻转 `{bad}`：glTF 的 UV 约定与引擎一致，不该翻"
        );
    }
}
