//! A 方案 G4：**体型 → 骨骼通道落地层**。
//!
//! 定位：把 `nh_body_*` 配方里的线性比例参数翻译成 [`RestTargets`]（目标骨长表 + 目标骨旋转表），
//! 交给 [`nh_skeleton::rebuild_rest`] 或 `nh_io` 的 rest 烘焙器消费。
//!
//! ## 与 M1 架构的关系（为什么这不违反「动画零影响」硬原则）
//!
//! M1 的硬原则不是「永远不许动骨」，而是「**不许在动画会覆盖的通道上表达体型**」：
//! 动画 track 会按分量覆写节点 TRS，所以写 `nodes[i].translation` 表达体长 → 一动回原形。
//! A 方案 R3 的做法是把它改成「**改 rest 本身**」：rest 改了、IBM 重算了、顶点重蒙皮了，
//! 动画再把骨写回 rest 时蒙皮退化为恒等，视觉上不会回弹。因此本模块产出的 `.translation`
//! **只承载新 rest**，不承载任何动画会被覆写的通道；`BodyOutput.translations` 仍然恒空、
//! `BodyRule` 仍然不含骨骼型算法 —— 原有护栏一字未改。
//!
//! ## 接入状态
//!
//! 本阶段**不接 `emit.rs`**：`land_body_shape()` 只在测试与显式调用路径上生效，
//! 现有导出行径逐字节不变（阶段 1 验收要求零行为变更）。
//!
//! ## 段长语义
//!
//! 骨长存在「子骨的 `rest_local.translation`」里：`calf_l` 的 translation 是
//! `thigh_l → calf_l` 的距离（股骨），所以「小腿长度」参数落的是 `foot_l`（膝→踝）。
//! [`LENGTH_CHANNELS`] 的注释按这个方向写，别按骨名望文生义。

use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use nh_skeleton::{bone_segment_length, Skeleton};

use crate::catalog::{BodyCatalog, BodyParam};
use crate::solve::BodyRecipe;

/// 线性比例通道的幅度：参数滑块 0.85 ~ 1.15 ↔ 段长比例 0.85 ~ 1.15。
///
/// 与 `BodyCatalog` 中长度类参数的 `min/max` 同源，改这里必须同步改参数表。
pub const LENGTH_AMPLITUDE: f32 = 0.15;

/// 骨旋转通道的幅度上限（弧度，约 6°）。肩斜拉到端点时的骨轴偏转量。
pub const ROTATION_AMPLITUDE_DEG: f32 = 6.0;

/// 骨长通道表：参数 id → 该参数伸缩的**骨段**（骨名 = 该段长所在的子骨）。
///
/// | 参数 | 落点骨段（子骨名） | 说明 |
/// | --- | --- | --- |
/// | `leg_length` | `calf_l/r` + `foot_l/r` | 整腿 = 股骨 + 胫骨 |
/// | `calf_length` | `foot_l/r` | 仅膝→踝 |
/// | `torso_length` | `spine_01/02/03` | 骨盆→胸→颈根 |
/// | `neck_length` | `neck_01` + `head` | 颈根→颈→头根 |
/// | `upper_arm_length` | `lowerarm_l/r` | 肩→肘（上臂） |
/// | `arm_span` | `lowerarm_l/r` + `hand_l/r` | 上臂 + 前臂（不含指骨） |
pub const LENGTH_CHANNELS: [(&str, &[&str]); 6] = [
    ("leg_length", &["calf_l", "calf_r", "foot_l", "foot_r"]),
    ("calf_length", &["foot_l", "foot_r"]),
    ("torso_length", &["spine_01", "spine_02", "spine_03"]),
    ("neck_length", &["neck_01", "head"]),
    ("upper_arm_length", &["lowerarm_l", "lowerarm_r"]),
    (
        "arm_span",
        &["lowerarm_l", "lowerarm_r", "hand_l", "hand_r"],
    ),
];

/// 骨旋转通道表：参数 id → （骨名，绕父空间轴，左右镜像符号）。
///
/// 目前只开放 `shoulder_slope`：肩线上下倾斜（正值 = 抬肩，负值 = 溜肩）。
/// 轴向取父空间 **Z**（人形 rig 的前向轴），右侧取反实现左右镜像。
pub const ROTATION_CHANNELS: [(&str, &[(&str, f32)]); 1] = [(
    "shoulder_slope",
    &[("clavicle_l", 1.0), ("clavicle_r", -1.0)],
)];

/// 单个参数落到骨上的明细（报告用）。
#[derive(Clone, Debug, PartialEq)]
pub struct LandedParam {
    pub id: String,
    /// 配方里实际生效的值（夹到参数域内）。
    pub value: f32,
    /// 归一化系数：`-1`=参数下界，`0`=默认值，`+1`=上界。
    pub factor: f32,
    /// 段长 / 旋转比例（`1.0` = 不动）。
    pub ratio: f32,
    /// 本参数命中的骨（稳定序）。
    pub bones: Vec<String>,
    /// 骨段基线长度（米，仅骨长通道有值；旋转通道为空）。
    pub baseline: Vec<f32>,
}

impl LandedParam {
    pub fn is_noop(&self) -> bool {
        self.bones.is_empty() || (self.ratio - 1.0).abs() < 1e-9
    }
}

/// 落地结果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyBoneLanding {
    /// 可直接喂给 `nh_skeleton::rebuild_rest` 的目标表。
    pub lengths: BTreeMap<String, f32>,
    /// 可直接喂给 `nh_skeleton::rebuild_rest` 的目标旋转表。
    pub rotations: BTreeMap<String, Quat>,
    /// 逐参数明细。
    pub params: Vec<LandedParam>,
    /// 骨架里找不到的骨（配方正确但资产骨架命名不一致时会出现）。
    pub bones_missing: Vec<String>,
    /// 配方里参数表不认识的 id。
    pub unknown_params: Vec<String>,
    /// 被同一根骨多次命中时的最后一次覆盖记录（合并不做叠加，避免超调）。
    pub overwritten: Vec<String>,
    /// 人读说明。
    pub notes: Vec<String>,
}

impl BodyBoneLanding {
    /// 是否完全不改 rest（默认配方的期望结果）。
    pub fn is_identity(&self) -> bool {
        self.lengths.is_empty() && self.rotations.is_empty()
    }

    /// 被命中的全部骨名（稳定序）。
    pub fn touched_bones(&self) -> Vec<String> {
        let mut v: Vec<String> = self.lengths.keys().cloned().collect();
        v.extend(self.rotations.keys().cloned());
        v.sort();
        v.dedup();
        v
    }
}

/// 参数在配方中的生效值（缺省取参数表默认值）。
pub fn effective_value(param: &BodyParam, recipe: &BodyRecipe) -> f32 {
    param.clamp(recipe.get(param.id).unwrap_or(param.default))
}

/// **G4 主入口**：把体型配方翻译成骨长 / 骨旋转目标表。
///
/// - 恒等保证：默认配方下所有线性参数 `factor == 0` → `ratio == 1.0` → 目标表为空，
///   于是上游 rest 重建走恒等路径，产物与改造前逐值相等。
/// - 不写任何 `BodyOutput` 字段，不触碰 `emit.rs`。
/// - 同一根骨被多个参数命中时**后写覆盖**（不做乘法叠加）：多参数叠加会让段长
///   两次趋近边界（如 `leg_length` + `calf_length` 同向拉长），违反 A 方案 C2 的有界性直觉。
pub fn land_body_shape(
    skeleton: &Skeleton,
    catalog: &BodyCatalog,
    recipe: &BodyRecipe,
) -> BodyBoneLanding {
    let mut out = BodyBoneLanding {
        unknown_params: recipe.unknown(catalog),
        ..Default::default()
    };
    out.unknown_params.sort();

    // 参数按参数表顺序处理，保证同骨覆盖顺序可预期
    for param in &catalog.params {
        let Some((_, bones)) = LENGTH_CHANNELS.iter().find(|(id, _)| *id == param.id) else {
            if let Some((_, spec)) = ROTATION_CHANNELS.iter().find(|(id, _)| *id == param.id) {
                land_rotation(param, recipe, skeleton, spec, &mut out);
            }
            continue;
        };
        land_length(param, recipe, skeleton, bones, &mut out);
    }

    // 旋转通道里没在参数表出现的骨也要能报告缺失
    out.bones_missing.sort();
    out.bones_missing.dedup();
    out.overwritten.sort();
    out.overwritten.dedup();
    out
}

fn land_length(
    param: &BodyParam,
    recipe: &BodyRecipe,
    skeleton: &Skeleton,
    bones: &[&str],
    out: &mut BodyBoneLanding,
) {
    let value = effective_value(param, recipe);
    let factor = param.blend_factor(value);
    let ratio = 1.0 + factor * LENGTH_AMPLITUDE;
    let mut landed = LandedParam {
        id: param.id.to_string(),
        value,
        factor,
        ratio,
        bones: Vec::new(),
        baseline: Vec::new(),
    };
    if (ratio - 1.0).abs() > 1e-9 {
        for bone in bones {
            match bone_segment_length(skeleton, bone) {
                Some(base) if base > 1e-6 => {
                    let target = base * ratio;
                    if out.lengths.insert((*bone).to_string(), target).is_some() {
                        out.overwritten.push((*bone).to_string());
                    }
                    landed.bones.push((*bone).to_string());
                    landed.baseline.push(base);
                }
                Some(_) => out.bones_missing.push((*bone).to_string()),
                None => out.bones_missing.push((*bone).to_string()),
            }
        }
    }
    out.params.push(landed);
}

fn land_rotation(
    param: &BodyParam,
    recipe: &BodyRecipe,
    skeleton: &Skeleton,
    spec: &[(&str, f32)],
    out: &mut BodyBoneLanding,
) {
    let value = effective_value(param, recipe);
    let factor = param.blend_factor(value);
    let angle = factor * ROTATION_AMPLITUDE_DEG.to_radians();
    let mut landed = LandedParam {
        id: param.id.to_string(),
        value,
        factor,
        ratio: 1.0,
        bones: Vec::new(),
        baseline: Vec::new(),
    };
    if angle.abs() > 1e-9 {
        for (bone, sign) in spec {
            if skeleton.find(bone).is_none() {
                out.bones_missing.push((*bone).to_string());
                continue;
            }
            let delta = Quat::from_axis_angle(Vec3::Z, angle * sign);
            if out.rotations.insert((*bone).to_string(), delta).is_some() {
                out.overwritten.push((*bone).to_string());
            }
            landed.bones.push((*bone).to_string());
        }
    }
    out.params.push(landed);
}

/// 便利封装：直接产出 `nh_skeleton::RestTargets`。
pub fn land_body_shape_targets(
    skeleton: &Skeleton,
    catalog: &BodyCatalog,
    recipe: &BodyRecipe,
) -> (nh_skeleton::RestTargets, BodyBoneLanding) {
    let landing = land_body_shape(skeleton, catalog, recipe);
    let mut targets = nh_skeleton::RestTargets::new();
    targets.lengths = landing.lengths.clone();
    targets.rotations = landing.rotations.clone();
    (targets, landing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_skeleton::mannequin_91;

    fn catalog() -> BodyCatalog {
        BodyCatalog::default_human()
    }

    #[test]
    fn default_recipe_is_identity() {
        let sk = mannequin_91();
        let landing = land_body_shape(&sk, &catalog(), &BodyRecipe::new());
        assert!(landing.is_identity(), "默认配方必须不改任何骨");
        assert!(landing.lengths.is_empty());
        assert!(landing.rotations.is_empty());
        assert!(landing.touched_bones().is_empty());
        // 每个长度参数都必须出现在明细里，且 factor 为 0
        for (id, _) in LENGTH_CHANNELS {
            let p = landing
                .params
                .iter()
                .find(|p| p.id == id)
                .unwrap_or_else(|| panic!("{id} 必须出现在落地明细里"));
            assert_eq!(p.factor, 0.0, "{id} 默认值必须落在中性点");
        }
    }

    #[test]
    fn calf_length_scales_only_shin() {
        let sk = mannequin_91();
        let mut recipe = BodyRecipe::new();
        recipe.set("calf_length", 1.15);
        let landing = land_body_shape(&sk, &catalog(), &recipe);
        assert!(landing.rotations.is_empty());
        assert_eq!(
            landing.touched_bones(),
            vec!["foot_l".to_string(), "foot_r".to_string()],
            "小腿参数只允许动膝→踝段（段长存在 foot_l/r 里）"
        );
        let base = bone_segment_length(&sk, "foot_l").unwrap();
        assert!((landing.lengths["foot_l"] - base * 1.15).abs() < 1e-5);
    }

    #[test]
    fn ratio_tracks_param_domain_endpoints() {
        let sk = mannequin_91();
        let c = catalog();
        for (id, bones) in LENGTH_CHANNELS {
            let param = c.param(id).expect("参数存在");
            let mut recipe = BodyRecipe::new();
            recipe.set(id, param.max);
            let hi = land_body_shape(&sk, &c, &recipe);
            let ratio_hi = hi.lengths[bones[0]] / bone_segment_length(&sk, bones[0]).unwrap();
            assert!(
                (ratio_hi - 1.0 - LENGTH_AMPLITUDE).abs() < 1e-5,
                "{id} 上界比例不符"
            );

            recipe.set(id, param.min);
            let lo = land_body_shape(&sk, &c, &recipe);
            let ratio_lo = lo.lengths[bones[0]] / bone_segment_length(&sk, bones[0]).unwrap();
            assert!(
                (ratio_lo - 1.0 + LENGTH_AMPLITUDE).abs() < 1e-5,
                "{id} 下界比例不符"
            );
        }
    }

    #[test]
    fn clamps_out_of_domain_and_reports_unknown() {
        let sk = mannequin_91();
        let mut recipe = BodyRecipe::new();
        recipe.set("leg_length", 9.9);
        recipe.set("no_such_param", 1.0);
        let landing = land_body_shape(&sk, &catalog(), &recipe);
        assert_eq!(landing.unknown_params, vec!["no_such_param".to_string()]);
        let base = bone_segment_length(&sk, "calf_l").unwrap();
        assert!(
            (landing.lengths["calf_l"] - base * 1.15).abs() < 1e-5,
            "超域值必须先夹到参数域再翻译"
        );
    }

    #[test]
    fn shoulder_slope_uses_rotation_channel_mirrored() {
        let sk = mannequin_91();
        let mut recipe = BodyRecipe::new();
        recipe.set("shoulder_slope", 1.0);
        let landing = land_body_shape(&sk, &catalog(), &recipe);
        assert!(landing.lengths.is_empty(), "肩斜不得改段长");
        assert_eq!(landing.rotations.len(), 2);
        let l = landing.rotations["clavicle_l"];
        let r = landing.rotations["clavicle_r"];
        let angle_of = |q: Quat| 2.0 * q.w.clamp(-1.0, 1.0).acos();
        assert!((angle_of(l) - angle_of(r)).abs() < 1e-5, "左右镜像必须等幅");
        assert!(
            (angle_of(l) - ROTATION_AMPLITUDE_DEG.to_radians()).abs() < 1e-5,
            "端点幅度必须等于通道幅度"
        );
        // 轴相反 → 四元数 z 分量符号相反
        assert!((l.z + r.z).abs() < 1e-6);
    }

    #[test]
    fn all_length_channels_exist_on_mannequin() {
        let sk = mannequin_91();
        let c = catalog();
        for (id, bones) in LENGTH_CHANNELS {
            let param = c.param(id).unwrap_or_else(|| panic!("{id} 必须在参数表里"));
            let mut recipe = BodyRecipe::new();
            recipe.set(id, param.max);
            let landing = land_body_shape(&sk, &c, &recipe);
            assert!(
                landing.bones_missing.is_empty(),
                "{id} 引用了 mannequin_91 不存在的骨：{:?}",
                landing.bones_missing
            );
            for b in bones {
                assert!(landing.lengths.contains_key(*b), "{id} 未落 {b}");
            }
        }
    }

    #[test]
    fn targets_wrapper_matches_landing() {
        let sk = mannequin_91();
        let mut recipe = BodyRecipe::new();
        recipe.set("torso_length", 0.9);
        recipe.set("shoulder_slope", -0.5);
        let (targets, landing) = land_body_shape_targets(&sk, &catalog(), &recipe);
        assert_eq!(targets.lengths, landing.lengths);
        assert_eq!(targets.rotations, landing.rotations);
        assert!(!targets.is_empty());
    }
}
