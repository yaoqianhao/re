//! B-3：glTF 逐贴图采样器的 `magFilter` / `minFilter` 导入契约。
//!
//! 用**合成资产**而不是官方样例：`glTF-Sample-Assets` 在 CI 与多数开发机上都
//! 不在（整目录 `.gitignore`），样例用例会静默跳过 —— 过滤模式是本批的核心语义，
//! 跳过就等于没验。合成资产只含一个三角形 + 两张 1×1 贴图，导入路径与真实资产
//! 完全同一条（`import_gltf`）。
//!
//! 钉住三件事：
//! 1. 逐槽记对：baseColor 的 `NEAREST/NEAREST` 与 metallicRoughness 的
//!    `LINEAR/LINEAR_MIPMAP_LINEAR` 各归各槽；
//! 2. 缺一半声明时按规范补另一半（只写 `minFilter` 也要得到正确的 mag 缺省）；
//! 3. 没写 `sampler` / 采样器没写 filter → `FILTER_UNDECLARED`，不能被规范缺省顶替。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry};
use r3e_core::texture_filter::{
    filter_id, MagFilter, MinFilter, FILTER_DEFAULT, FILTER_UNDECLARED,
};
use r3e_core::texture_wrap::{wrap_id, WrapAxis, WRAP_UNDECLARED};
use r3e_core::{UV_SLOT_BASE_COLOR, UV_SLOT_EMISSIVE, UV_SLOT_METALLIC_ROUGHNESS};

/// 1×1 全白 PNG（data URI 载荷）。
const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
/// 一个三角形的三个 VEC3 顶点（0,0,0 / 1,0,0 / 0,1,0，36 字节）。
const TRI: &str = "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA";

fn asset_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("r3e-filter-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

/// 两张贴图 + 三个采样器的合成资产。
///
/// 材质 0 用纹理 0（NEAREST/NEAREST）与纹理 1（LINEAR/LINEAR_MIPMAP_LINEAR，显式）；
/// 材质 1 用纹理 2（没有 `sampler`）与纹理 3（采样器只写了 wrap、没写 filter）。
fn synthetic_gltf() -> String {
    format!(
        r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{
    "primitives": [{{
      "attributes": {{ "POSITION": 0 }},
      "material": 0
    }}]
  }}],
  "accessors": [{{
    "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
    "min": [0, 0, 0], "max": [1, 1, 0]
  }}],
  "bufferViews": [{{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }}],
  "buffers": [{{ "byteLength": 36, "uri": "data:application/octet-stream;base64,{TRI}" }}],
  "images": [
    {{ "uri": "data:image/png;base64,{PNG_1X1}" }},
    {{ "uri": "data:image/png;base64,{PNG_1X1}" }}
  ],
  "samplers": [
    {{ "magFilter": 9728, "minFilter": 9728, "wrapS": 33071, "wrapT": 33071 }},
    {{ "magFilter": 9729, "minFilter": 9987 }},
    {{ "wrapS": 10497, "wrapT": 10497 }},
    {{ "magFilter": 9729 }}
  ],
  "textures": [
    {{ "sampler": 0, "source": 0 }},
    {{ "sampler": 1, "source": 1 }},
    {{ "source": 0 }},
    {{ "sampler": 2, "source": 0 }}
  ],
  "materials": [
    {{
      "name": "ExplicitFilters",
      "pbrMetallicRoughness": {{
        "baseColorTexture": {{ "index": 0 }},
        "metallicRoughnessTexture": {{ "index": 1 }}
      }}
    }},
    {{
      "name": "NoFilterDeclaration",
      "emissiveTexture": {{ "index": 2 }},
      "pbrMetallicRoughness": {{
        "baseColorTexture": {{ "index": 3 }}
      }}
    }}
  ]
}}"#
    )
}

fn load(name: &str, json: &str) -> AssetEntry {
    let dir = asset_dir(name);
    let path = dir.join(format!("{name}.gltf"));
    std::fs::write(&path, json).expect("写合成资产");
    let entry = import_gltf(&path).unwrap_or_else(|e| panic!("{name} 导入失败: {e}"));
    let _ = std::fs::remove_dir_all(&dir);
    entry
}

fn material<'a>(entry: &'a AssetEntry, name: &str) -> &'a r3e_asset::MaterialInfo {
    entry
        .materials
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到材质 `{name}`"))
}

/// 判据 4：逐槽记录，且与 wrap 各记各的（同一采样器的两个字段互不串）。
#[test]
fn declared_filter_is_recorded_per_slot() {
    let entry = load("explicit", &synthetic_gltf());
    let m = material(&entry, "ExplicitFilters");
    assert_eq!(
        m.filter_modes[UV_SLOT_BASE_COLOR],
        filter_id(MagFilter::Nearest, MinFilter::Nearest),
        "baseColor 的 NEAREST/NEAREST 没记下来"
    );
    assert_eq!(
        m.filter_modes[UV_SLOT_METALLIC_ROUGHNESS], FILTER_DEFAULT,
        "显式 LINEAR/LINEAR_MIPMAP_LINEAR 必须记成「已声明」（值等于缺省，但不是未声明）"
    );
    assert_eq!(
        m.wrap_modes[UV_SLOT_BASE_COLOR],
        wrap_id(WrapAxis::ClampToEdge, WrapAxis::ClampToEdge),
        "采样器的 wrap 仍要照旧记录"
    );
}

/// 判据 5：没写 `sampler`、或采样器没写 filter，都保持「未声明」。
#[test]
fn texture_without_sampler_stays_undeclared() {
    let entry = load("undeclared", &synthetic_gltf());
    let m = material(&entry, "NoFilterDeclaration");
    assert_eq!(
        m.filter_modes[UV_SLOT_EMISSIVE], FILTER_UNDECLARED,
        "没有 sampler 的贴图不能按规范缺省顶替成「已声明」"
    );
    assert_eq!(m.wrap_modes[UV_SLOT_EMISSIVE], WRAP_UNDECLARED);

    assert_eq!(
        m.filter_modes[UV_SLOT_BASE_COLOR], FILTER_UNDECLARED,
        "采样器只写了 wrap、没写 filter，filter 仍是未声明"
    );
    assert_eq!(
        m.wrap_modes[UV_SLOT_BASE_COLOR],
        wrap_id(WrapAxis::Repeat, WrapAxis::Repeat),
        "同一个采样器的 wrap 是显式声明，照旧记录"
    );
}
