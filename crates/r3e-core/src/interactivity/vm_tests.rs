//! `vm` 的执行契约测试。
//!
//! 用 `#[path]` 挂在 `vm` 的子模块里（见 `vm.rs` 末尾），所以 `use super::*`
//! 拿到的是 `vm` 的内部符号 —— 测试要直接读私有状态（如 `out_value`）才算钉住了
//! 求值顺序，而不是只断言「没崩」。
use super::*;
use crate::interactivity::host::RecordingHost;
use serde_json::json;

fn graph(j: serde_json::Value) -> Graph {
    Graph::from_json(&j).expect("图应可解析")
}

#[test]
fn sequence_runs_in_socket_order() {
    // `flow/sequence` 的两个出口按 id 字典序激活：先 "a"（写 1），再 "b"（写 2），
    // 所以最终值是后者 —— 顺序错了就会读到 [1,1,1]。
    let g = graph(json!({
        "types": [{ "signature": "float3" }],
        "declarations": [
            { "op": "event/onStart" },
            { "op": "flow/sequence" },
            { "op": "pointer/set" }
        ],
        "nodes": [
            { "declaration": 0, "flows": { "out": { "node": 1 } } },
            { "declaration": 1, "flows": { "a": { "node": 2 }, "b": { "node": 3 } } },
            { "declaration": 2,
              "configuration": { "pointer": "/nodes/0/translation" },
              "values": { "value": { "value": [1, 1, 1], "type": 0 } } },
            { "declaration": 2,
              "configuration": { "pointer": "/nodes/0/translation" },
              "values": { "value": { "value": [2, 2, 2], "type": 0 } } }
        ]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    vm.start(&mut host);
    assert_eq!(host.nodes[&0].translation, [2.0, 2.0, 2.0]);
}

#[test]
fn branch_selects_true_flow() {
    let g = graph(json!({
        "types": [{ "signature": "bool" }, { "signature": "float3" }],
        "declarations": [
            { "op": "event/onStart" },
            { "op": "flow/branch" },
            { "op": "pointer/set" },
            { "op": "pointer/set" }
        ],
        "nodes": [
            { "declaration": 0, "flows": { "out": { "node": 1 } } },
            { "declaration": 1,
              "values": { "condition": { "value": [true], "type": 0 } },
              "flows": { "true": { "node": 2 }, "false": { "node": 3 } } },
            { "declaration": 2,
              "configuration": { "pointer": "/nodes/0/translation" },
              "values": { "value": { "value": [7, 7, 7], "type": 1 } } },
            { "declaration": 2,
              "configuration": { "pointer": "/nodes/0/translation" },
              "values": { "value": { "value": [9, 9, 9], "type": 1 } } }
        ]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    vm.start(&mut host);
    assert_eq!(host.nodes[&0].translation, [7.0, 7.0, 7.0]);
}

#[test]
fn for_loop_iterates_and_reports_final_index() {
    let g = graph(json!({
        "types": [{ "signature": "int" }],
        "declarations": [{ "op": "event/onStart" }, { "op": "flow/for" }, { "op": "variable/set" }],
        "nodes": [
            { "declaration": 0, "flows": { "out": { "node": 1 } } },
            { "declaration": 1,
              "values": {
                  "startIndex": { "value": [0], "type": 0 },
                  "endIndex": { "value": [5], "type": 0 } },
              "flows": { "loopBody": { "node": 2 } } },
            { "declaration": 2,
              "configuration": { "variables": [0] },
              "values": { "0": { "node": 1, "socket": "index" } } }
        ],
        "variables": [{ "type": 0 }]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    vm.start(&mut host);
    assert_eq!(
        vm.variable(0),
        Some(&Value::Int(4)),
        "循环变量应停在最后一个下标"
    );
}

#[test]
fn delay_fires_after_duration() {
    let g = graph(json!({
        "types": [{ "signature": "float" }, { "signature": "float3" }],
        "declarations": [{ "op": "flow/setDelay" }, { "op": "pointer/set" }],
        "nodes": [
            { "declaration": 0,
              "values": { "duration": { "value": [0.5], "type": 0 } },
              "flows": { "done": { "node": 1 } } },
            { "declaration": 1,
              "configuration": { "pointer": "/nodes/0/translation" },
              "values": { "value": { "value": [5, 5, 5], "type": 1 } } }
        ]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    // 手工激活节点 0 的 in（图里没有 onStart，等价于外部触发）。
    vm.activate_socket(0, "in", &mut host);
    assert!(host.nodes.is_empty(), "延迟未到期不应写入");
    vm.tick(0.4, &mut host);
    assert!(host.nodes.is_empty());
    vm.tick(0.2, &mut host);
    assert_eq!(host.nodes[&0].translation, [5.0, 5.0, 5.0]);
}

#[test]
fn unknown_op_degrades_to_noop_with_warning() {
    let g = graph(json!({
        "declarations": [{ "op": "vendor/doesNothing" }],
        "nodes": [{ "declaration": 0, "flows": {} }]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    vm.activate_socket(0, "in", &mut host);
    assert_eq!(vm.unsupported_ops(), vec!["vendor/doesNothing".to_string()]);
    assert_eq!(vm.warnings.len(), 1);
}

#[test]
fn random_is_stable_for_the_same_graph_and_time() {
    let g = graph(json!({
        "declarations": [{ "op": "math/random" }],
        "nodes": [{ "declaration": 0, "values": {} }]
    }));
    let mut vm = GraphVm::new(g.clone());
    let mut host = RecordingHost::default();
    vm.activate_socket(0, "in", &mut host);
    let a = vm.out_value(0, "value", &mut host, 0);
    let mut vm2 = GraphVm::new(g);
    vm2.activate_socket(0, "in", &mut host);
    assert_eq!(a, vm2.out_value(0, "value", &mut host, 0));
}

#[test]
fn select_bubbles_to_ancestor_handler() {
    let g = graph(json!({
        "types": [{ "signature": "bool" }, { "signature": "ref" }, { "signature": "int" }, { "signature": "float3" }],
        "declarations": [{
            "op": "event/onSelect",
            "extension": "KHR_node_selectability",
            "outputValueSockets": {
                "selectedNode": { "type": 1 },
                "controllerIndex": { "type": 2 },
                "selectionPoint": { "type": 3 },
                "selectionRayOrigin": { "type": 3 },
                "event": { "type": 1 }
            }
        }, { "op": "pointer/set" }],
        "nodes": [
            { "declaration": 0, "configuration": { "nodeIndex": 1 }, "flows": { "out": { "node": 1 } } },
            { "declaration": 1,
              "configuration": { "pointer": "/nodes/0/extensions/KHR_node_visibility/visible" },
              "values": { "value": { "value": [false], "type": 0 } } }
        ]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    // 节点 2 的父是 1，1 上挂了 onSelect —— 命中 2 应该冒泡到 1。
    host.parents.insert(2, 1);
    vm.select(2, [0.0, 0.0, 0.0], [0.0, 0.0, 5.0], &mut host);
    assert!(
        !host.nodes[&0].visible,
        "onSelect 处理器应把节点 0 置为不可见"
    );
}

#[test]
fn pointer_get_reports_invalid_for_unknown_pointer() {
    let g = graph(json!({
        "types": [{ "signature": "float3" }],
        "declarations": [{ "op": "pointer/get" }],
        "nodes": [{
            "declaration": 0,
            "configuration": { "pointer": "/nodes/0/doesNotExist", "type": 0 }
        }]
    }));
    let mut vm = GraphVm::new(g);
    let mut host = RecordingHost::default();
    assert_eq!(
        vm.out_value(0, "isValid", &mut host, 0),
        Some(Value::Bool(false))
    );
}
