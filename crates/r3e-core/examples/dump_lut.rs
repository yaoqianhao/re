fn main() {
    let n = 1024usize;
    let mut out = String::from("{\"size\":1024,\"pts\":[");
    // 与参考导出一致：gy 行在 GL 中 y 从底向上；我们的 LUT 行 y=0..1023 对应 v=roughness
    // 为做对比：按 gy 从 0..63 取 gl y = gy*16+8 → GL 的 v 坐标 = (y+0.5)/1024
    //                           gx 取 x = gx*16+8 → u = (x+0.5)/1024
    let mut first = true;
    for gy in 0..64 {
        for gx in 0..64 {
            let x = gx * 16 + 8;
            let y = gy * 16 + 8;
            let u = (x as f32 + 0.5) / n as f32;
            let v = (y as f32 + 0.5) / n as f32;
            let [a, b] = r3e_core::brdf_lut::brdf_lut_texel(u, v);
            if !first {
                out.push(',');
            }
            first = false;
            out.push_str(&format!("{a},{b}"));
        }
    }
    out.push_str("]}");
    std::fs::write("_ref/parity/_r3e_lut.json", out).unwrap();
    println!("wrote _ref/parity/_r3e_lut.json");
}
