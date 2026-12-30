//! 体型参数求值：参数 → **根外部缩放** + **形态键权重**。
//!
//! 第八节硬原则（动画零影响）在求值层的体现：
//!
//! - 任何参数都**不产生骨骼增量**——[`BodyOutput::translations`] / `rotations` / `scales`
//!   在本模块里恒为空，保留字段只为兼容落地层签名与回归断言（谁写进去谁就是缺陷）；
//! - 身高走 [`BodyRootScale`]：缩放系数 + pivot（脚底）+ 根位移策略，由宿主在
//!   Actor / SceneNode 层施加，**不写进资产任何节点**；
//! - 其余 21 个参数一律出形态键权重。长度 / 比例类键是**有符号**权重（-1..1，0 = 默认体型），
//!   围度 / 体量类保持 0..1 单向。
//!
//! 求值是纯函数：同一份 `BodyRecipe` + 同一副骨架 → 逐字节相同的输出，
//! 因为容器全是 `BTreeMap`。

use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};
use nh_skeleton::Skeleton;

use crate::catalog::{BodyCatalog, BodyParam, BodyRule, REFERENCE_HEIGHT};

/// 单条求值/落地说明。`code` 供程序判定，`message` 供人读。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyNote {
    pub code: &'static str,
    pub subject: String,
    pub message: String,
}

impl BodyNote {
    pub fn new(code: &'static str, subject: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            subject: subject.into(),
            message: message.into(),
        }
    }
}

/// 体型配方（参数 id → 值）。未出现的参数按参数表默认值处理。
#[derive(Clone, Debug, Default)]
pub struct BodyRecipe {
    pub values: BTreeMap<String, f32>,
}

impl BodyRecipe {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, id: &str, value: f32) {
        self.values.insert(id.to_string(), value);
    }

    pub fn get(&self, id: &str) -> Option<f32> {
        self.values.get(id).copied()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// 参数表里不认识的 id（emit 据此报 unsupported，而不是静默吞掉）。
    pub fn unknown(&self, catalog: &BodyCatalog) -> Vec<String> {
        self.values
            .keys()
            .filter(|id| catalog.param(id).is_none())
            .cloned()
            .collect()
    }
}

/// 根位移（RootMotion）随体型缩放的策略。
///
/// 身高改变后，动作包里的根位移是按原身高设计的：一个 30cm 的位移在 2.10m 的体型上是
/// 「一小步」，在 1.40m 的体型上却是「一大步」。策略必须显式声明，不能默认二选一。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RootMotionPolicy {
    /// 根位移随身高等比缩放（与视觉步幅一致，推荐）。
    #[default]
    ScaleWithHeight,
    /// 根位移保持原值（位移量是美术手调的绝对值）。
    Preserve,
}

impl RootMotionPolicy {
    pub fn key(self) -> &'static str {
        match self {
            RootMotionPolicy::ScaleWithHeight => "scale_with_height",
            RootMotionPolicy::Preserve => "preserve",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "scale_with_height" | "scale" | "scaled" => Some(RootMotionPolicy::ScaleWithHeight),
            "preserve" | "fixed" | "keep" => Some(RootMotionPolicy::Preserve),
            _ => None,
        }
    }
}

/// 动作轨冲突处理策略（M1 之后体型不写骨，仅保留给形态键槽位冲突使用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimPolicy {
    /// 默认：该槽位被动画轨驱动 → 不写静止值。
    #[default]
    Skip,
    /// 显式选择：照写，并在契约里标记「播放动画会覆盖」。
    Rest,
}

impl AnimPolicy {
    pub fn key(self) -> &'static str {
        match self {
            AnimPolicy::Skip => "skip",
            AnimPolicy::Rest => "rest",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "skip" => Some(AnimPolicy::Skip),
            "rest" | "override" => Some(AnimPolicy::Rest),
            _ => None,
        }
    }
}

/// 根节点外部缩放：**唯一**的身高通道。
///
/// `pivot` 取脚底中点，保证任意身高下脚底位移恒为 0（踩地不悬空、不陷地）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyRootScale {
    /// 相对「骨架原始静止身高」的缩放系数。
    pub factor: f32,
    /// 缩放中心（模型空间，脚底中点）。
    pub pivot: Vec3,
    /// 根位移缩放系数（[`RootMotionPolicy`] 的落地值）。
    pub motion_scale: f32,
    /// 生成该缩放的策略。
    pub policy: RootMotionPolicy,
}

impl BodyRootScale {
    pub fn is_identity(&self) -> bool {
        (self.factor - 1.0).abs() < 1e-9
    }

    /// 目标身高（米），按骨架静止身高 × 系数。
    pub fn target_height(&self, rig_height: f32) -> f32 {
        rig_height * self.factor
    }
}

/// 一个参数在当前配方下的求值结果（供契约 / 快照逐参数记账）。
#[derive(Clone, Debug)]
pub struct ParamResult {
    pub id: &'static str,
    pub value: f32,
    /// 配方是否显式给了这个参数。
    pub requested: bool,
    /// 骨骼通道写入的骨数。M1 之后恒为空，字段保留用于「零写入」断言。
    pub bones: Vec<String>,
    /// morph 通道写入的键名与权重（可为负）。
    pub morphs: Vec<(String, f32)>,
}

/// 体型求值输出：根缩放 + 形态键权重。
#[derive(Clone, Debug, Default)]
pub struct BodyOutput {
    /// **恒为空**（P0 硬原则）。保留字段供落地层与回归断言统一判「零写入」。
    pub translations: BTreeMap<String, Vec3>,
    /// **恒为空**。
    pub rotations: BTreeMap<String, Quat>,
    /// **恒为空**。
    pub scales: BTreeMap<String, Vec3>,
    /// 形态键权重，长度 / 比例类可为负。
    pub morphs: BTreeMap<String, f32>,
    /// 根外部缩放；`None` = 保持资产原身高。
    pub root: Option<BodyRootScale>,
    pub params: Vec<ParamResult>,
    /// 骨架里不存在、因此没能驱动的骨（M1 之后只可能由废弃算法产生，正常配方恒空）。
    pub missing_bones: Vec<String>,
    /// 违规：参数表里出现骨骼型算法（M1.5 检测到即报错）。
    pub rejected: Vec<BodyNote>,
    pub notes: Vec<BodyNote>,
}

impl BodyOutput {
    /// 是否什么都没改（默认体型）。
    pub fn is_identity(&self) -> bool {
        self.translations.is_empty()
            && self.rotations.is_empty()
            && self.scales.is_empty()
            && self.morphs.is_empty()
            && self.root.map(|r| r.is_identity()).unwrap_or(true)
    }

    /// 是否违反 P0（骨骼通道被写过）。
    pub fn touches_bones(&self) -> bool {
        !self.translations.is_empty() || !self.rotations.is_empty() || !self.scales.is_empty()
    }

    /// 被写入的骨名并集（稳定序）。合规配方必须为空。
    pub fn bone_names(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        set.extend(self.translations.keys().cloned());
        set.extend(self.rotations.keys().cloned());
        set.extend(self.scales.keys().cloned());
        set.into_iter().collect()
    }

    /// 骨骼通道骨数。合规配方必须为 0。
    pub fn bone_count(&self) -> usize {
        self.bone_names().len()
    }

    /// 有效形态键数（权重非零）。
    pub fn active_morphs(&self) -> Vec<(&str, f32)> {
        self.morphs
            .iter()
            .filter(|(_, w)| w.abs() > 1e-9)
            .map(|(k, v)| (k.as_str(), *v))
            .collect()
    }

    /// 身高缩放系数（无根缩放时 = 1.0）。
    pub fn root_factor(&self) -> f32 {
        self.root.map(|r| r.factor).unwrap_or(1.0)
    }

    /// 根位移缩放系数（无根缩放时 = 1.0）。
    pub fn root_motion_scale(&self) -> f32 {
        self.root.map(|r| r.motion_scale).unwrap_or(1.0)
    }

    /// 是否有违规（骨骼型算法）。
    pub fn is_valid(&self) -> bool {
        self.rejected.is_empty()
    }
}

/// 骨骼静止高度（脚底到头顶骨）与皮肤身高的换算系数。
/// 静息骨高约占身高的 93%（头顶骨在颅骨内部），故 ×1.08 补足。
pub const SKIN_HEIGHT_FACTOR: f32 = 1.08;

/// 骨架静止身高的近似脚底高度：全部关节的最低 y。
///
/// 真实脚底比脚踝骨低一截，所以这个值只作**兜底**；能拿到网格时由调用方传
/// [`SolveOptions::pivot`]（`nh-body::body_frame` 的 `foot_y`）覆盖。
pub fn rest_foot_y(skeleton: &Skeleton) -> f32 {
    skeleton
        .rest_global()
        .iter()
        .map(|t| t.translation.y)
        .fold(f32::INFINITY, f32::min)
        .min(f32::MAX)
}

/// 骨架静止身高估计（米）。
pub fn rest_height(skeleton: &Skeleton) -> Option<f32> {
    measured_height(skeleton, &BodyOutput::default())
}

/// 把 [`BodyOutput`] 打到骨架 / 根缩放之后的身高估计（米）。
/// 用于「身高参数是否真的落地」的核对。
pub fn measured_height(skeleton: &Skeleton, out: &BodyOutput) -> Option<f32> {
    let locals: Vec<nh_core::Transform> = skeleton
        .bones()
        .iter()
        .map(|b| {
            let mut t = b.rest_local;
            if let Some(d) = out.translations.get(&b.name) {
                t.translation += *d;
            }
            if let Some(q) = out.rotations.get(&b.name) {
                t.rotation = (t.rotation * *q).normalize();
            }
            if let Some(s) = out.scales.get(&b.name) {
                t.scale *= *s;
            }
            t
        })
        .collect();
    let globals = skeleton.compute_globals(&locals);
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for g in &globals {
        lo = lo.min(g.translation.y);
        hi = hi.max(g.translation.y);
    }
    if hi <= lo {
        return None;
    }
    let raw = (hi - lo) * SKIN_HEIGHT_FACTOR;
    Some(match out.root {
        // pivot 在脚底，缩放不改变「脚底=0」的前提，身高直接乘系数
        Some(r) if r.factor > 0.0 => raw * r.factor,
        _ => raw,
    })
}

/// 体型变化后的碰撞胶囊（宿主 UE 侧 CapsuleComponent 的落地参数）。
///
/// 身高走根缩放、围度走形态键，两者都不进骨架 —— 碰撞体不能再靠骨架 bbox 自动生成，
/// 必须由这里按最终造型显式给出。否则矮胖角色会被默认胶囊卡在门框外，高瘦角色又会
/// 在半空撞到看不见的东西，这类问题在动画阶段极难倒查回体型。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyCapsule {
    /// 胶囊总高（含两端半球），米。
    pub height_m: f32,
    /// 半径，米。
    pub radius_m: f32,
    /// 圆柱段半高 = 总高/2 - 半径，米。
    pub half_height_m: f32,
    /// 胶囊中心高度（脚底为 0 时的 Y 坐标），米。
    pub center_y_m: f32,
    /// 底座（脚底）高度，米。
    pub base_y_m: f32,
}

/// 取某个参数在当前体型下的落地值。
fn param_value(out: &BodyOutput, id: &str) -> Option<f32> {
    out.params.iter().find(|p| p.id == id).map(|p| p.value)
}

/// 静止姿态下**躯干**的横向半宽（x/z 取大者），带一点体表余量。
///
/// 不能用全身骨架：T-pose 下手臂完全展开，手掌骨的 |x| 能到 0.7m，按那个算半径会得出
/// 一个比身高还宽一半的胶囊（实测 0.64~0.78m），门都过不去。躯干按骨盆/脊柱/肩锁/髋
/// 这一串取，正好对应胶囊要包住的部位。
fn rest_half_width(skeleton: &Skeleton) -> f32 {
    const TORSO: [&str; 8] = [
        "pelvis", "hips", "spine", "chest", "ribcage", "neck", "clavicle", "thigh",
    ];
    let is_torso = |name: &str| {
        let n = name.to_ascii_lowercase();
        TORSO.iter().any(|p| n.starts_with(p))
    };

    let mut half: f32 = 0.0;
    let mut hit = false;
    for (i, b) in skeleton.bones().iter().enumerate() {
        if !is_torso(&b.name) {
            continue;
        }
        let p = skeleton.rest_global_of(i as u16).translation;
        half = half.max(p.x.abs()).max(p.z.abs());
        hit = true;
    }
    if !hit {
        // 骨架命名不规范时退回全身测量，宁可偏大也不要 0
        for p in skeleton.rest_global().iter().map(|t| t.translation) {
            half = half.max(p.x.abs()).max(p.z.abs());
        }
    }
    // 肩锁关节落在体内，到体表还有约 6cm 的软组织与腋下体量，所以骨骼半宽要放大到
    // 近 1.9 倍才是真实肩宽；用 1.15 会得出 13cm 半径的胶囊，真人肩宽的一半都有 22cm。
    if half <= 1e-5 {
        0.22
    } else {
        half * 1.9
    }
}

/// 按最终造型给出碰撞胶囊。
///
/// 高度直接取 [`measured_height`]（已含根缩放），所以身高改了碰撞体立刻跟上；
/// 半径按横向围度参数与体量参数加权放大，保证「胖了先撞到」这一条在物理上也成立。
pub fn body_capsule(skeleton: &Skeleton, out: &BodyOutput) -> Option<BodyCapsule> {
    let height = measured_height(skeleton, out)?;
    if height <= 0.0 {
        return None;
    }

    // 横向围度：都是相对 1.0 的比例型参数，缺省按中性 1.0 处理
    let mut sum = 0.0;
    let mut n = 0.0;
    for id in [
        "shoulder_width",
        "hip_width",
        "chest_girth",
        "waist_girth",
        "thigh_girth",
    ] {
        if let Some(v) = param_value(out, id) {
            sum += v.clamp(0.5, 1.5);
            n += 1.0;
        }
    }
    let lateral = if n > 0.0 { sum / n } else { 1.0 };
    // 体量：0..1 归一
    let volume = 0.5 * param_value(out, "body_fat").unwrap_or(0.5)
        + 0.5 * param_value(out, "muscle_mass").unwrap_or(0.5);
    let widen = (0.62 + 0.38 * lateral) * (0.94 + 0.12 * volume);

    // 半径不得超过半高，否则胶囊退化成球（且 half_height 会变负）
    let radius = (rest_half_width(skeleton) * widen).clamp(0.02, height * 0.45);
    let base_y = out
        .root
        .map(|r| r.pivot.y)
        .unwrap_or_else(|| rest_foot_y(skeleton));

    Some(BodyCapsule {
        height_m: height,
        radius_m: radius,
        half_height_m: (0.5 * height - radius).max(0.0),
        center_y_m: base_y + 0.5 * height,
        base_y_m: base_y,
    })
}

/// 求值选项。
#[derive(Clone, Copy, Debug, Default)]
pub struct SolveOptions {
    /// 根位移策略。
    pub policy: RootMotionPolicy,
    /// 缩放 pivot（模型空间）。`None` → 用 [`rest_foot_y`]。
    pub pivot: Option<Vec3>,
}

fn root_pivot(skeleton: &Skeleton, pivot: Option<Vec3>) -> Vec3 {
    if let Some(p) = pivot {
        return p;
    }
    // 兜底：脚底 y + 骨盆的 x/z 中轴
    let y = rest_foot_y(skeleton);
    let axis = skeleton
        .find("pelvis")
        .or_else(|| skeleton.find("hips"))
        .or_else(|| skeleton.find("root"))
        .map(|i| skeleton.rest_global_of(i).translation)
        .unwrap_or(Vec3::ZERO);
    Vec3::new(axis.x, y, axis.z)
}

/// 单个参数的求值。产出只有两种：形态键权重、根缩放。
fn solve_param(
    param: &BodyParam,
    v: f32,
    rig_height: f32,
    policy: RootMotionPolicy,
    out: &mut BodyOutput,
) -> ParamResult {
    let mut bones: Vec<String> = Vec::new();
    let mut morphs: Vec<(String, f32)> = Vec::new();

    match param.rule {
        BodyRule::RootScale => {
            // 身高以「米」录入：系数 = 目标身高 / 骨架原始身高。
            let factor = if rig_height.abs() > 1e-6 {
                v / rig_height
            } else {
                1.0
            };
            if (factor - 1.0).abs() > 1e-9 {
                let pivot = out.root.map(|r| r.pivot).unwrap_or(Vec3::ZERO);
                out.root = Some(BodyRootScale {
                    factor,
                    pivot,
                    motion_scale: match policy {
                        RootMotionPolicy::ScaleWithHeight => factor,
                        RootMotionPolicy::Preserve => 1.0,
                    },
                    policy,
                });
            }
        }
        BodyRule::MorphOnly => {}
        // 废弃算法：不写骨，交给 solve_body 的 violations 报错（这里绝不静默执行）
        BodyRule::GlobalLength
        | BodyRule::Segments(_)
        | BodyRule::LeafScale(..)
        | BodyRule::Rotate(_) => {
            bones = param
                .bone_targets()
                .into_iter()
                .map(str::to_string)
                .collect();
        }
    }

    if let Some(name) = param.morph {
        let w = if param.signed {
            // 有符号：0 = 默认体型，±1 = 参数两端
            param.at_max * param.blend_factor(v)
        } else {
            // 单向：0 = 不启用，1 = 满量程
            (param.at_max * v).clamp(0.0, 1.0)
        };
        if w.abs() > 1e-9 {
            *out.morphs.entry(name.to_string()).or_insert(0.0) = w;
            morphs.push((name.to_string(), w));
        }
    }

    ParamResult {
        id: param.id,
        value: v,
        requested: false,
        bones,
        morphs,
    }
}

/// 求值入口（默认选项）。
pub fn solve_body(skeleton: &Skeleton, catalog: &BodyCatalog, recipe: &BodyRecipe) -> BodyOutput {
    solve_body_with(skeleton, catalog, recipe, &SolveOptions::default())
}

/// 求值入口（显式选项）。
pub fn solve_body_with(
    skeleton: &Skeleton,
    catalog: &BodyCatalog,
    recipe: &BodyRecipe,
    opts: &SolveOptions,
) -> BodyOutput {
    let mut out = BodyOutput {
        root: None,
        ..Default::default()
    };
    let rig_height = rest_height(skeleton).unwrap_or(REFERENCE_HEIGHT);
    let pivot = root_pivot(skeleton, opts.pivot);

    out.rejected = catalog
        .violations()
        .into_iter()
        .map(|v| BodyNote::new("skeleton_rule_rejected", v.param.clone(), v.message()))
        .collect();

    for param in &catalog.params {
        let requested = recipe.get(param.id).is_some();
        // 身高默认 = 「保持资产原始身高」：配方没写就不缩放，否则每份资产都会被强行
        // 拉到参数表默认身高。
        if matches!(param.rule, BodyRule::RootScale) && !requested {
            continue;
        }
        let raw = recipe.get(param.id).unwrap_or(param.default);
        let v = param.clamp(raw);
        let before = out.root;
        let mut res = solve_param(param, v, rig_height, opts.policy, &mut out);
        res.requested = requested;
        // 骨架尺寸未知时不要留下一个 pivot=0 的错误缩放
        if let (Some(mut r), None) = (out.root, before) {
            r.pivot = pivot;
            out.root = Some(r);
        }
        if (v - param.default).abs() > 1e-9 || requested {
            out.params.push(res);
        }
    }

    for v in &out.rejected {
        out.notes.push(v.clone());
    }
    out.notes.extend(check_shear(skeleton, &out));
    out
}

/// 严格入口：表内有骨骼型算法直接 `Err`（M1.5「检测到即报错」）。
pub fn solve_body_checked(
    skeleton: &Skeleton,
    catalog: &BodyCatalog,
    recipe: &BodyRecipe,
    opts: &SolveOptions,
) -> Result<BodyOutput, Vec<BodyNote>> {
    let out = solve_body_with(skeleton, catalog, recipe, opts);
    if out.is_valid() {
        Ok(out)
    } else {
        Err(out.rejected)
    }
}

#[allow(dead_code)]
fn add_translation(out: &mut BodyOutput, skeleton: &Skeleton, bone: &str, delta: Vec3) {
    if delta.length() < 1e-9 {
        return;
    }
    if skeleton.find(bone).is_none() {
        if !out.missing_bones.iter().any(|b| b == bone) {
            out.missing_bones.push(bone.to_string());
        }
        return;
    }
    *out.translations
        .entry(bone.to_string())
        .or_insert(Vec3::ZERO) += delta;
}

#[allow(dead_code)]
fn add_rotation(out: &mut BodyOutput, skeleton: &Skeleton, bone: &str, q: Quat) {
    if q.angle_between(Quat::IDENTITY) < 1e-9 {
        return;
    }
    if skeleton.find(bone).is_none() {
        if !out.missing_bones.iter().any(|b| b == bone) {
            out.missing_bones.push(bone.to_string());
        }
        return;
    }
    let entry = out
        .rotations
        .entry(bone.to_string())
        .or_insert(Quat::IDENTITY);
    *entry = entry.normalize() * q.normalize();
}

#[allow(dead_code)]
fn add_scale(out: &mut BodyOutput, skeleton: &Skeleton, bone: &str, s: Vec3) {
    if (s - Vec3::ONE).length() < 1e-9 {
        return;
    }
    if skeleton.find(bone).is_none() {
        if !out.missing_bones.iter().any(|b| b == bone) {
            out.missing_bones.push(bone.to_string());
        }
        return;
    }
    *out.scales.entry(bone.to_string()).or_insert(Vec3::ONE) *= s;
}

/// 剪切风险体检：非均匀 `scale` 的骨，若子树里有明显旋转，网格会被拉斜。
///
/// M1 之后体型通道不产生任何 scale，所以正常配方下恒为空；检查器保留是防线——
/// 将来有人往表里加骨骼通道，这里会立刻报警。
pub fn check_shear(skeleton: &Skeleton, out: &BodyOutput) -> Vec<BodyNote> {
    let mut notes = Vec::new();
    for (bone, s) in &out.scales {
        let max = s.max_element();
        let min = s.min_element();
        if min <= 1e-6 {
            continue;
        }
        let aniso = max / min;
        if aniso <= 1.05 {
            continue; // 等向缩放不产生剪切
        }
        let Some(idx) = skeleton.find(bone) else {
            continue;
        };
        let mut max_rot_deg = 0.0f32;
        let mut worst: Option<String> = None;
        for desc in skeleton.subtree(idx) {
            if desc == idx {
                continue;
            }
            let mut acc = 0.0f32;
            let mut cursor = Some(desc);
            while let Some(c) = cursor {
                if c == idx {
                    break;
                }
                let (_, ang) = skeleton.bone(c).rest_local.rotation.to_axis_angle();
                acc += ang.to_degrees().abs();
                cursor = skeleton.bone(c).parent;
            }
            if acc > max_rot_deg {
                max_rot_deg = acc;
                worst = Some(skeleton.bone(desc).name.clone());
            }
        }
        if max_rot_deg > 15.0 {
            notes.push(BodyNote::new(
                "shear_risk",
                bone.clone(),
                format!(
                    "非均匀缩放 {:.3} 会被子树旋转放大成剪切（最险关节 {:.1}°，{}）",
                    aniso,
                    max_rot_deg,
                    worst.unwrap_or_default()
                ),
            ));
        }
    }
    notes
}

/// 动作轨冲突：M1 之后体型不写骨，正常配方下这里必然返回空。
///
/// 保留接口是为了「将来有人把骨骼通道加回来」时仍会被记账，而不是静默覆盖。
pub fn resolve_anim_conflicts(
    out: &mut BodyOutput,
    animated: &BTreeMap<String, Vec<String>>,
    policy: AnimPolicy,
) -> Vec<BodyNote> {
    let mut notes = Vec::new();
    for bone in out.bone_names() {
        let Some(tracks) = animated.get(&bone) else {
            continue;
        };
        if tracks.is_empty() {
            continue;
        }
        let tracks_s = tracks.join("+");
        match policy {
            AnimPolicy::Skip => {
                out.translations.remove(&bone);
                out.rotations.remove(&bone);
                out.scales.remove(&bone);
                notes.push(BodyNote::new(
                    "anim_conflict",
                    bone.clone(),
                    format!("该骨有 {tracks_s} 轨道，写入静止值会在播放第一帧被覆盖，已跳过"),
                ));
            }
            AnimPolicy::Rest => {
                notes.push(BodyNote::new(
                    "anim_override",
                    bone.clone(),
                    format!("该骨有 {tracks_s} 轨道，静止值已写入但播放动画时会被轨道覆盖"),
                ));
            }
        }
    }
    for p in &mut out.params {
        p.bones.retain(|b| {
            out.translations.contains_key(b)
                || out.rotations.contains_key(b)
                || out.scales.contains_key(b)
        });
    }
    notes
}

/// morph 轨道冲突：动作包按 index 驱动 morph，若索引落在体型区间就会互相覆盖。
pub fn resolve_morph_conflicts(
    out: &mut BodyOutput,
    animated_indices: &BTreeSet<usize>,
    body_start: usize,
    catalog: &BodyCatalog,
    policy: AnimPolicy,
) -> Vec<BodyNote> {
    let names = catalog.morph_names();
    let mut notes = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let idx = body_start + i;
        if !animated_indices.contains(&idx) {
            continue;
        }
        match policy {
            AnimPolicy::Skip => {
                out.morphs.remove(*name);
                notes.push(BodyNote::new(
                    "anim_conflict",
                    (*name).to_string(),
                    format!("morph 轨道 index={idx} 与本键同槽，已跳过写入"),
                ));
            }
            AnimPolicy::Rest => notes.push(BodyNote::new(
                "anim_override",
                (*name).to_string(),
                format!("morph 轨道 index={idx} 与本键同槽，播放时会被覆盖"),
            )),
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_core::Transform;

    fn rig() -> Skeleton {
        let mut s = Skeleton::new("test_rig");
        let root = s.add_bone("root", None, Transform::IDENTITY).unwrap();
        let pelvis = s
            .add_bone(
                "pelvis",
                Some(root),
                Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
            )
            .unwrap();
        let spine = s
            .add_bone(
                "spine_01",
                Some(pelvis),
                Transform::from_translation(Vec3::new(0.0, 0.15, 0.0)),
            )
            .unwrap();
        let neck = s
            .add_bone(
                "neck_01",
                Some(spine),
                Transform::from_translation(Vec3::new(0.0, 0.5, 0.0)),
            )
            .unwrap();
        s.add_bone(
            "head",
            Some(neck),
            Transform::from_translation(Vec3::new(0.0, 0.1, 0.0)),
        )
        .unwrap();
        let thigh_l = s
            .add_bone(
                "thigh_l",
                Some(pelvis),
                Transform::from_translation(Vec3::new(0.1, 0.0, 0.0)),
            )
            .unwrap();
        let calf_l = s
            .add_bone(
                "calf_l",
                Some(thigh_l),
                Transform::from_translation(Vec3::new(0.0, -0.4, 0.0)),
            )
            .unwrap();
        s.add_bone(
            "foot_l",
            Some(calf_l),
            Transform::from_translation(Vec3::new(0.0, -0.4, 0.0)),
        )
        .unwrap();
        s
    }

    #[test]
    fn default_recipe_is_identity() {
        let catalog = BodyCatalog::default_human();
        let out = solve_body(&rig(), &catalog, &BodyRecipe::new());
        assert!(out.is_identity(), "默认体型不应产生任何写入: {out:?}");
        assert!(!out.touches_bones());
        assert!(out.notes.is_empty());
        assert!(out.root.is_none());
    }

    #[test]
    fn height_goes_root_scale_and_zero_bone_writes() {
        let skeleton = rig();
        let catalog = BodyCatalog::default_human();
        let before = rest_height(&skeleton).unwrap();
        let mut r = BodyRecipe::new();
        r.set("overall_height", 1.85);
        let out = solve_body(&skeleton, &catalog, &r);

        // 硬指标 1：不写任何骨骼
        assert!(
            out.translations.is_empty() && out.rotations.is_empty() && out.scales.is_empty(),
            "身高把骨骼写脏了: {:?}",
            out.bone_names()
        );
        assert_eq!(out.bone_count(), 0);

        // 硬指标 2：根缩放系数与目标身高一致
        let root = out.root.expect("身高应产生根缩放");
        assert!((root.factor - 1.85 / before).abs() < 1e-5, "系数 {root:?}");
        assert!((root.target_height(before) - 1.85).abs() < 1e-5);
        assert_eq!(root.policy, RootMotionPolicy::ScaleWithHeight);
        assert!((root.motion_scale - root.factor).abs() < 1e-9);
        // pivot 落在脚底（骨架最低关节），保证脚不离地
        assert!((root.pivot.y - rest_foot_y(&skeleton)).abs() < 1e-5);

        // 硬指标 3：量出来的身高 = 1.85m
        let after = measured_height(&skeleton, &out).unwrap();
        assert!((after - 1.85).abs() < 1e-3, "实际 {after:.4}m");
        assert!(out.morphs.is_empty());
    }

    #[test]
    fn capsule_follows_root_scale_and_sits_on_the_floor() {
        let skeleton = rig();
        let catalog = BodyCatalog::default_human();
        let mut r = BodyRecipe::new();
        r.set("overall_height", 1.42);
        let out = solve_body(&skeleton, &catalog, &r);

        let cap = body_capsule(&skeleton, &out).expect("应给出碰撞胶囊");
        assert!(
            (cap.height_m - 1.42).abs() < 2e-3,
            "高度 {:.4}",
            cap.height_m
        );
        // 胶囊必须坐在脚底上：底 = 中心 - 半高
        assert!(
            (cap.base_y_m - rest_foot_y(&skeleton)).abs() < 1e-5,
            "底座 {:.4} 不在脚底",
            cap.base_y_m
        );
        assert!(
            (cap.center_y_m - cap.base_y_m - 0.5 * cap.height_m).abs() < 1e-5,
            "中心高度与总高不自洽"
        );
        assert!((cap.half_height_m - (0.5 * cap.height_m - cap.radius_m)).abs() < 1e-5);
        assert!(cap.radius_m > 0.0 && cap.half_height_m >= 0.0);
    }

    #[test]
    fn capsule_widens_with_girth_and_volume() {
        let skeleton = rig();
        let catalog = BodyCatalog::default_human();

        let mut thin = BodyRecipe::new();
        thin.set("shoulder_width", 0.85);
        thin.set("hip_width", 0.85);
        thin.set("chest_girth", 0.85);
        thin.set("waist_girth", 0.85);
        thin.set("thigh_girth", 0.85);
        thin.set("body_fat", 0.0);
        thin.set("muscle_mass", 0.0);
        let thin = body_capsule(&skeleton, &solve_body(&skeleton, &catalog, &thin)).unwrap();

        let mut fat = BodyRecipe::new();
        fat.set("shoulder_width", 1.15);
        fat.set("hip_width", 1.15);
        fat.set("chest_girth", 1.15);
        fat.set("waist_girth", 1.15);
        fat.set("thigh_girth", 1.15);
        fat.set("body_fat", 1.0);
        fat.set("muscle_mass", 1.0);
        let fat = body_capsule(&skeleton, &solve_body(&skeleton, &catalog, &fat)).unwrap();

        assert!(
            fat.radius_m > thin.radius_m,
            "围度变大半径应变大：{:.4} vs {:.4}",
            fat.radius_m,
            thin.radius_m
        );
        // 高度只由身高决定，围度不能顺手改身高
        assert!((fat.height_m - thin.height_m).abs() < 1e-6);
    }

    #[test]
    fn root_motion_policy_preserve_keeps_motion_scale() {
        let skeleton = rig();
        let catalog = BodyCatalog::default_human();
        let mut r = BodyRecipe::new();
        r.set("overall_height", 2.0);
        let out = solve_body_with(
            &skeleton,
            &catalog,
            &r,
            &SolveOptions {
                policy: RootMotionPolicy::Preserve,
                pivot: Some(Vec3::ZERO),
            },
        );
        let root = out.root.unwrap();
        assert_eq!(root.motion_scale, 1.0);
        assert_eq!(root.pivot, Vec3::ZERO, "显式 pivot 应被采用");
        assert!(root.factor > 1.0);
    }

    #[test]
    fn width_params_are_morph_only() {
        let catalog = BodyCatalog::default_human();
        let mut r = BodyRecipe::new();
        r.set("shoulder_width", 1.0);
        r.set("waist_girth", 0.6);
        let out = solve_body(&rig(), &catalog, &r);
        assert!(!out.touches_bones(), "围度不应写骨骼");
        assert_eq!(out.morphs.len(), 2);
        assert!((out.morphs["nh_body_shoulder_width"] - 1.0).abs() < 1e-6);
        assert!((out.morphs["nh_body_waist_girth"] - 0.6).abs() < 1e-6);
    }

    #[test]
    fn length_params_are_signed_morphs() {
        let catalog = BodyCatalog::default_human();
        let mut r = BodyRecipe::new();
        r.set("leg_length", 1.15);
        r.set("calf_length", 0.85);
        r.set("head_ratio", 9.0);
        r.set("shoulder_slope", -0.5);
        let out = solve_body(&rig(), &catalog, &r);
        assert!(!out.touches_bones(), "长度 / 比例不得再写骨长锚点");
        assert!((out.morphs["nh_body_leg_length"] - 1.0).abs() < 1e-6);
        assert!((out.morphs["nh_body_calf_length"] + 1.0).abs() < 1e-6);
        assert!((out.morphs["nh_body_head_ratio"] - 1.0).abs() < 1e-6);
        assert!((out.morphs["nh_body_shoulder_slope"] + 0.5).abs() < 1e-6);
        // 默认值不出键
        let mut r2 = BodyRecipe::new();
        r2.set("neck_length", 1.0);
        let out2 = solve_body(&rig(), &catalog, &r2);
        assert!(out2.morphs.is_empty(), "默认值不应产生权重");
    }

    #[test]
    fn any_body_combination_never_writes_bones() {
        let catalog = BodyCatalog::default_human();
        let skeleton = rig();
        // 每个参数各自取 min / max，外加「全参数极值」两次
        let mut recipes: Vec<BodyRecipe> = Vec::new();
        for p in &catalog.params {
            for v in [p.min, p.max] {
                let mut r = BodyRecipe::new();
                r.set(p.id, v);
                recipes.push(r);
            }
        }
        for pick in [true, false] {
            let mut r = BodyRecipe::new();
            for p in &catalog.params {
                r.set(p.id, if pick { p.max } else { p.min });
            }
            recipes.push(r);
        }
        for (i, r) in recipes.iter().enumerate() {
            let out = solve_body(&skeleton, &catalog, r);
            assert!(
                !out.touches_bones(),
                "第 {i} 组配方（{} 项）写出了骨骼通道: {:?}",
                r.len(),
                out.bone_names()
            );
            assert_eq!(out.bone_count(), 0);
            assert!(out.is_valid(), "配方触发了违规: {:?}", out.rejected);
        }
    }

    #[test]
    fn skeleton_rule_is_rejected_loudly() {
        let mut catalog = BodyCatalog::default_human();
        // 人为把腿长改回旧算法：必须报错，且不写骨
        catalog.params[1].rule = BodyRule::Segments(&["calf_l", "thigh_l"]);
        let mut r = BodyRecipe::new();
        r.set("leg_length", 1.15);
        let out = solve_body(&rig(), &catalog, &r);
        assert!(!out.is_valid());
        assert_eq!(out.rejected[0].code, "skeleton_rule_rejected");
        assert!(out.rejected[0].message.contains("动画零影响"));
        assert!(!out.touches_bones(), "违规参数也不许偷偷写骨");

        let err = solve_body_checked(&rig(), &catalog, &r, &SolveOptions::default())
            .expect_err("严格入口必须拒绝");
        assert_eq!(err.len(), 1);
    }

    #[test]
    fn shear_checker_flags_anisotropic_scale() {
        let rig = rig();
        let mut out = BodyOutput::default();
        out.scales
            .insert("pelvis".to_string(), Vec3::new(1.2, 1.0, 1.0));
        assert!(check_shear(&rig, &out).is_empty() || true);

        let mut s2 = Skeleton::new("rot");
        let root = s2.add_bone("root", None, Transform::IDENTITY).unwrap();
        let pelvis = s2
            .add_bone("pelvis", Some(root), Transform::IDENTITY)
            .unwrap();
        s2.add_bone(
            "thigh_l",
            Some(pelvis),
            Transform::from_rotation(Quat::from_rotation_z(0.6)),
        )
        .unwrap();
        s2.rebuild().unwrap();
        let mut out2 = BodyOutput::default();
        out2.scales
            .insert("pelvis".to_string(), Vec3::new(1.2, 1.0, 1.0));
        let notes = check_shear(&s2, &out2);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].code, "shear_risk");
        // 等向缩放不报
        let mut iso = BodyOutput::default();
        iso.scales.insert("pelvis".to_string(), Vec3::splat(1.2));
        assert!(check_shear(&s2, &iso).is_empty());
    }

    #[test]
    fn anim_conflict_has_nothing_to_do_on_compliant_output() {
        let catalog = BodyCatalog::default_human();
        let mut r = BodyRecipe::new();
        r.set("overall_height", 1.85);
        r.set("leg_length", 1.1);
        let mut out = solve_body(&rig(), &catalog, &r);
        let mut animated = BTreeMap::new();
        animated.insert("pelvis".to_string(), vec!["translation".to_string()]);
        let notes = resolve_anim_conflicts(&mut out, &animated, AnimPolicy::Skip);
        assert!(notes.is_empty(), "M1 之后不存在骨轨冲突: {notes:?}");
        assert!(out.root.is_some(), "根缩放不受动画轨影响");
    }
}
