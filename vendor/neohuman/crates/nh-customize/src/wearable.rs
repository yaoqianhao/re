//! 四类装扮（服装 / 毛发 / 纹身 / 装备）的统一数据模型。
//!
//! 设计口径（与《neohuman-装饰与穿戴系统扩展方案》一致）：
//!
//! | 类别 | 载体 Carrier | 绑定 Binding | 落地方式 |
//! | --- | --- | --- | --- |
//! | 服装 Clothing | Mesh | Skinned | 隐藏被覆盖的 body section + 追加蒙皮夹具/网格 |
//! | 毛发 Hair | Mesh | Skinned | 追加附着骨链（软性），网格随骨驱动 |
//! | 纹身 Tattoo | Texture | Decal | 不碰几何，只出 decal 层配方（未做 CPU 纹理合成时如实记账） |
//! | 装备 Equipment | Mesh | RigidSocket 或 Skinned | 刚性件挂 UE 挂点骨（不进 joints）；软性件走骨链 |
//!
//! 「装扮定义」只描述意图，不解析资产路径；装配由 `nh-io::wardrobe_apply` 执行。
//! 这里的每个判定都必须是纯函数，便于在单元测试里穷举合法性矩阵。

use crate::wardrobe::{BodyRegion, BoneOffset, GarmentSlot};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// 装扮定义的 schema 标识（写进契约与参数快照）。
pub const WEARABLE_SCHEMA: &str = "nh-wearable/1";

/// 四类装扮。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WearableCategory {
    Clothing,
    Hair,
    Tattoo,
    Equipment,
}

impl WearableCategory {
    pub fn key(self) -> &'static str {
        match self {
            WearableCategory::Clothing => "clothing",
            WearableCategory::Hair => "hair",
            WearableCategory::Tattoo => "tattoo",
            WearableCategory::Equipment => "equipment",
        }
    }

    /// 从配方字符串解析；未知类别返回 `None`（由调用方记 unsupported，绝不静默当服装处理）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "clothing" | "garment" | "cloth" => Some(WearableCategory::Clothing),
            "hair" => Some(WearableCategory::Hair),
            "tattoo" | "decal" => Some(WearableCategory::Tattoo),
            "equipment" | "gear" | "prop" => Some(WearableCategory::Equipment),
            _ => None,
        }
    }

    /// 该类装扮允许的载体。写错类别/载体组合会在解析阶段被拦下。
    pub fn allowed_carriers(self) -> &'static [Carrier] {
        match self {
            WearableCategory::Clothing | WearableCategory::Hair | WearableCategory::Equipment => {
                &[Carrier::Mesh]
            }
            WearableCategory::Tattoo => &[Carrier::Texture],
        }
    }

    pub fn allowed_bindings(self) -> &'static [Binding] {
        match self {
            WearableCategory::Clothing | WearableCategory::Hair => &[Binding::Skinned],
            WearableCategory::Tattoo => &[Binding::Decal],
            WearableCategory::Equipment => &[Binding::RigidSocket, Binding::Skinned],
        }
    }

    pub fn all() -> [WearableCategory; 4] {
        [
            WearableCategory::Clothing,
            WearableCategory::Hair,
            WearableCategory::Tattoo,
            WearableCategory::Equipment,
        ]
    }
}

/// 载体：装扮「挂什么」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Carrier {
    #[default]
    Mesh,
    Bone,
    Texture,
}

impl Carrier {
    pub fn key(self) -> &'static str {
        match self {
            Carrier::Mesh => "mesh",
            Carrier::Bone => "bone",
            Carrier::Texture => "texture",
        }
    }
}

/// 绑定：装扮「怎么跟随身体」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Binding {
    /// 刚性件：整件挂在一个 UE socket（socket 解析到具体骨）上，绝不参与蒙皮。
    #[default]
    RigidSocket,
    /// 软性件：蒙皮 + 附着骨链驱动（毛发、披风、裙摆）。
    Skinned,
    /// 贴花：只写纹理层配方，不动几何。
    Decal,
}

impl Binding {
    pub fn key(self) -> &'static str {
        match self {
            Binding::RigidSocket => "rigid_socket",
            Binding::Skinned => "skinned",
            Binding::Decal => "decal",
        }
    }
}

/// 覆盖区间的左右侧（左右分开隐藏才谈得上「单侧护臂」）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Both,
    Left,
    Right,
}

/// 一段覆盖区域：区域 + 侧 + 上下界（0..1，用于「短袖/长袖」这类长度区分）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegionSpan {
    pub region: BodyRegion,
    #[serde(default)]
    pub side: Side,
    /// 沿区域的归一化区间 `[起, 止]`；缺省为整段 `[0,1]`。
    #[serde(default = "full_span")]
    pub span: [f32; 2],
}

fn full_span() -> [f32; 2] {
    [0.0, 1.0]
}

impl RegionSpan {
    pub fn new(region: BodyRegion) -> Self {
        Self {
            region,
            side: Side::Both,
            span: full_span(),
        }
    }
}

/// 软性件的附着骨链参数。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SoftChain {
    /// 附着骨（锚点），例如 `head`、`spine_03`。
    /// 给了 `chain` 时可以省略，解析期会取 `chain[0]` 回填。
    #[serde(default)]
    pub parent_bone: String,
    /// 显式宿主骨链（父 → 子）。给了就按这些**既有**骨驱动，不再生成 `nh_*_soft_*` 骨；
    /// 留空则由 `segments` 现场生成骨链并挂到 `parent_bone` 下。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<String>,
    /// 链段数（1..=8）：每段一根骨，逐级挂接。
    #[serde(default = "one_segment")]
    pub segments: u8,
    /// 是否给本件自建骨链追加摆动旋转通道（默认 true）。
    /// 仅对「自建骨链」生效：`chain` 显式给了宿主骨时那些骨已被源动画驱动，
    /// 再叠摆动会改写既有通道，此时本开关被忽略。
    #[serde(default = "yes")]
    pub sway: bool,
    /// 单段骨长（米）。
    #[serde(default = "soft_len")]
    pub segment_length_m: f32,
    /// 刚度 / 阻尼 / 重力倍数，仅记录给引擎侧物理模拟，不参与几何烘焙。
    #[serde(default = "half")]
    pub stiffness: f32,
    #[serde(default = "half")]
    pub damping: f32,
    #[serde(default = "one")]
    pub gravity: f32,
    /// 多链分组数（1..=8）。大于 1 时按 `group_by` 把本件网格切成 N 个组，
    /// 每组各自生成一条骨链、各自摆动，实现「左右两缕长发独立甩动」；
    /// 等于 1 时行为与旧配方完全一致（单链，骨名不带组号）。
    #[serde(default = "one_group")]
    pub groups: u8,
    /// 分组依据：`azimuth`（绕锚点骨竖直轴的方位角扇区，默认）或
    /// `vertex_order`（按顶点序号等分，用于无明确环绕结构的悬挂类软件）。
    #[serde(default = "azimuth")]
    pub group_by: String,
    /// 逐组覆盖：给某组单独指定节数/段长/刚度等；未列出的组沿用顶层参数。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_overrides: Vec<SoftGroupOverride>,
}

/// 单条链的参数覆盖。字段全为 `Option`，`None` 表示沿用 `SoftChain` 顶层值。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SoftGroupOverride {
    /// 组序号（0 起）；缺省按数组下标。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_length_m: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stiffness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gravity: Option<f32>,
}

/// 解析后的单链参数（顶层值 + 逐组覆盖合并的结果）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct SoftGroupParams {
    pub group: u8,
    pub segments: u8,
    pub segment_length_m: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
}

impl SoftChain {
    /// 生效的分组数：夹到 1..=8；显式给了宿主骨链且不摆动时恒为 1
    /// （宿主骨已被源动画驱动，拆组只会把既有骨切成多段，语义不成立）。
    pub fn resolved_groups(&self) -> u8 {
        if !self.chain.is_empty() && !self.sway {
            return 1;
        }
        self.groups.clamp(1, 8)
    }

    /// 分组依据归一化：只认 `vertex_order`，其余一律按 `azimuth`。
    pub fn resolved_group_by(&self) -> &'static str {
        match self.group_by.trim() {
            "vertex_order" => "vertex_order",
            _ => "azimuth",
        }
    }

    /// 取第 `group` 组的生效参数。
    pub fn group_params(&self, group: u8) -> SoftGroupParams {
        let ov = self
            .group_overrides
            .iter()
            .enumerate()
            .find(|(i, o)| o.group.unwrap_or(*i as u8) == group)
            .map(|(_, o)| o);
        SoftGroupParams {
            group,
            segments: ov
                .and_then(|o| o.segments)
                .unwrap_or(self.segments)
                .clamp(1, 8),
            segment_length_m: ov
                .and_then(|o| o.segment_length_m)
                .unwrap_or(self.segment_length_m),
            stiffness: ov.and_then(|o| o.stiffness).unwrap_or(self.stiffness),
            damping: ov.and_then(|o| o.damping).unwrap_or(self.damping),
            gravity: ov.and_then(|o| o.gravity).unwrap_or(self.gravity),
        }
    }
}

fn one_group() -> u8 {
    1
}
fn azimuth() -> String {
    "azimuth".to_string()
}
fn one_segment() -> u8 {
    1
}
fn yes() -> bool {
    true
}
fn soft_len() -> f32 {
    0.08
}
fn half() -> f32 {
    0.5
}
fn one() -> f32 {
    1.0
}

/// 刚性件的挂点绑定。`bone` 由 emit 侧用真实骨架的 socket 表解析后回填。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SocketBind {
    /// UE 挂点名，例如 `weapon_r`、`backpack`。
    pub socket: String,
    /// 解析出的骨名；配方不写，由骨架 socket 表解析。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
    #[serde(default)]
    pub offset: BoneOffset,
}

/// 纹身的纹理层配方（decal 通道）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextureLayer {
    /// 纹理资源键（UE 资产路径 / 贴图文件名）。
    pub texture: String,
    /// 目标材质通道，默认 base_color。
    #[serde(default = "base_color")]
    pub channel: String,
    #[serde(default = "white")]
    pub tint: [f32; 3],
    #[serde(default = "one")]
    pub opacity: f32,
    /// 混合模式：decal / multiply / overlay。
    #[serde(default = "decal_mode")]
    pub blend: String,
}

fn base_color() -> String {
    "base_color".to_string()
}
fn decal_mode() -> String {
    "decal".to_string()
}
fn white() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

/// 适配缩放：单个数 = 三轴等比；三元数组 = 逐轴非等比。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FitScale {
    Uniform(f32),
    NonUniform([f32; 3]),
}

impl Default for FitScale {
    fn default() -> Self {
        FitScale::Uniform(1.0)
    }
}

impl FitScale {
    pub fn xyz(self) -> [f32; 3] {
        match self {
            FitScale::Uniform(s) => [s; 3],
            FitScale::NonUniform(a) => a,
        }
    }

    pub fn to_json(self) -> serde_json::Value {
        match self {
            FitScale::Uniform(s) => serde_json::json!(round6(s)),
            FitScale::NonUniform(a) => {
                serde_json::json!([round6(a[0]), round6(a[1]), round6(a[2])])
            }
        }
    }
}

/// 自动对位的缩放基准轴（按目标区域包围盒在该轴上的尺寸等比/单轴缩放）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitAxis {
    X,
    Y,
    Z,
}

impl FitAxis {
    pub fn key(self) -> &'static str {
        match self {
            FitAxis::X => "x",
            FitAxis::Y => "y",
            FitAxis::Z => "z",
        }
    }
}

/// 自动对位的对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitAlign {
    CenterX,
    CenterY,
    CenterZ,
    Top,
    Bottom,
}

impl FitAlign {
    pub fn key(self) -> &'static str {
        match self {
            FitAlign::CenterX => "center_x",
            FitAlign::CenterY => "center_y",
            FitAlign::CenterZ => "center_z",
            FitAlign::Top => "top",
            FitAlign::Bottom => "bottom",
        }
    }
}

/// 贴合方式（对标 Blender `Shrinkwrap` 的 Wrap Method）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShrinkwrapMode {
    /// 最近表面点：任意初始位置都能吸，宽松部位会被压向体表。
    NearestSurface,
    /// 沿轴双向投射：只贴合轴向上看得见的那一层表面（`axis` 必填）。
    Project,
}

impl ShrinkwrapMode {
    pub fn key(self) -> &'static str {
        match self {
            ShrinkwrapMode::NearestSurface => "nearest_surface",
            ShrinkwrapMode::Project => "project",
        }
    }
}

fn shrinkwrap_mode_default() -> ShrinkwrapMode {
    ShrinkwrapMode::NearestSurface
}

fn shrinkwrap_offset_default() -> f32 {
    // 2mm：与 `nh_body::ReshapeOptions::margin_m`、verify 的 HEAD_MARGIN_M 同一口径。
    2.0
}

/// 贴合参数（`fit.shrinkwrap`）：把已装配的服装顶点吸到目标体表，保留给定间隙。
///
/// 分工：`fit.auto` 负责**粗对位**（包围盒尺度、居中/顶对齐），本项负责**表面级**贴合。
/// 只对真实网格件生效；头发/发冠等头部附件跳过（它们按头部骨链刚体跟随，吸附会把发型压扁）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShrinkwrapDef {
    #[serde(default = "shrinkwrap_mode_default")]
    pub mode: ShrinkwrapMode,
    /// 目标间隙（毫米）：正 = 体表外，负 = 体表内（内衬/贴花）。
    #[serde(default = "shrinkwrap_offset_default")]
    pub offset_mm: f32,
    /// `project` 模式的投射轴；`nearest_surface` 忽略。缺省 = Z。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<FitAxis>,
    /// 最大吸附位移（毫米）。缺省 = 不限；超出保持原位，避免宽松衣摆被压扁。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_distance_mm: Option<f32>,
    /// 位移强度 0..1（Blender 顶点组权重的整体版本）。
    #[serde(default = "one")]
    pub weight: f32,
    /// 邻接平滑迭代次数（0..16）。会摊平位移、牺牲严格间隙，默认 0。
    #[serde(default)]
    pub smooth: u32,
    /// 是否也吸「壳内侧」顶点。默认 false：保留双面壳厚度。
    #[serde(default)]
    pub include_inner: bool,
}

impl Default for ShrinkwrapDef {
    fn default() -> Self {
        Self {
            mode: ShrinkwrapMode::NearestSurface,
            offset_mm: shrinkwrap_offset_default(),
            axis: None,
            max_distance_mm: None,
            weight: 1.0,
            smooth: 0,
            include_inner: false,
        }
    }
}

impl ShrinkwrapDef {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": self.mode.key(),
            "offset_mm": round6(self.offset_mm),
            "axis": self.axis.map(FitAxis::key),
            "max_distance_mm": self.max_distance_mm.map(round6),
            "weight": round6(self.weight),
            "smooth": self.smooth,
            "include_inner": self.include_inner,
        })
    }
}

/// 自动对位：按身体区域包围盒（`region`）或锚骨原点（`bone`）对齐。
///
/// `region` 与 `bone` 必须二选一；`fit_axis` 只能配 `region`（骨骼没有尺寸）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutoFit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<BodyRegion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
    /// 按区域在哪个轴上的尺寸定缩放比例；不给则不做尺寸归一，只做对齐。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_axis: Option<FitAxis>,
    /// 目标尺寸占比（1.0 = 与区域同宽/同高）。
    #[serde(default = "one")]
    pub fill: f32,
    /// 三轴同时按该比例缩放（默认 true）；false 时只缩放 `fit_axis` 指定的轴。
    #[serde(default = "auto_uniform_default")]
    pub uniform: bool,
    #[serde(default)]
    pub align: Vec<FitAlign>,
}

fn auto_uniform_default() -> bool {
    true
}

impl Default for AutoFit {
    fn default() -> Self {
        Self {
            region: None,
            bone: None,
            fit_axis: None,
            fill: 1.0,
            uniform: true,
            align: Vec::new(),
        }
    }
}

/// 一件装扮的适配变换（纯几何层，不进骨架）：
/// `p' = R · (S · (p − C)) + C + T`，`C` 为源网格包围盒中心，
/// 之后叠加 `auto` 的对位修正。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitDef {
    #[serde(default)]
    pub scale: FitScale,
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default = "identity_quat")]
    pub rotation: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoFit>,
    /// 表面级贴合（对标 Blender Shrinkwrap）。缺省 = 不做。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shrinkwrap: Option<ShrinkwrapDef>,
}

fn identity_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

impl Default for FitDef {
    fn default() -> Self {
        Self {
            scale: FitScale::Uniform(1.0),
            translation: [0.0; 3],
            rotation: identity_quat(),
            auto: None,
            shrinkwrap: None,
        }
    }
}

impl FitDef {
    /// 是否完全不变（全 1 / 零偏移 / 单位旋转 / 无 auto / 无 shrinkwrap）。
    pub fn is_identity(&self) -> bool {
        self.scale.xyz().iter().all(|s| (*s - 1.0).abs() < 1e-9)
            && self.translation.iter().all(|t| t.abs() < 1e-9)
            && (self.rotation[0].abs() < 1e-9
                && self.rotation[1].abs() < 1e-9
                && self.rotation[2].abs() < 1e-9
                && (self.rotation[3] - 1.0).abs() < 1e-9)
            && self.auto.is_none()
            && self.shrinkwrap.is_none()
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "scale": self.scale.to_json(),
            "translation": self.translation.map(round6),
            "rotation": self.rotation.map(round6),
            "auto": self.auto.as_ref().map(|a| serde_json::json!({
                "region": a.region.map(|r| format!("{r:?}").to_ascii_lowercase()),
                "bone": a.bone,
                "fit_axis": a.fit_axis.map(FitAxis::key),
                "fill": round6(a.fill),
                "uniform": a.uniform,
                "align": a.align.iter().map(|x| x.key()).collect::<Vec<_>>(),
            })),
        });
        // 只有真的写了 `fit.shrinkwrap` 才出现该键：未配置的配方契约与 0.9.50
        // 逐字段一致（不让一个新功能的空值改掉所有既有产物的契约字节）。
        if let Some(sw) = &self.shrinkwrap {
            v["shrinkwrap"] = sw.to_json();
        }
        v
    }
}

/// 一件装扮的完整定义。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WearableDef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub category: WearableCategory,
    /// 槽位；纹身固定占用共享的 `skin:decor`（不进 GarmentSlot）。
    #[serde(default)]
    pub slot: GarmentSlot,
    /// 覆盖层级；缺省取 `slot.layer()`。数字越大越靠外。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u8>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub carrier: Carrier,
    #[serde(default)]
    pub binding: Binding,
    /// 网格资源键。为空时必须显式开 `fixture`。
    #[serde(default)]
    pub mesh: String,
    #[serde(default)]
    pub regions: Vec<RegionSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<SocketBind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft: Option<SoftChain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<TextureLayer>,
    #[serde(default)]
    pub morph_follow: Vec<String>,
    #[serde(default)]
    pub material_params: BTreeMap<String, f32>,
    /// 适配变换（缩放/偏移/自动对位）。缺省为空 = 源网格原样装配。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<FitDef>,
    /// 没有真实网格资产时，用可复现的最小几何夹具验证装配结构（外观不代表真实服装）。
    #[serde(default)]
    pub fixture: bool,
}

impl Default for WearableDef {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            category: WearableCategory::Clothing,
            slot: GarmentSlot::Torso,
            layer: None,
            priority: 0,
            carrier: Carrier::Mesh,
            binding: Binding::Skinned,
            mesh: String::new(),
            regions: Vec::new(),
            socket: None,
            soft: None,
            texture: None,
            morph_follow: Vec::new(),
            material_params: BTreeMap::new(),
            fit: None,
            fixture: false,
        }
    }
}

/// 校验问题（code 稳定，便于测试与外部消费）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WearableIssue {
    pub code: &'static str,
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for WearableIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}（{}）：{}", self.field, self.code, self.message)
    }
}

/// 占用键：决定「谁顶掉谁」。同一占用键只能有一件生效。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OccupancyKey {
    /// 服装/毛发/软性装备按槽位互斥。
    Slot(GarmentSlot),
    /// 纹身共享一条皮肤装饰栈（多层叠加，不互斥）。
    SkinDecor,
    /// 刚性件按挂点互斥：一个 socket 只能挂一件。
    Socket(String),
}

impl OccupancyKey {
    pub fn key(&self) -> String {
        match self {
            OccupancyKey::Slot(s) => format!("slot:{s:?}").to_ascii_lowercase(),
            OccupancyKey::SkinDecor => "skin:decor".to_string(),
            OccupancyKey::Socket(s) => format!("socket:{s}"),
        }
    }

    /// 纹身栈是叠加关系，不做互斥裁决。
    pub fn exclusive(&self) -> bool {
        !matches!(self, OccupancyKey::SkinDecor)
    }
}

impl WearableDef {
    pub fn layer(&self) -> u8 {
        self.layer.unwrap_or_else(|| self.slot.layer())
    }

    pub fn occupancy(&self) -> OccupancyKey {
        if self.category == WearableCategory::Tattoo {
            return OccupancyKey::SkinDecor;
        }
        if self.category == WearableCategory::Equipment && self.binding == Binding::RigidSocket {
            let sock = self
                .socket
                .as_ref()
                .map(|s| s.socket.clone())
                .unwrap_or_default();
            return OccupancyKey::Socket(sock);
        }
        OccupancyKey::Slot(self.slot)
    }

    /// 覆盖的身体区域（纹身不隐藏 body section）。
    pub fn hidden_regions(&self) -> BTreeSet<BodyRegion> {
        if self.category == WearableCategory::Tattoo {
            return BTreeSet::new();
        }
        self.regions.iter().map(|r| r.region).collect()
    }

    /// 是否需要追加附着骨链。
    pub fn needs_soft_chain(&self) -> bool {
        self.binding == Binding::Skinned && self.soft.is_some()
    }

    /// 结构校验。返回问题列表（空 = 合法）。
    pub fn validate(&self) -> Vec<WearableIssue> {
        let mut out = Vec::new();
        let mut push = |code: &'static str, field: &str, message: String| {
            out.push(WearableIssue {
                code,
                field: field.to_string(),
                message,
            });
        };

        if self.id.trim().is_empty() {
            push("W_ID", "id", "装扮 id 不能为空".into());
        }
        if !self
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            push(
                "W_ID_CHARSET",
                "id",
                "id 只允许 ASCII 字母数字与 `_`/`-`（要进节点名与契约键）".into(),
            );
        }

        // 1) 载体 / 绑定合法性矩阵
        if !self.category.allowed_carriers().contains(&self.carrier) {
            let allowed: Vec<&str> = self
                .category
                .allowed_carriers()
                .iter()
                .map(|c| c.key())
                .collect();
            push(
                "W_CARRIER",
                "carrier",
                format!(
                    "类别 {} 只允许载体 {:?}，收到 {}",
                    self.category.key(),
                    allowed,
                    self.carrier.key()
                ),
            );
        }
        if !self.category.allowed_bindings().contains(&self.binding) {
            let allowed: Vec<&str> = self
                .category
                .allowed_bindings()
                .iter()
                .map(|b| b.key())
                .collect();
            push(
                "W_BINDING",
                "binding",
                format!(
                    "类别 {} 只允许绑定 {:?}，收到 {}",
                    self.category.key(),
                    allowed,
                    self.binding.key()
                ),
            );
        }

        // 2) 网格 / 夹具
        if self.category != WearableCategory::Tattoo {
            if self.mesh.trim().is_empty() && !self.fixture {
                push(
                    "W_NO_MESH",
                    "mesh",
                    "既无网格资源键也未启用 fixture：无法装配".into(),
                );
            }
            if !self.mesh.trim().is_empty() && self.fixture {
                push(
                    "W_FIXTURE_CONFLICT",
                    "fixture",
                    "同时给了真实网格与 fixture：语义冲突，二选一".into(),
                );
            }
        }

        // 3) 覆盖区域
        for (i, r) in self.regions.iter().enumerate() {
            if r.span[0] < 0.0 || r.span[1] > 1.0 || r.span[0] > r.span[1] {
                push(
                    "W_SPAN",
                    "regions",
                    format!("regions[{i}].span = {:?} 必须满足 0 ≤ 起 ≤ 止 ≤ 1", r.span),
                );
            }
        }
        if self.category == WearableCategory::Clothing && self.regions.is_empty() {
            push(
                "W_NO_REGION",
                "regions",
                "服装至少要声明一个覆盖区域（否则隐藏区为空、装配无意义）".into(),
            );
        }

        // 4) 刚性件挂点
        if self.binding == Binding::RigidSocket {
            match &self.socket {
                None => push(
                    "W_NO_SOCKET",
                    "socket",
                    "刚性件必须声明 socket（UE 挂点名）".into(),
                ),
                Some(s) if s.socket.trim().is_empty() => push(
                    "W_NO_SOCKET",
                    "socket",
                    "socket.socket 不能为空字符串".into(),
                ),
                Some(s) => {
                    let q = s.offset.rotation;
                    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
                    if (len - 1.0).abs() > 1e-3 {
                        push(
                            "W_SOCKET_ROT",
                            "socket.offset.rotation",
                            format!("四元数未归一（模长 {len:.4}）"),
                        );
                    }
                    if !q.iter().all(|v| v.is_finite())
                        || !s.offset.translation.iter().all(|v| v.is_finite())
                    {
                        push("W_SOCKET_NAN", "socket.offset", "偏移含 NaN/Inf".into());
                    }
                }
            }
        }

        // 5) 软性骨链
        if self.category == WearableCategory::Hair && self.soft.is_none() {
            push(
                "W_HAIR_NO_SOFT",
                "soft",
                "毛发必须给附着骨链（软性件按附着骨驱动，不允许硬贴头皮）".into(),
            );
        }
        if let Some(s) = &self.soft {
            if s.parent_bone.trim().is_empty() && s.chain.is_empty() {
                push(
                    "W_SOFT_PARENT",
                    "soft.parent_bone",
                    "锚点骨不能为空（或给 soft.chain 显式宿主骨链）".into(),
                );
            }
            if s.chain.iter().any(|b| b.trim().is_empty()) {
                push(
                    "W_SOFT_CHAIN",
                    "soft.chain",
                    "soft.chain 里不能出现空骨名".into(),
                );
            }
            if s.segments == 0 || s.segments > 8 {
                push(
                    "W_SOFT_SEGMENTS",
                    "soft.segments",
                    format!("链段数 {} 超出 1..=8", s.segments),
                );
            }
            if !(s.segment_length_m.is_finite() && s.segment_length_m > 0.0) {
                push(
                    "W_SOFT_LEN",
                    "soft.segment_length_m",
                    format!("段长必须为正有限值，收到 {}", s.segment_length_m),
                );
            }
            for (name, v, lo, hi) in [
                ("stiffness", s.stiffness, 0.0, 1.0),
                ("damping", s.damping, 0.0, 1.0),
                ("gravity", s.gravity, 0.0, 4.0),
            ] {
                if !(v.is_finite() && v >= lo && v <= hi) {
                    push(
                        "W_SOFT_RANGE",
                        "soft",
                        format!("{name} = {v} 超出 [{lo}, {hi}]"),
                    );
                }
            }
            if self.binding != Binding::Skinned {
                push(
                    "W_SOFT_BINDING",
                    "soft",
                    "给了骨链却不是 skinned 绑定：刚性件不应用骨链".into(),
                );
            }
            // 多链分组
            if s.groups == 0 || s.groups > 8 {
                push(
                    "W_SOFT_GROUPS",
                    "soft.groups",
                    format!("分组数 {} 超出 1..=8", s.groups),
                );
            }
            let by = s.group_by.trim();
            if by != "azimuth" && by != "vertex_order" {
                push(
                    "W_SOFT_GROUP_BY",
                    "soft.group_by",
                    format!("分组依据 {by:?} 不认识（只支持 azimuth / vertex_order）"),
                );
            }
            if s.groups > 1 && !s.chain.is_empty() && !s.sway {
                push(
                    "W_SOFT_GROUPS_HOST_CHAIN",
                    "soft.groups",
                    format!(
                        "分组数 {} 但复用宿主骨链且 sway=false：宿主骨已被源动画驱动，无法拆成多链（生效分组回落为 1）",
                        s.groups
                    ),
                );
            }
            let groups_n = s.groups.clamp(1, 8);
            for (i, o) in s.group_overrides.iter().enumerate() {
                let g = o.group.unwrap_or(i as u8);
                if o.group.is_some() && o.group != Some(i as u8) {
                    push(
                        "W_SOFT_GROUP_INDEX",
                        "soft.group_overrides",
                        format!("group_overrides[{i}].group = {g} 与数组下标不一致，易生歧义"),
                    );
                }
                if g >= groups_n {
                    push(
                        "W_SOFT_GROUP_RANGE",
                        "soft.group_overrides",
                        format!("group_overrides[{i}] 指向组 {g}，但生效分组数只有 {groups_n}"),
                    );
                }
                if let Some(seg) = o.segments {
                    if seg == 0 || seg > 8 {
                        push(
                            "W_SOFT_SEGMENTS",
                            "soft.group_overrides",
                            format!("group_overrides[{i}].segments = {seg} 超出 1..=8"),
                        );
                    }
                }
                if let Some(len) = o.segment_length_m {
                    if !(len.is_finite() && len > 0.0) {
                        push(
                            "W_SOFT_LEN",
                            "soft.group_overrides",
                            format!("group_overrides[{i}].segment_length_m = {len} 必须为正有限值"),
                        );
                    }
                }
                for (name, v, lo, hi) in [
                    ("stiffness", o.stiffness, 0.0, 1.0),
                    ("damping", o.damping, 0.0, 1.0),
                    ("gravity", o.gravity, 0.0, 4.0),
                ] {
                    if let Some(v) = v {
                        if !(v.is_finite() && v >= lo && v <= hi) {
                            push(
                                "W_SOFT_RANGE",
                                "soft.group_overrides",
                                format!("group_overrides[{i}].{name} = {v} 超出 [{lo}, {hi}]"),
                            );
                        }
                    }
                }
            }
        }

        // 6) 纹身纹理层
        if self.category == WearableCategory::Tattoo {
            match &self.texture {
                None => push(
                    "W_TATTOO_NO_TEXTURE",
                    "texture",
                    "纹身必须给纹理层（texture）".into(),
                ),
                Some(t) => {
                    if t.texture.trim().is_empty() {
                        push(
                            "W_TATTOO_TEXTURE",
                            "texture.texture",
                            "纹理键不能为空".into(),
                        );
                    }
                    if !(t.opacity.is_finite() && (0.0..=1.0).contains(&t.opacity)) {
                        push(
                            "W_TATTOO_OPACITY",
                            "texture.opacity",
                            format!("opacity = {} 超出 [0,1]", t.opacity),
                        );
                    }
                }
            }
            if self.soft.is_some() {
                push("W_TATTOO_SOFT", "soft", "纹身是贴花，不应带骨链".into());
            }
            if !self.mesh.trim().is_empty() {
                push(
                    "W_TATTOO_MESH",
                    "mesh",
                    "纹身不落几何（方案 I5：禁止几何贴片）".into(),
                );
            }
        }

        // 7) 材质参数
        for (k, v) in &self.material_params {
            if !v.is_finite() {
                push(
                    "W_MAT_NAN",
                    "material_params",
                    format!("材质参数 {k} 不是有限值"),
                );
            }
        }

        // 8) 适配变换（fit）
        if let Some(fit) = &self.fit {
            let s = fit.scale.xyz();
            if !s.iter().all(|v| v.is_finite() && *v > 0.0) {
                push(
                    "W_FIT_SCALE",
                    "fit.scale",
                    format!("缩放必须为正有限值，收到 {s:?}"),
                );
            }
            if !fit.translation.iter().all(|v| v.is_finite()) {
                push("W_FIT_NAN", "fit.translation", "偏移含 NaN/Inf".into());
            }
            let q = fit.rotation;
            let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
            if !q.iter().all(|v| v.is_finite()) || (len - 1.0).abs() > 1e-3 {
                push(
                    "W_FIT_ROT",
                    "fit.rotation",
                    format!("四元数必须为单位四元数（模长 {len:.4}）"),
                );
            }
            if let Some(auto) = &fit.auto {
                match (&auto.region, auto.bone.as_deref()) {
                    (None, None) => push(
                        "W_FIT_AUTO_TARGET",
                        "fit.auto",
                        "自动对位必须给 region 或 bone 之一作为对位基准".into(),
                    ),
                    (Some(_), Some(_)) => push(
                        "W_FIT_AUTO_TARGET",
                        "fit.auto",
                        "自动对位的 region 与 bone 只能二选一".into(),
                    ),
                    _ => {}
                }
                if auto.fit_axis.is_some() && auto.region.is_none() {
                    push(
                        "W_FIT_AXIS",
                        "fit.auto.fit_axis",
                        "fit_axis 需要 region（骨骼没有尺寸可比）".into(),
                    );
                }
                if !(auto.fill.is_finite() && auto.fill > 0.0) {
                    push(
                        "W_FIT_FILL",
                        "fit.auto.fill",
                        format!("fill 必须为正有限值，收到 {}", auto.fill),
                    );
                }
                if auto.bone.as_deref().map(str::trim) == Some("") {
                    push("W_FIT_AUTO_TARGET", "fit.auto.bone", "骨名不能为空".into());
                }
            }
            if let Some(sw) = &fit.shrinkwrap {
                if !sw.offset_mm.is_finite() || sw.offset_mm.abs() > 200.0 {
                    push(
                        "W_FIT_SHRINKWRAP_OFFSET",
                        "fit.shrinkwrap.offset_mm",
                        format!(
                            "offset_mm 必须是 [-200, 200] 内的有限值（毫米），收到 {}",
                            sw.offset_mm
                        ),
                    );
                }
                if !(sw.weight.is_finite() && (0.0..=1.0).contains(&sw.weight)) {
                    push(
                        "W_FIT_SHRINKWRAP_WEIGHT",
                        "fit.shrinkwrap.weight",
                        format!("weight 必须落在 [0, 1]，收到 {}", sw.weight),
                    );
                }
                if sw.smooth > 16 {
                    push(
                        "W_FIT_SHRINKWRAP_SMOOTH",
                        "fit.shrinkwrap.smooth",
                        format!("smooth 超过 16 轮会明显破坏间隙，收到 {}", sw.smooth),
                    );
                }
                if let Some(d) = sw.max_distance_mm {
                    if !(d.is_finite() && d > 0.0) {
                        push(
                            "W_FIT_SHRINKWRAP_MAX_DISTANCE",
                            "fit.shrinkwrap.max_distance_mm",
                            format!(
                                "max_distance_mm 必须为正有限值（0 表示不限请省略该键），收到 {d}"
                            ),
                        );
                    }
                }
                if sw.mode == ShrinkwrapMode::Project && sw.axis.is_none() {
                    push(
                        "W_FIT_SHRINKWRAP_AXIS",
                        "fit.shrinkwrap.axis",
                        "project 模式必须给 axis（x / y / z）".into(),
                    );
                }
                // 头部附件：目标表面只有 head 子树，没有距离上限时「最近头皮」会把
                // 30cm 外的发梢也拉到颅骨上（形态直接毁掉）。必须显式给上限。
                if matches!(self.slot, GarmentSlot::Hair | GarmentSlot::Head)
                    || self.category == WearableCategory::Hair
                {
                    if sw.max_distance_mm.is_none() {
                        push(
                            "W_FIT_SHRINKWRAP_HEAD_LIMIT",
                            "fit.shrinkwrap.max_distance_mm",
                            "头部附件（头发/发冠）的贴合必须给 max_distance_mm（建议 15–40）：\
                             没有距离上限时长发垂落段会被吸到颅骨上"
                                .into(),
                        );
                    }
                }
            }
            if self.category == WearableCategory::Tattoo {
                push(
                    "W_FIT_TATTOO",
                    "fit",
                    "纹身是贴花，不落几何，不接受 fit".into(),
                );
            }
            if self.fixture && !fit.is_identity() {
                push(
                    "W_FIT_FIXTURE",
                    "fit",
                    "夹具几何本身已按锚点生成，不接受非平凡 fit（避免掩盖真实对位问题）".into(),
                );
            }
        }

        out
    }
}

/// 配方里「一件装扮」认得的键（其余键一律进 unsupported，不静默忽略）。
pub const WEARABLE_KEYS: &[&str] = &[
    "id",
    "name",
    "category",
    "slot",
    "layer",
    "priority",
    "carrier",
    "binding",
    "mesh",
    "regions",
    "socket",
    "soft",
    "texture",
    "morph_follow",
    "material_params",
    "fit",
    "fixture",
];

/// 配方 `wardrobe` 段解析结果。
pub struct OutfitParse {
    pub outfit: Outfit,
    /// 未实现 / 未知键：(路径, 原因)。绝不静默丢弃。
    pub unsupported: Vec<(String, String)>,
}

impl Outfit {
    /// 从配方 `wardrobe` 段建一套装扮。
    ///
    /// 接受两种写法：裸数组 `[def, ...]`，或对象 `{"items": [...]}`（多余键进 unsupported）。
    /// 未知子键、缺失必填、id 重复一律显式报错或记账，不做「猜一个默认值」。
    pub fn from_recipe_json(value: &Value) -> Result<OutfitParse, String> {
        let mut unsupported: Vec<(String, String)> = Vec::new();
        let items: &Vec<Value> = if let Some(arr) = value.as_array() {
            arr
        } else if let Some(obj) = value.as_object() {
            for key in obj.keys() {
                if key != "items" {
                    unsupported.push((
                        format!("wardrobe.{key}"),
                        "未知的 wardrobe 子字段（当前只认 items）".to_string(),
                    ));
                }
            }
            obj.get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| "`wardrobe` 对象必须含 `items` 数组".to_string())?
        } else {
            return Err(format!(
                "`wardrobe` 必须是装扮数组或含 items 的对象，实得 {value}"
            ));
        };

        let mut outfit = Outfit::new();
        for (i, item) in items.iter().enumerate() {
            let obj = item
                .as_object()
                .ok_or_else(|| format!("wardrobe.items[{i}] 必须是对象"))?;
            let label = obj
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("items[{i}]"));
            for key in obj.keys() {
                if !WEARABLE_KEYS.contains(&key.as_str()) {
                    unsupported.push((
                        format!("wardrobe.{label}.{key}"),
                        "未知装扮字段（nh-wearable/1 不识别）".to_string(),
                    ));
                }
            }
            let mut def: WearableDef = serde_json::from_value(item.clone())
                .map_err(|e| format!("wardrobe.{label} 解析失败：{e}"))?;
            if def.id.trim().is_empty() {
                return Err(format!("wardrobe.items[{i}] 缺 id"));
            }
            if outfit.get(&def.id).is_some() {
                return Err(format!("wardrobe 里 id `{}` 重复", def.id));
            }
            if def.name.trim().is_empty() {
                def.name = def.id.clone();
            }
            // 锚点骨省略时由显式宿主骨链回填：`chain[0]` 即父骨。
            if let Some(s) = def.soft.as_mut() {
                if s.parent_bone.trim().is_empty() {
                    if let Some(first) = s.chain.first() {
                        s.parent_bone = first.clone();
                    }
                }
            }
            outfit.insert(def);
        }
        unsupported.sort_by(|a, b| a.0.cmp(&b.0));
        unsupported.dedup_by(|a, b| a.0 == b.0);
        Ok(OutfitParse {
            outfit,
            unsupported,
        })
    }
}

/// 一套装扮：解析后的生效清单。
#[derive(Clone, Debug, Default)]
pub struct Outfit {
    items: BTreeMap<String, WearableDef>,
}

/// 解析结果：谁生效、谁被顶掉、槽位占用。
#[derive(Clone, Debug, Default)]
pub struct OutfitResolution {
    pub active: Vec<WearableDef>,
    /// (被顶掉的 id, 顶掉它的 id)
    pub superseded: Vec<(String, String)>,
    /// 占用键 → 生效 id
    pub occupancy: BTreeMap<String, String>,
}

impl Outfit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, def: WearableDef) {
        self.items.insert(def.id.clone(), def);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 按 id 字典序返回（确定性序列化的基础）。
    pub fn items(&self) -> impl Iterator<Item = &WearableDef> {
        self.items.values()
    }

    pub fn get(&self, id: &str) -> Option<&WearableDef> {
        self.items.get(id)
    }

    /// 竞争裁决：同一独占占用键下，layer 大者胜；layer 相同 priority 大者胜；
    /// 再相同则 id 字典序小者胜（全序，保证幂等）。
    pub fn resolve(&self) -> OutfitResolution {
        let mut winners: BTreeMap<String, &WearableDef> = BTreeMap::new();
        let mut superseded: Vec<(String, String)> = Vec::new();
        for def in self.items.values() {
            let key = def.occupancy();
            if !key.exclusive() {
                continue;
            }
            let k = key.key();
            match winners.get(&k) {
                None => {
                    winners.insert(k, def);
                }
                Some(cur) => {
                    let better = (def.layer(), def.priority) > (cur.layer(), cur.priority)
                        || ((def.layer(), def.priority) == (cur.layer(), cur.priority)
                            && def.id < cur.id);
                    if better {
                        superseded.push((cur.id.clone(), def.id.clone()));
                        winners.insert(k, def);
                    } else {
                        superseded.push((def.id.clone(), cur.id.clone()));
                    }
                }
            }
        }
        superseded.sort();

        let mut active: Vec<WearableDef> = Vec::new();
        let mut occupancy: BTreeMap<String, String> = BTreeMap::new();
        for (k, def) in &winners {
            occupancy.insert(k.clone(), def.id.clone());
        }
        // 纹身栈全部生效，单独登记（不参与互斥）。
        // 值记的是实际生效的 id 清单（逗号分隔），不记条数——
        // 槽位占用表要能回答「这个槽上到底挂了哪几件」，只写个数字无法追溯。
        let mut tattoos: Vec<&WearableDef> = self
            .items
            .values()
            .filter(|d| d.category == WearableCategory::Tattoo)
            .collect();
        tattoos.sort_by_key(|d| (d.layer(), d.id.clone()));
        if !tattoos.is_empty() {
            let ids = tattoos
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            occupancy.insert(OccupancyKey::SkinDecor.key(), ids);
        }
        for d in winners.values() {
            active.push((*d).clone());
        }
        active.extend(tattoos.into_iter().cloned());
        active.sort_by(|a, b| a.id.cmp(&b.id));

        OutfitResolution {
            active,
            superseded,
            occupancy,
        }
    }

    /// 全部生效装扮需要隐藏的身体区域（并集，纹身不计）。
    pub fn hidden_regions(&self) -> BTreeSet<BodyRegion> {
        let mut s = BTreeSet::new();
        for d in self.resolve().active.iter() {
            s.extend(d.hidden_regions());
        }
        s
    }

    /// 每个被隐藏区域的「责任装扮」（id 最小者），用于 `extras.nh_hidden.by` 溯源。
    pub fn hidden_owner(&self) -> BTreeMap<BodyRegion, String> {
        let mut m: BTreeMap<BodyRegion, String> = BTreeMap::new();
        for d in self.resolve().active.iter() {
            for r in d.regions.iter().map(|s| s.region) {
                m.entry(r).or_insert_with(|| d.id.clone());
            }
        }
        m
    }

    /// 刚性挂点件（按 layer 降序、id 升序，外层先画）。
    pub fn rigid(&self) -> Vec<WearableDef> {
        let mut v: Vec<WearableDef> = self
            .resolve()
            .active
            .into_iter()
            .filter(|d| d.binding == Binding::RigidSocket)
            .collect();
        v.sort_by(|a, b| b.layer().cmp(&a.layer()).then(a.id.cmp(&b.id)));
        v
    }

    /// 软性骨链件（同上排序规则）。
    pub fn soft(&self) -> Vec<WearableDef> {
        let mut v: Vec<WearableDef> = self
            .resolve()
            .active
            .into_iter()
            .filter(|d| d.needs_soft_chain())
            .collect();
        v.sort_by(|a, b| b.layer().cmp(&a.layer()).then(a.id.cmp(&b.id)));
        v
    }

    /// 需要蒙皮网格装配的件（服装 + 软性装备 + 无骨链但仍有网格的毛发）。
    pub fn skinned_meshes(&self) -> Vec<WearableDef> {
        let mut v: Vec<WearableDef> = self
            .resolve()
            .active
            .into_iter()
            .filter(|d| d.category != WearableCategory::Tattoo && d.binding != Binding::RigidSocket)
            .collect();
        v.sort_by(|a, b| a.layer().cmp(&b.layer()).then(a.id.cmp(&b.id)));
        v
    }

    /// 纹身层（按 layer 升序叠）。
    pub fn tattoo_layers(&self) -> Vec<WearableDef> {
        let mut v: Vec<WearableDef> = self
            .resolve()
            .active
            .into_iter()
            .filter(|d| d.category == WearableCategory::Tattoo)
            .collect();
        v.sort_by(|a, b| a.layer().cmp(&b.layer()).then(a.id.cmp(&b.id)));
        v
    }

    /// 需要跟随体型驱动的 morph 名（并集，排序去重）。
    pub fn morph_follow(&self) -> Vec<String> {
        let mut s: BTreeSet<String> = BTreeSet::new();
        for d in self.resolve().active.iter() {
            s.extend(d.morph_follow.iter().cloned());
        }
        s.into_iter().collect()
    }

    /// 契约用完整清单（确定性：装扮按 id 排序，槽位占用按 key 排序）。
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        let r = self.resolve();
        let items: Vec<serde_json::Value> = r
            .active
            .iter()
            .map(|d| {
                json!({
                    "id": d.id,
                    "name": d.name,
                    "category": d.category.key(),
                    "slot": d.slot.key(),
                    "occupancy": d.occupancy().key(),
                    "layer": d.layer(),
                    "priority": d.priority,
                    "carrier": d.carrier.key(),
                    "binding": d.binding.key(),
                    "mesh": d.mesh,
                    "fixture": d.fixture,
                    "regions": d.regions.iter().map(|rg| json!({
                        "region": format!("{:?}", rg.region).to_ascii_lowercase(),
                        "side": format!("{:?}", rg.side).to_ascii_lowercase(),
                        "span": [rg.span[0], rg.span[1]],
                    })).collect::<Vec<_>>(),
                    "socket": d.socket.as_ref().map(|s| json!({
                        "socket": s.socket,
                        "bone": s.bone,
                        "offset": {
                            "translation": s.offset.translation,
                            "rotation": s.offset.rotation,
                            "scale": s.offset.scale,
                        },
                    })),
                    "soft": d.soft.as_ref().map(|s| json!({
                        "parent_bone": s.parent_bone,
                        "chain": s.chain,
                        "segments": s.segments,
                        "sway": s.sway,
                        "segment_length_m": round6(s.segment_length_m),
                        "stiffness": round6(s.stiffness),
                        "damping": round6(s.damping),
                        "gravity": round6(s.gravity),
                    })),
                    "texture": d.texture.as_ref().map(|t| json!({
                        "texture": t.texture,
                        "channel": t.channel,
                        "tint": t.tint,
                        "opacity": round6(t.opacity),
                        "blend": t.blend,
                    })),
                    "morph_follow": d.morph_follow,
                    "material_params": d.material_params,
                    "fit": d.fit.as_ref().map(FitDef::to_json),
                })
            })
            .collect();

        let by_category = |c: WearableCategory| {
            items
                .iter()
                .filter(|v| v["category"] == serde_json::Value::String(c.key().into()))
                .count()
        };

        json!({
            "schema": WEARABLE_SCHEMA,
            "count": items.len(),
            "categories": {
                "clothing": by_category(WearableCategory::Clothing),
                "hair": by_category(WearableCategory::Hair),
                "tattoo": by_category(WearableCategory::Tattoo),
                "equipment": by_category(WearableCategory::Equipment),
            },
            "wearables": items,
            "slot_occupancy": r.occupancy,
            "superseded": r.superseded.iter().map(|(loser, winner)| json!({
                "id": loser, "by": winner,
            })).collect::<Vec<_>>(),
            "hidden_regions": self
                .hidden_regions()
                .iter()
                .map(|r| format!("{:?}", r).to_ascii_lowercase())
                .collect::<Vec<_>>(),
            "morph_follow": self.morph_follow(),
        })
    }
}

fn round6(v: f32) -> f64 {
    let s = format!("{v:.6}");
    s.parse::<f64>().unwrap_or(0.0)
}

/// 骨名 → 身体区域。用于把 body primitive 的权重归属到区域（隐藏判定的物理依据）。
///
/// 命名适配 UE Mannequin / Mixamo / Blender Rigify 三套常见写法；
/// 认不出来返回 `None`（调用方如实记账，不猜）。
pub fn body_region_from_bone(name: &str) -> Option<BodyRegion> {
    let n = name.to_ascii_lowercase();
    let has = |p: &str| n.contains(p);

    // 手指必须先于手臂判断（`index_01_l` 也含 `_l`，但 `lowerarm` 才含 arm）
    if has("thumb")
        || has("index")
        || has("middle")
        || has("pinky")
        || has("ring_")
        || n.starts_with("hand")
        || has("_hand")
    {
        return Some(BodyRegion::Hands);
    }
    if has("lowerarm") || has("forearm") || has("ulna") || has("elbow") {
        return Some(BodyRegion::LowerArms);
    }
    if has("upperarm") || has("clavicle") || has("shoulder") {
        return Some(BodyRegion::UpperArms);
    }
    if has("thigh") || has("upperleg") {
        return Some(BodyRegion::Thighs);
    }
    if has("calf") || has("shin") || has("lowerleg") {
        return Some(BodyRegion::Calves);
    }
    if has("foot") || has("ball_") || has("toe") {
        return Some(BodyRegion::Feet);
    }
    if has("pelvis") || has("hips") || n == "root" || has("buttock") {
        return Some(BodyRegion::Pelvis);
    }
    if has("jaw")
        || has("eye")
        || has("brow")
        || has("lip")
        || n.starts_with("face_")
        || has("tongue")
    {
        return Some(BodyRegion::Face);
    }
    if n.starts_with("head") || has("skull") || has("scalp") || has("hair") || has("neck") {
        return Some(BodyRegion::Head);
    }
    if has("spine") || has("chest") || has("abdomen") || has("torso") || has("waist") {
        return Some(BodyRegion::Torso);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloth(id: &str, slot: GarmentSlot, regions: &[BodyRegion]) -> WearableDef {
        WearableDef {
            id: id.into(),
            name: id.into(),
            category: WearableCategory::Clothing,
            slot,
            binding: Binding::Skinned,
            mesh: format!("SM_{id}"),
            regions: regions.iter().map(|r| RegionSpan::new(*r)).collect(),
            ..Default::default()
        }
    }

    fn hair() -> WearableDef {
        WearableDef {
            id: "hair_long".into(),
            category: WearableCategory::Hair,
            slot: GarmentSlot::Hair,
            binding: Binding::Skinned,
            mesh: "SM_HairLong".into(),
            soft: Some(SoftChain {
                parent_bone: "head".into(),
                chain: Vec::new(),
                segments: 3,
                sway: true,
                segment_length_m: 0.07,
                stiffness: 0.4,
                damping: 0.6,
                gravity: 1.0,
                groups: 1,
                group_by: "azimuth".into(),
                group_overrides: Vec::new(),
            }),
            ..Default::default()
        }
    }

    fn weapon() -> WearableDef {
        WearableDef {
            id: "sword_r".into(),
            category: WearableCategory::Equipment,
            slot: GarmentSlot::Hands,
            binding: Binding::RigidSocket,
            mesh: "SM_Sword".into(),
            socket: Some(SocketBind {
                socket: "weapon_r".into(),
                bone: Some("hand_r".into()),
                offset: BoneOffset::default(),
            }),
            ..Default::default()
        }
    }

    fn tattoo() -> WearableDef {
        WearableDef {
            id: "tattoo_arm".into(),
            category: WearableCategory::Tattoo,
            slot: GarmentSlot::Accessory,
            layer: Some(1),
            carrier: Carrier::Texture,
            binding: Binding::Decal,
            texture: Some(TextureLayer {
                texture: "T_TattooArm".into(),
                channel: "base_color".into(),
                tint: [1.0, 1.0, 1.0],
                opacity: 0.9,
                blend: "decal".into(),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn valid_defs_pass() {
        for d in [
            cloth("shirt", GarmentSlot::Torso, &[BodyRegion::Torso]),
            hair(),
            weapon(),
            tattoo(),
        ] {
            assert!(d.validate().is_empty(), "{:?} → {:?}", d.id, d.validate());
        }
    }

    #[test]
    fn carrier_binding_matrix_is_enforced() {
        let mut d = cloth("bad", GarmentSlot::Torso, &[BodyRegion::Torso]);
        d.carrier = Carrier::Texture;
        assert!(d.validate().iter().any(|i| i.code == "W_CARRIER"));

        let mut t = tattoo();
        t.binding = Binding::Skinned;
        assert!(t.validate().iter().any(|i| i.code == "W_BINDING"));

        let mut e = weapon();
        e.binding = Binding::Decal;
        assert!(e.validate().iter().any(|i| i.code == "W_BINDING"));
    }

    #[test]
    fn hair_requires_soft_chain() {
        let mut d = hair();
        d.soft = None;
        assert!(d.validate().iter().any(|i| i.code == "W_HAIR_NO_SOFT"));
    }

    #[test]
    fn rigid_equipment_requires_socket_and_normalized_rotation() {
        let mut d = weapon();
        d.socket = None;
        assert!(d.validate().iter().any(|i| i.code == "W_NO_SOCKET"));

        let mut d = weapon();
        if let Some(s) = d.socket.as_mut() {
            s.offset.rotation = [0.0, 0.0, 0.0, 0.5];
        }
        assert!(d.validate().iter().any(|i| i.code == "W_SOCKET_ROT"));
    }

    #[test]
    fn tattoo_cannot_be_geometry() {
        let mut d = tattoo();
        d.mesh = "SM_Patch".into();
        assert!(d.validate().iter().any(|i| i.code == "W_TATTOO_MESH"));
    }

    #[test]
    fn fixture_requires_no_mesh() {
        let mut d = cloth("fixture_shirt", GarmentSlot::Torso, &[BodyRegion::Torso]);
        d.mesh.clear();
        assert!(d.validate().iter().any(|i| i.code == "W_NO_MESH"));
        d.fixture = true;
        assert!(d.validate().is_empty());
    }

    #[test]
    fn occupancy_keys_are_distinct_by_category() {
        assert_eq!(
            cloth("a", GarmentSlot::Torso, &[]).occupancy().key(),
            "slot:torso"
        );
        assert_eq!(tattoo().occupancy().key(), "skin:decor");
        assert_eq!(weapon().occupancy().key(), "socket:weapon_r");
    }

    #[test]
    fn same_slot_resolution_is_total_order_and_idempotent() {
        let mut o = Outfit::new();
        let mut inner = cloth("inner", GarmentSlot::Torso, &[BodyRegion::Torso]);
        inner.layer = Some(20);
        let mut outer_a = cloth(
            "outer_a",
            GarmentSlot::Torso,
            &[BodyRegion::Torso, BodyRegion::UpperArms],
        );
        outer_a.layer = Some(30);
        let mut outer_b = cloth("outer_b", GarmentSlot::Torso, &[BodyRegion::Torso]);
        outer_b.layer = Some(30);
        o.insert(inner);
        o.insert(outer_a);
        o.insert(outer_b);
        let r1 = o.resolve();
        // layer 30 两人并列 → priority 相同 → id 字典序小者胜
        assert_eq!(
            r1.occupancy.get("slot:torso").map(String::as_str),
            Some("outer_a")
        );
        assert_eq!(
            r1.superseded,
            vec![
                ("inner".to_string(), "outer_a".to_string()),
                ("outer_b".to_string(), "outer_a".to_string())
            ]
        );
        let r2 = o.resolve();
        assert_eq!(
            r1.active.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
            r2.active.iter().map(|d| d.id.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn tattoos_stack_but_do_not_hide_body() {
        let mut o = Outfit::new();
        o.insert(tattoo());
        let mut second = tattoo();
        second.id = "tattoo_back".into();
        second.layer = Some(2);
        o.insert(second);
        assert_eq!(o.tattoo_layers().len(), 2);
        assert!(o.hidden_regions().is_empty());
        assert_eq!(
            o.resolve().occupancy.get("skin:decor").map(String::as_str),
            Some("tattoo_arm,tattoo_back")
        );
    }

    #[test]
    fn rigid_weapons_on_same_socket_supersede() {
        let mut o = Outfit::new();
        o.insert(weapon());
        let mut other = weapon();
        other.id = "axe_r".into();
        other.priority = 5;
        o.insert(other);
        assert_eq!(o.rigid().len(), 1);
        assert_eq!(o.rigid()[0].id, "axe_r");
    }

    #[test]
    fn to_json_records_full_fields() {
        let mut o = Outfit::new();
        o.insert(cloth(
            "shirt",
            GarmentSlot::Torso,
            &[BodyRegion::Torso, BodyRegion::UpperArms],
        ));
        o.insert(hair());
        o.insert(weapon());
        o.insert(tattoo());
        let v = o.to_json();
        assert_eq!(v["schema"], WEARABLE_SCHEMA);
        assert_eq!(v["count"], 4);
        assert_eq!(v["categories"]["clothing"], 1);
        assert_eq!(v["categories"]["hair"], 1);
        assert_eq!(v["categories"]["tattoo"], 1);
        assert_eq!(v["categories"]["equipment"], 1);
        let hair_entry = v["wearables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"] == "hair_long")
            .unwrap();
        assert_eq!(hair_entry["soft"]["segments"], 3);
        assert_eq!(hair_entry["binding"], "skinned");
        let weapon_entry = v["wearables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"] == "sword_r")
            .unwrap();
        assert_eq!(weapon_entry["socket"]["bone"], "hand_r");
        assert_eq!(weapon_entry["binding"], "rigid_socket");
        assert!(v["slot_occupancy"]["slot:torso"].is_string());
        assert!(v["slot_occupancy"]["socket:weapon_r"].is_string());
    }

    /// `fit.shrinkwrap` 的契约形态与五条闸门：默认值、缺轴拒绝、越界拒绝、夹具拒绝。
    #[test]
    fn shrinkwrap_fit_validates_and_serializes() {
        let mut d = cloth("shirt", GarmentSlot::Torso, &[BodyRegion::Torso]);
        d.fit = Some(FitDef {
            shrinkwrap: Some(ShrinkwrapDef::default()),
            ..Default::default()
        });
        assert!(d.validate().is_empty(), "{:?}", d.validate());
        let json = d.fit.as_ref().unwrap().to_json();
        assert_eq!(json["shrinkwrap"]["mode"], "nearest_surface");
        assert_eq!(json["shrinkwrap"]["offset_mm"], 2.0);
        assert_eq!(json["shrinkwrap"]["weight"], 1.0);
        assert_eq!(json["shrinkwrap"]["include_inner"], false);
        // 未配置时整键不出现：既有配方的契约不能因为新字段多一个 null。
        assert!(FitDef::default().to_json().get("shrinkwrap").is_none());

        // project 不给轴：拒绝
        let mut bad = d.clone();
        if let Some(f) = bad.fit.as_mut() {
            if let Some(s) = f.shrinkwrap.as_mut() {
                s.mode = ShrinkwrapMode::Project;
            }
        }
        assert!(bad
            .validate()
            .iter()
            .any(|i| i.code == "W_FIT_SHRINKWRAP_AXIS"));

        // 权重越界：拒绝
        let mut w = d.clone();
        if let Some(f) = w.fit.as_mut() {
            if let Some(s) = f.shrinkwrap.as_mut() {
                s.weight = 1.5;
            }
        }
        assert!(w
            .validate()
            .iter()
            .any(|i| i.code == "W_FIT_SHRINKWRAP_WEIGHT"));

        // 夹具件不接受贴合：沿用 W_FIT_FIXTURE（fixture 与非平凡 fit 互斥）
        let mut fx = cloth("fixture_shirt", GarmentSlot::Torso, &[BodyRegion::Torso]);
        fx.mesh.clear();
        assert!(fx.validate().iter().any(|i| i.code == "W_NO_MESH"));
        fx.fixture = true;
        fx.fit = Some(FitDef {
            shrinkwrap: Some(ShrinkwrapDef::default()),
            ..Default::default()
        });
        assert!(fx.validate().iter().any(|i| i.code == "W_FIT_FIXTURE"));

        // 头部附件：没有 max_distance_mm 必须拒绝；给了就通过。
        let mut hair_def = hair();
        hair_def.fit = Some(FitDef {
            shrinkwrap: Some(ShrinkwrapDef::default()),
            ..Default::default()
        });
        assert!(hair_def
            .validate()
            .iter()
            .any(|i| i.code == "W_FIT_SHRINKWRAP_HEAD_LIMIT"));
        if let Some(f) = hair_def.fit.as_mut() {
            if let Some(s) = f.shrinkwrap.as_mut() {
                s.max_distance_mm = Some(30.0);
            }
        }
        assert!(
            hair_def.validate().is_empty(),
            "给上限后应通过：{:?}",
            hair_def.validate()
        );
    }

    #[test]
    fn bone_names_map_to_regions() {
        assert_eq!(body_region_from_bone("spine_02"), Some(BodyRegion::Torso));
        assert_eq!(
            body_region_from_bone("upperarm_l"),
            Some(BodyRegion::UpperArms)
        );
        assert_eq!(
            body_region_from_bone("lowerarm_twist_01_l"),
            Some(BodyRegion::LowerArms)
        );
        assert_eq!(body_region_from_bone("hand_l"), Some(BodyRegion::Hands));
        assert_eq!(body_region_from_bone("index_02_r"), Some(BodyRegion::Hands));
        assert_eq!(body_region_from_bone("thigh_l"), Some(BodyRegion::Thighs));
        assert_eq!(body_region_from_bone("calf_r"), Some(BodyRegion::Calves));
        assert_eq!(body_region_from_bone("ball_l"), Some(BodyRegion::Feet));
        assert_eq!(body_region_from_bone("pelvis"), Some(BodyRegion::Pelvis));
        assert_eq!(body_region_from_bone("head"), Some(BodyRegion::Head));
        assert_eq!(body_region_from_bone("face_jaw"), Some(BodyRegion::Face));
        assert_eq!(
            body_region_from_bone("ik_hand_root"),
            Some(BodyRegion::Hands)
        );
        assert_eq!(body_region_from_bone("weird_bone"), None);
    }
}
