//! 面部层：在原始骨骼网格体之上增加可控的面部节点。
//!
//! 设计取舍（与 UE 生态兼容性优先）：
//! 1. **不替换骨架，只挂子树**。面部骨骼全部挂在 `head` 之下，命名 `face_*`，
//!    因此 UE 导入后仍是一张标准 `USkeleton`，原有动画 / Montage / 重定向资产不受影响。
//! 2. **双驱动通道**。表情既走 morph target（UE 标准 Blend Shape，与 MetaHuman / ARKit 生态一致），
//!    也走面部骨骼旋转（适合低模 / 移动端，以及后续「捏脸」需要的骨骼缩放）。
//! 3. **分层合成**。表情层通过 `FaceRig::mask` 生成骨骼掩码，用 `Pose::blend_layered`
//!    与身体动画合成，等价于 UE 的 Layered Blend Per Bone。

pub mod bake;
pub mod band;
pub mod canthus;
pub mod channel;
pub mod curve;
pub mod driver;
pub mod eye_sync;
pub mod eyelid;
pub mod library;
pub mod lid_weights;
pub mod lip_shape;
pub mod lip_weights;
pub mod mixer;
pub mod morph_source;
pub mod partition;
pub mod phoneme;
pub mod preset;
pub mod rig;
pub mod shape_field;
pub mod shape_live;
pub mod transfer;

pub use bake::{
    align_amplitudes_to_reference, auto_weight_face, bake_arkit_morphs, build_segment_kernels,
    calibrate_baked_amplitudes, clip_backside_deltas, guarantee_bone_coverage,
    install_face_weights, install_lip_weights, merge_weights, merge_weights_scaled,
    merge_weights_touched, morph_centroid, normalize_amplitudes, prune_dead_face_bones,
    rebuild_face_weights, reweight_face, summarize, AlignOptions, AlignRow, BacksideClip,
    BakeOptions, ChannelGain, FaceWeightReport, FaceWeights, LipWeightOptions, LipWeightReport,
    MorphCalibration, PartitionedWeights, RebuildOptions, RebuildStats, SegmentKernel,
    DEFAULT_MAX_CHANNEL_GAIN, DEFAULT_MIN_VISIBLE_DELTA, FACE_ONLY_CHANNELS,
};
pub use band::{
    band_direction, band_field, clamp_opposite_weights, edge_gradient, lift_peak, opposite_pairs,
    BandField, BandKeyStat, BandOptions, BandReport, MeshAdjacency, BAND_KERNEL, BAND_PLAN_SECTION,
    BAND_REV, DEFAULT_EDGE_MEDIAN_M, F2_MIN_KEYS, F2_MIN_MOVED, F2_PEAK_HI_MM, F2_PEAK_LO_MM,
};
pub use canthus::{build_canthus_rig, CanthusRig};
pub use channel::{FaceChannel, ARKIT_52, FACE_CHANNEL_COUNT};
pub use curve::{
    builtin_curve_layer, builtin_knobs, canonical, channel_vertex_set, envelope_stacked,
    envelope_stacked_with_cap, jaccard, measured_composites, merge_channels_by_jaccard,
    CompositeChannel, CurveKind, CurveLayer, EnvelopeReport, SemanticKnob, DEFAULT_MAX_STACKED,
    JACCARD_MERGE_THRESHOLD,
};
pub use driver::{BlinkDriver, FaceDriver, LipSyncDriver, StaticDriver};
pub use eye_sync::{sync_eyeball_shape_morphs, EyeSyncReport};
pub use library::{
    all_morphs, audit, audit_part_leaks, audit_with, bake_key, bake_library_keys, bake_part_key,
    bake_part_keys, bakeable, baked_ids, mirror_of, mirror_source, morph, AuditLimits, AuditReport,
    FieldSpec, LobeSpec, MorphAxis, MorphDef, MorphGroup, MorphSide, PartTarget, LIBRARY_SCHEMA,
    MIRROR_PAIRS, MORPHS, PART_RIGHT,
};
pub use lid_weights::{strengthen_lid_weights, LidWeightReport};
pub use lip_shape::{build_lip_rig, LipRig};
pub use lip_weights::{reshape_lip_weights, LipReshapeReport};
pub use mixer::{apply_correctives, CorrectiveRule, ExpressionMixer, FaceState};
pub use morph_source::{
    position_fingerprint, MorphCtx, MorphSource, MorphSourceError, MorphSourceErrorKind,
    MorphSourceKind, MorphSourceReport, ProceduralSource, SculptSource, SculptTopology,
    SOURCE_ID_PROCEDURAL, SOURCE_ID_SCULPT,
};
pub use partition::{unmapped_bones, zone_of_bone, zone_of_bones, FaceZone, PartitionMask};
pub use phoneme::{pinyin_to_visemes, Viseme, VisemeCue, VisemeDriver, VisemeTrack};
pub use preset::{builtin_correctives, builtin_presets, find_preset, ExpressionPreset};
pub use rig::{FaceBoneBinding, FaceRig, FACE_BONES};
pub use shape_field::{
    arkit_collisions, bake_shape_key_morphs, bake_shape_keys, body_leak, enforce_stacked_budget,
    normalize_shape_visibility, shape_key_morph, shape_lobes, stacked_extremes,
    summarize_shape_keys, FaceFrame, Lobe, LobeDir, ShapeFieldOptions, ShapeKeyBake, ShapeKeyStat,
    StackBudget, SurfaceProbe, LOBE_KERNEL, OPTIONAL_SHAPE_KEYS, REQUIRED_SHAPE_KEYS, SHAPE_KEYS,
    SHAPE_KEY_COUNT,
};
pub use shape_live::{LiveShape, LiveShapeError, PreviewPose, PreviewStats};
pub use transfer::{transfer_face_weights, FaceTransferOptions, FaceTransferReport};
