//! IO 层：GLB 读写与资产装配。
//!
//! 分工：
//! - `glb`：GLB 容器与 accessor 解码（不引入 `gltf` crate，保持零版权/零版本风险）。
//! - `glb_write`：GLB 重打包 + 面部骨骼子树注入（身体数据字节级原样保留）。
//! - `import`：glTF 文档 → `Skeleton` + `SkeletalMesh` + `AnimSequence`。
//! - `export`：内部结构 → 可供 UE 核对的 JSON 规格（骨架 / 面部通道 / 清单）。
//! - `wardrobe_apply`：换装装配（槽位装配 / 旧件隐藏 / 挂点与骨链驱动）。
//! - `face_bake`：捏脸骨骼偏移的 rest 烘焙（新 rest + 顶点烘焙 + 重算绑定矩阵）。
//! - `material_apply`：材质标量（肤色 / 粗糙度 / 唇色 / 眉浓）写进 glTF 材质（`nh-material/1`）。
//! - `skin_apply`：肤色贴图落地（`nh-skin/1`，逐像素只染皮肤，默认烘焙回写贴图）。
//! - `rest_bake`：A 方案 rest 重建的写盘入口（新 rest 落到节点 TRS + 重蒙皮 + 重算 IBM）。
//! - `anim_retarget`：旧动画 retarget（按 rest delta 换算轨道数值，恒等短路 + UNSAFE 硬拒绝）。

pub mod anim_retarget;
pub mod body_apply;
pub mod bone_space;
pub mod brow_apply;
pub mod brow_mask;
pub mod brow_write;
pub mod canthus;
pub mod export;
pub mod extras;
pub mod eye_apply;
pub mod eye_bake;
pub mod eyelid;
pub mod face_bake;
pub mod fbx;
pub mod garment_filter;
pub mod glb;
pub mod glb_write;
pub mod hair_clean;
pub mod head_skin;
pub mod head_surface;
pub mod import;
pub mod lash_apply;
pub mod lash_write;
pub mod lip_shape;
pub mod lip_weights_write;
pub mod material_apply;
pub mod morph_bake;
pub mod morph_weights;
pub mod nail_write;
pub mod p3_expression;
pub mod params;
pub mod rest_bake;
pub mod root_graft;
pub mod scalp_tone;
pub mod shape_apply;
pub mod skeleton_glb;
pub mod skin_apply;
pub mod split_eyes;
pub mod springbone;
pub mod tifa_clean;
pub mod topology;
pub mod verify;
pub mod vrm;
pub mod wardrobe_apply;

pub use anim_retarget::{
    length_channel_bones, rest_delta, retarget_animations, rotation_channel_bones,
    AnimRetargetReport, BoneRestDelta, DriftPolicy, RestDeltaTable, RetargetOptions, UnsafeChannel,
    ANIM_RETARGET_SCHEMA, DEFAULT_EPS,
};
pub use body_apply::{apply_body_shape, BodyApplyReport};
pub use bone_space::{
    align_bone_frames, align_skeleton_frames, align_to_reference, BoneSpaceReport,
    BONE_SPACE_SCHEMA, CANONICAL_JOINT_FRAMES,
};
pub use canthus::{apply_canthus_shape, apply_eye_fit, expand_eye_opening, EyeOpeningReport};
pub use export::{
    face_profile, skeleton_spec, skeleton_to_json, ue_import_checklist, write_face_profile_json,
    write_skeleton_json,
};
pub use eye_apply::{
    apply_eye_tint, EyeSlotRole, EyeSlotTarget, EyeTintReport, EyeTintSpec, EYE_SCHEMA,
};
pub use eye_bake::{
    bake_eye_texture, EyeBakeFormat, EyeBakeOptions, EyeBakeReport, PAINTED_IMAGE_NAME,
};
pub use eyelid::apply_eyelid_shape;
pub use face_bake::{
    bake_rest_offsets, bake_rest_replacements, bake_rest_replacements_ex, FaceRestReport,
    RestReplacement, FACE_REST_SCHEMA,
};
pub use fbx::{
    bridge as bridge_fbx, default_output as default_fbx_output, is_fbx,
    resolve_python as resolve_bpy_python, AssetHealth as FbxAssetHealth,
    BridgeOptions as FbxBridgeOptions, BridgeReport as FbxBridgeReport,
    SUMMARY_PREFIX as FBX_SUMMARY_PREFIX,
};
pub use garment_filter::{retain_garments, GarmentFilterReport, GARMENT_FILTER_SCHEMA};
pub use glb::GlbFile;
pub use glb_write::{
    detail_uv_domain, drop_skin_joints, find_body_mesh, find_body_node, front_planar_uv,
    glb_has_detail_uv, glb_has_head_uv, head_planar_uv, head_uv_domain, inject_detail_uv,
    inject_face_subtree, inject_head_uv, inject_morph_targets, inject_morph_targets_by_mesh_domain,
    inject_morph_targets_for_mesh, inject_morph_targets_for_mesh_from_domain,
    inject_morph_targets_for_mesh_in_domain, mesh_vertex_offsets, mesh_vertex_total, node_linear,
    patch_skin_weights, patch_skin_weights_in_place, read_all_target_names, read_mesh_indices,
    read_mesh_target_names, read_mesh_vertices, read_mesh_vertices_in_node_space,
    read_mesh_weights, read_morph_calibration, save as save_glb, set_morph_weight,
    set_morph_weights, stamp_art_morphs, stamp_morph_calibration, to_bytes as glb_to_bytes,
    write_morph_target_positions_in_place, HEAD_DOMINANT_WEIGHT, HEAD_UV_PADDING,
    MORPH_BASIS_ART_AUTHORED, MORPH_BASIS_ASSET_TARGETS, MORPH_CALIBRATION_KEY,
};
pub use head_surface::{head_triangle_indices, HEAD_SURFACE_MIN_SHARE};
pub use import::{
    import_glb, import_path, import_with_face, ImageRef, ImportOptions, ImportedAsset,
};
pub use lip_shape::apply_lip_shape;
pub use lip_weights_write::apply_lip_weights;
pub use material_apply::{
    apply_material_params, MaterialApplyReport, MaterialParamWrite, MATERIAL_SCHEMA,
};
pub use morph_bake::{
    bake_morphs, weight_table, MorphBakeOptions, MorphBakeReport, MORPH_BAKE_SCHEMA,
};
pub use morph_weights::{apply_morph_weights, MorphWeightReport};
pub use nail_write::{paint_nail_textures, NailWriteOptions, NailWriteReport, NAIL_WRITE_SCHEMA};
pub use p3_expression::{
    has_all_subkeys, read as read_p3_expression, read_or_legacy as read_p3_expression_or_legacy,
    remove as remove_p3_expression, target_radius_mm, write as write_p3_expression, BandLedger,
    BandRow, BandsSection, P3Expression, SemanticSection, StatsSection, WeightsSection,
    BAND_METRIC, DEFAULT_MAX_INFLUENCES, P3_EXPRESSION_KEY, P3_EXPRESSION_SCHEMA,
    P3_PARTITION_MASK, P3_SEMANTIC_SCHEMA, P3_SUBKEYS, WEIGHTS_REV_AUTO, WEIGHTS_REV_PARTITION,
};
pub use params::{validate as validate_param_decl, DeclIssue, PARAM_DECL_SCHEMA};
pub use rest_bake::{
    apply_body_rest, apply_body_rest_recipe, plan_body_rest, skeleton_from_glb, BodyRestBakeReport,
    BodyRestPlan, BODY_REST_SCHEMA,
};
pub use root_graft::{graft_root, RootGraftReport};
pub use shape_apply::{apply_face_shape, ShapeApplyReport, TrsFieldMask};
pub use skeleton_glb::{save_skeleton_glb, skeleton_to_glb, SKELETON_GLB_SCHEMA};
pub use skin_apply::{
    apply_skin_tint, classify_skin_materials, SkinApplyReport, SkinBakeOptions, SkinBakedImage,
    SkinMaterialTarget, SkinMaterialWrite, SkinTintSpec, TINTED_IMAGE_NAME as SKIN_TINT_IMAGE_NAME,
};
pub use split_eyes::{split_eyes, EyeGroup, SplitEyesOptions, SplitEyesReport};
pub use springbone::{apply as apply_spring_bone, SpringBoneReport, VRMC_SPRING_BONE};
pub use topology::{
    compare as compare_topology, is_optional_mesh, Topology, BASE_UV_SET, DETAIL_UV_GENERATOR,
    DETAIL_UV_SET, GENDERS, HEAD_UV_GENERATOR, HEAD_UV_SET, OPTIONAL_MESHES, OPTIONAL_UV_SETS,
    TOPOLOGY_SCHEMA, TOPOLOGY_SCHEMA_COMPAT, TOPOLOGY_SCHEMA_COMPAT_HEAD_UV,
};
pub use verify::{
    morph_scale_basis, verify_glb, Issue, Level, MorphScaleBasis, MorphStat, VerifyReport,
};
pub use vrm::{
    build_vrm, look_at_offset, preset_channel_spec, sanitize_expression_name, save_vrm,
    to_vrm_bytes, VrmMeta, VrmReport, DEFAULT_LICENSE_URL, DEFAULT_LOOK_AT_OFFSET, HUMANOID_BONES,
    PRESET_EXPRESSIONS, SHAPE_PREFIX, VRMC_VRM, VRM_SCHEMA, VRM_SPEC_VERSION,
};
pub use wardrobe_apply::{
    apply_wardrobe, apply_wardrobe_checked, outfit_contract, HiddenPrim, KeptPartial, PlacedItem,
    SoftBoneRec, WardrobeApplyReport, WardrobeOptions, WARDROBE_SCHEMA,
};
