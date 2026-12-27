//! 实例级 IK 运行期状态：声明、总开关、计数与「IK 前」姿态快照。

use glam::Quat;

use crate::decl::IkDecl;

/// 判据① 的贴地误差上限（米）：2cm。
pub const IK_FOOT_ERROR_LIMIT: f32 = 0.02;

/// 一条腿被跳过的原因（诊断计数口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IkSkip {
    /// 没有地形也没有可行走场景碰撞体支撑，或脚踝 `(x, z)` 不落在任何支撑面内。
    NoTerrain,
    /// 父链非等比缩放：旋转换算不成立，放弃而不近似。
    NonUniformScale,
    /// 关节路径解析不到节点，或髋 → 膝 → 脚踝的层级关系不成立。
    MissingNode,
    /// 腿长为零、目标与髋部重合、解算结果非有限。
    Degenerate,
}

/// 一帧 IK 阶段的计数快照（脚本面只读出口）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IkStats {
    /// 跑过 IK 阶段的帧数（该帧至少尝试了一条腿）。
    pub frames: u64,
    /// 成功解出的腿次数（含被夹紧的）。
    pub solved: u64,
    /// 因目标超出可达距离被夹紧的次数。
    pub clamped: u64,
    /// 无地形 / 不在地表内而跳过的次数。
    pub skipped_no_terrain: u64,
    /// 父链非等比缩放而跳过的次数。
    pub skipped_nonuniform_scale: u64,
    /// 关节路径解析不到或层级不成立而跳过的次数。
    pub skipped_missing_node: u64,
    /// 腿长为零 / 目标与髋部重合 / 解算非有限而跳过的次数。
    pub skipped_degenerate: u64,
    /// 解算结果非有限、写回被拒的次数（应恒为 0）。
    pub rejected_nonfinite: u64,
    /// 最近一次成功解算的夹紧残差（米）。
    pub last_error: f32,
    /// 历史最大解算残差（米）。
    pub max_error: f32,
    /// 解算残差超过 [`IK_FOOT_ERROR_LIMIT`] 的次数。
    pub foot_error_over_limit: u64,
    /// 最近一次成功解算的实际可达距离（米）。
    pub last_reach: f32,
}

/// 实例级的 IK 运行期状态（**不进序列化、不进 `state_hash`**）。
///
/// 声明随实例走（[`Self::set_decl`]），计数按帧累积、可 [`Self::reset_counters`]。
/// `enabled` 是运行期总开关：结果为 `false` 时 [`Self::is_active`] 恒为 `false`，
/// 适配层只还原上一帧快照、不解算。
#[derive(Debug, Clone)]
pub struct IkState {
    decl: Option<IkDecl>,
    /// 运行期总开关（`anim_ik_set_enabled`）；声明装配时同步为 `IkDecl::enabled`。
    enabled: bool,
    frames: u64,
    solved: u64,
    clamped: u64,
    skipped_no_terrain: u64,
    skipped_nonuniform_scale: u64,
    skipped_missing_node: u64,
    skipped_degenerate: u64,
    rejected_nonfinite: u64,
    last_error: f32,
    max_error: f32,
    foot_error_over_limit: u64,
    last_reach: f32,
    /// 每条链「IK 之前」的局部旋转快照（髋 / 膝 / 脚踝）。
    ///
    /// IK 是后处理：写回会污染节点姿态，不还原就会「输入 = 上一帧的输出」，腿被逐帧
    /// 往外拽。每帧解算前由适配层 [`Self::take_rests`] 取走并还原，兼作关闭开关后的
    /// 姿态收尾。
    rest: Vec<Option<ChainRest>>,
    /// 每条链最近一次解算用的脚掌厚度（米）。
    soles: Vec<f32>,
}

impl Default for IkState {
    fn default() -> Self {
        Self {
            decl: None,
            enabled: true,
            frames: 0,
            solved: 0,
            clamped: 0,
            skipped_no_terrain: 0,
            skipped_nonuniform_scale: 0,
            skipped_missing_node: 0,
            skipped_degenerate: 0,
            rejected_nonfinite: 0,
            last_error: 0.0,
            max_error: 0.0,
            foot_error_over_limit: 0,
            last_reach: 0.0,
            rest: Vec::new(),
            soles: Vec::new(),
        }
    }
}

impl IkState {
    /// 装一条声明（装配期 / `anim_ik_set_chain` 调用）。只换声明，**不清计数**；上一帧
    /// 的姿态快照留给适配层下一帧还原。
    ///
    /// 声明级 `enabled = false` 会同步关掉运行期开关（场景静态关闭）；声明级开启不会
    /// 偷偷打开已被运行期关掉的开关——「关闭后重新声明链」仍保持关闭，需显式
    /// [`Self::set_enabled`] 打开。
    pub fn set_decl(&mut self, decl: Option<IkDecl>) {
        if decl.as_ref().is_some_and(|d| !d.enabled) {
            self.enabled = false;
        }
        self.decl = decl;
    }

    /// 当前声明。
    pub fn decl(&self) -> Option<&IkDecl> {
        self.decl.as_ref()
    }

    /// 当前运行期总开关（不看有没有链）。
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 打开 / 关闭运行期总开关：关闭后下一帧起不再解算并还原上一帧姿态；计数保留。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// 这一刻是否真的会解算（开关打开且至少有一条链）。
    pub fn is_active(&self) -> bool {
        self.enabled && self.decl.as_ref().is_some_and(|d| !d.chains.is_empty())
    }

    /// 旧名（`M2 F04` 起既有调用方使用）：等价于 [`Self::is_active`]。
    pub fn enabled(&self) -> bool {
        self.is_active()
    }

    /// 本帧阶段是否需要处理该实例：要解算，或还有上一帧快照待还原（关闭开关 / 清空
    /// 声明后的收尾）。
    pub fn needs_stage(&self) -> bool {
        self.is_active() || self.rest.iter().any(Option::is_some)
    }

    /// 跑过 IK 阶段的帧数（该帧至少尝试了一条腿）。
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 成功解出的腿次数（含被夹紧的）。
    pub fn solved(&self) -> u64 {
        self.solved
    }

    /// 因目标超出可达距离被夹紧的次数。
    pub fn clamped(&self) -> u64 {
        self.clamped
    }

    /// 无地形 / 不在地表内而跳过的次数。
    pub fn skipped_no_terrain(&self) -> u64 {
        self.skipped_no_terrain
    }

    /// 非等比缩放而跳过的次数。
    pub fn skipped_nonuniform_scale(&self) -> u64 {
        self.skipped_nonuniform_scale
    }

    /// 节点缺失 / 层级不成立而跳过的次数。
    pub fn skipped_missing_node(&self) -> u64 {
        self.skipped_missing_node
    }

    /// 几何退化而跳过的次数。
    pub fn skipped_degenerate(&self) -> u64 {
        self.skipped_degenerate
    }

    /// 解算结果非有限、写回被拒的次数（应恒为 0）。
    pub fn rejected_nonfinite(&self) -> u64 {
        self.rejected_nonfinite
    }

    /// 最近一次成功解算的夹紧残差（米，未含 `weight` 混合残差）。
    pub fn last_error(&self) -> f32 {
        self.last_error
    }

    /// 历史最大解算残差（米）。
    pub fn max_error(&self) -> f32 {
        self.max_error
    }

    /// 解算残差超过 [`IK_FOOT_ERROR_LIMIT`] 的累计次数。
    pub fn foot_error_over_limit(&self) -> u64 {
        self.foot_error_over_limit
    }

    /// 最近一次成功解算的实际可达距离（米）：夹紧时恒为 `L1 + L2 - IK_REACH_EPS`。
    pub fn last_reach(&self) -> f32 {
        self.last_reach
    }

    /// 某条链最近一次解算用的脚掌厚度（米）；该链还没解过返回 `None`。
    pub fn sole(&self, index: usize) -> Option<f32> {
        self.soles.get(index).copied()
    }

    /// 记下某条链本次的脚掌厚度（IK 阶段每帧写，不进序列化）。
    pub fn set_sole(&mut self, index: usize, thickness: f32) {
        if self.soles.len() <= index {
            self.soles.resize(index + 1, 0.0);
        }
        self.soles[index] = thickness;
    }

    /// 计数清零（重建实体 / 换地形后对账用），声明与开关保留。
    pub fn reset_counters(&mut self) {
        self.frames = 0;
        self.solved = 0;
        self.clamped = 0;
        self.skipped_no_terrain = 0;
        self.skipped_nonuniform_scale = 0;
        self.skipped_missing_node = 0;
        self.skipped_degenerate = 0;
        self.rejected_nonfinite = 0;
        self.last_error = 0.0;
        self.max_error = 0.0;
        self.foot_error_over_limit = 0;
        self.last_reach = 0.0;
    }

    /// 一次取走全部计数与两个最近值（脚本面 `anim_ik_stats` 的唯一出口）。
    pub fn stats(&self) -> IkStats {
        IkStats {
            frames: self.frames,
            solved: self.solved,
            clamped: self.clamped,
            skipped_no_terrain: self.skipped_no_terrain,
            skipped_nonuniform_scale: self.skipped_nonuniform_scale,
            skipped_missing_node: self.skipped_missing_node,
            skipped_degenerate: self.skipped_degenerate,
            rejected_nonfinite: self.rejected_nonfinite,
            last_error: self.last_error,
            max_error: self.max_error,
            foot_error_over_limit: self.foot_error_over_limit,
            last_reach: self.last_reach,
        }
    }

    /// 取走全部「IK 之前」姿态快照（适配层每帧解算前还原并清空）。
    pub fn take_rests(&mut self) -> Vec<ChainRest> {
        std::mem::take(&mut self.rest)
            .into_iter()
            .flatten()
            .collect()
    }

    /// 记下第 `index` 条链解算前的局部旋转（`None` 表示本帧没有可还原的姿态）。
    pub fn set_rest(&mut self, index: usize, value: Option<ChainRest>) {
        if self.rest.len() <= index {
            self.rest.resize(index + 1, None);
        }
        self.rest[index] = value;
    }

    /// 记一帧开始跑（返回本帧是否要跑）。
    pub fn begin_frame(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.frames += 1;
        true
    }

    /// 记一条腿解算成功。
    pub fn record_solved(&mut self, clamped: bool, reach: f32, error: f32) {
        self.solved += 1;
        if clamped {
            self.clamped += 1;
        }
        self.last_reach = reach;
        self.last_error = error;
        if error.is_finite() {
            if error > self.max_error {
                self.max_error = error;
            }
            if error > IK_FOOT_ERROR_LIMIT {
                self.foot_error_over_limit += 1;
            }
        }
    }

    /// 记一条腿被跳过。
    pub fn record_skip(&mut self, kind: IkSkip) {
        match kind {
            IkSkip::NoTerrain => self.skipped_no_terrain += 1,
            IkSkip::NonUniformScale => self.skipped_nonuniform_scale += 1,
            IkSkip::MissingNode => self.skipped_missing_node += 1,
            IkSkip::Degenerate => self.skipped_degenerate += 1,
        }
    }

    /// 记一次「写回被非有限值拦下」。
    pub fn record_rejected(&mut self) {
        self.rejected_nonfinite += 1;
    }
}

/// 一条腿链「IK 之前」的局部旋转快照（节点 id + 局部旋转）。
///
/// 三个关节都要记：脚踝也进写回集合（pitch 校正），只还原髋膝会让脚踝的校正逐帧叠加。
#[derive(Debug, Clone, Copy)]
pub struct ChainRest {
    /// 髋：`(节点 id, 局部旋转)`。
    pub hip: (u64, Quat),
    /// 膝：`(节点 id, 局部旋转)`。
    pub knee: (u64, Quat),
    /// 脚踝：`(节点 id, 局部旋转)`。
    pub foot: (u64, Quat),
}

impl ChainRest {
    /// 三个关节依次展开，供适配层「逐关节还原」循环使用。
    pub fn joints(&self) -> [(u64, Quat); 3] {
        [self.hip, self.knee, self.foot]
    }
}
