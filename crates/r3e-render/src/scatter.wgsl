// C-4：KHR_materials_scatter 体积模式屏幕空间扩散（Burley 剖面卷积）。
//
// 算法链（逐条对齐参考 `pbr.frag:657-691` + `punctual.glsl:206-267`）：
//   1. 参考的 `color += (singleScattering + diffuseScattering) * 门`：
//      单次散射在主 shader 里做（`shader_variants_inject::scatter`），
//      **多散射 = 屏幕空间卷积**在本 pass 做。
//   2. LUT pre-pass（`frame.rs` 编排）把散射材质的最终色写进 scatter_lut，
//      写法与参考一致：参考的 `getSubsurfaceScattering` 是
//      `mean(LUT) × multiscatterColor`，卷积对 RGB 线性，所以本仓把它
//      等价改写成「写 LUT 时先乘 multiscatterColor」（`u_camera.scatter_lut.x`
//      标志）。LUT 的 alpha 写的是 `pbr.frag:690` 的四道门，
//      清屏 0 → 非散射像素不被卷积采到。
//   3. 卷积：`Σ w·LUT / Σ w`，w = Burley 剖面
//      （`burley_eval(burley_setup(radius, 1.0), r)`，参考 `punctual.glsl:191-203`）。
//      **加法叠加**到 HDR（参考 `color +=` 也是加，不是相对中心的增量）。
//   4. 半径 ≤ 1 像素时按参考 `punctual.glsl:229-231` 直接返回中心样本
//      ——那是这些资产（attenuationDistance 亚像素）的主要分支，返回 0 会让
//      整个多散射项凭空消失。
//   5. 遮挡门：中心像素的主深度若比 LUT 深度近得多，说明被不透明物
//      盖住（LUT 独立深度看不到遮挡物），该像素不透出散射光。
//   6. 半径有 16 像素性能护栏。
//
// 非散射场景整个 pass 由宿主跳过（零迁移判据 2），本文件不会被加载绘制。

struct Params {
    // xy = 屏幕尺寸（像素），z = 世界半径（attenuationDistance × 强度），
    // w = 遮挡判据的 NDC 深度差
    screen_radius: vec4<f32>,
    // x = znear，y = zfar，z = tan(fov/2)，w = LUT alpha 门限
    proj: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(1) @binding(0) var t_lut: texture_2d<f32>;
// 主场景深度（深度预通道写入）：中心像素被遮挡物盖住时两次深度不一致 → 剔除。
@group(1) @binding(1) var t_depth: texture_depth_2d;
@group(1) @binding(2) var s_lut: sampler;
// LUT pre-pass 自己的深度（4× MSAA，只含散射几何），取 sample 0。
@group(1) @binding(3) var t_depth_scatter: texture_depth_multisampled_2d;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let q = p[vi];
    var out: VsOut;
    out.clip = vec4<f32>(q, 0.0, 1.0);
    out.uv = vec2<f32>(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5);
    return out;
}

// Burley 扩散剖面：d = l/s 已并入传入参数（宿主端换算不了逐像素 albedo，
// 统一中性 d；剖面形状与参考实现一致）。
fn burley_eval(d: f32, r: f32) -> f32 {
    let t = exp(-r / (3.0 * d));
    return (t * t * t + t) / (4.0 * d);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(params.screen_radius.xy);
    let pixel = vec2<i32>(in.clip.xy);
    let gate = params.proj.w;
    let center_lut = textureLoad(t_lut, pixel, 0);
    // 中心门：非散射像素（清屏 alpha=0）零输出——非散射区域本 pass 对 HDR
    // 逐像素零贡献（零迁移判据 2）。
    if (center_lut.a < gate) {
        return vec4<f32>(0.0);
    }
    let center_depth = textureLoad(t_depth_scatter, pixel, 0);
    // 遮挡门：中心像素的主深度若比散射表面近得多，说明被不透明物盖住
    // （LUT 独立深度看不到遮挡物），该像素不应透出散射光。
    let main_depth = textureLoad(t_depth, pixel, 0);
    if (center_depth - main_depth > params.screen_radius.w) {
        return vec4<f32>(0.0);
    }
    // NDC z (0..1) → 线性视深（directx 风格投影，与 Camera::projection 一致）。
    let zn = params.proj.x;
    let zf = params.proj.y;
    let view_z = zn * zf / max(zf - center_depth * (zf - zn), 1e-6);
    // 世界半径 → 像素半径：world_r 在视深 view_z 处覆盖的屏幕高度。
    let radius_px = min(
        params.screen_radius.z * (params.screen_radius.y * 0.5)
            / max(params.proj.z * view_z, 1e-6),
        // 性能护栏：16 像素半径 = 32×32 邻域（1024 采样/像素）上限。
        16.0,
    );
    // 参考 `punctual.glsl:229-231`：半径不足一个像素时，像素自身就是散射色
    // （`centerSample.rgb * diffuseColor`，而 LUT 已经预乘了 diffuseColor）。
    // 这些资产的 attenuationDistance 常在一两个像素量级，**这一支是主路径**。
    if (radius_px < 1.0) {
        return vec4<f32>(center_lut.rgb, 0.0);
    }
    // Burley 剖面尺度（`punctual.glsl:191-203`）：参考传 albedo = vec3(1.0)，
    // s = 1.9 - 1 + 3.5(1-0.8)^2 = 1.04；l = 0.25/π × radius，d = l/s。
    // radius 以像素进入剖面，r 也以像素计。
    let d_scale = (0.25 / 3.14159265) * radius_px / 1.04;

    var accum = vec3<f32>(0.0);
    var wsum = 0.0;
    let r_i = i32(ceil(radius_px));
    // 圆形核逐像素采样：步长 1 像素。不做深度带过滤——同材质不同深度的
    // 区域（耳→颅骨）正是扩散要走的路径，深度带会把它们误杀；
    // 背景渗入已由采样 alpha 门挡住。
    for (var dy: i32 = -r_i; dy <= r_i; dy = dy + 1) {
        for (var dx: i32 = -r_i; dx <= r_i; dx = dx + 1) {
            let sp = pixel + vec2<i32>(dx, dy);
            // 圆外不采样。
            let dist2 = f32(dx * dx + dy * dy);
            if (dist2 > radius_px * radius_px) {
                continue;
            }
            let s_lut_c = textureLoad(t_lut, clamp(sp, vec2<i32>(0), dims - 1), 0);
            // 采样门：采样点也必须是散射材质，否则背景/非散射色会被当扩散源。
            if (s_lut_c.a < gate) {
                continue;
            }
            let r = sqrt(dist2);
            let w = burley_eval(d_scale, r);
            accum = accum + s_lut_c.rgb * w;
            wsum = wsum + w;
        }
    }
    // 归一化邻域均值 = `diffuseScattering`（参考 `punctual.glsl:266`）。
    // 参考是 `color += l_color * 门`，所以这里是**加法**，不减中心值：
    // 「减中心 + 加权均值」会把表面色从结果里扣掉，球体因此发白透底。
    if (wsum <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(accum / wsum, 0.0);
}
