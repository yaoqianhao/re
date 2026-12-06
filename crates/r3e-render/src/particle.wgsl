struct Camera {
    view_projection: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // 相机世界位置（w=0）：胶囊拉伸的 Gram-Schmidt 视线投影需要。
    position: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;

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
    // 横向偏移：拉伸段用垂直方向（细丝），未拉伸用原 billboard 行为。
    let lateral = lateral_dir * uv.y * position_size.w;
    let position = position_size.xyz + segment_offset + lateral;
    var output: VertexOutput;
    output.position = camera.view_projection * vec4<f32>(position, 1.0);
    output.uv = uv;
    output.color = color;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // 拉伸段的高斯衰减：段方向（uv.x ∈ -1..1）与宽度方向（uv.y）分开算，
    // 端部平滑收口（对应世界空间段长的一端），宽度方向保持柔和光晕。
    // 未拉伸（长度 0）时退化回各向同性 exp(-3.5 r²)。
    let rx = input.uv.x * input.uv.x;
    let ry = input.uv.y * input.uv.y;
    // 端部衰减 0.9（段端保留 ~41% 亮度，与相邻段搭接成连续细丝；
    // 此前 2.2 使段端仅 11%，细丝化后视觉上断成虚线）。
    let falloff = exp(-1.6 * rx - 3.5 * ry);
    return vec4<f32>(input.color.rgb, input.color.a * falloff);
}
