//! A-1: 同一模型两种环境声明。
use std::path::Path;
#[test]
fn environment_test_pair() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../glTF-Sample-Assets/Models/EnvironmentTest");
    if !root.exists() {
        return;
    }
    let load = |v: &str| {
        r3e_asset::import_gltf(&root.join(v).join("EnvironmentTest.gltf"))
            .unwrap()
            .extensions
            .ibl
    };
    assert!(load("glTF").is_none());
    let ibl = load("glTF-IBL").unwrap();
    assert_eq!(ibl.map.mip_levels(), 5);
    for (i, m) in ibl.map.mips().iter().enumerate() {
        assert_eq!(m.face_size(), 256 >> i);
        assert_eq!(m.faces().len(), 6);
    }
    assert!(ibl
        .map
        .base()
        .faces()
        .iter()
        .flat_map(|im| im.pixels())
        .flatten()
        .any(|v| *v > 1.0));
    assert!((ibl.irradiance.coeffs[0].x - 1.883914).abs() < 1e-5);
    assert!(ibl.irradiance.coeffs[8].z < 0.0);
    assert_eq!(ibl.intensity, 1.0);
    assert!((ibl.rotation.y - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
}
