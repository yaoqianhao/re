//! A 方案 N3：**rest 重建器**（骨长 / 骨旋转通道 → 新 rest 全局变换 + 重算 IBM）。
//!
//! 定位：A 方案只放开「骨长」这一个自由度，拓扑契约（91 joints、骨名、父子关系、顺序）全部固定。
//! 本模块是**纯几何层**，不碰 GLB、不碰导出编排，只回答一个问题：
//!
//! > 给定「当前 rest 局部姿态 + 目标骨长表 / 目标骨旋转表」，新的 rest 局部姿态、rest 全局姿态
//! > 和逆绑定矩阵（IBM）分别是什么？
//!
//! 三条边界（与 `docs/m2-topology-contract.md`、A 方案约束 C1/C2/C3/C5/C6 对齐）：
//!
//! 1. **只改段长与朝向**：段长 = 本骨 `rest_local.translation` 的模长（即「父关节 → 本关节」距离），
//!    改它不会改骨名、父子关系、关节数、顺序（C1）。
//! 2. **变化有界**：[`LENGTH_MIN_RATIO`] ~ [`LENGTH_MAX_RATIO`]（0.85 ~ 1.20），越界会被夹住并记账（C2）。
//! 3. **脚底接地**：[`RestRebuildOptions::ground_feet`] 打开时，对根节点做一次整体平移，使足链最低关节
//!    y 回到基线值；腿长拉长于是表现为「胯部升高」，而不是「人陷进地里」（C3）。
//!
//! 顶点重蒙皮与 `IBM` 写盘不在这里做（那属于 IO 层的 `nh_io::rest_bake`），但 `IBM` 的重算式
//! `IBM' = (B')⁻¹` 与本模块 [`RestRebuildOutput::inverse_bind`] 完全同源，供上层直接复用。

use std::collections::BTreeMap;

use glam::{Mat4, Quat, Vec3};
use nh_core::{Error, Result, Transform};

use crate::skeleton::Skeleton;

/// 段长下限比例：不得小于基线 `0.85×`（A 方案约束 C2，防权重区塌陷）。
pub const LENGTH_MIN_RATIO: f32 = 0.85;
/// 段长上限比例：不得大于基线 `1.20×`（A 方案约束 C2，防面部 ROI 被拉爆）。
pub const LENGTH_MAX_RATIO: f32 = 1.20;
/// 判定「没变」的阈值（米 / 无量纲）。
const EPS: f32 = 1e-9;

/// 目标段长表：骨名 → **本骨段长**（米，即「父关节 → 本关节」距离）。
///
/// 注意语义方向：`"calf_l": 0.468` 表示把**大腿段**（`thigh_l → calf_l`）拉长到 468 mm，
/// 因为该距离存在 `calf_l` 自己的 `rest_local.translation` 里。空表 = 恒等路径。
pub type BoneLengthTable = BTreeMap<String, f32>;

/// 目标骨旋转表：骨名 → 父空间增量旋转（右乘语义见 [`BoneRotationTable`] 说明）。
///
/// 语义：`R' = D · R`（父空间左乘），即绕父空间轴把骨轴转向新方向，子树整体跟随；
/// **不改本骨段长**，也不会动本骨关节位置。
pub type BoneRotationTable = BTreeMap<String, Quat>;

/// rest 通道的目标表（段长 + 骨旋转）。两者都空即「什么都不做」。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestTargets {
    pub lengths: BoneLengthTable,
    pub rotations: BoneRotationTable,
}

impl RestTargets {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.lengths.is_empty() && self.rotations.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lengths.len() + self.rotations.len()
    }

    pub fn set_length(&mut self, bone: &str, meters: f32) {
        self.lengths.insert(bone.to_string(), meters);
    }

    pub fn with_length(mut self, bone: &str, meters: f32) -> Self {
        self.set_length(bone, meters);
        self
    }

    pub fn set_rotation(&mut self, bone: &str, delta: Quat) {
        self.rotations.insert(bone.to_string(), delta);
    }

    pub fn with_rotation(mut self, bone: &str, delta: Quat) -> Self {
        self.set_rotation(bone, delta);
        self
    }
}

/// 重建选项。
#[derive(Clone, Debug)]
pub struct RestRebuildOptions {
    /// 脚底接地归零：对根节点整体平移，使足链最低关节 y 回到基线值（约束 C3）。
    pub ground_feet: bool,
    /// 参与接地判定的关节名。留空 = 按 [`auto_ground_bones`] 依骨名自动推断。
    pub ground_bones: Vec<String>,
}

impl Default for RestRebuildOptions {
    fn default() -> Self {
        Self {
            ground_feet: true,
            ground_bones: Vec::new(),
        }
    }
}

impl RestRebuildOptions {
    pub fn without_ground() -> Self {
        Self {
            ground_feet: false,
            ground_bones: Vec::new(),
        }
    }
}

/// 单个骨段的基线 / 目标段长，用于报告与验收（§9 基线表即由此产出）。
#[derive(Clone, Debug, PartialEq)]
pub struct BoneSegment {
    pub bone: String,
    pub parent: Option<String>,
    /// 基线段长（米）。
    pub baseline: f32,
    /// 重建后段长（米）。
    pub target: f32,
}

impl BoneSegment {
    /// 目标 / 基线比例，恒等路径为 `1.0`。
    pub fn ratio(&self) -> f32 {
        if self.baseline.abs() < 1e-6 {
            1.0
        } else {
            self.target / self.baseline
        }
    }
}

/// 一次被夹住的段长请求。
#[derive(Clone, Debug, PartialEq)]
pub struct LengthClamp {
    pub bone: String,
    /// 请求比例（目标段长 / 基线段长）。
    pub requested_ratio: f32,
    /// 实际生效比例（夹到 [`LENGTH_MIN_RATIO`] ~ [`LENGTH_MAX_RATIO`] 之后）。
    pub applied_ratio: f32,
}

/// 重建报告。恒等路径下所有 `Vec` 为空、`ground_shift_y == 0`。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RestRebuildReport {
    /// 实际被改了段长的骨（稳定序）。
    pub bones_rescaled: Vec<String>,
    /// 实际被改了朝向的骨（稳定序）。
    pub bones_rotated: Vec<String>,
    /// 目标表里出现、但骨架里没有的骨。
    pub bones_missing: Vec<String>,
    /// 目标表里出现、但基线段长为 0 / 非法值的骨（无法按比例伸缩）。
    pub bones_degenerate: Vec<String>,
    /// 被上下界夹住的段长请求。
    pub lengths_clamped: Vec<LengthClamp>,
    /// 逐骨段长账本（基线 / 目标），供报告与验收夹具直接引用。
    pub segments: Vec<BoneSegment>,
    /// 接地归零施加在根节点上的 y 平移（米，正 = 整体抬起）。
    pub ground_shift_y: f32,
    /// 重建前足链最低关节 y（米）。
    pub foot_y_before: Option<f32>,
    /// 重建后足链最低关节 y（米）。
    pub foot_y_after: Option<f32>,
    /// 参与接地判定的关节名。
    pub ground_bones: Vec<String>,
    /// 是否**逐值恒等**（无 rescale、无 rotate、无接地平移）。
    pub identity: bool,
    /// 人读说明（不参与断言）。
    pub notes: Vec<String>,
}

impl RestRebuildReport {
    pub fn is_identity(&self) -> bool {
        self.identity
    }

    /// 实际改动的骨数（rescals + rotations，去重）。
    pub fn changed_bones(&self) -> Vec<String> {
        let mut set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        set.extend(self.bones_rescaled.iter().cloned());
        set.extend(self.bones_rotated.iter().cloned());
        set.into_iter().collect()
    }
}

/// 重建输出：新 rest 局部姿态 + 新 rest 全局姿态。
#[derive(Clone, Debug)]
pub struct RestRebuildOutput {
    /// 新 rest 局部姿态（顺序与输入一致，可直接写回骨骼节点 TRS）。
    pub locals: Vec<Transform>,
    /// 新 rest 全局（组件空间）姿态。
    pub worlds: Vec<Transform>,
    pub report: RestRebuildReport,
}

impl RestRebuildOutput {
    /// 重算后的逆绑定矩阵 `IBM' = (B')⁻¹`，顺序与输入一致。
    pub fn inverse_bind(&self) -> Vec<Mat4> {
        self.worlds.iter().map(|w| w.inverse().to_mat4()).collect()
    }

    pub fn changed(&self) -> bool {
        !self.report.identity
    }
}

/// 按骨名推断「足链」关节（接地判定用）：按 `_` 切词后含 `foot` / `ball` / `toe` 即算。
///
/// `ik_*` 前缀的辅助骨一律排除（它们是 IK 解算用的虚拟骨，不参与网格蒙皮）。
/// 例：`foot_l`、`ball_l`、`toe_01_l` 入选；`ik_foot_root`、`face_*` 排除。
pub fn auto_ground_bones(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| {
            let lower = n.to_ascii_lowercase();
            if lower.starts_with("ik_") {
                return false;
            }
            lower
                .split('_')
                .any(|t| t == "foot" || t == "ball" || t == "toe" || t == "toes")
        })
        .cloned()
        .collect()
}

/// 由「局部姿态 + 父指针」求全局姿态。
///
/// 不同于 [`Skeleton::rebuild`] 要求「父先子后」的单一顺序，这里允许任意顺序（GLB 节点数组
/// 不保证拓扑序），并显式检测父子链成环。
pub fn compose_worlds(locals: &[Transform], parents: &[Option<usize>]) -> Result<Vec<Transform>> {
    let n = locals.len();
    if parents.len() != n {
        return Err(Error::Skeleton(format!(
            "rest_rebuild: locals 与 parents 长度不一致 ({n} vs {})",
            parents.len()
        )));
    }
    let mut world = vec![Transform::IDENTITY; n];
    let mut done = vec![false; n];
    for start in 0..n {
        if done[start] {
            continue;
        }
        let mut chain: Vec<usize> = Vec::new();
        let mut cur = Some(start);
        while let Some(c) = cur {
            if c >= n {
                return Err(Error::Skeleton(format!(
                    "rest_rebuild: 父指针越界 ({c} >= {n})"
                )));
            }
            if done[c] {
                break;
            }
            chain.push(c);
            if chain.len() > n {
                return Err(Error::Skeleton(
                    "rest_rebuild: 父子链成环（rest 拓扑非法）".to_string(),
                ));
            }
            cur = parents[c];
        }
        for &i in chain.iter().rev() {
            world[i] = match parents[i] {
                Some(p) => world[p].composed(&locals[i]),
                None => locals[i],
            };
            done[i] = true;
        }
    }
    Ok(world)
}

/// 逐骨段长账本（基线 / 目标）。纯只读，供报告与验收引用。
pub fn rest_segments(
    names: &[String],
    parents: &[Option<usize>],
    locals: &[Transform],
) -> Vec<BoneSegment> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| BoneSegment {
            bone: name.clone(),
            parent: parents
                .get(i)
                .copied()
                .flatten()
                .and_then(|p| names.get(p).cloned()),
            baseline: locals.get(i).map(|l| l.translation.length()).unwrap_or(0.0),
            target: locals.get(i).map(|l| l.translation.length()).unwrap_or(0.0),
        })
        .collect()
}

/// **N3 主入口**：按目标表重建 rest。
///
/// - `names` / `parents` / `locals`：当前 rest 姿态（顺序即骨骼索引顺序，必须父先于子或任意序，
///   内部按需拓扑补齐）。
/// - `targets`：目标段长 / 目标骨旋转；**空表 = 恒等路径**，输出逐值与输入相等。
/// - `opts`：接地归零开关。
pub fn rebuild_rest(
    names: &[String],
    parents: &[Option<usize>],
    locals: &[Transform],
    targets: &RestTargets,
    opts: &RestRebuildOptions,
) -> Result<RestRebuildOutput> {
    let n = names.len();
    if parents.len() != n || locals.len() != n {
        return Err(Error::Skeleton(format!(
            "rest_rebuild: names/parents/locals 长度不一致 ({n}/{}/{})",
            parents.len(),
            locals.len()
        )));
    }

    let lookup: BTreeMap<&str, usize> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i))
        .collect();

    let mut report = RestRebuildReport::default();
    let mut out_locals = locals.to_vec();
    let baseline_worlds = compose_worlds(locals, parents)?;

    // ---- 段长通道 ----
    for (bone, want) in &targets.lengths {
        let Some(&idx) = lookup.get(bone.as_str()) else {
            report.bones_missing.push(bone.clone());
            continue;
        };
        let base = locals[idx].translation.length();
        if !want.is_finite() || *want <= 0.0 || base < 1e-6 {
            report.bones_degenerate.push(bone.clone());
            continue;
        }
        let requested_ratio = want / base;
        let applied = requested_ratio.clamp(LENGTH_MIN_RATIO, LENGTH_MAX_RATIO);
        if (applied - requested_ratio).abs() > EPS {
            report.lengths_clamped.push(LengthClamp {
                bone: bone.clone(),
                requested_ratio,
                applied_ratio: applied,
            });
        }
        if (applied - 1.0).abs() <= EPS {
            // 与基线一致：一个字节都不写，保证恒等路径可逐值断言。
            continue;
        }
        out_locals[idx].translation = locals[idx].translation * applied;
        report.bones_rescaled.push(bone.clone());
    }

    // ---- 骨旋转通道（父空间左乘：R' = D·R，只改朝向，不改段长）----
    for (bone, delta) in &targets.rotations {
        let Some(&idx) = lookup.get(bone.as_str()) else {
            report.bones_missing.push(bone.clone());
            continue;
        };
        if !delta.is_finite() || delta.length() < 1e-6 {
            report.bones_degenerate.push(bone.clone());
            continue;
        }
        let d = delta.normalize();
        if (d.w.abs() - 1.0).abs() <= EPS {
            // 单位四元数 = 没转
            continue;
        }
        out_locals[idx].rotation = (d * locals[idx].rotation).normalize();
        report.bones_rotated.push(bone.clone());
    }

    report.bones_rescaled.sort();
    report.bones_rotated.sort();
    report.bones_missing.sort();
    report.bones_missing.dedup();
    report.bones_degenerate.sort();
    report.bones_degenerate.dedup();

    let mut worlds = compose_worlds(&out_locals, parents)?;

    // ---- 脚底接地（C3）----
    // 账本无论是否启用接地都记（验收夹具要能对比「有接地 / 无接地」两条路径），
    // 只有开关打开时才真的平移根节点。
    let ground: Vec<usize> = if opts.ground_bones.is_empty() {
        auto_ground_bones(names)
            .iter()
            .filter_map(|b| lookup.get(b.as_str()).copied())
            .collect()
    } else {
        opts.ground_bones
            .iter()
            .filter_map(|b| lookup.get(b.as_str()).copied())
            .collect()
    };
    report.ground_bones = ground.iter().map(|&i| names[i].clone()).collect();
    if ground.is_empty() {
        report
            .notes
            .push("接地判定：骨名里没有 foot/ball/toe 关节，跳过（不影响段长结果）".to_string());
    } else {
        let before = ground
            .iter()
            .map(|&i| baseline_worlds[i].translation.y)
            .fold(f32::INFINITY, f32::min);
        let after = ground
            .iter()
            .map(|&i| worlds[i].translation.y)
            .fold(f32::INFINITY, f32::min);
        report.foot_y_before = Some(before);
        report.foot_y_after = Some(after);
        let shift = before - after;
        if opts.ground_feet && shift.abs() > EPS {
            // 只平移根节点（无父骨骼的节点）：根局部即世界，+Y 即世界 +Y。
            for i in 0..n {
                if parents[i].is_none() {
                    out_locals[i].translation.y += shift;
                }
            }
            worlds = compose_worlds(&out_locals, parents)?;
            report.ground_shift_y = shift;
            report.foot_y_after = Some(after + shift);
        }
    }

    // ---- 账本 ----
    report.segments = names
        .iter()
        .enumerate()
        .map(|(i, name)| BoneSegment {
            bone: name.clone(),
            parent: parents
                .get(i)
                .copied()
                .flatten()
                .and_then(|p| names.get(p).cloned()),
            baseline: locals[i].translation.length(),
            target: out_locals[i].translation.length(),
        })
        .collect();

    report.identity = report.bones_rescaled.is_empty()
        && report.bones_rotated.is_empty()
        && report.ground_shift_y == 0.0
        && report.bones_missing.is_empty()
        && report.bones_degenerate.is_empty();

    Ok(RestRebuildOutput {
        locals: out_locals,
        worlds,
        report,
    })
}

/// `Skeleton` 便利入口：按目标表重建 rest 并返回**新的**骨架（原骨架不变）。
///
/// 骨名、父子关系、顺序、数量全部沿用原骨架（C1），只替换 `rest_local` 并刷新
/// `rest_global` / `inv_bind` 缓存。
pub fn rebuild_skeleton_rest(
    skeleton: &Skeleton,
    targets: &RestTargets,
    opts: &RestRebuildOptions,
) -> Result<(Skeleton, RestRebuildReport)> {
    let names: Vec<String> = skeleton.bones().iter().map(|b| b.name.clone()).collect();
    let parents: Vec<Option<usize>> = skeleton
        .bones()
        .iter()
        .map(|b| b.parent.map(|p| p as usize))
        .collect();
    let locals: Vec<Transform> = skeleton.bones().iter().map(|b| b.rest_local).collect();

    let out = rebuild_rest(&names, &parents, &locals, targets, opts)?;
    let mut next = skeleton.clone();
    next.replace_rest_locals(&out.locals)?;
    Ok((next, out.report))
}

/// 取某骨段基线长度（米）。骨不存在返回 `None`。
pub fn bone_segment_length(skeleton: &Skeleton, bone: &str) -> Option<f32> {
    skeleton
        .find(bone)
        .map(|i| skeleton.bones()[i as usize].rest_local.translation.length())
}

/// 取某骨基线朝向（单位四元数）。
pub fn bone_rest_rotation(skeleton: &Skeleton, bone: &str) -> Option<Quat> {
    skeleton
        .find(bone)
        .map(|i| skeleton.bones()[i as usize].rest_local.rotation)
}

/// 取某骨 rest 全局位置（米，组件空间）。
pub fn bone_rest_global(skeleton: &Skeleton, bone: &str) -> Option<Vec3> {
    skeleton
        .find(bone)
        .map(|i| skeleton.rest_global()[i as usize].translation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mannequin::mannequin_91;

    fn flen(sk: &Skeleton, bone: &str) -> f32 {
        bone_segment_length(sk, bone).expect("骨存在")
    }

    fn rig(sk: &Skeleton) -> (Vec<String>, Vec<Option<usize>>, Vec<Transform>) {
        (
            sk.bones().iter().map(|b| b.name.clone()).collect(),
            sk.bones()
                .iter()
                .map(|b| b.parent.map(|p| p as usize))
                .collect(),
            sk.bones().iter().map(|b| b.rest_local).collect(),
        )
    }

    #[test]
    fn empty_targets_is_bitwise_identity() {
        let sk = mannequin_91();
        let (names, parents, locals) = rig(&sk);
        let out = rebuild_rest(
            &names,
            &parents,
            &locals,
            &RestTargets::new(),
            &RestRebuildOptions::default(),
        )
        .expect("重建成功");
        assert!(out.report.is_identity(), "空目标表必须是恒等路径");
        assert_eq!(out.locals.len(), locals.len());
        for (a, b) in out.locals.iter().zip(locals.iter()) {
            assert_eq!(a.translation, b.translation, "恒等路径段长必须逐值相等");
            assert_eq!(a.rotation, b.rotation, "恒等路径朝向必须逐值相等");
            assert_eq!(a.scale, b.scale);
        }
        assert_eq!(out.report.ground_shift_y, 0.0);
        assert_eq!(out.inverse_bind().len(), locals.len());
    }

    #[test]
    fn identity_keeps_world_and_ibm_self_consistent() {
        let sk = mannequin_91();
        let (names, parents, locals) = rig(&sk);
        let out = rebuild_rest(
            &names,
            &parents,
            &locals,
            &RestTargets::new(),
            &RestRebuildOptions::without_ground(),
        )
        .expect("重建成功");
        for (w, g) in out.worlds.iter().zip(sk.rest_global().iter()) {
            for k in 0..3 {
                assert!(
                    (w.translation[k] - g.translation[k]).abs() < 1e-6,
                    "恒等路径 rest 全局位置必须与基座一致"
                );
            }
        }
        for (m, want) in out.inverse_bind().iter().zip(sk.inverse_bind().iter()) {
            for k in 0..16 {
                assert!((m.to_cols_array()[k] - want.to_cols_array()[k]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn length_target_scales_only_named_segment() {
        let sk = mannequin_91();
        let (names, parents, locals) = rig(&sk);
        let base_calf = flen(&sk, "calf_l");
        let base_thigh = flen(&sk, "thigh_l");
        let targets = RestTargets::new().with_length("calf_l", base_calf * 1.15);
        let out = rebuild_rest(
            &names,
            &parents,
            &locals,
            &targets,
            &RestRebuildOptions::without_ground(),
        )
        .expect("重建成功");

        assert!(out.report.bones_rescaled.contains(&"calf_l".to_string()));
        let idx = sk.find("calf_l").unwrap() as usize;
        assert!(
            (out.locals[idx].translation.length() - base_calf * 1.15).abs() < 1e-6,
            "目标段长必须精确落表"
        );
        // 其它骨段一个都不许动（C1：只改被点名的段）
        let thigh_idx = sk.find("thigh_l").unwrap() as usize;
        assert_eq!(
            out.locals[thigh_idx].translation,
            locals[thigh_idx].translation
        );
        assert!((out.locals[thigh_idx].translation.length() - base_thigh).abs() < 1e-6);
        // 子链跟随（膝→踝段长不变，但踝的世界位置被推远）
        let foot_idx = sk.find("foot_l").unwrap() as usize;
        assert!(
            out.worlds[foot_idx].translation.y < sk.rest_global()[foot_idx].translation.y - 1e-4,
            "大腿拉长后，不做接地归零时踝关节必然下移"
        );
        // IBM 自洽：B' · IBM' = I
        let ibm = out.inverse_bind();
        let mut err: f32 = 0.0;
        for (world, m) in out.worlds.iter().zip(ibm.iter()) {
            let prod = world.to_mat4() * *m;
            for c in 0..4 {
                for r in 0..4 {
                    let want = if c == r { 1.0 } else { 0.0 };
                    err = err.max((prod.col(c)[r] - want).abs());
                }
            }
        }
        assert!(err < 1e-4, "B'·IBM' 必须逼近单位阵，实测 {err}");
    }

    #[test]
    fn length_is_clamped_into_c2_window() {
        let sk = mannequin_91();
        let (names, parents, locals) = rig(&sk);
        let base = flen(&sk, "foot_l");
        let targets = RestTargets::new().with_length("foot_l", base * 3.0);
        let out = rebuild_rest(
            &names,
            &parents,
            &locals,
            &targets,
            &RestRebuildOptions::without_ground(),
        )
        .expect("重建成功");
        assert_eq!(out.report.lengths_clamped.len(), 1, "超界请求必须被记账");
        let clamp = &out.report.lengths_clamped[0];
        assert!((clamp.applied_ratio - LENGTH_MAX_RATIO).abs() < 1e-6);
        let idx = sk.find("foot_l").unwrap() as usize;
        assert!(
            (out.locals[idx].translation.length() - base * LENGTH_MAX_RATIO).abs() < 1e-6,
            "实际段长必须等于夹住后的上限，而不是请求值"
        );
    }

    #[test]
    fn ground_feet_lifts_root_and_keeps_lowest_joint() {
        let sk = mannequin_91();
        let base_calf = flen(&sk, "calf_l");
        let targets = RestTargets::new().with_length("calf_l", base_calf * 1.15);
        let (_, no_ground) =
            rebuild_skeleton_rest(&sk, &targets, &RestRebuildOptions::without_ground())
                .expect("重建成功");
        let (_, grounded) =
            rebuild_skeleton_rest(&sk, &targets, &RestRebuildOptions::default()).expect("重建成功");

        let before = no_ground.foot_y_before.expect("有足链关节");
        let after = grounded.foot_y_after.expect("有足链关节");
        assert!(
            (before - after).abs() < 1e-6,
            "接地归零后足链最低关节必须回到基线 y：{before} vs {after}"
        );
        assert!(grounded.ground_shift_y > 0.0, "腿长拉长后根节点必须被抬起");
        assert!(!grounded.ground_bones.is_empty());
    }

    #[test]
    fn missing_and_degenerate_bones_are_reported_not_silent() {
        let sk = mannequin_91();
        let (names, parents, locals) = rig(&sk);
        let targets = RestTargets::new()
            .with_length("no_such_bone", 0.1)
            .with_length("pelvis", 0.0);
        let out = rebuild_rest(
            &names,
            &parents,
            &locals,
            &targets,
            &RestRebuildOptions::default(),
        )
        .expect("重建成功");
        assert_eq!(out.report.bones_missing, vec!["no_such_bone".to_string()]);
        assert!(out.report.bones_degenerate.contains(&"pelvis".to_string()));
        assert!(!out.report.is_identity(), "有未命中的目标表不算恒等");
        // 骨架数值本身没动
        for (a, b) in out.locals.iter().zip(locals.iter()) {
            assert_eq!(a.translation, b.translation);
        }
    }

    #[test]
    fn rotation_channel_turns_axis_without_changing_segment_length() {
        let sk = mannequin_91();
        let (names, parents, locals) = rig(&sk);
        let base = flen(&sk, "upperarm_l");
        let idx = sk.find("upperarm_l").unwrap() as usize;
        let before_dir = sk.rest_global()[idx].translation;
        let delta = Quat::from_rotation_z(0.2);
        let targets = RestTargets::new().with_rotation("upperarm_l", delta);
        let out = rebuild_rest(
            &names,
            &parents,
            &locals,
            &targets,
            &RestRebuildOptions::without_ground(),
        )
        .expect("重建成功");
        assert_eq!(out.report.bones_rotated, vec!["upperarm_l".to_string()]);
        assert!(
            (out.locals[idx].translation.length() - base).abs() < 1e-6,
            "旋转通道不得改变段长"
        );
        // 关节自身位置不变（转角只影响子树朝向）
        assert!((out.worlds[idx].translation - before_dir).length() < 1e-6);
        // 子骨朝向被带动
        let child = sk.find("lowerarm_l").unwrap() as usize;
        let rot_before = sk.rest_global()[child].rotation;
        let rot_after = out.worlds[child].rotation;
        assert!(
            (rot_before.angle_between(rot_after)).abs() > 0.05,
            "旋转通道必须把子树转向"
        );
    }

    #[test]
    fn compose_worlds_survives_out_of_order_parents() {
        // 故意把父排在子后面：GLB 节点数组不保证拓扑序
        let locals = vec![
            Transform {
                translation: Vec3::new(0.0, 2.0, 0.0),
                ..Transform::IDENTITY
            },
            Transform {
                translation: Vec3::new(0.0, 1.0, 0.0),
                ..Transform::IDENTITY
            },
        ];
        let parents = vec![Some(1), None];
        let worlds = compose_worlds(&locals, &parents).expect("允许任意顺序");
        assert!((worlds[0].translation.y - 3.0).abs() < 1e-6);
        assert!((worlds[1].translation.y - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cycle_is_rejected() {
        let locals = vec![Transform::IDENTITY; 2];
        let parents = vec![Some(1), Some(0)];
        let err = compose_worlds(&locals, &parents).expect_err("成环必须报错");
        assert!(format!("{err}").contains("成环"), "错误信息需可读：{err}");
    }

    #[test]
    fn auto_ground_bones_picks_only_feet() {
        let names: Vec<String> = vec![
            "root".into(),
            "foot_l".into(),
            "ball_l".into(),
            "toe_01_l".into(),
            "face_nose".into(),
            "calf_l".into(),
        ];
        let got = auto_ground_bones(&names);
        assert_eq!(
            got,
            vec![
                "foot_l".to_string(),
                "ball_l".to_string(),
                "toe_01_l".to_string()
            ]
        );
    }
}
