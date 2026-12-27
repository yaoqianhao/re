//! AIR 动作包审计（方案 §6.2 / §8.1）。
//!
//! 把一份 AIR 文档里「动作集怎么命名、哪些是 ` (n)` 副本、哪些基础名自带根位移、
//! 规范动作覆盖了哪几条、单位声明是否可信、骨架关键路径是否齐全」一次算清，
//! 供 `examples/air_pack_audit.rs`（人工 / CI 审计）与测试共用。
//!
//! 审计**只读** `AirDoc`；是否 / 如何校正单位由 [`crate::air_normalize::analyze`] 给出，
//! 本模块只转述结论。

use std::collections::{BTreeMap, BTreeSet};

use r3e_core::anim_canonical::{split_duplicate_suffix, strip_action_set_prefix};

use crate::air_import::AirDoc;
use crate::air_normalize::{analyze, AirNormalizePlan};

/// 骨架关键路径（按路径后缀匹配）。
pub const SKELETON_CRITICAL_PATHS: [&str; 7] = [
    "root",
    "root/pelvis",
    "thigh_l/calf_l/foot_l",
    "thigh_r/calf_r/foot_r",
    "thigh_l/calf_l/foot_l/ball_l",
    "hand_l/weapon_l",
    "hand_r/weapon_r",
];

/// GreatSword 合并动作包的 115 个规范动作（canonical ID），供覆盖审计与巡检基线。
pub const GREATSWORD_CANONICAL_ACTIONS: [&str; 115] = [
    "Attack_Ambush",
    "Attack_Ambushed",
    "Attack_Executed1",
    "Attack_Executed2",
    "Attack_Executed3",
    "Attack_Execution1",
    "Attack_Execution2",
    "Attack_Execution3",
    "Combo_Attack01",
    "Combo_Attack02",
    "Combo_Attack03",
    "Combo_Attack03_1",
    "Combo_Attack03_2",
    "Combo_Attack04",
    "Combo_Attack05",
    "Combo_Attack05_1",
    "Combo_Attack06",
    "Combo_Attack06_1",
    "Combo_Attack07",
    "Combo_Attack08",
    "Combo_Attack12",
    "Common_Idle",
    "Common_Jump_End",
    "Common_Jump_Loop",
    "Common_Jump_Start",
    "Common_Run_End",
    "Common_Run_Loop",
    "Common_Run_Start",
    "Common_Sprint",
    "Common_Walk_End",
    "Common_Walk_Loop",
    "Common_Walk_Start",
    "Defense_Broken",
    "Defense_End",
    "Defense_Hit",
    "Defense_Loop",
    "Defense_Start",
    "Die_1",
    "Die_2",
    "Die_3",
    "Die_4",
    "Dodge_B",
    "Dodge_F",
    "Dodge_L",
    "Dodge_R",
    "Equip",
    "Falldown_B_End",
    "Falldown_B_Loop",
    "Falldown_B_Start",
    "Falldown_F_End",
    "Falldown_F_Loop",
    "Falldown_F_Start",
    "FocusEnergy_L_Attack01",
    "FocusEnergy_L_Enhance",
    "FocusEnergy_L_Loop",
    "FocusEnergy_R_Attack01",
    "FocusEnergy_R_Attack02",
    "FocusEnergy_R_Attack03",
    "FocusEnergy_R_Enhance",
    "FocusEnergy_R_Loop",
    "Hit_B",
    "Hit_F",
    "Hit_L",
    "Hit_R",
    "Jump_End",
    "Jump_Loop",
    "Jump_Start",
    "Large_Hit",
    "Run_Sprint",
    "SP2",
    "SP_Combo_1",
    "SP_Combo_1_1",
    "Slide_B",
    "Slide_End",
    "Slide_F",
    "Slide_L",
    "Slide_Loop",
    "Slide_R",
    "Slide_Start",
    "Strafe_Run_B",
    "Strafe_Run_BL",
    "Strafe_Run_BR",
    "Strafe_Run_F",
    "Strafe_Run_F_End",
    "Strafe_Run_F_Start",
    "Strafe_Run_FL",
    "Strafe_Run_FR",
    "Strafe_Run_L",
    "Strafe_Run_R",
    "Strafe_Walk_B",
    "Strafe_Walk_B_End",
    "Strafe_Walk_B_Start",
    "Strafe_Walk_BL",
    "Strafe_Walk_BR",
    "Strafe_Walk_F",
    "Strafe_Walk_F_End",
    "Strafe_Walk_F_Start",
    "Strafe_Walk_FL",
    "Strafe_Walk_FR",
    "Strafe_Walk_L",
    "Strafe_Walk_L_End",
    "Strafe_Walk_L_Start",
    "Strafe_Walk_R",
    "Strafe_Walk_R_End",
    "Strafe_Walk_R_Start",
    "Turn_L180",
    "Turn_L90",
    "Turn_R180",
    "Turn_R90",
    "Unarm",
    "Whirlwind_End",
    "Whirlwind_Loop",
    "Whirlwind_PowerEnd1",
    "Whirlwind_PowerEnd2",
    "Whirlwind_Start",
];

/// 单条片段的标定结果（根运动按 `source.native_unit_meters` 换算为米）。
#[derive(Debug, Clone)]
pub struct ClipStat {
    pub raw_name: String,
    /// 规范名：剥 ` (n)` 后剥首个 `_` 前的动作集前缀。
    pub canonical: String,
    /// ` (n)` 的 n；基础名为 `None`。
    pub duplicate_index: Option<u32>,
    pub duration: f32,
    pub track_count: usize,
    /// 水平根净位移（米）。
    pub root_horizontal_m: f32,
    /// 根路径总长（米，含垂直分量）。
    pub root_path_m: f32,
    /// 根峰值速度（米 / 秒）。
    pub root_peak_speed: f32,
    /// 根旋转最大角度变化（度，以首帧为基准）。
    pub root_rotation_deg: f32,
}

impl ClipStat {
    /// 是否带水平根位移（阈值 2 mm）。
    pub fn has_horizontal_root_motion(&self) -> bool {
        self.root_horizontal_m > 0.002
    }

    /// 是否带任何根位移（含纯垂直弧，阈值 1 cm）。
    pub fn has_any_root_motion(&self) -> bool {
        self.root_horizontal_m > 0.002 || self.root_path_m > 0.01
    }
}

/// 动作包审计报告。
#[derive(Debug, Clone)]
pub struct AirPackReport {
    pub clip_count: usize,
    pub base_count: usize,
    pub duplicate_count: usize,
    /// 没有 ` (n)` 副本的基础名数量（其基础名本身即 Root 版）。
    pub root_only_count: usize,
    pub base_with_root_motion: usize,
    pub duplicate_with_root_motion: usize,
    pub duplicate_static: usize,
    pub root_rotation_count: usize,
    /// 同一 canonical 出现多个基础名（命名冲突）。
    pub canonical_collisions: Vec<String>,
    pub clips: Vec<ClipStat>,
    /// 期望规范动作命中数 / 缺失 / 多余。
    pub expected_total: usize,
    pub covered: usize,
    pub missing: Vec<String>,
    pub unexpected: Vec<String>,
    pub skeleton_missing: Vec<String>,
    /// 预留通道计数（AIR-T01）：`notifies[]` / `motions[]` 条目数。
    pub notify_count: usize,
    pub motion_count: usize,
    /// P3 离线示例：由 ` (2)` Root 副本的根平移轨提取的 motions 候选（不接运行时）。
    pub derived_motions: Vec<DerivedMotion>,
    pub normalize: AirNormalizePlan,
    pub issues: Vec<String>,
}

/// 由 ` (2)` Root 副本根平移轨离线推导的位移曲线示例（P3；仅验证数据链路，不接运行时）。
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedMotion {
    pub clip: String,
    pub space: &'static str,
    pub unit: &'static str,
    pub duration: f32,
    pub total: f32,
    pub max_speed: f32,
    pub loop_safe: bool,
    pub cancel_policy: &'static str,
    pub samples: Vec<crate::anim_ext_types::AnimMotionSample>,
}

/// 从 ` (2)` Root 副本提取 motions 示例数据：根平移轨按单位/轴向换算到引擎空间（米 / +Y up）。
///
/// 只取有根平移轨、时长有限为正、采样点至少 2 个且时间严格递增的副本；无根位移的副本跳过。
pub fn derive_motions(doc: &AirDoc) -> Vec<DerivedMotion> {
    let scale = doc
        .source
        .native_unit_meters
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| {
            if doc.units.meters_per_unit.is_finite() && doc.units.meters_per_unit > 0.0 {
                doc.units.meters_per_unit
            } else {
                1.0
            }
        });
    let up_z = doc
        .source
        .native_up_axis
        .as_deref()
        .unwrap_or(doc.units.up_axis.as_str())
        .eq_ignore_ascii_case("+Z");
    let Some(root_idx) = root_node_index(doc) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for anim in &doc.animations {
        let (_, dup) = split_duplicate_suffix(&anim.name);
        if dup.is_none() || !anim.duration.is_finite() || anim.duration <= 0.0 {
            continue;
        }
        let Some(track) = anim
            .tracks
            .iter()
            .find(|t| t.node == root_idx && t.property == "translation")
        else {
            continue;
        };
        let n = track.times.len().min(track.values.len());
        let mut samples = Vec::with_capacity(n);
        let mut prev_t = f32::NEG_INFINITY;
        for i in 0..n {
            let t = track.times[i];
            let v = track.values[i];
            if !t.is_finite() || !v[..3].iter().all(|c| c.is_finite()) || t <= prev_t {
                continue;
            }
            let raw = [v[0] * scale, v[1] * scale, v[2] * scale];
            let d = if up_z { [raw[0], raw[2], -raw[1]] } else { raw };
            prev_t = t;
            samples.push(crate::anim_ext_types::AnimMotionSample { t, d });
        }
        if samples.len() < 2 {
            continue;
        }
        let mut max_speed = 0.0f32;
        for i in 1..samples.len() {
            let seg_dt = samples[i].t - samples[i - 1].t;
            let d = samples[i].d;
            let p = samples[i - 1].d;
            let seg =
                ((d[0] - p[0]).powi(2) + (d[1] - p[1]).powi(2) + (d[2] - p[2]).powi(2)).sqrt();
            if seg_dt > 1e-6 {
                max_speed = max_speed.max(seg / seg_dt);
            }
        }
        let first = samples[0].d;
        let last = samples[samples.len() - 1].d;
        let total = ((last[0] - first[0]).powi(2)
            + (last[1] - first[1]).powi(2)
            + (last[2] - first[2]).powi(2))
        .sqrt();
        out.push(DerivedMotion {
            clip: anim.name.clone(),
            space: "root_local",
            unit: "meter",
            duration: anim.duration,
            total,
            max_speed,
            loop_safe: false,
            cancel_policy: "freeze",
            samples,
        });
    }
    out
}

/// 把离线推导的 motions 候选转成 AIR `motions[]` 兼容 JSON（可直接回填验证数据链路）。
pub fn derived_motions_json(motions: &[DerivedMotion]) -> serde_json::Value {
    let arr: Vec<serde_json::Value> = motions
        .iter()
        .map(|m| {
            let samples: Vec<serde_json::Value> = m
                .samples
                .iter()
                .map(|s| {
                    serde_json::json!({
                        "t": s.t as f64,
                        "d": [s.d[0] as f64, s.d[1] as f64, s.d[2] as f64],
                    })
                })
                .collect();
            serde_json::json!({
                "clip": m.clip,
                "space": m.space,
                "unit": m.unit,
                "duration": m.duration as f64,
                "total": m.total as f64,
                "max_speed": m.max_speed as f64,
                "loop_safe": m.loop_safe,
                "cancel_policy": m.cancel_policy,
                "samples": samples,
            })
        })
        .collect();
    serde_json::Value::Array(arr)
}

impl AirPackReport {
    /// `covered == expected_total` 且期望集非空。
    pub fn coverage_complete(&self) -> bool {
        self.expected_total > 0 && self.missing.is_empty()
    }
}

fn root_node_index(doc: &AirDoc) -> Option<u32> {
    if let Some(node) = doc
        .nodes
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case("root"))
    {
        return Some(node.index);
    }
    // 退化：无名为 root 的节点时，取第一条动画里出现、且自身无父节点的节点
    let tracked: BTreeSet<u32> = doc
        .animations
        .iter()
        .flat_map(|a| a.tracks.iter().map(|t| t.node))
        .collect();
    doc.nodes
        .iter()
        .find(|n| n.parent.is_none() && tracked.contains(&n.index))
        .map(|n| n.index)
}

fn quat_angle_deg(a: [f32; 4], b: [f32; 4]) -> f32 {
    // 相对旋转 q = b * inv(a) 的标量部分（等价于点积），对四元数符号不敏感
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]).abs();
    let na = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2] + a[3] * a[3]).sqrt();
    let nb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2] + b[3] * b[3]).sqrt();
    if na <= 1e-12 || nb <= 1e-12 {
        return 0.0;
    }
    let cos_half = (dot / (na * nb)).clamp(0.0, 1.0);
    2.0 * cos_half.acos().to_degrees()
}

/// 审计一份 AIR 文档；`expected` 是期望覆盖的 canonical 规范动作列表（空 = 不做覆盖检查）。
pub fn audit_doc(doc: &AirDoc, expected: &[&str]) -> AirPackReport {
    let normalize = analyze(doc);
    let scale = doc
        .source
        .native_unit_meters
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| {
            if doc.units.meters_per_unit.is_finite() && doc.units.meters_per_unit > 0.0 {
                doc.units.meters_per_unit
            } else {
                1.0
            }
        });
    let up_z = doc
        .source
        .native_up_axis
        .as_deref()
        .unwrap_or(doc.units.up_axis.as_str())
        .eq_ignore_ascii_case("+Z");
    let root_idx = root_node_index(doc);

    let mut clips = Vec::with_capacity(doc.animations.len());
    for anim in &doc.animations {
        let (base, dup) = split_duplicate_suffix(&anim.name);
        let canonical = strip_action_set_prefix(base).to_string();
        let mut horizontal = 0.0f32;
        let mut path = 0.0f32;
        let mut peak = 0.0f32;
        let mut rot_max = 0.0f32;
        if let Some(root) = root_idx {
            if let Some(track) = anim
                .tracks
                .iter()
                .find(|t| t.node == root && t.property == "translation")
            {
                let pts: Vec<[f32; 3]> = track
                    .values
                    .iter()
                    .map(|v| [v[0] * scale, v[1] * scale, v[2] * scale])
                    .collect();
                if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                    let dx = last[0] - first[0];
                    let dz = last[2] - first[2];
                    let dy = last[1] - first[1];
                    // 水平面：源 +Z up 时是 (x, y)，否则 (x, z)
                    horizontal = if up_z {
                        (dx * dx + dy * dy).sqrt()
                    } else {
                        (dx * dx + dz * dz).sqrt()
                    };
                }
                for i in 1..pts.len() {
                    let dt = track.times.get(i).copied().unwrap_or(0.0)
                        - track.times.get(i - 1).copied().unwrap_or(0.0);
                    let seg = ((pts[i][0] - pts[i - 1][0]).powi(2)
                        + (pts[i][1] - pts[i - 1][1]).powi(2)
                        + (pts[i][2] - pts[i - 1][2]).powi(2))
                    .sqrt();
                    path += seg;
                    if dt > 1e-6 {
                        peak = peak.max(seg / dt);
                    }
                }
            }
            if let Some(track) = anim
                .tracks
                .iter()
                .find(|t| t.node == root && t.property == "rotation")
            {
                if let Some(q0) = track.values.first() {
                    for q in &track.values {
                        rot_max = rot_max.max(quat_angle_deg(*q0, *q));
                    }
                }
            }
        }
        clips.push(ClipStat {
            raw_name: anim.name.clone(),
            canonical,
            duplicate_index: dup,
            duration: anim.duration,
            track_count: anim.tracks.len(),
            root_horizontal_m: horizontal,
            root_path_m: path,
            root_peak_speed: peak,
            root_rotation_deg: rot_max,
        });
    }

    let base_clips: Vec<&ClipStat> = clips
        .iter()
        .filter(|c| c.duplicate_index.is_none())
        .collect();
    let dup_clips: Vec<&ClipStat> = clips
        .iter()
        .filter(|c| c.duplicate_index.is_some())
        .collect();
    let base_names: BTreeSet<&str> = base_clips.iter().map(|c| c.canonical.as_str()).collect();
    let dup_names: BTreeSet<&str> = dup_clips.iter().map(|c| c.canonical.as_str()).collect();

    let mut base_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for c in &base_clips {
        *base_counts.entry(c.canonical.as_str()).or_default() += 1;
    }
    let canonical_collisions: Vec<String> = base_counts
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(name, n)| format!("{name} ×{n}"))
        .collect();

    let expected_total = expected.len();
    let expected_set: BTreeSet<&str> = expected.iter().copied().collect();
    let mut missing: Vec<String> = expected_set
        .iter()
        .filter(|name| !base_names.contains(**name))
        .map(|name| name.to_string())
        .collect();
    missing.sort();
    let mut unexpected: Vec<String> = if expected_total == 0 {
        Vec::new()
    } else {
        base_names
            .iter()
            .filter(|name| !expected_set.contains(**name))
            .map(|name| name.to_string())
            .collect()
    };
    unexpected.sort();
    let covered = if expected_total == 0 {
        0
    } else {
        expected_total - missing.len()
    };

    let paths: Vec<&str> = doc.nodes.iter().map(|n| n.path.as_str()).collect();
    let skeleton_missing: Vec<String> = SKELETON_CRITICAL_PATHS
        .iter()
        .filter(|suffix| {
            !paths
                .iter()
                .any(|p| *p == **suffix || p.ends_with(&format!("/{suffix}")))
        })
        .map(|s| s.to_string())
        .collect();

    let mut issues: Vec<String> = Vec::new();
    if let Some(w) = &normalize.warning {
        issues.push(w.clone());
    }
    if normalize.unit_mismatch() {
        issues.push(format!(
            "单位/轴向声明不可信：声明 {} m/unit、up {}、front {}；源 {} m/unit、up {}（已判定校正模式 {:?}）",
            normalize.declared_meters_per_unit,
            normalize.declared_up_axis,
            normalize.declared_front_axis,
            normalize.source_native_unit_meters.unwrap_or(f32::NAN),
            normalize.source_native_up_axis.as_deref().unwrap_or("?"),
            normalize.mode,
        ));
    }
    for c in &canonical_collisions {
        issues.push(format!("规范名冲突：{c}"));
    }
    if expected_total > 0 && !missing.is_empty() {
        issues.push(format!(
            "规范动作覆盖缺失 {} 条：{}",
            missing.len(),
            missing.join("、")
        ));
    }
    if !unexpected.is_empty() {
        issues.push(format!(
            "规范动作超出期望清单 {} 条：{}",
            unexpected.len(),
            unexpected.join("、")
        ));
    }
    if !skeleton_missing.is_empty() {
        issues.push(format!("骨架关键路径缺失：{}", skeleton_missing.join("、")));
    }
    let base_root: Vec<&str> = base_clips
        .iter()
        .filter(|c| c.has_horizontal_root_motion())
        .map(|c| c.canonical.as_str())
        .collect();
    if !base_root.is_empty() {
        issues.push(format!(
            "基础名自带水平根位移 {} 条（{}）",
            base_root.len(),
            base_root.join("、")
        ));
    }

    AirPackReport {
        clip_count: clips.len(),
        base_count: base_clips.len(),
        duplicate_count: dup_clips.len(),
        root_only_count: base_names.difference(&dup_names).count(),
        base_with_root_motion: base_clips
            .iter()
            .filter(|c| c.has_horizontal_root_motion())
            .count(),
        duplicate_with_root_motion: dup_clips
            .iter()
            .filter(|c| c.has_horizontal_root_motion())
            .count(),
        duplicate_static: dup_clips
            .iter()
            .filter(|c| !c.has_any_root_motion())
            .count(),
        root_rotation_count: clips.iter().filter(|c| c.root_rotation_deg > 0.1).count(),
        canonical_collisions,
        clips,
        expected_total,
        covered,
        missing,
        unexpected,
        skeleton_missing,
        notify_count: doc.notifies.len(),
        motion_count: doc.motions.len(),
        derived_motions: derive_motions(doc),
        normalize,
        issues,
    }
}
