// 完全版透射：scene_snapshot 的 mip 链生成（2x2 box downsample）。
// 每次 dispatch 从 src_mip 采样，写入 dst_mip；逐层调用即可生成完整链。
// 粗糙透射按 roughness 选 mip，得到模糊的背景折射（B-5）。

struct MipParams {
    // x = src 宽度, y = src 高度, z = dst 宽度, w = dst 高度
    src_dst: vec4<f32>,
    // x = 高斯 sigma（纹素单位），yzw 保留
    sigma: vec4<f32>,
};

@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_linear: sampler;
@group(0) @binding(2) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> params: MipParams;

@compute @workgroup_size(8, 8)
fn downsample(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dw = u32(params.src_dst.z);
    let dh = u32(params.src_dst.w);
    if gid.x >= dw || gid.y >= dh { return; }

    // 5-tap 高斯 downsample（中心 0.4 + 四邻各 0.15），半径随层增长。
    let uv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(f32(dw), f32(dh));
    let texel = vec2<f32>(f32(params.src_dst.x), f32(params.src_dst.y));
    let off = vec2<f32>(params.sigma.x) / texel;
    var acc = textureSampleLevel(t_src, s_linear, uv, 0.0).rgb * 0.4;
    acc += textureSampleLevel(t_src, s_linear, uv + vec2<f32>( off.x, 0.0), 0.0).rgb * 0.15;
    acc += textureSampleLevel(t_src, s_linear, uv + vec2<f32>(-off.x, 0.0), 0.0).rgb * 0.15;
    acc += textureSampleLevel(t_src, s_linear, uv + vec2<f32>(0.0,  off.y), 0.0).rgb * 0.15;
    acc += textureSampleLevel(t_src, s_linear, uv + vec2<f32>(0.0, -off.y), 0.0).rgb * 0.15;
    textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(acc, 1.0));
}
