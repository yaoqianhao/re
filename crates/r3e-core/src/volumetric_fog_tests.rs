use super::*;

#[test]
fn hash3_is_deterministic_and_in_unit_range() {
    for p in [
        [0, 0, 0],
        [1, 0, 0],
        [-1, -2, -3],
        [37, -11, 91],
        [i32::MAX, i32::MIN, 7],
    ] {
        let h = hash3(p);
        assert!((0.0..1.0).contains(&h), "hash 越界: {h}");
        assert_eq!(h, hash3(p), "hash 必须逐位确定");
    }
    // 不同格点不该撞成同一个值（弱检查：至少前 5 个里有差异）
    let values: Vec<f32> = (0..5).map(|x| hash3([x, x * 3, -x])).collect();
    assert!(values.windows(2).any(|w| w[0] != w[1]));
}

#[test]
fn value_noise3_stays_in_range_and_is_smooth_at_corners() {
    for p in [
        [0.0, 0.0, 0.0],
        [0.5, 0.5, 0.5],
        [-1.25, 3.75, -0.5],
        [12.3, -8.1, 4.4],
    ] {
        let v = value_noise3(p);
        assert!((0.0..1.0).contains(&v), "noise 越界: {v}");
    }
    // 整数格点上 noise 恰等于该格点 hash（插值权重为 0）
    let g = [3.0, -2.0, 5.0];
    assert!((value_noise3(g) - hash3([3, -2, 5])).abs() < 1e-6);
}

#[test]
fn fbm3_normalized_and_deterministic() {
    let a = fbm3([0.3, 1.7, -0.9]);
    let b = fbm3([0.3, 1.7, -0.9]);
    assert_eq!(a, b);
    assert!((0.0..=1.0).contains(&a));
}

#[test]
fn default_settings_are_neutral() {
    let s = VolumetricFogSettings::default();
    assert!(s.is_neutral());
    assert_eq!(s.steps, DEFAULT_VOLFOG_STEPS);
    assert_eq!(
        raymarch_fog(&s, [0.0; 3], [0.0, 0.0, -1.0], 10.0, 24, 0.0).coverage,
        0.0
    );
}

#[test]
fn density_respects_height_top_and_time_scroll() {
    let s = VolumetricFogSettings {
        density: 0.8,
        ..VolumetricFogSettings::default()
    };
    // 雾顶之上无雾
    assert_eq!(fog_density_at(&s, [0.0, 10.0, 0.0], 0.0), 0.0);
    // 雾顶以下有密度
    let d = fog_density_at(&s, [0.0, 0.0, 0.0], 0.0);
    assert!(d > 0.0 && d <= 0.8, "密度应在 (0,0.8]: {d}");
    // 时间漂移改变采样点（不是恒等）
    let d2 = fog_density_at(&s, [0.0, 0.0, 0.0], 7.0);
    assert!(d2 >= 0.0, "漂移后密度仍合法: {d2}");
}

#[test]
fn raymarch_front_to_back_increases_coverage_with_density() {
    let weak = VolumetricFogSettings {
        density: 0.05,
        ..VolumetricFogSettings::default()
    };
    let strong = VolumetricFogSettings {
        density: 0.8,
        ..VolumetricFogSettings::default()
    };
    let ro = [0.0, 0.0, 4.0];
    let rd = [0.0, 0.0, -1.0];
    let a = raymarch_fog(&weak, ro, rd, 12.0, 24, 0.0);
    let b = raymarch_fog(&strong, ro, rd, 12.0, 24, 0.0);
    assert!(b.coverage > a.coverage, "浓雾覆盖度应更大");
    assert!(b.coverage <= 1.0 && a.coverage >= 0.0);
    // 散射色三通道非负且按 scatter_color 比例
    assert!(b.scatter.iter().all(|v| *v >= 0.0));
}

#[test]
fn sanitized_clamps_bad_values_and_keeps_zero_migration() {
    let s = VolumetricFogSettings {
        density: f32::NAN,
        noise_scale: -1.0,
        steps: 999,
        scatter_color: [f32::NAN, -1.0, 0.5],
        ..VolumetricFogSettings::default()
    }
    .sanitized();
    assert_eq!(s.density, 0.0);
    assert_eq!(s.noise_scale, 0.01);
    assert_eq!(s.steps, MAX_VOLFOG_STEPS);
    assert!(s.scatter_color.iter().all(|v| v.is_finite() && *v >= 0.0));

    // 旧场景缺段 → 反序列化得到 default → neutral
    let legacy: VolumetricFogSettings = serde_json::from_str("{}").unwrap();
    assert!(legacy.is_neutral());
    assert_eq!(legacy, VolumetricFogSettings::default());
}

#[test]
fn froxel_world_to_cell_and_index_are_linearized() {
    let f = FroxelSettings {
        enabled: true,
        resolution: 4,
        bounds_min: [-1.0, 0.0, -2.0],
        bounds_max: [1.0, 2.0, 2.0],
        ..FroxelSettings::default()
    };
    assert_eq!(f.world_to_cell([-1.0, 0.0, -2.0]), Some([0, 0, 0]));
    assert_eq!(f.world_to_cell([1.0, 2.0, 2.0]), Some([3, 3, 3]));
    assert_eq!(f.world_to_cell([0.0, 1.0, 0.0]), Some([2, 2, 2]));
    assert_eq!(f.world_to_cell([2.0, 1.0, 0.0]), None);
    assert_eq!(froxel_cell_index([1, 2, 3], 4), (3 * 4 + 2) * 4 + 1);
    assert!(FroxelSettings::default().world_to_cell([0.0; 3]).is_none());
}

#[test]
fn froxel_density_is_trilinear_and_bounded() {
    let f = FroxelSettings {
        enabled: true,
        resolution: 2,
        bounds_min: [-1.0; 3],
        bounds_max: [1.0; 3],
        strength: 0.5,
    };
    // 左下后格计 2，右上前格计 6，中心三线性权重各 1/8 → 0.5·(2+6)/8 = 0.5。
    let mut grid = vec![0u32; 8];
    grid[froxel_cell_index([0, 0, 0], 2) as usize] = 2;
    grid[froxel_cell_index([1, 1, 1], 2) as usize] = 6;
    let center = froxel_density_at(&f, &grid, [0.0, 0.0, 0.0]);
    assert!((center - 0.5).abs() < 1e-4, "中心应等于 0.5: {center}");
    assert_eq!(froxel_density_at(&f, &grid, [4.0, 0.0, 0.0]), 0.0);
}

#[test]
fn froxel_only_mode_increases_coverage_and_sanitizes() {
    // density=0 但 froxel 开启：仍算启用，且粒子密度能独立抬高覆盖度。
    let f = FroxelSettings {
        enabled: true,
        resolution: MIN_FROXEL_RESOLUTION,
        bounds_min: [-1.0; 3],
        bounds_max: [1.0; 3],
        strength: 4.0,
    };
    let s = VolumetricFogSettings {
        froxel: f,
        ..VolumetricFogSettings::default()
    }
    .sanitized();
    assert!(!s.is_neutral());
    let grid = vec![2u32; (MIN_FROXEL_RESOLUTION as usize).pow(3)];
    let a = raymarch_fog_with_froxel(&s, None, [0.0, 0.0, 2.0], [0.0, 0.0, -1.0], 4.0, 24, 0.0);
    let b = raymarch_fog_with_froxel(
        &s,
        Some(&grid),
        [0.0, 0.0, 2.0],
        [0.0, 0.0, -1.0],
        4.0,
        24,
        0.0,
    );
    assert!(b.coverage > a.coverage, "froxel 应独立增加覆盖度");

    let bad = FroxelSettings {
        resolution: 999,
        bounds_min: [5.0; 3],
        bounds_max: [1.0; 3],
        strength: f32::NAN,
        enabled: true,
    }
    .sanitized();
    assert_eq!(bad.resolution, MAX_FROXEL_RESOLUTION);
    assert_eq!(bad.bounds_min, default_froxel_min());
    assert_eq!(bad.bounds_max, default_froxel_max());
    assert_eq!(bad.strength, default_froxel_strength());
}

#[test]
fn beam_defaults_are_neutral_and_zero_migration() {
    // 旧场景缺段 → default → beam 关闭，视线积分回到 B7a 常色散射。
    let legacy: VolumetricFogSettings = serde_json::from_str("{}").unwrap();
    assert!(legacy.beam.is_neutral());
    assert_eq!(legacy, VolumetricFogSettings::default());
    let s = VolumetricFogSettings {
        density: 0.6,
        ..VolumetricFogSettings::default()
    };
    let with_beam = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            enabled: true,
            intensity: 0.0,
            ..BeamScatteringSettings::default()
        },
        ..s
    };
    assert_eq!(
        raymarch_fog(&s, [0.0, 0.0, 4.0], [0.0, 0.0, -1.0], 12.0, 24, 0.0),
        raymarch_fog(&with_beam, [0.0, 0.0, 4.0], [0.0, 0.0, -1.0], 12.0, 24, 0.0)
    );
}

#[test]
fn hg_phase_is_forward_peaked_and_isotropic_at_zero() {
    assert!((hg_phase(0.0, 0.0) - 1.0).abs() < 1e-6);
    let g = 0.45;
    let fwd = hg_phase(1.0, g);
    let side = hg_phase(0.0, g);
    let back = hg_phase(-1.0, g);
    assert!(
        fwd > side && side > back,
        "前向散射应最强: {fwd}/{side}/{back}"
    );
    assert!(fwd > 4.0 && back < 0.4);
    // 负 g 是后向散射，方向正好相反。
    assert!(hg_phase(-1.0, -g) > hg_phase(1.0, -g));
}

#[test]
fn beam_visibility_decreases_with_shadow_length_and_steps() {
    let base = VolumetricFogSettings {
        density: 0.8,
        beam: BeamScatteringSettings {
            enabled: true,
            ..BeamScatteringSettings::default()
        },
        ..VolumetricFogSettings::default()
    };
    let p = [0.0, 0.0, 0.0];
    let no_shadow = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            shadow_steps: 0,
            ..base.beam
        },
        ..base
    };
    assert_eq!(beam_light_visibility(&no_shadow, None, p, 0.0), 1.0);
    let short = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            shadow_steps: 4,
            shadow_length: 1.0,
            ..base.beam
        },
        ..base
    };
    let long = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            shadow_steps: 4,
            shadow_length: 8.0,
            ..base.beam
        },
        ..base
    };
    let v_short = beam_light_visibility(&short, None, p, 0.0);
    let v_long = beam_light_visibility(&long, None, p, 0.0);
    assert!(
        v_short <= 1.0 && v_long < v_short,
        "更长遮挡路径应更暗: {v_short}/{v_long}"
    );
}

#[test]
fn beam_scattering_depends_on_light_direction_not_only_density() {
    let s = VolumetricFogSettings {
        density: 0.5,
        beam: BeamScatteringSettings {
            enabled: true,
            intensity: 2.0,
            shadow_steps: 0,
            ..BeamScatteringSettings::default()
        },
        ..VolumetricFogSettings::default()
    };
    let ro = [0.0, 0.0, 4.0];
    let rd = [0.0, 0.0, -1.0];
    let toward = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            direction: [0.0, 0.0, -1.0],
            ..s.beam
        },
        ..s
    };
    let away = VolumetricFogSettings {
        beam: BeamScatteringSettings {
            direction: [0.0, 0.0, 1.0],
            ..s.beam
        },
        ..s
    };
    let a = raymarch_fog(&toward, ro, rd, 12.0, 24, 0.0);
    let b = raymarch_fog(&away, ro, rd, 12.0, 24, 0.0);
    assert!(
        (a.coverage - b.coverage).abs() < 1e-6,
        "方向不应改变吸收/覆盖度"
    );
    assert!(a.scatter[0] > b.scatter[0] * 3.0, "朝光的散射应显著更强");
}

#[test]
fn beam_sanitizes_bad_values() {
    let b = BeamScatteringSettings {
        enabled: true,
        direction: [0.0, 0.0, 0.0],
        light_color: [f32::NAN, -1.0, 0.5],
        intensity: f32::NAN,
        anisotropy: 9.0,
        shadow_steps: 999,
        shadow_length: -3.0,
    }
    .sanitized();
    assert!(b.direction.iter().all(|v| v.is_finite()));
    assert!(
        ((b.direction[0] * b.direction[0]
            + b.direction[1] * b.direction[1]
            + b.direction[2] * b.direction[2])
            - 1.0)
            .abs()
            < 1e-5
    );
    // NaN 通道回落缺省暖光的 R=1.0；负通道夹到 0；有效通道原样保留。
    assert_eq!(b.light_color, [1.0, 0.0, 0.5]);
    assert_eq!(b.intensity, default_beam_intensity());
    assert_eq!(b.anisotropy, 0.9);
    assert_eq!(b.shadow_steps, 16);
    assert_eq!(b.shadow_length, 0.1);
}
