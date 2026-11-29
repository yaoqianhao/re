//! 根运动运行时侧（M2 F03）：把 core 提取出的根位移**直写到实体局部平移**上。
//!
//! # 分工
//!
//! | 层 | 职责 |
//! | --- | --- |
//! | `r3e-core::anim_root_motion` | 从轨道求增量、累积、定位该剥离的绑定 |
//! | 本模块（`b1`，D21 FP4） | 决策「这帧谁说了算」+ 直写实体 `transform.position` |
//!
//! 为什么位移由运行时写而不是动画层直接改实体：核心层只知道轨道与绑定，不知道
//! 「哪个节点是实体」；实体由游戏侧持有（角色 / 载具 / 被根运动驱动的道具），
//! 只有那一侧知道本帧是否还要叠脚本运动学、是否被传送、是否需要和碰撞解算对账。
//!
//! # 互斥（判据④）
//!
//! 显式声明的根运动与脚本运动学**同时启用时，显式声明优先**：本帧脚本那一步被
//! 丢弃，只记一次 [`RootMotionStats::script_suppressed`]，两段位移**不叠加**。
//! 反向情形（没声明根运动）脚本那一步照常生效，`source == Script`。
//!
//! 这条口径的意义：声明了根运动的资产，位移的唯一真源是动画轨道（不然就滑步）；
//! 没声明时脚本运动学仍是位移真源，行为与 F03 之前一致。
//!
//! # 对账
//!
//! [`RootMotionDriver::accum`] 是「本驱动累计写出去的位移」，
//! [`RootMotionDriver::base`] 是首次写盘前的实体局部平移。两者应满足
//! `entity.position ≈ base + accum`：差得远说明有第三方（物理回写、脚本直写）
//! 在同一节点上动手，是滑步 / 双写的第一现场。

use glam::Vec3;
use r3e_core::{Node, NodeId, Scene};

/// 本帧位移的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootMotionSource {
    /// 本帧没有位移（既没声明根运动、脚本也没推动）。
    None,
    /// 显式声明的根运动（`assets[].anim.root_motion`）。
    Declared,
    /// 没有根运动声明时，脚本运动学那一步被采纳。
    Script,
}

/// 一帧位移决策的结果。
#[derive(Debug, Clone, Copy)]
pub struct RootMotionStep {
    /// 实际要写出去的位移（米）。
    pub delta: Vec3,
    pub source: RootMotionSource,
    /// 本帧是否丢弃了脚本那一步（显式声明优先）。
    pub suppressed_script: bool,
}

/// 驱动器的累计读数（诊断 / 回归断言用）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RootMotionStats {
    /// `apply` 成功的帧数。
    pub frames: u64,
    /// 走了显式声明的帧数。
    pub declared_frames: u64,
    /// 走了脚本的帧数。
    pub script_frames: u64,
    /// 脚本那一步被显式声明顶掉的帧数。
    pub script_suppressed: u64,
    /// 实体节点已不存在（或 id 被回收）而跳过的帧数。
    pub missed_entity: u64,
}

/// 实体级根运动驱动器：一个实体一个，跨帧持有累积器与基准位。
#[derive(Debug, Clone)]
pub struct RootMotionDriver {
    entity: NodeId,
    base: Option<Vec3>,
    accum: Vec3,
    last: Vec3,
    stats: RootMotionStats,
}

impl RootMotionDriver {
    pub fn new(entity: NodeId) -> Self {
        Self {
            entity,
            base: None,
            accum: Vec3::ZERO,
            last: Vec3::ZERO,
            stats: RootMotionStats::default(),
        }
    }

    pub fn entity(&self) -> NodeId {
        self.entity
    }

    /// 首次写盘前的实体局部平移；还没写过时为 `None`。
    pub fn base(&self) -> Option<Vec3> {
        self.base
    }

    /// 累计写出去的位移。
    pub fn accum(&self) -> Vec3 {
        self.accum
    }

    /// 上一帧写出去的位移。
    pub fn last(&self) -> Vec3 {
        self.last
    }

    pub fn stats(&self) -> RootMotionStats {
        self.stats
    }

    /// 决策本帧位移：**显式声明优先，不叠加**（判据④）。
    ///
    /// `declared` 为 `Some` 表示 core 那侧本帧提取到了根位移（声明了且轨道存在）；
    /// `script_step` 是脚本运动学本帧算出的位移。
    pub fn resolve(&mut self, declared: Option<Vec3>, script_step: Vec3) -> RootMotionStep {
        let script = sanitize(script_step);
        match declared {
            Some(declared) => {
                let suppressed = script.length_squared() > 0.0;
                self.stats.declared_frames += 1;
                if suppressed {
                    // 不叠加：脚本那一步直接丢掉，只留计数
                    self.stats.script_suppressed += 1;
                }
                RootMotionStep {
                    delta: sanitize(declared),
                    source: RootMotionSource::Declared,
                    suppressed_script: suppressed,
                }
            }
            None if script.length_squared() > 0.0 => {
                self.stats.script_frames += 1;
                RootMotionStep {
                    delta: script,
                    source: RootMotionSource::Script,
                    suppressed_script: false,
                }
            }
            None => RootMotionStep {
                delta: Vec3::ZERO,
                source: RootMotionSource::None,
                suppressed_script: false,
            },
        }
    }

    /// 把位移直写到**调用方给出的那个节点**的局部平移上（局部坐标系，父节点有旋转时随父旋转）。
    ///
    /// 只借一个节点、不借整个场景：本模块没有任何理由看到别人的实体，调用方也就能
    /// 在持有场景其余部分的可变借用时继续驱动本实体（`scene.get_mut(entity)` 取出后直接传）。
    ///
    /// 返回 `false` 表示实体节点已不存在（`node` 为 `None`）：调用方应停止驱动
    /// （通常与节点销毁同帧）。
    pub fn apply(&mut self, node: Option<&mut Node>, step: RootMotionStep) -> bool {
        let Some(node) = node else {
            self.stats.missed_entity += 1;
            return false;
        };
        if self.base.is_none() {
            self.base = Some(node.transform.position);
        }
        if step.delta.length_squared() > 0.0 {
            node.transform.position += step.delta;
            self.accum += step.delta;
        }
        self.last = step.delta;
        self.stats.frames += 1;
        true
    }

    /// 决策 + 落地一步到位（回归 / 回放用）。
    ///
    /// `node` 由调用方从场景里取出（`scene.get_mut(driver.entity())`）。
    pub fn step(
        &mut self,
        node: Option<&mut Node>,
        declared: Option<Vec3>,
        script_step: Vec3,
    ) -> RootMotionStep {
        let step = self.resolve(declared, script_step);
        self.apply(node, step);
        step
    }

    /// 重新取基准位（传送 / 重生后调用）：累积器清零，下一次写盘以当前位置为基准。
    pub fn rebase(&mut self, scene: &Scene) {
        self.base = scene.get(self.entity).map(|n| n.transform.position);
        self.accum = Vec3::ZERO;
        self.last = Vec3::ZERO;
    }

    /// 实体当前位置与 `base + accum` 的偏差（滑步 / 双写的量化读数）。
    pub fn drift(&self, scene: &Scene) -> Vec3 {
        match (self.base, scene.get(self.entity)) {
            (Some(base), Some(node)) => node.transform.position - (base + self.accum),
            _ => Vec3::ZERO,
        }
    }
}

/// 非有限值兜底：NaN / ±inf 不能进实体位置（会在世界矩阵里扩散成整棵树 NaN）。
fn sanitize(v: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        Vec3::ZERO
    }
}
