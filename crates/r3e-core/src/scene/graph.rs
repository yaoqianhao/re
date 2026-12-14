//! `KHR_interactivity` 行为图的**场景侧**：实例表、宿主实现、以及两个事件触发面。
//!
//! 图本身是纯数据（[`crate::interactivity::Graph`]），执行器是
//! [`crate::interactivity::GraphVm`]，两者都不认识场景。这里补上第三样东西：
//!
//! * [`GraphInstance`]：一份图运行态 + 「glTF 节点下标 → 场景节点」映射 + 父链；
//! * [`SceneGraphHost`]：把 `pointer/get` / `pointer/set` 的 `/nodes/{i}/…` 解释成
//!   真实节点读写，把 `onSelect` / `onHover*` 的冒泡走资产父链；
//! * [`Scene::tick_graphs`] / [`Scene::graph_select`] / [`Scene::graph_hover`]：
//!   帧推进与两个事件入口。
//!
//! **只支持对象模型的一个子集**（规范允许）：TRS 与三个节点扩展开关。没有网格的
//! glTF 节点在装配期建不出映射（场景里没有对应物件），指针读返回 `None`、
//! `pointer/get` 的 `isValid` 随之为 false——这是「本实现解析不了这个指针」的
//! 正规表达，不是错误。动画类操作（`animation/start` 等）同样留空：宿主返 false，
//! 图里的失败分支自己决定怎么办（见 `docs/未完成/glTF剩余未接入项.md` D-2b）。
//!
//! 写的是**运行态**：与动画一样改节点 TRS / 可见性，不走 `r3e-doc` 事务、不进
//! undo、不进 `state_hash`（B8-D2 拍板方案 A）。

use super::*;
use crate::interactivity::{Graph, GraphHost, GraphVm, Value};
use glam::Quat;

/// 一份行为图在场景里的运行态。
#[derive(Debug, Clone)]
pub struct GraphInstance {
    /// 诊断名：`<资产 stem>/graph#<登记序号>`。
    pub name: String,
    /// glTF 节点下标 → 场景节点。`None` = 该节点没有网格，本实现不支持。
    pub nodes: Vec<Option<NodeId>>,
    /// glTF 节点下标 → 父节点下标（`onSelect` / `onHover*` 沿资产树冒泡）。
    pub parents: Vec<Option<u32>>,
    /// 执行器（变量、流状态、定时器都在里面）。
    pub vm: GraphVm,
    /// `onStart` 是否已经派发过（装配发生在帧中间，启动推迟到第一次 tick）。
    pub started: bool,
}

impl GraphInstance {
    /// 用一份图与节点映射建实例。`nodes` / `parents` 长度相同，下标即 glTF 节点下标。
    pub fn new(
        name: String,
        graph: Graph,
        nodes: Vec<Option<NodeId>>,
        parents: Vec<Option<u32>>,
    ) -> Self {
        Self {
            name,
            nodes,
            parents,
            vm: GraphVm::new(graph),
            started: false,
        }
    }

    /// 场景节点 → glTF 节点下标（事件派发要把 NodeId 换回图里的引用）。
    pub fn gltf_index_of(&self, node: NodeId) -> Option<u32> {
        self.nodes
            .iter()
            .position(|n| *n == Some(node))
            .map(|i| i as u32)
    }
}

/// 场景宿主：图的指针读写落到真实节点上。
struct SceneGraphHost<'a> {
    scene: &'a mut Scene,
    nodes: &'a [Option<NodeId>],
    parents: &'a [Option<u32>],
}

impl SceneGraphHost<'_> {
    /// `/nodes/{i}/{tail}` → `(i, tail)`。不认识的形态返回 `None`。
    fn split(pointer: &str) -> Option<(usize, &str)> {
        let rest = pointer.strip_prefix("/nodes/")?;
        let (idx, tail) = rest.split_once('/')?;
        Some((idx.parse().ok()?, tail))
    }

    fn node_id(&self, index: usize) -> Option<NodeId> {
        self.nodes.get(index).copied().flatten()
    }
}

impl GraphHost for SceneGraphHost<'_> {
    fn pointer_get(&mut self, pointer: &str) -> Option<Value> {
        let (index, tail) = Self::split(pointer)?;
        let node = self.scene.get(self.node_id(index)?)?;
        let t = &node.transform;
        Some(match tail {
            "translation" => Value::Float3([
                f64::from(t.position.x),
                f64::from(t.position.y),
                f64::from(t.position.z),
            ]),
            "rotation" => Value::Float4([
                f64::from(t.rotation.x),
                f64::from(t.rotation.y),
                f64::from(t.rotation.z),
                f64::from(t.rotation.w),
            ]),
            "scale" => Value::Float3([
                f64::from(t.scale.x),
                f64::from(t.scale.y),
                f64::from(t.scale.z),
            ]),
            "extensions/KHR_node_visibility/visible" => Value::Bool(node.visible),
            "extensions/KHR_node_selectability/selectable" => Value::Bool(node.selectable),
            "extensions/KHR_node_hoverability/hoverable" => Value::Bool(node.hoverable),
            _ => return None,
        })
    }

    fn pointer_set(&mut self, pointer: &str, value: &Value) -> bool {
        let Some((index, tail)) = Self::split(pointer) else {
            return false;
        };
        let Some(id) = self.node_id(index) else {
            return false;
        };
        let Some(node) = self.scene.get_mut(id) else {
            return false;
        };
        match (tail, value) {
            ("translation", Value::Float3(v)) => {
                // 非有限值一律拒绝：图里的 NaN（type-default）写进 TRS 会让包围盒、
                // 拾取与剔除同时失效，而且下一帧再也回不来。保持旧值是可恢复的。
                if !v.iter().all(|x| x.is_finite()) {
                    return false;
                }
                node.transform.position = Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
            }
            ("scale", Value::Float3(v)) => {
                if !v.iter().all(|x| x.is_finite()) {
                    return false;
                }
                node.transform.scale = Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
            }
            ("rotation", Value::Float4(v)) => {
                if !v.iter().all(|x| x.is_finite()) {
                    return false;
                }
                let q = Quat::from_xyzw(v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32);
                // 零四元数没有方向可言：归一化会得到 NaN，宁可拒绝这一次写。
                if q.length_squared() < 1e-12 {
                    return false;
                }
                node.transform.rotation = q.normalize();
            }
            ("extensions/KHR_node_visibility/visible", Value::Bool(b)) => node.visible = *b,
            ("extensions/KHR_node_selectability/selectable", Value::Bool(b)) => {
                node.selectable = *b
            }
            ("extensions/KHR_node_hoverability/hoverable", Value::Bool(b)) => node.hoverable = *b,
            _ => return false,
        }
        true
    }

    fn node_parent(&self, node: u32) -> Option<u32> {
        self.parents.get(node as usize).copied().flatten()
    }

    fn log(&mut self, severity: i32, message: &str) {
        // 图里的 `debug/log` 有自己的级别表（0 最轻）。只把「警告及以上」抬成 warn，
        // 其余走 debug —— 行为图每帧都可能打，info 会把常规日志淹掉。
        if severity >= 2 {
            log::warn!("行为图：{message}");
        } else {
            log::debug!("行为图：{message}");
        }
    }
}

impl Scene {
    /// 登记一份图实例；返回它在 `graphs` 里的下标。
    ///
    /// 装配期调用（每资产实例一次）：`nodes` / `parents` 由资产节点表与「网格 → 场景
    /// 节点」映射拼出来。图本体的克隆成本与图大小同阶，但只在装配时发生一次。
    pub fn register_graph(
        &mut self,
        graph: &Graph,
        nodes: Vec<Option<NodeId>>,
        parents: Vec<Option<u32>>,
        source: &str,
    ) -> usize {
        let name = format!("{}/graph#{}", graph_stem(source), self.graphs.len());
        self.graphs
            .push(GraphInstance::new(name, graph.clone(), nodes, parents));
        self.graphs.len() - 1
    }

    /// 某个场景节点归哪份图管（脚本把 NodeId 换成图里的引用要它）。
    pub fn graph_of_node(&self, node: NodeId) -> Option<usize> {
        self.graphs
            .iter()
            .position(|g| g.nodes.contains(&Some(node)))
    }

    /// 推进全部图实例：第一次 tick 补发 `onStart`，之后按 `dt` 走。
    ///
    /// 表整体搬出再放回：宿主需要 `&mut Scene` 写节点，而实例本身也存在 `Scene` 里，
    /// 直接迭代会同时持有两个可变借用。搬出后 `graphs` 字段是空表，宿主看到的场景
    /// 与图实例完全不相交，语义上也正好——图不该在图执行期间看到自己的表。
    pub fn tick_graphs(&mut self, dt: f32) {
        if self.graphs.is_empty() {
            return;
        }
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let mut graphs = std::mem::take(&mut self.graphs);
        for GraphInstance {
            nodes,
            parents,
            vm,
            started,
            ..
        } in graphs.iter_mut()
        {
            let mut host = SceneGraphHost {
                scene: self,
                nodes,
                parents,
            };
            if !*started {
                *started = true;
                vm.start(&mut host);
            }
            vm.tick(f64::from(dt), &mut host);
        }
        self.graphs = graphs;
    }

    /// 选中事件：从该节点沿资产父链激活第一个带 `event/onSelect` 的祖先。
    ///
    /// `point` / `ray_origin` 原样交给图（规范的两个载荷），脚本侧不猜；返回是否有图
    /// 接住了这次派发（没有图覆盖这个节点时是 false，调用方不必区分「没图」与「没人听」）。
    pub fn graph_select(&mut self, node: NodeId, point: [f64; 3], ray_origin: [f64; 3]) -> bool {
        let Some(index) = self.graph_of_node(node) else {
            return false;
        };
        let mut graphs = std::mem::take(&mut self.graphs);
        let target = &mut graphs[index];
        let Some(gltf) = target.gltf_index_of(node) else {
            self.graphs = graphs;
            return false;
        };
        let mut host = SceneGraphHost {
            scene: self,
            nodes: &target.nodes,
            parents: &target.parents,
        };
        target.vm.select(gltf, point, ray_origin, &mut host);
        self.graphs = graphs;
        true
    }

    /// 悬停事件：`Some(node)` 进入该节点，`None` 离开上一个（派发给全部 `onHoverOut`）。
    pub fn graph_hover(&mut self, entered: Option<NodeId>) -> bool {
        if self.graphs.is_empty() {
            return false;
        }
        let mut graphs = std::mem::take(&mut self.graphs);
        match entered {
            Some(node) => {
                // 进入：只有「这个节点归某份图管」才算接住；没有图覆盖它时**不能**
                // 退化成「派发离开」，否则每次划过无关物件都会把全部 onHoverOut 打一遍。
                let Some(index) = graphs
                    .iter()
                    .position(|g| g.nodes.contains(&Some(node)))
                else {
                    self.graphs = graphs;
                    return false;
                };
                let target = &mut graphs[index];
                let gltf = target.gltf_index_of(node).unwrap_or(0);
                let mut host = SceneGraphHost {
                    scene: self,
                    nodes: &target.nodes,
                    parents: &target.parents,
                };
                target.vm.hover(Some(gltf), &mut host);
            }
            None => {
                // 离开：载荷是空引用，不需要知道具体节点，派发给全部实例。
                for GraphInstance {
                    nodes, parents, vm, ..
                } in graphs.iter_mut()
                {
                    let mut host = SceneGraphHost {
                        scene: self,
                        nodes,
                        parents,
                    };
                    vm.hover(None, &mut host);
                }
            }
        }
        self.graphs = graphs;
        true
    }
}

/// 资产路径的 file stem（与材质 / 可见性动画的实例名同口径）。
fn graph_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 一个内置立方体节点；`mesh` 用内置名，场景不依赖任何资产。
    fn scene_with_cube() -> (Scene, NodeId) {
        let mut scene = Scene::new();
        let id = scene
            .spawn(ObjectDesc {
                name: "cube".into(),
                mesh: Some("cube".into()),
                ..ObjectDesc::default()
            })
            .expect("内置立方体应能生成");
        (scene, id)
    }

    fn graph(j: serde_json::Value) -> Graph {
        Graph::from_json(&j).expect("图应可解析")
    }

    /// onStart → pointer/set，把 `/nodes/{node}/translation` 写成 `pos`。
    fn set_translation_on_start(node: u32, pos: [i64; 3]) -> Graph {
        graph(json!({
            "types": [{ "signature": "float3" }],
            "declarations": [{ "op": "event/onStart" }, { "op": "pointer/set" }],
            "nodes": [
                { "declaration": 0, "flows": { "out": { "node": 1 } } },
                { "declaration": 1,
                  "configuration": { "pointer": format!("/nodes/{node}/translation") },
                  "values": { "value": { "value": pos, "type": 0 } } }
            ]
        }))
    }

    #[test]
    fn host_reads_and_writes_trs_of_mapped_node() {
        let (mut scene, id) = scene_with_cube();
        let mut host = SceneGraphHost {
            scene: &mut scene,
            nodes: &[Some(id)],
            parents: &[None],
        };
        assert_eq!(
            host.pointer_get("/nodes/0/translation"),
            Some(Value::Float3([0.0, 0.0, 0.0])),
            "新生成节点的局部平移是原点"
        );
        assert_eq!(
            host.pointer_get("/nodes/0/rotation"),
            Some(Value::Float4([0.0, 0.0, 0.0, 1.0])),
            "局部旋转是单位四元数（x,y,z,w）"
        );
        assert!(host.pointer_set("/nodes/0/translation", &Value::Float3([1.0, 2.0, 3.0])));
        assert!(host.pointer_set("/nodes/0/rotation", &Value::Float4([0.0, 0.0, 0.0, 2.0])));
        assert!(host.pointer_set("/nodes/0/scale", &Value::Float3([2.0, 3.0, 4.0])));
        assert!(host.pointer_set(
            "/nodes/0/extensions/KHR_node_visibility/visible",
            &Value::Bool(false)
        ));
        assert!(host.pointer_set(
            "/nodes/0/extensions/KHR_node_hoverability/hoverable",
            &Value::Bool(false)
        ));

        let node = host.scene.get(id).expect("节点还在");
        assert_eq!(node.transform.position, Vec3::new(1.0, 2.0, 3.0));
        assert!(
            (node.transform.rotation.w - 1.0).abs() < 1e-6,
            "长度 2 的四元数应被归一化，而不是原样写进节点"
        );
        assert_eq!(node.transform.scale, Vec3::new(2.0, 3.0, 4.0));
        assert!(!node.visible);
        assert!(!node.hoverable);
        assert!(node.selectable, "没写过的开关保持原值");
    }

    #[test]
    fn host_rejects_unmapped_and_non_finite_writes() {
        let (mut scene, id) = scene_with_cube();
        let mut host = SceneGraphHost {
            scene: &mut scene,
            nodes: &[Some(id), None],
            parents: &[None, Some(0)],
        };
        // 没有网格的 glTF 节点（装配期建不出映射）：读不到、也写不进。
        assert_eq!(host.pointer_get("/nodes/1/translation"), None);
        assert!(!host.pointer_set("/nodes/1/translation", &Value::Float3([1.0, 0.0, 0.0])));
        // 下标越界 / 不认识的属性 / 类型不符
        assert_eq!(host.pointer_get("/nodes/9/translation"), None);
        assert!(!host.pointer_set("/nodes/0/pbrMetallicRoughness", &Value::Float(1.0)));
        assert!(!host.pointer_set("/nodes/0/translation", &Value::Float4([0.0; 4])));
        // NaN 与零四元数：宁可拒绝这一次写，也不把不可恢复的值写进 TRS。
        assert!(!host.pointer_set("/nodes/0/translation", &Value::Float3([f64::NAN, 0.0, 0.0])));
        assert!(!host.pointer_set("/nodes/0/rotation", &Value::Float4([0.0; 4])));
        let node = host.scene.get(id).expect("节点还在");
        assert_eq!(
            node.transform.position,
            Vec3::ZERO,
            "被拒绝的写不能留下半截结果"
        );
        assert_eq!(node.transform.rotation, Quat::IDENTITY);
        assert_eq!(host.node_parent(1), Some(0), "父链按 glTF 下标回答");
        assert_eq!(host.node_parent(0), None);
    }

    #[test]
    fn register_graph_names_and_maps_nodes() {
        let (mut scene, id) = scene_with_cube();
        let index = scene.register_graph(
            &set_translation_on_start(0, [1, 1, 1]),
            vec![Some(id)],
            vec![None],
            "assets/Box.glb",
        );
        assert_eq!(index, 0);
        assert_eq!(scene.graphs[0].name, "Box/graph#0");
        assert_eq!(scene.graph_of_node(id), Some(0), "节点归属按映射反查");
        assert_eq!(
            scene.graphs[0].gltf_index_of(id),
            Some(0),
            "NodeId 能换回图里的 glTF 下标"
        );
        assert!(
            !scene.graphs[0].started,
            "装配期不启动，第一次 tick 才派发 onStart"
        );
    }

    #[test]
    fn tick_fires_on_start_once_and_writes_trs() {
        let (mut scene, id) = scene_with_cube();
        scene.register_graph(
            &set_translation_on_start(0, [4, 5, 6]),
            vec![Some(id)],
            vec![None],
            "assets/Box.glb",
        );
        scene.tick_graphs(0.016);
        assert_eq!(
            scene.get(id).unwrap().transform.position,
            Vec3::new(4.0, 5.0, 6.0)
        );
        assert!(scene.graphs[0].started);

        // 第二帧：onStart 不再派发。把节点挪走再 tick，位置应保持不变。
        scene.get_mut(id).unwrap().transform.position = Vec3::ZERO;
        scene.tick_graphs(0.016);
        assert_eq!(scene.get(id).unwrap().transform.position, Vec3::ZERO);
    }

    #[test]
    fn select_bubbles_along_asset_parents() {
        let (mut scene, child) = scene_with_cube();
        let parent = scene
            .spawn(ObjectDesc {
                name: "root".into(),
                ..ObjectDesc::default()
            })
            .expect("空物件");
        // glTF 树：0 是父、1 是子；onSelect 挂在父（0）上，命中子要冒泡到父。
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
                { "declaration": 0, "configuration": { "nodeIndex": 0 }, "flows": { "out": { "node": 1 } } },
                { "declaration": 1,
                  "configuration": { "pointer": "/nodes/0/extensions/KHR_node_visibility/visible" },
                  "values": { "value": { "value": [false], "type": 0 } } }
            ]
        }));
        scene.register_graph(
            &g,
            vec![Some(parent), Some(child)],
            vec![None, Some(0)],
            "assets/Tree.glb",
        );
        assert!(
            scene.graph_select(child, [0.0; 3], [0.0, 0.0, 5.0]),
            "命中子节点应派发到覆盖它的图"
        );
        assert!(
            !scene.get(parent).unwrap().visible,
            "处理器挂在父上，应被执行"
        );
        assert!(
            scene.get(child).unwrap().visible,
            "子节点本身没有处理器，不受影响"
        );
        // 不归任何图管的节点：返回 false，不 panic、不改场景。
        assert!(!scene.graph_select(9999, [0.0; 3], [0.0; 3]));
    }

    #[test]
    fn hover_in_runs_handler_and_leave_reaches_every_instance() {
        let (mut scene, id) = scene_with_cube();
        let g = graph(json!({
            "types": [{ "signature": "bool" }, { "signature": "ref" }, { "signature": "int" }],
            "declarations": [{
                "op": "event/onHoverIn",
                "extension": "KHR_node_hoverability",
                "outputValueSockets": {
                    "hoveredNode": { "type": 1 },
                    "controllerIndex": { "type": 2 },
                    "event": { "type": 1 }
                }
            }, { "op": "pointer/set" }, {
                "op": "event/onHoverOut",
                "extension": "KHR_node_hoverability",
                "outputValueSockets": {
                    "hoveredNode": { "type": 1 },
                    "controllerIndex": { "type": 2 },
                    "event": { "type": 1 }
                }
            }, { "op": "pointer/set" }],
            "nodes": [
                { "declaration": 0, "configuration": { "nodeIndex": 0 }, "flows": { "out": { "node": 1 } } },
                { "declaration": 1,
                  "configuration": { "pointer": "/nodes/0/extensions/KHR_node_hoverability/hoverable" },
                  "values": { "value": { "value": [false], "type": 0 } } },
                { "declaration": 2, "flows": { "out": { "node": 3 } } },
                { "declaration": 3,
                  "configuration": { "pointer": "/nodes/0/extensions/KHR_node_hoverability/hoverable" },
                  "values": { "value": { "value": [true], "type": 0 } } }
            ]
        }));
        scene.register_graph(&g, vec![Some(id)], vec![None], "assets/Box.glb");

        assert!(scene.graph_hover(Some(id)));
        assert!(!scene.get(id).unwrap().hoverable, "onHoverIn 置 false");

        assert!(scene.graph_hover(None), "离开事件派发给全部实例");
        assert!(scene.get(id).unwrap().hoverable, "onHoverOut 置回 true");

        // 不归任何图管的节点：进入事件不该退化成「派发离开」。
        assert!(!scene.graph_hover(Some(9999)));
        assert!(
            scene.get(id).unwrap().hoverable,
            "未被覆盖的进入事件不改场景"
        );
    }

    #[test]
    fn scene_without_graphs_is_untouched() {
        let (mut scene, id) = scene_with_cube();
        scene.tick_graphs(0.016);
        assert!(!scene.graph_select(id, [0.0; 3], [0.0; 3]));
        assert!(!scene.graph_hover(Some(id)));
        assert!(!scene.graph_hover(None));
        assert_eq!(scene.get(id).unwrap().transform.position, Vec3::ZERO);
        assert!(scene.graphs.is_empty());
    }
}
