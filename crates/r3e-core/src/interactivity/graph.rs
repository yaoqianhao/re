//! `KHR_interactivity` 行为图的静态结构：类型表、声明、节点、变量、事件。
//!
//! JSON 形态（规范 `KHR_interactivity/Specification.adoc` §Nodes / §Declarations）：
//!
//! ```json
//! { "types": [{ "signature": "float3" }],
//!   "declarations": [{ "op": "math/add" }],
//!   "nodes": [{ "declaration": 0,
//!               "values": { "a": { "value": [1,2,3], "type": 0 },
//!                           "b": { "node": 1 } },
//!               "flows": { "out": { "node": 3 } } }] }
//! ```
//!
//! 两个容易读错的地方：
//!
//! * 输入值插座在 **`values`** 里（不是旧草案的 `configuration`），每个插座要么是
//!   `{ "value": [...], "type": n }` 的内联常量，要么是 `{ "node": i, "socket": "id" }`
//!   的跨节点引用；`socket` 省略时等价于 `"value"`；
//! * 输出流插座在 **`flows`** 里，值是 `{ "node": 目标节点, "socket": 目标入口 }`，
//!   `socket` 省略时等价于 `"in"`。图里没有单独的 `connections` 数组。
//!
//! 校验口径按规范「宽进」：未知的 `values` 属性一律忽略（§Input Value Sockets 明确允许），
//! 但**声明下标越界**、**值引用指向自身或更后面的节点**、**变量/事件下标越界**这三类
//! 会让图整体无效 —— 它们一旦放过，执行期就没有可靠语义可谈。

use std::collections::BTreeMap;

use serde_json::Value as Json;

use super::value::{RefValue, TypeSig, Value};

/// 一个声明（`declarations[i]`）。
#[derive(Debug, Clone, Default)]
pub struct Declaration {
    pub op: String,
    /// 扩展定义的操作才有的 `extension` 名（本仓不认识的一律按 no-op 处理）。
    pub extension: Option<String>,
}

/// 输入值插座的来源。
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// 内联常量。
    Const(Value),
    /// 另一个节点的输出值插座（`socket` 缺省为 `"value"`）。
    Link { node: usize, socket: String },
    /// 既没有 `value` 也没有 `node`：按规范的 type-default 处理。
    Default(Value),
}

/// 输出流插座指向的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowRef {
    pub node: usize,
    /// 目标节点的入口流插座 id（缺省 `"in"`）。
    pub socket: String,
}

/// 一个交互节点（`nodes[i]`）。
#[derive(Debug, Clone)]
pub struct GraphNode {
    pub declaration: usize,
    /// `configuration`：操作配置（`pointer/get` 的 `pointer`、`variable/set` 的 `variables` 等）。
    pub configuration: BTreeMap<String, Json>,
    /// 输入值插座。
    pub values: BTreeMap<String, Source>,
    /// 输出流插座。
    pub flows: BTreeMap<String, FlowRef>,
}

impl GraphNode {
    pub fn op<'a>(&self, graph: &'a Graph) -> &'a str {
        graph
            .declarations
            .get(self.declaration)
            .map(|d| d.op.as_str())
            .unwrap_or("")
    }

    /// 配置里的整数。
    pub fn config_int(&self, graph: &Graph, key: &str) -> Option<i32> {
        if let Some(v) = self.configuration.get(key).and_then(|v| v.as_f64()) {
            return Some(v as i32);
        }
        // `flow/for` 的默认初始下标是 0，`flow/switch` 的默认 cases 为空。
        match (self.op(graph), key) {
            ("flow/for", "initialIndex") => Some(0),
            _ => None,
        }
    }

    /// 配置里的整数数组（`flow/switch` 的 `cases`、`variable/set` 的 `variables`）。
    pub fn config_ints(&self, key: &str) -> Vec<i32> {
        self.configuration
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|e| e.as_f64().map(|f| f as i32))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 配置里的字符串。
    pub fn config_str(&self, key: &str) -> Option<&str> {
        self.configuration.get(key).and_then(|v| v.as_str())
    }

    /// 配置里的布尔。
    pub fn config_bool(&self, key: &str, default: bool) -> bool {
        self.configuration
            .get(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(default)
    }
}

/// 变量定义。
#[derive(Debug, Clone)]
pub struct Variable {
    pub name: String,
    pub sig: TypeSig,
    pub value: Value,
}

/// 自定义事件定义。
#[derive(Debug, Clone)]
pub struct EventDef {
    /// 外部 id（`undefined` = 图内事件）。
    pub id: Option<String>,
    pub name: String,
    /// 事件值插座：id → (类型, 初值)。
    pub values: Vec<(String, TypeSig, Value)>,
}

/// 整张图。
#[derive(Debug, Clone, Default)]
pub struct Graph {
    pub name: String,
    pub types: Vec<TypeSig>,
    pub declarations: Vec<Declaration>,
    pub nodes: Vec<GraphNode>,
    pub variables: Vec<Variable>,
    pub events: Vec<EventDef>,
}

/// 解析失败的原因（一律拒绝整张图，不做局部降级）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    NotAnObject,
    MissingTypeIndex,
    InvalidTypeIndex { index: i64, types: usize },
    InvalidSignature(String),
    MissingOp { declaration: usize },
    InvalidDeclaration { node: usize, declaration: i64 },
    ForwardReference { node: usize, target: usize },
    InvalidVariable { index: usize, reason: &'static str },
    InvalidEvent { index: usize, reason: &'static str },
    TooLarge { what: &'static str, count: usize },
    DuplicateEventId(String),
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnObject => write!(f, "行为图不是 JSON 对象"),
            Self::MissingTypeIndex => write!(f, "缺少 type 下标"),
            Self::InvalidTypeIndex { index, types } => {
                write!(f, "type 下标 {index} 越界（types 长度 {types}）")
            }
            Self::InvalidSignature(s) => write!(f, "未知值签名 `{s}`"),
            Self::MissingOp { declaration } => write!(f, "声明 {declaration} 缺少 op"),
            Self::InvalidDeclaration { node, declaration } => {
                write!(f, "节点 {node} 的 declaration {declaration} 越界")
            }
            Self::ForwardReference { node, target } => {
                write!(
                    f,
                    "节点 {node} 引用了后面的节点 {target}（值引用只能向后看）"
                )
            }
            Self::InvalidVariable { index, reason } => write!(f, "变量 {index} 无效：{reason}"),
            Self::InvalidEvent { index, reason } => write!(f, "事件 {index} 无效：{reason}"),
            Self::TooLarge { what, count } => write!(f, "{what} 数量 {count} 超过上限"),
            Self::DuplicateEventId(id) => write!(f, "事件 id `{id}` 重复"),
        }
    }
}

impl std::error::Error for GraphError {}

/// 静态规模上限（规范 §Static Limits 允许实现自定，这里给宽松但有限的值）。
const MAX_NODES: usize = 1 << 16;
const MAX_TYPES: usize = 4096;
const MAX_VARIABLES: usize = 8192;

impl Graph {
    /// 从 `extensions.KHR_interactivity.graphs[i]` 解析。
    pub fn from_json(json: &Json) -> Result<Self, GraphError> {
        let obj = json.as_object().ok_or(GraphError::NotAnObject)?;

        let types = parse_types(obj.get("types"))?;
        if types.len() > MAX_TYPES {
            return Err(GraphError::TooLarge {
                what: "types",
                count: types.len(),
            });
        }

        let mut declarations = Vec::new();
        for (i, d) in array(obj.get("declarations")).iter().enumerate() {
            let op = d
                .get("op")
                .and_then(|v| v.as_str())
                .ok_or(GraphError::MissingOp { declaration: i })?;
            declarations.push(Declaration {
                op: op.to_string(),
                extension: d
                    .get("extension")
                    .and_then(|v| v.as_str())
                    .map(String::from),
            });
        }

        let mut nodes = Vec::new();
        for (i, n) in array(obj.get("nodes")).iter().enumerate() {
            let decl = n.get("declaration").and_then(|v| v.as_i64()).unwrap_or(-1);
            if decl < 0 || decl as usize >= declarations.len() {
                return Err(GraphError::InvalidDeclaration {
                    node: i,
                    declaration: decl,
                });
            }
            let mut values = BTreeMap::new();
            if let Some(map) = n.get("values").and_then(|v| v.as_object()) {
                for (k, v) in map {
                    let src = parse_source(v, &types, i)?;
                    values.insert(k.clone(), src);
                }
            }
            let mut flows = BTreeMap::new();
            if let Some(map) = n.get("flows").and_then(|v| v.as_object()) {
                for (k, v) in map {
                    let Some(target) = v.get("node").and_then(|x| x.as_u64()) else {
                        continue;
                    };
                    let target = target as usize;
                    if target <= i || target >= array(obj.get("nodes")).len() {
                        return Err(GraphError::ForwardReference { node: i, target });
                    }
                    flows.insert(
                        k.clone(),
                        FlowRef {
                            node: target,
                            socket: v
                                .get("socket")
                                .and_then(|s| s.as_str())
                                .unwrap_or("in")
                                .to_string(),
                        },
                    );
                }
            }
            let configuration = n
                .get("configuration")
                .and_then(|v| v.as_object())
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            nodes.push(GraphNode {
                declaration: decl as usize,
                configuration,
                values,
                flows,
            });
        }
        if nodes.len() > MAX_NODES {
            return Err(GraphError::TooLarge {
                what: "nodes",
                count: nodes.len(),
            });
        }

        let mut variables = Vec::new();
        for (i, v) in array(obj.get("variables")).iter().enumerate() {
            let sig = resolve_type(v.get("type"), &types)?;
            let value = match v.get("value") {
                Some(val) => Value::from_json(sig, val).ok_or(GraphError::InvalidVariable {
                    index: i,
                    reason: "初值与类型不符",
                })?,
                None => sig.default_value(),
            };
            let name = v
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            variables.push(Variable { name, sig, value });
        }
        if variables.len() > MAX_VARIABLES {
            return Err(GraphError::TooLarge {
                what: "variables",
                count: variables.len(),
            });
        }

        let mut events = Vec::new();
        let mut seen_ids: Vec<String> = Vec::new();
        for (i, e) in array(obj.get("events")).iter().enumerate() {
            let id = e.get("id").and_then(|v| v.as_str()).map(String::from);
            if let Some(id) = &id {
                if seen_ids.iter().any(|s| s == id) {
                    return Err(GraphError::DuplicateEventId(id.clone()));
                }
                seen_ids.push(id.clone());
            }
            let mut values = Vec::new();
            if let Some(map) = e.get("values").and_then(|v| v.as_object()) {
                for (k, s) in map {
                    let sig = resolve_type(s.get("type"), &types)?;
                    let value = match s.get("value") {
                        Some(val) => {
                            Value::from_json(sig, val).ok_or(GraphError::InvalidEvent {
                                index: i,
                                reason: "插槽初值与类型不符",
                            })?
                        }
                        None => sig.default_value(),
                    };
                    values.push((k.clone(), sig, value));
                }
            }
            events.push(EventDef {
                id,
                name: e
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string(),
                values,
            });
        }

        Ok(Self {
            name: obj
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string(),
            types,
            declarations,
            nodes,
            variables,
            events,
        })
    }

    /// 节点数。
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// 按 `op` 找出全部节点下标（事件接线用）。
    pub fn nodes_with_op(&self, op: &str) -> Vec<usize> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.op(self) == op)
            .map(|(i, _)| i)
            .collect()
    }

    /// 图里是否用到某操作。
    pub fn uses_op(&self, op: &str) -> bool {
        self.nodes.iter().any(|n| n.op(self) == op)
    }

    /// 事件定义下标按外部 id 查。
    pub fn event_by_id(&self, id: &str) -> Option<usize> {
        self.events.iter().position(|e| e.id.as_deref() == Some(id))
    }

    /// 统计：每种 op 用了多少个节点（诊断 / 覆盖率报告用）。
    pub fn op_histogram(&self) -> BTreeMap<String, usize> {
        let mut map = BTreeMap::new();
        for n in &self.nodes {
            *map.entry(n.op(self).to_string()).or_insert(0) += 1;
        }
        map
    }
}

fn array(v: Option<&Json>) -> &[Json] {
    v.and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

fn parse_types(v: Option<&Json>) -> Result<Vec<TypeSig>, GraphError> {
    let mut out = Vec::new();
    for t in array(v) {
        let sig = t
            .get("signature")
            .and_then(|s| s.as_str())
            .ok_or(GraphError::MissingTypeIndex)?;
        out.push(TypeSig::parse(sig).ok_or_else(|| GraphError::InvalidSignature(sig.into()))?);
    }
    Ok(out)
}

fn resolve_type(v: Option<&Json>, types: &[TypeSig]) -> Result<TypeSig, GraphError> {
    let index = v
        .and_then(|x| x.as_i64())
        .ok_or(GraphError::MissingTypeIndex)?;
    if index < 0 || index as usize >= types.len() {
        return Err(GraphError::InvalidTypeIndex {
            index,
            types: types.len(),
        });
    }
    Ok(types[index as usize])
}

fn parse_source(v: &Json, types: &[TypeSig], node: usize) -> Result<Source, GraphError> {
    if let Some(target) = v.get("node").and_then(|x| x.as_i64()) {
        if target < 0 || target as usize >= node {
            return Err(GraphError::ForwardReference {
                node,
                target: target.max(0) as usize,
            });
        }
        return Ok(Source::Link {
            node: target as usize,
            socket: v
                .get("socket")
                .and_then(|s| s.as_str())
                .unwrap_or("value")
                .to_string(),
        });
    }
    if let Some(sig) = v.get("type").and_then(|x| x.as_i64()) {
        if sig < 0 || sig as usize >= types.len() {
            return Err(GraphError::InvalidTypeIndex {
                index: sig,
                types: types.len(),
            });
        }
        let sig = types[sig as usize];
        if let Some(val) = v.get("value") {
            let value = Value::from_json(sig, val).ok_or(GraphError::InvalidVariable {
                index: node,
                reason: "内联常量与类型不符",
            })?;
            return Ok(Source::Const(value));
        }
        return Ok(Source::Default(sig.default_value()));
    }
    // 既没 type 也没 node：按声明类型未知处理成 NaN 标量，执行期多半会走 err 分支。
    Ok(Source::Default(Value::Float(f64::NAN)))
}

/// 静态引用解析：把 `ref` 常量解析成 `RefValue`（`null` 表示不可解析）。
pub fn resolve_ref(ptr: &str) -> RefValue {
    RefValue::from_pointer(ptr)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Json {
        serde_json::json!({
            "types": [{ "signature": "float3" }],
            "declarations": [{ "op": "math/add" }, { "op": "pointer/set" }],
            "nodes": [
                { "declaration": 0, "values": {
                    "a": { "value": [1, 2, 3], "type": 0 },
                    "b": { "value": [4, 5, 6], "type": 0 } } },
                { "declaration": 1,
                  "configuration": { "pointer": "/nodes/0/translation" },
                  "values": { "value": { "node": 0 } },
                  "flows": { "out": { "node": 2 } } },
                { "declaration": 0 }
            ]
        })
    }

    #[test]
    fn parses_sockets_and_flows() {
        let g = Graph::from_json(&sample()).unwrap();
        assert_eq!(g.node_count(), 3);
        assert_eq!(g.types, vec![TypeSig::Float3]);
        assert_eq!(
            g.nodes[0].values["a"],
            Source::Const(Value::Float3([1.0, 2.0, 3.0]))
        );
        assert_eq!(
            g.nodes[1].values["value"],
            Source::Link {
                node: 0,
                socket: "value".into()
            }
        );
        assert_eq!(
            g.nodes[1].flows["out"],
            FlowRef {
                node: 2,
                socket: "in".into()
            }
        );
        assert_eq!(g.op_histogram()["math/add"], 2);
    }

    #[test]
    fn rejects_backward_only_value_links() {
        let json = serde_json::json!({
            "types": [{ "signature": "float" }],
            "declarations": [{ "op": "math/add" }],
            "nodes": [
                { "declaration": 0, "values": { "a": { "node": 1 } } },
                { "declaration": 0 }
            ]
        });
        assert_eq!(
            Graph::from_json(&json).unwrap_err(),
            GraphError::ForwardReference { node: 0, target: 1 }
        );
    }

    #[test]
    fn rejects_out_of_range_declaration() {
        let json = serde_json::json!({
            "declarations": [{ "op": "math/Pi" }],
            "nodes": [{ "declaration": 5 }]
        });
        assert_eq!(
            Graph::from_json(&json).unwrap_err(),
            GraphError::InvalidDeclaration {
                node: 0,
                declaration: 5
            }
        );
    }

    #[test]
    fn rejects_duplicate_event_ids() {
        let json = serde_json::json!({
            "declarations": [],
            "nodes": [],
            "events": [{ "id": "tick" }, { "id": "tick" }]
        });
        assert_eq!(
            Graph::from_json(&json).unwrap_err(),
            GraphError::DuplicateEventId("tick".into())
        );
    }

    #[test]
    fn variables_get_type_defaults() {
        let json = serde_json::json!({
            "types": [{ "signature": "int" }, { "signature": "float2" }],
            "declarations": [],
            "nodes": [],
            "variables": [{ "type": 0, "value": [3] }, { "type": 1 }]
        });
        let g = Graph::from_json(&json).unwrap();
        assert_eq!(g.variables[0].value, Value::Int(3));
        assert!(matches!(g.variables[1].value, Value::Float2(v) if v.iter().all(|x| x.is_nan())));
    }
}
