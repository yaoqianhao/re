use super::*;
use r3e_core::ObjectDesc;

/// 空场景 + 物理/输入句柄的脚本宿主。
fn host() -> (ScriptHost, Rc<RefCell<Document>>) {
    let doc = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    (
        ScriptHost::new(doc.clone(), PhysicsFacade::wrap(physics), input),
        doc,
    )
}

#[test]
fn script_exports_scene_json() {
    let (mut host, scene) = host();
    scene
        .borrow_mut()
        .write(|s| {
            s.spawn(ObjectDesc {
                name: "probe".to_string(),
                ..Default::default()
            })
        })
        .expect("spawn 应成功");

    let json = host
        .eval("scene_json()")
        .expect("scene_json 应可调用")
        .into_string()
        .expect("应返回字符串");
    assert!(json.contains("probe"), "导出的 JSON 应含物件名: {json}");
    assert!(!json.contains("world_normal"), "不应写运行时矩阵缓存");
}

#[test]
fn script_saves_scene_to_disk() {
    let (mut host, scene) = host();
    scene
        .borrow_mut()
        .write(|s| {
            s.spawn(ObjectDesc {
                name: "probe".to_string(),
                ..Default::default()
            })
        })
        .expect("spawn 应成功");

    // Scratch under the cargo target dir: the system Temp folder can deny
    // create/write to the GNU-linked test executables on this machine
    // (same as the nav_ops scratch-dir fix).
    // GNU-linked test executables can be denied Temp writes on this
    // machine; prefer the cargo-provided scratch dir, then fall back
    // to <manifest>/../../target (unit tests don't get the env var).
    let dir = std::env::var("CARGO_TARGET_TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
        })
        .join(format!("r3e-script-save-{}", std::process::id()));
    let path = dir.join("scene_out.json");
    // Rhai 字符串里用正斜杠，避开 Windows 路径反斜杠的转义问题
    let literal = path.display().to_string().replace('\\', "/");
    let ok = host
        .eval(&format!(r#"save_scene("{literal}")"#))
        .expect("save_scene 应可调用")
        .as_bool()
        .expect("应返回 bool");
    assert!(ok, "save_scene 应返回 true");

    let text = std::fs::read_to_string(&path).expect("文件应已落盘");
    assert!(text.contains("probe"), "落盘内容应含物件名: {text}");
    let back = r3e_doc::parse_scene(&text).expect("落盘内容必须能回读");
    assert_eq!(back.len(), 1, "回读后物件数应一致");

    // 清理是卫生动作、不是被测行为：本机删除被同一拦截拒绝时不翻红。
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(&dir);
}
