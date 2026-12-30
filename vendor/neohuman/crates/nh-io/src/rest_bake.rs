//! A 方案阶段 1 的 IO 入口：把「rest 重建」的结果落到 GLB 上。
//!
//! # 定位
//!
//! 本模块只做一件事：把 [`nh_skeleton::rest_rebuild`] 算出的**新 rest 局部姿态**写进
//! GLB 节点 TRS，并通过 [`crate::face_bake::bake_rest_replacements`] 复用捏脸那套
//! `B'·IBM` 重蒙皮 + `IBM' = (B')⁻¹` 重算，**不复制第二份推导**（A 方案约束 C6）。
//!
//! 三条边界：
//!
//! 1. **不接导出**：`nh-cli/src/emit.rs` 不调用本模块，现有导出行径零改动。
//! 2. **恒等路径零触碰**：目标段长表为空（或与基线等价）时直接返回原文件副本，
//!    一个字节都不改写 —— 这是 V10「逐值相等」可被精确断言的前提。
//! 3. **拓扑固定**：只改节点 `translation` / `rotation`，骨名、数量、顺序、父子关系、
//!    `skin.joints` 一律不动（约束 C1）。
//!
//! 为什么不能「边改边算」：`IBM` 必须与最终 rest 全局矩阵同源一次算完。若先做面部
//! 偏移烘焙、再做体型 rest 重建，后者会把前者的 `B'·IBM` 覆盖掉（§6.3）。因此本模块
//! 与 [`crate::face_bake`] 共用同一段收尾代码，由调用方决定**只调用一次**。

use std::collections::{BTreeMap, BTreeSet};

use glam::Mat4;
use nh_body::{BodyCatalog, BodyRecipe};
use nh_core::{Result, Transform};
use nh_skeleton::rest_rebuild::{
    compose_worlds, rebuild_rest, RestRebuildOptions, RestRebuildOutput, RestRebuildReport,
    RestTargets,
};
use nh_skeleton::Skeleton;

use crate::face_bake::{bake_rest_replacements, RestReplacement};
use crate::glb::GlbFile;
use crate::shape_apply::{read_trs, TrsFieldMask};

/// rest 烘焙报告在 `extras.neohuman.body_rest` 里的 schema 标识。
pub const BODY_REST_SCHEMA: &str = "nh-body-rest/1";

/// 重建方案：骨架 + 新 rest 局部 / 全局 / IBM + 重建报告。
///
/// 「方案」与「落地」分开，是为了让验收夹具能在**不写 GLB** 的前提下断言
/// rest / IBM 是否逐值相等（这是 V10 的第一层断言）。
#[derive(Clone, Debug)]
pub struct BodyRestPlan {
    /// 基线骨架（输入，未被修改）。
    pub baseline: Skeleton,
    /// 重建后的 rest 局部姿态（骨架索引顺序）。
    pub locals: Vec<Transform>,
    /// 重建后的 rest 全局姿态。
    pub worlds: Vec<Transform>,
    /// 重算后的逆绑定矩阵 `IBM' = (B')⁻¹`，与 [`Self::worlds`] 同源。
    pub inverse_bind: Vec<Mat4>,
    /// 重建报告（含 `identity` / 段长账本 / 接地账本）。
    pub report: RestRebuildReport,
}

impl BodyRestPlan {
    /// 是否逐值恒等（没有骨被改、也没有接地平移）。
    pub fn is_identity(&self) -> bool {
        self.report.identity
    }

    /// 相对基线真正需要写盘的骨骼替换清单（骨名 + 新局部 TRS + **逐字段授权**），稳定序。
    ///
    /// 恒等路径返回空表 —— 上层据此短路，保证「没变就不碰字节」。
    ///
    /// 授权口径（唯一来源＝重建报告，不做值域猜测）：
    /// - `translation`：骨长通道命中（`bones_rescaled`）或根节点接地平移（`ground_shift_y != 0`
    ///   落在无父骨的骨上）；
    /// - `rotation`：骨旋转通道命中（`bones_rotated`，如肩斜的双侧锁骨）；
    /// - `scale`：rest 重建从不改缩放 → **永不授权**。
    ///
    /// 两道闸相乘才落盘：① 报告点名（重建的**意图**）；② 与基线逐 bit 不同（**效果**）。
    /// 只点名不落值（例如目标段长恰好等于基线）时不写 —— 重写一遍本身就是 1 ULP 噪声的来源。
    /// 未点名的骨压根不进清单，其节点 JSON 不会被碰，`translation/rotation/scale/matrix`
    /// 一律原样沿用输入 GLB（含"原本缺省则仍缺省"）。
    pub fn rest_replacements(&self) -> Vec<RestReplacement> {
        let rescaled: BTreeSet<&str> = self
            .report
            .bones_rescaled
            .iter()
            .map(String::as_str)
            .collect();
        let rotated: BTreeSet<&str> = self
            .report
            .bones_rotated
            .iter()
            .map(String::as_str)
            .collect();
        let grounded = self.report.ground_shift_y != 0.0;

        let mut out = Vec::new();
        for (i, bone) in self.baseline.bones().iter().enumerate() {
            let want = self.locals[i];
            let mut fields = TrsFieldMask::NONE;
            let length_hit =
                rescaled.contains(bone.name.as_str()) || (grounded && bone.parent.is_none());
            if length_hit && want.translation != bone.rest_local.translation {
                fields.translation = true;
            }
            if rotated.contains(bone.name.as_str()) && want.rotation != bone.rest_local.rotation {
                fields.rotation = true;
            }
            if fields.is_empty() {
                continue;
            }
            out.push(RestReplacement {
                bone: bone.name.clone(),
                local: want,
                fields,
            });
        }
        out
    }
}

fn same_transform(a: &Transform, b: &Transform) -> bool {
    a.translation == b.translation && a.rotation == b.rotation && a.scale == b.scale
}

/// 从 GLB 还原骨架：`skins[0].joints` 的顺序即骨骼索引顺序。
///
/// 返回 `(skeleton, joint_node_indices)`，`joint_node_indices[i]` 是第 `i` 根骨对应的
/// 节点下标。父子关系由 `nodes[*].children` 反推，允许 `joints` 不是拓扑序（内部补序）。
pub fn skeleton_from_glb(file: &GlbFile) -> Result<(Skeleton, Vec<usize>)> {
    let json = &file.json;
    let skin_count = json["skins"].as_array().map(|a| a.len()).unwrap_or(0);
    if skin_count == 0 {
        return Err(nh_core::Error::Gltf(
            "GLB 无 skin，无法还原骨架".to_string(),
        ));
    }
    let joints: Vec<usize> = json["skins"][0]["joints"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as usize).collect())
        .unwrap_or_default();
    if joints.is_empty() {
        return Err(nh_core::Error::Gltf("skin.joints 为空".to_string()));
    }

    // node → 关节序号（反查表），用于把 children 里的节点下标映射成骨索引
    let mut joint_of_node: BTreeMap<usize, usize> = BTreeMap::new();
    for (k, node) in joints.iter().enumerate() {
        joint_of_node.insert(*node, k);
    }

    // 父骨（骨索引）：某关节节点的父节点若也在关节集内，则它是本关节的父
    let mut parents: Vec<Option<usize>> = vec![None; joints.len()];
    let node_count = json["nodes"].as_array().map(|a| a.len()).unwrap_or(0);
    for p in 0..node_count {
        let Some(children) = json["nodes"][p]["children"].as_array() else {
            continue;
        };
        for c in children {
            let Some(c) = c.as_u64().map(|v| v as usize) else {
                continue;
            };
            if let (Some(&child_joint), Some(&parent_joint)) =
                (joint_of_node.get(&c), joint_of_node.get(&p))
            {
                parents[child_joint] = Some(parent_joint);
            }
        }
    }

    // 允许 joints 非拓扑序：反复扫描，父已就位才追加
    let mut skeleton = Skeleton::new("glb");
    let mut added: Vec<Option<usize>> = vec![None; joints.len()];
    let mut pending: Vec<usize> = (0..joints.len()).collect();
    while !pending.is_empty() {
        let mut deferred = Vec::new();
        let mut progressed = false;
        for k in pending {
            let parent = match parents[k] {
                None => None,
                Some(pk) => match added[pk] {
                    Some(idx) => Some(idx as u16),
                    None => {
                        deferred.push(k);
                        continue;
                    }
                },
            };
            let name = json["nodes"][joints[k]]["name"]
                .as_str()
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                return Err(nh_core::Error::Gltf(format!(
                    "joint 节点 {} 缺 name",
                    joints[k]
                )));
            }
            let rest_local = read_trs(&json["nodes"][joints[k]]);
            let idx = skeleton.add_bone(name, parent, rest_local)?;
            added[k] = Some(idx as usize);
            progressed = true;
        }
        if !progressed {
            return Err(nh_core::Error::Gltf(
                "skin.joints 父子关系成环或不自洽，无法还原骨架".to_string(),
            ));
        }
        pending = deferred;
    }

    Ok((skeleton, joints))
}

/// 生成重建方案（纯内存，不写盘）。
pub fn plan_body_rest(
    skeleton: &Skeleton,
    targets: &RestTargets,
    opts: &RestRebuildOptions,
) -> Result<BodyRestPlan> {
    let names: Vec<String> = skeleton.bones().iter().map(|b| b.name.clone()).collect();
    let parents: Vec<Option<usize>> = skeleton
        .bones()
        .iter()
        .map(|b| b.parent.map(|p| p as usize))
        .collect();
    let locals: Vec<Transform> = skeleton.bones().iter().map(|b| b.rest_local).collect();

    let out: RestRebuildOutput = rebuild_rest(&names, &parents, &locals, targets, opts)?;
    // 自洽复核：worlds 必须能由 locals 复现（防止重建内部改了却没刷新缓存）
    let worlds_check = compose_worlds(&out.locals, &parents)?;
    for (i, (a, b)) in out.worlds.iter().zip(worlds_check.iter()).enumerate() {
        if !same_transform(a, b) {
            return Err(nh_core::Error::Skeleton(format!(
                "rest 重建结果不自洽：worlds[{i}] 无法由 locals 复算"
            )));
        }
    }

    Ok(BodyRestPlan {
        baseline: skeleton.clone(),
        inverse_bind: out.inverse_bind(),
        worlds: out.worlds,
        locals: out.locals,
        report: out.report,
    })
}

/// 体型落地 report：把 rest 重建结果写到 GLB 后的账本。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyRestBakeReport {
    /// 重建是否逐值恒等（恒等时下面所有计数为 0）。
    pub identity: bool,
    /// 是否走了「恒等短路」——没有对文件做任何改写。
    pub short_circuit: bool,
    /// 被改写 rest 的骨骼
    pub bones_replaced: Vec<String>,
    /// 目标表里有、资产里没有的骨骼
    pub bones_missing: Vec<String>,
    /// 用 `matrix` 表达的节点（不改写）
    pub bones_skipped_matrix: Vec<String>,
    /// 重算绑定矩阵的关节数
    pub ibm_recomputed: usize,
    /// 被重蒙皮的顶点数
    pub positions_baked: usize,
    /// 无蒙皮权重、保持原位的顶点数
    pub positions_unskinned: usize,
    /// 无法烘焙的 primitive
    pub primitives_skipped: Vec<String>,
    /// 写盘后反读得到的 `max |B' · IBM' − I|`
    pub bind_error_max: f32,
    /// rest 重建报告（段长账本 / 接地账本 / 夹取记录）
    pub rebuild: RestRebuildReport,
}

impl BodyRestBakeReport {
    /// 是否零副作用（恒等 + 未改写任何字节）。
    pub fn is_noop(&self) -> bool {
        self.identity && self.short_circuit && self.bones_replaced.is_empty()
    }
}

/// **阶段 1 主入口**：把目标段长表 / 骨旋转表落到 GLB 的 rest 上。
///
/// 恒等路径（目标表为空或与基线等价）**不改写文件**，直接返回原文件副本并记
/// `short_circuit = true`，从而保证产物与输入逐字节相等（V10）。
pub fn apply_body_rest(
    file: &GlbFile,
    targets: &RestTargets,
    opts: &RestRebuildOptions,
) -> Result<(GlbFile, BodyRestBakeReport)> {
    let (skeleton, _) = skeleton_from_glb(file)?;
    let plan = plan_body_rest(&skeleton, targets, opts)?;

    let mut report = BodyRestBakeReport {
        identity: plan.is_identity(),
        rebuild: plan.report.clone(),
        ..Default::default()
    };

    let replacements = plan.rest_replacements();
    if replacements.is_empty() {
        // 恒等短路：一个字节都不碰（含 extras / accessor 顺序），V10 可精确断言
        report.short_circuit = true;
        return Ok((
            GlbFile {
                json: file.json.clone(),
                bin: file.bin.clone(),
                version: file.version,
            },
            report,
        ));
    }

    let (out, face) = bake_rest_replacements(file, &replacements)?;
    report.bones_replaced = face.bones_baked;
    report.bones_missing = face.bones_missing;
    report.bones_skipped_matrix = face.bones_skipped_matrix;
    report.ibm_recomputed = face.ibm_recomputed;
    report.positions_baked = face.positions_baked;
    report.positions_unskinned = face.positions_unskinned;
    report.primitives_skipped = face.primitives_skipped;
    report.bind_error_max = face.bind_error_max;
    Ok((out, report))
}

/// 编排用的 rest 落地入口：**只允许**在 `apply_body_shape` 之后、`apply_face_shape`
/// 之前调用（A 方案 C6「一次重建、一次重算、一次重蒙皮」）。
///
/// 语义约束：
/// - **面骨不在此平移**。面骨随 head 链 rest 变化产生的位移，由紧随其后的 face 烘焙
///   在同一套 B'·IBM 推导上完成；本函数若自己去动面骨，就会变成第二份 IBM 重算，
///   后执行者把前者的绑定矩阵覆盖掉（脸型回退 / 双倍位移）。
/// - 调用时机必须夹在「只写 morph 权重的 `apply_body_shape`」之后、「动顶点并重算 IBM 的
///   `apply_face_shape`」之前；两侧对调会让权重计算落在已被平移过的顶点语义上。
/// - 恒等路径（默认配方 / 空目标表）与 [`apply_body_rest`] 一样走恒等短路，
///   一个字节都不改写（V10 逐字节相等的前提）。
///
/// 实现体与 [`apply_body_rest`] 完全同源，本函数只是把「何时调」这件事写进名字和文档，
/// **禁止**另写一份「全局矩阵 → 顶点烘焙 → IBM 重算」。
pub fn apply_body_rest_before_face(
    file: &GlbFile,
    targets: &RestTargets,
    opts: &RestRebuildOptions,
) -> Result<(GlbFile, BodyRestBakeReport)> {
    apply_body_rest(file, targets, opts)
}

/// 直接吃体型配方：配方 → 落地层骨架通道 → rest 重建 → 写盘。
///
/// 与 [`apply_body_rest`] 同一条路径，只是多一层「参数 → 骨段」翻译（`nh_body::landing`）。
/// 默认配方（`BodyRecipe::new()`）必须走恒等短路。
pub fn apply_body_rest_recipe(
    file: &GlbFile,
    catalog: &BodyCatalog,
    recipe: &BodyRecipe,
    opts: &RestRebuildOptions,
) -> Result<(GlbFile, BodyRestBakeReport)> {
    let (skeleton, _) = skeleton_from_glb(file)?;
    let (targets, _landing) = nh_body::land_body_shape_targets(&skeleton, catalog, recipe);
    apply_body_rest(file, &targets, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_skeleton::mannequin_91;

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
    fn empty_targets_plan_is_bitwise_identity() {
        let sk = mannequin_91();
        let plan = plan_body_rest(&sk, &RestTargets::new(), &RestRebuildOptions::default())
            .expect("重建成功");
        let (_, _, locals) = rig(&sk);
        assert!(plan.is_identity(), "空表必须判定为恒等");
        assert!(
            plan.rest_replacements().is_empty(),
            "恒等路径不允许有改动骨"
        );
        assert_eq!(plan.locals.len(), locals.len());
        for (i, (a, b)) in plan.locals.iter().zip(locals.iter()).enumerate() {
            assert_eq!(a.translation, b.translation, "locals[{i}] 平移漂移");
            assert_eq!(a.rotation, b.rotation, "locals[{i}] 旋转漂移");
            assert_eq!(a.scale, b.scale, "locals[{i}] 缩放漂移");
        }
        // IBM 逐值相等（与骨架自身缓存同源）
        let want = sk.inverse_bind();
        assert_eq!(plan.inverse_bind.len(), want.len());
        for (i, (a, b)) in plan.inverse_bind.iter().zip(want.iter()).enumerate() {
            assert_eq!(a.to_cols_array(), b.to_cols_array(), "IBM[{i}] 漂移");
        }
        // rest 全局逐值相等
        let want_global = sk.rest_global();
        for (i, (a, b)) in plan.worlds.iter().zip(want_global.iter()).enumerate() {
            assert_eq!(a.translation, b.translation, "rest_global[{i}] 平移漂移");
            assert_eq!(a.rotation, b.rotation, "rest_global[{i}] 旋转漂移");
        }
    }

    #[test]
    fn explicit_baseline_targets_still_identity() {
        let sk = mannequin_91();
        let mut targets = RestTargets::new();
        for bone in ["foot_l", "foot_r", "head"] {
            let base = sk
                .find(bone)
                .map(|i| sk.bones()[i as usize].rest_local.translation.length())
                .expect("骨存在");
            targets.set_length(bone, base);
        }
        let plan = plan_body_rest(&sk, &targets, &RestRebuildOptions::default()).expect("重建成功");
        assert!(plan.is_identity(), "目标=基线必须仍判为恒等");
        assert!(plan.rest_replacements().is_empty());
        assert!(plan.report.lengths_clamped.is_empty());
    }

    #[test]
    fn calf_length_moves_only_shin_local_and_recomputes_ibm() {
        let sk = mannequin_91();
        let base = sk
            .find("foot_l")
            .map(|i| sk.bones()[i as usize].rest_local.translation.length())
            .expect("骨存在");
        let mut targets = RestTargets::new();
        targets.set_length("foot_l", base * 1.1);
        let plan = plan_body_rest(&sk, &targets, &RestRebuildOptions::default()).expect("重建成功");

        assert!(!plan.is_identity());
        assert_eq!(plan.report.bones_rescaled, vec!["foot_l".to_string()]);
        // 脚底接地（C3）会把根节点整体平移回 y=0，因此允许 `root` 出现在改动集里；
        // 除 `root` 之外的改动必须只有被点名的骨段。
        let changed: Vec<String> = plan
            .rest_replacements()
            .into_iter()
            .map(|r| r.bone)
            .collect();
        let non_root: Vec<String> = changed.iter().filter(|n| *n != "root").cloned().collect();
        assert_eq!(non_root, vec!["foot_l".to_string()], "只允许改胫骨段");
        if changed.iter().any(|n| n == "root") {
            // 根节点的位移必须精确等于接地补偿量，不允许有别的私货
            let ri = sk.find("root").expect("有 root") as usize;
            let dy = plan.locals[ri].translation.y - sk.bones()[ri].rest_local.translation.y;
            assert!(
                (dy - plan.report.ground_shift_y).abs() < 1e-5,
                "root 位移 {dy} 与接地补偿 {} 不符",
                plan.report.ground_shift_y
            );
            // 接地语义：脚底高度保持基线值（不抬离地面），不是强行归零到 y=0
            let before = plan.report.foot_y_before.expect("接地前脚底高度");
            let after = plan.report.foot_y_after.expect("接地后脚底高度");
            assert!(
                (after - before).abs() < 1e-5,
                "脚底高度漂移：before={before} after={after}"
            );
        }

        // 段长确实拉长 10%
        let i = sk.find("foot_l").unwrap() as usize;
        let new_len = plan.locals[i].translation.length();
        assert!((new_len - base * 1.1).abs() < 1e-6, "段长未按比例变化");

        // IBM 与新的 rest 全局同源
        for (k, ibm) in plan.inverse_bind.iter().enumerate() {
            let want = plan.worlds[k].inverse().to_mat4();
            assert_eq!(ibm.to_cols_array(), want.to_cols_array(), "IBM[{k}] 不同源");
        }
    }

    #[test]
    fn length_ratio_is_clamped_within_bounds() {
        let sk = mannequin_91();
        let base = sk
            .find("foot_l")
            .map(|i| sk.bones()[i as usize].rest_local.translation.length())
            .expect("骨存在");
        let mut targets = RestTargets::new();
        targets.set_length("foot_l", base * 2.0);
        let plan = plan_body_rest(&sk, &targets, &RestRebuildOptions::default()).expect("重建成功");
        let clamp = plan
            .report
            .lengths_clamped
            .iter()
            .find(|c| c.bone == "foot_l")
            .expect("超界必须被夹住并记账");
        assert!((clamp.applied_ratio - 1.20).abs() < 1e-6, "上限应为 1.20");
    }
}
