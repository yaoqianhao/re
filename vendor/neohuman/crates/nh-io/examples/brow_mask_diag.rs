//! 临时诊断：眉区在哪张脸皮图上、距离与法向对齐的分布。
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
    let points: Vec<(Vec3, Vec3)> = build
        .geometry
        .vertices
        .iter()
        .map(|v| (v.position, v.normal.normalize_or_zero()))
        .collect();
    println!("眉顶点 {} 个", points.len());
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for (p, _) in &points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    println!("眉点云 bbox {lo:?} .. {hi:?}");

    for mesh in 0..file.len("meshes") {
        let name = file.json["meshes"][mesh]["name"].as_str().unwrap_or("?");
        let prims = file.json["meshes"][mesh]["primitives"]
            .as_array()
            .map_or(0, |p| p.len());
        for prim in 0..prims {
            let attrs = &file.json["meshes"][mesh]["primitives"][prim]["attributes"];
            let has = |k: &str| attrs.get(k).is_some();
            let mat = file.json["meshes"][mesh]["primitives"][prim]["material"]
                .as_u64()
                .unwrap_or(999);
            let tex = file.json["materials"]
                .get(mat as usize)
                .and_then(|m| m.get("pbrMetallicRoughness"))
                .and_then(|p| p.get("baseColorTexture"))
                .and_then(|b| b.get("index"))
                .and_then(|v| v.as_u64());
            if !(has("POSITION") && has("TEXCOORD_0") && has("NORMAL")) || tex.is_none() {
                continue;
            }
            let pos_acc = attrs["POSITION"].as_u64().unwrap() as usize;
            let (_, pos) = file.accessor_f32(pos_acc).expect("pos");
            let positions: Vec<Vec3> = pos
                .chunks_exact(3)
                .map(|c| Vec3::new(c[0], c[1], c[2]))
                .collect();
            // 顶点到眉点云的最近距离（顶点级，够诊断）
            let mut best = f32::INFINITY;
            let mut best_pair = (Vec3::ZERO, Vec3::ZERO);
            for p in &positions {
                for (bp, _) in &points {
                    let d = p.distance(*bp);
                    if d < best {
                        best = d;
                        best_pair = (*p, *bp);
                    }
                }
            }
            println!(
                "mesh{mesh}({name}) prim{prim} 顶点{} 材质{mat} tex{tex:?} 最近顶点距离 {:.2} mm @ {:?} vs {:?}",
                positions.len(),
                best * 1000.0,
                best_pair.0,
                best_pair.1
            );
        }
    }

    // 选中面片的法向 vs 眉点法向对齐情况
    println!("--- 眉点法向示例 ---");
    for (i, (p, n)) in points.iter().enumerate() {
        if i % 40 == 0 {
            println!("  p={p:?} n={n:?}");
        }
    }
}
