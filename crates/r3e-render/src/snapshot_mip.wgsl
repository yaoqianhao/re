// 完全版透射：scene_snapshot 的 mip 链生成（separable 高斯 downsample）。
// 每层两次 dispatch：水平（src→tmp）+ 垂直（tmp→dst），5-tap 标准高斯权重。
// 粗糙透射按 roughness 选 mip，得到模糊的背景折射（B-5）。

struct MipParams {
    // x = src 宽度, y = src 高度, z = dst 宽度, w = dst 高度
    src_dst: vec4<f32>,
    // x = 高斯 sigma（纹素单位）, y = 方向（0=水平, 1=垂直）, zw 保留
    sigma_dir: vec4<f32>,
};

@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_linear: sampler;
@group(0) @binding(2) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> params: MipParams;

// 标准 5-tap 高斯：[0.0625, 0.25, 0.375, 0.25, 0.0625]（σ=1）。
fn gaussian_5(uv: vec2<f32>, step: vec2<f32>) -> vec3<f32> {
    var acc = textureSampleLevel(t_src, s_linear, uv, 0.0).rgb * 0.375;
    acc += textureSampleLevel(t_src, s_linear, uv + step, 0.0).rgb * 0.25;
    acc += textureSampleLevel(t_src, s_linear, uv - step, 0.0).rgb * 0.25;
    acc += textureSampleLevel(t_src, s_linear, uv + step * 2.0, 0.0).rgb * 0.0625;
    acc += textureSampleLevel(t_src, s_linear, uv - step * 2.0, 0.0).rgb * 0.0625;
    return acc;
}

@compute @workgroup_size(8, 8)
fn downsample_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dw = u32(params.src_dst.z);
    let dh = u32(params.src_dst.w);
    if gid.x >= dw || gid.y >= dh { return; }
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(f32(dw), f32(dh));
    let texel = vec2<f32>(f32(params.src_dst.x), f32(params.src_dst.y));
    let step = vec2<f32>(params.sigma_dir.x, 0.0) / texel;
    textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(gaussian_5(uv, step), 1.0));
}

@compute @workgroup_size(8, 8)
fn downsample_v(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dw = u32(params.src_dst.z);
    let dh = u32(params.src_dst.w);
    if gid.x >= dw || gid.y >= dh { return; }
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(f32(dw), f32(dh));
    let texel = vec2<f32>(f32(params.src_dst.x), f32(params.src_dst.y));
    let step = vec2<f32>(0.0, params.sigma_dir.x) / texel;
    textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(gaussian_5(uv, step), 1.0));
}
