//! 骨骼级接触配置（C15）：从 `spec.rs` 拆出的冻结构思，供 `MotionSpec.skeleton` 引用。

use serde::{Deserialize, Serialize};

fn one() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_contact_radius() -> f32 {
    0.1
}

fn default_skeletal_max_correction() -> f32 {
    0.2
}

/// 骨骼接触响应方式（C15）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SkeletalContactResponse {
    /// 只报告接触，不移动根（由脚本/IK/未来物理层消费）。
    #[default]
    ReportOnly,
    /// 报告接触并把接触穿透按权重变成根位移修正（走正常运动学求解与碰撞）。
    PushRoot,
}

/// 单根骨骼的接触探针（球体，固定在骨骼局部偏移处）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoneContactSpec {
    /// 骨骼名（相对根路径或唯一短名，由 `SkeletonPosePort` 解析）。
    pub bone: String,
    /// 球半径（米，> 0）。
    #[serde(default = "default_contact_radius")]
    pub radius: f32,
    /// 相对骨骼世界矩阵的局部偏移（米）。
    #[serde(default)]
    pub offset: [f32; 3],
    /// 推根修正权重（0..=1，缺省 1）。
    #[serde(default = "one")]
    pub weight: f32,
    /// 单独开关（缺省启用）。
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for BoneContactSpec {
    fn default() -> Self {
        Self {
            bone: String::new(),
            radius: default_contact_radius(),
            offset: [0.0; 3],
            weight: 1.0,
            enabled: true,
        }
    }
}

/// 模板内骨骼接触探针数量上限。
pub const MAX_SKELETAL_BONES: usize = 16;

/// 骨骼级接触配置（C15，模板 `skeleton.contacts`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkeletalContactSpec {
    /// 总开关（缺省 false：不查询姿态端口、不产生接触）。
    #[serde(default)]
    pub enabled: bool,
    /// 响应方式（默认只报告；物理驱动姿态会强制只报告）。
    #[serde(default)]
    pub response: SkeletalContactResponse,
    /// 单帧推根修正上限（米，>= 0；缺省 0.2）。
    #[serde(default = "default_skeletal_max_correction")]
    pub max_correction: f32,
    /// 骨骼探针列表。
    #[serde(default)]
    pub bones: Vec<BoneContactSpec>,
}

impl Default for SkeletalContactSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            response: SkeletalContactResponse::ReportOnly,
            max_correction: default_skeletal_max_correction(),
            bones: Vec::new(),
        }
    }
}

/// 骨骼层扩展配置（C15）：当前只有骨骼级接触，未来约束/物理冲量配置在此扩展。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SkeletonSpec {
    #[serde(default)]
    pub contacts: SkeletalContactSpec,
}
