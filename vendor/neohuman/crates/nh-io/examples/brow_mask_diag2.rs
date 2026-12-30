//! 临时诊断：脸皮顶点到眉点云的距离分布与朝外判定。
use glam::Vec3;
use nh_customize::detail::{BrowShape, BrowSpec};
use nh_io::brow_apply;
use nh_io::GlbFile;

fn main() {
    let file = GlbFile::from_path("assets/default_male_mote3_facefix.glb").expect("读");
    let spec = BrowSpec {
        shape: BrowShape::GentleArch,
        thickness: 0.55,
        length: 0.6,
        height: 0.5,
        tilt: 0.45,
        density: 0.5,
        erase_base: 0.7,
        ..BrowSpec::default()
    };
    let options = brow_apply::options_from_spec(&spec);
    let plan = brow_apply::plan_brows(&file, &options).expect("规划");
    let build = plan.build_geometry(&options);
    let points: Vec<Vec3> = build.geometry.vertices.iter().map(|v| v.position).collect();

    // mesh0 / prim2 = 脸皮
    let prim = &file.json["meshes"][0]["primitives"][2];
    let attrs = &prim["attributes"];
    let pos_acc = attrs["POSITION"].as_u64().unwrap() as usize;
    let nrm_acc = attrs["NORMAL"].as_u64().unwrap() as usize;
    let uv_acc = attrs["TEXCOORD_0"].as_u64().unwrap() as usize;
    let (_, pos) = file.accessor_f32(pos_acc).unwrap();
    let (_, nrm) = file.accessor_f32(nrm_acc).unwrap();
    let (_, uv) = file.accessor_f32(uv_acc).unwrap();
    let positions: Vec<Vec3> = pos
        .chunks_exact(3)
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .collect();
    let normals: Vec<Vec3> = nrm
        .chunks_exact(3)
        .map(|c| Vec3::new(c[0], c[1], c[2]))
        .collect();

    let mut hist = std::collections::BTreeMap::new();
    let mut dot_hist = std::collections::BTreeMap::new();
    let mut best_ov = 0;
    for (i, p) in positions.iter().enumerate() {
        let mut best = f32::INFINITY;
        let mut bp = *p;
        for q in &points {
            let d = p.distance_squared(*q);
            if d < best {
                best = d;
                bp = *q;
            }
        }
        let d_mm = best.sqrt() * 1000.0;
        if d_mm < 6.0 {
            let bucket = (d_mm as i32).to_string();
            *hist.entry(bucket).or_insert(0) += 1;
            let dot = normals[i].dot(bp - *p);
            let b = if dot > 0.0 { "out" } else { "in" };
            *dot_hist.entry(b).or_insert(0) += 1;
            if dot <= 0.0 {
                best_ov += 1;
            }
        }
    }
    println!("6mm 内顶点距离直方图: {hist:?}");
    println!("朝外统计: {dot_hist:?}（朝内 {best_ov}）");
    println!("UV 范围示例: {:?}", &uv[..6]);
    // 打印几个最近顶点的法向与向量
    let mut near: Vec<(f32, usize)> = positions
        .iter()
        .enumerate()
        .map(|(i, p)| (p.distance(Vec3::new(-0.052, 1.7886, -0.0767)), i))
        .collect();
    near.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    for (d, i) in near.iter().take(6) {
        let p = positions[*i];
        let mut best = f32::INFINITY;
        let mut bp = p;
        for q in &points {
            let dd = p.distance_squared(*q);
            if dd < best {
                best = dd;
                bp = *q;
            }
        }
        println!(
            "顶点{i} d={:.2}mm pos={p:?} n={:?} brow={:?} dot={:.3}",
            d * 1000.0,
            normals[*i],
            bp,
            normals[*i].dot(bp - p)
        );
    }
}
