use r3e_core::envmap;
fn main() {
    let bytes = std::fs::read("_ref/parity/Cannon_Exterior.hdr").unwrap();
    let img = envmap::decode_radiance(&bytes).unwrap();
    let base = envmap::equirect_to_cubemap(&img, 256);
    let pf = envmap::prefilter_specular(&base, 5);
    for (mip, cube) in pf.mips().iter().enumerate() {
        if mip != 0 && mip != 2 && mip != 4 {
            continue;
        }
        println!("mip{} size {}", mip, cube.face_size());
        for f in 0..6 {
            let face = cube.face(f);
            let s = face.width();
            let c = face.pixel(s / 2, s / 2);
            let (mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32);
            for y in 0..s {
                for x in 0..s {
                    let p = face.pixel(x, y);
                    r += p[0];
                    g += p[1];
                    b += p[2];
                }
            }
            let n = (s * s) as f32;
            println!(
                "  face {} center [{:.4}, {:.4}, {:.4}] avg [{:.4}, {:.4}, {:.4}]",
                f,
                c[0],
                c[1],
                c[2],
                r / n,
                g / n,
                b / n
            );
        }
    }
}
