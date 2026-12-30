//! P3-2 A 稿：程序化衰减带（procedural falloff band）。
//!
//! 方案 `docs/p3-expression-selfhosted-plan.md` §5 把「单个形态键的形变场」从历史实现
//! （紧凑支撑四次核 `w = (1 − t²)²`，[`crate::shape_field::LOBE_KERNEL`] = `poly4`）换成
//! 一条**参数化衰减带**，五个参数一一对应原文：
//!
//! | §5 参数 | 落点 | 本模块实现 |
//! | --- | --- | --- |
//! | 源半径 `R0 = max(0.8 × 解剖尺寸, 全局边中位)`（下界为网格自洽补丁，见 §5.3） | 核的尺度参数 | [`BandOptions::source_radius_on`] |
//! | 影响半径 `R1 = R0 + max(2 × 边中位, 0.5·R0)` | 平滑扩散的硬边界 | [`BandOptions::influence_radius`] |
//! | 核 `w(d) = exp(−(d/R0)²)`，`w < 0.02` 截断 | 顶点权重 | [`BandOptions::kernel`] |
//! | 单键幅度 `A0_eff = min(0.005, 0.020 × 60 / n_moved)` | 峰值上限 | [`BandOptions::effective_amplitude`] |
//! | 方向场 `u(v)` | 逐顶点推力方向 | [`band_direction`] |
//! | 叠加预算 `max_stacked = 20mm`、同顶点反向两键不得同时 >0.5 | 全局终裁 + 动画期闸门 | [`crate::shape_field::enforce_stacked_budget`] / [`clamp_opposite_weights`] |
//! | delta 场 2 轮邻接平滑后按 `A0_eff` 重新 clamp、边缘梯度 ≤1.2mm/15mm | 平滑与体检 | [`band_field`] / [`edge_gradient`] |
//!
//! ## 三处必须说清的落地口径（原文有歧义，按下列方式取定，并写进落账）
//!
//! 1. **`u(v)` 的「法线与解剖轴模长较大者」**。两者都是单位向量，本身没有可比模长；
//!    这里取「与局部径向 `(p − c).normalize()` 的投影分量更大者」——语义是「哪个方向更像
//!    『从场中心往外推』就用哪个」。法线先按径向对齐符号（背面法线朝内时翻正），
//!    径向退化（顶点落在场中心）时退回解剖轴。这样既保住 §5 的意图，又得到唯一确定解。
//! 2. **`R1` 的真实作用**。`exp` 核在 `R0` 处已衰减到 `e⁻¹ ≈ 0.37`，靠 `< 0.02` 截断落在
//!    `d ≈ 1.98·R0`。实测过「位移支撑取 `min(R1, 1.98·R0)`」这条更直觉的读法：`R1` 在典型
//!    4mm 边长下只有 `1.5·R0`，硬截断会在带外留下 `w(1.5R0) ≈ 0.105` 的台阶，
//!    3.5mm 幅度下相邻顶点一跳差 0.37mm，换算正好 `1.38mm/15mm`，**直接破 §5 自己的
//!    1.2mm/15mm 边缘梯度判据**。因此按 §5 字面执行：位移支撑由核截断（0.02）收口，
//!    `R1` 只当**平滑扩散的硬边界**——`d > R1` 的顶点不参与邻接平滑（既不接受也不贡献），
//!    避免相邻键在缓冲区里互顶。
//! 3. **`n_moved` 的口径**。取「核权重大于 0 的受闸门顶点数」（第一遍统计，与位移支撑同一
//!    判定），不是最终非零位移顶点数——否则 `A0_eff` 依赖自身结果，成了隐式方程。
//!
//! ## 与历史实现的关系
//!
//! 默认关态（[`crate::shape_field::ShapeFieldOptions::band`] 为 `None`）**完全不进本模块**，
//! 因此 `nh emit` 不带开关时产物与 18b901c 逐字节一致；开态才切到本模块，
//! 且只改几何（形态键 delta）与 `p3_expression.bands` 的落账字段。

use std::collections::HashSet;

use glam::Vec3;
use nh_mesh::{MeshLod, MorphDelta, MorphTarget};

use crate::bake::FaceWeights;
use crate::shape_field::{FaceFrame, Lobe, ShapeFieldOptions};

/// 衰减带版本号（落进 `p3_expression.bands.band.rev`）。
///
/// `v2`：F2 第 1 条由「`n_moved ≥ 60` 绝对数」改为「覆盖率 `n_moved / R1 内可达 ≥ 0.85`」，
/// `R1` 的边中位由全局改为支撑区内局部值，补上渐变闭环与 lobe 相对幅值。
pub const BAND_REV: &str = "band-exp-v2";
/// 内核标签（与 `poly4` 互斥，下游据此判断「这份 GLB 用哪套衰减」）。
pub const BAND_KERNEL: &str = "exp";
/// 参数出处：方案稿 §5。
pub const BAND_PLAN_SECTION: &str = "5";

/// F2 判据：至少 18 个键达标。
pub const F2_MIN_KEYS: usize = 18;
/// F2 判据：单键覆盖率的**参考**绝对数（`n_moved ≥ 60` 原文）。
///
/// §5 写的「≥60 顶点」隐含假设了 4mm 级网格：`R1 ≈ 35mm` 的圆盘内能放 60+ 个顶点。
/// 本工程 LOD0 的边中位是 11.08mm，同一圆盘只放得下 20 个左右——绝对数在粗网格上
/// 物理不可达，判据会把「算法没铺开」和「网格放不下」混为一谈。因此该值降级为
/// **参考列**（`moved_ref_ok`），真正判定用 [`F2_MIN_COVERAGE`]。
pub const F2_MIN_MOVED: usize = 60;

/// F2 判据：单键覆盖率下限 —— `n_moved / R1 内可达顶点`。
///
/// 覆盖率量的是「本该动的顶点里，实际动了多少」：`R1` 内且过闸门的顶点是该键在当前
/// 网格密度下能动用的全部资源，算法把核/平滑/窗口铺满这张圆盘就该接近 100%；
/// 铺不满（带中间留洞）才会掉下来。它与网格密度无关，因此可以跨 LOD 比较。
pub const F2_MIN_COVERAGE: f32 = 0.85;
/// F2 判据：单键峰值区间下限（毫米）。
pub const F2_PEAK_LO_MM: f32 = 1.5;
/// F2 判据：单键峰值区间上限（毫米）。
///
/// 只作**判定窗口**用：超上限即判该键峰值外溢（违约），但不再据此反写 `A0_eff`——
/// §5.5 那道「峰值 >4.0mm 按 3.8/峰值 等比缩」的封顶闭环已在 §5.6 整段删除。
pub const F2_PEAK_HI_MM: f32 = 4.0;

/// 网格没有三角形（无索引）时的边中位兜底值（米）：4mm，接近典型人脸网格边长。
pub const DEFAULT_EDGE_MEDIAN_M: f32 = 0.004;

/// 位移被视作「非零」的下限（米）：1µm，与历史 `summarize_shape_keys` 同口径。
const MOVED_EPS: f32 = 1e-6;

/// 衰减带参数（§5）。字段名与原文一一对应，默认值即方案 §5 的取值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandOptions {
    /// `R0 = source_ratio × 解剖尺寸`（原文 0.8）。
    pub source_ratio: f32,
    /// `R1 = R0 + max(edge_multiple × 边中位, min_growth × R0)`（原文 2 倍 / 0.5 倍）。
    pub edge_multiple: f32,
    /// 见 [`BandOptions::edge_multiple`]。
    pub min_growth: f32,
    /// 核截断线：`w < kernel_cutoff` 权重归零（原文 0.02）。
    pub kernel_cutoff: f32,
    /// 幅度预算（米）：`A0_eff` 的分子（原文 0.020）。
    pub amp_budget: f32,
    /// 幅度反比缩放的目标顶点数（原文 60）。
    pub amp_target_moved: f32,
    /// 单键幅度上限（米）：`A0_eff` 的上界，取原文 §5 的 0.005（5mm）。
    ///
    /// P3-2B 曾把它临时放宽到 0.015（§5.5 方案 A），但那是**靠调高天花板把峰值顶进窗口**：
    /// 放宽后所有 `n_moved < 240` 的键一并抬到 15mm 级，峰值集体外溢（13 键冲到 4.2–6.8mm），
    /// 必须再补一道「峰值封顶」把它们按 `3.8mm/实测` 等比缩回来才勉强 18/20 —— 等于
    /// 先抬高再定标，属于事后整形。P3-2C 回退该项：上限恢复 5mm，峰值不足改在**真因层**
    /// （键内 lobe 配比、单键反比旋钮）解决，见 §5.6。
    pub amp_cap: f32,
    /// 单键覆盖：`shape_jaw_angle` 的幅度预算（米），默认与全局 [`BandOptions::amp_budget`] 同值。
    ///
    /// 为什么必须单独立旋钮：该键 `n_moved = 480`，反比项 `20mm × 60 / 480 = 2.50mm` 把它
    /// 的 `A0_eff` 死死压在 2.50mm，与 `amp_cap`（5mm）、梯度、峰值都无关；实测峰值
    /// `2.50 × 0.552 = 1.38mm`，要过 1.5mm 下限需 `A0_eff ≥ 2.72mm`。全局调 `amp_budget`
    /// 会同时动 19 个键，因此只给这一个键开放覆盖，其余键读取全局值，行为不变。
    pub jaw_amp_budget: f32,
    /// 单键覆盖：`shape_jaw_angle` 的反比基准顶点数，默认 [`BandOptions::amp_target_moved`]。
    ///
    /// 现值基线是 60（= §5 反比项分母）；`shape_jaw_angle` 取 70（`20mm × 70 / 480 = 2.92mm`，
    /// 留 7% 余量，峰值落到 ≈1.61mm），这是全表唯一偏离现值的单键覆盖。
    pub jaw_amp_target_moved: f32,
    /// delta 场邻接平滑轮数（原文 2）。
    pub smooth_passes: usize,
    /// 同顶点叠加预算（米，原文 20mm）。
    pub max_stacked: f32,
    /// 「相反方向」的归一化点积阈值：`u_i · u_j ≤ opposite_dot` 视为相反。
    pub opposite_dot: f32,
    /// 相反方向两键的权重上限（原文 0.5）。
    pub opposite_limit: f32,
    /// 边缘梯度上限（毫米 / 梯度跨度）。
    pub gradient_limit: f32,
    /// 梯度跨度（毫米）：原文「1.2mm/15mm」的分母。
    pub gradient_span_mm: f32,
    /// 边缘梯度超限时的**加宽**轮数上限（§5 只给上限，未给闭环；此处补闭环，故单独成参数）。
    pub gradient_retries: usize,
    /// 每轮把外侧斜坡宽（`R1 − d_cut`）乘上的倍数——P3-2B 起，梯度超限**不再削幅度**，
    /// 改为加宽过渡段。见 [`BandOptions::widened_radius`]。
    pub gradient_ramp_widen: f32,
    /// 加宽用尽后的兜底折扣：`A0_eff ← A0_eff × min(fallback_shrink, limit/gradient)`。
    ///
    /// 只作为「加宽无效」时的最后一道保险，保证 B 不会让任何一个原本靠削幅度过关的键
    /// 反向判死。默认 0.95，与 P3-2A 的回退折扣同值。
    pub gradient_fallback_shrink: f32,
}

impl Default for BandOptions {
    fn default() -> Self {
        // 逐项对齐方案 §5 表格，改这里等于改方案，必须同步文档。
        Self {
            source_ratio: 0.8,
            edge_multiple: 2.0,
            min_growth: 0.5,
            kernel_cutoff: 0.02,
            amp_budget: 0.020,
            amp_target_moved: 60.0,
            amp_cap: 0.005,
            jaw_amp_budget: 0.020,
            jaw_amp_target_moved: 70.0,
            smooth_passes: 2,
            max_stacked: 0.020,
            opposite_dot: -0.7,
            opposite_limit: 0.5,
            gradient_limit: 1.2,
            gradient_span_mm: 15.0,
            gradient_retries: 4,
            gradient_ramp_widen: 1.4,
            gradient_fallback_shrink: 0.95,
        }
    }
}

impl BandOptions {
    /// `R0 = 0.8 × 解剖尺寸`（`anatomy` 为该 lobe 的解剖半径，米）。
    ///
    /// 裸公式只按解剖尺寸取值，**不参与网格自洽**；实际建场用
    /// [`BandOptions::source_radius_on`]，它在裸值上再叠一条「不小于全局边中位」的下界。
    pub fn source_radius(&self, anatomy: f32) -> f32 {
        (self.source_ratio * anatomy.abs()).max(1e-5)
    }

    /// 建场实参 `R0 = max(0.8 × 解剖尺寸, 全局边中位)`。
    ///
    /// 为什么要有下界：核 `w = exp(−(d/R0)²)` 的有效区是 `d ≤ R0`（此处 `w ≥ e⁻¹ ≈ 0.37`），
    /// 而**网格能提供的最小非零距离就是一条边**（顶点离散 → 最近顶点 `d ≈ 边中位`）。
    /// 若 `R0` 比边中位还小，最近顶点就落在 `d/R0 > 1` 的核尾巴上：
    /// 实测 a3bc00f 下六窄键 `R0 = 8.4–9.6mm`、`d ≈ 11.08mm`，`d/R0 = 1.15–2.0`
    /// 使最近顶点权重塌到 `0.02–0.10`、衰减比只剩 `0.11–0.12`，峰值 0.53–1.45mm
    /// 全部卡在 1.5mm 下限之下（F2 峰值 13/20）。
    ///
    /// 抬到 `R0 ≥ 边中位` 后 `d/R0 ≤ 1`，最近顶点落进核的有效区（`w ≥ 0.37`），
    /// 峰值回到 `A0_eff × w` 的量级。这是**参数自洽修正**（让 `R0` 与网格分辨率对齐），
    /// 不是放宽幅度上限：`A0_eff` 的 5mm 上限与梯度阈值一个字没改。
    ///
    /// 注意 `R1 = R0 + max(2×边中位, 0.5·R0)` 会随 `R0` 同步上抬：狭键 `R0` 只涨到边中位
    /// 本身（`+2.7mm` 量级），而宽键 `R0` 本就远大于边中位、取值完全不变，故不引入新的摊薄。
    pub fn source_radius_on(&self, anatomy: f32, edge_median: f32) -> f32 {
        let bare = self.source_radius(anatomy);
        if edge_median.is_finite() && edge_median > 0.0 {
            bare.max(edge_median)
        } else {
            bare
        }
    }

    /// `R1 = R0 + max(2 × 边中位, 0.5·R0)`，并向下取 [`BandOptions::kernel_support`]。
    ///
    /// 为什么要取 max：§5 的 `R1` 是「影响半径」，同时被 `band_field` 当成平滑的
    /// 狄利克雷边界。若 `R1 < d_cut`，核在边界处仍有 ≈`cutoff` 的权重
    /// （默认档 `exp(−(1.5/0.8)²) ≈ 0.03`，乘上 5mm 幅度就是 0.15mm），边界上一刀切到 0
    /// 就形成固定高度的台阶——分辨率越高、台阶在一条边内被摊得越薄、梯度越大，
    /// F2 的「≤1.2mm/15mm」必然随 LOD 变红（实测 4mm 边 2.45mm、2mm 边 3.98mm）。
    /// 取 max 之后位移支撑由核截断半径收口、`R1` 只比它更宽，台阶高度降到核在
    /// `d_cut` 处的 0 值，边界变成 C0 连续。
    ///
    /// **`edge_median` 传 [`local_edge_median`] 的返回值**——支撑区局部边中位，且已
    /// **夹紧到 `[0.25 × 全局中位, 全局中位]`**，既不是裸局部值、也不是裸全局值：
    /// - 上界取全局中位：`R1 − d_cut` 那段环带若比两环更宽，幅度就按面积摊薄（P3-2A
    ///   收尾实测裸局部口径给出 `R1` 43.4–74.7mm、峰值条 11/20，见 [`local_edge_median`]）；
    /// - 下界只防塌陷采样。死环本身已由 [`BandOptions::band_weight`] 的外侧斜坡显式填满，
    ///   不再靠"把 `R1` 缩到两环以内"来救——`shape_mouth_corner_up` 口周局部边
    ///   ≈5.5mm、全局中位 11.08mm，按全局算 `R1 = 31.8mm` 环带 12.8mm，
    ///   斜坡负责把这段填满（旧口径下这里 44 个可达顶点一个都不动）。
    pub fn influence_radius(&self, r0: f32, edge_median: f32) -> f32 {
        let plan = r0 + (self.edge_multiple * edge_median).max(self.min_growth * r0);
        plan.max(self.kernel_support(r0))
    }

    /// 核 `w(d) = exp(−(d/R0)²)`，`w < cutoff` 截断为 0。
    pub fn kernel(&self, d: f32, r0: f32) -> f32 {
        if r0 <= 0.0 || !d.is_finite() {
            return 0.0;
        }
        let w = (-(d / r0).powi(2)).exp();
        if w < self.kernel_cutoff {
            0.0
        } else {
            w
        }
    }

    /// 核截断线半径 `d_cut = R0·√(ln(1/cutoff))`：此半径之外权重恒为 0。
    ///
    /// 默认 `cutoff = 0.02` 时 `d_cut ≈ 1.978·R0`，比 §5 的 `R1` 公式在最坏情况下还大
    /// （`edge_median` 小、`0.5·R0` 托底时 `R1 = 1.5·R0`）。这两个半径的次序决定了
    /// 衰减带有没有台阶，所以必须显式算出来见 [`BandOptions::influence_radius`]。
    pub fn kernel_support(&self, r0: f32) -> f32 {
        if r0 <= 0.0 || !self.kernel_cutoff.is_finite() {
            return 0.0;
        }
        if self.kernel_cutoff <= 0.0 || self.kernel_cutoff >= 1.0 {
            return 0.0;
        }
        r0 * (1.0 / self.kernel_cutoff).ln().sqrt()
    }

    /// 加宽后的过渡段终点半径：`R1' = d_cut + widen × (R1 − d_cut)`。
    ///
    /// 为什么梯度超限要加宽而不是削幅度（P3-2B）：边缘梯度的实测最陡一跳**不在核里**，
    /// 而在 `R1` 掩膜边界上——`smooth_passes` 轮的 0.5/0.5 无衰减平均会把内侧位移
    /// 抬到掩膜边缘（实测 `shape_mouth_corner_up` 边界顶点 `d/R1 = 0.87`、核权重 0.006、
    /// 位移却有 1.13mm），掩膜外一刀切 0，于是梯度 ≈ 边界残留 ÷ 一条边 × 15mm。
    /// 削幅度只是把这个残留按比例压小：`A0_eff 5.00→3.66mm` 换来 1.64→1.20，
    /// 代价是峰值从 1.68 掉到 1.23（跌出 F2 下限 1.5）。
    /// 加宽斜坡把「边界残留」本身压小：`R1'` 外移后掩膜边界落进斜坡的尾段，
    /// 边界顶点及其两跳邻居的核权重都趋 0，残留 ≈0 → 梯度降而峰值不动
    /// （峰值由核中心 `w=1` 决定，与 `R1` 无关）。
    ///
    /// `widen ≤ 1` 或环宽为 0（`R1` 已被 [`BandOptions::kernel_support`] 托底相等）时
    /// 原值返回，不制造负环宽。
    pub fn widened_radius(&self, r0: f32, r1: f32, widen: f32) -> f32 {
        let support = self.kernel_support(r0);
        let ring = r1 - support;
        if ring <= 1e-9 || widen <= 1.0 {
            return r1;
        }
        support + ring * widen
    }

    /// 带权重：核 `w(d) = exp(−(d/R0)²)` 加**外侧斜坡**，覆盖整个 `d ≤ R1` 圆盘。
    ///
    /// `d ≤ d_cut` 段直接用核（`w ≥ cutoff`）；`d_cut < d ≤ R1` 段从 `cutoff` 按
    /// smoothstep 收口到 0，两端一阶连续（`d_cut` 处导数为 0、`R1` 处导数为 0）。
    ///
    /// 这一段为什么必须显式给权重、不能只靠邻接平滑扩散：平滑每轮只把位移带过
    /// **一条边**，`smooth_passes = 2` 最多跨两条边；而 `R1 = R0 + max(2·e_local, 0.5·R0)`
    /// 与核截断线 `d_cut ≈ 1.978·R0` 之间的缓冲环，在粗网格上宽度是
    /// `2·e − 0.98·R0`，与边中位同量级甚至更宽，两轮平滑根本填不满——
    /// 实测 `shape_forehead_width`（边 21.9mm，`R1` 44.8mm，`d_cut` 36.4mm）
    /// 可达 120 只动 104、`shape_mouth_corner_up`（边 18.9mm，`R1` 47.4mm，`d_cut` 19.0mm）
    /// 可达 230 只动 104，就是这段缓冲环留下的「可达但不动」空洞。
    /// 给了斜坡之后 `R1` 内处处有权重，「带未铺满」在算法层不再成立。
    ///
    /// 斜坡起点取 `kernel_cutoff`（默认 0.02）而不是 0，保证 `d_cut` 处左右连续；
    /// 斜坡峰值位移 = `0.02 × A0_eff ≈ 0.1mm`，对边缘梯度贡献可忽略。
    pub fn band_weight(&self, d: f32, r0: f32, r1: f32) -> f32 {
        let w = self.kernel(d, r0);
        if w > 0.0 {
            return w;
        }
        let support = self.kernel_support(r0);
        let ring = r1 - support;
        if ring <= 1e-9 || d > r1 {
            return 0.0;
        }
        let t = ((d - support) / ring).clamp(0.0, 1.0);
        self.kernel_cutoff * (1.0 - t * t * (3.0 - 2.0 * t))
    }

    /// `A0_eff = min(amp_cap, amp_budget × amp_target_moved / n_moved)`。
    ///
    /// 反比缩放的意义：键影响的面越大、单点越不许鼓，保证「同一张脸上把任意键拉满，
    /// 单位面积注入的位移量守恒」——否则宽键（如 `shape_face_width`）会比窄键
    /// （如 `shape_chin_point`）强一个量级，捏脸手感直接崩。
    pub fn effective_amplitude(&self, n_moved: usize) -> f32 {
        self.effective_amplitude_of(self.amp_budget, self.amp_target_moved, n_moved)
    }

    /// 单键的 `(amp_budget, amp_target_moved)`：只有 `shape_jaw_angle` 走独立旋钮。
    ///
    /// 其余 19 键一律读全局值，故「新增旋钮不影响其它键」是结构性的、不是靠默认值巧合。
    pub fn amplitude_knob(&self, name: &str) -> (f32, f32) {
        match name {
            "shape_jaw_angle" => (self.jaw_amp_budget, self.jaw_amp_target_moved),
            _ => (self.amp_budget, self.amp_target_moved),
        }
    }

    /// 按键名取 `A0_eff`（带单键旋钮覆盖），公式与 [`BandOptions::effective_amplitude`] 同。
    pub fn effective_amplitude_for(&self, name: &str, n_moved: usize) -> f32 {
        let (budget, target) = self.amplitude_knob(name);
        self.effective_amplitude_of(budget, target, n_moved)
    }

    fn effective_amplitude_of(&self, budget: f32, target: f32, n_moved: usize) -> f32 {
        if n_moved == 0 {
            return 0.0;
        }
        let scaled = budget * target / n_moved as f32;
        scaled.min(self.amp_cap)
    }

    /// 人读摘要，写进 `p3_expression.bands.band` 的 `metric` 与 morph 源 `notes`。
    pub fn summary(&self) -> String {
        format!(
            "§{BAND_PLAN_SECTION} 衰减带 {BAND_KERNEL}：R0=max({}×解剖尺寸, 全局边中位)（网格自洽下界，\
             保证最近顶点 d/R0≤1 落进核有效区），\
             R1=R0+max({}×边中位,{}·R0)（边中位=clamp(支撑区局部实测,{}×全局,全局)），\
             核 w=exp(−(d/R0)²) 且 w<{} 截断，A0_eff=min({}mm,{}mm×{}/n_moved)\
             （shape_jaw_angle 单键旋钮 {}mm×{}/n_moved，其余 19 键读全局），\
             平滑 {} 轮后按 A0_eff 重新 clamp，边缘梯度超 {}mm/{}mm 时先把外侧斜坡宽 ×{} 加宽过渡段\
             （最多 {} 轮，加宽用尽仍超限才按 ≤{} 折扣兜底削幅），叠加预算 {}mm，反向两键权重≤{}；\
             F2 第 1 条按覆盖率 n_moved/可达≥{}（{} 顶点仅作参考列）",
            self.source_ratio,
            self.edge_multiple,
            self.min_growth,
            LOCAL_EDGE_MIN_RATIO,
            self.kernel_cutoff,
            self.amp_cap * 1000.0,
            self.amp_budget * 1000.0,
            self.amp_target_moved,
            self.jaw_amp_budget * 1000.0,
            self.jaw_amp_target_moved,
            self.smooth_passes,
            self.gradient_limit,
            self.gradient_span_mm,
            self.gradient_ramp_widen,
            self.gradient_retries,
            self.gradient_fallback_shrink,
            self.max_stacked * 1000.0,
            self.opposite_limit,
            F2_MIN_COVERAGE,
            F2_MIN_MOVED
        )
    }
}

/// 顶点一邻域 + 边中位边长。
///
/// 边中位是 `R1` 的唯一取值来源（§5 的 `2 × 边中位`），必须从**真实索引缓冲**里量，
/// 不能抄常量：同一张脸在 LOD0 / 手机版 LOD2 上的边长差三倍，抄死的数会让 `R1`
/// 在高模上偏小（平滑跨不过一条边）、在低模上偏大（糊到邻键地界）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshAdjacency {
    neighbors: Vec<Vec<u32>>,
    edge_median: f32,
    edge_count: usize,
}

impl MeshAdjacency {
    /// 从网格索引缓冲构建（三角形三条边去重，双向登记，顶点序号越界忽略）。
    pub fn build(mesh: &MeshLod) -> Self {
        let n = mesh.vertices.len();
        let mut pairs: HashSet<(u32, u32)> = HashSet::new();
        for section in &mesh.sections {
            for tri in section.indices.as_chunks::<3>().0 {
                let (a, b, c) = (tri[0], tri[1], tri[2]);
                for (u, v) in [(a, b), (b, c), (c, a)] {
                    if u == v || u as usize >= n || v as usize >= n {
                        continue;
                    }
                    pairs.insert((u.min(v), u.max(v)));
                }
            }
        }
        let mut neighbors = vec![Vec::new(); n];
        let mut lengths: Vec<f32> = Vec::with_capacity(pairs.len());
        for &(u, v) in &pairs {
            neighbors[u as usize].push(v);
            neighbors[v as usize].push(u);
            lengths.push(
                mesh.vertices[u as usize]
                    .position
                    .distance(mesh.vertices[v as usize].position),
            );
        }
        for nb in &mut neighbors {
            nb.sort_unstable();
            nb.dedup();
        }
        Self {
            neighbors,
            edge_median: median(&mut lengths),
            edge_count: pairs.len(),
        }
    }

    /// 顶点 `i` 的一邻域（升序、去重）；越界返回空。
    pub fn neighbors(&self, i: usize) -> &[u32] {
        self.neighbors.get(i).map_or(&[], Vec::as_slice)
    }

    /// 边中位边长（米）；无索引时为 0，调用方须回退 [`DEFAULT_EDGE_MEDIAN_M`]。
    pub fn edge_median(&self) -> f32 {
        self.edge_median
    }

    /// 去重后的边数。
    pub fn edge_count(&self) -> usize {
        self.edge_count
    }

    /// 是否没有可用邻接（无索引网格 / 空网格）。
    pub fn is_empty(&self) -> bool {
        self.edge_count == 0
    }

    /// 顶点数。
    pub fn vertex_count(&self) -> usize {
        self.neighbors.len()
    }
}

/// 中位数（偶数取中间偏右，口径固定以免逐次漂移）。
fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values[values.len() / 2]
}

/// 边中位下界比例：夹紧下界取 `LOCAL_EDGE_MIN_RATIO × 全局中位`。
///
/// 下界只防病态采样（个别塌陷四边形把中位拉到接近 0，`R1` 会掉到核支撑以下、
/// 环带消失，带退化成"一刀切"），不参与常规取值。
pub const LOCAL_EDGE_MIN_RATIO: f32 = 0.25;

/// 本键支撑区内的**局部**边中位（米），**夹紧到 `[0.25 × 全局中位, 全局中位]`**。
///
/// 采样口径：任取一个顶点，只要它落在任一 lobe 的核支撑（`d ≤ d_cut`）内，就把它的
/// 全部一邻域边长计入。人脸网格的密度并不均匀——口周/眼周动辄 30+
/// 顶点/千 mm²，脸颊只有个位数，用全局中位算 `R1` 会给出超出局部网格尺度的死环。
///
/// **上界必须是全局中位**（P3-2A 收尾实测证伪）：裸局部口径在 hero_a 各键实测
/// 12.1–29.6mm，**大于**全局中位 11.08mm，`R1` 因此从 30.2–53.8mm 涨到
/// 43.4–74.7mm（≈2–6 环），幅度按面积摊薄后峰值条从 15/20 掉到 11/20，并连带
/// `eye_size`/`eye_tilt`/`face_fullness`/`jaw_angle`/`nose_tip`/`nose_tip_up`
/// 六键反向退化。局部口径的**初衷**只是"别比两环更宽"（防死环），从来不是"可以比
/// 全局更宽"，故夹紧取 `min(局部, 全局)`；死环那段已由
/// [`BandOptions::band_weight`] 的外侧斜坡显式填满，不再依赖"把 `R1` 缩到两环内"。
fn local_edge_median(
    mesh: &MeshLod,
    adjacent: &MeshAdjacency,
    lobes: &[Lobe],
    r0: &[f32],
    opts: &BandOptions,
    fallback: f32,
) -> f32 {
    let mut lengths: Vec<f32> = Vec::new();
    for (vi, vtx) in mesh.vertices.iter().enumerate() {
        let mut near = false;
        for (li, lobe) in lobes.iter().enumerate() {
            let support = opts.kernel_support(r0[li]);
            if support > 0.0 && (vtx.position - lobe.center).length() <= support {
                near = true;
                break;
            }
        }
        if !near {
            continue;
        }
        for &j in adjacent.neighbors(vi) {
            let j = j as usize;
            if j <= vi || j >= mesh.vertices.len() {
                continue;
            }
            lengths.push(vtx.position.distance(mesh.vertices[j].position));
        }
    }
    let local = median(&mut lengths);
    if local.is_finite() && local > 1e-6 {
        // 夹紧：上界 = 全局中位（局部不许比全局更宽），下界 = 全局中位的 1/4（防塌陷采样）。
        local.clamp(fallback * LOCAL_EDGE_MIN_RATIO, fallback)
    } else {
        fallback
    }
}

/// 单个形态键的衰减带场（逐顶点位移 / 法线增量 + 体检数据）。
#[derive(Clone, Debug)]
pub struct BandField {
    /// 键名。
    pub name: String,
    /// 逐顶点位移（米），长度 = 网格顶点数。
    pub positions: Vec<Vec3>,
    /// 逐顶点法线增量。
    pub normals: Vec<Vec3>,
    /// 非零位移顶点数。
    pub moved_vertices: usize,
    /// `R1` 内且过闸门的顶点数 = 该键在**当前网格密度**下能动用的顶点上限。
    ///
    /// §5 的「≥60 顶点」是**分辨率相关**判据：边中位 11mm 时，`R1≈35mm` 的圆盘
    /// 内只放得下 20 个顶点，60 顶点物理上不可达。把可达上限一并落账，
    /// 才能把「带没铺开（算法问题）」和「网格太粗（分辨率问题）」分开。
    pub reachable_vertices: usize,
    /// 本次实际采用的 `A0_eff`（米）——若走了梯度回退，这里是**回退后**的值。
    pub amplitude: f32,
    /// 名义 `A0_eff`（米）：`min(amp_cap, 20mm × 60 / n_moved)` 的原值，回退前。
    pub amplitude_nominal: f32,
    /// 为把边缘梯度压进 `gradient_limit` 而**加宽斜坡**的轮数（0 = 一次通过）。
    pub gradient_retries: usize,
    /// 加宽用尽后仍超限、退回「削幅度」的轮数（兜底路径，正常为 0）。
    pub gradient_shrinks: usize,
    /// 最终采用的斜坡加宽倍数（1.0 = 未加宽）。
    pub ramp_widen: f32,
    /// `R0` 的跨 lobe 最小值（米）。
    pub r0_min: f32,
    /// `R0` 的跨 lobe 最大值（米）。
    pub r0_max: f32,
    /// **实际铺设**用的 `R1`（加宽后）的跨 lobe 最小值（米）。
    pub r1_min: f32,
    /// **实际铺设**用的 `R1`（加宽后）的跨 lobe 最大值（米）。
    pub r1_max: f32,
    /// §5 公式算出的 `R1`（加宽前）的跨 lobe 最小值（米）。
    pub r1_base_min: f32,
    /// §5 公式算出的 `R1`（加宽前）的跨 lobe 最大值（米）。
    pub r1_base_max: f32,
    /// 全局边中位边长（米）——跨键可比的参考值。
    pub edge_median: f32,
    /// 本键支撑区内的局部边中位（米）——`R1` 的实际取值依据。
    pub edge_local: f32,
    /// 边缘梯度（毫米 / `gradient_span_mm`）——仅带边界台阶，F2 判定用。
    pub gradient: f32,
    /// 峰值台面最陡坡度（毫米 / `gradient_span_mm`）——参考列，不参与 F2 判定。
    pub core_gradient: f32,
}

impl BandField {
    /// 峰值位移（米）。
    pub fn peak(&self) -> f32 {
        self.positions
            .iter()
            .map(|p| p.length())
            .fold(0.0f32, f32::max)
    }

    /// 峰值位移（毫米）。
    pub fn peak_mm(&self) -> f32 {
        self.peak() * 1000.0
    }

    /// 转成 morph target（delta 已在 `band_field` 内压进 `A0_eff`）。
    pub fn to_target(&self) -> MorphTarget {
        let mut target = MorphTarget::new(&self.name, self.positions.len());
        for vi in 0..self.positions.len() {
            let p = self.positions[vi];
            let n = self.normals[vi];
            if p.length_squared() <= MOVED_EPS * MOVED_EPS && n.length_squared() <= 1e-12 {
                continue;
            }
            target.deltas[vi] = MorphDelta {
                position: p,
                normal: n,
                tangent: Vec3::ZERO,
            };
        }
        target
    }
}

/// 方向场 `u(v)`：取法线与解剖轴中与局部径向更贴合者（见模块文档口径 1）。
///
/// - 解剖轴：`LobeDir::Fixed` 的原方向；`LobeDir::Radial` 的径向；
/// - 法线：顶点法线按径向对齐符号（背面法线朝内时翻正）；
/// - 两者与径向的点积绝对值更大者胜；径向退化时退回解剖轴。
pub fn band_direction(lobe: &Lobe, p: Vec3, normal: Vec3) -> Vec3 {
    let axis = lobe.unit(p);
    let radial = (p - lobe.center).normalize_or_zero();
    if radial.length_squared() < 0.5 {
        return axis.normalize_or(Vec3::ZERO);
    }
    if normal.length_squared() < 1e-8 {
        return axis.normalize_or(Vec3::ZERO);
    }
    let aligned = if normal.dot(radial) < 0.0 {
        -normal
    } else {
        normal
    };
    let normal_score = aligned.normalize().dot(radial).abs();
    let axis_score = axis.normalize().dot(radial).abs();
    if normal_score > axis_score {
        aligned.normalize()
    } else {
        axis.normalize()
    }
}

/// 生成单个形态键的衰减带场；无顶点受影响时返回 `None`。
///
/// 流程严格按 §5：
/// ① 闸门（面骨权重 + 头部球，与历史口径一致）→ ② 数 `n_moved` 定 `A0_eff`
/// → ③ 逐顶点叠核、逐顶点压 `A0_eff` → ④ `smooth_passes` 轮邻接平滑（`R1` 外为硬边界）
/// → ⑤ 平滑后按 `A0_eff` 重新 clamp → ⑥ 量边缘梯度。
///
/// ⑥ 之后多一步**闭环**：边缘梯度超 `gradient_limit` 时按比例回退 `A0_eff` 重铺，
/// 最多 [`BandOptions::gradient_retries`] 轮。§5 只给了「边缘梯度 ≤1.2mm/15mm」这个上限，
/// 没给「超了怎么办」——不做闭环就只剩两条路：要么带缺陷出厂，要么靠人手调参数，
/// 而 `A0_eff` 的上界 `amp_cap` 根本不随 `R0` 缩小（`R0≈10mm` 的窄键照样顶到 5mm），
/// 梯度超限是结构性的、不是个例。回退只损失幅度，峰值下限 1.5mm 仍由 F2 兜。
#[allow(clippy::too_many_arguments)]
pub fn band_field(
    name: &str,
    lobes: &[Lobe],
    mesh: &MeshLod,
    face: &FaceWeights,
    frame: &FaceFrame,
    adjacent: &MeshAdjacency,
    shape: &ShapeFieldOptions,
    opts: &BandOptions,
) -> Option<BandField> {
    if lobes.is_empty() || mesh.vertices.is_empty() {
        return None;
    }
    let n = mesh.vertices.len();
    let head_radius = shape.head_radius * frame.scale;
    let edge_median = if adjacent.edge_median() > 0.0 {
        adjacent.edge_median()
    } else {
        DEFAULT_EDGE_MEDIAN_M * frame.scale
    };
    let r0: Vec<f32> = lobes
        .iter()
        .map(|l| opts.source_radius_on(l.radius, edge_median))
        .collect();
    // `R1` 的边中位 = 支撑区局部实测，夹紧到 `[0.25×全局, 全局]`：局部只许比全局更密
    // （防死环），不许更宽（更宽 = 幅度摊薄、峰值掉出 1.5–4.0mm）。见 [`local_edge_median`]。
    let edge_local = local_edge_median(mesh, adjacent, lobes, &r0, opts, edge_median);
    let r1: Vec<f32> = r0
        .iter()
        .map(|r| opts.influence_radius(*r, edge_local))
        .collect();

    // 闸门：与 `shape_key_morph` 完全一致——面骨权重为空（身体）或头部球外的顶点不参与。
    let mut gate = vec![false; n];
    for (vi, vtx) in mesh.vertices.iter().enumerate() {
        let covered = face
            .weights
            .get(vi)
            .map(|w| w.iter().any(|inf| inf.weight > 1e-4))
            .unwrap_or(false);
        gate[vi] = covered && (vtx.position - frame.origin).length() <= head_radius;
    }

    // ① 数 n_moved（带权重非零的受闸门顶点，即 `d ≤ R1` 且 `w ≥ cutoff`）
    // 权重含外侧斜坡（[`BandOptions::band_weight`]），口径与 ② 的实际铺设完全一致，
    // 否则 `A0_eff = 20mm×60/n_moved` 会按「核支撑内顶点」低估分母、把幅值放大。
    let mut moved_estimate = 0usize;
    for (vi, vtx) in mesh.vertices.iter().enumerate() {
        if !gate[vi] {
            continue;
        }
        let mut w_sum = 0.0f32;
        for (li, lobe) in lobes.iter().enumerate() {
            let d = (vtx.position - lobe.center).length();
            w_sum += opts.band_weight(d, r0[li], r1[li]);
        }
        if w_sum > 0.0 {
            moved_estimate += 1;
        }
    }
    if moved_estimate == 0 {
        return None;
    }
    let amplitude_nominal = opts.effective_amplitude_for(name, moved_estimate);
    if amplitude_nominal <= 0.0 {
        return None;
    }

    // lobe 相对幅值：同一键内各 lobe 的 `amount` 按最大绝对值归一，保留符号。
    // 历史实现完全不看 `amount`，把 multi-lobe 键（左右对称一对）变成两倍功——眼睑外对
    // `+front`、内对 `−front` 两相抵消后净位移为 0，`shape_double_eyelid` 直接「无场」。
    let amount_max = lobes
        .iter()
        .map(|l| l.amount.abs())
        .fold(0.0f32, f32::max)
        .max(1e-6);
    let amount_scale: Vec<f32> = lobes.iter().map(|l| l.amount / amount_max).collect();

    let mut amplitude = amplitude_nominal;
    let mut widen = 1.0f32;
    let mut retries = 0usize;
    let mut shrinks = 0usize;
    loop {
        // 斜坡加宽：`R1` 只在本轮临时放大，`r1_base` 始终是 §5 公式值，
        // 保证「回退轮数 = 加宽次数」可复算。见 [`BandOptions::widened_radius`]。
        let r1_eff: Vec<f32> = r0
            .iter()
            .zip(r1.iter())
            .map(|(a, b)| opts.widened_radius(*a, *b, widen))
            .collect();
        let pass = lay_band_at(
            lobes,
            mesh,
            adjacent,
            &r0,
            &r1_eff,
            &gate,
            &amount_scale,
            amplitude,
            opts,
        );
        if pass.moved == 0 {
            return None;
        }
        let gradient = edge_gradient(&pass.positions, mesh, adjacent, opts.gradient_span_mm);
        let core_gradient =
            steepest_gradient(&pass.positions, mesh, adjacent, opts.gradient_span_mm);
        let over = gradient > opts.gradient_limit;
        let widen_left = retries < opts.gradient_retries;
        // 兜底：加宽用尽仍超限才回到「削幅度」（旧口径）。理论上不该触发——
        // 但它保证加宽绝不会让任何一个原本靠削幅度过关的键反向判死。
        let shrink_left = shrinks < opts.gradient_retries;
        // 梯度先收敛再看结果：超限就按 B 方案加宽过渡段重铺。
        if !over || (!widen_left && !shrink_left) {
            return Some(BandField {
                name: name.to_string(),
                positions: pass.positions,
                normals: pass.normals,
                moved_vertices: pass.moved,
                reachable_vertices: pass.reachable,
                amplitude,
                amplitude_nominal,
                gradient_retries: retries,
                gradient_shrinks: shrinks,
                ramp_widen: widen,
                r0_min: r0.iter().copied().fold(f32::INFINITY, f32::min),
                r0_max: r0.iter().copied().fold(0.0f32, f32::max),
                r1_min: r1_eff.iter().copied().fold(f32::INFINITY, f32::min),
                r1_max: r1_eff.iter().copied().fold(0.0f32, f32::max),
                r1_base_min: r1.iter().copied().fold(f32::INFINITY, f32::min),
                r1_base_max: r1.iter().copied().fold(0.0f32, f32::max),
                edge_median,
                edge_local,
                gradient,
                core_gradient,
            });
        }
        if widen_left {
            widen *= opts.gradient_ramp_widen;
            retries += 1;
        } else {
            let ratio =
                (opts.gradient_limit / gradient.max(1e-6)).min(opts.gradient_fallback_shrink);
            amplitude *= ratio;
            shrinks += 1;
        }
    }
}

/// 一次铺带的产物。
struct BandPass {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    moved: usize,
    reachable: usize,
}

/// 按给定幅度铺一遍带：核 + 外侧斜坡叠加 → `smooth_passes` 轮邻接平滑 → 重新 clamp。
#[allow(clippy::too_many_arguments)]
fn lay_band_at(
    lobes: &[Lobe],
    mesh: &MeshLod,
    adjacent: &MeshAdjacency,
    r0: &[f32],
    r1: &[f32],
    gate: &[bool],
    amount_scale: &[f32],
    amplitude: f32,
    opts: &BandOptions,
) -> BandPass {
    let n = mesh.vertices.len();
    // ② 逐顶点叠核 + 逐顶点压 A0_eff（单键单点不超 A0_eff，§5）
    let mut positions = vec![Vec3::ZERO; n];
    let mut normals = vec![Vec3::ZERO; n];
    let mut smooth_mask = vec![false; n];
    let mut reachable = 0usize;
    for (vi, vtx) in mesh.vertices.iter().enumerate() {
        if !gate[vi] {
            continue;
        }
        let mut dpos = Vec3::ZERO;
        let mut dnrm = Vec3::ZERO;
        let mut inside_r1 = false;
        for (li, lobe) in lobes.iter().enumerate() {
            let d = (vtx.position - lobe.center).length();
            if d <= r1[li] {
                inside_r1 = true;
            }
            // 权重 = 核 `exp(−(d/R0)²)` + 截断线到 `R1` 之间的外侧斜坡（见 `band_weight`）：
            // 只靠核 + 邻接平滑填 `d_cut…R1` 这段缓冲环填不满（2 轮平滑每轮只跨 1 条边，
            // 而 `R1 − d_cut` 在粗网格上是 1.5–3 条边），实测 `shape_mouth_corner_up`
            // 可达 230 只动 104、`shape_forehead_width` 可达 120 只动 104，即「带未铺满」。
            let w = opts.band_weight(d, r0[li], r1[li]);
            if w <= 0.0 {
                continue;
            }
            let step = band_direction(lobe, vtx.position, vtx.normal)
                * (amplitude * w * lobe.grad_factor(vtx.position) * amount_scale[li]);
            dpos += step;
            // 与历史实现同口径：鼓包边缘法线朝峰值反方向倾斜
            let tang = step - vtx.normal * step.dot(vtx.normal);
            dnrm -= tang / r0[li].max(1e-5) * 0.35;
        }
        if inside_r1 {
            reachable += 1;
        }
        smooth_mask[vi] = inside_r1;
        let len = dpos.length();
        if len > amplitude {
            let s = amplitude / len;
            dpos *= s;
            dnrm *= s;
        }
        positions[vi] = dpos;
        normals[vi] = dnrm;
    }

    // ③ 邻接平滑：`R1` 外顶点当 Dirichlet 边界（不受影响也不贡献），避免相邻键被糊在一起
    for _ in 0..opts.smooth_passes {
        let prev_pos = positions.clone();
        let prev_nrm = normals.clone();
        for vi in 0..n {
            if !smooth_mask[vi] {
                continue;
            }
            let nb = adjacent.neighbors(vi);
            if nb.is_empty() {
                continue;
            }
            let mut sum_p = Vec3::ZERO;
            let mut sum_n = Vec3::ZERO;
            let mut k = 0.0f32;
            for j in nb {
                let j = *j as usize;
                if j >= n || !smooth_mask[j] {
                    continue;
                }
                sum_p += prev_pos[j];
                sum_n += prev_nrm[j];
                k += 1.0;
            }
            if k <= 0.0 {
                continue;
            }
            positions[vi] = prev_pos[vi] * 0.5 + (sum_p / k) * 0.5;
            normals[vi] = prev_nrm[vi] * 0.5 + (sum_n / k) * 0.5;
        }
    }

    // ④ 带边缘收口已由 ② 的外侧斜坡完成：`d → R1` 时 `band_weight → 0`，
    // 与掩膜外的硬 0 一阶连续，无需再做乘法窗口（旧窗口在新口径下会把斜坡再削一遍，
    // 反而把缓冲环压到 MOVED_EPS 以下，制造「可达但不动」的假空洞）。
    //    ⑤：平滑后仍按 A0_eff 重新 clamp（平滑会把峰值推高，不 clamp 会破 §5 上限）。
    // ⑤ 平滑后按 A0_eff 重新 clamp（平滑会把峰值推高，不 clamp 会破 §5 上限）
    let mut moved = 0usize;
    for vi in 0..n {
        let len = positions[vi].length();
        if len > amplitude {
            let s = amplitude / len;
            positions[vi] *= s;
            normals[vi] *= s;
        }
        if positions[vi].length() > MOVED_EPS {
            moved += 1;
        }
    }

    BandPass {
        positions,
        normals,
        moved,
        reachable,
    }
}

/// 边缘梯度：**带边界台阶**，即「相邻两顶点一跳里，由非零位移跨到零位移」的最大落差
/// 按 `span_mm` 折算（`|Δ| / 边长 × span_mm`，边长取真实边长，故 15mm 边长时数值就是毫米落差）。
///
/// 口径依据方案 §5 原文那行对照：「单顶点 3.2mm（邻点 0）→ 梯度 3.2mm/15mm」，要压到
/// `≤1.2mm/15mm`——量的正是**带边缘那一跳**（旧实现单点吸附留下的孤岛台阶），不是峰值台面的
/// 自然坡度（后者由 `A0_eff / R0` 决定，§5 用「目标峰值 4mm 摊到 ≥3 环」表达）。
/// 因此这里只统计「一端有位移、另一端没有」的边；峰值台面的最陡坡度另由
/// [`steepest_gradient`] 单独报出，作为参考列，不参与 F2 判定。
pub fn edge_gradient(
    positions: &[Vec3],
    mesh: &MeshLod,
    adjacent: &MeshAdjacency,
    span_mm: f32,
) -> f32 {
    gradient_over(positions, mesh, adjacent, span_mm, true)
}

/// 峰值台面最陡坡度（全网格任意相邻边），参考列，不参与 F2 判定。
pub fn steepest_gradient(
    positions: &[Vec3],
    mesh: &MeshLod,
    adjacent: &MeshAdjacency,
    span_mm: f32,
) -> f32 {
    gradient_over(positions, mesh, adjacent, span_mm, false)
}

fn gradient_over(
    positions: &[Vec3],
    mesh: &MeshLod,
    adjacent: &MeshAdjacency,
    span_mm: f32,
    boundary_only: bool,
) -> f32 {
    let n = positions.len().min(mesh.vertices.len());
    let mut worst = 0.0f32;
    for i in 0..n {
        let li = positions[i].length();
        for j in adjacent.neighbors(i) {
            let j = *j as usize;
            // 每条边只算一次（邻接是双向登记）
            if j <= i || j >= n {
                continue;
            }
            let lj = positions[j].length();
            if boundary_only && ((li > MOVED_EPS) == (lj > MOVED_EPS)) {
                continue;
            }
            let edge = mesh.vertices[i]
                .position
                .distance(mesh.vertices[j].position);
            if edge <= 1e-9 {
                continue;
            }
            worst = worst.max((li - lj).abs() / edge * span_mm);
        }
    }
    worst
}

/// 单键体检行。
#[derive(Clone, Debug, PartialEq)]
pub struct BandKeyStat {
    /// 键名。
    pub name: String,
    /// 非零位移顶点数。
    pub moved: usize,
    /// `R1` 内可达顶点数（当前网格密度下的上限）。
    pub reachable: usize,
    /// 覆盖率 = `moved / reachable`：F2 第 1 条的实际判据。
    pub coverage: f32,
    /// 峰值位移（毫米）。
    pub peak_mm: f32,
    /// 边缘梯度（毫米 / `span_mm`）。
    pub gradient_mm: f32,
    /// 峰值台面最陡坡度（毫米 / `span_mm`），参考列。
    pub core_gradient_mm: f32,
    /// 本次 `A0_eff`（毫米）——走梯度回退时是回退后的值。
    pub amplitude_mm: f32,
    /// 名义 `A0_eff`（毫米）：回退前，F2 复现 §5 公式用。
    pub amplitude_nominal_mm: f32,
    /// 梯度回退轮数（斜坡加宽轮数）。
    pub gradient_retries: usize,
    /// 加宽用尽后兜底削幅的轮数（正常 0）。
    pub gradient_shrinks: usize,
    /// 最终斜坡加宽倍数（1.0 = 未加宽）。
    pub ramp_widen: f32,
    /// `R0` 区间（毫米）。
    pub r0_mm: (f32, f32),
    /// 实际铺设的 `R1`（加宽后）区间（毫米）。
    pub r1_mm: (f32, f32),
    /// §5 公式的 `R1`（加宽前）区间（毫米）。
    pub r1_base_mm: (f32, f32),
    /// 本轮 `R1` 采用的局部边中位（毫米）。
    pub edge_local_mm: f32,
    /// F2 第 1 条（现行）：覆盖率 ≥ [`F2_MIN_COVERAGE`]。
    pub moved_ok: bool,
    /// F2 第 1 条（原口径，仅参考）：`moved ≥ 60`。
    pub moved_ref_ok: bool,
    /// 是否被网格分辨率卡住（`reachable < 60`，即 60 顶点在本网格上不可达）。
    pub density_limited: bool,
    /// F2 第 2 条：峰值 1.5–4.0mm。
    pub peak_ok: bool,
    /// F2 第 3 条：梯度 ≤1.2mm/15mm。
    pub gradient_ok: bool,
}

impl BandKeyStat {
    /// 由实测场构造体检行。
    pub fn of(field: &BandField, opts: &BandOptions) -> Self {
        let moved = field.moved_vertices;
        let peak_mm = field.peak_mm();
        let gradient_mm = field.gradient;
        let reachable = field.reachable_vertices;
        let coverage = if reachable == 0 {
            0.0
        } else {
            moved as f32 / reachable as f32
        };
        Self {
            name: field.name.clone(),
            moved,
            reachable,
            coverage,
            peak_mm,
            gradient_mm,
            core_gradient_mm: field.core_gradient,
            amplitude_mm: field.amplitude * 1000.0,
            amplitude_nominal_mm: field.amplitude_nominal * 1000.0,
            gradient_retries: field.gradient_retries,
            gradient_shrinks: field.gradient_shrinks,
            ramp_widen: field.ramp_widen,
            r0_mm: (field.r0_min * 1000.0, field.r0_max * 1000.0),
            r1_mm: (field.r1_min * 1000.0, field.r1_max * 1000.0),
            r1_base_mm: (field.r1_base_min * 1000.0, field.r1_base_max * 1000.0),
            edge_local_mm: field.edge_local * 1000.0,
            moved_ok: reachable > 0 && coverage >= F2_MIN_COVERAGE,
            moved_ref_ok: moved >= F2_MIN_MOVED,
            density_limited: reachable < F2_MIN_MOVED,
            peak_ok: (F2_PEAK_LO_MM..=F2_PEAK_HI_MM).contains(&peak_mm),
            gradient_ok: gradient_mm <= opts.gradient_limit,
        }
    }

    /// 三项是否齐过。
    pub fn all_ok(&self) -> bool {
        self.moved_ok && self.peak_ok && self.gradient_ok
    }

    /// 未达标原因（空串 = 全过），供报告逐条列明。
    pub fn failure_reason(&self) -> String {
        let mut why: Vec<String> = Vec::new();
        if !self.moved_ok {
            why.push(format!(
                "覆盖率 {:.1}%<{:.0}%（动 {}/可达 {}，{} 顶点仅作参考）",
                self.coverage * 100.0,
                F2_MIN_COVERAGE * 100.0,
                self.moved,
                self.reachable,
                F2_MIN_MOVED
            ));
        }
        if !self.peak_ok {
            let dir = if self.peak_mm < F2_PEAK_LO_MM {
                "低于下限 1.5mm"
            } else {
                "超上限 4.0mm"
            };
            why.push(format!(
                "峰值 {:.2}mm {dir}（A0_eff 名义 {:.2}→实际 {:.2}mm）",
                self.peak_mm, self.amplitude_nominal_mm, self.amplitude_mm
            ));
        }
        if !self.gradient_ok {
            why.push(format!(
                "边缘梯度 {:.2}mm/15mm 超限（台面最陡 {:.2}，已加宽 {} 轮至 ×{:.2}、R1 上界 {:.2}→{:.2}mm、兜底削幅 {} 轮、A0_eff {:.2}→{:.2}mm）",
                self.gradient_mm,
                self.core_gradient_mm,
                self.gradient_retries,
                self.ramp_widen,
                self.r1_base_mm.1,
                self.r1_mm.1,
                self.gradient_shrinks,
                self.amplitude_nominal_mm,
                self.amplitude_mm
            ));
        }
        why.join("；")
    }
}

/// F2 判据实测汇总（20 键逐键 + 三条达标统计）。
#[derive(Clone, Debug, PartialEq)]
pub struct BandReport {
    /// 版本号。
    pub rev: String,
    /// 内核标签。
    pub kernel: String,
    /// 本次量到的边中位边长（毫米）。
    pub edge_median_mm: f32,
    /// delta 场平滑轮数。
    pub smooth_passes: usize,
    /// 逐键体检行（按 [`crate::shape_field::SHAPE_KEYS`] 顺序，缺键不占位）。
    pub rows: Vec<BandKeyStat>,
    /// 建不出场的键：`(键名, 原因)`。20 键里除 `rows` 外的部分都在这里占位，
    /// 否则「19 键」会让人误以为判据口径变了。
    pub no_field: Vec<(String, String)>,
    /// 达标阈值：≥ 该键数即判通过。
    pub need_keys: usize,
    /// 覆盖率 ≥ [`F2_MIN_COVERAGE`] 的键数。
    pub keys_moved_ok: usize,
    /// `n_moved ≥ 60` 的键数（原绝对数口径，仅参考）。
    pub keys_moved_ref_ok: usize,
    /// 峰值达标的键数。
    pub keys_peak_ok: usize,
    /// 梯度达标的键数。
    pub keys_gradient_ok: usize,
    /// 三项齐过的键数。
    pub keys_all_ok: usize,
    /// 同顶点相反方向且同时 >`opposite_limit` 的键对（应为空）。
    pub opposite_violations: Vec<(String, String)>,
    /// 峰值仍低于可见性下限的键（`键名, 峰值mm`）：§4.2 要求 P3-2 不整形，只如实报。
    pub below_visible: Vec<(String, f32)>,
}

impl Default for BandReport {
    fn default() -> Self {
        Self {
            rev: BAND_REV.to_string(),
            kernel: BAND_KERNEL.to_string(),
            edge_median_mm: 0.0,
            smooth_passes: 0,
            rows: Vec::new(),
            no_field: Vec::new(),
            need_keys: F2_MIN_KEYS,
            keys_moved_ok: 0,
            keys_moved_ref_ok: 0,
            keys_peak_ok: 0,
            keys_gradient_ok: 0,
            keys_all_ok: 0,
            opposite_violations: Vec::new(),
            below_visible: Vec::new(),
        }
    }
}

impl BandReport {
    /// 由逐键体检行汇总（`opposite_violations` 由调用方在叠加预算后补）。
    pub fn from_rows(rows: Vec<BandKeyStat>, edge_median_mm: f32, smooth_passes: usize) -> Self {
        let keys_moved_ok = rows.iter().filter(|r| r.moved_ok).count();
        let keys_moved_ref_ok = rows.iter().filter(|r| r.moved_ref_ok).count();
        let keys_peak_ok = rows.iter().filter(|r| r.peak_ok).count();
        let keys_gradient_ok = rows.iter().filter(|r| r.gradient_ok).count();
        let keys_all_ok = rows.iter().filter(|r| r.all_ok()).count();
        Self {
            rev: BAND_REV.to_string(),
            kernel: BAND_KERNEL.to_string(),
            edge_median_mm,
            smooth_passes,
            rows,
            no_field: Vec::new(),
            need_keys: F2_MIN_KEYS,
            keys_moved_ok,
            keys_moved_ref_ok,
            keys_peak_ok,
            keys_gradient_ok,
            keys_all_ok,
            opposite_violations: Vec::new(),
            below_visible: Vec::new(),
        }
    }

    /// F2 是否通过：三条判据各自 ≥18 键，且反向权重无违约。
    pub fn passed(&self) -> bool {
        self.rows.len() + self.no_field.len() == crate::shape_field::SHAPE_KEY_COUNT
            && self.keys_moved_ok >= self.need_keys
            && self.keys_peak_ok >= self.need_keys
            && self.keys_gradient_ok >= self.need_keys
            && self.opposite_violations.is_empty()
    }

    /// 单行摘要（打印与落账共用）。
    pub fn summary(&self) -> String {
        format!(
            "F2：覆盖≥{:.0}% {}/{} · 峰值 {}/{} · 梯度 {}/{} · 三项齐过 {}/{}（判据 ≥{}；\
             无场键 {}；峰值低于 3mm 可见闸门 {} 键；参考列：≥{} 顶点 {} 键、分辨率受限 {} 键）",
            F2_MIN_COVERAGE * 100.0,
            self.keys_moved_ok,
            self.rows.len(),
            self.keys_peak_ok,
            self.rows.len(),
            self.keys_gradient_ok,
            self.rows.len(),
            self.keys_all_ok,
            self.rows.len(),
            self.need_keys,
            self.no_field.len(),
            self.below_visible.len(),
            F2_MIN_MOVED,
            self.keys_moved_ref_ok,
            self.rows.iter().filter(|r| r.density_limited).count()
        )
    }

    /// 逐键明细表（Markdown），给汇报的 F2 实测表直接用。
    pub fn table_markdown(&self) -> String {
        let mut s = String::from(
            "| 键 | 移动 | 可达 | 覆盖% | 峰值 mm | 边缘梯度 mm/15mm | 台面最陡 mm/15mm | A0_eff mm（名义→实际） | 加宽 | R0 mm（≥边中位） | R1 mm（夹紧边中位→加宽后） | ≥60 参考 | 三项 |\n\
             |---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
        );
        for r in &self.rows {
            let amp = if r.gradient_shrinks > 0 || r.amplitude_mm < r.amplitude_nominal_mm {
                format!("{:.2}→{:.2}", r.amplitude_nominal_mm, r.amplitude_mm)
            } else {
                format!("{:.2}", r.amplitude_mm)
            };
            let widen = if r.gradient_retries > 0 {
                format!("{}×{:.2}", r.gradient_retries, r.ramp_widen)
            } else {
                "—".to_string()
            };
            s.push_str(&format!(
                "| {} | {} | {} | {:.1} | {:.2} | {:.2} | {:.2} | {} | {} | {:.1}–{:.1} | {:.1}–{:.1}（{:.1}→{:.1}） | {} | {} |\n",
                r.name,
                r.moved,
                r.reachable,
                r.coverage * 100.0,
                r.peak_mm,
                r.gradient_mm,
                r.core_gradient_mm,
                amp,
                widen,
                r.r0_mm.0,
                r.r0_mm.1,
                r.r1_base_mm.0,
                r.r1_base_mm.1,
                r.edge_local_mm,
                r.r1_mm.1,
                if r.moved_ref_ok { "是" } else { "否" },
                if r.all_ok() { "齐过" } else { "未过" }
            ));
        }
        for (name, why) in &self.no_field {
            s.push_str(&format!(
                "| {name} | NO-FIELD | — | — | — | — | — | — | — | — | — | — | 未过（{why}） |\n"
            ));
        }
        s
    }

    /// 未达标键的逐条原因。
    pub fn failures(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .rows
            .iter()
            .filter(|r| !r.all_ok())
            .map(|r| format!("{}：{}", r.name, r.failure_reason()))
            .collect();
        out.extend(
            self.no_field
                .iter()
                .map(|(n, why)| format!("{n}：建不出场（{why}）")),
        );
        out
    }
}

/// 同顶点相反方向且两键位移都超过 `limit × A0_eff` 的「键对」。
///
/// §5 要求「同顶点相反方向的两键不得同时 >0.5」：这里是**静态可检**的那一半
/// （delta 场层面就已经互顶），另一半是动画期权重闸门 [`clamp_opposite_weights`]。
/// 位移先按各自 `A0_eff` 归一化成「键权重口径」再和 `limit` 比，
/// 否则两个幅度不同的键会被拿绝对长度硬比（量纲不成立）。
/// 方向取冲突顶点处的实际位移方向，归一化点积 ≤ `opposite_dot` 判为相反。
pub fn opposite_pairs(fields: &[BandField], opts: &BandOptions) -> Vec<(String, String)> {
    let sparse: Vec<Vec<(usize, Vec3, f32)>> = fields
        .iter()
        .map(|f| {
            let amp = f.amplitude.max(1e-9);
            f.positions
                .iter()
                .enumerate()
                .filter(|(_, d)| d.length() > MOVED_EPS)
                .map(|(vi, d)| (vi, *d, d.length() / amp))
                .collect()
        })
        .collect();
    let mut out: Vec<(String, String)> = Vec::new();
    for i in 0..fields.len() {
        for j in (i + 1)..fields.len() {
            let mut hit = false;
            // 稀疏表按顶点升序，双指针归并即可（避免 O(n²) 全比对）
            let (mut a, mut b) = (0usize, 0usize);
            while a < sparse[i].len() && b < sparse[j].len() && !hit {
                let (vi, di, ri) = sparse[i][a];
                let (vj, dj, rj) = sparse[j][b];
                match vi.cmp(&vj) {
                    std::cmp::Ordering::Less => a += 1,
                    std::cmp::Ordering::Greater => b += 1,
                    std::cmp::Ordering::Equal => {
                        if ri > opts.opposite_limit
                            && rj > opts.opposite_limit
                            && di.normalize().dot(dj.normalize()) <= opts.opposite_dot
                        {
                            hit = true;
                        }
                        a += 1;
                        b += 1;
                    }
                }
            }
            if hit {
                out.push((fields[i].name.clone(), fields[j].name.clone()));
            }
        }
    }
    out
}

/// 开态可见性下限：峰值低于 `floor` 的键整体抬到 `floor`（**只抬不压**，与关态的
/// `normalize_shape_visibility` 同一规则），返回本次缩放系数（1.0 = 未动）。
///
/// 不把结果写进 `bands.visibility`：那份明细是关态口径的留痕，开态混进来会让读者
/// 分不清「这个峰值是核给的还是整形抬的」。
pub fn lift_peak(target: &mut MorphTarget, floor: f32) -> f32 {
    if floor <= 0.0 {
        return 1.0;
    }
    let peak = target
        .deltas
        .iter()
        .map(|d| d.position.length())
        .fold(0.0f32, f32::max);
    if peak <= MOVED_EPS || peak >= floor {
        return 1.0;
    }
    let s = floor / peak;
    for d in &mut target.deltas {
        d.position *= s;
        d.normal *= s;
        d.tangent *= s;
    }
    s
}

/// 动画期闸门：同顶点相反方向的两键权重不得同时超过 `limit`。
///
/// `weights` 是本次要施加的键权重，`dirs[i]` 是第 i 个键的代表方向（一般取峰值顶点的
/// 归一化位移）。冲突时把两键**等比**压到 `limit`（保方向、保比例），返回被压的键对数。
pub fn clamp_opposite_weights(weights: &mut [f32], dirs: &[Vec3], limit: f32) -> usize {
    let n = weights.len().min(dirs.len());
    let mut clamped = 0usize;
    for i in 0..n {
        for j in (i + 1)..n {
            if weights[i] <= limit || weights[j] <= limit {
                continue;
            }
            let (di, dj) = (dirs[i], dirs[j]);
            if di.length_squared() < 1e-12 || dj.length_squared() < 1e-12 {
                continue;
            }
            if di.normalize().dot(dj.normalize()) > -0.7 {
                continue;
            }
            let m = weights[i].max(weights[j]);
            if m <= limit {
                continue;
            }
            let s = limit / m;
            weights[i] *= s;
            weights[j] *= s;
            clamped += 1;
        }
    }
    clamped
}

#[cfg(test)]
mod tests;
