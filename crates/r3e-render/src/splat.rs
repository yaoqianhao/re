//! B8：`KHR_gaussian_splatting` 的渲染（实例化 quad + 片元高斯 + 合成后解码）。
//!
//! 四段：
//! 1. [`collect_splats`]：把场景里所有 splat 投影到屏幕（**纯 CPU、纯函数**，
//!    判据不需要 GPU），按到相机原点的距离排成远→近，并按 `colorSpace` 分组；
//! 2. [`SplatPass::prepare`]：把结果写成实例缓冲（按组连续排）；
//! 3. `SplatPass::encode`（`splat_pass.rs`）：**每组**两个 pass —— 先画进 splat 自己的目标
//!    （声明空间里做预乘前向合成），再 resolve 成线性 over 到 HDR；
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

/// 同一个 `colorSpace` 的一批屏幕实例（画序已排好：远→近）。
///
/// 为什么要分组：规范要求混合发生在**声明空间**里，而一张目标纹理只能有一个
/// 空间的语义。分组后每组单独「画 → 解码 → over 到 HDR」，组内顺序严格正确；
/// 跨组之间不保证顺序（不同空间的 splat 互相重叠是极罕见的情况，
/// 见方案文档的未做清单）。
#[derive(Debug, Clone)]
pub struct SplatGroup {
    /// 这一组的颜色空间。
    pub color_space: SplatColorSpace,
    /// 已按远→近排好的屏幕空间结果。
    pub screens: Vec<SplatScreen>,
}

/// 本帧收集结果（CPU 侧）。
#[derive(Debug, Clone, Default)]
pub struct SplatBatch {
    /// 按颜色空间分组的屏幕实例（组内远→近）。
    pub groups: Vec<SplatGroup>,
    /// 参与收集的 splat 团数（统计用：区分「没有 splat」与「有但全在相机后方」）。
    pub clouds: u32,
    /// 本帧走的排序路径。
    pub sort: SplatSortMode,
}

impl SplatBatch {
    /// 本帧一共多少条 splat（各组之和）。
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.screens.len()).sum()
    }

    /// 一条都没有。
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(|g| g.screens.is_empty())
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
    /// 本帧出现的颜色空间组数（>1 说明跨组顺序不保证，见 [`SplatGroup`]）。
    pub color_groups: u32,
    /// 排序路径：`None` / `Full` / `Buckets`。
    pub sort: SplatSortMode,
}

/// 把场景里的 splat 投影成屏幕空间实例，按远→近排序并按 `colorSpace` 分组。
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
    let view = camera.view();
    let proj = camera.projection();

    // (世界位置, 世界协方差, 峰值 alpha, 声明空间里的颜色, 颜色空间)
    let mut samples: Vec<(Vec3, Mat3, f32, [f32; 3], SplatColorSpace)> = Vec::new();
    let mut clouds = 0u32;
    let mut seen: Vec<MeshRef> = Vec::new();

    for node in scene.iter() {
        if !node.visible {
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
            groups: Vec::new(),
            clouds,
            sort: SplatSortMode::None,
        };
    }

    let positions: Vec<[f32; 3]> = samples.iter().map(|s| s.0.to_array()).collect();
    let (order, sort) = sort_far_to_near(&positions, camera.position);
    let mut groups: Vec<SplatGroup> = Vec::new();
    // 先整体排序再分组：组内拿到的仍是「远→近」的子序列，顺序没有被分组破坏。
    for slot in order {
        let (position, cov, opacity, color, space) = samples[slot as usize];
        let Some(screen) = project_covariance(&view, &proj, size, position, cov, opacity, color)
        else {
            continue;
        };
        match groups.iter_mut().find(|g| g.color_space == space) {
            Some(group) => group.screens.push(screen),
            None => groups.push(SplatGroup {
                color_space: space,
                screens: vec![screen],
            }),
        }
    }
    SplatBatch {
        groups,
        clouds,
        sort,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_length_sums_the_groups() {
        let screen = SplatScreen {
            center: [0.0, 0.0],
            half_extent: 1.0,
            inv_cov: [1.0, 0.0, 1.0],
            color: [1.0; 3],
            alpha: 1.0,
        };
        let batch = SplatBatch {
            groups: vec![
                SplatGroup {
                    color_space: SplatColorSpace::SrgbRec709Display,
                    screens: vec![screen],
                },
                SplatGroup {
                    color_space: SplatColorSpace::LinRec709Display,
                    screens: vec![screen, screen],
                },
            ],
            clouds: 2,
            sort: SplatSortMode::Full,
        };
        assert_eq!(batch.len(), 3);
        assert!(!batch.is_empty());
        assert!(SplatBatch::default().is_empty());
    }
}
