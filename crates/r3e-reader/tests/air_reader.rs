//! AIR 阅读解析测试：真实 AIRB 资产 + AIR JSON 夹具 + 损坏/越界诊断 + 场景物理碰撞摘要。

use std::fs;
use std::path::{Path, PathBuf};

use r3e_reader::{analyze, render_json, render_text, Options};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "r3e_reader_air_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn analyze_air(root: &Path, path: &Path) -> r3e_reader::Analysis {
    analyze(&Options {
        root: Some(root.to_path_buf()),
        air: Some(path.to_path_buf()),
        ..Options::default()
    })
}

#[test]
fn real_airb_asset_is_parsed_with_animations_and_triggers() {
    let root = repo_root();
    let analysis = analyze_air(
        &root,
        Path::new("assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin"),
    );
    assert_eq!(analysis.count_severity("error"), 0);
    assert_eq!(
        analysis.inputs.air.as_deref(),
        Some("assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin")
    );
    assert!(analysis.scene.is_none(), "AIR 独立模式下不回落默认场景");
    assert!(analysis.script.is_none(), "AIR 独立模式下不回落默认脚本");

    let air = analysis.air.as_ref().expect("AIR 摘要");
    assert_eq!(air.format, "AIRB");
    assert_eq!(air.version, Some(1));
    assert!(air.blob_bytes.unwrap_or(0) > 0);
    assert!(air.stats.meshes >= 1);
    assert!(air.stats.vertices > 0);
    assert!(air.stats.triangles > 0);
    assert_eq!(air.stats.animations, 192);
    assert_eq!(air.notify_total, 235);
    assert_eq!(air.stats.notifies, 235);
    for name in [
        "end",
        "cancel",
        "hit",
        "aura_pulse",
        "qi_release",
        "sword_qi_end",
        "whirl_tick",
        "move_end",
        "slide_timeout",
        "defense_resume",
    ] {
        assert!(
            air.notify_names.contains(&name.to_owned()),
            "AIR notify 事件名应包含 {name}，实际 {:?}",
            air.notify_names
        );
    }
    let anim = air
        .animations
        .iter()
        .find(|a| a.name.ends_with("Whirlwind_Start"))
        .or_else(|| {
            air.animations
                .iter()
                .find(|a| a.name.contains("Whirlwind_Start"))
        })
        .expect("应解析到 Whirlwind_Start 动画");
    assert!(anim.notifies.iter().any(|n| n.name == "qi_release"));
    assert!(anim.notifies.iter().any(|n| n.name == "sword_qi_end"));
    assert!(anim.notifies.iter().any(|n| n.name == "end"));

    let text = render_text(&analysis);
    assert!(text.contains("== AIR 解读 =="));
    assert!(text.contains("Whirlwind_Start"));
    assert!(text.contains("notify 事件（共 235 条"));
    let json = render_json(&analysis);
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(value.get("air").is_some());
    assert_eq!(value["air"]["stats"]["animations"], 192);
    assert_eq!(value["air"]["notify_total"], 235);
    // 同输入两次渲染逐字节一致。
    assert_eq!(json, render_json(&analysis_air(&root)));
}

fn analysis_air(root: &Path) -> r3e_reader::Analysis {
    analyze_air(
        root,
        Path::new("assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin"),
    )
}

#[test]
fn air_json_fixture_is_parsed() {
    let root = repo_root();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../r3e-asset/tests/fixtures/air/cube.air.json");
    let analysis = analyze_air(&root, &fixture);
    assert_eq!(analysis.count_severity("error"), 0);
    let air = analysis.air.as_ref().expect("AIR JSON 摘要");
    assert_eq!(air.format, "AIR JSON");
    assert_eq!(air.version, None);
    assert_eq!(air.stats.nodes, 2);
    assert_eq!(air.stats.meshes, 1);
    assert_eq!(air.stats.vertices, 8);
    assert_eq!(air.stats.triangles, 12);
    assert_eq!(air.stats.materials, 1);
    assert_eq!(air.stats.textures, 1);
    assert_eq!(air.meshes[0].name, "CubeMesh");
    let text = render_text(&analysis);
    assert!(text.contains("格式 AIR JSON"));
    assert!(text.contains("网格（1）"));
}

#[test]
fn broken_airb_reports_diagnostic() {
    let dir = temp_dir("broken");
    let path = dir.join("bad.air.bin");
    fs::write(&path, b"AIRB\x01\x00\x00\x00\x40\x00\x00\x00").unwrap();
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        air: Some(path.clone()),
        ..Options::default()
    });
    assert!(analysis.air.is_none());
    assert!(analysis
        .diagnostics
        .iter()
        .any(|d| d.code == "air.truncated"));
    let text = render_text(&analysis);
    assert!(text.contains("== 启动输入 =="));
    assert!(text.contains("air.truncated"));

    let unknown = dir.join("plain.txt");
    fs::write(&unknown, b"hello").unwrap();
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        air: Some(unknown),
        ..Options::default()
    });
    assert!(analysis.air.is_none());
    assert!(analysis.diagnostics.iter().any(|d| d.code == "air.format"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn out_of_range_notify_is_reported_but_summary_kept() {
    let dir = temp_dir("notify");
    let doc = r#"{
      "format": "air", "air_version": 1, "generator": "tests",
      "source": { "path": "test.glb", "container": "glb", "bytes": 1 },
      "units": { "meters_per_unit": 1.0, "up_axis": "+Y", "front_axis": "+Z",
                 "right_axis": "+X", "uv_origin": "top-left", "winding": "ccw" },
      "animations": [{
        "name": "Clip", "duration": 0.5, "tracks": [],
        "notifies": [
          { "time": 0.25, "name": "ok", "category": "gameplay", "payload": { "fn": "fx", "id": 1 } },
          { "time": 0.9, "name": "late" }
        ]
      }],
      "stats": { "node_count": 0, "mesh_count": 0, "vertex_count": 0, "triangle_count": 0,
                 "material_count": 0, "texture_count": 0, "skin_count": 0, "joint_count": 0,
                 "animation_count": 1, "geometry_bytes": 0 },
      "issues": []
    }"#;
    let path = dir.join("clip.air.json");
    fs::write(&path, doc).unwrap();
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        air: Some(path),
        ..Options::default()
    });
    let air = analysis.air.as_ref().expect("仍保留摘要");
    assert_eq!(air.stats.animations, 1);
    assert_eq!(air.notify_total, 2);
    let notify = &air.animations[0].notifies[0];
    assert_eq!(notify.name, "ok");
    assert_eq!(notify.category, "gameplay");
    assert_eq!(notify.payload.as_deref(), Some(r#"{"fn":"fx","id":1}"#));
    assert!(analysis
        .diagnostics
        .iter()
        .any(|d| d.code == "air.notify.out_of_range"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn combat_verify_target_body_has_static_physics_collider() {
    let root = repo_root();
    let analysis = analyze(&Options {
        root: Some(root),
        scene: Some(PathBuf::from("scenes/combat_verify.r3e.json")),
        scene_only: true,
        ..Options::default()
    });
    let scene = analysis.scene.as_ref().expect("场景摘要");
    let target_body = scene
        .objects
        .iter()
        .find(|o| o.name == "target_body")
        .expect("target_body");
    assert_eq!(target_body.physics.as_deref(), Some("static"));
    assert_eq!(target_body.mesh.as_deref(), Some("cube"));
}
