//! 行为图与宿主之间的端口：对象模型读写、动画控制、日志、自定义事件。
//!
//! 图本身不知道场景长什么样 —— `pointer/get` 里的 `/nodes/3/translation` 要落到
//! 真正的场景节点上，只能由宿主解释。这条边界是刻意画的：
//!
//! * `KHR_interactivity` 规范允许实现只支持对象模型的一个子集（`pointer/get` 的
//!   `isValid` 就是为「这个指针本实现解析不了」准备的），宿主返回 `None` 即可；
//! * 图里能开动画、能发事件，但**能不能开**取决于运行时的动画系统与事件总线，
//!   所以这些都走 trait，而不是让 core 直接摸运行时。
//!
//! [`RecordingHost`] 是测试用的内存宿主：节点位置 / 可见性 / 变量都存在哈希表里，
//! 用来验证「图跑完之后指针被写成了什么」，不参与产品路径。

use std::collections::BTreeMap;

use super::value::{RefValue, Value};

/// 行为图宿主端口。
pub trait GraphHost {
    /// 读一个对象模型指针。解析不了返回 `None`（图里 `pointer/get` 的 `isValid` 会是 false）。
    fn pointer_get(&mut self, _pointer: &str) -> Option<Value> {
        None
    }

    /// 写一个对象模型指针。写不了返回 false。
    fn pointer_set(&mut self, _pointer: &str, _value: &Value) -> bool {
        false
    }

    /// 播放动画片段。返回是否成功启动。
    fn animation_start(&mut self, _index: u32, _start: f64, _end: f64, _speed: f64) -> bool {
        false
    }

    /// 立即停止动画。
    fn animation_stop(&mut self, _index: u32) -> bool {
        false
    }

    /// 在指定时间停止动画。
    fn animation_stop_at(&mut self, _index: u32, _time: f64) -> bool {
        false
    }

    /// 动画是否已经播完（VM 每帧轮询以激活 `done` 流）。
    fn animation_finished(&self, _index: u32) -> bool {
        true
    }

    /// 日志。`severity` 是 `debug/log` 配置里的整数（越大越严重）。
    fn log(&mut self, _severity: i32, _message: &str) {}

    /// 向外发自定义事件（同时图内会派发给 `event/receive`）。
    fn send_custom_event(&mut self, _event: usize, _values: &[(String, Value)]) {}

    /// 节点父链（用于 `onSelect` / `onHover*` 沿树向上冒泡）。不支持就返回 `None`。
    fn node_parent(&self, _node: u32) -> Option<u32> {
        None
    }
}

/// 什么都不做的宿主：只跑图内的纯计算，不碰场景。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullHost;

impl GraphHost for NullHost {}

/// 测试 / 无头回放用的内存宿主。
///
/// 支持的指针（其余一律 `None`）：
/// * `/nodes/{i}/translation`、`/nodes/{i}/rotation`、`/nodes/{i}/scale`
/// * `/nodes/{i}/extensions/KHR_node_visibility/visible`
/// * `/nodes/{i}/extensions/KHR_node_selectability/selectable`
/// * `/nodes/{i}/extensions/KHR_node_hoverability/hoverable`
/// * `/extensions/KHR_interactivity/variables/{i}`（图变量旁路，便于脚本观测）
#[derive(Debug, Default, Clone)]
pub struct RecordingHost {
    pub nodes: BTreeMap<u32, NodeRecord>,
    pub logs: Vec<(i32, String)>,
    pub sent_events: Vec<(usize, Vec<(String, Value)>)>,
    pub playing: BTreeMap<u32, (f64, f64, f64)>,
    /// 节点父链（`select` / `hover` 冒泡用）。
    pub parents: BTreeMap<u32, u32>,
}

/// 内存宿主里一个节点的可观测状态。
#[derive(Debug, Clone, PartialEq)]
pub struct NodeRecord {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
    pub visible: bool,
    pub selectable: bool,
    pub hoverable: bool,
}

impl Default for NodeRecord {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            visible: true,
            selectable: true,
            hoverable: true,
        }
    }
}

impl RecordingHost {
    pub fn record(&mut self, node: u32) -> &mut NodeRecord {
        self.nodes.entry(node).or_default()
    }

    /// 把指针拆成 `(节点下标, 属性名)`。不认识的形态返回 `None`。
    fn split_node_pointer(pointer: &str) -> Option<(u32, &str)> {
        let rest = pointer.strip_prefix("/nodes/")?;
        let (idx, tail) = rest.split_once('/')?;
        let node: u32 = idx.parse().ok()?;
        Some((node, tail))
    }
}

impl GraphHost for RecordingHost {
    fn pointer_get(&mut self, pointer: &str) -> Option<Value> {
        let (node, tail) = Self::split_node_pointer(pointer)?;
        let rec = self.nodes.entry(node).or_default();
        Some(match tail {
            "translation" => Value::Float3(rec.translation),
            "rotation" => Value::Float4(rec.rotation),
            "scale" => Value::Float3(rec.scale),
            "extensions/KHR_node_visibility/visible" => Value::Bool(rec.visible),
            "extensions/KHR_node_selectability/selectable" => Value::Bool(rec.selectable),
            "extensions/KHR_node_hoverability/hoverable" => Value::Bool(rec.hoverable),
            _ => return None,
        })
    }

    fn pointer_set(&mut self, pointer: &str, value: &Value) -> bool {
        let Some((node, tail)) = Self::split_node_pointer(pointer) else {
            return false;
        };
        let rec = self.nodes.entry(node).or_default();
        match (tail, value) {
            ("translation", Value::Float3(v)) => rec.translation = *v,
            ("rotation", Value::Float4(v)) => rec.rotation = *v,
            ("scale", Value::Float3(v)) => rec.scale = *v,
            ("extensions/KHR_node_visibility/visible", Value::Bool(b)) => rec.visible = *b,
            ("extensions/KHR_node_selectability/selectable", Value::Bool(b)) => rec.selectable = *b,
            ("extensions/KHR_node_hoverability/hoverable", Value::Bool(b)) => rec.hoverable = *b,
            _ => return false,
        }
        true
    }

    fn animation_start(&mut self, index: u32, start: f64, end: f64, speed: f64) -> bool {
        self.playing.insert(index, (start, end, speed));
        true
    }

    fn animation_stop(&mut self, index: u32) -> bool {
        self.playing.remove(&index).is_some()
    }

    fn animation_stop_at(&mut self, index: u32, _time: f64) -> bool {
        self.playing.contains_key(&index)
    }

    fn animation_finished(&self, index: u32) -> bool {
        // 内存宿主不看墙钟：只要不在播放列表里就算「已结束」，让 `done` 立即触发。
        !self.playing.contains_key(&index)
    }

    fn log(&mut self, severity: i32, message: &str) {
        self.logs.push((severity, message.to_string()));
    }

    fn send_custom_event(&mut self, event: usize, values: &[(String, Value)]) {
        self.sent_events.push((event, values.to_vec()));
    }

    fn node_parent(&self, node: u32) -> Option<u32> {
        self.parents.get(&node).copied()
    }
}

/// 把 `ref` 值转成数组下标（`Node(3)` → `Some(3)`）；不是数组引用返回 `None`。
pub fn ref_index(v: &Value) -> Option<u32> {
    match v.as_ref()? {
        RefValue::Node(i)
        | RefValue::Animation(i)
        | RefValue::Scene(i)
        | RefValue::Material(i)
        | RefValue::Camera(i)
        | RefValue::Event(i) => Some(i),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_host_round_trips_node_properties() {
        let mut host = RecordingHost::default();
        assert!(host.pointer_set("/nodes/2/translation", &Value::Float3([1.0, 2.0, 3.0])));
        assert_eq!(
            host.pointer_get("/nodes/2/translation"),
            Some(Value::Float3([1.0, 2.0, 3.0]))
        );
        assert!(host.pointer_set(
            "/nodes/2/extensions/KHR_node_visibility/visible",
            &Value::Bool(false)
        ));
        assert!(!host.nodes[&2].visible, "节点 2 应被置为不可见");
    }

    #[test]
    fn unknown_pointer_is_not_resolved() {
        let mut host = RecordingHost::default();
        assert_eq!(host.pointer_get("/nodes/1/doesNotExist"), None);
        assert!(!host.pointer_set("/nodes/1/doesNotExist", &Value::Float(1.0)));
        assert_eq!(host.pointer_get("/meshes/1"), None);
    }

    #[test]
    fn ref_index_only_maps_reference_kinds() {
        assert_eq!(ref_index(&Value::Ref(RefValue::Node(4))), Some(4));
        assert_eq!(ref_index(&Value::Ref(RefValue::Null)), None);
        assert_eq!(ref_index(&Value::Int(4)), None);
    }
}
