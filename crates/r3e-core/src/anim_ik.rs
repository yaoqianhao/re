//! 两骨骼 IK（`M2 F04`）：大腿 → 小腿 → 脚踝的解析解、可达夹紧与退化计数。
//!
//! # 为什么需要它
//!
//! 根运动（F03）只保证「实体自己往前走」，**脚有没有踩在地面上**是另一件事：地形有
//! 台阶与坡度时，片段里摆好的姿态与地表高度无关，脚会悬空或扎进地里。F04 的口径是：
//! 每帧按脚踝当前位置采样地表高度，把这条腿（大腿 → 小腿 → 脚踝）反解到目标点上。
//!
//! # 归属（D21 FP5 = 链 B：显式声明）
//!
//! 场景侧 `assets[].anim.ik = { chains: [{ hip, knee, foot, ground_offset, weight }] }`
//! 显式点名哪三节骨骼算一条腿。只有声明了的实例才改行为，未声明的实例逐帧姿态与
//! F02 / F03 完全一致（判据④）。
//!
//! # 目标点（FP5 目标 a）
//!
//! 地表高度取自 [`TerrainPatch::sample_height`]。脚踝的 `x` / `z` 保持不动，只把 `y`
//! 拉到 `地面 + ground_offset`。`x` / `z` 取的是**本帧的世界位置**，因此根运动推动
//! 实体时 IK 目标跟着平移（判据②：不原地不动）。
//!
//! # 顺序（D9 = 先根运动后 IK）
//!
//! 根运动在 `update_animations` 的采样阶段提取、由实体侧写平移；IK 在同一函数**末尾**
//! 执行（FP6 = A：挂在 `update_animations` 尾部闭环，`app.rs` 零改动）。故 IK 看到的是
//! 「已经走完这一步」的骨骼位置，不会出现「IK 先贴地、根运动再把人推走」的一帧脱节。
//!
//! # 夹紧与退化（判据③⑤⑥）
//!
//! - 目标超出 `L1 + L2`：夹到 `L1 + L2 - IK_REACH_EPS` 并计 [`IkState::clamped`]，
//!   输出恒为有限值（`acos` 入参先 `clamp(-1, 1)`，四元数先归一化再写回）；
//! - 没有地形 / 点不在任何一块地表内（`sample_height` 返回 `None`）：该腿跳过并计
//!   [`IkState::skipped_no_terrain`]，不报错、不 panic；
//! - 父链非等比缩放：局部 / 世界旋转之间无法用四元数换算，该腿放弃并计
//!   [`IkState::skipped_nonuniform_scale`]，不做近似解；
//! - 关节路径解析不到节点 / 腿部层级不成立：计 [`IkState::skipped_missing_node`]；
//! - 腿长为零、目标与髋部重合：计 [`IkState::skipped_degenerate`]。
//!
//! # 为什么不进 `state_hash`
//!
//! 求解结果是**运行期求值产物**，与 `animations` 的播放进度、F02 事件快照、F03 根运动
//! 累积器同性质：它是「这一帧算出来的」，不是文档。`state_hash.rs` 在 F01/F02 之后只剩
//! 1 行额度，装不下「链表 + 偏移 + 权重」的混合；硬塞会让哈希覆盖变成半截口径。故本卡
//! 按 F03 先例**不入哈希**，落盘口径由 `AnimDecl.ik` 的 serde 用例守（缺省不输出键 →
//! 既有场景重存后逐字节不变）。

use glam::{Mat4, Quat, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::terrain::TerrainPatch;

/// 脚掌厚度的兜底值（米）：从绑定姿态推导不出时用它。
///
/// M2 F09 之前这个常量是 `ground_offset` 的缺省值 `0.0`，含义是「目标点与地表齐平」
/// ——而当时的 `foot` 关节指的是**脚踝**，于是脚踝被摆到地表上，建模式脚掌厚度十几
/// 厘米，实拍就是整只脚埋进地里（`docs/未完成/M2_F_PLAN.md` §18.5.4）。
///
/// F09 起目标点改成**脚底**：脚踝要高出地表一整个脚掌厚度。厚度优先由绑定姿态实测
/// （[`sole_thickness`] + `Scene::apply_foot_ik` 的骨架推导），推导不出（没有蒙皮绑定 /
/// 绑定姿态非有限）才退到本常量。`0.135` 取自 `foot_probe` 对两足资产
/// `assets/Animation/Inplace/TwinSword_Idle.FBX` 的实测（`foot_l` / `foot_r` 关节到其
/// 子节点最低点 0.1350 m，复现命令见 §18.5.4）；四足资产（Akita 0.017–0.023 m）不靠
/// 本常量，靠推导。
pub const DEFAULT_IK_GROUND_OFFSET: f32 = 0.135;

/// `ground_offset` 的缺省值（米）：脚底贴地之外不再额外抬高。
///
/// 与 [`DEFAULT_IK_GROUND_OFFSET`] 分工明确：那个是「脚掌有多厚」（几何事实，由资产
/// 决定），这个是「声明方还想在脚底之外再抬 / 压多少」（微调量，由人决定）。
pub const DEFAULT_IK_EXTRA_OFFSET: f32 = 0.0;

/// 脚掌厚度的合理解上限（米）。
///
/// 超过它就是「脚踝到脚底比半米还高」，只能是名字标错或绑定姿态脏了，宁可退回
/// [`DEFAULT_IK_GROUND_OFFSET`] 也不拿一个荒谬的值去拉腿。
pub const IK_SOLE_THICKNESS_MAX: f32 = 0.5;

/// `weight` 的缺省值：全量应用（1.0）。
pub const DEFAULT_IK_WEIGHT: f32 = 1.0;

/// 可达距离的夹紧余量（米）。
///
/// 不留余量时 `acos` 会在完全伸直处退化（`cos = 1` 的边缘抖动会让大腿方向跳变），
/// 且「脚正好落在 `L1 + L2`」这种整值在浮点下时而略超、时而不超，夹紧计数会抖。
pub const IK_REACH_EPS: f32 = 1e-4;

/// 判定父链「等比缩放」的相对阈值。
///
/// 世界矩阵三轴长度的最大相对差超过它即视为非等比：此时局部 / 世界旋转不再能用
/// 四元数乘除互换（会有剪切），本卡直接放弃该腿而不是给一个错的姿态。
pub const IK_UNIFORM_SCALE_EPS: f32 = 1e-4;

/// 判据① 的贴地误差上限（米）：2cm。
pub const IK_FOOT_ERROR_LIMIT: f32 = 0.02;

/// 判定「一次求解改动了目标」的绝对阈值（米）。
const IK_CLAMP_EPS: f32 = 1e-6;

/// 判定「腿长为零 / 方向退化」的阈值（米）。
const IK_DEGENERATE_EPS: f32 = 1e-5;

/// F10 脚踝 pitch 校正的最大角度（弧度）：40°。
///
/// 限幅的理由是「宁可背一点也不要翻脚腕」：地表法线估计在块边界上会跳变，无限制地
/// 跟着法线转会让脚掌在接缝处瞬间翻到坡面角，看起来比原来的水平脚掌更糟。
pub const IK_MAX_FOOT_PITCH: f32 = 0.698_131_7;

/// 判「这只脚已经离地」的余量（米）。
///
/// 脚踝高出「地表 + 脚掌厚度」超过它就按摆动相处理、不做 pitch 校正——半空中的脚
/// 也被扭平，走路会像踩空气。
pub const IK_FOOT_AIRBORNE_EPS: f32 = 0.02;

/// 估计地表法线时的差分步长（米）。
pub const GROUND_NORMAL_STEP: f32 = 0.05;

/// 场景侧声明的两骨骼 IK（`assets[].anim.ik`）。
///
/// 字段顺序即落盘顺序：`chains` 为空时不输出该键，故既有场景重存后逐字节不变（判据④）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct IkDecl {
    /// 腿链声明，**保声明序**（同一条腿重复声明按出现顺序各解一次）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<IkChainDecl>,
}

impl IkDecl {
    /// 声明一组腿链。
    pub fn new(chains: Vec<IkChainDecl>) -> Self {
        Self { chains }
    }

    /// 没有任何链 = 未启用（等价于没写 `ik` 键）。
    pub fn is_empty(&self) -> bool {
        self.chains.is_empty()
    }

    /// 按序取第 `index` 条链。
    pub fn chain(&self, index: usize) -> Option<&IkChainDecl> {
        self.chains.get(index)
    }
}

/// 一条腿链：大腿（髋）→ 小腿（膝）→ 脚踝（脚）。
///
/// 三个字段都是**节点路径**（大小写不敏感），与 [`crate::AnimBinding::path`] 同口径：
/// 绑定发生在导入期，路径是资产的原始视图；解析不到时退回场景节点名。
///
/// 唯一的**脚锚点是脚底**（M2 F09）：`foot` 仍写脚踝关节（IK 就是解这条链），但目标点
/// 的竖直高度是「地表 + 脚掌厚度 + `ground_offset`」，厚度由绑定姿态推导。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct IkChainDecl {
    /// 大腿根（髋）节点路径。
    pub hip: String,
    /// 膝盖节点路径。
    pub knee: String,
    /// 脚踝节点路径——它的世界 `x` / `z` 就是目标点的水平位置，`y` 被替换成脚底贴地的高度。
    pub foot: String,
    /// 脚底之外再额外抬高 / 压低的量（米），缺省 0；可负，用于抵消脚掌厚度的兜底值。
    ///
    /// 它**不是**脚掌厚度：厚度是几何事实，由绑定姿态推导（推导不出时退回
    /// [`DEFAULT_IK_GROUND_OFFSET`]）。两场景写同一个 `ground_offset` 而脚掌厚度不同
    /// 时，脚底照样各自贴地。
    #[serde(
        default = "default_ground_offset",
        skip_serializing_if = "is_default_ground_offset"
    )]
    pub ground_offset: f32,
    /// 权重（0 到 1），缺省 1（全量应用）。取 0 时姿态逐位不变，可用于斜坡过渡。
    #[serde(default = "default_weight", skip_serializing_if = "is_default_weight")]
    pub weight: f32,
}

fn default_ground_offset() -> f32 {
    DEFAULT_IK_EXTRA_OFFSET
}

fn is_default_ground_offset(v: &f32) -> bool {
    (*v - DEFAULT_IK_EXTRA_OFFSET).abs() < 1e-6
}

/// 由绑定姿态求脚掌厚度：脚踝世界 `y` 减脚底（脚踝子孙里的最低点）世界 `y`。
///
/// 这是 F09 的「脚底口径」来源——厚度必须**从资产自己量**，不能全局写死：两足
/// `TwinSword_Idle` 实测 0.135 m，四足 `Akita` 实测 0.017–0.023 m，一把尺子量不了
/// 两类骨架。
///
/// 返回 `None` 的三种情况都由调用方退回 [`DEFAULT_IK_GROUND_OFFSET`]：
/// - 输入非有限（绑定姿态里有脏矩阵）；
/// - 厚度 ≤ 0（脚底不低于脚踝：名字标错，比如 `foot` 其实指向脚趾）；
/// - 厚度 > [`IK_SOLE_THICKNESS_MAX`]（0.5 m 以上只能是坏数据）。
pub fn sole_thickness(ankle_y: f32, sole_y: f32) -> Option<f32> {
    if !ankle_y.is_finite() || !sole_y.is_finite() {
        return None;
    }
    let t = ankle_y - sole_y;
    (t > 0.0 && t <= IK_SOLE_THICKNESS_MAX).then_some(t)
}

fn default_weight() -> f32 {
    DEFAULT_IK_WEIGHT
}

fn is_default_weight(v: &f32) -> bool {
    (*v - DEFAULT_IK_WEIGHT).abs() < 1e-6
}

impl Default for IkChainDecl {
    fn default() -> Self {
        Self {
            hip: String::new(),
            knee: String::new(),
            foot: String::new(),
            ground_offset: DEFAULT_IK_EXTRA_OFFSET,
            weight: DEFAULT_IK_WEIGHT,
        }
    }
}

impl IkChainDecl {
    /// 声明一条腿链（缺省无偏移、全权重）。
    pub fn new(hip: impl Into<String>, knee: impl Into<String>, foot: impl Into<String>) -> Self {
        Self {
            hip: hip.into(),
            knee: knee.into(),
            foot: foot.into(),
            ..Self::default()
        }
    }

    /// 改地面偏移（链式，测试与脚本用）。
    pub fn with_offset(mut self, ground_offset: f32) -> Self {
        self.ground_offset = ground_offset;
        self
    }

    /// 改权重（链式）。
    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    /// 实际用于混合的权重（先把 NaN 压成 0，再夹到 `0..=1`）。
    pub fn effective_weight(&self) -> f32 {
        if self.weight.is_finite() {
            self.weight.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// 一条腿被跳过的原因（诊断计数口径，判据⑤⑥）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IkSkip {
    /// 没有地形，或脚踝 `x` / `z` 不落在任何一块地表内。
    NoTerrain,
    /// 父链非等比缩放：旋转换算不成立，放弃而不近似。
    NonUniformScale,
    /// 关节路径解析不到节点，或髋 → 膝 → 脚踝的层级关系不成立。
    MissingNode,
    /// 腿长为零、目标与髋部重合、解算结果非有限。
    Degenerate,
}

/// 一帧 IK 阶段的计数快照（M2 F05，脚本面只读出口）。
///
/// 与 [`IkState`] 的逐条访问器等价，只是摊成一份可整体取走的 `Copy` 值：
/// 脚本侧 `anim_ik_stats` 一次拿全十个字段，不必连调十次。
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
    /// 最近一次成功解算的实际可达距离（米）。
    pub last_reach: f32,
}

/// 实例级的 IK 运行期状态（**不进序列化、不进 `state_hash`**）。
///
/// 声明随实例走（`set_decl`），计数按帧累积、可 `reset_counters`。与
/// [`crate::RootMotionState`] 同风格：字段全私有，对外只经访问器看。
#[derive(Debug, Clone, Default)]
pub struct IkState {
    decl: Option<IkDecl>,
    frames: u64,
    solved: u64,
    clamped: u64,
    skipped_no_terrain: u64,
    skipped_nonuniform_scale: u64,
    skipped_missing_node: u64,
    skipped_degenerate: u64,
    rejected_nonfinite: u64,
    last_error: f32,
    last_reach: f32,
    /// 每条链「IK 之前」的局部旋转快照 `(髋 id, 髋旋转, 膝 id, 膝旋转)`。
    ///
    /// IK 是后处理：写回会污染节点姿态，不还原就会「输入 = 上一帧的输出」，腿被逐帧
    /// 往外拽（实测 600 帧漂 0.15m）。每帧解算前按链下标还原，保证 IK 幂等、不跨帧累积。
    /// F10 起脚踝也进写回集合（pitch 校正），快照因此带三个关节。
    rest: Vec<Option<ChainRest>>,
    /// 每条链最近一次解算用的脚掌厚度（米）。
    ///
    /// F09 起目标点是脚底，脚踝高度 = 地表 + 厚度 + 声明方微调量；厚度可能来自绑定姿态
    /// 推导，也可能退回兜底常量。把它记下来，判据与 HUD 才能核「脚底到底踩在哪」而不是
    /// 拿一个假设值去自证。
    soles: Vec<f32>,
}

impl IkState {
    /// 装一条声明（装配期调用）。只换声明，**不清计数**；换声明时姿态快照随之作废。
    pub fn set_decl(&mut self, decl: Option<IkDecl>) {
        self.decl = decl;
        self.rest.clear();
    }

    /// 当前声明。
    pub fn decl(&self) -> Option<&IkDecl> {
        self.decl.as_ref()
    }

    /// 是否真的会跑（有声明且至少一条链）。
    pub fn enabled(&self) -> bool {
        self.decl.as_ref().is_some_and(|d| !d.chains.is_empty())
    }

    /// 跑过 IK 阶段的帧数（该帧至少尝试了一条腿）。
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 成功解出的腿次数（含被夹紧的）。
    pub fn solved(&self) -> u64 {
        self.solved
    }

    /// 因目标超出可达距离被夹紧的次数（判据③）。
    pub fn clamped(&self) -> u64 {
        self.clamped
    }

    /// 无地形 / 不在地表内而跳过的次数（判据⑤）。
    pub fn skipped_no_terrain(&self) -> u64 {
        self.skipped_no_terrain
    }

    /// 非等比缩放而跳过的次数（判据⑥）。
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

    /// 最近一次成功解算的实际可达距离（米）：夹紧时恒为 `L1 + L2 - IK_REACH_EPS`。
    pub fn last_reach(&self) -> f32 {
        self.last_reach
    }

    /// 某条链最近一次解算用的脚掌厚度（米）；该链还没解过返回 `None`。
    pub fn sole(&self, index: usize) -> Option<f32> {
        self.soles.get(index).copied()
    }

    /// 记下某条链本次的脚掌厚度（IK 阶段每帧写，不进序列化）。
    pub(crate) fn set_sole(&mut self, index: usize, thickness: f32) {
        if self.soles.len() <= index {
            self.soles.resize(index + 1, 0.0);
        }
        self.soles[index] = thickness;
    }

    /// 计数清零（重建实体 / 换地形后对账用），声明保留。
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
            last_reach: self.last_reach,
        }
    }

    /// 第 `index` 条链「IK 之前」的局部旋转快照（场景侧解算前还原用）。
    pub(crate) fn rest(&self, index: usize) -> Option<ChainRest> {
        self.rest.get(index).copied().flatten()
    }

    /// 记下第 `index` 条链解算前的局部旋转（`None` 表示本帧没有可还原的姿态）。
    pub(crate) fn set_rest(&mut self, index: usize, value: Option<ChainRest>) {
        if self.rest.len() <= index {
            self.rest.resize(index + 1, None);
        }
        self.rest[index] = value;
    }

    /// 记一帧开始跑（返回本帧是否要跑）。
    pub(crate) fn begin_frame(&mut self) -> bool {
        if !self.enabled() {
            return false;
        }
        self.frames += 1;
        true
    }

    /// 记一条腿解算成功。
    pub(crate) fn record_solved(&mut self, clamped: bool, reach: f32, error: f32) {
        self.solved += 1;
        if clamped {
            self.clamped += 1;
        }
        self.last_reach = reach;
        self.last_error = error;
    }

    /// 记一条腿被跳过。
    pub(crate) fn record_skip(&mut self, kind: IkSkip) {
        match kind {
            IkSkip::NoTerrain => self.skipped_no_terrain += 1,
            IkSkip::NonUniformScale => self.skipped_nonuniform_scale += 1,
            IkSkip::MissingNode => self.skipped_missing_node += 1,
            IkSkip::Degenerate => self.skipped_degenerate += 1,
        }
    }

    /// 记一次「写回被非有限值拦下」。
    pub(crate) fn record_rejected(&mut self) {
        self.rejected_nonfinite += 1;
    }
}

/// 一条腿链「IK 之前」的局部旋转快照（节点 id + 局部旋转）。
///
/// 三个关节都要记：F10 起脚踝也进写回集合，只还原髋膝会让脚踝的 pitch 校正逐帧叠加
/// （输入 = 上一帧输出），坡上越走越歪。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChainRest {
    /// 髋：`(节点 id, 局部旋转)`。
    pub hip: (u64, Quat),
    /// 膝：`(节点 id, 局部旋转)`。
    pub knee: (u64, Quat),
    /// 脚踝：`(节点 id, 局部旋转)`。
    pub foot: (u64, Quat),
}

impl ChainRest {
    /// 三个关节依次展开，供场景侧「逐关节还原」循环使用。
    pub fn joints(&self) -> [(u64, Quat); 3] {
        [self.hip, self.knee, self.foot]
    }
}

/// 一条腿的当前姿态（世界空间）。解算输入。
#[derive(Debug, Clone, Copy)]
pub struct LegPose {
    /// 髋（大腿根）世界位置。
    pub hip: Vec3,
    /// 膝世界位置。
    pub knee: Vec3,
    /// 脚踝世界位置。
    pub foot: Vec3,
    /// 髋的世界旋转（已归一化）。
    pub hip_rotation: Quat,
    /// 膝的世界旋转（已归一化）。
    pub knee_rotation: Quat,
    /// 髋的**父节点**世界旋转：把解出的世界旋转换回局部用。顶层取 [`Quat::IDENTITY`]。
    pub hip_parent_rotation: Quat,
}

impl LegPose {
    /// 三段位置与旋转都是有限值才算可用（NaN 会顺着 FK 传遍全身）。
    pub fn is_finite(&self) -> bool {
        is_finite(self.hip)
            && is_finite(self.knee)
            && is_finite(self.foot)
            && self.hip_rotation.is_finite()
            && self.knee_rotation.is_finite()
            && self.hip_parent_rotation.is_finite()
    }
}

/// 两骨骼解析解的输出：两个**局部**旋转 + 夹紧诊断。
#[derive(Debug, Clone, Copy)]
pub struct LegSolution {
    /// 髋的新局部旋转。
    pub hip_local_rotation: Quat,
    /// 膝的新局部旋转。
    pub knee_local_rotation: Quat,
    /// 是否因目标超出可达距离被夹紧。
    pub clamped: bool,
    /// 实际使用的可达距离（米）。
    pub reach: f32,
    /// 夹紧残差 `|实际目标 - 请求目标|`（米）；未夹紧时为 0。
    pub error: f32,
}

/// 两骨骼解析解：把 `pose` 这条腿的脚踝摆到 `target`。
///
/// 返回 `None` 表示这条腿不可能解（腿长为零、目标与髋重合、输入非有限），调用方按
/// [`IkSkip::Degenerate`] 计数后跳过——**绝不返回 NaN**。
pub fn solve_two_bone(pose: &LegPose, target: Vec3) -> Option<LegSolution> {
    if !pose.is_finite() || !is_finite(target) {
        return None;
    }
    let upper = pose.knee - pose.hip;
    let lower = pose.foot - pose.knee;
    let l1 = upper.length();
    let l2 = lower.length();
    if l1 <= IK_DEGENERATE_EPS || l2 <= IK_DEGENERATE_EPS {
        return None;
    }
    let to_target = target - pose.hip;
    let want = to_target.length();
    if want <= IK_DEGENERATE_EPS {
        return None;
    }
    let dir = to_target / want;

    // 夹紧到可达区间：上界留余量避开 acos 退化，下界避开「腿完全折叠」的奇异点
    let max_reach = (l1 + l2 - IK_REACH_EPS).max(IK_DEGENERATE_EPS);
    let min_reach = (l1 - l2).abs() + IK_REACH_EPS;
    let reach = want.clamp(min_reach.min(max_reach), max_reach);
    let clamped = (reach - want).abs() > IK_CLAMP_EPS;
    let solved_target = pose.hip + dir * reach;

    // 旋转平面：由「当前大腿方向 × 目标方向」给出；共线时取一个与目标垂直的轴，
    // 保证 knee 依然朝原方向弯（不翻转膝盖）。
    let upper_dir = upper / l1;
    let axis = {
        let raw = dir.cross(upper_dir);
        if raw.length() > IK_DEGENERATE_EPS {
            raw.normalize()
        } else {
            perpendicular(dir)
        }
    };
    // 余弦定理：大腿与「髋 → 目标」的夹角
    let cos_hip = ((l1 * l1 + reach * reach - l2 * l2) / (2.0 * l1 * reach)).clamp(-1.0, 1.0);
    let thigh_dir = Quat::from_axis_angle(axis, cos_hip.acos()) * dir;
    let hip_delta = rotation_from_to(upper_dir, thigh_dir);
    if !hip_delta.is_finite() {
        return None;
    }

    let hip_world = (hip_delta * pose.hip_rotation).normalize();
    let knee_new = pose.hip + thigh_dir * l1;

    // 小腿：髋部旋转已经带动了整条腿，只需再把它旋到「膝盖 → 目标」
    let lower_dir = lower / l2;
    let lower_after_hip = (hip_delta * lower_dir).normalize();
    let to_solved = solved_target - knee_new;
    let lower_dir_want = if to_solved.length() > IK_DEGENERATE_EPS {
        to_solved.normalize()
    } else {
        lower_after_hip
    };
    let knee_delta = rotation_from_to(lower_after_hip, lower_dir_want);

    let knee_world = (knee_delta * hip_delta * pose.knee_rotation).normalize();
    let hip_local = (pose.hip_parent_rotation.inverse() * hip_world).normalize();
    let knee_local = (hip_world.inverse() * knee_world).normalize();
    if !hip_world.is_finite() || !knee_world.is_finite() || !hip_local.is_finite() {
        return None;
    }
    if !knee_local.is_finite() {
        return None;
    }

    Some(LegSolution {
        hip_local_rotation: hip_local,
        knee_local_rotation: knee_local,
        clamped,
        reach,
        error: (solved_target - target).length(),
    })
}

/// 取脚踝 `(x, z)` 处的地表高度：遍历地表块，取第一块能采到的。
///
/// 没有地形、或点不落在任何一块地表内时返回 `None`——调用方据此跳过（判据⑤），
/// 不把「没有地面」当成「地面高度 0」（那会把脚硬拉到海平面）。
pub fn ground_height(terrain: &[TerrainPatch], x: f32, z: f32) -> Option<f32> {
    if !x.is_finite() || !z.is_finite() {
        return None;
    }
    terrain.iter().find_map(|patch| patch.sample_height(x, z))
}

/// 取脚下地表法线（世界空间、已归一化、`y > 0`）；无地表覆盖时返回 `None`。
///
/// core 侧没有 physics 的接触法线（依赖方向不允许），所以按高度场中心差分估：
/// `n = normalize(h(x-e,z) - h(x+e,z), 2e, h(x,z-e) - h(x,z+e))`。差分步长
/// [`GROUND_NORMAL_STEP`] 取 5cm —— 与脚掌半跨同量级，既不会被单格锯齿带偏，也不至于
/// 把坡道两端的过渡段抹平。
///
/// 采样点落在块外时按中心点高度兜底（相当于该方向平坦），法线朝下（数据脏）返回
/// `None`：这条口径只服务 F10 的脚踝 pitch，出错时宁可不校正。
pub fn ground_normal(terrain: &[TerrainPatch], x: f32, z: f32) -> Option<Vec3> {
    let center = ground_height(terrain, x, z)?;
    let e = GROUND_NORMAL_STEP;
    let sample = |dx: f32, dz: f32| ground_height(terrain, x + dx, z + dz).unwrap_or(center);
    let (hx0, hx1) = (sample(-e, 0.0), sample(e, 0.0));
    let (hz0, hz1) = (sample(0.0, -e), sample(0.0, e));
    let normal = Vec3::new(hx0 - hx1, 2.0 * e, hz0 - hz1);
    if !is_finite(normal) || normal.length() <= IK_DEGENERATE_EPS || normal.y <= 0.0 {
        return None;
    }
    Some(normal.normalize())
}

/// 把「脚掌竖直朝上」摆到地表法线上的最小旋转，按 [`IK_MAX_FOOT_PITCH`] 限幅。
///
/// 返回的是**世界空间**的增量旋转：调用方把它左乘到脚踝当前世界旋转上，再换算回局部。
/// 法线朝下 / 非有限 / 退化一律返回 [`Quat::IDENTITY`]（不校正，绝不返回 NaN）。
pub fn foot_align_rotation(normal: Vec3) -> Quat {
    if !is_finite(normal) || normal.y <= 0.0 || normal.length() <= IK_DEGENERATE_EPS {
        return Quat::IDENTITY;
    }
    let rotation = rotation_from_to(Vec3::Y, normal);
    if !rotation.is_finite() {
        return Quat::IDENTITY;
    }
    let (axis, angle) = rotation.to_axis_angle();
    if angle <= IK_MAX_FOOT_PITCH {
        return rotation;
    }
    if !is_finite(axis) || axis.length() <= IK_DEGENERATE_EPS {
        return Quat::IDENTITY;
    }
    Quat::from_axis_angle(axis.normalize(), IK_MAX_FOOT_PITCH)
}

/// 脚掌「平贴地表」所需的脚踝局部旋转。
///
/// `bind_world` 是脚踝在绑定姿态下的世界旋转，`align` 是把世界 `+Y` 摆到地表法线上的
/// 增量。绑定姿态下鞋底平面水平（F09 正是按竖直厚度锚定脚底的），所以「绑定世界旋转
/// 整体左乘 align」给出的就是鞋底与坡面平行的**绝对**朝向；再换算回膝坐标系得到局部
/// 旋转，`parent_world` 是脚踝父节点（膝）的新世界旋转。
///
/// 与「在动画朝向之上再叠一个 align」的区别：这里**覆盖**动画的脚掌 pitch，而不是叠加。
/// 走路动画蹬地相的脚掌本来就前倾 30° 以上，叠加一个 5° 的坡面增量只会让脚尖继续插进
/// 地里（F10 首版实测埋深几乎不变，见 M2_F_PLAN 记录）。
///
/// 输入非有限时返回 `None`（调用方保持动画朝向），绝不返回 NaN。
pub fn foot_flat_local(bind_world: Quat, align: Quat, parent_world: Quat) -> Option<Quat> {
    if !bind_world.is_finite() || !align.is_finite() || !parent_world.is_finite() {
        return None;
    }
    let want_world = (align * bind_world).normalize();
    let want_local = (parent_world.inverse() * want_world).normalize();
    if !want_local.is_finite() {
        return None;
    }
    Some(want_local)
}

/// 世界矩阵三轴的长度（缩放）。
pub fn world_scale(matrix: Mat4) -> Vec3 {
    Vec3::new(
        matrix.x_axis.truncate().length(),
        matrix.y_axis.truncate().length(),
        matrix.z_axis.truncate().length(),
    )
}

/// 世界矩阵是否等比缩放（三轴长度最大相对差不超过 [`IK_UNIFORM_SCALE_EPS`]）。
///
/// 非等比时局部 / 世界旋转之间带剪切，四元数换算不成立，IK 必须放弃（判据⑥）。
pub fn is_uniform_scale(matrix: Mat4) -> bool {
    let scale = world_scale(matrix);
    if !is_finite(scale) || scale.min_element() <= IK_DEGENERATE_EPS {
        return false;
    }
    let max = scale.max_element();
    let min = scale.min_element();
    (max - min) / max <= IK_UNIFORM_SCALE_EPS
}

/// 从（等比缩放的）世界矩阵取旋转四元数，已归一化。
///
/// 不能直接交给 [`Quat::from_mat4`]：它要求正交矩阵，父链带缩放时（本资产根节点缩放
/// 0.1）提出来的四元数会整体失真，`世界旋转 → 局部旋转` 的换算随之出错，IK 解出的
/// 局部旋转写回后脚踝会落到错误高度（F09 返工根因，见 M2_F_PLAN 记录）。
/// 等比缩放只是把三个基轴乘了同一个因子，按轴长归一化即还原纯旋转。
///
/// 退化（零长轴 / 非有限值）返回单位四元数，避免把 NaN 带进求解。
pub fn quat_from_matrix(matrix: Mat4) -> Quat {
    let scale = world_scale(matrix);
    if !is_finite(scale) || scale.min_element() <= IK_DEGENERATE_EPS {
        return Quat::IDENTITY;
    }
    let orthogonal = Mat4::from_cols(
        matrix.x_axis / scale.x,
        matrix.y_axis / scale.y,
        matrix.z_axis / scale.z,
        Vec4::W,
    );
    Quat::from_mat4(&orthogonal).normalize()
}

fn rotation_from_to(from: Vec3, to: Vec3) -> Quat {
    let from = from.normalize_or_zero();
    let to = to.normalize_or_zero();
    if from.length_squared() <= 0.0 || to.length_squared() <= 0.0 {
        return Quat::IDENTITY;
    }
    Quat::from_rotation_arc(from, to)
}

fn perpendicular(v: Vec3) -> Vec3 {
    let seed = if v.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let out = v.cross(seed);
    if out.length() > IK_DEGENERATE_EPS {
        out.normalize()
    } else {
        Vec3::Y
    }
}

fn is_finite(v: Vec3) -> bool {
    v.is_finite()
}
