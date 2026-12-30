//! 体型结果落地：把 `nh-body` 求值出的 [`BodyOutput`] 写回 GLB。
//!
//! ## M1 之后的语义（`nh-body/2`）
//!
//! 落地层只做两件事，且**都不碰骨骼**：
//!
//! 1. **形态键权重**：按 `meshes[*].extras.targetNames` 名表匹配写入；
//! 2. **根缩放**：只记进 `extras.neohuman.body_shape.root_scale`，**不写任何节点 TRS**。
//!    身高是「运行时外部缩放」，写进资产就等于把身高钉死，且会破坏动画零影响
//!    （节点 scale 会被 scale 轨道覆盖）。
//!
//! 一旦求值结果里出现骨骼增量，本函数**直接报错**（P0 硬原则），绝不静默落地——
//! 静默写入会让「动画播放时体型被覆盖」这类问题在资产出厂后才暴露。
//!
//! `extras.neohuman.body_shape` 写入时是**读-改-写**：捏脸先写过 `face_shape`，
//! 这里绝不能整块覆盖（历史踩坑：整体赋值把前面的子键清空）。

use glam::Vec3;
use nh_body::BodyOutput;
use nh_core::{Result, Transform};
use serde_json::json;
use std::collections::BTreeSet;

use crate::glb::GlbFile;
use crate::shape_apply::{read_trs, write_trs};

/// 骨骼通道写入被拒（违反动画零影响硬原则）。
#[derive(Debug)]
pub struct BodyBoneWriteViolation {
    pub bones: Vec<String>,
}

impl std::fmt::Display for BodyBoneWriteViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "体型求值结果包含 {} 根骨的局部 TRS 写入（{}），违反动画零影响硬原则，拒绝落地",
            self.bones.len(),
            self.bones.join("、")
        )
    }
}

/// 体型落地清单，供 CLI 打印与核对。
#[derive(Clone, Debug, Default)]
pub struct BodyApplyReport {
    /// 成功叠加的骨骼。`nh-body/2` 起**恒为空**，字段保留用于「零写入」断言。
    pub bones_applied: Vec<String>,
    /// 骨架里找不到的骨骼（同样恒空）。
    pub bones_missing: Vec<String>,
    /// 用 matrix 表达的节点（不改写矩阵）。
    pub bones_skipped_matrix: Vec<String>,
    /// 命中了已有形态键的权重
    pub morphs_applied: Vec<(String, f32)>,
    /// 资产里还没有对应形态键的权重
    pub morphs_pending: Vec<(String, f32)>,
    /// 根缩放系数（1.0 = 保持资产原身高）
    pub root_scale: f32,
    /// 根位移缩放系数
    pub root_motion_scale: f32,
    /// 缩放 pivot（模型空间，脚底）
    pub root_pivot: Option<Vec3>,
    /// 根位移策略
    pub root_motion_policy: &'static str,
}

impl BodyApplyReport {
    pub fn is_clean(&self) -> bool {
        self.bones_missing.is_empty() && self.bones_skipped_matrix.is_empty()
    }

    /// 是否写了骨骼（合规资产必须 false）。
    pub fn wrote_bones(&self) -> bool {
        !self.bones_applied.is_empty()
    }
}

/// 把体型求值结果写进 GLB，返回新文档 + 落地清单。原 `file` 不被修改。
///
/// 骨骼通道非空 → `Err`（[`BodyBoneWriteViolation`]）。
pub fn apply_body_shape(file: &GlbFile, out: &BodyOutput) -> Result<(GlbFile, BodyApplyReport)> {
    if out.touches_bones() {
        let err = BodyBoneWriteViolation {
            bones: out.bone_names(),
        };
        return Err(nh_core::Error::msg(err.to_string()));
    }

    let mut json = file.json.clone();
    let mut report = BodyApplyReport {
        root_motion_policy: out.root.map(|r| r.policy.key()).unwrap_or("none"),
        ..Default::default()
    };

    // ---------- 1. 骨：写路径已封死。这里保留「若有人强塞则记账并拒绝」的双保险。
    let mut names: BTreeSet<&String> = BTreeSet::new();
    names.extend(out.translations.keys());
    names.extend(out.rotations.keys());
    names.extend(out.scales.keys());
    for bone in names {
        let delta = Transform::new(
            out.translations.get(bone).copied().unwrap_or(Vec3::ZERO),
            out.rotations.get(bone).copied().unwrap_or_default(),
            out.scales.get(bone).copied().unwrap_or(Vec3::ONE),
        );
        let idx = json["nodes"].as_array().and_then(|nodes| {
            nodes
                .iter()
                .position(|n| n["name"].as_str() == Some(bone.as_str()))
        });
        let Some(idx) = idx else {
            report.bones_missing.push(bone.clone());
            continue;
        };
        if json["nodes"][idx].get("matrix").is_some() {
            report.bones_skipped_matrix.push(bone.clone());
            continue;
        }
        let local = read_trs(&json["nodes"][idx]);
        write_trs(&mut json["nodes"][idx], &local.composed(&delta));
        report.bones_applied.push(bone.clone());
    }

    // ---------- 2. 根缩放：只进 extras，不动节点
    if let Some(root) = out.root {
        report.root_scale = root.factor;
        report.root_motion_scale = root.motion_scale;
        report.root_pivot = Some(root.pivot);
    }

    // ---------- 3. morph：按 mesh 的 targetNames 名表匹配
    let mesh_count = json["meshes"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut unmatched: Vec<(String, f32)> =
        out.morphs.iter().map(|(k, v)| (k.clone(), *v)).collect();
    for mi in 0..mesh_count {
        let Some(target_count) = json["meshes"][mi]["extras"]["targetNames"]
            .as_array()
            .map(|a| a.len())
        else {
            continue;
        };
        let names: Vec<String> = json["meshes"][mi]["extras"]["targetNames"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        let mut weights: Vec<f32> = json["meshes"][mi]["weights"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
            .unwrap_or_else(|| vec![0.0; target_count]);
        if weights.len() != target_count {
            weights.resize(target_count, 0.0);
        }
        let mut touched = false;
        for (name, value) in &unmatched.clone() {
            if let Some(pos) = names.iter().position(|n| n == name) {
                weights[pos] = *value;
                report.morphs_applied.push((name.clone(), *value));
                unmatched.retain(|(n, _)| n != name);
                touched = true;
            }
        }
        if touched {
            json["meshes"][mi]["weights"] = json!(weights);
            for ni in 0..json["nodes"].as_array().map(|a| a.len()).unwrap_or(0) {
                if json["nodes"][ni]["mesh"].as_u64() == Some(mi as u64) {
                    json["nodes"][ni]["weights"] = json!(weights);
                }
            }
        }
    }
    report.morphs_pending = unmatched;

    // ---------- 4. extras：读-改-写，保住已有子键（face_shape / 契约等）
    // 走统一入口 extras::set，避免「整体赋值 → 别的通道子键被清空」的老缺陷复发。
    crate::extras::set(
        &mut json,
        "body_shape",
        json!({
            "schema": nh_body::BODY_SCHEMA,
            // 恒空：留字段是为了让下游一眼看出「这条通道已废弃」，而不是缺字段
            "bones": &report.bones_applied,
            "bone_writes": report.bones_applied.len(),
            "root_scale": {
                "factor": report.root_scale,
                "pivot": report.root_pivot.map(|p| json!([p.x, p.y, p.z])),
                "motion_scale": report.root_motion_scale,
                "motion_policy": report.root_motion_policy,
                // 运行时约定：宿主（引擎/播放器）在 Actor 层施加，资产内不写节点 TRS
                "applied_by": "runtime",
            },
            "morphs": report
                .morphs_applied
                .iter()
                .map(|(n, v)| json!({ "name": n, "weight": v }))
                .collect::<Vec<_>>(),
            "morphs_pending": report
                .morphs_pending
                .iter()
                .map(|(n, v)| json!({ "name": n, "weight": v }))
                .collect::<Vec<_>>(),
        }),
    );

    Ok((
        GlbFile {
            json,
            bin: file.bin.clone(),
            version: file.version,
        },
        report,
    ))
}
