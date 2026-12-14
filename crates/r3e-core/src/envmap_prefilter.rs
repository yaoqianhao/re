//! GGX 镜面环境贴图预滤波核（对齐 Khronos `glTF-Sample-Renderer` `ibl_filtering.frag`）。
//!
//! 拆出独立模块原因：保持 `envmap.rs` 行数低于债务基线，同时把「GGX NDF 重要性采样 +
//! NdotL 加权 + Krivanek-Colbert Filtered Importance Sampling」集中一处，与 GPU 侧
//! `probe_conv.wgsl` 保持逐字同源（由 `g4_p2_gpu_conv_contract.rs` 锁住）。

use glam::Vec3;

use crate::envmap::{cube_face_dir, Cubemap, HdrImage, CUBE_FACES, PREFILTER_SAMPLES};

/// 盒式 2×2 下采样生成源立方体图 mip 链，供预滤波按样本 PDF 选层抑制高频 HDR 火萤。
pub(crate) fn build_source_mips(base: &Cubemap) -> Vec<Cubemap> {
    let mut chain = vec![base.clone()];
    while chain.last().unwrap().face_size() > 1 {
        let prev = chain.last().unwrap();
        let next_size = prev.face_size() / 2;
        let faces = (0..CUBE_FACES)
            .map(|f| {
                let src = prev.face(f);
                let mut px = Vec::with_capacity(next_size * next_size);
                for y in 0..next_size {
                    for x in 0..next_size {
                        let c00 = src.pixel(x * 2, y * 2);
                        let c10 = src.pixel(x * 2 + 1, y * 2);
                        let c01 = src.pixel(x * 2, y * 2 + 1);
                        let c11 = src.pixel(x * 2 + 1, y * 2 + 1);
                        px.push([
                            0.25 * (c00[0] + c10[0] + c01[0] + c11[0]),
                            0.25 * (c00[1] + c10[1] + c01[1] + c11[1]),
                            0.25 * (c00[2] + c10[2] + c01[2] + c11[2]),
                        ]);
                    }
                }
                HdrImage::new(next_size, next_size, px).expect("2x2 下采样尺寸与像素数自洽")
            })
            .collect();
        chain.push(Cubemap::new(next_size, faces).expect("2x2 下采样为 2 的幂且面数恒为 6"));
    }
    chain
}

fn sample_source_lod(chain: &[Cubemap], dir: Vec3, lod: f32) -> Vec3 {
    let max_lod = (chain.len() - 1) as f32;
    let clamped = lod.clamp(0.0, max_lod);
    let lo = clamped.floor() as usize;
    let hi = (lo + 1).min(chain.len() - 1);
    let frac = clamped - lo as f32;
    let a = chain[lo].sample_dir(dir);
    if lo == hi || frac <= 0.0 {
        a
    } else {
        a.lerp(chain[hi].sample_dir(dir), frac)
    }
}

/// GGX NDF（用于 Filtered Importance Sampling 的 PDF，对齐 `ibl_filtering.frag`）。
fn d_ggx_pdf(ndh: f32, alpha: f32) -> f32 {
    let a = ndh * alpha;
    let k = alpha / (1.0 - ndh * ndh + a * a).max(1e-8);
    k * k * std::f32::consts::FRAC_1_PI
}

/// 绕法线构造正交基：优先用 +Y 做参考，接近极点时换 +X，避免叉积退化。
fn tangent_frame(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() < 0.99 { Vec3::Y } else { Vec3::X };
    let tangent = up.cross(n).normalize();
    let bitangent = n.cross(tangent).normalize();
    (tangent, bitangent)
}

/// 单独一层：GGX NDF 重要性采样 + `NdotL` 加权 + PDF-LOD 过滤采样。
///
/// 采样序列与半角分布与 GPU 侧 `probe_conv.wgsl` 逐字同源：
/// `Hammersley(i, N)` → `cosθ = sqrt((1-u2)/(1+(α²-1)u2))` → `L = reflect(-N, H)` → `NdotL` 加权。
pub(crate) fn prefilter_level(source_mips: &[Cubemap], size: usize, roughness: f32) -> Cubemap {
    let inv = 2.0 / size as f32;
    let alpha = (roughness * roughness).max(1e-4);
    let a2 = alpha * alpha;
    let base_w = source_mips[0].face_size() as f32;
    let solid_num = 6.0 * base_w * base_w / PREFILTER_SAMPLES as f32;
    let mut faces = Vec::with_capacity(CUBE_FACES);
    for face in 0..CUBE_FACES {
        let mut pixels = Vec::with_capacity(size * size);
        for y in 0..size {
            for x in 0..size {
                let u = (x as f32 + 0.5) * inv - 1.0;
                let v = (y as f32 + 0.5) * inv - 1.0;
                let n = cube_face_dir(face, (u + 1.0) * 0.5, (v + 1.0) * 0.5);
                let (tangent, bitangent) = tangent_frame(n);
                let mut acc = Vec3::ZERO;
                let mut weight = 0.0_f32;
                for i in 0..PREFILTER_SAMPLES {
                    let u1 = i as f32 / PREFILTER_SAMPLES as f32;
                    let u2 = (i as u32).reverse_bits() as f32 * 2.328_306_4e-10;
                    let cos_theta = ((1.0 - u2) / (1.0 + (a2 - 1.0) * u2))
                        .clamp(0.0, 1.0)
                        .sqrt();
                    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
                    let phi = std::f32::consts::TAU * u1;
                    let h = tangent * (sin_theta * phi.cos())
                        + bitangent * (sin_theta * phi.sin())
                        + n * cos_theta;
                    let l = (2.0 * n.dot(h) * h - n).normalize();
                    let ndl = n.dot(l);
                    if ndl > 0.0 {
                        let pdf = (d_ggx_pdf(cos_theta, alpha) * 0.25).max(1e-8);
                        let lod = 0.5 * (solid_num / pdf).log2();
                        acc += sample_source_lod(source_mips, l, lod) * ndl;
                        weight += ndl;
                    }
                }
                let c = if weight > 0.0 {
                    acc / weight
                } else {
                    source_mips[0].sample_dir(n)
                };
                pixels.push([c.x, c.y, c.z]);
            }
        }
        faces.push(HdrImage::new(size, size, pixels).expect("预滤波层尺寸与像素数一致"));
    }
    Cubemap::new(size, faces).expect("预滤波层尺寸为 2 的幂且面数恒为 6")
}
