//! 一次性性能探针：量出 IBL 各步骤的 CPU 耗时，用来判断抓图回归里 68s/张的成因。
//!
//! 用法: cargo run -q -p r3e-core --example time_ibl -- <equirect.hdr> [face_size] [mips]
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let face_size: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(256);
    let mips: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(5);

    if let Some(hdr) = args.get(1) {
        let t = Instant::now();
        let bytes = std::fs::read(hdr).expect("read hdr");
        let img = r3e_core::envmap::decode_radiance(&bytes).expect("decode hdr");
        println!("decode_radiance: {:?}", t.elapsed());

        let t = Instant::now();
        let cube = r3e_core::envmap::equirect_to_cubemap(&img, face_size);
        println!("equirect_to_cubemap({face_size}): {:?}", t.elapsed());

        let t = Instant::now();
        let probe = r3e_core::envmap::prefilter_specular(&cube, mips);
        println!("prefilter_specular(mips={mips}): {:?}", t.elapsed());
        println!("  lambertian present: {}", probe.lambertian().is_some());
        drop(probe);
    }

    for res in [1024usize, 512, 256] {
        let t = Instant::now();
        let _ = r3e_core::brdf_lut::build_brdf_lut(res);
        println!("build_brdf_lut({res}x{res}): {:?}", t.elapsed());
    }
}
