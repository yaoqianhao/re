//! AIR 数据结构定义（从 air_import.rs 拆出，用 pub use 重导出）。

use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

use super::AssetError;

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

/// AIR 读取失败的原因。每一个分支都对应一种「宁可报错也不猜」的场景。
#[derive(Debug, Error)]
pub enum AirLoadError {
    #[error("AIR 数据为空（0 字节）")]
    Empty,
    #[error("既不是 AIRB（magic 不符）也不是 AIR JSON（首个非空字符不是 `{{`）")]
    UnknownFormat,
    #[error("AIRB magic 不匹配：期望 \"AIRB\"，实际 {found:?}")]
    BadMagic { found: [u8; 4] },
    #[error("AIRB 被截断：需要 {needed} 字节，实际只有 {available} 字节")]
    Truncated { needed: usize, available: usize },
    #[error("{kind} 版本不支持：文件声明 v{found}，本加载器只支持 v{supported}")]
    UnsupportedVersion {
        kind: &'static str,
        found: u32,
        supported: u32,
    },
    #[error("AIR 头 JSON 无法解析（含字段缺失）：{0}")]
    MetaJson(String),
    #[error("AIRB meta 声明的 blob 长度 {meta} 与头部 {header} 不一致")]
    BlobLengthMismatch { header: u64, meta: u64 },
    #[error("AIRB span 数量与网格数量不一致：meta.meshes={spans}，air.meshes={meshes}")]
    SpanCountMismatch { spans: usize, meshes: usize },
    #[error("AIRB 几何 span 越界：mesh #{mesh} 的 {section} 需要读到 blob 第 {needed} 字节，blob 只有 {blob_len} 字节")]
    SpanOutOfBounds {
        mesh: usize,
        section: &'static str,
        needed: usize,
        blob_len: usize,
    },
    #[error("AIR 内容不合法：{0}")]
    Invalid(String),
}

impl AirLoadError {
    /// 包成 [`AssetError::Load`]，让调用方只面对一种错误类型。
    pub fn into_asset_error(self, path: &Path) -> AssetError {
        AssetError::Load {
            path: path.display().to_string(),
            message: self.to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// 结构镜像（只反序列化；字段缺省策略与插件严格一致）
// ---------------------------------------------------------------------------

/// 一次导入的完整产出（AIR v1）。
#[derive(Debug, Clone, Deserialize)]
pub struct AirDoc {
    /// 固定 `"air"`。
    pub format: String,
    pub air_version: u32,
    pub generator: String,
    pub source: AirSource,
    pub units: AirUnits,
    #[serde(default)]
    pub nodes: Vec<AirNode>,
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
    /// AIR v2: morph targets keyed by mesh index.
    #[serde(default)]
    pub morph_sets: Vec<AirMorphSet>,
    /// AIR v2: morph weight animations (separate from node TRS clips).
    #[serde(default)]
    pub morph_animations: Vec<AirMorphAnimation>,
    /// AIR v2: soft chains / colliders / garment groups / meta.
    #[serde(default)]
    pub soft_chains: Vec<AirSoftChain>,
    #[serde(default)]
    pub colliders: Vec<AirCollider>,
    #[serde(default)]
    pub garment_groups: Vec<AirGarmentGroup>,
    #[serde(default)]
    pub meta: Option<AirMeta>,
    /// 片段通知数组（AIR-T01）：顶层 schema；asset3d / anim-editor 写在
    /// `animations[].notifies` 的条目在解析时并入这里。旧包省略即为空。
    #[serde(default)]
    pub notifies: Vec<AirNotify>,
    /// 位移曲线元数据（AIR-T02 预留）：旧包省略即为空。
    #[serde(default)]
    pub motions: Vec<AirMotion>,
    pub stats: AirStats,
    #[serde(default)]
    pub issues: Vec<String>,
}

/// AIR 顶层 `notifies[]` 条目（引擎/资产侧统一表示）：秒级时间点 + 事件名 + 可选载荷。
/// `clip` + `time` + `name` 唯一；运行期按 `round(time × fps)` 转帧进事件表。
#[derive(Debug, Clone, Deserialize)]
pub struct AirNotify {
    /// 所属片段（原始名，可 canonical 解析）。
    pub clip: String,
    /// 触发时间（秒，`0..=片段时长`）。
    pub time: f32,
    /// 事件名。
    pub name: String,
    /// 可选字符串载荷。
    #[serde(default)]
    pub payload: Option<String>,
}

/// AIR `motions[]` 采样点：`t` 秒，`d` 为该空间下的位移（米）。
#[derive(Debug, Clone, Deserialize)]
pub struct AirMotionSample {
    pub t: f32,
    pub d: [f32; 3],
}

/// AIR `motions[]` 条目（方案 §6.3；对齐 M2_F_PLAN §18.14 位移曲线 schema）。
#[derive(Debug, Clone, Deserialize)]
pub struct AirMotion {
    /// 所属片段（原始名，可 canonical 解析）。
    pub clip: String,
    /// `entity_forward` / `entity_world` / `root_local`。
    pub space: String,
    /// 固定 `meter`。
    pub unit: String,
    /// 曲线总时长（秒，> 0）。
    pub duration: f32,
    /// 总位移（米）；由采样积分 / 导出器给出。
    #[serde(default)]
    pub total: Option<f32>,
    /// 峰值速度（米 / 秒）。
    #[serde(default)]
    pub max_speed: Option<f32>,
    /// 是否可安全循环。
    #[serde(default)]
    pub loop_safe: bool,
    /// 可取消策略：`freeze` / `complete` / `decay`。
    #[serde(default)]
    pub cancel_policy: Option<String>,
    /// 采样序列（至少 2 点、`t` 递增、分量有限）。
    #[serde(default)]
    pub samples: Vec<AirMotionSample>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirSoftChain {
    #[serde(default)]
    pub wearable: String,
    #[serde(default)]
    pub group: u32,
    #[serde(default)]
    pub segments: u32,
    #[serde(default)]
    pub bones: Vec<u32>,
    #[serde(default)]
    pub stiffness: f32,
    #[serde(default)]
    pub damping: f32,
    #[serde(default)]
    pub gravity: f32,
    #[serde(default)]
    pub collider_groups: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirCollider {
    #[serde(default)]
    pub bone: u32,
    #[serde(default)]
    pub shape: String,
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub tail: [f32; 3],
    #[serde(default)]
    pub group: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirGarmentGroup {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub materials: Vec<u32>,
    #[serde(default)]
    pub default_worn: bool,
    #[serde(default)]
    pub category: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMeta {
    #[serde(default)]
    pub generator: String,
    #[serde(default)]
    pub source_hash: Option<String>,
    #[serde(default)]
    pub morph_calibration: Option<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMorphAnimation {
    pub name: String,
    #[serde(default)]
    pub duration: f32,
    #[serde(default)]
    pub tracks: Vec<AirMorphTrack>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMorphTrack {
    pub mesh: u32,
    pub target: u32,
    #[serde(default)]
    pub times: Vec<f32>,
    #[serde(default)]
    pub weights: Vec<f32>,
    #[serde(default)]
    pub interpolation: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMorphSet {
    pub mesh: u32,
    #[serde(default)]
    pub targets: Vec<AirMorphTarget>,
    #[serde(default)]
    pub default_weights: Vec<f32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMorphTarget {
    pub name: String,
    #[serde(default)]
    pub positions: Vec<[f32; 3]>,
    #[serde(default)]
    pub normals: Option<Vec<[f32; 3]>>,
    #[serde(default)]
    pub tangents: Option<Vec<[f32; 4]>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirSource {
    pub path: String,
    pub container: String,
    pub bytes: u64,
    #[serde(default)]
    pub native_unit_meters: Option<f32>,
    #[serde(default)]
    pub native_up_axis: Option<String>,
    #[serde(default)]
    pub creator: Option<String>,
}

/// 归一化后的坐标与单位约定（随数据自带，消费方不必猜）。
#[derive(Debug, Clone, Deserialize)]
pub struct AirUnits {
    pub meters_per_unit: f32,
    pub up_axis: String,
    pub front_axis: String,
    pub right_axis: String,
    pub uv_origin: String,
    pub winding: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirNode {
    pub index: u32,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub parent: Option<u32>,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    #[serde(default)]
    pub mesh: Option<u32>,
    #[serde(default)]
    pub skin: Option<u32>,
}

/// 一个网格：顶点属性平铺存放，`material_parts` 划分三角形区段。
#[derive(Debug, Clone, Deserialize)]
pub struct AirMesh {
    pub name: String,
    /// 挂载它的节点路径（空表示场景根）。
    pub node: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// 三角形索引，CCW。
    pub indices: Vec<u32>,
    #[serde(default)]
    pub material_parts: Vec<AirMaterialPart>,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    #[serde(default)]
    pub joints: Vec<[u16; 4]>,
    #[serde(default)]
    pub weights: Vec<[f32; 4]>,
    #[serde(default)]
    pub skin: Option<u32>,
    pub source_vertex_count: u32,
    pub source_face_count: u32,
    pub source_triangle_count: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMaterialPart {
    #[serde(default)]
    pub material: Option<u32>,
    pub material_name: String,
    pub triangle_offset: u32,
    pub triangle_count: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirMaterial {
    pub index: u32,
    pub name: String,
    /// 线性空间 RGBA。
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    #[serde(default)]
    pub base_color_texture: Option<u32>,
    /// 法线贴图（扩展二十一；线性数据）。
    #[serde(default)]
    pub normal_texture: Option<u32>,
    /// 粗糙度贴图（扩展二十一；线性数据，取 G 通道）。
    #[serde(default)]
    pub roughness_texture: Option<u32>,
    /// AO 贴图（扩展二十一；线性数据，取 R 通道）。
    #[serde(default)]
    pub occlusion_texture: Option<u32>,
    #[serde(default)]
    pub double_sided: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirTexture {
    pub index: u32,
    pub name: String,
    pub slot: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// 原始编码后的字节数（不是像素量）。
    pub bytes: u64,
    pub embedded: bool,
    /// 随 AIR 一起携带的贴图（base64）。
    #[serde(default)]
    pub data_base64: Option<String>,
    /// 外部贴图的原始路径。
    #[serde(default)]
    pub source_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirSkin {
    pub index: u32,
    pub name: String,
    /// 关节 = 场景节点下标。
    pub joints: Vec<u32>,
    /// 逆绑定矩阵（列主序 4x4），world → 骨骼绑定空间。
    pub inverse_bind_matrices: Vec<[f32; 16]>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirAnimation {
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<AirTrack>,
    /// asset3d / anim-editor 的片段内通知（AIRB 实际写出位置；解析时并入 `AirDoc.notifies`）。
    #[serde(default)]
    pub notifies: Vec<AirAnimationNotify>,
}

/// AIR `animations[].notifies[]` 条目（asset3d / anim-editor schema）。
#[derive(Debug, Clone, Deserialize)]
pub struct AirAnimationNotify {
    /// 触发时间（秒，`0..=片段时长`）。
    pub time: f32,
    /// 可选结束时间；引擎当前按瞬时事件处理，只取 `time`。
    #[serde(default)]
    pub end_time: Option<f32>,
    /// 事件名。
    pub name: String,
    /// 分组/说明（编辑器用）。
    #[serde(default)]
    pub category: String,
    /// 可选载荷（字符串原样保留，其余 JSON 序列化为字符串）。
    #[serde(default)]
    pub payload: serde_json::Value,
    /// 循环片段是否每轮触发。
    #[serde(default)]
    pub once_per_loop: bool,
}

impl AirDoc {
    /// 把 asset3d / anim-editor 写在 `animations[].notifies` 里的通知合并进顶层 `notifies`。
    /// 顶层已有同片段+同时间+同名条目时跳过，重复调用幂等。
    pub(crate) fn absorb_animation_notifies(&mut self) {
        let mut additions = Vec::new();
        for anim in &self.animations {
            for notify in &anim.notifies {
                let payload = match &notify.payload {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(text) => Some(text.clone()),
                    other => Some(other.to_string()),
                };
                let dup = self.notifies.iter().any(|existing| {
                    existing.clip.eq_ignore_ascii_case(&anim.name)
                        && (existing.time - notify.time).abs() < 1e-4
                        && existing.name == notify.name
                });
                if !dup {
                    additions.push(AirNotify {
                        clip: anim.name.clone(),
                        time: notify.time,
                        name: notify.name.clone(),
                        payload,
                    });
                }
            }
        }
        self.notifies.extend(additions);
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirTrack {
    pub node: u32,
    /// `translation` / `rotation` / `scale`。
    pub property: String,
    pub times: Vec<f32>,
    pub values: Vec<[f32; 4]>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AirStats {
    pub node_count: u32,
    pub mesh_count: u32,
    pub vertex_count: u64,
    pub triangle_count: u64,
    pub material_count: u32,
    pub texture_count: u32,
    pub skin_count: u32,
    pub joint_count: u32,
    pub animation_count: u32,
    pub geometry_bytes: u64,
}

/// AIRB 的 JSON 头（`air.meshes[i]` 的几何数组已被清空，只留 span）。
#[derive(Debug, Clone, Deserialize)]
pub struct AirbMeta {
    /// 固定 `"airb"`。
    pub format: String,
    pub airb_version: u32,
    pub blob_bytes: u64,
    pub meshes: Vec<MeshSpans>,
    pub air: AirDoc,
}

/// blob 内一段数组的位置。
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Span {
    /// 相对 blob 起点的字节偏移。
    pub offset: u32,
    /// 元素个数（不是字节数）。
    pub count: u32,
}

/// 一个网格在 blob 内的六段数组位置。
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct MeshSpans {
    pub positions: Span,
    pub normals: Span,
    pub uvs: Span,
    pub indices: Span,
    pub joints: Span,
    pub weights: Span,
}

/// 每个元素的字节数（与插件 `air_bin.rs` 的 `push_*` 一一对应）。
pub(crate) const ELEM_POSITION: usize = 12;
pub(crate) const ELEM_NORMAL: usize = 12;
pub(crate) const ELEM_UV: usize = 8;
pub(crate) const ELEM_INDEX: usize = 4;
pub(crate) const ELEM_JOINT: usize = 8;
pub(crate) const ELEM_WEIGHT: usize = 16;
