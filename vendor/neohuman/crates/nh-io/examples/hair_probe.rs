//! 残留毛发清除的实测探针：跑一遍真资产，导出三联预览图与清除后的 GLB，
//! 便于肉眼看「鬓角发茬有没有干净、五官有没有被误伤」。
//!
//! `cargo run --release --example hair_probe -p nh-io`

use nh_io::glb::GlbFile;
use nh_io::hair_clean::{clean_residual_hair, HairCleanOptions};
use std::path::Path;

fn main() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/default_male_mote3_facefix.glb");
    let file = GlbFile::from_path(&path).expect("读 mote3");
    let out_dir = Path::new("target/hair_probe");
    std::fs::create_dir_all(out_dir).expect("建目录");

    let opts = HairCleanOptions {
        emit_preview: true,
        ..Default::default()
    };
    let start = std::time::Instant::now();
    let (out, report) = clean_residual_hair(&file, &opts).expect("清除");
    println!("{}", report.summary());
    println!("耗时 {:?}", start.elapsed());
    for n in &report.notes {
        println!("  - {n}");
    }
    if let Some(png) = &report.preview_png {
        std::fs::write(out_dir.join("hair_preview.png"), png).expect("写预览");
        println!("预览：{}", out_dir.join("hair_preview.png").display());
    }
    nh_io::glb_write::save(&out, out_dir.join("face_nohair.glb")).expect("写 glb");
    println!("产物：{}", out_dir.join("face_nohair.glb").display());
}
