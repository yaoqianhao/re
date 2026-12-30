//! 临时诊断：打印睫毛规划的基向量与弧线采样朝向（用完即删）。
use nh_io::glb::GlbFile;
use nh_io::lash_apply::{plan_lashes, LashOptions};

fn main() {
    let f = GlbFile::from_path("assets/default_male_mote3_facefix.glb").expect("读资产失败");
    let p = plan_lashes(&f, &LashOptions::default()).expect("规划失败");
    let b = &p.basis;
    println!(
        "front=({:.3},{:.3},{:.3}) up=({:.3},{:.3},{:.3}) right=({:.3},{:.3},{:.3})",
        b.front.x, b.front.y, b.front.z, b.up.x, b.up.y, b.up.z, b.right.x, b.right.y, b.right.z
    );
    for e in &p.eyes {
        let n = e.arc.samples.len();
        println!(
            "{}: {} samples bone={:?}",
            e.anchor.side.as_str(),
            n,
            e.bone
        );
        for (i, s) in e.arc.samples.iter().enumerate() {
            if i % 4 != 0 && i + 1 != n {
                continue;
            }
            println!(
                "  [{i:2}] p=({:.3},{:.3},{:.3}) n=({:.2},{:.2},{:.2}) t=({:.2},{:.2},{:.2})",
                s.position.x,
                s.position.y,
                s.position.z,
                s.normal.x,
                s.normal.y,
                s.normal.z,
                s.tangent.x,
                s.tangent.y,
                s.tangent.z
            );
        }
    }
}
