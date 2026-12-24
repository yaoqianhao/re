//! `create_node_json` 的字段保真度（回归）。
//!
//! 旧实现把 JSON 先解析成一整个场景、再从 `Node` 反推回 `ObjectDesc`：`Node` 只存
//! `MeshRef`，资产网格的文本形态是 `asset:<8 位散列>#<序号>`——`AssetId` 本来就已经
//! 是路径的 FNV 散列，这个字符串再交给 `Scene::spawn` 就被当成**路径**二次散列，
//! 于是脚本建出来的资产物件永远指向一个不存在的资产、画不出来。
//!
//! 现在直接 `serde_json` 反序列化成 `ObjectDesc`（字段口径 = 场景文件 `objects`），
//! 本文件锁住两件事：资产网格路径原样进场景、场景文件里能写的字段都能写进去。

use r3e_physics::PhysicsFacade;
use std::cell::RefCell;
use std::rc::Rc;

use r3e_core::{AssetId, InputState, MeshRef, Scene};
use r3e_doc::Document;
use r3e_physics::Physics;
use r3e_script::ScriptHost;

struct Fixture {
    scene: Rc<RefCell<Document>>,
    host: ScriptHost,
}

fn fixture() -> Fixture {
    let scene = Rc::new(RefCell::new(Document::new(Scene::new())));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let host = ScriptHost::new(scene.clone(), PhysicsFacade::wrap(physics), input);
    Fixture { scene, host }
}

impl Fixture {
    fn run(&mut self, src: &str) {
        let _ = self
            .host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"));
    }
}

/// 资产网格必须**原样**进场景：`MeshRef` 与「同一路径解析一次」逐位相同。
#[test]
fn create_node_json_keeps_asset_mesh_path() {
    let mut f = fixture();
    f.run(r#"create_node_json("{\"name\":\"box\",\"mesh\":\"asset:assets/Box.glb#0\"}");"#);

    let scene = f.scene.borrow();
    let node = scene.find("box").expect("物件应当建出来");
    let expected = MeshRef::parse("asset:assets/Box.glb#0").expect("路径应可解析");
    assert_eq!(node.mesh, expected, "资产网格被二次散列了");
    assert_eq!(
        node.mesh,
        MeshRef::Asset {
            asset: AssetId::from_path("assets/Box.glb"),
            mesh: 0
        },
        "网格应指向 `assets/Box.glb` 的第 0 个网格"
    );
    assert!(node.mesh.is_asset(), "资产网格不该退化成内置图元");
}

/// 场景文件里能写的字段都要能写进来（旧实现只搬 8 个，其余静默丢弃）。
#[test]
fn create_node_json_carries_scene_file_fields() {
    let mut f = fixture();
    f.run(r#"create_node_json("{\"name\":\"child\",\"mesh\":\"sphere\",\"position\":[1.0,2.0,3.0],\"scale\":[2.0,2.0,2.0],\"color\":[0.1,0.2,0.3,1.0],\"visible\":false,\"hoverable\":false,\"selectable\":false,\"material\":{\"metallic\":0.7,\"roughness\":0.2,\"emissive\":[0.0,0.0,0.0]},\"tags\":[\"prop\"],\"interact_radius\":1.5}");"#);

    let scene = f.scene.borrow();
    let node = scene.find("child").expect("物件应当建出来");
    assert_eq!(node.transform.position.to_array(), [1.0, 2.0, 3.0]);
    assert_eq!(node.transform.scale.to_array(), [2.0, 2.0, 2.0]);
    assert!(!node.visible);
    assert!(!node.hoverable, "hoverable 不该被静默丢弃");
    assert!(!node.selectable, "selectable 不该被静默丢弃");
    let material = node.material.expect("内联材质应当写进节点");
    assert!((material.metallic - 0.7).abs() < 1e-6, "{material:?}");
    assert_eq!(node.tags, vec!["prop".to_string()], "tags 不该被静默丢弃");
    assert_eq!(
        node.interact_radius,
        Some(1.5),
        "interact_radius 不该被静默丢弃"
    );
}

/// 描述不合法时返回 `false`（脚本可据此判断），不 panic、不建半成品。
#[test]
fn create_node_json_rejects_bad_json() {
    let mut f = fixture();
    let ok = f
        .host
        .eval(r#"create_node_json("{\"name\":\"broken\",");"#)
        .expect("解析失败不该 panic")
        .as_bool()
        .expect("应当返回布尔");
    assert!(!ok, "坏 JSON 必须返回 false");
    assert_eq!(f.scene.borrow().len(), 0, "失败的 spawn 不该留下物件");
}
