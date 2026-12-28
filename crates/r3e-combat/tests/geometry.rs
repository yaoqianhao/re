use glam::{Mat4, Vec3};
use r3e_combat::shape::{
    closest_point_on_segment, rotation_yxz, segment_segment_distance, volume_world_matrix,
};
use r3e_combat::{CombatShape, WorldShape};

fn sphere(c: Vec3, r: f32) -> WorldShape {
    WorldShape::Sphere {
        center: c,
        radius: r,
    }
}

fn capsule(a: Vec3, b: Vec3, r: f32) -> WorldShape {
    WorldShape::Capsule { a, b, radius: r }
}

fn box_shape(center: Vec3, half: Vec3) -> WorldShape {
    WorldShape::Box {
        center,
        axes: [Vec3::X, Vec3::Y, Vec3::Z],
        half_extents: half,
    }
}

#[test]
fn rotation_convention_and_local_transform() {
    // +Z 为 0°，绕 Y 旋转 90° 把 +Z 转到 +X。
    let q = rotation_yxz([90.0, 0.0, 0.0]);
    let v = q * Vec3::Z;
    assert!((v - Vec3::X).length() < 1e-5, "got {v:?}");
    // 根矩阵 + offset：局部 [0,0,1] 平移
    let base = Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0));
    let w = CombatShape::Sphere { radius: 0.5 }.to_world(base, [0.0, 1.0, 1.0], [0.0, 0.0, 0.0]);
    match w {
        WorldShape::Sphere { center, radius } => {
            assert!((center - Vec3::new(2.0, 1.0, 1.0)).length() < 1e-5);
            assert_eq!(radius, 0.5);
        }
        _ => panic!("期望球"),
    }
    // 盒旋转 90° 后 AABB 轴互换
    let m = volume_world_matrix(Mat4::IDENTITY, [0.0, 1.0, 0.0], [90.0, 0.0, 0.0]);
    let b = CombatShape::Box {
        half_extents: Vec3::new(2.0, 1.0, 0.5),
    }
    .to_world(m, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
    let aabb = b.aabb();
    let ext = aabb.half_extents();
    assert!((ext.x - 0.5).abs() < 1e-4, "ext={ext:?}");
    assert!((ext.y - 1.0).abs() < 1e-4);
    assert!((ext.z - 2.0).abs() < 1e-4);
}

#[test]
fn sphere_capsule_and_box_overlaps() {
    // 球-球
    assert!(sphere(Vec3::ZERO, 1.0)
        .overlap(&sphere(Vec3::new(1.5, 0.0, 0.0), 1.0))
        .is_some());
    assert!(sphere(Vec3::ZERO, 1.0)
        .overlap(&sphere(Vec3::new(2.5, 0.0, 0.0), 1.0))
        .is_none());
    let depth = sphere(Vec3::ZERO, 1.0)
        .overlap(&sphere(Vec3::new(1.0, 0.0, 0.0), 1.0))
        .unwrap();
    assert!((depth - 1.0).abs() < 1e-5);
    // 球-胶囊
    let cap = capsule(Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), 0.25);
    assert!(sphere(Vec3::new(0.0, 0.5, 0.0), 0.3)
        .overlap(&cap)
        .is_some());
    assert!(sphere(Vec3::new(0.0, 0.7, 0.0), 0.3)
        .overlap(&cap)
        .is_none());
    // 胶囊-胶囊（半径和 0.5：相距 0.4 相交、0.8 分离）
    let c2 = capsule(Vec3::new(-1.0, 0.4, 0.0), Vec3::new(1.0, 0.4, 0.0), 0.25);
    assert!(cap.overlap(&c2).is_some());
    let c3 = capsule(Vec3::new(-1.0, 0.8, 0.0), Vec3::new(1.0, 0.8, 0.0), 0.25);
    assert!(cap.overlap(&c3).is_none());
    // 盒-球
    let bx = box_shape(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
    assert!(sphere(Vec3::new(1.4, 0.0, 0.0), 0.5).overlap(&bx).is_some());
    assert!(sphere(Vec3::new(1.6, 0.0, 0.0), 0.5).overlap(&bx).is_none());
    // 盒-盒
    let b2 = box_shape(Vec3::new(1.5, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
    assert!(bx.overlap(&b2).is_some());
    let b3 = box_shape(Vec3::new(2.5, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
    assert!(bx.overlap(&b3).is_none());
    // 盒-胶囊
    assert!(cap.overlap(&bx).is_some());
    let far = capsule(Vec3::new(2.0, 2.0, 0.0), Vec3::new(3.0, 2.0, 0.0), 0.25);
    assert!(far.overlap(&bx).is_none());
}

#[test]
fn swept_volume_is_conservative() {
    let prev = sphere(Vec3::new(0.0, 0.0, 0.0), 0.2);
    let curr = sphere(Vec3::new(5.0, 0.0, 0.0), 0.2);
    let swept = WorldShape::swept(&prev, &curr);
    let mid = sphere(Vec3::new(2.5, 0.0, 0.0), 0.25);
    // 静态当前帧不相交，但扫掠体覆盖路径中点
    assert!(curr.overlap(&mid).is_none());
    assert!(swept.overlap(&mid).is_some());
    // 扫掠体包含两帧本身体积
    assert!(swept.overlap(&prev).is_some());
    assert!(swept.overlap(&curr).is_some());
    let _ = prev.aabb();
    assert!(prev.aabb().intersects(&prev.aabb()));
}

#[test]
fn segment_helpers_and_closest_points() {
    let cp = closest_point_on_segment(Vec3::new(0.5, 1.0, 0.0), Vec3::ZERO, Vec3::X);
    assert!((cp - Vec3::new(0.5, 0.0, 0.0)).length() < 1e-6);
    let d = segment_segment_distance(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 1.0, 0.0),
    );
    assert!((d - 1.0).abs() < 1e-5);
    // 表面最近点朝指定方向
    let s = sphere(Vec3::ZERO, 1.0);
    let p = s.surface_point_towards(Vec3::new(3.0, 0.0, 0.0));
    assert!((p - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-5);
}
