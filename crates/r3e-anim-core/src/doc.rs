//! `AnimDocument`：编辑器工程格式。
//!
//! 不存几何，只存动画与「指向源资产稳定 ID」的引用；导出到 AIR 时再解析成下标。

use serde::{Deserialize, Serialize};

use crate::notify::Notify;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            #[must_use]
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }
    };
}

id_type!(
    /// 动画片段 ID。
    ClipId
);
id_type!(
    /// 轨道 ID。
    TrackId
);
id_type!(
    /// 关键帧 ID。
    KeyId
);
id_type!(
    /// Notify ID。
    NotifyId
);
id_type!(
    /// 源资产里的节点 ID（等于 `AirNode.index`）。
    NodeId
);
id_type!(
    /// 源资产里的网格 ID（等于 AIR 的 mesh 下标）。
    MeshId
);
id_type!(
    /// 源资产里的材质 ID（等于 AIR 的 material 下标）。
    MaterialId
);

/// 工程文件格式标识。
pub const FORMAT: &str = "a3d-anim";
/// 工程文件当前版本。
pub const VERSION: u32 = 1;

/// 工程文件指向的源资产。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    /// 相对/绝对路径由打开方式决定；保存时按原样写回。
    pub path: String,
    /// 源文件内容的 sha256，打开时校验。
    #[serde(default)]
    pub sha256: String,
    /// `glb` / `gltf` / `fbx` / `air`。
    #[serde(default = "default_container")]
    pub container: String,
}

fn default_container() -> String {
    "glb".to_string()
}

/// 一条动画片段。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimClip {
    pub id: ClipId,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub duration: f32,
    #[serde(default)]
    pub loop_mode: LoopMode,
    #[serde(default)]
    pub tracks: Vec<AnimTrack>,
    #[serde(default)]
    pub notifies: Vec<Notify>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_motion: Option<RootMotion>,
    /// 时间轴标签色。
    #[serde(default)]
    pub color: [u8; 3],
}

/// 播放一次还是循环。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopMode {
    #[default]
    Once,
    Loop,
}

/// 根运动设置（M5：可附带提取后的位移样本）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RootMotion {
    pub bone: NodeId,
    #[serde(default)]
    pub extract_yaw: bool,
    #[serde(default)]
    pub bake_into_clip: bool,
    /// 提取后的根位移（相对首帧，世界空间，米）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<RootMotionSample>,
}

/// 一根根位移采样。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RootMotionSample {
    pub time: f32,
    pub translation: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
}

/// 轨道目标：不存 AIR 数组下标，存稳定标识。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetRef {
    Node {
        id: NodeId,
        #[serde(default)]
        path: String,
    },
    Morph {
        mesh: MeshId,
        #[serde(default)]
        target: String,
    },
    Material {
        id: MaterialId,
        pointer: String,
    },
    /// 无法判定宿主的 pointer，原样保留。
    Pointer {
        pointer: String,
    },
    NodeVisibility {
        id: NodeId,
        #[serde(default)]
        path: String,
    },
}

/// 轨道通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Channel {
    Translation,
    Rotation,
    Scale,
    MorphWeight,
    /// `KHR_animation_pointer` 的通用通道；`components` 是值的前 N 个分量。
    Pointer {
        components: u8,
    },
    /// 0/1，按 step 求值。
    Visibility,
}

/// 片段外的取值方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Extrapolation {
    #[default]
    Constant,
    Linear,
    Cycle,
}

/// 一条通道曲线。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimTrack {
    pub id: TrackId,
    pub target: TargetRef,
    pub channel: Channel,
    #[serde(default)]
    pub keys: Vec<AnimKey>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub extrapolation: Extrapolation,
}

impl AnimTrack {
    /// 排序并按时间去重（同时间保留最后写入），见 `docs/03-data-model.md` §5.1。
    pub fn normalize_keys(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut deduped: Vec<AnimKey> = Vec::with_capacity(self.keys.len());
        for key in self.keys.drain(..) {
            match deduped.last_mut() {
                Some(last) if last.time == key.time => *last = key,
                _ => deduped.push(key),
            }
        }
        self.keys = deduped;
    }
}

/// 关键帧。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimKey {
    pub id: KeyId,
    pub time: f32,
    pub value: KeyValue,
    #[serde(default)]
    pub interp: Interp,
    #[serde(default)]
    pub tangent_mode: TangentMode,
    #[serde(default)]
    pub in_tangent: Tangent,
    #[serde(default)]
    pub out_tangent: Tangent,
    /// 加权切线用，0..1。
    #[serde(default = "default_weight")]
    pub weight: f32,
}

fn default_weight() -> f32 {
    1.0
}

/// 关键帧的值；维度必须与 `Channel` 一致。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum KeyValue {
    Scalar(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Quat([f32; 4]),
    Color([f32; 4]),
}

impl KeyValue {
    /// 该值占几个分量（`Quat`/`Color` 都是 4）。
    #[must_use]
    pub const fn components(self) -> u8 {
        match self {
            Self::Scalar(_) => 1,
            Self::Vec2(_) => 2,
            Self::Vec3(_) => 3,
            Self::Vec4(_) | Self::Quat(_) | Self::Color(_) => 4,
        }
    }

    /// 补 0 成 AIR 的 `[f32; 4]`。
    #[must_use]
    pub const fn to_array(self) -> [f32; 4] {
        match self {
            Self::Scalar(x) => [x, 0.0, 0.0, 0.0],
            Self::Vec2(v) => [v[0], v[1], 0.0, 0.0],
            Self::Vec3(v) => [v[0], v[1], v[2], 0.0],
            Self::Vec4(v) | Self::Quat(v) | Self::Color(v) => v,
        }
    }

    /// 按分量数从 AIR 的 `[f32; 4]` 截断；4 分量默认给 `Vec4`，
    /// 旋转/颜色的调用方再自行换 variant。
    #[must_use]
    pub const fn from_array(components: u8, v: [f32; 4]) -> Self {
        match components {
            0 | 1 => Self::Scalar(v[0]),
            2 => Self::Vec2([v[0], v[1]]),
            3 => Self::Vec3([v[0], v[1], v[2]]),
            _ => Self::Vec4(v),
        }
    }
}

/// 到下一个关键帧的插值方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interp {
    /// 保持到下一帧。
    Constant,
    #[default]
    Linear,
    /// 时间-值平面上的三次 Bezier 手柄。
    Bezier,
    /// 与 AIR `cubic` 兼容的三次 Hermite。
    CubicHermite,
}

/// 切线模式，独立于 `Interp`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TangentMode {
    Auto,
    #[default]
    AutoClamped,
    Free,
    Linear,
    Step,
    Weighted,
}

/// 相对关键帧的切线。
///
/// AIR 的 cubic 切线是「值/秒」的**逐分量**斜率，所以这里存 4 分量数组；
/// `dx` 只保留给 Bezier 手柄的时间长度，AIR 求值不需要它。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Tangent {
    /// 手柄时间长度（秒），`>= 0`；0 表示未设置/竖直。
    pub dx: f32,
    /// 每个分量的斜率（值/秒），前 N 个分量有效。
    pub slope: [f32; 4],
}

/// 编辑器 UI 状态，不参与 AIR 导出。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditorSettings {
    #[serde(default = "default_true")]
    pub snap_to_frame: bool,
    #[serde(default = "default_zoom")]
    pub timeline_zoom: f32,
    #[serde(default)]
    pub bookmarks: Vec<f32>,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            snap_to_frame: true,
            timeline_zoom: 1.0,
            bookmarks: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_zoom() -> f32 {
    1.0
}

fn default_fps() -> u32 {
    30
}

/// 编辑工程文档。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimDocument {
    /// 固定为 `a3d-anim`。
    #[serde(default = "default_format")]
    pub format: String,
    /// 工程版本，与 AIR 版本无关。
    #[serde(default)]
    pub version: u32,
    pub source: SourceRef,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default)]
    pub clips: Vec<AnimClip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_clip: Option<ClipId>,
    #[serde(default)]
    pub settings: EditorSettings,
    /// 单调 ID 分配器，随工程保存，避免重开后撞号。
    #[serde(default)]
    pub next_id: u64,
}

fn default_format() -> String {
    FORMAT.to_string()
}

impl AnimDocument {
    /// 新建一份空工程。
    #[must_use]
    pub fn new(source: SourceRef) -> Self {
        Self {
            format: FORMAT.to_string(),
            version: VERSION,
            source,
            fps: 30,
            clips: Vec::new(),
            active_clip: None,
            settings: EditorSettings::default(),
            next_id: 1,
        }
    }

    /// 分配一个文档内唯一的 ID（删除不回收）。
    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// 按 ID 找片段。
    #[must_use]
    pub fn clip(&self, id: ClipId) -> Option<&AnimClip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    /// 按 ID 找片段（可变）。
    pub fn clip_mut(&mut self, id: ClipId) -> Option<&mut AnimClip> {
        self.clips.iter_mut().find(|clip| clip.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Interp, KeyId, KeyValue,
        LoopMode, SourceRef, Tangent, TargetRef, TrackId,
    };

    fn sample_doc() -> AnimDocument {
        let mut doc = AnimDocument::new(SourceRef {
            path: "hero.glb".to_string(),
            sha256: "deadbeef".to_string(),
            container: "glb".to_string(),
        });
        let clip_id = ClipId(doc.alloc_id());
        let track_id = TrackId(doc.alloc_id());
        let later_key = KeyId(doc.alloc_id());
        let earlier_key = KeyId(doc.alloc_id());
        doc.clips.push(AnimClip {
            id: clip_id,
            name: "Walk".to_string(),
            duration: 1.2,
            loop_mode: LoopMode::Loop,
            tracks: vec![AnimTrack {
                id: track_id,
                target: TargetRef::Node {
                    id: super::NodeId(3),
                    path: "Root/Hips".to_string(),
                },
                channel: Channel::Rotation,
                keys: vec![
                    AnimKey {
                        id: later_key,
                        time: 0.5,
                        value: KeyValue::Quat([0.0, 0.0, 0.0, 1.0]),
                        interp: Interp::CubicHermite,
                        ..AnimKey::default_for_test(0.0)
                    },
                    AnimKey {
                        id: earlier_key,
                        time: 0.0,
                        value: KeyValue::Quat([0.0, 0.0, 0.0, 1.0]),
                        ..AnimKey::default_for_test(0.0)
                    },
                ],
                muted: false,
                locked: false,
                extrapolation: super::Extrapolation::Constant,
            }],
            notifies: Vec::new(),
            root_motion: None,
            color: [0, 0, 0],
        });
        doc
    }

    impl AnimKey {
        fn default_for_test(time: f32) -> Self {
            Self {
                id: KeyId(0),
                time,
                value: KeyValue::Scalar(0.0),
                interp: Interp::Linear,
                tangent_mode: super::TangentMode::Auto,
                in_tangent: Tangent::default(),
                out_tangent: Tangent::default(),
                weight: 1.0,
            }
        }
    }

    #[test]
    fn document_serde_roundtrip_keeps_fields() {
        let doc = sample_doc();
        let json = serde_json::to_string_pretty(&doc).expect("serialize");
        let back: AnimDocument = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(doc, back);
    }

    #[test]
    fn normalize_keys_sorts_and_keeps_last() {
        let doc = sample_doc();
        let track = &doc.clips[0].tracks[0];
        let mut track = track.clone();
        track.normalize_keys();
        assert_eq!(track.keys.len(), 2);
        assert!(track.keys[0].time < track.keys[1].time);

        let first_id = track.keys[0].id;
        track.keys.push(AnimKey {
            id: KeyId(99),
            time: 0.0,
            ..track.keys[0].clone()
        });
        track.normalize_keys();
        assert_eq!(track.keys.len(), 2);
        assert_eq!(track.keys[0].id, KeyId(99));
        assert_ne!(track.keys[0].id, first_id);
    }

    #[test]
    fn alloc_id_is_monotonic() {
        let mut doc = sample_doc();
        let a = doc.alloc_id();
        let b = doc.alloc_id();
        assert_eq!(b, a + 1);
    }
}
