//! wgpu 渲染器：单一前向管线 + 实例化绘制。
//!
//! 场景（`r3e_core::Scene`）是唯一真源，渲染器每帧从场景重建实例数据，
//! 因此脚本或 JSON 对物件的任何修改都会在下一帧直接反映到画面上。

mod backend;
mod buffers;
mod capture;
// B-1：KTX2 的 BC7 块直传（建纹理 + 逐级 write_texture + 开关解析）。
mod compressed;
mod double_sided_pipeline;
mod frame;
mod hair_support;
mod init;
mod instancing;
mod library_swap;
mod material;
/// 材质 group1 的 binding 集合单一真源：`shader_variants` 也要用它拼主 layout 形状。
pub(crate) use material::material_layout;
mod mesh_cache;
mod morph_alloc;
mod multi_view;
mod nontri_pipeline;
mod pass;
mod planar_reflection;
mod post_overlays;
mod probe_capture;
mod shadow;
mod staging;
mod state;
mod stats;
mod terrain_pass;
mod transmission_pass;
mod types;
mod uniforms;
mod upload;
pub mod variant_pipelines;
mod view_composite;

#[cfg(test)]
mod tests;

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const INITIAL_INSTANCE_CAPACITY: u64 = 512;
/// 主通道的 MSAA 采样数（扩展十九）。
///
/// 4× 是 wgpu 三大后端（Vulkan / Metal / DX12）对 `Rgba16Float` 的共同下限，
/// 取它才能保证「同一份代码在哪都能跑」。主通道在多重采样附件上光栅化，
/// pass 结束时由硬件 resolve 到单采样 HDR 目标 —— 后处理链仍然只看到单采样纹理。
pub const MSAA_SAMPLE_COUNT: u32 = 4;
/// 蒙皮网格做视锥剔除时的包围盒外扩比例：动画形变会超出静止姿态的 AABB。
const SKIN_CULL_MARGIN: f32 = 0.25;

// ---- 对外 API（路径与拆分前一致，`lib.rs` 与本 crate 外部引用均不变）----
pub use mesh_cache::{LayeredProvider, MeshCache};
pub use state::Renderer;
pub use stats::{CapturedFrame, CullStats, InstanceUploadStats, RenderStats};
pub use uniforms::{
    LightsUniform, LocalLightRaw, LocalShadowUniform, LIGHTS_UNIFORM_SIZE, LOCAL_LIGHT_STRIDE,
    LOCAL_SHADOW_NORMAL_BIAS, LOCAL_SHADOW_SLOT_STRIDE, LOCAL_SHADOW_UNIFORM_SIZE,
};

// ---- crate 内部跨模块可见（拆分前是同文件私有项）----
/// B4：槽容量的单一常量 —— 缓冲尺寸与实例表步长都从这两个数推出来。
pub(crate) use crate::mesh::{MORPH_SLOT_ATTR_WORDS, MORPH_SLOT_CAPACITY};
pub(crate) use crate::pbr::SceneMaterialKey;
pub(crate) use buffers::{
    create_black_cube_array_texture, create_black_cube_texture, create_depth_placeholder,
    create_depth_target, create_flat_normal_texture, create_local_shadow_target,
    create_msaa_targets, create_shadow_bind_group, create_shadow_target,
    create_solid_rgba16_texture, create_unlit_mask_target, create_white_array_texture,
    create_white_texture, upload_texture, ShadowBindInputs, TextureColorSpace,
};
pub(crate) use hair_support::PartClass;
pub(crate) use material::MaterialCache;
pub(crate) use mesh_cache::{GpuMesh, GpuPart, MeshMorph, MAX_MORPH_TABLE_FLOATS};
pub(crate) use pass::PartFilter;
mod mesh_morph;
pub(crate) use staging::{staging_enabled_from_env, StagingTarget, UploadStaging};
pub(crate) use stats::StagingStats;
pub(crate) use types::{
    instance_count, morph_upload, shadow_runs, DrawGroup, EnvProbeGpu, InstancePlan, MorphUpload,
    ShadowPlan, ShadowSubmit,
};
pub(crate) use uniforms::{
    max_axis_scale, pack_fog_volumes, CameraUniform, MaterialKey, ShadowPassUniform, ShadowUniform,
};
pub(crate) use upload::upload_mesh;
