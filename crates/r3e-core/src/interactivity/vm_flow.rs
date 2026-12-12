//! 行为图的「流」这一半：单节点执行、`flow/*` 操作、指针模板与动画/变量的流副作用。
//!
//! 从 `vm.rs` 拆出来只为守住单文件行数上限（`xtask/size_debt.json` 的口径是
//! **不许新增超过 800 行的文件**）。这里没有独立语义 —— 全部是 `GraphVm` 的
//! `impl`，靠 `pub(super)` 字段与 `vm.rs` 共享同一份运行时状态，拆的是文件不是概念。
//!
//! 之所以按「流 / 值」而不用别的切法：`flow/*` 是唯一会**改变执行位置**的一组操作
//! （循环、分支、延迟、调试断点），它读的是值、写的是流；值求值那一侧完全不关心
//! 谁在调用它。这条缝比按行数平均切更经得住后续加操作。

use super::graph::FlowRef;
use super::host::{ref_index, GraphHost};
use super::value::RefValue;
use super::vm::{AnimWatch, DelayRun, GraphVm, Interp, InterpTarget, MAX_DEPTH, MAX_LOOP};

impl GraphVm {
    pub(super) fn exec_node(
        &mut self,
        node: usize,
        socket: &str,
        host: &mut dyn GraphHost,
        depth: usize,
    ) {
        if !self.running || node >= self.graph.nodes.len() {
            return;
        }
        if depth > MAX_DEPTH {
            self.warn(node, "流激活嵌套超过深度上限，已截断");
            return;
        }
        if self.steps >= self.max_steps_per_frame {
            self.warn(node, "本帧步数超限，剩余激活已丢弃");
            return;
        }
        self.steps += 1;
        self.rt[node].activated = true;

        let op = self.graph.nodes[node].op(&self.graph).to_string();
        if op.is_empty() {
            return;
        }
        self.depth = depth;

        if op.starts_with("flow/") {
            self.exec_flow(node, socket, &op, host, depth);
            return;
        }
        if !Self::supports_op(&op) {
            if !self.rt[node].warned {
                self.rt[node].warned = true;
                self.warn(node, &format!("未支持的操作 `{op}`，按规范降级为 no-op"));
            }
            return;
        }

        self.ensure_outputs(node, host, depth);

        let flows = self.graph.nodes[node].flows.clone();
        let fire = |vm: &mut Self, name: &str, host: &mut dyn GraphHost| {
            if let Some(t) = flows.get(name).cloned() {
                vm.activate_flow(&t, host);
            }
        };

        match op.as_str() {
            "variable/set" => {
                self.apply_variable_set(node, host, depth);
                fire(self, "out", host);
            }
            "variable/interpolate" => {
                if self.start_variable_interpolation(node, host) {
                    fire(self, "out", host);
                } else {
                    fire(self, "err", host);
                }
            }
            "pointer/set" => {
                let template = self.graph.nodes[node]
                    .config_str("pointer")
                    .map(String::from)
                    .unwrap_or_default();
                let value = self.input(node, "value", host, depth);
                let wrote = match (self.resolve_pointer(node, &template, host, depth), value) {
                    (Some(pointer), Some(v)) => host.pointer_set(&pointer, &v),
                    _ => false,
                };
                fire(self, if wrote { "out" } else { "err" }, host);
            }
            "pointer/interpolate" => {
                if self.start_pointer_interpolation(node, host) {
                    fire(self, "out", host);
                } else {
                    fire(self, "err", host);
                }
            }
            "debug/log" => {
                self.emit_log(node, host, depth);
                fire(self, "out", host);
            }
            "event/send" => {
                self.emit_event(node, host, depth);
                fire(self, "out", host);
            }
            "event/stopPropagation" => {
                self.propagation_stopped = self
                    .input(node, "stopImmediate", host, depth)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                fire(self, "out", host);
            }
            "animation/start" => {
                let ok = self.animation_start(node, host, depth);
                fire(self, if ok { "out" } else { "err" }, host);
            }
            "animation/stop" => {
                let ok = self
                    .input(node, "animation", host, depth)
                    .and_then(|v| ref_index(&v))
                    .map(|i| host.animation_stop(i))
                    .unwrap_or(false);
                fire(self, if ok { "out" } else { "err" }, host);
            }
            "animation/stopAt" => {
                let anim = self
                    .input(node, "animation", host, depth)
                    .and_then(|v| ref_index(&v));
                let time = self
                    .input(node, "stopTime", host, depth)
                    .and_then(|v| v.as_f64());
                let ok = match (anim, time.filter(|t| t.is_finite() && *t >= 0.0)) {
                    (Some(a), Some(t)) if host.animation_stop_at(a, t) => {
                        self.anims.push(AnimWatch {
                            anim: a,
                            target: FlowRef {
                                node,
                                socket: "done".into(),
                            },
                        });
                        true
                    }
                    _ => false,
                };
                fire(self, if ok { "out" } else { "err" }, host);
            }
            _ => fire(self, "out", host),
        }
    }

    pub(super) fn animation_start(
        &mut self,
        node: usize,
        host: &mut dyn GraphHost,
        depth: usize,
    ) -> bool {
        let Some(anim) = self
            .input(node, "animation", host, depth)
            .and_then(|v| ref_index(&v))
        else {
            return false;
        };
        let start = self
            .input(node, "startTime", host, depth)
            .and_then(|v| v.as_f64());
        let end = self
            .input(node, "endTime", host, depth)
            .and_then(|v| v.as_f64());
        let speed = self
            .input(node, "speed", host, depth)
            .and_then(|v| v.as_f64());
        let (Some(start), Some(end), Some(speed)) = (start, end, speed) else {
            return false;
        };
        if !(start.is_finite() && end.is_finite() && speed.is_finite())
            || end < start
            || speed <= 0.0
        {
            return false;
        }
        if !host.animation_start(anim, start, end, speed) {
            return false;
        }
        self.anims.push(AnimWatch {
            anim,
            target: FlowRef {
                node,
                socket: "done".into(),
            },
        });
        true
    }

    pub(super) fn start_variable_interpolation(
        &mut self,
        node: usize,
        host: &mut dyn GraphHost,
    ) -> bool {
        let Some(index) = self.graph.nodes[node].config_int(&self.graph, "variable") else {
            return false;
        };
        let index = index.max(0) as usize;
        let Some(to) = self.input(node, "value", host, 0) else {
            return false;
        };
        let dur = self
            .input(node, "duration", host, 0)
            .and_then(|v| v.as_f64());
        let Some(duration) = dur.filter(|d| d.is_finite() && *d >= 0.0) else {
            return false;
        };
        let from = self
            .variables
            .get(index)
            .cloned()
            .unwrap_or_else(|| to.clone());
        let p1 = self
            .input(node, "p1", host, 0)
            .and_then(|v| v.floats().map(|f| [f[0], f[1]]))
            .unwrap_or([0.0, 0.0]);
        let p2 = self
            .input(node, "p2", host, 0)
            .and_then(|v| v.floats().map(|f| [f[0], f[1]]))
            .unwrap_or([1.0, 1.0]);
        self.interps.push(Interp {
            target: InterpTarget::Variable(index),
            from,
            to,
            start: self.time,
            duration,
            p1,
            p2,
            done: self.graph.nodes[node].flows.get("done").cloned(),
        });
        true
    }

    /// 把 `pointer` 模板里的 `{x}` / `[x]` 换成输入插座的值。
    pub(super) fn resolve_pointer(
        &mut self,
        node: usize,
        template: &str,
        host: &mut dyn GraphHost,
        depth: usize,
    ) -> Option<String> {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(open) = rest.find(['{', '[']) {
            out.push_str(&rest[..open]);
            let close_ch = if rest.as_bytes()[open] == b'{' {
                '}'
            } else {
                ']'
            };
            let Some(end) = rest[open..].find(close_ch) else {
                out.push_str(&rest[open..]);
                return Some(out);
            };
            let name = &rest[open + 1..open + end];
            let value = self.input(node, name, host, depth)?;
            let text = match (close_ch, &value) {
                ('}', v) => ref_index(v)?.to_string(),
                (_, v) => v.as_index()?.to_string(),
            };
            out.push_str(&text);
            rest = &rest[open + end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }

    // ---- 流控 ----

    pub(super) fn exec_flow(
        &mut self,
        node: usize,
        socket: &str,
        op: &str,
        host: &mut dyn GraphHost,
        depth: usize,
    ) {
        let flows = self.graph.nodes[node].flows.clone();
        let pick = |name: &str| flows.get(name).cloned();

        match op {
            "flow/sequence" => {
                if socket != "in" {
                    return;
                }
                let mut keys: Vec<&String> = flows.keys().collect();
                keys.sort();
                let targets: Vec<FlowRef> = keys.iter().map(|k| flows[*k].clone()).collect();
                for t in targets {
                    self.activate_flow(&t, host);
                }
            }
            "flow/branch" => {
                if socket != "in" {
                    return;
                }
                let cond = self
                    .input(node, "condition", host, depth)
                    .and_then(|v| v.as_bool());
                if let Some(t) = pick(if cond == Some(true) { "true" } else { "false" }) {
                    self.activate_flow(&t, host);
                }
            }
            "flow/switch" => {
                if socket != "in" {
                    return;
                }
                let sel = self
                    .input(node, "selection", host, depth)
                    .and_then(|v| v.as_index());
                let cases = self.graph.nodes[node].config_ints("cases");
                let key = match sel {
                    Some(s) if cases.iter().any(|c| *c as i64 == s) => s.to_string(),
                    _ => "default".to_string(),
                };
                if let Some(t) = pick(&key) {
                    self.activate_flow(&t, host);
                }
            }
            "flow/while" => {
                if socket != "in" {
                    return;
                }
                let body = pick("loopBody");
                let mut guard = 0;
                loop {
                    let cond = self
                        .input(node, "condition", host, depth)
                        .and_then(|v| v.as_bool());
                    if cond != Some(true) {
                        break;
                    }
                    guard += 1;
                    if guard > MAX_LOOP || self.steps >= self.max_steps_per_frame {
                        self.warn(node, "flow/while 达到迭代上限，已退出循环");
                        break;
                    }
                    if let Some(t) = &body {
                        self.activate_flow(t, host);
                    } else {
                        break;
                    }
                }
                if let Some(t) = pick("completed") {
                    self.activate_flow(&t, host);
                }
            }
            "flow/for" => {
                if socket != "in" {
                    return;
                }
                let start = self
                    .input(node, "startIndex", host, depth)
                    .and_then(|v| v.as_index())
                    .unwrap_or(0);
                let end = self
                    .input(node, "endIndex", host, depth)
                    .and_then(|v| v.as_index())
                    .unwrap_or(0);
                let body = pick("loopBody");
                let mut i = start;
                while i < end {
                    if self.steps >= self.max_steps_per_frame {
                        self.warn(node, "flow/for 达到本帧步数上限，已截断");
                        break;
                    }
                    self.rt[node].counters.insert("index".into(), i);
                    if let Some(t) = &body {
                        self.activate_flow(t, host);
                    } else {
                        break;
                    }
                    i += 1;
                }
                if let Some(t) = pick("completed") {
                    self.activate_flow(&t, host);
                }
            }
            "flow/doN" => {
                if socket == "reset" {
                    self.rt[node].counters.insert("currentCount".into(), 0);
                    return;
                }
                let n = self
                    .input(node, "n", host, depth)
                    .and_then(|v| v.as_index())
                    .unwrap_or(0);
                let count = *self.rt[node].counters.get("currentCount").unwrap_or(&0);
                if count < n {
                    self.rt[node]
                        .counters
                        .insert("currentCount".into(), count + 1);
                    if let Some(t) = pick("out") {
                        self.activate_flow(&t, host);
                    }
                }
            }
            "flow/multiGate" => {
                if socket == "reset" {
                    self.rt[node].counters.insert("lastIndex".into(), -1);
                    self.rt[node].used = Vec::new();
                    return;
                }
                let mut keys: Vec<String> = flows.keys().cloned().collect();
                keys.sort();
                if keys.is_empty() {
                    return;
                }
                if self.rt[node].used.len() != keys.len() {
                    self.rt[node].used = vec![false; keys.len()];
                }
                let is_loop = self.graph.nodes[node].config_bool("isLoop", false);
                let pick_idx = self.rt[node]
                    .used
                    .iter()
                    .position(|u| !*u)
                    .unwrap_or_else(|| if is_loop { 0 } else { keys.len() - 1 });
                if is_loop && self.rt[node].used.iter().all(|u| *u) {
                    self.rt[node].used = vec![false; keys.len()];
                }
                self.rt[node].used[pick_idx] = true;
                self.rt[node]
                    .counters
                    .insert("lastIndex".into(), pick_idx as i64);
                let t = flows[&keys[pick_idx]].clone();
                self.activate_flow(&t, host);
            }
            "flow/setDelay" => {
                if socket == "cancel" {
                    let id = self.rt[node].last_delay;
                    for d in &mut self.delays {
                        if Some(d.id) == id {
                            d.cancelled = true;
                        }
                    }
                    return;
                }
                let dur = self
                    .input(node, "duration", host, depth)
                    .and_then(|v| v.as_f64());
                match dur {
                    Some(d) if d.is_finite() && d >= 0.0 => {
                        let id = self.next_delay;
                        self.next_delay += 1;
                        let at = self.time + d;
                        self.rt[node].last_delay = Some(id);
                        if let Some(t) = pick("done") {
                            self.delays.push(DelayRun {
                                id,
                                at,
                                target: t,
                                cancelled: false,
                            });
                        }
                        if let Some(t) = pick("out") {
                            self.activate_flow(&t, host);
                        }
                    }
                    _ => {
                        if let Some(t) = pick("err") {
                            self.activate_flow(&t, host);
                        }
                    }
                }
            }
            "flow/cancelDelay" => {
                let id = self
                    .input(node, "delay", host, depth)
                    .and_then(|v| match v.as_ref()? {
                        RefValue::Delay(id) => Some(id),
                        _ => None,
                    });
                if let Some(id) = id {
                    for d in &mut self.delays {
                        if d.id == id {
                            d.cancelled = true;
                        }
                    }
                }
                if let Some(t) = pick("out") {
                    self.activate_flow(&t, host);
                }
            }
            "flow/throttle" => {
                if socket == "reset" {
                    self.rt[node].last_time = f64::NAN;
                    return;
                }
                let dur = self
                    .input(node, "duration", host, depth)
                    .and_then(|v| v.as_f64());
                let Some(dur) = dur.filter(|d| d.is_finite() && *d >= 0.0) else {
                    if let Some(t) = pick("err") {
                        self.activate_flow(&t, host);
                    }
                    return;
                };
                let remaining = match self.rt[node].last_time {
                    t if t.is_finite() => (t + dur - self.time).max(0.0),
                    _ => 0.0,
                };
                self.rt[node].last_time = remaining;
                if remaining <= 0.0 {
                    self.rt[node].last_time = dur;
                    if let Some(t) = pick("out") {
                        self.activate_flow(&t, host);
                    }
                }
            }
            "flow/waitAll" => {
                if socket == "reset" {
                    self.rt[node].used = Vec::new();
                    return;
                }
                let count = self.graph.nodes[node]
                    .config_int(&self.graph, "inputFlows")
                    .unwrap_or(0)
                    .max(0) as usize;
                let idx: usize = socket.parse().unwrap_or(0);
                if self.rt[node].used.len() != count {
                    self.rt[node].used = vec![false; count];
                }
                if idx < count {
                    self.rt[node].used[idx] = true;
                }
                if self.rt[node].used.iter().all(|u| *u) {
                    if let Some(t) = pick("completed") {
                        self.activate_flow(&t, host);
                    }
                } else if let Some(t) = pick("out") {
                    self.activate_flow(&t, host);
                }
            }
            _ => {
                if socket == "in" {
                    if let Some(t) = pick("out") {
                        self.activate_flow(&t, host);
                    }
                }
            }
        }
    }
}
