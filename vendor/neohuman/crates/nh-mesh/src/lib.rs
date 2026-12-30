//! 网格层：`SkeletalMesh` ≈ UE `USkeletalMesh`。
//!
//! 与 UE 对齐的要点：
//! - `MeshLod` / `MeshSection` 两级结构（对应 `FSkeletalMeshLODInfo` + `FSkelMeshSection`）。
//! - 每个 section 独立 `bone_map`（对应 UE 的 `BoneMap`，GPU 蒙皮时用来把
//!   全局骨骼索引压缩成常量缓冲槽位）。
//! - 顶点影响数上限 4，权重归一化，与 UE 默认 `SkinWeightProfile` 一致。
//! - `MorphTarget` 与顶点一一对应，缺失顶点用零增量补齐（UE 的
//!   `FMorphTargetDelta` 稀疏存储在此用稠密数组表达，便于 GPU 上传）。

pub mod auto_rig;
pub mod brow;
pub mod lash;
pub mod mesh;
pub mod morph;
pub mod proximity;
pub mod shrinkwrap;
pub mod skin;
pub mod vertex;

pub use auto_rig::{
    align_external_mesh, auto_weights, bind_preset, bind_preset_with_skeleton,
    detect_facing_of_points, fit_preset, AlignOptions, AlignReport, BindReport, Bounds, FitOptions,
    FitReport, WeightOptions, WeightReport, BIND_SCORE_ALERT, BIND_SCORE_NOTE, PRESET_FACING,
};
pub use brow::{build_brows, BrowArc, BrowGeometry, BrowParams, BrowSample, BrowStyle};
pub use lash::{build_lashes, LashGeometry, LashParams, LashStyle, LidArc, LidSample};
pub use mesh::{apply_morph_targets, Material, MeshLod, MeshSection, SkeletalMesh};
pub use morph::{MorphDelta, MorphTarget};
pub use proximity::{ClearancePoint, ClearanceReport, RayHit, SurfaceHit, SurfaceIndex};
pub use shrinkwrap::{shrinkwrap, ProjectAxis, ShrinkwrapOptions, ShrinkwrapOutcome, WrapMode};
pub use skin::{skin_lod, skin_lod_subset, skin_lod_with_vertices, skin_matrices, SkinnedVertex};
pub use vertex::{SkinInfluence, SkinWeights, Vertex};
