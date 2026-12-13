// splat 的显示域叠加（A-1）。
//
// 为什么这一步在 composite **之后**：`KHR_gaussian_splatting` 的 `colorSpace` 只有
// `srgb_rec709_display` / `lin_rec709_display` 两种，都是**显示空间**的颜色值 ——
// 它们描述的是「屏幕上最终该有多亮」，不是场景里的辐亮度。所以：
//
//   · 场景的 exposure / tonemap 只作用于三维几何，不该乘到 splat 上；
//   · 规范对最终 C 只要求 "MUST be either clamped or tonemapped in an
//     implementation-specific manner" —— 这里选 clamped（在 `splat_resolve.wgsl`
//     里已在声明空间钳过），于是 splat 不需要也不接受第二次色调映射。
//
// 于是 splat 变成一张显示域图层（与 UI 同层），composite 画完再 over 上去。
//
// 目标格式可能带 sRGB（surface / 截图离屏纹理都是 `config.format`）：硬件在混合前
// 把目标解码成线性、写完再编码，所以「显示域线性值 + 预乘 over」在两种格式下同义。

@group(0) @binding(0) var source: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // 一个盖住整个视口的大三角形：(-1,1) (3,1) (-1,-3)
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_overlay(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // 显示域纹理里已经是「合成后的颜色 × 累计 alpha」，原样交出去 ——
    // 管线状态 (src = One, dst = 1 − src.a) 就是一次 over，不需要再动数值。
    return textureLoad(source, vec2<i32>(position.xy), 0);
}
