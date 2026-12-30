//! P2 预览产物：把程序化睫毛（贴图 + 蒙皮 primitive）挂进资产并落盘。
//!
//! 用法：
//! ```text
//! cargo run -p nh-io --example p2_lash -- <源 glb> <输出 glb>
//! ```

use nh_io::glb::GlbFile;
use nh_io::glb_write::save;
use nh_io::lash_apply::{plan_lashes, LashOptions};
use nh_io::lash_write::{lashes_into_asset_with_lids, LashWriteOptions, LidGraftOptions};
use nh_mesh::lash::LashParams;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let src = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "assets/default_male_mote3_facefix.glb".to_string());
    let dst = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "dev/_logs/p2_lash/mote3_lash.glb".to_string());

    let file = GlbFile::from_path(&src).expect("读资产失败");
    let plan = plan_lashes(&file, &LashOptions::default()).expect("睫毛规划失败");
    for (side, len) in plan.arc_lengths() {
        println!("弧长 {} = {:.4} m", side.as_str(), len);
    }
    for n in &plan.notes {
        println!("plan note: {n}");
    }
    // 开发期调参：`NH_LASH_LIFT=<米>` 覆盖卡片抬升量，扫参时不必改代码。
    let mut params = LashParams::default();
    if let Ok(v) = std::env::var("NH_LASH_LIFT") {
        if let Ok(v) = v.parse::<f32>() {
            params.lift = v;
        }
    }
    if let Ok(v) = std::env::var("NH_LASH_CURL") {
        if let Ok(v) = v.parse::<f32>() {
            params.curl = v;
        }
    }
    println!("params lift={:.4} curl={:.2}", params.lift, params.curl);
    let build = plan.build_geometry(&params);
    println!("卡片 {} 张", build.geometry.cards);

    // 补眼睑权重：默认开。`NH_NO_LID_WEIGHTS=1` 回到「不补」的旧行为做 A/B。
    let lids = LidGraftOptions {
        enabled: std::env::var("NH_NO_LID_WEIGHTS").is_err(),
        ..LidGraftOptions::default()
    };
    println!("补眼睑权重：{}", if lids.enabled { "开" } else { "关" });

    let (out, report) = lashes_into_asset_with_lids(
        &file,
        &LashOptions::default(),
        &params,
        &LashWriteOptions::default(),
        &lids,
    )
    .expect("睫毛写盘失败");
    println!("{}", report.summary());
    for n in &report.notes {
        println!("note: {n}");
    }
    if let Some(dir) = std::path::Path::new(&dst).parent() {
        std::fs::create_dir_all(dir).ok();
    }
    save(&out, &dst).expect("落盘失败");
    println!("wrote {dst}");
}
