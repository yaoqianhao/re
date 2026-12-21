//! GGX 镜面环境贴图预滤波核（对齐 Khronos `glTF-Sample-Renderer` `ibl_filtering.frag`）。
//!
//! 拆出独立模块原因：保持 `envmap.rs` 行数低于债务基线，同时把「GGX NDF 重要性采样 +
//! NdotL 加权 + Krivanek-Colbert Filtered Importance Sampling」集中一处，与 GPU 侧
//! `probe_conv.wgsl` 保持逐字同源（由 `g4_p2_gpu_conv_contract.rs` 锁住）。

use glam::Vec3;

use crate::envmap::{
    cube_face_dir, Cubemap, HdrImage, CUBE_FACES, PREFILTER_SAMPLES, REFERENCE_PREFILTER_SAMPLES,
};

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
    // lod 归一化项必须与参考同口径（1024 样本），见
    // `REFERENCE_PREFILTER_SAMPLES` 的注释：用本地采样数会把整体 lod 推高一档。
    let solid_num = 6.0 * base_w * base_w / REFERENCE_PREFILTER_SAMPLES;
    // 输出先摊平成 `CUBE_FACES × size²` 的连续缓冲，再按**整面**切段并行。
    // 面内（逐像素）不切：面数恒为 6，切面已经能吃满多核，面内再切只增加线程开销。
    let mut pixels = vec![[0.0_f32; 3]; CUBE_FACES * size * size];
    let face_stride = size * size;
    crate::parallel::parallel_slices(&mut pixels, face_stride, |start, part| {
        // `min_chunk = face_stride` 保证段界必然落在面边界上，这里整除成立。
        for (face, face_px) in (start / face_stride..).zip(part.chunks_mut(face_stride)) {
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
                    face_px[y * size + x] = [c.x, c.y, c.z];
                }
            }
        }
    });
    assemble_faces(size, pixels)
}

/// 把「六面 × size²」的扁平像素缓冲收成 `Cubemap`。
///
/// 每一步 `expect` 都是对**内部**不变量的断言（缓冲区长度由本模块自己按
/// `CUBE_FACES * size²` 分配），失败只可能是代码写错，不是用户输入问题。
fn assemble_faces(size: usize, pixels: Vec<[f32; 3]>) -> Cubemap {
    let face_stride = size * size;
    let faces = pixels
        .chunks(face_stride)
        .map(|face| HdrImage::new(size, size, face.to_vec()).expect("预滤波层尺寸与像素数一致"))
        .collect::<Vec<_>>();
    debug_assert_eq!(faces.len(), CUBE_FACES, "扁平缓冲必须恰好切成六面");
    Cubemap::new(size, faces).expect("预滤波层尺寸为 2 的幂且面数恒为 6")
}

/// 参考 `ibl_sampler.js` 的 `sheenSamplCount`（`cubeMapToSheen` 的 `u_sampleCount`）。
pub const SHEEN_PREFILTER_SAMPLES: usize = 64;

/// 参考 `ibl_sampler.js::mipmapLevels`：`floor(log2(textureSize)) + 1 - lowestMipLevel`
/// （`textureSize=256`、`lowestMipLevel=4` → 5）。`u_MipCount` 取的就是这个值，
/// `ibl.glsl::getIBLRadianceCharlie` 里 `lod = sheenRoughness * (mipCount - 1)`。
pub const SHEEN_MIP_LEVELS: u32 = 5;

/// `ibl_filtering.frag::D_Charlie(sheenRoughness, NdotH)`。
fn d_charlie(sheen_roughness: f32, n_dot_h: f32) -> f32 {
    let inv_r = 1.0 / sheen_roughness.max(1e-6);
    let sin2h = (1.0 - n_dot_h * n_dot_h).max(0.0);
    (2.0 + inv_r) * sin2h.powf(inv_r * 0.5) * (0.5 * std::f32::consts::FRAC_1_PI)
}

/// 单层 Charlie 预滤波环境（参考 `ibl_sampler.js::cubeMapToSheen` +
/// `ibl_filtering.frag::filterColor` 的 `cCharlie` 分支）。
///
/// 与 GGX 层的差别全在采样核：`Charlie(xi, roughness)` 用
/// `alpha = roughness²`、`sinθ = ξ₂^(alpha/(2·alpha+1))`、`pdf = D_Charlie(alpha,cosθ)/4`；
/// 卷积本身仍是 `L = reflect(-N,H)`、`NdotL` 加权、FIS 的 `lod`。
/// `u_width` 恒为**源立方体面边长**（参考写死 `textureSize=256`），不随目标层缩小。
pub(crate) fn sheen_level(source_mips: &[Cubemap], size: usize, roughness: f32) -> Cubemap {
    let inv = 2.0 / size as f32;
    let alpha = roughness * roughness;
    let base_w = source_mips[0].face_size() as f32;
    let solid_num = 6.0 * base_w * base_w / SHEEN_PREFILTER_SAMPLES as f32;
    let mut pixels = vec![[0.0_f32; 3]; CUBE_FACES * size * size];
    let face_stride = size * size;
    crate::parallel::parallel_slices(&mut pixels, size, |start, part| {
        let mut idx = start;
        for row in part.chunks_mut(size) {
            let face = idx / face_stride;
            let local_y = (idx % face_stride) / size;
            for (x, slot) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) * inv - 1.0;
                let v = (local_y as f32 + 0.5) * inv - 1.0;
                let n = cube_face_dir(face, (u + 1.0) * 0.5, (v + 1.0) * 0.5);
                let (tangent, bitangent) = tangent_frame(n);
                let mut acc = Vec3::ZERO;
                let mut weight = 0.0_f32;
                for i in 0..SHEEN_PREFILTER_SAMPLES {
                    let u1 = i as f32 / SHEEN_PREFILTER_SAMPLES as f32;
                    let u2 = (i as u32).reverse_bits() as f32 * 2.328_306_4e-10;
                    let sin_theta = u2.clamp(0.0, 1.0).powf(alpha / (2.0 * alpha + 1.0));
                    let cos_theta = (1.0 - sin_theta * sin_theta).max(0.0).sqrt();
                    let phi = std::f32::consts::TAU * u1;
                    let h = tangent * (sin_theta * phi.cos())
                        + bitangent * (sin_theta * phi.sin())
                        + n * cos_theta;
                    let l = (2.0 * n.dot(h) * h - n).normalize();
                    let ndl = n.dot(l);
                    if ndl > 0.0 {
                        let pdf = (d_charlie(alpha, cos_theta) * 0.25).max(1e-8);
                        let lod = if roughness == 0.0 {
                            0.0 // 参考：roughness=0 时 lod = u_lodBias，避免过糊
                        } else {
                            0.5 * (solid_num / pdf).log2()
                        };
                        acc += sample_source_lod(source_mips, l, lod) * ndl;
                        weight += ndl;
                    }
                }
                let c = if weight > 0.0 {
                    acc / weight
                } else {
                    acc / SHEEN_PREFILTER_SAMPLES as f32
                };
                *slot = [c.x, c.y, c.z];
            }
            idx += size;
        }
    });
    assemble_faces(size, pixels)
}

/// 参考 `ibl_sampler.js` 的 `lambertianSampleCount`。
pub const LAMBERTIAN_SAMPLES: usize = 2048;

/// 余弦加权半球单层（`ibl_filtering.frag` 的 `cLambertian` 分支）。
///
/// 与 GGX 分支的三处关键差异，任何一处抄错都会让漫反射整体偏暗：
/// 1. `cosθ = sqrt(1 - ξ₂)`、`sinθ = sqrt(ξ₂)`（余弦加权，**不是** GGX 的 α 映射）；
/// 2. `pdf = cosθ / π`（对立体角求导，不是 `/4`）；
/// 3. 采样结果**直接累加，不做 `NdotL` 加权**——参考注释写明
///    `NdotH`（朗伯余弦）、`1/pdf`（重要性采样补偿）、`1/π`（辐照度→辐亮度）
///    三项在余弦加权下逐项相消，所以只剩裸和；
/// 4. 最后除以 `sampleCount`（不是权重和）：余弦加权下权重和数学上等于
///    `sampleCount`，但参考走的是显式除法，两条路径的浮点误差不同。
///
/// `lod` 由 Filtered Importance Sampling 决定：`0.5·log2(6w²/(N·pdf))`，
/// 再叠加 `u_lodBias = 0`。因为 `pdf ∝ cosθ`，掠射样本自动取更糊的层。
pub(crate) fn lambertian_level(source_mips: &[Cubemap], size: usize) -> Cubemap {
    let inv = 2.0 / size as f32;
    let base_w = source_mips[0].face_size() as f32;
    let solid_num = 6.0 * base_w * base_w / LAMBERTIAN_SAMPLES as f32;
    // 按**整行**切段而不是按面：面只有 6 个，吃不满 28 核（实测并行后仍要 10s）。
    // 每行 `size` 个纹素只依赖该行的 `y`，段界落在行边界上，结果逐位不变。
    let mut pixels = vec![[0.0_f32; 3]; CUBE_FACES * size * size];
    let face_stride = size * size;
    crate::parallel::parallel_slices(&mut pixels, size, |start, part| {
        let mut idx = start;
        for row in part.chunks_mut(size) {
            let face = idx / face_stride;
            let local_y = (idx % face_stride) / size;
            for (x, slot) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) * inv - 1.0;
                let v = (local_y as f32 + 0.5) * inv - 1.0;
                let n = cube_face_dir(face, (u + 1.0) * 0.5, (v + 1.0) * 0.5);
                let (tangent, bitangent) = tangent_frame(n);
                let mut acc = Vec3::ZERO;
                for i in 0..LAMBERTIAN_SAMPLES {
                    let u1 = i as f32 / LAMBERTIAN_SAMPLES as f32;
                    let u2 = (i as u32).reverse_bits() as f32 * 2.328_306_4e-10;
                    // 余弦加权半球：cosθ = sqrt(1-ξ₂)，sinθ = sqrt(ξ₂)
                    let cos_theta = (1.0 - u2).max(0.0).sqrt();
                    let sin_theta = u2.max(0.0).sqrt();
                    let phi = std::f32::consts::TAU * u1;
                    let dir = tangent * (sin_theta * phi.cos())
                        + bitangent * (sin_theta * phi.sin())
                        + n * cos_theta;
                    // pdf = cosθ / π；lod 见 computeLod
                    let pdf = (cos_theta * std::f32::consts::FRAC_1_PI).max(1e-8);
                    let lod = 0.5 * (solid_num / pdf).log2();
                    // 直接累加：朗伯余弦 / 1/π / 1/pdf 三项相消
                    acc += sample_source_lod(source_mips, dir.normalize(), lod);
                }
                let c = acc / LAMBERTIAN_SAMPLES as f32;
                *slot = [c.x, c.y, c.z];
            }
            idx += size;
        }
    });
    assemble_faces(size, pixels)
}
