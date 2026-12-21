//! HDR 环境图（等距柱状 / 立方体六面）到预滤波反射探针的 CPU 实现。
//!
//! 扩展十二给引擎装上了「SH 9 系数 + 解析天空」的轻量 IBL：不需要 cubemap，
//! 但高频反射（光滑金属里能看到的天空轮廓、窗户、地面层次）被彻底抹平。
//! 本模块补上高清反射所需的三件事，且全部是纯 CPU、零 wgpu 依赖：
//!
//! * [`decode_radiance`]：Radiance `.hdr`（RGBE / 新旧两种扫描行编码）解码为
//!   [`HdrImage`]（线性 f32，未做色调映射）；
//! * [`equirect_to_cubemap`]：等距柱状图按方向重采样成六面立方体图，
//!   六面顺序与 WebGPU / DirectX 一致（+X, -X, +Y, -Y, +Z, -Z）；
//! * [`prefilter_specular`]：按粗糙度分层做余弦幂卷积，生成镜面 mip 链；
//!   [`mip_for_roughness`] 给出「粗糙度 → mip」的映射，shader 侧逐位照抄同一公式；
//! * [`Cubemap::project_irradiance`]：带立体角权重的球谐投影，给出与
//!   [`crate::env::Sh9`] 完全同构的漫反射辐照度系数。
//!
//! 约定（与 `env.rs` 一致）：颜色是线性辐亮度，不做 sRGB 解码、不做曝光；
//! 方向一律世界空间单位向量，+Y 朝上；面内 `u` 向右、`v` 向下（图像行方向）。

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::env::{sh_basis, Sh9, SH_COEFFICIENTS};
use crate::material::DEFAULT_ROUGHNESS;

/// 立方体面数。
pub const CUBE_FACES: usize = 6;

/// 单面边长上限（像素）。2048² × 6 面 × 4 字节 ≈ 100 MB，这里刻意压到 1024。
pub const MAX_CUBE_FACE_SIZE: usize = 1024;

/// 默认单面边长。128 面再往上对镜面反射的可见收益快速衰减，但 CPU 预滤波成本线性涨。
pub const DEFAULT_CUBE_FACE_SIZE: usize = 128;

/// 镜面 mip 链默认层数：6 层 = 128, 64, 32, 16, 8, 4。
pub const DEFAULT_SPECULAR_MIPS: u32 = 6;

/// 镜面 mip 链层数上限（GPU 上限内，且保证最小面 1×1 时有意义）。
pub const MAX_SPECULAR_MIPS: u32 = 10;

/// 预滤波时每像素的余弦幂重要采样数。层越小采样数不变，总成本仍随面积 4 倍递减。
///
/// 32 是**成本旋钮**，不是口径旋钮：它决定「算多准」（蒙特卡洛噪声幅度），
/// 不该改变「采到哪一层」。参考实现用 1024，CPU 侧按 32 跑是为了让
/// `mip 5 层 × 256²` 在 0.3s 内完成（1024 会是 ~9.5s）。
///
/// 因此 lod 公式里的 `solid_num` 必须用 [`REFERENCE_PREFILTER_SAMPLES`]，
/// 而不是这个值——否则每降一次采样数，整体 lod 就被整体推高一档，
/// 低仰角区域全被夹到最小层，天空梯度被压平。
pub const PREFILTER_SAMPLES: usize = 32;

/// 参考实现（`ibl_sampler.js` 的 `ggxSampleCount`）的采样数。
///
/// 只用于 `Krivanek-Colbert` 的 lod 归一化项 `6·width²/(sampleCount·pdf)`：
/// 这一项是「样本立体角 vs 纹素立体角」的比值，参考用 1024 得到的目标模糊度
/// 必须被复现，与本地实际积分都少次采样无关。
pub const REFERENCE_PREFILTER_SAMPLES: f32 = 1024.0;

/// 环境图尺寸上限（宽 × 高），挡住恶意超大分辨率把内存吃光。
pub const MAX_EQUIRECT_PIXELS: usize = 64 * 1024 * 1024;

/// RGBE 解码的指数偏置：`value = mantissa * 2^(e - 136)`。
const RGBE_BIAS: f32 = 136.0;

/// 线性 f32 的等距柱状环境图。
#[derive(Debug, Clone, PartialEq)]
pub struct HdrImage {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 3]>,
}

impl HdrImage {
    /// 由 RGB 浮点像素构造。维度为 0、像素数与 `width * height` 不符时返回 `None`。
    ///
    /// 非有限分量与负值就地收敛为 0：HDR 文件里偶发 NaN 会让整条 mip 链变黑，
    /// 在入口一次过滤比事后每层检查便宜得多。
    pub fn new(width: usize, height: usize, mut pixels: Vec<[f32; 3]>) -> Option<Self> {
        if width == 0 || height == 0 || width.checked_mul(height)? != pixels.len() {
            return None;
        }
        if width.checked_mul(height)? > MAX_EQUIRECT_PIXELS {
            return None;
        }
        for px in pixels.iter_mut() {
            for c in px.iter_mut() {
                if !c.is_finite() || *c < 0.0 {
                    *c = 0.0;
                }
            }
        }
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    /// 纯色图（测试与占位用）。
    pub fn constant(width: usize, height: usize, rgb: [f32; 3]) -> Option<Self> {
        let n = width.checked_mul(height)?;
        Self::new(width, height, vec![rgb; n])
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }

    pub fn pixel(&self, x: usize, y: usize) -> [f32; 3] {
        let x = x.min(self.width - 1);
        let y = y.min(self.height - 1);
        self.pixels[y * self.width + x]
    }

    /// 双线性 + 水平环绕采样等距柱状图。
    ///
    /// `dir` 不必归一化。方向约定与 [`equirect_uv`] 一致：`+Y` 对应图像顶部
    /// （`v = 0`），`atan2(z, x)` 决定经度，`+X` 落在 u = 0.5——这套约定
    /// 逐字对齐参考实现的 `dirToUV`。
    pub fn sample_dir(&self, dir: Vec3) -> Vec3 {
        let (u, v) = equirect_uv(dir);
        self.sample_uv(u, v)
    }

    /// 按 `[0,1]²` 归一化 uv 双线性采样（u 环绕，v 夹取）。
    pub fn sample_uv(&self, u: f32, v: f32) -> Vec3 {
        let fx = u * self.width as f32 - 0.5;
        let fy = v * self.height as f32 - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let tx = fx - x0;
        let ty = fy - y0;
        let x0 = x0 as i64;
        let y0 = y0 as i64;
        let x1 = x0 + 1;
        let y1 = y0 + 1;
        let wrap_x = |x: i64| -> usize {
            let w = self.width as i64;
            (((x % w) + w) % w) as usize
        };
        let clamp_y = |y: i64| -> usize { y.clamp(0, self.height as i64 - 1) as usize };
        let p00 = Vec3::from(self.pixels[clamp_y(y0) * self.width + wrap_x(x0)]);
        let p10 = Vec3::from(self.pixels[clamp_y(y0) * self.width + wrap_x(x1)]);
        let p01 = Vec3::from(self.pixels[clamp_y(y1) * self.width + wrap_x(x0)]);
        let p11 = Vec3::from(self.pixels[clamp_y(y1) * self.width + wrap_x(x1)]);
        let top = p00.lerp(p10, tx);
        let bottom = p01.lerp(p11, tx);
        top.lerp(bottom, ty)
    }

    /// 立体角加权（等距柱状图权重 `sinθ`）的平均辐亮度。
    pub fn average_radiance(&self) -> Vec3 {
        let mut acc = Vec3::ZERO;
        let mut weight = 0.0_f32;
        for y in 0..self.height {
            // 行中心纬度：v ∈ [0,1] → θ ∈ [0, π]
            let theta = (y as f32 + 0.5) / self.height as f32 * std::f32::consts::PI;
            let w = theta.sin().max(1e-6);
            for x in 0..self.width {
                acc += Vec3::from(self.pixels[y * self.width + x]) * w;
                weight += w;
            }
        }
        if weight <= 0.0 {
            Vec3::ZERO
        } else {
            acc / weight
        }
    }
}

/// 等距柱状图方向 → 归一化 uv。`+Y` 在顶部，`+X` 落在 u = 0.5。
///
/// **经度约定必须对齐 Khronos `glTF-Sample-Renderer`**：参考的
/// `panorama_to_cubemap.frag` / `ibl_filtering.frag` 里都是
/// `u = 0.5 + 0.5 * atan2(dir.z, dir.x) / π`（注意是 `atan2(z, x)`）。
/// 之前这里写的是 `atan2(x, z)`，等价于把经度做了一次水平镜面
/// （`u_ours = 1.25 - u_ref (mod 1)`），天空盒的左右分布因此整片镜像，
/// 逐像素比对里表现为「右边缘几乎吻合、左边缘差 1.6~2.2 倍」。
/// `v` 的约定两边一致（`θ = acos(y)`，`v = 0` 是天顶）。
pub fn equirect_uv(dir: Vec3) -> (f32, f32) {
    let d = if dir.is_finite() && dir.length_squared() > 1e-12 {
        dir.normalize()
    } else {
        Vec3::Y
    };
    let v = d.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
    let u = 0.5 + d.z.atan2(d.x) / (2.0 * std::f32::consts::PI);
    (u, v)
}

/// 立方体某面内的归一化 uv（`u` 向右、`v` 向下，均 ∈ `[0,1]`）→ 方向。
///
/// 面顺序与 WebGPU / DirectX 一致：0 = +X，1 = -X，2 = +Y，3 = -Y，4 = +Z，5 = -Z。
/// 返回值未归一化的可能性为零：每个面的映射本身即单位球上的点，但重采样时
/// 调用方通常会再归一化一次，这里直接给出单位向量避免两处约定漂移。
pub fn cube_face_dir(face: usize, u: f32, v: f32) -> Vec3 {
    // 面内坐标转到 [-1, 1]
    let s = 2.0 * u - 1.0;
    let t = 2.0 * v - 1.0;
    let dir = match face % CUBE_FACES {
        0 => Vec3::new(1.0, -t, -s),
        1 => Vec3::new(-1.0, -t, s),
        2 => Vec3::new(s, 1.0, t),
        3 => Vec3::new(s, -1.0, -t),
        4 => Vec3::new(s, -t, 1.0),
        _ => Vec3::new(-s, -t, -1.0),
    };
    dir.normalize()
}

/// 方向 → 所属面与该面内的归一化 uv（[`cube_face_dir`] 的逆映射）。
pub fn cube_dir_face(dir: Vec3) -> (usize, f32, f32) {
    let d = if dir.is_finite() && dir.length_squared() > 1e-12 {
        dir.normalize()
    } else {
        Vec3::Y
    };
    let (ax, ay, az) = (d.x.abs(), d.y.abs(), d.z.abs());
    let (face, sc, tc) = if ax >= ay && ax >= az {
        if d.x > 0.0 {
            (0, -d.z / ax, -d.y / ax)
        } else {
            (1, d.z / ax, -d.y / ax)
        }
    } else if ay >= az {
        if d.y > 0.0 {
            (2, d.x / ay, d.z / ay)
        } else {
            (3, d.x / ay, -d.z / ay)
        }
    } else if d.z > 0.0 {
        (4, d.x / az, -d.y / az)
    } else {
        (5, -d.x / az, -d.y / az)
    };
    (face, (sc + 1.0) * 0.5, (tc + 1.0) * 0.5)
}

/// 六面立方体环境图（每面同边长的 HdrImage）。
#[derive(Debug, Clone, PartialEq)]
pub struct Cubemap {
    face_size: usize,
    faces: Vec<HdrImage>,
}

impl Cubemap {
    /// 由六面构造。面数不为 6、边长不是 2 的幂、或某面尺寸不符时返回 `None`。
    ///
    /// 边长要求 2 的幂是为了让 mip 链每一层都精确减半（3, 5 之类的边长会在
    /// 第 2 层出现 1×1 与 2×2 混排，GPU 采样会取到错位的 mip）。
    pub fn new(face_size: usize, faces: Vec<HdrImage>) -> Option<Self> {
        if faces.len() != CUBE_FACES {
            return None;
        }
        if face_size == 0 || face_size > MAX_CUBE_FACE_SIZE || !face_size.is_power_of_two() {
            return None;
        }
        if faces
            .iter()
            .any(|f| f.width() != face_size || f.height() != face_size)
        {
            return None;
        }
        Some(Self { face_size, faces })
    }

    pub fn face_size(&self) -> usize {
        self.face_size
    }

    pub fn face(&self, index: usize) -> &HdrImage {
        &self.faces[index % CUBE_FACES]
    }

    pub fn faces(&self) -> &[HdrImage] {
        &self.faces
    }

    /// 按方向双线性采样（跨面边界时退化为面内夹取，避免 6 面拼接处的重复采样开销）。
    pub fn sample_dir(&self, dir: Vec3) -> Vec3 {
        let (face, u, v) = cube_dir_face(dir);
        self.sample_face_uv(face, u, v)
    }

    /// 指定面内归一化 uv 采样。
    pub fn sample_face_uv(&self, face: usize, u: f32, v: f32) -> Vec3 {
        let img = self.face(face);
        let size = self.face_size as f32;
        let fx = u.clamp(0.0, 1.0) * size - 0.5;
        let fy = v.clamp(0.0, 1.0) * size - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let tx = fx - x0;
        let ty = fy - y0;
        let x0 = x0 as i64;
        let y0 = y0 as i64;
        let cx = |x: i64| -> usize { x.clamp(0, self.face_size as i64 - 1) as usize };
        let p00 = Vec3::from(img.pixel(cx(x0), cx(y0)));
        let p10 = Vec3::from(img.pixel(cx(x0 + 1), cx(y0)));
        let p01 = Vec3::from(img.pixel(cx(x0), cx(y0 + 1)));
        let p11 = Vec3::from(img.pixel(cx(x0 + 1), cx(y0 + 1)));
        p00.lerp(p10, tx).lerp(p01.lerp(p11, tx), ty)
    }

    /// 按立体角加权求平均辐亮度（用于「彻底模糊」的兜底项与单测上界）。
    pub fn average_radiance(&self) -> Vec3 {
        let mut acc = Vec3::ZERO;
        let mut weight = 0.0_f32;
        let size = self.face_size;
        let inv = 2.0 / size as f32;
        for face in 0..CUBE_FACES {
            let img = self.face(face);
            for y in 0..size {
                for x in 0..size {
                    let u = (x as f32 + 0.5) * inv - 1.0;
                    let v = (y as f32 + 0.5) * inv - 1.0;
                    let solid = inv * inv / (1.0 + u * u + v * v).powf(1.5);
                    acc += Vec3::from(img.pixel(x, y)) * solid;
                    weight += solid;
                }
            }
        }
        if weight <= 0.0 {
            Vec3::ZERO
        } else {
            acc / weight
        }
    }

    /// 带立体角权重的球谐投影，得到与程序化天空完全同构的漫反射辐照度系数。
    ///
    /// 权重 `dω = du·dv / (1 + u² + v²)^{3/2}` 是立方体面的精确立体角微元，
    /// 因此常量图的 `coeffs[0]` 应等于 `L × 0.2820948 × 4π`，`irradiance` 应等于 `L × π`
    /// （见单测）。相比在球面撒 Fibonacci 点，这里直接复用已有像素，无重采样噪声。
    pub fn project_irradiance(&self) -> Sh9 {
        let mut acc = [Vec3::ZERO; SH_COEFFICIENTS];
        let size = self.face_size;
        let inv = 2.0 / size as f32;
        let duv = inv * inv;
        for (face, face_image) in self.faces.iter().enumerate().take(CUBE_FACES) {
            for y in 0..size {
                for x in 0..size {
                    let u = (x as f32 + 0.5) * inv - 1.0;
                    let v = (y as f32 + 0.5) * inv - 1.0;
                    let dir = cube_face_dir(face, (u + 1.0) * 0.5, (v + 1.0) * 0.5);
                    let solid = duv / (1.0 + u * u + v * v).powf(1.5);
                    let radiance = Vec3::from(face_image.pixel(x, y));
                    let basis = sh_basis(dir);
                    for (slot, b) in acc.iter_mut().zip(basis.iter()) {
                        *slot += radiance * (*b * solid);
                    }
                }
            }
        }
        Sh9 { coeffs: acc }
    }

    /// 写进 GPU 的 RGBA 布局：逐面、逐 mip 层、逐行、逐像素 4 个 f32（a = 1）。
    ///
    /// 渲染层拿到的是「一层内的全部面连续排列」，可直接按层 `write_texture`，
    /// 也可整块上传——额外的 alpha 通道在这里统一补齐，避免上层两处各自约定。
    pub fn face_rgba(&self, face: usize) -> Vec<f32> {
        let img = self.face(face);
        let mut out = Vec::with_capacity(self.face_size * self.face_size * 4);
        for px in img.pixels() {
            out.extend_from_slice(&[px[0], px[1], px[2], 1.0]);
        }
        out
    }
}

/// 立方体六面的名字（WebGPU / DirectX 顺序）。日志与错误信息直接用它。
pub const CUBE_FACE_NAMES: [&str; CUBE_FACES] = ["+X", "-X", "+Y", "-Y", "+Z", "-Z"];

/// 场景 `environment_map` 段（扩展二十三）：HDR 立方体反射探针的资产声明与旋钮。
///
/// 未配置（`Scene::environment_map == None`）、`enabled = false`、或者两种来源都没写
/// 路径时，[`EnvironmentMapSettings::is_active`] 为 false，渲染层完全沿用扩展十二的
/// 解析 IBL（三色天空 + SH 9 系数），画面逐像素不变。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EnvironmentMapSettings {
    /// 是否启用。缺省 true——只要写了 `equirect` / `faces` 就生效；
    /// 想临时关掉探针不必删路径，翻这个开关即可（也方便 A/B 对比）。
    #[serde(default = "default_probe_enabled")]
    pub enabled: bool,
    /// 等距柱状 HDR 图路径（`.hdr`，Radiance RGBE）。相对路径以场景文件所在目录为基准，
    /// 由应用层负责解析成绝对路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equirect: Option<String>,
    /// 立方体六面路径，顺序固定为 [+X, -X, +Y, -Y, +Z, -Z]（见 [`CUBE_FACE_NAMES`]）。
    /// 与 `equirect` 二选一；两者都写时 `faces` 优先——省掉一次重采样，保真度更高。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces: Option<Vec<String>>,
    /// 预滤波基准面边长（像素，收敛到 `[4, MAX_CUBE_FACE_SIZE]` 的 2 的幂）。
    /// 减小它只降低显存与预滤波耗时，不影响画面「有没有反射」。
    ///
    /// `alias` 收驼峰写法：本条字段历史上有过 `faceSize` 的手写场景（`assets/quality/`
    /// 里两套键并存的痕迹），serde 对不上键名时是**静默落到缺省值**而不是报错，
    /// 结果就是「写了 256 却按 128 预滤波」这种无声降级。宽容两种写法，至少让
    /// 手写场景的意图能落地。
    #[serde(default = "default_probe_face_size", alias = "faceSize")]
    pub face_size: usize,
    /// 镜面 mip 链层数（`1..=MAX_SPECULAR_MIPS`）。层数越多，粗糙度过渡越细腻。
    #[serde(default = "default_specular_mips", alias = "mipLevels")]
    pub mip_levels: u32,
    /// 探针总强度：只乘在环境反射项上，`1.0` 为物理值（与 `EnvironmentSettings::intensity`
    /// 同语义，但两者互不影响，可分别调解析天空与 HDR 探针）。
    #[serde(default = "default_probe_intensity")]
    pub intensity: f32,
    /// 环境绕 Y 轴的旋转（角度制）。参考实现（Khronos glTF-Sample-Renderer 的
    /// `environmentRotation`）就以「度」为单位的这一个标量表示，回归页固定 90。
    ///
    /// 语义与参考一致：**世界方向先旋转、再去查环境立方体**
    /// （`u_EnvRotation * n` / `u_EnvRotation * reflection`）。缺省 0 = 不旋转，
    /// 旧场景的反射方向逐位不变。
    #[serde(
        default = "default_probe_rotation",
        alias = "rotation",
        alias = "rotationDeg"
    )]
    pub rotation_deg: f32,
    /// 是否把探针当天空盒背景画满全屏。缺省 `false` = 只做反射/漫反射 IBL，
    /// 背景仍是 `background` 清屏色（旧场景画面逐字节不变）。
    ///
    /// 打开后语义与参考渲染器的 `drawEnvironmentMap` 一致：天空按
    /// `blur_environment` 指定的模糊量采样预滤波立方体、乘探针强度，
    /// 再与几何共用 composite 的曝光 + 色调映射。
    #[serde(default, skip_serializing_if = "is_false")]
    pub background: bool,
    /// 天空盒的归一化模糊量（0 = 取最清晰层，0.6 = 参考 `blurEnvironmentMap = true`）。
    #[serde(default = "default_sky_blur")]
    pub sky_blur: f32,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_sky_blur() -> f32 {
    crate::envmap::DEFAULT_SKY_BLUR
}

/// 参考回归页 `blurEnvironmentMap = true` 的归一化模糊量（与 `skybox.rs` 同值）。
pub const DEFAULT_SKY_BLUR: f32 = 0.6;

fn default_probe_rotation() -> f32 {
    0.0
}

fn default_probe_enabled() -> bool {
    true
}

fn default_probe_face_size() -> usize {
    DEFAULT_CUBE_FACE_SIZE
}

fn default_specular_mips() -> u32 {
    DEFAULT_SPECULAR_MIPS
}

fn default_probe_intensity() -> f32 {
    1.0
}

impl Default for EnvironmentMapSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            equirect: None,
            faces: None,
            face_size: DEFAULT_CUBE_FACE_SIZE,
            mip_levels: DEFAULT_SPECULAR_MIPS,
            intensity: 1.0,
            rotation_deg: 0.0,
            background: false,
            sky_blur: DEFAULT_SKY_BLUR,
        }
    }
}

impl EnvironmentMapSettings {
    /// 以等距柱状图构造（脚本 `set_env_map` 的落点）。
    pub fn with_equirect(path: impl Into<String>) -> Self {
        Self {
            equirect: Some(path.into()),
            ..Self::default()
        }
    }

    /// 以立方体六面构造。长度不是 6 时同样受理，交给 [`Self::sanitized`] 判为无效来源。
    pub fn with_faces(paths: impl IntoIterator<Item = String>) -> Self {
        Self {
            faces: Some(paths.into_iter().collect()),
            ..Self::default()
        }
    }

    /// 路径收敛：去首尾空白，空串视为「没写」。
    ///
    /// 六面路径必须恰好 6 条且条条非空，否则整段 `faces` 作废——半套面拼不出 cubemap，
    /// 与其猜缺哪一面，不如让它明确失效并退回解析 IBL。
    pub fn sanitized(mut self) -> Self {
        self.equirect = self.equirect.as_deref().and_then(sanitize_probe_path);
        self.faces = self.faces.and_then(|faces| {
            if faces.len() != CUBE_FACES {
                return None;
            }
            let mut out = Vec::with_capacity(CUBE_FACES);
            for path in faces.iter() {
                out.push(sanitize_probe_path(path)?);
            }
            Some(out)
        });
        self.face_size = sanitize_face_size(self.face_size);
        self.mip_levels = self.mip_levels.clamp(1, MAX_SPECULAR_MIPS);
        self.intensity = if self.intensity.is_nan() {
            default_probe_intensity()
        } else {
            self.intensity.clamp(0.0, crate::env::MAX_IBL_INTENSITY)
        };
        // 旋转按 360 归一到 [0, 360)：只影响三角函数，归一是为了日志与判等稳定
        self.rotation_deg = if self.rotation_deg.is_finite() {
            self.rotation_deg.rem_euclid(360.0)
        } else {
            default_probe_rotation()
        };
        // 模糊量只有 [0, 1] 有意义：0 = 最清晰层，1 = 最糊层（参考的 0.6 落在中间）
        self.sky_blur = if self.sky_blur.is_finite() {
            self.sky_blur.clamp(0.0, 1.0)
        } else {
            default_sky_blur()
        };
        self
    }

    /// 环境旋转的世界→探针四元数（`rotateY(rotation_deg)`）。
    ///
    /// 与参考 `u_EnvRotation` 同向：采样前把世界方向乘上它，等价于「环境图绕 Y 轴
    /// 转了 `rotation_deg`」。零度时返回单位四元数，上层据此判断「无需旋转」。
    pub fn rotation_quat(&self) -> crate::Quat {
        crate::Quat::from_rotation_y(self.rotation_deg.to_radians())
    }

    /// 本帧是否真的启用 HDR 探针：开关打开且至少有一个可用来源。
    pub fn is_active(&self) -> bool {
        self.enabled && (self.faces.is_some() || self.equirect.is_some())
    }

    /// 与缺省完全一致（场景保存时决定是否省略该段）。
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// 实际生效的来源名，供探针日志使用。
    pub fn source_label(&self) -> &'static str {
        match (self.enabled, self.faces.is_some(), self.equirect.is_some()) {
            (false, _, _) => "disabled",
            (true, true, _) => "faces",
            (true, false, true) => "equirect",
            (true, false, false) => "none",
        }
    }
}

fn sanitize_probe_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 等距柱状 HDR 图重采样成立方体图。
///
/// `face_size` 会被收敛到 `[4, MAX_CUBE_FACE_SIZE]` 且向上取到 2 的幂；
/// 采样采用方向驱动的双线性（[`HdrImage::sample_dir`]），不做超采样——
/// 基础层交给 GPU 的 trilinear + mip 处理更划算。
pub fn equirect_to_cubemap(image: &HdrImage, face_size: usize) -> Cubemap {
    let size = sanitize_face_size(face_size);
    let inv = 2.0 / size as f32;
    let mut faces = Vec::with_capacity(CUBE_FACES);
    for face in 0..CUBE_FACES {
        let mut pixels = Vec::with_capacity(size * size);
        for y in 0..size {
            for x in 0..size {
                let u = (x as f32 + 0.5) * inv - 1.0;
                let v = (y as f32 + 0.5) * inv - 1.0;
                let dir = cube_face_dir(face, (u + 1.0) * 0.5, (v + 1.0) * 0.5);
                let c = image.sample_dir(dir);
                pixels.push([c.x, c.y, c.z]);
            }
        }
        // 尺寸与像素数必然自洽，unwrap 不可达；仍用 expect 保留失败语义
        faces.push(HdrImage::new(size, size, pixels).expect("cubemap face 尺寸与像素数一致"));
    }
    Cubemap::new(size, faces).expect("尺寸已收敛为合法 2 的幂、面数恒为 6")
}

fn sanitize_face_size(face_size: usize) -> usize {
    let clamped = face_size.clamp(4, MAX_CUBE_FACE_SIZE);
    clamped.next_power_of_two().min(MAX_CUBE_FACE_SIZE)
}

/// 预滤波后的环境探针：`mips[0]` 是清晰原图，其后每层对应更大粗糙度。
///
/// `lambertian` 是参考 `u_LambertianEnvSampler` 的对应物：余弦加权 2048 样本的
/// 单层（无 mip）立方体，**不是**辐照度卷积——参考拿它直接当辐亮度采样。
/// 存成 `Option` 是因为它只在真要走 IBL 漫反射时才需要（约 0.1s），
/// 纯反射/无环境光的场景不该付这份代价。
#[derive(Debug, Clone, PartialEq)]
pub struct PrefilteredEnv {
    mips: Vec<Cubemap>,
    lambertian: Option<Cubemap>,
    /// KHR_materials_sheen 的 Charlie 预滤波环境链（参考 `u_CharlieEnvSampler`）。
    /// 与 GGX `mips` 分开存：两者的重要性采样分布不同（D_Charlie vs D_GGX），
    /// 采样数也不同（64 vs 1024），共用会 sheen 高光形状不对。
    sheen: Option<Vec<Cubemap>>,
}
#[path = "envmap_ibl.rs"]
mod ibl;
pub use ibl::AssetIbl;
impl PrefilteredEnv {
    pub fn black(face_size: usize, mip_levels: u32) -> Self {
        let size = face_size
            .clamp(4, MAX_CUBE_FACE_SIZE)
            .next_power_of_two()
            .max(4);
        let levels = mip_levels
            .clamp(1, MAX_SPECULAR_MIPS)
            .min(size.trailing_zeros() + 1);
        let mut mips = Vec::with_capacity(levels as usize);
        for level in 0..levels {
            let face = (size >> level).max(1);
            let black = HdrImage::new(face, face, vec![[0.0_f32; 3]; face * face]).unwrap();
            mips.push(Cubemap::new(face, vec![black; CUBE_FACES]).unwrap());
        }
        Self {
            mips,
            lambertian: None,
            sheen: None,
        }
    }

    /// mip 层数。
    pub fn mip_levels(&self) -> u32 {
        self.mips.len() as u32
    }

    /// 清晰层（`roughness = 0`）。
    pub fn base(&self) -> &Cubemap {
        &self.mips[0]
    }

    /// 指定层的立方体图；越界时夹到最后一层。
    pub fn mip(&self, level: u32) -> &Cubemap {
        let idx = (level as usize).min(self.mips.len() - 1);
        &self.mips[idx]
    }

    /// 全部层。
    pub fn mips(&self) -> &[Cubemap] {
        &self.mips
    }

    /// 余弦加权的漫反射立方体（参考 `u_LambertianEnvSampler`）。
    ///
    /// `None` = 该探针没有生成（黑探针 / 旧构造路径），调用方应退回 SH 解析路径。
    pub fn lambertian(&self) -> Option<&Cubemap> {
        self.lambertian.as_ref()
    }

    /// sheen 的 Charlie 预滤波 mip 链（参考 `sheenTextureID`）。
    /// `None` = 黑探针 / 旧构造路径，着色器应退回「无 sheen IBL」。
    pub fn sheen_mips(&self) -> Option<&[Cubemap]> {
        self.sheen.as_deref()
    }

    /// 第 `level` 层对应的粗糙度（`mip_for_roughness` 的逆）。
    pub fn roughness_of(level: u32, mip_levels: u32) -> f32 {
        if mip_levels <= 1 {
            return 0.0;
        }
        (level as f32 / (mip_levels - 1) as f32).clamp(0.0, 1.0)
    }

    /// 按粗糙度取（浮点）mip 层号，供 GPU `textureSampleLevel` 做三线性过滤。
    pub fn mip_for_roughness(roughness: f32, mip_levels: u32) -> f32 {
        if mip_levels <= 1 {
            return 0.0;
        }
        let r = if roughness.is_nan() {
            DEFAULT_ROUGHNESS
        } else {
            roughness.clamp(0.0, 1.0)
        };
        r * (mip_levels - 1) as f32
    }
}

/// 由清晰立方体图生成本模块的探针（含清晰层与胖漫反射层）。
///
/// `mip_levels` 会被收敛到 `1..=MAX_SPECULAR_MIPS`，且不超过「面长能减半的次数 + 1」，
/// 保证每层至少 1 像素。第 0 层直接复用输入，不再卷积（保清晰反射）。
///
/// 同时生成 Lambertian 层（参考 `cubeMapToLambertian`）：注意参考写的是
/// `applyFilter(0, 0.0, 0, lambertianTextureID, lambertianSampleCount)`——
/// **目标 mip 0**，所以漫反射立方体是 `textureSize²` 的单层，不是逐级缩小的链。
pub fn prefilter_specular(base: &Cubemap, mip_levels: u32) -> PrefilteredEnv {
    let max_by_size = base.face_size().trailing_zeros() + 1;
    let levels = mip_levels.clamp(1, MAX_SPECULAR_MIPS).min(max_by_size);
    let mut mips = Vec::with_capacity(levels as usize);
    mips.push(base.clone());
    let source_mips = crate::envmap_prefilter::build_source_mips(base);
    if levels > 1 {
        for level in 1..levels {
            let roughness = PrefilteredEnv::roughness_of(level, levels);
            let size = (base.face_size() >> level).max(1).next_power_of_two();
            mips.push(crate::envmap_prefilter::prefilter_level(
                &source_mips,
                size,
                roughness,
            ));
        }
    }
    // 漫反射层与清晰层同尺寸（参考的 lambertianTextureID 就是 textureSize²）
    let lambertian = crate::envmap_prefilter::lambertian_level(&source_mips, base.face_size());
    // sheen 层：参考 `cubeMapToSheen` 写 `currentMipLevel = 0..mipmapLevels`（含），
    // 但 `u_MipCount = mipmapLevels`，着色器 lod 上限是 `mipmapLevels-1`，
    // 所以只生成前 `SHEEN_MIP_LEVELS` 层（roughness = level/(levels-1)）。
    let sheen_levels = (crate::envmap_prefilter::SHEEN_MIP_LEVELS as usize)
        .min(base.face_size().trailing_zeros() as usize + 1);
    let sheen = (0..sheen_levels)
        .map(|level| {
            let roughness = if sheen_levels <= 1 {
                0.0
            } else {
                level as f32 / (sheen_levels - 1) as f32
            };
            let size = (base.face_size() >> level).max(1);
            crate::envmap_prefilter::sheen_level(&source_mips, size, roughness)
        })
        .collect::<Vec<_>>();
    PrefilteredEnv {
        mips,
        lambertian: Some(lambertian),
        sheen: Some(sheen),
    }
}

/// 把已解码的 HDR 图直接做成探针：重采样 + 预滤波一步到位。
pub fn build_probe(image: &HdrImage, face_size: usize, mip_levels: u32) -> PrefilteredEnv {
    let base = equirect_to_cubemap(image, face_size);
    prefilter_specular(&base, mip_levels)
}

/// Radiance `.hdr`（RGBE）解码。支持 `32-bit_rle_rgbe` 新旧两种扫描行编码。
///
/// 不支持旧式 `32-bit_rle_xyze`（XYZ 色彩空间）与老版 `pixelsize` 头：
/// 前者需要额外色域转换矩阵，后者在真实资产里几乎绝迹，遇到一律返回 `None`
/// 由上层降级到解析 IBL，绝不静默给出错误颜色。
pub fn decode_radiance(bytes: &[u8]) -> Option<HdrImage> {
    let (header_end, format_rgbe) = parse_header(bytes)?;
    if !format_rgbe {
        return None;
    }
    let (width, height, flip_x, flip_y, mut pos) = parse_resolution(bytes, header_end)?;
    if width.checked_mul(height)? > MAX_EQUIRECT_PIXELS || width == 0 || height == 0 {
        return None;
    }
    let mut pixels = vec![[0.0_f32; 3]; width * height];
    let mut scanline = vec![[0u8; 4]; width];
    for row in 0..height {
        decode_scanline(bytes, &mut pos, width, &mut scanline)?;
        let dst_row = if flip_y { height - 1 - row } else { row };
        for (col, rgbe) in scanline.iter().enumerate() {
            let dst_col = if flip_x { width - 1 - col } else { col };
            pixels[dst_row * width + dst_col] = rgbe_to_linear(*rgbe);
        }
    }
    HdrImage::new(width, height, pixels)
}

/// 解析头：返回「分辨率行起始偏移」与「是否 32-bit_rle_rgbe」。
fn parse_header(bytes: &[u8]) -> Option<(usize, bool)> {
    if !bytes.starts_with(b"#?") {
        return None;
    }
    let mut pos = 0;
    let mut format_rgbe = false;
    while pos < bytes.len() {
        let line_end = bytes[pos..].iter().position(|b| *b == b'\n')? + pos;
        let raw = &bytes[pos..line_end];
        let line = std::str::from_utf8(raw).ok()?.trim_end_matches('\r');
        if line.is_empty() {
            return Some((line_end + 1, format_rgbe));
        }
        if let Some(value) = line.strip_prefix("FORMAT=") {
            let value = value.trim();
            if value != "32-bit_rle_rgbe" {
                return Some((line_end + 1, false));
            }
            format_rgbe = true;
        }
        pos = line_end + 1;
    }
    None
}

/// 解析分辨率行（如 `-Y 256 +X 512`），返回宽高与是否需翻转。
fn parse_resolution(bytes: &[u8], start: usize) -> Option<(usize, usize, bool, bool, usize)> {
    let line_end = bytes[start..].iter().position(|b| *b == b'\n')? + start;
    let line = std::str::from_utf8(&bytes[start..line_end])
        .ok()?
        .trim_end_matches('\r');
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 4 {
        return None;
    }
    let axis0 = parts[0];
    let len0: usize = parts[1].parse().ok()?;
    let axis1 = parts[2];
    let len1: usize = parts[3].parse().ok()?;
    if len0 == 0 || len1 == 0 {
        return None;
    }
    // 第一个轴必须是 Y（Radiance 规范要求），其长度即高度
    let vertical = axis0.to_ascii_uppercase().ends_with('Y');
    let (height, width) = if vertical { (len0, len1) } else { (len1, len0) };
    let (v_axis, h_axis) = if vertical {
        (axis0, axis1)
    } else {
        (axis1, axis0)
    };
    let flip_y = v_axis.starts_with('+');
    let flip_x = h_axis.starts_with('-');
    Some((width, height, flip_x, flip_y, line_end + 1))
}

/// 解码一条扫描行：自动识别新式 RLE（`2 2 hi lo` 前缀）与旧式平面数据。
fn decode_scanline(bytes: &[u8], pos: &mut usize, width: usize, out: &mut [[u8; 4]]) -> Option<()> {
    let head = bytes.get(*pos..*pos + 4)?;
    let is_rle = (8..32768).contains(&width) && head[0] == 2 && head[1] == 2 && head[2] & 0x80 == 0;
    if !is_rle {
        // 旧式：直接 width 个 RGBE 四元组
        for px in out.iter_mut().take(width) {
            let chunk = bytes.get(*pos..*pos + 4)?;
            *px = [chunk[0], chunk[1], chunk[2], chunk[3]];
            *pos += 4;
        }
        return Some(());
    }
    let hi = bytes[*pos + 2] as usize;
    let lo = bytes[*pos + 3] as usize;
    if (hi << 8 | lo) != width {
        return None;
    }
    *pos += 4;
    for ch in 0..4 {
        let mut x = 0;
        while x < width {
            let code = *bytes.get(*pos)?;
            *pos += 1;
            if code > 128 {
                let count = (code - 128) as usize;
                let value = *bytes.get(*pos)?;
                *pos += 1;
                if count == 0 || x + count > width {
                    return None;
                }
                for px in out.iter_mut().skip(x).take(count) {
                    px[ch] = value;
                }
                x += count;
            } else {
                let count = code as usize;
                if count == 0 || x + count > width {
                    return None;
                }
                let chunk = bytes.get(*pos..*pos + count)?;
                *pos += count;
                for (px, value) in out.iter_mut().skip(x).zip(chunk.iter()) {
                    px[ch] = *value;
                }
                x += count;
            }
        }
    }
    Some(())
}

/// RGBE 四元组 → 线性浮点 RGB：`value = mantissa × 2^(e - 136)`。
fn rgbe_to_linear(rgbe: [u8; 4]) -> [f32; 3] {
    if rgbe[3] == 0 {
        return [0.0; 3];
    }
    let scale = (rgbe[3] as f32 - RGBE_BIAS).exp2();
    [
        (rgbe[0] as f32) * scale,
        (rgbe[1] as f32) * scale,
        (rgbe[2] as f32) * scale,
    ]
}

/// RGB 浮点 → RGBE 四元组（仅测试与夹具生成用）。
#[doc(hidden)]
pub fn linear_to_rgbe(rgb: [f32; 3]) -> [u8; 4] {
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    if max <= 1e-32 {
        return [0, 0, 0, 0];
    }
    // frexp 等价实现：max = f × 2^e，f ∈ [0.5, 1)
    let e = max.log2().floor() as i32 + 1;
    let scale = 2.0_f32.powi(-e) * 256.0;
    let quant = |v: f32| -> u8 { (v * scale).clamp(0.0, 255.0) as u8 };
    [
        quant(rgb[0]),
        quant(rgb[1]),
        quant(rgb[2]),
        (e + 128).clamp(0, 255) as u8,
    ]
}

#[cfg(test)]
#[path = "envmap_tests.rs"]
mod tests;

// ---------------------------------------------------------------------------
// G4-P1：区域反射探针（多探针 + 位置/半径 + 平滑混合）
// ---------------------------------------------------------------------------

/// 局部探针数量上限。与 shader 的 `probes: array<vec4<f32>, 2*8>` 对应。
pub const MAX_SCENE_PROBES: usize = 8;

/// G4-P3：单场景最多 4 个平面反射（对应 shader 的 4 张 RTT 纹理绑定）。
pub const MAX_PLANAR_REFLECTIONS: usize = 4;

/// PBR 第一阶段：物理正确性补齐的统一配置（全部缺省 0 = 关闭，老场景零迁移）。
///
/// 四项都只作用于"有 PBR 光照"的片元；全部 0 时 shader 逐像素走旧路径。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct PbrImprovements {
    /// 多散射能量补偿强度 `[0, 1]`：0 = 关闭；1 = 完全补偿 GGX 高粗糙度能量损失。
    pub multiscatter: f32,
    /// Burley 漫反射混合 `[0, 1]`：0 = Lambert（旧行为）；1 = 完全 Burley diffuse。
    pub burley_diffuse: f32,
    /// 精确 BRDF LUT 混合 `[0, 1]`：0 = Karis 解析近似（旧行为）；1 = LUT。
    pub brdf_lut: f32,
    /// IBL 漫反射高频修正 `[0, 1]`：0 = 纯 SH9；1 = 完全钳制到平均辐照度上界。
    pub diffuse_clamp: f32,
}

impl Default for PbrImprovements {
    fn default() -> Self {
        Self {
            // 缺省启用 Fdez-Agüera 多散射能量补偿（对齐 glTF-Sample-Renderer getIBLGGXFresnel），
            // 避免粗糙金属单散射损失 27–55% IBL 能量；显式设 0.0 可回退单散射做 A/B 对比。
            multiscatter: 1.0,
            burley_diffuse: 0.0,
            brdf_lut: 0.0,
            diffuse_clamp: 0.0,
        }
    }
}

impl PbrImprovements {
    pub fn is_neutral(&self) -> bool {
        (self.multiscatter - 1.0).abs() < 1e-6
            && self.burley_diffuse <= 0.0
            && self.brdf_lut <= 0.0
            && self.diffuse_clamp <= 0.0
    }

    pub fn sanitized(&self) -> Self {
        let c = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        Self {
            multiscatter: c(self.multiscatter),
            burley_diffuse: c(self.burley_diffuse),
            brdf_lut: c(self.brdf_lut),
            diffuse_clamp: c(self.diffuse_clamp),
        }
    }
}

/// G4-P4：反射增强项的统一配置（全部缺省 0 = 关闭，老场景零迁移）。
///
/// 这三项都只作用于"有反射"的画面：没有 HDR 探针 / 局部探针 / 平面反射时
/// 即使写了本段也不改变任何像素。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ReflectionEnhancements {
    /// 探针漏光钳制强度 `[0, 1]`：0 = 关闭（旧行为）；
    /// 1 = 局部探针采样值完全钳制到球谐漫反射辐照度上界。
    #[serde(default)]
    pub leak_clamp: f32,
    /// 掠射角镜面增强 `[0, 2]`：0 = 关闭；
    /// 正值按 (1-n·v)² 放大镜面项，让掠射角反射更强（水面 / 金属边缘）。
    #[serde(default)]
    pub grazing_boost: f32,
    /// 反射捕获时序稳定系数 `[0, 1]`：0 = 关闭；
    /// 正值启用多帧指数累积，减少捕获探针刷新时的闪烁。
    #[serde(default)]
    pub temporal_alpha: f32,
}

impl Default for ReflectionEnhancements {
    fn default() -> Self {
        Self {
            leak_clamp: 0.0,
            grazing_boost: 0.0,
            temporal_alpha: 0.0,
        }
    }
}

impl ReflectionEnhancements {
    /// 全部旋钮为 0（缺省）时整段跳过，保证零迁移。
    pub fn is_neutral(&self) -> bool {
        self.leak_clamp <= 0.0 && self.grazing_boost <= 0.0 && self.temporal_alpha <= 0.0
    }

    pub fn sanitized(&self) -> Self {
        let clamp = |v: f32, lo: f32, hi: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                0.0
            }
        };
        Self {
            leak_clamp: clamp(self.leak_clamp, 0.0, 1.0),
            grazing_boost: clamp(self.grazing_boost, 0.0, 2.0),
            temporal_alpha: clamp(self.temporal_alpha, 0.0, 1.0),
        }
    }
}

/// 自发光/透射合成增强（对齐 asset3d viewport 着色器风格，缺省全 0 = 关闭，零迁移）。
///
/// asset3d 的 `fs_main` 在没有 bloom 通道时做两件事来近似「煤火照亮周围」：
/// 自发光贴图挂载时 `albedo = mix(albedo, emissive, 0.75)`（自发光渗进基色），
/// 并在输出端 `+ emissive * 2.0`（自发光提亮一档）。
/// 本仓把这两个旋钮做成**场景级 opt-in**，缺省 0 时不采样顺序、不参与任何算术，
/// 旧场景逐像素一致；显式开启后只作用于「挂了 emissive 贴图」的材质。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct EmissiveCompositing {
    /// 自发光渗入基色的混合系数 `[0, 1]`：0 = 关闭（旧行为）；
    /// 0.75 ≈ asset3d 的 `mix(albedo, emissive, 0.75)`。
    #[serde(default)]
    pub albedo_blend: f32,
    /// 自发光额外增益 `[0, 4]`：0 = 关闭（保持 1×）；
    /// 1.0 ≈ asset3d 的 `emissive * 2.0`。
    #[serde(default)]
    pub emissive_boost: f32,
}

impl Default for EmissiveCompositing {
    fn default() -> Self {
        Self {
            albedo_blend: 0.0,
            emissive_boost: 0.0,
        }
    }
}

impl EmissiveCompositing {
    /// 两个旋钮都为 0（缺省）时整段跳过，保证零迁移。
    pub fn is_neutral(&self) -> bool {
        self.albedo_blend <= 0.0 && self.emissive_boost <= 0.0
    }

    pub fn sanitized(&self) -> Self {
        let clamp = |v: f32, lo: f32, hi: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                0.0
            }
        };
        Self {
            albedo_blend: clamp(self.albedo_blend, 0.0, 1.0),
            emissive_boost: clamp(self.emissive_boost, 0.0, 4.0),
        }
    }
}

/// G4-P3：平面反射（镜像相机 + RTT）。
///
/// 平面方程 `n·p = distance`（世界坐标），`normal` 会被 sanitized 为归一化向量。
/// `materials` 为空表示所有材质；`intensity` 与 IBL 镜面按此倍率混合。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct PlanarReflection {
    pub name: String,
    /// 平面法线（世界坐标，sanitized 后归一化）。
    #[serde(default = "default_planar_normal")]
    pub normal: [f32; 3],
    /// 平面到原点的有符号距离：n·p = distance。
    #[serde(default)]
    pub distance: f32,
    /// 反射纹理边长（2 的幂，收敛到 [16, 1024]）。
    #[serde(default = "default_planar_size")]
    pub size: u32,
    /// 应用该反射的材质名列表（空 = 所有材质）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
    /// 反射强度倍率（收敛到 [0, 4]）。
    #[serde(default = "default_planar_intensity")]
    pub intensity: f32,
}

fn default_planar_normal() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn default_planar_size() -> u32 {
    512
}
fn default_planar_intensity() -> f32 {
    1.0
}

impl PlanarReflection {
    /// 收敛到合法范围；法线零向量退回 +Y。
    pub fn sanitized(&self) -> Self {
        let n = self.normal;
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let normal = if len > 1e-6 && len.is_finite() {
            [n[0] / len, n[1] / len, n[2] / len]
        } else {
            default_planar_normal()
        };
        let size = self.size.clamp(16, 1024).next_power_of_two();
        Self {
            name: self.name.clone(),
            normal,
            distance: if self.distance.is_finite() {
                self.distance
            } else {
                0.0
            },
            size,
            materials: self.materials.clone(),
            intensity: if self.intensity.is_finite() {
                self.intensity.clamp(0.0, 4.0)
            } else {
                0.0
            },
        }
    }

    /// 点 p 到平面的有符号距离（正 = 法线侧）。
    pub fn signed_distance(&self, p: [f32; 3]) -> f32 {
        self.normal[0] * p[0] + self.normal[1] * p[1] + self.normal[2] * p[2] - self.distance
    }
}

/// G4-P2：局部探针的 HDR 源。
///
/// `#[serde(untagged)]` + Capture 变体带独有必填字段 `kind`：老场景 JSON 没有
/// `kind`，自动落到 `File(EnvironmentMapSettings)`（零迁移）；新场景写
/// `"kind": "capture"` 走运行时捕获。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ProbeSource {
    /// 运行时六面场景捕获（每 `refresh_every` 帧刷新一次；0 = 仅首帧）。
    Capture {
        /// 固定为 `"capture"`（untagged 判别用）。
        kind: CaptureKind,
        /// 捕获面边长（2 的幂，收敛到 `[4, MAX_CUBE_FACE_SIZE]`）。
        face_size: u32,
        /// 刷新间隔帧数；0 = 只捕获一次。
        refresh_every: u32,
        /// 预滤波 mip 层数。
        mip_levels: u32,
    },
    /// 离线 HDR 文件（equirect 或六面）。
    File(EnvironmentMapSettings),
}

/// G4-P2：`ProbeSource::Capture.kind` 的取值。只有 `"capture"` 合法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum CaptureKind {
    #[serde(rename = "capture")]
    Capture,
}

impl Default for ProbeSource {
    fn default() -> Self {
        Self::File(EnvironmentMapSettings::default())
    }
}

impl ProbeSource {
    /// 该源对应的 face_size / mip_levels（供 cube array 对齐检查）。
    pub fn dimensions(&self) -> (usize, u32) {
        match self {
            Self::File(s) => (s.face_size, s.mip_levels),
            Self::Capture {
                face_size,
                mip_levels,
                ..
            } => (*face_size as usize, *mip_levels),
        }
    }

    /// 是否为运行时捕获源。
    pub fn is_capture(&self) -> bool {
        matches!(self, Self::Capture { .. })
    }

    /// 与 SceneProbe::sanitized 同一口径的收敛（供 runtime 直接调用）。
    pub fn sanitized(self) -> Self {
        match self {
            Self::Capture {
                kind,
                face_size,
                refresh_every,
                mip_levels,
            } => Self::Capture {
                kind,
                face_size: sanitize_face_size(face_size as usize) as u32,
                refresh_every: refresh_every.min(3600),
                mip_levels: mip_levels.clamp(1, MAX_SPECULAR_MIPS),
            },
            Self::File(f) => Self::File(f.sanitized()),
        }
    }
}

/// G4-P1：场景级局部反射探针。
///
/// `environment_map` 仍是索引 0 的**全局兜底探针**；这里是叠加的局部探针，
/// 片元按世界位置选最近若干个平滑混合。`#[serde(default)]` 保证老场景零迁移。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct SceneProbe {
    /// 唯一名字（仅作诊断/编辑器寻址）。
    pub name: String,
    /// 探针中心（世界坐标，单位米）。
    pub position: [f32; 3],
    /// 影响半径；混合权重按 `distance/radius` 衰减。`>0`，否则视为无效。
    pub radius: f32,
    /// HDR 源：离线文件（file）或运行时捕获（capture）。
    /// 老场景 JSON 直接写 equirect/faces 等字段，由 `untagged` 自动落到 File 变体（零迁移）。
    pub source: ProbeSource,
    /// 相对全局探针强度的倍率，缺省 1。
    pub intensity: f32,
    /// 该探针的镜面 LOD 偏移（正=更糊，负=更清晰），夹到 [-4, 4]。
    pub lod_bias: f32,
}

impl Default for SceneProbe {
    fn default() -> Self {
        Self {
            name: String::new(),
            position: [0.0; 3],
            radius: 1.0,
            source: ProbeSource::File(EnvironmentMapSettings::default()),
            intensity: 1.0,
            lod_bias: 0.0,
        }
    }
}

impl SceneProbe {
    /// 与场景其他数据同口径的收敛：非有限归零/缺省、半径与强度夹到合法区间。
    pub fn sanitized(self) -> Self {
        let finite3 = |v: [f32; 3], fallback: [f32; 3]| -> [f32; 3] {
            [
                if v[0].is_finite() { v[0] } else { fallback[0] },
                if v[1].is_finite() { v[1] } else { fallback[1] },
                if v[2].is_finite() { v[2] } else { fallback[2] },
            ]
        };
        Self {
            name: self.name.trim().to_string(),
            position: finite3(self.position, [0.0; 3]),
            radius: if self.radius.is_finite() {
                self.radius.clamp(1e-3, 1e6)
            } else {
                1.0
            },
            source: match self.source {
                ProbeSource::Capture {
                    kind,
                    face_size,
                    refresh_every,
                    mip_levels,
                } => ProbeSource::Capture {
                    kind,
                    face_size: sanitize_face_size(face_size as usize) as u32,
                    refresh_every: refresh_every.min(3600),
                    mip_levels: mip_levels.clamp(1, MAX_SPECULAR_MIPS),
                },
                ProbeSource::File(f) => ProbeSource::File(f.sanitized()),
            },
            intensity: if self.intensity.is_finite() {
                self.intensity.clamp(0.0, 1e4)
            } else {
                1.0
            },
            lod_bias: if self.lod_bias.is_finite() {
                self.lod_bias.clamp(-4.0, 4.0)
            } else {
                0.0
            },
        }
    }
}

/// G4-P1：平滑权重核，与 shader 的 `probe_weight` 逐字同源。
/// `d = distance / radius`：`d>=1` 权重 0，中心权重 1，`smoothstep` 保证边界平滑。
pub fn probe_weight(d: f32, intensity: f32) -> f32 {
    if !d.is_finite() || d >= 1.0 || d < 0.0 {
        return 0.0;
    }
    let t = d * d * (3.0 - 2.0 * d);
    (1.0 - t) * intensity
}

/// G4-P1：粗糙度感知降权。粗糙表面的高频反射本就该被 mip 抹平，
/// 局部探针的贡献随粗糙度降低，避免高频噪声与边界闪烁。
/// 与 shader 的 `roughness_probe_factor` 逐字同源。
pub fn roughness_probe_factor(roughness: f32) -> f32 {
    let r = roughness.clamp(0.0, 1.0);
    1.0 - 0.5 * r
}

/// G4-P1：把一组距离/半径/强度折算成归一化混合权重（含全局兜底权重 1）。
/// 返回 `Vec<(weight, lod_bias)>`，长度 = 局部探针数，权重可直接与全局探针混合。
pub fn probe_blend_weights(
    world_pos: [f32; 3],
    probes: &[SceneProbe],
    roughness: f32,
) -> Vec<(f32, f32)> {
    let rough_factor = roughness_probe_factor(roughness);
    probes
        .iter()
        .map(|p| {
            let dx = world_pos[0] - p.position[0];
            let dy = world_pos[1] - p.position[1];
            let dz = world_pos[2] - p.position[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            let w = probe_weight(dist / p.radius, p.intensity) * rough_factor;
            (w, p.lod_bias)
        })
        .collect()
}

#[cfg(test)]
#[path = "envmap_g4_p1_probe_tests.rs"]
mod g4_p1_probe_tests;

#[cfg(test)]
#[path = "envmap_g4_p2_source_tests.rs"]
mod g4_p2_source_tests;
