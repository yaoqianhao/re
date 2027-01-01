use super::*;

fn plane_hit(origin: Vec3, dir: Vec3, max_t: f32, point: Vec3, normal: Vec3) -> Option<SurfaceHit> {
    let denom = dir.dot(normal);
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (point - origin).dot(normal) / denom;
    if t > 0.0 && t <= max_t {
        Some(SurfaceHit::new(t, normal))
    } else {
        None
    }
}

#[test]
fn open_space_has_no_occlusion_or_reflection() {
    let r = probe_acoustics(Vec3::ZERO, Vec3::new(0.0, 0.0, -5.0), |_, _, _| None);
    assert_eq!(r.occlusion, 0.0);
    assert_eq!(r.reflection, 0.0);
    assert!(!r.diffracted);
    assert_eq!(r.reflection_lowpass_hz, NEUTRAL_REFLECTION_LOWPASS_HZ);
}

#[test]
fn infinite_wall_fully_occludes() {
    let wall_p = Vec3::new(0.0, 0.0, -3.0);
    let wall_n = Vec3::Z;
    let r = probe_acoustics(Vec3::ZERO, Vec3::new(0.0, 0.0, -6.0), |o, d, m| {
        plane_hit(o, d, m, wall_p, wall_n)
    });
    assert!(r.occlusion >= 0.99, "{}", r.occlusion);
    assert!(!r.diffracted);
}

#[test]
fn finite_wall_allows_edge_diffraction() {
    let wall_p = Vec3::new(0.0, 0.0, -3.0);
    let wall_n = Vec3::Z;
    let r = probe_acoustics(Vec3::ZERO, Vec3::new(0.0, 0.0, -6.0), |o, d, m| {
        let hit = plane_hit(o, d, m, wall_p, wall_n)?;
        let p = o + d * hit.distance;
        if p.x.abs() <= 0.8 {
            Some(hit)
        } else {
            None
        }
    });
    assert!(r.diffracted, "偏转射线越过墙边应形成绕射通路");
    assert!(
        r.occlusion > 0.3 && r.occlusion < 0.95,
        "绕射应部分遮挡而不是全遮挡：{}",
        r.occlusion
    );
}

#[test]
fn side_wall_produces_reflection_energy() {
    // 侧墙 x = 2，法线指向 -X；声源在 -Z 方向，扇形射线打墙后反射路径可见。
    let wall_p = Vec3::new(2.0, 0.0, 0.0);
    let wall_n = Vec3::new(-1.0, 0.0, 0.0);
    let r = probe_acoustics(Vec3::ZERO, Vec3::new(0.0, 0.0, -4.0), |o, d, m| {
        let hit = plane_hit(o, d, m, wall_p, wall_n)?;
        let p = o + d * hit.distance;
        if p.z >= -8.0 && p.z <= 1.0 {
            Some(hit)
        } else {
            None
        }
    });
    assert_eq!(r.occlusion, 0.0, "直达路径无遮挡");
    assert!(r.reflection > 0.05, "侧墙应产生反射能量：{}", r.reflection);
}

#[test]
fn near_wall_fully_occludes() {
    let wall_p = Vec3::new(0.0, 0.0, -1.5);
    let wall_n = Vec3::Z;
    let r = probe_acoustics(Vec3::ZERO, Vec3::new(0.0, 0.0, -2.1), |o, d, m| {
        plane_hit(o, d, m, wall_p, wall_n)
    });
    assert!(r.occlusion >= 0.99);
}

#[test]
fn absorbing_surface_weakens_and_muffles_reflection() {
    let wall_p = Vec3::new(2.0, 0.0, 0.0);
    let wall_n = Vec3::new(-1.0, 0.0, 0.0);
    let probe = |absorption: f32| {
        probe_acoustics(Vec3::ZERO, Vec3::new(0.0, 0.0, -4.0), |o, d, m| {
            let denom = d.dot(wall_n);
            if denom.abs() < 1e-6 {
                return None;
            }
            let t = (wall_p - o).dot(wall_n) / denom;
            if t <= 0.0 || t > m {
                return None;
            }
            let p = o + d * t;
            if p.z < -8.0 || p.z > 1.0 {
                return None;
            }
            Some(SurfaceHit::with_material(
                t,
                wall_n,
                AcousticsMaterial {
                    absorption,
                    reflection: 1.0,
                },
            ))
        })
    };
    let hard = probe(0.1);
    let soft = probe(0.9);
    assert!(
        hard.reflection > 0.05,
        "硬表面应有反射：{}",
        hard.reflection
    );
    assert!(
        soft.reflection < hard.reflection * 0.3,
        "吸音面反射应明显更弱：{} vs {}",
        soft.reflection,
        hard.reflection
    );
    assert!(
        soft.reflection_lowpass_hz < hard.reflection_lowpass_hz,
        "吸音面反射应更闷：{} vs {}",
        soft.reflection_lowpass_hz,
        hard.reflection_lowpass_hz
    );
}

#[test]
fn probe_lod_reduces_rays_and_stays_finite() {
    assert_eq!(probe_lod_for(3.0), ProbeLod::Full);
    assert_eq!(probe_lod_for(15.0), ProbeLod::Mid);
    assert_eq!(probe_lod_for(30.0), ProbeLod::Far);
    assert!(ProbeLod::Full.ray_cost() > ProbeLod::Mid.ray_cost());
    assert!(ProbeLod::Mid.ray_cost() > ProbeLod::Far.ray_cost());
    assert_eq!(ProbeLod::Full.interval_frames(), 1);
    assert!(ProbeLod::Far.interval_frames() > ProbeLod::Full.interval_frames());

    use std::cell::Cell;
    let rays = Cell::new(0usize);
    let run = |lod: ProbeLod| {
        rays.set(0);
        let r = probe_acoustics_lod(
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, -10.0),
            |o, d, m| {
                rays.set(rays.get() + 1);
                plane_hit(o, d, m, Vec3::new(2.0, 0.0, 0.0), Vec3::new(-1.0, 0.0, 0.0))
            },
            lod,
        );
        assert!(r.reflection.is_finite() && (0.0..=1.0).contains(&r.reflection));
        rays.get()
    };
    let full = run(ProbeLod::Full);
    let mid = run(ProbeLod::Mid);
    let far = run(ProbeLod::Far);
    assert!(full > mid, "Full LOD 应发更多射线：{full} vs {mid}");
    assert!(mid > far, "Mid LOD 应多于 Far：{mid} vs {far}");
}

#[test]
fn smooth_acoustics_converges_and_handles_fast_change() {
    let prev = AcousticResult::default();
    let target = AcousticResult {
        occlusion: 0.8,
        reflection: 0.4,
        diffracted: true,
        reflection_lowpass_hz: 4000.0,
    };
    let dt = 1.0 / 60.0;
    let one = smooth_acoustics(prev, target, dt);
    assert!(
        one.occlusion > 0.0 && one.occlusion < 0.8,
        "{}",
        one.occlusion
    );
    assert!(one.reflection > 0.0 && one.reflection < 0.4);
    assert!(one.reflection_lowpass_hz < NEUTRAL_REFLECTION_LOWPASS_HZ);
    let mut cur = prev;
    for _ in 0..120 {
        cur = smooth_acoustics(cur, target, dt);
    }
    assert!((cur.occlusion - 0.8).abs() < 0.01, "{}", cur.occlusion);
    assert!((cur.reflection - 0.4).abs() < 0.01);
    assert!((cur.reflection_lowpass_hz - 4000.0).abs() < 200.0);
    // dt=0 保持上一帧不变
    assert_eq!(smooth_acoustics(cur, prev, 0.0), cur);
    // 突变（> ACOUSTIC_FAST_DELTA）走半程直通，一帧内跨过一半
    let jumped = smooth_acoustics(prev, target, dt);
    assert!(
        jumped.occlusion > 0.35,
        "快变应半程直通：{}",
        jumped.occlusion
    );
}

fn pick(best: &mut Option<SurfaceHit>, t: f32, normal: Vec3, mat: AcousticsMaterial, max_t: f32) {
    if t > 1e-4 && t <= max_t && best.is_none_or(|b| t < b.distance) {
        *best = Some(SurfaceHit::with_material(t, normal, mat));
    }
}

/// 演示场景 `assets/scene.json` 的碰撞体近似：地面（盒，顶面 y=0.001）与两根柱子
/// （圆柱半径 0.5、高 3，中心 (-4.5,-2.5) / (4.5,-2.5)），材质与场景 acoustics 一致。
fn demo_ground_and_pillars_cast(origin: Vec3, dir: Vec3, max_t: f32) -> Option<SurfaceHit> {
    let ground_mat = AcousticsMaterial {
        absorption: 0.12,
        reflection: 0.95,
    };
    let pillar_mat = AcousticsMaterial {
        absorption: 0.25,
        reflection: 0.75,
    };
    let mut best: Option<SurfaceHit> = None;
    if dir.y < -1e-6 {
        let t = (0.001 - origin.y) / dir.y;
        let p = origin + dir * t;
        if p.x.abs() <= 13.0 && p.z.abs() <= 13.0 {
            pick(&mut best, t, Vec3::Y, ground_mat, max_t);
        }
    }
    for center in [Vec3::new(-4.5, 0.0, -2.5), Vec3::new(4.5, 0.0, -2.5)] {
        let ox = origin.x - center.x;
        let oz = origin.z - center.z;
        let a = dir.x * dir.x + dir.z * dir.z;
        if a <= 1e-9 {
            continue;
        }
        let b = 2.0 * (ox * dir.x + oz * dir.z);
        let c = ox * ox + oz * oz - 0.25;
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            continue;
        }
        let sq = disc.sqrt();
        for t in [(-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a)] {
            if t <= 1e-4 || t > max_t {
                continue;
            }
            let y = origin.y + dir.y * t;
            if (0.0..=3.0).contains(&y) {
                let px = origin.x + dir.x * t - center.x;
                let pz = origin.z + dir.z * t - center.z;
                pick(
                    &mut best,
                    t,
                    Vec3::new(px, 0.0, pz).normalize_or_zero(),
                    pillar_mat,
                    max_t,
                );
                break;
            }
        }
    }
    best
}

#[test]
fn occluded_back_source_gets_ground_reflection_around_pillar() {
    // 相机 (7,5,9) → 后侧声源 (-8.2,1,-6.2) 被 pillar_left 挡住直达路径；绕射给出
    // 部分遮挡，斜向下扇形射线经地面绕开柱子形成一次反射（旧 8 射线采样恒为 0）。
    let listener = Vec3::new(7.0, 5.0, 9.0);
    let source = Vec3::new(-8.2, 1.0, -6.2);
    let r = probe_acoustics(listener, source, demo_ground_and_pillars_cast);
    assert!(
        r.occlusion > 0.35 && r.occlusion < 0.85,
        "应被柱子部分遮挡：{}",
        r.occlusion
    );
    assert!(
        r.reflection > 0.1,
        "后侧声源应有经地面的反射能量：{}",
        r.reflection
    );
    assert!(
        r.reflection_lowpass_hz < NEUTRAL_REFLECTION_LOWPASS_HZ,
        "反射路径应带高频吸收低通：{}",
        r.reflection_lowpass_hz
    );
}

fn scene_with_channels() -> (Scene, NodeId, NodeId, NodeId, NodeId) {
    let mut scene = Scene::new();
    let mut spawn = |name: &str, channels: Option<Vec<String>>| {
        scene
            .spawn(r3e_core::ObjectDesc {
                name: name.to_string(),
                channels,
                ..Default::default()
            })
            .expect("测试节点应能生成")
    };
    let blue = spawn("blue_wall", Some(vec!["blue".to_string()]));
    let red = spawn("red_wall", Some(vec!["red".to_string()]));
    let shared = spawn("shared_wall", Some(vec!["*".to_string()]));
    let emitter = spawn("emitter", None);
    (scene, blue, red, shared, emitter)
}

/// 沿 -Z 依次有蓝墙 z=-2、红墙 z=-5、共享墙 z=-8 的解析射线。
fn wall_cast(
    walls: &[(NodeId, f32)],
    origin: Vec3,
    dir: Vec3,
    max_t: f32,
) -> Option<(NodeId, f32, Vec3)> {
    let mut best: Option<(NodeId, f32, Vec3)> = None;
    for (node, z) in walls {
        let t = (z - origin.z) / dir.z;
        if t > 1e-4 && t <= max_t && best.is_none_or(|b| t < b.1) {
            best = Some((*node, t, Vec3::Z));
        }
    }
    best
}

#[test]
fn channel_filtered_cast_skips_nodes_outside_active_channel() {
    let (scene, blue, red, shared, emitter) = scene_with_channels();
    let registry = scene.channel_registry();
    let walls = [(blue, -2.0f32), (red, -5.0), (shared, -8.0)];
    let origin = Vec3::ZERO;
    let dir = Vec3::NEG_Z;

    // 听者在 red 频道：蓝墙（异频道）被跳过，先命中红墙
    let mut cast = channel_filtered_cast(
        &scene,
        &registry,
        registry.mask_of("red"),
        emitter,
        |o, d, m| wall_cast(&walls, o, d, m),
    );
    let hit = cast(origin, dir, 20.0).expect("红墙应命中");
    assert!(
        (hit.distance - 5.0).abs() < 1e-3,
        "应跳过蓝墙命中红墙：{}",
        hit.distance
    );
    assert_eq!(hit.acoustics, AcousticsMaterial::default());

    // 听者在 blue 频道：直接命中蓝墙
    let mut cast = channel_filtered_cast(
        &scene,
        &registry,
        registry.mask_of("blue"),
        emitter,
        |o, d, m| wall_cast(&walls, o, d, m),
    );
    let hit = cast(origin, dir, 20.0).expect("蓝墙应命中");
    assert!(
        (hit.distance - 2.0).abs() < 1e-3,
        "蓝墙应在 2m：{}",
        hit.distance
    );

    // 听者在 default 频道：蓝 / 红都异频道，只剩 "*" 共享墙（累计距离仍为 8m）
    let mut cast = channel_filtered_cast(
        &scene,
        &registry,
        ChannelMask::DEFAULT,
        emitter,
        |o, d, m| wall_cast(&walls, o, d, m),
    );
    let hit = cast(origin, dir, 20.0).expect("共享墙应命中");
    assert!(
        (hit.distance - 8.0).abs() < 1e-3,
        "共享墙应在 8m：{}",
        hit.distance
    );

    // 声源自身节点不参与遮挡 / 反射：只有自命中时结果为 None
    let mut cast = channel_filtered_cast(
        &scene,
        &registry,
        registry.mask_of("red"),
        emitter,
        |_, _, _| Some((emitter, 1.0, Vec3::Z)),
    );
    assert!(cast(origin, dir, 10.0).is_none(), "声源自身应跳过");

    // 场景表里没有的命中（地形 / 隐式地面，等价 "*"）任何频道都可见
    let mut cast = channel_filtered_cast(
        &scene,
        &registry,
        ChannelMask::DEFAULT,
        emitter,
        |_, _, _| Some((999_999u64, 3.0, Vec3::Y)),
    );
    let hit = cast(origin, dir, 10.0).expect("场景外节点应视为全频道共享");
    assert!((hit.distance - 3.0).abs() < 1e-3);
    assert_eq!(hit.normal, Vec3::Y);
}

#[test]
fn channel_filtered_cast_carries_hit_node_acoustics() {
    let mut scene = Scene::new();
    let wall = scene
        .spawn(r3e_core::ObjectDesc {
            name: "curtain".to_string(),
            acoustics: Some(AcousticsMaterial {
                absorption: 0.85,
                reflection: 0.4,
            }),
            ..Default::default()
        })
        .expect("节点应能生成");
    let emitter = scene
        .spawn(r3e_core::ObjectDesc {
            name: "emitter".to_string(),
            ..Default::default()
        })
        .expect("节点应能生成");
    let registry = scene.channel_registry();
    let mut cast = channel_filtered_cast(
        &scene,
        &registry,
        ChannelMask::DEFAULT,
        emitter,
        |_, _, _| Some((wall, 2.0, Vec3::Z)),
    );
    let hit = cast(Vec3::ZERO, Vec3::NEG_Z, 10.0).expect("帘幕应命中");
    assert_eq!(hit.acoustics.absorption, 0.85);
    assert_eq!(hit.acoustics.reflection, 0.4);
}
