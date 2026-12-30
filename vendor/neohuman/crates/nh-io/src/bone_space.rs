//! 骨骼局部坐标系统一：把资产的**静止姿态**重挂到项目统一的 91 骨约定上。
//!
//! ## 为什么需要它
//!
//! 项目里的两套基座（`assets/default_male_wardrobe.glb`、`assets/female_base.glb`）
//! 与 UE 的 `TwinSword_*` 动作包共用同一套骨架约定：**骨向是本地 +X，左右镜像骨是 −X**。
//! 但 `female_base_tifa_master.glb` 是 Tifa 原生 Blender 骨架，骨向是本地 +Y——两边
//! 「骨名/层级/数量」一模一样，**局部坐标系却差 90°～180°**（实测 43/91 根骨的世界静止
//! 朝向差 >45°：脊柱/四肢 ≈90°，手 122°、脚 157°、面部 120–180°；手指/扭转/IK 骨为 0°）。
//!
//! 后果是动作合并（`asset3d` 的 `merge_animations`）在**骨骼局部空间**做重定向：
//! 旋转按 `q' = R_base · (R_src⁻¹ · q)`、位移以首帧锚定后只加常量。这套式子只在
//! 「两边局部轴语义一致」时成立。男性基座与动作源同为 +X 约定 → 结果正确；
//! Tifa 基座是 +Y 约定 → 旋转被套到错误的解剖轴上、位移方向也没换坐标系，
//! 于是同一批动作「男性符合要求、女性不符合」。
//!
//! 本模块把任意资产的骨骼**世界静止朝向**对齐到 [`CANONICAL_JOINT_FRAMES`]
//! （从 `assets/female_base.glb` 导出，与男性基座逐骨一致），做法是：
//!
//! 1. 记下每根骨原来的**世界位置**（骨长/姿态不变，网格不动）；
//! 2. 把每根骨的世界旋转换成参考朝向；
//! 3. 由「新父世界 × 新世界」反解出新的局部 TRS 写回节点；
//! 4. 按新的绑定世界矩阵重算 `inverseBindMatrices`。
//!
//! 静止姿态下 `boneWorld × IBM = I`，所以**网格一个顶点都不动**、权重不动、
//! 形态键不动；变的只有骨骼的局部轴向（以及 Blender 里看到的 bone roll）。
//! 对齐后 `W_female⁻¹ · W_male ≈ I`，动作合并的局部空间重定向就与男性基座等价。
//!
//! ## 边界
//!
//! - 只在资产**没有动画通道**时执行：已有动画是按旧轴向写的，改轴向会把它写坏。
//! - 参考表里没有的骨保持原朝向（记 `missing`），绝不让未知骨被拧到随机方向。
//! - 已对齐的资产（男性基座、`female_base.glb`）返回原文件，逐字节不变。
//! - 只改骨架，不碰网格 / 材质 / 贴图 / 形态键 / 权重。

use std::collections::HashMap;

use glam::{Mat4, Quat};
use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::glb::GlbFile;

/// 项目统一骨架约定：`(骨名, 世界静止旋转四元数 x,y,z,w)`。
///
/// 直接取自 `assets/female_base.glb`（同拓扑女性基座）；它与
/// `assets/default_male_wardrobe.glb`、`assets/default_male_mote3_facefix.glb`
/// 的 91 根骨世界朝**逐骨 0.0° 一致**，所以三个资产共用这一张表。
/// 改了基座骨骼朝向就要重新生成；`canonical_frames_match_female_base` 单测会拦住漂移。
#[rustfmt::skip]
#[allow(clippy::excessive_precision)] // 表是按 f64 生成、再落成 f32 的，多打一位是为了可追溯
pub const CANONICAL_JOINT_FRAMES: [(&str, [f32; 4]); 91] = [
    ("pelvis", [-0.4990905, -0.5009079, 0.4990903, 0.5009080]),
    ("spine_01", [-0.4668672, -0.5310696, 0.4668669, 0.5310699]),
    ("spine_02", [-0.5283691, -0.4699215, 0.5283687, 0.4699217]),
    ("spine_03", [-0.5396105, -0.4569690, 0.5396101, 0.4569692]),
    ("clavicle_l", [-0.6995261, 0.2201459, 0.1032624, 0.6719642]),
    ("upperarm_l", [-0.6526241, 0.2965493, -0.2964991, 0.6310535]),
    ("lowerarm_l", [-0.7431293, 0.1742057, -0.3324837, 0.5539547]),
    ("hand_l", [-0.9180512, 0.3610053, -0.1621696, -0.0236282]),
    ("index_01_l", [-0.8985371, 0.4325978, -0.0513322, -0.0534352]),
    ("index_02_l", [-0.8911171, 0.4484728, -0.0559318, -0.0406705]),
    ("index_03_l", [-0.9251259, 0.3721450, -0.0641200, -0.0392277]),
    ("middle_01_l", [-0.8753354, 0.4700702, -0.0795213, 0.0806122]),
    ("middle_02_l", [-0.8845464, 0.4562476, -0.0766643, 0.0594848]),
    ("middle_03_l", [-0.9397867, 0.3311762, -0.0502270, 0.0678276]),
    ("pinky_01_l", [-0.8923971, 0.4311347, 0.0863870, -0.1014277]),
    ("pinky_02_l", [-0.8894299, 0.4395676, 0.0892846, -0.0878809]),
    ("pinky_03_l", [-0.8882867, 0.4445894, 0.0568106, -0.1002973]),
    ("ring_01_l", [-0.8769610, 0.4796331, -0.0001917, -0.0298557]),
    ("ring_02_l", [-0.8858759, 0.4634819, 0.0092127, -0.0179875]),
    ("ring_03_l", [-0.9322197, 0.3605147, -0.0119991, -0.0291817]),
    ("thumb_01_l", [-0.7293842, 0.1614827, -0.5954954, 0.2954779]),
    ("thumb_02_l", [-0.7027492, 0.2429894, -0.5486051, 0.3822723]),
    ("thumb_03_l", [-0.7154944, 0.1546410, -0.5930579, 0.3353152]),
    ("lowerarm_twist_01_l", [-0.7431295, 0.1742056, -0.3324837, 0.5539545]),
    ("upperarm_twist_01_l", [-0.6526241, 0.2965493, -0.2964991, 0.6310535]),
    ("neck_01", [-0.4352061, -0.5573110, 0.4352058, 0.5573114]),
    ("head", [-0.5057325, -0.4942010, 0.5057321, 0.4942014]),
    ("face_root", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_jaw", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_tongue_01", [-0.5057320, -0.4942015, 0.5057322, 0.4942013]),
    ("face_tongue_02", [-0.5057309, -0.4942026, 0.5057311, 0.4942024]),
    ("face_brow_l", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_brow_r", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_eye_l", [-0.5057325, -0.4942009, 0.5057327, 0.4942008]),
    ("face_lid_upper_l", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_lid_lower_l", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_eye_r", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_lid_upper_r", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_lid_lower_r", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_cheek_l", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_cheek_r", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_nose", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_lip_upper_l", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_lip_upper_r", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_lip_lower_l", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_lip_lower_r", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_lip_corner_l", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_lip_corner_r", [-0.5057322, -0.4942013, 0.5057324, 0.4942012]),
    ("face_ear_l", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("face_ear_r", [-0.5057326, -0.4942009, 0.5057328, 0.4942007]),
    ("clavicle_r", [0.6719641, -0.1032621, 0.2201462, 0.6995262]),
    ("upperarm_r", [0.6310544, 0.2964976, 0.2965479, 0.6526246]),
    ("lowerarm_r", [0.5539546, 0.3324837, 0.1742056, 0.7431294]),
    ("hand_r", [-0.0236283, 0.1621696, 0.3610052, 0.9180512]),
    ("index_01_r", [-0.0534357, 0.0513328, 0.4325983, 0.8985367]),
    ("index_02_r", [-0.0406707, 0.0559325, 0.4484718, 0.8911176]),
    ("index_03_r", [-0.0392282, 0.0641210, 0.3721456, 0.9251256]),
    ("middle_01_r", [0.0806120, 0.0795213, 0.4700701, 0.8753354]),
    ("middle_02_r", [0.0594846, 0.0766644, 0.4562484, 0.8845459]),
    ("middle_03_r", [0.0678274, 0.0502272, 0.3311773, 0.9397863]),
    ("pinky_01_r", [-0.1014281, -0.0863864, 0.4311347, 0.8923971]),
    ("pinky_02_r", [-0.0878815, -0.0892838, 0.4395680, 0.8894297]),
    ("pinky_03_r", [-0.1002976, -0.0568103, 0.4445897, 0.8882865]),
    ("ring_01_r", [-0.0298557, 0.0001915, 0.4796332, 0.8769610]),
    ("ring_02_r", [-0.0179875, -0.0092130, 0.4634825, 0.8858756]),
    ("ring_03_r", [-0.0291819, 0.0119991, 0.3605140, 0.9322200]),
    ("thumb_01_r", [0.2954781, 0.5954953, 0.1614828, 0.7293843]),
    ("thumb_02_r", [0.3822716, 0.5486048, 0.2429897, 0.7027497]),
    ("thumb_03_r", [0.3353148, 0.5930577, 0.1546411, 0.7154947]),
    ("lowerarm_twist_01_r", [0.4626965, 0.3096844, 0.2121053, 0.8031307]),
    ("upperarm_twist_01_r", [0.5084551, 0.2406440, 0.3434301, 0.7520769]),
    ("thigh_l", [-0.3646431, -0.4459852, 0.6276107, 0.5236768]),
    ("calf_l", [-0.3715744, -0.4891066, 0.5624053, 0.5535408]),
    ("foot_l", [-0.4261176, -0.4470949, 0.5848916, 0.5257678]),
    ("ball_l", [0.0250048, -0.6170642, 0.0289160, 0.7859837]),
    ("calf_twist_01_l", [-0.3651960, -0.4914087, 0.5602639, 0.5579013]),
    ("thigh_twist_01_l", [-0.3888721, -0.4754267, 0.6054798, 0.5061049]),
    ("thigh_r", [0.5292576, -0.6225622, -0.4466173, 0.3644663]),
    ("calf_r", [0.5587914, -0.5569816, -0.4893733, 0.3715339]),
    ("foot_r", [0.5313930, -0.5798533, -0.4471635, 0.4259535]),
    ("ball_r", [0.7862741, -0.0213697, -0.6169951, -0.0251687]),
    ("calf_twist_01_r", [0.5631089, -0.5548005, -0.4917013, 0.3651501]),
    ("thigh_twist_01_r", [0.5116846, -0.6004034, -0.4758196, 0.3889605]),
    ("ik_foot_root", [-0.7071068, 0.0, 0.0, 0.7071068]),
    ("ik_foot_l", [-0.4815506, -0.4953344, 0.5119147, 0.5105842]),
    ("ik_foot_r", [-0.5105836, 0.5119152, 0.4953350, -0.4815501]),
    ("ik_hand_root", [-0.7071068, 0.0, 0.0, 0.7071068]),
    ("ik_hand_gun", [-0.0423876, 0.2259879, 0.3243338, 0.9175731]),
    ("ik_hand_l", [-0.9175732, 0.3243339, -0.2259874, -0.0423871]),
    ("ik_hand_r", [-0.0423874, 0.2259879, 0.3243339, 0.9175730]),
    ("root", [0.0, 0.0, 0.0, 1.0]),
];

/// 对齐回执（配方 / 界面 / 命令行走同一份）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoneSpaceReport {
    /// 参与比对的骨（skin.joints 数）。
    pub joints: usize,
    /// 轴向真的变了的骨数。
    pub changed_joints: usize,
    /// 参考表里找不到、保持原样的骨数。
    pub missing_joints: usize,
    /// 单根骨的最大轴向变化（度）。
    pub max_shift_deg: f32,
    /// 是否写了新骨架。`false` 时返回的是原文件（逐字节不变）。
    pub changed: bool,
    /// 跳过原因（例如资产带动画通道）。
    pub skipped: Option<String>,
}

impl BoneSpaceReport {
    /// 一行回执。
    pub fn summary(&self) -> String {
        if let Some(reason) = &self.skipped {
            return format!("骨骼轴向未统一：{reason}");
        }
        if !self.changed {
            return format!("骨骼轴向已是项目约定（{} 根骨，未改动）", self.joints);
        }
        let mut text = format!(
            "骨骼轴向已统一：{} 根骨对齐项目 91 骨约定（最大 {:.1}°）",
            self.changed_joints, self.max_shift_deg
        );
        if self.missing_joints > 0 {
            text.push_str(&format!(
                "，{} 根骨不在参考表里已保持原样",
                self.missing_joints
            ));
        }
        text
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": "nh-bone-space/1",
            "joints": self.joints,
            "changed_joints": self.changed_joints,
            "missing_joints": self.missing_joints,
            "max_shift_deg": (self.max_shift_deg * 10.0).round() / 10.0,
            "changed": self.changed,
            "skipped": self.skipped,
        })
    }
}

/// 小于这个角度的差异当作「已对齐」：f32 资产与参考表的四舍五入本来就有 ~0.1° 残差，
/// 真需要换约定的骨至少差 90° 量级，用 0.5° 判据既能保住「已对齐资产逐字节不变」，
/// 又不会漏掉真正需要换轴的骨。
const FRAME_EPS_DEG: f32 = 0.5;

/// 项目 91 骨约定的 schema 标记。
pub const BONE_SPACE_SCHEMA: &str = "nh-bone-space/1";

/// 把**内存里的骨架**静止朝向对齐到同一张 [`CANONICAL_JOINT_FRAMES`] 表。
///
/// 与 [`align_bone_frames`] 同一个判据与同一张参考表，但作用在导入后的 [`Skeleton`] 上：
/// 预览与工作台的骨骼驱动参数（捏脸 34 项、表情通道）都按**局部轴**叠加偏移，
/// Tifa 原生骨架的面部骨局部轴与项目约定差 120–180°，同一个「眼位 +3.5mm 局部 Y」
/// 在女性基座上会被转到错误方向（往眼窝里/往侧面），表现就是「眼球没跟着动」。
/// 载入时先把静止基对齐，后续所有骨骼偏移都按项目轴向生效，与男性基座一致。
///
/// 只改骨骼静止朝向，**骨位置逐字节保留**（平移取原世界位置）；已对齐的骨架不改动。
pub fn align_skeleton_frames(skeleton: &mut nh_skeleton::Skeleton) -> Result<BoneSpaceReport> {
    let lookup: HashMap<&str, Quat> = CANONICAL_JOINT_FRAMES
        .iter()
        .filter(|(_, quat)| quat.iter().all(|v| v.is_finite()))
        .map(|(name, quat)| (*name, Quat::from_xyzw(quat[0], quat[1], quat[2], quat[3])))
        .collect();
    let bones = skeleton.bones();
    let mut report = BoneSpaceReport {
        joints: bones.len(),
        ..Default::default()
    };
    if bones.is_empty() {
        report.skipped = Some("骨架为空".to_string());
        return Ok(report);
    }
    let worlds = skeleton.rest_global().to_vec();
    let mut desired = worlds.clone();
    let mut changed = 0usize;
    let mut missing = 0usize;
    let mut max_shift = 0.0f32;
    for (index, bone) in bones.iter().enumerate() {
        let Some(&target) = lookup.get(bone.name.as_str()) else {
            missing += 1;
            continue;
        };
        let shift = worlds[index].rotation.angle_between(target).to_degrees();
        if shift <= FRAME_EPS_DEG {
            continue;
        }
        changed += 1;
        max_shift = max_shift.max(shift);
        desired[index] = nh_core::Transform {
            rotation: target.normalize(),
            ..worlds[index]
        };
    }
    report.changed_joints = changed;
    report.missing_joints = missing;
    report.max_shift_deg = max_shift;
    if changed == 0 {
        return Ok(report);
    }
    let mut locals = Vec::with_capacity(bones.len());
    for (index, bone) in bones.iter().enumerate() {
        let parent_world = bone
            .parent
            .map(|parent| desired[parent as usize])
            .unwrap_or(nh_core::Transform::IDENTITY);
        locals.push(parent_world.inverse().composed(&desired[index]));
    }
    skeleton.replace_rest_locals(&locals)?;
    report.changed = true;
    Ok(report)
}

/// 把资产的骨骼静止朝向对齐到项目统一约定。
///
/// `file` 按值传入：已对齐（或无骨可对）时原样返回，不做无谓的 JSON/BIN 重写。
pub fn align_bone_frames(file: GlbFile) -> Result<(GlbFile, BoneSpaceReport)> {
    let reference: Vec<(&str, [f32; 4])> = CANONICAL_JOINT_FRAMES
        .iter()
        .map(|(name, quat)| (*name, *quat))
        .collect();
    align_to_reference(file, &reference)
}

/// 对齐到自定义参考表（单测用；生产走 [`align_bone_frames`]）。
pub fn align_to_reference(
    file: GlbFile,
    reference: &[(&str, [f32; 4])],
) -> Result<(GlbFile, BoneSpaceReport)> {
    let mut report = BoneSpaceReport {
        joints: file.array("skins").first().map_or(0, |skin| {
            skin["joints"].as_array().map(Vec::len).unwrap_or(0)
        }),
        ..Default::default()
    };
    if report.joints == 0 {
        report.skipped = Some("资产没有 skin，没有可对齐的骨骼".to_string());
        return Ok((file, report));
    }
    if !file.array("animations").is_empty() {
        report.skipped = Some("资产带动画通道，改轴向会写坏现有动画".to_string());
        return Ok((file, report));
    }

    let lookup: HashMap<&str, Quat> = reference
        .iter()
        .filter(|(_, quat)| quat.iter().all(|v| v.is_finite()))
        .map(|(name, quat)| (*name, Quat::from_xyzw(quat[0], quat[1], quat[2], quat[3])))
        .collect();

    let mut file = file;
    let joint_indices: Vec<usize> = file
        .array("skins")
        .iter()
        .flat_map(|skin| {
            skin["joints"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .map(|index| index as usize)
                .collect::<Vec<_>>()
        })
        .collect();
    if joint_indices.is_empty() {
        report.skipped = Some("skin.joints 为空".to_string());
        return Ok((file, report));
    }

    let (worlds, parents) = world_matrices(&file.json)?;
    let node_count = worlds.len();
    let mut desired = worlds.clone();
    let mut changed = 0usize;
    let mut missing = 0usize;
    let mut max_shift = 0.0f32;
    for &joint in &joint_indices {
        if joint >= node_count {
            missing += 1;
            continue;
        }
        let Some(name) = file.json["nodes"][joint]["name"].as_str() else {
            missing += 1;
            continue;
        };
        let Some(&target) = lookup.get(name) else {
            missing += 1;
            continue;
        };
        let (scale, rotation, translation) = worlds[joint].to_scale_rotation_translation();
        let shift = rotation.angle_between(target).to_degrees();
        if shift <= FRAME_EPS_DEG {
            continue;
        }
        changed += 1;
        max_shift = max_shift.max(shift);
        desired[joint] =
            Mat4::from_scale_rotation_translation(scale, target.normalize(), translation);
    }

    report.changed_joints = changed;
    report.missing_joints = missing;
    report.max_shift_deg = max_shift;
    if changed == 0 {
        return Ok((file, report));
    }

    // 有了目标世界矩阵，按「父先子后」重算局部 TRS 并写回。
    let order = topological_order(&parents)?;
    for &node in &order {
        let parent_world = parents[node]
            .map(|parent| desired[parent])
            .unwrap_or(Mat4::IDENTITY);
        // 父节点的世界矩阵已在 desired 里更新；用逆矩阵把目标世界变换换回局部。
        let local = parent_world.inverse() * desired[node];
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        if let Some(object) = file.json["nodes"][node].as_object_mut() {
            object.remove("matrix");
            object.insert(
                "translation".into(),
                json!([translation.x, translation.y, translation.z]),
            );
            object.insert(
                "rotation".into(),
                json!([rotation.x, rotation.y, rotation.z, rotation.w]),
            );
            object.insert("scale".into(), json!([scale.x, scale.y, scale.z]));
        }
    }

    // 绑定矩阵按新的静止世界矩阵重算：静止时 boneWorld × IBM = I，网格顶点不动。
    let mut ibm_writes: Vec<(usize, Vec<f32>)> = Vec::new();
    for skin in file.json["skins"].as_array().into_iter().flatten() {
        let Some(accessor) = skin["inverseBindMatrices"].as_u64() else {
            continue;
        };
        let joints: Vec<usize> = skin["joints"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .map(|index| index as usize)
            .collect();
        if joints.is_empty() {
            continue;
        }
        let mut data = Vec::with_capacity(joints.len() * 16);
        for joint in joints {
            let inverse = desired
                .get(joint)
                .copied()
                .unwrap_or(Mat4::IDENTITY)
                .inverse();
            data.extend_from_slice(&inverse.to_cols_array());
        }
        ibm_writes.push((accessor as usize, data));
    }
    for (accessor, data) in ibm_writes {
        file.write_accessor_f32(accessor, &data).map_err(|err| {
            Error::Gltf(format!(
                "重写 inverseBindMatrices（accessor {accessor}）失败：{err}"
            ))
        })?;
    }

    report.changed = true;
    Ok((file, report))
}

/// 每个节点的局部矩阵（TRS 或 `matrix`）。
fn local_matrix(node: &Value) -> Mat4 {
    if let Some(matrix) = node["matrix"].as_array() {
        if matrix.len() == 16 {
            let mut cols = [0.0f32; 16];
            for (index, value) in matrix.iter().enumerate() {
                cols[index] = value.as_f64().unwrap_or(0.0) as f32;
            }
            return Mat4::from_cols_array(&cols);
        }
    }
    let translation = numbers(&node["translation"], 3, &[0.0, 0.0, 0.0]);
    let rotation = numbers(&node["rotation"], 4, &[0.0, 0.0, 0.0, 1.0]);
    let scale = numbers(&node["scale"], 3, &[1.0, 1.0, 1.0]);
    Mat4::from_scale_rotation_translation(
        glam::Vec3::new(scale[0], scale[1], scale[2]),
        Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]).normalize(),
        glam::Vec3::new(translation[0], translation[1], translation[2]),
    )
}

/// 读一个定长数字数组；字段缺失或长度不对时整组退回 `fallback`。
fn numbers(value: &Value, count: usize, fallback: &[f32]) -> Vec<f32> {
    value
        .as_array()
        .filter(|rows| rows.len() == count)
        .map(|rows| {
            rows.iter()
                .map(|row| row.as_f64().unwrap_or(0.0) as f32)
                .collect()
        })
        .unwrap_or_else(|| fallback.to_vec())
}

/// 所有节点的世界矩阵 + 父节点表（节点顺序不保证拓扑序，所以要自己排）。
fn world_matrices(json: &Value) -> Result<(Vec<Mat4>, Vec<Option<usize>>)> {
    let nodes = json["nodes"].as_array().cloned().unwrap_or_default();
    let mut parents: Vec<Option<usize>> = vec![None; nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for child in node["children"].as_array().into_iter().flatten() {
            let Some(child) = child.as_u64().map(|value| value as usize) else {
                continue;
            };
            if child >= nodes.len() {
                return Err(Error::Gltf(format!(
                    "节点 {index} 的子节点 {child} 越界（节点数 {}）",
                    nodes.len()
                )));
            }
            parents[child] = Some(index);
        }
    }
    let local: Vec<Mat4> = nodes.iter().map(local_matrix).collect();
    let order = topological_order(&parents)?;
    let mut worlds: Vec<Mat4> = vec![Mat4::IDENTITY; nodes.len()];
    for node in order {
        worlds[node] = match parents[node] {
            Some(parent) => worlds[parent] * local[node],
            None => local[node],
        };
    }
    Ok((worlds, parents))
}

/// 拓扑序：父节点一定排在子节点前面；发现环就报错（GLB 不该有环）。
fn topological_order(parents: &[Option<usize>]) -> Result<Vec<usize>> {
    let mut order = Vec::with_capacity(parents.len());
    let mut ready = vec![false; parents.len()];
    for _ in 0..parents.len() {
        let mut progressed = false;
        for (node, parent) in parents.iter().enumerate() {
            if ready[node] {
                continue;
            }
            if parent.is_none_or(|parent| ready[parent]) {
                ready[node] = true;
                order.push(node);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    if order.len() != parents.len() {
        return Err(Error::Gltf(
            "节点父子关系成环，无法计算世界矩阵".to_string(),
        ));
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内存骨架对齐：只改静止朝向、骨位置不变；已对齐骨架不重复改。
    #[test]
    fn skeleton_frames_align_without_moving_bones() {
        use nh_core::Transform;
        let mut skeleton = nh_skeleton::Skeleton::new("SK_Test");
        let rotated = Transform {
            translation: glam::Vec3::new(0.1, 1.6, 0.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            scale: glam::Vec3::ONE,
        };
        skeleton.add_bone("head", None, rotated).expect("head");
        let before = skeleton.rest_global_of(0).translation;
        let expected = CANONICAL_JOINT_FRAMES
            .iter()
            .find(|(name, _)| *name == "head")
            .map(|(_, quat)| Quat::from_xyzw(quat[0], quat[1], quat[2], quat[3]))
            .expect("参考表里应有 head");
        let report = align_skeleton_frames(&mut skeleton).expect("对齐");
        assert!(report.changed, "转了 90° 的 head 必须被对齐");
        let world = skeleton.rest_global_of(0);
        assert!(
            (world.translation - before).length() < 1e-6,
            "骨位置必须保留：{before:?} → {:?}",
            world.translation
        );
        assert!(
            world.rotation.angle_between(expected).to_degrees() < 0.1,
            "世界朝向应等于项目约定"
        );
        // 幂等：再对齐一次不改动
        let again = align_skeleton_frames(&mut skeleton).expect("再对齐");
        assert!(!again.changed, "已对齐的骨架不应再改");
    }

    fn node(name: &str) -> Value {
        json!({"name": name})
    }

    /// 两根骨的小骨架：root → a → b，b 的局部平移放在 +Y（非项目约定：项目是 +X）。
    fn fixture() -> GlbFile {
        let json = json!({
            "asset": {"version": "2.0"},
            "nodes": [
                node("root"),
                {"name": "a", "children": [2]},
                {"name": "b", "translation": [0.0, 1.0, 0.0]},
            ],
            "skins": [{"joints": [0, 1, 2], "inverseBindMatrices": 0}],
            "accessors": [{
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "MAT4"
            }],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 3 * 64}],
            "buffers": [{"byteLength": 3 * 64}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 1}}]}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        });
        let bin = vec![0u8; 3 * 64];
        GlbFile {
            json,
            bin,
            version: 2,
        }
    }

    /// 参考表：把三根骨的世界朝向设成同一组四元数（这里 90° 绕 Z）。
    fn quarter_turn() -> [f32; 4] {
        let angle = std::f32::consts::FRAC_PI_2;
        [0.0, 0.0, (angle / 2.0).sin(), (angle / 2.0).cos()]
    }

    #[test]
    fn aligns_world_frames_and_keeps_bone_positions() {
        let reference = [
            ("root", [0.0, 0.0, 0.0, 1.0]),
            ("a", quarter_turn()),
            ("b", quarter_turn()),
        ];
        let file = fixture();
        let (before, _) = world_matrices(&file.json).expect("旧世界矩阵");
        let (aligned, report) = align_to_reference(file, &reference).expect("应对齐");
        assert!(report.changed);
        assert_eq!(report.changed_joints, 2, "a/b 两根骨换朝向");

        let (after, _) = world_matrices(&aligned.json).expect("新世界矩阵");
        let expected = Quat::from_xyzw(
            quarter_turn()[0],
            quarter_turn()[1],
            quarter_turn()[2],
            quarter_turn()[3],
        )
        .normalize();
        for (name, joint) in [("root", 0usize), ("a", 1), ("b", 2)] {
            let old_pos = before[joint].w_axis.truncate();
            let new_pos = after[joint].w_axis.truncate();
            assert!(
                (old_pos - new_pos).length() < 1e-5,
                "{name} 的骨位置必须不变：{old_pos:?} -> {new_pos:?}"
            );
            let (_, rotation, _) = after[joint].to_scale_rotation_translation();
            let wanted = if joint == 0 { Quat::IDENTITY } else { expected };
            assert!(
                rotation.angle_between(wanted).to_degrees() < 0.05,
                "{name} 的世界朝向应对齐参考：{}°",
                rotation.angle_between(wanted).to_degrees()
            );
        }
        // 静止时 world × IBM 必须是单位阵（网格不动）。
        for joint in 0..3 {
            let (_, ibm) = aligned.accessor_f32(0).expect("IBM 可读");
            let mut matrix = [0.0f32; 16];
            matrix.copy_from_slice(&ibm[joint * 16..joint * 16 + 16]);
            let inverse = Mat4::from_cols_array(&matrix);
            let product = after[joint] * inverse;
            let mut max = 0.0f32;
            for r in 0..4 {
                for c in 0..4 {
                    let expected = if r == c { 1.0 } else { 0.0 };
                    max = max.max((product.col(c)[r] - expected).abs());
                }
            }
            assert!(max < 1e-4, "joint {joint} 的 world×IBM 不是单位阵（{max}）");
        }
    }

    /// 参考表必须与项目里的同拓扑女性基座逐骨一致：基座换骨向而表没重生成，这条会红。
    #[test]
    fn canonical_frames_match_female_base() {
        let asset = std::path::Path::new("../../assets/female_base.glb");
        if !asset.exists() {
            return;
        }
        let file = GlbFile::from_path(asset).expect("读同拓扑女性基座");
        let (worlds, _) = world_matrices(&file.json).expect("世界矩阵");
        let joints: Vec<usize> = file.array("skins")[0]["joints"]
            .as_array()
            .expect("skin.joints")
            .iter()
            .filter_map(Value::as_u64)
            .map(|value| value as usize)
            .collect();
        let mut checked = 0usize;
        for joint in joints {
            let name = file.json["nodes"][joint]["name"]
                .as_str()
                .unwrap_or_default();
            let Some((_, expected)) = CANONICAL_JOINT_FRAMES.iter().find(|(n, _)| *n == name)
            else {
                panic!("参考表缺骨 `{name}`");
            };
            let expected =
                Quat::from_xyzw(expected[0], expected[1], expected[2], expected[3]).normalize();
            let (_, rotation, _) = worlds[joint].to_scale_rotation_translation();
            assert!(
                rotation.angle_between(expected).to_degrees() < 0.5,
                "`{name}` 的参考朝向已过期（差 {:.2}°），请重新生成表",
                rotation.angle_between(expected).to_degrees()
            );
            checked += 1;
        }
        assert_eq!(
            checked,
            CANONICAL_JOINT_FRAMES.len(),
            "参考表条数与基座不一致"
        );
    }

    #[test]
    fn canonical_asset_is_left_byte_identical() {
        let asset = std::path::Path::new("../../assets/default_male_wardrobe.glb");
        if !asset.exists() {
            return;
        }
        let file = GlbFile::from_path(asset).expect("读男性衣橱");
        let before_json = serde_json::to_vec(&file.json).unwrap();
        let (aligned, report) = align_bone_frames(file).expect("对齐应成功");
        assert!(
            !report.changed,
            "男性基座已是项目约定：{}",
            report.summary()
        );
        assert_eq!(
            before_json,
            serde_json::to_vec(&aligned.json).unwrap(),
            "不需要对齐时必须原样返回"
        );
    }

    #[test]
    fn tifa_asset_is_aligned_without_moving_bones() {
        let asset = std::path::Path::new("../../assets/female_base_tifa_outfit.glb");
        if !asset.exists() {
            return;
        }
        let file = GlbFile::from_path(asset).expect("读 Tifa 衣橱");
        let (before_world, _) = world_matrices(&file.json).expect("旧世界矩阵");
        let (aligned, report) = align_bone_frames(file).expect("对齐应成功");
        assert!(report.changed, "Tifa 原生骨架必须被对齐");
        assert!(
            report.changed_joints >= 40,
            "实测应为 43 根，实际 {}",
            report.changed_joints
        );
        assert!(report.max_shift_deg > 90.0, "最大朝向差应超过 90°");

        let (after_world, _parents) = world_matrices(&aligned.json).expect("新世界矩阵");
        let joints: Vec<usize> = aligned.array("skins")[0]["joints"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_u64)
            .map(|value| value as usize)
            .collect();
        for &joint in &joints {
            let old_pos = before_world[joint].w_axis.truncate();
            let new_pos = after_world[joint].w_axis.truncate();
            assert!(
                (old_pos - new_pos).length() < 1e-4,
                "骨位置改变：node {joint} {old_pos:?} -> {new_pos:?}"
            );
            let (_, rotation, _) = after_world[joint].to_scale_rotation_translation();
            let name = aligned.json["nodes"][joint]["name"].as_str().unwrap();
            if let Some((_, expected)) = CANONICAL_JOINT_FRAMES.iter().find(|(n, _)| *n == name) {
                let expected =
                    Quat::from_xyzw(expected[0], expected[1], expected[2], expected[3]).normalize();
                assert!(
                    rotation.angle_between(expected).to_degrees() < 0.05,
                    "{name} 对齐后仍差 {:.2}°",
                    rotation.angle_between(expected).to_degrees()
                );
            }
        }
        // IBM 与新的静止世界矩阵自洽。
        let ibm_accessor = aligned.array("skins")[0]["inverseBindMatrices"]
            .as_u64()
            .expect("skin 必须带 inverseBindMatrices") as usize;
        let (_, ibm) = aligned.accessor_f32(ibm_accessor).expect("IBM 可读");
        let mut max = 0.0f32;
        for (slot, &joint) in joints.iter().enumerate() {
            let mut matrix = [0.0f32; 16];
            matrix.copy_from_slice(&ibm[slot * 16..slot * 16 + 16]);
            let product = after_world[joint] * Mat4::from_cols_array(&matrix);
            for r in 0..4 {
                for c in 0..4 {
                    let expected = if r == c { 1.0 } else { 0.0 };
                    max = max.max((product.col(c)[r] - expected).abs());
                }
            }
        }
        assert!(max < 1e-4, "world×IBM 不是单位阵（{max}）");
    }

    #[test]
    fn assets_with_animations_are_skipped() {
        let reference = [
            ("root", [0.0, 0.0, 0.0, 1.0]),
            ("a", quarter_turn()),
            ("b", quarter_turn()),
        ];
        let mut file = fixture();
        file.json["animations"] = json!([{"name": "idle"}]);
        let before = serde_json::to_vec(&file.json).unwrap();
        let (after, report) = align_to_reference(file, &reference).expect("应跳过");
        assert!(!report.changed);
        assert!(report.skipped.is_some());
        assert_eq!(before, serde_json::to_vec(&after.json).unwrap());
    }

    #[test]
    fn missing_reference_keeps_original_frame() {
        let reference = [("a", quarter_turn())];
        let file = fixture();
        let (aligned, report) = align_to_reference(file, &reference).expect("应对齐");
        assert!(report.changed);
        assert_eq!(report.missing_joints, 2, "root/b 不在参考表里");
        let (after, _) = world_matrices(&aligned.json).unwrap();
        let (_, rotation, _) = after[2].to_scale_rotation_translation();
        assert!(
            rotation.angle_between(Quat::IDENTITY).to_degrees() < 0.05,
            "缺参考的骨必须保持原朝向"
        );
    }
}
