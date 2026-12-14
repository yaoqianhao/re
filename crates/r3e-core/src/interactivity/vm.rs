//! 行为图执行器（`KHR_interactivity` 的运行时一半）。
//!
//! 执行模型按规范 §Operation / §Sockets：
//!
//! * 节点在**入口流插座被激活**时执行，执行时求值输入值插座、处理自身逻辑、再激活
//!   若干输出流插座；
//! * 输出值插座**按需计算**，值保持到下一次有流插座的执行（`math/random` 是唯一
//!   能观察到这一点的操作，所以它单独做了「只在被激活时重算」）；
//! * 未支持的操作按规范 §Unsupported Operations **降级成 no-op**：入口流被忽略、
//!   出口流永不激活、输出值取类型默认值。这比「遇到不认识的 op 就整张图拒绝」实用：
//!   资产里通常混着本实现没覆盖的小众节点，整图报废等于什么都看不了。
//!
//! 循环（`flow/while` / `flow/for`）靠**重复激活同一个出口流**实现，图本身无环
//! （规范 §Graphs 明确「directed graphs with no directed cycles」），所以不需要
//! 回边；递归深度与每帧步数都有上限，坏图最多让这一帧少跑几步，不会挂死进程。
//!
//! 事件来源：`onStart` / `onTick` 由本执行器产生；`onSelect` / `onHoverIn` /
//! `onHoverOut` 由宿主把拾取结果喂进 [`GraphVm::select`] / [`GraphVm::hover`]，
//! 再按规范沿节点树**向上冒泡**到第一个带对应事件的祖先。

use std::collections::{BTreeMap, VecDeque};

use super::graph::{FlowRef, Graph, Source};
use super::host::GraphHost;
use super::ops_math;
use super::value::{RefValue, Value};
use super::vm_ease::{bezier, lerp_value, pseudo_random};

/// 一组值插座。
pub type Sockets = BTreeMap<String, Value>;

/// 单个节点的运行时状态。
#[derive(Debug, Default, Clone)]
pub(super) struct NodeRt {
    pub(super) cache: Sockets,
    /// 计数器（`flow/doN` 的 count、`flow/for` 的 index 等）。
    pub(super) counters: BTreeMap<String, i64>,
    pub(super) used: Vec<bool>,
    pub(super) last_delay: Option<u64>,
    pub(super) last_time: f64,
    /// 事件负载（`event/receive` / `onSelect` / `onHover*` 的输出值）。
    pub(super) payload: Sockets,
    /// 被流激活过（`math/random` 靠它决定是否重算）。
    pub(super) activated: bool,
    pub(super) warned: bool,
}

/// 已排程的延迟激活。
#[derive(Debug, Clone)]
pub(super) struct DelayRun {
    pub(super) id: u64,
    pub(super) at: f64,
    pub(super) target: FlowRef,
    pub(super) cancelled: bool,
}

/// 动画 `done` 流监视。
#[derive(Debug, Clone)]
pub(super) struct AnimWatch {
    pub(super) anim: u32,
    pub(super) target: FlowRef,
}

/// 插值目标。
#[derive(Debug, Clone)]
pub(super) enum InterpTarget {
    Variable(usize),
    Pointer(String),
}

/// 进行中的插值。
#[derive(Debug, Clone)]
pub(super) struct Interp {
    pub(super) target: InterpTarget,
    pub(super) from: Value,
    pub(super) to: Value,
    pub(super) start: f64,
    pub(super) duration: f64,
    pub(super) p1: [f64; 2],
    pub(super) p2: [f64; 2],
    pub(super) done: Option<FlowRef>,
}

/// 行为图执行器。
///
/// `Clone` 是给 `Scene: Clone` 用的（场景栈快照 / 事务影子副本会把整份场景拷一份）：
/// 运行态（变量、定时器、插值进度）跟着一起复制，副本与原件此后各自独立推进。
#[derive(Debug, Clone)]
pub struct GraphVm {
    pub(super) graph: Graph,
    pub(super) variables: Vec<Value>,
    pub(super) rt: Vec<NodeRt>,
    pub(super) queue: VecDeque<(usize, String)>,
    pub(super) delays: Vec<DelayRun>,
    pub(super) interps: Vec<Interp>,
    pub(super) anims: Vec<AnimWatch>,
    pub(super) next_delay: u64,
    /// 图开始执行以来的秒数。
    pub time: f64,
    /// 上一次 tick 的间隔。
    pub last_tick: f64,
    /// 运行期告警（未支持操作、指针解析失败等），每个节点最多一条。
    pub warnings: Vec<String>,
    /// 单次流激活允许的节点执行步数（防坏图把一帧吃光）。
    pub max_steps_per_frame: usize,
    /// 是否在跑。
    pub running: bool,
    /// 最近一次 `debug/log` 的文本。
    pub(super) last_log: Option<String>,
    /// `event/stopPropagation` 是否已截断冒泡。
    pub(super) propagation_stopped: bool,
    pub(super) steps: usize,
    pub(super) depth: usize,
}

pub(super) const MAX_DEPTH: usize = 96;
pub(super) const MAX_LOOP: i64 = 1_000_000;

impl GraphVm {
    /// 用一张图建执行器（变量取初值，节点状态清空）。
    pub fn new(graph: Graph) -> Self {
        let variables = graph.variables.iter().map(|v| v.value.clone()).collect();
        let rt = vec![NodeRt::default(); graph.nodes.len()];
        Self {
            graph,
            variables,
            rt,
            queue: VecDeque::new(),
            delays: Vec::new(),
            interps: Vec::new(),
            anims: Vec::new(),
            next_delay: 1,
            time: 0.0,
            last_tick: 0.0,
            warnings: Vec::new(),
            max_steps_per_frame: 4_000,
            running: true,
            last_log: None,
            propagation_stopped: false,
            steps: 0,
            depth: 0,
        }
    }

    /// 图。
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// 读变量。
    pub fn variable(&self, index: usize) -> Option<&Value> {
        self.variables.get(index)
    }

    /// 写变量（外部脚本 / 测试用；图内写请走 `variable/set`）。
    pub fn set_variable(&mut self, index: usize, value: Value) {
        if let Some(slot) = self.variables.get_mut(index) {
            *slot = value;
        }
    }

    /// 启动：时间归零，激活全部 `event/onStart` 节点的 `out`。
    pub fn start(&mut self, host: &mut dyn GraphHost) {
        self.time = 0.0;
        self.last_tick = 0.0;
        self.running = true;
        self.steps = 0;
        let starts = self.graph.nodes_with_op("event/onStart");
        for node in starts {
            self.rt[node]
                .payload
                .insert("event".into(), Value::Ref(RefValue::Event(0)));
            self.activate_socket(node, "out", host);
        }
        self.drain(host);
    }

    /// 推进一帧。
    pub fn tick(&mut self, dt: f64, host: &mut dyn GraphHost) {
        if !self.running {
            return;
        }
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        self.time += dt;
        self.last_tick = dt;
        self.steps = 0;

        self.step_interps(host);
        self.step_delays(host);
        self.poll_animations(host);

        let ticks = self.graph.nodes_with_op("event/onTick");
        for node in ticks {
            let payload = &mut self.rt[node].payload;
            payload.insert("timeSinceStart".into(), Value::Float(self.time));
            payload.insert("timeSinceLastTick".into(), Value::Float(dt));
            payload.insert("event".into(), Value::Ref(RefValue::Event(0)));
            self.activate_socket(node, "out", host);
        }
        self.drain(host);
    }

    /// 外部发一个自定义事件（`events[i]`）。
    pub fn send_custom_event(
        &mut self,
        index: usize,
        values: &[(String, Value)],
        host: &mut dyn GraphHost,
    ) {
        if index >= self.graph.events.len() {
            return;
        }
        host.send_custom_event(index, values);
        self.dispatch_event(index, values, host);
    }

    /// 选中事件：从命中的节点沿父链冒泡，激活第一个带 `event/onSelect` 的祖先。
    pub fn select(
        &mut self,
        node: u32,
        point: [f64; 3],
        ray_origin: [f64; 3],
        host: &mut dyn GraphHost,
    ) {
        let mut cursor = Some(node);
        let mut hops = 0;
        while let Some(n) = cursor {
            hops += 1;
            if hops > 64 {
                break;
            }
            for vm_node in self.handlers_for("event/onSelect", n) {
                let payload = &mut self.rt[vm_node].payload;
                payload.insert("selectedNode".into(), Value::Ref(RefValue::Node(n)));
                payload.insert("controllerIndex".into(), Value::Int(0));
                payload.insert("selectionPoint".into(), Value::Float3(point));
                payload.insert("selectionRayOrigin".into(), Value::Float3(ray_origin));
                payload.insert("event".into(), Value::Ref(RefValue::Event(0)));
                self.activate_socket(vm_node, "out", host);
            }
            cursor = host.node_parent(n);
        }
        self.drain(host);
    }

    /// 悬停事件：`entered = Some(node)` 表示进入该节点，`None` 表示离开上一个。
    pub fn hover(&mut self, entered: Option<u32>, host: &mut dyn GraphHost) {
        match entered {
            Some(n) => {
                let mut cursor = Some(n);
                let mut hops = 0;
                while let Some(c) = cursor {
                    hops += 1;
                    if hops > 64 {
                        break;
                    }
                    for vm_node in self.handlers_for("event/onHoverIn", c) {
                        let payload = &mut self.rt[vm_node].payload;
                        payload.insert("hoveredNode".into(), Value::Ref(RefValue::Node(n)));
                        payload.insert("controllerIndex".into(), Value::Int(0));
                        payload.insert("event".into(), Value::Ref(RefValue::Event(0)));
                        self.activate_socket(vm_node, "out", host);
                    }
                    cursor = host.node_parent(c);
                }
            }
            None => {
                // 离开：对全部 onHoverOut 节点派发，`hoveredNode` 置空。
                for node in self.graph.nodes_with_op("event/onHoverOut") {
                    let payload = &mut self.rt[node].payload;
                    payload.insert("hoveredNode".into(), Value::Ref(RefValue::Null));
                    payload.insert("controllerIndex".into(), Value::Int(0));
                    payload.insert("event".into(), Value::Ref(RefValue::Event(0)));
                    self.activate_socket(node, "out", host);
                }
            }
        }
        self.drain(host);
    }

    /// 某个操作有没有实现（供覆盖率报告 / 测试断言）。
    pub fn supports_op(op: &str) -> bool {
        if op.starts_with("math/") || op.starts_with("type/") || op.starts_with("ref/") {
            return true;
        }
        matches!(
            op,
            "flow/sequence"
                | "flow/branch"
                | "flow/switch"
                | "flow/while"
                | "flow/for"
                | "flow/doN"
                | "flow/multiGate"
                | "flow/setDelay"
                | "flow/cancelDelay"
                | "flow/throttle"
                | "flow/waitAll"
                | "variable/get"
                | "variable/set"
                | "variable/interpolate"
                | "pointer/get"
                | "pointer/set"
                | "pointer/interpolate"
                | "animation/start"
                | "animation/stop"
                | "animation/stopAt"
                | "event/onStart"
                | "event/onTick"
                | "event/send"
                | "event/receive"
                | "event/stopPropagation"
                | "event/onSelect"
                | "event/onHoverIn"
                | "event/onHoverOut"
                | "debug/log"
        )
    }

    // ---- 内部 ----

    pub(super) fn handlers_for(&self, op: &str, node: u32) -> Vec<usize> {
        self.graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.op(&self.graph) == op
                    && n.config_int(&self.graph, "nodeIndex") == Some(node as i32)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub(super) fn dispatch_event(
        &mut self,
        index: usize,
        values: &[(String, Value)],
        host: &mut dyn GraphHost,
    ) {
        let receivers: Vec<usize> = self
            .graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.op(&self.graph) == "event/receive"
                    && n.config_int(&self.graph, "event") == Some(index as i32)
            })
            .map(|(i, _)| i)
            .collect();
        for node in receivers {
            let payload = &mut self.rt[node].payload;
            for (k, v) in values {
                payload.insert(k.clone(), v.clone());
            }
            payload.insert("event".into(), Value::Ref(RefValue::Event(index as u32)));
            self.activate_socket(node, "out", host);
        }
    }

    pub(super) fn drain(&mut self, host: &mut dyn GraphHost) {
        while let Some((node, socket)) = self.queue.pop_front() {
            self.exec_node(node, &socket, host, 0);
        }
    }

    pub(super) fn activate_socket(&mut self, node: usize, socket: &str, host: &mut dyn GraphHost) {
        self.queue.push_back((node, socket.to_string()));
        // 立即排空，保证 `flow/sequence` 的顺序语义（后一个出口看到前一个的副作用）。
        if self.queue.len() == 1 {
            self.drain(host);
        }
    }

    pub(super) fn activate_flow(&mut self, target: &FlowRef, host: &mut dyn GraphHost) {
        self.exec_node(target.node, &target.socket, host, self.depth + 1);
    }

    pub(super) fn warn(&mut self, node: usize, message: &str) {
        if self.warnings.len() < 256 {
            self.warnings.push(format!("node {node}: {message}"));
        }
    }

    // ---- 输入 / 输出求值 ----

    pub(super) fn input(
        &mut self,
        node: usize,
        name: &str,
        host: &mut dyn GraphHost,
        depth: usize,
    ) -> Option<Value> {
        let src = self.graph.nodes.get(node)?.values.get(name)?.clone();
        match src {
            Source::Const(v) | Source::Default(v) => Some(v),
            Source::Link { node: from, socket } => self.out_value(from, &socket, host, depth),
        }
    }

    pub(super) fn out_value(
        &mut self,
        node: usize,
        socket: &str,
        host: &mut dyn GraphHost,
        depth: usize,
    ) -> Option<Value> {
        if node >= self.graph.nodes.len() || depth > MAX_DEPTH {
            return None;
        }
        self.ensure_outputs(node, host, depth);
        self.rt[node].cache.get(socket).cloned()
    }

    pub(super) fn ensure_outputs(&mut self, node: usize, host: &mut dyn GraphHost, depth: usize) {
        let op = self.graph.nodes[node].op(&self.graph).to_string();
        // `math/random`：输出保持，直到该节点再次被流激活（规范唯一能观察到保持语义的操作）。
        if op == "math/random"
            && self.rt[node].cache.contains_key("value")
            && !self.rt[node].activated
        {
            return;
        }

        let mut map = Sockets::new();

        if op.starts_with("math/") {
            let inputs = self.collect_inputs(node, host, depth);
            if let Some(v) = ops_math::eval(&op, &inputs) {
                map.extend(v);
            } else if op == "math/random" {
                map.insert("value".into(), Value::Float(pseudo_random(node, self.time)));
            } else if let Some(cases) = self.math_switch(&op, node, &inputs) {
                map = cases;
            }
        } else if op.starts_with("type/") || op.starts_with("ref/") {
            let inputs = self.collect_inputs(node, host, depth);
            if let Some(v) = ops_math::eval(&op, &inputs) {
                map.extend(v);
            }
        } else {
            match op.as_str() {
                "variable/get" => {
                    if let Some(i) = self.graph.nodes[node].config_int(&self.graph, "variable") {
                        if let Some(v) = self.variables.get(i.max(0) as usize) {
                            map.insert("value".into(), v.clone());
                        }
                    }
                }
                "pointer/get" => {
                    let pointer = self.graph.nodes[node]
                        .config_str("pointer")
                        .map(String::from)
                        .unwrap_or_default();
                    let resolved = self.resolve_pointer(node, &pointer, host, depth);
                    let value = resolved.and_then(|p| host.pointer_get(&p));
                    map.insert("isValid".into(), Value::Bool(value.is_some()));
                    map.insert("value".into(), value.unwrap_or(Value::Float(f64::NAN)));
                }
                "flow/for" => {
                    let idx = *self.rt[node].counters.get("index").unwrap_or(&0);
                    map.insert("index".into(), Value::Int(idx as i32));
                }
                "flow/doN" => {
                    let c = *self.rt[node].counters.get("currentCount").unwrap_or(&0);
                    map.insert("currentCount".into(), Value::Int(c as i32));
                }
                "flow/multiGate" => {
                    let last = self.rt[node]
                        .counters
                        .get("lastIndex")
                        .copied()
                        .unwrap_or(-1);
                    map.insert("lastIndex".into(), Value::Int(last as i32));
                }
                "flow/setDelay" => {
                    map.insert(
                        "lastDelay".into(),
                        match self.rt[node].last_delay {
                            Some(id) => Value::Ref(RefValue::Delay(id)),
                            None => Value::Ref(RefValue::Null),
                        },
                    );
                }
                "flow/throttle" => {
                    map.insert(
                        "lastRemainingTime".into(),
                        Value::Float(self.rt[node].last_time),
                    );
                }
                "flow/waitAll" => {
                    let remaining = self.rt[node].used.iter().filter(|u| !**u).count() as i32;
                    map.insert("remainingInputs".into(), Value::Int(remaining));
                }
                "event/onTick" => {
                    map.insert("timeSinceStart".into(), Value::Float(self.time));
                    map.insert("timeSinceLastTick".into(), Value::Float(self.last_tick));
                    map.insert("event".into(), Value::Ref(RefValue::Event(0)));
                }
                "event/onStart" | "event/onSelect" | "event/onHoverIn" | "event/onHoverOut"
                | "event/receive" => {
                    map.extend(self.rt[node].payload.clone());
                }
                _ => {}
            }
        }

        self.rt[node].cache = map;
        self.rt[node].activated = false;
    }

    pub(super) fn collect_inputs(
        &mut self,
        node: usize,
        host: &mut dyn GraphHost,
        depth: usize,
    ) -> Sockets {
        let names: Vec<String> = self.graph.nodes[node].values.keys().cloned().collect();
        let mut map = Sockets::new();
        for name in names {
            if let Some(v) = self.input(node, &name, host, depth + 1) {
                map.insert(name, v);
            }
        }
        map
    }

    pub(super) fn math_switch(
        &mut self,
        op: &str,
        node: usize,
        inputs: &Sockets,
    ) -> Option<Sockets> {
        if op != "math/switch" {
            return None;
        }
        let sel = inputs.get("selection")?.as_index()?;
        let cases = self.graph.nodes[node].config_ints("cases");
        let key = if cases.iter().any(|c| *c as i64 == sel) {
            sel.to_string()
        } else {
            "default".to_string()
        };
        let v = inputs.get(&key)?.clone();
        let mut m = Sockets::new();
        m.insert("value".into(), v);
        Some(m)
    }

    pub(super) fn apply_variable_set(
        &mut self,
        node: usize,
        host: &mut dyn GraphHost,
        depth: usize,
    ) {
        let vars = self.graph.nodes[node].config_ints("variables");
        for (slot, var_index) in vars.iter().enumerate() {
            let name = slot.to_string();
            // 规范里插座 id 就是变量下标；这里两种写法都收（slot 序 与 变量下标同名）。
            let value = self
                .input(node, &name, host, depth)
                .or_else(|| self.input(node, &var_index.to_string(), host, depth));
            if let (Some(v), Some(slot)) = (value, self.variables.get_mut(*var_index as usize)) {
                *slot = v;
            }
        }
    }

    pub(super) fn emit_log(&mut self, node: usize, host: &mut dyn GraphHost, depth: usize) {
        let severity = self.graph.nodes[node]
            .config_int(&self.graph, "severity")
            .unwrap_or(0);
        let template = self.graph.nodes[node]
            .config_str("message")
            .unwrap_or("")
            .to_string();
        let names: Vec<String> = self.graph.nodes[node].values.keys().cloned().collect();
        let mut msg = template;
        for name in names {
            if let Some(v) = self.input(node, &name, host, depth) {
                msg = msg.replace(&format!("{{{name}}}"), &v.to_string());
            }
        }
        host.log(severity, &msg);
        self.last_log = Some(msg);
    }

    pub(super) fn emit_event(&mut self, node: usize, host: &mut dyn GraphHost, depth: usize) {
        let Some(index) = self.graph.nodes[node].config_int(&self.graph, "event") else {
            return;
        };
        let index = index.max(0) as usize;
        let names: Vec<String> = self.graph.nodes[node].values.keys().cloned().collect();
        let mut values = Vec::new();
        for name in names {
            if let Some(v) = self.input(node, &name, host, depth) {
                values.push((name, v));
            }
        }
        self.dispatch_event(index, &values, host);
        host.send_custom_event(index, &values);
    }

    // ---- 帧推进 ----

    pub(super) fn step_delays(&mut self, host: &mut dyn GraphHost) {
        let now = self.time;
        let mut due = Vec::new();
        for d in &mut self.delays {
            if !d.cancelled && d.at <= now {
                due.push(d.target.clone());
            }
        }
        self.delays.retain(|d| !d.cancelled && d.at > now);
        for t in due {
            self.activate_flow(&t, host);
        }
    }

    pub(super) fn poll_animations(&mut self, host: &mut dyn GraphHost) {
        let mut due = Vec::new();
        self.anims.retain(|w| {
            if host.animation_finished(w.anim) {
                due.push(w.target.clone());
                false
            } else {
                true
            }
        });
        for t in due {
            self.activate_flow(&t, host);
        }
    }

    pub(super) fn step_interps(&mut self, host: &mut dyn GraphHost) {
        let now = self.time;
        let mut finished = Vec::new();
        // 先把插值表整体取出来：写回变量 / 指针都要 `&mut self`，不能边迭代边借。
        let mut interps = std::mem::take(&mut self.interps);
        interps.retain_mut(|i| {
            let raw = if i.duration <= 0.0 {
                1.0
            } else {
                ((now - i.start) / i.duration).clamp(0.0, 1.0)
            };
            let t = bezier(raw, i.p1, i.p2);
            let v = lerp_value(&i.from, &i.to, t);
            match &i.target {
                InterpTarget::Variable(idx) => {
                    if let Some(slot) = self.variables.get_mut(*idx) {
                        *slot = v;
                    }
                }
                InterpTarget::Pointer(p) => {
                    host.pointer_set(p, &v);
                }
            }
            if raw >= 1.0 {
                finished.push(i.done.clone());
                false
            } else {
                true
            }
        });
        self.interps = interps;
        for t in finished.into_iter().flatten() {
            self.activate_flow(&t, host);
        }
    }

    /// 启动指针插值（`pointer/interpolate` 的执行体）。
    pub fn start_pointer_interpolation(&mut self, node: usize, host: &mut dyn GraphHost) -> bool {
        let template = self.graph.nodes[node]
            .config_str("pointer")
            .map(String::from)
            .unwrap_or_default();
        let Some(pointer) = self.resolve_pointer(node, &template, host, 0) else {
            return false;
        };
        let to = self.input(node, "value", host, 0);
        let dur = self
            .input(node, "duration", host, 0)
            .and_then(|v| v.as_f64());
        let (Some(to), Some(duration)) = (to, dur.filter(|d| d.is_finite() && *d >= 0.0)) else {
            return false;
        };
        let from = host.pointer_get(&pointer).unwrap_or_else(|| to.clone());
        let p1 = self
            .input(node, "p1", host, 0)
            .and_then(|v| v.floats().map(|f| [f[0], f[1]]))
            .unwrap_or([0.0, 0.0]);
        let p2 = self
            .input(node, "p2", host, 0)
            .and_then(|v| v.floats().map(|f| [f[0], f[1]]))
            .unwrap_or([1.0, 1.0]);
        let done = self.graph.nodes[node].flows.get("done").cloned();
        self.interps.push(Interp {
            target: InterpTarget::Pointer(pointer),
            from,
            to,
            start: self.time,
            duration,
            p1,
            p2,
            done,
        });
        true
    }

    /// 最近一次 `debug/log` 的文本（测试用）。
    pub fn last_log(&self) -> Option<&str> {
        self.last_log.as_deref()
    }

    /// 未支持操作的清单（覆盖率报告用）。
    pub fn unsupported_ops(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .graph
            .op_histogram()
            .into_keys()
            .filter(|op| !op.is_empty() && !Self::supports_op(op))
            .collect();
        v.sort();
        v
    }

    /// 冒泡是否被 `event/stopPropagation` 截断。
    pub fn propagation_stopped(&self) -> bool {
        self.propagation_stopped
    }
}

// ---- 拆分说明 ----
// 单节点执行与 `flow/*`（会改执行位置的那一半）在 `vm_flow.rs`；
// 伪随机 / 贝塞尔缓动 / 值插值在 `vm_ease.rs`；契约测试在 `vm_tests.rs`。
// 拆的是文件，不是语义：所有方法仍是同一个 `GraphVm` 的 `impl`。

#[cfg(test)]
#[path = "vm_tests.rs"]
mod tests;
