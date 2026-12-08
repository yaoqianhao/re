// 边技术原语库（P7 起）：SDF / 抗锯齿覆盖 / Fresnel / 噪声阈值 / quad 边缘羽化 /
// 造边 RIM / 深度描边。
//
// WGSL 没有 include 机制。本文件是这些纯函数的唯一真源；消费端 shader
// （ui.wgsl / particle.wgsl 等）内嵌同名同体的副本，由 `edge_common_contract.rs`
// 抽取函数体归一化后逐字比对，任何单边修改都会让测试变红。
// 做法与 fog_formula_parity 一致。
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

// ---------------------------------------------------------------------------
// E5 · quad 四边羽化（P8）：修掉贴图粒子 sprite 的方形拼块。
// uv ∈ [-1,1]，到最近边的有符号距离 = 1 - max(|uv.x|, |uv.y|)：
// 四边处为 0（遮罩 0），内部为正，feather 内平滑过渡到 1。
// P8 接入 particle.wgsl 的 fs_main_textured，只影响带贴图粒子路径。
// ---------------------------------------------------------------------------
fn edge_quad_feather(uv: vec2<f32>, feather: f32) -> f32 {
    let edge_dist = 1.0 - max(abs(uv.x), abs(uv.y));
    return smoothstep(0.0, feather, edge_dist);
}

// ---------------------------------------------------------------------------
// E6 · 造边 RIM 因子（P9）：Fresnel 的掠射角项标量化。
// cos_theta = dot(n, v)，正对时为 1（因子 0），掠射时趋近 0（因子 1）。
// power 控制收束锐度。E3 的 (1-f0) 幂律形状在此标量化，便于当遮罩叠加。
// ---------------------------------------------------------------------------
fn edge_apply_rim(cos_theta: f32, power: f32) -> f32 {
    let c = clamp(1.0 - cos_theta, 0.0, 1.0);
    return pow(c, max(power, 1e-4));
}

// ---------------------------------------------------------------------------
// E7 · 深度描边信号（P9）：中心像素与四邻的深度差，归一化成 [0,1] 边强度。
// depth ∈ [0,1] 非线性深度；直接比较相邻差，threshold 以下视为 0。
// 用 max 聚合四邻，保证任意方向出现断崖都能检出。
// ---------------------------------------------------------------------------
fn edge_depth_outline(center: f32, n: f32, s: f32, e: f32, w: f32, threshold: f32) -> f32 {
    let d = max(max(abs(center - n), abs(center - s)), max(abs(center - e), abs(center - w)));
    return smoothstep(threshold, threshold * 2.0, d);
}

// ---------------------------------------------------------------------------
// E8 · 消融灼烧带（P10）：溶解边缘的窄带强度。
// mask ∈ [0,1] 是 E4 噪声覆盖率；threshold 是溶解阈值。返回 [0,1]：
// 刚要被烧穿的一侧最亮，远离阈值归 0，形成灼烧发光边。
// ---------------------------------------------------------------------------
fn edge_burn_band(mask: f32, threshold: f32, width: f32) -> f32 {
    let d = abs(mask - threshold);
    let w = max(width, 1e-4);
    return 1.0 - smoothstep(0.0, w, d);
}

// ---------------------------------------------------------------------------
// E9 · 卡通硬边覆盖率（P10）：把软过渡重映射成阶梯。
// coverage ∈ [0,1]；steps=2 是两档硬边，steps=0/1 退化为直通。
// ---------------------------------------------------------------------------
fn edge_toon_coverage(coverage: f32, steps: f32) -> f32 {
    let n = max(floor(steps), 1.0);
    return floor(clamp(coverage, 0.0, 1.0) * n + 0.5) / n;
}

// ---------------------------------------------------------------------------
// E10 · quad 边缘距离 mask（P10 样例）：到最近边的归一化距离。
// uv ∈ [0,1]；边缘为 0、中心为 1。阈值从 0 推进到 1 时，边缘先被消融，
// 最后中心消失——实现「从边缘开始、逐渐向中心」的消融过程。
// ---------------------------------------------------------------------------
fn edge_inset_mask(uv: vec2<f32>) -> f32 {
    let d = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
    return clamp(d * 2.0, 0.0, 1.0);
}

// ---------------------------------------------------------------------------
// MDEX1 · 动态材质波形（D1）：归一化到 [-1,1] 的确定性波形。
// wave 编号：0 sine / 1 triangle / 2 saw / 3 pulse / 4 noise / 5 envelope。
// x 为已含相位的角变量；t 是归一化周期 [0,1)。
// ---------------------------------------------------------------------------
fn mdex_wave(wave: f32, x: f32) -> f32 {
    let t = fract(x / 6.2831853);
    switch u32(wave) {
        case 0u:  { return sin(x); }
        case 1u:  { return 1.0 - abs(t * 2.0 - 1.0) * 2.0; }
        case 2u:  { return t * 2.0 - 1.0; }
        case 3u:  { return step(0.5, t) * 2.0 - 1.0; }
        case 4u:  { return fract(sin(floor(t * 64.0) * 12.9898) * 43758.5453) * 2.0 - 1.0; }
        default:  {
            // envelope 一次性：只跑第一个周期，之后恒 0，不随 fract 重复爆发。
            let elapsed = x / 6.2831853;
            if elapsed >= 1.0 { return 0.0; }
            return exp(-4.0 * max(elapsed, 0.0));
        }
    }
}

// ---------------------------------------------------------------------------
// MDEX2 · 动态材质通道求值（D1）：通道 = (base, amp, speed, phase)。
// amp=0 且 speed=0 时直接返回 base —— 缺省零迁移的硬件保证。
// phase 整数部分 = 波形编号，小数部分 = 初始相位 [0,1)。
// ---------------------------------------------------------------------------
fn mdex_channel(ch: vec4<f32>, time: f32) -> f32 {
    if ch.y == 0.0 && ch.z == 0.0 {
        return ch.x;
    }
    let x = time * ch.z + fract(ch.w) * 6.2831853;
    return ch.x + ch.y * mdex_wave(floor(ch.w), x);
}

// ---------------------------------------------------------------------------
// MDEX3 · 色相旋转（D5）：对线性 RGB 做 YIQ 空间旋转。angle=0 时逐位直通。
// ---------------------------------------------------------------------------
fn mdex_hue_rotate(rgb: vec3<f32>, angle: f32) -> vec3<f32> {
    if angle == 0.0 {
        return rgb;
    }
    let c = cos(angle);
    let s = sin(angle);
    let yiq = vec3<f32>(
        dot(rgb, vec3<f32>(0.299, 0.587, 0.114)),
        dot(rgb, vec3<f32>(0.596, -0.274, -0.322)),
        dot(rgb, vec3<f32>(0.211, -0.523, 0.312)),
    );
    let rotated = vec3<f32>(
        yiq.x,
        yiq.y * c - yiq.z * s,
        yiq.y * s + yiq.z * c,
    );
    return vec3<f32>(
        rotated.x + 0.956 * rotated.y + 0.621 * rotated.z,
        rotated.x - 0.272 * rotated.y - 0.647 * rotated.z,
        rotated.x - 1.106 * rotated.y + 1.703 * rotated.z,
    );
}

// ---------------------------------------------------------------------------
// MDEX4 · 触发时刻换算（D5）：把绝对时间映射到"自触发以来的时间"。
// trigger = f32::MIN 表示未触发，原样返回 now（行为与 D4 一致）。
// ---------------------------------------------------------------------------
fn mdex_triggered_time(now: f32, trigger: f32) -> f32 {
    if trigger <= -1.0e30 {
        return now;
    }
    return max(now - trigger, 0.0);
}

// ---------------------------------------------------------------------------
// G2 · UV transform：缩放 → 绕 uv 中心旋转 → 平移。
// transform = (offset.x, offset.y, rotation, 保留)。
// 缺省 (0,0,0) 时恒等：返回 uv，保证未配置的老场景逐像素一致。
// ---------------------------------------------------------------------------
fn mdex_uv_transform(uv: vec2<f32>, scale: vec2<f32>, transform: vec4<f32>) -> vec2<f32> {
    let centered = (uv - vec2<f32>(0.5, 0.5)) * scale;
    let a = transform.z;
    let c = cos(a);
    let s = sin(a);
    let rotated = vec2<f32>(centered.x * c - centered.y * s, centered.x * s + centered.y * c);
    return rotated + vec2<f32>(0.5, 0.5) + transform.xy;
}
