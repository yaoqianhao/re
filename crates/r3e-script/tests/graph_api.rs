//! 脚本层「行为图事件」绑定的行为测试（B8-D2）。
//!
//! 锁四件事：
//! ① `graph_select(node)` 把选中派发给覆盖该节点的图实例，图里的 `onSelect` 真的执行；
//! ② `graph_hover(node)` 同口径，`graph_hover(-1)` 是「离开」（与 `pick_*` 未命中给 -1
//!    的口径一致）；
//! ③ 非正数 / 不存在的节点返回 false——脚本不必先判节点存在；
//! ④ 没声明图的场景里两条命令都返回 false，不 panic（零迁移）。

use r3e_core::interactivity::Graph;
use r3e_core::{InputState, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::Physics;
use r3e_physics::PhysicsFacade;
use r3e_script::ScriptHost;
use std::cell::RefCell;
use std::rc::Rc;

struct Fixture {
    scene: Rc<RefCell<Document>>,
    host: ScriptHost,
    id: u64,
}

/// 一张「onSelect / onHoverIn / onHoverOut 各写一个开关」的图。
///
/// `pointer/set` 的目标固定是 `/nodes/0/...`，即映射表第 0 项——夹具只登记一个节点。
fn interaction_graph() -> Graph {
    Graph::from_json(&serde_json::json!({
        "types": [
            { "signature": "bool" },
            { "signature": "ref" },
            { "signature": "int" }
        ],
        "declarations": [
            {
                "op": "event/onSelect",
                "extension": "KHR_node_selectability",
                "outputValueSockets": {
                    "selectedNode": { "type": 1 },
                    "controllerIndex": { "type": 2 },
                    "event": { "type": 1 }
                }
            },
            {
                "op": "event/onHoverIn",
                "extension": "KHR_node_hoverability",
                "outputValueSockets": {
                    "hoveredNode": { "type": 1 },
                    "controllerIndex": { "type": 2 },
                    "event": { "type": 1 }
                }
            },
            {
                "op": "event/onHoverOut",
                "extension": "KHR_node_hoverability",
                "outputValueSockets": {
                    "hoveredNode": { "type": 1 },
                    "controllerIndex": { "type": 2 },
                    "event": { "type": 1 }
                }
            },
            { "op": "pointer/set" }
        ],
        "nodes": [
            { "declaration": 0, "configuration": { "nodeIndex": 0 }, "flows": { "out": { "node": 3 } } },
            { "declaration": 1, "configuration": { "nodeIndex": 0 }, "flows": { "out": { "node": 4 } } },
            { "declaration": 2, "flows": { "out": { "node": 5 } } },
            {
                "declaration": 3,
                "configuration": { "pointer": "/nodes/0/extensions/KHR_node_visibility/visible" },
                "values": { "value": { "value": [false], "type": 0 } }
            },
            {
                "declaration": 3,
                "configuration": { "pointer": "/nodes/0/extensions/KHR_node_hoverability/hoverable" },
                "values": { "value": { "value": [false], "type": 0 } }
            },
            {
                "declaration": 3,
                "configuration": { "pointer": "/nodes/0/extensions/KHR_node_hoverability/hoverable" },
                "values": { "value": { "value": [true], "type": 0 } }
            }
        ]
    }))
    .expect("图应可解析")
}

fn fixture(with_graph: bool) -> Fixture {
    let mut scene = Scene::new();
    let id = scene
        .spawn(ObjectDesc {
            name: "cube".into(),
            mesh: Some("cube".into()),
            ..ObjectDesc::default()
        })
        .expect("内置立方体应能生成");
    if with_graph {
        scene.register_graph(
            &interaction_graph(),
            vec![Some(id)],
            vec![None],
            "assets/Box.glb",
        );
    }
    let scene = Rc::new(RefCell::new(Document::new(scene)));
    let physics = Rc::new(RefCell::new(Physics::new()));
    let input = Rc::new(RefCell::new(InputState::default()));
    let host = ScriptHost::new(scene.clone(), PhysicsFacade::wrap(physics), input);
    Fixture { scene, host, id }
}

impl Fixture {
    fn eval(&mut self, src: &str) -> rhai::Dynamic {
        self.host
            .eval(src)
            .unwrap_or_else(|e| panic!("脚本执行失败: {e}\n源码: {src}"))
    }

    fn eval_bool(&mut self, src: &str) -> bool {
        self.eval(src)
            .as_bool()
            .unwrap_or_else(|_| panic!("{src} 应返回布尔"))
    }

    fn node_visible(&self) -> bool {
        self.scene.borrow().get(self.id).expect("节点").visible
    }

    fn node_hoverable(&self) -> bool {
        self.scene.borrow().get(self.id).expect("节点").hoverable
    }
}

#[test]
fn graph_select_and_hover_drive_the_graph() {
    let mut f = fixture(true);
    let id = f.id;

    assert!(
        f.eval_bool(&format!("graph_select({id})")),
        "选中应派发到图"
    );
    assert!(!f.node_visible(), "onSelect 处理器把节点写成了不可见");

    assert!(f.eval_bool(&format!("graph_hover({id})")), "进入应派发到图");
    assert!(!f.node_hoverable(), "onHoverIn 处理器把可悬停写成 false");

    assert!(f.eval_bool("graph_hover(-1)"), "-1 = 离开，派发给全部实例");
    assert!(f.node_hoverable(), "onHoverOut 处理器写回 true");
}

#[test]
fn graph_commands_reject_missing_targets() {
    let mut f = fixture(true);
    assert!(!f.eval_bool("graph_select(-1)"), "非正数视为没有目标");
    assert!(!f.eval_bool("graph_select(0)"));
    assert!(!f.eval_bool("graph_select(9999)"), "不存在的节点返回 false");
    assert!(
        !f.eval_bool("graph_hover(9999)"),
        "不归任何图管的节点返回 false"
    );
    assert!(f.node_visible(), "被拒绝的派发不能改场景");
}

#[test]
fn graph_commands_are_noop_without_any_graph() {
    let mut f = fixture(false);
    let id = f.id;
    assert!(!f.eval_bool(&format!("graph_select({id})")));
    assert!(!f.eval_bool(&format!("graph_hover({id})")));
    assert!(!f.eval_bool("graph_hover(-1)"));
    assert!(f.node_visible() && f.node_hoverable());
}
