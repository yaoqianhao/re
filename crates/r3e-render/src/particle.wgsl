struct Camera {
    view_projection: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // 相机世界位置（w=0）：胶囊拉伸的 Gram-Schmidt 视线投影需要。
    position: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;

// CPU sprite 贴图路径：fs_main（旧路径）不使用本组，管线只含 group(0)；
// fs_main_textured（带贴图的 CPU 粒子）需要 group(1) 的贴图与采样器。
@group(1) @binding(0) var sprite_texture: texture_2d<f32>;
@group(1) @binding(1) var sprite_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
}

@vertex
fn vs_main(
    @builtin(vertex_index) vertex: u32,
    @location(0) position_size: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) stretch: vec4<f32>,
) -> VertexOutput {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let uv = corners[vertex];
    // 胶囊拉伸（FX-21A 体积雾路线）：quad 两端沿世界空间运动方向各移半长
    // ——方向先投影到相机平面（Gram-Schmidt 去视线分量），屏幕上段长正确
    // 且保持面向性。相邻样本的光晕互相补空，丝体呈连续带状而非串珠。
    // 未拉伸（stretch.w <= 0）时退回标准 billboard 圆片路径。
    var dir_projected = vec3<f32>(0.0);
    // 横向单位向量：未拉伸时用 right+up 保持原 billboard 行为（退化时
    // 两种路径像素级等价）；拉伸时改为 dir × to_cam——真正垂直于丝方向、
    // 仍在相机平面内，避免 right+up 的 45° 斜向膨胀把细丝撑成宽羽毛。
    var lateral_dir = camera.right.xyz + camera.up.xyz;
    if stretch.w > 0.0 {
        let dir = vec3<f32>(stretch.xyz);
        let to_cam = normalize(camera.position.xyz - position_size.xyz);
        let tangential = dir - to_cam * dot(dir, to_cam);
        let tangent_length = length(tangential);
        if tangent_length > 1.0e-4 {
            dir_projected = tangential / tangent_length;
            lateral_dir = cross(dir_projected, to_cam);
        }
    }
    let half_length = stretch.w * 0.5;
    // 端点位移：quad 的 4 个角按 uv.x ∈ {-1,+1} 沿段方向偏移半长。
    let segment_offset = dir_projected * half_length * uv.x;
    // 横向偏移：拉伸段用垂直方向（细丝）；未拉伸必须用 right/up 两个轴，
    // 否则 quad 四点共线、面积为零，普通 sprite 永远画不出来。
    var lateral = (camera.right.xyz * uv.x + camera.up.xyz * uv.y) * position_size.w;
    if stretch.w > 0.0 {
        lateral = lateral_dir * uv.y * position_size.w;
    }
    let position = position_size.xyz + segment_offset + lateral;
    var output: VertexOutput;
    output.position = camera.view_projection * vec4<f32>(position, 1.0);
    output.uv = uv;
    output.color = color;
    return output;
}

// sprite 形状衰减：拉伸段按段方向/宽度方向分开算，未拉伸退化为各向同性圆。
fn sprite_falloff(uv: vec2<f32>) -> f32 {
    let rx = uv.x * uv.x;
    let ry = uv.y * uv.y;
    // 端部衰减 0.9（段端保留 ~41% 亮度，与相邻段搭接成连续细丝；
    // 此前 2.2 使段端仅 11%，细丝化后视觉上断成虚线）。
    return exp(-1.6 * rx - 3.5 * ry);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // 拉伸段的高斯衰减：段方向（uv.x ∈ -1..1）与宽度方向（uv.y）分开算，
    // 端部平滑收口（对应世界空间段长的一端），宽度方向保持柔和光晕。
    // 未拉伸（长度 0）时退化回各向同性 exp(-3.5 r²)。
    let falloff = sprite_falloff(input.uv);
    return vec4<f32>(input.color.rgb, input.color.a * falloff);
}

// 边技术原语 E5（P8）：quad 四边羽化，函数体逐字来自 edge_common.wgsl 真源，
// 由 edge_common_contract.rs 锁定；只用于 fs_main_textured，无贴图粒子不受影响。
fn edge_quad_feather(uv: vec2<f32>, feather: f32) -> f32 {
    let edge_dist = 1.0 - max(abs(uv.x), abs(uv.y));
    return smoothstep(0.0, feather, edge_dist);
}

// 带贴图的 CPU sprite（方案 C 逐点雾）：贴图 alpha × 圆形软边 × 粒子 tint。
// 贴图用 uv ∈ [-1,1] 映射到 [0,1]，与本引擎 gpu_particle.wgsl 的软雾口径一致。
// P8 修边：乘 edge_quad_feather 把 quad 四边 alpha 压到 0，消除贴图方形拼块。
const TEXTURED_EDGE_FEATHER: f32 = 0.12;
@fragment
fn fs_main_textured(input: VertexOutput) -> @location(0) vec4<f32> {
    let tex_uv = input.uv * 0.5 + vec2<f32>(0.5, 0.5);
    let texel = textureSample(sprite_texture, sprite_sampler, tex_uv);
    let falloff = sprite_falloff(input.uv);
    let edge_mask = edge_quad_feather(input.uv, TEXTURED_EDGE_FEATHER);
    return vec4<f32>(
        input.color.rgb * texel.rgb,
        input.color.a * texel.a * falloff * edge_mask,
    );
}
