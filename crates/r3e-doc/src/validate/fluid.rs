//! 环境介质体积（`fluids[]`）自洽校验（Phase 6）。
//!
//! 口径与材质 / 地形族一致：写入层（`FluidVolume::sanitized`）负责收敛，校验层只报告
//! 「这份场景文件不干净」，不改值、不短路：
//!
//! - `fluid.shape.invalid`：非中性体积的 `center` 非有限，或 `extents` 非有限 / 非正；
//! - `fluid.volume.non_finite`：`velocity` / `feather` / `density` / `drag` / `buoyancy` /
//!   `viscosity` 出现非有限值；
//! - `fluid.volume.out_of_range`：`feather` 越出 0..=1，或密度 / 阻力 / 浮力 / 粘性为负；
//! - `fluid.simulation.invalid`：`resolution` / `damping` / `gravity` / `windStress` 越界
//!   或非有限（与 `FluidSimulation::sanitized` 的区间一致）；
//! - `fluid.channels.invalid`：频道名非法或数量超限（C20 口径）。

use r3e_core::channel::{is_valid_channel_name, ALL_CHANNEL_NAME, MAX_CHANNELS};
use r3e_core::{FluidVolume, Scene};

use super::Issue;

fn label(v: &FluidVolume, i: usize) -> String {
    if v.name.is_empty() {
        format!("fluids[{i}]")
    } else {
        v.name.clone()
    }
}

pub(crate) fn check(scene: &Scene, out: &mut Vec<Issue>) {
    for (i, v) in scene.fluids.iter().enumerate() {
        let name = label(v, i);
        check_shape(v, i, &name, out);
        check_volume_scalars(v, i, &name, out);
        check_simulation(v, i, &name, out);
        check_channels(v, i, &name, out);
    }
}

fn check_shape(v: &FluidVolume, i: usize, name: &str, out: &mut Vec<Issue>) {
    if v.is_neutral() {
        return;
    }
    let center_bad = v.center.iter().any(|c| !c.is_finite());
    let extents_bad = v.extents.iter().any(|e| !e.is_finite() || *e <= 0.0);
    if !center_bad && !extents_bad {
        return;
    }
    let field = if extents_bad { "extents" } else { "center" };
    let mut issue = Issue::error(
        "fluid.shape.invalid",
        format!("fluids[{i}].{field}"),
        format!(
            "介质「{name}」的 center / extents 必须有限且 extents 三轴均大于 0（当前 center={:?} extents={:?}）",
            v.center, v.extents
        ),
    )
    .with_target(name.to_string())
    .with_hint("Box 的 extents 为三轴半尺寸、Sphere 只读 x 半径，均须为正有限值");
    if !center_bad {
        issue = issue.at(v.center);
    }
    out.push(issue);
}

fn check_volume_scalars(v: &FluidVolume, i: usize, name: &str, out: &mut Vec<Issue>) {
    for (axis, c) in v.velocity.iter().enumerate() {
        if !c.is_finite() {
            out.push(
                Issue::error(
                    "fluid.volume.non_finite",
                    format!("fluids[{i}].velocity[{axis}]"),
                    format!("介质「{name}」流速第 {axis} 轴非有限：{c}"),
                )
                .with_target(name.to_string()),
            );
        }
    }
    let bounded = [
        ("feather", v.feather, 0.0_f32, 1.0_f32),
        ("density", v.density, 0.0, f32::INFINITY),
        ("drag", v.drag, 0.0, f32::INFINITY),
        ("buoyancy", v.buoyancy, 0.0, f32::INFINITY),
        ("viscosity", v.viscosity, 0.0, f32::INFINITY),
    ];
    for (key, value, min, max) in bounded {
        let path = format!("fluids[{i}].{key}");
        if !value.is_finite() {
            out.push(
                Issue::error(
                    "fluid.volume.non_finite",
                    path,
                    format!("介质「{name}」{key} 非有限：{value}"),
                )
                .with_target(name.to_string()),
            );
            continue;
        }
        if value < min || value > max {
            let range = if max.is_finite() {
                format!("{min}..={max}")
            } else {
                format!(">= {min}")
            };
            let mut issue = Issue::error(
                "fluid.volume.out_of_range",
                path,
                format!("介质「{name}」{key} = {value} 越界（应在 {range}）"),
            )
            .with_target(name.to_string());
            if v.center.iter().all(|c| c.is_finite()) {
                issue = issue.at(v.center);
            }
            out.push(issue);
        }
    }
}

fn check_simulation(v: &FluidVolume, i: usize, name: &str, out: &mut Vec<Issue>) {
    let sim = &v.simulation;
    if !(8..=128).contains(&sim.resolution) {
        out.push(
            Issue::error(
                "fluid.simulation.invalid",
                format!("fluids[{i}].simulation.resolution"),
                format!(
                    "介质「{name}」simulation.resolution = {} 越界（应在 8..=128）",
                    sim.resolution
                ),
            )
            .with_target(name.to_string()),
        );
    }
    for (field, value, min, max) in [
        ("damping", sim.damping, 0.0_f32, 0.5_f32),
        ("gravity", sim.gravity, 0.0, 50.0),
        ("windStress", sim.wind_stress, 0.0, 8.0),
    ] {
        if !value.is_finite() || !(min..=max).contains(&value) {
            out.push(
                Issue::error(
                    "fluid.simulation.invalid",
                    format!("fluids[{i}].simulation.{field}"),
                    format!(
                        "介质「{name}」simulation.{field} = {value} 越界（应在 {min}..={max} 且有限）"
                    ),
                )
                .with_target(name.to_string()),
            );
        }
    }
}

fn check_channels(v: &FluidVolume, i: usize, name: &str, out: &mut Vec<Issue>) {
    let mut bad = v.channels.len() > MAX_CHANNELS;
    if !bad {
        for raw in &v.channels {
            if raw == ALL_CHANNEL_NAME {
                continue;
            }
            if raw.trim() != raw || !is_valid_channel_name(raw) {
                bad = true;
                break;
            }
        }
    }
    if bad {
        out.push(
            Issue::error(
                "fluid.channels.invalid",
                format!("fluids[{i}].channels"),
                format!(
                    "介质「{name}」channels 非法（频道名不得为空 / 含空白 / 超长，数量不超过 {MAX_CHANNELS}，或整体使用 \"*\"）"
                ),
            )
            .with_target(name.to_string())
            .with_hint("频道名与节点同口径：小写标识、无空白，全频道共享用 [\"*\"]"),
        );
    }
}
