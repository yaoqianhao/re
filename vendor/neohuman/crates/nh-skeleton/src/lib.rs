//! 骨骼层：`Skeleton` ≈ UE `FReferenceSkeleton`，`Socket` ≈ `USkeletalMeshSocket`，
//! `VirtualBone` ≈ `FVirtualBone`。
//!
//! 三条硬约束与 UE 保持同构：
//! 1. 骨骼索引按父先子后排序（UE `FReferenceSkeleton` 依赖此顺序做批量求值）。
//! 2. 每根骨骼只存「相对父骨骼」的局部静止变换（`RefBonePose`）。
//! 3. 蒙皮矩阵 = `inv(global_rest) * global_pose_local`，即 UE 的
//!    `RefBasesInvMatrix * ComponentSpaceTransforms`。

pub mod bone;
pub mod mannequin;
pub mod profile;
pub mod rest_rebuild;
pub mod skeleton;
pub mod socket;

pub use bone::{Bone, BoneKind, FingerKind, Side};
pub use mannequin::{mannequin_91, PresetBone, MANNEQUIN_91, MANNEQUIN_BONE_COUNT};
pub use profile::{detect_profile, SkeletonProfile};
pub use rest_rebuild::{
    bone_rest_global, bone_rest_rotation, bone_segment_length, compose_worlds, rebuild_rest,
    rebuild_skeleton_rest, rest_segments, BoneLengthTable, BoneRotationTable, BoneSegment,
    LengthClamp, RestRebuildOptions, RestRebuildOutput, RestRebuildReport, RestTargets,
    LENGTH_MAX_RATIO, LENGTH_MIN_RATIO,
};
pub use skeleton::{BoneBuilder, Skeleton};
pub use socket::{Socket, VirtualBone};
