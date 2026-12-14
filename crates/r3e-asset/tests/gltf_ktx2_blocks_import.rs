//! B-1：KTX2 的块直传在资产侧的入口（判据 7 / 8）。
//!
//! 两条口径：
//!
//! 1. **容器字节只在源真是 KTX2 时留**：KTX2 贴图 `ktx2.is_some()`，PNG 贴图
//!    `ktx2.is_none()` —— 后者就是「其余 339 个变体零迁移」的构造性保证；
//! 2. **没字节就没有块**：`texture_blocks` 对 PNG 贴图必须返回 `None`（渲染层退回
//!    RGBA8），对 KTX2 贴图返回逐层自洽的块链。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry, AssetLibrary};
use r3e_core::mesh::MeshProvider;
use r3e_core::texture_blocks::BlockFormat;

fn load(model: &str, variant: &str, file: &str) -> Option<AssetEntry> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join(variant)
        .join(file);
    if !path.is_file() {
        eprintln!("跳过：缺少 {}", path.display());
        return None;
    }
    Some(import_gltf(&path).unwrap_or_else(|err| panic!("{} 导入失败: {err}", path.display())))
}

#[test]
fn ktx2_textures_keep_their_container() {
    let Some(entry) = load(
        "AnisotropyBarnLamp",
        "glTF-KTX-BasisU",
        "AnisotropyBarnLamp.gltf",
    ) else {
        return;
    };
    assert!(!entry.textures.is_empty(), "样例应当有贴图");
    let mut ktx2 = 0;
    for texture in &entry.textures {
        // 这个变体的每张贴图都是 KTX2（外部 `.ktx2` 文件）。
        assert!(
            texture.ktx2.is_some(),
            "`{}` 是 KTX2 贴图，容器字节必须留下",
            texture.filename
        );
        let bytes = texture.ktx2.as_deref().unwrap();
        assert!(
            bytes.starts_with(b"\xABKTX 20\xBB"),
            "`{}` 留下的不是 KTX2 容器（魔数不符）",
            texture.filename
        );
        // RGBA8 仍在：它是回退路径，也是既有测试与 `--dump-asset` 的取数口径。
        assert!(texture.image.is_some(), "`{}` 丢了 RGBA8", texture.filename);
        ktx2 += 1;
    }
    assert_eq!(ktx2, entry.textures.len());
}

#[test]
fn png_textures_carry_no_container() {
    let Some(entry) = load("BoxTextured", "glTF", "BoxTextured.gltf") else {
        return;
    };
    assert!(!entry.textures.is_empty(), "样例应当有贴图");
    for texture in &entry.textures {
        assert!(
            texture.ktx2.is_none(),
            "PNG 贴图 `{}` 不该带 KTX2 容器（会平白多占一份内存）",
            texture.filename
        );
        assert!(texture.image.is_some());
    }
}

/// 判据 8：`texture_blocks` 的「有没有块」完全由源决定 ——
/// KTX2 给块，PNG 给 `None`，空库给 `None`（默认实现的零迁移面）。
#[test]
fn providers_without_ktx2_return_no_blocks() {
    let format = BlockFormat::Bc7Rgba;

    // 1) 空库：默认实现路径
    let empty = AssetLibrary::new();
    assert!(
        empty
            .texture_blocks(r3e_core::AssetId(0), 0, format)
            .is_none(),
        "空库不该凭空给出块"
    );

    // 2) PNG 资产：有 RGBA8、没有块
    if let Some(entry) = load("BoxTextured", "glTF", "BoxTextured.gltf") {
        let library = single_asset_library("BoxTextured", "glTF", "BoxTextured.gltf");
        assert!(
            library.texture(entry.id, 0).is_some(),
            "PNG 贴图必须有 RGBA8（回退路径）"
        );
        assert!(
            library.texture_blocks(entry.id, 0, format).is_none(),
            "PNG 贴图不该走块路径"
        );
    }

    // 3) KTX2 资产：块链必须自洽（层数、逐层字节、尺寸单调）
    if let Some(entry) = load(
        "StainedGlassLamp",
        "glTF-KTX-BasisU",
        "StainedGlassLamp.gltf",
    ) {
        let library = single_asset_library(
            "StainedGlassLamp",
            "glTF-KTX-BasisU",
            "StainedGlassLamp.gltf",
        );
        let mut with_blocks = 0;
        for (index, texture) in entry.textures.iter().enumerate() {
            // 只带 level 0 的贴图 → 块路径必须拒绝，由 RGBA8 路径去生成 mip
            // （两条路的层结构才不会错位）。`AnisotropyBarnLamp` 整个变体都是这种。
            let single_level = texture
                .image
                .as_ref()
                .is_some_and(|img| img.mips.is_empty());
            let blocks = library.texture_blocks(entry.id, index as u32, format);
            if single_level {
                assert!(blocks.is_none(), "单层贴图不该走块路径");
                continue;
            }
            let blocks = blocks.unwrap_or_else(|| panic!("贴图 {index} 应有块链"));
            assert!(blocks.is_valid() && blocks.mips_are_valid(), "块链不自洽");
            // 块链只到 4×4（更小的层 `write_texture` 写不进去），所以是 RGBA8 链的前缀：
            // 层数更少是对的，但 base 层必须同尺寸、且每层都对齐块边。
            let rgba = texture.image.as_ref().unwrap();
            assert_eq!((blocks.width, blocks.height), (rgba.width, rgba.height));
            assert!(blocks.level_count() <= rgba.mips.len() as u32 + 1);
            let last = blocks.mips.last().expect("至少一层 mip");
            assert!(
                last.width >= 4 && last.height >= 4,
                "贴图 {index} 的块链末层 {}x{} 小于一个块",
                last.width,
                last.height
            );
            assert!(
                rgba.mips[blocks.mips.len()..]
                    .iter()
                    .all(|tail| tail.width < 4 || tail.height < 4),
                "贴图 {index} 被截掉的层不小于一个块 —— 截断规则错了"
            );
            with_blocks += 1;
        }
        assert!(with_blocks > 0, "这个变体应当至少有一张能走块路径");
        eprintln!("{} 张贴图里 {with_blocks} 张走块路径", entry.textures.len());
    }
}

/// 单独导入一个文件，得到只含该资产的库（`AssetLibrary::new` + 显式登记）。
fn single_asset_library(model: &str, variant: &str, file: &str) -> AssetLibrary {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join(variant)
        .join(file);
    let mut library = AssetLibrary::new();
    library.insert(import_gltf(&path).expect("样例应能导入"));
    library
}
