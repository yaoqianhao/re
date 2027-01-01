//! P8：`material.upsert` / `material.list` 的可选声学材质字段（显式 / 光学推导）。

use super::*;

fn material_decl(name: &str) -> MaterialUpsert {
    MaterialUpsert {
        name: name.to_string(),
        ..Default::default()
    }
}

/// `material.upsert` 可选 acoustics；缺省 / null 由光学参数推导，显式写入则标 explicit。
#[test]
fn material_upsert_acoustics_explicit_and_derived() {
    let (scene, physics, mut scripts) = fixture();
    let mut api = api(&scene, &physics, &mut scripts);

    // 仅给光学参数（roughness 0.1 → 吸收≈0）→ 响应里的声学视图为 derived
    let derived = api
        .material_upsert(MaterialUpsert {
            metallic: Some(0.0),
            roughness: Some(0.1),
            ..material_decl("glass_like")
        })
        .expect("新建应成功");
    assert_eq!(
        derived["material"]["acoustics"]["source"], "derived",
        "{derived}"
    );
    let absorption = derived["material"]["acoustics"]["absorption"]
        .as_f64()
        .expect("absorption 应为数字");
    assert!(absorption < 0.05, "光滑材质推导应低吸声：{derived}");

    // 显式 acoustics → source=explicit，且写入场景
    let explicit = api
        .material_upsert(MaterialUpsert {
            acoustics: Some(serde_json::json!({ "absorption": 0.6, "reflection": 0.4 })),
            ..material_decl("glass_like")
        })
        .expect("覆盖应成功");
    assert_eq!(
        explicit["material"]["acoustics"]["source"], "explicit",
        "{explicit}"
    );
    let a = explicit["material"]["acoustics"]["absorption"]
        .as_f64()
        .expect("absorption 应为数字");
    assert!((a - 0.6).abs() < 1e-4, "{explicit}");
    let decl = scene
        .borrow()
        .scene_material("glass_like")
        .cloned()
        .expect("材质应存在");
    assert_eq!(
        decl.acoustics.map(|x| (x.absorption, x.reflection)),
        Some((0.6, 0.4))
    );

    // null → 清除显式覆盖，回到 derived
    let cleared = api
        .material_upsert(MaterialUpsert {
            acoustics: Some(serde_json::Value::Null),
            ..material_decl("glass_like")
        })
        .expect("null 应清除覆盖");
    assert_eq!(
        cleared["material"]["acoustics"]["source"], "derived",
        "{cleared}"
    );
    assert!(scene
        .borrow()
        .scene_material("glass_like")
        .is_some_and(|d| d.acoustics.is_none()));

    // 非法 acoustics → 参数错误
    let failure = api
        .material_upsert(MaterialUpsert {
            acoustics: Some(serde_json::json!("bad")),
            ..material_decl("broken")
        })
        .expect_err("非法 acoustics 应报错");
    assert_eq!(failure.code, -32602, "{failure:?}");

    // P9：acousticsMode 显式两方案——defined 用显式值，auto 强制光学推导
    let defined = api
        .material_upsert(MaterialUpsert {
            metallic: Some(0.0),
            roughness: Some(0.1),
            acoustics: Some(serde_json::json!({ "absorption": 0.6, "reflection": 0.4 })),
            acoustics_mode: Some(serde_json::json!("defined")),
            ..material_decl("panel")
        })
        .expect("defined 应成功");
    assert_eq!(defined["material"]["acousticsMode"], "defined", "{defined}");
    assert_eq!(
        defined["material"]["acoustics"]["source"], "explicit",
        "{defined}"
    );
    let auto = api
        .material_upsert(MaterialUpsert {
            metallic: Some(0.0),
            roughness: Some(0.1),
            acoustics: Some(serde_json::json!({ "absorption": 0.6, "reflection": 0.4 })),
            acoustics_mode: Some(serde_json::json!("auto")),
            ..material_decl("panel")
        })
        .expect("auto 应成功");
    assert_eq!(auto["material"]["acousticsMode"], "auto", "{auto}");
    assert_eq!(auto["material"]["acoustics"]["source"], "derived", "{auto}");
    let bad_mode = api
        .material_upsert(MaterialUpsert {
            acoustics_mode: Some(serde_json::json!("bogus")),
            ..material_decl("panel")
        })
        .expect_err("非法 acousticsMode 应报错");
    assert_eq!(bad_mode.code, -32602, "{bad_mode:?}");
}
