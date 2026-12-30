//! r3e-reader 集成测试：真实样例 + 临时目录合成夹具。

use std::fs;
use std::path::{Path, PathBuf};

use r3e_reader::{analyze, render_json, render_text, Analysis, Options};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "r3e_reader_it_{tag}_{}_{}",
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

fn write(dir: &Path, rel: &str, content: &str) -> PathBuf {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, content).unwrap();
    path
}

fn combat_verify_analysis() -> Analysis {
    let root = repo_root();
    analyze(&Options {
        root: Some(root),
        scene: Some(PathBuf::from("scenes/combat_verify.r3e.json")),
        ..Options::default()
    })
}

fn has_code(analysis: &Analysis, code: &str) -> bool {
    analysis.diagnostics.iter().any(|d| d.code == code)
}

fn codes(analysis: &Analysis) -> Vec<String> {
    analysis
        .diagnostics
        .iter()
        .map(|d| d.code.clone())
        .collect()
}

#[test]
fn combat_verify_scene_and_script_are_interpreted() {
    let analysis = combat_verify_analysis();
    assert_eq!(analysis.schema, "r3e-reader/1");
    assert_eq!(
        analysis.inputs.scene.as_deref(),
        Some("scenes/combat_verify.r3e.json")
    );
    assert_eq!(
        analysis.inputs.script.as_deref(),
        Some("scenes/combat_verify.rhai")
    );
    assert!(analysis.inputs.companion, "脚本由场景同名推导");
    assert_eq!(
        analysis.inputs.modules,
        vec!["scenes/greatsword_controller.rhai".to_owned()]
    );

    let scene = analysis.scene.as_ref().expect("场景摘要");
    assert_eq!(scene.name, "combat_verify");
    assert_eq!(scene.objects.len(), 25);
    let camera = scene.camera.as_ref().expect("相机");
    assert!((camera.fov - 52.0).abs() < 0.01);
    let physics = scene.physics.as_ref().expect("物理");
    assert!(physics.enabled);
    assert_eq!(physics.backend, "rapier");
    assert_eq!(scene.assets.len(), 1);
    assert!(scene.assets[0].exists);
    assert_eq!(scene.assets[0].clip.as_deref(), Some("Common_Idle"));
    assert_eq!(scene.assets[0].ik_chains, 2);
    // 动画 notify 已迁入 AIR 的 animations[].notifies（阅读器从 AIR 元数据汇总）。
    assert!(scene.assets[0].events > 0);
    let ground = scene.objects.iter().find(|o| o.name == "ground").unwrap();
    assert_eq!(ground.physics.as_deref(), Some("static"));
    assert_eq!(ground.channels, vec!["*".to_owned()]);
    let target_body = scene
        .objects
        .iter()
        .find(|o| o.name == "target_body")
        .unwrap();
    assert_eq!(target_body.parent.as_deref(), Some("target"));
    assert!((target_body.world_position[1] - 0.9).abs() < 0.01);

    let script = analysis.script.as_ref().expect("脚本摘要");
    assert_eq!(script.files.len(), 2);
    assert!(script.functions.len() > 40);
    assert!(script.entrypoints.on_start && script.entrypoints.on_update);
    let import = script
        .imports
        .iter()
        .find(|i| i.module == "greatsword_controller")
        .expect("应有控制器模块 import");
    assert_eq!(import.alias, "gsc");
    assert!(import.resolved.is_some());
    assert!(import.functions > 100);
    let resolve = script
        .calls
        .iter()
        .find(|c| c.target == "combat_resolve")
        .expect("调用 combat_resolve");
    assert_eq!(resolve.kind, "engine");
    assert_eq!(resolve.domain.as_deref(), Some("Physics"));
    assert_eq!(resolve.reversible, Some(false));
    let module_call = script
        .calls
        .iter()
        .find(|c| c.namespace.as_deref() == Some("gsc") && c.target == "on_start")
        .expect("gsc::on_start 模块限定调用");
    assert_eq!(module_call.kind, "module_fn");
    assert!(script.nodes.referenced.contains(&"sys_state".to_owned()));
    assert!(script.nodes.created.contains(&"sys_blade".to_owned()));
    assert!(script.nodes.created.contains(&"hero_skill".to_owned()));
    assert!(script.nodes.created_prefixes.contains(&"trail_".to_owned()));
    assert!(script
        .templates
        .combat
        .contains(&"greatsword_hero".to_owned()));
    assert!(script.templates.combat.contains(&"sword_qi".to_owned()));
    assert!(script
        .templates
        .motion
        .contains(&"greatsword_hero".to_owned()));
    assert!(script.keys.contains(&"l".to_owned()));
    assert!(script.keys.contains(&"b".to_owned()));
    assert!(script.summary.engine_calls > 50);
    assert!(script.summary.by_domain.contains_key("Physics"));
    assert!(!script.summary.non_reversible.is_empty());
    assert!(script.calls.iter().any(|c| c.kind == "method"));

    let template = analysis
        .refs
        .templates
        .iter()
        .find(|t| t.kind == "combat" && t.name == "greatsword_hero")
        .expect("战斗模板引用");
    assert!(template.exists);
    assert_eq!(template.hitboxes, Some(18));
    assert_eq!(template.hurtboxes, Some(2));
    assert_eq!(template.fx_profiles, Some(6));
    assert!(analysis.refs.templates.iter().all(|t| t.exists));
    assert!(analysis
        .refs
        .events_matched
        .contains(&"aura_pulse".to_owned()));

    assert_eq!(analysis.count_severity("error"), 0);
    assert!(!has_code(&analysis, "script.unknown_call"));
    assert!(!has_code(&analysis, "script.arity_mismatch"));
    // 解析器如实发现模块读取 hero_attack 节点，但场景/脚本均未创建它。
    let unknown_nodes: Vec<&str> = analysis
        .diagnostics
        .iter()
        .filter(|d| d.code == "node.unknown")
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        unknown_nodes.iter().any(|m| m.contains("hero_attack")),
        "应提示 hero_attack 未声明，实际: {unknown_nodes:?}"
    );
}

#[test]
fn json_output_is_stable_and_has_versioned_schema() {
    let first = combat_verify_analysis();
    let second = combat_verify_analysis();
    let json_a = render_json(&first);
    let json_b = render_json(&second);
    assert_eq!(json_a, json_b, "同输入两次输出应逐字节一致");
    assert!(json_a.contains("\"schema\": \"r3e-reader/1\""));
    let value: serde_json::Value = serde_json::from_str(&json_a).unwrap();
    for key in [
        "schema",
        "inputs",
        "scene",
        "script",
        "refs",
        "overview",
        "diagnostics",
    ] {
        assert!(value.get(key).is_some(), "JSON 缺字段 {key}");
    }
    let key_order: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        key_order,
        vec![
            "air",
            "diagnostics",
            "inputs",
            "overview",
            "refs",
            "scene",
            "schema",
            "script"
        ]
    );
    let text = render_text(&first);
    assert!(text.contains("== 启动输入 =="));
    assert!(text.contains("== 场景配置一览 =="));
    assert!(text.contains("== 场景解读 =="));
    assert!(text.contains("== 脚本解读 =="));
    assert!(text.contains("== 交叉引用 =="));
    assert!(text.contains("== 诊断 =="));
}

#[test]
fn overview_summarizes_combat_verify_configuration() {
    let analysis = combat_verify_analysis();
    let ov = &analysis.overview;
    assert!(ov.headline.contains("场景 combat_verify"));
    assert_eq!(ov.stage.objects_total, 25);
    assert_eq!(ov.stage.physics.as_deref(), Some("rapier enabled"));
    assert_eq!(
        ov.stage.channels_declared,
        vec!["blue".to_owned(), "default".to_owned(), "red".to_owned()]
    );
    assert_eq!(ov.assets.len(), 1);
    assert_eq!(
        ov.assets[0].actor_root.as_deref(),
        Some("WeaponMaster_GreatSword")
    );
    assert_eq!(ov.assets[0].clip.as_deref(), Some("Common_Idle"));
    assert!(ov.assets[0].role.contains("AIR"));

    let script = ov.script.as_ref().expect("脚本配置摘要");
    assert_eq!(script.main, "scenes/combat_verify.rhai");
    assert_eq!(
        script.modules,
        vec!["scenes/greatsword_controller.rhai".to_owned()]
    );
    assert_eq!(
        script.entrypoints,
        vec!["on_start".to_owned(), "on_update".to_owned()]
    );
    assert!(!script.keys.is_empty());
    assert!(script.by_domain.contains_key("Physics"));

    let combat_hero = ov
        .bindings
        .iter()
        .find(|b| {
            b.call == "combat_create"
                && b.actor.is_none()
                && b.template.as_deref() == Some("greatsword_hero")
        })
        .expect("角色根战斗模板绑定");
    assert!(!combat_hero.dynamic);
    let qi = ov
        .bindings
        .iter()
        .find(|b| b.call == "combat_create" && b.actor.as_deref() == Some("qi_root"))
        .expect("qi_root 绑定");
    assert_eq!(qi.template.as_deref(), Some("sword_qi"));
    let target = ov
        .bindings
        .iter()
        .find(|b| b.actor.as_deref() == Some("target"))
        .expect("target 动态模板绑定");
    assert!(target.dynamic && target.template.is_none());
    assert!(ov.bindings.iter().any(|b| {
        b.call == "motion_create" && b.template.as_deref() == Some("greatsword_hero")
    }));

    let hero_tpl = ov
        .templates
        .iter()
        .find(|t| t.kind == "combat" && t.name == "greatsword_hero")
        .expect("greatsword_hero 战斗模板");
    assert_eq!(hero_tpl.hitboxes, Some(18));
    assert_eq!(hero_tpl.hurtboxes, Some(2));
    assert_eq!(hero_tpl.fx_profiles, Some(6));
    assert!(hero_tpl.role.contains("角色战斗模板"));
    assert_eq!(hero_tpl.actions.len(), 18, "13 连招 + 5 旋风");
    let all = hero_tpl.actions.join(",");
    for a in "combo_01,combo_13,whirl_start,whirl_loop,whirl_end,whirl_p1,whirl_p2".split(',') {
        assert!(all.contains(a), "缺动作 {a}");
    }
    assert!(hero_tpl.summary.contains("slash_1@combo_01[0.50-0.67]s"));
    assert!(hero_tpl.summary.contains("body:capsule"));

    let qi_tpl = ov
        .templates
        .iter()
        .find(|t| t.kind == "combat" && t.name == "sword_qi")
        .expect("sword_qi 战斗模板");
    assert_eq!(qi_tpl.hitboxes, Some(1));
    assert_eq!(qi_tpl.hurtboxes, Some(0));
    assert!(qi_tpl.role.contains("投射物"));
    assert!(qi_tpl.summary.contains("qi_wave"));

    let motion_tpl = ov
        .templates
        .iter()
        .find(|t| t.kind == "motion" && t.name == "greatsword_hero")
        .expect("greatsword_hero 运动模板");
    assert_eq!(motion_tpl.motion_actions, Some(52));
    assert!(motion_tpl.role.contains("运动"));
    assert!(motion_tpl
        .summary
        .contains("walk=2.18/run=4.95/sprint=10.76"));
    assert!(motion_tpl.summary.contains("角色胶囊 r=0.45 h=1.8"));
    assert_eq!(ov.diagnostics.error, 0);

    let text = render_text(&analysis);
    assert!(text.contains("== 场景配置一览 =="));
    assert!(text.contains("角色战斗模板"));
    assert!(text.contains("攻击/投射物战斗模板"));
    assert!(text.contains("角色运动/动作驱动模板"));
    assert!(text.contains("actor target → 模板 <运行期动态选择>"));
    assert!(text.contains("输入键:"));

    let json = render_json(&analysis);
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(value.get("overview").is_some());
}

#[test]
fn default_startup_uses_assets_scene_and_scripts_main() {
    let analysis = analyze(&Options {
        root: Some(repo_root()),
        ..Options::default()
    });
    assert_eq!(analysis.inputs.scene.as_deref(), Some("assets/scene.json"));
    assert_eq!(analysis.inputs.script.as_deref(), Some("scripts/main.rhai"));
    assert!(!analysis.inputs.companion);
    assert!(analysis.scene.is_some());
    assert!(analysis.script.is_some());
    assert_eq!(analysis.count_severity("error"), 0);
}

#[test]
fn scene_only_and_script_only_modes() {
    let root = repo_root();
    let scene_only = analyze(&Options {
        root: Some(root.clone()),
        scene: Some(PathBuf::from("scenes/combat_verify.r3e.json")),
        scene_only: true,
        ..Options::default()
    });
    assert!(scene_only.scene.is_some());
    assert!(scene_only.script.is_none());
    assert_eq!(scene_only.inputs.script, None);

    let script_only = analyze(&Options {
        root: Some(root),
        script: Some(PathBuf::from("scenes/combat_verify.rhai")),
        script_only: true,
        no_refs: true,
        ..Options::default()
    });
    assert!(script_only.scene.is_none());
    assert!(script_only.script.is_some());
    assert!(script_only.refs.templates.is_empty());
    assert!(!has_code(&script_only, "node.unknown"));
    assert_eq!(script_only.count_severity("error"), 0);
}

#[test]
fn missing_inputs_are_io_errors() {
    let dir = temp_dir("missing");
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        scene: Some(dir.join("nope.r3e.json")),
        script: Some(dir.join("nope.rhai")),
        ..Options::default()
    });
    let io_errors = analysis
        .diagnostics
        .iter()
        .filter(|d| d.code == "input.io" && d.severity == "error")
        .count();
    assert_eq!(io_errors, 2);
    assert!(analysis.failed(false));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn broken_scene_json_reports_scene_parse_error() {
    let dir = temp_dir("badscene");
    let scene = write(&dir, "bad.r3e.json", "{ not json");
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        scene: Some(scene),
        scene_only: true,
        ..Options::default()
    });
    assert!(analysis.scene.is_none());
    assert!(has_code(&analysis, "input.scene_parse"));
    assert_eq!(analysis.count_severity("error"), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn broken_script_reports_compile_error() {
    let dir = temp_dir("badscript");
    let script = write(&dir, "bad.rhai", "fn on_start( {");
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(script),
        script_only: true,
        ..Options::default()
    });
    assert!(analysis.script.is_none());
    assert!(has_code(&analysis, "input.script_compile"));
    assert_eq!(analysis.count_severity("error"), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn strict_mode_treats_warn_as_failure() {
    let analysis = combat_verify_analysis();
    assert!(analysis.count_severity("warn") >= 1);
    assert!(analysis.failed(true), "strict 下 warn 也算失败");
    // 默认模式：该样例只有 warn/info 没有 error。
    assert!(!analysis.failed(false));
}

#[test]
fn unknown_call_and_arity_mismatch_are_reported() {
    let dir = temp_dir("calls");
    let script = write(
        &dir,
        "main.rhai",
        r#"fn on_update(dt) {
    totally_unknown_cmd(1, 2);
    get_pos();
    log("ok");
}
"#,
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(script),
        script_only: true,
        ..Options::default()
    });
    assert!(has_code(&analysis, "script.unknown_call"));
    assert!(has_code(&analysis, "script.arity_mismatch"));
    let script = analysis.script.as_ref().unwrap();
    let unknown: Vec<&str> = script
        .calls
        .iter()
        .filter(|c| c.kind == "unknown")
        .map(|c| c.target.as_str())
        .collect();
    assert!(unknown.contains(&"totally_unknown_cmd"));
    assert_eq!(script.summary.unknown_calls, 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn literals_nodes_keys_templates_and_json_create_are_extracted() {
    let dir = temp_dir("literals");
    let script = write(
        &dir,
        "main.rhai",
        r#"fn on_start() {
    let target = "target";
    get_pos(target);
    set_pos("hero_skill", 1.0, 0.0, 0.0);
    if key_pressed("L") {
        log("toggle");
    }
    combat_create("target", "dummy_red");
    motion_create("hero", "greatsword_hero");
    create_node_json("{\"name\":\"dyn_a\",\"mesh\":\"cube\"}");
}
"#,
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(script),
        script_only: true,
        ..Options::default()
    });
    let script = analysis.script.as_ref().unwrap();
    assert!(script.nodes.referenced.contains(&"target".to_owned()));
    assert!(script.nodes.referenced.contains(&"hero_skill".to_owned()));
    assert!(script.nodes.created.contains(&"dyn_a".to_owned()));
    assert_eq!(script.keys, vec!["L".to_owned()]);
    assert_eq!(script.templates.combat, vec!["dummy_red".to_owned()]);
    assert_eq!(script.templates.motion, vec!["greatsword_hero".to_owned()]);
    let get_pos = script.calls.iter().find(|c| c.target == "get_pos").unwrap();
    assert_eq!(get_pos.literal_args, vec!["target".to_owned()]);
    assert_eq!(analysis.count_severity("error"), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn comments_and_strings_do_not_produce_calls() {
    let dir = temp_dir("comments");
    let script = write(
        &dir,
        "main.rhai",
        r#"// bogus_line_call(1)
/* outer /* nested */ bogus_block_call(2) */
fn on_start() {
    let s = "not_a_call(3) \"escaped\" still_string";
    log(s);
    /* trailing_comment_call(4) */
}
"#,
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(script),
        script_only: true,
        ..Options::default()
    });
    let script = analysis.script.as_ref().unwrap();
    let targets: Vec<&str> = script.calls.iter().map(|c| c.target.as_str()).collect();
    for bogus in [
        "bogus_line_call",
        "bogus_block_call",
        "not_a_call",
        "trailing_comment_call",
    ] {
        assert!(
            !targets.contains(&bogus),
            "不应把 {bogus} 当调用：{targets:?}"
        );
    }
    assert!(targets.contains(&"log"));
    assert_eq!(analysis.count_severity("warn"), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_module_functions_are_classified_and_missing_module_warns() {
    let dir = temp_dir("modules");
    fs::create_dir_all(dir.join("scripts")).unwrap();
    write(
        &dir,
        "scripts/helper.rhai",
        "fn ping(x) {\n    log(\"pong\");\n}\n",
    );
    let main = write(
        &dir,
        "scripts/main.rhai",
        "import \"helper\" as h;\nimport \"ghost\" as g;\nfn on_update(dt) {\n    h::ping(1);\n    unknown_fn();\n}\n",
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(main),
        script_only: true,
        ..Options::default()
    });
    let script = analysis.script.as_ref().unwrap();
    assert_eq!(script.files.len(), 2);
    let helper = script
        .imports
        .iter()
        .find(|i| i.alias == "h")
        .expect("helper import");
    assert!(helper.resolved.is_some());
    assert_eq!(helper.functions, 1);
    let ghost = script.imports.iter().find(|i| i.alias == "g").unwrap();
    assert!(ghost.resolved.is_none());
    assert!(has_code(&analysis, "module.missing"));

    let ping = script.calls.iter().find(|c| c.target == "ping").unwrap();
    assert_eq!(ping.kind, "module_fn");
    assert_eq!(ping.namespace.as_deref(), Some("h"));
    let pong = script
        .calls
        .iter()
        .find(|c| c.target == "log")
        .expect("模块内调用 log");
    assert_eq!(pong.file, "scripts/helper.rhai");
    assert_eq!(pong.caller, "h::ping");
    assert_eq!(pong.kind, "engine");
    assert!(script
        .calls
        .iter()
        .any(|c| c.target == "unknown_fn" && c.kind == "unknown"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dynamic_create_node_json_records_prefix_without_false_unknown_node() {
    let dir = temp_dir("dynamic");
    write(
        &dir,
        "scene.r3e.json",
        r#"{"name":"mini","objects":[{"name":"hero","position":[0.0,0.0,0.0]}]}"#,
    );
    let script = write(
        &dir,
        "main.rhai",
        r#"fn on_start() {
    let i = 0;
    let nm = "item_" + i.to_string();
    create_node_json("{\"name\":\"" + nm + "\"}");
    get_pos("item_3");
    get_pos("missing_node");
}
"#,
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        scene: Some(dir.join("scene.r3e.json")),
        script: Some(script),
        ..Options::default()
    });
    let script = analysis.script.as_ref().unwrap();
    assert!(script.nodes.created_prefixes.contains(&"item_".to_owned()));
    let unknown: Vec<&str> = analysis
        .diagnostics
        .iter()
        .filter(|d| d.code == "node.unknown")
        .map(|d| d.message.as_str())
        .collect();
    assert!(unknown.iter().any(|m| m.contains("missing_node")));
    assert!(
        !unknown.iter().any(|m| m.contains("item_3")),
        "动态前缀创建的节点不应误报：{unknown:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_template_asset_and_scene_validation() {
    let dir = temp_dir("refs");
    fs::create_dir_all(dir.join("assets/combat")).unwrap();
    write(
        &dir,
        "scene.r3e.json",
        r#"{
  "name": "mini",
  "materials": [],
  "objects": [{"name": "hero", "position": [0.0, 0.0, 0.0]}],
  "assets": [{"path": "assets/ghost_model.glb", "spawn": true}]
}"#,
    );
    let script = write(
        &dir,
        "main.rhai",
        r#"fn on_start() {
    combat_create("hero", "not_a_template");
    play_ui_sound_test("assets/ghost_sound.wav");
}
"#,
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        scene: Some(dir.join("scene.r3e.json")),
        script: Some(script),
        ..Options::default()
    });
    let asset_msgs: Vec<&str> = analysis
        .diagnostics
        .iter()
        .filter(|d| d.code == "asset.missing")
        .map(|d| d.message.as_str())
        .collect();
    assert!(asset_msgs.iter().any(|m| m.contains("ghost_model.glb")));
    assert!(asset_msgs.iter().any(|m| m.contains("ghost_sound.wav")));
    assert!(has_code(&analysis, "template.missing"));
    assert!(!has_code(&analysis, "input.scene_parse"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn no_refs_skips_external_resolution() {
    let dir = temp_dir("norefs");
    write(
        &dir,
        "scene.r3e.json",
        r#"{"name":"mini","objects":[{"name":"hero"}],"assets":[{"path":"assets/ghost.glb"}]}"#,
    );
    let script = write(
        &dir,
        "main.rhai",
        "fn on_start() {\n    combat_create(\"hero\", \"missing_template\");\n    get_pos(\"ghost_node\");\n}\n",
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        scene: Some(dir.join("scene.r3e.json")),
        script: Some(script),
        no_refs: true,
        ..Options::default()
    });
    assert!(analysis.refs.templates.is_empty());
    assert!(!has_code(&analysis, "template.missing"));
    assert!(!has_code(&analysis, "asset.missing"));
    assert!(!has_code(&analysis, "node.unknown"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scripts_scan_without_errors_and_produce_expected_diagnostics() {
    let dir = temp_dir("weird");
    let script = write(
        &dir,
        "main.rhai",
        r#"fn on_start() {
    let a = "x";
    let a = a + "y";
    let b = a + 1;
    log(b);
    let arr = ["a", "b"];
    log(arr[0]);
    let n = -2.5;
    log(n.to_string());
}
"#,
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(script),
        script_only: true,
        ..Options::default()
    });
    assert_eq!(analysis.count_severity("error"), 0);
    assert!(!has_code(&analysis, "script.unknown_call"));
    let script = analysis.script.as_ref().unwrap();
    let log_calls: Vec<&r3e_reader::CallSummary> =
        script.calls.iter().filter(|c| c.target == "log").collect();
    assert_eq!(log_calls.len(), 3);
    // 第二次 let 重绑定让 a 退出折叠：b 无法折叠，但不应误报。
    assert!(!has_code(&analysis, "script.arity_mismatch"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bom_script_and_scene_are_accepted() {
    let dir = temp_dir("bom");
    let scene = write(
        &dir,
        "scene.r3e.json",
        "\u{feff}{\"name\":\"bom_scene\",\"objects\":[]}",
    );
    write(
        &dir,
        "scene.rhai",
        "\u{feff}fn on_start() {\n    log(\"hi\");\n}\n",
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        scene: Some(scene),
        ..Options::default()
    });
    assert_eq!(analysis.inputs.script.as_deref(), Some("scene.rhai"));
    assert!(analysis.inputs.companion);
    assert!(analysis.scene.is_some());
    assert!(analysis.script.is_some());
    assert_eq!(analysis.count_severity("error"), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn on_update_heavy_command_is_flagged() {
    let dir = temp_dir("heavy");
    let script = write(
        &dir,
        "main.rhai",
        "fn on_update(dt) {\n    log(\"per frame\");\n}\n",
    );
    let analysis = analyze(&Options {
        root: Some(dir.clone()),
        script: Some(script),
        script_only: true,
        ..Options::default()
    });
    let script = analysis.script.as_ref().unwrap();
    assert!(script.summary.on_update_calls >= 1);
    assert!(!script.calls.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn diagnostics_are_stable_ordered() {
    let a = combat_verify_analysis();
    let codes_a = codes(&a);
    let b = combat_verify_analysis();
    assert_eq!(codes_a, codes(&b));
    let _ = write;
}
