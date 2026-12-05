//! AIR 载入检查（验证流水线用）：读 `.air.json`，输出一行 JSON 摘要。
//!
//! 用法：`cargo run -p r3e-asset --example air_check -- <file.air.json>`
//!
//! 输出字段：
//! `meshes / morph_targets / animations / morph_animations / soft_chains /
//! colliders / garment_groups`
//!
//! 退出码：0 = 成功；1 = 载入失败；2 = 参数缺失。

use r3e_asset::AssetLibrary;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("用法：air_check <file.air.json>");
        std::process::exit(2);
    };
    let mut library = AssetLibrary::new();
    let id = match library.load_air(&path) {
        Ok(id) => id,
        Err(err) => {
            eprintln!("载入失败：{err}");
            std::process::exit(1);
        }
    };
    let Some(entry) = library.get(id) else {
        eprintln!("载入后找不到资产条目");
        std::process::exit(1);
    };
    let morph_targets: usize = entry.meshes.iter().map(|mesh| mesh.morph.len()).sum();
    println!(
        "{{\"meshes\":{},\"morph_targets\":{},\"animations\":{},\"morph_animations\":{},\"soft_chains\":{},\"colliders\":{},\"garment_groups\":{}}}",
        entry.meshes.len(),
        morph_targets,
        entry.animations.len(),
        entry.morph_animations.len(),
        entry.soft_chains.len(),
        entry.colliders.len(),
        entry.garment_groups.len()
    );
}
