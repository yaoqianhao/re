// 边技术原语库（P7）：SDF / 抗锯齿覆盖 / Fresnel / 噪声阈值。
//
// WGSL 没有 include 机制。本文件是四个纯函数的唯一真源；消费端 shader
// （ui.wgsl 等）内嵌同名同体的副本，由 `edge_common_contract.rs` 抽取函数体
// 归一化后逐字比对，任何单边修改都会让测试变红。做法与 fog_formula_parity 一致。
//
// 约束：
// * 只放纯函数，不声明任何 bind group / uniform / 入口点；
// * 不产生副作用，不采样纹理，不依赖调用端 State；
// * 参数与返回值只用基础标量 / 向量，便于跨 shader 搬运。

// ---------------------------------------------------------------------------
// E1 · 圆角矩形有符号距离场（radius = 0 即普通矩形，内部为负）
// 来源：ui.wgsl 原 rounded_box，P7 逐字搬运并改名。
// ---------------------------------------------------------------------------
fn edge_sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(radius, radius);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// ---------------------------------------------------------------------------
// E2 · 边缘覆盖率：dist < 0 内部 → 1，dist > 0 外部 → 0，±aa 内平滑过渡。
// 来源：ui.wgsl 原内联式 `1.0 - smoothstep(-aa, aa, dist)`，P7 抽成函数。
// ---------------------------------------------------------------------------
fn edge_coverage(dist: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(-aa, aa, dist);
}

// ---------------------------------------------------------------------------
// E3 · Schlick Fresnel 近似（造边 RIM 的数学底座）。
// 来源：shader.wgsl 原 fresnel_schlick，P7 逐字搬运并改名。
// ---------------------------------------------------------------------------
fn edge_fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let c = clamp(1.0 - cos_theta, 0.0, 1.0);
    return f0 + (vec3<f32>(1.0) - f0) * pow(c, 5.0);
}

// ---------------------------------------------------------------------------
// E4 · 确定性噪声阈值：溶解 / 消融灼烧边的通用遮罩。
// 返回 [0,1]：threshold 以下为 0（烧穿），softness 控制过渡宽度。
// ---------------------------------------------------------------------------
fn edge_noise_threshold(p: vec2<f32>, threshold: f32, softness: f32) -> f32 {
    let h = fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
    return smoothstep(threshold - softness, threshold + softness, h);
}
