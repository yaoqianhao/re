// G4-P2 GPU compute：把运行时捕获的立方体六面预滤波成 specular mip 链。
//
// 与 `r3e-core::envmap::prefilter_level` 逐字同源（同一条 cosine-power 重要采样公式），
// 任何单边改动都会让 CPU 离线探针与 GPU 运行时探针在粗糙度过渡上不一致。
// 契约测试 `g4_p2_gpu_conv_contract.rs` 会逐条钉死下面的常量与公式文本。

struct ConvParams {
    // x = roughness, y = theta_power = 1/(exponent+1), z = 输出面边长, w = 采样数
    rough_size: vec4<f32>,
    // x = face 索引 (0..6), y = 源 cubemap 的 array index, zw 保留
    face_src: vec4<f32>,
};

@group(0) @binding(0) var t_src: texture_2d_array<f32>;
@group(0) @binding(1) var s_linear: sampler;
@group(0) @binding(2) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> params: ConvParams;

const PI: f32 = 3.141592653589793;
// 与 core::prefilter_level 相同的 golden ratio 增量。
const GOLDEN: f32 = 2.399963229728653; // PI * (3 - sqrt(5))

// core::cube_dir_face：方向 → 面索引 + 面内 uv（[0,1]）。
fn cube_dir_face(dir_in: vec3<f32>) -> vec3<f32> {
    var d = dir_in;
    if length(d) < 1e-6 { d = vec3<f32>(0.0, 1.0, 0.0); } else { d = normalize(d); }
    let ax = abs(d.x);
    let ay = abs(d.y);
    let az = abs(d.z);
    var face: f32;
    var sc: f32;
    var tc: f32;
    if ax >= ay && ax >= az {
        if d.x > 0.0 { face = 0.0; sc = -d.z / ax; tc = -d.y / ax; }
        else { face = 1.0; sc = d.z / ax; tc = -d.y / ax; }
    } else if ay >= az {
        if d.y > 0.0 { face = 2.0; sc = d.x / ay; tc = d.z / ay; }
        else { face = 3.0; sc = d.x / ay; tc = -d.z / ay; }
    } else if d.z > 0.0 {
        face = 4.0; sc = d.x / az; tc = -d.y / az;
    } else {
        face = 5.0; sc = -d.x / az; tc = -d.y / az;
    }
    return vec3<f32>(face, (sc + 1.0) * 0.5, (tc + 1.0) * 0.5);
}

// core::cube_face_dir：面索引 + 面内 uv → 方向（输出像素的半球法线）。
fn cube_face_dir(face: u32, u: f32, v: f32) -> vec3<f32> {
    let s = 2.0 * u - 1.0;
    let t = 2.0 * v - 1.0;
    var dir: vec3<f32>;
    switch face {
        case 0u: { dir = vec3<f32>(1.0, -t, -s); }
        case 1u: { dir = vec3<f32>(-1.0, -t, s); }
        case 2u: { dir = vec3<f32>(s, 1.0, t); }
        case 3u: { dir = vec3<f32>(s, -1.0, -t); }
        case 4u: { dir = vec3<f32>(s, -t, 1.0); }
        default: { dir = vec3<f32>(-s, -t, -1.0); }
    }
    return normalize(dir);
}

// core::tangent_frame：绕法线构造正交基，极点换参考轴避免叉积退化。
fn tangent_frame(n: vec3<f32>, tangent: ptr<function, vec3<f32>>, bitangent: ptr<function, vec3<f32>>) {
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) >= 0.99);
    *tangent = normalize(cross(up, n));
    *bitangent = cross(n, *tangent);
}

@compute @workgroup_size(8, 8)
fn conv(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = u32(params.rough_size.z);
    if gid.x >= size || gid.y >= size { return; }

    let inv = 2.0 / f32(size);
    let u = (f32(gid.x) + 0.5) * inv - 1.0;
    let v = (f32(gid.y) + 0.5) * inv - 1.0;
    let face = u32(params.face_src.x);
    let n = cube_face_dir(face, (u + 1.0) * 0.5, (v + 1.0) * 0.5);
    var tangent: vec3<f32>;
    var bitangent: vec3<f32>;
    tangent_frame(n, &tangent, &bitangent);
    let theta_power = params.rough_size.y;
    let samples = max(u32(params.rough_size.w), 1u);
    let src_layer = u32(params.face_src.y);

    // 与 core::prefilter_specular 一致：mip 0 是原图直接拷贝，不卷积。
    // roughness=0 即 mip 0（CPU 侧 mips.push(base.clone())）。
    if params.rough_size.x <= 0.0 {
        let direct = textureSampleLevel(
            t_src, s_linear, vec2<f32>((u + 1.0) * 0.5, (v + 1.0) * 0.5),
            src_layer, 0.0).rgb;
        textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(direct, 1.0));
        return;
    }

    var acc = vec3<f32>(0.0);
    for (var i = 0u; i < samples; i = i + 1u) {
        // 与 core::prefilter_level 同一分层抖动序列。
        let u1 = (f32(i) + 0.5) / f32(samples);
        let u2 = fract(f32(i) * GOLDEN / (2.0 * PI) + 0.5 / f32(samples));
        let theta = acos(pow(u1, theta_power));
        let phi = 2.0 * PI * u2;
        let l = tangent * (sin(theta) * cos(phi))
              + bitangent * (sin(theta) * sin(phi))
              + n * cos(theta);
        // 方向 → 源 cubemap 的面与 uv；采样 mip 0（捕获原图），源层 array index。
        let fduv = cube_dir_face(l);
        let uv = vec2<f32>(fduv.y, fduv.z);
        acc += textureSampleLevel(t_src, s_linear, uv, src_layer, 0.0).rgb;
    }
    let c = acc / f32(samples);
    textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(c, 1.0));
}
