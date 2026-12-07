// 连续三角带拖尾 shader（方案 C）。
// 顶点已按时间顺序、每点两片（side=-1/+1）上传；此处把半宽沿相机平面展开。
// 加法混合由管线状态负责；片元只做横向柔化（中心亮、边缘淡出）。

struct Camera {
    view_projection: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    position: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) side: f32,
}

@vertex
fn vs_main(
    @location(0) position_size: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) tangent_side: vec4<f32>,
) -> VertexOutput {
    let to_cam = normalize(camera.position.xyz - position_size.xyz);
    let raw_tangent = tangent_side.xyz;
    // 切向投影到相机平面（Gram-Schmidt 去视线分量），横向 = 切向 × 视线。
    // 这样带宽始终在屏幕平面内，不随相机角度塌缩；静止点（切向 0）用
    // camera.up 退化成竖直带，仍有可见宽度。
    var tangent = raw_tangent - to_cam * dot(raw_tangent, to_cam);
    if length(tangent) < 1.0e-4 {
        tangent = camera.up.xyz - to_cam * dot(camera.up.xyz, to_cam);
    }
    tangent = normalize(tangent);
    let lateral = normalize(cross(tangent, to_cam));
    let world = position_size.xyz + lateral * (tangent_side.w * position_size.w);
    var output: VertexOutput;
    output.position = camera.view_projection * vec4<f32>(world, 1.0);
    output.color = color;
    output.side = tangent_side.w;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // 横向柔化：中心 1，边缘 exp(-2.2)≈0.11。沿带方向连续（无端部衰减），
    // 相邻段共享顶点 → 消除胶囊 sprite 的串珠感。
    // 全局增益 0.5：连续带无端部衰减、相邻段不重叠，同等资产参数下比胶囊串
    // 累计更多能量；统一压回避免过曝，让 additive 光晕仍保留层次。
    let falloff = exp(-2.2 * input.side * input.side) * 0.62;
    return vec4<f32>(input.color.rgb, input.color.a * falloff);
}
