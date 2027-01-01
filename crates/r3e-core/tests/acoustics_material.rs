//! P8：光学材质 → 声学材质推导与解析优先级。

use r3e_core::{
    AcousticsMaterial, AcousticsSource, ObjectDesc, Scene, SceneMaterialDecl, SurfaceMaterial,
};

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn from_optical_anchors_default_surface_material() {
    let m = SurfaceMaterial::default();
    let a = AcousticsMaterial::from_optical(m);
    assert!(approx(a.absorption, 0.1), "{}", a.absorption);
    assert!(approx(a.reflection, 1.0), "{}", a.reflection);
}

#[test]
fn from_optical_monotonic_in_roughness_and_metal() {
    let smooth = AcousticsMaterial::from_optical(SurfaceMaterial {
        metallic: 0.0,
        roughness: 0.1,
        emissive: [0.0; 3],
    });
    let rough = AcousticsMaterial::from_optical(SurfaceMaterial {
        metallic: 0.0,
        roughness: 1.0,
        emissive: [0.0; 3],
    });
    let metal = AcousticsMaterial::from_optical(SurfaceMaterial {
        metallic: 0.9,
        roughness: 0.2,
        emissive: [0.0; 3],
    });
    assert!(
        rough.absorption > smooth.absorption,
        "越粗糙越吸声：{} vs {}",
        rough.absorption,
        smooth.absorption
    );
    assert!(
        rough.reflection < smooth.reflection,
        "越吸声反射越弱：{} vs {}",
        rough.reflection,
        smooth.reflection
    );
    assert!(
        metal.reflection > 0.9,
        "金属应保持强反射：{}",
        metal.reflection
    );
    assert!(metal.absorption <= 0.1);
}

#[test]
fn resolution_precedence_covers_all_sources() {
    let mut scene = Scene::new();
    let plain = scene
        .spawn(ObjectDesc {
            name: "plain".to_string(),
            ..Default::default()
        })
        .expect("spawn plain");
    assert_eq!(
        scene.acoustics_by_name("plain"),
        Some((AcousticsMaterial::default(), AcousticsSource::Default))
    );
    assert_eq!(scene.acoustics_of(plain), AcousticsMaterial::default());

    // 内联光学 → InlineDerived
    assert!(scene.set_material(
        "plain",
        SurfaceMaterial {
            metallic: 0.0,
            roughness: 1.0,
            emissive: [0.0; 3],
        }
    ));
    let (a, src) = scene.acoustics_by_name("plain").expect("应能解析");
    assert_eq!(src, AcousticsSource::InlineDerived);
    assert!(a.absorption > 0.2, "{}", a.absorption);

    // 材质表（无显式 acoustics）→ MaterialDerived，优先于内联
    assert!(scene.upsert_scene_material(SceneMaterialDecl {
        name: "matte".to_string(),
        metallic: 0.0,
        roughness: 0.1,
        ..Default::default()
    }));
    assert!(scene.set_node_material_ref("plain", Some("matte")));
    let (a, src) = scene.acoustics_by_name("plain").expect("应能解析");
    assert_eq!(src, AcousticsSource::MaterialDerived);
    assert!(a.absorption < 0.05, "{}", a.absorption);

    // 材质表显式 acoustics → Material
    assert!(scene.set_material_acoustics(
        "matte",
        AcousticsMaterial {
            absorption: 0.6,
            reflection: 0.4,
        }
    ));
    let (a, src) = scene.acoustics_by_name("plain").expect("应能解析");
    assert_eq!(src, AcousticsSource::Material);
    assert!(approx(a.absorption, 0.6) && approx(a.reflection, 0.4));
    assert_eq!(
        scene.material_acoustics_detail("matte"),
        Some((
            AcousticsMaterial {
                absorption: 0.6,
                reflection: 0.4
            },
            AcousticsSource::Material
        ))
    );

    // 节点显式覆盖 → Node（最高优先级）
    assert!(scene.set_node_acoustics(
        "plain",
        AcousticsMaterial {
            absorption: 0.9,
            reflection: 0.2,
        }
    ));
    let (a, src) = scene.acoustics_by_name("plain").expect("应能解析");
    assert_eq!(src, AcousticsSource::Node);
    assert!(approx(a.absorption, 0.9));
    assert_eq!(
        scene.acoustics_of(plain),
        AcousticsMaterial {
            absorption: 0.9,
            reflection: 0.2
        }
    );

    // 清除节点覆盖 → 回退材质表显式；清除材质表显式 → 回退光学推导
    assert!(scene.clear_node_acoustics("plain"));
    let (_, src) = scene.acoustics_by_name("plain").expect("应能解析");
    assert_eq!(src, AcousticsSource::Material);
    assert!(scene.clear_material_acoustics("matte"));
    let (_, src) = scene.acoustics_by_name("plain").expect("应能解析");
    assert_eq!(src, AcousticsSource::MaterialDerived);

    // 不存在的名字 / 节点
    assert!(scene.acoustics_by_name("missing").is_none());
    assert!(scene.material_acoustics_detail("missing").is_none());
    assert!(!scene.set_node_acoustics("missing", AcousticsMaterial::default()));
    assert!(!scene.set_material_acoustics("missing", AcousticsMaterial::default()));
}

#[test]
fn demo_scene_materials_drive_effective_acoustics() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/scene.json"
    ))
    .expect("读取演示场景");
    let scene = Scene::from_json_str(&src).expect("演示场景应能解析");

    // 地面 / 柱子走材质表显式声学（数值与 P7 探针测试锚点一致）
    let (ground, src_kind) = scene.acoustics_by_name("ground").expect("ground 应存在");
    assert_eq!(src_kind, AcousticsSource::Material);
    assert!(approx(ground.absorption, 0.12) && approx(ground.reflection, 0.95));
    let (pillar, src_kind) = scene.acoustics_by_name("pillar_left").expect("柱子应存在");
    assert_eq!(src_kind, AcousticsSource::Material);
    assert!(approx(pillar.absorption, 0.25) && approx(pillar.reflection, 0.75));

    // 光学材质仅给 metallic / roughness → 推导声学
    let (metal, src_kind) = scene.acoustics_by_name("spinner").expect("spinner 应存在");
    assert_eq!(src_kind, AcousticsSource::MaterialDerived);
    assert!(metal.absorption < 0.05 && metal.reflection > 0.95);
    let (wood, src_kind) = scene.acoustics_by_name("orbiter").expect("orbiter 应存在");
    assert_eq!(src_kind, AcousticsSource::MaterialDerived);
    assert!(wood.absorption > 0.2 && wood.reflection < 0.9);
    let (ceramic, src_kind) = scene
        .acoustics_by_name("sky_cube")
        .expect("sky_cube 应存在");
    assert_eq!(src_kind, AcousticsSource::MaterialDerived);
    assert!(ceramic.absorption < 0.02 && ceramic.reflection > 0.98);

    // 材质表行查询同样可用
    let (concrete, src_kind) = scene
        .material_acoustics_detail("concrete")
        .expect("concrete 材质应存在");
    assert_eq!(src_kind, AcousticsSource::Material);
    assert!(approx(concrete.absorption, 0.12));
    let (brushed, src_kind) = scene
        .material_acoustics_detail("brushed_metal")
        .expect("brushed_metal 材质应存在");
    assert_eq!(src_kind, AcousticsSource::MaterialDerived);
    assert!(brushed.reflection > 0.95);
}

#[test]
fn material_table_acoustics_survive_roundtrip_and_default_omits_field() {
    let mut scene = Scene::new();
    assert!(scene.upsert_scene_material(SceneMaterialDecl {
        name: "derived".to_string(),
        metallic: 0.5,
        roughness: 0.7,
        ..Default::default()
    }));
    assert!(scene.upsert_scene_material(SceneMaterialDecl {
        name: "explicit".to_string(),
        acoustics: Some(AcousticsMaterial {
            absorption: 0.33,
            reflection: 0.77,
        }),
        ..Default::default()
    }));
    let json = scene.to_json_pretty().expect("序列化");
    assert!(
        !json.contains("\"derived\"")
            || !json
                .split("\"explicit\"")
                .next()
                .unwrap_or("")
                .contains("\"acoustics\""),
        "未声明 acoustics 的材质不应输出该字段"
    );
    let reloaded = Scene::from_json_str(&json).expect("反序列化");
    let (a, src) = reloaded
        .material_acoustics_detail("explicit")
        .expect("显式材质应存在");
    assert_eq!(src, AcousticsSource::Material);
    assert!(approx(a.absorption, 0.33) && approx(a.reflection, 0.77));
    let (_, src) = reloaded
        .material_acoustics_detail("derived")
        .expect("推导材质应存在");
    assert_eq!(src, AcousticsSource::MaterialDerived);
}

#[test]
fn acoustics_mode_switches_between_auto_and_defined() {
    use r3e_core::AcousticsMode;
    let mut scene = Scene::new();
    assert!(scene.upsert_scene_material(SceneMaterialDecl {
        name: "panel".to_string(),
        metallic: 0.0,
        roughness: 0.1,
        acoustics: Some(AcousticsMaterial {
            absorption: 0.55,
            reflection: 0.45,
        }),
        acoustics_mode: Some(AcousticsMode::Auto),
        ..Default::default()
    }));
    // auto：即使写了 acoustics 也忽略，强制光学推导（roughness 0.1 → 低吸声）
    let (a, src) = scene.material_acoustics_detail("panel").expect("panel");
    assert_eq!(src, AcousticsSource::MaterialDerived);
    assert!(a.absorption < 0.05 && a.reflection > 0.95);
    // defined：使用材质定义显式值
    assert!(scene.set_material_acoustics_mode("panel", AcousticsMode::Defined));
    let (a, src) = scene.material_acoustics_detail("panel").expect("panel");
    assert_eq!(src, AcousticsSource::Material);
    assert!(approx(a.absorption, 0.55) && approx(a.reflection, 0.45));
    // 方案随场景落盘往返
    let json = scene.to_json_pretty().expect("序列化");
    assert!(json.contains("\"acousticsMode\": \"defined\""), "{json}");
    let reloaded = Scene::from_json_str(&json).expect("反序列化");
    assert_eq!(
        reloaded
            .scene_material("panel")
            .and_then(|d| d.acoustics_mode),
        Some(AcousticsMode::Defined)
    );
    // defined 但缺显式 acoustics → 宽容回退光学推导
    assert!(scene.upsert_scene_material(SceneMaterialDecl {
        name: "empty_defined".to_string(),
        metallic: 0.0,
        roughness: 0.1,
        acoustics_mode: Some(AcousticsMode::Defined),
        ..Default::default()
    }));
    let (_, src) = scene
        .material_acoustics_detail("empty_defined")
        .expect("empty_defined");
    assert_eq!(src, AcousticsSource::MaterialDerived);
    assert_eq!(AcousticsMode::parse("AUTO"), Some(AcousticsMode::Auto));
    assert_eq!(
        AcousticsMode::parse("material"),
        Some(AcousticsMode::Defined)
    );
    assert_eq!(AcousticsMode::parse("bogus"), None);
}
