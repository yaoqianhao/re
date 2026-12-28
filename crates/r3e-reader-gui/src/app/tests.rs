//! ReaderApp 状态与交互纯逻辑单测（app 的子模块，可访问父模块私有字段）。

use super::*;

use r3e_reader::Diagnostic;

#[test]
fn options_map_ui_fields_and_empty_means_default() {
    let app = ReaderApp::new(InitialInputs::default());
    let options = app.options();
    assert!(options.root.is_none());
    assert!(options.scene.is_none());
    assert!(options.script.is_none());
    assert!(!options.scene_only && !options.strict);

    let mut app = ReaderApp::new(InitialInputs {
        root: Some(PathBuf::from("E:/re")),
        scene: Some(PathBuf::from("scenes/combat_verify.r3e.json")),
        script: Some(PathBuf::from("scenes/combat_verify.rhai")),
        air: None,
    });
    app.scene_only = true;
    app.no_refs = true;
    app.strict = true;
    let options = app.options();
    assert_eq!(options.root, Some(PathBuf::from("E:/re")));
    assert_eq!(
        options.scene,
        Some(PathBuf::from("scenes/combat_verify.r3e.json"))
    );
    assert_eq!(
        options.script,
        Some(PathBuf::from("scenes/combat_verify.rhai"))
    );
    assert!(options.scene_only && options.no_refs && options.strict);
    assert!(!options.script_only);
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

#[test]
fn dropped_files_fill_scene_and_script_fields() {
    let repo = repo_root();
    let scene = repo.join("scenes/combat_verify.r3e.json");
    let script = repo.join("scenes/combat_verify.rhai");
    let mut app = ReaderApp::new(InitialInputs::default());
    assert!(app.apply_dropped(&scene));
    assert_eq!(app.scene_text, scene.display().to_string());
    assert_eq!(
        app.script_text,
        script.display().to_string(),
        "拖入场景后自动锁定配套脚本"
    );
    assert!(app.apply_dropped(&script));
    assert_eq!(app.script_text, script.display().to_string());
    assert!(!app.apply_dropped(Path::new("assets/anim/readme.txt")));
    assert_eq!(app.scene_text, scene.display().to_string());
    assert_eq!(app.script_text, script.display().to_string());
}

#[test]
fn diag_filter_accepts_matching_severity() {
    let diag = |severity: &str| Diagnostic::new(severity, "code", "file", Some(1), "msg");
    let error = diag("error");
    let warn = diag("warn");
    let info = diag("info");
    assert!(DiagFilter::All.accepts(&error) && DiagFilter::All.accepts(&info));
    assert!(DiagFilter::Error.accepts(&error) && !DiagFilter::Error.accepts(&warn));
    assert!(DiagFilter::Warn.accepts(&warn) && !DiagFilter::Warn.accepts(&info));
    assert!(DiagFilter::Info.accepts(&info) && !DiagFilter::Info.accepts(&error));
}

#[test]
fn choosing_scene_resets_script_and_uses_companion_and_detects_root() {
    let repo = repo_root();
    let scene_path = repo.join("scenes/combat_verify.r3e.json");
    let script_path = repo.join("scenes/combat_verify.rhai");
    let other_script = repo.join("scripts/main.rhai");
    let mut app = ReaderApp::new(InitialInputs {
        root: Some(PathBuf::from("Z:/nowhere")),
        script: Some(PathBuf::from("stale.rhai")),
        ..InitialInputs::default()
    });
    app.script_only = true;
    assert!(app.apply_picked(PickKind::Scene, &scene_path));
    assert_eq!(app.scene_text, scene_path.display().to_string());
    assert_eq!(
        app.script_text,
        script_path.display().to_string(),
        "选场景后脚本锁定为同目录配套 .rhai"
    );
    assert!(!app.script_only, "选场景要自动取消「仅脚本」");
    assert_eq!(PathBuf::from(&app.root_text), repo);
    assert!(app.notice.contains("combat_verify.r3e.json"));

    // 已选场景时，选择按钮/拖入其他脚本必须被拒绝，仍保持配套脚本。
    assert!(!app.apply_picked(PickKind::Script, &other_script));
    assert_eq!(app.script_text, script_path.display().to_string());
    assert!(app.notice.contains("只允许加载配套脚本"));

    // 手工篡改脚本字段也会在解析前被纠回场景配套脚本。
    app.script_text = other_script.display().to_string();
    app.run_analysis();
    let analysis = app.analysis.as_ref().expect("应有分析结果");
    assert_eq!(
        analysis.inputs.scene.as_deref(),
        Some("scenes/combat_verify.r3e.json")
    );
    assert_eq!(
        analysis.inputs.script.as_deref(),
        Some("scenes/combat_verify.rhai")
    );
    assert!(analysis.inputs.companion);
    assert_eq!(analysis.scene.as_ref().unwrap().name, "combat_verify");

    // 场景字段为空时不限制脚本选择。
    let mut app2 = ReaderApp::new(InitialInputs::default());
    app2.scene_only = true;
    assert!(app2.apply_picked(PickKind::Script, &script_path));
    assert_eq!(app2.script_text, script_path.display().to_string());
    assert!(!app2.scene_only, "选脚本要自动取消「仅场景」");
    assert!(app2.notice.contains("combat_verify.rhai"));
}

#[test]
fn scene_without_companion_script_cannot_load_other_scripts() {
    let repo = repo_root();
    let scene = repo.join("assets/labs/m2f_showcase/m2f_demo.r3e.json");
    let other_script = repo.join("scripts/main.rhai");
    assert!(
        !repo.join("assets/labs/m2f_showcase/m2f_demo.rhai").exists(),
        "夹具场景本身不应带同名 .rhai"
    );
    let mut app = ReaderApp::new(InitialInputs::default());
    assert!(app.apply_picked(PickKind::Scene, &scene));
    assert!(app.script_text.is_empty(), "无配套脚本时清空脚本字段");
    assert!(app.notice.contains("无同名 .rhai 配套脚本"));
    assert!(!app.apply_picked(PickKind::Script, &other_script));
    assert!(app.script_text.is_empty());
    app.run_analysis();
    let analysis = app.analysis.as_ref().expect("场景仍应能解析");
    assert!(analysis.scene.is_some());
    assert!(analysis.script.is_none(), "不得回落默认脚本");

    // 相对场景路径配合项目根也能定位配套脚本。
    let mut app3 = ReaderApp::new(InitialInputs {
        root: Some(repo.clone()),
        ..InitialInputs::default()
    });
    app3.scene_text = "scenes/combat_verify.r3e.json".to_owned();
    assert_eq!(
        app3.scene_companion(),
        Some(repo.join("scenes/combat_verify.rhai"))
    );
}

#[test]
fn air_file_selection_and_drop_use_air_mode() {
    let repo = repo_root();
    let air = repo.join("assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin");
    let mut app = ReaderApp::new(InitialInputs::default());
    assert!(app.apply_picked(PickKind::Air, &air));
    assert_eq!(app.air_text, air.display().to_string());
    assert!(app.scene_text.is_empty() && app.script_text.is_empty());
    app.run_analysis();
    let analysis = app.analysis.as_ref().expect("应有 AIR 分析结果");
    assert_eq!(
        analysis.inputs.air.as_deref(),
        Some("assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin")
    );
    assert!(analysis.scene.is_none() && analysis.script.is_none());
    let summary = analysis.air.as_ref().expect("AIR 摘要");
    assert_eq!(summary.format, "AIRB");
    assert!(summary.stats.animations >= 100);
    assert!(app.report_text.contains("== AIR 解读 =="));

    // 拖入 .air.json 也进入 AIR 模式（不会误判成场景 JSON）。
    let mut app2 = ReaderApp::new(InitialInputs::default());
    assert!(app2.apply_dropped(Path::new("assets/anim/GreatSword/x.air.json")));
    assert!(!app2.air_text.is_empty());
    assert!(app2.scene_text.is_empty());
}

#[test]
fn analyze_default_root_fills_report_and_json() {
    // 在仓库根运行时，默认输入（assets/scene.json + scripts/main.rhai）应能解析成功。
    let mut app = ReaderApp::new(InitialInputs {
        root: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")),
        ..InitialInputs::default()
    });
    app.pending_analyze = true;
    app.run_analysis();
    let analysis = app.analysis.as_ref().expect("应有分析结果");
    assert_eq!(analysis.schema, "r3e-reader/1");
    assert!(analysis.scene.is_some());
    assert!(analysis.script.is_some());
    assert!(!app.report_text.is_empty());
    assert!(app.json_text.contains("\"schema\""));
}
