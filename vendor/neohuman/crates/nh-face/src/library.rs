//! 形态键库（`nh-face-library/1`）：M0 骨架 + 前 12 条示范键。
//!
//! 设计背景见 `docs/p4-headshot-morph-1000-plan.md` 与 `docs/p4-face-morph-catalog.md`。
//!
//! 这一层只做三件事：
//! 1. **元数据**：每条键的分类（GLOBAL / PERIPHERY / FEATURES / PARTS）、子类、LOD 级别、
//!    方向轴（正面 / 侧影 / 混合 / 旋转 / 缩放）、侧别（中 / 双 / L / R）、落点部件；
//! 2. **形变场声明**：`FieldSpec` 用「锚点 + 右/上/前偏移 + 半径 + 方向 + 幅度」描述一条键
//!    的 lobe 场，和 `shape_field::shape_lobes` 里手写的那 20 条用的是同一套原语；
//! 3. **契约输出**：`library_json()`（`nh face-library --json`）。
//!
//! 为什么先只放 12 条：M0 的验收是「契约 + 烘得出 + 与既有 20 键不冲突」，
//! 元数据表先立住，M1 按目录分批把 300 条补齐（`field` 为 `None` 的条目只出现在 JSON 里，
//! 不会参与烘焙）。
//!
//! 命名与目录口径（与目录文档逐字一致）：
//! `shape_<global|peri|feat|part>_<part>_<motion>[_l|_r]`。

use nh_mesh::MorphTarget;
use nh_skeleton::Skeleton;

use crate::shape_field::{
    shape_key_morph, FaceFrame, Lobe, LobeDir, ShapeFieldOptions, SurfaceProbe,
};
use crate::{FaceRig, FaceWeights};

/// 库契约版本。
pub const LIBRARY_SCHEMA: &str = "nh-face-library/1";

/// 一条键的一级分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphGroup {
    /// 整体量：头/脸的长宽深、角度、缩放。
    Global,
    /// 侧影与轮廓：颅、额、颞、颊、颌、颏、耳、颈。
    Periphery,
    /// 五官：眉、眼、鼻、口、睑、眶下。
    Features,
    /// 独立部件：牙、眼球、舌。
    Part,
}

impl MorphGroup {
    pub const ALL: [MorphGroup; 4] = [
        MorphGroup::Global,
        MorphGroup::Periphery,
        MorphGroup::Features,
        MorphGroup::Part,
    ];

    pub fn key(self) -> &'static str {
        match self {
            MorphGroup::Global => "global",
            MorphGroup::Periphery => "peri",
            MorphGroup::Features => "feat",
            MorphGroup::Part => "part",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MorphGroup::Global => "整体",
            MorphGroup::Periphery => "轮廓",
            MorphGroup::Features => "五官",
            MorphGroup::Part => "部件",
        }
    }

    /// 从 `--group` 的写法解析（id / 中文都认）。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "global" | "整体" | "0" => Some(MorphGroup::Global),
            "peri" | "periphery" | "轮廓" | "1" => Some(MorphGroup::Periphery),
            "feat" | "features" | "五官" | "2" => Some(MorphGroup::Features),
            "part" | "parts" | "部件" | "3" => Some(MorphGroup::Part),
            _ => None,
        }
    }
}

/// 方向轴：决定这条键只改正面、只改侧影，还是角度/缩放。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphAxis {
    /// 平面位移：正面可见，几乎不改深度。
    Front,
    /// 深度/侧影位移：几乎不改正面宽度。
    Side,
    /// 双轴混合（比例类）。
    Mixed,
    /// 角度/旋转场。
    Rotate,
    /// 以锚点为中心的缩放。
    Scale,
}

impl MorphAxis {
    pub const ALL: [MorphAxis; 5] = [
        MorphAxis::Front,
        MorphAxis::Side,
        MorphAxis::Mixed,
        MorphAxis::Rotate,
        MorphAxis::Scale,
    ];

    pub fn key(self) -> &'static str {
        match self {
            MorphAxis::Front => "front",
            MorphAxis::Side => "side",
            MorphAxis::Mixed => "mixed",
            MorphAxis::Rotate => "rotate",
            MorphAxis::Scale => "scale",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MorphAxis::Front => "正面",
            MorphAxis::Side => "侧影",
            MorphAxis::Mixed => "混合",
            MorphAxis::Rotate => "旋转",
            MorphAxis::Scale => "缩放",
        }
    }
}

/// 侧别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphSide {
    /// 中线单参数。
    Center,
    /// 双侧对称的单参数（一次改两边）。
    Bilateral,
    /// 仅左侧。
    Left,
    /// 仅右侧。
    Right,
}

impl MorphSide {
    pub fn key(self) -> &'static str {
        match self {
            MorphSide::Center => "center",
            MorphSide::Bilateral => "bilateral",
            MorphSide::Left => "left",
            MorphSide::Right => "right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MorphSide::Center => "中",
            MorphSide::Bilateral => "双",
            MorphSide::Left => "左",
            MorphSide::Right => "右",
        }
    }
}

/// 落点部件：决定键注入到哪个 mesh（与体型/换装共用同一套顶点域注入）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartTarget {
    /// 身体/脸（默认，body mesh）。
    Body,
    /// 牙齿（teeth mesh）。
    Teeth,
    /// 眼球（eyeball mesh）。
    Eyeball,
    /// 舌（tongue mesh）。
    Tongue,
}

impl PartTarget {
    pub fn key(self) -> &'static str {
        match self {
            PartTarget::Body => "body",
            PartTarget::Teeth => "teeth",
            PartTarget::Eyeball => "eyeball",
            PartTarget::Tongue => "tongue",
        }
    }
}

/// 一个形变 lobe 的声明：锚点 + 局部偏移 + 半径 + 方向 + 幅度。
///
/// 偏移/半径/幅度都以「米」声明，由 `FaceFrame::scale` 缩放到当前资产；
/// 方向用资产局部轴（x=右 / y=上 / z=前）。
#[derive(Clone, Copy, Debug)]
pub struct LobeSpec {
    /// 面骨锚点名（`face_eye_l` 等），或 `"face_root"`（取 `FaceFrame::origin`）。
    pub anchor: &'static str,
    pub lateral: f32,
    pub vertical: f32,
    pub forward: f32,
    pub radius: f32,
    /// 资产局部方向（x=右 / y=上 / z=前）。
    pub dir: [f32; 3],
    /// 中心处峰值位移（米，正 = 沿 `dir`）。
    pub amount: f32,
    /// `true` = 投影到皮肤表面（只改深度）；`false` = 吸附到最近皮肤点。
    pub project: bool,
}

impl LobeSpec {
    /// 常规 lobe（吸附到皮肤）：沿 `dir` 推 `amount` 米。
    pub const fn new(
        anchor: &'static str,
        lateral: f32,
        vertical: f32,
        forward: f32,
        radius: f32,
        dir: [f32; 3],
        amount: f32,
    ) -> Self {
        Self {
            anchor,
            lateral,
            vertical,
            forward,
            radius,
            dir,
            amount,
            project: false,
        }
    }

    /// 投影 lobe：只修深度（额部/下颌角这类贴近别的骨性隆起的位置用）。
    pub const fn projected(
        anchor: &'static str,
        lateral: f32,
        vertical: f32,
        forward: f32,
        radius: f32,
        dir: [f32; 3],
        amount: f32,
    ) -> Self {
        Self {
            anchor,
            lateral,
            vertical,
            forward,
            radius,
            dir,
            amount,
            project: true,
        }
    }
}

/// 一条键的程序化形变场（M0 起支持；`None` = 元数据已登记、场还没烘）。
#[derive(Clone, Copy, Debug)]
pub struct FieldSpec {
    pub lobes: &'static [LobeSpec],
}

/// 一条形态键的完整定义。
#[derive(Clone, Copy, Debug)]
pub struct MorphDef {
    pub id: &'static str,
    pub label: &'static str,
    pub group: MorphGroup,
    /// 子类中文名（Head / Skull / Brow / Eye / Nose / Teeth …）。
    pub subgroup: &'static str,
    /// LOD 级别 0..5（0 整体 → 5 最细）。
    pub level: u8,
    pub axis: MorphAxis,
    pub side: MorphSide,
    pub target: PartTarget,
    /// 满量程峰值（mm；旋转类记角度但当量纲用 mm 弧长）。
    pub peak_mm: f32,
    /// 搜索别名（"鼻翼"/"alar"/"nostril" 等）。
    pub tags: &'static [&'static str],
    /// 程序化场；`None` = 只登记元数据。
    pub field: Option<FieldSpec>,
}

impl MorphDef {
    pub fn has_field(&self) -> bool {
        self.field.is_some()
    }
}

// ---------------------------------------------------------------- 12 条示范键

use MorphAxis::{Front, Mixed, Rotate, Scale, Side};
use MorphGroup::{Features, Global, Part, Periphery};
use MorphSide::{Bilateral, Center};
use PartTarget::Body;

const HEAD_HEIGHT_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_root",
    0.0,
    0.075,
    0.0,
    0.055,
    [0.0, 1.0, 0.0],
    0.004,
)];
const HEAD_WIDTH_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_root",
        0.055,
        0.030,
        0.0,
        0.050,
        [1.0, 0.0, 0.0],
        0.003,
    ),
    LobeSpec::new(
        "face_root",
        -0.055,
        0.030,
        0.0,
        0.050,
        [-1.0, 0.0, 0.0],
        0.003,
    ),
];
const HEAD_DEPTH_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_root",
    0.0,
    0.030,
    -0.075,
    0.055,
    [0.0, 0.0, -1.0],
    0.003,
)];
const FACE_WIDTH_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_cheek_l",
        0.015,
        0.0,
        0.0,
        0.030,
        [1.0, 0.0, 0.0],
        0.0025,
    ),
    LobeSpec::new(
        "face_cheek_r",
        -0.015,
        0.0,
        0.0,
        0.030,
        [-1.0, 0.0, 0.0],
        0.0025,
    ),
];
const FACE_LENGTH_LOBES: &[LobeSpec] = &[LobeSpec::projected(
    "face_jaw",
    0.0,
    -0.030,
    0.005,
    0.030,
    [0.0, -1.0, 0.0],
    0.003,
)];
const MIDFACE_HEIGHT_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_nose",
    0.0,
    0.018,
    0.004,
    0.030,
    [0.0, 1.0, 0.0],
    0.0025,
)];
const FOREHEAD_WIDTH_LOBES: &[LobeSpec] = &[
    LobeSpec::projected(
        "face_root",
        0.050,
        0.050,
        0.0,
        0.040,
        [1.0, 0.0, 0.0],
        0.003,
    ),
    LobeSpec::projected(
        "face_root",
        -0.050,
        0.050,
        0.0,
        0.040,
        [-1.0, 0.0, 0.0],
        0.003,
    ),
];
const CHEEK_BONE_HIGH_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_cheek_l",
        0.0,
        0.012,
        0.004,
        0.022,
        [0.0, 1.0, 0.0],
        0.0025,
    ),
    LobeSpec::new(
        "face_cheek_r",
        0.0,
        0.012,
        0.004,
        0.022,
        [0.0, 1.0, 0.0],
        0.0025,
    ),
];
const CHIN_WIDTH_LOBES: &[LobeSpec] = &[
    LobeSpec::projected(
        "face_jaw",
        0.018,
        -0.035,
        0.006,
        0.026,
        [1.0, 0.0, 0.0],
        0.002,
    ),
    LobeSpec::projected(
        "face_jaw",
        -0.018,
        -0.035,
        0.006,
        0.026,
        [-1.0, 0.0, 0.0],
        0.002,
    ),
];
const ALAR_WIDTH_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_nose",
        0.012,
        -0.010,
        0.006,
        0.016,
        [1.0, 0.0, 0.0],
        0.003,
    ),
    LobeSpec::new(
        "face_nose",
        -0.012,
        -0.010,
        0.006,
        0.016,
        [-1.0, 0.0, 0.0],
        0.003,
    ),
];
const UPPER_LIP_THICK_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_lip_upper_l",
        0.0,
        0.002,
        0.004,
        0.012,
        [0.0, 0.0, 1.0],
        0.002,
    ),
    LobeSpec::new(
        "face_lip_upper_r",
        0.0,
        0.002,
        0.004,
        0.012,
        [0.0, 0.0, 1.0],
        0.002,
    ),
];
const MOUTH_WIDTH_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_lip_corner_l",
        0.008,
        0.0,
        0.0,
        0.014,
        [1.0, 0.0, 0.0],
        0.0025,
    ),
    LobeSpec::new(
        "face_lip_corner_r",
        -0.008,
        0.0,
        0.0,
        0.014,
        [-1.0, 0.0, 0.0],
        0.0025,
    ),
];
const EAR_SIZE_L_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_ear_l",
        0.0,
        0.004,
        0.0,
        0.030,
        [1.0, 0.0, 0.0],
        0.0025,
    ),
    LobeSpec::new(
        "face_ear_l",
        0.0,
        -0.004,
        0.0,
        0.030,
        [1.0, 0.0, 0.0],
        0.0025,
    ),
];
const EAR_ANGLE_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_ear_l",
    0.0,
    0.0,
    0.0,
    0.028,
    [0.95, 0.0, 0.31],
    0.003,
)];
const BROW_HEIGHT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_brow_l",
    0.0,
    0.0,
    0.002,
    0.014,
    [0.0, 1.0, 0.0],
    0.002,
)];
const EYE_SIZE_L_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_eye_l",
        0.0,
        0.010,
        0.001,
        0.012,
        [0.0, 1.0, 0.0],
        0.0032,
    ),
    LobeSpec::new(
        "face_eye_l",
        0.0,
        -0.009,
        0.001,
        0.011,
        [0.0, -1.0, 0.0],
        0.0025,
    ),
];
const EYE_TILT_L_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_eye_l",
        -0.013,
        0.0,
        0.001,
        0.012,
        [-0.2, 1.0, 0.0],
        0.0024,
    ),
    LobeSpec::new(
        "face_eye_l",
        0.012,
        0.0,
        0.001,
        0.010,
        [0.0, -1.0, 0.0],
        0.0010,
    ),
];
const MOUTH_CORNER_LIFT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_corner_l",
    0.0,
    0.0,
    0.002,
    0.014,
    [0.0, 1.0, 0.0],
    0.002,
)];
const EYE_WIDTH_L_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_eye_l",
        -0.012,
        0.0,
        0.0,
        0.012,
        [-1.0, 0.0, 0.0],
        0.002,
    ),
    LobeSpec::new("face_eye_l", 0.012, 0.0, 0.0, 0.012, [1.0, 0.0, 0.0], 0.002),
];
const EYE_HEIGHT_L_LOBES: &[LobeSpec] = &[
    LobeSpec::new(
        "face_eye_l",
        0.0,
        0.010,
        0.001,
        0.012,
        [0.0, 1.0, 0.0],
        0.0032,
    ),
    LobeSpec::new(
        "face_eye_l",
        0.0,
        -0.009,
        0.001,
        0.011,
        [0.0, -1.0, 0.0],
        0.0025,
    ),
];
const EYE_DEPTH_L_LOBES: &[LobeSpec] = &[LobeSpec::projected(
    "face_eye_l",
    0.0,
    0.0,
    0.002,
    0.020,
    [0.0, 0.0, -1.0],
    0.0025,
)];
const EYE_EPICANTHUS_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_eye_l",
    0.013,
    -0.001,
    0.003,
    0.010,
    [0.2, 0.0, 1.0],
    0.002,
)];
const NOSE_ALAR_FLARE_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_nose",
    0.013,
    -0.010,
    0.004,
    0.014,
    [0.3, 0.0, 1.0],
    0.0025,
)];
const MOUTH_CORNER_DEPTH_L_LOBES: &[LobeSpec] = &[LobeSpec::projected(
    "face_lip_corner_l",
    0.0,
    0.0,
    0.002,
    0.012,
    [0.0, 0.0, -1.0],
    0.002,
)];
const BROW_ARCH_HEIGHT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_brow_l",
    -0.004,
    0.006,
    0.001,
    0.011,
    [0.0, 1.0, 0.0],
    0.0032,
)];
const NOSTRIL_WIDTH_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_nose",
    0.008,
    -0.012,
    0.004,
    0.010,
    [1.0, 0.0, 0.0],
    0.0032,
)];
const EYELID_CREASE_HEIGHT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lid_upper_l",
    0.0,
    0.004,
    0.001,
    0.011,
    [0.0, 1.0, 0.0],
    0.0032,
)];
const EYE_CANTHUS_OUTER_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_eye_l",
    -0.013,
    0.001,
    0.002,
    0.010,
    [-0.3, 0.2, 1.0],
    0.0032,
)];
const NOSTRIL_HEIGHT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_nose",
    0.008,
    -0.012,
    0.004,
    0.010,
    [0.0, -1.0, 0.0],
    0.0032,
)];
const LOWER_LIP_VOLUME_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_lower_l",
    0.006,
    0.0,
    0.004,
    0.011,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const EYE_LOWER_LID_HEIGHT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_eye_l",
    0.0,
    -0.010,
    0.001,
    0.011,
    [0.0, -1.0, 0.0],
    0.0032,
)];
const EYELID_CREASE_TAPER_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lid_upper_l",
    -0.010,
    0.002,
    0.001,
    0.010,
    [-1.0, 0.2, 0.0],
    0.0032,
)];
const ALAR_THICKNESS_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_nose",
    0.013,
    -0.012,
    0.003,
    0.010,
    [0.4, 0.0, 1.0],
    0.0032,
)];
const UPPER_LIP_VOLUME_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_upper_l",
    0.006,
    0.0,
    0.004,
    0.011,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const LIP_CORNER_VOLUME_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_corner_l",
    0.0,
    0.0,
    0.003,
    0.011,
    [0.3, 0.0, 1.0],
    0.0032,
)];
const EYE_INNER_CORNER_DEPTH_L_LOBES: &[LobeSpec] = &[LobeSpec::projected(
    "face_eye_l",
    0.012,
    0.0,
    0.002,
    0.010,
    [0.0, 0.0, -1.0],
    0.0032,
)];
const TEETH_UPPER_INCISOR_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_upper_l",
    0.006,
    -0.004,
    0.010,
    0.010,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const EYEBALL_SIZE_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_eye_l",
    0.0,
    0.0,
    0.002,
    0.012,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const TEETH_LOWER_INCISOR_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_lower_l",
    0.006,
    0.002,
    0.010,
    0.010,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const TEETH_UPPER_CANINE_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_upper_l",
    0.014,
    -0.004,
    0.008,
    0.009,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const EYEBALL_DEPTH_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_eye_l",
    0.0,
    0.0,
    0.002,
    0.012,
    [0.0, 0.0, -1.0],
    0.0032,
)];
const TEETH_LOWER_CANINE_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_lip_lower_l",
    0.014,
    0.002,
    0.008,
    0.009,
    [0.0, 0.0, 1.0],
    0.0032,
)];
const EYEBALL_TILT_L_LOBES: &[LobeSpec] = &[LobeSpec::new(
    "face_eye_l",
    0.0,
    0.0,
    0.002,
    0.012,
    [0.5, 0.3, 0.0],
    0.0032,
)];

/// 生成单条部件键（左）。批量补键时右键由 MIRROR_PAIRS 另行登记（待补）。
macro_rules! part_pair {
    ($lid:literal, $rid:literal, $ll:literal, $rl:literal, $sub:literal, $axis:expr, $target:expr, $tags:expr, $field:expr) => {
        MorphDef {
            id: $lid,
            label: $ll,
            group: Part,
            subgroup: $sub,
            level: 5,
            axis: $axis,
            side: MorphSide::Left,
            target: $target,
            peak_mm: 3.2,
            tags: $tags,
            field: Some(FieldSpec { lobes: $field }),
        }
    };
}

/// 右半表宏的姊妹：双侧（Bilateral）单参数键——一条键改两边，两个镜像 lobe。
///
/// 与 `part_pair!` 的区别：左右成对键是**两个参数**（可做非对称）；双侧键是
/// **一个参数**（脸型/轮廓/颅骨这类本来该两边一致的地方），省一半槽位。
macro_rules! bilateral_key {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: Body,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::new($anchor, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::new(
                        $anchor,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// 双侧投影键：只改深度（额面/颧区这类贴骨隆起），走 `LobeSpec::projected`。
macro_rules! bilateral_proj {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: Body,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::projected($anchor, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::projected(
                        $anchor,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// 中线单 lobe 键（颅顶/额脊/下巴尖这类）。
macro_rules! center_key {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Center,
            target: Body,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[LobeSpec::new(
                    $anchor, $lat, $vert, $fwd, $radius, $dir, $amount,
                )],
            }),
        }
    };
}

/// 双侧键（左右锚点不同）：颊/眼睑这类左右各有一根锚骨的部位。
///
/// 与 `bilateral_key!` 的差别只在锚点：`bilateral_key!` 用同一根中线骨 + 正负横向偏移，
/// 这里左 lobe 用 `_l` 锚、右 lobe 用 `_r` 锚——用错会把右侧形变挂到左侧锚点上。
macro_rules! bilateral_lr {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr,
     $anchor_l:literal, $anchor_r:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr,
     $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: Body,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::new($anchor_l, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::new(
                        $anchor_r,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// 双侧投影键（左右锚点不同）：只改深度。
macro_rules! bilateral_lr_proj {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr,
     $anchor_l:literal, $anchor_r:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr,
     $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: Body,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::projected($anchor_l, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::projected(
                        $anchor_r,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// 左右成对键的左半（Periphery）：左键声明场，右键由 `MIRROR_PAIRS` 镜像。
macro_rules! peri_pair_l {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Left,
            target: Body,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[LobeSpec::new(
                    $anchor, $lat, $vert, $fwd, $radius, $dir, $amount,
                )],
            }),
        }
    };
}

/// 左右成对键的右半（Periphery）：只登记元数据，场由左键镜像。
///
/// `$amount` 是**毫米**（与左半的米制不同）：右键没有场，峰值只用于参数面/镜像体检，
/// 直接写 mm 与 `peak_mm` 同量纲，省一次 *1000 的换算错误。
macro_rules! peri_pair_r {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $tags:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Periphery,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: MorphSide::Right,
            target: Body,
            peak_mm: $amount,
            tags: $tags,
            field: None,
        }
    };
}

/// GLOBAL 键：lobe 表由调用方内联给（头/脸的整体量常需要 2–3 个 lobe 组合）。
macro_rules! global_key {
    ($id:literal, $label:literal, $sub:literal, $level:literal, $axis:expr, $side:expr,
     $tags:expr, $peak:expr, $lobes:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Global,
            subgroup: $sub,
            level: $level,
            axis: $axis,
            side: $side,
            target: Body,
            peak_mm: $peak,
            tags: $tags,
            field: Some(FieldSpec { lobes: $lobes }),
        }
    };
}

/// FEATURES 成对键的左半：左键声明场，右键由 `MIRROR_PAIRS` 镜像。
macro_rules! feat_pair_l {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $tags:expr, $peak:expr, $lobes:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Features,
            subgroup: $sub,
            level: 4,
            axis: $axis,
            side: MorphSide::Left,
            target: Body,
            peak_mm: $peak,
            tags: $tags,
            field: Some(FieldSpec { lobes: $lobes }),
        }
    };
}

/// FEATURES 成对键的右半：只登记元数据（`$peak` 直接是 mm）。
macro_rules! feat_pair_r {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $tags:expr, $peak:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Features,
            subgroup: $sub,
            level: 4,
            axis: $axis,
            side: MorphSide::Right,
            target: Body,
            peak_mm: $peak,
            tags: $tags,
            field: None,
        }
    };
}

/// FEATURES 双侧键（同一锚点 + 正负横向偏移）。
macro_rules! feat_bilateral {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $tags:expr, $peak:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Features,
            subgroup: $sub,
            level: 4,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: Body,
            peak_mm: $peak,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::new($anchor, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::new(
                        $anchor,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// FEATURES 双侧键（左右锚点不同：眼/眉/睑/口角/下唇）。
macro_rules! feat_bilateral_lr {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $tags:expr, $peak:expr,
     $anchor_l:literal, $anchor_r:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr,
     $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Features,
            subgroup: $sub,
            level: 4,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: Body,
            peak_mm: $peak,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::new($anchor_l, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::new(
                        $anchor_r,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// FEATURES 中线单 lobe 键。
macro_rules! feat_center {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $tags:expr, $peak:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Features,
            subgroup: $sub,
            level: 4,
            axis: $axis,
            side: MorphSide::Center,
            target: Body,
            peak_mm: $peak,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[LobeSpec::new(
                    $anchor, $lat, $vert, $fwd, $radius, $dir, $amount,
                )],
            }),
        }
    };
}

/// 部件域的双侧键（牙/舌）：一条参数改两边，按调用方给的锚点镜像两个 lobe。
macro_rules! part_bilateral {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $target:expr, $tags:expr,
     $anchor_l:literal, $anchor_r:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr,
     $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Part,
            subgroup: $sub,
            level: 5,
            axis: $axis,
            side: MorphSide::Bilateral,
            target: $target,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[
                    LobeSpec::new($anchor_l, $lat, $vert, $fwd, $radius, $dir, $amount),
                    LobeSpec::new(
                        $anchor_r,
                        -$lat,
                        $vert,
                        $fwd,
                        $radius,
                        [-$dir[0], $dir[1], $dir[2]],
                        $amount,
                    ),
                ],
            }),
        }
    };
}

/// 部件域的中线键（舌中沟/舌尖/舌位）。
macro_rules! part_center {
    ($id:literal, $label:literal, $sub:literal, $axis:expr, $target:expr, $tags:expr,
     $anchor:literal, $lat:expr, $vert:expr, $fwd:expr, $radius:expr, $dir:expr, $amount:expr) => {
        MorphDef {
            id: $id,
            label: $label,
            group: Part,
            subgroup: $sub,
            level: 5,
            axis: $axis,
            side: MorphSide::Center,
            target: $target,
            peak_mm: $amount * 1000.0,
            tags: $tags,
            field: Some(FieldSpec {
                lobes: &[LobeSpec::new(
                    $anchor, $lat, $vert, $fwd, $radius, $dir, $amount,
                )],
            }),
        }
    };
}

/// 整表宏：一次调用生成整个右键切片（元素位置只展开一个表达式，避免 `macro ignores ,`）。
macro_rules! right_part_table {
    ( $( ($id:literal, $label:literal, $sub:literal, $axis:expr, $target:expr, $tags:expr) ),* $(,)? ) => {
        &[ $( MorphDef {
            id: $id,
            label: $label,
            group: Part,
            subgroup: $sub,
            level: 5,
            axis: $axis,
            side: MorphSide::Right,
            target: $target,
            peak_mm: 3.2,
            tags: $tags,
            field: None,
        } ),* ]
    };
}

/// 批量部件键的右半（左半在 `MORPHS` 末尾；左右合起来由 `all_morphs()` 提供）。
pub static PART_RIGHT: &[MorphDef] = right_part_table![
    (
        "shape_part_teeth_upper_premolar_size_r",
        "右上磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "premolar"]
    ),
    (
        "shape_part_teeth_lower_premolar_size_r",
        "右下前磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "premolar"]
    ),
    (
        "shape_part_teeth_upper_molar_size_r",
        "右上磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "molar"]
    ),
    (
        "shape_part_teeth_lower_molar_size_r",
        "右下磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "molar"]
    ),
    (
        "shape_part_teeth_upper_incisor_rot_r",
        "右上切牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "teeth", "rot"]
    ),
    (
        "shape_part_teeth_lower_incisor_rot_r",
        "右下切牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "teeth", "rot"]
    ),
    (
        "shape_part_teeth_upper_arch_width_r",
        "上牙弓右扩",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙弓", "arch"]
    ),
    (
        "shape_part_teeth_lower_arch_width_r",
        "下牙弓右扩",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙弓", "arch"]
    ),
    (
        "shape_part_teeth_upper_gum_r",
        "上牙龈右露",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙龈", "gum"]
    ),
    (
        "shape_part_teeth_lower_gum_r",
        "下牙龈右露",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙龈", "gum"]
    ),
    (
        "shape_part_teeth_gap_upper_r",
        "上门牙右隙",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "gap"]
    ),
    (
        "shape_part_teeth_gap_lower_r",
        "下门牙右隙",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "gap"]
    ),
    (
        "shape_part_eyeball_cornea_r",
        "右角膜隆起",
        "Eyeball",
        Side,
        PartTarget::Eyeball,
        &["眼球", "cornea"]
    ),
    (
        "shape_part_eyeball_scale_x_r",
        "右眼球横径",
        "Eyeball",
        Scale,
        PartTarget::Eyeball,
        &["眼球", "scale"]
    ),
    (
        "shape_part_eyeball_scale_y_r",
        "右眼球纵径",
        "Eyeball",
        Scale,
        PartTarget::Eyeball,
        &["眼球", "scale"]
    ),
    (
        "shape_part_eyeball_pupil_r",
        "右瞳孔位",
        "Eyeball",
        Front,
        PartTarget::Eyeball,
        &["眼球", "pupil"]
    ),
    (
        "shape_part_eyeball_vertical_r",
        "右眼球垂位",
        "Eyeball",
        Front,
        PartTarget::Eyeball,
        &["眼球", "position"]
    ),
    (
        "shape_part_teeth_upper_premolar_rot_r",
        "右上磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"]
    ),
    (
        "shape_part_teeth_lower_premolar_rot_r",
        "右下前磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"]
    ),
    (
        "shape_part_teeth_upper_molar_rot_r",
        "右上磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"]
    ),
    (
        "shape_part_teeth_lower_molar_rot_r",
        "右下磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"]
    ),
    (
        "shape_part_teeth_overjet_r",
        "右覆咬合前突",
        "Teeth",
        Side,
        PartTarget::Teeth,
        &["咬合", "overjet"]
    ),
    (
        "shape_part_teeth_overbite_r",
        "右覆咬合垂直",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["咬合", "overbite"]
    ),
    (
        "shape_part_teeth_upper_lateral_size_r",
        "右上侧切牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["侧切牙", "lateral"]
    ),
    (
        "shape_part_eyeball_cornea_bulge_r",
        "右角膜隆起",
        "Eyeball",
        Side,
        PartTarget::Eyeball,
        &["角膜", "cornea"]
    ),
];

/// 全部键（主体表 + 批量部件右半）。取数统一走这里，不要再直接遍历 `MORPHS`。
pub fn all_morphs() -> impl Iterator<Item = &'static MorphDef> {
    MORPHS.iter().chain(PART_RIGHT.iter())
}

/// 库的示范键（GLOBAL 6 / PERIPHERY 7 / FEATURES 11 = 24）。
///
/// 取自 `docs/p4-face-morph-catalog.md` 的 300 条目录，id 与目录逐字一致；
/// 峰值都在 2–4 mm，落在 `ShapeFieldOptions` 的 6 mm 单键上限内。
/// 后 6 对是 L/R 镜像键：左键声明场，右键只登记元数据（由 `MIRROR_PAIRS` 镜像）。
pub static MORPHS: &[MorphDef] = &[
    MorphDef {
        id: "shape_global_head_height_up",
        label: "头顶加高",
        group: Global,
        subgroup: "Head",
        level: 0,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 4.0,
        tags: &["头顶", "head", "height"],
        field: Some(FieldSpec {
            lobes: HEAD_HEIGHT_LOBES,
        }),
    },
    MorphDef {
        id: "shape_global_head_width_up",
        label: "头宽增加",
        group: Global,
        subgroup: "Head",
        level: 0,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 3.0,
        tags: &["头宽", "head", "width"],
        field: Some(FieldSpec {
            lobes: HEAD_WIDTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_global_head_depth_up",
        label: "头深增加",
        group: Global,
        subgroup: "Head",
        level: 0,
        axis: Side,
        side: Bilateral,
        target: Body,
        peak_mm: 3.0,
        tags: &["头深", "head", "depth"],
        field: Some(FieldSpec {
            lobes: HEAD_DEPTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_global_face_width_up",
        label: "面宽增加",
        group: Global,
        subgroup: "Face",
        level: 1,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 2.5,
        tags: &["面宽", "face", "width"],
        field: Some(FieldSpec {
            lobes: FACE_WIDTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_global_face_length_up",
        label: "面长增加",
        group: Global,
        subgroup: "Face",
        level: 1,
        axis: Front,
        side: Center,
        target: Body,
        peak_mm: 3.0,
        tags: &["面长", "face", "length"],
        field: Some(FieldSpec {
            lobes: FACE_LENGTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_global_midface_height_up",
        label: "中庭加高",
        group: Global,
        subgroup: "Face",
        level: 2,
        axis: Front,
        side: Center,
        target: Body,
        peak_mm: 2.5,
        tags: &["中庭", "midface"],
        field: Some(FieldSpec {
            lobes: MIDFACE_HEIGHT_LOBES,
        }),
    },
    MorphDef {
        id: "shape_peri_forehead_width_up",
        label: "额宽增加",
        group: Periphery,
        subgroup: "Forehead",
        level: 2,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 3.0,
        tags: &["额头", "forehead", "width"],
        field: Some(FieldSpec {
            lobes: FOREHEAD_WIDTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_peri_cheek_bone_high",
        label: "颧骨上提",
        group: Periphery,
        subgroup: "Cheek",
        level: 3,
        axis: Mixed,
        side: Bilateral,
        target: Body,
        peak_mm: 2.5,
        tags: &["颧骨", "cheek", "malar"],
        field: Some(FieldSpec {
            lobes: CHEEK_BONE_HIGH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_peri_chin_width_up",
        label: "下巴宽度",
        group: Periphery,
        subgroup: "Chin",
        level: 3,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 2.0,
        tags: &["下巴", "chin", "width"],
        field: Some(FieldSpec {
            lobes: CHIN_WIDTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_nose_alar_width_up",
        label: "鼻翼宽度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 3.0,
        tags: &["鼻翼", "alar", "nostril"],
        field: Some(FieldSpec {
            lobes: ALAR_WIDTH_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_upper_lip_thickness_up",
        label: "上唇厚度",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: Bilateral,
        target: Body,
        peak_mm: 2.0,
        tags: &["上唇", "lip", "thickness"],
        field: Some(FieldSpec {
            lobes: UPPER_LIP_THICK_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_mouth_width_up",
        label: "嘴宽",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Front,
        side: Bilateral,
        target: Body,
        peak_mm: 2.5,
        tags: &["嘴宽", "mouth", "width"],
        field: Some(FieldSpec {
            lobes: MOUTH_WIDTH_LOBES,
        }),
    },
    // ---- 左右镜像对：左键声明场，右键由 `MIRROR_PAIRS` 镜像生成 ----
    MorphDef {
        id: "shape_peri_ear_size_l",
        label: "左耳大小",
        group: Periphery,
        subgroup: "Ear",
        level: 3,
        axis: Scale,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.5,
        tags: &["左耳", "ear", "size"],
        field: Some(FieldSpec {
            lobes: EAR_SIZE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_peri_ear_size_r",
        label: "右耳大小",
        group: Periphery,
        subgroup: "Ear",
        level: 3,
        axis: Scale,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.5,
        tags: &["右耳", "ear", "size"],
        field: None,
    },
    MorphDef {
        id: "shape_peri_ear_angle_out_l",
        label: "左耳外张",
        group: Periphery,
        subgroup: "Ear",
        level: 3,
        axis: Rotate,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.0,
        tags: &["招风耳", "ear", "angle"],
        field: Some(FieldSpec {
            lobes: EAR_ANGLE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_peri_ear_angle_out_r",
        label: "右耳外张",
        group: Periphery,
        subgroup: "Ear",
        level: 3,
        axis: Rotate,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.0,
        tags: &["招风耳", "ear", "angle"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_brow_height_l",
        label: "左眉高度",
        group: Features,
        subgroup: "Brow",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.0,
        tags: &["眉毛", "brow", "height"],
        field: Some(FieldSpec {
            lobes: BROW_HEIGHT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_brow_height_r",
        label: "右眉高度",
        group: Features,
        subgroup: "Brow",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.0,
        tags: &["眉毛", "brow", "height"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eye_size_l",
        label: "左眼大小",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Scale,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["眼睛", "eye", "size"],
        field: Some(FieldSpec {
            lobes: EYE_SIZE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_size_r",
        label: "右眼大小",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Scale,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["眼睛", "eye", "size"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eye_tilt_l",
        label: "左眼倾斜",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Rotate,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.5,
        tags: &["眼角", "eye", "tilt"],
        field: Some(FieldSpec {
            lobes: EYE_TILT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_tilt_r",
        label: "右眼倾斜",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Rotate,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.5,
        tags: &["眼角", "eye", "tilt"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_mouth_corner_lift_l",
        label: "左嘴角上提",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.0,
        tags: &["嘴角", "mouth", "corner"],
        field: Some(FieldSpec {
            lobes: MOUTH_CORNER_LIFT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_mouth_corner_lift_r",
        label: "右嘴角上提",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.0,
        tags: &["嘴角", "mouth", "corner"],
        field: None,
    },
    // ---- 第二批镜像对：眼宽 / 眼高 / 眼深 / 内眦赘皮 / 鼻翼外翻 / 嘴角深度 ----
    MorphDef {
        id: "shape_feat_eye_width_l",
        label: "左眼宽度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.0,
        tags: &["眼宽", "eye", "width"],
        field: Some(FieldSpec {
            lobes: EYE_WIDTH_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_width_r",
        label: "右眼宽度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.0,
        tags: &["眼宽", "eye", "width"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eye_height_l",
        label: "左眼高度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["眼高", "eye", "height"],
        field: Some(FieldSpec {
            lobes: EYE_HEIGHT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_height_r",
        label: "右眼高度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["眼高", "eye", "height"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eye_depth_l",
        label: "左眼深度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Side,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.5,
        tags: &["眼窝", "eye", "depth"],
        field: Some(FieldSpec {
            lobes: EYE_DEPTH_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_depth_r",
        label: "右眼深度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Side,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.5,
        tags: &["眼窝", "eye", "depth"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eye_epicanthus_l",
        label: "左内眦赘皮",
        group: Features,
        subgroup: "Eye",
        level: 4,
        // 赘皮是「向前包住内眼角」的深度形变，归侧影轴；归正面会触发串扰闸门。
        axis: Side,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.0,
        tags: &["内眼角", "epicanthus"],
        field: Some(FieldSpec {
            lobes: EYE_EPICANTHUS_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_epicanthus_r",
        label: "右内眦赘皮",
        group: Features,
        subgroup: "Eye",
        level: 4,
        // 同左侧：深度形变，归侧影轴。
        axis: Side,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.0,
        tags: &["内眼角", "epicanthus"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_nose_alar_flare_l",
        label: "左鼻翼外翻",
        group: Features,
        subgroup: "Nose",
        level: 4,
        // 外翻 = 向外 + 向前，两个轴都有，归混合轴。
        axis: Mixed,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.5,
        tags: &["鼻翼", "alar", "flare"],
        field: Some(FieldSpec {
            lobes: NOSE_ALAR_FLARE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_nose_alar_flare_r",
        label: "右鼻翼外翻",
        group: Features,
        subgroup: "Nose",
        level: 4,
        // 同左侧：混合轴。
        axis: Mixed,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.5,
        tags: &["鼻翼", "alar", "flare"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_mouth_corner_depth_l",
        label: "左嘴角深度",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 2.0,
        tags: &["嘴角", "mouth", "corner"],
        field: Some(FieldSpec {
            lobes: MOUTH_CORNER_DEPTH_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_mouth_corner_depth_r",
        label: "右嘴角深度",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 2.0,
        tags: &["嘴角", "mouth", "corner"],
        field: None,
    },
    // ---- 第三批镜像对：眉峰 / 鼻孔宽 / 双眼皮高度 ----
    MorphDef {
        id: "shape_feat_brow_arch_height_l",
        label: "左眉峰高度",
        group: Features,
        subgroup: "Brow",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["眉峰", "brow", "arch"],
        field: Some(FieldSpec {
            lobes: BROW_ARCH_HEIGHT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_brow_arch_height_r",
        label: "右眉峰高度",
        group: Features,
        subgroup: "Brow",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["眉峰", "brow", "arch"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_nostril_width_l",
        label: "左鼻孔宽度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["鼻孔", "nostril", "width"],
        field: Some(FieldSpec {
            lobes: NOSTRIL_WIDTH_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_nostril_width_r",
        label: "右鼻孔宽度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["鼻孔", "nostril", "width"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eyelid_crease_height_l",
        label: "左双眼皮高度",
        group: Features,
        subgroup: "Eyelid",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["双眼皮", "eyelid", "crease"],
        field: Some(FieldSpec {
            lobes: EYELID_CREASE_HEIGHT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eyelid_crease_height_r",
        label: "右双眼皮高度",
        group: Features,
        subgroup: "Eyelid",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["双眼皮", "eyelid", "crease"],
        field: None,
    },
    // ---- 第四批镜像对：外眼角 / 鼻孔高 / 下唇体积 ----
    MorphDef {
        id: "shape_feat_eye_canthus_outer_l",
        label: "左外眼角",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Mixed,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["外眼角", "canthus"],
        field: Some(FieldSpec {
            lobes: EYE_CANTHUS_OUTER_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_canthus_outer_r",
        label: "右外眼角",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Mixed,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["外眼角", "canthus"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_nostril_height_l",
        label: "左鼻孔高度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["鼻孔", "nostril", "height"],
        field: Some(FieldSpec {
            lobes: NOSTRIL_HEIGHT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_nostril_height_r",
        label: "右鼻孔高度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["鼻孔", "nostril", "height"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_lower_lip_volume_l",
        label: "左下唇体积",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["下唇", "lip", "volume"],
        field: Some(FieldSpec {
            lobes: LOWER_LIP_VOLUME_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_lower_lip_volume_r",
        label: "右下唇体积",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["下唇", "lip", "volume"],
        field: None,
    },
    // ---- 第五批镜像对：下睑缘 / 褶尾收窄 / 鼻翼厚度 / 上唇体积 / 嘴角体积 / 内角深度 ----
    MorphDef {
        id: "shape_feat_eye_lower_lid_height_l",
        label: "左下睑高度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["下睑", "eyelid", "lower"],
        field: Some(FieldSpec {
            lobes: EYE_LOWER_LID_HEIGHT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_lower_lid_height_r",
        label: "右下睑高度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["下睑", "eyelid", "lower"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eyelid_crease_taper_l",
        label: "左褶尾收窄",
        group: Features,
        subgroup: "Eyelid",
        level: 4,
        axis: Front,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["双眼皮", "eyelid", "taper"],
        field: Some(FieldSpec {
            lobes: EYELID_CREASE_TAPER_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eyelid_crease_taper_r",
        label: "右褶尾收窄",
        group: Features,
        subgroup: "Eyelid",
        level: 4,
        axis: Front,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["双眼皮", "eyelid", "taper"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_nose_alar_thickness_l",
        label: "左鼻翼厚度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Mixed,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["鼻翼", "alar", "thickness"],
        field: Some(FieldSpec {
            lobes: ALAR_THICKNESS_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_nose_alar_thickness_r",
        label: "右鼻翼厚度",
        group: Features,
        subgroup: "Nose",
        level: 4,
        axis: Mixed,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["鼻翼", "alar", "thickness"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_upper_lip_volume_l",
        label: "左上唇体积",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["上唇", "lip", "volume"],
        field: Some(FieldSpec {
            lobes: UPPER_LIP_VOLUME_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_upper_lip_volume_r",
        label: "右上唇体积",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Side,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["上唇", "lip", "volume"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_lip_corner_volume_l",
        label: "左嘴角体积",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Mixed,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["嘴角", "lip", "volume"],
        field: Some(FieldSpec {
            lobes: LIP_CORNER_VOLUME_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_lip_corner_volume_r",
        label: "右嘴角体积",
        group: Features,
        subgroup: "Mouth",
        level: 4,
        axis: Mixed,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["嘴角", "lip", "volume"],
        field: None,
    },
    MorphDef {
        id: "shape_feat_eye_inner_corner_depth_l",
        label: "左内角深度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Side,
        side: MorphSide::Left,
        target: Body,
        peak_mm: 3.2,
        tags: &["内眼角", "canthus", "depth"],
        field: Some(FieldSpec {
            lobes: EYE_INNER_CORNER_DEPTH_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_feat_eye_inner_corner_depth_r",
        label: "右内角深度",
        group: Features,
        subgroup: "Eye",
        level: 4,
        axis: Side,
        side: MorphSide::Right,
        target: Body,
        peak_mm: 3.2,
        tags: &["内眼角", "canthus", "depth"],
        field: None,
    },
    // ---- 部件定向（M1-b 起步）：牙。只由 `bake_part_keys` 按 mesh 掩码烘 ----
    MorphDef {
        id: "shape_part_teeth_upper_incisor_size_l",
        label: "左上中切牙大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Left,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "incisor"],
        field: Some(FieldSpec {
            lobes: TEETH_UPPER_INCISOR_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_teeth_upper_incisor_size_r",
        label: "右上中切牙大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Right,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "incisor"],
        field: None,
    },
    MorphDef {
        id: "shape_part_eyeball_size_l",
        label: "左眼球大小",
        group: Part,
        subgroup: "Eyeball",
        level: 5,
        axis: Scale,
        side: MorphSide::Left,
        target: PartTarget::Eyeball,
        peak_mm: 3.2,
        tags: &["眼球", "eyeball", "size"],
        field: Some(FieldSpec {
            lobes: EYEBALL_SIZE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_eyeball_size_r",
        label: "右眼球大小",
        group: Part,
        subgroup: "Eyeball",
        level: 5,
        axis: Scale,
        side: MorphSide::Right,
        target: PartTarget::Eyeball,
        peak_mm: 3.2,
        tags: &["眼球", "eyeball", "size"],
        field: None,
    },
    MorphDef {
        id: "shape_part_teeth_lower_incisor_size_l",
        label: "左下切牙大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Left,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "incisor"],
        field: Some(FieldSpec {
            lobes: TEETH_LOWER_INCISOR_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_teeth_lower_incisor_size_r",
        label: "右下切牙大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Right,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "incisor"],
        field: None,
    },
    MorphDef {
        id: "shape_part_teeth_upper_canine_size_l",
        label: "左上犬齿大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Left,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "canine"],
        field: Some(FieldSpec {
            lobes: TEETH_UPPER_CANINE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_teeth_upper_canine_size_r",
        label: "右上犬齿大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Right,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "canine"],
        field: None,
    },
    MorphDef {
        id: "shape_part_eyeball_depth_l",
        label: "左眼球深度",
        group: Part,
        subgroup: "Eyeball",
        level: 5,
        axis: Side,
        side: MorphSide::Left,
        target: PartTarget::Eyeball,
        peak_mm: 3.2,
        tags: &["眼球", "eyeball", "depth"],
        field: Some(FieldSpec {
            lobes: EYEBALL_DEPTH_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_eyeball_depth_r",
        label: "右眼球深度",
        group: Part,
        subgroup: "Eyeball",
        level: 5,
        axis: Side,
        side: MorphSide::Right,
        target: PartTarget::Eyeball,
        peak_mm: 3.2,
        tags: &["眼球", "eyeball", "depth"],
        field: None,
    },
    MorphDef {
        id: "shape_part_teeth_lower_canine_size_l",
        label: "左下犬齿大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Left,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "canine"],
        field: Some(FieldSpec {
            lobes: TEETH_LOWER_CANINE_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_teeth_lower_canine_size_r",
        label: "右下犬齿大小",
        group: Part,
        subgroup: "Teeth",
        level: 5,
        axis: Scale,
        side: MorphSide::Right,
        target: PartTarget::Teeth,
        peak_mm: 3.2,
        tags: &["牙", "teeth", "canine"],
        field: None,
    },
    MorphDef {
        id: "shape_part_eyeball_tilt_l",
        label: "左眼球倾斜",
        group: Part,
        subgroup: "Eyeball",
        level: 5,
        axis: Rotate,
        side: MorphSide::Left,
        target: PartTarget::Eyeball,
        peak_mm: 3.2,
        tags: &["眼球", "eyeball", "tilt"],
        field: Some(FieldSpec {
            lobes: EYEBALL_TILT_L_LOBES,
        }),
    },
    MorphDef {
        id: "shape_part_eyeball_tilt_r",
        label: "右眼球倾斜",
        group: Part,
        subgroup: "Eyeball",
        level: 5,
        axis: Rotate,
        side: MorphSide::Right,
        target: PartTarget::Eyeball,
        peak_mm: 3.2,
        tags: &["眼球", "eyeball", "tilt"],
        field: None,
    },
    // ---- 部件批量（M1-b）：磨牙/前磨牙/牙弓/牙龈/间隙 + 眼球角膜/轴向/瞳孔位 ----
    part_pair!(
        "shape_part_teeth_upper_premolar_size_l",
        "shape_part_teeth_upper_premolar_size_r",
        "左上磨牙大小",
        "右上磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "premolar"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.018,
            -0.004,
            0.008,
            0.009,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_premolar_size_l",
        "shape_part_teeth_lower_premolar_size_r",
        "左下前磨牙大小",
        "右下前磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "premolar"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.018,
            0.002,
            0.008,
            0.009,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_upper_molar_size_l",
        "shape_part_teeth_upper_molar_size_r",
        "左上磨牙大小",
        "右上磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "molar"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.023,
            -0.004,
            0.006,
            0.009,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_molar_size_l",
        "shape_part_teeth_lower_molar_size_r",
        "左下磨牙大小",
        "右下磨牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["牙", "teeth", "molar"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.023,
            0.002,
            0.006,
            0.009,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_upper_incisor_rot_l",
        "shape_part_teeth_upper_incisor_rot_r",
        "左上切牙旋转",
        "右上切牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "teeth", "rot"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.006,
            -0.004,
            0.010,
            0.009,
            [0.3, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_incisor_rot_l",
        "shape_part_teeth_lower_incisor_rot_r",
        "左下切牙旋转",
        "右下切牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "teeth", "rot"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.006,
            0.002,
            0.010,
            0.009,
            [0.3, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_upper_arch_width_l",
        "shape_part_teeth_upper_arch_width_r",
        "上牙弓左扩",
        "上牙弓右扩",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙弓", "arch"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.020,
            -0.002,
            0.008,
            0.010,
            [1.0, 0.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_arch_width_l",
        "shape_part_teeth_lower_arch_width_r",
        "下牙弓左扩",
        "下牙弓右扩",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙弓", "arch"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.020,
            0.002,
            0.008,
            0.010,
            [1.0, 0.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_upper_gum_l",
        "shape_part_teeth_upper_gum_r",
        "上牙龈左露",
        "上牙龈右露",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙龈", "gum"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.010,
            0.006,
            0.006,
            0.010,
            [0.0, 1.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_gum_l",
        "shape_part_teeth_lower_gum_r",
        "下牙龈左露",
        "下牙龈右露",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙龈", "gum"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.010,
            -0.006,
            0.006,
            0.010,
            [0.0, -1.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_gap_upper_l",
        "shape_part_teeth_gap_upper_r",
        "上门牙左隙",
        "上门牙右隙",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "gap"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.004,
            -0.004,
            0.010,
            0.008,
            [0.0, 1.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_gap_lower_l",
        "shape_part_teeth_gap_lower_r",
        "下门牙左隙",
        "下门牙右隙",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "gap"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.004,
            0.002,
            0.010,
            0.008,
            [0.0, -1.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_eyeball_cornea_l",
        "shape_part_eyeball_cornea_r",
        "左角膜隆起",
        "右角膜隆起",
        "Eyeball",
        Side,
        PartTarget::Eyeball,
        &["眼球", "cornea"],
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.010,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_eyeball_scale_x_l",
        "shape_part_eyeball_scale_x_r",
        "左眼球横径",
        "右眼球横径",
        "Eyeball",
        Scale,
        PartTarget::Eyeball,
        &["眼球", "scale"],
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.012,
            [1.0, 0.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_eyeball_scale_y_l",
        "shape_part_eyeball_scale_y_r",
        "左眼球纵径",
        "右眼球纵径",
        "Eyeball",
        Scale,
        PartTarget::Eyeball,
        &["眼球", "scale"],
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.012,
            [0.0, 1.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_eyeball_pupil_l",
        "shape_part_eyeball_pupil_r",
        "左瞳孔位",
        "右瞳孔位",
        "Eyeball",
        Front,
        PartTarget::Eyeball,
        &["眼球", "pupil"],
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.012,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_eyeball_vertical_l",
        "shape_part_eyeball_vertical_r",
        "左眼球垂位",
        "右眼球垂位",
        "Eyeball",
        Front,
        PartTarget::Eyeball,
        &["眼球", "position"],
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.004,
            0.002,
            0.012,
            [0.0, 1.0, 0.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_upper_premolar_rot_l",
        "shape_part_teeth_upper_premolar_rot_r",
        "左上磨牙旋转",
        "右上磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.018,
            -0.004,
            0.008,
            0.009,
            [0.3, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_premolar_rot_l",
        "shape_part_teeth_lower_premolar_rot_r",
        "左下前磨牙旋转",
        "右下前磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.018,
            0.002,
            0.008,
            0.009,
            [0.3, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_upper_molar_rot_l",
        "shape_part_teeth_upper_molar_rot_r",
        "左上磨牙旋转",
        "右上磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.023,
            -0.004,
            0.006,
            0.009,
            [0.3, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_lower_molar_rot_l",
        "shape_part_teeth_lower_molar_rot_r",
        "左下磨牙旋转",
        "右下磨牙旋转",
        "Teeth",
        Rotate,
        PartTarget::Teeth,
        &["牙", "rot"],
        &[LobeSpec::new(
            "face_lip_lower_l",
            0.023,
            0.002,
            0.006,
            0.009,
            [0.3, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_overjet_l",
        "shape_part_teeth_overjet_r",
        "左覆咬合前突",
        "右覆咬合前突",
        "Teeth",
        Side,
        PartTarget::Teeth,
        &["咬合", "overjet"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.008,
            -0.002,
            0.008,
            0.010,
            [0.0, 0.0, 1.0],
            0.0032
        )]
    ),
    part_pair!(
        "shape_part_teeth_overbite_l",
        "shape_part_teeth_overbite_r",
        "左覆咬合垂直",
        "右覆咬合垂直",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["咬合", "overbite"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.008,
            -0.002,
            0.008,
            0.010,
            [0.0, -1.0, 0.0],
            0.0032
        )]
    ),
    // ---- P4 M2-a：轮廓补齐（颅骨 10 / 额 7 / 太阳穴 1，共 18 条里的 17 条；
    //      额宽 `shape_peri_forehead_width_up` 在 M0 已存在）。全部双侧/中线单参数，
    //      与成对的眉/眼/耳不同——颅骨与额头本来就该两边一致。
    bilateral_key!(
        "shape_peri_skull_top_height_up",
        "颅顶高度",
        "Skull",
        2,
        Front,
        &["颅顶", "skull", "top"],
        "face_root",
        0.028,
        0.088,
        0.0,
        0.045,
        [0.0, 1.0, 0.0],
        0.005
    ),
    bilateral_key!(
        "shape_peri_skull_crown_wide",
        "颅顶宽度",
        "Skull",
        2,
        Front,
        &["颅顶", "crown", "wide"],
        "face_root",
        0.050,
        0.078,
        0.0,
        0.040,
        [1.0, 0.0, 0.0],
        0.0045
    ),
    bilateral_proj!(
        "shape_peri_skull_occiput_out",
        "枕骨外凸",
        "Skull",
        2,
        Side,
        &["枕骨", "occiput"],
        "face_root",
        0.035,
        0.045,
        -0.020,
        0.050,
        [0.0, 0.0, -1.0],
        0.005
    ),
    bilateral_key!(
        "shape_peri_skull_parietal_wide",
        "顶骨宽度",
        "Skull",
        2,
        Front,
        &["顶骨", "parietal"],
        "face_root",
        0.055,
        0.062,
        0.0,
        0.040,
        [1.0, 0.0, 0.0],
        0.0045
    ),
    bilateral_key!(
        "shape_peri_skull_temporal_wide",
        "颞部宽度",
        "Skull",
        2,
        Front,
        &["颞", "temporal"],
        "face_root",
        0.060,
        0.035,
        0.0,
        0.035,
        [1.0, 0.0, 0.0],
        0.0045
    ),
    center_key!(
        "shape_peri_skull_vertex_slope",
        "颅顶坡度",
        "Skull",
        2,
        Side,
        &["颅顶", "vertex", "slope"],
        "face_root",
        0.0,
        0.082,
        0.010,
        0.050,
        [0.0, 0.0, -1.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_skull_base_width_up",
        "颅底宽度",
        "Skull",
        2,
        Front,
        &["颅底", "base"],
        "face_root",
        0.055,
        -0.015,
        0.0,
        0.035,
        [1.0, 0.0, 0.0],
        0.0045
    ),
    bilateral_proj!(
        "shape_peri_skull_back_flat",
        "后脑压平",
        "Skull",
        2,
        Side,
        &["后脑", "back", "flat"],
        "face_root",
        0.030,
        0.030,
        -0.050,
        0.050,
        [0.0, 0.0, 1.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_skull_side_flat",
        "侧颅压平",
        "Skull",
        2,
        Front,
        &["侧颅", "side", "flat"],
        "face_root",
        0.065,
        0.040,
        0.0,
        0.040,
        [-1.0, 0.0, 0.0],
        0.0035
    ),
    // 侧倾：左右 lobe 方向相反（一边上一边下），不是镜像位移——手写两条。
    MorphDef {
        id: "shape_peri_skull_rotate_side",
        label: "颅骨侧倾",
        group: Periphery,
        subgroup: "Skull",
        level: 2,
        axis: Rotate,
        side: MorphSide::Bilateral,
        target: Body,
        peak_mm: 4.0,
        tags: &["颅骨", "倾斜", "tilt"],
        field: Some(FieldSpec {
            lobes: &[
                LobeSpec::new(
                    "face_root",
                    0.040,
                    0.060,
                    0.0,
                    0.050,
                    [0.0, 1.0, 0.0],
                    0.004,
                ),
                LobeSpec::new(
                    "face_root",
                    -0.040,
                    0.060,
                    0.0,
                    0.050,
                    [0.0, -1.0, 0.0],
                    0.004,
                ),
            ],
        }),
    },
    center_key!(
        "shape_peri_forehead_height_up",
        "额高增加",
        "Forehead",
        2,
        Front,
        &["额", "forehead", "height"],
        "face_root",
        0.0,
        0.060,
        0.010,
        0.045,
        [0.0, 1.0, 0.0],
        0.0045
    ),
    bilateral_proj!(
        "shape_peri_forehead_slope_fwd",
        "额部前倾",
        "Forehead",
        2,
        Side,
        &["额", "slope"],
        "face_root",
        0.030,
        0.055,
        0.020,
        0.045,
        [0.0, 0.0, 1.0],
        0.0045
    ),
    center_key!(
        "shape_peri_forehead_ridge_up",
        "额中脊隆起",
        "Forehead",
        2,
        Side,
        &["额脊", "ridge"],
        "face_root",
        0.0,
        0.060,
        0.015,
        0.020,
        [0.0, 0.0, 1.0],
        0.004
    ),
    bilateral_proj!(
        "shape_peri_brow_ridge_fwd",
        "眉弓前凸",
        "Forehead",
        3,
        Side,
        &["眉弓", "brow", "ridge"],
        "face_root",
        0.020,
        0.038,
        0.020,
        0.035,
        [0.0, 0.0, 1.0],
        0.0045
    ),
    bilateral_key!(
        "shape_peri_temple_flat",
        "太阳穴压平",
        "Temple",
        3,
        Front,
        &["太阳穴", "temple", "flat"],
        "face_root",
        0.055,
        0.040,
        0.0,
        0.030,
        [-1.0, 0.0, 0.0],
        0.0035
    ),
    bilateral_key!(
        "shape_peri_hairline_high",
        "发际线上移",
        "Forehead",
        2,
        Front,
        &["发际线", "hairline"],
        "face_root",
        0.025,
        0.075,
        0.0,
        0.050,
        [0.0, 1.0, 0.0],
        0.004
    ),
    bilateral_proj!(
        "shape_peri_forehead_curve_out",
        "额部外凸",
        "Forehead",
        2,
        Side,
        &["额", "curve"],
        "face_root",
        0.030,
        0.060,
        0.020,
        0.045,
        [0.0, 0.0, 1.0],
        0.004
    ),
    // ---- P4 M2-b：GLOBAL 补齐 10 条（目录 16 条全齐）。
    global_key!(
        "shape_global_head_angle_fwd",
        "头部前倾",
        "Head",
        1,
        Rotate,
        Bilateral,
        &["头", "前倾", "tilt"],
        4.0,
        &[
            LobeSpec::new(
                "face_root",
                0.0,
                0.050,
                0.020,
                0.050,
                [0.0, 0.0, 1.0],
                0.004
            ),
            LobeSpec::new(
                "face_root",
                0.0,
                -0.045,
                0.020,
                0.050,
                [0.0, 0.0, -1.0],
                0.003
            ),
        ]
    ),
    global_key!(
        "shape_global_head_angle_back",
        "头部后仰",
        "Head",
        1,
        Rotate,
        Bilateral,
        &["头", "后仰"],
        4.0,
        &[
            LobeSpec::new(
                "face_root",
                0.0,
                0.050,
                0.020,
                0.050,
                [0.0, 0.0, -1.0],
                0.004
            ),
            LobeSpec::new(
                "face_root",
                0.0,
                -0.045,
                0.020,
                0.050,
                [0.0, 0.0, 1.0],
                0.003
            ),
        ]
    ),
    global_key!(
        "shape_global_head_top_flat",
        "颅顶压平",
        "Head",
        1,
        Front,
        Bilateral,
        &["颅顶", "flat"],
        3.5,
        &[
            LobeSpec::new(
                "face_root",
                0.030,
                0.085,
                0.0,
                0.045,
                [0.0, -1.0, 0.0],
                0.0035
            ),
            LobeSpec::new(
                "face_root",
                -0.030,
                0.085,
                0.0,
                0.045,
                [0.0, -1.0, 0.0],
                0.0035
            ),
        ]
    ),
    global_key!(
        "shape_global_head_crown_wide",
        "颅顶加宽",
        "Head",
        1,
        Front,
        Bilateral,
        &["颅顶", "crown"],
        4.0,
        &[
            LobeSpec::new(
                "face_root",
                0.050,
                0.075,
                0.0,
                0.040,
                [1.0, 0.0, 0.0],
                0.004
            ),
            LobeSpec::new(
                "face_root",
                -0.050,
                0.075,
                0.0,
                0.040,
                [-1.0, 0.0, 0.0],
                0.004
            ),
        ]
    ),
    global_key!(
        "shape_global_head_occiput_out",
        "后枕外凸",
        "Head",
        1,
        Side,
        Bilateral,
        &["后枕", "occiput"],
        4.5,
        &[
            LobeSpec::projected(
                "face_root",
                0.030,
                0.040,
                -0.030,
                0.050,
                [0.0, 0.0, -1.0],
                0.0045
            ),
            LobeSpec::projected(
                "face_root",
                -0.030,
                0.040,
                -0.030,
                0.050,
                [0.0, 0.0, -1.0],
                0.0045
            ),
        ]
    ),
    global_key!(
        "shape_global_head_base_narrow",
        "颅底收窄",
        "Head",
        1,
        Front,
        Bilateral,
        &["颅底", "narrow"],
        3.5,
        &[
            LobeSpec::new(
                "face_root",
                0.050,
                -0.010,
                0.0,
                0.040,
                [-1.0, 0.0, 0.0],
                0.0035
            ),
            LobeSpec::new(
                "face_root",
                -0.050,
                -0.010,
                0.0,
                0.040,
                [1.0, 0.0, 0.0],
                0.0035
            ),
        ]
    ),
    global_key!(
        "shape_global_head_scale",
        "头部整体缩放",
        "Head",
        0,
        Scale,
        Bilateral,
        &["头", "缩放", "scale"],
        4.0,
        &[
            LobeSpec::new(
                "face_root",
                0.040,
                0.040,
                0.0,
                0.050,
                [1.0, 0.0, 0.0],
                0.003
            ),
            LobeSpec::new(
                "face_root",
                -0.040,
                0.040,
                0.0,
                0.050,
                [-1.0, 0.0, 0.0],
                0.003
            ),
            LobeSpec::new("face_root", 0.0, 0.070, 0.0, 0.050, [0.0, 1.0, 0.0], 0.004),
        ]
    ),
    global_key!(
        "shape_global_face_ratio_long",
        "面长宽比拉长",
        "Face",
        1,
        Mixed,
        Bilateral,
        &["脸", "ratio", "狭长"],
        3.5,
        &[
            LobeSpec::new(
                "face_root",
                0.048,
                0.0,
                0.020,
                0.045,
                [-0.6, 0.8, 0.0],
                0.0035
            ),
            LobeSpec::new(
                "face_root",
                -0.048,
                0.0,
                0.020,
                0.045,
                [0.6, 0.8, 0.0],
                0.0035
            ),
        ]
    ),
    global_key!(
        "shape_global_lower_third_height_up",
        "下庭加高",
        "Face",
        2,
        Front,
        Center,
        &["下庭", "lower"],
        4.0,
        &[LobeSpec::new(
            "face_jaw",
            0.0,
            -0.030,
            0.006,
            0.040,
            [0.0, 1.0, 0.0],
            0.004
        ),]
    ),
    global_key!(
        "shape_global_facial_angle_up",
        "面角增大",
        "Face",
        2,
        Mixed,
        Center,
        &["面角", "profile"],
        3.0,
        &[LobeSpec::new(
            "face_jaw",
            0.0,
            -0.020,
            0.006,
            0.030,
            [0.0, 0.3, 1.0],
            0.003
        ),]
    ),
    // ---- P4 M2-b：PERIPHERY 补齐 60 条（耳 16 成对、颊 13、颌 12、颏 9、颈 6、太阳穴 4）。
    // 颊：左右各有 face_cheek_l/r 锚，用 bilateral_lr 系列（同锚点会挂错边）。
    bilateral_lr!(
        "shape_peri_cheek_bone_wide",
        "颧骨外扩",
        "Cheek",
        3,
        Front,
        &["颧骨", "wide"],
        "face_cheek_l",
        "face_cheek_r",
        0.012,
        0.005,
        0.004,
        0.030,
        [1.0, 0.0, 0.0],
        0.004
    ),
    bilateral_lr_proj!(
        "shape_peri_cheek_bone_fwd",
        "颧骨前凸",
        "Cheek",
        3,
        Side,
        &["颧骨", "fwd"],
        "face_cheek_l",
        "face_cheek_r",
        0.008,
        0.008,
        0.008,
        0.030,
        [0.0, 0.0, 1.0],
        0.004
    ),
    bilateral_lr!(
        "shape_peri_cheek_fullness_up",
        "面颊饱满",
        "Cheek",
        3,
        Mixed,
        &["脸颊", "full"],
        "face_cheek_l",
        "face_cheek_r",
        0.010,
        0.0,
        0.006,
        0.035,
        [0.7, 0.0, 1.0],
        0.004
    ),
    bilateral_lr!(
        "shape_peri_cheek_hollow",
        "面颊凹陷",
        "Cheek",
        3,
        Mixed,
        &["脸颊", "hollow"],
        "face_cheek_l",
        "face_cheek_r",
        0.010,
        -0.005,
        0.0,
        0.035,
        [-0.7, 0.0, -1.0],
        0.0035
    ),
    bilateral_lr!(
        "shape_peri_infraorbital_up",
        "眶下上提",
        "Cheek",
        3,
        Front,
        &["眶下", "infraorbital"],
        "face_lid_lower_l",
        "face_lid_lower_r",
        0.0,
        0.0,
        0.002,
        0.025,
        [0.0, 1.0, 0.0],
        0.003
    ),
    bilateral_lr!(
        "shape_peri_buccal_up",
        "颊脂垫",
        "Cheek",
        3,
        Mixed,
        &["颊脂", "buccal"],
        "face_cheek_l",
        "face_cheek_r",
        0.012,
        -0.012,
        0.006,
        0.030,
        [0.6, 0.2, 1.0],
        0.0035
    ),
    bilateral_lr!(
        "shape_peri_zygomatic_arch_out",
        "颧弓外扩",
        "Cheek",
        3,
        Front,
        &["颧弓", "arch"],
        "face_cheek_l",
        "face_cheek_r",
        0.018,
        0.010,
        0.002,
        0.028,
        [1.0, 0.0, 0.0],
        0.004
    ),
    bilateral_lr!(
        "shape_peri_cheek_sag_down",
        "颊部下垂",
        "Cheek",
        3,
        Mixed,
        &["脸颊", "sag", "下垂"],
        "face_cheek_l",
        "face_cheek_r",
        0.010,
        -0.010,
        0.004,
        0.035,
        [0.0, -1.0, 0.4],
        0.004
    ),
    bilateral_lr_proj!(
        "shape_peri_cheek_fwd",
        "面颊前移",
        "Cheek",
        3,
        Side,
        &["脸颊", "fwd"],
        "face_cheek_l",
        "face_cheek_r",
        0.008,
        -0.002,
        0.006,
        0.035,
        [0.0, 0.0, 1.0],
        0.004
    ),
    bilateral_lr!(
        "shape_peri_cheek_lateral_out",
        "面颊外扩",
        "Cheek",
        3,
        Front,
        &["脸颊", "lateral"],
        "face_cheek_l",
        "face_cheek_r",
        0.016,
        -0.004,
        0.002,
        0.032,
        [1.0, 0.0, 0.0],
        0.0035
    ),
    bilateral_lr_proj!(
        "shape_peri_malar_flatten",
        "颧区压平",
        "Cheek",
        3,
        Side,
        &["颧", "flatten"],
        "face_cheek_l",
        "face_cheek_r",
        0.010,
        0.008,
        0.004,
        0.030,
        [0.0, 0.0, -1.0],
        0.0035
    ),
    bilateral_lr!(
        "shape_peri_cheek_lower_full",
        "下颊饱满",
        "Cheek",
        3,
        Mixed,
        &["下颊", "full"],
        "face_cheek_l",
        "face_cheek_r",
        0.010,
        -0.018,
        0.006,
        0.032,
        [0.6, 0.0, 1.0],
        0.0035
    ),
    bilateral_lr!(
        "shape_peri_cheek_upper_full",
        "上颊饱满",
        "Cheek",
        3,
        Mixed,
        &["上颊", "full"],
        "face_cheek_l",
        "face_cheek_r",
        0.010,
        0.006,
        0.006,
        0.032,
        [0.6, 0.0, 1.0],
        0.0035
    ),
    // 颌：中线 face_jaw + 正负横向；下颌角外扩成对。
    bilateral_key!(
        "shape_peri_jaw_width_up",
        "下颌宽度",
        "Jaw",
        3,
        Front,
        &["下颌", "jaw", "width"],
        "face_jaw",
        0.035,
        -0.015,
        0.006,
        0.040,
        [1.0, 0.0, 0.0],
        0.005
    ),
    bilateral_key!(
        "shape_peri_jaw_angle_down",
        "下颌角下旋",
        "Jaw",
        3,
        Rotate,
        &["下颌角", "angle"],
        "face_jaw",
        0.040,
        -0.030,
        0.004,
        0.035,
        [0.0, -1.0, 0.0],
        0.004
    ),
    peri_pair_l!(
        "shape_peri_jaw_corner_out_l",
        "左下颌角外扩",
        "Jaw",
        3,
        Front,
        &["下颌角", "corner"],
        "face_jaw",
        0.048,
        -0.030,
        0.004,
        0.025,
        [1.0, 0.0, 0.0],
        0.004
    ),
    peri_pair_r!(
        "shape_peri_jaw_corner_out_r",
        "右下颌角外扩",
        "Jaw",
        3,
        Front,
        &["下颌角", "corner"],
        4.0
    ),
    bilateral_key!(
        "shape_peri_jaw_ramus_height_up",
        "下颌支高度",
        "Jaw",
        3,
        Front,
        &["下颌支", "ramus"],
        "face_jaw",
        0.038,
        -0.005,
        0.004,
        0.035,
        [0.0, 1.0, 0.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_masseter_up",
        "咬肌隆起",
        "Jaw",
        3,
        Mixed,
        &["咬肌", "masseter"],
        "face_jaw",
        0.042,
        -0.022,
        0.006,
        0.030,
        [0.8, 0.0, 1.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_jawline_straight",
        "下颌线拉直",
        "Jaw",
        3,
        Mixed,
        &["下颌线", "jawline"],
        "face_jaw",
        0.030,
        -0.040,
        0.004,
        0.040,
        [0.0, -1.0, 0.3],
        0.004
    ),
    bilateral_proj!(
        "shape_peri_jaw_forward",
        "下颌前移",
        "Jaw",
        3,
        Side,
        &["下颌", "forward"],
        "face_jaw",
        0.030,
        -0.030,
        0.006,
        0.040,
        [0.0, 0.0, 1.0],
        0.004
    ),
    bilateral_proj!(
        "shape_peri_jaw_back",
        "下颌后缩",
        "Jaw",
        3,
        Side,
        &["下颌", "back"],
        "face_jaw",
        0.030,
        -0.030,
        0.006,
        0.040,
        [0.0, 0.0, -1.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_gonion_width_up",
        "下颌角宽度",
        "Jaw",
        3,
        Front,
        &["下颌角", "gonion"],
        "face_jaw",
        0.045,
        -0.035,
        0.004,
        0.030,
        [1.0, 0.0, 0.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_jaw_slope_up",
        "下颌斜度",
        "Jaw",
        3,
        Rotate,
        &["下颌", "slope"],
        "face_jaw",
        0.035,
        -0.030,
        0.004,
        0.035,
        [0.0, 0.8, 0.6],
        0.0025
    ),
    bilateral_key!(
        "shape_peri_jaw_taper",
        "下颌收窄",
        "Jaw",
        3,
        Front,
        &["下颌", "taper", "V脸"],
        "face_jaw",
        0.025,
        -0.045,
        0.004,
        0.035,
        [-1.0, 0.0, 0.0],
        0.004
    ),
    // 颏：中线为主，颏下饱满为双侧。
    center_key!(
        "shape_peri_chin_point_up",
        "下巴尖上提",
        "Chin",
        3,
        Front,
        &["下巴", "point"],
        "face_jaw",
        0.0,
        -0.050,
        0.008,
        0.025,
        [0.0, 1.0, 0.0],
        0.0035
    ),
    center_key!(
        "shape_peri_chin_height_up",
        "下巴长度",
        "Chin",
        3,
        Front,
        &["下巴", "height"],
        "face_jaw",
        0.0,
        -0.055,
        0.008,
        0.030,
        [0.0, 1.0, 0.0],
        0.004
    ),
    center_key!(
        "shape_peri_chin_projection_out",
        "下巴前凸",
        "Chin",
        3,
        Side,
        &["下巴", "projection"],
        "face_jaw",
        0.0,
        -0.048,
        0.010,
        0.028,
        [0.0, 0.0, 1.0],
        0.004
    ),
    center_key!(
        "shape_peri_chin_cleft",
        "下巴沟",
        "Chin",
        3,
        Mixed,
        &["下巴", "cleft", "沟"],
        "face_jaw",
        0.0,
        -0.040,
        0.010,
        0.015,
        [0.0, 0.0, -1.0],
        0.0025
    ),
    center_key!(
        "shape_peri_chin_dimple",
        "下巴窝",
        "Chin",
        4,
        Mixed,
        &["下巴", "dimple", "窝"],
        "face_jaw",
        0.0,
        -0.042,
        0.010,
        0.010,
        [0.0, 0.0, -1.0],
        0.002
    ),
    bilateral_key!(
        "shape_peri_under_chin_full",
        "颏下饱满",
        "Chin",
        4,
        Side,
        &["颏下", "双下巴"],
        "face_jaw",
        0.015,
        -0.060,
        0.0,
        0.030,
        [0.0, 0.0, 1.0],
        0.0035
    ),
    center_key!(
        "shape_peri_chin_forward",
        "下巴前移",
        "Chin",
        3,
        Side,
        &["下巴", "forward"],
        "face_jaw",
        0.0,
        -0.045,
        0.010,
        0.030,
        [0.0, 0.0, 1.0],
        0.0035
    ),
    center_key!(
        "shape_peri_chin_down",
        "下巴下旋",
        "Chin",
        3,
        Rotate,
        &["下巴", "down"],
        "face_jaw",
        0.0,
        -0.045,
        0.008,
        0.030,
        [0.0, -1.0, 0.0],
        0.0025
    ),
    center_key!(
        "shape_peri_chin_flat",
        "下巴压平",
        "Chin",
        3,
        Side,
        &["下巴", "flat"],
        "face_jaw",
        0.0,
        -0.048,
        0.008,
        0.030,
        [0.0, 0.0, -1.0],
        0.003
    ),
    // 颈：锚在 face_jaw 下方（颈部没有专门面骨）。
    bilateral_key!(
        "shape_peri_neck_width_up",
        "颈宽",
        "Neck",
        3,
        Front,
        &["颈", "neck", "width"],
        "face_jaw",
        0.035,
        -0.080,
        0.0,
        0.050,
        [1.0, 0.0, 0.0],
        0.004
    ),
    center_key!(
        "shape_peri_neck_length_up",
        "颈长",
        "Neck",
        3,
        Front,
        &["颈", "length"],
        "face_jaw",
        0.0,
        -0.075,
        0.0,
        0.050,
        [0.0, 1.0, 0.0],
        0.004
    ),
    bilateral_key!(
        "shape_peri_neck_trapezius_up",
        "斜方肌",
        "Neck",
        3,
        Mixed,
        &["斜方肌", "trapezius"],
        "face_jaw",
        0.045,
        -0.090,
        -0.010,
        0.050,
        [0.5, 0.0, 1.0],
        0.004
    ),
    center_key!(
        "shape_peri_adam_apple",
        "喉结",
        "Neck",
        4,
        Mixed,
        &["喉结", "adam"],
        "face_jaw",
        0.0,
        -0.070,
        0.010,
        0.020,
        [0.0, 0.0, 1.0],
        0.003
    ),
    bilateral_key!(
        "shape_peri_neck_forward",
        "颈部前倾",
        "Neck",
        3,
        Rotate,
        &["颈", "forward"],
        "face_jaw",
        0.030,
        -0.075,
        0.010,
        0.045,
        [0.0, 0.0, 1.0],
        0.003
    ),
    bilateral_key!(
        "shape_peri_neck_back",
        "颈部后仰",
        "Neck",
        3,
        Rotate,
        &["颈", "back"],
        "face_jaw",
        0.030,
        -0.075,
        0.010,
        0.045,
        [0.0, 0.0, -1.0],
        0.003
    ),
    // 太阳穴 4 条。
    bilateral_key!(
        "shape_peri_temple_width_up",
        "太阳穴宽度",
        "Temple",
        3,
        Front,
        &["太阳穴", "temple"],
        "face_root",
        0.055,
        0.045,
        0.010,
        0.028,
        [1.0, 0.0, 0.0],
        0.003
    ),
    bilateral_key!(
        "shape_peri_temple_hollow",
        "太阳穴凹陷",
        "Temple",
        3,
        Front,
        &["太阳穴", "hollow"],
        "face_root",
        0.055,
        0.045,
        0.010,
        0.028,
        [-1.0, 0.0, 0.0],
        0.003
    ),
    bilateral_proj!(
        "shape_peri_temple_forward",
        "太阳穴前移",
        "Temple",
        3,
        Side,
        &["太阳穴", "forward"],
        "face_root",
        0.050,
        0.045,
        0.015,
        0.030,
        [0.0, 0.0, 1.0],
        0.003
    ),
    bilateral_proj!(
        "shape_peri_temple_back",
        "太阳穴后移",
        "Temple",
        3,
        Side,
        &["太阳穴", "back"],
        "face_root",
        0.050,
        0.045,
        0.015,
        0.030,
        [0.0, 0.0, -1.0],
        0.003
    ),
    // 耳：8 对（左键有场，右键镜像）。
    peri_pair_l!(
        "shape_peri_ear_height_l",
        "左耳高度",
        "Ear",
        3,
        Front,
        &["耳", "height"],
        "face_ear_l",
        0.0,
        0.0,
        0.0,
        0.030,
        [0.0, 1.0, 0.0],
        0.004
    ),
    peri_pair_r!(
        "shape_peri_ear_height_r",
        "右耳高度",
        "Ear",
        3,
        Front,
        &["耳", "height"],
        4.0
    ),
    peri_pair_l!(
        "shape_peri_ear_width_l",
        "左耳宽度",
        "Ear",
        3,
        Front,
        &["耳", "width"],
        "face_ear_l",
        0.0,
        0.0,
        0.0,
        0.030,
        [1.0, 0.0, 0.0],
        0.004
    ),
    peri_pair_r!(
        "shape_peri_ear_width_r",
        "右耳宽度",
        "Ear",
        3,
        Front,
        &["耳", "width"],
        4.0
    ),
    peri_pair_l!(
        "shape_peri_ear_lobe_size_l",
        "左耳垂大小",
        "Ear",
        3,
        Front,
        &["耳垂", "lobe"],
        "face_ear_l",
        0.0,
        -0.015,
        0.0,
        0.020,
        [0.0, 1.0, 0.0],
        0.003
    ),
    peri_pair_r!(
        "shape_peri_ear_lobe_size_r",
        "右耳垂大小",
        "Ear",
        3,
        Front,
        &["耳垂", "lobe"],
        3.0
    ),
    peri_pair_l!(
        "shape_peri_ear_lobe_attach_l",
        "左耳垂附着",
        "Ear",
        3,
        Front,
        &["耳垂", "attach"],
        "face_ear_l",
        0.0,
        -0.015,
        0.0,
        0.020,
        [0.0, 1.0, 0.0],
        0.003
    ),
    peri_pair_r!(
        "shape_peri_ear_lobe_attach_r",
        "右耳垂附着",
        "Ear",
        3,
        Front,
        &["耳垂", "attach"],
        3.0
    ),
    peri_pair_l!(
        "shape_peri_ear_helix_curl_l",
        "左耳轮卷曲",
        "Ear",
        3,
        Mixed,
        &["耳轮", "helix"],
        "face_ear_l",
        0.0,
        0.008,
        0.004,
        0.025,
        [0.5, 0.0, 1.0],
        0.0035
    ),
    peri_pair_r!(
        "shape_peri_ear_helix_curl_r",
        "右耳轮卷曲",
        "Ear",
        3,
        Mixed,
        &["耳轮", "helix"],
        3.5
    ),
    peri_pair_l!(
        "shape_peri_ear_antihelix_l",
        "左对耳轮",
        "Ear",
        3,
        Mixed,
        &["对耳轮", "antihelix"],
        "face_ear_l",
        0.0,
        0.002,
        0.004,
        0.020,
        [0.5, 0.0, 1.0],
        0.0035
    ),
    peri_pair_r!(
        "shape_peri_ear_antihelix_r",
        "右对耳轮",
        "Ear",
        3,
        Mixed,
        &["对耳轮", "antihelix"],
        3.5
    ),
    peri_pair_l!(
        "shape_peri_ear_concha_depth_l",
        "左耳甲深度",
        "Ear",
        3,
        Side,
        &["耳甲", "concha"],
        "face_ear_l",
        0.0,
        0.0,
        0.0,
        0.020,
        [0.0, 0.0, -1.0],
        0.0035
    ),
    peri_pair_r!(
        "shape_peri_ear_concha_depth_r",
        "右耳甲深度",
        "Ear",
        3,
        Side,
        &["耳甲", "concha"],
        3.5
    ),
    peri_pair_l!(
        "shape_peri_ear_tragus_l",
        "左耳屏",
        "Ear",
        3,
        Front,
        &["耳屏", "tragus"],
        "face_ear_l",
        0.0,
        -0.006,
        0.002,
        0.015,
        [1.0, 0.0, 0.0],
        0.0025
    ),
    peri_pair_r!(
        "shape_peri_ear_tragus_r",
        "右耳屏",
        "Ear",
        3,
        Front,
        &["耳屏", "tragus"],
        2.5
    ),
    // ---- P4 M2-c：FEATURES 补齐 105 条（眉 10 / 眼 28 / 鼻 32 / 口 22 / 睑 8 / 眶下 6）。
    // 眉（5 对）
    feat_pair_l!(
        "shape_feat_brow_arch_pos_l",
        "左眉峰位置",
        "Brow",
        Front,
        &["眉峰", "arch"],
        3.0,
        &[LobeSpec::new(
            "face_brow_l",
            0.008,
            0.002,
            0.001,
            0.012,
            [1.0, 0.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_brow_arch_pos_r",
        "右眉峰位置",
        "Brow",
        Front,
        &["眉峰", "arch"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_brow_thickness_l",
        "左眉粗细",
        "Brow",
        Front,
        &["眉", "thickness"],
        3.0,
        &[LobeSpec::new(
            "face_brow_l",
            0.0,
            0.002,
            0.001,
            0.012,
            [0.0, 1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_brow_thickness_r",
        "右眉粗细",
        "Brow",
        Front,
        &["眉", "thickness"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_brow_tail_length_l",
        "左眉尾长度",
        "Brow",
        Front,
        &["眉尾", "tail"],
        3.0,
        &[LobeSpec::new(
            "face_brow_l",
            0.018,
            0.002,
            0.0,
            0.012,
            [1.0, 0.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_brow_tail_length_r",
        "右眉尾长度",
        "Brow",
        Front,
        &["眉尾", "tail"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_brow_head_width_l",
        "左眉头宽度",
        "Brow",
        Front,
        &["眉头", "head"],
        2.5,
        &[LobeSpec::new(
            "face_brow_l",
            -0.006,
            0.0,
            0.001,
            0.010,
            [-1.0, 0.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_brow_head_width_r",
        "右眉头宽度",
        "Brow",
        Front,
        &["眉头", "head"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_brow_tilt_l",
        "左眉倾斜",
        "Brow",
        Rotate,
        &["眉", "tilt"],
        2.5,
        &[LobeSpec::new(
            "face_brow_l",
            0.010,
            0.0,
            0.001,
            0.014,
            [0.0, 1.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_brow_tilt_r",
        "右眉倾斜",
        "Brow",
        Rotate,
        &["眉", "tilt"],
        2.5
    ),
    // 眼（13 对 + 2 双侧）
    feat_pair_l!(
        "shape_feat_eye_canthus_inner_l",
        "左内眼角",
        "Eye",
        Front,
        &["内眼角", "canthus"],
        2.5,
        &[LobeSpec::new(
            "face_eye_l",
            -0.010,
            0.0,
            0.001,
            0.008,
            [1.0, 0.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_canthus_inner_r",
        "右内眼角",
        "Eye",
        Front,
        &["内眼角", "canthus"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_eye_upper_lid_height_l",
        "左上睑高度",
        "Eye",
        Front,
        &["上睑", "lid"],
        3.0,
        &[LobeSpec::new(
            "face_lid_upper_l",
            0.0,
            0.006,
            0.001,
            0.010,
            [0.0, 1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_upper_lid_height_r",
        "右上睑高度",
        "Eye",
        Front,
        &["上睑", "lid"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_upper_lid_crease_l",
        "左上睑褶",
        "Eye",
        Front,
        &["双眼皮", "crease"],
        3.0,
        &[LobeSpec::new(
            "face_lid_upper_l",
            0.0,
            0.004,
            0.001,
            0.010,
            [0.0, 1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_upper_lid_crease_r",
        "右上睑褶",
        "Eye",
        Front,
        &["双眼皮", "crease"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_sclera_show_l",
        "左巩膜显露",
        "Eye",
        Front,
        &["眼白", "sclera"],
        2.5,
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            -0.006,
            0.001,
            0.010,
            [0.0, -1.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_sclera_show_r",
        "右巩膜显露",
        "Eye",
        Front,
        &["眼白", "sclera"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_eye_eyeball_protrusion_l",
        "左眼球突出",
        "Eye",
        Side,
        &["眼球", "protrusion"],
        3.0,
        &[LobeSpec::projected(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.012,
            [0.0, 0.0, 1.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_eyeball_protrusion_r",
        "右眼球突出",
        "Eye",
        Side,
        &["眼球", "protrusion"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_lateral_canthal_l",
        "左外眦",
        "Eye",
        Front,
        &["外眦", "canthus"],
        2.5,
        &[LobeSpec::new(
            "face_eye_l",
            0.012,
            0.0,
            0.001,
            0.008,
            [1.0, 0.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_lateral_canthal_r",
        "右外眦",
        "Eye",
        Front,
        &["外眦", "canthus"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_eye_upper_lid_hood_l",
        "左上睑遮盖",
        "Eye",
        Front,
        &["上睑下垂", "hood"],
        3.0,
        &[LobeSpec::new(
            "face_lid_upper_l",
            0.0,
            -0.002,
            0.001,
            0.011,
            [0.0, -1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_upper_lid_hood_r",
        "右上睑遮盖",
        "Eye",
        Front,
        &["上睑下垂", "hood"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_roundness_l",
        "左眼圆度",
        "Eye",
        Front,
        &["眼裂", "round"],
        3.0,
        &[
            LobeSpec::new(
                "face_eye_l",
                0.0,
                0.005,
                0.001,
                0.010,
                [0.0, 1.0, 0.0],
                0.003
            ),
            LobeSpec::new(
                "face_eye_l",
                0.0,
                -0.005,
                0.001,
                0.010,
                [0.0, -1.0, 0.0],
                0.002
            ),
        ]
    ),
    feat_pair_r!(
        "shape_feat_eye_roundness_r",
        "右眼圆度",
        "Eye",
        Front,
        &["眼裂", "round"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_lower_lid_tension_l",
        "左下睑张力",
        "Eye",
        Front,
        &["下睑", "tension"],
        2.5,
        &[LobeSpec::new(
            "face_lid_lower_l",
            0.0,
            0.0,
            0.001,
            0.010,
            [0.0, 1.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_lower_lid_tension_r",
        "右下睑张力",
        "Eye",
        Front,
        &["下睑", "tension"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_eye_outer_corner_droop_l",
        "左外角下垂",
        "Eye",
        Front,
        &["外眼角", "droop"],
        2.5,
        &[LobeSpec::new(
            "face_eye_l",
            0.014,
            0.0,
            0.001,
            0.010,
            [0.0, -1.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_outer_corner_droop_r",
        "右外角下垂",
        "Eye",
        Front,
        &["外眼角", "droop"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_eye_eyeball_scale_l",
        "左眼球大小",
        "Eye",
        Scale,
        &["眼球", "scale"],
        3.0,
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.012,
            [1.0, 0.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_eyeball_scale_r",
        "右眼球大小",
        "Eye",
        Scale,
        &["眼球", "scale"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_vertical_pos_l",
        "左眼垂直位",
        "Eye",
        Front,
        &["眼位", "vertical"],
        3.0,
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.014,
            [0.0, 1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_vertical_pos_r",
        "右眼垂直位",
        "Eye",
        Front,
        &["眼位", "vertical"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eye_horizontal_pos_l",
        "左眼水平位",
        "Eye",
        Front,
        &["眼位", "horizontal"],
        3.0,
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.014,
            [1.0, 0.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eye_horizontal_pos_r",
        "右眼水平位",
        "Eye",
        Front,
        &["眼位", "horizontal"],
        3.0
    ),
    feat_bilateral_lr!(
        "shape_feat_eye_spacing",
        "眼距",
        "Eye",
        Front,
        &["眼距", "spacing"],
        3.0,
        "face_eye_l",
        "face_eye_r",
        0.004,
        0.0,
        0.002,
        0.014,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_bilateral_lr!(
        "shape_feat_eye_socket_depth",
        "眼窝深度",
        "Eye",
        Side,
        &["眼窝", "socket"],
        3.0,
        "face_eye_l",
        "face_eye_r",
        0.0,
        0.0,
        0.004,
        0.016,
        [0.0, 0.0, -1.0],
        0.003
    ),
    // 鼻（中心/双侧 30 + 鼻孔形状 1 对 + 鼻扭 2 中心）
    feat_center!(
        "shape_feat_nose_bridge_height_up",
        "鼻梁高度",
        "Nose",
        Front,
        &["鼻梁", "bridge"],
        4.0,
        "face_nose",
        0.0,
        0.008,
        0.006,
        0.012,
        [0.0, 1.0, 0.0],
        0.004
    ),
    feat_bilateral!(
        "shape_feat_nose_bridge_width_up",
        "鼻梁宽度",
        "Nose",
        Front,
        &["鼻梁", "width"],
        3.0,
        "face_nose",
        0.008,
        0.008,
        0.006,
        0.010,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_center!(
        "shape_feat_nose_bridge_depth_up",
        "鼻梁前凸",
        "Nose",
        Side,
        &["鼻梁", "depth"],
        4.0,
        "face_nose",
        0.0,
        0.008,
        0.006,
        0.012,
        [0.0, 0.0, 1.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_root_height_up",
        "鼻根高度",
        "Nose",
        Front,
        &["鼻根", "root"],
        3.0,
        "face_nose",
        0.0,
        0.014,
        0.004,
        0.010,
        [0.0, 1.0, 0.0],
        0.003
    ),
    feat_bilateral!(
        "shape_feat_nose_root_width_up",
        "鼻根宽度",
        "Nose",
        Front,
        &["鼻根", "width"],
        3.0,
        "face_nose",
        0.008,
        0.014,
        0.004,
        0.010,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_bilateral!(
        "shape_feat_nose_dorsum_width_up",
        "鼻背宽度",
        "Nose",
        Front,
        &["鼻背", "dorsum"],
        3.0,
        "face_nose",
        0.008,
        0.002,
        0.006,
        0.010,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_center!(
        "shape_feat_nose_dorsum_depth_up",
        "鼻背前凸",
        "Nose",
        Side,
        &["鼻背", "dorsum"],
        4.0,
        "face_nose",
        0.0,
        0.002,
        0.006,
        0.010,
        [0.0, 0.0, 1.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_hump",
        "鼻梁驼峰",
        "Nose",
        Side,
        &["驼峰", "hump"],
        4.0,
        "face_nose",
        0.0,
        0.004,
        0.008,
        0.012,
        [0.0, 0.0, 1.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_tip_height_up",
        "鼻尖高度",
        "Nose",
        Front,
        &["鼻尖", "height"],
        4.0,
        "face_nose",
        0.0,
        -0.012,
        0.008,
        0.012,
        [0.0, 1.0, 0.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_tip_projection_out",
        "鼻尖前凸",
        "Nose",
        Side,
        &["鼻尖", "projection"],
        4.0,
        "face_nose",
        0.0,
        -0.012,
        0.008,
        0.012,
        [0.0, 0.0, 1.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_tip_rotate_up",
        "鼻尖上旋",
        "Nose",
        Rotate,
        &["鼻尖", "rotate"],
        2.5,
        "face_nose",
        0.0,
        -0.012,
        0.006,
        0.012,
        [0.0, 1.0, 0.0],
        0.0025
    ),
    feat_center!(
        "shape_feat_nose_tip_rotate_down",
        "鼻尖下旋",
        "Nose",
        Rotate,
        &["鼻尖", "rotate"],
        2.5,
        "face_nose",
        0.0,
        -0.012,
        0.006,
        0.012,
        [0.0, -1.0, 0.0],
        0.0025
    ),
    feat_bilateral!(
        "shape_feat_nose_tip_width_up",
        "鼻尖宽度",
        "Nose",
        Front,
        &["鼻尖", "width"],
        3.0,
        "face_nose",
        0.008,
        -0.012,
        0.006,
        0.010,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_center!(
        "shape_feat_nose_tip_length_up",
        "鼻尖长度",
        "Nose",
        Side,
        &["鼻尖", "length"],
        3.0,
        "face_nose",
        0.0,
        -0.012,
        0.008,
        0.012,
        [0.0, 0.0, 1.0],
        0.003
    ),
    feat_center!(
        "shape_feat_nose_columella_height_up",
        "鼻小柱高度",
        "Nose",
        Front,
        &["鼻小柱", "columella"],
        3.0,
        "face_nose",
        0.0,
        -0.016,
        0.008,
        0.008,
        [0.0, 1.0, 0.0],
        0.003
    ),
    feat_bilateral!(
        "shape_feat_nose_columella_width_up",
        "鼻小柱宽度",
        "Nose",
        Front,
        &["鼻小柱", "columella"],
        3.5,
        "face_nose",
        0.004,
        -0.016,
        0.008,
        0.008,
        [1.0, 0.0, 0.0],
        0.0035
    ),
    feat_center!(
        "shape_feat_nose_septum_show",
        "鼻中隔显露",
        "Nose",
        Front,
        &["鼻中隔", "septum"],
        2.0,
        "face_nose",
        0.0,
        -0.018,
        0.006,
        0.008,
        [0.0, -1.0, 0.0],
        0.002
    ),
    feat_center!(
        "shape_feat_nose_nasolabial_angle",
        "鼻唇角",
        "Nose",
        Rotate,
        &["鼻唇角", "angle"],
        2.5,
        "face_nose",
        0.0,
        -0.018,
        0.006,
        0.010,
        [0.0, 1.0, 0.0],
        0.0025
    ),
    feat_center!(
        "shape_feat_nose_deviation_l",
        "鼻偏斜",
        "Nose",
        Front,
        &["鼻", "偏斜"],
        3.5,
        "face_nose",
        -0.004,
        0.0,
        0.006,
        0.012,
        [-1.0, 0.0, 0.0],
        0.0035
    ),
    feat_center!(
        "shape_feat_nose_saddle",
        "鞍鼻",
        "Nose",
        Side,
        &["鞍鼻", "saddle"],
        4.0,
        "face_nose",
        0.0,
        0.004,
        0.006,
        0.012,
        [0.0, 0.0, -1.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_tip_droop",
        "鼻尖下垂",
        "Nose",
        Side,
        &["鼻尖", "droop"],
        3.0,
        "face_nose",
        0.0,
        -0.012,
        0.006,
        0.012,
        [0.0, 0.0, -1.0],
        0.003
    ),
    feat_center!(
        "shape_feat_nose_bridge_curve",
        "鼻梁弧度",
        "Nose",
        Side,
        &["鼻梁", "curve"],
        3.0,
        "face_nose",
        0.0,
        0.004,
        0.006,
        0.020,
        [0.0, 0.0, 1.0],
        0.003
    ),
    feat_bilateral!(
        "shape_feat_nose_base_width_up",
        "鼻底宽度",
        "Nose",
        Front,
        &["鼻底", "base"],
        4.0,
        "face_nose",
        0.012,
        -0.016,
        0.006,
        0.010,
        [1.0, 0.0, 0.0],
        0.004
    ),
    feat_center!(
        "shape_feat_nose_length_up",
        "鼻长度",
        "Nose",
        Front,
        &["鼻", "length"],
        4.0,
        "face_nose",
        0.0,
        0.0,
        0.006,
        0.030,
        [0.0, 1.0, 0.0],
        0.004
    ),
    feat_bilateral!(
        "shape_feat_nose_scale",
        "鼻整体缩放",
        "Nose",
        Scale,
        &["鼻", "scale"],
        5.0,
        "face_nose",
        0.010,
        0.0,
        0.006,
        0.016,
        [1.0, 0.0, 0.0],
        0.005
    ),
    feat_center!(
        "shape_feat_nose_twist_l",
        "鼻左扭",
        "Nose",
        Front,
        &["鼻", "扭转"],
        3.5,
        "face_nose",
        -0.006,
        -0.004,
        0.006,
        0.012,
        [-1.0, 0.0, 0.0],
        0.0035
    ),
    feat_center!(
        "shape_feat_nose_twist_r",
        "鼻右扭",
        "Nose",
        Front,
        &["鼻", "扭转"],
        3.5,
        "face_nose",
        0.006,
        -0.004,
        0.006,
        0.012,
        [1.0, 0.0, 0.0],
        0.0035
    ),
    feat_center!(
        "shape_feat_nostril_visibility",
        "鼻孔显露",
        "Nose",
        Side,
        &["鼻孔", "visibility"],
        3.0,
        "face_nose",
        0.0,
        -0.016,
        0.006,
        0.012,
        [0.0, 0.0, 1.0],
        0.003
    ),
    feat_center!(
        "shape_feat_nose_root_depth",
        "鼻根深度",
        "Nose",
        Side,
        &["鼻根", "depth"],
        3.5,
        "face_nose",
        0.0,
        0.014,
        0.004,
        0.012,
        [0.0, 0.0, 1.0],
        0.0035
    ),
    feat_pair_l!(
        "shape_feat_nostril_shape_l",
        "左鼻孔形状",
        "Nose",
        Front,
        &["鼻孔", "shape"],
        3.0,
        &[LobeSpec::new(
            "face_nose",
            -0.010,
            -0.016,
            0.006,
            0.008,
            [0.0, -1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_nostril_shape_r",
        "右鼻孔形状",
        "Nose",
        Front,
        &["鼻孔", "shape"],
        3.0
    ),
    // 口（对 3 对 + 中心/双侧 16）
    feat_bilateral_lr!(
        "shape_feat_lower_lip_thickness_up",
        "下唇厚度",
        "Mouth",
        Front,
        &["下唇", "thickness"],
        3.0,
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.0,
        0.002,
        0.004,
        0.010,
        [0.0, 1.0, 0.0],
        0.003
    ),
    feat_bilateral_lr!(
        "shape_feat_lip_vermilion_border",
        "唇红缘",
        "Mouth",
        Mixed,
        &["唇红缘", "vermilion"],
        2.0,
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.0,
        0.0,
        0.004,
        0.012,
        [0.0, 0.0, 1.0],
        0.002
    ),
    feat_center!(
        "shape_feat_lip_cupid_bow_up",
        "唇珠",
        "Mouth",
        Front,
        &["唇珠", "cupid"],
        3.0,
        "face_lip_upper_l",
        0.0,
        0.004,
        0.004,
        0.010,
        [0.0, 1.0, 0.0],
        0.003
    ),
    feat_bilateral!(
        "shape_feat_lip_cupid_bow_width",
        "唇珠宽度",
        "Mouth",
        Front,
        &["唇珠", "width"],
        3.0,
        "face_lip_upper_l",
        0.006,
        0.003,
        0.004,
        0.009,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_bilateral!(
        "shape_feat_lip_philtrum_width_up",
        "人中宽度",
        "Mouth",
        Front,
        &["人中", "philtrum"],
        3.0,
        "face_lip_upper_l",
        0.006,
        0.012,
        0.004,
        0.010,
        [1.0, 0.0, 0.0],
        0.003
    ),
    feat_center!(
        "shape_feat_lip_philtrum_depth_up",
        "人中深度",
        "Mouth",
        Side,
        &["人中", "depth"],
        3.0,
        "face_lip_upper_l",
        0.0,
        0.012,
        0.004,
        0.008,
        [0.0, 0.0, -1.0],
        0.003
    ),
    feat_center!(
        "shape_feat_lip_philtrum_length_up",
        "人中长度",
        "Mouth",
        Front,
        &["人中", "length"],
        3.0,
        "face_lip_upper_l",
        0.0,
        0.014,
        0.004,
        0.009,
        [0.0, 1.0, 0.0],
        0.003
    ),
    feat_bilateral_lr!(
        "shape_feat_mouth_protrusion_out",
        "嘴前凸",
        "Mouth",
        Side,
        &["嘴", "protrusion"],
        4.0,
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.0,
        0.004,
        0.006,
        0.014,
        [0.0, 0.0, 1.0],
        0.004
    ),
    feat_center!(
        "shape_feat_upper_lip_length_up",
        "上唇长度",
        "Mouth",
        Front,
        &["上唇", "length"],
        3.0,
        "face_lip_upper_l",
        0.0,
        0.004,
        0.004,
        0.012,
        [0.0, 1.0, 0.0],
        0.003
    ),
    feat_center!(
        "shape_feat_lower_lip_length_up",
        "下唇长度",
        "Mouth",
        Front,
        &["下唇", "length"],
        3.0,
        "face_lip_lower_l",
        0.0,
        -0.004,
        0.004,
        0.012,
        [0.0, -1.0, 0.0],
        0.003
    ),
    feat_bilateral_lr!(
        "shape_feat_mouth_angle_up",
        "嘴角上扬",
        "Mouth",
        Rotate,
        &["嘴角", "smile"],
        2.5,
        "face_lip_corner_l",
        "face_lip_corner_r",
        0.0,
        0.0,
        0.004,
        0.014,
        [0.0, 1.0, 0.0],
        0.0025
    ),
    feat_bilateral_lr!(
        "shape_feat_lip_pout",
        "嘟嘴",
        "Mouth",
        Side,
        &["嘟嘴", "pout"],
        4.0,
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.0,
        0.002,
        0.006,
        0.014,
        [0.0, 0.0, 1.0],
        0.004
    ),
    feat_pair_l!(
        "shape_feat_lip_tilt_l",
        "左唇倾斜",
        "Mouth",
        Rotate,
        &["唇", "tilt"],
        2.5,
        &[LobeSpec::new(
            "face_lip_corner_l",
            0.0,
            0.0,
            0.002,
            0.014,
            [0.0, 1.0, 0.0],
            0.0025
        )]
    ),
    feat_pair_r!(
        "shape_feat_lip_tilt_r",
        "右唇倾斜",
        "Mouth",
        Rotate,
        &["唇", "tilt"],
        2.5
    ),
    feat_pair_l!(
        "shape_feat_lip_smile_line_l",
        "左笑纹",
        "Mouth",
        Side,
        &["笑纹", "smile"],
        3.0,
        &[LobeSpec::new(
            "face_lip_corner_l",
            0.010,
            0.010,
            0.004,
            0.010,
            [0.0, 0.0, -1.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_lip_smile_line_r",
        "右笑纹",
        "Mouth",
        Side,
        &["笑纹", "smile"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_mouth_asym_l",
        "左侧嘴型",
        "Mouth",
        Front,
        &["嘴型", "asym"],
        3.0,
        &[LobeSpec::new(
            "face_lip_corner_l",
            0.0,
            0.0,
            0.002,
            0.014,
            [1.0, 0.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_mouth_asym_r",
        "右侧嘴型",
        "Mouth",
        Front,
        &["嘴型", "asym"],
        3.0
    ),
    feat_bilateral_lr!(
        "shape_feat_upper_lip_curl",
        "上唇卷曲",
        "Mouth",
        Mixed,
        &["上唇", "curl"],
        3.0,
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.0,
        0.002,
        0.004,
        0.010,
        [0.0, 0.0, 1.0],
        0.003
    ),
    feat_bilateral_lr!(
        "shape_feat_lower_lip_curl",
        "下唇卷曲",
        "Mouth",
        Mixed,
        &["下唇", "curl"],
        3.0,
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.0,
        0.0,
        0.004,
        0.010,
        [0.0, 0.0, 1.0],
        0.003
    ),
    feat_bilateral_lr!(
        "shape_feat_mouth_depth",
        "口裂深度",
        "Mouth",
        Side,
        &["口裂", "depth"],
        3.5,
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.0,
        0.0,
        0.004,
        0.012,
        [0.0, 0.0, -1.0],
        0.0035
    ),
    feat_bilateral_lr!(
        "shape_feat_lip_line",
        "唇线起伏",
        "Mouth",
        Front,
        &["唇线", "line"],
        2.0,
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.0,
        0.0,
        0.004,
        0.012,
        [0.0, 1.0, 0.0],
        0.002
    ),
    // 眼睑（4 对）
    feat_pair_l!(
        "shape_feat_eyelid_hooding_l",
        "左眼睑遮盖",
        "Eyelid",
        Front,
        &["眼睑", "hooding"],
        3.0,
        &[LobeSpec::new(
            "face_lid_upper_l",
            0.0,
            -0.002,
            0.001,
            0.011,
            [0.0, -1.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eyelid_hooding_r",
        "右眼睑遮盖",
        "Eyelid",
        Front,
        &["眼睑", "hooding"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eyelid_thickness_l",
        "左眼睑厚度",
        "Eyelid",
        Mixed,
        &["眼睑", "thickness"],
        3.0,
        &[LobeSpec::new(
            "face_lid_upper_l",
            0.0,
            0.0,
            0.002,
            0.010,
            [0.0, 0.0, 1.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eyelid_thickness_r",
        "右眼睑厚度",
        "Eyelid",
        Mixed,
        &["眼睑", "thickness"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eyelid_crease_depth_l",
        "左睑褶深度",
        "Eyelid",
        Side,
        &["睑褶", "crease"],
        3.0,
        &[LobeSpec::projected(
            "face_lid_upper_l",
            0.0,
            0.002,
            0.001,
            0.010,
            [0.0, 0.0, -1.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eyelid_crease_depth_r",
        "右睑褶深度",
        "Eyelid",
        Side,
        &["睑褶", "crease"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_eyelid_outer_extension_l",
        "左外睑延长",
        "Eyelid",
        Front,
        &["外睑", "extension"],
        3.0,
        &[LobeSpec::new(
            "face_eye_l",
            0.014,
            0.0,
            0.001,
            0.010,
            [1.0, 0.0, 0.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_eyelid_outer_extension_r",
        "右外睑延长",
        "Eyelid",
        Front,
        &["外睑", "extension"],
        3.0
    ),
    // 眶下（3 对）
    feat_pair_l!(
        "shape_feat_under_eye_bag_l",
        "左眼袋",
        "UnderEye",
        Mixed,
        &["眼袋", "bag"],
        4.0,
        &[LobeSpec::new(
            "face_lid_lower_l",
            0.0,
            -0.006,
            0.002,
            0.012,
            [0.0, -1.0, 0.4],
            0.004
        )]
    ),
    feat_pair_r!(
        "shape_feat_under_eye_bag_r",
        "右眼袋",
        "UnderEye",
        Mixed,
        &["眼袋", "bag"],
        4.0
    ),
    feat_pair_l!(
        "shape_feat_tear_trough_l",
        "左泪沟",
        "UnderEye",
        Side,
        &["泪沟", "trough"],
        3.0,
        &[LobeSpec::projected(
            "face_lid_lower_l",
            0.0,
            -0.002,
            0.002,
            0.010,
            [0.0, 0.0, -1.0],
            0.003
        )]
    ),
    feat_pair_r!(
        "shape_feat_tear_trough_r",
        "右泪沟",
        "UnderEye",
        Side,
        &["泪沟", "trough"],
        3.0
    ),
    feat_pair_l!(
        "shape_feat_under_eye_fullness_l",
        "左眶下饱满",
        "UnderEye",
        Mixed,
        &["眶下", "fullness"],
        4.0,
        &[LobeSpec::new(
            "face_lid_lower_l",
            0.0,
            -0.004,
            0.002,
            0.012,
            [0.3, 0.0, 1.0],
            0.004
        )]
    ),
    feat_pair_r!(
        "shape_feat_under_eye_fullness_r",
        "右眶下饱满",
        "UnderEye",
        Mixed,
        &["眶下", "fullness"],
        4.0
    ),
    // ---- P4 M2-d：部件域目录补齐 22 条（牙弓/牙龈/间隙/覆咬合/拥挤 + 侧切牙 + 角膜 + 舌 6）。
    part_bilateral!(
        "shape_part_teeth_upper_arch_width",
        "上牙弓宽度",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙弓", "arch"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.018,
        -0.004,
        0.008,
        0.010,
        [1.0, 0.0, 0.0],
        0.004
    ),
    part_bilateral!(
        "shape_part_teeth_upper_arch_depth",
        "上牙弓深度",
        "Teeth",
        Side,
        PartTarget::Teeth,
        &["牙弓", "depth"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.014,
        -0.004,
        0.008,
        0.010,
        [0.0, 0.0, 1.0],
        0.004
    ),
    part_bilateral!(
        "shape_part_teeth_lower_arch_width",
        "下牙弓宽度",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙弓", "arch"],
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.018,
        0.002,
        0.008,
        0.010,
        [1.0, 0.0, 0.0],
        0.004
    ),
    part_bilateral!(
        "shape_part_teeth_lower_arch_depth",
        "下牙弓深度",
        "Teeth",
        Side,
        PartTarget::Teeth,
        &["牙弓", "depth"],
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.014,
        0.002,
        0.008,
        0.010,
        [0.0, 0.0, 1.0],
        0.004
    ),
    part_bilateral!(
        "shape_part_teeth_upper_gum_show",
        "上牙龈显露",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙龈", "gum"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.010,
        0.006,
        0.006,
        0.010,
        [0.0, 1.0, 0.0],
        0.003
    ),
    part_bilateral!(
        "shape_part_teeth_lower_gum_show",
        "下牙龈显露",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙龈", "gum"],
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.010,
        -0.006,
        0.006,
        0.010,
        [0.0, -1.0, 0.0],
        0.003
    ),
    part_bilateral!(
        "shape_part_teeth_gap_upper",
        "上牙间隙",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "gap"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.004,
        -0.004,
        0.010,
        0.008,
        [0.0, 1.0, 0.0],
        0.002
    ),
    part_bilateral!(
        "shape_part_teeth_gap_lower",
        "下牙间隙",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "gap"],
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.004,
        0.002,
        0.010,
        0.008,
        [0.0, -1.0, 0.0],
        0.002
    ),
    part_bilateral!(
        "shape_part_teeth_overjet",
        "上前突",
        "Teeth",
        Side,
        PartTarget::Teeth,
        &["咬合", "overjet"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.008,
        -0.002,
        0.008,
        0.010,
        [0.0, 0.0, 1.0],
        0.003
    ),
    part_bilateral!(
        "shape_part_teeth_overbite",
        "上覆咬合",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["咬合", "overbite"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.008,
        -0.002,
        0.008,
        0.010,
        [0.0, -1.0, 0.0],
        0.003
    ),
    part_bilateral!(
        "shape_part_teeth_crowding_upper",
        "上牙拥挤",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "crowding"],
        "face_lip_upper_l",
        "face_lip_upper_r",
        0.012,
        -0.004,
        0.008,
        0.010,
        [1.0, 0.0, 0.0],
        0.0036
    ),
    part_bilateral!(
        "shape_part_teeth_crowding_lower",
        "下牙拥挤",
        "Teeth",
        Front,
        PartTarget::Teeth,
        &["牙", "crowding"],
        "face_lip_lower_l",
        "face_lip_lower_r",
        0.012,
        0.002,
        0.008,
        0.010,
        [1.0, 0.0, 0.0],
        0.003
    ),
    part_pair!(
        "shape_part_teeth_upper_lateral_size_l",
        "shape_part_teeth_upper_lateral_size_r",
        "左上侧切牙大小",
        "右上侧切牙大小",
        "Teeth",
        Scale,
        PartTarget::Teeth,
        &["侧切牙", "lateral"],
        &[LobeSpec::new(
            "face_lip_upper_l",
            0.010,
            -0.004,
            0.008,
            0.008,
            [0.0, 0.0, 1.0],
            0.003
        )]
    ),
    part_pair!(
        "shape_part_eyeball_cornea_bulge_l",
        "shape_part_eyeball_cornea_bulge_r",
        "左角膜隆起",
        "右角膜隆起",
        "Eyeball",
        Side,
        PartTarget::Eyeball,
        &["角膜", "cornea"],
        &[LobeSpec::new(
            "face_eye_l",
            0.0,
            0.0,
            0.002,
            0.010,
            [0.0, 0.0, 1.0],
            0.0025
        )]
    ),
    part_bilateral!(
        "shape_part_tongue_width",
        "舌宽",
        "Tongue",
        Front,
        PartTarget::Tongue,
        &["舌", "tongue"],
        "face_tongue_01",
        "face_tongue_01",
        0.008,
        0.0,
        0.004,
        0.010,
        [1.0, 0.0, 0.0],
        0.004
    ),
    part_bilateral!(
        "shape_part_tongue_length",
        "舌长",
        "Tongue",
        Side,
        PartTarget::Tongue,
        &["舌", "tongue"],
        "face_tongue_01",
        "face_tongue_01",
        0.006,
        0.0,
        0.004,
        0.012,
        [0.0, 0.0, 1.0],
        0.004
    ),
    part_bilateral!(
        "shape_part_tongue_thickness",
        "舌厚",
        "Tongue",
        Front,
        PartTarget::Tongue,
        &["舌", "tongue"],
        "face_tongue_01",
        "face_tongue_01",
        0.006,
        0.002,
        0.004,
        0.010,
        [0.0, 1.0, 0.0],
        0.004
    ),
    part_center!(
        "shape_part_tongue_tip_up",
        "舌尖上抬",
        "Tongue",
        Front,
        PartTarget::Tongue,
        &["舌尖", "tip"],
        "face_tongue_02",
        0.0,
        0.002,
        0.004,
        0.008,
        [0.0, 1.0, 0.0],
        0.004
    ),
    part_center!(
        "shape_part_tongue_groove",
        "舌中沟",
        "Tongue",
        Side,
        PartTarget::Tongue,
        &["舌", "groove"],
        "face_tongue_01",
        0.0,
        0.004,
        0.004,
        0.008,
        [0.0, 0.0, -1.0],
        0.003
    ),
    part_bilateral!(
        "shape_part_tongue_position",
        "舌位置",
        "Tongue",
        Side,
        PartTarget::Tongue,
        &["舌", "position"],
        "face_tongue_01",
        "face_tongue_01",
        0.004,
        0.0,
        0.004,
        0.012,
        [0.0, 0.0, 1.0],
        0.005
    ),
];

/// 左右镜像对：`(右键 id, 左键 id)`。右键不单独声明形变场，由左键镜像生成，
/// 这样「一条概念 = 一对参数」不会变成两份会漂移的手写数据。
pub const MIRROR_PAIRS: &[(&str, &str)] = &[
    ("shape_peri_ear_size_r", "shape_peri_ear_size_l"),
    ("shape_peri_ear_angle_out_r", "shape_peri_ear_angle_out_l"),
    ("shape_feat_brow_height_r", "shape_feat_brow_height_l"),
    ("shape_feat_eye_size_r", "shape_feat_eye_size_l"),
    ("shape_feat_eye_tilt_r", "shape_feat_eye_tilt_l"),
    (
        "shape_feat_mouth_corner_lift_r",
        "shape_feat_mouth_corner_lift_l",
    ),
    ("shape_feat_eye_width_r", "shape_feat_eye_width_l"),
    ("shape_feat_eye_height_r", "shape_feat_eye_height_l"),
    ("shape_feat_eye_depth_r", "shape_feat_eye_depth_l"),
    ("shape_feat_eye_epicanthus_r", "shape_feat_eye_epicanthus_l"),
    (
        "shape_feat_nose_alar_flare_r",
        "shape_feat_nose_alar_flare_l",
    ),
    (
        "shape_feat_mouth_corner_depth_r",
        "shape_feat_mouth_corner_depth_l",
    ),
    (
        "shape_feat_brow_arch_height_r",
        "shape_feat_brow_arch_height_l",
    ),
    ("shape_feat_nostril_width_r", "shape_feat_nostril_width_l"),
    (
        "shape_feat_eyelid_crease_height_r",
        "shape_feat_eyelid_crease_height_l",
    ),
    (
        "shape_feat_eye_canthus_outer_r",
        "shape_feat_eye_canthus_outer_l",
    ),
    ("shape_feat_nostril_height_r", "shape_feat_nostril_height_l"),
    (
        "shape_feat_lower_lip_volume_r",
        "shape_feat_lower_lip_volume_l",
    ),
    (
        "shape_feat_eye_lower_lid_height_r",
        "shape_feat_eye_lower_lid_height_l",
    ),
    (
        "shape_feat_eyelid_crease_taper_r",
        "shape_feat_eyelid_crease_taper_l",
    ),
    (
        "shape_feat_nose_alar_thickness_r",
        "shape_feat_nose_alar_thickness_l",
    ),
    (
        "shape_feat_upper_lip_volume_r",
        "shape_feat_upper_lip_volume_l",
    ),
    (
        "shape_feat_lip_corner_volume_r",
        "shape_feat_lip_corner_volume_l",
    ),
    (
        "shape_feat_eye_inner_corner_depth_r",
        "shape_feat_eye_inner_corner_depth_l",
    ),
    (
        "shape_part_teeth_upper_incisor_size_r",
        "shape_part_teeth_upper_incisor_size_l",
    ),
    ("shape_part_eyeball_size_r", "shape_part_eyeball_size_l"),
    (
        "shape_part_teeth_lower_incisor_size_r",
        "shape_part_teeth_lower_incisor_size_l",
    ),
    (
        "shape_part_teeth_upper_canine_size_r",
        "shape_part_teeth_upper_canine_size_l",
    ),
    ("shape_part_eyeball_depth_r", "shape_part_eyeball_depth_l"),
    (
        "shape_part_teeth_lower_canine_size_r",
        "shape_part_teeth_lower_canine_size_l",
    ),
    ("shape_part_eyeball_tilt_r", "shape_part_eyeball_tilt_l"),
    (
        "shape_part_teeth_upper_premolar_size_r",
        "shape_part_teeth_upper_premolar_size_l",
    ),
    (
        "shape_part_teeth_lower_premolar_size_r",
        "shape_part_teeth_lower_premolar_size_l",
    ),
    (
        "shape_part_teeth_upper_molar_size_r",
        "shape_part_teeth_upper_molar_size_l",
    ),
    (
        "shape_part_teeth_lower_molar_size_r",
        "shape_part_teeth_lower_molar_size_l",
    ),
    (
        "shape_part_teeth_upper_incisor_rot_r",
        "shape_part_teeth_upper_incisor_rot_l",
    ),
    (
        "shape_part_teeth_lower_incisor_rot_r",
        "shape_part_teeth_lower_incisor_rot_l",
    ),
    (
        "shape_part_teeth_upper_arch_width_r",
        "shape_part_teeth_upper_arch_width_l",
    ),
    (
        "shape_part_teeth_lower_arch_width_r",
        "shape_part_teeth_lower_arch_width_l",
    ),
    (
        "shape_part_teeth_upper_gum_r",
        "shape_part_teeth_upper_gum_l",
    ),
    (
        "shape_part_teeth_lower_gum_r",
        "shape_part_teeth_lower_gum_l",
    ),
    (
        "shape_part_teeth_gap_upper_r",
        "shape_part_teeth_gap_upper_l",
    ),
    (
        "shape_part_teeth_gap_lower_r",
        "shape_part_teeth_gap_lower_l",
    ),
    ("shape_part_eyeball_cornea_r", "shape_part_eyeball_cornea_l"),
    (
        "shape_part_eyeball_scale_x_r",
        "shape_part_eyeball_scale_x_l",
    ),
    (
        "shape_part_eyeball_scale_y_r",
        "shape_part_eyeball_scale_y_l",
    ),
    ("shape_part_eyeball_pupil_r", "shape_part_eyeball_pupil_l"),
    (
        "shape_part_eyeball_vertical_r",
        "shape_part_eyeball_vertical_l",
    ),
    (
        "shape_part_teeth_upper_premolar_rot_r",
        "shape_part_teeth_upper_premolar_rot_l",
    ),
    (
        "shape_part_teeth_lower_premolar_rot_r",
        "shape_part_teeth_lower_premolar_rot_l",
    ),
    (
        "shape_part_teeth_upper_molar_rot_r",
        "shape_part_teeth_upper_molar_rot_l",
    ),
    (
        "shape_part_teeth_lower_molar_rot_r",
        "shape_part_teeth_lower_molar_rot_l",
    ),
    ("shape_part_teeth_overjet_r", "shape_part_teeth_overjet_l"),
    ("shape_part_teeth_overbite_r", "shape_part_teeth_overbite_l"),
    // M2-b 新增的轮廓成对键：下颌角 + 耳 8 对。
    ("shape_peri_jaw_corner_out_r", "shape_peri_jaw_corner_out_l"),
    ("shape_peri_ear_height_r", "shape_peri_ear_height_l"),
    ("shape_peri_ear_width_r", "shape_peri_ear_width_l"),
    ("shape_peri_ear_lobe_size_r", "shape_peri_ear_lobe_size_l"),
    (
        "shape_peri_ear_lobe_attach_r",
        "shape_peri_ear_lobe_attach_l",
    ),
    ("shape_peri_ear_helix_curl_r", "shape_peri_ear_helix_curl_l"),
    ("shape_peri_ear_antihelix_r", "shape_peri_ear_antihelix_l"),
    (
        "shape_peri_ear_concha_depth_r",
        "shape_peri_ear_concha_depth_l",
    ),
    ("shape_peri_ear_tragus_r", "shape_peri_ear_tragus_l"),
    // M2-c 五官成对键：眉 5 / 眼 13 / 鼻孔 1 / 口 3 / 眼睑 4 / 眶下 3 = 29 对。
    ("shape_feat_brow_arch_pos_r", "shape_feat_brow_arch_pos_l"),
    ("shape_feat_brow_thickness_r", "shape_feat_brow_thickness_l"),
    (
        "shape_feat_brow_tail_length_r",
        "shape_feat_brow_tail_length_l",
    ),
    (
        "shape_feat_brow_head_width_r",
        "shape_feat_brow_head_width_l",
    ),
    ("shape_feat_brow_tilt_r", "shape_feat_brow_tilt_l"),
    (
        "shape_feat_eye_canthus_inner_r",
        "shape_feat_eye_canthus_inner_l",
    ),
    (
        "shape_feat_eye_upper_lid_height_r",
        "shape_feat_eye_upper_lid_height_l",
    ),
    (
        "shape_feat_eye_upper_lid_crease_r",
        "shape_feat_eye_upper_lid_crease_l",
    ),
    (
        "shape_feat_eye_sclera_show_r",
        "shape_feat_eye_sclera_show_l",
    ),
    (
        "shape_feat_eye_eyeball_protrusion_r",
        "shape_feat_eye_eyeball_protrusion_l",
    ),
    (
        "shape_feat_eye_lateral_canthal_r",
        "shape_feat_eye_lateral_canthal_l",
    ),
    (
        "shape_feat_eye_upper_lid_hood_r",
        "shape_feat_eye_upper_lid_hood_l",
    ),
    ("shape_feat_eye_roundness_r", "shape_feat_eye_roundness_l"),
    (
        "shape_feat_eye_lower_lid_tension_r",
        "shape_feat_eye_lower_lid_tension_l",
    ),
    (
        "shape_feat_eye_outer_corner_droop_r",
        "shape_feat_eye_outer_corner_droop_l",
    ),
    (
        "shape_feat_eye_eyeball_scale_r",
        "shape_feat_eye_eyeball_scale_l",
    ),
    (
        "shape_feat_eye_vertical_pos_r",
        "shape_feat_eye_vertical_pos_l",
    ),
    (
        "shape_feat_eye_horizontal_pos_r",
        "shape_feat_eye_horizontal_pos_l",
    ),
    ("shape_feat_nostril_shape_r", "shape_feat_nostril_shape_l"),
    ("shape_feat_lip_tilt_r", "shape_feat_lip_tilt_l"),
    ("shape_feat_lip_smile_line_r", "shape_feat_lip_smile_line_l"),
    ("shape_feat_mouth_asym_r", "shape_feat_mouth_asym_l"),
    ("shape_feat_eyelid_hooding_r", "shape_feat_eyelid_hooding_l"),
    (
        "shape_feat_eyelid_thickness_r",
        "shape_feat_eyelid_thickness_l",
    ),
    (
        "shape_feat_eyelid_crease_depth_r",
        "shape_feat_eyelid_crease_depth_l",
    ),
    (
        "shape_feat_eyelid_outer_extension_r",
        "shape_feat_eyelid_outer_extension_l",
    ),
    ("shape_feat_under_eye_bag_r", "shape_feat_under_eye_bag_l"),
    ("shape_feat_tear_trough_r", "shape_feat_tear_trough_l"),
    (
        "shape_feat_under_eye_fullness_r",
        "shape_feat_under_eye_fullness_l",
    ),
    // M2-d 部件成对键：侧切牙大小、角膜隆起。
    (
        "shape_part_teeth_upper_lateral_size_r",
        "shape_part_teeth_upper_lateral_size_l",
    ),
    (
        "shape_part_eyeball_cornea_bulge_r",
        "shape_part_eyeball_cornea_bulge_l",
    ),
];

/// 右键的镜像源（左键 id）。不是镜像键时返回 `None`。
pub fn mirror_source(id: &str) -> Option<&'static str> {
    MIRROR_PAIRS
        .iter()
        .find(|(right, _)| *right == id)
        .map(|(_, left)| *left)
}

/// 该键是否能烘出（显式场或镜像源二者其一）。
pub fn bakeable(def: &MorphDef) -> bool {
    def.has_field() || mirror_source(def.id).is_some()
}

/// 按 id 查一条键。
pub fn morph(id: &str) -> Option<&'static MorphDef> {
    all_morphs().find(|m| m.id == id)
}

/// 库里所有能烘的键 id（M1 起随目录增长）。
pub fn baked_ids() -> Vec<&'static str> {
    all_morphs().filter(|m| bakeable(m)).map(|m| m.id).collect()
}

/// 把一条键的 `FieldSpec` 展开成 lobe 场（供 `shape_lobes` 首查）。
///
/// 镜像键（`*_r`）不单独存场：取左键的场，按矢状面镜像——锚点名 `_l` → `_r`、
/// 横向偏移取反、方向 `x` 分量取反。这样左右两份永远不会手写漂移。
pub fn lobes(name: &str, probe: &SurfaceProbe<'_>) -> Option<Vec<Lobe>> {
    lobes_impl(name, probe, true)
}

/// `snap = false`：场中心直接用探针点，不吸附到面骨覆盖顶点。
///
/// 牙/眼球没有面骨权重，吸附会把场中心拽到 45mm 外的皮肤上，部件键就烘空了。
fn lobes_impl(name: &str, probe: &SurfaceProbe<'_>, snap: bool) -> Option<Vec<Lobe>> {
    let def = morph(name)?;
    let (field, mirror) = match def.field.as_ref() {
        Some(field) => (field, false),
        None => {
            let left = morph(mirror_source(name)?)?;
            (left.field.as_ref()?, true)
        }
    };
    let frame = probe.frame;
    let scale = frame.scale;
    let mut out = Vec::with_capacity(field.lobes.len());
    for spec in field.lobes {
        let mut spec = *spec;
        if mirror {
            spec.anchor = mirror_anchor(spec.anchor);
            spec.lateral = -spec.lateral;
            spec.dir[0] = -spec.dir[0];
        }
        let anchor = if spec.anchor == "face_root" {
            Some(frame.origin)
        } else {
            frame.anchor(spec.anchor)
        }?;
        let point = frame.at(anchor, spec.lateral, spec.vertical, spec.forward);
        let center = if !snap {
            point
        } else if spec.project {
            probe.project(point)
        } else {
            probe.snap(point)
        };
        let dir = frame.dir(spec.dir[0], spec.dir[1], spec.dir[2]);
        if dir.length_squared() < 0.5 {
            continue;
        }
        out.push(Lobe {
            center,
            radius: spec.radius * scale,
            dir: LobeDir::Fixed(dir),
            amount: spec.amount * scale,
            grad: None,
        });
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// `face_ear_l` → `face_ear_r`；没有 `_l` 后缀的锚点原样返回。
fn mirror_anchor(anchor: &'static str) -> &'static str {
    if let Some(base) = anchor.strip_suffix("_l") {
        // 锚点都是静态字符串，用查表避免分配。
        match base {
            "face_brow" => "face_brow_r",
            "face_cheek" => "face_cheek_r",
            "face_ear" => "face_ear_r",
            "face_eye" => "face_eye_r",
            "face_lid_lower" => "face_lid_lower_r",
            "face_lid_upper" => "face_lid_upper_r",
            "face_lip_corner" => "face_lip_corner_r",
            "face_lip_lower" => "face_lip_lower_r",
            "face_lip_upper" => "face_lip_upper_r",
            _ => anchor,
        }
    } else {
        anchor
    }
}

/// 烘出库里所有带场的键（M0 的验收入口；M1 起用于 `nh bake --morph-lib`）。
///
/// 顺序 = [`MORPHS`] 的顺序；某条键在当前资产上烘不出（锚点缺失/网格不合适）时跳过，
/// 与 `bake_shape_keys` 的「缺键不报错、由 verify 报 MORPH_MISSING」口径一致。
pub fn bake_library_keys(
    mesh: &nh_mesh::MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
) -> Vec<MorphTarget> {
    let Some(frame) = FaceFrame::from_scene(mesh, skeleton, rig, face) else {
        return Vec::new();
    };
    all_morphs()
        .filter(|m| bakeable(m) && m.target == PartTarget::Body)
        .filter_map(|m| shape_key_morph(m.id, &frame, mesh, face, opts))
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct AuditReport {
    /// 检查了多少条键。
    pub checked: usize,
    /// 峰值超 6mm（`MORPH_BUDGET`）。
    pub budget: Vec<(String, f32)>,
    /// 峰值低于可见下限 3mm（`MORPH_TOO_WEAK`）。
    pub weak: Vec<(String, f32)>,
    /// 正面/侧影键的「非本轴分量」占峰值比超过 0.6（`MORPH_DEPTH_CROSSTALK`）。
    pub crosstalk: Vec<(String, f32)>,
    /// 镜像对峰值差超过 5%（`MORPH_SIDE_ASYM`）。
    pub asymmetry: Vec<(String, f32)>,
}

impl AuditReport {
    pub fn violations(&self) -> usize {
        self.budget.len() + self.weak.len() + self.crosstalk.len() + self.asymmetry.len()
    }

    pub fn is_clean(&self) -> bool {
        self.violations() == 0
    }
}

/// 体检阈值（默认值 = 计划里的 M1 闸门）。
#[derive(Clone, Copy, Debug)]
pub struct AuditLimits {
    /// 单键峰值上限（mm）。
    pub max_peak_mm: f32,
    /// 单键峰值下限（mm）：低于它视为「建了等于没建」。
    pub min_peak_mm: f32,
    /// 非本轴分量占峰值比上限（方向隔离）。
    pub crosstalk_ratio: f32,
    /// 镜像对峰值相对差上限。
    pub asym_ratio: f32,
}

impl Default for AuditLimits {
    fn default() -> Self {
        Self {
            max_peak_mm: 6.0,
            // 库键的设计峰值是 2–4mm（比 legacy 的 3mm 下限更细），
            // 1mm 以下才是真的「看不见」。
            min_peak_mm: 1.0,
            crosstalk_ratio: 0.6,
            asym_ratio: 0.05,
        }
    }
}

/// 对一组已烘出的目标做库级体检（默认阈值）。
pub fn audit(targets: &[MorphTarget], frame: &FaceFrame) -> AuditReport {
    audit_with(targets, frame, AuditLimits::default())
}

/// 对一组已烘出的目标做库级体检。
///
/// 判据是「可组合性」而不是「好不好看」：
/// - 单键峰值必须落在 `[min_peak_mm, max_peak_mm]`（看不见 / 超过形变上限都不合格）；
/// - 正面键的深度分量、侧影键的平面分量不得超过 `crosstalk_ratio × 峰值`；
/// - 镜像对（`MIRROR_PAIRS`）峰值相对差不得超过 `asym_ratio`。
///
/// 部件泄漏（`MORPH_PART_LEAK`）要等注入阶段拿到 mesh 域掩码再查，这里不做假检查。
pub fn audit_with(targets: &[MorphTarget], frame: &FaceFrame, limits: AuditLimits) -> AuditReport {
    let mut report = AuditReport {
        checked: targets.len(),
        ..AuditReport::default()
    };
    let mut peaks: Vec<(&str, f32)> = Vec::new();
    for target in targets {
        let moved: Vec<&nh_mesh::MorphDelta> = target
            .deltas
            .iter()
            .filter(|d| d.position.length() > 1e-6)
            .collect();
        let peak = moved
            .iter()
            .map(|d| d.position.length())
            .fold(0.0f32, f32::max);
        let peak_mm = peak * 1000.0;
        if peak_mm > limits.max_peak_mm {
            report.budget.push((target.name.clone(), peak_mm));
        }
        if peak_mm < limits.min_peak_mm {
            report.weak.push((target.name.clone(), peak_mm));
        }
        if let Some(def) = morph(&target.name) {
            let off_axis = match def.axis {
                MorphAxis::Front => moved
                    .iter()
                    .map(|d| d.position.dot(frame.front).abs())
                    .fold(0.0f32, f32::max),
                MorphAxis::Side => moved
                    .iter()
                    .map(|d| {
                        let front = d.position.dot(frame.front);
                        (d.position - frame.front * front).length()
                    })
                    .fold(0.0f32, f32::max),
                // 混合/旋转/缩放没有单一「本轴」，不做串扰判定。
                _ => f32::NAN,
            };
            if off_axis.is_finite() && peak > 1e-6 {
                let ratio = off_axis / peak;
                if ratio > limits.crosstalk_ratio {
                    report.crosstalk.push((target.name.clone(), ratio));
                }
            }
        }
        peaks.push((target.name.as_str(), peak));
    }
    for (right, left) in MIRROR_PAIRS {
        let (Some(r), Some(l)) = (
            peaks.iter().find(|(n, _)| *n == *right),
            peaks.iter().find(|(n, _)| *n == *left),
        ) else {
            continue;
        };
        let rel = (r.1 - l.1).abs() / l.1.max(1e-6);
        if rel > limits.asym_ratio {
            report.asymmetry.push(((*right).to_string(), r.1 * 1000.0));
        }
    }
    report
}

/// 定向部件烘焙：只在一个 mesh 的顶点掩码上烘该部件的键（牙 / 眼球 / 舌）。
///
/// 与 [`bake_library_keys`] 的区别：不做「面骨权重覆盖 / 头部球」两道闸门——
/// 牙和眼球本身没有面骨权重，用身体那套闸门会一条都烘不出来。掩码由调用方按
/// 导入侧 mesh 域给（例如 `yachishang` / `yachixia` / `eye_l1` / `eye_r1` 段）。
pub fn bake_part_keys(
    mesh: &nh_mesh::MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
    part: PartTarget,
    mask: &[bool],
) -> Vec<MorphTarget> {
    let Some(frame) = FaceFrame::from_scene(mesh, skeleton, rig, face) else {
        return Vec::new();
    };
    let probe = SurfaceProbe::new(&frame, mesh, face, opts.snap_radius * frame.scale);
    let cap = opts.max_delta * frame.scale;
    all_morphs()
        .filter(|m| m.target == part && bakeable(m))
        .filter_map(|def| bake_part_target(&probe, mesh, def, mask, cap))
        .collect()
}

/// 烘一条「身体域」库键（按 id）。
///
/// 与 [`bake_library_keys`] 同口径，只是只烘一条：工作台的「形态键」页按需烘
/// （拖到哪条烘哪条），不做「载入即 120 条」——一条 66k 顶点的 dense target 约 2.4 MB，
/// 全烘一次要 280 MB，面板还没拖就先吃掉一截内存。
///
/// `None` = id 未登记 / 不可烘 / 是部件键（部件键要走 [`bake_part_key`] 的掩码路径）。
pub fn bake_key(
    mesh: &nh_mesh::MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
    id: &str,
) -> Option<MorphTarget> {
    let def = morph(id)?;
    if !bakeable(def) || def.target != PartTarget::Body {
        return None;
    }
    let frame = FaceFrame::from_scene(mesh, skeleton, rig, face)?;
    shape_key_morph(id, &frame, mesh, face, opts)
}

/// 烘一条部件键（牙 / 眼球 / 舌），只写 `mask` 内的顶点。
///
/// 与 [`bake_part_keys`] 同一条实现，供工作台按需烘焙单条键。
pub fn bake_part_key(
    mesh: &nh_mesh::MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
    part: PartTarget,
    mask: &[bool],
    id: &str,
) -> Option<MorphTarget> {
    let def = morph(id)?;
    if !bakeable(def) || def.target != part {
        return None;
    }
    let frame = FaceFrame::from_scene(mesh, skeleton, rig, face)?;
    let probe = SurfaceProbe::new(&frame, mesh, face, opts.snap_radius * frame.scale);
    let cap = opts.max_delta * frame.scale;
    bake_part_target(&probe, mesh, def, mask, cap)
}

/// 单条部件键的烘焙核：场中心吸附到**掩码内**最近顶点，只写掩码内顶点。
fn bake_part_target(
    probe: &SurfaceProbe<'_>,
    mesh: &nh_mesh::MeshLod,
    def: &MorphDef,
    mask: &[bool],
    cap: f32,
) -> Option<MorphTarget> {
    let mut lobes = lobes_impl(def.id, probe, false)?;
    // 部件键的场中心吸附到**部件掩码内**的最近顶点（牙/眼球没有面骨权重，
    // 不能吸附到脸部皮肤；但完全用骨点又会离网格太远，权重为 0）。
    for lobe in &mut lobes {
        let mut best: Option<(f32, glam::Vec3)> = None;
        for (vi, vtx) in mesh.vertices.iter().enumerate() {
            if !mask.get(vi).copied().unwrap_or(false) {
                continue;
            }
            let d = vtx.position.distance(lobe.center);
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, vtx.position));
            }
        }
        if let Some((_, p)) = best {
            lobe.center = p;
        }
    }
    let mut target = MorphTarget::new(def.id, mesh.vertices.len());
    let mut touched = 0usize;
    for (vi, vtx) in mesh.vertices.iter().enumerate() {
        if !mask.get(vi).copied().unwrap_or(false) {
            continue;
        }
        let mut dpos = glam::Vec3::ZERO;
        let mut dnrm = glam::Vec3::ZERO;
        for lobe in &lobes {
            let w = lobe.weight(vtx.position);
            if w <= 1e-6 {
                continue;
            }
            let step = lobe.unit(vtx.position) * (lobe.amount * w * lobe.grad_factor(vtx.position));
            dpos += step;
            let tang = step - vtx.normal * step.dot(vtx.normal);
            dnrm -= tang / lobe.radius.max(1e-5) * 0.35;
        }
        if dpos.length() <= 1e-6 && dnrm.length() <= 1e-6 {
            continue;
        }
        let scale = if dpos.length() > cap {
            cap / dpos.length()
        } else {
            1.0
        };
        target.deltas[vi] = nh_mesh::MorphDelta {
            position: dpos * scale,
            normal: dnrm * scale,
            tangent: glam::Vec3::ZERO,
        };
        touched += 1;
    }
    (touched > 0).then_some(target)
}

/// 部件定向键的掩码外泄漏（`MORPH_PART_LEAK`）：只对部件键算，判据是
/// 「掩码外的最大位移」，超过 `limit_mm` 记为泄漏。
///
/// 这条闸门检查的是**注入之后的结果**：单条烘出来的部件键天然只在掩码内写，
/// 但注入器如果按错顶点段切分（例如多网格资产把眼牙段算进了身体域），
/// 泄漏就会出现在别的网格上。所以调用方传的是「产物解出来的 target + 该部件的顶点掩码」。
pub fn audit_part_leaks(
    targets: &[MorphTarget],
    masks: &[(PartTarget, &[bool])],
    limit_mm: f32,
) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    for target in targets {
        let Some(def) = morph(&target.name) else {
            continue;
        };
        if def.target == PartTarget::Body {
            continue;
        }
        let Some((_, mask)) = masks.iter().find(|(part, _)| *part == def.target) else {
            continue;
        };
        let mut leak = 0.0f32;
        for (vi, delta) in target.deltas.iter().enumerate() {
            if mask.get(vi).copied().unwrap_or(false) {
                continue;
            }
            leak = leak.max(delta.position.length());
        }
        let leak_mm = leak * 1000.0;
        if leak_mm > limit_mm {
            out.push((target.name.clone(), leak_mm));
        }
    }
    out
}

/// 库契约 JSON 用的镜像源（`None` = 非镜像键）。
pub fn mirror_of(id: &str) -> Option<&'static str> {
    mirror_source(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_is_wellformed() {
        assert_eq!(all_morphs().count(), 334, "M2-d：312 + 22 条部件目录键");
        let all: Vec<&'static MorphDef> = all_morphs().collect();
        let mut ids: Vec<&str> = all.iter().map(|m| m.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "id 必须唯一");
        for m in &all {
            assert!(m.id.starts_with("shape_"), "{} 命名不合规", m.id);
            assert!(m.peak_mm > 0.0 && m.peak_mm <= 6.0, "{} 峰值超 6mm", m.id);
            assert!(m.level <= 5, "{} LOD 超 5", m.id);
            assert!(bakeable(m), "{} 既无场也无镜像源", m.id);
            assert!(!m.label.is_empty());
            assert!(!m.subgroup.is_empty());
        }
        // 镜像对：右键必须在表里、左键必须有显式场，且方向/侧别自洽。
        for (right, left) in MIRROR_PAIRS {
            let r = morph(right).expect("右键必须在库");
            let l = morph(left).expect("左键必须在库");
            assert_eq!(r.side, MorphSide::Right, "{right} 侧别应为右");
            assert_eq!(l.side, MorphSide::Left, "{left} 侧别应为左");
            assert!(l.has_field(), "{left} 必须是显式场");
            assert!(!r.has_field(), "{right} 不应重复声明场（会漂移）");
            assert_eq!(r.group, l.group, "镜像对必须同组");
            assert_eq!(r.subgroup, l.subgroup, "镜像对必须同子类");
            assert_eq!(r.level, l.level, "镜像对必须同级");
        }
        let counts: Vec<usize> = MorphGroup::ALL
            .iter()
            .map(|g| all.iter().filter(|m| m.group == *g).count())
            .collect();
        assert_eq!(
            counts,
            vec![16, 84, 152, 82],
            "GLOBAL 16 / PERI 84 / FEAT 152 / PART 82"
        );
    }

    #[test]
    fn parse_group_accepts_ids_and_chinese() {
        for raw in ["global", "整体", "0"] {
            assert_eq!(MorphGroup::parse(raw), Some(MorphGroup::Global));
        }
        for raw in ["peri", "periphery", "轮廓", "1"] {
            assert_eq!(MorphGroup::parse(raw), Some(MorphGroup::Periphery));
        }
        for raw in ["feat", "五官", "2"] {
            assert_eq!(MorphGroup::parse(raw), Some(MorphGroup::Features));
        }
        assert_eq!(MorphGroup::parse("legs"), None);
    }
}
