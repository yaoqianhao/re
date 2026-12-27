use super::*;

/// 场景中心必须落在阴影相机 NDC 的深度容差内、x/y 约为 0。
#[test]
fn shadow_frames_scene_center() {
    let light = Light::default();
    let center = Vec3::new(2.0, 1.0, -3.0);
    let vp = light.shadow_view_projection(center, 5.0);
    let clip = vp * center.extend(1.0);
    let ndc = clip / clip.w;
    assert!(ndc.x.abs() < 1e-4, "ndc.x = {}", ndc.x);
    assert!(ndc.y.abs() < 1e-4, "ndc.y = {}", ndc.y);
    assert!(ndc.z >= 0.0 && ndc.z <= 1.0, "ndc.z = {}", ndc.z);
}

/// 包围球内的点必须落在正交视锥内；球外偏移点必须落出去。
#[test]
fn shadow_extents_follow_radius() {
    let light = Light::default();
    let center = Vec3::ZERO;
    let radius = 4.0;
    let vp = light.shadow_view_projection(center, radius);
    let inside = center + Vec3::new(radius * 0.9, 0.0, 0.0);
    let clip = vp * inside.extend(1.0);
    assert!(clip.x.abs() <= clip.w, "inside 应落在视锥内");
    let outside = center + Vec3::new(radius * 3.0, 0.0, 0.0);
    let clip = vp * outside.extend(1.0);
    assert!(clip.x.abs() > clip.w, "outside 应落在视锥外");
}

/// 固定 ortho_size 时半宽不再随半径变化。
#[test]
fn fixed_ortho_size_overrides_radius() {
    let mut light = Light::default();
    light.shadow.ortho_size = 1.0;
    let vp = light.shadow_view_projection(Vec3::ZERO, 10.0);
    let p = Vec3::new(2.0, 0.0, 0.0);
    let clip = vp * p.extend(1.0);
    assert!(clip.x.abs() > clip.w, "半径 2 的点应超出半宽 1 的视锥");
}

/// 坏参数被 sanitize 兜住，不产生 NaN。
#[test]
fn sanitize_handles_garbage() {
    let s = ShadowSettings {
        enabled: true,
        size: 0,
        ortho_size: -3.0,
        bias: f32::NAN,
        normal_bias: f32::INFINITY,
        distance: 0.0,
        strength: 4.0,
        cascade: CascadeSettings {
            count: 9,
            lambda: f32::NAN,
            blend: 9.0,
            max_distance: -1.0,
            ..CascadeSettings::default()
        },
    }
    .sanitized();
    assert_eq!(s.size, 64);
    assert_eq!(s.ortho_size, 0.0);
    assert_eq!(s.bias, 0.0);
    assert!(s.normal_bias.is_finite());
    assert!(s.distance >= 0.05);
    assert_eq!(s.strength, 1.0);
    assert_eq!(s.cascade.count, MAX_CASCADES as u32);
    assert!(s.cascade.lambda.is_finite());
    assert!(s.cascade.blend <= 0.5);
    assert_eq!(s.cascade.max_distance, 0.0);
    let vp = Light::default().shadow_view_projection(Vec3::ZERO, 2.0);
    assert!(vp.to_cols_array().iter().all(|v| v.is_finite()));
}

// ---------------- 扩展十六：级联阴影 ----------------

/// 切分点必须严格递增、首尾落在 near/far 上。
#[test]
fn cascade_splits_are_monotonic_and_cover_range() {
    let camera = Camera {
        znear: 0.1,
        zfar: 200.0,
        ..Camera::default()
    };
    let splits = cascade_splits(
        &camera,
        CascadeSettings {
            count: 4,
            lambda: 0.6,
            blend: 0.1,
            max_distance: 0.0,
            ..CascadeSettings::default()
        },
    );
    assert_eq!(splits.len(), 5);
    assert!((splits[0] - 0.1).abs() < 1e-4, "首切分 = znear");
    assert!((splits[4] - 200.0).abs() < 1e-2, "末切分 = zfar");
    for w in splits.windows(2) {
        assert!(w[1] > w[0], "切分点必须严格递增: {w:?}");
    }
}

/// 单级时等于「相机整段视距」，即阶段 D 的行为。
#[test]
fn cascade_splits_single_level_is_full_range() {
    let camera = Camera {
        znear: 0.5,
        zfar: 120.0,
        ..Camera::default()
    };
    let splits = cascade_splits(&camera, CascadeSettings::default());
    assert_eq!(splits.len(), 2);
    assert!((splits[1] - 120.0).abs() < 1e-2);
}

/// `max_distance` 覆盖 `zfar`；lambda 越大，第一级越短。
#[test]
fn cascade_splits_respects_max_distance_and_lambda() {
    let camera = Camera {
        znear: 0.1,
        zfar: 500.0,
        ..Camera::default()
    };
    let capped = cascade_splits(
        &camera,
        CascadeSettings {
            count: 2,
            max_distance: 40.0,
            ..CascadeSettings::default()
        },
    );
    assert!(
        (capped[2] - 40.0).abs() < 1e-2,
        "末切分被 max_distance 截断"
    );

    let uniform = cascade_splits(
        &camera,
        CascadeSettings {
            count: 3,
            lambda: 0.0,
            ..CascadeSettings::default()
        },
    );
    let log = cascade_splits(
        &camera,
        CascadeSettings {
            count: 3,
            lambda: 1.0,
            ..CascadeSettings::default()
        },
    );
    assert!(
        log[1] < uniform[1],
        "对数切分的第一级应比均匀切分更短: {} vs {}",
        log[1],
        uniform[1]
    );
}

/// 子视锥角点必须真的贴在相机的近 / 远平面与四个边界上。
#[test]
fn frustum_corners_match_projection() {
    let camera = Camera {
        position: Vec3::new(3.0, 2.0, -4.0),
        target: Vec3::new(0.5, 0.0, 1.0),
        znear: 0.1,
        zfar: 50.0,
        aspect: 1.5,
        ..Camera::default()
    };
    let vp = camera.view_projection();
    let corners = frustum_slice_corners(&camera, 0.1, 50.0);
    for (i, c) in corners.iter().enumerate() {
        let clip = vp * c.extend(1.0);
        let ndc = clip / clip.w;
        assert!((ndc.x.abs() - 1.0).abs() < 1e-3, "角点 {i} x = {}", ndc.x);
        assert!((ndc.y.abs() - 1.0).abs() < 1e-3, "角点 {i} y = {}", ndc.y);
        let want = if i < 4 { 0.0 } else { 1.0 };
        assert!((ndc.z - want).abs() < 1e-3, "角点 {i} z = {}", ndc.z);
    }
}

/// 拟合后的光源正交相机必须把该级 8 个角点全部包住（NDC 各分量在 [-1, 1]）。
#[test]
fn fit_cascade_contains_all_corners() {
    let camera = Camera::default();
    let light = Light::default();
    let splits = cascade_splits(
        &camera,
        CascadeSettings {
            count: 3,
            ..CascadeSettings::default()
        },
    );
    for w in splits.windows(2) {
        let corners = frustum_slice_corners(&camera, w[0], w[1]);
        let fit = fit_cascade(light.direction, &corners, 2048);
        assert!(fit.radius > 0.0 && fit.radius.is_finite());
        for c in corners {
            let clip = fit.view_proj * c.extend(1.0);
            assert!(clip.w.abs() > 1e-6, "正交投影 w 应恒为 1");
            let ndc = clip / clip.w;
            assert!(ndc.x >= -1.0 - 1e-3 && ndc.x <= 1.0 + 1e-3, "x = {}", ndc.x);
            assert!(ndc.y >= -1.0 - 1e-3 && ndc.y <= 1.0 + 1e-3, "y = {}", ndc.y);
            assert!(ndc.z >= -1e-3 && ndc.z <= 1.0 + 1e-3, "z = {}", ndc.z);
        }
    }
}

/// 同一输入必须得到同一矩阵（纹素量化是确定性的，不能引入随机抖动）。
#[test]
fn fit_cascade_is_deterministic() {
    let camera = Camera::default();
    let corners = frustum_slice_corners(&camera, 0.1, 30.0);
    let a = fit_cascade(Light::default().direction, &corners, 2048);
    let b = fit_cascade(Light::default().direction, &corners, 2048);
    assert_eq!(a.view_proj, b.view_proj);
    assert_eq!(a.radius, b.radius);
}

/// 坏输入（全 NaN 角点 / 零方向）不能产出 NaN 矩阵。
#[test]
fn fit_cascade_handles_garbage() {
    let corners = [Vec3::splat(f32::NAN); 8];
    let fit = fit_cascade(Vec3::ZERO, &corners, 1024);
    assert!(fit.view_proj.to_cols_array().iter().all(|v| v.is_finite()));
    let corners = frustum_slice_corners(&Camera::default(), 0.1, 20.0);
    let fit = fit_cascade(Vec3::ZERO, &corners, 1024);
    assert!(fit.view_proj.to_cols_array().iter().all(|v| v.is_finite()));
}

// ---------------- 扩展二十四：级联遮挡体按级裁剪 ----------------

/// `caster_extend = 0` 必须与老 `fit_cascade` **逐位相同**：没有该字段的老场景
/// 画面不能有任何变化（扩展二十四的第一条不可回归约束）。
#[test]
fn fit_cascade_extended_zero_matches_legacy() {
    let camera = Camera::default();
    for w in cascade_splits(
        &camera,
        CascadeSettings {
            count: 3,
            ..CascadeSettings::default()
        },
    )
    .windows(2)
    {
        let corners = frustum_slice_corners(&camera, w[0], w[1]);
        let legacy = fit_cascade(Light::default().direction, &corners, 2048);
        let same = fit_cascade_extended(Light::default().direction, &corners, 2048, 0.0);
        assert_eq!(
            legacy.view_proj.to_cols_array(),
            same.view_proj.to_cols_array(),
            "extend = 0 的矩阵必须与老拟合逐位相同"
        );
        assert_eq!(legacy.radius, same.radius);
        assert_eq!(legacy.center, same.center);
        // 负值 / NaN 与 0 等价（坏参数不该把深度范围往反方向拉）
        for bad in [-5.0, f32::NAN, f32::INFINITY * 0.0] {
            let f = fit_cascade_extended(Light::default().direction, &corners, 2048, bad);
            assert_eq!(
                legacy.view_proj.to_cols_array(),
                f.view_proj.to_cols_array()
            );
        }
    }
}

/// 外扩**只动深度范围**：xy 半宽与纹素量化完全不变，否则阴影清晰度/抖动
/// 会跟着开关一起变，没法 A/B 对比。
#[test]
fn fit_cascade_extended_keeps_xy_extent() {
    let camera = Camera::default();
    let corners = frustum_slice_corners(&camera, 1.0, 12.0);
    let dir = Light::default().direction;
    let base = fit_cascade(dir, &corners, 1024);
    let ext = fit_cascade_extended(dir, &corners, 1024, base.radius * 2.0);
    assert_eq!(base.radius, ext.radius, "外扩不能改正交半宽");
    assert!(
        (base.center - ext.center).length() <= 1e-3,
        "外扩不能挪动切片中心: {:?} vs {:?}",
        base.center,
        ext.center
    );
    for c in corners {
        let a = base.view_proj * c.extend(1.0);
        let b = ext.view_proj * c.extend(1.0);
        assert!(
            (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4,
            "xy 投影被改了"
        );
    }
}

/// 切片上方的遮挡体（屋檐 / 天桥）在老的紧贴拟合里落在近平面之外——那正是
/// 「影子凭空缺一块」的成因；外扩之后它必须落进深度范围（NDC z ∈ [0, 1]）。
#[test]
fn fit_cascade_extended_pulls_casters_into_depth() {
    let camera = Camera::default();
    let corners = frustum_slice_corners(&camera, 2.0, 10.0);
    let dir = Light::default().direction;
    let base = fit_cascade(dir, &corners, 2048);
    let ext = fit_cascade_extended(dir, &corners, 2048, base.radius * 2.0);
    let centroid = corners.iter().fold(Vec3::ZERO, |acc, c| acc + *c) / 8.0;
    let toward_light = -dir.normalize();
    let caster = centroid + toward_light * (base.radius * 0.5);
    let z_base = (base.view_proj * caster.extend(1.0)).z;
    let z_ext = (ext.view_proj * caster.extend(1.0)).z;
    assert!(
        z_base < 0.0,
        "老拟合应把该遮挡体裁在近平面外，实际 z = {z_base}"
    );
    assert!(
        (0.0..=1.0).contains(&z_ext),
        "外扩后应落进深度范围，实际 z = {z_ext}"
    );
}

// ---------------- 扩展十五：局部光源 ----------------

/// 平滑窗衰减：距离 0 时有限、range 边界归零、单调递减。
#[test]
fn attenuation_is_windowed_and_finite() {
    let a0 = attenuation(10.0, 0.0);
    assert!(a0.is_finite() && a0 > 0.0, "d=0 必须有限正数，实际 {a0}");
    assert_eq!(attenuation(10.0, 10.0), 0.0, "range 边界必须归零");
    assert_eq!(attenuation(10.0, 25.0), 0.0, "range 之外必须为零");
    let mut prev = f32::INFINITY;
    for step in 0..20 {
        let d = step as f32 * 0.5;
        let a = attenuation(10.0, d);
        assert!(a.is_finite(), "d={d} 出现非有限值");
        assert!(a <= prev + 1e-6, "衰减必须单调不增，d={d}");
        prev = a;
    }
    assert_eq!(attenuation(0.0, 1.0), 0.0, "range=0 直接为零");
    assert_eq!(attenuation(f32::NAN, 1.0), 0.0, "range=NaN 直接为零");
}

/// 聚光锥：内角内满强度、外角外为零、中间平滑且严格介于两者之间。
#[test]
fn spot_cone_ramps_between_angles() {
    let l = LocalLight {
        kind: LocalLightKind::Spot,
        inner_deg: 20.0,
        outer_deg: 40.0,
        ..LocalLight::default()
    }
    .sanitized();
    let pos = Vec3::from(l.pos);
    // 沿方向轴正下方（角度 0）→ 满强度
    assert!((l.cone_factor(pos + Vec3::new(0.0, -1.0, 0.0)) - 1.0).abs() < 1e-6);
    // 偏 20°（= 内角）：仍应接近满强度
    let at_inner =
        l.cone_factor(pos + Vec3::new(0.0, -1.0, 0.0).rotate_x(20f32.to_radians()) * 3.0);
    assert!(at_inner > 0.95, "内角边缘应接近满强度，实际 {at_inner}");
    // 偏 60°（> 外角 40°）：零
    let outside = pos + Vec3::new(0.0, -1.0, 0.0).rotate_x(60f32.to_radians()) * 3.0;
    assert_eq!(l.cone_factor(outside), 0.0);
    // 偏 30°（内外角之间）：落在 (0,1) 开区间
    let mid = pos + Vec3::new(0.0, -1.0, 0.0).rotate_x(30f32.to_radians()) * 3.0;
    let at_mid = l.cone_factor(mid);
    assert!(
        at_mid > 0.01 && at_mid < 0.99,
        "锥中间应平滑过渡，实际 {at_mid}"
    );
}

/// 角度退化（内外角相等）不能除零：退成硬边阶跃。
#[test]
fn spot_factor_degrades_to_step() {
    let cos_edge = 30.0_f32.to_radians().cos();
    assert_eq!(spot_factor(cos_edge + 0.01, cos_edge, cos_edge), 1.0);
    assert_eq!(spot_factor(cos_edge - 0.01, cos_edge, cos_edge), 0.0);
}

/// 点光的锥因子恒 1，与方向 / 位置无关。
#[test]
fn point_light_has_no_cone() {
    let l = LocalLight::point("p", [0.0, 5.0, 0.0], [1.0, 1.0, 1.0], 2.0).sanitized();
    assert_eq!(l.cone_factor(Vec3::new(100.0, 0.0, 100.0)), 1.0);
    assert_eq!(l.kind.gpu_code(), 0.0);
    assert_eq!(LocalLightKind::Spot.gpu_code(), 1.0);
}

/// 辐亮度在 range 外为零、在光源附近有限且随距离下降。
#[test]
fn irradiance_falls_off_with_distance() {
    let l = LocalLight::point("p", [0.0, 0.0, 0.0], [1.0, 0.5, 0.25], 4.0).sanitized();
    assert_eq!(l.irradiance(Vec3::new(0.0, 20.0, 0.0)), Vec3::ZERO);
    let near = l.irradiance(Vec3::new(0.1, 0.0, 0.0));
    let far = l.irradiance(Vec3::new(3.0, 0.0, 0.0));
    assert!(near.is_finite() && near.length() > 0.0);
    assert!(near.length() > far.length(), "近处应比远处亮");
    // 颜色比例保持：rgb = 1 : 0.5 : 0.25
    assert!((near.y / near.x - 0.5).abs() < 1e-5);
}

/// 坏值全部被收敛：NaN / 负数 / 天文数字都不会漏进 uniform。
#[test]
fn local_light_sanitize_handles_garbage() {
    let l = LocalLight {
        key: "bad".into(),
        kind: LocalLightKind::Spot,
        pos: [f32::NAN, 1.0, f32::INFINITY],
        color: [f32::NAN, -3.0, 1e9],
        intensity: f32::INFINITY,
        range: -5.0,
        dir: [0.0, 0.0, 0.0],
        inner_deg: 120.0,
        outer_deg: 5.0,
        cast_shadow: true,
        shadow_bias: f32::NAN,
        channels: Vec::new(),
    }
    .sanitized();
    assert!(l.pos.iter().all(|v| v.is_finite()));
    assert_eq!(l.intensity, 0.0);
    assert_eq!(l.range, MIN_LIGHT_RANGE);
    assert_eq!(l.color[0], 0.0);
    assert_eq!(l.color[1], 0.0);
    assert_eq!(l.color[2], MAX_LIGHT_COLOR);
    assert_eq!(l.dir, [0.0, -1.0, 0.0], "零向量方向退回朝下");
    assert!((l.dir[0].powi(2) + l.dir[1].powi(2) + l.dir[2].powi(2) - 1.0).abs() < 1e-5);
    assert_eq!(l.inner_deg, MAX_CONE_ANGLE_DEG);
    assert!(l.outer_deg >= l.inner_deg);
    assert!(l.outer_deg <= MAX_CONE_ANGLE_DEG);
    assert_eq!(
        l.shadow_bias,
        LocalLight::default().shadow_bias,
        "NaN 偏移退回缺省"
    );
}

/// 数量上限只拦新增、不拦覆盖：满载时同 key 更新仍然生效。
#[test]
fn upsert_local_caps_new_entries_only() {
    let mut lights: Vec<LocalLight> = Vec::new();
    for i in 0..MAX_LOCAL_LIGHTS {
        assert!(upsert_local(
            &mut lights,
            LocalLight::point(format!("l{i}"), [i as f32, 0.0, 0.0], [1.0; 3], 1.0)
        ));
    }
    assert_eq!(lights.len(), MAX_LOCAL_LIGHTS);
    assert!(
        !upsert_local(
            &mut lights,
            LocalLight::point("overflow", [0.0; 3], [1.0; 3], 1.0)
        ),
        "超出上限的新增必须被拒绝"
    );
    // 同 key 覆盖：数量不变、内容更新、顺序不变
    assert!(upsert_local(
        &mut lights,
        LocalLight::point("l0", [9.0, 9.0, 9.0], [0.0, 1.0, 0.0], 3.0)
    ));
    assert_eq!(lights.len(), MAX_LOCAL_LIGHTS);
    assert_eq!(lights[0].key, "l0");
    assert_eq!(lights[0].pos, [9.0, 9.0, 9.0]);
    assert!(remove_local(&mut lights, "l0"));
    assert!(!remove_local(&mut lights, "l0"));
    assert_eq!(lights.len(), MAX_LOCAL_LIGHTS - 1);
    assert!(find_local(&lights, "l1").is_some());
    assert!(find_local(&lights, "l0").is_none());
}

/// `with_local` 找不到 key 时返回 None（调用方据此报错，而不是悄悄新建）。
#[test]
fn with_local_reports_missing_key() {
    let mut lights = vec![LocalLight::point("a", [0.0; 3], [1.0; 3], 1.0)];
    assert!(with_local(&mut lights, "missing", |l| l.intensity = 5.0).is_none());
    let found = with_local(&mut lights, "a", |l| {
        l.intensity = 5.0;
        l.range = 3.0;
    });
    assert!(found.is_some());
    assert_eq!(lights[0].intensity, 5.0);
    assert_eq!(lights[0].range, 3.0);
}

// -----------------------------------------------------------------
// 扩展十八 C：局部光源阴影
// -----------------------------------------------------------------

/// 立方体选面：六个轴向各自落在对应层，对角线按「主轴绝对值最大」定胜负。
#[test]
fn point_shadow_face_picks_dominant_axis() {
    assert_eq!(point_shadow_face(Vec3::X), 0);
    assert_eq!(point_shadow_face(Vec3::NEG_X), 1);
    assert_eq!(point_shadow_face(Vec3::Y), 2);
    assert_eq!(point_shadow_face(Vec3::NEG_Y), 3);
    assert_eq!(point_shadow_face(Vec3::Z), 4);
    assert_eq!(point_shadow_face(Vec3::NEG_Z), 5);
    // 主轴明显者胜出，与其它分量的符号无关
    assert_eq!(point_shadow_face(Vec3::new(-5.0, 1.0, 2.0)), 1);
    assert_eq!(point_shadow_face(Vec3::new(0.5, 0.4, -3.0)), 5);
    // 与面方向表严格对应：每个面方向都能反查回自己的下标
    for (i, d) in POINT_SHADOW_FACE_DIRS.iter().enumerate() {
        assert_eq!(point_shadow_face(Vec3::from(*d)), i);
    }
}

/// 面数 / 视场角：点光 6 面 × 90°，聚光 1 面 × 外角两倍。
#[test]
fn local_shadow_faces_and_fov() {
    let point = LocalLight::point("p", [0.0; 3], [1.0; 3], 1.0);
    assert_eq!(point.shadow_faces(), POINT_SHADOW_FACES);
    assert_eq!(point.shadow_face_fov_deg(), POINT_SHADOW_FOV_DEG);

    let spot = LocalLight::spot(
        "s",
        [0.0; 3],
        [0.0, -1.0, 0.0],
        [1.0; 3],
        1.0,
        10.0,
        10.0,
        20.0,
    );
    assert_eq!(spot.shadow_faces(), 1);
    assert!((spot.shadow_face_fov_deg() - 40.0).abs() < 1e-4);

    // 极窄锥不能退化成 0°，极宽锥不能让 tan 爆掉
    let narrow = LocalLight::spot(
        "n",
        [0.0; 3],
        [0.0, -1.0, 0.0],
        [1.0; 3],
        1.0,
        10.0,
        0.0,
        MIN_CONE_GAP_DEG,
    );
    assert_eq!(narrow.shadow_face_fov_deg(), MIN_SPOT_SHADOW_FOV_DEG);
    let wide = LocalLight::spot(
        "w",
        [0.0; 3],
        [0.0, -1.0, 0.0],
        [1.0; 3],
        1.0,
        10.0,
        80.0,
        MAX_CONE_ANGLE_DEG,
    );
    assert_eq!(wide.shadow_face_fov_deg(), MAX_SPOT_SHADOW_FOV_DEG);
}

/// 深度平面：near 随 range 缩放（且永远小于 far = range），非法 range 走缺省。
#[test]
fn local_shadow_plane_scales_with_range() {
    let (near, far) = local_shadow_plane(1.0);
    assert!(near >= MIN_LOCAL_SHADOW_NEAR);
    assert_eq!(far, 1.0);
    assert!(near < far);

    let (near_l, far_l) = local_shadow_plane(100.0);
    assert!(near_l > near, "range 越大近平面越远");
    assert_eq!(far_l, 100.0);

    let (near_bad, far_bad) = local_shadow_plane(f32::NAN);
    assert!(near_bad.is_finite() && far_bad.is_finite());
    assert!(near_bad < far_bad);
    // 极小 range 也不能让 near ≥ far
    let (near_min, far_min) = local_shadow_plane(0.0);
    assert!(near_min < far_min);
}

/// 聚光阴影相机：光源自身落在矩阵中心，锥内一点投到 NDC 中心附近，锥外一点投出去。
#[test]
fn spot_shadow_frames_cone() {
    let spot = LocalLight::spot(
        "s",
        [0.0, 5.0, 0.0],
        [0.0, -1.0, 0.0],
        [1.0; 3],
        1.0,
        10.0,
        10.0,
        20.0,
    );
    let vp = spot.shadow_face_view_projection(0);
    // 沿锥轴 3 米处：必须落在 NDC 的 x/y 中心、深度在 0..1
    let on_axis = Vec3::new(0.0, 2.0, 0.0);
    let clip = vp * on_axis.extend(1.0);
    let ndc = clip / clip.w;
    assert!(ndc.x.abs() < 1e-4, "ndc.x = {}", ndc.x);
    assert!(ndc.y.abs() < 1e-4, "ndc.y = {}", ndc.y);
    assert!((0.0..=1.0).contains(&ndc.z), "ndc.z = {}", ndc.z);
    // 锥内 10° 边缘仍在裁剪空间内；反方向（背后）必须被裁掉
    let edge = Vec3::new(3.0 * 10f32.to_radians().tan(), 2.0, 0.0);
    let e = vp * edge.extend(1.0);
    assert!(e.w > 0.0);
    assert!((e.x / e.w).abs() <= 1.0);
    let behind = Vec3::new(0.0, 9.0, 0.0);
    let b = vp * behind.extend(1.0);
    assert!(b.w <= 0.0, "光源背后的点必须落在视锥外");
}

/// 点光六面：每个面都把该面方向上的点收进 NDC 中心，六面朝向互不相同。
#[test]
fn point_shadow_six_faces_cover_cube() {
    let point = LocalLight::point("p", [0.0; 3], [1.0; 3], 1.0);
    let mut dirs = Vec::new();
    for face in 0..POINT_SHADOW_FACES {
        let dir = point.shadow_face_direction(face);
        dirs.push(dir);
        let vp = point.shadow_face_view_projection(face);
        let target = dir * 2.0;
        let clip = vp * target.extend(1.0);
        let ndc = clip / clip.w;
        assert!(ndc.x.abs() < 1e-4, "face {face} ndc.x = {}", ndc.x);
        assert!(ndc.y.abs() < 1e-4, "face {face} ndc.y = {}", ndc.y);
        assert!(
            (0.0..=1.0).contains(&ndc.z),
            "face {face} ndc.z = {}",
            ndc.z
        );
        // 选面规则必须能把这盏灯的相对方向反查回同一面
        assert_eq!(point_shadow_face(target), face);
    }
    for i in 0..POINT_SHADOW_FACES {
        for j in (i + 1)..POINT_SHADOW_FACES {
            assert_ne!(dirs[i], dirs[j], "六个面方向不能重复");
        }
    }
}

/// 缺省不投影：老场景零改动，`plan_local_shadows` 为空。
#[test]
fn local_shadow_plan_defaults_to_empty() {
    let lights = vec![
        LocalLight::point("a", [0.0; 3], [1.0; 3], 5.0),
        LocalLight::spot(
            "b",
            [0.0; 3],
            [0.0, -1.0, 0.0],
            [1.0; 3],
            5.0,
            10.0,
            10.0,
            20.0,
        ),
    ];
    assert!(plan_local_shadows(&lights).is_empty());
}

/// 计划：按「辐亮度 × range²」排序截断，槽位 = slot × 6，返回按下标升序。
#[test]
fn local_shadow_plan_ranks_and_slots() {
    let mut lights: Vec<LocalLight> = Vec::new();
    for i in 0..(MAX_LOCAL_SHADOW_CASTERS + 2) {
        let mut l = LocalLight::point(
            format!("l{i}"),
            [i as f32, 2.0, 0.0],
            [1.0; 3],
            // 强度递增：越靠后的灯越亮，应当优先入选
            (i + 1) as f32,
        );
        l.cast_shadow = true;
        lights.push(l);
    }
    let plan = plan_local_shadows(&lights);
    assert_eq!(plan.len(), MAX_LOCAL_SHADOW_CASTERS);
    // 最亮的 4 盏 = 下标 2..6，但仍按下标升序返回
    assert_eq!(
        plan.iter().map(|c| c.light_index).collect::<Vec<_>>(),
        vec![2, 3, 4, 5]
    );
    for (slot, caster) in plan.iter().enumerate() {
        assert_eq!(caster.layer_base, (slot * POINT_SHADOW_FACES) as u32);
        assert_eq!(caster.faces, POINT_SHADOW_FACES as u32);
        assert_eq!(caster.layer_range().len(), POINT_SHADOW_FACES);
    }
    // 层区间严格不相交，且都在数组容量内
    let mut used: Vec<u32> = Vec::new();
    for caster in &plan {
        for layer in caster.layer_range() {
            assert!(layer < MAX_LOCAL_SHADOW_LAYERS as u32);
            assert!(!used.contains(&layer), "层 {layer} 被重复分配");
            used.push(layer);
        }
    }
}

/// 聚光只占 1 层，其余 5 层留空但仍参与槽位计算。
#[test]
fn local_shadow_plan_spot_uses_single_face() {
    let mut spot = LocalLight::spot(
        "s",
        [0.0, 3.0, 0.0],
        [0.0, -1.0, 0.0],
        [1.0; 3],
        2.0,
        8.0,
        10.0,
        20.0,
    );
    spot.cast_shadow = true;
    let plan = plan_local_shadows(std::slice::from_ref(&spot));
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].faces, 1);
    assert_eq!(plan[0].layer_range().len(), 1);
    assert_eq!(plan[0].layer_base, 0);
}
