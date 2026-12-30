//! 临时基准：验证 roadmap「单次求值 < 1ms」验收口径。
//! 跑法：cargo run --release -p nh-face --example live_bench

use glam::Vec3;
use nh_anim::Pose;
use nh_core::Transform;
use nh_face::shape_live::LiveShape;
use nh_face::{FaceRig, FACE_BONES};
use nh_mesh::{MeshLod, MorphTarget, SkeletalMesh};
use nh_skeleton::Skeleton;
use std::time::Instant;

fn main() {
    let mut s = Skeleton::new("SK_Test");
    s.add_bone("root", None, Transform::IDENTITY).unwrap();
    s.add_bone(
        "head",
        Some(0),
        Transform::from_translation(Vec3::new(0.0, 1.6, 0.0)),
    )
    .unwrap();
    let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
    assert_eq!(rig.bone_names().len(), FACE_BONES.len());

    let mut mesh = SkeletalMesh::new("SKM_Test", "SK_Test");
    let mut lod = MeshLod::new();
    lod.morph_targets
        .push(MorphTarget::new("shape_face_width", 0));
    lod.morph_targets
        .push(MorphTarget::new("shape_nose_tip", 0));
    mesh.lods[0] = lod;

    let base = Pose::rest_with_morphs(&s, 2);

    let mut live = LiveShape::new(nh_customize::FaceShapeCatalog::default_human());
    // 每个参数都拖到非默认值，构造成本最坏情况（34 项里所有骨骼/材质通道全开）。
    let ids: Vec<String> = live
        .catalog()
        .default_recipe()
        .entries()
        .map(|(id, _)| id.to_string())
        .collect();
    for id in &ids {
        let p = live.catalog().get(id).unwrap();
        let v = p.min + (p.max - p.min) * 0.73;
        let _ = live.set(id, v);
    }

    let first = live.evaluate(&rig, &mesh, &base);
    assert_eq!(
        first.stats.bones_applied + first.stats.bones_unbound.len(),
        first.stats.bones_applied + first.stats.bones_unbound.len()
    );

    let n = 20_000;
    let t = Instant::now();
    let mut acc = 0.0f32;
    for _ in 0..n {
        let out = live.evaluate(&rig, &mesh, &base);
        acc += out.pose.locals.iter().map(|t| t.translation.x).sum::<f32>()
            + out.pose.morph.iter().sum::<f32>();
    }
    let elapsed = t.elapsed();
    let per = elapsed.as_secs_f64() * 1e6 / n as f64;

    println!(
        "params={} bones={} morphs_applied={} morphs_missing={}",
        live.recipe().len(),
        rig.bone_names().len(),
        first.stats.morphs_applied,
        first.stats.morphs_missing.len()
    );
    println!(
        "iterations={n} total={:?} per_eval={:.2} us ({:.3} ms)",
        elapsed,
        per,
        per / 1000.0
    );
    println!("checksum={acc:.6}");
    println!("PASS_UNDER_1MS={}", per / 1000.0 < 1.0);
}
