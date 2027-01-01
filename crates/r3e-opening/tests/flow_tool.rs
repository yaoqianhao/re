//! 场景流程装配工具（r3e-opening）的集成测试：流程校验、线性时间线、脚本/场景生成、
//! 漂移检查、verify 标记推导与 ffmpeg 文本解析。

use std::path::{Path, PathBuf};

use r3e_opening::engine;
use r3e_opening::flow::{self, Flow, FlowNode, MenuItem, NodeKind};
use r3e_opening::generate;
use r3e_opening::prepare::{self, VideoManifest};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn load_flow(name: &str) -> Flow {
    let path = repo_root().join(flow::flow_rel(name));
    Flow::load(&path).unwrap_or_else(|e| panic!("载入 {} 失败: {e}", path.display()))
}

fn repo_manifests() -> Vec<VideoManifest> {
    vec![prepare::load_manifest(&repo_root(), "rustlogovideo")
        .expect("仓库里应有 rustlogovideo 清单")]
}

fn sample_manifest(audio: &str) -> VideoManifest {
    VideoManifest {
        stem: "demo".to_string(),
        source: "assets/logo/demo.mp4".to_string(),
        source_bytes: 10,
        source_mtime: 20,
        fps: 24.0,
        duration: 2.5,
        frame_count: 60,
        video_width: 1280,
        video_height: 720,
        cell_width: 400,
        cell_height: 225,
        grid_cols: 8,
        grid_rows: 8,
        atlas: "assets/flows/media/demo_atlas.jpg".to_string(),
        atlas_bytes: 123,
        audio: audio.to_string(),
        audio_bytes: if audio.is_empty() { 0 } else { 456 },
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("r3e-opening-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn node<'a>(flow: &'a mut Flow, id: &str) -> &'a mut FlowNode {
    flow.nodes.iter_mut().find(|n| n.id == id).unwrap()
}

#[test]
fn repo_flows_validate_and_generated_files_are_in_sync() {
    let root = repo_root();
    let opening = load_flow("opening");
    assert!(
        opening.validate_all().is_empty(),
        "{:?}",
        opening.validate_all()
    );
    let manifests = repo_manifests();
    let stale = generate::stale_issues(&root, &opening, &manifests);
    assert!(stale.is_empty(), "开场流程生成物漂移: {stale:?}");
    assert!(root.join(flow::script_rel("opening")).is_file());
    assert!(root.join(flow::scene_rel("opening")).is_file());

    let tour = load_flow("tour");
    assert!(tour.validate_all().is_empty(), "{:?}", tour.validate_all());
    let stale = generate::stale_issues(&root, &tour, &[]);
    assert!(stale.is_empty(), "场景串联样例生成物漂移: {stale:?}");
}

#[test]
fn validate_rejects_unknown_targets_and_bad_fields() {
    let mut flow = load_flow("opening");
    node(&mut flow, "logo").next = "nowhere".to_string();
    node(&mut flow, "warning").duration = 0.0;
    node(&mut flow, "menu").items[0].action = "teleport".to_string();
    node(&mut flow, "menu").items.push(MenuItem {
        label: "音效".to_string(),
        action: "toggle_sound".to_string(),
        target: String::new(),
        alt_label: String::new(),
    });
    node(&mut flow, "game").back = "missing".to_string();
    node(&mut flow, "game").next = "menu".to_string();
    flow.entry = "ghost".to_string();
    let issues = flow.validate_all();
    let joined = issues.join("\n");
    assert!(joined.contains("next 指向不存在的节点 nowhere"), "{joined}");
    assert!(joined.contains("duration 必须大于 0"), "{joined}");
    assert!(joined.contains("不支持的菜单动作 teleport"), "{joined}");
    assert!(joined.contains("alt_label"), "{joined}");
    assert!(joined.contains("back 指向不存在的节点 missing"), "{joined}");
    assert!(joined.contains("next 只能指向场景节点"), "{joined}");
    assert!(joined.contains("entry 指向不存在的节点: ghost"), "{joined}");
}

#[test]
fn validate_rejects_bad_name_and_duplicate_ids() {
    let mut flow = load_flow("opening");
    flow.name = "bad name".to_string();
    flow.nodes
        .push(FlowNode::new(NodeKind::Menu, "menu", "重复"));
    let joined = flow.validate_all().join("\n");
    assert!(joined.contains("name 只能含字母/数字/_/-"), "{joined}");
    assert!(joined.contains("节点 id 重复: menu"), "{joined}");
}

#[test]
fn linear_chain_walks_to_first_interactive_node() {
    let opening = load_flow("opening");
    let ids: Vec<&str> = opening
        .linear_chain()
        .iter()
        .map(|n| n.id.as_str())
        .collect();
    assert_eq!(ids, vec!["logo", "warning", "menu"]);
    let tour = load_flow("tour");
    let ids: Vec<&str> = tour.linear_chain().iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, vec!["menu"]);
    let text = opening.format_timeline(&|n| {
        if n.kind == NodeKind::Video {
            Some(5.05)
        } else {
            None
        }
    });
    assert!(text.contains("logo"));
    assert!(text.contains("5.05s"));
    assert!(text.contains("game / settings / logo"));
}

#[test]
fn num_renders_rhai_float_literals() {
    assert_eq!(generate::num(5.05), "5.05");
    assert_eq!(generate::num(4.0), "4.0");
    assert_eq!(generate::num(0.35), "0.35");
    assert_eq!(generate::num(1.0), "1.0");
    assert_eq!(generate::num(f32::NAN), "0.0");
}

#[test]
fn rendered_script_contains_flow_def_and_no_placeholders() {
    let root = repo_root();
    let opening = load_flow("opening");
    let script = generate::render_script(&root, &opening, &repo_manifests()).unwrap();
    assert!(!script.contains("@@"), "模板占位符未替换干净");
    assert!(script.contains("const FLOW_SCENE = \"flow_opening\";"));
    assert!(script.contains("const FLOW_SCENE_PATH = \"assets/flows/opening.scene.json\";"));
    assert!(script.contains("fn flow_def() {"));
    assert!(script.contains("nodes[\"logo\"] = #{ \"kind\": \"video\""));
    assert!(script.contains("\"video\": \"rustlogovideo\""));
    assert!(script.contains("nodes[\"menu\"] = #{ \"kind\": \"menu\""));
    // 音效开关已从主菜单移入设置页：主菜单只剩 goto 项，模板仍保留 toggle_sound 兼容旧流程
    assert!(!script.contains("\"action\": \"toggle_sound\""));
    assert!(script.contains("\"action\": \"goto\""));
    assert!(script.contains("it.action == \"toggle_sound\""));
    assert!(script.contains("nodes[\"settings\"] = #{ \"kind\": \"settings\""));
    assert!(script.contains("\"key\": \"sound\""));
    assert!(script.contains("\"key\": \"volume\""));
    assert!(script.contains("\"key\": \"audio_profile\""));
    assert!(script.contains("\"key\": \"pad_layout\""));
    assert!(script.contains("\"key\": \"bind.confirm\""));
    assert!(script
        .contains("\"choices\": [\"standard\", \"stereo\", \"surround\", \"hifi\", \"bass\"]"));
    assert!(script.contains("\"choices\": [\"xbox\", \"playstation\", \"nintendo\"]"));
    assert!(script.contains("\"marker\": \"r3e-tech-demo\""));
    // P6：设置页空间音频 / HRTF 选项 + 场景节点音源挂载与 A/B HUD
    assert!(script.contains("\"key\": \"spatial\""));
    assert!(script.contains("\"key\": \"hrtf\""));
    assert!(script.contains("\"choices\": [\"builtin\", \"demo\"]"));
    assert!(script.contains("fn start_scene_audio("));
    assert!(script.contains("audio_spatial_attach_node(\"audio_left\""));
    assert!(script.contains("audio_spatial_debug(\"audio_back\")"));
    // P7：设置页反射强度 / 探针开关 + 异频道演示声源与听者频道切换
    assert!(script.contains("\"key\": \"reflection\""));
    assert!(script.contains("\"key\": \"probe\""));
    assert!(script.contains("audio_spatial_attach_node(\"audio_ghost\""));
    assert!(script.contains("audio_spatial_debug(\"audio_ghost\")"));
    assert!(script.contains("audio_spatial_set_listener_channel("));
    assert!(script.contains("audio_spatial_probe_stats()"));
    // P8：新手引导式声学材质推导表弹窗（从引擎实时读取材质表）
    assert!(script.contains("flow_ac_panel"));
    assert!(script.contains("academy_table_text()"));
    assert!(script.contains("material_acoustics(\"brushed_metal\")"));
    assert!(script.contains("acoustics_of(\"ground\")"));
    // 场景节点是暂停菜单：默认隐藏、Esc 等唤出并暂停场景世界；不再有常驻悬浮条
    assert!(script.contains("\"title\": \"游戏暂停\""));
    assert!(script.contains("flow_pause_dim"));
    assert!(script.contains("set_escape_exit(false)"));
    assert!(script.contains("set_world_paused(true)"));
    assert!(script.contains("set_world_paused(false)"));
    assert!(!script.contains("flow_scene_top"));
    assert!(!script.contains("flow_scene_bottom"));
    assert!(script.contains(
        "videos[\"rustlogovideo\"] = #{ \"atlas\": \"assets/flows/media/rustlogovideo_atlas.jpg\""
    ));
    assert!(script.contains("[flow] enter "));
    // 通用解释器的五类节点与关键 API 都必须在模板里出现；片头（intro）类型已取消
    for needle in [
        "fn update_timed(",
        "fn update_menu(",
        "fn update_scene(",
        "fn build_scene_overlay(",
        "fn layout_scene(",
        "fn set_pause_visible(",
        "fn pause_key_pressed(",
        "fn update_settings(",
        "fn build_settings_ui(",
        "fn layout_settings(",
        "fn apply_option(",
        "fn restore_settings(",
        "fn option_cat(",
        "fn visible_options(",
        "fn assign_binding(",
        "fn key_label(",
        "fn option_display(",
        "fn volume_of(",
        "fn scene_back_action(",
        "fn resume_target(",
        "scene_switch(",
        "scene_back(",
        "window_set_size(",
        "set_ssao(",
        "pad_set_layout(",
        "audio_set_profile(",
        "audio_set_enabled(",
        "bind_get(",
        "bind_set(",
        "action_pressed(",
        "input_capture(",
        "settings_set(",
        "set_ui_above_text(true)",
    ] {
        assert!(script.contains(needle), "生成脚本缺少 {needle}");
    }
    assert!(!script.contains("\"kind\": \"intro\""));
    assert!(!script.contains("fn layout_intro("));
    assert!(!script.contains("flow_t_title"));
}

#[test]
fn render_script_escapes_quotes_and_handles_silent_video() {
    let root = temp_root("escape");
    let mut flow = Flow {
        name: "demo".to_string(),
        title: "R3E \"引号\"".to_string(),
        subtitle: "a\\b".to_string(),
        entry: "clip".to_string(),
        nodes: Vec::new(),
    };
    let mut clip = FlowNode::new(NodeKind::Video, "clip", "带\"引号\"的节点");
    clip.source = "assets/logo/demo.mp4".to_string();
    clip.next = "end".to_string();
    let mut end = FlowNode::new(NodeKind::Image, "end", "结束");
    end.image = "assets/logo/warn.png".to_string();
    flow.nodes.push(clip);
    flow.nodes.push(end);
    let script = generate::render_script(&root, &flow, &[sample_manifest("")]).unwrap();
    assert!(script.contains("\"title\": \"R3E \\\"引号\\\"\""));
    assert!(script.contains("\"subtitle\": \"a\\\\b\""));
    assert!(script.contains("nodes[\"clip\"] = #{ \"kind\": \"video\""));
    assert!(script.contains("\"audio\": \"\""));
    assert!(script.contains("\"duration\": 2.5"));
}

#[test]
fn render_flow_def_requires_manifest_for_video_nodes() {
    let root = repo_root();
    let opening = load_flow("opening");
    let err = generate::render_script(&root, &opening, &[]).unwrap_err();
    assert!(err.contains("缺少清单"), "{err}");
    assert!(err.contains("rustlogovideo.video.json"), "{err}");
}

#[test]
fn render_scene_uses_flow_scene_name() {
    let tour = load_flow("tour");
    let text = generate::render_scene(&tour).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["name"], "flow_tour");
    assert_eq!(value["objects"].as_array().unwrap().len(), 0);
    let opening = load_flow("opening");
    let value: serde_json::Value =
        serde_json::from_str(&generate::render_scene(&opening).unwrap()).unwrap();
    assert_eq!(value["name"], "flow_opening");
}

#[test]
fn marker_for_scene_reads_scene_name() {
    let root = repo_root();
    assert_eq!(
        generate::marker_for_scene(&root, "assets/scene.json"),
        "r3e-tech-demo"
    );
    assert_eq!(
        generate::marker_for_scene(&root, "assets/scene_anim.json"),
        "r3e-anim-demo"
    );
    assert_eq!(
        generate::marker_for_scene(&root, "assets/no_such_scene.json"),
        "no_such_scene"
    );
}

#[test]
fn expected_markers_follow_flow_chain() {
    let opening = load_flow("opening");
    assert_eq!(
        engine::expected_markers(&opening),
        vec![
            "[flow] enter logo kind=video",
            "[flow] enter warning kind=image",
            "[flow] enter menu kind=menu",
        ]
    );
    let tour = load_flow("tour");
    assert_eq!(
        engine::expected_markers(&tour),
        vec!["[flow] enter menu kind=menu"]
    );
}

#[test]
fn verify_frames_covers_timeline_with_margin() {
    let opening = load_flow("opening");
    let manifests = repo_manifests();
    let duration = manifests[0].duration;
    let expect = (((duration as f64) + 4.0) * 60.0).ceil() as u64 + 40;
    assert_eq!(engine::verify_frames(&opening, &manifests), expect);
    let tour = load_flow("tour");
    assert_eq!(engine::verify_frames(&tour, &[]), 40);
}

#[test]
fn check_markers_must_appear_in_order() {
    let markers: Vec<String> = ["enter a", "enter b", "enter c"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (reached, missing) = engine::check_markers(&markers, "x enter a y enter b z enter c");
    assert_eq!(reached.len(), 3);
    assert!(missing.is_empty());
    // 每个标记只在「上一个命中位置之后」的文本里找：c 排到了 b 后面就永远追不上
    let (reached, missing) = engine::check_markers(&markers, "enter a enter c enter b");
    assert_eq!(reached, vec!["enter a".to_string(), "enter b".to_string()]);
    assert_eq!(missing, vec!["enter c".to_string()]);
    let (reached, missing) = engine::check_markers(&markers, "nothing");
    assert!(reached.is_empty());
    assert_eq!(missing.len(), 3);
}

#[test]
fn build_is_idempotent_and_reports_drift() {
    let root = temp_root("build");
    let mut flow = load_flow("opening");
    let manifests = repo_manifests();
    let first = generate::build(&root, &flow, &manifests).unwrap();
    assert!(first.script_changed && first.scene_changed);
    assert_eq!(first.script_path, "scripts/flow_opening.rhai");
    assert_eq!(first.scene_path, "assets/flows/opening.scene.json");
    let second = generate::build(&root, &flow, &manifests).unwrap();
    assert!(!second.script_changed && !second.scene_changed);
    assert!(generate::stale_issues(&root, &flow, &manifests).is_empty());

    // 改了流程却没重新生成 → 报漂移
    flow.title = "R3E 改".to_string();
    let stale = generate::stale_issues(&root, &flow, &manifests);
    assert_eq!(stale.len(), 1, "{stale:?}");
    assert!(stale[0].contains("scripts/flow_opening.rhai"), "{stale:?}");
    let third = generate::build(&root, &flow, &manifests).unwrap();
    assert!(third.script_changed && !third.scene_changed);
    assert!(generate::stale_issues(&root, &flow, &manifests).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ffmpeg_text_parsers_handle_real_probe_output() {
    let text = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'rustlogovideo.mp4':\n  \
        Duration: 00:00:05.05, start: 0.000000, bitrate: 1234 kb/s\n  \
        Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709), 3840x2160, 1234 kb/s, 24 fps, 24 tbr, 24k tbn (default)\n";
    assert_eq!(prepare::parse_video_stream(text), Some((3840, 2160, 24.0)));
    assert!((prepare::parse_duration(text).unwrap() - 5.05).abs() < 1e-4);
    let progress = "frame=   12 fps=0.0 q=0.0 size=0kB\nframe=  121 fps=120 q=-1.0 Lsize=0kB";
    assert_eq!(prepare::parse_last_frame_count(progress), Some(121));
    let ntsc = "Stream #0:0: Video: h264, yuv420p, 1920x1080, 30000/1001 fps, 29.97 tbr";
    assert_eq!(
        prepare::parse_video_stream(ntsc),
        Some((1920, 1080, 30000.0 / 1001.0))
    );
    // 十六进制编解码标签不能被当成分辨率
    let hex_only = "Stream #0:0: Video: h264 (avc1 / 0x31637661), 1280x720, 25 fps";
    assert_eq!(
        prepare::parse_video_stream(hex_only),
        Some((1280, 720, 25.0))
    );
}

#[test]
fn atlas_grid_covers_all_frames() {
    assert_eq!(prepare::grid_for(121), (11, 11));
    assert_eq!(prepare::grid_for(1), (1, 1));
    assert_eq!(prepare::grid_for(10), (4, 3));
    assert_eq!(prepare::grid_for(16), (4, 4));
    for n in [1u32, 2, 7, 25, 60, 121, 300] {
        let (cols, rows) = prepare::grid_for(n);
        assert!(cols * rows >= n, "n={n} cols={cols} rows={rows}");
        assert!(
            (cols - 1) * rows < n,
            "n={n} 网格过宽 cols={cols} rows={rows}"
        );
    }
    assert_eq!(prepare::fmt_ff_num(24.0), "24");
    assert_eq!(prepare::fmt_ff_num(29.97), "29.970");
}

#[test]
fn ffmpeg_lookup_prefers_explicit_path() {
    assert_eq!(
        prepare::find_ffmpeg(Some("C:/tools/ffmpeg.exe")).unwrap(),
        "C:/tools/ffmpeg.exe"
    );
    assert_eq!(prepare::find_ffmpeg(Some("  ffmpeg  ")).unwrap(), "ffmpeg");
    assert!(prepare::find_ffmpeg(Some("   ")).is_err());
}

#[test]
fn menu_item_defaults_and_node_kind_defaults() {
    let item: MenuItem = serde_json::from_str(r#"{"label":"开始"}"#).unwrap();
    assert_eq!(item.action, "goto");
    assert!(item.target.is_empty() && item.alt_label.is_empty());

    let scene = FlowNode::new(NodeKind::Scene, "s1", "场景");
    assert_eq!(scene.scene, "assets/scene.json");
    // 场景节点默认字段是暂停菜单配置（默认隐藏，Esc / Start 唤出并暂停场景世界）
    assert_eq!(scene.title, "游戏暂停");
    assert!(scene.hint.contains("Esc"));
    assert_eq!(scene.back_label, "返回主菜单");
    assert_eq!(scene.next_label, "下一场景");
    assert!(scene.next.is_empty());

    let mut node = FlowNode::new(NodeKind::Image, "i1", "图");
    assert_eq!(node.image, "assets/logo/warn.png");
    node.set_kind(NodeKind::Menu);
    assert_eq!(node.kind, NodeKind::Menu);
    assert_eq!(node.background, "assets/logo/rust.webp");
    assert_eq!(node.id, "i1");
    // 片头（intro）类型已从节点类型表移除，旧 JSON 反序列化直接报错
    assert_eq!(NodeKind::ALL.len(), 5);
    assert!(NodeKind::ALL.iter().all(|k| k.label() != "片头"));
    assert!(serde_json::from_str::<NodeKind>("\"intro\"").is_err());

    let settings = FlowNode::new(NodeKind::Settings, "set", "设置");
    assert_eq!(settings.title, "设置");
    assert_eq!(settings.back_label, "返回主菜单");
    assert_eq!(settings.options.len(), flow::SETTING_KEYS.len());
    let keys: Vec<&str> = settings.options.iter().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, flow::SETTING_KEYS.to_vec());
    let pad = settings
        .options
        .iter()
        .find(|o| o.key == "pad_layout")
        .unwrap();
    assert_eq!(pad.choices, vec!["xbox", "playstation", "nintendo"]);
    let profile = settings
        .options
        .iter()
        .find(|o| o.key == "audio_profile")
        .unwrap();
    assert_eq!(profile.choices, flow::AUDIO_PROFILES.to_vec());
    let bind = settings
        .options
        .iter()
        .find(|o| o.key == "bind.confirm")
        .unwrap();
    assert!(bind.choices.is_empty(), "绑定行没有固定候选值");
    assert!(flow::is_binding_key("bind.confirm"));
    assert!(flow::is_binding_key("bind.right"));
    assert!(!flow::is_binding_key("bind.ghost"));
    assert!(!flow::is_binding_key("pad_layout"));
    assert!(flow::option_choices_for("nope").is_empty());
}

#[test]
fn validate_rejects_bad_settings_options() {
    let mut flow = load_flow("opening");
    let set = node(&mut flow, "settings");
    set.back = "missing".to_string();
    set.options[0].choices = vec!["640x480".to_string(), "1280x720".to_string()];
    set.options[1].key = "shader_quality".to_string();
    set.options[2].choices = vec!["on".to_string()];
    set.options[4].key = "pad_layout".to_string();
    set.options[5].key = "bind.ghost".to_string();
    let joined = flow.validate_all().join("\n");
    assert!(joined.contains("back 指向不存在的节点 missing"), "{joined}");
    assert!(joined.contains("值 `640x480` 不支持"), "{joined}");
    assert!(joined.contains("key `shader_quality` 不支持"), "{joined}");
    assert!(joined.contains("key `bind.ghost` 不支持"), "{joined}");
    assert!(joined.contains("至少需要 2 个可选值"), "{joined}");
    assert!(joined.contains("key `pad_layout` 重复"), "{joined}");
}
