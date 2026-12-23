//! morph（形变目标）权重动画的数据模型与采样（方案 §4.1，P1）。
//!
//! 从 `anim.rs` 拆出来的理由与 `morph_import` 一类文件同：`anim.rs` 已贴着 800 行
//! 上限，而这段是纯数据承载 + 纯函数求值，与节点 TRS 动画没有任何共享状态。
//!
//! 与旧 `MorphTrack` 的差别（方案 §4.1）：
//!
//! * **按通道聚合**：一条 glTF `path="weights"` 通道 = 一个 [`MorphChannel`]，`times`
//!   只存一份；旧模型每个 `(mesh, target)` 一条轨、把时间轴复制 N 份（`MorphStressTest`
//!   是 8 份）。
//! * **口径是 node 不是 mesh**：glTF 的权重通道挂在节点上，`node.weights` 可以逐节点
//!   不同；`mesh` 只用于形状数校验与表登记。AIR 侧没有节点下标，用 [`NO_NODE`] 哨兵。
//! * **切线进模型**：`in_tangents` / `out_tangents` 与 `values` 同形（`[target][key]`），
//!   CUBICSPLINE 按段做精确 Hermite，不再「加密成线性关键帧」。
//!
//! 采样口径与旧实现保持一致的部分（这是「线性路径像素零差异」的前提）：
//! 端点钳制到首 / 末关键帧、线性段 `span.max(1e-6)`、STEP 左闭右开、长度不自洽返回
//! `None`（不 panic、不产出 NaN）。

/// 一条 morph 权重通道的关键帧插值方式（glTF §3.11 的 sampler.interpolation）。
///
/// 与节点 TRS 的区别：TRS 的 CUBICSPLINE 只能「加密成更多关键帧」（`AnimKey` 装不下
/// 切线），权重是标量，可以按段做精确 Hermite —— 更便宜也更准，且不会把关键帧表
/// 放大 3~4 倍。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MorphInterp {
    #[default]
    Linear,
    /// 区间内保持前一帧（左闭右开），末键钳制。
    Step,
    /// 逐段三次 Hermite：`m0` = 前键出切线、`m1` = 后键入切线（值/秒）。
    Cubic,
}

/// 「这条通道没有绑定节点」的哨兵下标。
///
/// AIR v2 的 `AirMorphTrack` 只有 `mesh` + `target`，没有节点概念；用 `u32::MAX`
/// 而不是 0，避免和「第 0 个节点」混淆（运行期 `mesh_nodes` 查表的越界即走不到）。
pub const NO_NODE: u32 = u32::MAX;

/// 一条 morph 权重通道：某个网格的全部目标随时间变化，共享一条时间轴。
///
/// 形状不变量（[`Self::is_consistent`]）：`values` 每行与 `times` 等长；`Cubic` 时
/// `in_tangents` / `out_tangents` 与 `values` 同形。缺切线的 `Cubic` 属非法通道
/// （导入期拒绝），**求值期整条跳过**（返回 `None`），不做静默降级。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MorphChannel {
    /// 资产内被驱动节点下标（glTF `channel.target.node`，权威口径）。
    pub node: u32,
    /// 解析出的网格下标（形状数校验 + 运行期表登记用）。
    pub mesh: u32,
    /// 关键帧时间（秒，升序）。
    pub times: Vec<f32>,
    /// 逐 target 的权重序列：`values[target][key]`。
    pub values: Vec<Vec<f32>>,
    /// 入切线：`in_tangents[target][key]`（仅 [`MorphInterp::Cubic`]）。
    pub in_tangents: Vec<Vec<f32>>,
    /// 出切线：`out_tangents[target][key]`（仅 [`MorphInterp::Cubic`]）。
    pub out_tangents: Vec<Vec<f32>>,
    /// 插值方式。
    pub interp: MorphInterp,
}

impl MorphChannel {
    /// 目标数（= 本通道驱动几个形状）。
    pub fn target_count(&self) -> usize {
        self.values.len()
    }

    /// 关键帧数（时间轴长度）。
    pub fn key_count(&self) -> usize {
        self.times.len()
    }

    /// 形状自洽：时间轴非空、每行与时间轴等长；`Cubic` 还要求切线同形。
    pub fn is_consistent(&self) -> bool {
        let keys = self.times.len();
        if keys == 0 {
            return false;
        }
        if self.values.iter().any(|row| row.len() != keys) {
            return false;
        }
        match self.interp {
            MorphInterp::Cubic => {
                self.in_tangents.len() == self.values.len()
                    && self.out_tangents.len() == self.values.len()
                    && self.in_tangents.iter().all(|row| row.len() == keys)
                    && self.out_tangents.iter().all(|row| row.len() == keys)
            }
            MorphInterp::Linear | MorphInterp::Step => true,
        }
    }

    /// 按时间采样全部目标；形状不自洽返回 `None`（旧 `MorphTrack::sample` 的口径）。
    pub fn sample(&self, time: f32) -> Option<Vec<f32>> {
        let mut out = Vec::new();
        self.sample_into(time, &mut out).then_some(out)
    }

    /// 采样全部目标并写入 `out`（先清空）；形状不自洽时写空并返回 `false`。
    ///
    /// 逐帧调用不应反复分配：把 `out` 放在调用方复用（方案 §11.4 的「每帧分配」）。
    pub fn sample_into(&self, time: f32, out: &mut Vec<f32>) -> bool {
        out.clear();
        if !self.is_consistent() {
            return false;
        }
        let last = self.times.len() - 1;
        // 端点钳制：循环由调用方按 `clip.duration` 取模完成。
        if time <= self.times[0] {
            out.extend(self.values.iter().map(|row| row[0]));
            return true;
        }
        if time >= self.times[last] {
            out.extend(self.values.iter().map(|row| row[last]));
            return true;
        }
        // 找到最后一个 `times[i] <= time` 的下标（区间左端）。
        let mut i = 0usize;
        while i + 1 < self.times.len() && self.times[i + 1] <= time {
            i += 1;
        }
        match self.interp {
            MorphInterp::Step => out.extend(self.values.iter().map(|row| row[i])),
            MorphInterp::Linear => {
                let span = (self.times[i + 1] - self.times[i]).max(1e-6);
                let s = ((time - self.times[i]) / span).clamp(0.0, 1.0);
                out.extend(
                    self.values
                        .iter()
                        .map(|row| row[i] + (row[i + 1] - row[i]) * s),
                );
            }
            MorphInterp::Cubic => {
                // 关键帧非均匀时 `Δt` 必须逐段取真实跨度（方案 §7.4 C-1 的判别力）。
                let span = self.times[i + 1] - self.times[i];
                let s = if span.abs() < 1e-9 {
                    0.0
                } else {
                    (time - self.times[i]) / span
                };
                for (t, row) in self.values.iter().enumerate() {
                    let m0 = self.out_tangents[t][i];
                    let m1 = self.in_tangents[t][i + 1];
                    out.push(hermite_scalar(row[i], row[i + 1], m0, m1, span, s));
                }
            }
        }
        true
    }
}

/// glTF 附录 C 的标量三次 Hermite：`h00·p0 + h10·Δt·m0 + h01·p1 + h11·Δt·m1`。
///
/// 与 TRS 侧的 `hermite_arr` 同一公式（`Δt` 乘在切线上，因为 glTF 的切线单位是
/// 「值 / 秒」而不是「值 / 区间」）。关键帧非均匀时 `Δt` 必须逐段取真实跨度 ——
/// 用均匀假设会把第二段的值算错（方案 §7.4 C-1 的判别力就是这么来的）。
fn hermite_scalar(p0: f32, p1: f32, m0: f32, m1: f32, td: f32, s: f32) -> f32 {
    let s2 = s * s;
    let s3 = s2 * s;
    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;
    h00 * p0 + h10 * td * m0 + h01 * p1 + h11 * td * m1
}

/// 一段 morph 权重动画：名称 + 时长 + 若干通道。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MorphClip {
    pub name: String,
    pub duration: f32,
    pub channels: Vec<MorphChannel>,
}

impl MorphClip {
    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    /// 权重轨条数（= Σ 每条通道的目标数）。
    ///
    /// `--dump-asset` 的「N 条权重轨」与运行期登记日志沿用这个口径：新模型里一条通道
    /// 装 N 个目标，对外读数仍是「N 条轨」，dump 文本因此不变（R1 的解析器依赖它）。
    pub fn track_count(&self) -> usize {
        self.channels.iter().map(MorphChannel::target_count).sum()
    }

    /// 关键帧数（= Σ 通道时间轴长度 × 目标数）。
    ///
    /// 与旧模型 `Σ track.times.len()` 逐值相等 —— 旧模型把同一时间轴复制 N 份。
    pub fn key_count(&self) -> usize {
        self.channels
            .iter()
            .map(|c| c.key_count() * c.target_count())
            .sum()
    }

    /// 覆盖的目标数（各通道目标数的最大值）。
    pub fn target_count(&self) -> usize {
        self.channels
            .iter()
            .map(MorphChannel::target_count)
            .max()
            .unwrap_or(0)
    }

    /// 采样整段：返回 `(mesh, target, weight)`。
    ///
    /// 兼容面（方案 §4.1）：运行期写回已改按 [`MorphSample::node`] 直连，这里只剩
    /// 测试与 `--dump` 一类离线调用。形状不自洽的通道整条跳过。
    pub fn sample_all(&self, time: f32) -> Vec<(u32, u32, f32)> {
        let mut weights = Vec::new();
        let mut out = Vec::with_capacity(self.track_count());
        self.sample_nodes_into(time, &mut weights, &mut out);
        out.into_iter()
            .map(|s| (s.mesh, s.target, s.weight))
            .collect()
    }

    /// 采样整段并写入 `out`（两块缓冲都先清空、**复用**）。
    ///
    /// 与 [`Self::sample_all`] 的差别就是「不分配」：`weights` 装一条通道的逐目标
    /// 权重、`out` 装全部待写回项，都由调用方（`Scene`）持有并逐帧清空复用。
    ///
    /// `node` 是 glTF 的权威口径（`channel.target.node`）；AIR 侧没有节点下标，
    /// 通道里是 [`NO_NODE`]，调用方按 `mesh` 走兜底分支。
    pub fn sample_nodes_into(&self, time: f32, weights: &mut Vec<f32>, out: &mut Vec<MorphSample>) {
        out.clear();
        for channel in &self.channels {
            if !channel.sample_into(time, weights) {
                continue;
            }
            for (target, weight) in weights.iter().enumerate() {
                out.push(MorphSample {
                    node: channel.node,
                    mesh: channel.mesh,
                    target: target as u32,
                    weight: *weight,
                });
            }
        }
    }
}

/// 一条待写回的形变采样：`(node, mesh, target, weight)`。
///
/// 为什么把 `mesh` 也带上：AIR 通道没有节点下标（`node == `[`NO_NODE`]），写回只能
/// 退回「mesh → 场景节点」；glTF 通道则直接走 `node`。两种来源共用同一条采样流，
/// 写回端只看一个分支，不需要两套 API。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MorphSample {
    /// 资产内节点下标（glTF `channel.target.node`）；AIR 为 [`NO_NODE`]。
    pub node: u32,
    /// 网格下标（只用于 AIR 兜底与诊断）。
    pub mesh: u32,
    /// 形状下标。
    pub target: u32,
    /// 该形状本帧的权重。
    pub weight: f32,
}
