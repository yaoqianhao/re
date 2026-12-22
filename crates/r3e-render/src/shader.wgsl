// 基础前向渲染：单方向光 + 环境光，直接光照用 Cook-Torrance BRDF
// （GGX 法线分布 / Smith-Schlick-GGX 遮蔽 / Schlick 菲涅尔），
// 漫反射为能量守恒形式；另有自发光项。每个物件通过实例顶点缓冲传入模型矩阵与颜色。

struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    ambient: vec4<f32>,
    // 环境探针（扩展十二）：三色天空 + 太阳项，逐字段对应 r3e_core::env::EnvironmentSettings
    env_zenith: vec4<f32>,   // rgb = 天顶色，a = IBL 总强度
    env_horizon: vec4<f32>,  // rgb = 地平线色，a = 是否启用 IBL（0/1）
    env_ground: vec4<f32>,   // rgb = 地面色
    env_sun: vec4<f32>,      // rgb = 太阳色 × 太阳强度
    env_sun_dir: vec4<f32>,  // xyz = 指向太阳的单位向量
    // 9 项球谐辐亮度系数（rgb），CPU 侧由 env::Sh9::project 投影后上传。
    // 扩展二十三：配了 HDR 探针时这里换成探针自身投影出的辐照度（仍是 9 项），
    // 因此漫反射分支一字未改 —— 未配探针时系数与扩展十二完全一致。
    env_sh: array<vec4<f32>, 9>,
    // 扩展二十三：HDR 立方体反射探针。
    //   x = 是否启用（0/1），y = 镜面 mip 层数，z = 探针强度，w = 面边长（诊断用）
    // x 为 0 时着色器一次都不采样 `t_env_cube`，镜面 IBL 走 `env_radiance`。
    env_probe: vec4<f32>,
    // L3 场景雾（与 renderer/uniforms.rs::CameraUniform 末尾逐字段一致）
    // xyz = 散射色，w = 模式编号（0 off / 1 linear / 2 exp / 3 exp2 / 4 height）
    fog_color: vec4<f32>,
    // x = near, y = far, z = density, w = height_falloff
    fog_params: vec4<f32>,
    // xyz = 吸收色（远处偏色），w = height（雾顶世界 Y）
    fog_extinction: vec4<f32>,
    // B6 L3 雾体积：x = 有效体积数，每种体积 3 个 vec4
    //   center.xyz+shape / extents.xyz+feather / color.rgb+density
    fog_volume_count: vec4<f32>,
    fog_volumes: array<vec4<f32>, 12>,
    // 动态消融：x = scene.time（秒）；material.edge.w>0 时阈值按 time×speed 自动推进。
    frame_time: vec4<f32>,
    // G4-P1：区域反射探针。x = 局部探针数（0 时走旧单探针路径），
    // y = 保留，z = 保留，w = 保留。
    probe_meta: vec4<f32>,
    // 每个局部探针 2 个 vec4：position.xyz + radius / intensity + lodBias + 保留 + 保留。
    probes: array<vec4<f32>, 16>,
    // G4-P3：平面反射。x = 有效反射数（0 = 旧路径），其余保留。
    planar_meta: vec4<f32>,
    // 每个反射：normal.xyz + distance（世界空间 n·p = distance）。
    planar_params: array<vec4<f32>, 4>,
    // 每个反射：intensity + size + 材质掩码 + 保留。
    planar_extra: array<vec4<f32>, 4>,
    // 每个反射相机的 view_proj（把 world_pos 投到 RTT 屏幕 uv）。
    planar_view_proj: array<mat4x4<f32>, 4>,
    // G4-P4：x = 漏光钳制, y = 掠射增强, z = 时序稳定, w 保留。
    reflection_enhance: vec4<f32>,
    // PBR-1：x = 多散射, y = Burley 漫反射, z = BRDF LUT, w = 漫反射钳制。
    pbr_improve: vec4<f32>,
    // 透射优化：view_proj 的逆矩阵（屏幕深度 → 世界坐标）。
    inv_view_proj: mat4x4<f32>,
    // 自发光/透射合成增强（asset3d 风格）：x = 自发光渗进基色的系数，
    // y = 自发光增益，z/w 保留。缺省全 0 → 旧行为。
    emissive_composite: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u_camera: Camera;

// P2：每材质一组 —— base color 染色 + PBR 标量 + 可选贴图 + alpha 裁剪。
// 布局必须与 `r3e-render::pbr::MaterialUniform` 逐字段一致（368 字节）。
struct Material {
    base_color: vec4<f32>,
    // x = metallic，y = roughness，z = 是否有 base color 贴图，
    // w = normal A 视差强度（0 = 关闭；>0 时取法线图 A 通道作高度偏移全部贴图采样）
    params: vec4<f32>,
    // rgb = 自发光（线性 HDR，只加不减、不参与光照），a = emissive A 遮罩开关（0/1）
    emissive: vec4<f32>,
    // 扩展二十一：x/y/z = 法线 / 粗糙度 / AO 贴图是否挂载（0/1），
    // 扩展 S4-A：w = 自发光贴图是否挂载。
    // x/y/z 全 0 时着色器完全不采样这三张图，材质行为与扩展十一的纯标量一致。
    params2: vec4<f32>,
    // 扩展 S4-A：xy = 贴图平铺倍率（已夹到 [MIN, MAX]）。
    // 缺省 (1, 1) 表示不平铺，此时所有采样路径与扩展二十一逐像素相同。
    // G1：w = roughness 贴图是否为 glTF 合并图（1 时金属度取贴图 B 通道）。
    // AO 合并：z = AO 是否与粗糙度共用该合并图（1 时 AO 取同一张图的 R 通道）。
    uv_scale: vec4<f32>,
    // alphaTest：x = 裁剪阈值（0 = 关闭，旧行为）；y/z = RIM 强度/幂次（P9）；w 保留。
    // 关闭时底色贴图的 A 完全不参与，输出 alpha 仍只来自顶点色 × 染色因子。
    alpha: vec4<f32>,
    // 换边（P10）：x = 模式（0 关闭 / 1 溶解 / 2 消融 / 3 卡通硬边），
    // y = 阈值，z = 软度 / 灼烧带宽 / 卡通档数，w 保留。
    edge: vec4<f32>,
    // MDEX 动态通道（D1）：12 个 (base, amp, speed, phase)。
    channels: array<vec4<f32>, 12>,
    // D5 一次性触发时刻：3 个 vec4 装 12 个 f32；-3.4e38 (f32::MIN) = 未触发。
    triggers: array<vec4<f32>, 3>,
    // G2 uv 变换：xy = offset，z = rotation（弧度），w 保留。缺省 (0,0,0) 恒等。
    uv_transform: vec4<f32>,
    // PBR-5~8：x=clearcoat, y=clearcoatRough, z=anisotropy, w=transmission。
    pbr_extras: vec4<f32>,
    // PBR-5~8：x=ior, y/z/w=sheenColor.rgb（KHR_materials_sheen，颜色即强度）。
    pbr_extras2: vec4<f32>,
    // B 级：x=thickness, y/z/w=attenuationColor；下一 vec4 x=attenuationDistance, y=dispersion, z=emissiveStrength, w=anisoRotation。
    pbr_extras3: vec4<f32>,
    pbr_extras4: vec4<f32>,
    // KHR_materials_specular：x=factor, y/z/w=colorFactor。
    pbr_extras5: vec4<f32>,
    // KHR_materials_iridescence：x=factor, y=ior, z=thickness(nm)。
    // w（保留位）：KHR_materials_unlit 开关（0 = 正常走光照，1 = 直接输出 albedo）。
    pbr_extras6: vec4<f32>,
    // KHR_materials_iridescence 薄膜厚度下界：x = iridescenceThicknessMinimum(nm)。
    // 有厚度贴图时厚度 = mix(x, pbr_extras6.z, tex.g)；无贴图时直接用 pbr_extras6.z。
    pbr_extras7: vec4<f32>,
    // 扩展贴图挂载标志：xyzw = transmission / thickness / anisotropy / clearcoat（0/1）。
    ext_map_flags: vec4<f32>,
    // 扩展贴图挂载标志（第二组）：xyzw = specular / specularColor / sheenColor / sheenRoughness。
    ext_map_flags2: vec4<f32>,
    // 扩展贴图挂载标志（第三组）：xyzw = iridescence / iridescenceThickness /
    // clearcoatRoughness / clearcoatNormal。
    ext_map_flags3: vec4<f32>,
    // KHR_materials_diffuse_transmission：x = 强度因子（0..1，0 = 关闭），
    // yzw = 线性颜色因子（缺省白）。
    //
    // 「正面漫反射换到背面辐照」的全部参数就这一组：
    //   IBL     diffuse = mix(irr(n)·albedo, irr(-n)·color, factor)
    //   直接光  l_diffuse ×= (1 - factor)，背面补 BtDF(factor·color)
    diffuse_transmission: vec4<f32>,
    // 扩展贴图挂载标志（第四组）：x = diffuseTransmission，y = diffuseTransmissionColor，
    // z = retroreflection，w 保留（0/1）。
    ext_map_flags4: vec4<f32>,
    // KHR_materials_scatter：rgb = multiscatterColorFactor（线性，缺省白），w = sheenRoughness。
    // 强度因子与各向异性不单独开一组 —— 它们借 `pbr_extras7.z` / `.w`
    // 这两个一直空着的尾位（见 `PbrExtras::pack`）。
    scatter_color: vec4<f32>,
    // 扩展贴图挂载标志（第五组）：x = scatterStrength，y = multiscatterColor，
    // zw 保留（0/1）。
    ext_map_flags5: vec4<f32>,
    // glTF 标量包装器属性：x = normalTexture.scale（缺省 1），
    // y = occlusionTexture.strength（缺省 1，0 = 完全不遮蔽），zw 保留。
    // 两项缺省 1.0 时乘法 / 混合在 IEEE 上精确恒等（旧资产逐像素不变）。
    surface_scale: vec4<f32>,
    // KHR_materials_volume 的 modelScale：节点世界矩阵三条轴的缩放模长。
    // 参考 punctual.glsl::getVolumeTransmissionRay 的
    //   modelScale = vec3(length(M[0].xyz), length(M[1].xyz), length(M[2].xyz))
    //   transmissionRay = normalize(refract(-v, n, 1/ior)) * thickness * modelScale
    // 顶点已把 M 烘进 world_position，所以这一项由材质键从资产元数据带进来。
    // 恒等 [1,1,1] 时下面所有射线长度都退回原标量 thickness（逐像素零迁移）。
    model_scale: vec4<f32>,
    // KHR_texture_transform：逐贴图槽位 UV 仿射变换，每槽位 2 个 vec4：
    //   [2s]   = (offset.x, offset.y, rotation, 挂载标志)
    //   [2s+1] = (scale.x,  scale.y,  0,        0)
    // 槽位下标见下方 UV_SLOT_* 常量，必须与 r3e_core::uv_transform 一致。
    // 挂载标志 < 0.5 时 slot_uv 直通返回原 uv（旧资产采样坐标逐位不变）。
    tex_uv: array<vec4<f32>, 44>,
};

@group(1) @binding(0)
var<uniform> u_material: Material;

@group(1) @binding(1)
var t_base_color: texture_2d<f32>;

@group(1) @binding(2)
var s_base_color: sampler;

// 扩展二十一：三张 PBR 数据贴图。它们都是**线性**纹理（`Rgba8Unorm`，
// 不是 sRGB）—— 法线、粗糙度、AO 存的是几何/材质数据而不是颜色，
// 按 sRGB 解码会把 0.5 的中性法线拉成 0.21，法线方向整体偏折。
// 三张图共用 binding(2) 的采样器：过滤方式相同，没必要重复绑定。
@group(1) @binding(3)
var t_normal_map: texture_2d<f32>;

@group(1) @binding(4)
var t_roughness_map: texture_2d<f32>;

@group(1) @binding(5)
var t_occlusion_map: texture_2d<f32>;

// 扩展二十三：HDR 反射探针 —— 预滤波 mip 链立方体贴图（`Rgba16Float`，线性 HDR）。
// 第 0 层是清晰原图，第 n 层对应粗糙度 n/(层数-1)；没有探针时绑的是 1×1 全黑兜底图，
// 配合 `u_camera.env_probe.x = 0` 保证着色器不会走到采样分支。
@group(1) @binding(6)
var t_env_cube: texture_cube<f32>;

// 扩展 S4-A：自发光贴图（sRGB 颜色图，与上面三张数据图的色彩空间不同）。
// 未挂时绑 1×1 白图，`params2.w = 0` 保证不采样。
@group(1) @binding(7)
var t_emissive_map: texture_2d<f32>;

// 扩展 S4-A：平铺专用 Repeat 采样器。binding(2) 的采样器是 ClampToEdge
// （存量画面靠它保证 uv 越界不出接缝），平铺时必须走 Repeat 才有正确语义。
@group(1) @binding(8)
var s_uv: sampler;

// G4-P1：局部反射探针立方体数组。layer 0 保留给全局探针，
// layer 1..N 对应 u_camera.probes[0..N]；只有 probe_meta.x > 0 时采样。
@group(1) @binding(9)
var t_env_cube_array: texture_cube_array<f32>;

// G4-P3：平面反射 RTT —— **一张 4 层 `texture_2d_array`**，层下标 = 反射下标。
// 曾经是 10-13 四个独立 binding，但那要占 4 个常驻 sampled texture 名额
// （实测所有场景只用到 1–2 张）。合成数组后只占 1 个，采样也从 4 路 switch
// 收成一次 `textureSampleLevel(..., layer)`。未启用时绑 1×1 白数组兜底，
// planar_meta.x = 0 保证一次都不采样。
@group(1) @binding(10)
var t_planar: texture_2d_array<f32>;

// IBL 两张查找表（对齐 Khronos glTF-Sample-Renderer 的预计算产物）。
//
// 11 = 四通道 LUT：参考在 `ibl_filtering.frag::LUT()` 里做 512 样本数值积分，
//      1024² 的 `Rgba16Float` 纹理，**u 轴 = NdotV、v 轴 = roughness**（注意不是反过来）。
//      `.rg` = GGX split-sum 的 (A, B)，配合 `getIBLGGXFresnel` 的 `f_ab`；
//      `.b`  = Charlie BRDF LUT（`sampleCharlieLut()` 的 `.b`，sheen IBL 用）；
//      `.a`  = `lut_sheen_E.png`（albedoSheenScalingLUT，v 轴是 **sheen** 粗糙度）。
//      三张 LUT 打包成一张，避免多占常驻 sampled texture 名额；
//      r3e 之前用 Karis 移动近似 / UE4 拟合，掠射角差几个百分点。
// 12 = Lambertian 漫反射立方体：参考 `cubeMapToLambertian()` 对源立方体做 2048 样本
//      余弦卷积，采样即得辐亮度（已含 1/π，不再二次相乘）。
//      之前 r3e 用 SH9 解析辐照度，二阶截断在高频环境下会过冲。
//
// 两者都**常驻**但恒有兜底：没有探针时绑中性图，`env_probe.x = 0` 保证一次都不采样。
@group(1) @binding(11)
var t_brdf_lut: texture_2d<f32>;

@group(1) @binding(12)
var t_lambertian_env: texture_cube<f32>;

// 环境 / IBL 专用采样器（binding 13，原 planar 合并后的空位）。
//
// 为什么不能复用 binding 2（s_base_color）：材质采样器的过滤类由 glTF
// `samplers[]` 推出（`material_wrap.rs::SamplerClass`），minFilter 不带 mipmap 时
// `lod_max_clamp` 被钉成 0（对**材质贴图**是正确语义）。但 env cube / cube array /
// LUT / planar 都是预滤波 mip 链，采样靠 `textureSampleLevel(..., lod)` 取层；
// 采样器上的 `lod_max_clamp = 0` 会把它整个压回第 0 层（最清晰层）——
// 粗糙度 0.65 的反射仍采清晰环境 → 高频噪点（SpecularSilkPouf 实测）。
// 参考渲染器里环境用的是独立 sampler（SpecularCubeMapSampler: LINEAR +
// LINEAR_MIPMAP_LINEAR + ClampToEdge，`resource_loader.js`），与材质 sampler 无关。
// 故这里固定为 ClampToEdge + Linear + LinearMipmapLinear + lod_max_clamp=f32::MAX。
@group(1) @binding(13)
var s_env: sampler;

// 扩展贴图：transmissionTexture（最高频 KHR 扩展贴图）。
// 未挂时绑 1×1 白图，ext_map_flags.x = 0 保证不采样。
@group(1) @binding(14)
var t_ext_transmission: texture_2d<f32>;

// KHR_materials_sheen 的 IBL 环境（参考 `u_CharlieEnvSampler` / `sheenTextureID`）。
// 与 `t_env_cube`（GGX 预滤波）分开：Charlie 分布用 64 样本 D_Charlie 重要性采样，
// 层数 = 5（`u_MipCount`），`lod = sheenRoughness * 4`。
// 常驻但恒有兜底：无探针时是 1×1 全黑立方体，`env_probe.x = 0` 保证不采样。
@group(1) @binding(39)
var t_sheen_env: texture_cube<f32>;

// P4：关节矩阵表。所有蒙皮实例共用一块 storage buffer，实例用 `joint_base`
// 指出自己那段起点；非蒙皮实例权重全 0，不会读到这些槽位。
@group(2) @binding(0)
var<storage, read> u_joints: array<mat4x4<f32>>;

// 扩展三十六：morph target（表情 / 口型）增量表。所有带形状的网格共用一块
// storage buffer，每形状内按顶点紧密排列，每顶点 9 个 f32（扩展三十七加了切线通道）：
//
//   [0..3) = 位置增量 xyz    [3..6) = 法线增量 xyz    [6..9) = 切线增量 xyz
//
// 实例的 `instance_meta`（location 10）给出 `y = 起点（浮点下标）`、`z = 每形状浮点数`
// （= 顶点数 × 9）、`w = 可用形状数`；顶点下标由 `@builtin(vertex_index)` 提供，
// 所以没有形状的实例（instance_meta.w = 0）一次循环都不进。
@group(2) @binding(1)
var<storage, read> morph_table: array<f32>;

// P5: per-instance 32 slot weights (flat f32) and 8 slot-index words.
@group(2) @binding(2)
var<storage, read> morph_weights: array<f32>;
@group(2) @binding(3)
var<storage, read> morph_slots: array<u32>;

/// 形变结果：位置 / 法线 / 切线三组增量（法线在乘完模型伴随矩阵后统一 normalize）。
struct MorphDelta {
    position: vec3<f32>,
    normal: vec3<f32>,
    // 扩展三十七：切线增量。形状没给切线通道时这里是 0；
    // 切线的手性 w 不受形变影响（形变不改变 UV 镜像关系）。
    tangent: vec3<f32>,
};

/// 每顶点在形变表里占用的 f32 个数 —— 必须与 `r3e_core::morph::MORPH_VERTEX_FLOATS` 一致。
/// 布局：+0..3 = Δ位置，+3..6 = Δ法线，+6..9 = Δ切线（三个通道恒占槽位，缺的补 0）。
const MORPH_VERTEX_FLOATS: u32 = 9u;

// KHR_texture_transform 的槽位下标 —— 必须与 `r3e_core::uv_transform` 的
// `UV_SLOT_*` 逐一对应（那边有单元测试锁序号）。
const UV_SLOT_BASE_COLOR: u32 = 0u;
const UV_SLOT_NORMAL: u32 = 1u;
const UV_SLOT_METALLIC_ROUGHNESS: u32 = 2u;
const UV_SLOT_OCCLUSION: u32 = 3u;
const UV_SLOT_EMISSIVE: u32 = 4u;
const UV_SLOT_TRANSMISSION: u32 = 5u;
const UV_SLOT_THICKNESS: u32 = 6u;
const UV_SLOT_CLEARCOAT: u32 = 7u;
const UV_SLOT_SPECULAR: u32 = 8u;
const UV_SLOT_SPECULAR_COLOR: u32 = 9u;
const UV_SLOT_SHEEN_COLOR: u32 = 10u;
const UV_SLOT_SHEEN_ROUGHNESS: u32 = 11u;
const UV_SLOT_IRIDESCENCE: u32 = 12u;
const UV_SLOT_IRIDESCENCE_THICKNESS: u32 = 13u;
const UV_SLOT_ANISOTROPY: u32 = 14u;
const UV_SLOT_CLEARCOAT_ROUGHNESS: u32 = 15u;
const UV_SLOT_CLEARCOAT_NORMAL: u32 = 16u;
const UV_SLOT_DIFFUSE_TRANSMISSION: u32 = 17u;
const UV_SLOT_DIFFUSE_TRANSMISSION_COLOR: u32 = 18u;
// B2：回反射强度图槽位。
const UV_SLOT_RETROREFLECTION: u32 = 19u;
// B4：`KHR_materials_scatter` 的两张图（A 通道强度 / RGB 颜色）。
const UV_SLOT_SCATTER_STRENGTH: u32 = 20u;
const UV_SLOT_MULTISCATTER_COLOR: u32 = 21u;

/// 单张贴图的 UV 仿射变换（glTF `KHR_texture_transform`）。
///
/// 语义按规范（§ 变换矩阵，行向量写法 `uv' = uv · M`）：
///
/// ```text
///           | sx·cos(r)   sx·sin(r)   0 |
/// M     =   | -sy·sin(r)  sy·cos(r)   0 |
///           | offset.x    offset.y    1 |
/// ```
///
/// 换成列向量即 `uv' = offset + R(-rotation) · (scale · uv)`：旋转绕
/// **UV 原点**（不是 0.5 中心）。注意那个负号 —— UV 的 v 轴朝下，规范里
/// 的「逆时针」是**图像视觉空间**的逆时针，落到 (u,v) 坐标就是 `-rotation`。
/// 官方 glTF-Sample-Viewer 的 `gltf/material.js::updateTextureTransforms`
/// 也是 `[c, -s; s, c]`（gl-matrix 列主序）→ 同一个负号。写成 `+rotation`
/// 会把 transform 后的图案整幅上下镜像（TextureTransformMultiTest 的
/// 勾会变成反斜杠）。
///
/// 这与材质级 `mdex_uv_transform` 的中心化旋转不同，两者不能互相替代：
/// 图集类资产靠原点旋转把子图转进 atlas 的另一块区域，中心化会让它偏出目标区。
///
/// 挂载标志为 0 时直接返回入参，因此全恒等的旧资产采样坐标逐位不变。
fn slot_uv(uv: vec2<f32>, slot: u32) -> vec2<f32> {
    let head = u_material.tex_uv[slot * 2u];
    if head.w < 0.5 {
        return uv;
    }
    let scaled = uv * u_material.tex_uv[slot * 2u + 1u].xy;
    let c = cos(head.z);
    let s = sin(head.z);
    return vec2<f32>(scaled.x * c + scaled.y * s, -scaled.x * s + scaled.y * c) + head.xy;
}

/// 单实例可同时生效的形状**槽**数 —— 必须与 `r3e_core::MORPH_SLOT_CAPACITY` 一致（12）。
///
/// 扩展四十二之后这个数不再是「网格形状数上限」：形状总数可以超过 32，
/// 槽只是「这个实例同时启用的形状」的容量上限。权重按 `vec4` 分组进顶点属性，
/// 所以槽容量恒等于组数 × 4 —— 加组的代价是每个实例多 16 字节权重 + 序号字。
/// `tests/morph_shader_parity.rs` 会把这里与 Rust 常量逐字比对，改一处漏另一处会直接红。
///
/// 12 个槽 = 3 个字，装进**一个** `vec4<u32>` 属性（`@location(15)`）。之所以不在
/// 属性上摊成 3 个 `u32`：webgpu 的顶点属性 location 只有 0..=15 共 16 个，
/// 顶点侧已占 6 个、实例侧 model / 色 / 元数据 / 三组权重占 9 个，只剩 1 格。
/// 打成一个 `vec4` 既省 location，又允许槽容量靠 `MORPH_SLOT_CAPACITY` 单独涨到 16。
const MORPH_SLOTS: u32 = 32u;

/// 累加单个形状的增量。`at` = 该形状在本顶点上的浮点起点，`w` = 权重。
///
/// 抽成函数是因为扩展三十九之后要累加 8 个形状 —— 每形状三行内联会写成 24 行，
/// 且「哪个分量配哪个形状」的对应关系会散进缩进里看不见。
fn morph_accumulate(delta: ptr<function, MorphDelta>, at: u32, w: f32) {
    (*delta).position += w * vec3<f32>(morph_table[at], morph_table[at + 1u], morph_table[at + 2u]);
    (*delta).normal += w * vec3<f32>(morph_table[at + 3u], morph_table[at + 4u], morph_table[at + 5u]);
    (*delta).tangent += w * vec3<f32>(morph_table[at + 6u], morph_table[at + 7u], morph_table[at + 8u]);
}

/// 扩展四十二：从序号字里取第 `lane` 个槽的形状序号（`u8` 小端打包）。
///
/// 这是整次结构改造的关键一步：形状序号**是数据**，不再是「第几位亮着」。
/// 位图方案下换哪个形状由静态展开的 12 段代码决定（`head + stride * 11u` 这种），
/// 因此形状数被 32 位宽钉死；这里序号来自实例缓冲，`stride * shape` 是运行时算的，
/// 形状总数涨到多少都不需要改着色器。
fn morph_slot_shape(word: u32, lane: u32) -> u32 {
    return (word >> (lane * 8u)) & 0xFFu;
}

/// 累加第 `lane` 槽：序号取自 `word`，权重为 `w`。权重 0 直接跳过。
///
/// 槽数之外的字节渲染层填 0，但循环上界是 `morph_count`（槽数），所以这里
/// 只需挡住「权重为 0」——这也是「实例启用形状但没播放」的常态。
fn morph_slot_accumulate(
    delta: ptr<function, MorphDelta>,
    head: u32,
    stride: u32,
    word: u32,
    lane: u32,
    w: f32,
) {
    if w == 0.0 {
        return;
    }
    let shape = morph_slot_shape(word, lane);
    morph_accumulate(delta, head + stride * shape, w);
}

/// 按权重线性累加各槽的增量。与 `r3e_core::morph::MorphSet::apply` 逐式对应。
///
/// 权重按 `vec4` 分组传进来：`w0` = 槽 0..4、`w1` = 4..8、`w2` = 8..12；
/// 组数与 `MORPH_WEIGHT_GROUPS` 一一对应。分量逐个写而不是 `weights[i]` ——
/// WGSL 不允许用运行时值索引向量分量（`skin_matrix` 同一个理由），所以**权重**
/// 仍是静态展开，真正动态的是**形状序号**（`slots` 里按字节取）。
///
/// 扩展四十二：`imeta.w` 现在是**槽数**（这个实例真用到的形状个数），不再是
/// 网格形状总数。被掩码挡掉的形状不占槽，所以循环次数天然收紧；槽全空时渲染层
/// 写 `imeta.w = 0`，在下面的提前返回处就出去了，一次读取都不做。
///
/// `slots` 与权重**同组对齐**：第 `g` 个分量（`.x` / `.y` / `.z`）对应第 `g` 组权重的
/// 4 个槽。分量下标是静态写死的常量，不做运行时向量索引（WGSL 不允许）。
fn morph_offset(
    imeta: vec4<u32>,
    w0: vec4<f32>,
    w1: vec4<f32>,
    w2: vec4<f32>,
    slots: vec4<u32>,
    vi: u32,
) -> MorphDelta {
    var delta: MorphDelta;
    delta.position = vec3<f32>(0.0);
    delta.normal = vec3<f32>(0.0);
    delta.tangent = vec3<f32>(0.0);
    let count = min(imeta.w, MORPH_SLOTS);
    // imeta.z = 0 表示该实例没有可用形状数据（未登记 / 校验未过），直接跳过
    if count == 0u || imeta.z == 0u {
        return delta;
    }
    // 顶点在该形状内的浮点起点；形状之间相隔一个 imeta.z
    let head = imeta.y + vi * MORPH_VERTEX_FLOATS;
    let stride = imeta.z;
    // 第 1 组（槽 0..4）
    if count > 0u {
        morph_slot_accumulate(&delta, head, stride, slots.x, 0u, w0.x);
    }
    if count > 1u {
        morph_slot_accumulate(&delta, head, stride, slots.x, 1u, w0.y);
    }
    if count > 2u {
        morph_slot_accumulate(&delta, head, stride, slots.x, 2u, w0.z);
    }
    if count > 3u {
        morph_slot_accumulate(&delta, head, stride, slots.x, 3u, w0.w);
    }
    // 第 2 组（槽 4..8）
    if count > 4u {
        morph_slot_accumulate(&delta, head, stride, slots.y, 0u, w1.x);
    }
    if count > 5u {
        morph_slot_accumulate(&delta, head, stride, slots.y, 1u, w1.y);
    }
    if count > 6u {
        morph_slot_accumulate(&delta, head, stride, slots.y, 2u, w1.z);
    }
    if count > 7u {
        morph_slot_accumulate(&delta, head, stride, slots.y, 3u, w1.w);
    }
    // 第 3 组（槽 8..12）
    if count > 8u {
        morph_slot_accumulate(&delta, head, stride, slots.z, 0u, w2.x);
    }
    if count > 9u {
        morph_slot_accumulate(&delta, head, stride, slots.z, 1u, w2.y);
    }
    if count > 10u {
        morph_slot_accumulate(&delta, head, stride, slots.z, 2u, w2.z);
    }
    if count > 11u {
        morph_slot_accumulate(&delta, head, stride, slots.z, 3u, w2.w);
    }
    return delta;
}

// 阶段 D / 扩展十六：方向光阴影贴图（正交深度**数组**，每级一层）。
//   light_view_proj 按级下标存矩阵；split_ndc 存各级远端的相机裁剪空间 z
//   params: x = 1/size（纹素尺寸），y = 深度比较偏移，z = 是否启用（0/1），
//           w = 第 0 级的法线偏移量（世界单位，已按纹素与世界尺寸换算）
//   params2: x = 阴影强度，y = 本帧级数，z = 级间混合带宽（占该级跨度的比例）
// 长度 4 必须与 `r3e_core::MAX_CASCADES` 一致，`tests/shadow_wgsl.rs` 会解析比对。
struct Shadow {
    light_view_proj: array<mat4x4<f32>, 4>,
    split_ndc: vec4<f32>,
    params: vec4<f32>,
    params2: vec4<f32>,
};

@group(3) @binding(0)
var shadow_map: texture_depth_2d_array;

@group(3) @binding(1)
var shadow_sampler: sampler_comparison;

@group(3) @binding(2)
var<uniform> u_shadow: Shadow;

struct VsIn {
    // 扩展三十六：morph 增量表按顶点下标取，所以顶点着色器需要它
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // M1 起顶点带 UV（uv 原点左上，v 已由资产层做 v' = 1 - v 翻转），
    // 本阶段仅透传到片元着色器，尚未接入采样（贴图绑定在后续阶段）。
    @location(2) uv: vec2<f32>,
    // P4：每顶点 4 组关节槽位与权重（非蒙皮顶点权重为 0）
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    // 实例矩阵按列传入
    @location(5) m0: vec4<f32>,
    @location(6) m1: vec4<f32>,
    @location(7) m2: vec4<f32>,
    @location(8) m3: vec4<f32>,
    @location(9) color: vec4<f32>,
    // P4 + 扩展三十六：x = joint_base，y = morph_base，z = morph_stride，w = morph_count
    @location(10) instance_meta: vec4<u32>,
    // 扩展二十一：切线 xyz + 手性 w（bitangent = cross(N, T) * w）。
    // 用 location 11 而不是 5：5..=10 属于实例属性，两者共用同一命名空间。
    @location(11) tangent: vec4<f32>,
    // 扩展三十六 / 三十九：各形状权重，每组一个 `vec4`
    // （形状 g*4+i 取第 g 组的第 i 个分量；morph_count 之外的分量无意义）
    // 扩展四十一：第三组权重（形状 8..12）
    // 扩展四十二：逐实例形状序号，每字 4 个 u8（小端），与权重同组对齐；
    // 扩展四十二：形状序号列表，第 g 个分量装槽 g*4..g*4+4 的 u8 序号
    //（有效长度 = morph_count 个槽，0 = 整段无形变）。3 个字压进一个 vec4，
    //  因为 webgpu 的顶点 location 只有 16 个，摊成 3 格会把管线撑爆。
};

struct VsOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    // 世界空间切线（已去掉法线分量）+ 手性，供片元着色器构造 TBN
    @location(4) world_tangent: vec3<f32>,
    @location(5) tangent_handedness: f32,
    // object-id：全局实例序号，backface pass 用它匹配正反面。
    @location(6) @interpolate(flat) instance_id: u32,
};

// 线性混合蒙皮：顶点先在「关节空间」里被矩阵累加，再走实例矩阵。
//
// 顶点缓冲是资产导入时烘焙好的世界空间坐标，关节矩阵已经是
// `M_i = X⁻¹ · B_now_i · B_rest_i⁻¹`（X 为实例模型矩阵，见 core::skin）。
// 因此这里得到 `deformed = Σ w_i · M_i · p`，再乘 model 恰好回到世界空间；
// 静止姿态下 M_i = X⁻¹，world = p，与 P3 的静态画面完全一致。
fn skin_matrix(base: u32, joints: vec4<u32>, weights: vec4<f32>) -> mat4x4<f32> {
    var m = mat4x4<f32>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    if weights.x > 0.0 {
        m += u_joints[base + joints.x] * weights.x;
    }
    if weights.y > 0.0 {
        m += u_joints[base + joints.y] * weights.y;
    }
    if weights.z > 0.0 {
        m += u_joints[base + joints.z] * weights.z;
    }
    if weights.w > 0.0 {
        m += u_joints[base + joints.w] * weights.w;
    }
    return m;
}

fn morph_offset_p5(imeta: vec4<u32>, offset: u32, vi: u32) -> MorphDelta {
    var delta: MorphDelta;
    delta.position = vec3<f32>(0.0);
    delta.normal = vec3<f32>(0.0);
    delta.tangent = vec3<f32>(0.0);
    let count = min(imeta.w, MORPH_SLOTS);
    if count == 0u || imeta.z == 0u {
        return delta;
    }
    let head = imeta.y + vi * MORPH_VERTEX_FLOATS;
    let stride = imeta.z;
    let wbase = offset * MORPH_SLOTS;
    let sbase = offset * (MORPH_SLOTS / 4u);
    for (var slot = 0u; slot < count; slot = slot + 1u) {
        let w = morph_weights[wbase + slot];
        if w == 0.0 {
            continue;
        }
        let word = morph_slots[sbase + slot / 4u];
        let shape = (word >> ((slot % 4u) * 8u)) & 0xFFu;
        morph_accumulate(&delta, head + stride * shape, w);
    }
    return delta;
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);

    // 非蒙皮顶点权重全 0：直接跳过 storage 读取，保持内置网格路径零开销
    var local_position = in.position;
    var local_normal = in.normal;
    var local_tangent = in.tangent.xyz;

    // 扩展三十六：先做形变，再做蒙皮（顺序与 core 侧文档一致）。
    // 没有形状的实例 instance_meta.w = 0，整段被跳过 —— 顶点坐标与扩展三十五逐位相同，
    // 像素基线与零差异要求因此不需要额外容忍度。
    let joint_base = in.instance_meta.x & 0xFFFFu;
    let morph_off = in.instance_meta.x >> 16u;
    if in.instance_meta.w != 0u {
        let shape = morph_offset_p5(in.instance_meta, morph_off, in.vertex_index);
        local_position += shape.position;
        local_normal += shape.normal;
        // 扩展三十七：切线同样参与形变。形状没给切线通道时这里是 0，
        // 后面的正交化读到的仍是原切线，像素与扩展三十六逐位相同。
        local_tangent += shape.tangent;
    }

    if in.weights.x + in.weights.y + in.weights.z + in.weights.w > 0.0 {
        let skinned = skin_matrix(joint_base, in.joints, in.weights);
        local_position = (skinned * vec4<f32>(local_position, 1.0)).xyz;
        // 蒙皮矩阵含非均匀缩放时法线要逆转置；这里用伴随矩阵近似，与下方模型矩阵一致
        let skin_adjugate = mat3x3<f32>(
            cross(skinned[1].xyz, skinned[2].xyz),
            cross(skinned[2].xyz, skinned[0].xyz),
            cross(skinned[0].xyz, skinned[1].xyz),
        );
        local_normal = skin_adjugate * local_normal;
        // 用累积后的 local_tangent 而不是 in.tangent.xyz —— 否则形变给出的切线增量
        // 会在蒙皮这一步被悄悄丢掉（只有同时带形变与蒙皮的资产才会暴露）。
        local_tangent = skin_adjugate * local_tangent;
    }

    let world = model * vec4<f32>(local_position, 1.0);

    // 非均匀缩放下严格做法是用逆转置；此处用伴随矩阵近似，均匀缩放时精确。
    let normal_matrix = mat3x3<f32>(
        cross(model[1].xyz, model[2].xyz),
        cross(model[2].xyz, model[0].xyz),
        cross(model[0].xyz, model[1].xyz),
    );

    var out: VsOut;
    out.instance_id = in.instance_index;
    out.clip_position = u_camera.view_proj * world;
    out.world_position = world.xyz;
    // 退化缩放（某轴 scale = 0 或 NaN）会让伴随矩阵整块归零，normalize(0) 直接产 NaN，
    // 一路传到着色就是成片刷黑。只在这种退化情形换成 +Y 兜底，正常路径仍走 normalize
    // ——逐位不变，像素基线不受影响。CPU 侧的同一保护见 `r3e_core::world_normal_matrix`。
    let raw_normal = normal_matrix * local_normal;
    if length(raw_normal) > 1e-20 {
        out.world_normal = normalize(raw_normal);
    } else {
        out.world_normal = vec3<f32>(0.0, 1.0, 0.0);
    }
    out.color = in.color;
    out.uv = in.uv;
    // 切线按与法线相同的伴随矩阵变换；未挂法线贴图时这些值不参与着色
    out.world_tangent = normal_matrix * local_tangent;
    out.tangent_handedness = select(-1.0, 1.0, in.tangent.w >= 0.0);
    return out;
}

// 阶段 D：阴影通道只写深度。顶点变换与主通道一致（含线性混合蒙皮与 morph
// 形变），因此形变后的网格投出的影子跟随姿势 —— 「张嘴时下巴的影子」也对得上。
struct ShadowVsIn {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) position: vec3<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
    @location(5) m0: vec4<f32>,
    @location(6) m1: vec4<f32>,
    @location(7) m2: vec4<f32>,
    @location(8) m3: vec4<f32>,
    @location(10) instance_meta: vec4<u32>,
    // 扩展三十九：形变权重两组，口径与主通道的 `VsIn` 完全一致
    // 扩展四十一：第三组权重，口径与主通道一致
    // 扩展四十：口径与主通道一致
};

// 深度 pass 专用：只含光源正交矩阵，故意不复用阴影贴图那一组绑定，
// 否则同一张纹理会在本 pass 内「既被写入又被采样」。
struct ShadowPass {
    light_view_proj: mat4x4<f32>,
    pad: vec4<f32>,
};

@group(3) @binding(3)
var<uniform> u_shadow_pass: ShadowPass;

// ---------------- 扩展十五：局部光源（点光 / 聚光） ----------------
// 与 `r3e-core::light::{LocalLight, attenuation, spot_factor}` 逐式对应。
// 每盏灯 4 个 vec4（64 字节），定长 16 盏 —— 长度必须与 `MAX_LOCAL_LIGHTS` 一致，
// `tests/local_lights_shader.rs` 会解析本文件比对，改一处必须改三处。
//
//   pos_range   : xyz = 世界位置，w = 影响半径
//   color_power : rgb = 线性颜色，w = 强度
//   dir_inner   : xyz = 单位方向（聚光朝向），w = 内角余弦
//   outer_kind  : x = 外角余弦，y = 类型码（0 点光 / 1 聚光），zw 保留
struct LocalLight {
    pos_range: vec4<f32>,
    color_power: vec4<f32>,
    dir_inner: vec4<f32>,
    outer_kind: vec4<f32>,
};

struct Lights {
    // x = 本帧有效灯数，yzw 保留
    count: vec4<f32>,
    items: array<LocalLight, 16>,
};

// 光源表挂在 group(3)（与阴影贴图同组）：WebGPU core 规范 `max_bind_groups` = 4，
// 索引 4 的组直接过不了创建校验，所以这里复用场景级绑定组的第 5 个槽位。
@group(3) @binding(4)
var<uniform> u_lights: Lights;

// ---------------- 扩展十八 C：局部光源阴影（点光立方 6 面 / 聚光单面） ----------------
// 深度数组共 `MAX_LOCAL_SHADOW_LAYERS` 层，每盏投影灯固定占 6 层（聚光只用第 0 层，
// 其余空着），因此「第 i 盏投影灯的第 f 面」= `slots[i].x + f`，着色器不需要任何查表。
//
//   params        : x = 本帧投影灯数，y = 1/size（纹素尺寸），z = 是否启用（0/1），w 保留
//   params2       : x = 阴影强度，y = 本帧占用层数，zw 保留
//   view_proj[l]  : 该层「光源 → 裁剪」矩阵（CPU 侧与深度 pass 共用同一份，不会写读错位）
//   slots[i]      : x = layer_base（< 0 表示这盏灯本帧不投影），
//                   y = 面数（点光 6 / 聚光 1），z = 深度偏移（NDC），
//                   w = 法线偏移（世界单位，已按该灯单纹素世界尺寸换算）
//
// 长度 24 / 16 必须与 `r3e_core::MAX_LOCAL_SHADOW_LAYERS` / `MAX_LOCAL_LIGHTS` 一致：
// `tests/local_shadow_shader.rs` 会解析本文件比对，改一处必须改三处。
struct LocalShadow {
    params: vec4<f32>,
    params2: vec4<f32>,
    view_proj: array<mat4x4<f32>, 24>,
    slots: array<vec4<f32>, 16>,
};

@group(3) @binding(5)
var local_shadow_map: texture_depth_2d_array;

@group(3) @binding(6)
var local_shadow_sampler: sampler_comparison;

@group(3) @binding(7)
var<uniform> u_local_shadow: LocalShadow;

// P0 transmission samplers (group 3 binding 8/9/10). Declared but unused in P0: pixel-identical.
// P1 will replace these with scene_snapshot (resolved HDR) and single-sampled scene depth.
@group(3) @binding(8)
var scene_color_tex: texture_2d<f32>;


@group(3) @binding(10)
var s_transmission: sampler;

// B 级升级：backface 厚度纹理（RG16Float，r=背面 NDC 深度，g=object-id）。
@group(3) @binding(11)
var backface_depth_tex: texture_2d<f32>;

// 层数上界（与 CPU 侧 MAX_LOCAL_SHADOW_LAYERS 一致，作为下标夹取的上限）
const MAX_LOCAL_SHADOW_LAYERS: i32 = 24;

/// 点光立方体选面：主轴绝对值最大者胜出，符号定正负。
/// 与 `r3e_core::point_shadow_face` 逐分支对应（顺序 +X, -X, +Y, -Y, +Z, -Z）。
fn point_shadow_face(direction: vec3<f32>) -> i32 {
    let a = abs(direction);
    if a.x >= a.y && a.x >= a.z {
        if direction.x >= 0.0 {
            return 0;
        }
        return 1;
    }
    if a.y >= a.z {
        if direction.y >= 0.0 {
            return 2;
        }
        return 3;
    }
    if direction.z >= 0.0 {
        return 4;
    }
    return 5;
}

/// 单盏局部光源的阴影因子：1 = 全亮，0 = 全遮。
///
/// 点光先按「光源→片元」方向选出立方体的那一面，再只用该面的矩阵投影；
/// 聚光只有一面，直接用第 0 层。越出该面视锥（面边界上的邻域采样）按受光处理，
/// 与方向光「视锥外不投影」同一口径，避免面接缝出现硬黑边。
fn local_shadow_factor(
    index: u32,
    world_position: vec3<f32>,
    n: vec3<f32>,
    to_light: vec3<f32>,
) -> f32 {
    if u_local_shadow.params.z < 0.5 {
        return 1.0;
    }
    let slot = u_local_shadow.slots[index];
    // slot.x < 0：这盏灯本帧不投影（槽位默认值），直接全亮
    if slot.x < 0.0 || slot.y <= 0.0 {
        return 1.0;
    }
    var layer = i32(slot.x);
    if slot.y > 1.5 {
        layer = layer + point_shadow_face(-to_light);
    }
    let clamped = clamp(layer, 0, MAX_LOCAL_SHADOW_LAYERS - 1);
    let biased = world_position + n * slot.w;
    let clip = u_local_shadow.view_proj[clamped] * vec4<f32>(biased, 1.0);
    if clip.w <= 1e-6 {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 {
        return 1.0;
    }
    let cmp_depth = ndc.z - slot.z;
    let texel = u_local_shadow.params.y;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            sum = sum + textureSampleCompare(
                local_shadow_map,
                local_shadow_sampler,
                uv + offset,
                clamped,
                cmp_depth,
            );
        }
    }
    let lit = sum / 9.0;
    // 强度混回 1：局部光源阴影只压直接光项，环境光不参与（否则暗部会死黑）
    return mix(1.0, lit, clamp(u_local_shadow.params2.x, 0.0, 1.0));
}

// 衰减分母的软化常数（与 CPU 侧 ATTENUATION_EPSILON 一致）：d→0 时仍有限
const ATTENUATION_EPSILON: f32 = 0.01;
// 平滑窗幂次（与 CPU 侧 ATTENUATION_WINDOW_POWER 一致）
const ATTENUATION_WINDOW_POWER: f32 = 4.0;
// 定长数组上界（与 CPU 侧 MAX_LOCAL_LIGHTS 一致，作为循环夹取的上限）
const MAX_LOCAL_LIGHTS: u32 = 16u;

/// 平滑窗逆平方衰减：(1 - (d/range)^4)² / (d² + ε)，d ≥ range 时为 0。
fn local_attenuation(range: f32, distance: f32) -> f32 {
    if range <= 0.0 {
        return 0.0;
    }
    let d = max(distance, 0.0);
    if d >= range {
        return 0.0;
    }
    let t = clamp(d / range, 0.0, 1.0);
    let window = 1.0 - pow(t, ATTENUATION_WINDOW_POWER);
    return (window * window) / (d * d + ATTENUATION_EPSILON);
}

/// 聚光锥因子：内外角相等（角度退化）时退成硬边阶跃，避免除零。
fn local_spot_factor(cos_angle: f32, cos_inner: f32, cos_outer: f32) -> f32 {
    if cos_inner <= cos_outer {
        return select(0.0, 1.0, cos_angle >= cos_inner);
    }
    let t = clamp((cos_angle - cos_outer) / (cos_inner - cos_outer), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

/// 把场景里所有局部光源算一遍，返回累加的出射辐亮度。
///
/// 与方向光用的是同一套 Cook-Torrance 函数，区别只有两处：
/// 光向量逐灯不同（`l = normalize(pos - p)`），且每盏灯额外乘距离衰减与锥因子。
/// 三处早退（超半径 / 背面 / 锥外）保证没被照到的片元不为它付 BRDF 的代价。
fn local_lighting(
    n: vec3<f32>,
    v: vec3<f32>,
    world_position: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let raw_count = u32(max(u_lights.count.x, 0.0));
    let count = min(raw_count, MAX_LOCAL_LIGHTS);
    for (var i = 0u; i < count; i = i + 1u) {
        let light = u_lights.items[i];
        let to_light = light.pos_range.xyz - world_position;
        let distance = length(to_light);
        let range = light.pos_range.w;
        // 早退 1：超出影响半径
        if range <= 0.0 || distance >= range {
            continue;
        }
        // 片元与光源重合时方向无意义，退回法线（衰减此时仍有限，不会爆白）
        let l = select(normalize(to_light), n, distance < 1e-4);
        let ndl = clamp(dot(n, l), 0.0, 1.0);
        // 早退 2：背面不接收这盏灯的光
        if ndl <= 0.0 {
            continue;
        }
        // 早退 3：聚光锥外
        var cone = 1.0;
        if light.outer_kind.y > 0.5 {
            let cos_angle = dot(light.dir_inner.xyz, -l);
            cone = local_spot_factor(cos_angle, light.dir_inner.w, light.outer_kind.x);
            if cone <= 0.0 {
                continue;
            }
        }
        let half_sum = l + v;
        let h = select(normalize(half_sum), n, length(half_sum) < 1e-4);
        let ndv = max(clamp(dot(n, v), 0.0, 1.0), 1e-4);
        let ndh = clamp(dot(n, h), 0.0, 1.0);
        let vdh = clamp(dot(v, h), 0.0, 1.0);
        // 掠射上限与主光同口径（f90 = specularWeight，金属 1），specularFactor=0 时局部光镜面也精确归零。
        let f90_l = mix(vec3<f32>(u_material.pbr_extras5.x), vec3<f32>(1.0), metallic);
        let f = fresnel_schlick_f90(vdh, f0, f90_l);
        let d = distribution_ggx(ndh, roughness);
        let vis = geometry_smith(ndv, ndl, roughness); // V = G/(4 ndv ndl)
        let specular = f * d * vis;
        let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
        let diffuse = kd * albedo / PI;
        let radiance = light.color_power.rgb * light.color_power.w;
        let falloff = local_attenuation(range, distance) * cone;
        // 扩展十八 C：只有投影灯才走深度比较，未投影的灯 slots 里是 -1，直接返回 1
        let shadow = local_shadow_factor(i, world_position, n, to_light);
        sum += (diffuse + specular) * radiance * ndl * falloff * shadow;
    }
    return sum;
}

@vertex
fn vs_shadow(in: ShadowVsIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    // 与主通道同序：先形变，再蒙皮（没有形状时整段跳过，结果逐位不变）
    var local_position = in.position;
    let joint_base = in.instance_meta.x & 0xFFFFu;
    let morph_off = in.instance_meta.x >> 16u;
    if in.instance_meta.w != 0u {
        let shape = morph_offset_p5(in.instance_meta, morph_off, in.vertex_index);
        local_position += shape.position;
    }
    if in.weights.x + in.weights.y + in.weights.z + in.weights.w > 0.0 {
        let skinned = skin_matrix(joint_base, in.joints, in.weights);
        local_position = (skinned * vec4<f32>(local_position, 1.0)).xyz;
    }
    return u_shadow_pass.light_view_proj * (model * vec4<f32>(local_position, 1.0));
}

// 单级采样的 3×3 PCF：把深度图比较结果在邻域里平均，边缘得到两三个纹素的柔和过渡。
// 该级阴影图按「世界 → 光源裁剪空间」定位，越界或超出远平面一律按「受光」处理，
// 避免视锥外物件出现硬边黑块。
fn shadow_sample_level(level: i32, biased_world: vec3<f32>, texel: f32) -> f32 {
    let clip = u_shadow.light_view_proj[level] * vec4<f32>(biased_world, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z > 1.0 {
        return 1.0;
    }
    let cmp_depth = ndc.z - u_shadow.params.y;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            sum = sum + textureSampleCompare(
                shadow_map,
                shadow_sampler,
                uv + offset,
                level,
                cmp_depth,
            );
        }
    }
    return sum / 9.0;
}

// 级联阴影（扩展十六）：
//   1) 用像素在相机裁剪空间的 ndc.z 找它属于哪一级（split_ndc 存各级远端 z）；
//   2) 该级内做 3×3 PCF；
//   3) 靠近本级远端时按 blend 带宽向下级渐变，消掉级间接缝的硬边。
// 超过最后一级远端的像素直接判为受光（远处不再有阴影，但不会出现黑块）。
fn shadow_factor(world_position: vec3<f32>, n: vec3<f32>) -> f32 {
    if u_shadow.params.z < 0.5 {
        return 1.0;
    }
    let levels = i32(u_shadow.params2.y);
    if levels <= 0 {
        return 1.0;
    }
    let cam_clip = u_camera.view_proj * vec4<f32>(world_position, 1.0);
    if abs(cam_clip.w) < 1e-6 {
        return 1.0;
    }
    let cam_z = cam_clip.z / cam_clip.w;
    var level = -1;
    for (var i = 0; i < levels; i = i + 1) {
        if cam_z <= u_shadow.split_ndc[i] {
            level = i;
            break;
        }
    }
    if level < 0 {
        return 1.0;
    }
    let texel = u_shadow.params.x;
    let biased = world_position + n * u_shadow.params.w;
    let strength = u_shadow.params2.x;
    let visible = shadow_sample_level(level, biased, texel);

    let blend = u_shadow.params2.z;
    if blend > 0.0 && level + 1 < levels {
        var prev_split = 0.0;
        if level > 0 {
            prev_split = u_shadow.split_ndc[level - 1];
        }
        let band = (u_shadow.split_ndc[level] - prev_split) * blend;
        if band > 0.0 && cam_z > u_shadow.split_ndc[level] - band {
            let t = clamp((cam_z - (u_shadow.split_ndc[level] - band)) / band, 0.0, 1.0);
            let next_visible = shadow_sample_level(level + 1, biased, texel);
            return mix(1.0, mix(visible, next_visible, t), strength);
        }
    }
    return mix(1.0, visible, strength);
}

// ---------------- 环境探针（IBL，扩展十二） ----------------
// 与 `r3e-core::env` 的 CPU 实现逐项对应：
//   * 天空：天顶 / 地平线 / 地面三色按 |y| 开方插值，太阳是 cos^8 的亮斑
//   * 漫反射：9 项球谐（l ≤ 2）经 Lambertian 余弦卷积，直接算辐照度，不需要 cubemap
//   * 镜面：反射方向按 roughness² 拉向法线后取天空亮度，再用 Karis 解析 BRDF 加权
// 之所以不上预滤波 cubemap / BRDF LUT：本引擎要在无窗口、无 GPU 的环境里跑集成测试，
// 全部用解析式才能在 CPU 侧留一份可断言的参考实现。

// 太阳盘锐度：cos^k 的指数，与 CPU 侧 SUN_SHAPE_EXPONENT 一致
const SUN_SHAPE_EXPONENT: f32 = 8.0;
// 9 项球谐的基常数（与 CPU sh_basis 逐位一致）
const SH_Y0: f32 = 0.2820948;
const SH_Y1: f32 = 0.4886028;
const SH_Y2_A: f32 = 1.0925484;
const SH_Y2_B: f32 = 0.3153916;
const SH_Y2_C: f32 = 0.5462742;
// Lambertian 余弦卷积系数：A0 = π，A1 = 2π/3，A2 = π/4
// （直接写字面量而不是引用 PI：这几行出现在 PI 声明之前，避免依赖声明顺序）
const LAMBERT_A0: f32 = 3.141592653589793;
const LAMBERT_A1: f32 = 2.094395102393195;
const LAMBERT_A2: f32 = 0.785398163397448;

/// 三色天空插值（不含太阳）。开方让地平线附近的过渡带更宽。
fn env_sky_base(dir: vec3<f32>) -> vec3<f32> {
    let up = clamp(dir.y, -1.0, 1.0);
    if up >= 0.0 {
        return mix(u_camera.env_horizon.rgb, u_camera.env_zenith.rgb, sqrt(up));
    }
    return mix(u_camera.env_horizon.rgb, u_camera.env_ground.rgb, sqrt(-up));
}

/// 太阳亮斑：只在地平线以上、朝太阳的半球出现，cos^8 收成一个盘。
fn env_sun(dir: vec3<f32>) -> vec3<f32> {
    let cos_theta = clamp(dot(dir, u_camera.env_sun_dir.xyz), -1.0, 1.0);
    if cos_theta <= 0.0 {
        return vec3<f32>(0.0);
    }
    return u_camera.env_sun.rgb * pow(cos_theta, SUN_SHAPE_EXPONENT);
}

/// 整球平均辐亮度：l = 0 系数即球面平均 × √(4π)，反过来除回去就是平均亮度。
fn env_average() -> vec3<f32> {
    return u_camera.env_sh[0].rgb * SH_Y0;
}

/// 按粗糙度模糊后的环境亮度：r 越大越接近方向无关的平均值，与 CPU 侧一致。
fn env_radiance(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let r = clamp(roughness, 0.0, 1.0);
    let t = r * r;
    let attenuation = (1.0 - t) * (1.0 - t);
    let sharp = env_sky_base(dir) + env_sun(dir) * attenuation;
    return mix(sharp, env_average(), t);
}

/// 球谐辐照度 E(n)：投影系数 × 基函数 × Lambertian 权重，再夹 0 防二阶截断出负值。
// 前四个 SH 的空闲 w 分量携带环境绕 Y 轴的旋转四元数（`[x,y,z,w]`）；
// 全零保持原方向（旧环境零迁移）。
//
// 口径与参考完全一致：参考三处（`getDiffuseLight` / `getSpecularSample` /
// `cubemap.vert`）都是 `u_EnvRotation * dir`，即把世界采样方向**正向**转一遍再查图
// （`mat4.rotateY(θ)`：`x' = c·x + s·z, z' = -s·x + c·z`）。这里用四元数做同一个变换。
fn env_rotate_dir(d: vec3<f32>) -> vec3<f32> {
    let v = vec3<f32>(u_camera.env_sh[0].w, u_camera.env_sh[1].w, u_camera.env_sh[2].w);
    let t = 2.0 * cross(v,d);
    return d + u_camera.env_sh[3].w*t + cross(v,t);
}
/// 漫反射辐照度 E(n)。
///
/// 配了探针时**优先采样 Lambertian 立方体**（对齐参考 `getDiffuseLight`）：
/// 参考预先把源环境做 2048 样本的余弦卷积，采样结果就是辐亮度，
/// 除以 π 即得 E(n)/π 这一项 —— 所以调用方那句 `/ PI` 仍然保留，语义不变。
///
/// 没配探针时退回 SH9 解析式（与改造前逐像素一致，零迁移）。
fn env_irradiance(world_n: vec3<f32>) -> vec3<f32> {
    let n = env_rotate_dir(world_n);
    if u_camera.env_probe.x > 0.5 {
        // 已含 1/π 的卷积结果，乘回 π 得到 E(n)，与 SH 路径同一个口径。
        let lambertian = textureSampleLevel(t_lambertian_env, s_env, n, 0.0).rgb;
        return max(lambertian, vec3<f32>(0.0)) * PI * u_camera.env_probe.z;
    }
    let x = n.x;
    let y = n.y;
    let z = n.z;
    var e = u_camera.env_sh[0].rgb * (SH_Y0 * LAMBERT_A0);
    e = e + u_camera.env_sh[1].rgb * (SH_Y1 * y * LAMBERT_A1);
    e = e + u_camera.env_sh[2].rgb * (SH_Y1 * z * LAMBERT_A1);
    e = e + u_camera.env_sh[3].rgb * (SH_Y1 * x * LAMBERT_A1);
    e = e + u_camera.env_sh[4].rgb * (SH_Y2_A * x * y * LAMBERT_A2);
    e = e + u_camera.env_sh[5].rgb * (SH_Y2_A * y * z * LAMBERT_A2);
    e = e + u_camera.env_sh[6].rgb * (SH_Y2_B * (3.0 * z * z - 1.0) * LAMBERT_A2);
    e = e + u_camera.env_sh[7].rgb * (SH_Y2_A * x * z * LAMBERT_A2);
    e = e + u_camera.env_sh[8].rgb * (SH_Y2_C * (x * x - y * y) * LAMBERT_A2);
    return max(e, vec3<f32>(0.0));
}

/// 环境 Split-Sum BRDF 的 (scale, bias)：`F0 * scale + bias`。
///
/// 配了探针时**直接采样参考的 GGX BRDF LUT**（`ibl_filtering.frag::LUT()` 的
/// 512 样本数值积分结果），口径逐字段对齐参考 `getIBLGGXFresnel` 的 `f_ab`：
/// u 轴 = NdotV、v 轴 = roughness。
///
/// 没配探针时退回 Karis 解析近似（SIGGRAPH 2013 Mobile）—— 与改造前逐像素一致。
fn env_brdf(roughness: f32, ndv: f32) -> vec2<f32> {
    let r = clamp(roughness, 0.0, 1.0);
    if u_camera.env_probe.x > 0.5 {
        let uv = clamp(vec2<f32>(ndv, r), vec2<f32>(0.0), vec2<f32>(1.0));
        return max(textureSampleLevel(t_brdf_lut, s_env, uv, 0.0).rg,
            vec2<f32>(0.0));
    }
    let nv = clamp(ndv, 1e-4, 1.0);
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let k = r * c0 + c1;
    let a004 = min(k.x * k.x, exp2(-9.28 * nv)) * k.x + k.y;
    let scale = -1.04 * a004 + k.z;
    let bias = max(1.04 * a004 + k.w, 0.0);
    return vec2<f32>(scale, bias);
}

/// `sampleCharlieLut()` 的 `.b`（与 GGX 的 `.rg` 打包在同一张 1024² LUT）。
/// u = NdotV、v = **sheen**Roughness。
fn sheen_brdf_lut(ndv: f32, sheen_r: f32) -> f32 {
    let uv = clamp(vec2<f32>(ndv, sheen_r), vec2<f32>(0.0), vec2<f32>(1.0));
    return max(textureSampleLevel(t_brdf_lut, s_env, uv, 0.0).b, 0.0);
}

/// `material_info.glsl::albedoSheenScalingLUT(NdotV, sheenRoughness)`：
/// 取 `lut_sheen_E.png`（打包在 LUT 的 `.a` 通道，u = NdotV、v = sheenRoughness）。
fn sheen_e_lut(ndv: f32, sheen_r: f32) -> f32 {
    let uv = clamp(vec2<f32>(ndv, sheen_r), vec2<f32>(0.0), vec2<f32>(1.0));
    return clamp(textureSampleLevel(t_brdf_lut, s_env, uv, 0.0).a, 0.0, 1.0);
}

/// 参考 `ibl.glsl::getIBLRadianceCharlie`：
/// `lod = sheenRoughness * (u_MipCount - 1)`（参考 mipCount = 5），
/// 反射方向按 `u_EnvRotation` 旋转后查 Charlie 预滤波立方体，再乘 sheenColor 与
/// Charlie BRDF LUT 的 `.b`。`u_EnvIntensity` 在合成处随 `env_zenith.w` 一起乘。
fn sheen_ibl(n: vec3<f32>, v: vec3<f32>, sheen_r: f32, sheen_color: vec3<f32>) -> vec3<f32> {
    let ndv = clamp(dot(n, v), 0.0, 1.0);
    let reflection = normalize(reflect(-v, n));
    let lod = clamp(sheen_r, 0.0, 1.0) * 4.0;
    let sampled = textureSampleLevel(t_sheen_env, s_env, env_rotate_dir(reflection), lod).rgb;
    return max(sampled, vec3<f32>(0.0)) * u_camera.env_probe.z
        * sheen_color * sheen_brdf_lut(ndv, sheen_r);
}

/// PBR-3：精确 Split-Sum BRDF 的解析拟合（LUT 的高精度近似）。
/// 相比 Karis 移动近似，这里用 UE4 的拟合式在掠射角更接近数值积分结果。
/// `brdf_lut` 开关为 0 时完全不走本函数。
fn env_brdf_precise(roughness: f32, ndv: f32) -> vec2<f32> {
    let r = clamp(roughness, 0.02, 1.0);
    let nv = clamp(ndv, 1e-4, 1.0);
    // UE4 split-sum 拟合：scale ≈ F0 系数, bias ≈ 补偿项
    let c = (1.0 - r) * pow(1.0 - nv, 5.0);
    let scale = clamp(1.0 - 0.28 * r - 0.42 * r * r * c, 0.0, 1.0);
    let bias = clamp(0.04 * r + 0.32 * r * r * c, 0.0, 1.0);
    return vec2<f32>(scale, bias);
}

/// PBR-5：清漆层 GGX 镜面项（D·V，不含 F；对齐参考 getPunctualRadianceClearCoat）。
/// 菲涅尔由调用方按材质 IOR 推导并作为 `mix(base, clearcoat, ccFactor·ccFresnel)` 权重。
fn clearcoat_specular(roughness: f32, ndv: f32, ndl: f32, ndh: f32) -> f32 {
    return distribution_ggx(ndh, roughness) * geometry_smith(ndv, ndl, roughness);
}

/// PBR-6：各向异性 GGX 分布（对齐参考 brdf.glsl D_GGX_anisotropic）。
/// at = mix(α, 1, aniso²)（切线粗糙度），ab = clamp(α, 0.001, 1)（副切线粗糙度）。
fn distribution_ggx_aniso(ndh: f32, tdh: f32, bdh: f32, at: f32, ab: f32) -> f32 {
    let a2 = at * ab;
    let f = vec3<f32>(ab * tdh, at * bdh, a2 * ndh);
    let w2 = a2 / max(dot(f, f), 1e-8);
    return a2 * w2 * w2 / PI;
}

/// PBR-6：各向异性 Smith 联合可见项（对齐参考 brdf.glsl V_GGX_anisotropic）。
fn visibility_ggx_aniso(
    ndl: f32,
    ndv: f32,
    bdv: f32,
    tdv: f32,
    tdl: f32,
    bdl: f32,
    at: f32,
    ab: f32,
) -> f32 {
    let ggx_v = ndl * length(vec3<f32>(at * tdv, ab * bdv, ndv));
    let ggx_l = ndv * length(vec3<f32>(at * tdl, ab * bdl, ndl));
    let s = ggx_v + ggx_l;
    return select(clamp(0.5 / s, 0.0, 1.0), 0.0, s <= 0.0);
}

/// PBR-8：Charlie 布料绒感分布（掠射角柔和高光）。
/// 布料绒感 BRDF —— 对齐 glTF-Sample-Renderer brdf.glsl：
/// `BRDF_specularSheen = sheenColor · D_Charlie(NdotH) · V_Sheen(NdotL, NdotV, r)`。
/// 颜色由调用方逐通道乘（sheenColorFactor 是 RGB，不能塌成标量）。
fn lambda_sheen_helper(x: f32, alpha_g: f32) -> f32 {
    let one_minus_alpha_sq = (1.0 - alpha_g) * (1.0 - alpha_g);
    let a = mix(21.5473, 25.3245, one_minus_alpha_sq);
    let b = mix(3.82987, 3.32435, one_minus_alpha_sq);
    let c = mix(0.19823, 0.16801, one_minus_alpha_sq);
    let d = mix(-1.97760, -1.27393, one_minus_alpha_sq);
    let e = mix(-4.32054, -4.85967, one_minus_alpha_sq);
    return a / (1.0 + b * pow(x, c)) + d * x + e;
}

fn lambda_sheen(cos_theta: f32, alpha_g: f32) -> f32 {
    if abs(cos_theta) < 0.5 {
        return exp(lambda_sheen_helper(cos_theta, alpha_g));
    }
    return exp(2.0 * lambda_sheen_helper(0.5, alpha_g) - lambda_sheen_helper(1.0 - cos_theta, alpha_g));
}

/// Charlie 分布（Estevez-Kulla）：`(2 + 1/α) · sin^{1/α}(NdotH) / 2π`，α = r²。
fn d_charlie(sheen_roughness: f32, ndh: f32) -> f32 {
    let r = max(sheen_roughness, 0.000001);
    let alpha_g = r * r;
    let inv_r = 1.0 / alpha_g;
    let sin2h = 1.0 - ndh * ndh;
    return (2.0 + inv_r) * pow(sin2h, inv_r * 0.5) / (2.0 * PI);
}

/// 绒感可见项（Smith 遮蔽近似，lambdaSheen 数值拟合）。
fn v_sheen(ndl: f32, ndv: f32, sheen_roughness: f32) -> f32 {
    let r = max(sheen_roughness, 0.000001);
    let alpha_g = r * r;
    return clamp(1.0 / ((1.0 + lambda_sheen(ndv, alpha_g) + lambda_sheen(ndl, alpha_g)) * (4.0 * ndv * ndl)), 0.0, 1.0);
}

fn sheen_brdf(ndv: f32, ndl: f32, ndh: f32, roughness: f32) -> f32 {
    return d_charlie(roughness, ndh) * v_sheen(ndl, ndv, roughness);
}

/// PBR-7：Schlick 菲涅尔（按 IOR 计算 F0）。
fn fresnel_ior(cos_theta: f32, ior: f32) -> f32 {
    let f0 = pow((ior - 1.0) / (ior + 1.0), 2.0);
    return f0 + (1.0 - f0) * pow(1.0 - cos_theta, 5.0);
}

/// KHR_materials_iridescence：薄膜干涉（Belcour 2017）。
/// 逐行移植 glTF-Sample-Renderer iridescence.glsl —— 输出是 RGB 菲涅尔（0..1），
/// 调用方用它**替换**基础层菲涅尔（mix 替换语义，不是叠加）。
///
/// XYZ 敏感度曲线在傅里叶空间的展开（参考 evalSensitivity）。
fn eval_sensitivity(opd: f32, shift: vec3<f32>) -> vec3<f32> {
    let phase = 2.0 * PI * opd * 1.0e-9;
    let val = vec3<f32>(5.4856e-13, 4.4201e-13, 5.2481e-13);
    let pos = vec3<f32>(1.6810e+06, 1.7953e+06, 2.2084e+06);
    let variance = vec3<f32>(4.3278e+09, 9.3046e+09, 6.6121e+09);
    var xyz = val * sqrt(2.0 * PI * variance) * cos(pos * phase + shift) * exp(-vec3<f32>(phase * phase) * variance);
    xyz.x = xyz.x + 9.7470e-14 * sqrt(2.0 * PI * 4.5282e+09)
        * cos(2.2399e+06 * phase + shift.x) * exp(-4.5282e+09 * phase * phase);
    xyz = xyz / 1.0685e-7;
    // XYZ -> sRGB(Rec.709)
    let x = xyz.x;
    let y = xyz.y;
    let z = xyz.z;
    return vec3<f32>(
        3.2404542 * x - 1.5371385 * y - 0.4985314 * z,
        -0.9692660 * x + 1.8760108 * y + 0.0415560 * z,
        0.0556434 * x - 0.2040259 * y + 1.0572252 * z,
    );
}

fn ior_to_f0_f(ior: f32, incident: f32) -> f32 {
    return pow((ior - incident) / (ior + incident), 2.0);
}
fn ior_to_f0_v(ior: vec3<f32>, incident: f32) -> vec3<f32> {
    let d = (ior - vec3<f32>(incident)) / (ior + vec3<f32>(incident));
    return d * d;
}
fn f0_to_ior(f0: vec3<f32>) -> vec3<f32> {
    let s = sqrt(clamp(f0, vec3<f32>(0.0), vec3<f32>(0.9999)));
    return (vec3<f32>(1.0) + s) / (vec3<f32>(1.0) - s);
}
fn f_schlick_f(f0: f32, cos_t: f32) -> f32 {
    return f0 + (1.0 - f0) * pow(1.0 - cos_t, 5.0);
}
fn f_schlick_v(f0: vec3<f32>, cos_t: f32) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - cos_t, 5.0);
}

/// 薄膜干涉菲涅尔（参考 evalIridescence）。
/// `outside_ior` 恒 1.0（空气）；`eta2` = iridescenceIor；`thin_film_nm` = 薄膜厚度；
/// `base_f0` = 基础层 F0（介质 0.04·sw·specColor / 金属 albedo）。
fn eval_iridescence(outside_ior: f32, eta2: f32, cos_theta1: f32, thin_film_nm: f32, base_f0: vec3<f32>) -> vec3<f32> {
    // 薄膜厚度趋 0 时 iridescenceIor 退回外部介质 —— 无薄膜就无干涉。
    let irid_ior = mix(outside_ior, eta2, smoothstep(0.0, 0.03, thin_film_nm));
    let sin2_t2 = pow(outside_ior / irid_ior, 2.0) * (1.0 - cos_theta1 * cos_theta1);
    let cos2_t2 = 1.0 - sin2_t2;
    if cos2_t2 < 0.0 {
        return vec3<f32>(1.0); // 全反射
    }
    let cos_t2 = sqrt(cos2_t2);

    // 第一界面（空气 -> 薄膜）
    let r0 = ior_to_f0_f(irid_ior, outside_ior);
    let r12 = f_schlick_f(r0, cos_theta1);
    let t121 = 1.0 - r12;
    var phi12 = 0.0;
    if irid_ior < outside_ior { phi12 = PI; }
    let phi21 = PI - phi12;

    // 第二界面（薄膜 -> 基础层），逐通道
    let base_ior = f0_to_ior(base_f0);
    let r1 = ior_to_f0_v(base_ior, irid_ior);
    let r23 = f_schlick_v(r1, cos_t2);
    var phi23 = vec3<f32>(0.0);
    if base_ior.x < irid_ior { phi23.x = PI; }
    if base_ior.y < irid_ior { phi23.y = PI; }
    if base_ior.z < irid_ior { phi23.z = PI; }

    // 光程差与相位
    let opd = 2.0 * irid_ior * thin_film_nm * cos_t2;
    let phi = vec3<f32>(phi21) + phi23;

    // 复合项
    let r123 = clamp(r12 * r23, vec3<f32>(1e-5), vec3<f32>(0.9999));
    let r123s = sqrt(r123);
    let rs = vec3<f32>(t121 * t121) * r23 / (vec3<f32>(1.0) - r123);

    // m = 0（DC）
    var i_ = r12 + rs;
    // m = 1, 2（狄拉克对）
    var cm = rs - vec3<f32>(t121);
    for (var m = 1; m <= 2; m++) {
        cm = cm * r123s;
        let sm = 2.0 * eval_sensitivity(f32(m) * opd, f32(m) * phi);
        i_ = i_ + cm * sm;
    }
    return max(i_, vec3<f32>(0.0));
}

/// 透射优化：屏幕 uv + NDC 深度 → 世界位置（复刻 volfog.wgsl::world_at）。
fn world_at(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let p = u_camera.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    if abs(p.w) < 1e-6 { return u_camera.camera_pos.xyz; }
    return p.xyz / p.w;
}


/// 体积折射的出射屏幕 UV —— 对齐 glTF-Sample-Renderer 的
/// getVolumeTransmissionRay + getIBLVolumeRefraction：沿折射方向走 thickness，
/// 再用 view_proj 投影回屏幕。比屏幕空间偏移更准（采样点真正落到折射后的几何）。
fn refraction_uv(world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>, thickness: f32, ior: f32,
                 model_scale: vec3<f32>) -> vec2<f32> {
    let dir = refract(-v, n, 1.0 / ior);
    // 参考 ibl.glsl::getIBLVolumeRefraction 的 `position + transmissionRay`，
    // 其中 transmissionRay 是逐分量乘 modelScale 的 vec3，不是标量长度。
    let exit_pos = world_pos + normalize(dir) * thickness * model_scale;
    let clip = u_camera.view_proj * vec4<f32>(exit_pos, 1.0);
    if abs(clip.w) < 1e-5 {
        return vec2<f32>(0.5, 0.5);
    }
    let ndc = clip.xy / clip.w;
    // wgpu NDC.y=+1 在顶部，而 framebuffer UV 的 (0,0) 在左上 → Y 翻转。
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

/// KHR 扩展贴图采样：flag=0 时直接返回 1.0（不采样，旧资产零迁移）。
fn ext_tex_factor(flag: f32, tex: texture_2d<f32>, uv: vec2<f32>) -> f32 {
    if flag < 0.5 {
        return 1.0;
    }
    return textureSample(tex, s_base_color, uv).r;
}

/// PBR-1：Fdez-Agüera (2019) 多散射能量补偿项（对齐参考 getIBLGGXFresnel）：
///   Ems    = 1 - (A + B)
///   F_avg  = sw · (F0 + (1 - F0) / 21)
///   FmsEms = Ems · FssEss · F_avg / (1 - F_avg · Ems)
/// 当 F0 = 1, sw = 1 时 FssEss + FmsEms == 1.0，补回 GGX 高粗糙度丢失的能量。
fn multiscatter_fms_ems(
    ab: vec2<f32>,
    f0: vec3<f32>,
    spec_weight: f32,
    fss_ess: vec3<f32>,
) -> vec3<f32> {
    let ems = clamp(1.0 - (ab.x + ab.y), 0.0, 1.0);
    let f_avg = spec_weight * (f0 + (vec3<f32>(1.0) - f0) / 21.0);
    return ems * fss_ess * f_avg / max(vec3<f32>(1.0) - f_avg * ems, vec3<f32>(1e-4));
}

/// PBR-2：Burley diffuse 相对 Lambert 的形状修正（不含 albedo/π）。
/// Disney/Burley 在掠射角有 retroreflection，粗糙表面边缘更亮。
fn burley_diffuse_factor(ndv: f32, ndl: f32, roughness: f32) -> f32 {
    let r = clamp(roughness, 0.0, 1.0);
    let v = clamp(ndv, 0.0, 1.0);
    let l = clamp(ndl, 0.0, 1.0);
    let f = pow(1.0 - v * 0.5, 2.0) + pow(1.0 - l * 0.5, 2.0);
    return 1.0 + r * (f - 1.0) * 0.5;
}

/// 扩展二十三：HDR 探针的镜面采样。
///
/// `lod` 与 CPU 侧 `r3e_render::envprobe::mip_lod` 是同一条映射
/// （`roughness × (层数-1)`），粗糙度越大取越糊的层；`Rgba16Float` 立方体贴图
/// 走 `textureSampleLevel` 显式给层号，GPU 在相邻两层之间做三线性插值。
/// 强度只乘在镜面项上（与 `EnvironmentMapSettings::intensity` 的语义一致）。
fn probe_specular(dir: vec3<f32>, roughness: f32, world_pos: vec3<f32>) -> vec3<f32> {
    let levels = max(u_camera.env_probe.y, 1.0);
    let lod = clamp(roughness, 0.0, 1.0) * (levels - 1.0);
    // 零迁移：没有局部探针时走原有单 cube 路径，逐像素与旧版一致。
    if u_camera.probe_meta.x < 0.5 {
        let sampled = textureSampleLevel(t_env_cube, s_env, env_rotate_dir(dir), lod);
        return max(sampled.rgb, vec3<f32>(0.0)) * u_camera.env_probe.z;
    }
    // 环境旋转对局部探针同样成立：参考只有一个全局 `u_EnvRotation`，不分探针层级，
    // 因此这条路径也必须走 `env_rotate_dir`（此前只有单 cube 分支做了旋转，
    // 数组分支直接用原始 `dir`，两分支口径不一致）。
    let local = env_rotate_dir(dir);
    // G4-P1：全局探针（layer 0）作为兜底，权重 1。
    var sum = textureSampleLevel(t_env_cube_array, s_env, local, 0u, lod).rgb
        * u_camera.env_probe.z;
    var weight_sum = 1.0;
    // 粗糙度感知降权，与 core::roughness_probe_factor 逐字同源。
    let rough_factor = 1.0 - 0.5 * clamp(roughness, 0.0, 1.0);
    let count = min(u32(u_camera.probe_meta.x), 8u);
    for (var i = 0u; i < count; i = i + 1u) {
        let center = u_camera.probes[i * 2u].xyz;
        let radius = max(u_camera.probes[i * 2u].w, 1e-3);
        let extra = u_camera.probes[i * 2u + 1u];
        let d = distance(world_pos, center) / radius;
        if d >= 1.0 { continue; }
        // smoothstep 平滑核，与 core::probe_weight 逐字同源。
        let t = d * d * (3.0 - 2.0 * d);
        let w = (1.0 - t) * extra.x * rough_factor;
        if w <= 0.0 { continue; }
        let probe_lod = clamp(lod + extra.y, 0.0, levels - 1.0);
        let sampled = textureSampleLevel(t_env_cube_array, s_env, local, i + 1u, probe_lod);
        var value = max(sampled.rgb, vec3<f32>(0.0));
        // G4-P4 漏光钳制：局部探针边界处会采到背面几何（漏光），
        // 用球谐漫反射辐照度 × PI 做辐亮度上界；0 = 关闭（旧行为）。
        if u_camera.reflection_enhance.x > 0.0 {
            let bound = env_irradiance(dir) * PI;
            value = min(value, mix(value, bound, u_camera.reflection_enhance.x));
        }
        sum = sum + value * w;
        weight_sum = weight_sum + w;
    }
    return sum / max(weight_sum, 1e-4);
}

/// G4-P3：平面反射镜面项。
/// 用 world_pos 与平面的有符号距离判定"片元在平面上"，再用反射相机的
/// view_proj 把 world_pos 投到 RTT 屏幕 uv 采样。与 IBL 镜面按 intensity 混合，
/// 避免双重反射：反射 pass 自身把 planar_meta.x 置 0，因此 RTT 里没有二次反射。
fn planar_specular(world_pos: vec3<f32>, roughness: f32, n: vec3<f32>) -> vec3<f32> {
    let count = min(u32(u_camera.planar_meta.x), 4u);
    if count == 0u { return vec3<f32>(0.0); }
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let plane = u_camera.planar_params[i];
        let signed_dist = dot(plane.xyz, world_pos) - plane.w;
        // 只在贴近平面的片元上生效；粗糙表面放宽窗口避免锯齿边界。
        let window = 0.02 + 0.08 * roughness;
        if abs(signed_dist) > window { continue; }
        let extra = u_camera.planar_extra[i];
        if extra.x <= 0.0 { continue; }
        // G4-P3 材质名过滤：extra.z=0 → 所有材质；非 0 → 必须与当前材质
        // 的 8 位名掩码**相等**（按位与会因 hash 低位重叠误放行其他材质）。
        let want = u32(extra.z);
        if want != 0u && u32(u_material.uv_transform.w) != want { continue; }

        let clip = u_camera.planar_view_proj[i] * vec4<f32>(world_pos, 1.0);
        if clip.w <= 1e-5 { continue; }
        let ndc = clip.xyz / clip.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 1.0 - (ndc.y * 0.5 + 0.5));
        if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 { continue; }

        // 层下标 = 反射下标。数组采样不需要 switch —— 这正是把 4 张独立
        // 纹理合成一张数组的第二个好处（第一个是省 sampled texture 名额）。
        let sampled = textureSampleLevel(t_planar, s_env, uv, i, 0.0).rgb;
        let fade = 1.0 - smoothstep(0.0, window, abs(signed_dist));
        sum = sum + max(sampled, vec3<f32>(0.0)) * extra.x * fade;
    }
    return sum;
}

// ---------------- Cook-Torrance 直接光照 ----------------
// 与 `r3e-core::material` 的 CPU 参考实现逐项对应（那边有单测兜底）：
//   * D：GGX / Trowbridge-Reitz 法线分布
//   * G：Smith 遮蔽，用 Schlick-GGX 近似（直接光形式 k = (r+1)²/8）
//   * F：Schlick 菲涅尔近似（正入射 F0，掠射趋近 1）
//   * 漫反射：(1-metallic)·(1-F)·albedo/π —— 金属无漫反射，且扣掉镜面已拿走的份额
const PI: f32 = 3.141592653589793;
// 粗糙度下限：α = r²，r→0 时 D 项分母趋零会爆白，夹到与 CPU 侧一致的 0.045。
const MIN_ROUGHNESS: f32 = 0.045;

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let r = clamp(roughness, MIN_ROUGHNESS, 1.0);
    let a = r * r;
    let a2 = a * a;
    let ndh = clamp(n_dot_h, 0.0, 1.0);
    // 分母 (n·h)²(α²-1)+1 恒 ≥ α² > 0，不会除零
    let d = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

/// Smith 联合几何项 —— 对齐 glTF-Sample-Renderer brdf.glsl `V_GGX`（Heitz 2014
/// height-correlated）。**返回的是 V = G/(4·n·v·n·l)**，调用方写 `D·V·F` 即可，
/// 不要再除 `4·n·v·n·l`。旧实现是 Schlick-GGX `k=(r+1)²/8` 的分离式 G1 乘积，
/// 中低粗糙度下 D·G·F 比参考暗 30–46%（审计 #10）。
/// `roughness` 是感知粗糙度 r，内部 α = r²（与 distribution_ggx 同口径）。
fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let r = clamp(roughness, MIN_ROUGHNESS, 1.0);
    let a = r * r;
    let a2 = a * a;
    let ndv = max(n_dot_v, 0.0);
    let ndl = max(n_dot_l, 0.0);
    let ggx_v = ndl * sqrt(ndv * ndv * (1.0 - a2) + a2);
    let ggx_l = ndv * sqrt(ndl * ndl * (1.0 - a2) + a2);
    let s = ggx_v + ggx_l;
    return select(0.5 / s, 0.0, s <= 0.0);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let c = clamp(1.0 - cos_theta, 0.0, 1.0);
    return f0 + (vec3<f32>(1.0) - f0) * pow(c, 5.0);
}

/// 带掠射上限 f90 的 Schlick（对齐 glTF-Sample-Renderer material_info.glsl：
/// `f90_dielectric = specularWeight`，于是 KHR_materials_specular factor=0 时
/// 整条菲涅尔曲线精确为 0，而不是残留 `(1-vdh)^5` 的白边）。
fn fresnel_schlick_f90(cos_theta: f32, f0: vec3<f32>, f90: vec3<f32>) -> vec3<f32> {
    let c = clamp(1.0 - cos_theta, 0.0, 1.0);
    return f0 + (f90 - f0) * pow(c, 5.0);
}

// 造边原语 E6（P9）：函数体逐字来自 edge_common.wgsl 真源，由契约测试锁定。
// 掠射角因子：cos_theta=dot(n,v)，正对为 0、掠射为 1；power 控制收束。
fn edge_apply_rim(cos_theta: f32, power: f32) -> f32 {
    let c = clamp(1.0 - cos_theta, 0.0, 1.0);
    return pow(c, max(power, 1e-4));
}

// 换边原语 E4/E8/E9（P10）：函数体逐字来自 edge_common.wgsl 真源。
// E4 确定性噪声阈值：溶解 / 消融的通用遮罩。
fn edge_noise_threshold(p: vec2<f32>, threshold: f32, softness: f32) -> f32 {
    let h = fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
    return smoothstep(threshold - softness, threshold + softness, h);
}

// E8 消融灼烧带：mask 接近 threshold 的窄带强度。
fn edge_burn_band(mask: f32, threshold: f32, width: f32) -> f32 {
    let d = abs(mask - threshold);
    let w = max(width, 1e-4);
    return 1.0 - smoothstep(0.0, w, d);
}

// E9 卡通硬边覆盖率：把软过渡重映射成阶梯。
fn edge_toon_coverage(coverage: f32, steps: f32) -> f32 {
    let n = max(floor(steps), 1.0);
    return floor(clamp(coverage, 0.0, 1.0) * n + 0.5) / n;
}

// E10 内嵌副本（边缘距离 mask）：uv 到最近边的归一化距离，边缘 0、中心 1。
fn edge_inset_mask(uv: vec2<f32>) -> f32 {
    let d = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
    return clamp(d * 2.0, 0.0, 1.0);
}

// MDEX 原语 MDEX1/MDEX2（D2）：函数体逐字来自 edge_common.wgsl 真源。
fn mdex_wave(wave: f32, x: f32) -> f32 {
    let t = fract(x / 6.2831853);
    switch u32(wave) {
        case 0u:  { return sin(x); }
        case 1u:  { return 1.0 - abs(t * 2.0 - 1.0) * 2.0; }
        case 2u:  { return t * 2.0 - 1.0; }
        case 3u:  { return step(0.5, t) * 2.0 - 1.0; }
        case 4u:  { return fract(sin(floor(t * 64.0) * 12.9898) * 43758.5453) * 2.0 - 1.0; }
        default:  {
            let elapsed = x / 6.2831853;
            if elapsed >= 1.0 { return 0.0; }
            return exp(-4.0 * max(elapsed, 0.0));
        }
    }
}

fn mdex_channel(ch: vec4<f32>, time: f32) -> f32 {
    if ch.y == 0.0 && ch.z == 0.0 {
        return ch.x;
    }
    let x = time * ch.z + fract(ch.w) * 6.2831853;
    return ch.x + ch.y * mdex_wave(floor(ch.w), x);
}

// MDEX4（D5）：函数体逐字来自 edge_common.wgsl 真源。
fn mdex_triggered_time(now: f32, trigger: f32) -> f32 {
    if trigger <= -1.0e30 {
        return now;
    }
    return max(now - trigger, 0.0);
}

fn mdex_trigger_at(slot: u32) -> f32 {
    let g = slot / 4u;
    let c = slot % 4u;
    let v = u_material.triggers[g];
    return select(select(v.x, v.y, c == 1u), select(v.z, v.w, c == 3u), c >= 2u);
}

// G2（真源 MDEX5）：函数体逐字来自 edge_common.wgsl 真源。
fn mdex_uv_transform(uv: vec2<f32>, scale: vec2<f32>, transform: vec4<f32>) -> vec2<f32> {
    let centered = (uv - vec2<f32>(0.5, 0.5)) * scale;
    let a = transform.z;
    let c = cos(a);
    let s = sin(a);
    let rotated = vec2<f32>(centered.x * c - centered.y * s, centered.x * s + centered.y * c);
    return rotated + vec2<f32>(0.5, 0.5) + transform.xy;
}

// MDEX3（D5）：函数体逐字来自 edge_common.wgsl 真源。
fn mdex_hue_rotate(rgb: vec3<f32>, angle: f32) -> vec3<f32> {
    if angle == 0.0 {
        return rgb;
    }
    let c = cos(angle);
    let s = sin(angle);
    let yiq = vec3<f32>(
        dot(rgb, vec3<f32>(0.299, 0.587, 0.114)),
        dot(rgb, vec3<f32>(0.596, -0.274, -0.322)),
        dot(rgb, vec3<f32>(0.211, -0.523, 0.312)),
    );
    let rotated = vec3<f32>(
        yiq.x,
        yiq.y * c - yiq.z * s,
        yiq.y * s + yiq.z * c,
    );
    return vec3<f32>(
        rotated.x + 0.956 * rotated.y + 0.621 * rotated.z,
        rotated.x - 0.272 * rotated.y - 0.647 * rotated.z,
        rotated.x - 1.106 * rotated.y + 1.703 * rotated.z,
    );
}

// L3 场景雾因子：与 r3e_core::scene_fog_factor 逐字对应。
// dist = 视点到片元世界距离，world_y = 片元世界高度。返回 [0,1] 混合权重。
fn scene_fog_factor(dist: f32, world_y: f32) -> f32 {
    let mode = u32(u_camera.fog_color.w + 0.5);
    if mode == 0u { return 0.0; }
    if mode == 1u {
        // Linear：near 前全显，far 后全隐。
        return clamp((dist - u_camera.fog_params.x) / max(u_camera.fog_params.y - u_camera.fog_params.x, 1e-4), 0.0, 1.0);
    }
    let density = u_camera.fog_params.z;
    if mode == 2u {
        return clamp(1.0 - exp(-density * dist), 0.0, 1.0);
    }
    if mode == 3u {
        let d = density * dist;
        return clamp(1.0 - exp(-d * d), 0.0, 1.0);
    }
    // mode == 4u：Height = 高度权重 × 指数距离累积。
    let height_weight = clamp((u_camera.fog_extinction.w - world_y) / max(u_camera.fog_params.w, 0.01), 0.0, 1.0);
    let dist_term = 1.0 - exp(-density * dist);
    return clamp(height_weight * dist_term, 0.0, 1.0);
}

// B6 L3 雾体积单体重叠权重：与 r3e_core::fog_volume_factor 逐字对应。
// shape: 1=box(三轴半尺寸) 2=sphere(extents.x 半径)，edge∈[0,1] 从中心到边界。
fn fog_volume_one(raw0: vec4<f32>, raw1: vec4<f32>, raw2: vec4<f32>, wp: vec3<f32>) -> f32 {
    let shape = u32(raw0.w + 0.5);
    let density = raw2.w;
    if shape == 0u || density <= 0.0 { return 0.0; }
    let feather = clamp(raw1.w, 0.0, 1.0);
    var edge = 0.0;
    if shape == 1u {
        let d = abs(wp - raw0.xyz) / max(raw1.xyz, vec3<f32>(1e-4));
        edge = max(d.x, max(d.y, d.z));
    } else {
        edge = length(wp - raw0.xyz) / max(raw1.x, 1e-4);
    }
    let inner = max(1.0 - feather, 0.0);
    let t = clamp((edge - inner) / max(1.0 - inner, 1e-5), 0.0, 1.0);
    let fade = 1.0 - t * t * (3.0 - 2.0 * t);
    return clamp(density * fade, 0.0, 1.0);
}

// 体积雾聚合：返回 (factor, tint.rgb)，取权重最大的体积作为散射色。
fn fog_volume_at(wp: vec3<f32>) -> vec4<f32> {
    let count = min(u32(u_camera.fog_volume_count.x + 0.5), 4u);
    var best = 0.0;
    var tint = vec3<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let b = i * 3u;
        let f = fog_volume_one(
            u_camera.fog_volumes[b], u_camera.fog_volumes[b + 1u], u_camera.fog_volumes[b + 2u], wp);
        if f > best {
            best = f;
            tint = u_camera.fog_volumes[b + 2u].rgb;
        }
    }
    return vec4<f32>(tint, best);
}

// 由插值后的几何法线与切线构造正交切线基（Gram-Schmidt），供法线贴图与视差共用。
// 与未提取前的内联逻辑逐字等价：切线投影到法线正交补，退化时任取一条不平行的轴兜底。
fn tangent_basis(geometric_n: vec3<f32>, world_tangent: vec3<f32>, handedness: f32) -> mat3x3<f32> {
    var tangent = world_tangent - geometric_n * dot(geometric_n, world_tangent);
    if length(tangent) < 1e-5 {
        tangent = select(
            vec3<f32>(1.0, 0.0, 0.0),
            vec3<f32>(0.0, 1.0, 0.0),
            abs(geometric_n.x) > 0.9,
        );
        tangent = tangent - geometric_n * dot(geometric_n, tangent);
    }
    let t = normalize(tangent);
    let b = cross(geometric_n, t) * handedness;
    // 列向量：mat[0]=t, mat[1]=b, mat[2]=n；矩阵乘向量 = t*x + b*y + n*z。
    return mat3x3<f32>(t, b, geometric_n);
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    // 双面材质（u_material.alpha.w > 0.5）渲染背面时翻转法线，
    // 否则背面按正面光照会得到错误的明暗。单面路径背面被剔除，永远不受影响。
    let facing_sign = select(-1.0, 1.0, front_facing || u_material.alpha.w < 0.5);
    let geometric_n = normalize(in.world_normal) * facing_sign;
    // 扩展 S4-A：平铺 uv。倍率为 (1,1) 时 `uv_tiled == in.uv`（逐像素相同），
    // 倍率不为 1 时所有贴图采样一起平铺 —— 只平铺部分贴图会让法线与底色错位。
    // 采样器走 Repeat：平铺后 uv 会超出 0..1，ClampToEdge 会把边缘拉成条带。
    // MDEX（D2 接 4 槽 / D5 补齐剩余 8 槽）：12 个通道集中求值。
    // amp=0 && speed=0 时 mdex_channel 直接返回 base，与未接通道的旧画面逐像素一致。
    let mdex_now = u_camera.frame_time.x;
    // D5：每槽用「自触发以来的时间」求值。未触发（f32::MIN）时等于 now，
    // 与 D2/D4 逐像素一致；一次性脉冲从调用那一刻重新爆发。
    let mdex_time_0 = mdex_triggered_time(mdex_now, mdex_trigger_at(0u));
    let mdex_time_1 = mdex_triggered_time(mdex_now, mdex_trigger_at(1u));
    let mdex_time_2 = mdex_triggered_time(mdex_now, mdex_trigger_at(2u));
    let mdex_time_3 = mdex_triggered_time(mdex_now, mdex_trigger_at(3u));
    let mdex_time_4 = mdex_triggered_time(mdex_now, mdex_trigger_at(4u));
    let mdex_time_5 = mdex_triggered_time(mdex_now, mdex_trigger_at(5u));
    let mdex_time_6 = mdex_triggered_time(mdex_now, mdex_trigger_at(6u));
    let mdex_time_7 = mdex_triggered_time(mdex_now, mdex_trigger_at(7u));
    let mdex_time_8 = mdex_triggered_time(mdex_now, mdex_trigger_at(8u));
    let mdex_time_9 = mdex_triggered_time(mdex_now, mdex_trigger_at(9u));
    let mdex_time_10 = mdex_triggered_time(mdex_now, mdex_trigger_at(10u));
    let mdex_time_11 = mdex_triggered_time(mdex_now, mdex_trigger_at(11u));
    let dyn_emissive = max(mdex_channel(u_material.channels[0], mdex_time_0), 0.0); // mul 语义，base=1，钳制非负防负自发光
    let dyn_metallic = mdex_channel(u_material.channels[1], mdex_time_1); // set
    let dyn_roughness = mdex_channel(u_material.channels[2], mdex_time_2); // set
    let dyn_alpha = mdex_channel(u_material.channels[3], mdex_time_3);     // set
    let dyn_rim = mdex_channel(u_material.channels[4], mdex_time_4);       // mul
    let dyn_rim_power = mdex_channel(u_material.channels[5], mdex_time_5); // set
    let dyn_dissolve = mdex_channel(u_material.channels[6], mdex_time_6);  // set
    let dyn_dissolve_soft = mdex_channel(u_material.channels[7], mdex_time_7); // set
    let mdex_uv_u = mdex_channel(u_material.channels[8], mdex_time_8);     // add 语义，base=0
    let mdex_uv_v = mdex_channel(u_material.channels[9], mdex_time_9);
    let dyn_parallax = mdex_channel(u_material.channels[10], mdex_time_10); // set
    let dyn_tint_hue = mdex_channel(u_material.channels[11], mdex_time_11); // add，色相旋转角
    // G2：先缩放/旋转/平移（全部贴图共用，法线与底色不错位），再叠加 MDEX uv 通道偏移。
    // 缺省 transform=(0,0,0) 时 mdex_uv_transform 恒等，与旧画面逐像素一致。
    let uv_tiled = mdex_uv_transform(in.uv, u_material.uv_scale.xy, u_material.uv_transform)
        + vec2<f32>(mdex_uv_u, mdex_uv_v);
    let l = normalize(-u_camera.light_dir.xyz);
    let v = normalize(u_camera.camera_pos.xyz - in.world_position);
    // 光方向与视线正相反时 l+v 退化，直接取法线作半程向量，避免 normalize(0) 出 NaN
    let half_sum = l + v;
    let h = select(normalize(half_sum), geometric_n, length(half_sum) < 1e-4);

    // normal A 视差（params.w = 强度，0 = 关闭）：取 normal 贴图 A 通道作高度，
    // 把世界空间视线转到切线空间，按 h·强度·view.xy/view.z 反向偏移 uv。
    // 偏移后的 uv_parallax 供下面**所有**贴图采样共用——只偏移部分贴图会让
    // 底色/法线/粗糙/AO/自发光彼此错位，比不做视差更难看。
    // 强度为 0 或没挂法线图时 uv_parallax == uv_tiled，逐像素回到旧路径。
    var uv_parallax = uv_tiled;
    let parallax_strength = dyn_parallax;
    if parallax_strength > 0.0 && u_material.params2.x > 0.5 {
        let height = textureSample(t_normal_map, s_uv, uv_tiled).a;
        let tbn = tangent_basis(geometric_n, in.world_tangent, in.tangent_handedness);
        // 世界视线 v 在切线基上的投影：点乘各列即得切线空间分量。
        let view_ts = vec3<f32>(dot(tbn[0], v), dot(tbn[1], v), dot(tbn[2], v));
        // 掠射时 view.z→0 会让偏移爆炸，夹一个下限；高度中心化到 [-0.5,0.5]
        // 让 0.5 的中性面不位移，凸起向外、凹陷向内。
        let depth = (height - 0.5) * parallax_strength;
        uv_parallax = uv_tiled - view_ts.xy / max(abs(view_ts.z), 0.5) * depth;
    }

    // KHR_texture_transform：逐贴图槽位的 UV。四个槽位分开算一次，
    // 后面所有采样各取自己那份 —— 同一材质里法线图平铺、底色图不动是常见需求。
    // 恒等槽位（含全部旧资产）由 slot_uv 直通返回 uv_parallax，逐位一致。
    let uv_bc = slot_uv(uv_parallax, UV_SLOT_BASE_COLOR);
    let uv_nm = slot_uv(uv_parallax, UV_SLOT_NORMAL);
    let uv_mr = slot_uv(uv_parallax, UV_SLOT_METALLIC_ROUGHNESS);
    let uv_ao = slot_uv(uv_parallax, UV_SLOT_OCCLUSION);
    let uv_em = slot_uv(uv_parallax, UV_SLOT_EMISSIVE);

    // base color：贴图（若存在）乘以材质染色因子，再乘物件颜色。
    // 贴图是 sRGB 纹理，采样后已是线性值；材质因子按线性因子直接相乘。
    var albedo = in.color.rgb * u_material.base_color.rgb;
    // alphaTest：阈值 0（缺省）时底色贴图 A 完全不参与，输出 alpha 仍走旧公式。
    // 开启后按 glTF MASK 语义乘上贴图 A：顶点色.a × 染色.a × 贴图.a。
    var surface_alpha = in.color.a * u_material.base_color.a;
    // 换边（P10）：消融灼烧色在出口叠加；缺省 0（零迁移）。
    var burn_glow = vec3<f32>(0.0);
    let edge_mode = u32(u_material.edge.x + 0.5);
    if edge_mode == 1u || edge_mode == 2u || edge_mode == 4u {
        // 阈值：静态 edge.y；edge.w>0 时按 scene.time × speed 自动推进（动态消融）。
        let progress = select(0.0, u_camera.frame_time.x * u_material.edge.w, u_material.edge.w > 0.0);
        let threshold = dyn_dissolve + progress;
        // mask 源：mode 4 = 边缘距离（从边缘向中心）；mode 1/2 = E4 随机噪声。
        // 软度下限 1e-4 防 smoothstep(low >= high) 触发 WGSL 未定义行为。
        var mask = edge_noise_threshold(uv_tiled, 0.5, max(dyn_dissolve_soft, 1e-4));
        if edge_mode == 4u {
            mask = edge_inset_mask(in.uv);
        }
        if mask < threshold {
            discard;
        }
        // 消融（mode 2/4）：在 mask 刚过阈值的窄带染固定橙红灼烧色。
        if edge_mode == 2u || edge_mode == 4u {
            let band = edge_burn_band(mask, threshold, dyn_dissolve_soft);
            burn_glow = vec3<f32>(1.0, 0.18, 0.03) * band;
        }
    }
    let alpha_cutoff = dyn_alpha;
    // 底色贴图的 alpha 怎么用 —— 对齐参考 `material_info.glsl:218-227`：
    // `getBaseColor()` 返回 vec4，`baseColor *= texture(u_BaseColorSampler, ...)`
    // **无条件**（只要挂了贴图），所以 A 通道恒被乘进材质 alpha。
    //
    // r3e 过去只在 `alpha_cutoff > 0`（MASK）时才乘贴图 A，`alphaMode = BLEND`
    // 的材质因此丢掉全部透明度：TransmissionOrderTest 顶行橙色方块把 α 符号的
    // 透明洞填成了实心。BLEND 不能用 cutoff 判断（cutoff 恒 0），所以另开一位
    // `ext_map_flags5.z`。MASK 那边保持原样：它本来就要乘 A 才能做裁剪，
    // 多乘一次会让 OPAQUE 资产的 alpha 从 1 变成贴图值（旧画面会变）。
    let base_alpha_engaged = alpha_cutoff > 0.0 || u_material.ext_map_flags5.z > 0.5;
    if u_material.params.z > 0.5 {
        let sampled = textureSample(t_base_color, s_uv, uv_bc);
        albedo = albedo * sampled.rgb;
        if base_alpha_engaged {
            surface_alpha = surface_alpha * sampled.a;
        }
    }
    // 裁剪只影响片元存活性，不改 blend/depth 管线状态：MASK 与 OPAQUE 同管线。
    if alpha_cutoff > 0.0 && surface_alpha < alpha_cutoff {
        discard;
    }
    // MDEX 槽 11 色相旋转放在底色贴图采样之后：无贴图时与原式等价，
    // 挂了 albedo 贴图且物件色为白色时贴图色相也能正常旋转（angle=0 逐位直通）。
    albedo = mdex_hue_rotate(albedo, dyn_tint_hue);
    // 反照率为负会把光"减掉"，与 CPU 侧一样按 0 处理
    albedo = max(albedo, vec3<f32>(0.0));

    // KHR_materials_diffuse_transmission 的全部参数（对齐 `material_info.glsl:358-374`
    // 的 `getDiffuseTransmissionInfo`）：强度因子 + 线性颜色因子。
    // 贴图变体注入时把这两行替换成「× 贴图通道」的版本（强度取 A、颜色取 RGB）。
    //
    // 这两行是**变体注入的锚点**：主文件里它们没有任何读者，naga 会把它们
    // 整段消掉，故不含该扩展的资产拿到的代码与本扩展接入前逐字节相同。
    // `shader_variants::inject_diffuse_transmission` 在「因子 > 0」的变体里
    // 才在三处注入算法（正面让位 / 背面辐照 / 背面 BtDF）。为什么不做成
    // `if dt_factor > 0.0` 的常驻分支：fs 里多一段算术，驱动的指令重排就会
    // 让**无关资产**也差 2 像素 1 LSB（实测），那是零迁移无法接受的。
    let dt_factor = u_material.diffuse_transmission.x;
    let dt_color = u_material.diffuse_transmission.yzw;
    // B2 锚点：回反射强度（借 `pbr_extras7.y`，那一组只有 x 有用）。
    // 主文件里没有读者，naga 会把这一行整段消掉 —— 不含该扩展的资产
    // 拿到的代码与本扩展接入前逐字节相同（零迁移由构造成立）。
    let rr_mix = u_material.pbr_extras7.y;

    // KHR_materials_unlit（pbr_extras6.w = 1）：跳过全部光照，直接输出 base color。
    // 规范要求 unlit 材质忽略 occlusion / normal / emissive / 环境与阴影，
    // 所以这里放在法线贴图之前返回，保证它一次光照计算都不做。
    // alpha 仍走 surface_alpha，BLEND 的混合照旧。
    if u_material.pbr_extras6.w > 0.5 {
        return vec4<f32>(albedo + burn_glow, surface_alpha);
    }

    // 自发光贴图采样提前到光照之前（原在 lit 项前），供下面的 asset3d 风格基色
    // 渗色使用；未挂贴图（params2.w = 0）时一次都不采，与原先等价。
    // 扩展 S4-A：自发光贴图是乘性贡献（glTF 语义），未挂时乘 vec3(1) → 与纯标量路径等价。
    // emissive A 遮罩：emissive.a > 0.5 时把贴图 alpha 乘进 RGB（alpha 走线性 A 通道，
    // 不受 sRGB 转换影响）；emissive.a = 0 时忽略 alpha → 与旧着色器逐像素一致。
    var emissive_map_term = vec3<f32>(1.0);
    if u_material.params2.w > 0.5 {
        let etex = textureSample(t_emissive_map, s_uv, uv_em);
        let mask = select(1.0, etex.a, u_material.emissive.a > 0.5);
        emissive_map_term = etex.rgb * mask;
    }
    // 自发光/透射合成增强（asset3d viewport 风格）：把自发光颜色渗进基色
    // `albedo = mix(albedo, emissive, blend)`，近似「煤火照亮周围」。
    // 仅场景显式开启（emissive_composite.x > 0）且挂了自发光贴图时生效；
    // 缺省 0 时整段跳过 → 旧场景逐像素一致。
    if u_camera.emissive_composite.x > 0.0 && u_material.params2.w > 0.5 {
        let em_albedo = max(u_material.emissive.rgb * emissive_map_term * dyn_emissive
            * max(u_material.pbr_extras4.z, 0.0), vec3<f32>(0.0));
        albedo = mix(albedo, em_albedo, clamp(u_camera.emissive_composite.x, 0.0, 1.0));
    }

    // 扩展二十一：切线空间法线贴图 → 世界空间法线。
    // 未挂贴图（params2.x = 0）时直接沿用几何法线，与扩展十一完全一致。
    var n = geometric_n;
    if u_material.params2.x > 0.5 {
        let tbn = tangent_basis(geometric_n, in.world_tangent, in.tangent_handedness);
        // 线性纹理：采样值直接是 [-1,1] 的法线分量，正好用 *2-1 还原。
        // 视差开启时这里用偏移后的 uv；关闭时 uv_parallax == uv_tiled，逐像素一致。
        let sampled = textureSample(t_normal_map, s_uv, uv_nm).xyz * 2.0 - 1.0;
        // normalTexture.scale：只缩放**切线 XY**，Z 不动（规范式
        // `normalize(vec3(n.xy * scale, n.z))`）。缺省 1.0 → 乘法精确恒等。
        let tangent_xy = sampled.xy * u_material.surface_scale.x;
        // Z 分量至少留一点正值，防止贴图误差把法线翻到表面背面
        let tangent_normal = vec3<f32>(tangent_xy, max(sampled.z, 0.05));
        n = normalize(tbn * tangent_normal);
    }

    var metallic_scalar = clamp(dyn_metallic, 0.0, 1.0);
    // 粗糙度贴图（线性，取 G 通道）；glTF 的 metallicRoughness 合并图同时在 B 通道
    // 存金属度。合并图标志走 uv_scale.w，不新增 bind group 槽位。
    var roughness_scalar = dyn_roughness;
    let has_roughness_map = u_material.params2.y > 0.5;
    let has_metallic_map = u_material.uv_scale.w > 0.5;
    // AO 合并（uv_scale.z）：AO 与粗糙度是同一张 ORM 图（R=AO、G=roughness、B=metallic），
    // 复用下面那次 packed 采样读 .r，省掉 b5 的第二次采样。
    let ao_is_packed = u_material.uv_scale.z > 0.5;
    var ao = 1.0;
    if has_roughness_map || has_metallic_map {
        let packed = textureSample(t_roughness_map, s_uv, uv_mr);
        if has_metallic_map {
            metallic_scalar = clamp(metallic_scalar * packed.b, 0.0, 1.0);
        }
        if has_roughness_map {
            roughness_scalar = roughness_scalar * packed.g;
        }
        // 同一张图：R 通道就是 AO，一次采样三用途。
        // `occlusionTexture.strength` 对合并 / 独立两条路径**一视同仁** ——
        // 它是材质属性，与 AO 存在哪张贴图无关。strength 缺省 1.0 时
        // `mix(1, ao, 1) == ao`（精确），旧资产读数不变。
        if ao_is_packed {
            ao = mix(1.0, clamp(packed.r, 0.0, 1.0), u_material.surface_scale.y);
        }
    }
    let metallic = metallic_scalar;
    let roughness = clamp(roughness_scalar, MIN_ROUGHNESS, 1.0);
    // AO 贴图（线性，取 R 通道）：只衰减环境光，直接光由阴影负责，
    // 否则 AO 与阴影会重复压暗、接触处出现脏黑边。
    // 独立 AO 图才采样 b5；合并图已在上面从 packed.r 取到，这里一次都不碰 b5。
    if u_material.params2.z > 0.5 && !ao_is_packed {
        // `strength` 语义是 `mix(1.0, sample, strength)`：0 = 完全不遮蔽、
        // 1 = 按贴图（缺省）。先前直接取样本值，等于把 strength 硬钉死成 1。
        let occl = clamp(textureSample(t_occlusion_map, s_uv, uv_ao).r, 0.0, 1.0);
        ao = mix(1.0, occl, u_material.surface_scale.y);
    }

    let ndl = clamp(dot(n, l), 0.0, 1.0);
    // n·v 掠射时留极小正数防除零；G 项在掠射本来就趋于 0，不会因此爆亮
    let ndv = max(clamp(dot(n, v), 0.0, 1.0), 1e-4);
    let ndh = clamp(dot(n, h), 0.0, 1.0);
    let vdh = clamp(dot(v, h), 0.0, 1.0);

    // 绝缘体 F0 由材质 IOR 推导（缺省 1.5 → 0.04），金属用 base color 染色；
    // KHR_materials_specular 调整绝缘体 F0（缺省 factor=1,color=白 → 零迁移）。
    let spec_factor = u_material.pbr_extras5.x;
    // 参考 material_info.glsl:280：`f0_dielectric = min(f0 * specularColorFactor * tex, 1)`。
    // 因子本身允许 > 1（SpecularSilkPouf 是 [10,0.6,0]），所以这里只挡负值，
    // 钳到 1 交给 `dielectric_f0_base` 的 min —— 与参考同一个乘法顺序。
    let spec_color = max(u_material.pbr_extras5.yzw, vec3<f32>(0.0));
    let mat_ior = clamp(u_material.pbr_extras2.x, 1.0, 3.0);
    let ior_f0 = pow((mat_ior - 1.0) / (mat_ior + 1.0), 2.0);
    let dielectric_f0_base = min(vec3<f32>(ior_f0) * spec_color, vec3<f32>(1.0));
    let dielectric_f0 = dielectric_f0_base * spec_factor;
    let f0 = mix(dielectric_f0, albedo, metallic);
    // 掠射上限：介质随 specularWeight 缩（factor=0 → 整条曲线为 0），金属恒 1。
    let f90 = mix(vec3<f32>(spec_factor), vec3<f32>(1.0), metallic);
    let f = fresnel_schlick_f90(vdh, f0, f90);
    let d = distribution_ggx(ndh, roughness);
    // Smith 联合可见项：V = G/(4·(n·v)·(n·l))，镜面 = D·V·F（对齐参考 BRDF_specularGGX）。
    let vis = geometry_smith(ndv, ndl, roughness);

    // 背面（n·l ≤ 0）直接给零，否则 V 在 n·l→0 时趋于 ∞ 会把 0·inf 变成 NaN
    var spec_dv = d * vis;
    var specular = vec3<f32>(0.0);
    if ndl > 0.0 {
        specular = f * spec_dv;
    }
    var kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    var diffuse = kd * albedo / PI;

    // PBR-6 各向异性（对齐 glTF-Sample-Renderer material_info.glsl + brdf.glsl + ibl.glsl）：
    //   ① 切线基 t 由 mesh TANGENT 按 aniso_dir 旋转，副切线 b = cross(geometric_n, t)；
    //   ② 参数化 at = mix(α, 1, aniso²), ab = clamp(α, 0.001, 1)，α = roughness²；
    //   ③ 直射走 D_GGX_anisotropic·V_GGX_anisotropic，IBL 沿 aniso_b 弯曲法线（bend⁴）。
    // 放在 ndl > 0 之外：背光面仍需 aniso_b / aniso_strength 驱动 IBL 各向异性。
    var aniso_strength = 0.0;
    var aniso_b = geometric_n;
    if u_material.pbr_extras.z > 0.0 {
        // 切线基与法线贴图同源：用导入期按 UV 补算的 mesh TANGENT。
        // 不用屏幕导数 —— `dpdx` 给的切线随视角/像素位置变化，各向异性轴向
        // 会跟着漂，且与法线贴图用的那套基不一致。
        let tbn0 = tangent_basis(geometric_n, in.world_tangent, in.tangent_handedness);
        let t0 = tbn0[0];
        let bitan0 = tbn0[1];
        // KHR_materials_anisotropy.anisotropyRotation：绕法线旋转切线基。
        let ang = u_material.pbr_extras4.w;
        // 方向单位向量：无贴图时由旋转角给出（等价于把 (1,0) 转过 ang）。
        // 挂了 anisotropyTexture 时，变体注入把它换成贴图的 (rg*2-1) 再转 ang，
        // 并按规范用贴图 B 通道调制强度。
        let aniso_dir = vec2<f32>(cos(ang), sin(ang));
        let aniso = clamp(u_material.pbr_extras.z, 0.0, 1.0);
        let t_raw = t0 * aniso_dir.x + bitan0 * aniso_dir.y;
        let t = select(normalize(t_raw), t0, length(t_raw) < 1e-5);
        // 规范 material_info.glsl:458：anisotropicB = cross(ng, anisotropicT)。
        let b_raw = cross(geometric_n, t);
        let bitan = select(normalize(b_raw), bitan0, length(b_raw) < 1e-5);
        aniso_strength = aniso;
        aniso_b = bitan;
        if ndl > 0.0 && aniso > 0.0 {
            let alpha_r = roughness * roughness;
            let at = mix(alpha_r, 1.0, aniso * aniso);
            let ab_r = clamp(alpha_r, 0.001, 1.0);
            let ndh_a = clamp(dot(n, h), 0.001, 1.0);
            let da = distribution_ggx_aniso(ndh_a, dot(t, h), dot(bitan, h), at, ab_r);
            let va = visibility_ggx_aniso(
                ndl,
                ndv,
                dot(bitan, v),
                dot(t, v),
                dot(t, l),
                dot(bitan, l),
                at,
                ab_r,
            );
            spec_dv = da * va;
            specular = f * spec_dv;
        }
    }
    // KHR_materials_iridescence：薄膜干涉彩色高光。对齐 glTF-Sample-Renderer
    // pbr.frag:585-587：算出 iridescenceFresnel 后**替换**基础层菲涅尔重算 BRDF，
    // 再按 factor mix 回去（替换语义，不是叠加 —— 叠加会让镜面能量翻倍）。
    // 厚度 <= 0 时 factor 归零（无薄膜就无干涉）。
    var irid_factor = 0.0;
    var irid_thick = 0.0;
    if u_material.pbr_extras6.x > 0.0 {
        let thick = clamp(u_material.pbr_extras6.z, 0.0, 1e4);
        irid_thick = thick;
        irid_factor = select(clamp(u_material.pbr_extras6.x, 0.0, 1.0), 0.0, thick <= 0.0);
    }
    if irid_factor > 0.0 && ndl > 0.0 {
        let irid_ior = clamp(u_material.pbr_extras6.y, 1.0, 3.0);
        let thick = irid_thick;
        // 介质与金属各算一份：基础层 F0 不同（iorF0·sw·specColor vs albedo）。
        let irid_f_diel = eval_iridescence(1.0, irid_ior, ndv, thick, dielectric_f0);
        let irid_f_metal = eval_iridescence(1.0, irid_ior, ndv, thick, albedo);
        // 薄膜分支的 BRDF：镜面 = iridF·D·V（继承各向异性 spec_dv）；介质漫反射按 rgb_mix 让位。
        let spec_irid = mix(irid_f_diel, irid_f_metal, metallic) * spec_dv;
        let a_max = max(irid_f_diel.x, max(irid_f_diel.y, irid_f_diel.z));
        let diff_irid = (1.0 - a_max) * (1.0 - metallic) * albedo / PI;
        // 替换语义：按 factor 在「基础 BRDF」与「薄膜 BRDF」之间 mix。
        diffuse = mix(diffuse, diff_irid, irid_factor);
        specular = mix(specular, spec_irid, irid_factor);
    }
    // PBR-8 sheen：布料掠射角绒感，加在漫反射上。对齐 glTF-Sample-Renderer：
    // `sheenColorFactor` 是 RGB（颜色即强度），逐通道乘 Charlie·V_Sheen。
    // 颜色在 pbr_extras2.yzw（连续），粗糙度挪到 scatter_color.w。
    if u_material.pbr_extras2.y + u_material.pbr_extras2.z + u_material.pbr_extras2.w > 0.0 {
        let sheen_r = clamp(u_material.scatter_color.w, 0.0, 1.0);
        let sh = sheen_brdf(ndv, ndl, ndh, sheen_r);
        let sheen_color = u_material.pbr_extras2.yzw;
        // 直射路径的 albedoSheenScaling（参考 pbr.frag:516-651）：
        // `min(1-max3(sheenColor)*E(NdotV), 1-max3(sheenColor)*E(NdotL))` 只压**底色**
        // BRDF，随后 `l_sheen` 原样加上（sheen 项自身不受 scaling）。
        let sheen_max = max(sheen_color.x, max(sheen_color.y, sheen_color.z));
        let sheen_e = min(sheen_e_lut(ndv, sheen_r), sheen_e_lut(ndl, sheen_r));
        let l_scale = clamp(1.0 - sheen_max * sheen_e, 0.0, 1.0);
        diffuse = diffuse * l_scale;
        specular = specular * l_scale;
        diffuse = diffuse + sheen_color * sh;
    }
    // PBR-5 clearcoat（对齐 glTF-Sample-Renderer material_info.glsl + pbr.frag）：
    //   ① F0 = ((ior - 1) / (ior + 1))² 由材质 IOR 推导（缺省 1.5 → 0.04）；
    //   ② 默认法线为几何法线 geometric_n（挂 clearcoatNormalTexture 时由变体注入扰动）；
    //   ③ 权重 cc_weight = cc_factor · F_Schlick(cc_f0, 1.0, cc_ndv)，统一驱动直射替换、
    //      IBL 替换与自发光衰减。放在 ndl > 0 之外：背光面仍有 IBL 清漆和自发光衰减。
    var cc_weight = 0.0;
    var cc_r = 0.07;
    var cc_n = geometric_n;
    var cc_direct = vec3<f32>(0.0);
    if u_material.pbr_extras.x > 0.0 {
        let cc_factor = clamp(u_material.pbr_extras.x, 0.0, 1.0);
        let cc_r_val = clamp(u_material.pbr_extras.y, 0.07, 1.0);
        cc_r = cc_r_val;
        // 清漆层法线：默认与几何法线一致。挂了 clearcoatNormalTexture 时变体
        // 注入会用切线基与 surface_scale.z 扰动它 —— 只影响清漆叶，不碰底材法线。
        let cc_n_val = geometric_n;
        cc_n = cc_n_val;
        let cc_ndv = max(clamp(dot(cc_n, v), 0.0, 1.0), 1e-4);
        let cc_ior = clamp(u_material.pbr_extras2.x, 1.0, 3.0);
        let cc_f0 = pow((cc_ior - 1.0) / (cc_ior + 1.0), 2.0);
        let cc_fresnel = cc_f0 + (1.0 - cc_f0) * pow(1.0 - cc_ndv, 5.0);
        cc_weight = cc_factor * cc_fresnel;
        let cc_ndl = clamp(dot(cc_n, l), 0.0, 1.0);
        if cc_ndl > 0.0 {
            let cc_ndh = clamp(dot(cc_n, h), 0.0, 1.0);
            let cc = clearcoat_specular(cc_r, cc_ndv, cc_ndl, cc_ndh);
            cc_direct = vec3<f32>(cc * cc_ndl);
        }
    }

    // 阶段 D：只有直接光（漫反射 + 镜面）被遮挡，环境光不衰减，
    // 否则影子会变成纯黑块、丢掉暗部层次。
    let shadow = shadow_factor(in.world_position, n);
    // 光色 / 强度语义不变：light_color.rgb 是线性颜色，.w 是强度乘数
    let radiance = u_camera.light_color.rgb * u_camera.light_color.w;
    // 镜面透射的最终强度（含 transmissionTexture）。IBL 段里算了但只在那个块内可见，
    // 漫透射要拿它做「镜面透射优先」的互斥，所以提到块外。
    // 采样点不动：没有 IBL 或没开透射时它保持 0，与「未实现该扩展」等价。
    var transmission_strength = 0.0;

    // 环境光：场景写了 environment 段就走 IBL，否则退回常数 ambient（老场景画面不变）
    var ambient_term = albedo * u_camera.ambient.rgb;
    if u_camera.env_horizon.w > 0.5 {
        // 漫反射 IBL：辐照度 E(n) × albedo / π，金属没有漫反射
        var irradiance = env_irradiance(n);
        // PBR-4：SH9 在高频环境下会过冲，钳制到解析天空的平均值上界。
        if u_camera.pbr_improve.w > 0.0 {
            let bound = env_average() * 1.5;
            irradiance = mix(irradiance, min(irradiance, bound), u_camera.pbr_improve.w);
        }
        var diffuse_shape = 1.0;
        // PBR-2：Burley 漫反射形状修正（需要 n·l，环境光用 n·v 近似）。
        if u_camera.pbr_improve.y > 0.0 {
            diffuse_shape = mix(1.0, burley_diffuse_factor(ndv, ndv, roughness),
                u_camera.pbr_improve.y);
        }
        let diffuse_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;
        // 镜面 IBL：各向异性启用时按参考 getIBLRadianceAnisotropy 沿 aniso_b 弯曲法线（bend⁴），
        // 粗糙表面再把反射方向按 roughness² 拉向法线。
        var ibl_n = n;
        if aniso_strength > 0.0 {
            let aniso_tan = cross(aniso_b, v);
            let aniso_norm = cross(aniso_tan, aniso_b);
            let bend = 1.0 - aniso_strength * (1.0 - roughness);
            let bend4 = bend * bend * bend * bend;
            let bent_raw = mix(aniso_norm, n, bend4);
            ibl_n = select(normalize(bent_raw), n, length(bent_raw) < 1e-5);
        }
        let reflect_dir = reflect(-v, ibl_n);
        var dominant = mix(reflect_dir, ibl_n, roughness * roughness);
        dominant = select(normalize(dominant), ibl_n, length(dominant) < 1e-4);
        var ab = env_brdf(roughness, ndv);
        // PBR-3：精确 Split-Sum 拟合替代 Karis 移动近似（掠射角更准）。
        // 配了探针时 `env_brdf` 已经返回**参考 LUT 的数值积分值**，比任何拟合都准，
        // 再混一次拟合只会把它拉偏 —— 所以这条 override 只在解析路径上生效。
        if u_camera.pbr_improve.z > 0.0 && u_camera.env_probe.x < 0.5 {
            ab = mix(ab, env_brdf_precise(roughness, ndv), u_camera.pbr_improve.z);
        }
        // 扩展二十三：配了 HDR 探针就按粗糙度取预滤波 mip 层，否则维持解析天空。
        // 分支条件是 uniform 常量，同一次 draw 内所有像素走同一条路径，没有散度代价。
        var env_specular = env_radiance(dominant, roughness);
        if u_camera.env_probe.x > 0.5 {
            env_specular = probe_specular(reflect_dir, roughness, in.world_position);
        }
        // G4-P3：平面反射按 intensity 混合到镜面 IBL 上（反射 pass 自身关掉此项防递归）。
        if u_camera.planar_meta.x > 0.5 {
            env_specular = mix(env_specular,
                planar_specular(in.world_position, roughness, n), 0.5);
        }
        // KHR_materials_specular 的 weight 整体乘在 IBL 镜面上（对齐参考
        // getIBLGGXFresnel 的 `specularWeight * (...)`），factor=0 时 IBL 镜面精确为 0。
        // f0_ibl 取未乘 spec_factor 的介质基底 F0，避免 spec_factor 在 0<sw<1 时二次相乘。
        let spec_weight_ibl = mix(spec_factor, 1.0, metallic);
        let f0_ibl = mix(dielectric_f0_base, albedo, metallic);
        // IBL 菲涅尔 —— 对齐参考 getIBLGGXFresnel（Fdez-Agüera 2019）：
        //   kS     = F0 + (max(1-r, F0) - F0)·(1-NdV)^5   粗糙度相关的掠射色漂
        //   FssEss = sw · (kS·A + B)                      单散射
        //   FmsEms = Ems·FssEss·F_avg / (1 - F_avg·Ems)   多散射（缺省开启，pbr_improve.x=1）
        let k_s = f0_ibl + (max(vec3<f32>(1.0 - roughness), f0_ibl) - f0_ibl) * pow(1.0 - ndv, 5.0);
        var f_ibl = (k_s * ab.x + ab.y) * spec_weight_ibl;
        // PBR-1：多散射能量补偿，把 GGX 高粗糙度丢失的能量逐通道回补到镜面菲涅尔。
        if u_camera.pbr_improve.x > 0.0 {
            let fms_ems = multiscatter_fms_ems(ab, f0_ibl, spec_weight_ibl, f_ibl);
            f_ibl = f_ibl + fms_ems * u_camera.pbr_improve.x;
        }
        var specular_ibl = env_specular * f_ibl;
        // KHR_materials_iridescence 的 IBL 分支（对齐参考 pbr.frag:416, 419-420）：
        // 基础介质漫反射按 (1 - f_ibl) 让位（等价 mix(diffuse_ibl, spec, f_ibl)），
        // 薄膜启用时用 eval_iridescence 替换菲涅尔重算镜面、漫反射按 rgb_mix 让位。
        var diffuse_ibl_irid = diffuse_ibl * max(vec3<f32>(1.0) - f_ibl, vec3<f32>(0.0));
        if irid_factor > 0.0 {
            let irid_ior = clamp(u_material.pbr_extras6.y, 1.0, 3.0);
            let thick = irid_thick;
            let irid_f_diel = eval_iridescence(1.0, irid_ior, ndv, thick, dielectric_f0);
            let irid_f_metal = eval_iridescence(1.0, irid_ior, ndv, thick, albedo);
            let spec_irid_ibl = mix(irid_f_diel, irid_f_metal, metallic) * env_specular;
            let a_max = max(irid_f_diel.x, max(irid_f_diel.y, irid_f_diel.z));
            diffuse_ibl_irid = mix(diffuse_ibl_irid, (1.0 - a_max) * diffuse_ibl, irid_factor);
            specular_ibl = mix(specular_ibl, spec_irid_ibl, irid_factor);
        }
        // G4-P4 掠射增强：按 (1-n·v)² 放大掠射角镜面项（水面 / 金属边缘）。
        // 0 = 关闭，逐像素与旧版一致。
        if u_camera.reflection_enhance.y > 0.0 {
            let grazing = 1.0 - clamp(ndv, 0.0, 1.0);
            specular_ibl = specular_ibl * (1.0 + u_camera.reflection_enhance.y * grazing * grazing);
        }
        ambient_term = (diffuse_ibl_irid + specular_ibl) * u_camera.env_zenith.w;
        // B 级完全版 transmission：屏幕空间折射 + 双界面 + Beer-Lambert 吸收 + 色散。
        // PBR-7 原始环境近似版在 dispersion=0 且无 snapshot 时仍保留（零迁移）。
        if u_material.pbr_extras.w > 0.0 {
            let ior = clamp(u_material.pbr_extras2.x, 1.0, 3.0);
            // KHR_texture_transform 同样作用于透射贴图（槽位 UV_SLOT_TRANSMISSION）。
            let uv_trans = slot_uv(in.uv, UV_SLOT_TRANSMISSION);
            let strength = clamp(u_material.pbr_extras.w
                * ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, uv_trans), 0.0, 1.0);
            transmission_strength = strength;
            let material_thickness = clamp(u_material.pbr_extras3.x, 0.0, 1e4);
            let atten_color = clamp(u_material.pbr_extras3.yzw, vec3<f32>(0.0), vec3<f32>(1.0));
            let atten_dist = u_material.pbr_extras4.x;
            let dispersion = max(u_material.pbr_extras4.y, 0.0);

            // 厚度口径对齐 glTF-Sample-Renderer `getVolumeTransmissionRay`：
            // 只用 `thicknessFactor × thicknessTexture.g`（0 = 薄壁，射线长度 0），
            // **不**用 backface pass 测得的实际壁厚覆盖 —— 参考渲染器没有这条路径，
            // 覆盖后 `attenuationDistance` 很小的玻璃会被指数压成纯色（GlassHurricane）。
            let refr_thickness = material_thickness;
            // `getVolumeTransmissionRay` 的 modelScale：节点世界矩阵三列长度。
            // 顶点已把矩阵烘进 world_position，故由 `u_material.model_scale` 带进来。
            let ms = u_material.model_scale.xyz;
            let ms_is_identity = all(ms == vec3<f32>(1.0));
            // 体积折射射线投影（对齐 glTF-Sample-Renderer）。粗糙透射选 mip：
            // 参考 `ibl.glsl:71` 的 `log2(u_TransmissionFramebufferSize.x) * applyIorToRoughness(roughness, ior)`，
            // `applyIorToRoughness` 见 `functions.glsl:84` = `roughness * clamp(ior*2-2, 0, 1)`。
            // 旧实现用 `roughness * 3` 当 lod：`roughness` 已被 `metallicRoughnessTexture.g`
            // 调制，本资产 logo 处 G≈0.76 → lod 2.35，把内筒细节整片糊掉（logo 变黑）。
            // 参考的系数是 `log2(snapshot 宽)`，256 宽 → 8，640 宽 → 9.32，
            // 与「层数-1」同量级但不等于硬编码 3 —— 必须按实际尺寸算。
            //
            // **等效分辨率补偿**（`-fb_lod_offset`）：参考的 `opaqueFramebuffer` 是
            // 定死的 1024²，而这里的 snapshot 是窗口尺寸（640×360）。lod 是归一化
            // 倍率，落到纹理上代表「宽 / 2^lod」像素的模糊尺度：
            //   参考 lod=1 → 采 512 宽；这里 lod=1 → 只采 320 宽。
            // 同样的 lod 在这放大一倍模糊，所以先减掉 `log2(1024/640)=0.678`
            // 把两边换算到同一物理尺度，再夹到可用层数（`SNAPSHOT_MIP_LEVELS-1`）。
            let fb_lod_max = log2(max(f32(textureDimensions(scene_color_tex).x), 2.0));
            // 参考侧的 env 输入尺寸（`renderer.js:123-124`）恒为 1024。
            let fb_lod_offset = log2(1024.0) - fb_lod_max;
            let trans_lod = clamp(
                fb_lod_max * roughness * clamp(ior * 2.0 - 2.0, 0.0, 1.0) - fb_lod_offset,
                0.0,
                3.0); // SNAPSHOT_MIP_LEVELS - 1，由契约测试钉住
            var transmitted = vec3<f32>(0.0);
            if dispersion > 0.0 {
                // B-4 色散：RGB 三个 IOR 分别走各自的折射射线。
                let spread = dispersion * 0.025 * (ior - 1.0);
                let r_uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior - spread, ms), vec2<f32>(0.001), vec2<f32>(0.999));
                let g_uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior, ms), vec2<f32>(0.001), vec2<f32>(0.999));
                let b_uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior + spread, ms), vec2<f32>(0.001), vec2<f32>(0.999));
                transmitted = vec3<f32>(
                    textureSampleLevel(scene_color_tex, s_transmission, r_uv, trans_lod).r,
                    textureSampleLevel(scene_color_tex, s_transmission, g_uv, trans_lod).g,
                    textureSampleLevel(scene_color_tex, s_transmission, b_uv, trans_lod).b,
                );
            } else {
                let uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior, ms), vec2<f32>(0.001), vec2<f32>(0.999));
                transmitted = textureSampleLevel(scene_color_tex, s_transmission, uv, trans_lod).rgb;
            }

            // B-3 Beer-Lambert 体积吸收 —— 对齐 glTF-Sample-Renderer applyVolumeAttenuation：
            // attDist==0 不衰减；否则 pow(attenColor, rayLength/attDist)。
            // attenColor 语义是「透过 1 个衰减距离后的剩余」（pow 基数），不是吸收系数。
            //
            // rayLength 必须与折射射线同一口径：`ibl.glsl::getIBLVolumeRefraction` 用
            // `length(getVolumeTransmissionRay(...))`，即
            // `length(normalize(refract(-v, n, 1/ior)) * thickness * modelScale)`（逐分量）。
            // 色散时参考取 blue 分支的射线长度（`ibl.glsl:93-95` 的 TODO 注释）。
            // 恒等 modelScale 时 select 退回标量 thickness，与旧实现逐位一致。
            let ray_ior = ior + dispersion * 0.025 * (ior - 1.0);
            let volume_dir = refract(-v, normalize(n), 1.0 / ray_ior);
            let volume_unit = select(vec3<f32>(0.0), normalize(volume_dir), length(volume_dir) > 1e-6);
            let volume_ray = volume_unit * refr_thickness * ms;
            let ray_len = select(length(volume_ray), refr_thickness, ms_is_identity);
            let absorb = select(vec3<f32>(1.0),
                pow(atten_color, vec3<f32>(ray_len / atten_dist)),
                atten_dist > 0.0);
            transmitted = transmitted * absorb;

            // 透射材质：对齐参考 pbr.frag:399 与 431-433：
            //   ① `f_diffuse` 按 transmissionFactor 换成 getIBLVolumeRefraction（末尾乘 baseColor）；
            //   ② 只替换**漫反射**部分，镜面 IBL 仍按 Fresnel `mix(f_diffuse, f_specular, F)` 保留
            //      —— 整体覆盖 ambient_term 会把菲涅尔反射（及虹彩）一起抹掉，底色很暗的
            //      镜片（SunglassesKhronos）就变成纯黑。
            // 参考 pbr.frag:399/433 的顺序是 mix(f_diffuse, trans, T) 再与 f_specular 按 F 混合，
            // 即透射项同样要让出菲涅尔反射那份能量（× (1 - f_ibl)）。
            // 对齐参考 pbr.frag:367-456 的 IBL 合成：
            //   f_diffuse = mix(getDiffuseLight(n)*baseColor, transmitted*baseColor, T)
            //   f_metal   = getIBLGGXFresnel(baseColor, 1.0) * env_spec
            //   f_diel    = mix(f_diffuse, env_spec, getIBLGGXFresnel(f0_dielectric, specWeight))
            //   color     = mix(f_diel, f_metal, metallic)
            let k_s_metal = albedo + (max(vec3<f32>(1.0 - roughness), albedo) - albedo) * pow(1.0 - ndv, 5.0);
            var f_metal = k_s_metal * ab.x + ab.y;
            if u_camera.pbr_improve.x > 0.0 {
                f_metal = f_metal + multiscatter_fms_ems(ab, albedo, 1.0, f_metal) * u_camera.pbr_improve.x;
            }
            let k_s_diel = dielectric_f0_base
                + (max(vec3<f32>(1.0 - roughness), dielectric_f0_base) - dielectric_f0_base)
                    * pow(1.0 - ndv, 5.0);
            var f_diel = (k_s_diel * ab.x + ab.y) * spec_factor;
            if u_camera.pbr_improve.x > 0.0 {
                f_diel = f_diel
                    + multiscatter_fms_ems(ab, dielectric_f0_base, spec_factor, f_diel)
                        * u_camera.pbr_improve.x;
            }
            let f_diffuse_base = mix(diffuse_ibl, transmitted * albedo, strength);
            var diel_brdf = mix(f_diffuse_base, env_specular, f_diel);
            var metal_brdf = env_specular * f_metal;
            // KHR_materials_iridescence × KHR_materials_transmission（参考 pbr.frag:419-420）：
            // 虹彩是在**把透射折进 f_diffuse 之后**才 mix 的 —— 薄膜菲涅尔既改金属的
            // 镜面权重，也改介质叶 `rgb_mix(f_diffuse, f_specular, F)` 的逐通道权重。
            // 少了这一步，上面 2196-2206 算好的虹彩会被这里的重算整块覆盖，
            // 虹彩透射材质（IridescenceSuzanne 的中/右两只头）因此丢掉全部彩色。
            if irid_factor > 0.0 {
                let irid_ior = clamp(u_material.pbr_extras6.y, 1.0, 3.0);
                let thick = irid_thick;
                let irid_f_diel = eval_iridescence(1.0, irid_ior, ndv, thick, dielectric_f0);
                let irid_f_metal = eval_iridescence(1.0, irid_ior, ndv, thick, albedo);
                // rgb_mix(a, b, c) = a·(1-c) + b·c：菲涅尔是逐通道权重，不是标量。
                let diel_irid = f_diffuse_base * (vec3<f32>(1.0) - irid_f_diel)
                    + env_specular * irid_f_diel;
                diel_brdf = mix(diel_brdf, diel_irid, irid_factor);
                metal_brdf = mix(metal_brdf, env_specular * irid_f_metal, irid_factor);
            }
            ambient_term = mix(diel_brdf, metal_brdf, metallic) * u_camera.env_zenith.w;
        }
        // KHR_materials_sheen 的 IBL 合成（参考 pbr.frag:451-457）：
        //   f_sheen = getIBLRadianceCharlie(...)
        //   albedoSheenScaling = 1 - max3(sheenColor) * E(NdotV, sheenRoughness)
        //   color = f_sheen + color * albedoSheenScaling
        // 位置在透射/虹彩等全部底层 IBL 之后、clearcoat mix 之前；紧随其后的
        // `ambient_term *= ao` 会连 f_sheen 一起压，与参考「AO 在 sheen 之后」一致。
        if u_material.pbr_extras2.y + u_material.pbr_extras2.z + u_material.pbr_extras2.w > 0.0 {
            let sheen_r = clamp(u_material.scatter_color.w, 0.0, 1.0);
            let sheen_color = u_material.pbr_extras2.yzw;
            let f_sheen = sheen_ibl(n, v, sheen_r, sheen_color) * u_camera.env_zenith.w;
            let sheen_max = max(sheen_color.x, max(sheen_color.y, sheen_color.z));
            let scaling = clamp(1.0 - sheen_max * sheen_e_lut(ndv, sheen_r), 0.0, 1.0);
            ambient_term = f_sheen + ambient_term * scaling;
        }
        // PBR-5 clearcoat IBL（对齐参考 pbr.frag:448, 458）：
        // 清漆覆盖在底层（含透射）之上、AO 之前；用清漆法线与粗糙度独立采环境并 mix 替换。
        if cc_weight > 0.0 {
            let cc_reflect = reflect(-v, cc_n);
            var cc_dom = mix(cc_reflect, cc_n, cc_r * cc_r);
            cc_dom = select(normalize(cc_dom), cc_n, length(cc_dom) < 1e-4);
            var cc_env = env_radiance(cc_dom, cc_r);
            if u_camera.env_probe.x > 0.5 {
                cc_env = probe_specular(cc_reflect, cc_r, in.world_position);
            }
            ambient_term = mix(ambient_term, cc_env * u_camera.env_zenith.w, cc_weight);
        }
    }
    // 扩展二十一：AO 只压环境光（直接光已由阴影负责），emissive 不受影响
    ambient_term = ambient_term * ao;

    // 扩展十五：局部光源（点光 / 聚光）累加。与方向光同套 BRDF，只是逐灯重算光向量，
    // 并额外乘「平滑窗衰减 × 聚光锥因子」。扩展十八 C 起，标了 `cast_shadow` 的灯
    // 还会在灯内再乘一项局部阴影因子（点光立方 6 面 / 聚光单面），其余灯保持不投影。
    let local_term = local_lighting(n, v, in.world_position, albedo, metallic, roughness, f0);

    // 自发光只加不减：不乘 n·l、不受阴影影响、不参与光照计算。
    // 贴图采样已提前到光照之前（见上），这里直接用 `emissive_map_term`。
    // 自发光/透射合成增强：`emissive_composite.y` 为额外增益（asset3d 的 `emissive * 2.0`），
    // 缺省 0 → 因子 1.0，旧行为逐像素一致。

    // KHR_materials_transmission 的直射光分支（对齐参考 pbr.frag:538-568 + 646-648）：
    //   ① 透射光穿过厚度后出射，等效于把光源平移 transmissionRay；
    //   ② BTDF = baseColor·D(|n·h|)·V(|n·l_mirror|,|n·v|)，粗糙度按 ior 缩放；
    //   ③ 体积衰减走 pow(atten, rayLen/attDist)；
    //   ④ 正面漫反射按 (1 - transmissionFactor) 让位（能量守恒）；
    //   ⑤ 透射项乘正面透射率 (1 - F(n·v))，不乘反射菲涅尔。
    // 透射强度 t 乘贴图因子（与 IBL 分支同一 ext_tex_factor）。
    // 透射强度 t 复用 IBL 分支已算好的 `transmission_strength`（含贴图因子，
    // 且 IBL 分支在前执行）；不在主 shader 里再开一个 ext_tex_factor 调用点。
    var trans_direct = vec3<f32>(0.0);
    if transmission_strength > 0.0 {
        let t_str = transmission_strength;
        // 正面漫反射让位（金属不透射）。
        diffuse = diffuse * (1.0 - t_str * (1.0 - metallic));
        if t_str > 0.0 && metallic < 1.0 {
            let ior_t = clamp(u_material.pbr_extras2.x, 1.0, 3.0);
            let thick_t = clamp(u_material.pbr_extras3.x, 0.0, 1e4);
            let atten_c = clamp(u_material.pbr_extras3.yzw, vec3<f32>(0.0), vec3<f32>(1.0));
            let atten_d = u_material.pbr_extras4.x;
            // ① 光源平移：沿折射方向走体积射线。
            // 参考 pbr.frag:541-548：`pointToLight -= getVolumeTransmissionRay(...)`，
            // 衰减用 `length(transmissionRay)`；该射线逐分量乘 modelScale。
            // 恒等缩放时 `refr_dir * thick_t * 1` 与旧表达式逐位相同。
            let refr_dir = refract(-v, n, 1.0 / ior_t);
            let transmission_ray = refr_dir * thick_t * u_material.model_scale.xyz;
            let ray_len = select(thick_t, length(transmission_ray), thick_t > 0.0);
            let l_shift = normalize(l * 100.0 - transmission_ray);
            // ② BTDF（参考 getPunctualRadianceTransmission）。
            let l_mirror = normalize(l_shift + 2.0 * n * dot(-l_shift, n));
            var h_t = l_mirror + v;
            h_t = select(normalize(h_t), n, length(h_t) <= 1e-5);
            let tr = clamp(roughness * sqrt(clamp(ior_t * 2.0 - 2.0, 0.0, 1.0)), MIN_ROUGHNESS, 1.0);
            let d_t = distribution_ggx(abs(dot(n, h_t)), tr);
            let vis_t = geometry_smith(abs(dot(n, l_mirror)), ndv, tr);
            // ③ 体积衰减（与 IBL 分支同一 pow 语义）。
            let absorb_t = select(vec3<f32>(1.0), pow(atten_c, vec3<f32>(ray_len / atten_d)), atten_d > 0.0);
            // ⑤ 正面透射率门（与漫透射同口径，不乘反射菲涅尔）。
            let transmittance = vec3<f32>(1.0) - fresnel_schlick_f90(ndv, dielectric_f0, f90);
            trans_direct = albedo * d_t * vis_t * absorb_t * t_str * transmittance * (1.0 - metallic);
        }
    }

    // PBR-5 clearcoat 替换语义（对齐参考 pbr.frag:652, 706）：
    //   l_color = mix(l_base, l_clearcoat, cc_weight)
    //   emissive *= (1 - cc_weight)
    // 底层直射项先乘 (1 - cc_weight)，lit 保留第一行锚点供漫透射/散射注入，再加 cc_direct*cc_weight。
    if cc_weight > 0.0 {
        let cc_keep = 1.0 - cc_weight;
        diffuse = diffuse * cc_keep;
        specular = specular * cc_keep;
        trans_direct = trans_direct * cc_keep;
    }

    let lit = (diffuse + specular) * radiance * ndl * shadow
        + trans_direct * radiance * shadow
        + cc_direct * cc_weight * radiance * shadow
        + local_term * (1.0 - cc_weight)
        + ambient_term
        + u_material.emissive.rgb * emissive_map_term * dyn_emissive
            * max(u_material.pbr_extras4.z, 0.0) * (1.0 - cc_weight)
            * (1.0 + u_camera.emissive_composite.y);

    // L3 场景雾：主 pass fragment 末尾按视深/高度一次 mix（覆盖不透明+半透明网格）。
    // 远处偏色：把吸收色按雾因子混进散射色，再 mix(lit, fog_color, factor)。
    // mode=0 时 factor=0 → 与旧着色器逐像素一致。
    var final_rgb = lit;
    if u_camera.fog_color.w > 0.5 {
        let fog_dist = length(u_camera.camera_pos.xyz - in.world_position);
        let factor = scene_fog_factor(fog_dist, in.world_position.y);
        if factor > 0.0 {
            let fog_tint = mix(u_camera.fog_color.rgb, u_camera.fog_extinction.rgb, factor);
            final_rgb = mix(lit, fog_tint, factor);
        }
    }

    // B6 L3 雾体积：进入体积的片元按体积权重混向散射色（局部雾，不依赖视深）。
    // count=0 时整段跳过；空场景的旧帧逐像素一致。
    if u_camera.fog_volume_count.x > 0.5 {
        let vol = fog_volume_at(in.world_position);
        if vol.w > 0.0 {
            final_rgb = mix(final_rgb, vol.rgb, vol.w);
        }
    }

    // 造边 RIM（P9）：alpha.y = 强度，z = 幂次；0 时整段跳过，旧画面逐像素一致。
    // 用自发光色作为边缘色，避免新增材质字段；只加不减，不参与雾与曝光以外的项。
    if dyn_rim > 0.0 {
        let rim_factor = edge_apply_rim(ndv, dyn_rim_power);
        final_rgb = final_rgb + u_material.emissive.rgb * rim_factor * dyn_rim
            * max(u_material.pbr_extras4.z, 0.0);
    }
    // 消融灼烧边（P10）：只加不减，不受光照与雾影响。
    final_rgb = final_rgb + burn_glow;
    // 卡通硬边（P10）：用 E9 对亮度阶梯化，保持色相（cel shading 的色阶）。
    if edge_mode == 3u {
        let lum = dot(final_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let stepped = edge_toon_coverage(lum, dyn_dissolve_soft);
        if lum > 1e-4 {
            final_rgb = final_rgb * (stepped / lum);
        }
    }

    return vec4<f32>(final_rgb, surface_alpha);
}

// B 级 backface 厚度 pass：只渲染透射物体背面，把 NDC 深度写进 R16Float。
// 正面 pass 采样同一屏幕位置的背面深度，与自身正面深度相减得到真实厚度。
@fragment
fn fs_backface_depth(in: VsOut) -> @location(0) vec4<f32> {
    let d = in.clip_position.z / max(in.clip_position.w, 1e-5);
    // r = 背面深度, g = object-id（f32 精确整数到 2^24）。
    return vec4<f32>(d, f32(in.instance_id), 0.0, 1.0);
}

// KHR_materials_unlit 掩码 pass（对齐参考渲染器的 MRT `toneMapFlag`）。
//
// 参考渲染器有两条色调映射路径（`tonemap_main.frag`）：
//   * `toneMapFlag = 2`：普通 PBR → 曝光 + 色调映射 + linearTosRGB；
//   * `toneMapFlag = 1`：unlit → **只做** linearTosRGB（不乘曝光、不做 tone map）。
// r3e 的 composite 只有一条路径，所以这里把「这个像素是 unlit」写成一张
// 全屏 R8 掩码（1 = unlit），composite 读到 1 时改走只编码不调色的分支。
//
// 写 1 还是 0 只看材质 uniform 的 `pbr_extras6.w`（KHR_materials_unlit 开关），
// 不看几何：调用方只把 unlit 批次画进这个通道，遮罩/混合状态与主通道一致。
@fragment
fn fs_unlit_mask(in: VsOut) -> @location(0) vec4<f32> {
    // 只被 unlit 批次绘入；仍按材质标志判定，非 unlit（误绑默认材质）写 0。
    let flag = select(0.0, 1.0, u_material.pbr_extras6.w > 0.5);
    return vec4<f32>(flag, flag, flag, 1.0);
}
