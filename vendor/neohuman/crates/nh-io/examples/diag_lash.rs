//! 临时诊断：检查 mote3_lash.glb 载入后 lash section 的索引范围与顶点数是否对齐。

use nh_io::glb::GlbFile;
use nh_io::import::{import_glb, ImportOptions};

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "dev/_logs/p2_lash/mote3_lash.glb".to_string());
    let file = GlbFile::from_path(&path).expect("读资产失败");
    let asset = import_glb(&file, ImportOptions::default()).expect("导入失败");
    let lod = asset.mesh.lod0();
    println!(
        "顶点 {} sections {}",
        lod.vertices.len(),
        lod.sections.len()
    );
    for (i, sec) in lod.sections.iter().enumerate() {
        let min = sec.indices.iter().copied().min().unwrap_or(0);
        let max = sec.indices.iter().copied().max().unwrap_or(0);
        println!(
            "  #{i} mat={} tris={} idx=[{min},{max}]",
            sec.material,
            sec.indices.len() / 3
        );
    }
    let last = lod.sections.last().unwrap();
    let start = last.indices.iter().copied().min().unwrap_or(0) as usize;
    println!("末段索引起点 {start} / 顶点总数 {}", lod.vertices.len());
    let uvs: Vec<_> = (start..(start + 4).min(lod.vertices.len()))
        .map(|i| (i, lod.vertices[i].uv))
        .collect();
    println!("末段顶点 uv 采样: {uvs:?}");
    let nans = lod
        .vertices
        .iter()
        .skip(start)
        .filter(|v| !v.position.is_finite())
        .count();
    println!("末段顶点 position 非有限个数: {nans}");
}
