//! Split-Sum 环境 BRDF LUT（对齐 Khronos `glTF-Sample-Renderer` `ibl_filtering.frag` 的 `LUT()`）。
//!
//! 为什么必须**真算**而不是解析拟合：参考在 `getIBLGGXFresnel` 里对
//! `u_GGXLUT` 做 `texture(vec2(NdotV, roughness))`，用的是 1024² 纹理的
//! 数值积分结果（512 样本 Hammersley + `V_SmithGGXCorrelated`）。
//! r3e 之前用 Karis 移动近似 / UE4 拟合，在掠射角与中等粗糙度处会差几个百分点，
//! 而这类差异会直接落在模型高光上——逐像素比对里表现为「高光边缘整体偏移」。
//!
//! 纹理布局与参考一致：`u` 轴 = `NdotV`，`v` 轴 = `roughness`，
//! 输出 `rgb = (4A, 4B, 4·2π·C) / sampleCount`。GGX 分布下 `C` 恒为 0，
//! 所以只用 `rg` 两个通道——与参考 `f_ab = texture(...).rg` 完全对应。

use glam::Vec3;

/// 参考 `ibl_sampler.js` 的 `lutResolution`。
pub const BRDF_LUT_RESOLUTION: usize = 1024;

/// 参考 `sampleLut` 里硬编码的 `u_sampleCount = 512`（注意不是 `ggxSampleCount`）。
pub const BRDF_LUT_SAMPLES: usize = 512;

/// 参考 `resource_loader.js` 里 `assets/images/lut_sheen_E.png`（1024² 调色板 PNG，
/// `internalFormat = GL.R8` / `format = GL.RED`，LUTSampler = LINEAR/LINEAR/CLAMP）。
///
/// 这是 `albedoSheenScalingLUT(NdotV, sheenRoughness)` 的查表源：能量守恒用的
/// 「sheen 方向反照率」，由 Khronos 离线数值积分生成，**不是**运行时能重算的量。
/// `x = NdotV`、`y = sheenRoughness`，采样值 = `u8 / 255`。
///
/// 打包进 `build_brdf_lut` 的 `.a` 通道，与 GGX `.rg`、Charlie `.b` 共用一张
/// `Rgba16Float` 1024² 纹理（binding 11），避免新增常驻 sampled texture。
const SHEEN_E_LUT: &[u8] = include_bytes!("../assets/lut_sheen_E.bin");
const SHEEN_E_LUT_RESOLUTION: usize = 1024;

/// Hammersley 序列第 `i` 个点（对齐 `hammersley2d` / `radicalInverse_VdC`）。
fn hammersley2d(i: usize, n: usize) -> (f32, f32) {
    // radicalInverse_VdC：位反转后归一化
    let bits = (i as u32).reverse_bits();
    let u1 = i as f32 / n as f32;
    let u2 = bits as f32 * 2.328_306_4e-10;
    (u1, u2)
}

/// 按 GGX 分布生成半球样本方向（局部系，`N = (0,0,1)`），返回 `(方向, pdf_半角)`。
///
/// 逐项对齐 `ibl_filtering.frag` 的 `GGX(xi, roughness)`：
/// `alpha = roughness²`，`cosθ = sqrt((1-ξ₂)/(1+(α²-1)ξ₂))`，`pdf = D_GGX(cosθ, α)/4`。
/// 注意 `D_GGX` 的第二个参数是 **alpha**（不是 roughness），参考里的变量名容易误读。
fn ggx_sample(xi: (f32, f32), roughness: f32) -> (Vec3, f32) {
    let alpha = roughness * roughness;
    let u2 = xi.1.clamp(0.0, 1.0);
    let cos_theta = ((1.0 - u2) / (1.0 + (alpha * alpha - 1.0) * u2))
        .clamp(0.0, 1.0)
        .sqrt();
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let phi = std::f32::consts::TAU * xi.0;
    let dir = Vec3::new(sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta);
    // D_GGX(NdotH, alpha) / 4
    let a = cos_theta * alpha;
    let k = alpha / (1.0 - cos_theta * cos_theta + a * a).max(1e-8);
    let pdf = k * k * std::f32::consts::FRAC_1_PI * 0.25;
    (dir, pdf)
}

/// `V_SmithGGXCorrelated`（Filament 形式），逐字对齐参考。
///
/// 注意 `a2 = roughness⁴`：参考写 `pow(roughness, 4.0)`，不是 `roughness²`。
fn v_smith_ggx_correlated(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let a2 = roughness.powi(4);
    let ggx_v = n_dot_l * (n_dot_v * n_dot_v * (1.0 - a2) + a2).sqrt();
    let ggx_l = n_dot_v * (n_dot_l * n_dot_l * (1.0 - a2) + a2).sqrt();
    0.5 / (ggx_v + ggx_l).max(1e-8)
}

/// 按参考 `LUT()` 逐点积分出 `(A, B)`。
///
/// 返回 `(4A/N, 4B/N)`——参考的最终形式是 `vec3(4A, 4B, 4·2π·C)/N`，
/// GGX 分布下 `C` 恒 0，故只保留前两项。
pub fn brdf_lut_texel(n_dot_v: f32, roughness: f32) -> [f32; 2] {
    let ndv = n_dot_v.clamp(0.0, 1.0);
    let r = roughness.clamp(0.0, 1.0);
    // 球面视线向量 (sinφ, 0, cosφ)，宏表面法线恒指向 +Z
    let v = Vec3::new((1.0 - ndv * ndv).max(0.0).sqrt(), 0.0, ndv);
    let mut a = 0.0_f32;
    let mut b = 0.0_f32;
    let inv_n = 1.0 / BRDF_LUT_SAMPLES as f32;
    for i in 0..BRDF_LUT_SAMPLES {
        let (h, _pdf) = ggx_sample(hammersley2d(i, BRDF_LUT_SAMPLES), r);
        // L = reflect(-V, H)
        let l = (-v).reflect(h);
        let n_dot_l = l.z.clamp(0.0, 1.0);
        let n_dot_h = h.z.clamp(0.0, 1.0);
        let v_dot_h = v.dot(h).clamp(0.0, 1.0);
        if n_dot_l <= 0.0 || n_dot_h <= 1e-8 {
            continue;
        }
        let v_pdf = v_smith_ggx_correlated(ndv, n_dot_l, r) * v_dot_h * n_dot_l / n_dot_h;
        let fc = (1.0 - v_dot_h).powi(5);
        a += (1.0 - fc) * v_pdf;
        b += fc * v_pdf;
    }
    [4.0 * a * inv_n, 4.0 * b * inv_n]
}

/// `ibl_filtering.frag::D_Charlie(sheenRoughness, NdotH)`。
fn d_charlie(sheen_roughness: f32, n_dot_h: f32) -> f32 {
    let inv_r = 1.0 / sheen_roughness.max(1e-6);
    let cos2h = n_dot_h * n_dot_h;
    let sin2h = (1.0 - cos2h).max(0.0);
    (2.0 + inv_r) * sin2h.powf(inv_r * 0.5) * (0.5 * std::f32::consts::FRAC_1_PI)
}

/// `ibl_filtering.frag::V_Ashikhmin`（Filament 的 sheen 可见性项）。
fn v_ashikhmin(n_dot_l: f32, n_dot_v: f32) -> f32 {
    (1.0 / (4.0 * (n_dot_l + n_dot_v - n_dot_l * n_dot_v))).clamp(0.0, 1.0)
}

/// `ibl_filtering.frag::Charlie(xi, roughness)` 的半角方向（局部系，`N = (0,0,1)`）。
///
/// `alpha = roughness²` → `sinθ = ξ₂^(alpha/(2·alpha+1))`，
/// `pdf = D_Charlie(alpha, cosθ)/4`（LUT 积分不用 pdf，只借这个映射取样本方向）。
fn charlie_sample(xi: (f32, f32), roughness: f32) -> Vec3 {
    let alpha = roughness * roughness;
    let sin_theta = xi.1.clamp(0.0, 1.0).powf(alpha / (2.0 * alpha + 1.0));
    let cos_theta = (1.0 - sin_theta * sin_theta).max(0.0).sqrt();
    let phi = std::f32::consts::TAU * xi.0;
    Vec3::new(sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta)
}

/// 参考 `sampleCharlieLut()` 产出的 `u_CharlieLUT.b`。
///
/// `LUT(cCharlie)` 里 `C += V_Ashikhmin(NdotL,NdotV) · D_Charlie(roughness,NdotH) · NdotL · VdotH`，
/// 最终返回 `vec3(0, 0, 4·2π·C)/N`，着色器取 `.b`。
pub fn charlie_lut_texel(n_dot_v: f32, roughness: f32) -> f32 {
    let ndv = n_dot_v.clamp(0.0, 1.0);
    let r = roughness.clamp(0.0, 1.0);
    let v = Vec3::new((1.0 - ndv * ndv).max(0.0).sqrt(), 0.0, ndv);
    let mut c = 0.0_f32;
    for i in 0..BRDF_LUT_SAMPLES {
        let h = charlie_sample(hammersley2d(i, BRDF_LUT_SAMPLES), r);
        let l = (-v).reflect(h);
        let n_dot_l = l.z.clamp(0.0, 1.0);
        if n_dot_l <= 0.0 {
            continue;
        }
        let n_dot_h = h.z.clamp(0.0, 1.0);
        let v_dot_h = v.dot(h).clamp(0.0, 1.0);
        c += v_ashikhmin(n_dot_l, ndv) * d_charlie(r, n_dot_h) * n_dot_l * v_dot_h;
    }
    4.0 * std::f32::consts::TAU * c / BRDF_LUT_SAMPLES as f32
}

/// sheen E LUT 的一个纹素（最近邻取值，分辨率与生成 LUT 一致时即精确对应）。
fn sheen_e_lut_texel(x: usize, y: usize, resolution: usize) -> f32 {
    let sx = (x * SHEEN_E_LUT_RESOLUTION / resolution).min(SHEEN_E_LUT_RESOLUTION - 1);
    let sy = (y * SHEEN_E_LUT_RESOLUTION / resolution).min(SHEEN_E_LUT_RESOLUTION - 1);
    SHEEN_E_LUT[sy * SHEEN_E_LUT_RESOLUTION + sx] as f32 / 255.0
}

/// 生成完整的 `resolution²` LUT 像素（行优先，打包成 `rgba`）。
///
/// `u` 轴 = `NdotV`、`v` 轴 = `roughness`，与参考 `LUT(texCoord.x, texCoord.y)` 一致。
/// 四个通道：
/// * `.rg` = GGX split-sum（`sampleGGXLut` 的 A/B），
/// * `.b`  = Charlie BRDF LUT（`sampleCharlieLut` 的 `.b`），
/// * `.a`  = sheen E LUT（`albedoSheenScalingLUT`，x=NdotV、y=**sheen**Roughness）。
///
/// `.b` / `.a` 的 y 轴语义都是 sheen 粗糙度，与 `.rg` 的 y 轴（基础粗糙度）不同，
/// 但同一张纹理可以用不同的 v 采样两次，所以不必各占一个 binding。
///
/// 按行并行：1024² × 512 样本串行要 7.4s（本机 5950X 单核），
/// 而每行只依赖 `y`（即 roughness），行与行之间零共享 —— 分片后结果逐位不变。
pub fn build_brdf_lut(resolution: usize) -> Vec<[f32; 4]> {
    let n = resolution.max(2);
    let mut out = vec![[0.0_f32; 4]; n * n];
    // 按整行切段：每行只依赖 roughness（`y`），行间零共享，分片后逐位不变。
    crate::parallel::parallel_slices(&mut out, n, |start, part| {
        for (y, row) in (start / n..).zip(part.chunks_mut(n)) {
            // 纹素中心采样：与 GPU 的 texCoord 对齐
            let r = (y as f32 + 0.5) / n as f32;
            for (x, slot) in row.iter_mut().enumerate() {
                let ndv = (x as f32 + 0.5) / n as f32;
                let [a, b] = brdf_lut_texel(ndv, r);
                *slot = [a, b, charlie_lut_texel(ndv, r), sheen_e_lut_texel(x, y, n)];
            }
        }
    });
    out
}

#[test]
fn lut_matches_reference_landmarks() {
    // 期望值来自把参考 `ibl_filtering.frag::LUT()` 逐行移植到 Python 后跑出的数
    // （512 样本）。这些不是「理论值」，而是参考实现的实际输出——对齐口径时
    // 必须用它们，不能凭 A+B≈1 之类的直觉：GGX 分布下 A+B 随 roughness 单调下降
    // （r=0.25 → 0.99，r=1.0 → 0.45），这是 Fdez-Agüera 单散射模型本来就有的能量损失。
    let cases: [(f32, f32, f32, f32); 9] = [
        (0.02, 0.25, 0.44561, 0.47941),
        (0.5, 0.25, 0.95861, 0.03301),
        (1.0, 0.25, 0.99608, 0.00000),
        (0.02, 0.5, 0.78061, 0.17903),
        (0.5, 0.5, 0.83486, 0.02257),
        (1.0, 0.5, 0.91675, 0.00003),
        (0.02, 1.0, 0.89060, 0.03943),
        (0.5, 1.0, 0.44734, 0.00300),
        (1.0, 1.0, 0.30779, 0.00003),
    ];
    for (ndv, r, want_a, want_b) in cases {
        let [a, b] = brdf_lut_texel(ndv, r);
        assert!(
            (a - want_a).abs() < 2e-3,
            "NdotV={ndv} roughness={r}: A 期望 {want_a}，实得 {a}"
        );
        assert!(
            (b - want_b).abs() < 2e-3,
            "NdotV={ndv} roughness={r}: B 期望 {want_b}，实得 {b}"
        );
    }
    // 掠射角 B 必须大于正入射（菲涅尔在掠射处主导）
    let [_, b_grazing] = brdf_lut_texel(0.02, 0.5);
    let [_, b_normal] = brdf_lut_texel(1.0, 0.5);
    assert!(
        b_grazing > b_normal,
        "掠射角 B 应更大：{b_grazing} vs {b_normal}"
    );
}

#[test]
fn lut_values_are_finite_and_non_negative() {
    for r in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
        for ndv in [0.0_f32, 0.1, 0.5, 0.9, 1.0] {
            let [a, b] = brdf_lut_texel(ndv, r);
            assert!(a.is_finite() && b.is_finite() && a >= 0.0 && b >= 0.0);
        }
    }
}

#[test]
fn lut_resolution_and_layout() {
    let px = build_brdf_lut(8);
    assert_eq!(px.len(), 64);
    // 同一行（roughness 固定）左端 NdotV≈0 的 B 应大于右端
    let left = px[0];
    let right = px[7];
    assert!(
        left[1] >= right[1],
        "掠射角 B 应更大：{left:?} vs {right:?}"
    );
}

#[test]
fn charlie_lut_matches_reference_landmarks() {
    // 期望值来自把参考 `ibl_filtering.frag::LUT(cCharlie)` 逐行移植到 Python
    // 后跑出的数（512 样本 Hammersley + D_Charlie + V_Ashikhmin）。
    // 口径：返回 `4·2π·C/N`，即 `u_CharlieLUT.b`。
    let cases: [(f32, f32, f32); 6] = [
        (0.5, 0.6, 0.3420),
        (0.9, 0.6, 0.1023),
        (0.2, 0.6, 0.5764),
        (0.5, 0.0, 0.0000),
        (0.5, 1.0, 0.3812),
        (0.05, 0.6, 0.6817),
    ];
    for (ndv, r, want) in cases {
        let got = charlie_lut_texel(ndv, r);
        assert!(
            (got - want).abs() < 2e-3,
            "NdotV={ndv} roughness={r}: Charlie LUT .b 期望 {want}，实得 {got}"
        );
    }
    // sheen E LUT 是内嵌的 1024² 灰度表，打包在 `.a`：抽样点应与源 PNG 一致。
    assert_eq!(SHEEN_E_LUT.len(), 1024 * 1024);
    assert!((sheen_e_lut_texel(512, 614, 1024) - 0.522).abs() < 0.01);
    assert!((sheen_e_lut_texel(0, 0, 1024) - 0.925).abs() < 0.01);
}
