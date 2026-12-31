//! AIR（Asset Intermediate Representation）数据模型：引擎与工具共用的唯一真源。
//!
//! 字段口径与引擎 `AssetEntry` 对齐：右手系 +Y up +Z front、米、CCW、UV 左上原点。

use serde::{Deserialize, Serialize};

use crate::model_ext::{
    default_alpha_cutoff, default_attenuation_color, default_interpolation,
    default_iridescence_ior, default_iridescence_thickness_max, default_iridescence_thickness_min,
    default_one_f32, default_white_rgb, is_false, is_half_f32, is_linear_interpolation, is_one_f32,
    is_white_rgb, is_zero_f32, is_zero_rgb, AirNodeVisibility, AirStats, AirTrack,
};
use crate::model_extra::*;
use crate::model_v2::*;

/// AIR 结构版本。字段增删必须升版本：消费方据此拒绝未知布局。
pub const AIR_VERSION: u32 = 2;

/// 一次导入的完整产出。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirDoc {
    /// 固定为 `"air"`：文件被改名后仍能自证格式。
    pub format: String,
    pub air_version: u32,
    pub generator: String,
    pub source: AirSource,
    pub units: AirUnits,
    #[serde(default)]
    pub nodes: Vec<AirNode>,
    /// `KHR_lights_punctual` 的节点点光源（目前保留 point 类型）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<AirLight>,
    #[serde(default)]
    pub meshes: Vec<AirMesh>,
    #[serde(default)]
    pub materials: Vec<AirMaterial>,
    #[serde(default)]
    pub textures: Vec<AirTexture>,
    #[serde(default)]
    pub skins: Vec<AirSkin>,
    #[serde(default)]
    pub animations: Vec<AirAnimation>,
    /// AIR v2：morph target（按 mesh 索引）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub morph_sets: Vec<AirMorphSet>,
    /// AIR v2：表情预设（按名字驱动）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expressions: Vec<AirExpression>,
    /// AIR v2：命名表（ARKit52 / 捏脸 / 体型）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expression_presets: Vec<AirExpressionPreset>,
    /// AIR v2：morph 权重动画（与节点 TRS 动画分开）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub morph_animations: Vec<AirMorphAnimation>,
    /// AIR v2：`KHR_animation_pointer` 动画（材质颜色 / 贴图变换 / 节点可见性等）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pointer_animations: Vec<AirPointerAnimation>,
    /// 静态贴图变换（`KHR_texture_transform`），按「材质 × 槽位」记录。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texture_transforms: Vec<AirTextureTransform>,
    /// 材质透射 / 体积扩展（`KHR_materials_transmission` / `KHR_materials_volume`）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_extensions: Vec<AirMaterialExtension>,
    /// 节点初始可见性（`KHR_node_visibility`）；未出现的节点默认可见。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_visibility: Vec<AirNodeVisibility>,
    /// AIR v2：发束 / 裙摆 / 衣摆软链。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soft_chains: Vec<AirSoftChain>,
    /// AIR v2：物理碰撞胶囊。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<AirCollider>,
    /// AIR v2：换装分组。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub garment_groups: Vec<AirGarmentGroup>,
    /// AIR v2：生成器 / 口径 / 溯源。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<AirMeta>,
    /// 顶层片段通知（AIR-T01）：asset3d / anim-editor 写在 `animations[].notifies`
    /// 的条目在引擎解析期并入这里；旧包省略即为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notifies: Vec<AirClipNotify>,
    /// 位移曲线元数据（AIR-T02 预留）：旧包省略即为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motions: Vec<AirMotion>,
    #[serde(default)]
    pub stats: AirStats,
    /// 导入期发现但不足以失败的问题（缺 UV、权重超 4、贴图丢失……）。
    #[serde(default)]
    pub issues: Vec<String>,
    /// 阻断级问题：消费方按这份数据渲染必然出错（索引越界、法线/UV/权重数量与顶点
    /// 不符、权重和不为 1）。与 `issues` 分开，导出工具据此拒写盘。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// VRM 专有内容识别结果（`VRM` / `VRMC_vrm` 扩展）。
    ///
    /// `#[serde(skip)]`：**不进 AIR 落盘格式**。它是「导入期洞察」，作用域仅限本次
    /// 进程内的检查与摘要展示；AIR 文件里表达它的是 `issues` 里那几行人类可读说明。
    /// 这样加字段不需要动 `AIR_VERSION`，也不会让消费方的反序列化多一个必填项。
    #[serde(skip)]
    pub vrm: Option<crate::vrm::VrmInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirSource {
    /// 工作区相对路径。
    pub path: String,
    /// 容器格式：`fbx` / `glb` / `gltf`。
    pub container: String,
    pub bytes: u64,
    /// FBX 的原生单位（仅 FBX 有；glTF 恒为米）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_unit_meters: Option<f32>,
    /// FBX 头部声明的轴系（如 `Y` / `Z`），glTF 恒为 `Y`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_up_axis: Option<String>,
    /// FBX 的创建器字符串（`FBX SDK 2020` / `Blender 4.2`……），用于诊断轴系问题。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
}

/// 归一化后的坐标与单位约定，随数据一起走，避免消费方猜。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirUnits {
    pub meters_per_unit: f32,
    pub up_axis: String,
    pub front_axis: String,
    pub right_axis: String,
    pub uv_origin: String,
    pub winding: String,
}

impl Default for AirUnits {
    fn default() -> Self {
        Self {
            meters_per_unit: 1.0,
            up_axis: "+Y".to_string(),
            front_axis: "+Z".to_string(),
            right_axis: "+X".to_string(),
            uv_origin: "top-left".to_string(),
            winding: "ccw".to_string(),
        }
    }
}

/// `KHR_lights_punctual` 光源；位置/朝向由挂载节点决定。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirLight {
    /// 挂载它的节点下标。
    pub node: u32,
    /// 目前只保留 `point`；其他类型导入时忽略。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default = "default_light_color")]
    pub color: [f32; 3],
    #[serde(default = "default_light_intensity")]
    pub intensity: f32,
    /// 0 表示没有距离截断。
    #[serde(default)]
    pub range: f32,
    /// node 局部 -Z 方向为 spot 光方向。
    #[serde(default)]
    pub inner_cone_angle: f32,
    #[serde(default)]
    pub outer_cone_angle: f32,
}

fn default_light_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_light_intensity() -> f32 {
    1.0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirNode {
    pub index: u32,
    pub name: String,
    /// 从根拼下来的路径（`Root/Hips/Spine`），跨文件唯一，比名字可靠。
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    pub position: [f32; 3],
    /// 四元数 `(x, y, z, w)`。
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    /// 该节点挂的网格下标。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skin: Option<u32>,
}

/// 一个网格：顶点属性平铺存放，`material_parts` 划分三角形区段。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirMesh {
    pub name: String,
    /// 挂载它的节点路径（空表示场景根）。
    pub node: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// 每顶点 `COLOR_0`（线性 RGBA）；无顶点色时为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<[f32; 4]>,
    /// 三角形索引，CCW。长度恒为 3 的倍数。
    pub indices: Vec<u32>,
    pub material_parts: Vec<MaterialPart>,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    /// 每顶点 4 个关节槽位（指向 `skins[i].joints`），无法则空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<[u16; 4]>,
    /// 每顶点 4 个权重，与 `joints` 同步且和为 1。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weights: Vec<[f32; 4]>,
    /// 引用的骨骼表下标。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<u32>,
    /// 源文件里的顶点/面数（与输出不同：按角点拆分后顶点数通常更多）。
    pub source_vertex_count: u32,
    pub source_face_count: u32,
    pub source_triangle_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MaterialPart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<u32>,
    pub material_name: String,
    /// 以三角形为单位。
    pub triangle_offset: u32,
    pub triangle_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirMaterial {
    pub index: u32,
    pub name: String,
    /// 线性空间的 RGBA（不是 sRGB）。
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_color_texture: Option<u32>,
    /// 切线空间法线贴图（+Y 向上、R/G/B 编到 0..1）。没有切线属性时消费方按
    /// 屏幕空间导数自己算 TBN——AIR 不存切线，白模的几何也未必带。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_texture: Option<u32>,
    /// glTF 的打包 ORM：`G` = 粗糙度、`B` = 金属度、`R` = 遮蔽。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_roughness_texture: Option<u32>,
    /// 独立的金属度贴图（灰度），与打包 ORM 并存时**优先它**。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_texture: Option<u32>,
    /// 独立的粗糙度贴图（灰度），与打包 ORM 并存时**优先它**。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness_texture: Option<u32>,
    /// 遮蔽贴图（取 `R`），`occlusion_strength` 控制强度。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_texture: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_texture: Option<u32>,
    /// 自发光颜色（线性 RGB）。与 `emissive_texture` 相乘。
    #[serde(default)]
    pub emissive_factor: [f32; 3],
    /// 法线贴图强度：`xy * normal_scale`，1.0 为标准。
    #[serde(default = "default_texture_strength")]
    pub normal_scale: f32,
    #[serde(default = "default_texture_strength")]
    pub occlusion_strength: f32,
    #[serde(default)]
    pub double_sided: bool,
}

fn default_texture_strength() -> f32 {
    1.0
}

/// `AirTexture.slot` 的取值。字符串而不是枚举：AIR 是跨进程/跨版本的落盘格式，
/// 字符串对未知槽更宽容（旧消费方忽略即可）。
pub mod slot {
    pub const BASE_COLOR: &str = "baseColorTexture";
    pub const NORMAL: &str = "normalTexture";
    /// 打包 ORM（G 粗糙度 / B 金属度 / R 遮蔽）。
    pub const METALLIC_ROUGHNESS: &str = "metallicRoughnessTexture";
    pub const METALLIC: &str = "metallicTexture";
    pub const ROUGHNESS: &str = "roughnessTexture";
    pub const OCCLUSION: &str = "occlusionTexture";
    pub const EMISSIVE: &str = "emissiveTexture";
    pub const TRANSMISSION: &str = "transmissionTexture";
    pub const THICKNESS: &str = "thicknessTexture";
    pub const CLEARCOAT: &str = "clearcoatTexture";
    pub const CLEARCOAT_ROUGHNESS: &str = "clearcoatRoughnessTexture";
    pub const CLEARCOAT_NORMAL: &str = "clearcoatNormalTexture";
    pub const IRIDESCENCE: &str = "iridescenceTexture";
    pub const IRIDESCENCE_THICKNESS: &str = "iridescenceThicknessTexture";
    pub const ANISOTROPY: &str = "anisotropyTexture";
    pub const DIFFUSE_TRANSMISSION: &str = "diffuseTransmissionTexture";
    pub const DIFFUSE_TRANSMISSION_COLOR: &str = "diffuseTransmissionColorTexture";
    pub const RETROREFLECTION: &str = "retroreflectionTexture";
    /// 毛发专用槽（AIR `material_extensions[].hair` 的可选索引）。
    pub const HAIR_DEPTH: &str = "hairDepthTexture";
    pub const HAIR_ROOT: &str = "hairRootTexture";
    pub const HAIR_ID: &str = "hairIdTexture";
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirTexture {
    pub index: u32,
    pub name: String,
    /// 素材来源：贴图槽名（`DiffuseColor` / `baseColorTexture`）或源文件路径。
    pub slot: String,
    /// 嗅探出的 MIME（`image/png`）；嗅探失败留空。
    ///
    /// 空串时序列化省略（免得 AIR 里到处是 `"mime_type": ""`），读回必须按空串
    /// 兜底：`skip_serializing_if` 与 `default` 只写一半的话，一份「外部贴图已丢失、
    /// 嗅探不出类型」的资产会在导出回读自检时判 `missing field mime_type`，
    /// 表现为「这模型怎么都导不出来」。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// 原始编码后的字节数（不是解码后的像素量）。
    pub bytes: u64,
    /// 是否内嵌在源文件里（否则是外部贴图，可能已丢）。
    pub embedded: bool,
    /// 贴图是否随 AIR 一起携带（`embed_textures` 为真时才有）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_base64: Option<String>,
    /// 外部贴图的原始路径（未内嵌时给出线索，便于人工找回）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirSkin {
    pub index: u32,
    pub name: String,
    /// 关节 = 场景节点下标，顺序即 `joints` 槽位顺序。
    pub joints: Vec<u32>,
    /// 逆绑定矩阵（列主序 4x4），与 `joints` 一一对应。
    ///
    /// 语义是 **节点局部空间 → 骨骼绑定空间**：顶点在 AIR 里保持所属节点的局部空间
    /// （节点变换由 `AirNode` 的 TRS 沿父链累乘），因此蒙皮矩阵 = `joint_world * inverse_bind`，
    /// 与 glTF 的 `inverseBindMatrices` 语义一致。
    pub inverse_bind_matrices: Vec<[f32; 16]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirAnimation {
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<AirTrack>,
    /// 离散事件；旧文件没有这个字段时为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notifies: Vec<AirNotify>,
    /// 根运动（提取后的位移样本）；没有时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<AirRootMotion>,
}

/// 根运动元数据：根骨骼 + 相对首帧的位移采样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AirRootMotion {
    pub bone: u32,
    #[serde(default)]
    pub extract_yaw: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<AirRootMotionSample>,
}

/// 一根根位移采样（世界空间，米；yaw 单位弧度）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct AirRootMotionSample {
    pub time: f32,
    pub translation: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
}

/// 动画时间轴上的离散事件（`docs/05-notify-and-events.md` §5）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AirNotify {
    pub time: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<f32>,
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub once_per_loop: bool,
}

/// `KHR_animation_pointer` 的一条轨道。
///
/// `pointer` 保留 glTF 的原始 JSON Pointer（如
/// `/materials/0/pbrMetallicRoughness/baseColorFactor`）：AIR 不替消费方解释语义，
/// 只保证时间和值原样到达；视口按已知前缀应用，未知目标可以安全忽略。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirPointerTrack {
    pub pointer: String,
    #[serde(
        default = "default_interpolation",
        skip_serializing_if = "is_linear_interpolation"
    )]
    pub interpolation: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub times: Vec<f32>,
    /// 最多 4 个分量：颜色 4、VEC3 3、贴图 offset/scale 2、rotation/intensity/visible 1。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<[f32; 4]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirPointerAnimation {
    pub name: String,
    pub duration: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<AirPointerTrack>,
}

/// `KHR_texture_transform` 的静态值。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirTextureTransform {
    /// 材质下标。
    pub material: u32,
    /// 槽位名：`baseColorTexture` / `normalTexture` / ...
    pub slot: String,
    #[serde(default)]
    pub offset: [f32; 2],
    #[serde(default)]
    pub rotation: f32,
    #[serde(default = "default_uv_scale")]
    pub scale: [f32; 2],
    #[serde(default)]
    pub tex_coord: u32,
}

fn default_uv_scale() -> [f32; 2] {
    [1.0, 1.0]
}

/// 材质的透射 / 体积参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirMaterialExtension {
    pub material: u32,
    /// `KHR_materials_transmission.transmissionFactor`。
    #[serde(default)]
    pub transmission: f32,
    /// `KHR_materials_volume.thicknessFactor`。
    #[serde(default)]
    pub thickness: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_texture: Option<u32>,
    /// `KHR_materials_transmission.transmissionTexture`（R 通道透射遮罩）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transmission_texture: Option<u32>,
    /// `KHR_materials_scatter.scatterStrengthFactor`。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub scatter: f32,
    /// `KHR_materials_scatter.multiscatterColorFactor`（线性色）。
    #[serde(default, skip_serializing_if = "is_zero_rgb")]
    pub scatter_color: [f32; 3],
    /// `KHR_materials_scatter.scatterAnisotropy`，范围 (-1, 1)。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub scatter_anisotropy: f32,
    /// `KHR_materials_volume.attenuationColor`。
    #[serde(
        default = "default_attenuation_color",
        skip_serializing_if = "is_white_rgb"
    )]
    pub attenuation_color: [f32; 3],
    /// `KHR_materials_volume.attenuationDistance`；0 表示不吸收。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub attenuation_distance: f32,
    /// `KHR_materials_ior.ior`；0 表示使用默认 1.5。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub ior: f32,
    /// `KHR_materials_dispersion.dispersion`。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub dispersion: f32,
    /// glTF `alphaMode: BLEND`：走透明混合 pass，基色贴图的 alpha 生效。
    #[serde(default, skip_serializing_if = "is_false")]
    pub alpha_blend: bool,
    /// glTF `alphaMode: MASK`：基色 alpha 低于 cutoff 时 discard。
    #[serde(default, skip_serializing_if = "is_false")]
    pub alpha_mask: bool,
    /// `alphaCutoff`（默认 0.5）。
    #[serde(default = "default_alpha_cutoff", skip_serializing_if = "is_half_f32")]
    pub alpha_cutoff: f32,
    /// `KHR_materials_unlit`：直接输出 baseColor，不参与光照。
    #[serde(default, skip_serializing_if = "is_false")]
    pub unlit: bool,
    /// `KHR_materials_specular.specularFactor`（默认 1）。
    #[serde(default = "default_one_f32", skip_serializing_if = "is_one_f32")]
    pub specular_factor: f32,
    /// `KHR_materials_specular.specularColorFactor`（线性；允许 HDR > 1）。
    #[serde(default = "default_white_rgb", skip_serializing_if = "is_white_rgb")]
    pub specular_color_factor: [f32; 3],
    /// `KHR_materials_sheen.sheenColorFactor`（线性）。
    #[serde(default, skip_serializing_if = "is_zero_rgb")]
    pub sheen_color_factor: [f32; 3],
    /// `KHR_materials_sheen.sheenRoughnessFactor`（默认 0）。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub sheen_roughness_factor: f32,
    /// `KHR_materials_clearcoat.clearcoatFactor`（默认 0）。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub clearcoat_factor: f32,
    /// `clearcoatTexture`（R 通道控制 clearcoat 权重）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearcoat_texture: Option<u32>,
    /// `KHR_materials_clearcoat.clearcoatRoughnessFactor`（默认 0）。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub clearcoat_roughness_factor: f32,
    /// `clearcoatRoughnessTexture`（G 通道）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearcoat_roughness_texture: Option<u32>,
    /// `clearcoatNormalTexture`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearcoat_normal_texture: Option<u32>,
    /// `clearcoatNormalTexture.scale`（默认 1）。
    #[serde(default = "default_one_f32", skip_serializing_if = "is_one_f32")]
    pub clearcoat_normal_scale: f32,
    /// `KHR_materials_iridescence.iridescenceFactor`（默认 0）。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub iridescence_factor: f32,
    /// `iridescenceTexture`（R 通道控制权重）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iridescence_texture: Option<u32>,
    /// `KHR_materials_iridescence.iridescenceIor`（默认 1.3）。
    #[serde(default = "default_iridescence_ior")]
    pub iridescence_ior: f32,
    /// 薄膜厚度下限（nm，默认 100）。
    #[serde(default = "default_iridescence_thickness_min")]
    pub iridescence_thickness_min: f32,
    /// 薄膜厚度上限（nm，默认 400）。
    #[serde(default = "default_iridescence_thickness_max")]
    pub iridescence_thickness_max: f32,
    /// `iridescenceThicknessTexture`（G 通道）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iridescence_thickness_texture: Option<u32>,
    /// `KHR_materials_anisotropy`。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub anisotropy_strength: f32,
    /// 弧度。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub anisotropy_rotation: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_texture: Option<u32>,
    /// `KHR_materials_diffuse_transmission`。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub diffuse_transmission_factor: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diffuse_transmission_texture: Option<u32>,
    #[serde(default = "default_white_rgb", skip_serializing_if = "is_white_rgb")]
    pub diffuse_transmission_color_factor: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diffuse_transmission_color_texture: Option<u32>,
    /// `KHR_materials_retroreflection`。
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub retroreflection_factor: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retroreflection_texture: Option<u32>,
    /// `KHR_materials_emissive_strength.emissiveStrength`。
    #[serde(default = "default_one_f32", skip_serializing_if = "is_one_f32")]
    pub emissive_strength: f32,
    /// 扩展是否显式出现（用于保留旧的 2 倍自发光补偿）。
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_emissive_strength: bool,
    /// `KHR_materials_specular.specularTexture` / `specularColorTexture` 下标。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specular_texture: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specular_color_texture: Option<u32>,
    /// `KHR_materials_sheen` 两张贴图下标。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheen_color_texture: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheen_roughness_texture: Option<u32>,
    /// H0 毛发契约：显式声明该材质走独立毛发渲染管线。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair: Option<AirHairProfile>,
}

/// AIR 毛发契约（与 `r3e_core::hair::HairProfile` 逐字段对齐）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AirHairProfile {
    /// `"card"` / `"strand"`。
    #[serde(default)]
    pub kind: String,
    pub specular_strength: f32,
    pub roughness: f32,
    pub transmission: f32,
    pub root_darkening: f32,
    pub root_at_v0: bool,
    /// 毛发专用贴图（贴图表索引）；缺省省略，旧包 / 旧消费方零迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_texture: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_texture: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_texture: Option<u32>,
}
