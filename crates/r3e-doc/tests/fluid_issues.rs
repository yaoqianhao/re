//! Phase 6：介质体积（fluids[]）校验反例测试。
//!
//! 口径同 `validate.rs`：从合法体积出发只破坏一个约束，断言指定 code 的 `Error`
//! 必须出现；另加一条正向对照，确认缺省体积不误报。

use r3e_core::{FluidKind, FluidSimMode, FluidSimulation, FluidVolume, FogVolumeShape, Scene};
use r3e_doc::Severity;

fn scene_with(fluid: FluidVolume) -> Scene {
    let mut scene = Scene::new();
    scene.fluids.push(fluid);
    scene
}

fn clean_volume() -> FluidVolume {
    FluidVolume {
        name: "pool".to_string(),
        kind: FluidKind::Water,
        shape: FogVolumeShape::Box,
        center: [0.0, 1.0, 0.0],
        extents: [4.0, 1.0, 3.0],
        feather: 0.25,
        density: 1.0,
        drag: 0.8,
        buoyancy: 1.5,
        viscosity: 0.2,
        simulation: FluidSimulation {
            mode: FluidSimMode::Grid,
            resolution: 32,
            damping: 0.08,
            gravity: 9.81,
            wind_stress: 0.06,
        },
        ..FluidVolume::default()
    }
}

fn assert_error(scene: &Scene, code: &str) {
    let found: Vec<&str> = r3e_doc::validate(scene)
        .into_iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.code)
        .collect();
    assert!(found.contains(&code), "期望 {code}，实得 {found:?}");
}

#[test]
fn clean_fluid_has_no_issues() {
    let scene = scene_with(clean_volume());
    let issues = r3e_doc::validate(&scene);
    assert!(issues.is_empty(), "合法体积不应报任何问题：{issues:?}");
}

#[test]
fn degenerate_fluid_extents_is_error() {
    let mut v = clean_volume();
    v.extents = [4.0, 0.0, 3.0];
    assert_error(&scene_with(v), "fluid.shape.invalid");
}

#[test]
fn non_finite_fluid_velocity_is_error() {
    let mut v = clean_volume();
    v.velocity = [f32::NAN, 0.0, 0.0];
    assert_error(&scene_with(v), "fluid.volume.non_finite");
}

#[test]
fn negative_fluid_coefficient_is_error() {
    let mut v = clean_volume();
    v.drag = -0.5;
    assert_error(&scene_with(v), "fluid.volume.out_of_range");
}

#[test]
fn fluid_feather_above_one_is_error() {
    let mut v = clean_volume();
    v.feather = 1.5;
    assert_error(&scene_with(v), "fluid.volume.out_of_range");
}

#[test]
fn fluid_simulation_out_of_range_is_error() {
    let mut v = clean_volume();
    v.simulation.resolution = 4;
    assert_error(&scene_with(v), "fluid.simulation.invalid");

    let mut w = clean_volume();
    w.simulation.wind_stress = 99.0;
    assert_error(&scene_with(w), "fluid.simulation.invalid");
}

#[test]
fn fluid_invalid_channel_name_is_error() {
    let mut v = clean_volume();
    v.channels = vec!["bad name".to_string()];
    assert_error(&scene_with(v), "fluid.channels.invalid");
}

#[test]
fn fluid_category_is_fluid() {
    assert_eq!(
        r3e_doc::Category::from_code("fluid.shape.invalid"),
        r3e_doc::Category::Fluid
    );
}
