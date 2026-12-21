fn main() {
    for ndv in [0.02f32, 0.1, 0.3, 0.5, 0.7, 0.9, 0.99] {
        let [a, b] = r3e_core::brdf_lut::brdf_lut_texel(ndv, 1.0);
        println!("ndv={ndv:.2} r=1.0 A={a:.4} B={b:.4}");
    }
    println!("--- r=0.5 ---");
    for ndv in [0.05f32, 0.3, 0.5, 0.9] {
        let [a, b] = r3e_core::brdf_lut::brdf_lut_texel(ndv, 0.5);
        println!("ndv={ndv:.2} A={a:.4} B={b:.4}");
    }
}
