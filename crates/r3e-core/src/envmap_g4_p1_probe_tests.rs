use super::*;

#[test]
fn g4_p1_weight_smoothstep_and_bounds() {
    assert_eq!(probe_weight(0.0, 1.0), 1.0, "中心权重满");
    assert_eq!(probe_weight(1.0, 1.0), 0.0, "边界权重 0");
    assert_eq!(probe_weight(1.5, 1.0), 0.0, "范围外权重 0");
    assert_eq!(probe_weight(f32::NAN, 1.0), 0.0, "NaN 权重 0");
    let mid = probe_weight(0.5, 1.0);
    assert!((mid - 0.5).abs() < 1e-6, "smoothstep 中点应 0.5：{mid}");
    assert_eq!(probe_weight(0.5, 0.4), mid * 0.4, "intensity 线性缩放");
}

#[test]
fn g4_p1_roughness_factor_and_blend() {
    assert_eq!(roughness_probe_factor(0.0), 1.0, "镜面不降权");
    assert_eq!(roughness_probe_factor(1.0), 0.5, "粗糙降权一半");
    let probes = vec![
        SceneProbe {
            position: [0.0, 0.0, 0.0],
            radius: 2.0,
            intensity: 1.0,
            ..Default::default()
        },
        SceneProbe {
            position: [10.0, 0.0, 0.0],
            radius: 2.0,
            ..Default::default()
        },
    ];
    let w = probe_blend_weights([0.0, 0.0, 0.0], &probes, 0.0);
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].0, 1.0, "位于探针中心：满权重");
    assert_eq!(w[1].0, 0.0, "远处探针：零权重");
    let w_rough = probe_blend_weights([0.0, 0.0, 0.0], &probes, 1.0);
    assert!((w_rough[0].0 - 0.5).abs() < 1e-6, "粗糙时权重减半");
}

#[test]
fn g4_p1_probe_sanitizes_and_json_roundtrip() {
    let p = SceneProbe {
        name: "  zone  ".to_string(),
        position: [f32::NAN, 1.0, 2.0],
        radius: -3.0,
        intensity: -1.0,
        lod_bias: 99.0,
        ..Default::default()
    }
    .sanitized();
    assert_eq!(p.name, "zone");
    assert_eq!(p.position[0], 0.0);
    assert!(p.radius > 0.0);
    assert_eq!(p.intensity, 0.0);
    assert_eq!(p.lod_bias, 4.0);

    let json = serde_json::to_string(&p).unwrap();
    let back: SceneProbe = serde_json::from_str(&json).unwrap();
    assert_eq!(back, p);
}
