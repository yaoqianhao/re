//! 场景文件 / 脚本 `spawn` 的结构化描述类型（`ObjectDesc` 及其子结构）。
//!
//! 从 `scene.rs` 拆出：`scene.rs` 已越过 4000 行，而这一组类型是「场景文件长什么样」的
//! 唯一声明处，改字段时只需要看这一个文件。对外路径不变——`scene.rs` 原样重导出，
//! `crate::scene::ObjectDesc` 与 `crate::ObjectDesc` 都能用。

use serde::{Deserialize, Serialize};

use crate::{CharacterSpec, SurfaceMaterial};

/// 碰撞门类（C19）：描述对象在角色/运动查询中的碰撞语义。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CollisionClass {
    /// 永远不可碰撞：任何 actor / 频道 / filter 都不参与碰撞 / 地面 / 旋转 / 感知；仍可渲染。
    #[default]
    None,
    /// 永远可碰撞不可移动：硬约束，忽略频道与 filter，永远阻挡/支撑，不可穿过。
    Solid,
    /// 按频道条件碰撞：仅 `channels ∩ active_channels ≠ ∅` 且 filter 允许时碰撞/支撑；
    /// `body:"kinematic"` 时为运动学承载/推挤。
    Channel,
    /// 可穿过能感知：恒不阻挡不支撑；仅同频道且 filter 感知允许时上报/进出事件。
    Sensor,
}

impl CollisionClass {
    /// 按 `body` 推导缺省门类：`static`/`dynamic` → `Solid`，`kinematic` → `Channel`。
    pub fn derive_for_body(body: &str) -> Self {
        if body.trim().eq_ignore_ascii_case("kinematic") {
            Self::Channel
        } else {
            Self::Solid
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "solid" => Some(Self::Solid),
            "channel" => Some(Self::Channel),
            "sensor" => Some(Self::Sensor),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Solid => "solid",
            Self::Channel => "channel",
            Self::Sensor => "sensor",
        }
    }
}

/// 单个物件在场景文件 / 脚本 `spawn` 中的描述。
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct ObjectDesc {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// 可悬停（`KHR_node_hoverability` 的语义）；省略 = `true`。
    ///
    /// 写进场景节点的 `hoverable`，只有拾取的过滤查询读它。归一与继承在
    /// 拾取时做（沿场景父链），所以这里只承载「这个节点自己怎么说」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoverable: Option<bool>,
    /// 可选中（`KHR_node_selectability` 的语义）；省略 = `true`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selectable: Option<bool>,
    /// 物理描述：只做数据承载，真正生效取决于启用的 `PhysicsBackend`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<PhysicsDesc>,
    /// PBR 表面材质（metallic / roughness / emissive）；省略表示不覆盖网格资产材质。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<SurfaceMaterial>,
    /// 场景材质表引用（M1-S4-A）：指向 `materials[].name`，与内联 `material` 互斥。
    ///
    /// 省略表示不引用（用网格资产材质或内联材质）。经
    /// [`crate::scene_material::normalize_material_ref`] 收敛：去空白、空串即不声明。
    #[serde(
        default,
        rename = "materialRef",
        skip_serializing_if = "Option::is_none"
    )]
    pub material_ref: Option<String>,
    /// 语义标签（如 `door` / `pickup` / `enemy`）；省略或空数组表示无标签。
    ///
    /// 写入前经 [`crate::normalize_tags`] 收敛：去首尾空白、丢空串、去重（保序）、
    /// 单标签截到 [`crate::NODE_TAG_MAX_LEN`] 个字符、总量截到 [`crate::MAX_NODE_TAGS`] 条。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// 频道列表（C20）：缺省 `["default"]`（不序列化）；`"*"` = 全频道共享。
    ///
    /// 写入前经 [`crate::channel::normalize_channels`] 收敛；空列表回退 `["default"]`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<Vec<String>>,
    /// 角色控制器配置（含基础属性 `base_attributes`）；省略表示非角色。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character: Option<CharacterSpec>,
    /// 可交互半径（世界单位）；省略表示该物件不可交互。
    ///
    /// 非有限值与 `<= 0` 一律按「不声明」处理（经 [`crate::normalize_interact_radius`]）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interact_radius: Option<f32>,
}

/// 物理刚体描述（预留）。当前 `NullBackend` 会忽略，`rapier` 后端会消费。
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct PhysicsDesc {
    /// "dynamic" | "static" | "kinematic"
    #[serde(
        default = "default_body_kind",
        skip_serializing_if = "is_default_body_kind"
    )]
    pub body: String,
    #[serde(default = "default_mass", skip_serializing_if = "is_default_mass")]
    pub mass: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restitution: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friction: Option<f32>,
    /// "box" | "sphere" | "cylinder"，缺省由 mesh 推导
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collider: Option<String>,
    /// 碰撞体半尺寸，缺省由 scale 推导
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half_extents: Option<[f32; 3]>,
    /// 连续碰撞检测（CCD）：高速物体不穿过薄墙。
    ///
    /// 省略表示「跟场景级 `physics.ccd`」（再缺省为开）；显式写 `false` 可让
    /// 单个物件退出 CCD（例如大量慢速道具，省掉 sweep 开销）。
    /// 后端不申报 `ccd` 能力时该字段无效。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd: Option<bool>,
    /// 碰撞门类（C19）：省略按 `body` 推导（static/dynamic → solid，kinematic → channel）。
    /// 旧场景不写该字段，序列化结果不变。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collision: Option<CollisionClass>,
    /// 关节（D-1b）：把这个刚体约束到对端刚体上。
    ///
    /// 写在**子节点**（声明约束的一方）的 `physics` 段里；对端按名字寻址。
    /// 后端不申报 `joints` 能力时该字段无效（装配记 skipped）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<JointDesc>,
}

impl PhysicsDesc {
    /// 生效的碰撞门类：显式 `collision` 优先，缺省按 `body` 推导。
    pub fn collision_class(&self) -> CollisionClass {
        self.collision
            .unwrap_or_else(|| CollisionClass::derive_for_body(&self.body))
    }
}

/// 关节描述（D-1b）：类型 + 锁定轴 + 限位。
///
/// 类型由 KHR_physics_joints 的逐轴 limit 声明映射而来（映射表见
/// `r3e-asset::gltf_physics`）：六轴全锁 = `fixed`、单角轴解锁 = `revolute`、
/// 单线性轴解锁 = `prismatic`、多角轴解锁或无声明 = `spherical`。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct JointDesc {
    /// 对端刚体所在物件的名字（场景内寻址）。
    #[serde(rename = "connectTo")]
    pub connect_to: String,
    /// "fixed" | "revolute" | "prismatic" | "spherical"。
    pub kind: String,
    /// 限位下界（revolute/prismatic：弧度或米）；省略 = 不限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_min: Option<f32>,
    /// 限位上界；省略 = 不限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_max: Option<f32>,
    /// 被同一关节约束的两物体是否互相碰撞；缺省 `false`。
    #[serde(
        default,
        rename = "enableCollision",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub enable_collision: bool,
}

impl JointDesc {
    /// 四类关节的合法类型名。
    pub const KINDS: [&'static str; 4] = ["fixed", "revolute", "prismatic", "spherical"];

    /// 类型名是否合法。未知类型装配期按 skipped 处理，不让资产失败。
    pub fn is_known_kind(&self) -> bool {
        Self::KINDS.contains(&self.kind.as_str())
    }
}

/// 场景级物理配置：对应场景 JSON 顶层 `physics` 字段。
///
/// 所有字段都是可选的，缺省值由 `r3e_physics::PhysicsConfig` 决定：
/// 默认 enabled=false（物理关闭）、backend 由构建决定（有 rapier 就是 "rapier"，否则 "null"）、
/// 重力 -9.81、地面 y=0。
///
/// `"builtin"` 已移除：旧场景写它会在加载时告警并改用 `"rapier"`（见
/// `PhysicsConfig::from_scene`），不会静默沿用旧近似实现。
#[derive(Debug, Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct PhysicsSceneDesc {
    /// 是否启用物理模拟。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// "null"（空转，只登记刚体）| "rapier"（真物理，需构建时启用）。
    /// 已移除的 "builtin" 会被加载期告警并映射到 "rapier"。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// 重力加速度向量，缺省 [0.0, -9.81, 0.0]。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gravity: Option<[f32; 3]>,
    /// 地面平面高度，缺省 0.0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<f32>,
    /// 所有刚体的 CCD 缺省开关（逐物件 `physics.ccd` 优先）。
    ///
    /// 缺省 `true`：后端申报 `ccd` 能力时默认开启，避免「高速物件穿墙」
    /// 这种一看就是缺陷的表现。脚本可用 `physics_set_ccd(false)` 全局关。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ccd: Option<bool>,
}

fn default_body_kind() -> String {
    "dynamic".to_string()
}
fn default_mass() -> f32 {
    1.0
}

/// `PhysicsDesc::body` 的缺省值是 `"dynamic"`：等于缺省值时不写进 JSON。
fn is_default_body_kind(body: &str) -> bool {
    body == "dynamic"
}

/// `PhysicsDesc::mass` 的缺省值是 `1.0`：等于缺省值时不写进 JSON。
fn is_default_mass(mass: &f32) -> bool {
    *mass == 1.0
}
