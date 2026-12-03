//! §18.7 防回归：实体位移 × 蒙皮网格 AABB 中心的一致性断言。
//!
//! 方案 v2.0 把「位置权威」收敛到实体（[`SkinInstance::model_world`]），于是
//! 「网格到底有没有跟着实体走」可以用一条**零阶判据**直接量出来：
//!
//! ```text
//! drift(t) = (center_world(t) − entity_world(t)) − (center_bind − entity_bind)
//! ```
//!
//! 后一项是绑定姿态的常量偏移（M1 绑定那一刻写死），所以：
//!
//! * 实体整体平移、网格经 `model_world` 跟随 → 两项同步变化，`drift ≡ 0`；
//! * 实体动了、网格只跟了一部分（根位移残留、双模式过渡、某个分支漏了实体变换）
//!   → `drift` 立刻非零，量级就是「脱节了多少米」。
//!
//! 用「相对绑定姿态的漂移」而不是「两个绝对坐标直接相减」是必须的：网格包围盒
//! 中心本来就离实体原点有半身高左右的距离，直接相减会让 0.05 m 阈值从第一帧就误报。
//!
//! 阈值分档（§18.7）：地面 [`ALIGN_GROUND_THRESHOLD`] = 0.05 m，飞行
//! [`ALIGN_FLYING_THRESHOLD`] = 0.15 m。单一路线（实体是唯一权威）让这件事不再需要
//! 按 source 再分档，也不需要容忍双模式过渡期的瞬时偏差。
//!
//! 采样节拍：每 [`ALIGN_SAMPLE_EVERY`] 帧一次（[`AlignProbe::due`]），计数与峰值都
//! 留在探针里，HUD 只读 [`AlignProbe::hud_line`]。
//!
//! **本判据的边界**（§19 F13 已明确）：它只能检出「零阶平移失配」，不能证明
//! 「不穿模」。F13 的几何相交计数落地后，本判据降级为位移失配指标保留，两者
//! 共用同一个探针骨架（采样节拍 / 计数 / 峰值 / HUD 各个字段语义相同）。

use glam::{Mat4, Vec3};

use crate::aabb::Aabb;
use crate::skin::SkinInstance;

/// 地面单位的偏差阈值（米）。超阈值即判违约。
pub const ALIGN_GROUND_THRESHOLD: f32 = 0.05;

/// 飞行单位的偏差阈值（米）。悬停带断言由 M4 在位移执行层里补，这里只给宽档。
pub const ALIGN_FLYING_THRESHOLD: f32 = 0.15;

/// 采样节拍：每多少帧比对一次（§18.7「每帧（或每 30 帧）」取后者）。
pub const ALIGN_SAMPLE_EVERY: u64 = 30;

/// 位移模式：只用来选阈值档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocomotionKind {
    /// 地面行走 / 奔跑：阈值最严。
    Ground,
    /// 飞行 / 悬停：动画本身带上下浮动，档位放宽。
    Flying,
}

impl LocomotionKind {
    /// 本模式的偏差阈值（米）。
    pub fn threshold(self) -> f32 {
        match self {
            Self::Ground => ALIGN_GROUND_THRESHOLD,
            Self::Flying => ALIGN_FLYING_THRESHOLD,
        }
    }

    /// 给 HUD / 日志用的短名。
    pub fn name(self) -> &'static str {
        match self {
            Self::Ground => "地面",
            Self::Flying => "飞行",
        }
    }
}

/// 绑定姿态基准：实体与网格中心在**静止姿态**下的相对位置，绑定后为常量。
#[derive(Debug, Clone, PartialEq)]
pub struct AlignAnchor {
    pub name: String,
    /// 绑定时实体的世界坐标。
    pub entity: Vec3,
    /// 绑定时蒙皮网格 AABB 中心的世界坐标。
    pub center: Vec3,
}

impl AlignAnchor {
    /// 直接由两个世界坐标构造（脚本自建骨架、测试构造用）。
    pub fn new(name: impl Into<String>, entity: Vec3, center: Vec3) -> Self {
        Self {
            name: name.into(),
            entity,
            center,
        }
    }

    /// 由 [`SkinInstance`] 的 M1 绑定常量推出基准。
    ///
    /// 返回 `None` 的两种情况都不该参与断言：
    ///
    /// * 没绑实体（`skin.entity == None`）——旧路径，网格本来就跟着自己的节点走；
    /// * 网格局部包围盒为空——没有几何，中心坐标无意义。
    pub fn from_skin(name: impl Into<String>, skin: &SkinInstance, local: &Aabb) -> Option<Self> {
        if skin.entity.is_none() || local.is_empty() {
            return None;
        }
        Some(Self {
            name: name.into(),
            entity: skin.entity_bind.w_axis.truncate(),
            center: world_aabb_center(skin.mesh_bind, local),
        })
    }

    /// 绑定姿态的常量偏移 `center − entity`。
    pub fn bind_offset(&self) -> Vec3 {
        self.center - self.entity
    }

    /// 本帧漂移：`(center_now − entity_now) − bind_offset`。
    ///
    /// 任一输入非有限（NaN / inf）时返回 `None`，由调用方当作「本帧跳过」，
    /// 避免一个坏值污染峰值与违约计数。
    pub fn drift(&self, entity_now: Vec3, center_now: Vec3) -> Option<Vec3> {
        if !entity_now.is_finite() || !center_now.is_finite() {
            return None;
        }
        Some((center_now - entity_now) - self.bind_offset())
    }
}

/// 把局部包围盒按 `model` 变换到世界，再取其 AABB 的中心。
///
/// 变换后的盒必须重新求包围（旋转会让「中心点的像」与「像的包围盒中心」分离），
/// 这里按 8 个角点重算，与实际网格的表述一致。
pub fn world_aabb_center(model: Mat4, local: &Aabb) -> Vec3 {
    if local.is_empty() {
        return model.transform_point3(Vec3::ZERO);
    }
    Aabb::from_points(local.corners().map(|c| model.transform_point3(c))).center()
}

/// 单次采样的判定结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlignVerdict {
    /// 采样节拍未到，本次什么都没记。
    Skipped,
    /// 输入非有限，本次丢弃。
    Invalid,
    /// 偏差在阈值内。
    Ok { drift: f32 },
    /// 偏差超阈值：§18.7 要求打 `[WARN]` 并累计计数。
    Violation { drift: f32, threshold: f32 },
}

impl AlignVerdict {
    pub fn is_violation(&self) -> bool {
        matches!(self, Self::Violation { .. })
    }

    /// 本次记录到的偏差（跳过 / 无效为 `None`）。
    pub fn drift(&self) -> Option<f32> {
        match self {
            Self::Skipped | Self::Invalid => None,
            Self::Ok { drift } => Some(*drift),
            Self::Violation { drift, .. } => Some(*drift),
        }
    }
}

/// 探针累计读数（HUD / 日志 / 测试共用一份结构）。
#[derive(Debug, Clone, PartialEq)]
pub struct AlignStats {
    pub kind: LocomotionKind,
    pub threshold: f32,
    /// 实际记录到的采样次数（跳过的帧不计）。
    pub samples: u64,
    /// 超阈值次数。
    pub violations: u64,
    /// 历史峰值偏差（米）。
    pub peak: f32,
    /// 峰值出现在哪个骨架上（无采样时为空串）。
    pub peak_name: String,
    /// 峰值出现在第几帧（无采样时为 0）。
    pub peak_frame: u64,
}

/// 一致性断言探针：采样节拍 + 累计计数 + 峰值。
///
/// 只做记账，不做 IO：宿主拿到 [`AlignVerdict::Violation`] 自己决定打日志还是
/// 断言失败（§19 F15 的「断言可复现」就是靠这一点分层的）。
#[derive(Debug, Clone, PartialEq)]
pub struct AlignProbe {
    kind: LocomotionKind,
    samples: u64,
    violations: u64,
    peak: f32,
    peak_name: String,
    peak_frame: u64,
    /// 最近一次记录到的偏差（HUD 的「当前值」）。
    last: Option<f32>,
}

impl Default for AlignProbe {
    fn default() -> Self {
        Self::new(LocomotionKind::Ground)
    }
}

impl AlignProbe {
    pub fn new(kind: LocomotionKind) -> Self {
        Self {
            kind,
            samples: 0,
            violations: 0,
            peak: 0.0,
            peak_name: String::new(),
            peak_frame: 0,
            last: None,
        }
    }

    pub fn kind(&self) -> LocomotionKind {
        self.kind
    }

    /// 切档。**不重置计数**：同一趟运行里换模式（起降）时峰值应该跨档累计。
    pub fn set_kind(&mut self, kind: LocomotionKind) {
        self.kind = kind;
    }

    pub fn threshold(&self) -> f32 {
        self.kind.threshold()
    }

    /// 采样节拍：第 `ALIGN_SAMPLE_EVERY`、`2×ALIGN_SAMPLE_EVERY`、… 帧为采样帧。
    ///
    /// 第 0 帧不算（宿主从 1 开始计数），阈值等于 [`ALIGN_SAMPLE_EVERY`] 时也按
    /// 「整周期」处理，保证首帧一定能采到。
    pub fn due(&self, frame: u64) -> bool {
        frame % ALIGN_SAMPLE_EVERY == 0
    }

    /// 记录一次采样。
    ///
    /// 调用方不必自己判节拍外的帧是否要调用：不合节拍直接返回 [`AlignVerdict::Skipped`]，
    /// 不产生任何记账副作用。
    pub fn observe(
        &mut self,
        frame: u64,
        anchor: &AlignAnchor,
        entity_now: Vec3,
        center_now: Vec3,
    ) -> AlignVerdict {
        if !self.due(frame) {
            return AlignVerdict::Skipped;
        }
        let Some(drift_vec) = anchor.drift(entity_now, center_now) else {
            return AlignVerdict::Invalid;
        };
        let drift = drift_vec.length();
        self.samples += 1;
        self.last = Some(drift);
        if drift > self.peak {
            self.peak = drift;
            self.peak_name = anchor.name.clone();
            self.peak_frame = frame;
        }
        let threshold = self.threshold();
        if drift > threshold {
            self.violations += 1;
            AlignVerdict::Violation { drift, threshold }
        } else {
            AlignVerdict::Ok { drift }
        }
    }

    /// 逐骨架采样：把 `(锚, 实体世界坐标, 网格中心世界坐标)` 逐个记进来，返回本帧违约数。
    pub fn observe_all<'a>(
        &mut self,
        frame: u64,
        readings: impl IntoIterator<Item = (&'a AlignAnchor, Vec3, Vec3)>,
    ) -> u32 {
        let mut bad = 0;
        for (anchor, entity_now, center_now) in readings {
            if self
                .observe(frame, anchor, entity_now, center_now)
                .is_violation()
            {
                bad += 1;
            }
        }
        bad
    }

    pub fn stats(&self) -> AlignStats {
        AlignStats {
            kind: self.kind,
            threshold: self.threshold(),
            samples: self.samples,
            violations: self.violations,
            peak: self.peak,
            peak_name: self.peak_name.clone(),
            peak_frame: self.peak_frame,
        }
    }

    /// HUD 一行：模式 / 采样 / 违约 / 峰值（含骨架与帧号）。
    pub fn hud_line(&self) -> String {
        let stats = self.stats();
        let peak_at = if stats.peak_name.is_empty() {
            "-".to_string()
        } else {
            format!("{}@f{}", stats.peak_name, stats.peak_frame)
        };
        format!(
            "对齐断言[{} {:.3}m] 采样 {} / 违约 {} / 峰值 {:.4}m（{}）/ 当前 {}",
            stats.kind.name(),
            stats.threshold,
            stats.samples,
            stats.violations,
            stats.peak,
            peak_at,
            match self.last {
                Some(v) => format!("{v:.4}m"),
                None => "-".to_string(),
            }
        )
    }

    /// 清零全部计数与峰值（换场景 / 重新计时用）。
    pub fn reset(&mut self) {
        self.samples = 0;
        self.violations = 0;
        self.peak = 0.0;
        self.peak_name.clear();
        self.peak_frame = 0;
        self.last = None;
    }
}
