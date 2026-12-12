//! 压缩资产的导入兜底契约（批 0）。
//!
//! 两处「合法资产让进程直接死」的路径，这里各钉一条：
//!
//! 1. **`KHR_texture_basisu`**：贴图 source 只写在 `extensions.KHR_texture_basisu.source`，
//!    严格校验报 `Missing data`、回退无校验解析后，`gltf::Texture::source()` 内部
//!    `Option::unwrap()` 崩（`gltf-1.4.1/src/texture.rs:177`）。
//!    修复是 `gltf_strict_repair::repair_texture_sources` 把 source 提升为标准字段。
//!    预期：**导入成功、贴图缺失**（KTX2 码流本仓还解不了，那是后续批次的事）。
//!
//! 2. **`KHR_mesh_quantization`**：POSITION 是 `UNSIGNED_SHORT` VEC3（6 字节），
//!    gltf crate 的 `accessor::util::Iter::new<[f32;3]>` 按 12 字节断言，当场 panic。
//!    修复是 `gltf_quantization` 的 raw 解码。预期：**顶点数与源 accessor `count` 相等**。
//!
//! meshopt 那三个变体没有兜底（要真解压才能出几何），但必须是**干净的 `Err`**
//! ——「加载失败」可以接受，「进程消失」不行。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry};

fn sample(model: &str, variant: &str, file: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join(variant)
        .join(file);
    path.is_file().then_some(path)
}

fn load(model: &str, variant: &str, file: &str) -> Option<Result<AssetEntry, String>> {
    let path = sample(model, variant, file)?;
    Some(import_gltf(&path).map_err(|e| e.to_string()))
}

/// 量化变体：导入必须成功，且顶点数等于源文件 accessor 的 `count`。
///
/// 期望值来自各变体 JSON 里 POSITION accessor 的 `count`（不是顶点数组长度猜的）：
/// Duck 2399 / Avocado 406 / Lantern 4145 / AnimatedMorphCube 24。
#[test]
fn quantized_variants_import_with_full_vertices() {
    let cases = [
        ("Duck", "glTF-Quantized", "Duck.gltf", 2399usize),
        ("Avocado", "glTF-Quantized", "Avocado.gltf", 406),
        ("Lantern", "glTF-Quantized", "Lantern.gltf", 4145),
        (
            "AnimatedMorphCube",
            "glTF-Quantized",
            "AnimatedMorphCube.gltf",
            24,
        ),
    ];
    let mut checked = 0usize;
    for (model, variant, file, expected) in cases {
        let Some(result) = load(model, variant, file) else {
            continue;
        };
        let entry =
            result.unwrap_or_else(|e| panic!("{model}/{variant} 应当能导入，实际失败: {e}"));
        let vertices: usize = entry.meshes.iter().map(|m| m.positions.len()).sum();
        assert_eq!(
            vertices, expected,
            "{model}/{variant} 顶点数应为源 accessor count {expected}，实际 {vertices} \
             —— 量化 POSITION 解码时不要归一化（缩放由节点矩阵承担）"
        );
        assert!(!entry.meshes.is_empty(), "{model}/{variant} 不应是空网格");
        checked += 1;
    }
    if checked == 0 {
        eprintln!("跳过：glTF-Sample-Assets 不在仓库里");
    }
}

/// meshopt 变体（B7 前半已落地）：必须**导入成功且几何非空**。
///
/// 这条原来是「允许失败，但必须是 `Err`」的反向守卫 —— 那时 `EXT/KHR_meshopt_compression`
/// 还没接，失败信息点明「没有可用的顶点或索引」。现在解压链已补齐，同一批资产反过来
/// 成了「一字节都不许少」的正向闸门：顶点/索引为空说明展开没生效。
#[test]
fn meshopt_variants_import_with_geometry() {
    let cases = [
        ("BrainStem", "glTF-Meshopt", "BrainStem.gltf"),
        ("MeshoptCubeTest", "glTF-Meshopt", "MeshoptCubeTest.gltf"),
        (
            "DragonAttenuation",
            "glTF-Meshopt",
            "DragonAttenuation.gltf",
        ),
    ];
    let mut checked = 0usize;
    for (model, variant, file) in cases {
        let Some(result) = load(model, variant, file) else {
            continue;
        };
        let entry =
            result.unwrap_or_else(|e| panic!("{model}/{variant} 应当能导入，实际失败: {e}"));
        let vertices: usize = entry.meshes.iter().map(|m| m.positions.len()).sum();
        let triangles: usize = entry.meshes.iter().map(|m| m.indices.len() / 3).sum();
        assert!(
            vertices > 0,
            "{model}/{variant} 解压后顶点数为 0，展开没生效"
        );
        assert!(
            triangles > 0,
            "{model}/{variant} 解压后三角形数为 0，展开没生效"
        );
        checked += 1;
    }
    if checked == 0 {
        eprintln!("跳过：glTF-Sample-Assets 不在仓库里");
    }
}

/// basisu 变体：导入必须成功，且贴图**真的解出来**（B7 后半）。
///
/// 注意这条判据变了两次：
/// 1. 批 0 之前：`Texture::source` unwrap 直接 panic —— 那时只要求「不崩」；
/// 2. 批 0 起：`repair_texture_sources` 把 `KHR_texture_basisu.source` 提升成标准
///    `texture.source`，KTX2 无人能解，于是断言「贴图必须为空」；
/// 3. **现在**：`gltf_ktx2` 用纯 Rust 的 `basisu` 转成 RGBA8，KTX2 贴图不再是空格子。
///
/// 所以原先的「`textures.is_empty()`」已经是**反的**：它会把正确行为判成回归。
/// 现在的口径是「几何完整 + 贴图非空且尺寸合法」，并顺带钉住
/// `repair_texture_sources` 没被删掉（删掉的话 `textures` 会因为读不到 source 又变空）。
#[test]
fn basisu_variants_import_with_textures() {
    let cases = [
        ("FlightHelmet", "glTF-KTX-BasisU", "FlightHelmet.gltf"),
        (
            "StainedGlassLamp",
            "glTF-KTX-BasisU",
            "StainedGlassLamp.gltf",
        ),
        (
            "AnisotropyBarnLamp",
            "glTF-KTX-BasisU",
            "AnisotropyBarnLamp.gltf",
        ),
        ("CarConcept", "GLB", "CarConcept.glb"),
    ];
    let mut checked = 0usize;
    for (model, variant, file) in cases {
        let Some(result) = load(model, variant, file) else {
            continue;
        };
        let entry = result.unwrap_or_else(|e| {
            panic!("{model}/{variant} 只缺贴图，不该导入失败（曾在此处 unwrap panic）: {e}")
        });
        assert!(
            !entry.meshes.is_empty(),
            "{model}/{variant} 的几何是普通 glTF 数据，应当完整导入"
        );
        assert!(
            !entry.textures.is_empty(),
            "{model}/{variant} 应当有贴图元素（source 提升没生效？）"
        );
        let decoded = entry.textures.iter().filter(|t| t.image.is_some()).count();
        assert!(
            decoded * 2 > entry.textures.len(),
            "{model}/{variant} 只有 {decoded}/{} 张贴图解出来了，KTX2 路径没接上",
            entry.textures.len()
        );
        for (i, texture) in entry.textures.iter().enumerate() {
            let Some(image) = texture.image.as_deref() else {
                continue;
            };
            assert!(
                image.is_valid(),
                "{model}/{variant} 的第 {i} 张贴图尺寸 {0}x{1} 与字节数不自洽",
                image.width,
                image.height
            );
        }
        checked += 1;
    }
    if checked == 0 {
        eprintln!("跳过：glTF-Sample-Assets 不在仓库里");
    }
}
