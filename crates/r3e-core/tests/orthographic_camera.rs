//! 正交相机的几何契约（`cameras` 核心规范的正交分支）。
//!
//! B6 只做到「导入 + 登记」，正交相机在 `apply_asset_camera` 里被显式拒绝 ——
//! 理由是 `xmag/ymag` 与 `yfov` 没有换算关系，硬套会让画面「看着像但比例全错」。
//! 现在补上真正的正交投影，这一批判据钉住四件事：
//!
//! 1. **投影本身**：正交的 NDC 与距离无关（透视才有除法）；
//! 2. **视锥角点**：阴影拟合拿的是矩形，不是梯形（否则级联阴影会跟着距离张开）；
//! 3. **拾取**：正交下方向恒定、**原点逐像素偏移**（用相机位置当原点是错的）；
//! 4. **splat**：同尺寸的 splat 在正交下不随距离缩小（透视会）。
//!
//! 全是纯 CPU，不需要 GPU。

use r3e_core::camera::{Camera, Projection};
use r3e_core::splat::project_splat;
use r3e_core::{Quat, Scene, Vec3};

fn ortho(xmag: f32, ymag: f32) -> Camera {
    Camera {
        position: Vec3::new(0.0, 0.0, 0.0),
        target: -Vec3::Z,
        up: Vec3::Y,
        fov_deg: 60.0,
        znear: 0.1,
        zfar: 100.0,
        aspect: 1.0,
        projection: Projection::orthographic(xmag, ymag),
    }
}

/// 正交：`ndc_x` 与深度无关，且 `x = xmag` 正好落到右边界。
#[test]
fn orthographic_ndc_does_not_depend_on_distance() {
    let cam = ortho(2.0, 1.0);
    let proj = cam.projection();
    let ndc = |p: Vec3| {
        let v = proj * p.extend(1.0);
        [v.x / v.w, v.y / v.w]
    };
    // 同一个 x，两个深度：透视下会差 5 倍，正交必须一模一样
    let near = ndc(Vec3::new(1.0, 0.5, -1.0));
    let far = ndc(Vec3::new(1.0, 0.5, -50.0));
    assert!(
        (near[0] - far[0]).abs() < 1e-6 && (near[1] - far[1]).abs() < 1e-6,
        "正交下 NDC 不该随深度变：{near:?} vs {far:?}"
    );
    // 边界：x = xmag → ndc 1.0；y = ymag → ndc 1.0
    assert!(
        (near[0] - 0.5).abs() < 1e-6,
        "x=1 在 xmag=2 下应是 0.5，实际 {}",
        near[0]
    );
    let edge = ndc(Vec3::new(2.0, 1.0, -3.0));
    assert!(
        (edge[0] - 1.0).abs() < 1e-5 && (edge[1] - 1.0).abs() < 1e-5,
        "xmag/ymag 必须正好是视锥半宽半高，实际 {edge:?}"
    );
    // 深度仍落在 [0,1]（wgpu 约定），否则近远裁剪会错
    let z_at = |d: f32| {
        let v = proj * Vec3::new(0.0, 0.0, -d).extend(1.0);
        v.z / v.w
    };
    assert!((z_at(0.1) - 0.0).abs() < 1e-4, "znear 应映射到 NDC 0");
    assert!((z_at(100.0) - 1.0).abs() < 1e-4, "zfar 应映射到 NDC 1");
}

/// 透视作为对照：同一条判据在透视下**必须**区分两个深度，否则前面那条没有分辨力。
#[test]
fn perspective_ndc_does_depend_on_distance() {
    let cam = Camera {
        projection: Projection::Perspective,
        ..ortho(2.0, 1.0)
    };
    let proj = cam.projection();
    let x_at = |d: f32| {
        let v = proj * Vec3::new(1.0, 0.0, -d).extend(1.0);
        v.x / v.w
    };
    assert!(
        (x_at(1.0) - x_at(5.0)).abs() > 0.5,
        "透视下 x=1 在不同深度的 NDC 必须明显不同（{} vs {}）",
        x_at(1.0),
        x_at(5.0)
    );
}

/// 阴影拟合：正交子视锥的角点必须是**矩形**（近远平面同宽），透视是梯形。
#[test]
fn shadow_fit_uses_a_rectangular_slice_for_ortho() {
    let cam = ortho(2.0, 1.5);
    let corners = r3e_core::light::frustum_slice_corners(&cam, 1.0, 5.0);
    let width = |i: usize| (corners[i + 1] - corners[i]).length();
    let height = |i: usize| (corners[i + 3] - corners[i]).length();
    assert!(
        (width(0) - 4.0).abs() < 1e-4,
        "近平面宽应为 2·xmag = 4，实际 {}",
        width(0)
    );
    assert!(
        (width(4) - 4.0).abs() < 1e-4,
        "正交的远平面必须与近平面同宽，实际 {}",
        width(4)
    );
    assert!(
        (height(0) - 3.0).abs() < 1e-4,
        "近平面高应为 2·ymag = 3，实际 {}",
        height(0)
    );
    // 对照：透视在同一相机参数下必然是梯形
    let persp = Camera {
        projection: Projection::Perspective,
        ..ortho(2.0, 1.5)
    };
    let pc = r3e_core::light::frustum_slice_corners(&persp, 1.0, 5.0);
    let far_w = (pc[5] - pc[4]).length();
    let near_w = (pc[1] - pc[0]).length();
    assert!(
        far_w > near_w * 3.0,
        "透视远平面应明显更宽（{near_w} → {far_w}），否则判据无分辨力"
    );
}

/// 拾取：正交下所有像素的射线方向相同，**原点必须按像素偏移**。
#[test]
fn orthographic_pick_rays_are_parallel_with_per_pixel_origins() {
    let cam = ortho(2.0, 1.0);
    let (w, h) = (800.0_f32, 400.0_f32);
    let left = cam.screen_ray(0.0, h * 0.5, w, h);
    let right = cam.screen_ray(w, h * 0.5, w, h);
    // 方向恒定
    assert!(
        (left.dir - right.dir).length() < 1e-5,
        "正交射线方向必须一致：{:?} vs {:?}",
        left.dir,
        right.dir
    );
    // 原点相差整个视锥宽度（2·xmag = 4）
    let dx = right.origin.x - left.origin.x;
    assert!(
        (dx - 4.0).abs() < 1e-3,
        "左右边界的射线原点应相差 2·xmag = 4，实际 {dx}"
    );
    // 透视作为对照：原点都从相机位置出发（这条差异正是「用相机位置当起点」的错误所在）
    let persp = Camera {
        projection: Projection::Perspective,
        ..ortho(2.0, 1.0)
    };
    let pl = persp.screen_ray(0.0, h * 0.5, w, h);
    let pr = persp.screen_ray(w, h * 0.5, w, h);
    assert!(
        (pl.origin - pr.origin).length() < 1e-6,
        "透视下两个像素的射线原点都在相机位置"
    );
    assert!(
        (pl.dir - pr.dir).length() > 0.1,
        "透视下方向必须不同，否则上面「方向一致」判不出正交"
    );
}

/// splat：正交下同尺寸的 splat 不随距离缩小。
#[test]
fn splat_does_not_shrink_with_distance_under_ortho() {
    let cam = ortho(2.0, 2.0);
    let (size, scale) = ((160u32, 160u32), 0.1_f32);
    let near = project_splat(
        &cam.view(),
        &cam.projection(),
        size,
        Vec3::new(0.0, 0.0, -2.0),
        Quat::IDENTITY,
        Vec3::splat(scale),
        1.0,
        [1.0; 3],
    )
    .expect("近处 splat 应投影得出来");
    let far = project_splat(
        &cam.view(),
        &cam.projection(),
        size,
        Vec3::new(0.0, 0.0, -20.0),
        Quat::IDENTITY,
        Vec3::splat(scale),
        1.0,
        [1.0; 3],
    )
    .expect("远处 splat 应投影得出来");
    assert!(
        (near.half_extent - far.half_extent).abs() < 1e-4,
        "正交下 splat 半宽必须与深度无关：{} vs {}",
        near.half_extent,
        far.half_extent
    );
    // 解析值：σ_px = scale · (W/2) / xmag = 0.1 · 80 / 2 = 4 → 3σ = 12
    assert!(
        (near.half_extent - 12.0).abs() < 1e-3,
        "正交半宽应为 3·σ = 12 px，实际 {}",
        near.half_extent
    );
    // 对照：透视下必须随距离缩小
    let persp = Camera {
        projection: Projection::Perspective,
        ..ortho(2.0, 2.0)
    };
    let p_near = project_splat(
        &persp.view(),
        &persp.projection(),
        size,
        Vec3::new(0.0, 0.0, -2.0),
        Quat::IDENTITY,
        Vec3::splat(scale),
        1.0,
        [1.0; 3],
    )
    .expect("透视近处");
    let p_far = project_splat(
        &persp.view(),
        &persp.projection(),
        size,
        Vec3::new(0.0, 0.0, -20.0),
        Quat::IDENTITY,
        Vec3::splat(scale),
        1.0,
        [1.0; 3],
    )
    .expect("透视远处");
    assert!(
        p_near.half_extent > p_far.half_extent * 5.0,
        "透视下近处应明显更大（{} vs {}）",
        p_near.half_extent,
        p_far.half_extent
    );
}

/// 场景文件：ortho 只在正交时写出，透视场景 roundtrip 后**逐字节**不长出这一段。
#[test]
fn scene_file_roundtrips_the_projection() {
    let mut scene = Scene::new();
    scene.camera.projection = Projection::orthographic(2.0, 1.5);
    let json = scene.to_json_string().expect("序列化场景");
    assert!(json.contains("\"ortho\""), "正交相机必须写出 ortho 段");
    let back = Scene::from_json_str(&json).expect("反序列化场景");
    assert_eq!(
        back.camera.projection,
        Projection::Orthographic {
            xmag: 2.0,
            ymag: 1.5
        }
    );

    // 透视：不写这一段
    let mut persp = Scene::new();
    persp.camera.projection = Projection::Perspective;
    let json = persp.to_json_string().expect("序列化场景");
    assert!(
        !json.contains("\"ortho\""),
        "透视相机不该写出 ortho 段（旧场景 roundtrip 会凭空长字段）"
    );
    let back = Scene::from_json_str(&json).expect("反序列化场景");
    assert_eq!(back.camera.projection, Projection::Perspective);
}
