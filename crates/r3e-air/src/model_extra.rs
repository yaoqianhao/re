//! 引擎侧扩展类型（顶层通知 / 位移曲线元数据）与 AIRB 容器头定义。

use serde::{Deserialize, Serialize};

use crate::AirDoc;

/// 引擎 / 资产侧的顶层 `notifies[]` 条目：秒级时间点 + 事件名 + 可选取荷。
/// `clip` + `time` + `name` 唯一；运行期按 `round(time × fps)` 转帧进事件表。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AirClipNotify {
    /// 所属片段（原始名，可 canonical 解析）。
    pub clip: String,
    /// 触发时间（秒，`0..=片段时长`）。
    pub time: f32,
    /// 事件名。
    pub name: String,
    /// 可选字符串载荷。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
}

/// AIR `motions[]` 采样点：`t` 秒，`d` 为该空间下的位移（米）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AirMotionSample {
    pub t: f32,
    pub d: [f32; 3],
}

/// AIR `motions[]` 条目（位移曲线元数据）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f32>,
    /// 峰值速度（米 / 秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_speed: Option<f32>,
    /// 是否可安全循环。
    #[serde(default)]
    pub loop_safe: bool,
    /// 可取消策略：`freeze` / `complete` / `decay`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_policy: Option<String>,
    /// 采样序列（至少 2 点、`t` 递增、分量有限）。
    #[serde(default)]
    pub samples: Vec<AirMotionSample>,
}

/// 引擎侧旧命名兼容：动画内嵌通知与顶层通知的字段口径不同，保留类型别名。
pub type AirAnimationNotify = crate::AirNotify;
/// 引擎侧旧命名兼容：材质分区与素材生成器同名结构。
pub type AirMaterialPart = crate::MaterialPart;

/// AIRB 的 JSON 头（`air.meshes[i]` 的几何数组已被清空，只留 span）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirbMeta {
    /// 固定 `"airb"`，与 magic 双保险。
    pub format: String,
    pub airb_version: u32,
    /// blob 总字节数（等于头部 `blob_len`，便于消费方交叉校验）。
    pub blob_bytes: u64,
    /// 与 `air.meshes` 一一对应。
    pub meshes: Vec<MeshSpans>,
    /// 元数据：几何数组为空，其余字段与 `.air.json` 完全一致。
    pub air: AirDoc,
}

/// blob 内一段数组的位置。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Span {
    /// 相对 blob 起点的字节偏移。
    pub offset: u32,
    /// 元素个数（不是字节数）。
    pub count: u32,
}

impl Span {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

/// 一个网格在 blob 内的六段数组位置。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct MeshSpans {
    #[serde(default)]
    pub positions: Span,
    #[serde(default)]
    pub normals: Span,
    #[serde(default)]
    pub uvs: Span,
    #[serde(default)]
    pub indices: Span,
    #[serde(default)]
    pub joints: Span,
    #[serde(default)]
    pub weights: Span,
}

impl MeshSpans {
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
            && self.normals.is_empty()
            && self.uvs.is_empty()
            && self.indices.is_empty()
            && self.joints.is_empty()
            && self.weights.is_empty()
    }
}
