fn main() {
    let b = std::fs::read("_ref/parity/Cannon_Exterior.hdr").unwrap();
    let img = r3e_core::envmap::decode_radiance(&b).unwrap();
    let mut m = 0.0f32;
    for p in img.pixels() {
        for c in p {
            if *c > m {
                m = *c;
            }
        }
    }
    println!("max={m} size={}x{}", img.width(), img.height());
}
