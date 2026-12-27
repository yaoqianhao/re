//! B8：`KHR_gaussian_splatting` 的渲染（实例化 quad + 片元高斯 + 合成后解码）。
//!
//! 四段：
//! 1. [`collect_splats`]：把场景里所有 splat 投影到屏幕（**纯 CPU、纯函数**，
//!    判据不需要 GPU），按到相机原点的距离排成远→近，再切成**同 `colorSpace`
//!    的连续段**（见 [`SplatSegment`]）；
//! 2. [`SplatPass::prepare`]：把结果写成实例缓冲（按段连续排）；
//! 3. `SplatPass::encode`（`splat_pass.rs`）：**每段**两个 pass —— 先画进 splat 自己的目标
//!    （声明空间里做预乘前向合成），再 resolve 成线性 over 到显示域目标；
//! 4. `splat_resolve.wgsl`：反预乘 → 解码 → 重新预乘。
//!
//! GPU 侧（管线、目标、resolve）单独放在 `splat_pass.rs`：这一段和上面的纯 CPU
//! 收集逻辑没有共享状态，拆开后两边都离 800 行门禁有余量。
//!
//! **为什么不在画的时候就转线性**：规范要求
//! "all intermediate rendering steps (including but not limited to alpha blending)
//! MUST be performed before any color gamut or transfer function conversions"。
//! 逐 splat 先转线性再混合是**另一种结果**（暗部差到 50%），
//! 见 `tests/splat_pass.rs` 的 `srgb_blends_before_decoding`。
//!
//! **跨 `colorSpace` 的顺序**：规范要求混合发生在声明空间里，而一张目标纹理只能
//! 有一个空间的语义。所以按空间切段，但**切的是连续段而不是按空间归并** ——
//! over 合成（预乘 Porter–Duff）满足结合律，`A over (B over C) = (A over B) over C`，
//! 于是「每段各自在声明空间里合成、段间按全局顺序 over」与「全部一次算完」等价：
//! 段内顺序是全局顺序的子序列、段间顺序就是全局顺序本身，两头都对。
//! 早先按空间归并时组间顺序是「先 Lin 后 Srgb」这种与深度无关的固定次序，
//! 两个空间深度交错时近的会被远的盖住。
//!
//! 段数有上限 [`MAX_SPLAT_SEGMENTS`]：两种空间高频交替时 pass 数会线性膨胀，
//! 超过上限就退回「按空间归并」并把 [`SplatStats::cross_space`] 标成
//! [`CrossSpaceOrder::Grouped`]，让「顺序不保证」成为可观测状态而不是沉默的近似。
//!
//! **为什么不做「与三角形几何交织」**：splat 的合成是顺序相关的（back-to-front），
//! 三角形几何是乱序的（深度测试兜底）。两套假设要在同一个 pass 里共存，就得把
//! 整个通道改成按深度分箱，工程量大一个量级 —— 本批的边界是
//! 「场景里只有 splat 时正确」，见方案文档 §8。
//!
//! 没有 splat 的场景：`prepare_splats` 早退、pass 不建、`encode` 零命令
//! → 零迁移由构造保证。

use bytemuck::{Pod, Zeroable};
use r3e_core::splat::{
    covariance, project_covariance, sort_far_to_near, SplatColorSpace, SplatScreen, SplatSortMode,
};
use r3e_core::{Camera, Mat3, MeshProvider, MeshRef, Scene, Vec3};

/// GPU 侧在本模块的旁边（`splat_pass.rs`），这里再导出保持既有的引用路径。
pub use crate::splat_pass::SplatPass;

/// 一条 splat 的 GPU 实例（40 字节、无隐藏填充）。
///
/// `inv_cov` 是 2×2 对称阵的三个独立分量 `(a, b, c)`，对应
/// `Σ⁻¹ = [[a, b], [b, c]]`，单位 1/px²。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SplatInstance {
    /// 椭圆中心（像素坐标：左上原点、y 向下）。
    pub center: [f32; 2],
    /// 3σ 正方形的半边（像素）。
    pub half_extent: f32,
    /// 峰值 alpha（椭圆中心处）。
    pub alpha: f32,
    pub inv_cov: [f32; 3],
    /// 基色，在 splat 声明的颜色空间里（解码在 resolve 阶段）。
    pub color: [f32; 3],
}

impl SplatInstance {
    /// 从投影结果构造。语义见 [`SplatScreen`]。
    pub fn new(screen: &SplatScreen) -> Self {
        Self {
            center: screen.center,
            half_extent: screen.half_extent,
            alpha: screen.alpha,
            inv_cov: screen.inv_cov,
            color: screen.color,
        }
    }
}

/// 一段**连续**的、同一个 `colorSpace` 的屏幕实例（段内画序已排好：远→近）。
///
/// 为什么是「连续段」而不是「每个空间一段」：混合必须发生在**声明空间**里，而一张
/// 目标纹理只能有一个空间语义，所以跨空间必须分段；但 over 合成满足结合律，
/// 只要段的先后顺序等于全局的远→近顺序，段间 over 的结果就与「一次算完」等价。
/// 按空间归并会把顺序降级成与深度无关的固定次序（近的 splat 被远的盖住）。
///
/// 段数上限见 [`MAX_SPLAT_SEGMENTS`]。
#[derive(Debug, Clone)]
pub struct SplatSegment {
    /// 这一段的颜色空间。
    pub color_space: SplatColorSpace,
    /// 已按远→近排好的屏幕空间结果。
    pub screens: Vec<SplatScreen>,
}

/// 段数上限：超过就退回「按空间归并」（组间顺序不再保证）。
///
/// 每段两个 render pass（画 + resolve）。两种空间在深度上高频交替时（两团 splat
/// 完全重叠），段数会线性膨胀到 splat 条数级别，光是 pass 数就能把帧时间吃掉。
/// 64 段已经远超正常场景（典型是 1 段，两团交错是 2–3 段），到不了就说明数据形态
/// 本身异常，那时退回归并 + 在 stats 里报出来比悄悄画错更好。
pub const MAX_SPLAT_SEGMENTS: usize = 64;

/// 跨颜色空间的顺序保证程度（[`SplatStats::cross_space`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CrossSpaceOrder {
    /// 本帧最多一个颜色空间，不存在跨空间问题。
    #[default]
    Single,
    /// 段数在上限内：段间 over 严格按全局远→近，跨空间顺序**正确**。
    Segmented,
    /// 段数超限，已退回按空间归并：组内正确、**组间顺序不保证**。
    Grouped,
}

/// 本帧收集结果（CPU 侧）。
#[derive(Debug, Clone, Default)]
pub struct SplatBatch {
    /// 按全局远→近顺序切出的连续段（段内远→近）。
    pub segments: Vec<SplatSegment>,
    /// 参与收集的 splat 团数（统计用：区分「没有 splat」与「有但全在相机后方」）。
    pub clouds: u32,
    /// 本帧走的排序路径。
    pub sort: SplatSortMode,
    /// 跨颜色空间的顺序保证程度。
    pub cross_space: CrossSpaceOrder,
}

impl SplatBatch {
    /// 本帧一共多少条 splat（各段之和）。
    pub fn len(&self) -> usize {
        self.segments.iter().map(|s| s.screens.len()).sum()
    }

    /// 一条都没有。
    pub fn is_empty(&self) -> bool {
        self.segments.iter().all(|s| s.screens.is_empty())
    }

    /// 本帧出现的不同 `colorSpace` 个数（1 = 单一空间）。
    pub fn color_spaces(&self) -> usize {
        let mut seen: Vec<SplatColorSpace> = Vec::new();
        for segment in &self.segments {
            if !seen.contains(&segment.color_space) {
                seen.push(segment.color_space);
            }
        }
        seen.len()
    }
}

/// 一帧的 splat pass 读数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SplatStats {
    /// 本帧提交的 splat pass 数（0 = 场景没有 splat，整段跳过）。
    pub passes: u32,
    /// 本帧画出来的 splat 条数（已扣掉落在相机后方的）。
    pub splats: u32,
    /// 参与收集的 splat 团数。
    pub clouds: u32,
    /// 本帧切出的段数（每段两个 render pass）。
    pub segments: u32,
    /// 本帧出现的颜色空间组数（>1 说明场景里混了两种 `colorSpace`）。
    pub color_groups: u32,
    /// 跨颜色空间的顺序保证程度（超限归并时不再是 [`CrossSpaceOrder::Segmented`]）。
    pub cross_space: CrossSpaceOrder,
    /// 排序路径：`None` / `Full` / `Buckets`。
    pub sort: SplatSortMode,
}

/// 把场景里的 splat 投影成屏幕空间实例，按远→近排序并切成同 `colorSpace` 的连续段。
///
/// 取数与网格走同一条通道（`MeshProvider::mesh_splats`），因此资产层只要
/// 如实返回切割好的切片，这里就能画对。
///
/// 颜色**逐 splat 逐帧**按视线方向求 SH（`SplatCloud::color_at`）：方向是
/// 「相机 → splat」的引擎空间单位向量，云自己的世界旋转在 `color_at` 内部处理。
///
/// **每个 `MeshRef` 每帧只取一次**：splat 在导入时已经把各自节点的世界变换烘进
/// 位置（与顶点同口径），同一个 mesh 被多个节点引用时资产里就有多团，逐个画即可；
/// 再按节点数乘一遍会画成 N² 份。
pub fn collect_splats(
    scene: &Scene,
    provider: &dyn MeshProvider,
    camera: &Camera,
    size: (u32, u32),
) -> SplatBatch {
    let filter = crate::view::ViewFilter::for_scene(scene, r3e_core::ChannelMask::DEFAULT);
    collect_splats_in_view(scene, provider, camera, size, &filter)
}

/// 按指定视图频道收集 splat（C21）：只收 `visible && channels ∩ view_channels ≠ ∅`
/// 的节点，非交集频道不进入 draw/排序列表。
pub fn collect_splats_in_view(
    scene: &Scene,
    provider: &dyn MeshProvider,
    camera: &Camera,
    size: (u32, u32),
    view_filter: &crate::view::ViewFilter,
) -> SplatBatch {
    let view = camera.view();
    let proj = camera.projection();

    // (世界位置, 世界协方差, 峰值 alpha, 声明空间里的颜色, 颜色空间)
    let mut samples: Vec<(Vec3, Mat3, f32, [f32; 3], SplatColorSpace)> = Vec::new();
    let mut clouds = 0u32;
    let mut seen: Vec<MeshRef> = Vec::new();

    for node in scene.iter() {
        if !view_filter.node_visible(node) {
            continue;
        }
        let splats = provider.mesh_splats(node.mesh);
        if splats.is_empty() {
            continue;
        }
        if seen.contains(&node.mesh) {
            continue;
        }
        seen.push(node.mesh);
        // 节点变换按协方差传播：Σ = L·R·diag(s²)·Rᵀ·Lᵀ（L = 线性部分），
        // 非等比缩放会让椭球主轴倾斜，逐轴乘缩放是错的。
        let linear = Mat3::from_mat4(node.world);
        for cloud in splats {
            clouds += 1;
            let count = cloud.count.min(
                cloud
                    .positions
                    .len()
                    .min(cloud.rotations.len())
                    .min(cloud.scales.len())
                    .min(cloud.opacities.len()),
            );
            for index in 0..count {
                let position = node
                    .world
                    .transform_point3(Vec3::from(cloud.positions[index]));
                let rotation = r3e_core::Quat::from_array(cloud.rotations[index]);
                let scale = Vec3::from(cloud.scales[index]);
                let cov = linear * covariance(rotation, scale) * linear.transpose();
                // 规范：视线方向是「相机 → splat 均值」的归一化向量
                let direction = (position - camera.position).normalize_or_zero();
                samples.push((
                    position,
                    cov,
                    cloud.opacities[index],
                    cloud.color_at(index, direction),
                    cloud.color_space,
                ));
            }
        }
    }

    if samples.is_empty() {
        return SplatBatch {
            segments: Vec::new(),
            clouds,
            sort: SplatSortMode::None,
            cross_space: CrossSpaceOrder::Single,
        };
    }

    let positions: Vec<[f32; 3]> = samples.iter().map(|s| s.0.to_array()).collect();
    let (order, sort) = sort_far_to_near(&positions, camera.position);
    let mut segments: Vec<SplatSegment> = Vec::new();
    // 按全局远→近顺序走一遍，只在空间变化处开新段：段的先后 = 全局顺序，
    // 段内拿到的也仍是「远→近」的子序列。两端合起来就是完整的顺序保证。
    for slot in order {
        let (position, cov, opacity, color, space) = samples[slot as usize];
        let Some(screen) = project_covariance(&view, &proj, size, position, cov, opacity, color)
        else {
            continue;
        };
        match segments.last_mut() {
            Some(segment) if segment.color_space == space => segment.screens.push(screen),
            _ => segments.push(SplatSegment {
                color_space: space,
                screens: vec![screen],
            }),
        }
    }
    let cross_space = if segments.len() > MAX_SPLAT_SEGMENTS {
        // 高频交替：并回「每空间一段」。注意合并不破坏段内单调 —— 追加的是
        // 全局顺序的后继子序列，拼起来的整体仍是远→近。
        let mut merged: Vec<SplatSegment> = Vec::new();
        for segment in segments {
            match merged
                .iter_mut()
                .find(|m| m.color_space == segment.color_space)
            {
                Some(target) => target.screens.extend(segment.screens),
                None => merged.push(segment),
            }
        }
        segments = merged;
        CrossSpaceOrder::Grouped
    } else if segments.len() > 1 {
        CrossSpaceOrder::Segmented
    } else {
        CrossSpaceOrder::Single
    };
    SplatBatch {
        segments,
        clouds,
        sort,
        cross_space,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_length_sums_the_segments() {
        let screen = SplatScreen {
            center: [0.0, 0.0],
            half_extent: 1.0,
            inv_cov: [1.0, 0.0, 1.0],
            color: [1.0; 3],
            alpha: 1.0,
        };
        let batch = SplatBatch {
            segments: vec![
                SplatSegment {
                    color_space: SplatColorSpace::SrgbRec709Display,
                    screens: vec![screen],
                },
                SplatSegment {
                    color_space: SplatColorSpace::LinRec709Display,
                    screens: vec![screen, screen],
                },
                SplatSegment {
                    // 同一空间的两段（中间被另一空间打断过）：仍然各算一段
                    color_space: SplatColorSpace::SrgbRec709Display,
                    screens: vec![screen],
                },
            ],
            clouds: 2,
            sort: SplatSortMode::Full,
            cross_space: CrossSpaceOrder::Segmented,
        };
        assert_eq!(batch.len(), 4);
        assert_eq!(batch.color_spaces(), 2, "三段只对应两种空间");
        assert!(!batch.is_empty());
        assert!(SplatBatch::default().is_empty());
        assert_eq!(SplatBatch::default().color_spaces(), 0);
    }
}
