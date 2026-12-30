//! M5.2 服装同源形态键的**真实几何**验收：变形后衣服仍在身体外面。
//!
//! 单元测试只证明「delta 同源」，这里证明「同源之后不穿模」：
//! 1. 身体与衣服各烘一套键；
//! 2. 用同一组体型权重把两者都变形；
//! 3. 用 `nh_mesh::SurfaceIndex`（BVH + 有符号距离）逐顶点量间隙；
//! 4. 断言最小有符号距离 >= 0（带外扩层时应 >= offset 的一半）。
//!
//! 这条链路一旦断了，M5.4 的「全参数无穿模」回归套件就无从谈起，所以放集成测试而不是
//! 单元测试：它依赖 nh-mesh 的公开几何查询，属于跨 crate 契约。

use glam::Vec3;
use nh_body::{
    bake_body_shape_keys_on, bake_garment_shape_keys, BodyCatalog, BodyFieldOptions, BodyFrame,
    GarmentFieldOptions,
};
use nh_mesh::{MeshLod, MeshSection, SurfaceIndex, Vertex};

/// 闭合圆柱：多圈侧面 + 上下封盖，法线朝外、绕序朝外（符号距离才有内外之分）。
fn closed_cylinder(
    radius: f32,
    y0: f32,
    y1: f32,
    segments: usize,
    levels: usize,
    cap: bool,
) -> MeshLod {
    assert!(levels >= 2);
    let mut mesh = MeshLod::new();
    let mut idx: Vec<u32> = Vec::new();
    let ys: Vec<f32> = (0..levels)
        .map(|k| y0 + (y1 - y0) * (k as f32) / ((levels - 1) as f32))
        .collect();

    for y in &ys {
        for i in 0..segments {
            let a = std::f32::consts::TAU * (i as f32) / (segments as f32);
            let dir = Vec3::new(a.cos(), 0.0, a.sin());
            mesh.vertices.push(Vertex {
                position: Vec3::new(dir.x * radius, *y, dir.z * radius),
                normal: dir,
                ..Default::default()
            });
        }
    }
    let s = segments as u32;
    for r in 0..(levels as u32 - 1) {
        let (b0, b1) = (r * s, (r + 1) * s);
        for i in 0..s {
            let j = (i + 1) % s;
            idx.extend_from_slice(&[b0 + i, b1 + i, b1 + j, b0 + i, b1 + j, b0 + j]);
        }
    }

    // 底盖朝 -Y：逆序；顶盖朝 +Y：正序。
    // 衣服是单层开放壳，不能封盖——封盖中心点会落进身体内部，那是构造伪影不是穿模。
    for (k, y) in if cap {
        vec![(0usize, y0), (1usize, y1)]
    } else {
        Vec::new()
    } {
        let center = mesh.vertices.len() as u32;
        let normal = if k == 0 { -Vec3::Y } else { Vec3::Y };
        mesh.vertices.push(Vertex {
            position: Vec3::new(0.0, y, 0.0),
            normal,
            ..Default::default()
        });
        let base = if k == 0 { 0 } else { (levels as u32 - 1) * s };
        for i in 0..s {
            let n = base + i;
            let m = base + (i + 1) % s;
            if k == 0 {
                idx.extend_from_slice(&[center, n, m]);
            } else {
                idx.extend_from_slice(&[center, m, n]);
            }
        }
    }
    mesh.sections.push(MeshSection {
        material: 0,
        indices: idx,
        bone_map: Vec::new(),
    });
    mesh
}

fn positions(mesh: &MeshLod) -> Vec<Vec3> {
    mesh.vertices.iter().map(|v| v.position).collect()
}

/// 按名把权重叠加到顶点上。
fn deform(mesh: &MeshLod, weights: &[(String, f32)]) -> MeshLod {
    let mut out = mesh.clone();
    for (name, w) in weights {
        if let Some(t) = out.morph_targets.iter().find(|t| &t.name == name) {
            t.apply(*w, &mut out.vertices);
        }
    }
    out
}

fn frame() -> BodyFrame {
    BodyFrame {
        origin: Vec3::new(0.0, 0.95, 0.0),
        foot_y: 0.0,
        height: 1.80,
        half_width: 0.25,
    }
}

/// 极值体型：围度类全拉满 + 体脂 / 腹部 / 胯宽，是最容易穿模的组合。
fn extreme_weights() -> Vec<(String, f32)> {
    vec![
        ("nh_body_chest_girth".to_string(), 1.0),
        ("nh_body_waist_girth".to_string(), 1.0),
        ("nh_body_body_fat".to_string(), 1.0),
        ("nh_body_abdomen".to_string(), 1.0),
        ("nh_body_hip_width".to_string(), 1.0),
    ]
}

#[test]
fn garment_follows_body_and_keeps_gap_under_extreme_body_shape() {
    let cat = BodyCatalog::default_human();
    let opts = BodyFieldOptions::default();
    let frame = frame();

    // 身体：闭合圆柱；衣服：同轴、半径 +2mm、略短
    let body = closed_cylinder(0.160, 0.40, 1.70, 24, 12, true);
    let garment = closed_cylinder(0.162, 0.42, 1.68, 24, 12, false);

    // 1. 身体键
    let body_bake = bake_body_shape_keys_on(&body, frame, &cat, &opts);
    assert!(
        body_bake.targets.len() >= 10,
        "身体键只有 {} 个，测试前提不成立",
        body_bake.targets.len()
    );
    let mut body_mesh = body.clone();
    body_mesh.morph_targets = body_bake.targets.clone();

    // 2. 服装键（同 frame → 同源）
    let g_bake = bake_garment_shape_keys(&garment, frame, &cat, &GarmentFieldOptions::default());
    let mut garment_mesh = garment.clone();
    garment_mesh.morph_targets = g_bake.targets.clone();
    if let Some(offset) = &g_bake.offset {
        garment_mesh.morph_targets.push(offset.clone());
    }

    // 3. 同一组体型权重同时驱动身体与衣服（名字匹配，见 GarmentBake::weights_for）
    let weights = extreme_weights();
    let body_def = deform(&body_mesh, &weights);
    let garment_def = deform(&garment_mesh, &g_bake.weights_for(&weights));

    // 4. 量间隙
    let index = SurfaceIndex::build(&positions(&body_def), &body_def.sections[0].indices)
        .expect("BVH 构建失败");
    assert!(index.is_watertight(), "身体网格不闭合，符号距离不可信");
    let report = index.measure(&positions(&garment_def), 0.0, 8);

    assert!(
        report.min_signed >= 0.0,
        "极值体型下衣服穿进身体：min={:.6}m，最差点 {:?}，穿入点数 {}",
        report.min_signed,
        report.min_at,
        report.inside_count
    );
    assert!(
        report.min_signed >= 0.0005,
        "间隙 {:.6}m 小于 0.5mm，浮点与中间帧会吃掉余量",
        report.min_signed
    );
}

#[test]
fn offset_layer_lifts_garment_off_the_skin() {
    let cat = BodyCatalog::default_human();
    let opts = BodyFieldOptions::default();
    let frame = frame();

    let body = closed_cylinder(0.160, 0.40, 1.70, 24, 12, true);
    // 衣服与身体**同半径**：没有外扩层就会贴面，正好用来证明 offset 键在起作用
    let garment = closed_cylinder(0.160, 0.42, 1.68, 24, 12, false);

    let body_bake = bake_body_shape_keys_on(&body, frame, &cat, &opts);
    let mut body_mesh = body.clone();
    body_mesh.morph_targets = body_bake.targets.clone();

    let g_bake = bake_garment_shape_keys(&garment, frame, &cat, &GarmentFieldOptions::default());
    let offset = g_bake.offset.clone().expect("外扩键缺失");

    // 只施加外扩键：最小间隙应当约等于 offset
    let mut lifted = garment.clone();
    offset.apply(1.0, &mut lifted.vertices);

    let index = SurfaceIndex::build(&positions(&body_mesh), &body_mesh.sections[0].indices)
        .expect("BVH 构建失败");
    let report = index.measure(&positions(&lifted), 0.0, 8);
    assert!(
        report.min_signed >= 0.0015,
        "外扩 2mm 后最小间隙只有 {:.6}m（最差点 {:?}），外扩键没生效",
        report.min_signed,
        report.min_at
    );
}
