use super::*;
use crate::scene::ObjectDesc;

fn scene_with(names: &[&str]) -> Scene {
    let mut scene = Scene::new();
    scene.name = "test".to_string();
    for n in names {
        scene
            .spawn(ObjectDesc {
                name: (*n).to_string(),
                ..Default::default()
            })
            .expect("spawn 应成功");
    }
    scene
}

fn entry(name: &str, node: &str) -> StackEntry {
    StackEntry::capture(name, format!("{name}.json"), &scene_with(&[node]))
}

// ---------- 运行时快照 ----------

#[test]
fn snapshot_defaults_match_fresh_scene() {
    let scene = Scene::new();
    let snap = RuntimeSnapshot::capture(&scene);
    assert_eq!(snap.version, SNAPSHOT_VERSION);
    assert!(snap.text_enabled && snap.ui_enabled && snap.lights_enabled);
    assert!(!snap.ui_above_text);
    assert!(snap.anims.is_empty(), "无动画实例时不该凭空造");
    assert_eq!(snap, RuntimeSnapshot::default(), "抓取口径应与缺省一致");
}

#[test]
fn snapshot_round_trips_through_json() {
    let mut scene = scene_with(&["a"]);
    scene.time = 12.5;
    scene.frame = 750;
    scene.text_enabled = false;
    scene.ui_above_text = true;
    let snap = RuntimeSnapshot::capture(&scene);
    let text = serde_json::to_string(&snap).expect("序列化");
    let back: RuntimeSnapshot = serde_json::from_str(&text).expect("反序列化");
    assert_eq!(snap, back);
}

#[test]
fn snapshot_apply_overrides_flags_and_time() {
    let mut scene = scene_with(&["a"]);
    let snap = RuntimeSnapshot {
        version: SNAPSHOT_VERSION,
        time: 3.5,
        frame: 210,
        text_enabled: false,
        ui_enabled: false,
        lights_enabled: false,
        ui_above_text: true,
        anims: Vec::new(),
    };
    let restored = snap.apply(&mut scene);
    assert_eq!(restored, 0, "没有动画实例时恢复数为 0");
    assert_eq!(scene.time, 3.5);
    assert_eq!(scene.frame, 210);
    assert!(!scene.text_enabled && !scene.ui_enabled && !scene.lights_enabled);
    assert!(scene.ui_above_text);
}

#[test]
fn snapshot_apply_skips_unknown_anim_instances() {
    let mut scene = scene_with(&["a"]);
    let snap = RuntimeSnapshot {
        anims: vec![AnimRuntime {
            name: "ghost/walk".to_string(),
            time: 1.0,
            speed: 1.0,
            playing: true,
        }],
        ..RuntimeSnapshot::default()
    };
    assert_eq!(snap.apply(&mut scene), 0, "名字匹配不上应静默跳过");
}

#[test]
fn snapshot_rejects_future_version() {
    let snap = RuntimeSnapshot {
        version: SNAPSHOT_VERSION + 1,
        ..RuntimeSnapshot::default()
    };
    assert!(!snap.is_compatible());
}

// ---------- 存档 ----------

#[test]
fn archive_captures_source_and_runtime() {
    let mut scene = scene_with(&["hero"]);
    scene.time = 9.0;
    let archive = SceneArchive::from_scene(&scene);
    assert_eq!(archive.format, ARCHIVE_FORMAT);
    assert_eq!(archive.version, ARCHIVE_VERSION);
    assert_eq!(archive.scene.objects.len(), 1);
    assert_eq!(archive.runtime.expect("默认带快照").time, 9.0);
}

#[test]
fn archive_data_only_omits_runtime() {
    let scene = scene_with(&["hero"]);
    let archive = SceneArchive::data_only(&scene);
    assert!(archive.runtime.is_none());
    let text = archive.to_json_pretty().expect("序列化");
    assert!(
        !text.contains("\"runtime\""),
        "只要数据时不该写出 runtime 段:\n{text}"
    );
}

#[test]
fn archive_round_trip_restores_scene_and_clock() {
    let mut scene = scene_with(&["hero", "floor"]);
    scene.time = 4.25;
    scene.frame = 255;
    scene.text_enabled = false;
    let archive = SceneArchive::from_scene(&scene);
    let text = archive.to_json_pretty().expect("序列化");

    let back = SceneArchive::from_json_str(&text).expect("反序列化");
    let (rebuilt, restored) = back.build_scene().expect("重建场景");
    assert_eq!(rebuilt.len(), 2, "物件数应一致");
    assert_eq!(rebuilt.time, 4.25, "运行时时间应恢复");
    assert_eq!(rebuilt.frame, 255);
    assert!(!rebuilt.text_enabled);
    assert_eq!(restored, 0, "无动画实例");
}

#[test]
fn archive_accepts_raw_scene_file() {
    let src = scene_with(&["solo"]).to_json_string().expect("序列化场景");
    let archive = SceneArchive::from_json_str(&src).expect("裸场景文件应被接受");
    assert!(archive.runtime.is_none(), "裸场景没有运行时快照");
    assert_eq!(archive.scene.objects.len(), 1);
}

#[test]
fn archive_rejects_future_version_and_bad_json() {
    let src = format!(
        "{{\"format\":\"{ARCHIVE_FORMAT}\",\"version\":{},\"scene\":{{}}}}",
        ARCHIVE_VERSION + 1
    );
    let err = SceneArchive::from_json_str(&src).expect_err("高版本应被拒");
    assert!(err.contains("存档版本"), "{err}");

    assert!(SceneArchive::from_json_str("not json").is_err());
    assert!(
        SceneArchive::from_json_str("[1,2]").is_err(),
        "顶层必须对象"
    );
}

#[test]
fn archive_save_and_load_round_trip_on_disk() {
    let scene = scene_with(&["disk"]);
    let archive = SceneArchive::from_scene(&scene);
    let dir = crate::test_scratch_dir("r3e-archive");
    let path = dir.join("nested/slot1.json");
    archive.save_to_path(&path).expect("写盘");
    let back = SceneArchive::load_path(&path).expect("读盘");
    assert_eq!(
        back.to_json_pretty().expect("序列化"),
        archive.to_json_pretty().expect("序列化"),
        "落盘往返必须等价"
    );
    assert_eq!(back.scene.objects.len(), archive.scene.objects.len());

    // 清理是卫生动作、不是被测行为：本机对测试进程的删除系统调用返回 os error 5
    // （见 `.cargo/config.toml`），清理失败不能把「落盘往返已验过」翻成红。
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- 栈 ----------

#[test]
fn stack_starts_empty() {
    let stack = SceneStack::new();
    assert_eq!(stack.depth(), 0);
    assert!(stack.is_empty());
    assert_eq!(stack.current_index(), None);
    assert!(stack.current().is_none());
}

#[test]
fn stack_push_makes_new_entry_current() {
    let mut stack = SceneStack::new();
    assert_eq!(stack.push(entry("main", "menu")), 0);
    assert_eq!(stack.push(entry("level1", "hero")), 1);
    assert_eq!(stack.depth(), 2);
    assert_eq!(stack.current_index(), Some(1));
    assert_eq!(stack.current().expect("有当前层").name, "level1");
}

#[test]
fn stack_back_and_forward_move_cursor_only() {
    let mut stack = SceneStack::new();
    stack.push(entry("main", "menu"));
    stack.push(entry("level1", "hero"));

    assert_eq!(stack.back().expect("可回退").name, "main");
    assert_eq!(stack.depth(), 2, "回退不删层");
    assert_eq!(stack.back(), None, "已在最老层");

    assert_eq!(stack.forward().expect("可前进").name, "level1");
    assert_eq!(stack.forward(), None, "已是最新层");
}

#[test]
fn stack_push_after_back_truncates_forward_branch() {
    let mut stack = SceneStack::new();
    stack.push(entry("main", "menu"));
    stack.push(entry("level1", "hero"));
    stack.back();
    stack.push(entry("settings", "ui"));
    assert_eq!(stack.names(), vec!["main", "settings"], "前进分支被截断");
    assert_eq!(stack.current_index(), Some(1));
}

#[test]
fn stack_drops_oldest_entry_beyond_limit() {
    let mut stack = SceneStack::new();
    for i in 0..(MAX_SCENE_STACK + 3) {
        stack.push(entry(&format!("s{i}"), "n"));
    }
    assert_eq!(stack.depth(), MAX_SCENE_STACK, "超限丢最老");
    assert_eq!(stack.current_index(), Some(MAX_SCENE_STACK - 1));
    assert_eq!(stack.entries()[0].name, "s3", "最早三层被丢弃");
}

#[test]
fn stack_find_searches_backwards_from_current() {
    let mut stack = SceneStack::new();
    stack.push(entry("main", "menu"));
    stack.push(entry("level1", "hero"));
    stack.push(entry("level2", "hero"));
    stack.push(entry("main", "menu"));
    assert_eq!(stack.find("main"), Some(3), "当前层的同名项优先");

    stack.back();
    stack.back();
    assert_eq!(stack.find("main"), Some(0), "回退后找到更早的同名层");
    assert_eq!(stack.find("level2"), None, "当前之后的不算历史");
    assert_eq!(stack.switch_by_name("main").expect("可切").name, "main");
    assert_eq!(stack.current_index(), Some(0));
    assert_eq!(stack.switch_by_name("nope"), None);
}

#[test]
fn stack_jump_rejects_out_of_range() {
    let mut stack = SceneStack::new();
    stack.push(entry("main", "menu"));
    assert!(stack.jump(1).is_none());
    assert_eq!(stack.jump(0).expect("合法层号").name, "main");
}

#[test]
fn stack_pop_current_moves_cursor_to_previous() {
    let mut stack = SceneStack::new();
    stack.push(entry("main", "menu"));
    stack.push(entry("level1", "hero"));
    let popped = stack.pop_current().expect("弹出一层");
    assert_eq!(popped.name, "level1");
    assert_eq!(stack.depth(), 1);
    assert_eq!(stack.current_index(), Some(0));

    stack.pop_current();
    assert_eq!(stack.depth(), 0);
    assert_eq!(stack.current_index(), None, "空栈没有当前层");
    assert!(stack.pop_current().is_none());
}

#[test]
fn stack_unique_name_appends_suffix() {
    let mut stack = SceneStack::new();
    assert_eq!(stack.unique_name("main"), "main");
    stack.push(entry("main", "menu"));
    assert_eq!(stack.unique_name("main"), "main#2");
    stack.push(entry("main#2", "menu"));
    assert_eq!(stack.unique_name("main"), "main#3");
    assert_eq!(stack.unique_name("   "), "scene", "空名有兜底");
}

#[test]
fn stack_entry_capture_keeps_source_and_runtime() {
    let mut scene = scene_with(&["solo"]);
    scene.time = 1.5;
    let captured = StackEntry::capture("lv", "lv.json", &scene);
    assert_eq!(captured.name, "lv");
    assert_eq!(captured.path, "lv.json");
    assert_eq!(captured.runtime.time, 1.5);

    let back = Scene::from_json_str(&captured.source).expect("源文本必须可回读");
    assert_eq!(back.len(), 1, "源文本应带上物件");
    assert_eq!(back.time, 0.0, "源文本按对称口径不写运行时时间");
}

#[test]
fn stack_clear_resets_everything() {
    let mut stack = SceneStack::new();
    stack.push(entry("main", "menu"));
    stack.clear();
    assert!(stack.is_empty());
    assert_eq!(stack.current_index(), None);
}

// ---------- 场景命令 ----------

#[test]
fn command_labels_are_stable() {
    assert_eq!(SceneCommand::switch("a.json").label(), "scene.switch");
    assert_eq!(SceneCommand::back().label(), "scene.back");
    assert_eq!(
        SceneCommand::save_archive(None).label(),
        "scene.archive.save"
    );
    assert_eq!(
        SceneCommand::load_archive("slot.json").label(),
        "scene.archive.load"
    );
    assert_eq!(
        SceneCommand::particle_set_dissolve(2, 0.4, None).label(),
        "particle.set_dissolve"
    );
}

#[test]
fn particle_dissolve_command_is_a_verbatim_envelope() {
    assert_eq!(
        SceneCommand::particle_set_dissolve(3, 0.75, Some(0.12)),
        SceneCommand::ParticleSetDissolve {
            index: 3,
            amount: 0.75,
            edge: Some(0.12)
        }
    );
    assert!(SceneCommand::particle_set_dissolve(0, 0.5, None).is_world_change());
}

#[test]
fn command_path_follows_variant() {
    assert_eq!(SceneCommand::switch("a.json").path(), Some("a.json"));
    assert_eq!(SceneCommand::back().path(), None);
    assert_eq!(SceneCommand::save_archive(None).path(), None);
    assert_eq!(
        SceneCommand::save_archive(Some("slot.json".into())).path(),
        Some("slot.json")
    );
    assert_eq!(
        SceneCommand::load_archive("slot.json").path(),
        Some("slot.json")
    );
}

#[test]
fn only_save_archive_is_not_a_world_change() {
    assert!(SceneCommand::switch("a.json").is_world_change());
    assert!(SceneCommand::back().is_world_change());
    assert!(SceneCommand::load_archive("slot.json").is_world_change());
    assert!(!SceneCommand::save_archive(None).is_world_change());
    assert!(!SceneCommand::save_archive(Some("slot.json".into())).is_world_change());
}

#[test]
fn command_carries_text_verbatim() {
    // 命令只是信封：不做 trim、不做规范化，路径语义留给宿主（相对路径按 cwd 解析）。
    let cmd = SceneCommand::switch("  scenes/a.json  ");
    assert_eq!(cmd.path(), Some("  scenes/a.json  "));
    assert_eq!(
        cmd,
        SceneCommand::Switch {
            path: "  scenes/a.json  ".into()
        }
    );
}

#[test]
fn capture_current_refreshes_only_the_top() {
    let mut stack = SceneStack::new();
    assert!(!stack.capture_current(&Scene::new()), "空栈没有可刷新的层");

    stack.push(StackEntry::capture("a", "a.json", &Scene::new()));
    stack.push(StackEntry::capture("b", "b.json", &Scene::new()));

    let mut live = Scene::new();
    live.name = "b-live".into();
    live.frame = 42;
    assert!(stack.capture_current(&live));

    assert_eq!(stack.depth(), 2);
    assert_eq!(stack.current_index(), Some(1));
    let top = stack.current().expect("当前层应存在");
    assert!(top.source.contains("b-live"), "层里应存下改名后的现状");
    assert_eq!(top.runtime.frame, 42);
    // 上一层不受影响
    assert!(!stack.entries()[0].source.contains("b-live"));
}
