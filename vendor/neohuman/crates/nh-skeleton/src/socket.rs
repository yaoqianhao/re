use nh_core::{BoneIndex, Transform};
use serde::{Deserialize, Serialize};

/// UE `USkeletalMeshSocket` 等价物：挂在某根骨骼上的局部坐标系，
/// 用于武器、头发、面部附件、可换装部件的精确挂接。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Socket {
    pub name: String,
    pub bone: BoneIndex,
    pub relative: Transform,
}

impl Socket {
    pub fn new(name: impl Into<String>, bone: BoneIndex, relative: Transform) -> Self {
        Self {
            name: name.into(),
            bone,
            relative,
        }
    }

    /// 世界（组件空间）变换 = 骨骼全局变换 ∘ 相对变换。
    pub fn world(&self, globals: &[Transform]) -> Transform {
        globals[self.bone as usize].composed(&self.relative)
    }
}

/// UE `FVirtualBone`：不参与蒙皮，只表达「源骨骼 → 目标骨骼」的派生方向，
/// 常用于 IK / 面部驱动的二次骨骼。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VirtualBone {
    pub name: String,
    pub source: BoneIndex,
    pub target: BoneIndex,
}
