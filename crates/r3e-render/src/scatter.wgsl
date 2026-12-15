// C-4：KHR_materials_scatter 体积模式屏幕空间扩散（Burley 剖面卷积）。
//
// 算法链（对齐参考实现 pbr.frag getSubsurfaceScattering）：
//   1. 散射材质分区先由主管线画进 scatter_lut（RGB = 主 shader 颜色，
//      含 sc_gate = transmission × (1-metallic) 门控——非透射材质
//      正向散射能量为 0，LUT 上是背景清屏值）。
//   2. 本 pass 对 LUT 做屏幕空间 Burley 剖面卷积：
//      delta = strength × (Σ w·LUT / Σ w − LUT中心)，
//      与参考实现 mix(diffuse, scattered, strength) 等价——亮区（薄耳
//      透光）向暗区（厚颅骨）注入光，能量在材质内重排。
//      * burley_setup：s = 1.9 - albedo + 3.5(albedo-0.8)^2、
//        l = 0.25/π × radius、d = l/s；
//      * burley_eval(d, r) = (exp(-r/3d)^3 + exp(-r/3d)) / 4d；
//      * radius = attenuationDistance × scatterStrength（参考实现同源）。
//   3. 双材质门（参考实现 materialID 过滤的替代）：
//      * 中心门：LUT alpha（非散射像素清屏 0 / 散射材质 surface_alpha≈1）；
//      * 采样门：采样点同样必须过 alpha 门——背景/非散射色不进核。
//      两道门保证散射光只在材质内扩散，不渗到背景上。
//   4. 遮挡门：中心像素的主深度若比 LUT 深度近得多，说明被不透明物
//      盖住（LUT 独立深度看不到遮挡物），该像素不透出散射光。
//   5. 半径 < 1 像素时零输出；半径有 16 像素性能护栏。
//
// 非散射场景整个 pass 由宿主跳过（零迁移判据 2），本文件不会被加载绘制。

struct Params {
    // xy = 屏幕尺寸（像素），z = 世界半径（attenuationDistance × 强度），
    // w = 遮挡判据的 NDC 深度差
    screen_radius: vec4<f32>,
    // x = znear，y = zfar，z = tan(fov/2)，w = LUT alpha 门限
    proj: vec4<f32>,
    // x = 混合强度（scatterStrengthFactor），yzw = 保留
    mix_strength: vec4<f32>,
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
    if (radius_px < 1.0) {
        return vec4<f32>(0.0);
    }
    // Burley 剖面尺度：中性 albedo 0.5 → s ≈ 1.915，l = 0.25/π × radius，
    // d = l/s。radius 以像素为单位进入剖面，r 也以像素计。
    let d_scale = (0.25 / 3.14159265) * radius_px / 1.915;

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
    // 归一化邻域均值 − 中心：能量在材质内重排（不注入也不消灭总能量）。
    if (wsum <= 0.0) {
        return vec4<f32>(0.0);
    }
    let scattered = accum / wsum;
    let delta = params.mix_strength.x * (scattered - center_lut.rgb);
    return vec4<f32>(delta, 0.0);
}
