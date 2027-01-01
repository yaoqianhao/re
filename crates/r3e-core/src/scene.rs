//! 场景图：物件容器、生命周期（生成 / 消失）、层次变换与文件加载。

use std::collections::HashMap;
use std::path::Path;

use glam::{Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::anim_blend::{
    apply_additive, blend_override, effective_phase, phase_source, sample_layer_pose,
    sample_layer_pose_additive, sample_layer_pose_additive_synced, sample_layer_pose_synced,
    sync_probe_with, AnimLayer, BoneMask, LayerMode, LayerSync, MAX_ANIM_LAYERS,
};
use crate::blend_space::BlendSpace;
use crate::envmap::{
    EmissiveCompositing, PbrImprovements, PlanarReflection, ReflectionEnhancements, SceneProbe,
    MAX_PLANAR_REFLECTIONS, MAX_SCENE_PROBES,
};
use crate::light::{self, LocalLight};
use crate::morph::{MaskSetError, MorphInstance, NO_EXCLUSIVE_GROUP};
use crate::prefab::{PrefabInstance, PrefabTable, PrefabTemplate};
use crate::text::ScreenText;
use crate::ui::UiElement;

use crate::anim_event::AnimEventDecl;
use crate::scene_material::{self, SceneMaterialDecl};
use crate::skin::SkinInstance;
use crate::spawn::{self, SpawnDecl};
use crate::terrain::{self, TerrainPatch};
use crate::{
    AnimClip, AnimInstance, Camera, EnvironmentMapSettings, EnvironmentSettings, FluidVolume,
    FogVolume, GodRaysSettings, Light, MeshRef, Node, NodeId, OcclusionSettings, PostFxSettings,
    SceneFogSettings, Transform, VolumetricFogSettings,
};

pub use crate::scene_desc::{CollisionClass, JointDesc, ObjectDesc, PhysicsDesc, PhysicsSceneDesc};
pub use crate::scene_input::InputSettings;

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct CameraDesc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov: Option<f32>,
    /// 相机上方向。缺省 +Y；俯视（视线沿 Y）时必须显式给非平行轴，
    /// 否则 lookAt 退化、画面旋转成任意角度（Z-up 人形模型会躺倒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<[f32; 3]>,
    /// 正交投影的半宽 / 半高（`(xmag, ymag)`）。省略 = 透视。
    ///
    /// 不省略才写、写的是**正好两个数**：旧场景文件里没有这一段，roundtrip 后
    /// 也不会凭空长出来，保证 golden 不漂移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ortho: Option<[f32; 2]>,
    /// 近 / 远裁切面（世界单位）。省略即沿用引擎缺省（`0.05` / `500`）。
    ///
    /// 为什么必须能写：按「拟合包围盒」得到的取景（Khronos 参考渲染器的
    /// `fitCameraPlanesToExtents`）对微缩模型会给出 `znear = 1.4e-4`、
    /// `zfar = 1.45` 这种量级，而引擎缺省的 `0.05` 近平面会把近处的几何直接裁掉。
    /// 省略时不写，旧场景 roundtrip 逐字节不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub znear: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zfar: Option<f32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct LightDesc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intensity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient: Option<[f32; 3]>,
    /// 阴影配置（阶段 D）；省略时沿用引擎默认（开启，2048²，自适应半宽）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowDesc>,
    /// 光学可见性频道（C21）：省略 = `["default"]`；`"*"` = 全频道共享；缺省不序列化。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<Vec<String>>,
}

/// 场景文件里的阴影配置（阶段 D）。字段都可省略，省略即沿用默认值。
#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ShadowDesc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// 正交相机半宽；省略或 0 表示按场景包围球自适应
    #[serde(default, alias = "ortho_size", skip_serializing_if = "Option::is_none")]
    pub ortho: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias: Option<f32>,
    #[serde(default, alias = "normalBias", skip_serializing_if = "Option::is_none")]
    pub normal_bias: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<f32>,
    /// 级联级数 1..=4（扩展十六）；省略或 1 = 单级，等价阶段 D 的老行为。
    #[serde(default, alias = "cascade", skip_serializing_if = "Option::is_none")]
    pub cascades: Option<u32>,
    /// 级间混合带宽（占该级跨度的比例，0..0.5）；省略沿用默认。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<f32>,
    /// 级联最远距离（世界单位，沿相机前后方向）；省略或 0 = 用相机 `zfar`。
    ///
    /// 有意不复用上面的 `distance`：那个是阶段 D 阴影正交相机的前后偏移，
    /// 两者语义不同，混用会让老场景在开启 CSM 后阴影突然被裁掉一截。
    #[serde(
        default,
        rename = "cascadeDistance",
        alias = "cascade_distance",
        skip_serializing_if = "Option::is_none"
    )]
    pub cascade_distance: Option<f32>,
    /// 遮挡体沿光源方向的最大回退距离（扩展二十四）；省略或 0 = 不扩张。
    ///
    /// 写成正值才能让「接收区上方」的物件（屋檐、天桥、二层平台）把影子投进该级；
    /// 省略时深度范围与扩展二十三完全一致，老场景画面不受影响。
    #[serde(
        default,
        rename = "casterExtend",
        alias = "caster_extend",
        skip_serializing_if = "Option::is_none"
    )]
    pub caster_extend: Option<f32>,
    /// 是否按级裁剪遮挡体（扩展二十四）；省略 = 开。
    ///
    /// 只有排查「某级影子似乎缺了一块」时才需要显式写 `false` 做对照。
    #[serde(
        default,
        rename = "casterCull",
        alias = "caster_cull",
        skip_serializing_if = "Option::is_none"
    )]
    pub caster_cull: Option<bool>,
}

/// 资产自带的动画播放声明（P3 起）。
///
/// 写在场景 `assets[]` 项里，语义是「导入后立刻给这个资产实例挂一个播放器」。
/// `clip` 省略时取该资产动画栈里的第一个片段。
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct AnimDecl {
    /// 片段名（大小写不敏感）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// 播放速度，缺省 1.0；负值为倒放。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    /// 是否循环，缺省 true。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<bool>,
    /// 起始时间（秒），缺省 0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f32>,
    /// 是否立即播放，缺省 true。false 时实例存在但处于暂停状态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play: Option<bool>,
    /// 事件轨道的帧率，缺省 30（D21 FP2=A）。显式写 0 被拒。
    #[serde(
        default,
        deserialize_with = "crate::anim_event::deserialize_fps",
        skip_serializing_if = "Option::is_none"
    )]
    pub fps: Option<u32>,
    /// 场景级事件声明（整数帧号，**保声明序**，不按帧号排序）。
    ///
    /// 空时不输出该键：既有场景重存后逐字节不变（判据③）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<AnimEventDecl>,
    /// 根运动声明（M2 F03，D21 FP4=来源 B）。
    ///
    /// 显式点名「哪条轨道算根、位移缩放多少、是否只取偏航」。省略即不启用根运动，
    /// 该实例逐帧姿态与 F02 完全一致（判据③）。空时不输出该键，既有场景重存后
    /// 逐字节不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<crate::anim_root_motion::RootMotionDecl>,
    /// 两骨骼 IK 声明（M2 F04，D21 FP5=链 B：显式声明腿链）。
    ///
    /// 每条链点名「髋 / 膝 / 脚踝」三节骨骼路径 + 地面偏移 + 权重，语义见
    /// [`crate::anim_ik`]。省略即不启用 IK，该实例逐帧姿态与 F02 / F03 完全一致（判据④）。
    /// 空时不输出该键，既有场景重存后逐字节不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ik: Option<crate::anim_ik::IkDecl>,
}

/// 场景文件里声明的外部资产（P2 起）。路径相对场景文件所在目录解析。
///
/// 声明后由应用层导入并在导入成功后按资产内网格 spawn 物件；
/// 物件也可以通过 `"mesh": "asset:<路径>#<序号>"` 直接引用同一资产。
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct AssetDecl {
    /// 资产路径（FBX 等）。
    pub path: String,
    /// 该资产下所有网格的整体偏移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 3]>,
    /// 整体缩放（三轴相同时即可当作单位换算，例如 FBX 以厘米建模就填 0.01）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
    /// 只导入不 spawn（供脚本 / 其它物件的 `asset:` 引用使用）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn: Option<bool>,
    /// 导入后自动挂载的动画播放器（P3 起）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim: Option<AnimDecl>,
}

/// 场景文件结构（JSON）。
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct SceneFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraDesc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<LightDesc>,
    /// 环境探针（IBL）。缺省表示沿用 `light.ambient` 常数环境光，与旧场景完全兼容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentSettings>,
    /// HDR 后处理链（扩展十三）。缺省表示直通，画面与旧场景逐像素一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postfx: Option<PostFxSettings>,
    /// L3 场景雾（深度 / 高度）。缺省 / `mode = none` 表示不启雾，画面与旧场景逐像素一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fog: Option<SceneFogSettings>,
    /// B6 L3 雾体积（Box / Sphere 局部雾）。空表示没有体积，旧场景零迁移。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fog_volumes: Vec<FogVolume>,
    /// 环境介质体积（Phase 1：风 / 水）。空表示没有介质，旧场景零迁移。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fluids: Vec<FluidVolume>,
    /// B7a L4 程序噪声密度场。缺省 / `density = 0` 关闭，画面与旧场景逐像素一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volumetric_fog: Option<VolumetricFogSettings>,
    /// B8 屏幕空间 God Rays。缺省 / `intensity = 0` 表示关闭，旧场景逐像素一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub god_rays: Option<GodRaysSettings>,
    /// 局部光源表（扩展十五：点光 / 聚光）。空表示场景只有方向光，画面与旧场景一致。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<LocalLight>,
    /// 遮挡剔除（扩展二十二）。缺省 / `enabled = false` 表示不剔除。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion: Option<OcclusionSettings>,
    /// HDR 立方体反射探针（扩展二十三）。缺省沿用解析天空 + SH，画面与旧场景一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_map: Option<EnvironmentMapSettings>,
    /// G4-P1：局部反射探针表。空表示只有上面的全局探针，画面与旧场景逐像素一致。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probes: Vec<SceneProbe>,
    /// G4-P3：平面反射表。空表示没有平面反射，画面与旧场景逐像素一致。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planar_reflections: Vec<PlanarReflection>,
    /// G4-P4：反射增强（漏光钳制 / 掠射增强 / 时序稳定）。缺省全 0，零迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflection_enhancements: Option<ReflectionEnhancements>,
    /// PBR 第一阶段：物理正确性补齐。缺省全 0，零迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pbr_improvements: Option<PbrImprovements>,
    /// 自发光/透射合成增强（asset3d 风格：自发光渗进基色 + 提亮）。缺省全 0，零迁移。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_compositing: Option<EmissiveCompositing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ObjectDesc>,
    /// Prefab 实例表（M2-E02）。每项 = 实例名 + 模板 ID + 父名 + **相对模板的差异**；
    /// 顺序即实例化顺序。模板本体不进场景文件（模板是素材，落 `assets/prefab/<id>.json`），
    /// 所以这里只存「引用 + 差异」，否则每个实例都会背一整份原型快照。
    /// 空表示场景没有 prefab 实例，旧场景读进来即此形态（向后兼容）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<PrefabInstance>,
    /// 地形数据壳（M1-S3-C）：一块地表 = 名字 + 世界矩形 + 高度样本 + 地表材质参数。
    /// 空表示场景没有地形。M1 只承载数据、不出几何（M2 才求值三角网）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terrain: Vec<TerrainPatch>,
    /// 出生点声明（M1-S4-B）：导航验证起点来源；空 = 未声明（出生点不是物件）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spawns: Vec<SpawnDecl>,
    /// 场景材质表（M1-S4-A）：材质名 → 参数 + 五张贴图路径。空表示没有共享材质，
    /// 所有物件走内联 `material` 或网格资产材质。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<SceneMaterialDecl>,
    /// 2D 屏幕空间文本（HUD）。空表示场景没有文本层。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<ScreenText>,
    /// 2D 屏幕空间 UI 元素（矩形 / 边框 / 图片）。空表示场景没有 UI 层。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ui: Vec<UiElement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<PhysicsSceneDesc>,
    /// 场景级输入设置（FP5-B / §6.5）。缺省不写进文件，旧场景逐字节不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<InputSettings>,
    /// 外部资产声明（应用层负责真正导入）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<AssetDecl>,
}

/// 场景：所有可渲染物件的唯一真源。`Clone` 供文档层事务的影子快照（preview 在克隆上预演，主真值不碰）。
#[derive(Debug, Clone)]
pub struct Scene {
    nodes: HashMap<NodeId, Node>,
    order: Vec<NodeId>,
    name_index: HashMap<String, NodeId>,
    next_id: NodeId,

    pub name: String,
    pub time: f32,
    pub frame: u64,
    pub camera: Camera,
    pub light: Light,
    /// 环境探针（IBL，扩展十二）。`None` 用 `light.ambient` 常数项；
    /// `Some` 时改用三色天空 + 太阳 + 球谐辐照度（与 `light` 二选一，不叠加）。
    pub environment: Option<EnvironmentSettings>,
    /// HDR 后处理链参数（扩展十三）。`None` 与 `Some(PostFxSettings::default())` 等价：
    /// 渲染层仍然走「离屏 HDR 目标 → composite」，只是 composite 里只剩 clamp。
    pub postfx: Option<PostFxSettings>,
    /// L3 场景雾。`None` / `mode = none` 时渲染层整段跳过，旧场景零迁移。
    pub fog: Option<SceneFogSettings>,
    /// B6 L3 雾体积表。空表时渲染层整段跳过，旧场景零迁移。
    pub fog_volumes: Vec<FogVolume>,
    /// 环境介质体积（风 / 水，Phase 1）。空表 = 无介质，旧场景零迁移。
    pub fluids: Vec<FluidVolume>,
    /// B7a L4 程序噪声雾场。`None` / `density = 0` 时渲染层整段跳过，旧场景零迁移。
    pub volumetric_fog: Option<VolumetricFogSettings>,
    /// B8 屏幕空间 God Rays。`None` / `intensity = 0` 时渲染层整段跳过，旧场景零迁移。
    pub god_rays: Option<GodRaysSettings>,
    pub background: Vec4,
    /// 场景级物理配置，随场景一起热重载。
    pub physics: PhysicsSceneDesc,
    /// 场景级输入设置（FP5-B / §6.5）。运行期字段、**不进 `state_hash`**；缺省不写回。
    pub input_settings: InputSettings,
    /// 场景文件声明的外部资产（含未导入成功前的原始声明），供应用层导入与热重载比对。
    pub assets: Vec<AssetDecl>,
    /// Prefab 实例表（M2-E02）。每项 = 实例名 + 模板 ID + 父名 + 差异，
    /// 顺序即实例化顺序。它既是**落盘源数据**（`scene.json` 的 `instances` 段），
    /// 也是「哪些节点是实例化来的」的唯一判据——`to_scene_file` 不会把这些实例节点
    /// 重复写进 `objects`，否则同一个物件会有两份真源。
    pub instances: Vec<PrefabInstance>,
    /// 实例名 → 模板句柄（M2-E02，**不进序列化**）。
    ///
    /// 100 个同模板实例共享同一个 `Arc`，模板对象物理上只有一份；
    /// `strong_count == 实例数 + 表里那份`。模板被重新 `define` 后，
    /// 老实例仍握旧句柄（不追溯刷新），这也正是「模板改了但实例没变」的可见口径。
    pub prefab_handles: HashMap<String, std::sync::Arc<PrefabTemplate>>,
    /// 会话内模板表（M2-E02）：模板是素材，从 `assets/prefab/<id>.json` 载入，
    /// **不进场景文件**（改模板文件不改 `scene_hash`，见计划 `P3` / `R5`）。
    pub prefabs: PrefabTable,
    /// 场景内的动画实例（P3 起）。每个资产实例（或脚本手动挂载的播放器）一条。
    pub animations: Vec<AnimInstance>,
    /// 帧内动画事件快照（M2 F02，D21 FP3=A）。
    ///
    /// `update_animations` 每帧开头清空、帧内逐实例判定填充，对外只经
    /// [`Scene::anim_events`] / [`Scene::anim_event_overflow`] 两个只读访问器暴露。
    /// **不进序列化、不进 `state_hash`**：它是每帧求值产物（与 `animations` 的播放进度
    /// 同性质），落盘或进哈希等于把「这一帧跑没跑事件」写进文档状态，回放与 undo 都会漂。
    pub(crate) anim_event_queue: crate::anim_event_fire::AnimEventQueue,
    /// 可切换的片段目录（P3 起）：键为 `"<资产名>/<片段名>"`，值与其他实例共享同一份
    /// `Arc<AnimClip>`。应用层导入资产后登记，脚本用 `set_anim_clip` 按名字切片段。
    pub anim_clips: HashMap<String, std::sync::Arc<AnimClip>>,
    /// 场景内的蒙皮实例（P4 起）。每个带蒙皮的网格实例一条，每帧由
    /// `update_skinning` 求解关节矩阵，渲染层直接上传。
    pub skins: Vec<SkinInstance>,
    /// 顶点形变绑定（扩展三十六）。每个带 morph target 的网格实例一条，
    /// 记录各形状的当前权重；渲染层每帧直接把它写进实例缓冲，
    /// 形变本身在顶点着色器里完成。顺序与 `skins` 无关。
    pub morphs: Vec<MorphInstance>,
    /// morph 权重动画实例（glTF path="weights"）。运行期播放状态，不进场景文件 / state_hash。
    pub morph_anims: Vec<crate::anim::MorphAnimInstance>,
    /// 形变写回的采样缓冲（B2）：逐帧清空复用，稳态不分配。
    /// 运行期字段，不进场景文件 / state_hash（`Scene::clone` 会把它一起克隆，
    /// 事务影子快照多一份容量而已，没有语义）。
    pub(crate) morph_write_scratch: Vec<crate::MorphSample>,
    /// 形变采样时「一条通道的逐目标权重」缓冲，同上。
    pub(crate) morph_weight_scratch: Vec<f32>,
    /// `NodeId → morphs 下标` 反查表（B2）：每帧重建，只做查表。
    ///
    /// 写回顺序由 `morph_write_scratch` 的采样序决定，**与这张表的迭代顺序无关**；
    /// 同一节点重复绑定时保留第一条（与旧的线性扫描 `break` 同口径）。
    pub(crate) morph_index: HashMap<NodeId, usize>,
    /// 材质颜色动画实例（KHR_animation_pointer）。逐帧采样写回 node.color。
    pub color_anims: Vec<crate::anim::ColorAnimInstance>,
    /// 逐贴图 UV 动画实例（KHR_animation_pointer → KHR_texture_transform）。
    pub uv_anims: Vec<crate::anim::UvAnimInstance>,
    /// 节点可见性动画实例（KHR_animation_pointer → KHR_node_visibility/visible）。
    /// 逐帧采样写回 `Node::visible`（灯则写强度 0 / 基线）；不进场景文件 / state_hash。
    pub visibility_anims: Vec<crate::anim::VisibilityAnimInstance>,
    /// 灯强度动画实例（`KHR_animation_pointer` → `lights/*/intensity`）。
    ///
    /// 与可见性轨道分开：那条只表达「亮 / 灭」，这条是标量强度曲线。两者作用于同一盏灯
    /// 时，强度曲线先算、可见性再乘上「是否可见」—— 顺序写在 `apply_anims` 里。
    pub intensity_anims: Vec<crate::anim::IntensityAnimInstance>,
    /// 资产自带的相机清单（`cameras` 核心规范，B6）。**只存数据，不自动接管**渲染相机：
    /// 相机节点没有几何，自动套用会改掉所有带相机资产的构图；启用走
    /// [`Scene::apply_asset_camera`]。运行期表，不进场景文件 / state_hash。
    pub asset_cameras: Vec<crate::camera::SceneCamera>,
    /// 相机投影动画实例表（`KHR_animation_pointer` → `cameras/*/…`，C-8）。
    /// 推进循环采样后写 `asset_cameras` 清单条目，已接管的那台同步进 `camera`。
    /// 运行期表，不进场景文件 / state_hash。
    pub camera_anims: Vec<crate::anim::CameraAnimInstance>,
    /// 当前正由哪台资产相机接管渲染（`asset_cameras.name`）。
    /// `None` = 用户手动设过相机或从未接管——动画只写清单，不碰渲染相机。
    /// 运行期记账，不进场景文件 / state_hash。
    pub applied_asset_camera: Option<String>,
    /// 第一份已装配的资产环境光。显式 environment_map 优先。
    pub asset_ibl: Option<std::sync::Arc<crate::envmap::AssetIbl>>,
    /// `KHR_interactivity` 行为图实例表（B8-D2）。
    ///
    /// 每条 = 一份图运行态 + 「glTF 节点下标 → 场景节点」映射；映射只能在装配期建立
    /// （见 `asset_scene`），没有网格的 glTF 节点建不出映射，指针读一律 `None`——
    /// 这正是规范给实现的余量（`pointer/get` 的 `isValid`）。
    /// **不进场景文件、不进 `state_hash`**：与 `animations` / `skins` 同性质，
    /// 图写出的 TRS 落到节点上即可，落盘只会把「这一帧跑到哪」写进文档状态。
    pub graphs: Vec<GraphInstance>,
    /// `KHR_materials_variants` 的变体名表与当前选择（B6）。**默认不选**，渲染读的还是
    /// 各分段的默认材质；换变体走 [`Scene::select_material_variant`]，作用域是整个资产。
    /// 运行期表，不进场景文件 / state_hash。
    pub material_variants: std::collections::HashMap<crate::AssetId, MaterialVariantSet>,
    /// 运行期由 uv_anims 写回的 (资产, 材质下标) → 该材质各槽的 UV 变换。
    /// 一个材质可能同时有多槽在动（`AnimationPointerUVs` 就是），所以值是一个列表；
    /// 渲染侧每帧读取并按槽热写 `tex_uv`；不进场景文件 / state_hash。
    pub material_uv_overrides:
        std::collections::HashMap<(crate::AssetId, u32), Vec<(u8, crate::UvKey)>>,
    /// 2D 屏幕空间文本（M1 文字渲染）。渲染层每帧据此重新排版，是文本的唯一真源。
    /// 顺序即绘制顺序（后画的盖住先画的）。
    pub texts: Vec<ScreenText>,
    /// 2D 文本通道总开关（脚本 `set_text_enabled`）。false 时渲染层整帧跳过文本通道，
    /// 场景里的文本数据保留，再打开即原样恢复。
    pub text_enabled: bool,
    /// 2D 屏幕空间 UI 元素（M1 最小 UI）。渲染层每帧按层级排序后重新解析像素矩形，
    /// 窗口 resize 不需要任何额外通知。加入顺序 = 同层内的绘制顺序。
    pub ui: Vec<UiElement>,
    /// 2D UI 通道总开关（脚本 `set_ui_enabled`）。false 时整帧跳过 UI 通道，数据保留。
    pub ui_enabled: bool,
    /// UI 与文本的前后关系（脚本 `ui_above_text`）。默认 false：文本画在 UI 之上，
    /// HUD 底框不会盖住文字；置 true 时 UI 通道在文本之后绘制。
    pub ui_above_text: bool,
    /// 局部光源表（扩展十五）。与方向光 `light` 并存：方向光负责主光与阴影，
    /// 这里放灯泡 / 台灯 / 手电这类「有位置、有衰减、有方向锥」的光。
    /// 顺序即上传顺序，上限 [`MAX_LOCAL_LIGHTS`]（超出的新增被拒绝，覆盖不受限）。
    pub lights: Vec<LocalLight>,
    /// 局部光源总开关（脚本 `set_lights_enabled`）。false 时渲染层整帧跳过局部光循环，
    /// 数据保留，再打开即原样恢复——用于对比「有灯 / 无灯」或临时省 GPU。
    pub lights_enabled: bool,
    /// 地形数据壳（M1-S3-C）。每块地表 = 名字 + 世界矩形 + 高度样本 + 地表材质参数，
    /// 名字是唯一主键（同名覆盖、顺序不变），上限 [`TERRAIN_MAX_PATCHES`]。
    /// M1 只承载数据：渲染层不读它，几何求值属 M2。
    pub terrain: Vec<TerrainPatch>,
    /// 出生点表（M1-S4-B）。名字是唯一主键（同名覆盖、顺序不变），上限
    /// [`crate::spawn::SPAWN_MAX`]。导航子系统以首个出生点为默认起点，
    /// 验证器据此判断「出生点是否落在可走格上」「能不能走到目标」。
    pub spawns: Vec<SpawnDecl>,
    /// 场景材质表（M1-S4-A）。每行 = 名字 + 三标量 + 五张贴图路径 + uv 缩放，
    /// 名字是唯一主键（同名覆盖、顺序不变），上限 [`SCENE_MATERIAL_MAX`]。
    /// 节点通过 [`crate::Node::material_ref`] 按名字引用，一份材质可被多个节点复用。
    pub materials: Vec<SceneMaterialDecl>,
    /// MDEX D4：脚本 runtime 改写的材质通道表（材质名 → 整份动画声明）。
    ///
    /// 不进序列化：它是**会话状态**，与 `time` / `frame` 同性质；落盘会把
    /// 「这一帧脚本改过什么」写进文档，回放与读档都会漂。
    /// 渲染层在 `SceneMaterialKey::new_with_override` 里把它叠加到静态声明上，
    /// 而不改 key 身份（channels 已被 Eq/Hash 排除），因此不会重建 bind group。
    pub material_channel_overrides: std::collections::HashMap<String, crate::MaterialAnimations>,
    /// MDEX D5：一次性触发的绝对时刻表（材质名 → 12 槽触发时刻；`f32::MIN` = 未触发）。
    ///
    /// 与覆盖表同为会话状态、不进序列化。shader 的 envelope 用它把
    /// `x = time*speed` 改成 `x = (time - trigger)*speed`，实现"从调用那一刻爆发"。
    pub material_trigger_times: std::collections::HashMap<String, [f32; 12]>,
    /// MDEX D6：质量档位限流，每份材质最多保留几个活跃通道（0..=12，缺省 12 = 不限）。
    ///
    /// 会话状态、不进序列化；按槽位优先级截断（见 `MaterialAnimations::capped`）。
    /// 低档位设 4 只留 emissive/metallic/roughness/alpha，省 shader ALU。
    pub dynamics_channel_budget: usize,
    /// 场景材质贴图相对路径的基准目录（M1-S4-A）。
    ///
    /// 为什么放在场景上而不是只放在 `Document` 上：渲染层要拿它把 `materials[]` 里的
    /// 相对路径算成 `AssetId`，而渲染层只看得见 `Scene`。它与 **不进序列化** ——
    /// 目录是「这个文件被打开时在哪」，属于运行期状态，写进 .r3e 会让同一份场景
    /// 换个目录就变成另一个文件。载入方（`Document::set_base_dir`）负责同步设置。
    pub texture_base_dir: Option<std::path::PathBuf>,
    /// 遮挡剔除参数（扩展二十二）。`enabled = false`（缺省）时渲染层整帧跳过遮挡判定，
    /// 不建金字塔、不读回深度，画面与「只有视锥剔除」逐像素一致。
    pub occlusion: OcclusionSettings,
    /// HDR 立方体反射探针（扩展二十三）。`None` 或未激活时，镜面 / 漫反射环境项完全由
    /// `environment` 的解析天空 + SH 9 系数给出，画面与扩展二十三之前逐像素一致。
    /// 激活后金属 / 光滑材质改从预滤波 cubemap 按粗糙度选 mip 采样。
    pub environment_map: Option<EnvironmentMapSettings>,
    /// G4-P1：局部反射探针表（运行时副本，来自 SceneFile.probes，已 sanitized）。
    pub probes: Vec<SceneProbe>,
    /// G4-P3：平面反射表（运行时副本，来自 SceneFile.planar_reflections，已 sanitized）。
    pub planar_reflections: Vec<PlanarReflection>,
    /// G4-P4：反射增强（运行时副本，来自 SceneFile.reflection_enhancements）。
    pub reflection_enhancements: ReflectionEnhancements,
    /// PBR 第一阶段：物理正确性补齐（运行时副本）。
    pub pbr_improvements: PbrImprovements,
    /// 自发光/透射合成增强（运行时副本，来自 SceneFile.emissive_compositing）。
    pub emissive_compositing: EmissiveCompositing,
    /// 场景**结构**的版本号（扩展二十五）：增删节点时自增，变换 / 可见性变化不碰它。
    ///
    /// 渲染层据此缓存遮挡体的层级树——拓扑不变时树可以跨帧复用，只需刷新节点盒。
    layout_version: u64,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    // ---------- 局部光源（扩展十五） ----------

    // ---------- 遮挡剔除（扩展二十二） ----------

    /// 生成物件。重名会返回 `Err`，避免脚本里悄悄覆盖掉已有物件。
    pub fn spawn(&mut self, desc: ObjectDesc) -> Result<NodeId, String> {
        if desc.name.is_empty() {
            return Err("spawn 需要一个非空 name".to_string());
        }
        if self.name_index.contains_key(&desc.name) {
            return Err(format!("物件 `{}` 已存在", desc.name));
        }

        let id = self.next_id;
        self.next_id += 1;

        let mut node = Node::new(id, desc.name.clone());
        node.mesh = desc
            .mesh
            .as_deref()
            .and_then(MeshRef::parse)
            .unwrap_or_default();
        if let Some(p) = desc.position {
            node.transform.position = Vec3::from(p);
        }
        if let Some(r) = desc.rotation {
            node.transform.set_euler_deg(Vec3::from(r));
        }
        if let Some(s) = desc.scale {
            node.transform.scale = Vec3::from(s);
        }
        if let Some(c) = desc.color {
            node.color = Vec4::from(c);
        }
        node.visible = desc.visible.unwrap_or(true);
        // 交互标志与可见性同口径：缺省 true，写进节点后由拾取的过滤查询消费
        node.hoverable = desc.hoverable.unwrap_or(true);
        node.selectable = desc.selectable.unwrap_or(true);
        node.physics = desc.physics;
        // 场景文件里的材质 / 材质引用在写入前收敛：NaN / inf / 超界值不进场景，空引用归一成 None
        node.material = desc.material.map(|m| m.sanitized());
        node.material_ref = scene_material::normalize_material_ref(desc.material_ref);
        // 标签与交互半径同理：收敛在唯一入口做，查询面看到的就是文件里语义上的那部分
        node.tags = desc
            .tags
            .as_deref()
            .map(crate::normalize_tags)
            .unwrap_or_default();
        node.channels = crate::channel::resolve_node_channels(desc.channels.as_deref());
        node.character = desc.character.clone();
        node.interact_radius = desc
            .interact_radius
            .and_then(crate::normalize_interact_radius);
        node.acoustics = desc.acoustics.map(|a| a.sanitized());
        if let Some(parent_name) = desc.parent {
            let pid = *self
                .name_index
                .get(&parent_name)
                .ok_or_else(|| format!("父物件 `{parent_name}` 不存在"))?;
            node.parent = Some(pid);
            if let Some(parent) = self.nodes.get_mut(&pid) {
                parent.children.push(id);
            }
        }

        self.name_index.insert(desc.name, id);
        self.order.push(id);
        self.nodes.insert(id, node);
        self.touch_layout();
        Ok(id)
    }

    /// 按名字移除物件（含子物件）。
    pub fn despawn(&mut self, name: &str) -> bool {
        match self.name_index.get(name).copied() {
            Some(id) => {
                self.despawn_id(id);
                true
            }
            None => false,
        }
    }

    pub fn despawn_id(&mut self, id: NodeId) {
        let Some(node) = self.nodes.remove(&id) else {
            return;
        };
        self.name_index.remove(&node.name);
        self.order.retain(|n| *n != id);
        self.touch_layout();

        // M2-E02：节点没了，它的实例记录与模板句柄一起剪掉——否则 `instances` 里会留一条
        // 指向已消失节点的条目，`to_scene_file` 还会把它写回磁盘
        self.forget_instance(&node.name);

        // 从父节点摘除
        if let Some(pid) = node.parent {
            if let Some(parent) = self.nodes.get_mut(&pid) {
                parent.children.retain(|c| *c != id);
            }
        }
        // 递归移除子物件
        for child in node.children {
            self.despawn_id(child);
        }

        // P4：蒙皮实例引用节点，节点没了就顺手剪掉，避免悬空 NodeId
        if !self.skins.is_empty()
            && (self.skins.iter().any(|s| s.mesh_node == id)
                || self
                    .skins
                    .iter()
                    .any(|s| s.bindings.iter().any(|b| b.node == id)))
        {
            self.prune_skins();
        }

        // 扩展三十六：形变绑定同样指向网格节点，一并剪掉
        if !self.morphs.is_empty() && self.morphs.iter().any(|m| m.mesh_node == id) {
            self.prune_morphs();
        }
    }

    /// 清空所有物件（脚本热重载时用）。
    pub fn clear_nodes(&mut self) {
        self.nodes.clear();
        self.order.clear();
        self.name_index.clear();
        // 蒙皮实例全部指向已清空的节点，一并丢弃
        self.skins.clear();
        // 形变绑定同理
        self.morphs.clear();
        // M2-E02：实例节点全没了，实例记录与句柄也一并丢弃（模板表 `prefabs` 保留：
        // 模板是素材，和「场景里有没有节点」无关）
        self.instances.clear();
        // 行为图的节点映射指向已清空的节点，实例一并丢弃（图本身是资产数据，不留）
        self.graphs.clear();
        self.prefab_handles.clear();
    }

    // ---------- 查询 ----------

    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(&id)
    }

    pub fn find(&self, name: &str) -> Option<&Node> {
        self.name_index.get(name).and_then(|id| self.nodes.get(id))
    }

    pub fn find_mut(&mut self, name: &str) -> Option<&mut Node> {
        let id = *self.name_index.get(name)?;
        self.nodes.get_mut(&id)
    }

    pub fn find_id(&self, name: &str) -> Option<NodeId> {
        self.name_index.get(name).copied()
    }

    // ---------- PBR 材质 ----------

    /// 按名字前缀查找，返回名字列表。
    pub fn find_all(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .order
            .iter()
            .filter_map(|id| self.nodes.get(id))
            .filter(|n| n.name.starts_with(prefix))
            .map(|n| n.name.clone())
            .collect();
        out.sort();
        out
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// 按插入顺序遍历所有节点。
    pub fn iter(&self) -> impl Iterator<Item = &Node> {
        self.order.iter().filter_map(move |id| self.nodes.get(id))
    }

    /// 场景结构的版本号（扩展二十五）：只在增删节点时前进。
    pub fn layout_version(&self) -> u64 {
        self.layout_version
    }

    /// 下一个待分配节点 id：状态哈希必须覆盖它，否则「同脚本分配不同 `NodeId`」会假绿（M0-S4）。
    pub fn next_id(&self) -> NodeId {
        self.next_id
    }

    /// 结构变了：推进版本号，让渲染层缓存的层级树失效。
    fn touch_layout(&mut self) {
        self.layout_version = self.layout_version.wrapping_add(1);
    }

    // ---------- 变换 ----------

    /// 重算世界矩阵。每帧在脚本执行后、渲染前调用一次。
    pub fn update_world_transforms(&mut self) {
        let ids: Vec<NodeId> = self.order.clone();
        let mut cache: HashMap<NodeId, Mat4> = HashMap::with_capacity(ids.len());

        for id in ids {
            let world = self.resolve_world(id, 0, &mut cache);
            if let Some(node) = self.nodes.get_mut(&id) {
                node.world = world;
                node.world_normal = crate::transform::world_normal_matrix(world);
            }
        }

        // P4：世界矩阵一刷新就跟着求解蒙皮矩阵，渲染层拿到的永远是本帧结果，
        // 调用方无需记得额外多做一步。
        self.update_skinning();
    }

    fn resolve_world(&self, id: NodeId, depth: u32, cache: &mut HashMap<NodeId, Mat4>) -> Mat4 {
        if let Some(m) = cache.get(&id) {
            return *m;
        }
        let Some(node) = self.nodes.get(&id) else {
            return Mat4::IDENTITY;
        };
        let local = node.transform.local_matrix();
        let world = match node.parent {
            Some(p) if depth < 64 && p != id => self.resolve_world(p, depth + 1, cache) * local,
            _ => local,
        };
        cache.insert(id, world);
        world
    }

    // ---------- 蒙皮（P4） ----------
}

// ── 域子模块：impl Scene 按职责拆分（M2-A04），字段仍归本文件 ──
mod anim;
mod anim_blendspace;
mod anim_ik;
mod anim_layer;
mod anim_play;
mod camera_assets;
mod graph;
mod material_variants;
mod new;
pub use graph::GraphInstance;
pub use material_variants::MaterialVariantSet;
mod hierarchy;
mod io;
mod morph;
mod occlusion;
// prefab 子模块对外公开一条常量（`ERR_UNKNOWN_TEMPLATE`）：runtime / script /
// editor-host 都要按它分流 Conflict 与 Invalid，转出去比各自 contains 中文更稳。
pub mod prefab;
mod skin;
mod subtree;
pub use subtree::NodeSubtreeSnapshot;

#[cfg(test)]
mod tests_anim_a;
#[cfg(test)]
mod tests_anim_b;
#[cfg(test)]
mod tests_anim_support;
#[cfg(test)]
mod tests_morph;
#[cfg(test)]
mod tests_save;
#[cfg(test)]
mod tests_subtree;
