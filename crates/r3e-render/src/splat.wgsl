// 3D 高斯点云（`KHR_gaussian_splatting`，B8-b）。
//
// 分工：**所有投影数学都在 CPU**（`r3e_core::splat::project_covariance`）。
// 上传的每条实例已经把「椭圆中心」「3σ 半边」「屏幕空间逆协方差」「基色」「峰值 alpha」
// 算好，这里只剩三件事：
//   1. 顶点：把 [-1,1]² 的 quad 摊成 `half_extent` 大小的正方形；
//   2. 片元：`w = exp(-0.5 · dᵀ A d)`，`d` = 像素偏移；
//   3. 3σ 截断：`w < exp(-4.5)` 直接 discard。
//
// 为什么不在着色器里算投影：quad 尺寸与丢弃阈值必须**同源**（半边长 = 3σ，
// 阈值 = exp(-4.5)），只要有一个跑偏，椭圆边缘就会出现硬切口或空边。
// 放 CPU 上这两件事能用同一个单元判据钉住（`splat_tests.rs`）。

struct SplatView {
    // xy = 视口像素尺寸；zw 保留（uniform 16 字节对齐）
    size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: SplatView;

// 3σ 截断阈值：exp(-0.5 * 9)
const CUTOFF: f32 = 0.011109;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    // 全部 flat：这些量对每个 splat 恒定，插值只会引入误差
    @location(0) @interpolate(flat) center: vec2<f32>,
    @location(1) @interpolate(flat) inv_cov: vec3<f32>,
    @location(2) @interpolate(flat) color: vec3<f32>,
    @location(3) @interpolate(flat) alpha: f32,
}

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) center: vec2<f32>,
    @location(1) half_extent: f32,
    @location(2) alpha: f32,
    @location(3) inv_cov: vec3<f32>,
    @location(4) color: vec3<f32>,
) -> VertexOutput {
    // 两个三角形拼一个正方形（顺序无关，cull 已关）
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[vertex_index];
    // 像素坐标（左上原点、y 向下）→ NDC
    let pixel = center + corner * half_extent;
    let ndc = vec2<f32>(
        pixel.x / view.size.x * 2.0 - 1.0,
        1.0 - pixel.y / view.size.y * 2.0,
    );
    var out: VertexOutput;
    // z = 0、w = 1：本 pass 不带深度附件，深度值不参与任何判定
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.center = center;
    out.inv_cov = inv_cov;
    out.color = color;
    out.alpha = alpha;
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // 像素中心坐标（framebuffer，像素 (0,0) 的中心是 0.5）
    let d = input.clip.xy - input.center;
    let a = input.inv_cov.x;
    let b = input.inv_cov.y;
    let c = input.inv_cov.z;
    let quad = a * d.x * d.x + 2.0 * b * d.x * d.y + c * d.y * d.y;
    let weight = exp(-0.5 * quad);
    if (weight < CUTOFF) {
        // 3σ 之外：省掉一次混合带宽，也决定椭圆的硬边界位置
        discard;
    }
    let alpha = clamp(input.alpha * weight, 0.0, 1.0);
    // 预乘前向合成：src = (c·α, α)，dst 由管线状态取 OneMinusSrcAlpha
    return vec4<f32>(input.color * alpha, alpha);
}
