//! 外观定制层：捏脸（骨骼 + morph 双驱动）、换衣换装（槽位 + 区域隐藏 + 挂点）。
//!
//! 该层只做「数据 → 驱动参数」的纯函数计算，不依赖渲染后端；
//! 输出物（骨骼偏移、morph 权重、隐藏区域、附件列表）由引擎侧消费。
//!
//! 为什么放在独立 crate：捏脸/换装是产品级玩法，迭代频率远高于骨骼与网格核心，
//! 独立 crate 可以用 `cargo test -p nh-customize` 快速验证，不拖累核心层。
//!
//! 两个子模块的分工：
//! - `wardrobe`：旧的「一件一件挂上去」模型（GarmentDef/GarmentSlot），保留兼容；
//! - `wearable`：四类装扮（服装/毛发/纹身/装备）的统一模型 + 竞争裁决 + 契约序列化，
//!   是本轮换装落地的实际入口。

pub mod appearance;
pub mod detail;
pub mod detail_edit;
pub mod dimension;
pub mod ear_shape;
pub mod eye_paint;
pub mod eye_shape;
pub mod eyelid;
pub mod face_code;
pub mod face_shape;
pub mod lip_paint;
pub mod lip_shape;
pub mod nail_style;
pub mod param_audit;
pub mod preset;
pub mod skin_paint;
pub mod wardrobe;
pub mod wearable;

pub use appearance::{
    base_section, linear_to_srgb, resolve_eye_color, srgb_to_linear, EyeColorError, EyeColorSpec,
    EyePalette, EyeSwatch, ResolvedEyeColor, APPEARANCE_SCHEMA, EYE_PALETTE_VERSION,
    EYE_STEPS_PER_FAMILY,
};

pub use detail::{
    collect_clamps,
    detail_section,
    detail_section_with_uv,
    detail_section_with_uvs,
    parse_detail,
    resolve_detail,
    resolve_detail_with_uv,
    resolve_detail_with_uvs,
    // P0（对齐 VRoid）新增四层的类型：伤痕 / 眼影 / 眼线 / 眉毛。
    BrowShape,
    BrowSpec,
    ClampRecord,
    DetailParse,
    DetailReasonCode,
    DetailRegion,
    DetailSpec,
    DetailUv,
    EyelinerSpec,
    EyelinerStyle,
    EyeshadowShape,
    EyeshadowSpec,
    FaceMarkPreset,
    FaceMarkSpec,
    // P1：虹膜层（头部子域专属，花纹需要 1024² 子域分辨率）。
    IrisPattern,
    IrisSpec,
    MoleAnchor,
    MoleSide,
    ResolvedDetail,
    ResolvedLayer,
    ScarPreset,
    ScarSpec,
    TattooPreset,
    TattooSpec,
    DETAIL_SCHEMA,
    DETAIL_SCHEMA_COMPAT,
};
pub use detail_edit::{
    close, contract_or_empty, cycle, cycle_dir, field, fields, get as detail_get, hex_of,
    layer_fields, layer_label, normalize_regions, open_layers, opening_field, parse_hex,
    resolved_of, roundtrip, set as detail_set, set_many as detail_set_many, spec_from_contract,
    spec_to_contract, spec_to_recipe, step as detail_step, stepped_recipe, summarize,
    DetailReadback, Field as DetailField, FieldKind, RoundTrip, SetOutcome,
    FIELDS as DETAIL_FIELDS, LAYERS as DETAIL_LAYERS, TINT_CHOICES as DETAIL_TINTS,
};
pub use dimension::{
    age_anchor_years, age_bracket, age_item, age_label_at, axis, axis_of, dimension_json,
    ethnic_item, layered_recipe, layered_recipe_at_age, morph_patches, nearest_age_id, preset_json,
    AxisItem, DimensionAxis, DimensionError, LayeredRecipe, PatchEntry, PatchOp, TraceRow,
    AGE_ANCHORS, AGE_AXIS, AGE_YEARS_RANGE, AGING, AXES, AXIS_PRIORITY, DIMENSION_SCHEMA,
    ETHNIC_AXIS, ETHNIC_SIGNATURE, PRESET_SCHEMA_V2,
};
pub use ear_shape::{presets as ear_shape_presets, EarShapePreset, EAR_SHAPE_PARAMS};
pub use eye_paint::{luma, EyeFrame, EyePaint, IrisWeave, PupilForm};
pub use eye_shape::{presets as eye_shape_presets, EyeShapePreset, EYE_SHAPE_PARAMS};
pub use face_code::{
    decode_face_code, decode_face_code_any, encode_face_code, encode_face_code_auto,
    encode_face_code_v2, library_table_id, topology_id_from_fingerprint, DecodedFaceCode,
    FaceCodeError, FaceCodeMeta, FACE_CODE_PREFIX, FACE_CODE_PREFIX_V2, FACE_CODE_VERSION,
    FACE_CODE_VERSION_V2,
};
pub use face_shape::{
    sanitize_amplitude, BoneDriver, BoneOffsetSpec, FaceSex, FaceShapeCatalog, FaceShapeOutput,
    FaceShapeParam, FaceShapeRecipe, MorphDriver, ParamKind, ParamSupport, AMPLITUDE_MAX,
    AMPLITUDE_MIN, DEFAULT_AMPLITUDE,
};
pub use lip_paint::{
    find_lip_swatch, hsv_to_srgb, nearest_lip_swatch, srgb_to_hsv, LipFrame, LipPaint, LipSwatch,
    LIP_REF_LUMA, LIP_SWATCHES,
};
pub use lip_shape::{
    find as lip_find, labels as lip_labels, matching as lip_matching, presets as lip_presets,
    LipShapePreset, LIP_PARAMS, LIP_SHAPE_PARAMS,
};
pub use nail_style::{presets as nail_presets, NailPattern, NailPreset, NAIL_PARAMS};
pub use param_audit::{
    audit_face, audit_issues, cross_domain_conflicts, morph_driver_gaps, requirements_gaps,
    ChannelAmplitude, ParamAuditRow, ParamUnit, REQUIREMENT_COVERAGE,
};
pub use preset::{preset, presets, presets_for, FacePreset, FACE_PRESETS, PRESET_SCHEMA};
pub use skin_paint::{
    shade_linear as shade_skin_linear, shade_srgb8 as shade_skin_srgb8, skin_share, skin_weight,
    weight_linear as skin_weight_linear, SkinTint, MATERIAL_SKIN_SHARE, RATIO_MAX, RATIO_MIN,
    SKIN_SCHEMA,
};
pub use wardrobe::{
    BodyRegion, BoneOffset, EquipPlan, GarmentDef, GarmentSlot, SocketAttachment, Wardrobe,
    WardrobeError,
};
pub use wearable::{
    body_region_from_bone, AutoFit, Binding, Carrier, FitAlign, FitAxis, FitDef, FitScale,
    OccupancyKey, Outfit, OutfitResolution, RegionSpan, ShrinkwrapDef, ShrinkwrapMode, Side,
    SocketBind, SoftChain, SoftGroupOverride, SoftGroupParams, TextureLayer, WearableCategory,
    WearableDef, WearableIssue, WEARABLE_SCHEMA,
};
