//! 头皮色阶统一通道的实测探针：列出每个 primitive 的带内三角形数、头部占比、
//! 带内像素实测亮度，用来校准 UV 带与槽位识别。
//!
//! `cargo run --release --example scalp_probe -p nh-io`

use nh_io::glb::GlbFile;
use std::path::Path;

fn main() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/default_male_mote3_facefix.glb");
    let file = GlbFile::from_path(&path).expect("读 mote3");
    let out_dir = Path::new("target/scalp_probe");
    std::fs::create_dir_all(out_dir).expect("建目录");

    // 复用内部识别：先把 surface 表打出来。
    let opts = nh_io::scalp_tone::ScalpToneOptions::default();
    let report = nh_io::scalp_tone::probe(&file, opts.band).expect("探针");
    println!("{report}");
    let profile = nh_io::scalp_tone::v_profile(&file, &opts).expect("剖面");
    println!("{profile}");
    let _ = std::fs::write(out_dir.join("probe.txt"), format!("{report}\n{profile}"));
    let face = nh_io::scalp_tone::face_probe(&file, out_dir).expect("面部诊断");
    println!("{face}");
}
