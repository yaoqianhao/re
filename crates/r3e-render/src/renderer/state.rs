use std::collections::HashMap;
use std::sync::Arc;

use r3e_core::mesh::MeshProvider;
use r3e_core::{Aabb, CasterTree, EnvironmentSettings, MeshRef, Sh9};

use crate::mesh::InstanceRaw;
use crate::occlusion::OcclusionCuller;
use crate::postfx::PostFxPass;
use crate::ssao::SsaoPass;
use crate::text::{TextPass, TextStats};
use crate::ui::{UiImageProvider, UiPass, UiStats};
use crate::volfog::VolFogPass;

use super::*;

// 部分纹理字段（透射 placeholder / backface 纹理）由对应 view 间接持有，
// 保留为资源生命周期锚点；逐字段读取点已随 P0→B 级升级迁移。
#[allow(dead_code)]
pub struct Renderer {
    pub(crate) particle_sprites: Vec<crate::particle::ParticleSprite>,
    pub(crate) particle_additive_sprites: Vec<crate::particle::ParticleSprite>,
    /// CPU sprite 贴图路径：按贴图分组的 sprite（方案 C 逐点雾）。
    pub(crate) textured_particle_sprites: Vec<crate::particle::TexturedSpriteGroup>,
    pub(crate) particle_pass: Option<crate::particle::ParticlePass>,
    /// 方案 C：连续 ribbon 拖尾 pass（顶点+索引），缺省 None 零开销。
    pub(crate) trail_ribbon_pass: Option<crate::trail_ribbon::TrailRibbonPass>,
    pub(crate) trail_ribbon_vertices: Vec<crate::trail_ribbon::RibbonVertex>,
    pub(crate) trail_ribbon_indices: Vec<u32>,
    /// 水模拟视觉层（Phase 2）：水面网格 + 水下整屏叠加，懒创建（无可见水体时为 None）。
    pub(crate) water_pass: Option<crate::water::WaterPass>,
    /// 网格水体求解场快照（Phase 3）：物理每帧推进后由 runtime 写入，水面 pass 上传纹理。
    pub(crate) fluid_fields: Vec<r3e_core::FluidField>,
    /// B8-b：`KHR_gaussian_splatting` 的 splat pass。
    ///
    /// **懒创建**：只有场景里真有 splat 时才建管线与缓冲，没有 splat 的场景
    /// 连 `Option` 都一直是 `None` —— 这是零迁移的构造性保证。
    pub(crate) splat_pass: Option<crate::splat::SplatPass>,
    /// 本帧 splat 的收集读数（`prepare_splats` 填，`render` 抄进 `RenderStats`）。
    pub(crate) splat_stats: crate::splat::SplatStats,
    /// 当前视图的光学频道掩码（C21）：缺省 `["default"]`；单视图默认路径使用。
    pub(crate) view_channels: r3e_core::ChannelMask,
    /// 多视图/分屏运行态：视图列表、逐视图相机/统计、离屏目标与合成通道。
    pub(crate) multi_view: super::multi_view::MultiViewState,
    pub(crate) gpu_particle_pass: Option<crate::gpu_particle::GpuParticlePass>,
    pub(crate) gpu_particle_errors: Vec<(u64, String)>,
    pub(crate) particle_texture_provider: Option<std::sync::Arc<dyn UiImageProvider>>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    /// 扩展四十四：设备能力摘要（纯数据）。**上层唯一可见的设备身份** ——
    /// 它不含任何图形库类型，换 API 时这个字段与它的访问器都不用动。
    /// 原来散在这里的 `AdapterInfo` / `Features` / `Backends` 三个 wgpu 类型
    /// 已随设备获取逻辑一起下沉到 `gfx::backend`。
    pub(crate) gfx_info: crate::gfx::GfxInfo,
    /// 窗口 swapchain。离屏构造（`new_offscreen`，启动器内嵌预览）为 `None`。
    pub(crate) surface: Option<wgpu::Surface<'static>>,
    pub(crate) config: wgpu::SurfaceConfiguration,
    pub(crate) size: (u32, u32),
    pub(crate) pipeline: wgpu::RenderPipeline,
    /// 双面不透明管线：与 `pipeline` 逐字段一致，唯独 `cull_mode = None`。
    /// 供 glTF `doubleSided=true` 的材质使用；背面法线由 shader 按 alpha.w 翻转。
    pub(crate) double_sided_pipeline: wgpu::RenderPipeline,
    /// H1 毛发三件套：主前向 / 阴影 / 深度预通道。
    pub(crate) hair_pipelines: super::hair_support::HairPipelines,
    /// 阶段 C：非三角图元 pipeline（PointList / LineList）。
    /// 与主管线同 shader/layout，只有 topology 与 cull_mode 不同。
    pub(crate) point_pipeline: wgpu::RenderPipeline,
    pub(crate) line_pipeline: wgpu::RenderPipeline,
    /// 扩展贴图 shader 变体的 pipeline/layout 缓存（懒创建，mask=NONE 走主 pipeline）。
    pub(crate) variant_pipelines: crate::renderer::variant_pipelines::VariantPipelines,
    /// 半透明管线（扩展十九）：与 `pipeline` 同着色器、同 alpha 混合，
    /// 唯一差别是 `depth_write_enabled = false` —— 半透明物件要参与深度测试
    /// （近处仍能挡住远处），但不能把深度写进去，否则会挡掉后画的同类物件。
    pub(crate) transparent_pipeline: wgpu::RenderPipeline,
    /// 半透明段的**单面**管线（B 级 · 透射剔除口径）。
    ///
    /// 参考渲染器 `renderer.js:2282-2290` 只在 `material.doubleSided` 为真时
    /// `disable(GL.CULL_FACE)`，否则一律 `enable` + `cullFace(GL.BACK)` —— 剔除
    /// 设置只认材质声明，与「这段是不是透射段」无关。`transparent_pipeline` 过去
    /// 为了薄面片（树叶 / 水面）固定 `cull_mode: None`，于是没有声明 `doubleSided`
    /// 的透射玻璃**内外壁都画**：后画的一片覆盖先画的一片，`uv` 取到的是背面那
    /// 一层的坐标，`baseColor` 采样点整体偏移（GlassHurricaneCandleHolder 的
    /// 绿 glTF logo 因此消失）。这条管线把剔除交还给材质声明。
    pub(crate) transparent_culled_pipeline: wgpu::RenderPipeline,
    /// 深度预通道（扩展十九）：单采样、无颜色目标，只给遮蔽通道供深度。
    pub(crate) depth_prepass_pipeline: wgpu::RenderPipeline,
    pub(crate) camera_buffer: wgpu::Buffer,
    pub(crate) camera_bind_group: wgpu::BindGroup,
    /// C-4：散射 LUT pre-pass 专用相机 uniform（与主通道同一份数据，
    /// 只把 `scatter_lut.x` 置 1）。无散射材质时不写、也不用。
    pub(crate) camera_lut_buffer: wgpu::Buffer,
    pub(crate) camera_lut_bind_group: wgpu::BindGroup,
    pub(crate) depth_view: wgpu::TextureView,
    /// 单采样深度纹理本体（`depth_view` 的来源）。扩展二十二要把它整张 copy
    /// 到回读缓冲，所以除了 view 还得握着 texture。
    pub(crate) depth_texture: wgpu::Texture,
    /// 遮挡剔除的深度读回与金字塔缓存（扩展二十二）。开关关闭时它一个 GPU
    /// 命令都不产生。
    pub(crate) occlusion: OcclusionCuller,
    /// MSAA 多重采样颜色附件（`MSAA_SAMPLE_COUNT` 样本，`HDR_FORMAT`）。
    /// 主通道写它，pass 结束时 resolve 到 `postfx.hdr_view()` 的单采样目标。
    pub(crate) _msaa_color: wgpu::Texture,
    pub(crate) msaa_color_view: wgpu::TextureView,
    /// MSAA 深度附件。**不 resolve**：深度不能跨样本解析，需要单采样深度的
    /// 遮蔽通道改吃深度预通道写出的 `depth_view`。
    pub(crate) _msaa_depth: wgpu::Texture,
    pub(crate) msaa_depth_view: wgpu::TextureView,
    pub(crate) mesh_cache: MeshCache,
    pub(crate) material_cache: MaterialCache,
    /// 每帧从场景同步的「资产 → 当前材质变体序号」（`KHR_materials_variants`）。
    /// 没选变体的资产不在这张表里，因此无变体资产的绘制路径与之前逐字节相同。
    pub(crate) material_variant_selection: std::collections::HashMap<r3e_core::AssetId, u16>,
    pub(crate) instance_buffer: wgpu::Buffer,
    pub(crate) instance_capacity: u64,
    /// 扩展三十一：**上一帧真正传上 GPU 的实例记录**的影子副本。
    /// 脏段判定拿它和本帧的 `all` 逐字节比，所以它必须与 `instance_buffer` 的
    /// 内容严格同步 —— 缓冲换代（`instance_capacity` 扩容）时必须一起清空，
    /// 否则会把「新缓冲里的未初始化字节」当成已上传内容。
    pub(crate) instance_shadow: Vec<InstanceRaw>,
    /// 扩展三十一：本帧的上传读数，`render` 收尾时抄进 `RenderStats`。
    pub(crate) instance_upload: InstanceUploadStats,
    /// 扩展三十一：累计换代次数（缓冲重建次数），放渲染器里才不会被每帧
    /// 重建的 `RenderStats` 清零。
    pub(crate) instance_upload_resets: u64,
    /// P4：全体蒙皮实例共用的关节矩阵 storage buffer（容量固定为
    /// `MAX_JOINT_MATRICES` 个 mat4，约 256 KiB）。
    pub(crate) joint_buffer: wgpu::Buffer,
    pub(crate) joint_bind_group: wgpu::BindGroup,
    /// 扩展三十六：全体网格共用的形变增量表（与关节同组，binding 1）。
    /// 容量固定（[`MAX_MORPH_TABLE_FLOATS`]），内容随 `MeshCache::morph_version` 变化重写。
    pub(crate) morph_buffer: wgpu::Buffer,
    /// P5 / B4：每实例 morph 权重（`MORPH_SLOT_CAPACITY` 个 f32）与槽序号
    /// （`MORPH_SLOT_ATTR_WORDS` 个 u32）的 storage buffer；步长由这两个常量推出来。
    pub(crate) morph_weight_buffer: wgpu::Buffer,
    pub(crate) morph_slot_buffer: wgpu::Buffer,
    /// 每帧收集的 morph 实例数据（按下标对应实例 meta_x 高 16 位）。
    pub(crate) morph_instance_weights: Vec<f32>,
    pub(crate) morph_instance_slots: Vec<u32>,
    /// 已传上 GPU 的表版本。与缓存版本不等才重写 —— 静态场景下这里一帧零开销。
    pub(crate) morph_uploaded_version: u64,
    /// 重写中转：先拷进这里再 `write_buffer`，避免每次借用冲突与临时分配。
    pub(crate) morph_scratch: Vec<f32>,
    /// 形变表累计上传次数与当前规模，进 `RenderStats`。
    pub(crate) morph_uploads: u64,
    pub(crate) morph_floats: u64,
    /// 每帧收集的关节矩阵，扁平存 16 个 f32 / 矩阵，直接 memcpy 上传。
    pub(crate) joint_scratch: Vec<[f32; 16]>,
    /// 扩展三十二：**上一帧真正传上 GPU 的关节矩阵**的影子副本。
    /// 与 `joint_buffer` 内容严格同步；无蒙皮帧（`joint_scratch` 为空）时一起清空，
    /// 下一帧若又有蒙皮就自动退化为全量。
    pub(crate) joint_shadow: Vec<[f32; 16]>,
    /// 扩展三十二：关节矩阵的脏段上传读数。关节缓冲容量固定
    /// （`MAX_JOINT_MATRICES`）不换代，所以这里的 `resets` 恒为 0。
    pub(crate) joint_upload: InstanceUploadStats,
    /// 扩展三十五：暂存环（实例 + 关节共用）。脏段数据先在这里攒成一帧一次写入，
    /// 再由编码器按段块拷贝到目标缓冲；多帧飞行保证 GPU 在读的槽不被覆盖。
    pub(crate) staging: UploadStaging,
    /// 阶段 D / 扩展十六：方向光阴影贴图数组（`MAX_CASCADES` 层）+ 比较采样器。
    pub(crate) shadow_size: u32,
    pub(crate) _shadow_texture: wgpu::Texture,
    /// 整张纹理数组的视图：主通道按级下标采样。
    pub(crate) shadow_view: wgpu::TextureView,
    /// 每层的单独视图：第 i 层作为第 i 级深度 pass 的渲染目标。
    pub(crate) shadow_layer_views: Vec<wgpu::TextureView>,
    pub(crate) shadow_sampler: wgpu::Sampler,
    pub(crate) shadow_layout: wgpu::BindGroupLayout,
    pub(crate) shadow_bind_group: wgpu::BindGroup,
    pub(crate) shadow_uniform: wgpu::Buffer,
    /// P0 透射采样资源（group 3 binding 8/9/10）。P1 会替换为 scene_snapshot。
    pub(crate) trans_white_view: wgpu::TextureView,
    pub(crate) trans_depth_placeholder: wgpu::TextureView,
    pub(crate) trans_sampler: wgpu::Sampler,
    /// P1：已 resolve 的 HDR 场景颜色快照（透射折射采样源）。
    pub(crate) scene_snapshot: wgpu::Texture,
    pub(crate) scene_snapshot_view: wgpu::TextureView,
    /// snapshot mip 链生成 pass。
    pub(crate) snapshot_mip_pass: crate::renderer::transmission_pass::SnapshotMipPass,
    /// B 级升级：backface 厚度纹理（R16Float）与视图。
    pub(crate) backface_depth_texture: wgpu::Texture,
    pub(crate) backface_depth_view: wgpu::TextureView,
    /// 优化2：backface pass 的深度附件（Greater 测试保留最近背面）。
    pub(crate) backface_test_texture: wgpu::Texture,
    pub(crate) backface_test_view: wgpu::TextureView,
    pub(crate) backface_pipeline: wgpu::RenderPipeline,
    /// backface pass 专用的 shadow bind group（binding 11 指向 placeholder，避免写读冲突）。
    pub(crate) backface_shadow_bind_group: wgpu::BindGroup,
    /// KHR_materials_unlit 掩码目标（R8Unorm，1 = unlit）。composite 读它分流
    /// 色调映射（对齐参考渲染器 MRT 的 `toneMapFlag`）。
    pub(crate) unlit_mask_texture: wgpu::Texture,
    pub(crate) unlit_mask_view: wgpu::TextureView,
    /// 掩码通道管线：只写 mask（`fs_unlit_mask`），布局与主管线一致。
    pub(crate) unlit_mask_pipeline: wgpu::RenderPipeline,
    /// 掩码通道双面/半透明变体（cull=None、不写深度），口径同主通道。
    pub(crate) unlit_mask_any_pipeline: wgpu::RenderPipeline,
    /// 扩展十五：局部光源表 uniform（1 个计数 + 16 盏灯）——随 `shadow_bind_group`
    /// 一起以 group(3) binding(4) 绑定，不单开绑定组。
    pub(crate) lights_buffer: wgpu::Buffer,
    /// 阴影通道专用：每级一份「只含光源正交矩阵」的 uniform 与绑定组
    /// （见 `ShadowPassUniform`）。每级一次 pass，矩阵各自独立。
    pub(crate) shadow_pass_bind_groups: Vec<wgpu::BindGroup>,
    pub(crate) shadow_pass_uniforms: Vec<wgpu::Buffer>,
    /// 扩展十八 C：局部光源阴影图（`MAX_LOCAL_SHADOW_LAYERS` 层）+ 每层视图。
    /// 尺寸固定为 `DEFAULT_LOCAL_SHADOW_SIZE`，不跟方向光的 `shadow.size` 联动。
    pub(crate) local_shadow_size: u32,
    pub(crate) _local_shadow_texture: wgpu::Texture,
    pub(crate) local_shadow_view: wgpu::TextureView,
    pub(crate) local_shadow_layer_views: Vec<wgpu::TextureView>,
    pub(crate) local_shadow_uniform: wgpu::Buffer,
    /// 局部阴影每层一份的「单矩阵」uniform 与绑定组（深度 pass 用）。
    pub(crate) local_shadow_pass_uniforms: Vec<wgpu::Buffer>,
    pub(crate) local_shadow_pass_bind_groups: Vec<wgpu::BindGroup>,
    pub(crate) shadow_pipeline: wgpu::RenderPipeline,
    /// M1 文字渲染：屏幕空间 2D 文本通道，与 3D 主通道完全独立。
    pub(crate) text: TextPass,
    /// M1 最小 UI：屏幕空间 2D UI 通道（矩形 / 边框 / 图片），与文本通道同构但独立。
    pub(crate) ui: UiPass,
    /// 离屏 HDR 目标 + 泛光链 + composite（扩展十三）。常驻：即使场景没有
    /// `postfx` 段，主通道也要先写进 HDR 目标再由它直通到 surface。
    pub(crate) postfx: PostFxPass,
    /// 屏幕空间环境光遮蔽（扩展十七）：吃主通道的深度，产出 AO 图给 composite。
    /// 常驻但只在场景开了 `postfx.ssao` 时提交命令。
    pub(crate) ssao: SsaoPass,
    /// B7a L4 程序噪声雾场：半分辨率 raymarch → 散射图 → 混合进 HDR。
    /// 常驻但只在场景开了 `volumetric_fog` 时提交命令。
    pub(crate) volfog: VolFogPass,
    /// B8 屏幕空间 God Rays：半分辨率遮挡图 → 径向累积 → HDR 加法混合。
    /// 常驻但只在场景开了 `god_rays` 时提交命令。
    pub(crate) god_rays: crate::god_rays::GodRaysPass,
    /// 造边后处理（P9）：描边 + 遮挡高亮，缺省关闭时零命令。
    pub(crate) edge_pass: crate::edge_pass::EdgePass,
    /// C-4 屏幕空间次表面散射：散射材质 LUT pre-pass + Burley 卷积，
    /// 无散射材质时两段全部跳过（零迁移）。
    pub(crate) scatter_pass: crate::scatter_pass::ScatterPass,
    /// B7f froxel 注入：GPU 粒子 → 线性化 3D 密度格。常驻，关闭时零命令。
    pub(crate) froxel: crate::froxel::FroxelPass,
    /// B13 NS 流体烟雾求解：常驻，场景 `volumetric_fog.fluid` 关闭时零命令。
    pub(crate) fluid_smoke: crate::fluid_smoke::FluidSmokePass,
    /// 环境探针（扩展十二）的球谐缓存。`Sh9::project` 要做 2048 次天空采样，
    /// 每帧重算是纯浪费——只在场景 `environment` 段真的变了才重投影。
    pub(crate) env_cache: Option<EnvironmentSettings>,
    pub(crate) env_sh: Sh9,
    /// 累计做过几次球谐投影（只增不减）。正常连续帧里应保持不变——
    /// 若它逐帧增长，说明缓存键比较失效、正在每帧重算。
    pub(crate) env_builds: u64,
    /// 扩展二十三：当前生效的 HDR 反射探针。
    ///
    /// `None` = 没有探针，着色器 `env_probe.x = 0`，镜面走解析天空（画面与扩展十二一致）。
    /// `Some` 里握着 GPU 立方体的所有权（view 已交给材质缓存）与本帧统计。
    pub(crate) env_probe: Option<EnvProbeGpu>,
    /// 天空盒 pass（B 级对齐）：画预滤波环境立方体作为背景。
    ///
    /// **零迁移**：只有场景显式要求（`EnvironmentMapSettings::background`）才绘制，
    /// 否则本帧一个命令都不发，画面与改造前逐字节相同。
    pub(crate) skybox: crate::skybox::SkyboxPass,
    /// G4-P1：局部探针 cube array 的所有者。view 已交给材质缓存，这里保活纹理。
    pub(crate) probe_array_texture: Option<wgpu::Texture>,
    /// IBL：Split-Sum BRDF LUT 的纹理与视图。纯数学积分、与环境无关，
    /// 所以算一次就缓存住（1024² × 512 样本，约 0.6 s），换场景不重算。
    pub(crate) brdf_lut_texture: Option<wgpu::Texture>,
    pub(crate) brdf_lut_cache: Option<wgpu::TextureView>,
    /// IBL：Lambertian 漫反射立方体。依赖环境内容，每次换探针重建。
    pub(crate) lambertian_texture: Option<wgpu::Texture>,
    /// IBL：sheen 的 Charlie 预滤波立方体（binding 39）。依赖环境内容，换探针重建。
    pub(crate) sheen_env_texture: Option<wgpu::Texture>,
    /// G4-P1：当前生效的局部探针参数（position.xyz+radius / intensity+lodBias），
    /// 每帧填进 CameraUniform，索引与 array layer 1..N 对应。
    pub(crate) probe_data: Vec<[f32; 8]>,
    /// G4-P2：本帧主 camera uniform 的副本，供 cubemap 捕获复用光照/雾/环境设置
    /// （只替换 view_proj / camera_pos / env_probe.x）。
    pub(crate) last_camera_uniform: CameraUniform,
    /// G4-P2：六面捕获资源（face_size 变化时重建）。
    pub(crate) probe_capture: Option<super::probe_capture::ProbeCapturePass>,
    /// G4-P2：各探针当前生效的预滤波数据（index 0 = 全局，1..N = 局部）。
    /// capture 刷新后替换对应项并重建 cube array。
    pub(crate) probe_envs: Vec<Option<r3e_core::PrefilteredEnv>>,
    /// G4-P2：本帧是否刚完成一次捕获（供统计/测试）。
    pub(crate) probe_captures: u64,
    /// G4-P2：独立的捕获帧计数（每帧 +1），避免依赖 scene.frame 的 headless 异常。
    pub(crate) probe_frame_counter: u64,
    /// G4-P2：每个局部捕获探针独立的帧计数（与 probe_data 下标对齐）。
    /// 多探针时各自的 refresh_every 独立生效。
    pub(crate) probe_capture_ticks: Vec<u64>,
    /// G4-P2：轮转游标——每帧只捕获一个探针，从游标之后开始找 due 者，避免饥饿。
    pub(crate) probe_capture_cursor: usize,
    /// G4-P2：本帧已编码的捕获目标槽位（主 submit 后 finish）。
    pub(crate) pending_capture_slot: Option<usize>,
    /// G4-P3：平面反射 RTT 通道（scene.planar_reflections 变化时重建）。
    pub(crate) planar_pass: Option<super::planar_reflection::PlanarReflectionPass>,
    /// G4-P3：已装载的反射尺寸（与 scene.planar_reflections 对齐，用于检测变化）。
    pub(crate) planar_sizes: Vec<u32>,
    /// G4-P2：建 capture pipeline 所需的布局/着色器引用（与主 pipeline 同源）。
    pub(crate) probe_capture_resources: Option<(
        wgpu::PipelineLayout,
        wgpu::BindGroupLayout,
        std::sync::Arc<wgpu::ShaderModule>,
    )>,
    /// 扩展二十五：遮挡体的层级树缓存。
    ///
    /// 拓扑（父子关系）随场景结构走，只在 `Scene::layout_version` 前进时重建；
    /// 每帧只刷新各节点的实例包围盒并重聚合子树盒。零 GPU 依赖，纯 CPU 判定。
    pub(crate) caster_tree: Option<CasterTree>,
    /// 节点 id → 树节点下标（与 `caster_tree` 同寿命）。
    pub(crate) caster_slots: HashMap<r3e_core::NodeId, usize>,
    /// `caster_slots` / `caster_tree` 对应的场景结构版本。
    pub(crate) caster_layout: u64,
    /// 本帧各节点自身的实例包围盒（长度 = 树节点数，逐帧覆写）。
    pub(crate) caster_node_bounds: Vec<Aabb>,
    /// 本帧各节点自身的实例数（长度 = 树节点数，逐帧覆写）。
    pub(crate) caster_node_casts: Vec<u32>,
    /// 本帧实例 → 树节点下标的映射（与实例缓冲同序；映射不到的填 `usize::MAX`，
    /// 由 `expand_masks` 的 fail-open 兜成全保留）。
    pub(crate) caster_instance_nodes: Vec<usize>,
    /// 累计重建层级树的次数（只增不减，观测缓存是否真的生效）。
    pub(crate) caster_tree_builds: u64,
    /// 扩展二十九：主通道视锥剔除的层级树缓存。
    ///
    /// 与 `caster_tree` **分开一棵**：那棵只装「进桶的遮挡体」（被视锥剔掉的实例根本
    /// 不在里面），这棵要装「场景里所有可见节点」—— 整枝预筛必须看得见会被剔的实例，
    /// 否则子树盒会缩水成「只剩可见实例」，反而把本该保留的枝剪掉。两者语义不同，
    /// 共用一棵会互相踩。拓扑同样只在 `Scene::layout_version` 前进时重建。
    pub(crate) cull_tree: Option<CasterTree>,
    /// 节点 id → 视锥树节点下标（与 `cull_tree` 同寿命）。
    pub(crate) cull_slots: HashMap<r3e_core::NodeId, usize>,
    /// `cull_tree` / `cull_slots` 对应的场景结构版本。
    pub(crate) cull_layout: u64,
    /// 本帧各节点自身的实例包围盒（长度 = 树节点数，逐帧覆写）。
    pub(crate) cull_node_bounds: Vec<Aabb>,
    /// 本帧各节点自身的实例数（长度 = 树节点数，逐帧覆写）。
    pub(crate) cull_node_casts: Vec<u32>,
    /// 累计重建主通道视锥树的次数。
    pub(crate) cull_tree_builds: u64,
    /// M2-C03b 地形通道：场景有地形时由运行时把「本帧该画什么」递进来，这里只负责
    /// 上传缓冲与往主通道提交。`None` = 场景没有地形，此时**连管线都不建** ——
    /// 地形是可选内容，不该让不用它的场景多付一份常驻成本。
    pub(crate) terrain: Option<crate::terrain::TerrainPass>,
    /// 待上传的地形几何。`Some` = 有脏数据（首帧 / LOD 变化 / 换场景），
    /// `None` = 缓冲已是最新。逐帧比对上万顶点去判等是白费，判重交给装配层。
    pub(crate) terrain_dirty: Option<crate::terrain::TerrainDrawItem>,
    /// 地形材质层参数（4 层基色 + shaping）。每帧随相机一起重传，代价是一次 96 字节写。
    pub(crate) terrain_layers: crate::terrain::TerrainLayersUniform,
    pub(crate) stats: RenderStats,
}

impl Renderer {
    /// 当前视图的光学频道掩码（C21）。缺省 `ChannelMask::DEFAULT`（`["default"]`）。
    pub fn view_channels(&self) -> r3e_core::ChannelMask {
        self.view_channels
    }

    /// 设置当前视图的光学频道；下一帧渲染收集生效（只改可见性，不改物理/碰撞）。
    pub fn set_view_channels(&mut self, channels: r3e_core::ChannelMask) {
        self.view_channels = channels;
    }

    /// 显式多视图/分屏列表（空 = 单视图默认路径）。
    pub fn views(&self) -> &[crate::view::RenderView] {
        &self.multi_view.views
    }

    /// 设置多视图/分屏：每个视图自带相机、频道掩码与归一化视口；下一帧渲染生效。
    ///
    /// 列表非空时渲染器逐视图独立收集/光照/阴影并合成到各自视口；传空列表回到
    /// 单视图默认路径（`set_view_channels` + `scene.camera` + 全屏）。
    pub fn set_views(&mut self, mut views: Vec<crate::view::RenderView>) {
        for view in &mut views {
            view.viewport = view.viewport.sanitized();
        }
        self.multi_view.views = views;
        self.multi_view.stats.clear();
    }

    /// 清空显式视图列表，回到单视图默认路径。
    pub fn clear_views(&mut self) {
        self.multi_view.views.clear();
        self.multi_view.stats.clear();
    }

    /// 最近一次多视图渲染的逐视图统计（单视图默认路径为空）。
    pub fn view_stats(&self) -> &[RenderStats] {
        &self.multi_view.stats
    }

    /// 本帧生效的视图列表：显式列表为空时按 `scene.camera` + `view_channels` + 全屏构造。
    pub fn effective_views(&self, scene: &r3e_core::Scene) -> Vec<crate::view::RenderView> {
        if self.multi_view.views.is_empty() {
            vec![crate::view::RenderView::new(
                scene.camera,
                self.view_channels,
            )]
        } else {
            self.multi_view.views.clone()
        }
    }

    /// 当前渲染视图的生效宽高比（逐视图渲染期间取视口比例）。
    pub(crate) fn active_aspect(&self) -> f32 {
        self.multi_view.aspect.unwrap_or_else(|| self.aspect())
    }

    /// 当前渲染视图的生效相机（逐视图渲染期间为视图相机，否则 `scene.camera`）。
    pub(crate) fn active_camera(&self, scene: &r3e_core::Scene) -> r3e_core::Camera {
        let mut camera = self.multi_view.camera.unwrap_or(scene.camera);
        camera.aspect = self.active_aspect();
        camera
    }

    pub fn set_particle_sprites(&mut self, sprites: Vec<crate::particle::ParticleSprite>) {
        self.particle_sprites = sprites;
    }

    /// Phase 3：写入本帧网格水体求解场快照（水面 pass 据此上传高度 / 流速纹理）。
    pub fn set_fluid_fields(&mut self, fields: Vec<r3e_core::FluidField>) {
        self.fluid_fields = fields;
    }

    /// Phase 5：写入本帧流体粒子 ↔ 烟雾耦合场（`None` = 无耦合，零绑定开销）。
    pub fn set_fluid_coupling(&mut self, coupling: Option<r3e_core::FluidCouplingField>) {
        self.fluid_smoke.set_pending_coupling(coupling);
    }

    pub fn set_particle_additive_sprites(&mut self, sprites: Vec<crate::particle::ParticleSprite>) {
        self.particle_additive_sprites = sprites;
    }

    /// 设置带贴图的 CPU sprite 分组（按贴图路径分组）。空切片关闭该通道。
    pub fn set_textured_particle_sprites(
        &mut self,
        groups: Vec<crate::particle::TexturedSpriteGroup>,
    ) {
        self.textured_particle_sprites = groups;
    }

    /// 方案 C：设置连续 ribbon 拖尾的顶点与索引（为空则本帧不绘制）。
    pub fn set_trail_ribbons(
        &mut self,
        vertices: Vec<crate::trail_ribbon::RibbonVertex>,
        indices: Vec<u32>,
    ) {
        self.trail_ribbon_vertices = vertices;
        self.trail_ribbon_indices = indices;
    }

    pub fn set_gpu_particle_frames(
        &mut self,
        frames: Vec<crate::gpu_particle::GpuParticleFrame>,
    ) -> Vec<(u64, String)> {
        if self.gpu_particle_pass.is_none() && !frames.is_empty() {
            match crate::gpu_particle::GpuParticlePass::new(&self.device, &self.queue) {
                Ok(mut pass) => {
                    if let Some(provider) = &self.particle_texture_provider {
                        pass.set_texture_provider(std::sync::Arc::clone(provider));
                    }
                    self.gpu_particle_pass = Some(pass);
                }
                Err(error) => {
                    return frames
                        .iter()
                        .map(|frame| (frame.id, error.clone()))
                        .collect()
                }
            }
        }
        self.gpu_particle_pass
            .as_mut()
            .map_or_else(Vec::new, |pass| pass.set_frames(&self.device, frames))
    }

    pub fn take_gpu_particle_errors(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.gpu_particle_errors)
    }
    /// HDR 后处理链（扩展十三）：离屏目标尺寸、泛光层级、最近一帧生效的设置。
    pub fn postfx(&self) -> &PostFxPass {
        &self.postfx
    }

    /// 屏幕空间遮蔽通道（扩展十七）：遮蔽图尺寸、本帧统计、最近一帧生效的设置。
    pub fn ssao(&self) -> &SsaoPass {
        &self.ssao
    }

    /// B7a L4 体积雾场：半分辨率尺寸、本帧统计、最近一帧生效的设置。
    pub fn volfog(&self) -> &VolFogPass {
        &self.volfog
    }

    /// B8 屏幕空间 God Rays：半分辨率遮挡图尺寸、本帧统计、生效设置。
    pub fn god_rays(&self) -> &crate::god_rays::GodRaysPass {
        &self.god_rays
    }

    pub fn edge_pass(&self) -> &crate::edge_pass::EdgePass {
        &self.edge_pass
    }

    /// B7f froxel 注入：每轴格数、本帧扫描的粒子槽位数。
    pub fn froxel(&self) -> &crate::froxel::FroxelPass {
        &self.froxel
    }

    /// B13 NS 流体烟雾：每轴格数、本帧 dispatch 数、当前密度区偏移。
    pub fn fluid_smoke(&self) -> &crate::fluid_smoke::FluidSmokePass {
        &self.fluid_smoke
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn present_mode_name(&self) -> String {
        format!("{:?}", self.config.present_mode)
    }

    /// 扩展四十四：设备能力摘要（纯数据）。**上层唯一允许看到的设备身份**。
    ///
    /// 这里刻意不返回 `wgpu::AdapterInfo`/`Features`/`Backends`：一旦返回，
    /// 「引擎不绑定单一图形 API」就只剩口号 —— 宿主会被迫认识 wgpu 的类型，
    /// 而下一个后端得伪造一个假 `AdapterInfo` 才能满足签名。
    pub fn gfx_info(&self) -> &crate::gfx::GfxInfo {
        &self.gfx_info
    }

    /// 扩展四十四：当前使用的图形 API。今天是 [`crate::gfx::GfxApi::Wgpu`]；
    /// 将来接入新后端时这里会如实返回新的身份，宿主分支无需改签名。
    pub fn gfx_api(&self) -> crate::gfx::GfxApi {
        self.gfx_info.api
    }

    /// 一行能力摘要，供启动日志与真机验收抓取。
    ///
    /// 形如 `api=wgpu backend=dx12 device=NVIDIA GeForce RTX 5060 Laptop GPU (discrete)
    /// 特性 timestamp-query|polygon-mode-line / 缺 timestamp-in-encoders 要求 dx12`。
    /// **缺特性不视为失败**：这些是可选能力，引擎在空特性集下也应有像素一致的结果。
    pub fn caps_line(&self) -> String {
        self.gfx_info.caps_line()
    }

    pub fn aspect(&self) -> f32 {
        self.size.0 as f32 / self.size.1.max(1) as f32
    }

    /// 网格局部包围盒（几何空间），供宿主做屏幕射线拾取（扩展三十四）。
    ///
    /// 和视锥剔除共用 `MeshCache` 的那份缓存：剔除已经算过一次的盒子，
    /// 拾取不会重新扫顶点。`None` 表示提供者不带包围盒数据 —— 调用方应把这
    /// 个网格当作「不可拾取」，而不是退回原点或空盒（否则会点中不存在的体积）。
    pub fn mesh_aabb(&mut self, key: MeshRef) -> Option<Aabb> {
        self.mesh_cache.bounds(key)
    }

    /// 环境探针的累计球谐投影次数。连续帧之间不该增长（缓存命中），
    /// 供集成测试与遥测确认「没有每帧重算」。
    pub fn environment_builds(&self) -> u64 {
        self.env_builds
    }

    /// 当前生效的环境探针 `Some` = 用 IBL，`None` = 用 `light.ambient` 常数项。
    pub fn environment(&self) -> Option<EnvironmentSettings> {
        self.env_cache
    }

    pub fn stats(&self) -> RenderStats {
        self.stats
    }

    /// 文本通道（只读）：查统计、查字体来源。
    pub fn text(&self) -> &TextPass {
        &self.text
    }

    /// 文本通道（可变）：开关、换字体。
    pub fn text_mut(&mut self) -> &mut TextPass {
        &mut self.text
    }

    pub fn text_stats(&self) -> TextStats {
        self.text.stats()
    }

    /// 独立开关 2D 文本通道；关掉后主通道 / 阴影通道行为完全不变。
    pub fn set_text_enabled(&mut self, enabled: bool) {
        self.text.set_enabled(enabled);
    }

    /// 用指定字体文件（可多个）替换文本字体集，CJK 字体走这里。
    pub fn load_text_fonts(&mut self, paths: &[std::path::PathBuf]) -> Result<(), String> {
        self.text.load_fonts(paths)
    }

    /// UI 通道（只读）：查统计、查已失败的图片。
    pub fn ui(&self) -> &UiPass {
        &self.ui
    }

    /// UI 通道（可变）：开关、注入图片提供者、清图片缓存。
    pub fn ui_mut(&mut self) -> &mut UiPass {
        &mut self.ui
    }

    pub fn ui_stats(&self) -> UiStats {
        self.ui.stats()
    }

    /// 独立开关 2D UI 通道；关掉后主通道 / 阴影 / 文本行为完全不变。
    pub fn set_ui_enabled(&mut self, enabled: bool) {
        self.ui.set_enabled(enabled);
    }

    /// 注入 UI 图片解码器（应用层复用 asset 的 image 依赖实现）。
    pub fn set_ui_image_provider(&mut self, provider: std::sync::Arc<dyn UiImageProvider>) {
        self.ui.set_image_provider(std::sync::Arc::clone(&provider));
        if let Some(pass) = &mut self.gpu_particle_pass {
            pass.set_texture_provider(std::sync::Arc::clone(&provider));
        }
        self.particle_texture_provider = Some(provider);
    }

    /// 注入资产库（由应用层加载 FBX 后调用）。渲染层本身不认识文件 IO。
    pub fn set_asset_library(&mut self, library: Arc<dyn MeshProvider>) {
        self.mesh_cache.set_library(library);
        // 资产库换了，材质 / 贴图句柄可能失效，整批丢弃重来。
        self.material_cache.materials.clear();
        self.material_cache.textures.clear();
    }

    /// 临时释放资产库占用（供上层原地修改条目后再 [`Self::refresh_asset_library`]）。
    pub fn release_asset_library(&mut self) {
        self.mesh_cache.detach_library();
        self.material_cache.materials.clear();
        self.material_cache.textures.clear();
    }

    /// 重新挂回资产库提供者：保留已上传网格，丢弃材质 / 贴图缓存以便下一帧按新数据重建。
    pub fn refresh_asset_library(&mut self, library: Arc<dyn MeshProvider>) {
        self.mesh_cache.switch_library(library);
        self.material_cache.materials.clear();
        self.material_cache.textures.clear();
    }

    /// 原地刷新已上传资产网格的顶点位置（顶点数不变；程序化顶点位移实时预览用）。
    ///
    /// 只重写该网格的 vertex_buffer：不重建索引 / 材质 / 形变表，也不影响其它网格缓存。
    /// 网格尚未上传时返回 `false`（调用方下一帧重试即可）。
    pub fn update_asset_mesh_positions(
        &self,
        asset: r3e_core::AssetId,
        mesh: u32,
        positions: &[[f32; 3]],
    ) -> bool {
        let key = r3e_core::MeshRef::Asset { asset, mesh };
        let Some(data) = self.mesh_cache.provider.mesh_data(key) else {
            return false;
        };
        if data.vertices.len() != positions.len() {
            return false;
        }
        let Some(gpu) = self.mesh_cache.meshes.get(&key) else {
            return false;
        };
        let mut vertices = data.vertices;
        for (vertex, position) in vertices.iter_mut().zip(positions) {
            vertex.position = *position;
        }
        self.queue
            .write_buffer(&gpu.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        true
    }

    pub fn mesh_cache(&self) -> &MeshCache {
        &self.mesh_cache
    }

    /// C-4：相机 uniform 写两份 —— 主通道一份（`scatter_lut.x = 0`），散射 LUT
    /// pre-pass 一份（`scatter_lut.x = 1`，见 `shader_variants_inject::scatter` 的
    /// 第 ⑨ 步与 `frame.rs` 的 LUT pre-pass）。判据与 LUT pre-pass 完全一致：
    /// 没有散射体积材质时那份 pass 不会提交，缓冲也不必写。
    pub(crate) fn write_camera_uniforms(
        &self,
        uniform: &mut CameraUniform,
        scene: &r3e_core::Scene,
    ) {
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
        let has_scatter = self.mesh_cache.has_asset_scatter_volume()
            || scene
                .materials
                .iter()
                .any(|m| m.extras.scatter_strength > 0.0 && m.extras.thickness > 0.0);
        if has_scatter {
            uniform.scatter_lut[0] = 1.0;
            self.queue
                .write_buffer(&self.camera_lut_buffer, 0, bytemuck::bytes_of(uniform));
        }
    }
}

/// C-4：相机三件套 —— 主通道 bind group、散射 LUT pre-pass 的 buffer 与 bind
/// group（同一 layout，只差 `scatter_lut.x`，见 `write_camera_uniforms`）。
/// `init_new` 一次性建好放进 `Renderer`。
pub(crate) fn camera_bindings(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    main: &wgpu::Buffer,
) -> (wgpu::BindGroup, wgpu::Buffer, wgpu::BindGroup) {
    let make = |buffer: &wgpu::Buffer, label: &str| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    };
    let lut = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r3e-camera-lut-ubo"),
        size: std::mem::size_of::<CameraUniform>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let main_group = make(main, "r3e-camera-bg");
    let lut_group = make(&lut, "r3e-camera-lut-bg");
    (main_group, lut, lut_group)
}
