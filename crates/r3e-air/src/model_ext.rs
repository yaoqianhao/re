//! AIR 材质扩展默认值、轨道采样与统计类型。

use crate::{AirAnimation, AirMaterialExtension, AirNode};
use serde::{Deserialize, Serialize};

impl AirMaterialExtension {
    /// 为某个材质新建一份扩展参数，所有数值取 glTF / AIR 的默认口径。
    ///
    /// 注意不能用 `Default::default()` 直接塞：结构体派生的零值会让
    /// `alpha_cutoff` 变成 0、`specular_factor` 变成 0、`emissive_strength` 变成 0，
    /// 和反序列化时的字段默认（0.5 / 1 / 1 / 100~400 nm）不一致。
    pub fn new(material: u32) -> Self {
        Self {
            material,
            attenuation_color: [1.0, 1.0, 1.0],
            alpha_cutoff: 0.5,
            specular_factor: 1.0,
            specular_color_factor: [1.0, 1.0, 1.0],
            iridescence_ior: 1.3,
            iridescence_thickness_min: 100.0,
            iridescence_thickness_max: 400.0,
            diffuse_transmission_color_factor: [1.0, 1.0, 1.0],
            emissive_strength: 1.0,
            ..Default::default()
        }
    }
}

pub(crate) fn default_one_f32() -> f32 {
    1.0
}

pub(crate) fn default_iridescence_ior() -> f32 {
    1.3
}

pub(crate) fn default_iridescence_thickness_min() -> f32 {
    100.0
}

pub(crate) fn default_iridescence_thickness_max() -> f32 {
    400.0
}

pub(crate) fn is_one_f32(value: &f32) -> bool {
    (*value - 1.0).abs() <= 1e-6
}

pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}

pub(crate) fn default_alpha_cutoff() -> f32 {
    0.5
}

pub(crate) fn is_half_f32(value: &f32) -> bool {
    (*value - 0.5).abs() <= 1e-6
}

pub(crate) fn default_attenuation_color() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

pub(crate) fn default_white_rgb() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

pub(crate) fn is_zero_rgb(value: &[f32; 3]) -> bool {
    value.iter().all(|component| component.abs() <= 1e-6)
}

pub(crate) fn is_white_rgb(value: &[f32; 3]) -> bool {
    value
        .iter()
        .all(|component| (*component - 1.0).abs() <= 1e-6)
}

pub(crate) fn is_zero_f32(value: &f32) -> bool {
    value.abs() <= 1e-6
}

/// `KHR_node_visibility` 的显式值；缺省节点按可见处理。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AirNodeVisibility {
    pub node: u32,
    pub visible: bool,
}

/// 关键帧之间怎么插值。
pub const INTERPOLATION_LINEAR: &str = "linear";
/// 保持前一帧到最后（glTF 的 `STEP`）。
pub const INTERPOLATION_STEP: &str = "step";
/// 三次 Hermite（glTF 的 `CUBICSPLINE`）：`in_tangents` / `out_tangents` 与
/// `values` 一一对应，单位是「每秒」。
pub const INTERPOLATION_CUBIC: &str = "cubic";

pub(crate) fn default_interpolation() -> String {
    INTERPOLATION_LINEAR.to_string()
}

pub(crate) fn is_linear_interpolation(value: &String) -> bool {
    value.is_empty() || value == INTERPOLATION_LINEAR
}

/// 一条轨道只驱动一个属性：位移/缩放是 Vec3，旋转是四元数（统一按 4 分量存）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirTrack {
    /// 目标节点下标。
    pub node: u32,
    /// `translation` / `rotation` / `scale`。
    pub property: String,
    /// 关键帧之间的插值方式：`linear`（默认，省略不写）/ `step`。
    ///
    /// glTF 的 `STEP` 原样带进来；`CUBICSPLINE` 在导入期已丢弃切线，降级成
    /// `linear`（切线没了按三次插只会更歪，线性至少是保守近似）。
    #[serde(
        default = "default_interpolation",
        skip_serializing_if = "is_linear_interpolation"
    )]
    pub interpolation: String,
    pub times: Vec<f32>,
    /// 每个时间点一个值：位移/缩放取前 3 个分量，旋转取 4 个（`x,y,z,w`）。
    pub values: Vec<[f32; 4]>,
    /// `CUBICSPLINE` 的入切线（每个关键帧一个，单位/秒）；其它插值方式为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_tangents: Vec<[f32; 4]>,
    /// `CUBICSPLINE` 的出切线（每个关键帧一个，单位/秒）；其它插值方式为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub out_tangents: Vec<[f32; 4]>,
}

impl Default for AirTrack {
    fn default() -> Self {
        Self {
            node: 0,
            property: String::new(),
            interpolation: default_interpolation(),
            times: Vec::new(),
            values: Vec::new(),
            in_tangents: Vec::new(),
            out_tangents: Vec::new(),
        }
    }
}

/// `AirTrack.property` 的枚举视图。AIR 里仍存字符串（格式稳定），
/// 采样与播放走枚举，避免逐帧比字符串。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackProperty {
    Translation,
    Rotation,
    Scale,
}

impl TrackProperty {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "translation" => Some(Self::Translation),
            "rotation" => Some(Self::Rotation),
            "scale" => Some(Self::Scale),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Translation => "translation",
            Self::Rotation => "rotation",
            Self::Scale => "scale",
        }
    }

    /// 有效分量数：旋转 4，位移/缩放 3（第 4 个分量恒 0，占位对齐）。
    pub fn components(self) -> usize {
        match self {
            Self::Rotation => 4,
            _ => 3,
        }
    }
}

/// 一次采样的结果：驱动哪个节点、哪个属性、值是什么。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackSample {
    pub node: u32,
    pub property: TrackProperty,
    pub value: [f32; 4],
}

impl AirTrack {
    pub fn property_kind(&self) -> Option<TrackProperty> {
        TrackProperty::parse(&self.property)
    }

    pub fn is_step(&self) -> bool {
        self.interpolation == INTERPOLATION_STEP
    }

    /// 轨道末端时间（时间轴为空时为 0）。
    pub fn end_time(&self) -> f32 {
        self.times
            .last()
            .copied()
            .filter(|t| t.is_finite())
            .unwrap_or(0.0)
    }

    /// 有效关键帧数：`times` / `values` 取较短的一侧（长度不符时按能用的部分算，
    /// 校验会把这种数据标成阻断级）。
    pub fn keyframe_count(&self) -> usize {
        self.times.len().min(self.values.len())
    }

    /// 在 `time` 处采样。
    ///
    /// 约定：
    /// - 时间轴为空 → `None`（没有姿态可给）；
    /// - 只有 1 帧、或 `time` 落在首帧之前 / 末帧之后 → 取端点值（hold，不循环；
    ///   循环由 `AirAnimation::wrap_time` 负责）；
    /// - `linear` 按属性插值：位移/缩放线性，旋转 slerp；
    /// - `step` 保持前一帧；
    /// - `time` 为 NaN/Inf 时取首帧（宁可静止也不要 NaN 扩散到整棵骨架）。
    pub fn sample_at(&self, time: f32) -> Option<[f32; 4]> {
        let n = self.keyframe_count();
        if n == 0 {
            return None;
        }
        // NaN 无法比较大小，任何分区/夹取都会得到未定义摆位，只能退回首帧；
        // ±∞ 则是有序的，交给下面的端点分支处理（-∞ 首帧、+∞ 末帧）。
        if time.is_nan() {
            return Some(self.values[0]);
        }
        if n == 1 || time <= self.times[0] {
            return Some(self.values[0]);
        }
        if time >= self.times[n - 1] {
            return Some(self.values[n - 1]);
        }
        // `partition_point` 给出第一个 > time 的下标，减一即左端点。
        let left = self.times[..n]
            .partition_point(|t| *t <= time)
            .saturating_sub(1)
            .min(n - 2);
        let (t0, t1) = (self.times[left], self.times[left + 1]);
        let (v0, v1) = (self.values[left], self.values[left + 1]);
        if self.is_step() {
            return Some(v0);
        }
        if t1.partial_cmp(&t0) != Some(std::cmp::Ordering::Greater) {
            // 时间轴重复（两个关键帧同一时刻）：取后一个，避免除零。
            return Some(v1);
        }
        let alpha = ((time - t0) / (t1 - t0)).clamp(0.0, 1.0);
        if self.interpolation == INTERPOLATION_CUBIC
            && self.in_tangents.len() >= n
            && self.out_tangents.len() >= n
        {
            let dt = t1 - t0;
            let a2 = alpha * alpha;
            let a3 = a2 * alpha;
            let h00 = 2.0 * a3 - 3.0 * a2 + 1.0;
            let h10 = a3 - 2.0 * a2 + alpha;
            let h01 = -2.0 * a3 + 3.0 * a2;
            let h11 = a3 - a2;
            let out0 = self.out_tangents[left];
            let in1 = self.in_tangents[left + 1];
            let mut value = [0.0f32; 4];
            let components = if self.property_kind() == Some(TrackProperty::Rotation) {
                4
            } else {
                3
            };
            for index in 0..components {
                value[index] = h00 * v0[index]
                    + h10 * dt * out0[index]
                    + h01 * v1[index]
                    + h11 * dt * in1[index];
            }
            if self.property_kind() == Some(TrackProperty::Rotation) {
                return Some(crate::util::normalize_quat(value));
            }
            value[3] = 0.0;
            return Some(value);
        }
        if self.property_kind() == Some(TrackProperty::Rotation) {
            Some(crate::util::slerp_quat(v0, v1, alpha))
        } else {
            Some([
                v0[0] + (v1[0] - v0[0]) * alpha,
                v0[1] + (v1[1] - v0[1]) * alpha,
                v0[2] + (v1[2] - v0[2]) * alpha,
                0.0,
            ])
        }
    }
}

impl AirAnimation {
    /// 真实时长：`duration` 为 0 或落后于轨道末端时用轨道末端兜底。
    ///
    /// 导入器本应算准 `duration`，但手写 AIR / 被裁剪的动画经常只留字段不填，
    /// 播放端直接按 `duration` 循环会把尾巴截掉。
    pub fn effective_duration(&self) -> f32 {
        let tail = self
            .tracks
            .iter()
            .map(AirTrack::end_time)
            .fold(0.0f32, f32::max);
        self.duration.max(tail)
    }

    /// 循环取模：把任意时间折到 `0..duration`。时长为 0 时恒返回 0。
    pub fn wrap_time(&self, time: f32) -> f32 {
        let duration = self.effective_duration();
        if duration.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !time.is_finite() {
            return 0.0;
        }
        let wrapped = time % duration;
        if wrapped < 0.0 {
            wrapped + duration
        } else {
            wrapped
        }
    }

    /// 关键帧总数（各轨道求和）。
    pub fn keyframe_count(&self) -> usize {
        self.tracks.iter().map(AirTrack::keyframe_count).sum()
    }

    /// 被驱动的节点数（去重）。视口可以据此判断「这条动画能动多少骨骼」。
    pub fn driven_node_count(&self) -> usize {
        let mut nodes = self
            .tracks
            .iter()
            .filter(|track| track.property_kind().is_some() && track.keyframe_count() > 0)
            .map(|track| track.node)
            .collect::<Vec<_>>();
        nodes.sort_unstable();
        nodes.dedup();
        nodes.len()
    }

    /// 采样全部轨道。未知属性（不是 TRS 三者）直接跳过。
    pub fn sample_at(&self, time: f32) -> Vec<TrackSample> {
        let mut out = Vec::with_capacity(self.tracks.len());
        for track in &self.tracks {
            let Some(property) = track.property_kind() else {
                continue;
            };
            let Some(value) = track.sample_at(time) else {
                continue;
            };
            out.push(TrackSample {
                node: track.node,
                property,
                value,
            });
        }
        out
    }

    /// 把 `time` 处的姿态写回节点 TRS，返回实际写入的轨道条数。
    ///
    /// 节点下标越界、未知属性、空时间轴都静默跳过——播放端不该因为一条坏轨道
    /// 丢掉整段动画；真正的数据错误由 `AirDoc::validate` 在导入期报出来。
    pub fn apply_at(&self, time: f32, nodes: &mut [AirNode]) -> usize {
        let mut written = 0;
        for track in &self.tracks {
            let Some(property) = track.property_kind() else {
                continue;
            };
            let Some(value) = track.sample_at(time) else {
                continue;
            };
            let Some(node) = nodes.get_mut(track.node as usize) else {
                continue;
            };
            match property {
                TrackProperty::Translation => node.position = [value[0], value[1], value[2]],
                TrackProperty::Rotation => node.rotation = crate::util::normalize_quat(value),
                TrackProperty::Scale => node.scale = [value[0], value[1], value[2]],
            }
            written += 1;
        }
        written
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
    /// morph 权重动画条数（与 `animation_count` 分开统计）。
    #[serde(default)]
    pub morph_animation_count: u32,
    /// `KHR_animation_pointer` 动画条数。
    #[serde(default)]
    pub pointer_animation_count: u32,
    /// 几何数据的估算内存占用（顶点属性 + 索引），用于判断能不能一次灌进 GPU。
    pub geometry_bytes: u64,
}
