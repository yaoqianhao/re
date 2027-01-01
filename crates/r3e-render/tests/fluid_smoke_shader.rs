//! B13 3D Navier–Stokes 流体烟雾的跨端契约：naga 语义校验 + 公式同源锚点。
//! 不开窗口、不建 GPU。公式权威实现在 `r3e_core::fluid_smoke`，
//! `fluid_smoke.wgsl` 逐字搬运，本测试锁住关键常量与循环结构。

use r3e_core::{
    fluid_cell_index, fluid_curl, fluid_divergence, fluid_pressure_jacobi, fluid_sample_scalar,
    fluid_subtract_gradient, fluid_vorticity_force, FluidSmokeSettings, FluidSourceMode,
    DEFAULT_FLUID_RESOLUTION, MAX_FLUID_PRESSURE_ITERATIONS, MAX_FLUID_RESOLUTION,
    MIN_FLUID_RESOLUTION,
};

const WGSL: &str = include_str!("../src/fluid_smoke.wgsl");

#[test]
fn wgsl_has_all_pipeline_entry_points() {
    for token in [
        "fn inject",
        "fn advect_velocity",
        "fn divergence",
        "fn clear_pressure",
        "fn pressure_jacobi",
        "fn subtract_gradient",
        "fn curl",
        "fn vorticity",
        "fn advect_density",
        "var<storage, read_write> field",
        "var<storage, read> froxel",
        "var<storage, read> coupling",
        "params.couple.w > 0.5",
        "sample_scalar(den_src(), back)",
        "sample_velocity(src, back)",
        "(sum - div) / 6.0",
        "params.forces.y * cross(n, w)",
    ] {
        assert!(WGSL.contains(token), "fluid_smoke.wgsl 缺少标记: {token}");
    }
}

#[test]
fn constants_match_core() {
    assert_eq!(MIN_FLUID_RESOLUTION, 8);
    assert_eq!(MAX_FLUID_RESOLUTION, 40);
    assert_eq!(DEFAULT_FLUID_RESOLUTION, 24);
    assert_eq!(MAX_FLUID_PRESSURE_ITERATIONS, 24);
    // WGSL 的格索引与核函数同源
    assert!(WGSL.contains("(cell.z * d + cell.y) * d + cell.x"));
}

#[test]
fn wgsl_parses_and_validates() {
    let module = match naga::front::wgsl::parse_str(WGSL) {
        Ok(m) => m,
        Err(e) => panic!("fluid_smoke.wgsl 解析失败:\n{}", e.emit_to_string(WGSL)),
    };
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    if let Err(e) = validator.validate(&module) {
        panic!("fluid_smoke.wgsl 语义校验失败: {e:?}");
    }
}

#[test]
fn cpu_solver_formula_anchors_are_stable() {
    let s = FluidSmokeSettings::default();
    assert!(!s.enabled);
    assert_eq!(s.source_mode, FluidSourceMode::Programmatic);
    assert_eq!(fluid_cell_index([1, 2, 3], 8), (3 * 8 + 2) * 8 + 1);

    // 线性场三线性采样精确
    let dim = 4u32;
    let mut grid = vec![0.0f32; (dim * dim * dim) as usize];
    for z in 0..dim {
        for y in 0..dim {
            for x in 0..dim {
                grid[fluid_cell_index([x, y, z], dim) as usize] = x as f32;
            }
        }
    }
    assert!((fluid_sample_scalar(&grid, dim, [1.5, 1.0, 2.0]) - 1.5).abs() < 1e-5);

    // 散度 / 压力 / 梯度 / 旋度在常值场上都有有限值
    let cells = (dim * dim * dim) as usize;
    let vel = vec![[0.5f32, 0.0, 0.0]; cells];
    let div = fluid_divergence(&vel, dim, [1, 1, 1]);
    assert!(div.is_finite());
    let p = vec![0.25f32; cells];
    assert!((fluid_pressure_jacobi(&p, &vec![0.0f32; cells], dim, [1, 1, 1]) - 0.25).abs() < 1e-6);
    let g = fluid_subtract_gradient(&vel, &p, dim, [1, 1, 1]);
    assert!(g.iter().all(|v| v.is_finite()));
    let w = fluid_curl(&vel, dim, [1, 1, 1]);
    assert!(w.iter().all(|v| v.is_finite()));
    let curl_field = vec![[0.0f32, 1.0, 0.0]; cells];
    let f = fluid_vorticity_force(&curl_field, dim, [1, 1, 1], 2.0);
    assert!(f.iter().all(|v| v.is_finite()));
}
