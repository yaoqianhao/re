//! `KHR_materials_variants` 的脚本入口（B6 收尾的最后一层）。
//!
//! 导入期登记名字表、core 侧 `Scene::select_material_variant` 负责换材质，
//! 这段脚本 API 是两者之间唯一的落点。判据守四件事：
//!
//! 1. **寻址按资产路径**且与装配期同源（`AssetId::from_path` 归一化大小写 / 斜杠），
//!    脚本里写 `Models/Shoe.gltf` 与 `models/shoe.gltf` 必须命中同一份变体表；
//! 2. **返回值的语义**：选成功 = `true`，名字不存在 = `false` **且保持原选择**
//!    （不能悄悄回落到默认材质）；
//! 3. **读回**：`selected_material_variant` 在未选时是空串、选了之后是变体名；
//! 4. **越界 / 空参数**一律拒绝，不写场景（脚本每帧调用也不该把状态搅乱）。

use super::*;
use rhai::Array;

fn host() -> (ScriptHost, Rc<RefCell<Document>>) {
    let doc = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    (
        ScriptHost::new(doc.clone(), PhysicsFacade::wrap(physics), input),
        doc,
    )
}

const PATH: &str = "models/MaterialsVariantsShoe.gltf";

fn with_variants(doc: &Rc<RefCell<Document>>) {
    let asset = r3e_core::AssetId::from_path(PATH);
    doc.borrow_mut().write(|scene| {
        scene.register_material_variants(asset, vec!["midnight".into(), "beach".into()])
    });
}

fn eval<T: Clone + 'static>(host: &mut ScriptHost, src: &str) -> T {
    let result = host
        .eval(src)
        .unwrap_or_else(|e| panic!("`{src}` 执行失败: {e}"));
    match result.try_cast::<T>() {
        Some(value) => value,
        None => panic!("`{src}` 的返回类型不对"),
    }
}

#[test]
fn lists_and_selects_by_path() {
    let (mut host, doc) = host();
    with_variants(&doc);

    // 名字表与顺序就是下标含义
    let names: Array = eval(&mut host, &format!(r#"material_variants("{PATH}")"#));
    assert_eq!(names.len(), 2);
    assert_eq!(names[0].to_string(), "midnight");
    assert_eq!(names[1].to_string(), "beach");

    // 路径归一化：大小写与 `./` 前缀都能命中同一份表
    let alt: Array = eval(
        &mut host,
        r#"material_variants("./MODELS/Materialsvariantsshoe.gltf")"#,
    );
    assert_eq!(alt.len(), 2, "路径归一化后必须命中同一份表");

    // 未选时读回空串
    let empty: String = eval(
        &mut host,
        &format!(r#"selected_material_variant("{PATH}")"#),
    );
    assert!(empty.is_empty(), "未选时应返回空串，实际 `{empty}`");

    let ok: bool = eval(
        &mut host,
        &format!(r#"select_material_variant("{PATH}", "beach")"#),
    );
    assert!(ok);
    let asset = r3e_core::AssetId::from_path(PATH);
    assert_eq!(doc.borrow().selected_material_variant(asset), Some(1));
    let current: String = eval(
        &mut host,
        &format!(r#"selected_material_variant("{PATH}")"#),
    );
    assert_eq!(current, "beach");
}

#[test]
fn unknown_name_fails_without_clearing_the_selection() {
    let (mut host, doc) = host();
    with_variants(&doc);
    let _: bool = eval(
        &mut host,
        &format!(r#"select_material_variant("{PATH}", "midnight")"#),
    );

    let bad: bool = eval(
        &mut host,
        &format!(r#"select_material_variant("{PATH}", "no-such-variant")"#),
    );
    assert!(!bad, "名字不存在必须返回 false");
    let asset = r3e_core::AssetId::from_path(PATH);
    assert_eq!(
        doc.borrow().selected_material_variant(asset),
        Some(0),
        "失败不能清空原选择（静默回落到默认材质比『没生效』更难查）"
    );
}

#[test]
fn index_selection_and_clearing() {
    let (mut host, doc) = host();
    with_variants(&doc);

    let ok: bool = eval(
        &mut host,
        &format!(r#"select_material_variant_index("{PATH}", 1)"#),
    );
    assert!(ok);
    let asset = r3e_core::AssetId::from_path(PATH);
    assert_eq!(doc.borrow().selected_material_variant(asset), Some(1));

    // 越界拒绝，且不改已有选择
    let out_of_range: bool = eval(
        &mut host,
        &format!(r#"select_material_variant_index("{PATH}", 5)"#),
    );
    assert!(!out_of_range);
    assert_eq!(doc.borrow().selected_material_variant(asset), Some(1));

    // 清除后回到「未选」
    let cleared: bool = eval(&mut host, &format!(r#"clear_material_variant("{PATH}")"#));
    assert!(cleared);
    assert_eq!(doc.borrow().selected_material_variant(asset), None);
    // 已经空的时候再清返回 false（没有可清的选择）
    let again: bool = eval(&mut host, &format!(r#"clear_material_variant("{PATH}")"#));
    assert!(!again);
}

#[test]
fn assets_without_variants_look_empty() {
    let (mut host, doc) = host();
    with_variants(&doc);
    let unknown = "models/NotImported.gltf";
    let names: Array = eval(&mut host, &format!(r#"material_variants("{unknown}")"#));
    assert!(names.is_empty(), "没有变体表应返回空数组");
    let ok: bool = eval(
        &mut host,
        &format!(r#"select_material_variant("{unknown}", "night")"#),
    );
    assert!(!ok, "资产没登记变体时选择必须失败");
    let current: String = eval(
        &mut host,
        &format!(r#"selected_material_variant("{unknown}")"#),
    );
    assert!(current.is_empty());
    // 空参数不该 panic，也不该写场景
    let empty: bool = eval(&mut host, r#"select_material_variant("", "night")"#);
    assert!(!empty);
}
