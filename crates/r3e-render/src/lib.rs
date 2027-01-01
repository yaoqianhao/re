//! 渲染层对外出口。
//!
//! S1 起内置图元的几何生成不再属于本 crate：请用 `r3e_core::procedural::builtin_mesh`
//! 或 `r3e_core::ProceduralProvider`。这里只导出 wgpu 布局与渲染器本体。

pub mod edge_pass;
pub mod envprobe;
pub mod fluid_smoke;
pub mod froxel;
pub mod gfx;
pub mod god_rays;
pub mod gpu_caps;
pub mod gpu_particle;
pub mod instance_upload;
pub mod mesh;
pub mod occlusion;
pub mod particle;
pub mod pbr;
pub mod pbr_pack;
pub mod postfx;
pub mod renderer;
pub mod scatter_pass;
pub mod shader_variants;
pub mod skybox;
pub mod splat;
pub mod splat_pass;
pub mod ssao;
pub mod terrain;
pub mod text;
pub mod trail_ribbon;
pub mod transparency;
pub mod ui;
pub(crate) mod ui_texture;
pub mod upload_staging;
pub mod view;
pub mod volfog;
pub(crate) mod water;
pub(crate) mod water_sim;

pub use envprobe::{
    encode_faces, f16_to_f32, f32_to_f16, mip_lod, EnvProbeFaceUpload, EnvProbeSource,
    EnvProbeStats, CUBE_FACES, DUMMY_CUBE_FACE_SIZE, ENV_CUBE_BINDING,
};
pub use gfx::{
    api_was_explicitly_requested, backend_was_explicitly_requested, default_api, preference,
    selection, GfxApi, GfxInfo, GfxPlatform, GfxSelection, RenderBackend, SelectionSource, API_ENV,
    AUTO, PLATFORM_PREFERENCE,
};
pub use gpu_caps::{
    backend_bit, backend_from_name, backend_matches, backend_name, describe_features,
    describe_requested, parse_backends, requested_backends, requested_backends_from, FeatureReport,
    RequestedBackends, BACKEND_ENV,
};
pub use instance_upload::{plan_upload, UploadPlan, MAX_RANGES, MERGE_GAP};
pub use mesh::{group_morph_weights, vertex_layout, InstanceRaw, MORPH_WEIGHT_GROUPS};
pub use occlusion::{
    OcclusionCuller, OcclusionStats, DEFAULT_READBACK_INTERVAL, MAX_READBACK_INTERVAL,
    MIN_READBACK_INTERVAL,
};
pub use particle::{ParticleSprite, TexturedSpriteGroup};
pub use pbr::{MaterialUniform, SceneMaterialKey, SurfaceKey};
pub use postfx::{PostFxPass, PostFxStats, BLOOM_LEVELS, HDR_FORMAT};
pub use renderer::{
    CapturedFrame, CullStats, LayeredProvider, LightsUniform, LocalLightRaw, LocalShadowUniform,
    MeshCache, RenderStats, Renderer, LIGHTS_UNIFORM_SIZE, LOCAL_LIGHT_STRIDE,
    LOCAL_SHADOW_NORMAL_BIAS, LOCAL_SHADOW_SLOT_STRIDE, LOCAL_SHADOW_UNIFORM_SIZE,
    MSAA_SAMPLE_COUNT,
};
pub use ssao::{SsaoPass, SsaoStats, AO_FORMAT, AO_PASSES_PER_FRAME};
pub use terrain::{
    layer_index, mix_layers, needs_u32_indices, normalise_weights, pack_vertices,
    terrain_vertex_layout, TerrainDrawItem, TerrainLayersUniform, TerrainPass, TerrainVertex,
    CAMERA_UNIFORM_BYTES, TERRAIN_ATTRIBUTES, TERRAIN_LAYER_COUNT, TERRAIN_VERTEX_STRIDE,
    TERRAIN_WGSL,
};
pub use text::{GlyphUpload, TextBuild, TextInstance, TextPass, TextStats};
pub use trail_ribbon::{build_ribbon_mesh, RibbonMesh, RibbonVertex};
pub use ui::{
    images_to_load, plan_ui, plan_ui_limited, UiBatch, UiBuild, UiImageProvider, UiInstance,
    UiPass, UiStats, MAX_UI_QUADS, MAX_UI_TEXTURE_DIM,
};
pub use upload_staging::{
    pack_runs, slot_bytes, slot_fit, SlotFit, SlotRing, StagedCopy, StagedPack, STAGING_ALIGN,
    STAGING_MAX_BYTES, STAGING_MIN_BYTES, STAGING_SLOTS,
};
pub use view::{
    collect_view, collect_views, PixelRect, RenderView, ViewCollection, ViewFilter, Viewport,
};
