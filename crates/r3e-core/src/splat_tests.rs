//! `splat` 的单元判据：投影几何、各向异性、截断、排序、颜色空间。
//!
//! 这些都是**纯函数**判据 —— 不需要 GPU，也不经过渲染层。像素级判据
//! （包围盒中心、3σ 之外逐字节等于背景、重叠区合成值）在
//! `crates/r3e-render/tests/splat_pass.rs` 里对着真实 device 验。

use super::*;
use glam::{Quat, Vec3};

/// 判据统一的相机：原点看向 +Z 前方……不，是「站在 +Z 5 处看向原点」，
/// 也就是画面中心恰好落在世界原点。fov 60°、aspect 1。
fn camera() -> (Mat4, Mat4) {
    let view = glam::camera::rh::view::look_at_mat4(
        Vec3::new(0.0, 0.0, 5.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
    );
    let proj =
        glam::camera::rh::proj::directx::perspective(60.0_f32.to_radians(), 1.0, 0.05, 500.0);
    (view, proj)
}

const SIZE: (u32, u32) = (800, 800);

#[test]
fn center_of_a_splat_at_the_target_lands_on_the_image_center() {
    let (view, proj) = camera();
    let screen = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::splat(0.1),
        1.0,
        [1.0, 0.0, 0.0],
    )
    .expect("正对相机的 splat 必须投影得出来");
    assert!(
        (screen.center[0] - 400.0).abs() < 0.01 && (screen.center[1] - 400.0).abs() < 0.01,
        "中心应落在 (400,400)，实际 {:?}",
        screen.center
    );
}

/// 3σ 半边 = 3 · sqrt(λmax)，而 λmax 在「单位缩放、距离 5、fov 60°、800px」下
/// 恰好是 `(400 / (5·tan30°))²` —— 先把解析值钉住，才不会把「差一点点」
/// 当成浮点误差糊过去。
#[test]
fn three_sigma_extent_matches_the_analytic_value() {
    let (view, proj) = camera();
    let screen = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::ONE,
        1.0,
        [1.0; 3],
    )
    .expect("必须投影得出来");
    // 5·tan(30°) = 2.88675 世界单位 = 400 px → 1 单位 = 138.564 px
    let expected = 3.0 * 138.564_07;
    assert!(
        (screen.half_extent - expected).abs() < expected * 0.005,
        "3σ 半边应为 {expected}，实际 {}",
        screen.half_extent
    );
}

#[test]
fn anisotropic_scale_shows_up_as_the_inverse_variance_ratio() {
    let (view, proj) = camera();
    // 长短轴 1 : 0.25 → 方差比 16（不是 4，方差是缩放的平方）
    let screen = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::new(1.0, 0.25, 0.25),
        1.0,
        [1.0; 3],
    )
    .expect("必须投影得出来");
    let [a, b, c] = screen.inv_cov;
    assert!(b.abs() < 1e-9, "无旋转时不应有交叉项，实际 {b}");
    let ratio = c / a;
    assert!(
        (ratio - 16.0).abs() < 0.05,
        "Σ⁻¹ 的 y/x 比应为 16，实际 {ratio}"
    );
}

#[test]
fn rotating_the_splat_by_ninety_degrees_swaps_the_principal_axis() {
    let (view, proj) = camera();
    let scale = Vec3::new(1.0, 0.25, 0.25);
    let flat = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::ZERO,
        Quat::IDENTITY,
        scale,
        1.0,
        [1.0; 3],
    )
    .expect("必须投影得出来");
    let turned = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::ZERO,
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        scale,
        1.0,
        [1.0; 3],
    )
    .expect("必须投影得出来");
    // 未旋转：主轴沿屏幕 x（inv_cov[0] 小、inv_cov[2] 大）；旋转 90° 后反过来。
    assert!(
        flat.inv_cov[2] > flat.inv_cov[0] * 4.0,
        "未旋转时 y 方向应变窄：{:?}",
        flat.inv_cov
    );
    assert!(
        turned.inv_cov[0] > turned.inv_cov[2] * 4.0,
        "旋转 90° 后主轴应换到 y：{:?}",
        turned.inv_cov
    );
    // 半边尺寸与旋转无关（特征值不变）
    assert!((flat.half_extent - turned.half_extent).abs() < 0.5);
}

#[test]
fn splats_behind_the_camera_are_dropped() {
    let (view, proj) = camera();
    let behind = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::new(0.0, 0.0, 10.0),
        Quat::IDENTITY,
        Vec3::ONE,
        1.0,
        [1.0; 3],
    );
    assert!(behind.is_none(), "相机后方的 splat 不该产生实例");
}

/// 3σ 截断：主轴方向走到 `half_extent` 处，权重恰好是 `exp(-4.5)`；
/// 再往外就低于阈值。这条判据把「quad 尺寸」与「片元丢弃阈值」钉在一起 ——
/// 任何一个改了另一个不改，quad 边缘会出现硬切口或空边。
#[test]
fn the_three_sigma_boundary_carries_exactly_the_cutoff_weight() {
    let (view, proj) = camera();
    let screen = project_splat(
        &view,
        &proj,
        SIZE,
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::ONE,
        1.0,
        [1.0; 3],
    )
    .expect("必须投影得出来");
    let at_edge = screen.weight_at(screen.half_extent, 0.0);
    assert!(
        (at_edge - SPLAT_CUTOFF_WEIGHT).abs() < 1e-5,
        "3σ 处权重应为 {}，实际 {at_edge}",
        SPLAT_CUTOFF_WEIGHT
    );
    let outside = screen.weight_at(screen.half_extent * 1.34, 0.0);
    assert!(
        outside < SPLAT_CUTOFF_WEIGHT,
        "3σ 之外应低于阈值，实际 {outside}"
    );
}

/// 节点变换的协方差传播：整体放大 2 倍，σ 也翻倍（不是 quad 尺寸乘以某个常数，
/// 而是 Σ 乘以 4、λ 乘以 4）。
#[test]
fn model_scale_propagates_through_the_covariance() {
    let cov = covariance(Quat::IDENTITY, Vec3::new(0.5, 0.5, 0.5));
    let scaled =
        Mat3::from_diagonal(Vec3::splat(2.0)) * cov * Mat3::from_diagonal(Vec3::splat(2.0));
    let trace = cov.x_axis.x + cov.y_axis.y + cov.z_axis.z;
    let scaled_trace = scaled.x_axis.x + scaled.y_axis.y + scaled.z_axis.z;
    assert!((trace - 0.75).abs() < 1e-6);
    assert!((scaled_trace - 3.0).abs() < 1e-6);
}

#[test]
fn sorting_goes_from_far_to_near() {
    let positions = [[0.0, 0.0, 1.0], [0.0, 0.0, 3.0], [0.0, 0.0, 2.0]];
    let (order, mode) = sort_far_to_near(&positions, Vec3::ZERO);
    assert_eq!(mode, SplatSortMode::Full);
    assert_eq!(order, vec![1, 2, 0]);
}

#[test]
fn equal_distances_keep_their_original_order() {
    let positions = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
    let (order, _) = sort_far_to_near(&positions, Vec3::ZERO);
    assert_eq!(order, vec![0, 1, 2], "等距必须稳定排序，否则帧间会抖");
}

#[test]
fn empty_cloud_needs_no_work() {
    let (order, mode) = sort_far_to_near(&[], Vec3::ZERO);
    assert!(order.is_empty());
    assert_eq!(mode, SplatSortMode::None);
}

/// 分桶降级：桶间仍然从远到近，桶内保持原序 —— 这是「有序」与「不排序」
/// 的区别所在，也是这条判据存在的理由。
#[test]
fn bucketing_keeps_coarse_order_and_inner_stability() {
    // 前两个距离几乎相同（落进同一桶），第三个明显更远
    let positions = [[0.0, 0.0, 0.1], [0.0, 0.0, 0.9], [0.0, 0.0, 0.1001]];
    let (order, mode) = sort_far_to_near_with(&positions, Vec3::ZERO, 1);
    assert_eq!(mode, SplatSortMode::Buckets);
    assert_eq!(order, vec![1, 0, 2], "远桶先出、同桶内保持原序");

    // 再验一遍「桶序号单调不增」这个性质本身
    let max = 0.9_f32;
    let bucket = |z: f32| {
        let d = z * z / (max * max);
        (d * (SPLAT_SORT_BUCKETS - 1) as f32) as usize
    };
    let buckets: Vec<usize> = order
        .iter()
        .map(|&i| bucket(positions[i as usize][2]))
        .collect();
    assert!(
        buckets.windows(2).all(|w| w[0] >= w[1]),
        "桶序号必须单调不增，实际 {buckets:?}"
    );
}

#[test]
fn srgb_transfer_curve_matches_the_spec_segments() {
    assert!((srgb_to_linear(0.0)).abs() < 1e-9);
    assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
    assert!((srgb_to_linear(0.5) - 0.214_041_14).abs() < 1e-5);
    // 线性段：c / 12.92
    assert!((srgb_to_linear(0.02) - 0.001_547_99).abs() < 1e-7);
    // 越界钳住，不产生 NaN
    assert_eq!(srgb_to_linear(-1.0), 0.0);
    assert!((srgb_to_linear(2.0) - 1.0).abs() < 1e-6);
}

#[test]
fn base_color_uses_the_documented_dc_term() {
    let cloud = SplatCloud {
        count: 1,
        sh: vec![[[0.0; 3]; SPLAT_SH_TOTAL]],
        color_space: SplatColorSpace::LinRec709Display,
        ..Default::default()
    };
    // sh0 = 0 → 0.5
    assert_eq!(cloud.base_color(0), [0.5, 0.5, 0.5]);
    let mut bright = cloud.clone();
    bright.sh[0][0] = [1.0; 3];
    let expected = 0.5 + SPLAT_SH_C0;
    for c in bright.base_color(0) {
        assert!((c - expected).abs() < 1e-6);
    }
}

/// 两种 `colorSpace` 必须给出**不同**的线性基色：字段被忽略时它们会完全一样。
#[test]
fn color_space_changes_the_linear_base_color() {
    let mut srgb = SplatCloud {
        count: 1,
        sh: vec![[[0.5; 3]; SPLAT_SH_TOTAL]],
        color_space: SplatColorSpace::SrgbRec709Display,
        ..Default::default()
    };
    let srgb_color = srgb.base_color(0);
    srgb.color_space = SplatColorSpace::LinRec709Display;
    let lin_color = srgb.base_color(0);
    assert!(
        (srgb_color[0] - lin_color[0]).abs() > 0.05,
        "sRGB 与线性两种解释必须出不同值，实际 {srgb_color:?} / {lin_color:?}"
    );
    assert!(lin_color[0] > srgb_color[0], "转线性后暗部应该更暗");
}
