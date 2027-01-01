//! `StateHash` 的覆盖守卫（S4-03）。
//!
//! 放在集成测试而非 `src/state_hash.rs` 内联：① 单文件 800 行门禁；② 只用公开 API，
//! 顺带证明「哈希能力对下游可用」。

use r3e_core::{
    AssetDecl, EnvironmentMapSettings, EnvironmentSettings, ObjectDesc, PostFxSettings, Scene,
    SceneMaterialDecl, SpawnDecl, Vec4,
};
use r3e_doc::{scene_hash, Document};

/// 一组「扰动」：标签 + 对场景做一处改动，用于验证该字段确实进了哈希。
type Mutation = (&'static str, Box<dyn Fn(&mut Scene)>);

fn seeded() -> Document {
    let mut doc = Document::default();
    doc.write(|s| {
        s.name = "hash-base".to_string();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            let desc = ObjectDesc {
                name: (*name).to_string(),
                position: Some([i as f32, 0.0, 0.0]),
                ..ObjectDesc::default()
            };
            s.spawn(desc).unwrap();
        }
        s.upsert_spawn(SpawnDecl::new("start", [0.0, 0.0, 0.0]));
    });
    doc
}

/// S4-03：同状态两次哈希相同。
#[test]
fn state_hash_of_same_scene_is_stable() {
    let doc = seeded();
    let first = doc.state_hash();
    let second = doc.state_hash();
    assert_eq!(first, second);

    // 两次独立构造的同内容文档也必须同哈希。
    let other = seeded();
    assert_eq!(first, other.state_hash());
    assert_eq!(16, first.to_hex().len());
}

/// S4-03：字段逐组扰动，哈希必变（覆盖面守卫）。
#[test]
fn every_covered_field_changes_hash() {
    let base = seeded().state_hash();

    let cases: Vec<Mutation> = vec![
        (
            "node.transform",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("a").unwrap();
                if let Some(n) = s.get_mut(id) {
                    n.transform.position.x += 1.0;
                }
            }),
        ),
        (
            "node.visible",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("b").unwrap();
                if let Some(n) = s.get_mut(id) {
                    n.visible = false;
                }
            }),
        ),
        (
            "node.color",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("c").unwrap();
                if let Some(n) = s.get_mut(id) {
                    n.color = Vec4::new(1.0, 0.0, 0.0, 1.0);
                }
            }),
        ),
        (
            "node.name",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("a").unwrap();
                if let Some(n) = s.get_mut(id) {
                    n.name = "renamed".to_string();
                }
            }),
        ),
        (
            "node.tags",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("a").unwrap();
                if let Some(n) = s.get_mut(id) {
                    n.tags = vec!["door".to_string()];
                }
            }),
        ),
        (
            "node.interact_radius",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("b").unwrap();
                if let Some(n) = s.get_mut(id) {
                    n.interact_radius = Some(2.5);
                }
            }),
        ),
        (
            "scene.name",
            Box::new(|s: &mut Scene| s.name = "other".to_string()),
        ),
        (
            "background",
            Box::new(|s: &mut Scene| s.background = Vec4::ONE),
        ),
        ("camera", Box::new(|s: &mut Scene| s.camera.fov_deg += 1.0)),
        (
            // 位置 / 朝向 / fov 全同、只换投影方式：画面完全不同，哈希必须跟着变
            "camera.projection",
            Box::new(|s: &mut Scene| {
                s.camera.projection = r3e_core::Projection::orthographic(2.0, 1.5)
            }),
        ),
        ("light", Box::new(|s: &mut Scene| s.light.intensity += 1.0)),
        (
            "environment",
            Box::new(|s: &mut Scene| {
                s.environment = Some(EnvironmentSettings::default());
            }),
        ),
        (
            "postfx",
            Box::new(|s: &mut Scene| {
                s.postfx = Some(PostFxSettings::default());
            }),
        ),
        (
            "lights_enabled",
            Box::new(|s: &mut Scene| s.lights_enabled = !s.lights_enabled),
        ),
        (
            "text_enabled",
            Box::new(|s: &mut Scene| s.text_enabled = !s.text_enabled),
        ),
        (
            "ui_enabled",
            Box::new(|s: &mut Scene| s.ui_enabled = !s.ui_enabled),
        ),
        (
            "ui_above_text",
            Box::new(|s: &mut Scene| s.ui_above_text = !s.ui_above_text),
        ),
        (
            "occlusion",
            Box::new(|s: &mut Scene| s.occlusion.enabled = !s.occlusion.enabled),
        ),
        (
            "environment_map",
            Box::new(|s: &mut Scene| {
                s.environment_map = Some(EnvironmentMapSettings::default());
            }),
        ),
        (
            "physics",
            Box::new(|s: &mut Scene| s.physics.ground = Some(1.5)),
        ),
        (
            "assets",
            Box::new(|s: &mut Scene| {
                s.assets.push(AssetDecl {
                    path: "models/x.glb".to_string(),
                    ..AssetDecl::default()
                });
            }),
        ),
        (
            "morphs",
            Box::new(|s: &mut Scene| {
                let id = s.find_id("a").unwrap();
                if s.bind_morph_by_name("a", 2) {
                    s.set_morph_weight(id, 0, 0.5);
                }
            }),
        ),
        // S4-A：场景材质表。三处都要各自进哈希 —— 只混「有这张表」而不混内容，
        // 会让「改了贴图路径但哈希不变」，回放时贴图换了却判定为同状态。
        (
            "materials（新增一条）",
            Box::new(|s: &mut Scene| {
                s.upsert_scene_material(SceneMaterialDecl {
                    name: "brick".to_string(),
                    ..SceneMaterialDecl::default()
                });
            }),
        ),
        (
            "materials.scalars",
            Box::new(|s: &mut Scene| {
                s.upsert_scene_material(SceneMaterialDecl {
                    name: "brick".to_string(),
                    roughness: 0.9,
                    ..SceneMaterialDecl::default()
                });
            }),
        ),
        (
            "materials.albedo",
            Box::new(|s: &mut Scene| {
                s.upsert_scene_material(SceneMaterialDecl {
                    name: "brick".to_string(),
                    albedo: Some("tex/a.png".to_string()),
                    ..SceneMaterialDecl::default()
                });
            }),
        ),
        (
            "materials.uv_scale",
            Box::new(|s: &mut Scene| {
                s.upsert_scene_material(SceneMaterialDecl {
                    name: "brick".to_string(),
                    uv_scale: [2.0, 2.0],
                    ..SceneMaterialDecl::default()
                });
            }),
        ),
        (
            "spawns.position",
            Box::new(|s: &mut Scene| {
                s.upsert_spawn(SpawnDecl::new("start", [3.0, 0.0, 1.0]));
            }),
        ),
        (
            "spawns.yaw",
            Box::new(|s: &mut Scene| {
                s.upsert_spawn(SpawnDecl {
                    yaw: 1.25,
                    ..SpawnDecl::new("start", [0.0, 0.0, 0.0])
                });
            }),
        ),
        (
            "spawns.name（新增一条）",
            Box::new(|s: &mut Scene| {
                s.upsert_spawn(SpawnDecl::new("respawn", [1.0, 0.0, 1.0]));
            }),
        ),
        (
            "node.material_ref",
            Box::new(|s: &mut Scene| {
                s.upsert_scene_material(SceneMaterialDecl {
                    name: "brick".to_string(),
                    ..SceneMaterialDecl::default()
                });
                assert!(s.set_node_material_ref("a", Some("brick")));
            }),
        ),
        (
            "next_id（不回退它会让回放假绿）",
            Box::new(|s: &mut Scene| {
                s.spawn(ObjectDesc {
                    name: "late".to_string(),
                    ..ObjectDesc::default()
                })
                .unwrap();
                let id = s.find_id("late").unwrap();
                s.despawn("late");
                // 节点数回到原样，只有 next_id 前进了。
                assert!(s.get(id).is_none());
            }),
        ),
    ];

    for (label, mutate) in cases {
        let mut doc = seeded();
        doc.write(mutate);
        assert_ne!(
            base,
            doc.state_hash(),
            "扰动 `{label}` 后哈希没变，说明该字段没进 StateHash"
        );
    }
}

/// S4-03：`time` / `frame` 不进内容哈希，只进世界哈希。
#[test]
fn world_hash_tracks_time_and_frame_but_state_hash_does_not() {
    let content = seeded();
    let before_content = content.state_hash();

    let mut ticked = seeded();
    ticked.write(|s| {
        s.time += 1.0 / 60.0;
        s.frame += 1;
    });

    assert_eq!(before_content, ticked.state_hash(), "节拍不该进内容哈希");
    assert_ne!(
        content.world_hash(),
        ticked.world_hash(),
        "世界哈希必须跟节拍走"
    );
}

/// 缓存以 `version` 为键：写一次就失效并给出新值。
#[test]
fn state_hash_cache_follows_version() {
    let mut doc = seeded();
    let before_version = doc.version();
    let first = doc.state_hash();
    assert_eq!(first, doc.state_hash());
    assert_eq!(before_version, doc.version(), "读哈希不该推进版本");

    doc.write(|s| s.camera.fov_deg += 2.0);
    assert!(doc.version() > before_version);
    assert_ne!(first, doc.state_hash());
}

/// M2-F01 判据④：事件轨道在场 / 缺席时 `state_hash` 的行为必须严格分开。
///
/// 两段断言：
/// 1. **既有 6 个场景的哈希逐位不动** —— 金标取自 F01 落地前（同一份文件、同一个
///    `scene_hash`），空 `events` 与缺省 `fps` 必须零混入，否则所有回放金标与
///    场景缓存都会连带失真。
/// 2. **真有事件时必须进哈希** —— 只混「有事件轨」而不混内容，会让「改了触发帧
///    却判定同状态」；同时 `payload` 明文不进哈希（它不改变可观测状态）。
#[test]
fn legacy_scene_state_hash_unchanged_by_event_tracks() {
    const GOLDEN: [(&str, &str); 6] = [
        // P8/P9（69c459be）给 assets/scene.json 加了 `materials` 段；材质表在 M1-S4-A
        // 已纳入内容哈希，此处金标随场景内容更新（其余 5 个场景仍逐位不动）。
        ("assets/scene.json", "8b3acc65ba7e299e"),
        ("assets/scene_anim.json", "95a3aa2b5bbea837"),
        (
            "assets/labs/character_stairs/stairs_lab.r3e.json",
            "4c7636218209ae86",
        ),
        ("assets/labs/nav_demo/nav_demo.r3e.json", "cb12d5417cd5eed6"),
        (
            "assets/labs/terrain_roam/terrain_roam.r3e.json",
            "a06075b42fbce89b",
        ),
        ("assets/verify/character_ramp.r3e.json", "93813c0be7a3985c"),
    ];
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/r3e-doc 之上应有两层目录")
        .to_path_buf();

    for (rel, want) in GOLDEN {
        let src = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("读取 {rel} 失败: {e}"));
        let scene = Scene::from_json_str(&src).unwrap_or_else(|e| panic!("解析 {rel} 失败: {e}"));
        assert_eq!(
            want,
            scene_hash(&scene).to_hex(),
            "{rel} 的 state_hash 相对 F01 之前发生了漂移"
        );
    }

    // 第二段：事件与 fps 确实进了内容哈希，payload 不进。
    //
    // 全程走 JSON 落盘路径（`Scene::from_json_str` + `scene_hash`），不新建
    // `Document`：本卡没有新增写点，也就不必动 doc-gate 的写点台账。
    fn event_scene(events: &str, fps: &str) -> Scene {
        let json = format!(
            r#"{{"name":"f01","objects":[],"assets":[{{"path":"models/x.fbx","anim":{{"clip":"idle"{fps},"events":{events}}}}}]}}"#
        );
        Scene::from_json_str(&json).expect("事件场景应可解析")
    }
    fn hash_of(events: &str, fps: &str) -> String {
        scene_hash(&event_scene(events, fps)).to_hex()
    }

    let base = hash_of(r#"[{"frame":12,"name":"footstep"}]"#, r#","fps":30"#);
    assert_eq!(
        base,
        hash_of(
            r#"[{"frame":12,"name":"footstep","payload":"sfx/x.wav"}]"#,
            r#","fps":30"#
        ),
        "payload 明文不该进内容哈希"
    );
    assert_ne!(
        base,
        hash_of(r#"[{"frame":13,"name":"footstep"}]"#, r#","fps":30"#),
        "改触发帧必须改哈希"
    );
    assert_ne!(
        base,
        hash_of(r#"[{"frame":12,"name":"footstep"}]"#, r#","fps":60"#),
        "改 fps 必须改哈希"
    );
    assert_ne!(
        base,
        hash_of(r#"[{"frame":12,"name":"hit"}]"#, r#","fps":30"#),
        "改事件名必须改哈希"
    );
}

/// Phase 2 覆盖守卫：介质体积的每个字段（含频道 / 光学 / 声学）都必须进内容哈希；
/// 空 `fluids` 表零混入（旧场景金标不漂）。
#[test]
fn fluid_volume_fields_change_hash() {
    fn base_scene() -> Scene {
        let mut scene = Scene::new();
        scene.fluids.push(r3e_core::FluidVolume {
            name: "pool".into(),
            kind: r3e_core::FluidKind::Water,
            shape: r3e_core::FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [2.0, 1.0, 2.0],
            feather: 0.1,
            velocity: [0.5, 0.0, -0.25],
            density: 1.0,
            drag: 0.8,
            buoyancy: 1.5,
            viscosity: 0.2,
            channels: vec!["default".into(), "zone_b".into()],
            optical: r3e_core::FluidOptical {
                tint: [0.1, 0.3, 0.5],
                extinction: 0.4,
                underwater_fog: 0.5,
                refraction: 0.03,
                wave_height: 0.08,
                wave_scale: 1.5,
                foam: 0.4,
                ..r3e_core::FluidOptical::default()
            },
            acoustic: r3e_core::FluidAcoustic {
                absorption_per_m: 0.5,
                lowpass_hz: 900.0,
                speed_of_sound: 1480.0,
                muffle: 0.7,
            },
            simulation: r3e_core::FluidSimulation::default(),
        });
        scene
    }
    let base = scene_hash(&base_scene());
    let cases: Vec<Mutation> = vec![
        ("name", Box::new(|s: &mut Scene| s.fluids[0].name.push('x'))),
        (
            "kind",
            Box::new(|s: &mut Scene| s.fluids[0].kind = r3e_core::FluidKind::Wind),
        ),
        (
            "shape",
            Box::new(|s: &mut Scene| s.fluids[0].shape = r3e_core::FogVolumeShape::Sphere),
        ),
        (
            "center",
            Box::new(|s: &mut Scene| s.fluids[0].center[0] += 1.0),
        ),
        (
            "extents",
            Box::new(|s: &mut Scene| s.fluids[0].extents[1] += 1.0),
        ),
        (
            "feather",
            Box::new(|s: &mut Scene| s.fluids[0].feather += 0.1),
        ),
        (
            "velocity",
            Box::new(|s: &mut Scene| s.fluids[0].velocity[0] += 1.0),
        ),
        (
            "density",
            Box::new(|s: &mut Scene| s.fluids[0].density += 0.5),
        ),
        ("drag", Box::new(|s: &mut Scene| s.fluids[0].drag += 0.5)),
        (
            "buoyancy",
            Box::new(|s: &mut Scene| s.fluids[0].buoyancy += 0.5),
        ),
        (
            "viscosity",
            Box::new(|s: &mut Scene| s.fluids[0].viscosity += 0.5),
        ),
        (
            "channels",
            Box::new(|s: &mut Scene| s.fluids[0].channels = vec!["zone_a".into()]),
        ),
        (
            "optical.tint",
            Box::new(|s: &mut Scene| s.fluids[0].optical.tint[1] += 0.1),
        ),
        (
            "optical.extinction",
            Box::new(|s: &mut Scene| s.fluids[0].optical.extinction += 0.1),
        ),
        (
            "optical.underwater_fog",
            Box::new(|s: &mut Scene| s.fluids[0].optical.underwater_fog += 0.1),
        ),
        (
            "optical.refraction",
            Box::new(|s: &mut Scene| s.fluids[0].optical.refraction += 0.01),
        ),
        (
            "optical.wave_height",
            Box::new(|s: &mut Scene| s.fluids[0].optical.wave_height += 0.01),
        ),
        (
            "optical.wave_scale",
            Box::new(|s: &mut Scene| s.fluids[0].optical.wave_scale += 0.1),
        ),
        (
            "optical.foam",
            Box::new(|s: &mut Scene| s.fluids[0].optical.foam += 0.1),
        ),
        (
            "optical.caustics",
            Box::new(|s: &mut Scene| s.fluids[0].optical.caustics += 0.1),
        ),
        (
            "optical.light_shafts",
            Box::new(|s: &mut Scene| s.fluids[0].optical.light_shafts += 0.1),
        ),
        (
            "optical.dispersion",
            Box::new(|s: &mut Scene| s.fluids[0].optical.dispersion += 0.01),
        ),
        (
            "optical.spray",
            Box::new(|s: &mut Scene| s.fluids[0].optical.spray += 0.1),
        ),
        (
            "optical.shoreline",
            Box::new(|s: &mut Scene| s.fluids[0].optical.shoreline += 0.1),
        ),
        (
            "acoustic.absorption_per_m",
            Box::new(|s: &mut Scene| s.fluids[0].acoustic.absorption_per_m += 0.1),
        ),
        (
            "acoustic.lowpass_hz",
            Box::new(|s: &mut Scene| s.fluids[0].acoustic.lowpass_hz += 100.0),
        ),
        (
            "acoustic.speed_of_sound",
            Box::new(|s: &mut Scene| s.fluids[0].acoustic.speed_of_sound += 10.0),
        ),
        (
            "acoustic.muffle",
            Box::new(|s: &mut Scene| s.fluids[0].acoustic.muffle += 0.1),
        ),
        (
            "simulation.mode",
            Box::new(|s: &mut Scene| s.fluids[0].simulation.mode = r3e_core::FluidSimMode::Grid),
        ),
        (
            "simulation.resolution",
            Box::new(|s: &mut Scene| s.fluids[0].simulation.resolution = 64),
        ),
        (
            "simulation.damping",
            Box::new(|s: &mut Scene| s.fluids[0].simulation.damping += 0.05),
        ),
        (
            "simulation.gravity",
            Box::new(|s: &mut Scene| s.fluids[0].simulation.gravity += 1.0),
        ),
        (
            "simulation.wind_stress",
            Box::new(|s: &mut Scene| s.fluids[0].simulation.wind_stress += 0.5),
        ),
    ];
    for (label, mutate) in cases {
        let mut s = base_scene();
        mutate(&mut s);
        assert_ne!(base, scene_hash(&s), "介质字段 `{label}` 改动后哈希应变化");
    }
    // 空 fluids 表零混入：与没有任何介质的空场景同哈希。
    let mut empty = base_scene();
    empty.fluids.clear();
    assert_eq!(scene_hash(&Scene::new()), scene_hash(&empty));
}

/// Phase 5 覆盖守卫：体积雾 / B13 烟雾段的每个字段（含风 / 粒子耦合）都必须进内容哈希；
/// 缺省 / 中性体积雾零混入（旧场景金标不漂）。
#[test]
fn volumetric_fog_smoke_fields_change_hash() {
    fn base_scene() -> Scene {
        let mut scene = Scene::new();
        scene.volumetric_fog = Some(r3e_core::VolumetricFogSettings {
            density: 0.4,
            scatter_color: [0.5, 0.6, 0.8],
            noise_scale: 0.35,
            time_scale: 0.08,
            absorption: 1.0,
            height_top: 3.0,
            height_falloff: 2.0,
            max_distance: 30.0,
            steps: 24,
            froxel: r3e_core::FroxelSettings {
                enabled: true,
                resolution: 32,
                bounds_min: [-4.0, -1.0, -4.0],
                bounds_max: [4.0, 5.0, 4.0],
                strength: 1.0,
            },
            beam: r3e_core::BeamScatteringSettings {
                enabled: true,
                direction: [0.4, 0.8, 0.3],
                light_color: [1.0, 0.7, 0.3],
                intensity: 1.0,
                anisotropy: 0.4,
                shadow_steps: 6,
                shadow_length: 6.0,
            },
            fluid: r3e_core::FluidSmokeSettings {
                enabled: true,
                resolution: 16,
                buoyancy: 4.0,
                wind_coupling: 2.0,
                particle_coupling: 1.5,
                particle_emit_rate: 24.0,
                particle_life: 2.4,
                particle_size: 0.14,
                ..r3e_core::FluidSmokeSettings::default()
            },
        });
        scene
    }
    fn fog(s: &mut Scene) -> &mut r3e_core::VolumetricFogSettings {
        s.volumetric_fog.as_mut().unwrap()
    }
    macro_rules! case {
        ($label:expr, |$s:ident| $body:expr) => {
            (
                $label,
                Box::new(|$s: &mut Scene| $body) as Box<dyn Fn(&mut Scene)>,
            )
        };
    }
    let base = scene_hash(&base_scene());
    let cases: Vec<Mutation> = vec![
        case!("density", |s| fog(s).density += 0.1),
        case!("scatter_color", |s| fog(s).scatter_color[0] += 0.1),
        case!("noise_scale", |s| fog(s).noise_scale += 0.1),
        case!("time_scale", |s| fog(s).time_scale += 0.1),
        case!("absorption", |s| fog(s).absorption += 0.1),
        case!("height_top", |s| fog(s).height_top += 1.0),
        case!("height_falloff", |s| fog(s).height_falloff += 1.0),
        case!("max_distance", |s| fog(s).max_distance += 1.0),
        case!("steps", |s| fog(s).steps = 12),
        case!("froxel.enabled", |s| fog(s).froxel.enabled = false),
        case!("froxel.resolution", |s| fog(s).froxel.resolution = 16),
        case!("froxel.bounds_min", |s| fog(s).froxel.bounds_min[0] -= 1.0),
        case!("froxel.bounds_max", |s| fog(s).froxel.bounds_max[1] += 1.0),
        case!("froxel.strength", |s| fog(s).froxel.strength += 0.5),
        case!("beam.enabled", |s| fog(s).beam.enabled = false),
        case!("beam.direction", |s| fog(s).beam.direction[1] += 0.1),
        case!("beam.light_color", |s| fog(s).beam.light_color[0] += 0.1),
        case!("beam.intensity", |s| fog(s).beam.intensity += 0.5),
        case!("beam.anisotropy", |s| fog(s).beam.anisotropy += 0.1),
        case!("beam.shadow_steps", |s| fog(s).beam.shadow_steps = 3),
        case!("beam.shadow_length", |s| fog(s).beam.shadow_length += 1.0),
        case!("fluid.enabled", |s| fog(s).fluid.enabled = false),
        case!("fluid.source_mode", |s| fog(s).fluid.source_mode =
            r3e_core::FluidSourceMode::Particles),
        case!("fluid.resolution", |s| fog(s).fluid.resolution = 24),
        case!("fluid.bounds_min", |s| fog(s).fluid.bounds_min[0] -= 1.0),
        case!("fluid.bounds_max", |s| fog(s).fluid.bounds_max[1] += 1.0),
        case!("fluid.dt", |s| fog(s).fluid.dt += 0.005),
        case!("fluid.buoyancy", |s| fog(s).fluid.buoyancy += 1.0),
        case!("fluid.vorticity", |s| fog(s).fluid.vorticity += 1.0),
        case!("fluid.dissipation", |s| fog(s).fluid.dissipation -= 0.01),
        case!("fluid.pressure_iterations", |s| fog(s)
            .fluid
            .pressure_iterations =
            8),
        case!("fluid.emitter_center", |s| fog(s).fluid.emitter_center
            [1] += 1.0),
        case!("fluid.emitter_radius", |s| fog(s).fluid.emitter_radius +=
            0.5),
        case!("fluid.emitter_strength", |s| fog(s)
            .fluid
            .emitter_strength += 1.0),
        case!("fluid.density_scale", |s| fog(s).fluid.density_scale += 0.5),
        case!("fluid.wind_coupling", |s| fog(s).fluid.wind_coupling += 0.5),
        case!("fluid.particle_coupling", |s| fog(s)
            .fluid
            .particle_coupling += 0.5),
        case!("fluid.particle_emit_rate", |s| fog(s)
            .fluid
            .particle_emit_rate +=
            1.0),
        case!("fluid.particle_life", |s| fog(s).fluid.particle_life += 0.5),
        case!("fluid.particle_size", |s| fog(s).fluid.particle_size +=
            0.05),
    ];
    for (label, mutate) in cases {
        let mut s = base_scene();
        mutate(&mut s);
        assert_ne!(
            base,
            scene_hash(&s),
            "体积雾 / 烟雾字段 `{label}` 改动后哈希应变化"
        );
    }
    // 中性体积雾零混入：与 None 同哈希。
    let mut neutral = Scene::new();
    neutral.volumetric_fog = Some(r3e_core::VolumetricFogSettings::default());
    assert_eq!(scene_hash(&Scene::new()), scene_hash(&neutral));
}
