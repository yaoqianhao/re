//! 动画层：`AnimSequence` ≈ UE `UAnimSequence`，`Pose` ≈ `FPoseContext`。
//!
//! 面部系统的关键在于「分层混合」：身体动画跑在 base layer，表情/微表情跑在
//! face layer，通过骨骼掩码（`Skeleton::subtree_mask`）把两者合成，
//! 与 UE 动画蓝图里的 Layered Blend Per Bone 完全同构。

pub mod player;
pub mod pose;
pub mod sequence;

pub use player::{AnimPlayer, BlendSpace1D};
pub use pose::Pose;
pub use sequence::{
    AnimSequence, BoneTrack, Interpolation, MorphTrack, QuatKey, ScalarKey, Vec3Key,
};
