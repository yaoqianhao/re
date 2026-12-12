// splat 的合成后处理（`KHR_gaussian_splatting`，B8-c）。
//
// 为什么要多这一步：规范写得很硬 ——
//   "all intermediate rendering steps (including but not limited to alpha blending)
//    MUST be performed before any color gamut or transfer function conversions."
//
// 也就是说 `srgb_rec709_display` 的 splat 必须**在 sRGB 域里做 alpha 混合**，
// 混完再统一解码成线性。所以 splat 先画进自己的一张 Rgba16Float 目标（值是声明
// 空间里的预乘结果），再由这里逐像素「反预乘 → 解码 → 重新预乘」写进线性 HDR。
//
// 反预乘看着危险（alpha≈0 时除法会炸），但输出要再乘回 alpha：
// 分母用 1e-5 兜底，误差在 alpha≈0 的地方被乘掉了。

struct ResolveConfig {
    // x = 0 → srgb_rec709_display（要解码）；1 → lin_rec709_display（不用解码）
    params: vec4<u32>,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> config: ResolveConfig;

fn srgb_to_linear_channel(c: f32) -> f32 {
    let v = clamp(c, 0.0, 1.0);
    if (v <= 0.04045) {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // 一个盖住整个视口的大三角形：(-1,1) (3,1) (-1,-3)
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = textureLoad(source, vec2<i32>(position.xy), 0);
    let alpha = clamp(texel.a, 0.0, 1.0);
    // 合成域里的颜色 = 预乘结果 / 累计 alpha。前向合成累加出来的 alpha 恰好是
    // `1 − Π(1−α_i)`（望远镜求和），所以这一次除法得到的就是规范意义上的
    // 「合成后的颜色」。
    let composed = texel.rgb / max(texel.a, 1e-5);
    var linear = composed;
    if (config.params.x == 0u) {
        linear = vec3<f32>(
            srgb_to_linear_channel(composed.r),
            srgb_to_linear_channel(composed.g),
            srgb_to_linear_channel(composed.b),
        );
    }
    // 权重和是 1 的凸组合，理论上已在 [0,1]；钳一次只为兜住 f16 的累计误差
    return vec4<f32>(clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0)) * alpha, alpha);
}
