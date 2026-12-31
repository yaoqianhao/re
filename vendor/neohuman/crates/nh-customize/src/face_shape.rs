//! 捏脸系统：参数 → 骨骼偏移 + morph 权重。
//!
//! 为什么不直接改顶点：UE 的骨骼网格体只有 morph 与骨骼两条写入路径，
//! 顶点级雕刻无法随动画/换装复用。这里的做法和 MetaHuman 一致：
//! 「雕刻参数」离线烘焙成「骨骼偏移 + morph 曲线」两套驱动，
//! 运行时只做查表与加权，几百个参数也能在 1ms 内算完。
//!
//! # 骨驱动写的是「骨骼局部轴」，不是网格轴
//!
//! 本文件所有 `BoneDriver` 的 `translation` / `rotation` / `scale` 都在**骨骼局部坐标系**
//! 求值。资产（`assets/default_male_mote3_facefix.glb`）里 23 根 `face_*` 骨是统一朝向，
//! 从 `skin.inverseBindMatrices` 反推的映射为：
//!
//! | 局部分量 | 网格空间方向 |
//! | --- | --- |
//! | +X | 网格 +Y（上） |
//! | +Y | 网格 -Z（后） |
//! | +Z | 网格 -X（朝左，即右耳的反方向） |
//!
//! 左右对称骨映射一致、无镜像。所以要在网格某方向上动，必须落到对应局部分量：
//! 上下 / 脸长 / 颧骨高 / 唇厚 / 嘴角 → 局部 **X**；前后 / 前突 / 眼窝深 / 鼻梁 → 局部 **Y**
//! （符号相反）；左右 / 脸宽 / 下颌宽 / 眼距 / 鼻翼 → 局部 **Z**（同样符号相反）。
//! 按网格直觉写（X=左右、Z=前后）会让参数动到完全无关的方向上。

use glam::{Quat, Vec3};
use nh_core::Transform;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 单根骨骼的偏移，用数组表示以便 JSON 存档。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct BoneOffsetSpec {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Default for BoneOffsetSpec {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }
    }
}

impl BoneOffsetSpec {
    pub fn translate(x: f32, y: f32, z: f32) -> Self {
        Self {
            translation: [x, y, z],
            ..Default::default()
        }
    }

    pub fn scale(sx: f32, sy: f32, sz: f32) -> Self {
        Self {
            scale: [sx, sy, sz],
            ..Default::default()
        }
    }

    /// 绕**局部 Y（前后轴）**旋转 `deg` 度。
    ///
    /// 眼睑/眼球这套参数里，「抬某一端」只能靠绕 Y 转：局部 +X 是上、+Z 是左，
    /// 绕前后轴转动正好把两端一抬一压。写四元数手算容易把半角写错（`sin(θ)` 当
    /// `sin(θ/2)` 用，实际转角翻倍），所以统一走这个辅助函数。
    pub fn rot_y(deg: f32) -> Self {
        let half = deg.to_radians() * 0.5;
        Self {
            rotation: [0.0, half.sin(), 0.0, half.cos()],
            ..Default::default()
        }
    }

    pub fn to_transform(self) -> Transform {
        Transform {
            translation: Vec3::from_array(self.translation),
            rotation: Quat::from_array(self.rotation).normalize(),
            scale: Vec3::from_array(self.scale),
        }
    }

    fn lerp_to_identity(self, t: f32) -> Transform {
        let ident = Transform::IDENTITY;
        Transform::lerp(&ident, &self.to_transform(), t)
    }
}

/// 一个参数如何驱动某根骨骼：给出「最小端偏移」与「最大端偏移」，
/// 中间值在单位变换与该端点之间插值。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BoneDriver {
    pub bone: String,
    #[serde(default)]
    pub at_min: BoneOffsetSpec,
    #[serde(default)]
    pub at_max: BoneOffsetSpec,
}

impl BoneDriver {
    pub fn new(bone: &str, at_min: BoneOffsetSpec, at_max: BoneOffsetSpec) -> Self {
        Self {
            bone: bone.to_string(),
            at_min,
            at_max,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MorphDriver {
    pub morph: String,
    /// 参数取最大值时的 morph 权重（取最小值时为 0）。
    pub at_max: f32,
}

/// 参数的主驱动通道。决定 `evaluate` 把结果送到骨骼、morph 还是材质。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParamKind {
    /// 骨骼偏移（默认）：位移 / 缩放 / 旋转，全部可逆。
    #[default]
    Bone,
    /// 形态键（blend shape）：局部形状，需要美术提供 `shape_*` 资产。
    Morph,
    /// 材质标量：肤色、粗糙度等，不参与几何。
    Material,
    /// 程序化顶点整形：由工作台在蒙皮/烘焙后按几何量直接位移顶点
    /// （如内外眼角高低：需要只动眼角、固定睑缘中段，单骨权重做不出独立四自由度）。
    Procedural,
}

/// 参数在**当前这份资产**上能不能真的生效。
///
/// 参数表是全资产通用的一份（34 项骨驱动 + 5 项 morph + 材质项），但资产千差万别：
/// 默认男模 mote3 自带 90 骨且没有任何 morph，面部骨上也没有顶点权重时，27 项骨驱动
/// 参数拖了只有骨骼在动、皮肉不动，5 项 morph 参数连 target 都没有。界面上不做区分，
/// 用户只能靠逐项拖滑块去猜，这是最坏的体验。所以把「能不能生效」显式算出来，
/// 由界面置灰 + 标注，由命令行在导出前拦截。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamSupport {
    /// 驱动通道齐备：拖滑块预览会动，导出也会写。
    Ready,
    /// 骨骼类参数，但驱动骨一根都没绑到顶点上：只有骨骼在动，皮肉不动。
    NoFaceWeight,
    /// 形态键类参数，资产里没有对应 morph target。
    NoMorph,
    /// 材质类参数：不吃骨骼也不吃 morph，导出写材质标量。
    Material,
}

impl ParamSupport {
    /// 界面上跟在参数名后面的短标记；`None` 表示该行完全正常，不加任何标记。
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Ready | Self::Material => None,
            Self::NoFaceWeight => Some("无面部权重"),
            Self::NoMorph => Some("无形态键"),
        }
    }

    /// 这一项在当前资产上会不会真的改到几何/颜色。
    pub fn is_effective(self) -> bool {
        matches!(self, Self::Ready | Self::Material)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FaceShapeParam {
    pub id: String,
    pub label: String,
    pub group: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    #[serde(default)]
    pub kind: ParamKind,
    #[serde(default)]
    pub bones: Vec<BoneDriver>,
    #[serde(default)]
    pub morphs: Vec<MorphDriver>,
}

impl FaceShapeParam {
    pub fn new(id: &str, label: &str, group: &str, min: f32, max: f32) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            group: group.to_string(),
            min,
            max,
            default: (min + max) * 0.5,
            kind: ParamKind::Bone,
            bones: Vec::new(),
            morphs: Vec::new(),
        }
    }

    pub fn kind(mut self, kind: ParamKind) -> Self {
        self.kind = kind;
        self
    }

    /// 在当前资产上的可生效性。
    ///
    /// `has_bone_weight` / `has_morph` 由调用方按「这份资产到底绑了什么」回答：前者问
    /// 某根骨是否有非零顶点权重，后者问某个 morph 名是否存在。判定只认资产事实，
    /// 不看参数表声明 —— 参数表说「我有 23 根面骨」，和「这 23 根骨真的拖着肉」是两回事。
    pub fn support(
        &self,
        has_bone_weight: &dyn Fn(&str) -> bool,
        has_morph: &dyn Fn(&str) -> bool,
    ) -> ParamSupport {
        match self.kind {
            ParamKind::Material => ParamSupport::Material,
            ParamKind::Procedural => ParamSupport::Ready,
            ParamKind::Morph => {
                if self.morphs.iter().any(|driver| has_morph(&driver.morph)) {
                    ParamSupport::Ready
                } else {
                    ParamSupport::NoMorph
                }
            }
            ParamKind::Bone => {
                if self
                    .bones
                    .iter()
                    .any(|driver| has_bone_weight(&driver.bone))
                {
                    ParamSupport::Ready
                } else {
                    ParamSupport::NoFaceWeight
                }
            }
        }
    }

    pub fn with_default(mut self, default: f32) -> Self {
        self.default = default.clamp(self.min, self.max);
        self
    }

    pub fn bone(mut self, driver: BoneDriver) -> Self {
        self.bones.push(driver);
        self
    }

    pub fn morph(mut self, morph: &str, at_max: f32) -> Self {
        self.morphs.push(MorphDriver {
            morph: morph.to_string(),
            at_max,
        });
        self
    }

    pub fn clamp(&self, v: f32) -> f32 {
        v.clamp(self.min, self.max)
    }

    fn blend_factor(&self, v: f32) -> f32 {
        if v >= self.default {
            if (self.max - self.default).abs() < 1e-6 {
                0.0
            } else {
                ((v - self.default) / (self.max - self.default)).clamp(0.0, 1.0)
            }
        } else if (self.default - self.min).abs() < 1e-6 {
            0.0
        } else {
            -((self.default - v) / (self.default - self.min)).clamp(0.0, 1.0)
        }
    }
}

/// 全局幅度倍率的默认值：1.0 表示严格按参数表里标定的位移常量出偏移。
pub const DEFAULT_AMPLITUDE: f32 = 1.0;
/// 幅度倍率下限：0 = 整张脸的骨骼/形态驱动全部归零（等于素体）。
pub const AMPLITUDE_MIN: f32 = 0.0;
/// 幅度倍率上限：5 倍。再大就是夸张漫画脸，且容易自穿插。
pub const AMPLITUDE_MAX: f32 = 5.0;

/// 把外部传入的倍率收进合法区间。非有限值（NaN / inf）一律退回默认 1.0，
/// 避免一个坏配方把整张脸算成 NaN。
pub fn sanitize_amplitude(raw: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(AMPLITUDE_MIN, AMPLITUDE_MAX)
    } else {
        DEFAULT_AMPLITUDE
    }
}

fn default_amplitude() -> f32 {
    DEFAULT_AMPLITUDE
}

/// 捏脸存档（参数 id → 值 + 全局幅度倍率）。可直接 JSON 落盘，跨设备/跨版本兼容。
///
/// `amplitude` 随配方一起存档，是为了让「同一份 JSON 到哪都长出同一张脸」这条
/// 幂等承诺不被工作台里的临时倍率破坏；旧版 `nh-recipe/1` 没有该字段时按 1.0 读。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FaceShapeRecipe {
    pub values: BTreeMap<String, f32>,
    #[serde(default = "default_amplitude")]
    pub amplitude: f32,
}

impl Default for FaceShapeRecipe {
    fn default() -> Self {
        Self {
            values: BTreeMap::new(),
            amplitude: DEFAULT_AMPLITUDE,
        }
    }
}

impl FaceShapeRecipe {
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置全局幅度倍率（越界自动收敛，非有限值退回 1.0）。
    pub fn set_amplitude(&mut self, raw: f32) -> f32 {
        self.amplitude = sanitize_amplitude(raw);
        self.amplitude
    }

    pub fn set(&mut self, id: &str, value: f32) {
        self.values.insert(id.to_string(), value);
    }

    pub fn get(&self, id: &str) -> Option<f32> {
        self.values.get(id).copied()
    }

    /// 已显式设置的参数对；未出现在这里的参数按参数表默认值处理。
    pub fn entries(&self) -> impl Iterator<Item = (&str, f32)> {
        self.values.iter().map(|(k, v)| (k.as_str(), *v))
    }

    /// 已设置参数个数。
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

/// 面部默认配方的性别预设。
///
/// 与资产拓扑的 `gender` 字段（`male` / `female` / `unisex`）同名同义，
/// 男女资产同拓扑，因此同一份配方可在两者间通行，只有默认值不同。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FaceSex {
    Male,
    Female,
    Unisex,
}

/// 男性默认偏置（乘在中值 default 上，仅形体参数）。
const MALE_BIAS: &[(&str, f32)] = &[
    ("face_width", 1.04),
    ("jaw_width", 1.08),
    ("chin_protrude", 1.03),
    ("chin_point", 0.97),
    ("cheekbone_height", 1.04),
    ("eye_size", 0.97),
    ("eye_tilt", 0.97),
    ("eye_depth", 1.03),
    ("nose_width", 1.06),
    ("nose_height", 1.04),
    ("nose_bridge_depth", 1.03),
    ("lip_thickness", 0.94),
    ("lip_upper_thick", 0.95),
    ("lip_lower_thick", 0.95),
    ("mouth_width", 1.03),
    ("ear_size", 1.03),
    ("brow_density", 1.12),
    // M3 补口：男性的额头更宽更后倾、下颌角更方、眼位略低。
    // 瞳孔大小不分性别（美术上无依据，不做臆造），故不出现在两张偏置表里。
    ("forehead_width", 1.04),
    ("forehead_slope", 1.06),
    ("jaw_angle", 1.10),
    ("eye_position", 0.98),
];

/// 女性默认偏置（乘在中值 default 上，仅形体参数）。
const FEMALE_BIAS: &[(&str, f32)] = &[
    ("face_width", 0.97),
    ("jaw_width", 0.92),
    ("chin_point", 1.03),
    ("cheekbone_height", 0.97),
    ("eye_size", 1.04),
    ("eye_height", 1.03),
    ("eye_tilt", 1.03),
    ("nose_width", 0.95),
    ("nose_height", 0.97),
    ("nose_tip_size", 0.96),
    ("lip_thickness", 1.07),
    ("lip_upper_thick", 1.06),
    ("lip_lower_thick", 1.08),
    ("brow_density", 0.92),
    // M3 补口：女性的额头更窄更平、下颌角更收、眼位略高。
    ("forehead_width", 0.97),
    ("forehead_slope", 0.96),
    ("jaw_angle", 0.90),
    ("eye_position", 1.03),
];

impl FaceSex {
    /// 解析性别字符串（大小写不敏感；`m` / `f` 作为简写；空串视为 unisex）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "male" | "m" => Some(Self::Male),
            "female" | "f" => Some(Self::Female),
            "unisex" | "neutral" | "" => Some(Self::Unisex),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Male => "male",
            Self::Female => "female",
            Self::Unisex => "unisex",
        }
    }

    /// 该性别对指定参数的默认值偏置；`None` 表示沿用中值。
    fn bias(&self, id: &str) -> Option<f32> {
        let table = match self {
            Self::Male => MALE_BIAS,
            Self::Female => FEMALE_BIAS,
            Self::Unisex => return None,
        };
        table.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
    }
}

/// 参数表 + 求值结果。
#[derive(Clone, Debug, Default)]
pub struct FaceShapeCatalog {
    params: Vec<FaceShapeParam>,
}

/// 求值输出：直接喂给 `FaceRig::apply_offsets` 与网格 morph。
#[derive(Clone, Debug, Default)]
pub struct FaceShapeOutput {
    pub bones: Vec<(String, Transform)>,
    pub morphs: Vec<(String, f32)>,
    /// 材质标量（0..1），供 `nh-mesh` 的材质层或 UE 的 MI 参数使用。
    pub materials: Vec<(String, f32)>,
    /// 本次求值实际使用的全局幅度倍率（便于契约 / 报告如实记录）。默认输出为 1.0。
    pub amplitude: f32,
}

impl FaceShapeOutput {
    pub fn morph(&self, name: &str) -> f32 {
        self.morphs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
            .unwrap_or(0.0)
    }
}

impl FaceShapeCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// 内置 44 项捏脸参数（几何 40 + 材质 4），分组与 `docs/roadmap-customization.md` P2 参数规划一致；
    /// 「眼型」组（内/外眦高低、上下睑弧度、眼型圆润）是 M4 追加的眼形专用轴。
    ///
    /// 设计原则：
    /// - **骨相优先**：能用骨骼位移/缩放表达的（脸宽、下颌、眼距）走 `BoneDriver`，零资产门槛、可逆、可与动画叠加；
    /// - **局部形状留钩子**：鼻梁高低、卧蚕、双眼皮这类只有形态键能做的走 `ParamKind::Morph`，
    ///   morph 名统一 `shape_<param_id>`，美术按名建 key 后即可自动接管（未建 key 时该参数静默不生效，不会崩）；
    /// - **材质单独出桶**：肤色/粗糙度等不参与几何，输出到 `FaceShapeOutput::materials`。
    pub fn default_human() -> Self {
        use BoneOffsetSpec as O;
        use ParamKind::{Material, Morph, Procedural};
        let mut c = Self::new();

        // ---------- 轮廓 (6)
        // 轴映射（2026-11-11 按 `default_male_mote3_facefix.glb` 逆绑定矩阵实测，
        // 见 `docs/p2-ethnic-age-plan.md` §6.6）：
        // 面骨系（head / face_root / face_cheek_* / face_jaw）的局部轴实测映射：
        // 局部 **X 对应世界高度**（+X 向上）、局部 **Y 对应世界前后**（+Y 向后，即网格 -Z）、
        // 局部 **Z 对应世界宽度**（+Z 向角色左侧，即网格 -X）。
        // 旧实现把「脸宽」写成 `head` 的局部 Y 缩放（前后拉长）、「脸长」写成
        // `face_root` 的局部 Y 缩放，前者把脸宽参数落在了前后轴上，是轴错位。
        //
        // 力度：自动权重刻意排除面骨（`nh-mesh/src/auto_rig.rs` 的
        // `面部骨不应参与自动权重` 断言），资产自带的面骨权重也很稀疏 —— 直接统计
        // `assets/default_male_mote3_facefix.glb` 的 JOINTS_0/WEIGHTS_0：23309 个蒙皮顶点里
        // 只有 892 个（3.8%）带 `face_*` 权重，其中 766 个由面骨主导，且集中在舌、耳、
        // 唇（`face_cheek_l` 仅 129 个、`face_jaw` 仅 24 个，单顶点峰值权重约 0.67）。
        // 所以只动 face_cheek_* / face_root 时可见位移只有毫米级，E2-a 把主力度挂到 `head`。
        //
        // 端点上限受头部附件间隙预算约束（实测）：`emit` 的贴合度尺子用的是 rest 体表，
        // 而 `toufa_long_01` 的 `fit.auto` 是「按 head 区域 bbox 沿 x 填充 1.3 倍」，
        // 头骨横向一动，发丝与头皮/肩背的相对位置就整体错开，`reshape` 得靠推顶去补。
        // 端点取 ±5%（value 1.06 → 头宽 +2.0% ≈ +1.2 mm；0.85/1.15 两端拉开 10% 头宽，
        // 落到人种预设上是 default_male 1.06 → ×1.02、default_female 0.95 → ×1.00）。
        // 已知限制：横向成分一上，宽胸 0.80 档长发 `reshape` 会把 120 mm 单轮推顶上限
        // 跑满（passes 6 / push_max 119.999 / over_cap_vertices 1），最终 min_signed 只有
        // 0.592 mm 而非预算线 2.000 mm —— 旧错轴之所以能"达标"，是因为它把发丝沿前后
        // 撑开、压根没跟头宽对齐。真正的解法是资产侧按部位重算 fit 尺度（用应用 shape 后的
        // head bbox），不在参数表里为迁就旧口径而改回局部 Y。
        c.add(
            FaceShapeParam::new("face_width", "脸宽", "轮廓", 0.85, 1.15)
                // 横向落在局部 Z（真宽度）。旧版挂在第二个下标上，那是局部 Y = 前后，
                // 等于用「脸宽」把脸拉长/压扁。
                //
                // 注意副作用：头发链节挂在 `head` 下，`head` 的横向 scale 会把发丝一起
                // 横向撑开，吃掉 `toufa_long_01` 的贴合余量（宽胸 0.80 档实测 reshape 只能
                // 推到 0.592mm，旧错轴靠「前后撑开发丝」把它顶到 2.000mm，属错轴副作用）。
                // 真正的解法在资产侧按部位重做 fit 尺度，这里不为了迁就错轴而改回局部 Y。
                .bone(BoneDriver::new(
                    "head",
                    O::scale(1.0, 1.0, 0.95),
                    O::scale(1.0, 1.0, 1.05),
                ))
                // face_cheek_* 权重稀疏（`face_cheek_l` 129 顶点 / `face_cheek_r` 52 顶点），
                // 这两行是给局部权重通道与更细资产留的口子，主力度仍是上面的 `head`。
                .bone(BoneDriver::new(
                    "face_cheek_l",
                    O::scale(1.0, 1.0, 0.94),
                    O::scale(1.0, 1.0, 1.08),
                ))
                .bone(BoneDriver::new(
                    "face_cheek_r",
                    O::scale(1.0, 1.0, 0.94),
                    O::scale(1.0, 1.0, 1.08),
                ))
                .morph("shape_face_width", 1.0),
        );
        c.add(
            // 值域从 0.9..1.1 收到 0.94..1.06：head 的 X 端点只有 ±6%，值域放宽会把
            // 相邻年龄档的差异压在端点之外（原来 0.97 vs 1.05 实际只差 2mm）。
            FaceShapeParam::new("face_length", "脸长", "轮廓", 0.94, 1.06)
                .bone(BoneDriver::new(
                    "head",
                    O::scale(0.94, 1.0, 1.0),
                    O::scale(1.06, 1.0, 1.0),
                ))
                .bone(BoneDriver::new(
                    "face_root",
                    O::scale(0.96, 1.0, 1.0),
                    O::scale(1.04, 1.0, 1.0),
                )),
        );
        c.add(
            // 下颌是「宽度」量，按同一轴映射走局部 Y（旧实现写局部 X，实际改的是下颌高度）。
            // 注：`face_jaw` 权重极稀疏（仅 24 个顶点带权，单顶点峰值约 0.51），该参数
            // 画面效果弱。此前 §6.5 记的"零权重 / 无画面效果"不准确：那次目检用的默认视角
            // 拍到的是后脑勺（相机前向写死 +Z），本来就看不到下颌，不能作为面无效果的证据。
            // 参数已从人种签名表移出，驱动保留待 E3 的局部权重/morph 资产。
            FaceShapeParam::new("jaw_width", "下颌宽", "轮廓", 0.8, 1.2).bone(BoneDriver::new(
                "face_jaw",
                O::scale(1.0, 1.0, 0.90),
                O::scale(1.0, 1.0, 1.14),
            )),
        );
        c.add(
            FaceShapeParam::new("chin_protrude", "下巴前突", "轮廓", 0.8, 1.2).bone(
                BoneDriver::new(
                    "face_jaw",
                    O::translate(0.0, 0.004, 0.0),
                    O::translate(0.0, -0.006, 0.0),
                ),
            ),
        );
        c.add(
            FaceShapeParam::new("chin_point", "下巴尖", "轮廓", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_jaw",
                    O::scale(1.0, 1.04, 1.0),
                    O::scale(1.0, 0.96, 1.0),
                ))
                .morph("shape_chin_point", 1.0),
        );
        c.add(
            FaceShapeParam::new("cheekbone_height", "颧骨高", "轮廓", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_cheek_l",
                    O::translate(-0.003, 0.0, 0.0),
                    O::translate(0.004, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_cheek_r",
                    O::translate(-0.003, 0.0, 0.0),
                    O::translate(0.004, 0.0, 0.0),
                ))
                .morph("shape_cheekbone_high", 1.0),
        );

        // ---------- 额头 / 下颌线 (3)：需求 3.1 的「额头」「下颌棱角」缺口（M3.1）
        c.add(
            FaceShapeParam::new("forehead_width", "额宽", "轮廓", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_brow_l",
                    O::scale(1.0, 1.0, 0.94),
                    O::scale(1.0, 1.0, 1.06),
                ))
                .bone(BoneDriver::new(
                    "face_brow_r",
                    O::scale(1.0, 1.0, 0.94),
                    O::scale(1.0, 1.0, 1.06),
                ))
                .morph("shape_forehead_width", 1.0),
        );
        c.add(
            FaceShapeParam::new("forehead_slope", "额倾", "轮廓", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_brow_l",
                    O::translate(0.0, -0.003, 0.0),
                    O::translate(0.0, 0.004, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_brow_r",
                    O::translate(0.0, -0.003, 0.0),
                    O::translate(0.0, 0.004, 0.0),
                ))
                .morph("shape_forehead_slope", 1.0),
        );

        // ---------- 眉骨 (4)：眉弓专用轴（高度 / 前突 / 宽度 / 弧度）
        // 只驱动 `face_brow_l/r` 两根眉骨：男基座约 3 千顶点带权、女基座约 1.2 千
        // 顶点带权，主权重都 >= 1.0，动骨即可真实带动眉弓处皮肤与挂在骨上的眉毛。
        // 轴映射沿用文件顶约定：局部 +X = 网格 +Y（上）、+Y = 网格 -Z（后）、
        // +Z = 网格 -X（左）；幅度与额倾/眼窝深同量级（2~3.5 mm 局部平移、4° 旋转）。
        c.add(
            FaceShapeParam::new("brow_ridge_height", "眉弓高度", "眉骨", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_brow_l",
                    O::translate(-0.0025, 0.0, 0.0),
                    O::translate(0.0030, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_brow_r",
                    O::translate(-0.0025, 0.0, 0.0),
                    O::translate(0.0030, 0.0, 0.0),
                )),
        );
        // 前突方向在局部 -Y（网格 +Z）；加大 = 眉弓更凸出，减小 = 更平。
        c.add(
            FaceShapeParam::new("brow_ridge_protrude", "眉弓前突", "眉骨", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_brow_l",
                    O::translate(0.0, 0.0025, 0.0),
                    O::translate(0.0, -0.0035, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_brow_r",
                    O::translate(0.0, 0.0025, 0.0),
                    O::translate(0.0, -0.0035, 0.0),
                )),
        );
        // 左骨向外是局部 +Z（网格 -X），右骨向外是局部 -Z（网格 +X），两骨反号平移。
        c.add(
            FaceShapeParam::new("brow_ridge_width", "眉弓宽度", "眉骨", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_brow_l",
                    O::translate(0.0, 0.0, -0.0020),
                    O::translate(0.0, 0.0, 0.0020),
                ))
                .bone(BoneDriver::new(
                    "face_brow_r",
                    O::translate(0.0, 0.0, 0.0020),
                    O::translate(0.0, 0.0, -0.0020),
                )),
        );
        // 绕局部 Y（前后轴）旋转：正角抬局部 +Z 端。左骨 +Z 是外侧（抬外眉弓），
        // 右骨 +Z 是内侧，所以「外端上挑」要左右反号，否则两侧会朝相反方向歪。
        c.add(
            FaceShapeParam::new("brow_ridge_arch", "眉弓弧度", "眉骨", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_brow_l",
                    BoneOffsetSpec::rot_y(-4.0),
                    BoneOffsetSpec::rot_y(4.0),
                ))
                .bone(BoneDriver::new(
                    "face_brow_r",
                    BoneOffsetSpec::rot_y(4.0),
                    BoneOffsetSpec::rot_y(-4.0),
                )),
        );
        // 下颌线角度（需求「骨骼轮廓级调节：下颌线角度」）：
        // 与 jaw_width 的「横向宽度」不同，这里调的是下颌角的开合，走 face_jaw 绕 Y 旋转。
        // 幅度保持 ±1.7°：E2-a 曾试提到 ±3.6°，当时"实测顶点位移为 0"的判断是在默认
        // 视角下量的 —— 而那时相机前向写死 +Z、拍的是后脑勺，看不到下颌，这个 0 不能
        // 当作"面无效果"的证据。按 GLB 权重直接统计，面骨并非零权重：23309 个蒙皮顶点里
        // 766 个由 `face_*` 主导（主要在舌、耳、唇）。幅度之所以不做无意义放大，是因为
        // `face_jaw` 只抓着 24 个顶点、峰值权重约 0.51，放大角度换不到成比例的可见变化；
        // 真正决定下颌观感的是 `shape_jaw_angle` 这个 morph 通道。
        c.add(
            FaceShapeParam::new("jaw_angle", "下颌线角度", "轮廓", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_jaw",
                    BoneOffsetSpec {
                        rotation: [0.0, -0.014835, 0.0, 0.999890], // 绕 Y -1.7°
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0, 0.014835, 0.0, 0.999890], // 绕 Y +1.7°
                        ..O::default()
                    },
                ))
                .morph("shape_jaw_angle", 1.0),
        );

        // ---------- 眼 (10)
        // 眼距（需求「调整两眼之间的距离」）：
        // 局部 Z 正 = 网格 -X（左），所以「左眼往左、右眼往右」= l 吃 +Z、r 吃 -Z。
        // 早前把这两根骨的符号写反了（l 吃 -Z、r 吃 +Z），结果滑块往「大」拖时两眼
        // 一起向鼻梁收，看着像脸变窄、眼窝内缩，而不是眼距变大 —— 轴契约测试只查
        // 「动了哪根轴」不查方向，所以一直是绿的。别再把符号直觉当成轴问题。
        //
        // 幅度：±3 mm 局部平移。面骨带缩放，实测网格位移约 1.83 倍 →
        // 每侧 ±5.5 mm、端点合计约 11 mm（人脸两眼间距 60～65 mm 的 17%），
        // 既读得出变化，又不至于把眼窝拽到太阳穴上。改这个数请连带跑
        // `cargo test -p nh-cli --test param_sign_contract`。
        c.add(
            FaceShapeParam::new("eye_spacing", "眼距", "眼", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::translate(0.0, 0.0, -0.003),
                    O::translate(0.0, 0.0, 0.003),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::translate(0.0, 0.0, 0.003),
                    O::translate(0.0, 0.0, -0.003),
                )),
        );
        // 眼睛高低（需求「眼大小/高低」中的「高低」）：eye_size 管大小、eye_height 管眼裂开合，
        // 这里管的是整只眼睛的纵向位置。眼睑骨是 face_eye_* 的子级，会自然跟随，不必单列驱动器。
        c.add(
            FaceShapeParam::new("eye_position", "眼睛高低", "眼", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::translate(0.0, -0.0035, 0.0),
                    O::translate(0.0, 0.0035, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::translate(0.0, -0.0035, 0.0),
                    O::translate(0.0, 0.0035, 0.0),
                ))
                .morph("shape_eye_position", 1.0),
        );
        c.add(
            FaceShapeParam::new("eye_size", "眼睛大小", "眼", 0.75, 1.25)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::scale(0.85, 1.0, 0.85),
                    O::scale(1.15, 1.0, 1.15),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::scale(0.85, 1.0, 0.85),
                    O::scale(1.15, 1.0, 1.15),
                ))
                .morph("shape_eye_size", 1.0),
        );
        c.add(
            FaceShapeParam::new("eye_height", "眼裂高度", "眼", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_lid_upper_l",
                    O::translate(-0.002, 0.0, 0.0),
                    O::translate(0.003, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lid_upper_r",
                    O::translate(-0.002, 0.0, 0.0),
                    O::translate(0.003, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lid_lower_l",
                    O::translate(0.002, 0.0, 0.0),
                    O::translate(-0.002, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lid_lower_r",
                    O::translate(0.002, 0.0, 0.0),
                    O::translate(-0.002, 0.0, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("eye_width", "眼裂宽度", "眼", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::scale(1.0, 1.0, 0.95),
                    O::scale(1.0, 1.0, 1.08),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::scale(1.0, 1.0, 0.95),
                    O::scale(1.0, 1.0, 1.08),
                )),
        );
        c.add(
            FaceShapeParam::new("eye_tilt", "眼角上挑", "眼", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    BoneOffsetSpec {
                        rotation: [0.0, -0.0872, 0.0, 0.9962], // 绕局部 Y（前后轴）：外眼角下压
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0872, 0.0, 0.9962], // 绕局部 Y（前后轴）：外眼角上挑
                        ..O::default()
                    },
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0872, 0.0, 0.9962], // 绕局部 Y（前后轴）：外眼角下压
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0, -0.0872, 0.0, 0.9962], // 绕局部 Y（前后轴）：外眼角上挑
                        ..O::default()
                    },
                ))
                .morph("shape_eye_tilt", 1.0),
        );
        c.add(
            FaceShapeParam::new("eye_depth", "眼窝深", "眼", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::translate(0.0, -0.003, 0.0),
                    O::translate(0.0, 0.004, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::translate(0.0, -0.003, 0.0),
                    O::translate(0.0, 0.004, 0.0),
                ))
                .morph("shape_eye_depth", 1.0),
        );
        c.add(
            FaceShapeParam::new("double_eyelid", "双眼皮", "眼", 0.0, 1.0)
                .with_default(0.0)
                .kind(Morph)
                .morph("shape_double_eyelid", 1.0),
        );
        c.add(
            FaceShapeParam::new("eye_bag", "卧蚕", "眼", 0.0, 1.0)
                .with_default(0.0)
                .kind(Morph)
                .morph("shape_eye_bag", 1.0),
        );

        // 瞳孔大小（需求「瞳孔可调」）：历史参数表只有眼裂 / 眼睑维度，没有瞳孔本身。
        //
        // 走材质域而不是形态键：瞳孔放大在真实资产上无法用几何表达——
        // 实测眼球前表面顶点间距约 19mm，任何能通过「可见性闸门」的位移（峰值≥3mm）
        // 都必然把眼球顶到眼睑外，直接违反 P0「全参数严格无穿模」。
        // 业界的通行做法也是改虹膜贴图 UV 缩放（`mat_iris_scale`），几何一动不动。
        c.add(
            FaceShapeParam::new("pupil_size", "瞳孔大小", "眼", 0.0, 1.0)
                .with_default(0.0)
                .kind(Material)
                .morph("mat_iris_scale", 1.0),
        );

        // ---------- 眼型 (4)
        //
        // 与「眼」组的分工：「眼」管**整只眼睛**多大、摆哪、开多高、挑不挑
        // （`eye_size` / `eye_spacing` / `eye_height` / `eye_tilt`）；
        // 「眼型」管**眼裂轮廓本身**——高宽比、内外眦高低、上下睑拱度。
        // 前者回答「眼睛长得大不大」，后者回答「眼睛长什么样」。
        //
        // 五项全走骨驱动，不挂形态键：实测 `default_male_mote3_facefix.glb` 里
        // `face_eye_l/r` 权重 345.2 / 358.5、`face_lid_upper_l/r` 104.8 / 93.9、
        // `face_lid_lower_l/r` 92.5 / 94.4——眼睑顶点确实挂在四根睑骨上，
        // 睑骨一动轮廓就动，不存在「滑了没反应」的空参（挂形态键反而会被
        // `face_warn` 记成「缺形态键」，把本来生效的参数误标成失效）。
        //
        // 旋转方向约定（与 `eye_tilt` 同一套）：绕**局部 Y（前后轴）**正角，
        // 抬的是该骨「朝左（局部 +Z）那一端」。左眼在网格 -X 侧、其外眦在 +Z 端；
        // 右眼在 +X 侧、其内眦在 +Z 端。故同一个解剖动作（如「抬外眦」）
        // 左眼要用正角、右眼要用负角——写反了就是两只眼睛朝相反方向歪。
        // 内眦 / 外眦高低：只抬压**内眼角**或**外眼角**本身，另一侧眼角固定。
        //
        // 旧实现把上下睑骨绕局部 Y 旋转 ±8°：骨头原点在眼球中心，旋转后内眼角上、
        // 外眼角反而向下（两根轴互为反向的「眼尾上挑 / 下垂」），根本不能单独改内眼角
        // 或外眼角；女基座睑骨原点又偏前，几乎看不到变化。只用上下睑两根骨的权重
        // 也无法同时独立表达「上睑弧度 / 下睑弧度 / 内眼角 / 外眼角」四个自由度，
        // 因此改成 `ParamKind::Procedural`：工作台在蒙皮后按实测睑裂开口边界环，
        // 分别在内/外眼角处施加局部竖直位移（见 `nh-face::canthus`），预览与导出同源。
        c.add(
            FaceShapeParam::new("canthus_inner", "内眼角高低", "眼型", 0.85, 1.15)
                .kind(ParamKind::Procedural),
        );
        c.add(
            FaceShapeParam::new("canthus_outer", "外眼角高低", "眼型", 0.85, 1.15)
                .kind(ParamKind::Procedural),
        );
        // 上下睑弧度：必须沿垂直方向（局部 X）真实平移睑骨，让上/下睑缘中段拱起或压平。
        //
        // 旧实现只把睑骨局部 X 缩放到 0.92..1.08：睑骨原点离睑缘只有几毫米，
        // 实际位移不到 0.3mm（男/女基座都几乎看不出变化，等于没实装）。这里改为
        // 直接平移上下睑骨：上睑弧度 + 抬上睑（- 压上睑），下睑弧度 + 降下睑
        // （- 提下睑），与 `eye_height` 同时开合上下睑的区别是两根轴可独立塑形。
        // `face_lid_upper/lower_*` 骨在男基座与女基座（权重迁移后）都真实带皮肤权重，
        // 因此两根滑杆在男女基座上都会实际带动上下眼睑皮肤与睫毛。
        c.add(
            FaceShapeParam::new("lid_upper_arc", "上睑弧度", "眼型", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_lid_upper_l",
                    O::translate(-0.0025, 0.0, 0.0),
                    O::translate(0.0040, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lid_upper_r",
                    O::translate(-0.0025, 0.0, 0.0),
                    O::translate(0.0040, 0.0, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("lid_lower_arc", "下睑弧度", "眼型", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_lid_lower_l",
                    O::translate(0.0025, 0.0, 0.0),
                    O::translate(-0.0040, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lid_lower_r",
                    O::translate(0.0025, 0.0, 0.0),
                    O::translate(-0.0040, 0.0, 0.0),
                )),
        );
        // 眼眶形状：在「眼裂」之外单独放大/收窄整个眼眶（眼眶骨带动眼睑皮肤、眼睑骨
        // 与眼球一起走）。与 `eye_size` 的区别是宽、高各一根轴，可独立调；女性基座
        // 的 Face / EyeSocket 皮肤已迁移 `face_eye_*` / `face_lid_*` 权重，两根轴
        // 都能真实改变眼眶轮廓，而不是只动眼球或睫毛。
        c.add(
            FaceShapeParam::new("orbit_width", "眼眶宽度", "眼型", 0.88, 1.12)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::scale(1.0, 1.0, 0.88),
                    O::scale(1.0, 1.0, 1.12),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::scale(1.0, 1.0, 0.88),
                    O::scale(1.0, 1.0, 1.12),
                )),
        );
        c.add(
            FaceShapeParam::new("orbit_height", "眼眶高度", "眼型", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_eye_l",
                    O::scale(0.90, 1.0, 1.0),
                    O::scale(1.10, 1.0, 1.0),
                ))
                .bone(BoneDriver::new(
                    "face_eye_r",
                    O::scale(0.90, 1.0, 1.0),
                    O::scale(1.10, 1.0, 1.0),
                )),
        );

        // ---------- 鼻 (6)
        c.add(
            FaceShapeParam::new("nose_width", "鼻翼宽", "鼻", 0.7, 1.3).bone(BoneDriver::new(
                "face_nose",
                O::scale(1.0, 1.0, 0.72),
                O::scale(1.0, 1.0, 1.35),
            )),
        );
        c.add(
            FaceShapeParam::new("nose_height", "鼻梁高", "鼻", 0.7, 1.3)
                .bone(BoneDriver::new(
                    "face_nose",
                    O::translate(0.0, 0.004, 0.0),
                    O::translate(0.0, -0.006, 0.0),
                ))
                .morph("shape_nose_height", 1.0),
        );
        c.add(
            FaceShapeParam::new("nose_tip_size", "鼻头大小", "鼻", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_nose",
                    O::scale(1.0, 1.0, 0.9),
                    O::scale(1.0, 1.0, 1.12),
                ))
                .morph("shape_nose_tip", 1.0),
        );
        c.add(
            FaceShapeParam::new("alar_width", "鼻翼外扩", "鼻", 0.85, 1.15)
                .kind(Morph)
                .morph("shape_alar_width", 1.0),
        );
        c.add(
            FaceShapeParam::new("nose_tip_up", "鼻尖上翘", "鼻", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_nose",
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0, 0.0698, 0.9976], // 绕局部 Z（横向轴）：鼻尖下压
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0, -0.0698, 0.9976], // 绕局部 Z（横向轴）：鼻尖上翘
                        ..O::default()
                    },
                ))
                .morph("shape_nose_tip_up", 1.0),
        );
        c.add(
            FaceShapeParam::new("nose_bridge_depth", "鼻根深", "鼻", 0.8, 1.2)
                .kind(Morph)
                .morph("shape_nose_bridge_depth", 1.0),
        );

        // ---------- 嘴 (6)
        c.add(
            FaceShapeParam::new("lip_thickness", "唇厚", "嘴", 0.7, 1.3)
                .bone(BoneDriver::new(
                    "face_lip_upper_l",
                    O::translate(-0.0025, 0.0, 0.0),
                    O::translate(0.0025, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lip_upper_r",
                    O::translate(-0.0025, 0.0, 0.0),
                    O::translate(0.0025, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lip_lower_l",
                    O::translate(0.0025, 0.0, 0.0),
                    O::translate(-0.0025, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lip_lower_r",
                    O::translate(0.0025, 0.0, 0.0),
                    O::translate(-0.0025, 0.0, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("mouth_width", "嘴宽", "嘴", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_lip_corner_l",
                    O::translate(0.0, 0.0, -0.003), // 嘴角内收
                    O::translate(0.0, 0.0, 0.003),  // 嘴角外扩
                ))
                .bone(BoneDriver::new(
                    "face_lip_corner_r",
                    O::translate(0.0, 0.0, 0.003),  // 嘴角内收
                    O::translate(0.0, 0.0, -0.003), // 嘴角外扩
                )),
        );
        c.add(
            FaceShapeParam::new("lip_upper_thick", "上唇厚", "嘴", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_lip_upper_l",
                    O::translate(-0.0015, 0.0, 0.0),
                    O::translate(0.0018, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lip_upper_r",
                    O::translate(-0.0015, 0.0, 0.0),
                    O::translate(0.0018, 0.0, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("lip_lower_thick", "下唇厚", "嘴", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_lip_lower_l",
                    O::translate(0.0030, 0.0, 0.0),
                    O::translate(-0.0040, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lip_lower_r",
                    O::translate(0.0030, 0.0, 0.0),
                    O::translate(-0.0040, 0.0, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("mouth_corner_up", "嘴角上翘", "嘴", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_lip_corner_l",
                    O::translate(-0.0018, 0.0, 0.0),
                    O::translate(0.0022, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_lip_corner_r",
                    O::translate(-0.0018, 0.0, 0.0),
                    O::translate(0.0022, 0.0, 0.0),
                ))
                .morph("shape_mouth_corner_up", 1.0),
        );
        c.add(
            FaceShapeParam::new("philtrum_length", "人中长度", "嘴", 0.85, 1.15)
                .kind(Morph)
                .morph("shape_philtrum_length", 1.0),
        );

        // ---------- 唇形细化 (4)
        //
        // 后 4 项（唇峰 / 上下唇弧 / 唇前突）是唇部页带来的细化轴：原来的
        // `lip_thickness` 只能整体加减厚度，表达不了「中间凹、两端翘」的 M 形上唇，
        // 也改不了唇瓣的拱度。它们都挂在既有的六根 `face_lip_*` 骨上，不新增骨，
        // 也不与 `mouth_width`（嘴角骨 translate）/ `lip_*_thick`（上下骨 translate）
        // 复用同一条位移方向，避免两条轴写同一件事。局部轴映射见文件头：+X = 上、
        // +Y = 后、+Z = 左。
        c.add(FaceShapeParam::new("lip_cupid_bow", "唇峰", "嘴", 0.8, 1.2).kind(Procedural));
        c.add(FaceShapeParam::new("lip_upper_arc", "上唇弧度", "嘴", 0.8, 1.2).kind(Procedural));
        c.add(FaceShapeParam::new("lip_lower_arc", "下唇弧度", "嘴", 0.8, 1.2).kind(Procedural));
        c.add(FaceShapeParam::new("lip_pout", "唇前突", "嘴", 0.8, 1.2).kind(Procedural));

        // ---------- 耳 / 其他 (4)
        c.add(
            FaceShapeParam::new("ear_position", "耳位", "耳", 0.85, 1.15)
                .bone(BoneDriver::new(
                    "face_ear_l",
                    O::translate(0.0, -0.004, 0.0),
                    O::translate(0.0, 0.004, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    O::translate(0.0, -0.004, 0.0),
                    O::translate(0.0, 0.004, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("ear_size", "耳大小", "耳", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_ear_l",
                    O::scale(0.9, 0.9, 0.9),
                    O::scale(1.12, 1.12, 1.12),
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    O::scale(0.9, 0.9, 0.9),
                    O::scale(1.12, 1.12, 1.12),
                )),
        );
        c.add(
            FaceShapeParam::new("ear_flare", "耳外翻", "耳", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_ear_l",
                    BoneOffsetSpec {
                        rotation: [0.0872, 0.0, 0.0, 0.9962], // 绕局部 X（上下轴）：耳廓贴合头侧
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [-0.0872, 0.0, 0.0, 0.9962], // 绕局部 X（上下轴）：耳廓向外张开
                        ..O::default()
                    },
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    BoneOffsetSpec {
                        rotation: [-0.0872, 0.0, 0.0, 0.9962], // 绕局部 X（上下轴）：耳廓贴合头侧
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0872, 0.0, 0.0, 0.9962], // 绕局部 X（上下轴）：耳廓向外张开
                        ..O::default()
                    },
                )),
        );
        // ---------- 耳形细化 (5)：P5。全部只驱动 face_ear_l / face_ear_r 两根耳骨，
        // 与上面的 ear_position / ear_size / ear_flare 共用同一对骨头，所以不会出现
        // 「新增一根轴、权重没挂上」的死滑杆。左右镜像靠符号相反的那一项实现（见注释）。
        c.add(
            FaceShapeParam::new("ear_point", "耳尖", "耳", 0.8, 1.2)
                // 竖向拉长 + 横向收窄 = 耳廓上端收成尖；反之圆钝。
                // 只缩放不动位，所以耳根始终贴在头侧，不会脱开。
                .bone(BoneDriver::new(
                    "face_ear_l",
                    O::scale(1.06, 0.94, 1.02),
                    O::scale(0.88, 1.14, 0.98),
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    O::scale(1.06, 0.94, 1.02),
                    O::scale(0.88, 1.14, 0.98),
                )),
        );
        c.add(
            FaceShapeParam::new("ear_length", "耳长", "耳", 0.8, 1.2)
                // 只沿局部 Y（上下）缩放：耳廓变长变短，前后厚度与贴头程度不变。
                .bone(BoneDriver::new(
                    "face_ear_l",
                    O::scale(1.0, 0.88, 1.0),
                    O::scale(1.0, 1.16, 1.0),
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    O::scale(1.0, 0.88, 1.0),
                    O::scale(1.0, 1.16, 1.0),
                )),
        );
        c.add(
            FaceShapeParam::new("ear_spread", "耳外张", "耳", 0.8, 1.2)
                // 沿局部 X 向头外侧平移：左右两根骨的局部 X 指向镜像相反，
                // 所以左耳用负值、右耳用正值才是"两边同时外扩"，写同号会变成一内一外。
                .bone(BoneDriver::new(
                    "face_ear_l",
                    O::translate(-0.0045, 0.0, 0.0),
                    O::translate(0.0045, 0.0, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    O::translate(0.0045, 0.0, 0.0),
                    O::translate(-0.0045, 0.0, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("ear_lobe", "耳垂", "耳", 0.8, 1.2)
                // 耳垂靠"下半段往下坠 + 底部略放宽"表达：整根骨沿 Y 微移，
                // 幅度只 3~4 mm，超过这个量耳轮会跟脸颊穿模。
                .bone(BoneDriver::new(
                    "face_ear_l",
                    O::translate(0.0, 0.003, 0.0),
                    O::translate(0.0, -0.004, 0.0),
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    O::translate(0.0, 0.003, 0.0),
                    O::translate(0.0, -0.004, 0.0),
                )),
        );
        c.add(
            FaceShapeParam::new("ear_helix", "耳轮卷", "耳", 0.8, 1.2)
                // 绕局部 Z（前后轴）转一点：耳廓顶端向前卷/向后展。
                // 与 ear_flare 的绕 X 旋转正交——那根管"张开角"，这根管"卷曲"。
                .bone(BoneDriver::new(
                    "face_ear_l",
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0, 0.0523, 0.9986], // +6°：向后展
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0, -0.0523, 0.9986], // -6°：向前卷
                        ..O::default()
                    },
                ))
                .bone(BoneDriver::new(
                    "face_ear_r",
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0, -0.0523, 0.9986],
                        ..O::default()
                    },
                    BoneOffsetSpec {
                        rotation: [0.0, 0.0, 0.0523, 0.9986],
                        ..O::default()
                    },
                )),
        );

        c.add(
            FaceShapeParam::new("face_fullness", "脸部肉感", "耳", 0.8, 1.2)
                .bone(BoneDriver::new(
                    "face_cheek_l",
                    O::scale(0.94, 0.94, 0.94),
                    O::scale(1.1, 1.1, 1.1),
                ))
                .bone(BoneDriver::new(
                    "face_cheek_r",
                    O::scale(0.94, 0.94, 0.94),
                    O::scale(1.1, 1.1, 1.1),
                ))
                .morph("shape_face_fullness", 1.0),
        );

        // ---------- 材质 (4)：不进几何，输出到 materials 桶
        c.add(
            FaceShapeParam::new("skin_tone", "肤色", "材质", 0.0, 1.0)
                .with_default(0.5)
                .kind(Material)
                .morph("mat_skin_tone", 1.0),
        );
        c.add(
            FaceShapeParam::new("skin_roughness", "粗糙度", "材质", 0.0, 1.0)
                .with_default(0.5)
                .kind(Material)
                .morph("mat_skin_roughness", 1.0),
        );
        c.add(
            FaceShapeParam::new("brow_density", "眉毛浓密度", "材质", 0.0, 1.0)
                .with_default(0.5)
                .kind(Material)
                .morph("mat_brow_density", 1.0),
        );
        c.add(
            FaceShapeParam::new("lip_color", "唇色", "材质", 0.0, 1.0)
                .with_default(0.5)
                .kind(Material)
                .morph("mat_lip_color", 1.0),
        );

        // ---------- 指甲 (5)：同样是材质轴，不进几何（P6）
        // 指甲能动的是表面而不是形状：形状由手部网格决定，因此这五项全部 kind=Material，
        // 只出材质标量，不挂骨、不烘形态键。默认值取 nail_style::param_defs()
        // 这一处单一事实来源，界面 / 契约 / 默认资产不会各写一套默认值。
        for (id, label, default) in crate::nail_style::param_defs() {
            c.add(
                FaceShapeParam::new(id, label, "指甲", 0.0, 1.0)
                    .with_default(default)
                    .kind(Material)
                    .morph(&format!("mat_{id}"), 1.0),
            );
        }

        c
    }

    /// 校验参数表：驱动骨是否存在、形态键参数是否真的挂了 morph、参数值域是否合法。
    /// 返回空 Vec 表示通过。`bone_exists` 由调用方传入（骨架侧的事实来源）。
    pub fn validate(&self, bone_exists: impl Fn(&str) -> bool) -> Vec<String> {
        let mut problems = Vec::new();
        for p in &self.params {
            if !matches!(p.min.partial_cmp(&p.max), Some(std::cmp::Ordering::Less)) {
                problems.push(format!("{}: min({}) 必须小于 max({})", p.id, p.min, p.max));
            }
            if p.default < p.min || p.default > p.max {
                problems.push(format!("{}: default({}) 越界", p.id, p.default));
            }
            for d in &p.bones {
                if !bone_exists(&d.bone) {
                    problems.push(format!("{}: 驱动骨 {} 不存在", p.id, d.bone));
                }
            }
            if p.kind == ParamKind::Morph && p.morphs.is_empty() {
                problems.push(format!("{}: kind=Morph 但没有 morph 驱动", p.id));
            }
            if p.kind == ParamKind::Material && p.morphs.is_empty() {
                problems.push(format!("{}: kind=Material 但没有材质标量", p.id));
            }
            for m in &p.morphs {
                if !(0.0..=1.0).contains(&m.at_max) {
                    problems.push(format!(
                        "{}: morph {} at_max={} 超出 0..1",
                        p.id, m.morph, m.at_max
                    ));
                }
            }
        }
        problems
    }

    /// 本表所有参数会写到的 morph 名（去重、保持首次出现顺序）。
    ///
    /// 与 [`Self::required_shape_keys`] 的区别：后者是交给美术的「必建资产清单」，
    /// 本函数是「命名空间占用表」，供跨域互斥检查（face / body / ARKit 三套通道不许撞名）。
    pub fn morph_names(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for p in &self.params {
            for m in &p.morphs {
                if !out.contains(&m.morph.as_str()) {
                    out.push(&m.morph);
                }
            }
        }
        out
    }

    /// 需要美术建的形态键清单（去重排序）。全部 `ParamKind::Morph` 参数 + 骨骼参数的补充 morph。
    pub fn required_shape_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .params
            .iter()
            .filter(|p| p.kind == ParamKind::Morph)
            .flat_map(|p| p.morphs.iter().map(|m| m.morph.clone()))
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    /// 骨骼参数附带的 morph（有则更精细，无则骨骼近似），供美术排优先级。
    pub fn optional_shape_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .params
            .iter()
            .filter(|p| p.kind == ParamKind::Bone)
            .flat_map(|p| p.morphs.iter().map(|m| m.morph.clone()))
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    /// 参数分组统计：(组名, 参数个数)，按组名排序。
    pub fn group_counts(&self) -> Vec<(String, usize)> {
        let mut names: Vec<String> = self.params.iter().map(|p| p.group.clone()).collect();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .map(|g| {
                let n = self.params.iter().filter(|p| p.group == g).count();
                (g, n)
            })
            .collect()
    }

    pub fn add(&mut self, param: FaceShapeParam) {
        if let Some(slot) = self.params.iter_mut().find(|p| p.id == param.id) {
            *slot = param;
        } else {
            self.params.push(param);
        }
    }

    pub fn params(&self) -> &[FaceShapeParam] {
        &self.params
    }

    pub fn get(&self, id: &str) -> Option<&FaceShapeParam> {
        self.params.iter().find(|p| p.id == id)
    }

    pub fn group(&self, group: &str) -> Vec<&FaceShapeParam> {
        self.params.iter().filter(|p| p.group == group).collect()
    }

    pub fn groups(&self) -> Vec<&str> {
        let mut g: Vec<&str> = self.params.iter().map(|p| p.group.as_str()).collect();
        g.sort_unstable();
        g.dedup();
        g
    }

    /// 默认值配方（新建角色时用）——性别中立，所有参数取表中值。
    pub fn default_recipe(&self) -> FaceShapeRecipe {
        let mut r = FaceShapeRecipe::new();
        for p in &self.params {
            r.set(&p.id, p.default);
        }
        r
    }

    /// 按性别派生的默认配方。
    ///
    /// 男女共用同一张参数表、同一套形态键与 UV（需求第七节），差别只体现在**默认值**：
    /// 男性默认更宽的下颌与颧骨、更平的眉骨与眼裂，女性默认更窄的下颌、更大的眼裂与更厚的唇。
    /// 派生系数只作用于形体参数，材质类（肤色 / 粗糙度 / 唇色 / 眉密度）保持中立，
    /// 避免"默认脸"顺带改掉美术定好的材质基调。
    ///
    /// 系数是**相对中值的乘性偏置**，结果按参数区间收敛，因此任何区间调整都不会越界；
    /// `Unisex` 返回与 [`Self::default_recipe`] 完全相同的配方。
    pub fn default_recipe_for(&self, sex: FaceSex) -> FaceShapeRecipe {
        let mut r = self.default_recipe();
        if sex == FaceSex::Unisex {
            return r;
        }
        for p in &self.params {
            if let Some(b) = sex.bias(&p.id) {
                r.set(&p.id, p.clamp(p.default * b));
            }
        }
        r
    }

    /// 求值：参数 → 骨骼偏移（同骨累计） + morph 权重（同 morph 累计）。
    ///
    /// 幅度倍率取配方自带的 `amplitude`；只想临时换倍率不改配方时用
    /// [`Self::evaluate_with_amplitude`]。
    pub fn evaluate(&self, recipe: &FaceShapeRecipe) -> FaceShapeOutput {
        self.evaluate_inner(recipe, recipe.amplitude)
    }

    /// 求值，并显式指定全局幅度倍率（不改配方里的值）。
    pub fn evaluate_with_amplitude(
        &self,
        recipe: &FaceShapeRecipe,
        amplitude: f32,
    ) -> FaceShapeOutput {
        self.evaluate_inner(recipe, amplitude)
    }

    fn evaluate_inner(&self, recipe: &FaceShapeRecipe, amplitude: f32) -> FaceShapeOutput {
        let amp = sanitize_amplitude(amplitude);
        let mut bone_acc: BTreeMap<String, Transform> = BTreeMap::new();
        let mut morph_acc: BTreeMap<String, f32> = BTreeMap::new();
        let mut mat_acc: BTreeMap<String, f32> = BTreeMap::new();

        for p in &self.params {
            let raw = recipe.get(&p.id).unwrap_or(p.default);
            let v = p.clamp(raw);
            let f = p.blend_factor(v);
            if f.abs() < 1e-6 {
                continue;
            }
            for d in &p.bones {
                // f ∈ [-1, 1]：正值走向 at_max，负值走向 at_min，0 为单位变换。
                let delta = if f >= 0.0 {
                    d.at_max.lerp_to_identity(f)
                } else {
                    d.at_min.lerp_to_identity(-f)
                };
                // 全局幅度倍率：平移按倍数、缩放按「偏离 1」的倍数、旋转按角度倍数。
                // 逐驱动放大而非对合成结果放大，保证同骨多参数的贡献仍然线性可加。
                let delta = amplify(&delta, amp);
                let entry = bone_acc
                    .entry(d.bone.clone())
                    .or_insert(Transform::IDENTITY);
                *entry = entry.composed(&delta);
            }
            for m in &p.morphs {
                if p.kind == ParamKind::Material {
                    // 材质参数的值域就是标量值域（0..1），直接取 clamp 后的原值，
                    // 不能像几何参数那样做「以中值为 0」的双侧归一化，否则 0.7 会被写成 0.4。
                    *mat_acc.entry(m.morph.clone()).or_insert(0.0) += m.at_max * v;
                } else if f > 0.0 {
                    *morph_acc.entry(m.morph.clone()).or_insert(0.0) += m.at_max * f;
                }
            }
        }

        FaceShapeOutput {
            bones: bone_acc.into_iter().collect(),
            morphs: morph_acc
                .into_iter()
                .map(|(k, v)| (k, v.clamp(0.0, 1.0)))
                .collect(),
            materials: mat_acc
                .into_iter()
                .map(|(k, v)| (k, v.clamp(0.0, 1.0)))
                .collect(),
            amplitude: amp,
        }
    }
}

/// 把单位变换→`delta` 这段位移按 `amp` 倍缩放。
///
/// `Transform::lerp` 会把 `t` 夹到 0..1，只能内插不能外推，所以这里按分量手算：
/// 平移直接乘；缩放把「相对 1 的偏差」乘；旋转把轴角的角度乘（`amp=0` 得到单位旋转）。
fn amplify(delta: &Transform, amp: f32) -> Transform {
    if (amp - 1.0).abs() < 1e-6 || !delta.is_finite() {
        return *delta;
    }
    let (axis, angle) = delta.rotation.to_axis_angle();
    Transform {
        translation: delta.translation * amp,
        rotation: Quat::from_axis_angle(axis, angle * amp),
        scale: Vec3::ONE + (delta.scale - Vec3::ONE) * amp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_recipe_produces_no_offsets() {
        let c = FaceShapeCatalog::default_human();
        let out = c.evaluate(&c.default_recipe());
        for (bone, t) in &out.bones {
            assert!(
                (t.translation.length() < 1e-6) && (t.scale - Vec3::ONE).length() < 1e-6,
                "bone {bone} should be untouched at default"
            );
        }
        for (m, v) in &out.morphs {
            assert!(*v < 1e-6, "morph {m} should be zero at default");
        }
    }

    #[test]
    fn widening_nose_scales_nose_bone() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("nose_width", 1.3);
        let out = c.evaluate(&r);
        let nose = out
            .bones
            .iter()
            .find(|(n, _)| n == "face_nose")
            .map(|(_, t)| *t)
            .unwrap();
        assert!(
            nose.scale.z > 1.2,
            "鼻翼宽走局部 Z（真横向），实得 {nose:?}"
        );
    }

    #[test]
    fn values_are_clamped_to_range() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("nose_width", 99.0);
        let out = c.evaluate(&r);
        let nose = out
            .bones
            .iter()
            .find(|(n, _)| n == "face_nose")
            .map(|(_, t)| *t)
            .unwrap();
        assert!((nose.scale.z - 1.35).abs() < 1e-5, "实得 {nose:?}");
    }

    #[test]
    fn brow_ridge_params_drive_brow_bones_on_expected_axes() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("brow_ridge_height", 1.2);
        r.set("brow_ridge_protrude", 1.2);
        r.set("brow_ridge_width", 1.15);
        r.set("brow_ridge_arch", 1.2);
        let out = c.evaluate(&r);
        let left = out
            .bones
            .iter()
            .find(|(n, _)| n == "face_brow_l")
            .map(|(_, t)| *t)
            .expect("眉弓应驱动 face_brow_l");
        let right = out
            .bones
            .iter()
            .find(|(n, _)| n == "face_brow_r")
            .map(|(_, t)| *t)
            .expect("眉弓应驱动 face_brow_r");
        // 高度：局部 +X = 网格上，两侧都抬高。
        assert!(left.translation.x > 0.0029 && right.translation.x > 0.0029);
        // 前突：局部 -Y = 网格前，两侧都往前。
        assert!(left.translation.y < -0.0034 && right.translation.y < -0.0034);
        // 宽度：左骨局部 +Z 向外、右骨局部 -Z 向外。
        assert!(left.translation.z > 0.0019 && right.translation.z < -0.0019);
        // 弧度：绕局部 Y 左右反号，保证两侧外端同时上挑。
        assert!(left.rotation.y > 0.0 && right.rotation.y < 0.0);
    }

    #[test]
    fn recipe_round_trips_through_json() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("jaw_width", 1.1);
        let s = r.to_json();
        let back = FaceShapeRecipe::from_json(&s).unwrap();
        assert!((back.get("jaw_width").unwrap() - 1.1).abs() < 1e-6);
    }

    #[test]
    fn catalog_has_63_params_in_9_groups() {
        let c = FaceShapeCatalog::default_human();
        assert_eq!(
            c.params().len(),
            63,
            "捏脸参数应为 63 项（眉骨 4 项 + 眼型眼眶 2 项 + 指甲 5 项）"
        );
        let counts = c.group_counts();
        let got: Vec<(&str, usize)> = counts.iter().map(|(g, n)| (g.as_str(), *n)).collect();
        assert_eq!(
            got,
            vec![
                ("嘴", 10),
                ("指甲", 5),
                ("材质", 4),
                ("眉骨", 4),
                ("眼", 10),
                ("眼型", 6),
                ("耳", 9),
                ("轮廓", 9),
                ("鼻", 6)
            ],
            "分组数量应与路线图 P2 参数规划 + M3 补口（额宽/额倾/下颌线角度/眼睛高低/瞳孔）\n+ 眉骨（眉弓高度/前突/宽度/弧度，共 4 项，自成一「眉骨」组；专属驱动 face_brow_l/r）\n+ 眼型细化（内外眦高低/上下睑弧度/眼眶宽高，共 6 项；眼裂高宽与眼角上挑沿用「眼」组既有轴，\n不另造与高宽重复的 `eye_roundness`）
+ 唇形细化（唇峰/上唇弧度/下唇弧度/唇前突，共 4 项；唇厚与嘴宽沿用「嘴」组既有轴，
不另造与厚薄重复的唇比率、与嘴宽重复的唇宽）
+ 耳形细化（耳尖/耳长/耳廓外张/耳垂/耳轮，共 5 项；耳尺度与外张沿用「耳」组既有轴，
不另造与耳长重复的「耳尺寸」）
+ 指甲（底色/花纹/花纹颜色/花纹尺度/光泽，共 5 项，自成一「指甲」组；全部 Material，
不挂骨不烘形态键）一致：{got:?}"
        );
    }

    #[test]
    fn catalog_validation_passes_against_face_rig_bones() {
        let c = FaceShapeCatalog::default_human();
        // 23 根面骨 + head（E2-a 起 face_width/face_length 的主驱动挂在 head 上：
        // 面骨不参与自动权重，面部顶点实际绑在 head）
        let bones = [
            "head",
            "face_root",
            "face_jaw",
            "face_brow_l",
            "face_brow_r",
            "face_eye_l",
            "face_eye_r",
            "face_lid_upper_l",
            "face_lid_upper_r",
            "face_lid_lower_l",
            "face_lid_lower_r",
            "face_cheek_l",
            "face_cheek_r",
            "face_nose",
            "face_lip_upper_l",
            "face_lip_upper_r",
            "face_lip_lower_l",
            "face_lip_lower_r",
            "face_lip_corner_l",
            "face_lip_corner_r",
            "face_tongue_01",
            "face_ear_l",
            "face_ear_r",
        ];
        let problems = c.validate(|b| bones.contains(&b));
        assert!(problems.is_empty(), "参数表校验失败: {problems:?}");
    }

    #[test]
    fn validation_catches_missing_bone() {
        let mut c = FaceShapeCatalog::new();
        c.add(
            FaceShapeParam::new("x", "X", "测试", 0.0, 1.0).bone(BoneDriver::new(
                "no_such_bone",
                BoneOffsetSpec::default(),
                BoneOffsetSpec::scale(1.1, 1.1, 1.1),
            )),
        );
        let problems = c.validate(|_| false);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("no_such_bone"));
    }

    #[test]
    fn material_params_go_to_materials_bucket() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("skin_tone", 1.0);
        r.set("lip_color", 1.0);
        let out = c.evaluate(&r);
        assert!(out.morph("mat_skin_tone") < 1e-6, "材质不应混进 morph 桶");
        let tone = out
            .materials
            .iter()
            .find(|(n, _)| n == "mat_skin_tone")
            .map(|(_, v)| *v)
            .unwrap();
        assert!(
            (tone - 1.0).abs() < 1e-5,
            "skin_tone 拉满应得 1.0，实得 {tone}"
        );
        // 材质参数不应产生任何骨骼偏移
        assert!(
            out.bones.iter().all(|(_, t)| t.translation.length() < 1e-6),
            "材质参数不应该动骨骼"
        );
    }

    #[test]
    fn morph_only_params_emit_no_bone_offset() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        for id in [
            "double_eyelid",
            "eye_bag",
            "philtrum_length",
            "nose_bridge_depth",
        ] {
            r.set(id, 1.0);
        }
        let out = c.evaluate(&r);
        assert!(
            out.bones.is_empty(),
            "纯 morph 参数不应产生骨骼偏移: {:?}",
            out.bones.len()
        );
        assert!(out.morph("shape_double_eyelid") > 0.99);
        assert!(out.morph("shape_eye_bag") > 0.99);
    }

    #[test]
    fn required_shape_keys_cover_morph_params_only() {
        let c = FaceShapeCatalog::default_human();
        let req = c.required_shape_keys();
        assert_eq!(
            req.len(),
            5,
            "纯 morph 参数共 5 项（pupil_size 已改走材质域，不占形态键）: {req:?}"
        );
        assert!(req.iter().all(|k| k.starts_with("shape_")));
        let opt = c.optional_shape_keys();
        assert!(opt.len() >= 8, "骨骼参数附带的可选 morph: {opt:?}");
        // 两桶不能重叠
        assert!(req.iter().all(|k| !opt.contains(k)));
    }

    #[test]
    fn material_values_are_passed_through_not_centered() {
        // 材质标量的值域就是 0..1，不能被「以中值 0.5 为 0」的几何归一化吞掉一半
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("skin_tone", 0.7);
        let out = c.evaluate(&r);
        let v = out
            .materials
            .iter()
            .find(|(n, _)| n == "mat_skin_tone")
            .map(|(_, v)| *v)
            .unwrap();
        assert!((v - 0.7).abs() < 1e-6, "skin_tone=0.7 应原样输出，实得 {v}");
    }

    #[test]
    fn shape_key_names_never_collide_with_arkit_channels() {
        // ARKit 52 通道是驼峰式（jawOpen/eyeBlinkLeft），捏脸 shape key 一律 shape_ 前缀，
        // 两套命名空间必须硬隔离，否则面捕会把捏脸形变当成表情重置。
        let c = FaceShapeCatalog::default_human();
        for k in c
            .required_shape_keys()
            .into_iter()
            .chain(c.optional_shape_keys())
        {
            assert!(k.starts_with("shape_"), "{k} 必须带 shape_ 前缀");
            assert!(
                !k.contains("Open") && !k.contains("Blink"),
                "{k} 疑似占用 ARKit 通道名"
            );
        }
    }

    #[test]
    fn amplitude_scales_bone_translation_linearly() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        r.set("eye_spacing", 1.2);

        let one = c.evaluate(&r);
        let d1 = one
            .bones
            .iter()
            .find(|(n, _)| n == "face_eye_l")
            .map(|(_, t)| t.translation)
            .unwrap();
        // 标定常量 = `eye_spacing` 驱动器给的 ±0.003 局部 Z（见上方幅度注释：
        // 面骨带缩放，网格侧每侧约 ±5.4 mm）。改幅度常量时这里要同步。
        assert!(
            (d1.z.abs() - 0.003).abs() < 1e-6,
            "1 倍应等于标定常量（眼距走局部 Z 横向），实得 {d1:?}"
        );

        r.set_amplitude(2.0);
        let two = c.evaluate(&r);
        let d2 = two
            .bones
            .iter()
            .find(|(n, _)| n == "face_eye_l")
            .map(|(_, t)| t.translation)
            .unwrap();
        assert!((d2.z.abs() - 0.006).abs() < 1e-6, "2 倍应翻倍，实得 {d2:?}");
        assert_eq!(d2.z.signum(), d1.z.signum(), "放大不应改变方向");
        assert_eq!(two.amplitude, 2.0);
    }

    #[test]
    fn amplitude_zero_flattens_everything_to_identity() {
        let c = FaceShapeCatalog::default_human();
        let mut r = c.default_recipe();
        for p in c.params() {
            r.set(&p.id, p.max);
        }
        r.set_amplitude(0.0);
        let out = c.evaluate(&r);
        for (bone, t) in &out.bones {
            assert!(t.translation.length() < 1e-6, "{bone} 平移未归零");
            assert!((t.scale - Vec3::ONE).length() < 1e-6, "{bone} 缩放未归零");
            assert!(
                t.rotation.angle_between(Quat::IDENTITY) < 1e-6,
                "{bone} 旋转未归零"
            );
        }
    }

    #[test]
    fn amplitude_is_sanitized_and_defaults_in_old_json() {
        assert_eq!(sanitize_amplitude(f32::NAN), DEFAULT_AMPLITUDE);
        assert_eq!(sanitize_amplitude(f32::INFINITY), DEFAULT_AMPLITUDE);
        assert_eq!(sanitize_amplitude(9.0), AMPLITUDE_MAX);
        assert_eq!(sanitize_amplitude(-1.0), AMPLITUDE_MIN);

        // 旧版 nh-recipe/1 没有 amplitude 字段，必须按 1.0 读
        let old = FaceShapeRecipe::from_json(r#"{"values":{"nose_width":1.2}}"#).unwrap();
        assert_eq!(old.amplitude, 1.0);
        assert_eq!(old.get("nose_width"), Some(1.2));

        // 存档往返不丢倍率
        let mut r = FaceShapeRecipe::new();
        r.set("nose_width", 1.2);
        r.set_amplitude(2.5);
        let back = FaceShapeRecipe::from_json(&r.to_json()).unwrap();
        assert_eq!(back.amplitude, 2.5);
    }
}
