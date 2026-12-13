//! `KHR_gaussian_splatting`（B8）：3D 高斯点云的数据与投影数学。
//!
//! 这个模块只放**纯数据与纯函数**，不出现任何图形库类型。导入层（`r3e-asset`）
//! 从 glTF 读出 [`SplatCloud`]，渲染层（`r3e-render`）用它算屏幕空间的二次型；
//! 两端算的是同一份公式，所以「投影对不对」可以在无 GPU 的单元测试里钉死
//! （见 `splat_tests.rs`）。
//!
//! 规范位置：`KhronosGroup/glTF/extensions/2.0/Khronos/KHR_gaussian_splatting/README.md`。

use glam::{Mat3, Mat4, Quat, Vec3};

/// SH 全展开的系数总数（0→3 阶：1 + 3 + 5 + 7）。
///
/// 每个 splat 都用固定 16 槽存，渲染侧可以直接用 `degree` 算下标，
/// 不必再维护「每阶偏移表」。
pub const SPLAT_SH_TOTAL: usize = 16;

/// SH 0 阶基函数常数。规范给 `COLOR_0` 的回退公式是 `0.5 + SH_C0 * sh0`。
pub const SPLAT_SH_C0: f32 = 0.282_094_8;

// ---- SH 各阶基函数的常量（规范附录 A 的 "Table of Constants" 逐字抄下来）----
//
// 符号已含 Condon–Shortley 相位：`Y_{l,-m}` 的负号是**定义的一部分**，不是笔误。
// 抄错一个符号的表现是「某些视角偏色」，肉眼极难定位 —— 所以每条常量都在
// `splat_tests.rs` 里对着解析值钉住（轴方向上的取值可以手算）。
const SH_C1: f32 = 0.488_602_51;
const SH_C2_XY: f32 = 1.092_548_4;
const SH_C2_Z2: f32 = 0.315_391_57;
const SH_C2_X2Y2: f32 = 0.546_274_2;
const SH_C3_Y3X2Y2: f32 = -0.590_043_6;
const SH_C3_XYZ: f32 = 2.890_611_4;
const SH_C3_Y4Z2: f32 = -0.457_045_8;
const SH_C3_Z2Z2: f32 = 0.373_176_33;
const SH_C3_ZXY: f32 = 1.445_305_7;

/// SH 基函数在方向 `dir` 上的取值，按**导入端的槽序**排（0→15）。
///
/// 槽序与 `gltf_splat` 的打包顺序一致：0 阶 1 槽、1 阶 m=-1..1 三槽、
/// 2 阶 m=-2..2 五槽、3 阶 m=-3..3 七槽。`degree` 之外的槽恒为 0，
/// 所以「阶数门控」不需要调用方再做一次。
///
/// 规范要求方向是归一化的（`r = 1`），这里内部单位化；退化方向（零向量）
/// 只保留 0 阶项 —— 那正是「方向未知时用漫反射色」的合理回退。
pub fn sh_basis(degree: u8, dir: Vec3) -> [f32; SPLAT_SH_TOTAL] {
    let mut basis = [0.0_f32; SPLAT_SH_TOTAL];
    let d = if dir.length_squared() > 1e-12 {
        dir.normalize()
    } else {
        Vec3::ZERO
    };
    let (x, y, z) = (d.x, d.y, d.z);
    basis[0] = SPLAT_SH_C0;
    if degree < 1 {
        return basis;
    }
    // 1 阶：m=-1 → y，m=0 → z，m=1 → x
    basis[1] = -SH_C1 * y;
    basis[2] = SH_C1 * z;
    basis[3] = -SH_C1 * x;
    if degree < 2 {
        return basis;
    }
    // 2 阶：注意 m=0 用 `2z² − x² − y²`（即 `3z² − r²` 在 r=1 时的形态）
    basis[4] = SH_C2_XY * x * y;
    basis[5] = -SH_C2_XY * y * z;
    basis[6] = SH_C2_Z2 * (2.0 * z * z - x * x - y * y);
    basis[7] = -SH_C2_XY * x * z;
    basis[8] = SH_C2_X2Y2 * (x * x - y * y);
    if degree < 3 {
        return basis;
    }
    // 3 阶：`5z² − r²` 写成 `4z² − x² − y²`、`5z² − 3r²` 写成 `2z² − 3x² − 3y²`
    basis[9] = SH_C3_Y3X2Y2 * y * (3.0 * x * x - y * y);
    basis[10] = SH_C3_XYZ * x * y * z;
    basis[11] = SH_C3_Y4Z2 * y * (4.0 * z * z - x * x - y * y);
    basis[12] = SH_C3_Z2Z2 * z * (2.0 * z * z - 3.0 * x * x - 3.0 * y * y);
    basis[13] = SH_C3_Y4Z2 * x * (4.0 * z * z - x * x - y * y);
    basis[14] = SH_C3_ZXY * z * (x * x - y * y);
    basis[15] = SH_C3_Y3X2Y2 * x * (x * x - 3.0 * y * y);
    basis
}

/// 按方向求值 SH，返回**声明颜色空间里**的 RGB（含 `+0.5` 偏置，已钳到 `[0,1]`）。
///
/// 不做任何传递函数转换：规范要求「所有中间渲染步骤（尤其是 alpha 混合）
/// 必须在任何色域 / 传递函数转换之前完成」。转换发生在合成之后，
/// 见 `SplatPass` 的 resolve 阶段。
pub fn evaluate_sh(sh: &[[f32; 3]; SPLAT_SH_TOTAL], degree: u8, dir: Vec3) -> [f32; 3] {
    let basis = sh_basis(degree, dir);
    let mut color = [0.5_f32; 3];
    for (slot, weight) in basis.iter().enumerate() {
        if *weight == 0.0 {
            continue;
        }
        for (channel, value) in color.iter_mut().enumerate() {
            *value += *weight * sh[slot][channel];
        }
    }
    // 训练时的 0.5 偏置保证 0 阶落在 [0,1]，但高阶项可以把结果推出区间；
    // 规范给的回退公式明确要求钳制，单条 splat 的颜色也就统一在这里钳。
    for value in color.iter_mut() {
        *value = value.clamp(0.0, 1.0);
    }
    color
}

/// 3σ 截断对应的权重阈值 `exp(-0.5 * 9)`。
///
/// 片元着色器里 `weight < SPLAT_CUTOFF_WEIGHT` 的像素必须丢弃：3σ 之外的高斯
/// 尾巴在视觉上无贡献，却要付一遍混合带宽。
pub const SPLAT_CUTOFF_WEIGHT: f32 = 0.011_109;

/// 排序走「全排序」的 splat 上限；超过就降级为等距分桶。
///
/// 这个数字是拍的（没有真实资产量级可参考）：50k 条 `sort_by` 加一次上传
/// 在桌面 GPU 上约 1–2 ms，可以接受。降级**不是**「不排序」——见
/// [`SplatSortMode`] 的说明。
pub const SPLAT_SORT_FULL_LIMIT: usize = 50_000;

/// 分桶降级用的桶数。桶间从远到近、桶内保持原序。
pub const SPLAT_SORT_BUCKETS: usize = 1024;

/// splat 的颜色空间（规范 `colorSpace`，**必填**字段）。
///
/// 这个字段决定的是「重建出的 splat 颜色值活在哪个空间」，**不是**「画的时候
/// 先转一道线性」。规范写得很硬：
///
/// > all intermediate rendering steps (including but not limited to alpha blending)
/// > MUST be performed before any color gamut or transfer function conversions.
///
/// 也就是说 `srgb_rec709_display` 的 splat 必须**在 sRGB 域里做 alpha 混合**，
/// 混完再转线性；把每条 splat 先转线性再混是**另一种结果**（暗部差到 50%，
/// 见 `splat_pass.rs` 的 `srgb_blends_before_decoding`）。所以 [`SplatScreen::color`]
/// 一直保持在声明空间里，转换发生在渲染侧的 resolve 阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplatColorSpace {
    /// `srgb_rec709_display`：颜色是 BT.709 sRGB 显示域值，混合后统一解码成线性。
    #[default]
    SrgbRec709Display,
    /// `lin_rec709_display`：颜色已是 BT.709 线性值，混合后不需要解码。
    LinRec709Display,
}

impl SplatColorSpace {
    /// 规范字符串形态（写回文件 / 日志用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SrgbRec709Display => "srgb_rec709_display",
            Self::LinRec709Display => "lin_rec709_display",
        }
    }
}

/// 一团 3D 高斯（`KHR_gaussian_splatting` 的一个 primitive）。
///
/// 每个 splat primitive 一条记录，**不与 `MeshAsset` 合并**：一个资产里可能只有
/// 部分 mesh 的部分 primitive 带这个扩展，按资产摊平会让索引错位。
/// [`Self::mesh`] 就是为此存在的：渲染侧按「资产 + mesh 下标」取，命中才画。
#[derive(Debug, Clone, Default)]
pub struct SplatCloud {
    /// 网格名（日志 / 调试用）。
    pub name: String,
    /// 挂载节点的路径（与 `NodeAsset::path` 同口径）。
    pub node_path: String,
    /// 这个 primitive 所属的资产内 **mesh 下标**。
    pub mesh: u32,
    /// splat 条数（以下各表的长度都等于它）。
    pub count: usize,
    /// 世界坐标（已过 `bake_transform(world)` + `to_engine_axes`，与顶点同一口径）。
    pub positions: Vec<[f32; 3]>,
    /// 世界旋转（四元数 xyzw）：world 旋转 ∘ 局部旋转，再过 Z 镜像。
    pub rotations: Vec<[f32; 4]>,
    /// 世界缩放（线性，非负）：局部 scale × world 缩放的绝对值。
    pub scales: Vec<[f32; 3]>,
    /// 不透明度，0..1。
    pub opacities: Vec<f32>,
    /// 球谐系数，每 splat 固定 [`SPLAT_SH_TOTAL`] 槽（按 0→3 阶、阶内按 coef 顺序），
    /// 未定义的槽位为 0。
    pub sh: Vec<[[f32; 3]; SPLAT_SH_TOTAL]>,
    /// SH 阶数 0..=3。
    pub sh_degree: u8,
    /// 这团 splat **在 glTF 坐标系里的世界旋转**（四元数 xyzw）。
    ///
    /// 规范："The spherical harmonics coefficients SHOULD be transformed by the
    /// rotation component of the global transformation matrix of the glTF node"。
    /// 旋转一组 SH 系数与「把求值方向反向旋转」在数学上完全等价（每一阶在旋转下
    /// 封闭），所以这里存旋转、在求值时把方向转进局部系 —— 比 Wigner-D 矩阵
    /// 便宜好几个数量级，而且**没有截断误差**（不是近似）。
    ///
    /// 注意这是 **glTF 轴**（未经 Z 镜像）：系数本来就是 glTF 轴的，镜像属于
    /// 引擎侧的另一件事，`color_at` 里一并处理。
    pub sh_rotation: [f32; 4],
    /// 颜色空间。
    pub color_space: SplatColorSpace,
}

impl SplatCloud {
    /// 是否为空（空记录不应进 `AssetExtensions::splats`）。
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// 这团 splat 的世界旋转（退化数据回退到单位旋转）。
    ///
    /// `SplatCloud::default()` 给的是 `[0, 0, 0, 0]`，直接 `Quat::from_array`
    /// 再 `inverse()` 会得到 NaN —— 而 NaN 一旦进了颜色就会一路传到屏幕上，
    /// 排查成本极高。这里统一兜住。
    pub fn sh_rot(&self) -> Quat {
        let q = Quat::from_array(self.sh_rotation);
        if q.length_squared() > 1e-12 {
            q.normalize()
        } else {
            Quat::IDENTITY
        }
    }

    /// 第 `index` 个 splat 朝 `dir_world` 方向看的颜色。
    ///
    /// `dir_world` 是**引擎坐标系**里「相机 → splat」的单位方向（规范原文
    /// "vector from the camera position to the splat's mean"）。内部先转回 glTF 轴
    /// （Z 取反）再用 [`Self::sh_rot`] 的逆转进 splat 的局部系 —— 这样导入时抄下来的
    /// 系数一个都不用改。
    ///
    /// 返回值在**声明颜色空间里**（`srgb_rec709_display` 时是显示域值，不是线性），
    /// 合成完才转线性。理由见 [`SplatColorSpace`] 与 `evaluate_sh`。
    pub fn color_at(&self, index: usize, dir_world: Vec3) -> [f32; 3] {
        let Some(sh) = self.sh.get(index) else {
            return [0.5; 3];
        };
        let gltf = Vec3::new(dir_world.x, dir_world.y, -dir_world.z);
        let local = self.sh_rot().inverse() * gltf;
        evaluate_sh(sh, self.sh_degree, local)
    }

    /// 只看漫反射项的颜色：方向退化成零向量，`sh_basis` 只留下 0 阶。
    ///
    /// 这是规范给 `COLOR_0` 回退的公式（`0.5 + SH_C0 · sh0`）的同一份实现，
    /// 判据用它把「0 阶是否正确」与「高阶项是否干扰」分开。
    pub fn base_color(&self, index: usize) -> [f32; 3] {
        self.color_at(index, Vec3::ZERO)
    }
}

/// sRGB 电光转换（显示域 → 线性域），逐通道。
///
/// 用规范的分段式而不是 `powf(2.2)`：两者在 0.04 附近差到 1% 量级，
/// 而 splat 的基色常落在这个暗部区间。
pub fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// 一个 splat 投影到屏幕后的结果（像素单位）。
///
/// 片元着色器只吃这一份：像素偏移 `d` 的权重是 `exp(-0.5 · dᵀ A d)`，
/// `A = inv_cov`。把二次型放在 CPU 算，着色器里就只剩一次 2×2 乘法和一次 `exp`，
/// 而「协方差传得对不对」也就能在单元测试里逐值钉住。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplatScreen {
    /// 椭圆中心（像素坐标：左上原点、y 向下）。
    pub center: [f32; 2],
    /// 3σ 正方形的半边（像素）。实例化 quad 的尺寸就是它。
    pub half_extent: f32,
    /// `Σ⁻¹ = [[a, b], [b, c]]`，单位 1/px²。
    pub inv_cov: [f32; 3],
    /// 基色，**在 splat 声明的颜色空间里**（`srgb_rec709_display` 时不转线性）。
    ///
    /// 转换放在合成之后是规范的 MUST，所以这里存原值，由渲染侧的 resolve 统一解码。
    pub color: [f32; 3],
    /// 峰值不透明度（椭圆中心处的 alpha）。
    pub alpha: f32,
}

impl SplatScreen {
    /// 这个 splat 在屏幕上的像素包围盒 `[x0, y0, x1, y1]`（3σ 正方形）。
    pub fn bounds(&self) -> [f32; 4] {
        let h = self.half_extent;
        [
            self.center[0] - h,
            self.center[1] - h,
            self.center[0] + h,
            self.center[1] + h,
        ]
    }

    /// 像素偏移处的高斯权重（3σ 之外仍是正值，由调用方按 [`SPLAT_CUTOFF_WEIGHT`] 裁）。
    pub fn weight_at(&self, dx: f32, dy: f32) -> f32 {
        let [a, b, c] = self.inv_cov;
        let quad = a * dx * dx + 2.0 * b * dx * dy + c * dy * dy;
        (-0.5 * quad).exp()
    }
}

/// 由旋转与缩放构造世界空间协方差 `Σ = R · diag(s²) · Rᵀ`。
pub fn covariance(rotation: Quat, scale: Vec3) -> Mat3 {
    let r = Mat3::from_quat(rotation);
    r * Mat3::from_diagonal(scale * scale) * r.transpose()
}

/// 把世界空间协方差投到屏幕，得到像素空间的高斯。
///
/// `center` 是世界坐标、`cov_world` 是世界空间协方差（已含节点变换的传播：
/// `Σ = L·R·diag(s²)·Rᵀ·Lᵀ`，`L` 是节点线性部分 —— 非等比缩放会让主轴倾斜，
/// 这一步必须用完整矩阵，不能逐轴乘缩放）。
///
/// 返回 `None` 表示这个 splat 不该画：落在相机后方（或正好在光心），
/// 或者投影退化到没有面积。
///
/// 透视与正交都支持（由 `proj` 的 w 行自动分辨，调用方不必打标）：透视走
/// `ndc = p·xyz/(-z)` 的完整雅可比，正交走常数对角雅可比 —— 后者意味着
/// **同尺寸的 splat 在正交下不随距离缩小**，与光栅化出来的三角形一致。
pub fn project_covariance(
    view: &Mat4,
    proj: &Mat4,
    size: (u32, u32),
    center: Vec3,
    cov_world: Mat3,
    opacity: f32,
    color: [f32; 3],
) -> Option<SplatScreen> {
    let width = size.0.max(1) as f32;
    let height = size.1.max(1) as f32;

    let view_pos = view.transform_point3(center);
    let z = view_pos.z;
    // 相机朝 -Z（`Camera::view` 是 rh look_at），所以 z < 0 才在画面前方。
    // 阈值取 1e-4：再近的话透视除法会把单点放大到整屏，视觉上是一块糊。
    // 显式写 `is_nan`：`!(z < -1e-4)` 会顺手接住 NaN，但读起来像笔误。
    if z.is_nan() || z >= -1e-4 {
        return None;
    }

    // 视图空间的旋转部分（look_at 的线性部分，正交）把世界协方差搬进相机空间
    let view_rot = Mat3::from_mat4(*view);
    let cov_view = view_rot * cov_world * view_rot.transpose();

    // 透视雅可比：ndc_x = p00·x/(-z)，ndc_y = p11·y/(-z)
    let p00 = proj.x_axis.x;
    let p11 = proj.y_axis.y;
    if !(p00.is_finite() && p11.is_finite() && p00 > 0.0 && p11 > 0.0) {
        return None;
    }
    // 投影类型由 **w 行**判定，不靠调用方打标：透视的 w 行是 `(0,0,-1,0)`
    // （`w_axis.w == 0`），正交是仿射投影（`w_axis.w == 1`）。判据对两种矩阵都精确。
    //
    // 正交下没有透视除法，也就没有 `∂/∂z` 那一项：`ndc = (p00·x, p11·y)`，
    // 雅可比是常数对角阵 —— splat 的屏幕尺寸与它在多远处无关，这正是正交的定义。
    let orthographic = proj.w_axis.w > 0.5;
    let (row_x, row_y) = if orthographic {
        (Vec3::new(p00, 0.0, 0.0), Vec3::new(0.0, p11, 0.0))
    } else {
        let inv_neg_z = 1.0 / -z;
        (
            Vec3::new(p00 * inv_neg_z, 0.0, p00 * view_pos.x / (z * z)),
            Vec3::new(0.0, p11 * inv_neg_z, p11 * view_pos.y / (z * z)),
        )
    };

    // 2×2 二次型：Σ_ndc[i][j] = row_i · Σ_view · row_j
    let ndc_00 = row_x.dot(cov_view * row_x);
    let ndc_01 = row_x.dot(cov_view * row_y);
    let ndc_11 = row_y.dot(cov_view * row_y);

    // NDC → 像素：x 乘 w/2、y 乘 h/2（y 还要翻向，翻转不影响方差）
    let kx = width * 0.5;
    let ky = height * 0.5;
    let m00 = ndc_00 * kx * kx;
    let m01 = ndc_01 * kx * ky;
    let m11 = ndc_11 * ky * ky;
    if !(m00.is_finite() && m01.is_finite() && m11.is_finite()) {
        return None;
    }

    // 特征值只为定 quad 尺寸：半边长 = 3σ_max
    let half_trace = 0.5 * (m00 + m11);
    let disc = (0.5 * (m00 - m11)).powi(2) + m01 * m01;
    let lambda_max = (half_trace + disc.max(0.0).sqrt()).max(1e-6);
    // R4：极端拉伸时 quad 会爆掉，钳到 2× 屏幕边长（再大也没意义）
    let half_extent = (3.0 * lambda_max.sqrt()).min(2.0 * width.max(height));

    // Σ⁻¹：det 近 0（退化成一维线）时退成圆，避免除出 inf
    let det = m00 * m11 - m01 * m01;
    let inv_cov = if det.abs() > 1e-12 {
        [m11 / det, -m01 / det, m00 / det]
    } else {
        [1.0 / lambda_max, 0.0, 0.0]
    };

    // NDC 中心：透视要除 -z，正交不用（同一套 row 已经包含了这一点）
    let ndc_x = if orthographic {
        p00 * view_pos.x
    } else {
        p00 * view_pos.x / -z
    };
    let ndc_y = if orthographic {
        p11 * view_pos.y
    } else {
        p11 * view_pos.y / -z
    };
    Some(SplatScreen {
        center: [(ndc_x * 0.5 + 0.5) * width, (0.5 - ndc_y * 0.5) * height],
        half_extent,
        inv_cov,
        color,
        alpha: opacity.clamp(0.0, 1.0),
    })
}

/// 简写：从「旋转 + 缩放」而不是预乘好的协方差投影。语义见 [`project_covariance`]。
///
/// 参数多不是设计问题：这是一条「数据进、结果出」的纯函数，把 `view` / `proj` /
/// `size` / 位姿 / 颜色都摊在参数上，调用点才看得出它到底吃了哪些输入。
#[allow(clippy::too_many_arguments)]
pub fn project_splat(
    view: &Mat4,
    proj: &Mat4,
    size: (u32, u32),
    center: Vec3,
    rotation: Quat,
    scale: Vec3,
    opacity: f32,
    color: [f32; 3],
) -> Option<SplatScreen> {
    project_covariance(
        view,
        proj,
        size,
        center,
        covariance(rotation, scale),
        opacity,
        color,
    )
}

/// 本帧的排序路径（进统计，也决定画面质量的读数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplatSortMode {
    /// 没有 splat，一步都不做。
    #[default]
    None,
    /// 全排序：按到相机原点的距离从远到近。
    Full,
    /// 超过 [`SPLAT_SORT_FULL_LIMIT`] 时的降级：等距分桶，桶间远→近、桶内保持原序。
    ///
    /// **为什么不退回「不排序」**：splat 的合成是顺序相关的（back-to-front 前向合成），
    /// 不排序会让整片重叠区出现错误遮挡，而且画面上看不出是「故意的降级」。
    /// 分桶只损失同一桶内（距离相近、屏幕重叠最大）的顺序，是可控的退化。
    Buckets,
}

/// 按「到相机原点的距离」从远到近给出绘制顺序。
///
/// 键必须是**相机原点**（规范原文 "length of the vector from the splat to the camera
/// origin"），不是到像平面的深度 —— 透视下两者不等价，用错了远景顺序会翻转。
pub fn sort_far_to_near(positions: &[[f32; 3]], origin: Vec3) -> (Vec<u32>, SplatSortMode) {
    sort_far_to_near_with(positions, origin, SPLAT_SORT_FULL_LIMIT)
}

/// 同 [`sort_far_to_near`]，但排序上限可注入（判据要能强制走分桶路径）。
pub fn sort_far_to_near_with(
    positions: &[[f32; 3]],
    origin: Vec3,
    full_limit: usize,
) -> (Vec<u32>, SplatSortMode) {
    let count = positions.len();
    if count == 0 {
        return (Vec::new(), SplatSortMode::None);
    }
    let mut distances = Vec::with_capacity(count);
    for p in positions {
        let d = Vec3::from(*p) - origin;
        distances.push(d.length_squared());
    }
    if count <= full_limit {
        let mut order: Vec<u32> = (0..count as u32).collect();
        // 稳定排序：等距时保持原序，判据才有确定的期望值
        order.sort_by(|&a, &b| {
            distances[b as usize]
                .partial_cmp(&distances[a as usize])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return (order, SplatSortMode::Full);
    }

    // 分桶：按最大距离归一，计数排序两遍（O(n)），同桶内保持原序
    let max = distances
        .iter()
        .copied()
        .filter(|d| d.is_finite())
        .fold(0.0_f32, f32::max);
    let bucket_of = |d: f32| -> usize {
        if !d.is_finite() || max <= 0.0 {
            return 0;
        }
        (((d / max) * (SPLAT_SORT_BUCKETS - 1) as f32) as usize).min(SPLAT_SORT_BUCKETS - 1)
    };
    let mut counts = vec![0u32; SPLAT_SORT_BUCKETS];
    for d in &distances {
        counts[bucket_of(*d)] += 1;
    }
    // 桶间从远到近：远端桶（下标大）先写
    let mut offsets = vec![0u32; SPLAT_SORT_BUCKETS];
    let mut cursor = 0u32;
    for bucket in (0..SPLAT_SORT_BUCKETS).rev() {
        offsets[bucket] = cursor;
        cursor += counts[bucket];
    }
    let mut order = vec![0u32; count];
    for (index, d) in distances.iter().enumerate() {
        let bucket = bucket_of(*d);
        order[offsets[bucket] as usize] = index as u32;
        offsets[bucket] += 1;
    }
    (order, SplatSortMode::Buckets)
}

#[cfg(test)]
#[path = "splat_tests.rs"]
mod splat_tests;
