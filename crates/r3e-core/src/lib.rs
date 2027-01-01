//! r3e-core —— 引擎内核：数学、变换、场景图与生命周期。
//!
//! 该 crate 不依赖任何图形 API，可被渲染层、物理层、脚本层同时复用。

pub mod aabb;
pub mod air;
pub mod anim;
pub mod anim_blend;
pub mod anim_canonical;
pub mod anim_event;
pub mod anim_event_fire;
pub mod anim_ik;
pub mod anim_root_motion;
pub mod blend_space;
/// Split-Sum 环境 BRDF LUT（对齐参考的 `ibl_filtering.frag::LUT()`）。
pub mod brdf_lut;
pub mod camera;
pub mod camera_anim;
pub mod channel;
pub mod character;
pub mod cmd_spec;
pub mod color_anim;
pub mod edge;
pub mod env;
pub mod envmap;
mod envmap_prefilter;
pub mod fog_volume;
pub mod frustum;
pub mod glyph_atlas;
pub mod hair;
pub mod host;
pub mod input;
pub mod intensity_anim;
pub mod interactivity;
pub mod light;
pub mod material;
pub mod material_anim;
pub mod mesh;
mod mip;
pub mod morph;
pub mod morph_anim;
pub mod morph_mask;
pub mod node;
pub mod occlusion;
pub mod pad_layout;
mod parallel;
pub mod pbr_extras;
pub mod pick;
pub mod planar;
pub mod uv_anim;
pub mod visibility_anim;

pub use planar::{oblique_projection, reflection_matrix, reflection_normal, Vec4Plane};
pub mod fluid_coupling;
pub mod fluid_field;
pub mod fluid_sim;
pub mod fluid_smoke;
pub mod fluid_volume;
pub mod god_rays;
pub mod postfx;
pub mod prefab;
pub mod prefab_schema;
pub mod procedural;
pub mod query;
pub mod scene;
pub mod scene_desc;
pub mod scene_fog;
pub mod scene_input;
pub mod scene_material;
pub mod scene_schema;
pub mod scene_stack;
pub mod scene_tables;
pub mod shadow_cull;
pub mod skeleton;
pub mod skin;
pub mod skin_align;
pub mod spawn;
pub mod splat;
pub mod ssao;
// 内购契约（阶段 3 移动端）：只定形状，不碰平台 SDK。
pub mod store;
pub mod tangent;
pub mod terrain;
pub mod text;
pub(crate) mod text_fonts;
pub mod texture_blocks;
pub mod texture_filter;
pub mod texture_image;
pub mod texture_slot;
pub mod texture_wrap;
pub mod transform;
pub mod ui;
pub mod ui_text;
pub mod uv_transform;
pub mod volumetric_fog;

pub use aabb::Aabb;
pub use air::{AirIssue, AirIssueKind};
pub use anim::{AnimClip, AnimInstance, AnimKey, AnimTrack};
pub use anim_blend::{
    apply_additive, blend_override, layer_report, normalize_weights, path_matches,
    sample_layer_pose, sample_layer_pose_additive, sample_layer_pose_additive_synced,
    sample_layer_pose_synced, sync_probe, AnimLayer, BoneMask, ClipPlayback, LayerClip, LayerFade,
    LayerMode, LayerSample, LayerSync, MAX_ANIM_LAYERS, MAX_LAYER_CLIPS,
};
pub use anim_event::{event_fps, events_in_span, AnimEventDecl, EventSpan, DEFAULT_EVENT_FPS};
pub use anim_event_fire::{AnimEventQueue, FiredEvent, ANIM_EVENT_FRAME_CAP};
pub use morph_anim::{MorphChannel, MorphClip, MorphInterp, MorphSample, NO_NODE};
// M2：只导出**数据声明**，运行期提取 / 累积 / 剥离路径已整段删除（方案 §4.2）。
pub use anim_root_motion::{is_ignored_at_runtime, RootMotionDecl, DEFAULT_ROOT_SCALE};
pub use blend_space::{BlendDim, BlendSample, BlendSpace, MAX_BLEND_SAMPLES};
pub use camera::{Camera, Projection};
pub use channel::{
    channel_mask_lenient, channel_visible, channels_visible, default_channels, is_default_channels,
    is_valid_channel_name, normalize_channels, resolve_node_channels, ChannelError, ChannelMask,
    ChannelRegistry, ALL_CHANNEL_NAME, CHANNEL_NAME_MAX_LEN, DEFAULT_CHANNEL_NAME, MAX_CHANNELS,
};
pub use character::{
    CharacterAttributes, CharacterSpec, CharacterSpecError, CHARACTER_MAX_HEIGHT,
    CHARACTER_MAX_RADIUS, CHARACTER_MAX_SLOPE_DEG, CHARACTER_MAX_SNAP_DISTANCE,
    CHARACTER_MAX_STEP_HEIGHT, CHARACTER_MIN_HEIGHT, CHARACTER_MIN_RADIUS,
};
pub use env::{
    env_brdf_approx, sh_basis, sky_radiance, sky_radiance_blurred, specular_dominant_dir,
    EnvironmentSettings, Sh9, DEFAULT_SH_SAMPLES, MAX_ENV_RADIANCE, MAX_IBL_INTENSITY,
    SH_COEFFICIENTS, SUN_SHAPE_EXPONENT,
};
pub use envmap::{
    build_probe, cube_dir_face, cube_face_dir, decode_radiance, equirect_to_cubemap, equirect_uv,
    linear_to_rgbe, prefilter_specular, probe_blend_weights, probe_weight, roughness_probe_factor,
    Cubemap, EmissiveCompositing, EnvironmentMapSettings, HdrImage, PbrImprovements,
    PlanarReflection, PrefilteredEnv, ProbeSource, ReflectionEnhancements, SceneProbe, CUBE_FACES,
    CUBE_FACE_NAMES, DEFAULT_CUBE_FACE_SIZE, DEFAULT_SPECULAR_MIPS, MAX_CUBE_FACE_SIZE,
    MAX_EQUIRECT_PIXELS, MAX_PLANAR_REFLECTIONS, MAX_SCENE_PROBES, MAX_SPECULAR_MIPS,
    PREFILTER_SAMPLES,
};
pub use fluid_coupling::{
    build_fluid_coupling_field, sample_combined_velocity, FluidCouplingField, FluidCouplingStats,
};
pub use fluid_field::{FluidField, FluidFieldStats};
pub use fluid_sim::{FluidSimMode, FluidSimulation};
pub use fluid_smoke::{
    fluid_backtrace, fluid_cell_index, fluid_couple_step, fluid_curl, fluid_divergence,
    fluid_grid_coord, fluid_pressure_jacobi, fluid_sample_scalar, fluid_subtract_gradient,
    fluid_vorticity_force, FluidSmokeSettings, FluidSourceMode, DEFAULT_FLUID_RESOLUTION,
    MAX_FLUID_PRESSURE_ITERATIONS, MAX_FLUID_RESOLUTION, MIN_FLUID_RESOLUTION,
};
pub use fluid_volume::{
    fluid_volume_factor, fluid_volume_visible, sample_fluid, sample_fluid_acoustic,
    sample_fluid_optical, FluidAcoustic, FluidAcousticSample, FluidKind, FluidOptical,
    FluidOpticalSample, FluidSample, FluidVolume,
};
pub use fog_volume::{fog_volume_factor, FogVolume, FogVolumeShape, MAX_FOG_VOLUMES};
pub use frustum::Frustum;
pub use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
pub use glyph_atlas::{
    AtlasInsert, AtlasSlot, GlyphAtlas, GlyphKey, ShelfAllocator, DEFAULT_MAX_PAGES,
    DEFAULT_PAGE_SIZE,
};
pub use god_rays::{
    occlusion_value, radial_accumulate, radial_decay, sun_disk, GodRaysSettings,
    DEFAULT_GODRAYS_DECAY, DEFAULT_GODRAYS_DENSITY, DEFAULT_GODRAYS_EXPOSURE,
    DEFAULT_GODRAYS_SAMPLES, DEFAULT_GODRAYS_SUN_RADIUS, DEFAULT_GODRAYS_THRESHOLD,
    DEFAULT_GODRAYS_WEIGHT, GODRAYS_DIVISOR, MAX_GODRAYS_SAMPLES, MIN_GODRAYS_SAMPLES,
};
pub use input::{ButtonEdge, InputState, KeyCode, KeyboardState, PadState};
pub use light::{
    attenuation, cascade_splits, find_local, fit_cascade, fit_cascade_extended,
    frustum_slice_corners, local_shadow_plane, plan_local_shadows, point_shadow_face, remove_local,
    spot_factor, upsert_local, with_local, CascadeFit, CascadeSettings, Light, LocalLight,
    LocalLightKind, LocalShadowCaster, ShadowSettings, ATTENUATION_EPSILON,
    ATTENUATION_WINDOW_POWER, DEFAULT_LOCAL_SHADOW_SIZE, LOCAL_SHADOW_NEAR_RATIO, MAX_CASCADES,
    MAX_CASTER_EXTEND, MAX_CONE_ANGLE_DEG, MAX_LIGHT_COLOR, MAX_LIGHT_INTENSITY, MAX_LIGHT_RANGE,
    MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_BIAS, MAX_LOCAL_SHADOW_CASTERS, MAX_LOCAL_SHADOW_LAYERS,
    MAX_SPOT_SHADOW_FOV_DEG, MIN_CONE_GAP_DEG, MIN_LIGHT_RANGE, MIN_LOCAL_SHADOW_NEAR,
    MIN_SPOT_SHADOW_FOV_DEG, POINT_SHADOW_FACES, POINT_SHADOW_FACE_DIRS, POINT_SHADOW_FACE_UPS,
    POINT_SHADOW_FOV_DEG,
};
pub use material::{
    clamp_roughness, cook_torrance_brdf, direct_light, distribution_ggx, emissive_radiance,
    fresnel_f0, fresnel_schlick, geometry_smith, ggx_alpha, BrdfSample, GeoTerms, SurfaceMaterial,
    DEFAULT_ROUGHNESS, DIELECTRIC_F0, MAX_EMISSIVE, MIN_ROUGHNESS,
};
pub use mesh::{
    generate_mip_levels, MaterialData, MeshData, MeshPartData, MeshProvider, MipColorSpace,
    TextureImage, Vertex, DEFAULT_TANGENT,
};
pub use morph::{
    shape_mask_bits, MaskSetError, MorphInstance, MorphIssue, MorphSet, MorphTarget, ShapeSlots,
    ALL_SHAPE_MASK, MAX_EXCLUSIVE_GROUP_MEMBERS, MAX_MORPH_TARGETS, MORPH_SLOT_CAPACITY,
    MORPH_WEIGHT_GROUPS, NO_EXCLUSIVE_GROUP,
};
pub use node::{
    normalize_interact_radius, normalize_tags, AssetId, BuiltinMesh, MeshRef, Node, NodeId,
    MAX_NODE_TAGS, NODE_TAG_MAX_LEN,
};
pub use occlusion::{
    plan_occlusion, project_aabb, test_aabb, DepthPyramid, OcclusionCullPlan, OcclusionSettings,
    OcclusionVerdict, ScreenBounds, DEFAULT_DEPTH_BIAS, DEFAULT_MARGIN_PX, DEFAULT_MAX_TILES,
    DEFAULT_TILE_SIZE, MAX_DEPTH_BIAS, MAX_MARGIN_PX, MAX_MAX_TILES, MAX_PYRAMID_LEVELS,
    MAX_TILE_SIZE, MIN_MAX_TILES, MIN_TILE_SIZE,
};
pub use pick::{
    pick_all, pick_all_filtered, pick_all_from_screen, pick_all_from_screen_filtered,
    pick_from_screen, pick_from_screen_filtered, pick_nearest, pick_nearest_filtered,
    MeshAabbCache, PickBounds, PickFilter, PickHit, Ray,
};
pub use postfx::{
    bright_pass, expose, exposure_scale, fxaa_edge_visible, luminance, resolve, tonemap,
    tonemap_aces, tonemap_reinhard, BloomSettings, PostFxSettings, TonemapMode, ACES_A, ACES_B,
    ACES_C, ACES_D, ACES_E, DEFAULT_BLOOM_INTENSITY, DEFAULT_BLOOM_KNEE, DEFAULT_BLOOM_THRESHOLD,
    DEFAULT_EXPOSURE_EV, FXAA_EDGE_THRESHOLD_MIN, FXAA_EDGE_THRESHOLD_RELATIVE, LUMA_WEIGHTS,
    MAX_BLOOM_INTENSITY, MAX_BLOOM_KNEE, MAX_BLOOM_THRESHOLD, MAX_EXPOSURE_EV, MIN_EXPOSURE_EV,
};
pub use prefab::{
    apply as prefab_apply, diff as prefab_diff, is_valid_prefab_id, prefab_rel_path,
    revert as prefab_revert, validate_prefab_id, DefineOutcome, FieldOverride, ObjectOverride,
    OverrideState, PrefabIdError, PrefabInstance, PrefabTable, PrefabTableError, PrefabTemplate,
    PrefabValidateError, PREFAB_ID_MAX_LEN, PREFAB_ID_MAX_SEGMENTS, PREFAB_ID_MIN_SEGMENTS,
    PREFAB_MAX, PREFAB_MAX_TAGS, PREFAB_SCHEMA_VERSION,
};
pub use procedural::ProceduralProvider;
pub use query::{Component, NodeDetail, NodeKind, NodeView, Query, QueryStats, DEFAULT_LIMIT};
pub use scene::{
    AnimDecl, AssetDecl, CollisionClass, GraphInstance, JointDesc, MaterialVariantSet,
    NodeSubtreeSnapshot, ObjectDesc, PhysicsDesc, PhysicsSceneDesc, Scene, SceneFile, ShadowDesc,
};
pub use scene_desc::{AcousticsMaterial, AcousticsMode, AcousticsSource};
mod acoustics_material;
pub use scene_fog::{scene_fog_factor, SceneFogMode, SceneFogSettings};
pub use scene_input::{CameraInputMode, InputSettings};
pub use splat::{
    covariance, project_covariance, project_splat, sort_far_to_near, sort_far_to_near_with,
    srgb_to_linear, SplatCloud, SplatColorSpace, SplatScreen, SplatSortMode, SPLAT_CUTOFF_WEIGHT,
    SPLAT_SH_C0, SPLAT_SH_TOTAL, SPLAT_SORT_BUCKETS, SPLAT_SORT_FULL_LIMIT,
};
pub use volumetric_fog::{
    beam_light_visibility, fbm3, fog_density_at, froxel_cell_index, froxel_density_at, hash3,
    hg_phase, raymarch_fog, raymarch_fog_with_froxel, value_noise3, BeamScatteringSettings,
    FroxelSettings, VolumetricFogSample, VolumetricFogSettings, DEFAULT_FROXEL_RESOLUTION,
    DEFAULT_VOLFOG_STEPS, MAX_FROXEL_RESOLUTION, MAX_VOLFOG_STEPS, MIN_FROXEL_RESOLUTION,
    VOLFOG_OCTAVES,
};
// 「模板未注册」报错前缀：上层（runtime / script / editor-host）要按它分流
// Conflict 与 Invalid，不能自己去 contains 中文字面量。定义在 `scene::prefab`，
// 那里是 `Scene` 的实例化实现，前缀由它签出（E02 判据⑪），这里只是转出来。
pub use color_anim::{ColorKey, ColorTrack};
pub use edge::EdgeSettings;
pub use material_anim::{
    channel_bases, mdex_channel_cpu, mdex_triggered_time_cpu, mdex_wave_cpu, ChannelDecl,
    MaterialAnimations, WaveKind, CHANNEL_NAMES, WAVE_NAMES,
};
pub use scene::prefab::ERR_UNKNOWN_TEMPLATE;
pub use scene_material::{
    normalize_material_ref, resolve_texture_path, PbrExtras, SceneMaterialDecl, ALPHA_CUTOFF_MAX,
    PARALLAX_STRENGTH_MAX, RIM_INTENSITY_MAX, RIM_POWER_MAX, RIM_POWER_MIN, SCENE_MATERIAL_MAX,
    SCENE_MATERIAL_NAME_MAX_LEN, TEXTURE_PATH_MAX_LEN, TEXTURE_SLOTS, UV_OFFSET_MAX,
    UV_ROTATION_MAX, UV_SCALE_MAX, UV_SCALE_MIN,
};
pub use scene_stack::{
    AnimRuntime, RuntimeSnapshot, SceneArchive, SceneCommand, SceneStack, StackEntry,
    ARCHIVE_FORMAT, ARCHIVE_VERSION, MAX_SCENE_STACK, SNAPSHOT_VERSION,
};
pub use shadow_cull::{
    aabb_in_cascade, expand_masks, fail_open_bounds, keep_all, plan_casters, split_runs,
    CasterHierarchyPlan, CasterNode, CasterTree, FrustumCullPlan, LevelCounts,
    FAIL_OPEN_HALF_EXTENT,
};
pub use skeleton::{
    BonePose, NullPosePort, PosePortCaps, PoseSnapshot, PoseSource, SkeletonPosePort, SocketPose,
};
pub use skin::{
    SkinBinding, SkinData, SkinInstance, SkinJoint, MAX_JOINTS_PER_VERTEX, MAX_JOINT_MATRICES,
};
pub use skin_align::{
    world_aabb_center, AlignAnchor, AlignProbe, AlignStats, AlignVerdict, LocomotionKind,
    ALIGN_FLYING_THRESHOLD, ALIGN_GROUND_THRESHOLD, ALIGN_SAMPLE_EVERY,
};
pub use spawn::{SpawnDecl, SPAWN_MAX, SPAWN_NAME_MAX_LEN};
pub use ssao::{
    ao_from_occlusion, hash_u32, hemisphere_kernel, is_occluded, kernel_dir, kernel_scale,
    kernel_uniform, normal_from_neighbors, reconstruct_view_pos, SsaoSettings, DEFAULT_SSAO_BIAS,
    DEFAULT_SSAO_INTENSITY, DEFAULT_SSAO_RADIUS, DEFAULT_SSAO_SAMPLES, MAX_SSAO_INTENSITY,
    MAX_SSAO_RADIUS, MAX_SSAO_SAMPLES, MIN_AO_FACTOR, MIN_SSAO_BIAS, MIN_SSAO_RADIUS,
    MIN_SSAO_SAMPLES,
};
pub use terrain::{
    TerrainPatch, TERRAIN_MAX_PATCHES, TERRAIN_MAX_RESOLUTION, TERRAIN_MIN_SIZE,
    TERRAIN_NAME_MAX_LEN,
};
pub use text::{
    estimate_text_height, estimate_text_width, layout_text, measure_text, ApproxMetrics, FontSet,
    GlyphBitmap, GlyphMetric, GlyphSource, LaidOutLine, LineMetrics, MetricsSource, PlacedGlyph,
    ScreenText, TextAlign, TextLayout, TextMeasure,
};
pub use texture_slot::{classify_slot, TextureSlot};
pub use transform::{
    safe_scale_component, world_normal_matrix, Transform, MIN_LINEAR_SCALE, SINGULAR_DET_EPS,
};
pub use ui::{
    find, find_mut, hit_test, hit_test_key, merge_same_key, remove, resolve_rect, sorted_for_draw,
    upsert, upsert_styled, Anchor, UiElement, UiEvent, UiEventKind, UiInteraction, UiKind, UiRect,
    UiUnit, UiUpsert, UiValue, DEFAULT_BORDER_WIDTH, MAX_UI_ELEMENTS, MAX_UI_EVENTS_PER_FRAME,
};
pub use uv_anim::{UvKey, UvTrack};
pub use uv_transform::{
    UvTransform, UV_SLOT_ANISOTROPY, UV_SLOT_BASE_COLOR, UV_SLOT_CLEARCOAT,
    UV_SLOT_CLEARCOAT_NORMAL, UV_SLOT_CLEARCOAT_ROUGHNESS, UV_SLOT_COUNT,
    UV_SLOT_DIFFUSE_TRANSMISSION, UV_SLOT_DIFFUSE_TRANSMISSION_COLOR, UV_SLOT_EMISSIVE,
    UV_SLOT_IRIDESCENCE, UV_SLOT_IRIDESCENCE_THICKNESS, UV_SLOT_METALLIC_ROUGHNESS,
    UV_SLOT_MULTISCATTER_COLOR, UV_SLOT_NORMAL, UV_SLOT_OCCLUSION, UV_SLOT_RETROREFLECTION,
    UV_SLOT_SCATTER_STRENGTH, UV_SLOT_SHEEN_COLOR, UV_SLOT_SHEEN_ROUGHNESS, UV_SLOT_SPECULAR,
    UV_SLOT_SPECULAR_COLOR, UV_SLOT_THICKNESS, UV_SLOT_TRANSMISSION,
};
pub use visibility_anim::{VisibilityKey, VisibilityTrack};

/// 单元测试的落盘暂存目录：GNU 链接的测试可执行文件在本机可能被拒绝创建
/// 系统 Temp 目录（os error 5），因此统一走 `target/` 下的暂存目录。
/// （集成测试用 `CARGO_TARGET_TMPDIR`；这里面向 `#[cfg(test)]` 单元测试。）
#[cfg(test)]
pub(crate) fn test_scratch_dir(prefix: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-scratch")
        .join(format!("{prefix}-{}", std::process::id()))
}
