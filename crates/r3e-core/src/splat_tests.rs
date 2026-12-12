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

/// 两种 `colorSpace` **不改变求值结果**：规范要求「所有中间步骤（尤其是 alpha 混合）
/// 都必须发生在任何传递函数转换之前」，所以逐 splat 转线性是错的 —— 解码在
/// 合成之后的 resolve 阶段（像素判据在 `r3e-render/tests/splat_pass.rs`）。
#[test]
fn color_space_does_not_convert_per_splat() {
    let mut srgb = SplatCloud {
        count: 1,
        sh: vec![[[0.5; 3]; SPLAT_SH_TOTAL]],
        color_space: SplatColorSpace::SrgbRec709Display,
        ..Default::default()
    };
    let display = srgb.base_color(0);
    srgb.color_space = SplatColorSpace::LinRec709Display;
    let linear = srgb.base_color(0);
    for channel in 0..3 {
        assert!(
            (display[channel] - linear[channel]).abs() < 1e-9,
            "求值阶段不该分颜色空间，实际 {display:?} / {linear:?}"
        );
    }
    // 同一个值 `0.5 + C0·0.5` 落在显示域里，解码后必然更暗 —— 这就是差异所在
    assert!(srgb_to_linear(display[0]) < display[0] - 0.05);
}

/// 3 阶基函数在坐标轴上的取值可以手算：把这些解析值钉住，常量抄错一位就会红。
#[test]
fn sh_basis_matches_the_analytic_values_on_the_axes() {
    let c1 = 0.488_602_51;
    let c2z2 = 0.315_391_57;
    let c2x2y2 = 0.546_274_2;
    let c3z3 = 0.373_176_33;
    let c3a = -0.590_043_6;

    // +z：只有 m=0 的三项非零。`2z²−x²−y² = 2`、`z(2z²−3x²−3y²) = 2`
    let z = sh_basis(3, Vec3::Z);
    assert!((z[0] - SPLAT_SH_C0).abs() < 1e-6);
    assert!(z[1].abs() < 1e-6 && z[3].abs() < 1e-6);
    assert!((z[2] - c1).abs() < 1e-6);
    assert!((z[6] - c2z2 * 2.0).abs() < 1e-5);
    assert!((z[12] - c3z3 * 2.0).abs() < 1e-5);

    // +x：m=1 与 m=2 的两项出头，m=0 的符号与 +z 相反（Condon–Shortley 相位）
    let x = sh_basis(3, Vec3::X);
    assert!((x[3] + c1).abs() < 1e-6);
    assert!((x[6] + c2z2).abs() < 1e-5, "x 方向应为负 m=0 项");
    assert!((x[8] - c2x2y2).abs() < 1e-6);
    // 3 阶 m=3：`x(x²−3y²) = 1`，常量本身含负号，所以取值就是那个常量
    assert!((x[15] - c3a).abs() < 1e-5);
}

/// 阶数门控：`degree` 之外的槽必须恰好是 0，否则「只定义了 1 阶」的资产会
/// 悄悄用上不存在的 2 阶系数。
#[test]
fn degree_gates_the_higher_slots() {
    let dir = Vec3::new(0.3, 0.5, 0.8);
    for (degree, first_zero) in [(0u8, 1usize), (1, 4), (2, 9), (3, SPLAT_SH_TOTAL)] {
        let basis = sh_basis(degree, dir);
        assert!(
            basis[first_zero.min(SPLAT_SH_TOTAL)..]
                .iter()
                .all(|v| *v == 0.0),
            "degree={degree} 时第 {first_zero} 槽之后必须全 0"
        );
        assert!(basis[0] > 0.0, "0 阶永远在");
    }
}

/// 方向性：系数只放在 `m=0`（z 项）上，从 +z 与 −z 看必须一明一暗，
/// 且亮的那一侧与系数符号一致。
#[test]
fn degree_one_brightens_the_side_the_coefficient_points_to() {
    let mut sh = [[0.0_f32; 3]; SPLAT_SH_TOTAL];
    sh[2] = [1.0; 3];
    let front = evaluate_sh(&sh, 1, Vec3::Z);
    let back = evaluate_sh(&sh, 1, -Vec3::Z);
    assert!((front[0] - (0.5 + 0.488_602_5)).abs() < 1e-5);
    assert!((back[0] - (0.5 - 0.488_602_5)).abs() < 1e-5);
    assert!(
        front[0] > back[0],
        "正系数应让指向的一侧更亮：{} vs {}",
        front[0],
        back[0]
    );
}

/// 求值方向要先从引擎坐标转回 glTF（Z 取反）再进局部系：
/// 这两步任一漏掉，颜色都会「从背面看亮」或「旋转节点后方向不跟」。
#[test]
fn direction_is_mirrored_then_rotated_into_the_local_frame() {
    let mut sh = [[0.0_f32; 3]; SPLAT_SH_TOTAL];
    sh[2] = [1.0; 3]; // m=0，即 z 项
    let mut cloud = SplatCloud {
        count: 1,
        sh: vec![sh],
        sh_degree: 1,
        ..Default::default()
    };
    // 相机在 +z（引擎）→ 光线方向 (0,0,−1)；glTF 轴上是 (0,0,+1) → 应该变亮
    let straight = cloud.color_at(0, -Vec3::Z);
    assert!(
        straight[0] > 0.9,
        "引擎 → glTF 的 Z 镜像漏了：{}",
        straight[0]
    );

    // 云绕 y 轴转 90°：世界 +z 在局部系里落到 +x，而 `m=0` 项对 x 不敏感
    cloud.sh_rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2).to_array();
    let turned = cloud.color_at(0, -Vec3::Z);
    assert!(
        (turned[0] - 0.5).abs() < 1e-5,
        "旋转没进局部系时这里会依旧变亮，实际 {}",
        turned[0]
    );

    // 零四元数（`Default` 的形态）必须回退成单位旋转，而不是 NaN
    cloud.sh_rotation = [0.0; 4];
    assert!(cloud.color_at(0, -Vec3::Z)[0] > 0.9);
}

#[test]
fn out_of_range_sh_is_clamped() {
    let mut sh = [[0.0_f32; 3]; SPLAT_SH_TOTAL];
    sh[0] = [10.0, -10.0, 0.0];
    let color = evaluate_sh(&sh, 0, Vec3::ZERO);
    assert_eq!(color, [1.0, 0.0, 0.5]);
}
