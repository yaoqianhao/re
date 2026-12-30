//! 旧动画 retarget：把「旧 rest 被烘进轨道数值」的采样值换算到当前 rest 基准。
//!
//! # 为什么需要
//!
//! `nh-anim/src/sequence.rs` 的采样语义是**整体替换**：轨道值直接覆盖 `rest`，
//! `rest` 只作未被驱动通道的兜底。出厂资产 `default_male_mote3_facefix.glb` 的
//! `Bow_Attack_Seq_0` 里，13 根长度骨全部带 translation 轨、`root` 也带一条，
//! 且常量轨的数值与 node.rest.translation 逐值相同 —— 说明旧 rest 已被烘进轨道。
//! A 方案允许骨长随体型伸缩后，rest 一变，被驱动骨就会回落到旧 rest 语义，
//! 腿段偏差可达 ±63.9 mm，与现有 0.5 mm / 2e-4 门禁差两个数量级。
//!
//! # 三条边界
//!
//! 1. **不接线**：`nh-cli/src/emit.rs` 不调用本模块（接线属提交 C2）。
//! 2. **不写 rest**：只改 `animations[].samplers[].output` 指向的 accessor 数值与指针；
//!    不调用 [`crate::face_bake::bake_rest_offsets`] / `bake_rest_replacements` /
//!    `finish_bake`，不重算 `IBM`、不重蒙皮、不改 `nodes` / `skins`。
//! 3. **恒等零触碰**：[`rest_delta`] 恒等时直接返回原文件，`animations` 段一个字节都不碰。
//!
//! # 复用（禁止第二份实现）
//!
//! | 需要的能力 | 复用来源 |
//! | --- | --- |
//! | 骨名映射（node → bone） | [`crate::rest_bake::skeleton_from_glb`] |
//! | 读 accessor（f32 统一解码） | [`crate::glb::GlbFile::accessor_f32`]、`glb_write::read_vec3_accessor` |
//! | 写新 accessor | `glb_write::push_vec3_accessor`、`push_scalar_accessor`（VEC4 由后者转类型） |
//! | 长度 / 旋转通道表 | `nh_body::landing::LENGTH_CHANNELS`、`ROTATION_CHANNELS`（只读引用，不重算） |
//! | COW 范式 | `glb_write.rs` 的 weights 通道注入段（新写 accessor，只改 sampler.output 指针） |
//!
//! # 换算规则（与 rest 重建语义同源）
//!
//! 设旧 rest 局部平移 `t_old`、新 rest 局部平移 `t_new`、`r = |t_new| / |t_old|`、
//! `D = q_new · q_old⁻¹`：
//!
//! - **T-len**（骨长通道的 translation 轨）：`t'(f) = t(f) + (r − 1)·t_old`，
//!   `CUBICSPLINE` 的 in/out tangent 同步 `×r`。
//! - **T-root**（无父骨的接地平移）：`t'(f) = t(f) + Δt_root`，只取 Y 分量。
//! - **R-rot**（旋转轨）：`q'(f) = normalize(D · q(f))`。
//! - `scale` / `weights` 通道**永不改写**（rest 重建不改缩放；morph 由既有注入段负责）。

use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};
use nh_body::landing::{LENGTH_CHANNELS, ROTATION_CHANNELS};
use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::glb::GlbFile;
use crate::glb_write::{push_scalar_accessor, push_vec3_accessor, read_vec3_accessor};
use crate::rest_bake::skeleton_from_glb;

/// retarget 报告在契约段里的 schema 标识。
pub const ANIM_RETARGET_SCHEMA: &str = "nh-anim-retarget/1";

/// 默认浮点判等阈值（与 `dev/anim_inherit_check.py` 的 `VALUE_TOL` 同口径）。
pub const DEFAULT_EPS: f32 = 1e-6;

/// UNSAFE ①：旧动画里有轨道的骨在当前产物里找不到同名骨（或反之）。
pub const UNSAFE_BONE_MAPPING: &str = "bone_mapping_broken";
/// UNSAFE ②：长度表（`LENGTH_CHANNELS`）之外的骨出现 δ≠I 的平移。
pub const UNSAFE_LENGTH_OFF_TABLE: &str = "length_bone_off_table";
/// UNSAFE ③：无父骨的 rest 平移含非 Y 分量（无法用常量 Y 平移补回）。
pub const UNSAFE_ROOT_NON_Y: &str = "root_shift_non_y";
/// UNSAFE ④：`CUBICSPLINE` 的旋转轨且 `D≠I`（切线左乘非线性，无法精确换算）。
pub const UNSAFE_CUBICSPLINE_ROTATION: &str = "cubicspline_rotation_delta";

/// 漂移策略。
///
/// - [`DriftPolicy::Reject`]（默认）：命中任意 UNSAFE 即 `Err`，**不产出半成品**；
/// - [`DriftPolicy::Allow`]：记账进 [`AnimRetargetReport::channels_unsafe`] 后继续。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriftPolicy {
    /// 拒绝出包（硬告警口径）。
    Reject,
    /// 允许带病出包，UNSAFE 明细进报告。
    Allow,
}

/// retarget 选项。
#[derive(Clone, Copy, Debug)]
pub struct RetargetOptions {
    /// 漂移策略，默认 [`DriftPolicy::Reject`]。
    pub policy: DriftPolicy,
    /// 浮点判等阈值，默认 [`DEFAULT_EPS`]。
    pub eps: f32,
}

impl Default for RetargetOptions {
    fn default() -> Self {
        Self {
            policy: DriftPolicy::Reject,
            eps: DEFAULT_EPS,
        }
    }
}

/// 单骨 rest 差。
///
/// - `ratio`：长度比 `|t_new| / |t_old|`；`|t_old|` 为 0 时按 1 处理（根部常见）；
/// - `d_rot`：父空间左乘旋转差 `q_new · q_old⁻¹`；
/// - `d_trans`：平移差 `t_new − t_old`（换算只对无父骨使用 Y 分量）。
#[derive(Clone, Copy, Debug)]
pub struct BoneRestDelta {
    /// 长度比 `|t_new| / |t_old|`。
    pub ratio: f32,
    /// 父空间左乘旋转差。
    pub d_rot: Quat,
    /// 平移差 `t_new − t_old`。
    pub d_trans: Vec3,
}

/// 逐骨 rest 差表：源件（旧 rest）与当前产物（新 rest）的比较结果。
///
/// 只装「两侧都存在」的骨；骨名映射断裂的骨记录在 `broken` 里，由
/// [`Self::is_broken`] 查询后判 UNSAFE。
#[derive(Clone, Debug)]
pub struct RestDeltaTable {
    deltas: BTreeMap<String, BoneRestDelta>,
    old_translation: BTreeMap<String, Vec3>,
    broken: BTreeSet<String>,
    root: Option<String>,
    root_shift_y: f32,
    identity: bool,
}

impl RestDeltaTable {
    /// 是否逐值恒等（`animations` 段可以整体短路、零接触）。
    ///
    /// 判定口径：无任何骨出现 `|ratio−1| > eps` / `|Δt| > eps` / 旋转角 > eps，
    /// 且不存在骨名映射断裂。
    pub fn is_identity(&self) -> bool {
        self.identity
    }

    /// 取单骨 rest 差；骨名只在一侧存在时返回 `None`（另见 [`Self::is_broken`]）。
    pub fn get(&self, bone: &str) -> Option<&BoneRestDelta> {
        self.deltas.get(bone)
    }

    /// 无父骨的 Y 向接地平移（T-root 的偏移量）。
    pub fn root_shift_y(&self) -> f32 {
        self.root_shift_y
    }

    /// 无父骨（root）的骨名，供 T-root 分派。
    pub fn root_bone(&self) -> Option<&str> {
        self.root.as_deref()
    }

    /// 该骨名是否只存在于源件或产物的其中一侧（骨名映射断裂）。
    pub fn is_broken(&self, bone: &str) -> bool {
        self.broken.contains(bone)
    }

    /// 旧 rest 的局部平移（T-len 公式里的 `t_old`）。
    pub fn old_rest_translation(&self, bone: &str) -> Option<Vec3> {
        self.old_translation.get(bone).copied()
    }
}

/// 无法精确换算的通道。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsafeChannel {
    /// 骨名（节点取不到名字时记 `#<node 下标>`）。
    pub node: String,
    /// `"translation"` / `"rotation"`。
    pub path: &'static str,
    /// 见 [`UNSAFE_BONE_MAPPING`] 等常量。
    pub reason: &'static str,
}

/// retarget 报告（契约段 `extras.neohuman.anim_retarget` 的数值来源）。
#[derive(Clone, Debug)]
pub struct AnimRetargetReport {
    /// schema 标识。
    pub schema: &'static str,
    /// `animations` 条数。
    pub animations: usize,
    /// 通道总数。
    pub channels_total: usize,
    /// 被改写通道，稳定序 `"bone:path"`。
    pub channels_rewritten: Vec<String>,
    /// 未触碰通道数（含 `scale` / `weights` / 规则判「不动」）。
    pub channels_untouched: usize,
    /// 无法精确换算的通道明细。
    pub channels_unsafe: Vec<UnsafeChannel>,
    /// 新写出的 accessor 下标。
    pub accessors_rewritten: Vec<usize>,
    /// 被改写的采样点总数（逐通道帧数累加）。
    pub samples_rewritten: usize,
    /// 根部接地平移量（Y，米）。
    pub root_shift_y: f32,
    /// 是否走了恒等短路（`true` 时 `animations` 段零接触）。
    pub identity_short_circuit: bool,
}

/// 骨长通道表（只读引用 `nh_body::landing::LENGTH_CHANNELS`，不在此重算骨长表）。
pub fn length_channel_bones() -> BTreeSet<&'static str> {
    LENGTH_CHANNELS
        .iter()
        .flat_map(|(_, bones)| bones.iter().copied())
        .collect()
}

/// 骨旋转通道表（只读引用 `nh_body::landing::ROTATION_CHANNELS`）。
///
/// 该表是「声明过会被 rest 重建旋转的骨」：`shoulder_slope` → `clavicle_l/r`。
/// 换算公式 R-rot 本身对任意骨成立（`q' = normalize(D·q)` 与通道表无关），
/// 故表外骨出现 `D≠I` **不构成** UNSAFE（不擅自扩充 §2.2 的四类）；
/// 本函数只作口径核对与上层交叉校验使用。
pub fn rotation_channel_bones() -> BTreeSet<&'static str> {
    ROTATION_CHANNELS
        .iter()
        .flat_map(|(_, bones)| bones.iter().map(|(bone, _)| *bone))
        .collect()
}

/// 只读比较：源件（旧 rest、旧动画的采样基准）vs 当前产物（新 rest）。
///
/// 纯读，不修改入参；不做任何 `animations` 侧写入。
pub fn rest_delta(before: &GlbFile, after: &GlbFile, eps: f32) -> Result<RestDeltaTable> {
    let eps = eps.max(0.0);
    let (old_sk, _) = skeleton_from_glb(before)?;
    let (new_sk, _) = skeleton_from_glb(after)?;

    let old_names: BTreeSet<&str> = old_sk.bones().iter().map(|b| b.name.as_str()).collect();
    let new_names: BTreeSet<&str> = new_sk.bones().iter().map(|b| b.name.as_str()).collect();
    // 断裂只算**单向差** `old − new`：源件动画驱动的骨在产物里消失了，才无 rest 可比。
    //
    // 反向差（`new − old`：产物新增骨）不是断裂 —— 换装软链骨（`*_soft_0N`）由 springbone
    // 在产物侧新建，它们的通道也是产物自己写的，本就没有「旧 rest 基准」需要换算，
    // 一律判「不动」。早先用对称差把这类骨误判成 UNSAFE，会让所有带软链的配方在
    // `--strict` 下被闸门整片拒掉（换装回归 3 条全红），故此处按单向差收敛。
    let broken: BTreeSet<String> = old_names
        .difference(&new_names)
        .map(|name| (*name).to_string())
        .collect();

    let mut deltas: BTreeMap<String, BoneRestDelta> = BTreeMap::new();
    let mut old_translation: BTreeMap<String, Vec3> = BTreeMap::new();
    let mut identity = broken.is_empty();
    let mut root: Option<String> = None;
    let mut root_shift_y = 0.0f32;

    for nb in new_sk.bones() {
        let Some(ob) = old_sk.bone_by_name(&nb.name) else {
            continue;
        };
        let t_old = ob.rest_local.translation;
        let t_new = nb.rest_local.translation;
        // |t_old| 为 0 的骨（根部常见）没有「长度」可言，比例按 1 处理，
        // 否则 0/0 会把一条纯 Y 接地平移误判成长度变化。
        let old_len = t_old.length();
        let ratio = if old_len <= eps {
            1.0
        } else {
            t_new.length() / old_len
        };
        let d_rot = (nb.rest_local.rotation * ob.rest_local.rotation.inverse()).normalize();
        let d_trans = t_new - t_old;
        let is_root = nb.parent.is_none();
        if is_root {
            root = Some(nb.name.clone());
            root_shift_y = d_trans.y;
        }
        if (ratio - 1.0).abs() > eps || d_trans.length() > eps || quat_delta_angle(d_rot) > eps {
            identity = false;
        }
        old_translation.insert(nb.name.clone(), t_old);
        deltas.insert(
            nb.name.clone(),
            BoneRestDelta {
                ratio,
                d_rot,
                d_trans,
            },
        );
    }

    Ok(RestDeltaTable {
        deltas,
        old_translation,
        broken,
        root,
        root_shift_y,
        identity,
    })
}

/// 唯一写入口：按 rest delta 换算旧动画轨道。
///
/// - 恒等短路：`rest_delta` 恒等时返回**原文件副本**，`animations` 段零接触；
/// - `policy = Reject` 且命中 UNSAFE 时返回 `Err`，**不产出半成品**；
/// - `policy = Allow` 时明细进 [`AnimRetargetReport::channels_unsafe`]，换算照做。
///
/// `before` 是源件（emit 已载入的那份），`after` 是当前产物；该组合天然覆盖
/// body rest / face rest 平移 / 换装骨位移的**全部** rest 变更，无需逐个上游传 delta。
pub fn retarget_animations(
    before: &GlbFile,
    after: &GlbFile,
    opts: &RetargetOptions,
) -> Result<(GlbFile, AnimRetargetReport)> {
    let eps = opts.eps.max(0.0);
    let delta = rest_delta(before, after, eps)?;

    let anim_count = after.json["animations"]
        .as_array()
        .map_or(0, |animations| animations.len());
    let mut channels_total = 0usize;
    for ai in 0..anim_count {
        channels_total += after.json["animations"][ai]["channels"]
            .as_array()
            .map_or(0, |channels| channels.len());
    }

    let mut report = AnimRetargetReport {
        schema: ANIM_RETARGET_SCHEMA,
        animations: anim_count,
        channels_total,
        channels_rewritten: Vec::new(),
        channels_untouched: 0,
        channels_unsafe: Vec::new(),
        accessors_rewritten: Vec::new(),
        samples_rewritten: 0,
        root_shift_y: delta.root_shift_y(),
        identity_short_circuit: delta.is_identity(),
    };

    // ---- 恒等短路：默认配方走这里，一个字节都不碰（SHA 基线不变的前提）
    if delta.is_identity() {
        report.channels_untouched = channels_total;
        return Ok((after.clone(), report));
    }

    let length_bones = length_channel_bones();
    let mut out = after.clone();
    // 同一 (animation, sampler) 只改一次：多个通道共享 output accessor 时不重复换算，
    // 否则第二次会读到刚写好的新值、把规则叠加两遍。
    let mut done: BTreeSet<(usize, usize)> = BTreeSet::new();

    for ai in 0..anim_count {
        // 结构读入后立刻脱离 `out` 的借用，后面要写 `out.json` / `out.bin`。
        let channels = out.json["animations"][ai]["channels"].clone();
        let channels = channels.as_array().map(Vec::as_slice).unwrap_or(&[]);

        for ch in channels {
            let path = ch["target"]["path"].as_str().unwrap_or("");
            // scale / weights 永不改写：rest 重建不改缩放，morph 由既有注入段负责。
            if path != "translation" && path != "rotation" {
                report.channels_untouched += 1;
                continue;
            }
            let path_static: &'static str = if path == "translation" {
                "translation"
            } else {
                "rotation"
            };
            let Some(ni) = ch["target"]["node"].as_u64().map(|v| v as usize) else {
                report.channels_untouched += 1;
                continue;
            };
            let Some(si) = ch["sampler"].as_u64().map(|v| v as usize) else {
                report.channels_untouched += 1;
                continue;
            };
            let node_name = out.json["nodes"]
                .get(ni)
                .and_then(|n| n["name"].as_str())
                .unwrap_or("")
                .to_string();

            // ---- 骨名映射：断裂即 UNSAFE，非骨架节点（无 rest 参与）判不动
            let Some(d) = delta.get(&node_name) else {
                let reason = if node_name.is_empty() || delta.is_broken(&node_name) {
                    Some(UNSAFE_BONE_MAPPING)
                } else {
                    None
                };
                match reason {
                    Some(reason) => report.channels_unsafe.push(UnsafeChannel {
                        node: if node_name.is_empty() {
                            format!("#{ni}")
                        } else {
                            node_name
                        },
                        path: path_static,
                        reason,
                    }),
                    None => report.channels_untouched += 1,
                }
                continue;
            };

            if path == "translation" {
                let is_root = delta.root_bone() == Some(node_name.as_str());
                let rule = translation_rule(d, is_root, &node_name, &length_bones, eps);
                let (shift_y, ratio) = match rule {
                    TRule::Leave => {
                        report.channels_untouched += 1;
                        continue;
                    }
                    TRule::Unsafe(reason) => {
                        report.channels_unsafe.push(UnsafeChannel {
                            node: node_name,
                            path: path_static,
                            reason,
                        });
                        continue;
                    }
                    TRule::Root(shift) => (Some(shift), 1.0),
                    TRule::Length(ratio) => (None, ratio),
                };

                let info = sampler_info(&out.json, ai, si)?;
                if !done.insert((ai, si)) {
                    continue;
                }
                let track = read_vec3_accessor(&out.json, &out.bin, info.output)?;
                if track.len() != info.frames * info.mult {
                    return Err(Error::Gltf(format!(
                        "retarget: 动画 {ai} sampler {si} 的 translation 输出 {} 个值 ≠ {} 帧 × {}，拒绝猜测",
                        track.len(),
                        info.frames,
                        info.mult
                    )));
                }
                let t_old = delta.old_rest_translation(&node_name).unwrap_or(Vec3::ZERO);
                let mut new_track = track.clone();
                for f in 0..info.frames {
                    for e in 0..info.mult {
                        let i = f * info.mult + e;
                        // CUBICSPLINE 布局为 [in_tangent, value, out_tangent]：
                        // 常量平移不改变切线；等比缩放对切线是线性运算，可精确同步 ×r。
                        let tangent = info.mult == 3 && e != 1;
                        new_track[i] = match shift_y {
                            Some(shift) => {
                                if tangent {
                                    track[i]
                                } else {
                                    track[i] + Vec3::Y * shift
                                }
                            }
                            None => {
                                if tangent {
                                    track[i] * ratio
                                } else {
                                    track[i] + t_old * (ratio - 1.0)
                                }
                            }
                        };
                    }
                }
                let new_acc =
                    push_vec3_accessor(&mut out.json, &mut out.bin, new_track.into_iter())?;
                out.json["animations"][ai]["samplers"][si]["output"] = json!(new_acc);
                report
                    .channels_rewritten
                    .push(format!("{node_name}:translation"));
                report.accessors_rewritten.push(new_acc);
                report.samples_rewritten += info.frames;
            } else {
                if quat_delta_angle(d.d_rot) <= eps {
                    report.channels_untouched += 1;
                    continue;
                }
                let info = sampler_info(&out.json, ai, si)?;
                if info.mult == 3 {
                    // 三代数左乘对切线非线性，只有 D=I 时精确；本分支 D≠I。
                    report.channels_unsafe.push(UnsafeChannel {
                        node: node_name,
                        path: path_static,
                        reason: UNSAFE_CUBICSPLINE_ROTATION,
                    });
                    continue;
                }
                if !done.insert((ai, si)) {
                    continue;
                }
                let (comps, flat) = out.accessor_f32(info.output)?;
                if comps != 4 || flat.len() != info.frames * 4 {
                    return Err(Error::Gltf(format!(
                        "retarget: 动画 {ai} sampler {si} 的 rotation 输出不是 {} 帧 × VEC4（分量 {comps}、值 {}）",
                        info.frames,
                        flat.len()
                    )));
                }
                let mut quats = Vec::with_capacity(info.frames);
                for f in 0..info.frames {
                    let o = f * 4;
                    let q = Quat::from_xyzw(flat[o], flat[o + 1], flat[o + 2], flat[o + 3]);
                    quats.push((d.d_rot * q).normalize());
                }
                let new_acc = push_vec4_accessor(&mut out.json, &mut out.bin, &quats)?;
                out.json["animations"][ai]["samplers"][si]["output"] = json!(new_acc);
                report
                    .channels_rewritten
                    .push(format!("{node_name}:rotation"));
                report.accessors_rewritten.push(new_acc);
                report.samples_rewritten += info.frames;
            }
        }
    }

    // ---- 不静默：Reject 下拒绝出包（此时 out 只是内存副本，不会流到调用方）
    if !report.channels_unsafe.is_empty() && opts.policy == DriftPolicy::Reject {
        let detail: Vec<String> = report
            .channels_unsafe
            .iter()
            .map(|u| format!("{}:{}({})", u.node, u.path, u.reason))
            .collect();
        return Err(Error::Gltf(format!(
            "anim retarget 拒绝出包：{} 条通道无法精确换算 → {}",
            detail.len(),
            detail.join(", ")
        )));
    }

    Ok((out, report))
}

/// translation 通道的规则分派结果。
enum TRule {
    /// 规则不命中，原样保留。
    Leave,
    /// T-root：加常量 Y 平移。
    Root(f32),
    /// T-len：按长度比换算。
    Length(f32),
    /// 无法精确换算。
    Unsafe(&'static str),
}

/// §2.2 判定规则（顺序即优先级）。
fn translation_rule(
    d: &BoneRestDelta,
    is_root: bool,
    bone: &str,
    length_bones: &BTreeSet<&'static str>,
    eps: f32,
) -> TRule {
    let ratio_changed = (d.ratio - 1.0).abs() > eps;
    if is_root {
        // root 无父，世界=局部；接地平移只能是纯 Y，否则无法用常量平移补回。
        if d.d_trans.x.abs() > eps || d.d_trans.z.abs() > eps {
            return TRule::Unsafe(UNSAFE_ROOT_NON_Y);
        }
        if !ratio_changed {
            if d.d_trans.y.abs() <= eps {
                return TRule::Leave;
            }
            return TRule::Root(d.d_trans.y);
        }
    }
    if ratio_changed {
        if length_bones.contains(bone) {
            return TRule::Length(d.ratio);
        }
        return TRule::Unsafe(UNSAFE_LENGTH_OFF_TABLE);
    }
    TRule::Leave
}

/// 动画 sampler 的结构信息。
struct SamplerInfo {
    frames: usize,
    /// CUBICSPLINE 为 3，其余为 1。
    mult: usize,
    output: usize,
}

fn sampler_info(json: &Value, ai: usize, si: usize) -> Result<SamplerInfo> {
    let sampler = &json["animations"][ai]["samplers"][si];
    let input = sampler["input"]
        .as_u64()
        .ok_or_else(|| Error::Gltf(format!("动画 {ai} sampler {si} 缺 input")))?
        as usize;
    let output = sampler["output"]
        .as_u64()
        .ok_or_else(|| Error::Gltf(format!("动画 {ai} sampler {si} 缺 output")))?
        as usize;
    let frames = json["accessors"]
        .get(input)
        .and_then(|a| a["count"].as_u64())
        .ok_or_else(|| Error::Gltf(format!("动画 {ai} sampler {si} 的 input 缺 count")))?
        as usize;
    let mult = if sampler["interpolation"].as_str() == Some("CUBICSPLINE") {
        3
    } else {
        1
    };
    Ok(SamplerInfo {
        frames,
        mult,
        output,
    })
}

/// 四元数差的旋转角（弧度，`[0, π]`）。
fn quat_delta_angle(q: Quat) -> f32 {
    2.0 * q.w.abs().clamp(0.0, 1.0).acos()
}

/// 追加一个 VEC4 float accessor（rotation 通道用）。
///
/// `glb_write` 只有 VEC3 / SCALAR 两个 writer，这里是 rotation 通道的最小新增零件：
/// 字节布局与 SCALAR 完全同构（每元素 4 个 f32 连排），故直接复用
/// [`push_scalar_accessor`] 落 bufferView + accessor，再把类型与元素数改回 VEC4 ——
/// 不复制第二份 bufferView / accessor 拼装逻辑。
fn push_vec4_accessor(json: &mut Value, bin: &mut Vec<u8>, values: &[Quat]) -> Result<usize> {
    let mut flat: Vec<f32> = Vec::with_capacity(values.len() * 4);
    for q in values {
        flat.extend_from_slice(&[q.x, q.y, q.z, q.w]);
    }
    let acc = push_scalar_accessor(json, bin, &flat)?;
    json["accessors"][acc]["type"] = json!("VEC4");
    json["accessors"][acc]["count"] = json!(values.len());
    Ok(acc)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 纯内存夹具：直接拼 `GlbFile { json, bin }`，不落盘、不依赖 `assets/`。
    struct Fixture {
        nodes: Vec<Value>,
        views: Vec<Value>,
        accessors: Vec<Value>,
        bin: Vec<u8>,
        channels: Vec<Value>,
        samplers: Vec<Value>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                nodes: Vec::new(),
                views: Vec::new(),
                accessors: Vec::new(),
                bin: Vec::new(),
                channels: Vec::new(),
                samplers: Vec::new(),
            }
        }

        fn node(&mut self, name: &str, translation: [f32; 3], parent: Option<usize>) -> usize {
            let idx = self.nodes.len();
            self.nodes
                .push(json!({ "name": name, "translation": translation }));
            if let Some(p) = parent {
                let obj = self.nodes[p].as_object_mut().unwrap();
                let children = obj.entry("children").or_insert_with(|| json!([]));
                children.as_array_mut().unwrap().push(json!(idx));
            }
            idx
        }

        fn rotation(&mut self, node: usize, q: [f32; 4]) {
            self.nodes[node]["rotation"] = json!(q);
        }

        fn accessor(&mut self, ty: &str, comps: usize, data: &[f32]) -> usize {
            let align = (self.bin.len() + 3) & !3;
            self.bin.resize(align, 0);
            for v in data {
                self.bin.extend_from_slice(&v.to_le_bytes());
            }
            let view = self.views.len();
            self.views.push(json!({
                "buffer": 0,
                "byteOffset": align,
                "byteLength": data.len() * 4,
            }));
            let acc = self.accessors.len();
            self.accessors.push(json!({
                "bufferView": view,
                "componentType": 5126,
                "count": data.len() / comps,
                "type": ty,
            }));
            acc
        }

        fn channel(
            &mut self,
            node: usize,
            path: &str,
            times: &[f32],
            output: usize,
            interp: &str,
        ) -> usize {
            let input = self.accessor("SCALAR", 1, times);
            let si = self.samplers.len();
            self.samplers.push(json!({
                "input": input,
                "output": output,
                "interpolation": interp,
            }));
            self.channels.push(json!({
                "sampler": si,
                "target": { "node": node, "path": path },
            }));
            si
        }

        fn build(&self, joints: &[usize]) -> GlbFile {
            GlbFile {
                json: json!({
                    "asset": { "version": "2.0" },
                    "nodes": self.nodes,
                    "skins": [{ "joints": joints }],
                    "bufferViews": self.views,
                    "accessors": self.accessors,
                    "buffers": [{ "byteLength": self.bin.len() }],
                    "animations": [{ "channels": self.channels, "samplers": self.samplers }],
                }),
                bin: self.bin.clone(),
                version: 2,
            }
        }
    }

    /// 3 帧 translation 轨（值 = 旧 rest + 一点运动增量）。
    const TIMES: [f32; 3] = [0.0, 0.5, 1.0];

    fn calf_track() -> Vec<f32> {
        vec![
            0.0, -0.42, 0.0, //
            0.0, -0.43, 0.0, //
            0.0, -0.42, 0.0,
        ]
    }

    /// 根 + 骨盆 + 小腿 + 脚：`calf_l` 在 `LENGTH_CHANNELS` 内，`pelvis` 不在。
    fn lower_body() -> Fixture {
        let mut f = Fixture::new();
        let root = f.node("root", [0.0, 0.0, 0.0], None);
        let pelvis = f.node("pelvis", [0.0, 0.95, 0.0], Some(root));
        let calf = f.node("calf_l", [0.0, -0.42, 0.0], Some(pelvis));
        f.node("foot_l", [0.0, -0.40, 0.0], Some(calf));
        f
    }

    fn read_vec3(file: &GlbFile, acc: usize) -> Vec<Vec3> {
        read_vec3_accessor(&file.json, &file.bin, acc).unwrap()
    }

    fn untouched_prefix(out: &GlbFile, before: &GlbFile) -> bool {
        // 写新 accessor 只会追加、不动既有字节：前缀相等即「未选中通道字节 100% 相同」。
        out.bin.len() >= before.bin.len() && out.bin[..before.bin.len()] == before.bin[..]
    }

    #[test]
    fn identity_short_circuit_keeps_animations_verbatim() {
        let mut f = lower_body();
        let calf = 2;
        let acc = f.accessor("VEC3", 3, &calf_track());
        f.channel(calf, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        let (out, report) =
            retarget_animations(&before, &before, &RetargetOptions::default()).unwrap();

        assert!(report.identity_short_circuit, "恒等必须短路");
        assert!(report.channels_rewritten.is_empty());
        assert!(report.accessors_rewritten.is_empty());
        assert_eq!(report.samples_rewritten, 0);
        assert_eq!(report.channels_untouched, report.channels_total);
        assert_eq!(report.channels_total, 1);
        // animations 段 JSON 与 BIN 逐字节不变
        assert_eq!(out.json["animations"], before.json["animations"]);
        assert_eq!(out.bin, before.bin);
        assert_eq!(
            out.json["accessors"].as_array().unwrap().len(),
            before.json["accessors"].as_array().unwrap().len()
        );
    }

    #[test]
    fn untouched_channels_stay_byte_identical() {
        let mut f = lower_body();
        let acc_calf = f.accessor("VEC3", 3, &calf_track());
        f.channel(2, "translation", &TIMES, acc_calf, "LINEAR");
        // 未选中的通道：pelvis（非长度骨，rest 未变）+ scale（永不改写）
        let acc_pelvis = f.accessor(
            "VEC3",
            3,
            &[0.0, 0.95, 0.0, 0.0, 0.96, 0.03, 0.01, 0.95, 0.0],
        );
        let pelvis_si = f.channel(1, "translation", &TIMES, acc_pelvis, "LINEAR");
        let acc_scale = f.accessor("VEC3", 3, &[1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
        let scale_si = f.channel(2, "scale", &TIMES, acc_scale, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        // 新 rest：小腿段长 ×1.1（0.42 → 0.462）
        let mut after = before.clone();
        after.json["nodes"][2]["translation"] = json!([0.0, -0.462, 0.0]);

        let (out, report) =
            retarget_animations(&before, &after, &RetargetOptions::default()).unwrap();

        assert!(!report.identity_short_circuit);
        assert_eq!(report.channels_rewritten, vec!["calf_l:translation"]);
        assert_eq!(report.channels_untouched, 2);
        assert!(report.channels_unsafe.is_empty());
        // 未选中通道：sampler 指针没动，accessor JSON 没动，BIN 前缀逐字节相同
        assert_eq!(
            out.json["animations"][0]["samplers"][pelvis_si]["output"],
            json!(acc_pelvis)
        );
        assert_eq!(
            out.json["animations"][0]["samplers"][scale_si]["output"],
            json!(acc_scale)
        );
        assert_eq!(
            out.json["accessors"][acc_pelvis],
            before.json["accessors"][acc_pelvis]
        );
        assert_eq!(
            out.json["accessors"][acc_scale],
            before.json["accessors"][acc_scale]
        );
        assert!(
            untouched_prefix(&out, &after),
            "既有 BIN 字节必须 100% 相同"
        );
    }

    #[test]
    fn exempted_translation_channel_matches_formula() {
        let mut f = lower_body();
        let acc = f.accessor("VEC3", 3, &calf_track());
        f.channel(2, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        let mut after = before.clone();
        after.json["nodes"][2]["translation"] = json!([0.0, -0.462, 0.0]);

        let (out, report) =
            retarget_animations(&before, &after, &RetargetOptions::default()).unwrap();
        let new_acc = report.accessors_rewritten[0];
        let got = read_vec3(&out, new_acc);

        // t'(f) = t(f) + (r−1)·t_old，r = 0.462 / 0.42 = 1.1，t_old = (0,−0.42,0)
        let t_old = Vec3::new(0.0, -0.42, 0.0);
        let r = 0.462f32 / 0.42f32;
        let src = read_vec3(&before, acc);
        let mut max_delta = 0.0f32;
        for (old, new) in src.iter().zip(got.iter()) {
            let want = *old + t_old * (r - 1.0);
            max_delta = max_delta.max((*new - want).length());
        }
        assert!(max_delta <= 1e-6, "max|Δ| = {max_delta}");
        // 常量轨（f0 与 rest 同值）换算后退化为等比缩放：|t'| = r·|t_old|
        assert!((got[0].length() - r * t_old.length()).abs() <= 1e-6);
        assert_eq!(report.samples_rewritten, TIMES.len());
    }

    #[test]
    fn rotation_track_applies_left_multiply() {
        let mut f = lower_body();
        f.rotation(1, [0.0, 0.0, 0.0, 1.0]);
        let acc = f.accessor(
            "VEC4",
            4,
            &[
                0.0,
                0.0,
                0.0,
                1.0, //
                0.0,
                0.382_683_4,
                0.0,
                0.923_879_5, //
                0.0,
                0.0,
                0.0,
                1.0,
            ],
        );
        f.channel(1, "rotation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        // 新 rest：骨盆绕 Z 转 10°
        let q_new = Quat::from_rotation_z(10f32.to_radians());
        let mut after = before.clone();
        after.json["nodes"][1]["rotation"] = json!([q_new.x, q_new.y, q_new.z, q_new.w]);

        let (out, report) =
            retarget_animations(&before, &after, &RetargetOptions::default()).unwrap();
        assert_eq!(report.channels_rewritten, vec!["pelvis:rotation"]);
        let new_acc = report.accessors_rewritten[0];
        let (comps, flat) = out.accessor_f32(new_acc).unwrap();
        assert_eq!(comps, 4);

        let src = read_vec4_flat(&before, acc);
        let d = q_new; // q_old = I ⇒ D = q_new
        let mut max_delta = 0.0f32;
        for f in 0..TIMES.len() {
            let o = f * 4;
            let q = Quat::from_xyzw(src[o], src[o + 1], src[o + 2], src[o + 3]);
            let want = (d * q).normalize();
            let got = Quat::from_xyzw(flat[o], flat[o + 1], flat[o + 2], flat[o + 3]);
            max_delta = max_delta.max((got - want).length());
            assert!((got.length() - 1.0).abs() <= 1e-6, "归一化必须成立");
        }
        assert!(max_delta <= 1e-6, "max|Δ| = {max_delta}");
    }

    #[test]
    fn root_shift_is_added_as_pure_y() {
        let mut f = lower_body();
        let acc = f.accessor("VEC3", 3, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        f.channel(0, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        // 接地修正：root 抬高 20 mm
        let mut after = before.clone();
        after.json["nodes"][0]["translation"] = json!([0.0, 0.02, 0.0]);

        let (out, report) =
            retarget_animations(&before, &after, &RetargetOptions::default()).unwrap();
        assert_eq!(report.channels_rewritten, vec!["root:translation"]);
        assert!((report.root_shift_y - 0.02).abs() <= 1e-6);
        let got = read_vec3(&out, report.accessors_rewritten[0]);
        for v in &got {
            assert!((v.y - 0.02).abs() <= 1e-6, "Y 必须补回：{v:?}");
            assert!(v.x.abs() <= 1e-6 && v.z.abs() <= 1e-6);
        }
    }

    fn read_vec4_flat(file: &GlbFile, acc: usize) -> Vec<f32> {
        file.accessor_f32(acc).unwrap().1
    }

    #[test]
    fn unsafe_bone_mapping_break_is_rejected() {
        let mut f = lower_body();
        let ghost = f.node("ghost_l", [0.0, -0.1, 0.0], Some(1));
        let acc = f.accessor("VEC3", 3, &calf_track());
        f.channel(ghost, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3, ghost]);

        // 产物里 ghost_l 不再是关节（骨名映射断裂），同时制造一次真实 rest 变化
        let mut after = before.clone();
        after.json["skins"][0]["joints"] = json!([0, 1, 2, 3]);
        after.json["nodes"][2]["translation"] = json!([0.0, -0.462, 0.0]);

        let err = retarget_animations(&before, &after, &RetargetOptions::default()).unwrap_err();
        assert!(format!("{err}").contains(UNSAFE_BONE_MAPPING), "{err}");

        let opts = RetargetOptions {
            policy: DriftPolicy::Allow,
            eps: DEFAULT_EPS,
        };
        let (_, report) = retarget_animations(&before, &after, &opts).unwrap();
        assert_eq!(report.channels_unsafe.len(), 1);
        assert_eq!(report.channels_unsafe[0].node, "ghost_l");
        assert_eq!(report.channels_unsafe[0].reason, UNSAFE_BONE_MAPPING);
    }

    #[test]
    fn bone_only_in_patched_is_untouched_not_unsafe() {
        // 换装软链骨是产物侧新建的骨，源件里没有对应轨道基准。
        // 它的通道必须判「不动」，不能被当成骨名映射断裂。
        let mut f = lower_body();
        let acc = f.accessor("VEC3", 3, &calf_track());
        f.channel(2, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        let mut after = before.clone();
        let soft = 4usize;
        after.json["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "name": "nh_hair_soft_01", "translation": [0.0, 0.1, 0.0] }));
        after.json["nodes"][3]["children"] = json!([soft]);
        after.json["skins"][0]["joints"] = json!([0, 1, 2, 3, soft]);
        after.json["animations"][0]["channels"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "sampler": 0, "target": { "node": soft, "path": "rotation" } }));
        // 同时制造一次真实 rest 变化，确保不走恒等短路
        after.json["nodes"][2]["translation"] = json!([0.0, -0.462, 0.0]);

        let (_, report) =
            retarget_animations(&before, &after, &RetargetOptions::default()).unwrap();

        assert!(!report.identity_short_circuit);
        assert!(
            report.channels_unsafe.is_empty(),
            "新增骨不是断裂：{:?}",
            report.channels_unsafe
        );
        assert_eq!(report.channels_rewritten, vec!["calf_l:translation"]);
        assert_eq!(report.channels_total, 2);
        assert_eq!(report.channels_untouched, 1);
    }

    #[test]
    fn unsafe_length_bone_off_table_is_rejected() {
        let mut f = lower_body();
        let acc = f.accessor("VEC3", 3, &[0.0, 0.95, 0.0, 0.0, 0.95, 0.0, 0.0, 0.95, 0.0]);
        f.channel(1, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        // pelvis 不在 LENGTH_CHANNELS 内，却被改了长度
        let mut after = before.clone();
        after.json["nodes"][1]["translation"] = json!([0.0, 1.045, 0.0]);

        let err = retarget_animations(&before, &after, &RetargetOptions::default()).unwrap_err();
        assert!(format!("{err}").contains(UNSAFE_LENGTH_OFF_TABLE), "{err}");

        let opts = RetargetOptions {
            policy: DriftPolicy::Allow,
            eps: DEFAULT_EPS,
        };
        let (_, report) = retarget_animations(&before, &after, &opts).unwrap();
        assert_eq!(report.channels_unsafe.len(), 1);
        assert_eq!(report.channels_unsafe[0].node, "pelvis");
        assert_eq!(report.channels_unsafe[0].reason, UNSAFE_LENGTH_OFF_TABLE);
    }

    #[test]
    fn unsafe_root_shift_with_non_y_component_is_rejected() {
        let mut f = lower_body();
        let acc = f.accessor("VEC3", 3, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        f.channel(0, "translation", &TIMES, acc, "LINEAR");
        let before = f.build(&[0, 1, 2, 3]);

        let mut after = before.clone();
        after.json["nodes"][0]["translation"] = json!([0.01, 0.02, 0.0]);

        let err = retarget_animations(&before, &after, &RetargetOptions::default()).unwrap_err();
        assert!(format!("{err}").contains(UNSAFE_ROOT_NON_Y), "{err}");

        let opts = RetargetOptions {
            policy: DriftPolicy::Allow,
            eps: DEFAULT_EPS,
        };
        let (_, report) = retarget_animations(&before, &after, &opts).unwrap();
        assert_eq!(report.channels_unsafe[0].reason, UNSAFE_ROOT_NON_Y);
    }

    #[test]
    fn unsafe_cubicspline_rotation_is_rejected() {
        let mut f = lower_body();
        f.rotation(1, [0.0, 0.0, 0.0, 1.0]);
        // CUBICSPLINE：每帧 3 个四元数（in_tangent / value / out_tangent）
        let mut values = Vec::new();
        for _ in 0..TIMES.len() {
            values.extend_from_slice(&[0.0, 0.0, 0.0, 0.0]); // in tangent
            values.extend_from_slice(&[0.0, 0.0, 0.0, 1.0]); // value
            values.extend_from_slice(&[0.0, 0.0, 0.0, 0.0]); // out tangent
        }
        let acc = f.accessor("VEC4", 4, &values);
        f.channel(1, "rotation", &TIMES, acc, "CUBICSPLINE");
        let before = f.build(&[0, 1, 2, 3]);

        let q_new = Quat::from_rotation_x(8f32.to_radians());
        let mut after = before.clone();
        after.json["nodes"][1]["rotation"] = json!([q_new.x, q_new.y, q_new.z, q_new.w]);

        let err = retarget_animations(&before, &after, &RetargetOptions::default()).unwrap_err();
        assert!(
            format!("{err}").contains(UNSAFE_CUBICSPLINE_ROTATION),
            "{err}"
        );

        let opts = RetargetOptions {
            policy: DriftPolicy::Allow,
            eps: DEFAULT_EPS,
        };
        let (_, report) = retarget_animations(&before, &after, &opts).unwrap();
        assert_eq!(
            report.channels_unsafe[0].reason,
            UNSAFE_CUBICSPLINE_ROTATION
        );
        assert!(report.channels_rewritten.is_empty());
    }

    #[test]
    fn length_and_rotation_channel_tables_are_referenced_from_landing() {
        let length = length_channel_bones();
        for bone in ["calf_l", "foot_r", "spine_02", "hand_l", "head"] {
            assert!(length.contains(bone), "{bone} 应在 LENGTH_CHANNELS 内");
        }
        assert!(!length.contains("pelvis"));
        assert!(!length.contains("clavicle_l"));
        assert!(rotation_channel_bones().contains("clavicle_l"));
        assert!(!rotation_channel_bones().contains("pelvis"));
    }
}
