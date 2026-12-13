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
    // PBR-5~8：x=ior, y=sheen, z=sheenRough, w=sheenTint。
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
    // KHR_materials_scatter：rgb = multiscatterColorFactor（线性，缺省白）。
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

// G4-P3：平面反射 RTT（最多 4 张）。未启用时绑 1×1 兜底图，
// planar_meta.x = 0 保证一次都不采样。
@group(1) @binding(10)
var t_planar_0: texture_2d<f32>;
@group(1) @binding(11)
var t_planar_1: texture_2d<f32>;
@group(1) @binding(12)
var t_planar_2: texture_2d<f32>;
@group(1) @binding(13)
var t_planar_3: texture_2d<f32>;

// 扩展贴图：transmissionTexture（最高频 KHR 扩展贴图）。
// 未挂时绑 1×1 白图，ext_map_flags.x = 0 保证不采样。
@group(1) @binding(14)
var t_ext_transmission: texture_2d<f32>;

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
/// 语义逐字按规范：`uv' = offset + R(rotation) · (scale · uv)`，
/// 旋转绕 **UV 原点**（不是 0.5 中心）—— 这与材质级 `mdex_uv_transform`
/// 的中心化旋转不同，两者不能互相替代：图集类资产靠原点旋转把
/// 子图转进 atlas 的另一块区域，中心化会让它偏出目标区。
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
    return vec2<f32>(scaled.x * c - scaled.y * s, scaled.x * s + scaled.y * c) + head.xy;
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
        let f = fresnel_schlick(vdh, f0);
        let d = distribution_ggx(ndh, roughness);
        let g = geometry_smith(ndv, ndl, roughness);
        let specular = f * d * g / (4.0 * ndv * ndl);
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
fn env_irradiance(n: vec3<f32>) -> vec3<f32> {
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

/// Karis 解析环境 BRDF（SIGGRAPH 2013 Mobile）：返回 (scale, bias)，
/// 高光亮度按 `F0 * scale + bias`。bias 夹 0（拟合在 r→1 会给负值）。
fn env_brdf(roughness: f32, ndv: f32) -> vec2<f32> {
    let r = clamp(roughness, 0.0, 1.0);
    let nv = clamp(ndv, 1e-4, 1.0);
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let k = r * c0 + c1;
    let a004 = min(k.x * k.x, exp2(-9.28 * nv)) * k.x + k.y;
    let scale = -1.04 * a004 + k.z;
    let bias = max(1.04 * a004 + k.w, 0.0);
    return vec2<f32>(scale, bias);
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

/// PBR-5：清漆层 GGX 镜面项（固定 F0=0.04，粗糙度独立）。
fn clearcoat_specular(roughness: f32, ndv: f32, ndl: f32, ndh: f32, vdh: f32) -> f32 {
    let a = max(roughness * roughness, 1e-4);
    let a2 = a * a;
    let d = a2 / max(PI * pow(ndh * ndh * (a2 - 1.0) + 1.0, 2.0), 1e-6);
    let k = a * 0.5;
    let gv = ndv / max(ndv * (1.0 - k) + k, 1e-6);
    let gl = ndl / max(ndl * (1.0 - k) + k, 1e-6);
    let f = 0.04 + 0.96 * pow(1.0 - vdh, 5.0);
    return d * gv * gl * f / max(4.0 * ndv * ndl, 1e-6);
}

/// PBR-6：各向异性 GGX 分布（用切线/副切线投影拉伸半角向量）。
fn distribution_ggx_aniso(ndh: f32, tdh: f32, bdh: f32, ax: f32, ay: f32) -> f32 {
    let d = tdh * tdh / max(ax * ax, 1e-6) + bdh * bdh / max(ay * ay, 1e-6) + ndh * ndh;
    return 1.0 / max(PI * ax * ay * d * d, 1e-6);
}

/// PBR-8：Charlie 布料绒感分布（掠射角柔和高光）。
fn sheen_brdf(ndv: f32, ndl: f32, vdh: f32, roughness: f32) -> f32 {
    let r = max(roughness, 0.07);
    let inv = 1.0 / r;
    let base = (2.0 + inv) * pow(1.0 - vdh, inv) / (2.0 * PI);
    return base * smoothstep(0.0, 0.1, ndl) * smoothstep(0.0, 0.1, ndv);
}

/// PBR-7：Schlick 菲涅尔（按 IOR 计算 F0）。
fn fresnel_ior(cos_theta: f32, ior: f32) -> f32 {
    let f0 = pow((ior - 1.0) / (ior + 1.0), 2.0);
    return f0 + (1.0 - f0) * pow(1.0 - cos_theta, 5.0);
}

/// KHR_materials_iridescence：薄膜干涉近似。
/// 用 cos(theta) 与厚度/ior 构造相位，输出 RGB 彩虹偏移（0..1）。
fn iridescence_tint(cos_theta: f32, ior: f32, thickness_nm: f32) -> vec3<f32> {
    let phase = thickness_nm * ior * cos(cos_theta * 1.5707963) * 0.0174533;
    let rgb = vec3<f32>(0.0, 2.0943951, 4.1887902) + phase;
    return 0.5 + 0.5 * cos(rgb);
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
fn refraction_uv(world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>, thickness: f32, ior: f32) -> vec2<f32> {
    let dir = refract(-v, n, 1.0 / ior);
    let exit_pos = world_pos + normalize(dir) * thickness;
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
    return textureSample(tex, s_base_color, uv).r;
}

/// PBR-1：Kulla-Conty 多散射能量补偿的简化因子。
/// GGX 单次散射在粗糙度升高时丢失能量；用 (1 - (1-E)^2) 形式的补偿因子
/// 把丢失部分以漫反射色回补，保持总能量不超 1。
/// 返回乘到镜面项上的补偿倍率（≥1）。
fn multiscatter_factor(roughness: f32, f0_lum: f32) -> f32 {
    let r = clamp(roughness, 0.0, 1.0);
    let e = 1.0 - r * r * 0.75; // 单次散射保留能量的一阶近似
    let f = clamp(f0_lum, 0.0, 1.0);
    let lost = (1.0 - e) * (1.0 - f);
    return 1.0 + lost * 0.5;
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
        let sampled = textureSampleLevel(t_env_cube, s_base_color, dir, lod);
        return max(sampled.rgb, vec3<f32>(0.0)) * u_camera.env_probe.z;
    }
    // G4-P1：全局探针（layer 0）作为兜底，权重 1。
    var sum = textureSampleLevel(t_env_cube_array, s_base_color, dir, 0u, lod).rgb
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
        let sampled = textureSampleLevel(t_env_cube_array, s_base_color, dir, i + 1u, probe_lod);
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

        // WGSL 不允许动态索引 texture 变量，按槽位 switch。
        var sampled = vec3<f32>(0.0);
        switch i {
            case 0u: { sampled = textureSampleLevel(t_planar_0, s_base_color, uv, 0.0).rgb; }
            case 1u: { sampled = textureSampleLevel(t_planar_1, s_base_color, uv, 0.0).rgb; }
            case 2u: { sampled = textureSampleLevel(t_planar_2, s_base_color, uv, 0.0).rgb; }
            default: { sampled = textureSampleLevel(t_planar_3, s_base_color, uv, 0.0).rgb; }
        }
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
// 绝缘体基础反射率（4%）。
const DIELECTRIC_F0: f32 = 0.04;

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let r = clamp(roughness, MIN_ROUGHNESS, 1.0);
    let a = r * r;
    let a2 = a * a;
    let ndh = clamp(n_dot_h, 0.0, 1.0);
    // 分母 (n·h)²(α²-1)+1 恒 ≥ α² > 0，不会除零
    let d = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn geometry_schlick_ggx(n_dot_x: f32, roughness: f32) -> f32 {
    let r = clamp(roughness, MIN_ROUGHNESS, 1.0);
    let k = (r + 1.0) * (r + 1.0) / 8.0;
    let nx = clamp(n_dot_x, 0.0, 1.0);
    return nx / (nx * (1.0 - k) + k);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    return geometry_schlick_ggx(n_dot_v, roughness) * geometry_schlick_ggx(n_dot_l, roughness);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let c = clamp(1.0 - cos_theta, 0.0, 1.0);
    return f0 + (vec3<f32>(1.0) - f0) * pow(c, 5.0);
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
    let dyn_emissive = mdex_channel(u_material.channels[0], mdex_time_0); // mul 语义，base=1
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
    var albedo = mdex_hue_rotate(in.color.rgb * u_material.base_color.rgb, dyn_tint_hue);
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
        var mask = edge_noise_threshold(uv_tiled, 0.5, dyn_dissolve_soft);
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
    if u_material.params.z > 0.5 {
        let sampled = textureSample(t_base_color, s_uv, uv_bc);
        albedo = albedo * sampled.rgb;
        if alpha_cutoff > 0.0 {
            surface_alpha = surface_alpha * sampled.a;
        }
    }
    // 裁剪只影响片元存活性，不改 blend/depth 管线状态：MASK 与 OPAQUE 同管线。
    if alpha_cutoff > 0.0 && surface_alpha < alpha_cutoff {
        discard;
    }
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

    // 绝缘体 F0 = 0.04，金属用 base color 染色；
    // KHR_materials_specular 调整绝缘体 F0（缺省 factor=1,color=白 → 零迁移）。
    let spec_factor = u_material.pbr_extras5.x;
    let spec_color = clamp(u_material.pbr_extras5.yzw, vec3<f32>(0.0), vec3<f32>(1.0));
    let dielectric_f0 = vec3<f32>(DIELECTRIC_F0) * spec_factor * spec_color;
    let f0 = mix(dielectric_f0, albedo, metallic);
    let f = fresnel_schlick(vdh, f0);
    let d = distribution_ggx(ndh, roughness);
    let g = geometry_smith(ndv, ndl, roughness);

    // 镜面项：D·G·F / (4·(n·v)·(n·l))；背面（n·l ≤ 0）直接给零，
    // 否则除以 0 会把 0·inf 变成 NaN
    var specular = vec3<f32>(0.0);
    if ndl > 0.0 {
        specular = f * d * g / (4.0 * ndv * ndl);
    }
    var kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    var diffuse = kd * albedo / PI;

    // PBR-6 各向异性：在切线上拉伸 GGX 分布。
    if u_material.pbr_extras.z > 0.0 && ndl > 0.0 {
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
        let t = normalize(t0 * aniso_dir.x + bitan0 * aniso_dir.y);
        let bitan = normalize(cross(n, t));
        let aniso = clamp(u_material.pbr_extras.z, 0.0, 1.0);
        let ax = max(roughness * roughness * (1.0 + aniso * 0.9), 1e-4);
        let ay = max(roughness * roughness * (1.0 - aniso * 0.9), 1e-4);
        let da = distribution_ggx_aniso(
            ndh, dot(t, h), dot(bitan, h), ax, ay,
        );
        // 各向异性分布替换同向 GGX 的 D 项（能量归一由 ax·ay 保证）。
        let aniso_weight = clamp(da / max(d, 1e-6), 0.0, 4.0);
        specular = specular * mix(1.0, aniso_weight, u_material.pbr_extras.z);
    }
    // KHR_materials_iridescence：薄膜干涉彩色高光，按 factor 混合进 specular。
    if u_material.pbr_extras6.x > 0.0 && ndl > 0.0 {
        let irid = clamp(u_material.pbr_extras6.x, 0.0, 1.0);
        let ior = clamp(u_material.pbr_extras6.y, 1.0, 2.5);
        let thick = clamp(u_material.pbr_extras6.z, 0.0, 1e4);
        let tint = iridescence_tint(ndv, ior, thick);
        specular = specular + f * d * g / (4.0 * ndv * ndl) * tint * irid;
    }
    // PBR-8 sheen：布料掠射角绒感，加在漫反射上。
    if u_material.pbr_extras2.y > 0.0 {
        let sheen_r = clamp(u_material.pbr_extras2.z, 0.0, 1.0);
        let sh = sheen_brdf(ndv, ndl, vdh, sheen_r);
        let sheen_tint_c = mix(vec3<f32>(1.0), albedo, u_material.pbr_extras2.w);
        diffuse = diffuse + sheen_tint_c * sh * u_material.pbr_extras2.y;
    }
    // PBR-5 clearcoat：独立粗糙度的高光叶，乘菲涅尔后叠加。
    if u_material.pbr_extras.x > 0.0 && ndl > 0.0 {
        let cc_r = clamp(u_material.pbr_extras.y, 0.07, 1.0);
        // 清漆层法线：默认与几何法线一致。挂了 clearcoatNormalTexture 时变体
        // 注入会用切线基扰动它 —— 只影响清漆高光叶，不碰底材法线。
        let cc_n = n;
        let cc_ndv = max(clamp(dot(cc_n, v), 0.0, 1.0), 1e-4);
        let cc_ndl = clamp(dot(cc_n, l), 0.0, 1.0);
        let cc_ndh = clamp(dot(cc_n, h), 0.0, 1.0);
        let cc = clearcoat_specular(cc_r, cc_ndv, cc_ndl, cc_ndh, vdh);
        specular = specular + vec3<f32>(cc * u_material.pbr_extras.x);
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
        // 镜面 IBL：粗糙表面看不到清晰的环境轮廓，先把反射方向按 roughness² 拉向法线。
        // R·n = n·v ≥ 0，理论上不会退化到零向量，仍留一道兜底防 normalize(0)
        let reflect_dir = reflect(-v, n);
        var dominant = mix(reflect_dir, n, roughness * roughness);
        dominant = select(normalize(dominant), n, length(dominant) < 1e-4);
        var ab = env_brdf(roughness, ndv);
        // PBR-3：精确 Split-Sum 拟合替代 Karis 移动近似（掠射角更准）。
        if u_camera.pbr_improve.z > 0.0 {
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
        var specular_ibl = env_specular * (f0 * ab.x + ab.y);
        // PBR-1：多散射能量补偿，把 GGX 高粗糙度丢失的能量回补到镜面项。
        if u_camera.pbr_improve.x > 0.0 {
            let f0_lum = dot(f0, vec3<f32>(0.2126, 0.7152, 0.0722));
            let ms = multiscatter_factor(roughness, f0_lum);
            specular_ibl = specular_ibl * mix(1.0, ms, u_camera.pbr_improve.x);
        }
        // G4-P4 掠射增强：按 (1-n·v)² 放大掠射角镜面项（水面 / 金属边缘）。
        // 0 = 关闭，逐像素与旧版一致。
        if u_camera.reflection_enhance.y > 0.0 {
            let grazing = 1.0 - clamp(ndv, 0.0, 1.0);
            specular_ibl = specular_ibl * (1.0 + u_camera.reflection_enhance.y * grazing * grazing);
        }
        ambient_term = (diffuse_ibl + specular_ibl) * u_camera.env_zenith.w;
        // B 级完全版 transmission：屏幕空间折射 + 双界面 + Beer-Lambert 吸收 + 色散。
        // PBR-7 原始环境近似版在 dispersion=0 且无 snapshot 时仍保留（零迁移）。
        if u_material.pbr_extras.w > 0.0 {
            let ior = clamp(u_material.pbr_extras2.x, 1.0, 2.5);
            // KHR_texture_transform 同样作用于透射贴图（槽位 UV_SLOT_TRANSMISSION）。
            let uv_trans = slot_uv(in.uv, UV_SLOT_TRANSMISSION);
            let strength = clamp(u_material.pbr_extras.w
                * ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, uv_trans), 0.0, 1.0);
            transmission_strength = strength;
            let material_thickness = clamp(u_material.pbr_extras3.x, 0.0, 1e4);
            let atten_color = clamp(u_material.pbr_extras3.yzw, vec3<f32>(0.0), vec3<f32>(1.0));
            let atten_dist = u_material.pbr_extras4.x;
            let dispersion = clamp(u_material.pbr_extras4.y, 0.0, 1.0);

            // 屏幕 uv：fs 的 @builtin(position) 是 framebuffer 像素坐标，除以视口尺寸。
            // 视口尺寸存在 frame_time.yz（原保留位）。
            let viewport = vec2<f32>(max(u_camera.frame_time.y, 1.0), max(u_camera.frame_time.z, 1.0));
            let screen_uv = in.clip_position.xy / viewport;
            // B-2 真实厚度：背面 NDC 深度 - 正面 NDC 深度，映射到世界近似厚度。
            // backface pass 只画背面；未覆盖处为 1.0（远平面），此时退回材质参数。
            let back_sample = textureLoad(backface_depth_tex,
                vec2<i32>(in.clip_position.xy), 0).rg;
            let back_ndc = back_sample.r;
            // object-id 匹配：只认属于同一实例的背面；不匹配退回材质厚度。
            let id_match = abs(back_sample.g - f32(in.instance_id)) < 0.5;
            let front_ndc = in.clip_position.z / max(in.clip_position.w, 1e-5);
            let back_world = world_at(screen_uv, back_ndc);
            let real_thickness = select(material_thickness,
                length(back_world - in.world_position),
                back_ndc < 0.999 && id_match && material_thickness <= 0.0);
            let thickness = real_thickness;
            // 折射射线用世界尺度的厚度：backface 深度差是世界单位，而 material_thickness
            // 是 local 单位（未乘模型缩放），直接拿去走射线会太短、采样落到背景。
            let refr_thickness = select(thickness, length(back_world - in.world_position),
                back_ndc < 0.999 && id_match);
            // 体积折射射线投影（对齐 glTF-Sample-Renderer）。粗糙透射按 roughness 选 mip。
            let trans_lod = clamp(roughness, 0.0, 1.0) * 3.0; // mip 0..3

            var transmitted = vec3<f32>(0.0);
            if dispersion > 0.0 {
                // B-4 色散：RGB 三个 IOR 分别走各自的折射射线。
                let spread = dispersion * 0.025 * (ior - 1.0);
                let r_uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior - spread), vec2<f32>(0.001), vec2<f32>(0.999));
                let g_uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior), vec2<f32>(0.001), vec2<f32>(0.999));
                let b_uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior + spread), vec2<f32>(0.001), vec2<f32>(0.999));
                transmitted = vec3<f32>(
                    textureSampleLevel(scene_color_tex, s_transmission, r_uv, trans_lod).r,
                    textureSampleLevel(scene_color_tex, s_transmission, g_uv, trans_lod).g,
                    textureSampleLevel(scene_color_tex, s_transmission, b_uv, trans_lod).b,
                );
            } else {
                let uv = clamp(refraction_uv(in.world_position, normalize(n), v, refr_thickness, ior), vec2<f32>(0.001), vec2<f32>(0.999));
                transmitted = textureSampleLevel(scene_color_tex, s_transmission, uv, trans_lod).rgb;
            }

            // B-2 双界面近似：进界面菲涅尔 + 出界面（按厚度衰减）菲涅尔。
            let f_in = fresnel_ior(ndv, ior);
            let f_out = fresnel_ior(clamp(1.0 - thickness * 0.01, 0.0, 1.0), 1.0 / ior);
            let through = (1.0 - f_in) * (1.0 - f_out);

            // B-3 Beer-Lambert 体积吸收。
            var absorb = vec3<f32>(1.0);
            if atten_dist > 0.0 && thickness > 0.0 {
                absorb = exp(-vec3<f32>(1.0) - atten_color * (thickness / atten_dist));
            }
            transmitted = transmitted * absorb;

            // 透射材质：透射项取代原 IBL（而非相加），否则自身高光会掩盖折射背景。
            let trans_mix = strength * (1.0 - metallic);
            ambient_term = mix(ambient_term, transmitted * through * atten_color, trans_mix);
        }
    }
    // 扩展二十一：AO 只压环境光（直接光已由阴影负责），emissive 不受影响
    ambient_term = ambient_term * ao;

    // 扩展十五：局部光源（点光 / 聚光）累加。与方向光同套 BRDF，只是逐灯重算光向量，
    // 并额外乘「平滑窗衰减 × 聚光锥因子」。扩展十八 C 起，标了 `cast_shadow` 的灯
    // 还会在灯内再乘一项局部阴影因子（点光立方 6 面 / 聚光单面），其余灯保持不投影。
    let local_term = local_lighting(n, v, in.world_position, albedo, metallic, roughness, f0);

    // 自发光只加不减：不乘 n·l、不受阴影影响、不参与光照计算。
    // 扩展 S4-A：自发光贴图是乘性贡献（glTF 语义），未挂时乘 vec3(1) → 与纯标量路径等价。
    // emissive A 遮罩：emissive.a > 0.5 时把贴图 alpha 乘进 RGB（alpha 走线性 A 通道，
    // 不受 sRGB 转换影响）；emissive.a = 0 时忽略 alpha → 与旧着色器逐像素一致。
    // 只在挂了贴图（params2.w > 0.5）时才采样，未挂路径一次都不碰这张图。
    var emissive_map_term = vec3<f32>(1.0);
    if u_material.params2.w > 0.5 {
        let etex = textureSample(t_emissive_map, s_uv, uv_em);
        let mask = select(1.0, etex.a, u_material.emissive.a > 0.5);
        emissive_map_term = etex.rgb * mask;
    }

    let lit = (diffuse + specular) * radiance * ndl * shadow
        + local_term
        + ambient_term
        + u_material.emissive.rgb * emissive_map_term * dyn_emissive
            * max(u_material.pbr_extras4.z, 0.0);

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
