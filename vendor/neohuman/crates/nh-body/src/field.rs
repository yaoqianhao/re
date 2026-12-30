//! 体型形态键烘焙：把参数变化烘成 **rest pose 顶点位移**。
//!
//! 与捏脸的 [`nh_face::bake_shape_keys`] 是两套独立场：
//! - 捏脸用「面部骨权重闸门 + 头部球闸门」，只动头部；
//! - 体型用「身高归一化高度带」，围度沿径向、长度沿轴段，**默认跳过头部带**。
//!
//! 两者都产出 [`MorphTarget`]，但命名空间不同（`shape_*` vs `nh_body_*`），
//! 写进 GLB 时按「先脸后身」顺序追加，索引不重叠。
//!
//! # 接地锚定（M1 硬约束）
//!
//! 所有长度类形变都走「段拉伸 + 余量压缩」映射：脚底（level=0）与头顶（level=1）
//! 位移恒为 0。也就是说，把腿调到最长也不会把脚从地面搬起来，总身高不变——
//! 身高由根缩放单独负责（见 [`crate::solve::BodyRootScale`]）。
//!
//! # 符号
//!
//! 长度 / 比例参数是**有符号**的（0 = 默认体型，±1 = 参数两端），烘焙出的目标只描述
//! 「+1 时往哪走」。播放时权重为负，线性叠加自然得到压缩方向。

use glam::Vec3;
use nh_mesh::{MeshLod, MorphDelta, MorphTarget};
use nh_skeleton::Skeleton;

use crate::catalog::{BodyCatalog, BODY_MORPH_PREFIX};

/// 体形场参数。
#[derive(Clone, Debug)]
pub struct BodyFieldOptions {
    /// 幅度整体缩放（美术调音用）。
    pub amplitude_scale: f32,
    /// 单顶点位移上限（米），防止极限参数把网格撑爆。
    pub max_delta: f32,
    /// 高度带高斯衰减系数：越大越「只在带内」。
    pub band_falloff: f32,
    /// 头部带起点（相对身高，0..1）：以上顶点一律不动，保证脸不被体型带歪。
    /// 声明了 `affects_head` 的区域（头身比 / 颈长）不受此闸门约束。
    pub head_guard: f32,
}

impl Default for BodyFieldOptions {
    fn default() -> Self {
        Self {
            amplitude_scale: 1.0,
            max_delta: 0.09,
            band_falloff: 2.5,
            head_guard: 0.92,
        }
    }
}

/// 体型场参考系：骨盆中轴 + 身高 + 半宽。
#[derive(Clone, Copy, Debug)]
pub struct BodyFrame {
    /// 骨盆静止位置（只取 x/z 作中轴，y 不参与归一化）。
    pub origin: Vec3,
    /// 脚底静止高度（归一化 0 点）。
    pub foot_y: f32,
    /// 静止身高（米），= 骨架/网格包围盒高度 × 1.08（骨端补足到头顶）。
    pub height: f32,
    /// 半宽（米）：网格相对中轴的最大水平距离，横向段的归一化分母。
    pub half_width: f32,
}

impl BodyFrame {
    /// 顶点高度归一化到 0..1（脚底=0，头顶=1）。
    pub fn level(&self, y: f32) -> f32 {
        if self.height.abs() < 1e-6 {
            0.0
        } else {
            (y - self.foot_y) / self.height
        }
    }

    /// 顶点横向归一化到 0..1（中轴=0，最外侧=1）。
    pub fn lateral(&self, x: f32) -> f32 {
        if self.half_width.abs() < 1e-6 {
            0.0
        } else {
            ((x - self.origin.x).abs() / self.half_width).clamp(0.0, 1.0)
        }
    }

    /// 相对中轴的侧向符号（左/右）。
    pub fn lateral_sign(&self, x: f32) -> f32 {
        if x >= self.origin.x {
            1.0
        } else {
            -1.0
        }
    }
}

/// 解剖块锚点：取自骨架的关节位置，把「胸肌 / 腹直肌 / 三角肌」这类**按解剖点定域**
/// 的形变挂到真实骨骼上，而不是写死高度百分比。
///
/// 用骨架而不是写死坐标的理由：同一套参数要能套在不同身高的资产上，锚点跟骨走才
/// 保证「胸口」永远是胸口；写死 `level = 0.72` 换个体型就跑到脖子上了。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnatomyAnchor {
    Pelvis,
    Spine01,
    Spine02,
    Spine03,
    Neck,
    /// 锁骨（左右各一，pair 时用镜像侧）。
    Clavicle,
    UpperArm,
    LowerArm,
    Thigh,
    Calf,
}

impl AnatomyAnchor {
    pub const ALL: [AnatomyAnchor; 10] = [
        AnatomyAnchor::Pelvis,
        AnatomyAnchor::Spine01,
        AnatomyAnchor::Spine02,
        AnatomyAnchor::Spine03,
        AnatomyAnchor::Neck,
        AnatomyAnchor::Clavicle,
        AnatomyAnchor::UpperArm,
        AnatomyAnchor::LowerArm,
        AnatomyAnchor::Thigh,
        AnatomyAnchor::Calf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AnatomyAnchor::Pelvis => "骨盆",
            AnatomyAnchor::Spine01 => "腰段",
            AnatomyAnchor::Spine02 => "胸段",
            AnatomyAnchor::Spine03 => "上胸段",
            AnatomyAnchor::Neck => "颈根",
            AnatomyAnchor::Clavicle => "锁骨",
            AnatomyAnchor::UpperArm => "上臂",
            AnatomyAnchor::LowerArm => "前臂",
            AnatomyAnchor::Thigh => "大腿",
            AnatomyAnchor::Calf => "小腿",
        }
    }

    /// 中线锚点取的骨名（左右成对的锚点返回 `None`，走 [`Self::side_bone`]）。
    fn mid_bone(self) -> Option<&'static str> {
        match self {
            AnatomyAnchor::Pelvis => Some("pelvis"),
            AnatomyAnchor::Spine01 => Some("spine_01"),
            AnatomyAnchor::Spine02 => Some("spine_02"),
            AnatomyAnchor::Spine03 => Some("spine_03"),
            AnatomyAnchor::Neck => Some("neck_01"),
            _ => None,
        }
    }

    /// 左右成对锚点的骨名（不含 `_l` / `_r` 后缀）。
    fn side_bone(self) -> Option<&'static str> {
        match self {
            AnatomyAnchor::Clavicle => Some("clavicle"),
            AnatomyAnchor::UpperArm => Some("upperarm"),
            AnatomyAnchor::LowerArm => Some("lowerarm"),
            AnatomyAnchor::Thigh => Some("thigh"),
            AnatomyAnchor::Calf => Some("calf"),
            _ => None,
        }
    }

    /// 这个锚点是否必须左右成对使用。
    pub fn is_paired(self) -> bool {
        self.side_bone().is_some()
    }
}

/// 解剖锚点在世界空间（rest pose）的位置表。
///
/// 缺骨不造假：某个锚点解析不出来时，依赖它的解剖块会被如实记进 `bake.notes` 并跳过，
/// 而不是退化成「全落在骨盆上」的错误位移。
#[derive(Clone, Debug, Default)]
pub struct AnatomyAnchors {
    /// 键为骨名（`pelvis` / `spine_02` / `clavicle_l` …）。
    positions: std::collections::BTreeMap<&'static str, Vec3>,
}

impl AnatomyAnchors {
    /// 从骨架 rest pose 取锚点。骨架为空或一根都对不上时返回 `None`。
    pub fn from_skeleton(skeleton: &Skeleton) -> Option<Self> {
        let mut positions = std::collections::BTreeMap::new();
        let mut names: Vec<&'static str> = Vec::new();
        for anchor in AnatomyAnchor::ALL {
            if let Some(bone) = anchor.mid_bone() {
                names.push(bone);
            }
            if let Some(bone) = anchor.side_bone() {
                // 骨名后缀是 *_l / *_r，这里按已知三种写法定长展开，避免运行期拼字符串
                match bone {
                    "clavicle" => names.extend(["clavicle_l", "clavicle_r"]),
                    "upperarm" => names.extend(["upperarm_l", "upperarm_r"]),
                    "lowerarm" => names.extend(["lowerarm_l", "lowerarm_r"]),
                    "thigh" => names.extend(["thigh_l", "thigh_r"]),
                    "calf" => names.extend(["calf_l", "calf_r"]),
                    _ => {}
                }
            }
        }
        for name in names {
            if let Some(index) = skeleton.find(name) {
                positions.insert(name, skeleton.rest_global_of(index).translation);
            }
        }
        if positions.is_empty() {
            None
        } else {
            Some(Self { positions })
        }
    }

    /// 取锚点世界坐标。`side > 0` 取右骨、`side < 0` 取左骨；中线锚点忽略 `side`。
    pub fn resolve(&self, anchor: AnatomyAnchor, side: f32) -> Option<Vec3> {
        if let Some(bone) = anchor.mid_bone() {
            return self.positions.get(bone).copied();
        }
        let bone = anchor.side_bone()?;
        let suffix = if side >= 0.0 { "_r" } else { "_l" };
        let key: &'static str = match (bone, suffix) {
            ("clavicle", "_l") => "clavicle_l",
            ("clavicle", _) => "clavicle_r",
            ("upperarm", "_l") => "upperarm_l",
            ("upperarm", _) => "upperarm_r",
            ("lowerarm", "_l") => "lowerarm_l",
            ("lowerarm", _) => "lowerarm_r",
            ("thigh", "_l") => "thigh_l",
            ("thigh", _) => "thigh_r",
            ("calf", "_l") => "calf_l",
            ("calf", _) => "calf_r",
            _ => return None,
        };
        self.positions.get(key).copied()
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }
}

/// 解剖块的朝向门控：把「鼓包」限制在身体的前 / 后 / 侧面，不绕圈。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnatomyFacing {
    /// 只作用在身体前侧（胸肌、腹直肌）。
    Front,
    /// 只作用在背侧（背阔肌、腘绳肌）。
    Back,
    /// 只作用在体侧（腹外斜肌、三角肌）。
    Side,
    /// 不筛朝向（斜方肌这种跨前中后的块）。
    Any,
}

impl AnatomyFacing {
    pub fn key(self) -> &'static str {
        match self {
            AnatomyFacing::Front => "front",
            AnatomyFacing::Back => "back",
            AnatomyFacing::Side => "side",
            AnatomyFacing::Any => "any",
        }
    }
}

/// 一个解剖块的完整定义。
///
/// 与 [`BodyShape::Radial`] 的区别：Radial 是「高度带 + 绕轴一圈」的圆柱式膨胀，
/// 只能做整体围度；解剖块是「锚点 + 半径 + 朝向 + 成对 + 分块」的定域位移，才能做出
/// 胸肌中缝、腹直肌六块这类**线条**。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnatomySpec {
    /// 锚点骨。
    pub anchor: AnatomyAnchor,
    /// 相对锚点的偏移（米）。`pair = true` 时 x 按侧镜像。
    pub offset: Vec3,
    /// 3D 高斯影响半径（米）。必须够大才能从体轴覆盖到体表。
    pub radius: f32,
    /// 满权重法向位移（米）：正 = 隆起，负 = 沟壑。
    pub depth: f32,
    /// 锐度 0..1：越大越「脊状 / 沟状」，越小越「圆丘」。
    pub ridge: f32,
    /// 左右成对（按 x 镜像）。
    pub pair: bool,
    /// 沿 y 重复的块数（腹直肌 3 行）。
    pub rows: u8,
    /// 行间距（米）。
    pub row_gap: f32,
    /// 朝向门控。
    pub facing: AnatomyFacing,
    /// 朝向门控宽度（弧度）：从正对该朝向算起，超过这个夹角权重归零。
    pub spread: f32,
}

impl AnatomySpec {
    #[allow(clippy::too_many_arguments)]
    const fn new(
        anchor: AnatomyAnchor,
        offset: [f32; 3],
        radius: f32,
        depth: f32,
        ridge: f32,
        pair: bool,
        rows: u8,
        row_gap: f32,
        facing: AnatomyFacing,
        spread: f32,
    ) -> Self {
        Self {
            anchor,
            offset: Vec3::new(offset[0], offset[1], offset[2]),
            radius,
            depth,
            ridge,
            pair,
            rows,
            row_gap,
            facing,
            spread,
        }
    }
}

/// 形变方式。决定一个 morph 是「往外鼓」还是「沿轴拉长」。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BodyShape {
    /// 围度：高度带内顶点沿水平径向按高斯权重外扩（米）。
    Radial,
    /// 竖向段拉伸：`[lo, hi]` 段按比例拉长，其余高度按比例压缩，端点位移恒 0。
    AxialY,
    /// 横向段拉伸（臂展 / 手长）：从中轴到 `hi` 段拉长，外侧剩余压缩回边界。
    AxialX,
    /// 前后向拉伸（脚长）：脚部顶点沿 ±Z 外移。
    AxialZ,
    /// 头部等比缩放（头身比）：头部顶点绕颈点缩放，头部之上照常上移/下移。
    HeadUniform,
    /// 肩斜：肩带顶点按横向权重做竖直位移（外侧下沉 / 上抬）。
    ShoulderSlope,
    /// 解剖块：锚点 + 半径 + 朝向门控的定域隆起 / 沟壑（肌肉线条）。
    /// 具体几何定义在 [`BodyRegion::anatomy`]，`lo` / `hi` 不参与计算。
    Anatomy,
}

/// 单个 morph 的空间定义。`lo` / `hi` 都是归一化坐标（高度 或 横向）。
#[derive(Clone, Copy, Debug)]
pub struct BodyRegion {
    pub shape: BodyShape,
    /// 带下沿（Radial 用它当中心）。
    pub lo: f32,
    /// 带上沿（Radial 用它当半宽）。
    pub hi: f32,
    /// 满权重幅度：Radial / Slope 是米，Axial* / HeadUniform 是比例。
    pub amount: f32,
    /// 只作用于远离中轴的顶点（四肢：跳过靠近中轴的躯干点）。
    pub lateral_only: bool,
    /// 是否允许动头部带（颈长、头身比）。
    pub affects_head: bool,
    /// 解剖块定义（仅 `BodyShape::Anatomy` 有值）。
    pub anatomy: Option<AnatomySpec>,
}

impl BodyRegion {
    fn radial(center: f32, band: f32, amplitude: f32, lateral_only: bool) -> Self {
        Self {
            shape: BodyShape::Radial,
            lo: center,
            hi: band,
            amount: amplitude,
            lateral_only,
            affects_head: false,
            anatomy: None,
        }
    }

    fn axial_y(lo: f32, hi: f32, ratio: f32, lateral_only: bool, affects_head: bool) -> Self {
        Self {
            shape: BodyShape::AxialY,
            lo,
            hi,
            amount: ratio,
            lateral_only,
            affects_head,
            anatomy: None,
        }
    }

    fn axial_x(lo: f32, hi: f32, ratio: f32, lateral_only: bool) -> Self {
        Self {
            shape: BodyShape::AxialX,
            lo,
            hi,
            amount: ratio,
            lateral_only,
            affects_head: false,
            anatomy: None,
        }
    }

    fn axial_z(lo: f32, hi: f32, ratio: f32) -> Self {
        Self {
            shape: BodyShape::AxialZ,
            lo,
            hi,
            amount: ratio,
            lateral_only: false,
            affects_head: false,
            anatomy: None,
        }
    }

    fn head_uniform(lo: f32, ratio: f32) -> Self {
        Self {
            shape: BodyShape::HeadUniform,
            lo,
            hi: 1.0,
            amount: ratio,
            lateral_only: false,
            affects_head: true,
            anatomy: None,
        }
    }

    fn slope(lo: f32, hi: f32, amplitude: f32) -> Self {
        Self {
            shape: BodyShape::ShoulderSlope,
            lo,
            hi,
            amount: amplitude,
            lateral_only: true,
            affects_head: false,
            anatomy: None,
        }
    }

    /// 解剖块：`lo` / `hi` / `amount` 不参与计算，幅度由 [`AnatomySpec::depth`] 定。
    fn anatomy_block(spec: AnatomySpec) -> Self {
        Self {
            shape: BodyShape::Anatomy,
            lo: 0.0,
            hi: 1.0,
            amount: 1.0,
            lateral_only: false,
            affects_head: false,
            anatomy: Some(spec),
        }
    }
}

/// 参数 id → 形变区域。与 [`BodyCatalog`] 的 morph 参数一一对应。
///
/// 高度归一化以脚底为 0、头顶为 1；横向以中轴为 0、最外侧为 1。
pub fn region_of(id: &str) -> Option<BodyRegion> {
    let r = match id {
        // ---- 围度 / 体量：径向 ----
        "shoulder_width" => BodyRegion::radial(0.80, 0.07, 0.050, false),
        "chest_girth" => BodyRegion::radial(0.72, 0.10, 0.045, false),
        "waist_girth" => BodyRegion::radial(0.61, 0.08, 0.040, false),
        "hip_width" => BodyRegion::radial(0.53, 0.08, 0.045, false),
        "thigh_girth" => BodyRegion::radial(0.40, 0.09, 0.035, true),
        "calf_girth" => BodyRegion::radial(0.20, 0.10, 0.030, true),
        "muscle_mass" => BodyRegion::radial(0.65, 0.20, 0.020, false),
        "body_fat" => BodyRegion::radial(0.60, 0.26, 0.030, false),
        "abdomen" => BodyRegion::radial(0.58, 0.07, 0.038, false),
        "hip_shape" => BodyRegion::radial(0.50, 0.07, 0.032, false),
        "chest_shape" => BodyRegion::radial(0.75, 0.06, 0.030, false),

        // ---- 躯干肌肉线条（P3）：解剖块，锚点跟骨走，不写死高度带 ----
        // 胸肌厚度：锁骨下方前侧，左右各一块；radius 够大才能从体轴罩到皮肤
        "pec_mass" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Clavicle,
            // z 取胸腔半深：块心贴骨轴会让半径 1σ 就落到皮肤上，鼓包被高斯削成 0.1mm
            [0.0, -0.10, 0.06],
            0.11,
            0.016,
            0.25,
            true,
            1,
            0.0,
            AnatomyFacing::Front,
            1.15,
        )),
        // 胸肌中缝：胸骨中线窄带负向（沟）；靠窄 spread 把宽度收在正中
        "pec_cleft" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Spine03,
            [0.0, 0.01, 0.06],
            0.135,
            -0.011,
            0.45,
            false,
            1,
            0.0,
            AnatomyFacing::Front,
            0.60,
        )),
        // 腹肌块感：腰段前侧 3 行 × 左右 = 6 块
        "abs_ridge" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Spine01,
            [0.0, 0.07, 0.06],
            0.10,
            0.011,
            0.45,
            true,
            3,
            0.055,
            AnatomyFacing::Front,
            0.95,
        )),
        // 腹外斜肌线：腰侧斜向沟
        "oblique_cut" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Spine01,
            // 腹外斜肌在腰侧皮下，块心必须从脊柱轴外移，否则 120mm 半径够不到皮肤
            [0.075, -0.05, 0.0],
            0.10,
            -0.008,
            0.55,
            true,
            1,
            0.0,
            AnatomyFacing::Side,
            0.85,
        )),
        // 背阔肌外沿：胸段背侧体侧隆起
        "lat_spread" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Spine02,
            [0.075, 0.05, 0.0],
            0.13,
            0.014,
            0.30,
            true,
            1,
            0.0,
            AnatomyFacing::Side,
            0.95,
        )),
        // 斜方肌：颈根到肩峰，跨前中后
        "trap_mass" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Neck,
            [0.0, -0.06, 0.0],
            0.12,
            0.013,
            0.30,
            true,
            1,
            0.0,
            AnatomyFacing::Any,
            1.40,
        )),

        // ---- 手臂腿（P4）：四肢解剖块 ----
        // 与躯干块同一套算法；差别只在锚点骨换成 upperarm / lowerarm / thigh / calf，
        // 半径按肢体粗细收紧（上臂约 45mm、大腿约 90mm），否则 1σ 覆盖不到皮肤。
        // 三角肌：肩关节外侧上方，跨前中后（肩头是圆的，用 Any 不切朝向）
        "delt_cap" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::UpperArm,
            // 骨轴在肢体中心，块心必须外移到皮下，位移才不会被高斯削成亚毫米
            [0.022, 0.015, 0.0],
            0.070,
            0.015,
            0.30,
            true,
            1,
            0.0,
            AnatomyFacing::Any,
            1.40,
        )),
        // 二头肌峰：上臂前侧中段
        "bicep_peak" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::UpperArm,
            [0.0, -0.10, 0.028],
            0.070,
            0.013,
            0.35,
            true,
            1,
            0.0,
            AnatomyFacing::Front,
            1.10,
        )),
        // 三头肌线：上臂背侧的浅沟（二头与三头的分界）
        "tricep_line" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::UpperArm,
            [0.0, -0.10, -0.030],
            0.080,
            -0.011,
            0.42,
            true,
            1,
            0.0,
            AnatomyFacing::Back,
            1.10,
        )),
        // 前臂棱线：肘下整段的前臂鼓度（尺桡侧都要，用 Any）
        "forearm_ridge" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::LowerArm,
            [0.0, -0.075, 0.0],
            0.062,
            0.010,
            0.55,
            true,
            1,
            0.0,
            AnatomyFacing::Any,
            1.40,
        )),
        // 股四头肌分割：大腿前侧的中线浅沟
        "quad_cut" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Thigh,
            [0.0, -0.14, 0.050],
            0.100,
            -0.011,
            0.40,
            true,
            1,
            0.0,
            AnatomyFacing::Front,
            1.10,
        )),
        // 腘绳肌弧：大腿后侧隆起
        "hamstring_curve" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Thigh,
            [0.0, -0.14, -0.040],
            0.090,
            0.011,
            0.30,
            true,
            1,
            0.0,
            AnatomyFacing::Back,
            1.00,
        )),
        // 小腿菱形：腓肠肌最鼓处在膝下后侧
        "calf_diamond" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Calf,
            [0.0, -0.060, -0.032],
            0.085,
            0.014,
            0.45,
            true,
            1,
            0.0,
            AnatomyFacing::Back,
            1.00,
        )),
        // 胫骨线：小腿前内侧的硬棱（窄朝向，只吃正前方一条）
        // 块心必须从骨轴前移到皮下：留 30mm 深度 + 60mm 半径时，门控 cos 门槛先于高斯生效，
        // 一整列顶点都会被判在朝向范围外，位移恒 0（P4 首版就是这么空掉的）。
        "shin_line" => BodyRegion::anatomy_block(AnatomySpec::new(
            AnatomyAnchor::Calf,
            [0.0, -0.060, 0.050],
            0.092,
            -0.011,
            0.45,
            true,
            1,
            0.0,
            AnatomyFacing::Front,
            1.05,
        )),

        // ---- 长度：竖向段拉伸（端点位移 0，接地锚定）----
        // 腿长：髋到脚踝整段；满权重 15% 拉长
        "leg_length" => BodyRegion::axial_y(0.02, 0.50, 0.15, false, false),
        // 小腿：膝到踝
        "calf_length" => BodyRegion::axial_y(0.02, 0.27, 0.18, false, false),
        // 躯干：髋到肩
        "torso_length" => BodyRegion::axial_y(0.50, 0.82, 0.12, false, false),
        // 颈：肩到下巴，允许带动头部带
        "neck_length" => BodyRegion::axial_y(0.82, 0.93, 0.15, false, true),
        // 上臂：肩到手肘高度带，且只作用在远离中轴的顶点（手臂）
        "upper_arm_length" => BodyRegion::axial_y(0.58, 0.80, 0.14, true, false),
        // 臂展：从中轴到指尖整段横向拉伸
        "arm_span" => BodyRegion::axial_x(0.0, 1.0, 0.10, true),
        // 手长：手部横向末端段
        "hand_length" => BodyRegion::axial_x(0.80, 1.0, 0.20, true),
        // 脚长：脚部沿 ±Z 的拉伸
        "foot_length" => BodyRegion::axial_z(0.0, 0.06, 0.20),

        // ---- 比例 ----
        // 头身比：头越大（head_ratio 越小）越往 +1 走，头部绕颈点放大 12%
        "head_ratio" => BodyRegion::head_uniform(0.90, 0.12),
        // 肩斜：肩带按横向权重竖直位移 3.5cm
        "shoulder_slope" => BodyRegion::slope(0.76, 0.88, 0.035),
        _ => return None,
    };
    Some(r)
}

/// 单个 morph 的烘焙统计，用于「如实报告」：顶点数 = 0 就是几何没体现，必须写进产物说明。
#[derive(Clone, Debug, PartialEq)]
pub struct BodyMorphStat {
    pub name: String,
    pub param: String,
    pub touched: usize,
    pub peak: f32,
}

/// 烘焙结果。
#[derive(Clone, Debug, Default)]
pub struct BodyFieldBake {
    pub targets: Vec<MorphTarget>,
    pub stats: Vec<BodyMorphStat>,
    /// 顶点数为 0、没生成 target 的参数（占位网格上很可能全落这里）。
    pub skipped: Vec<String>,
    /// 跳过原因的人话说明（如「骨架缺 clavicle 骨，3 个解剖块参数无法定位」）。
    /// 与 `skipped` 一一对应的 id 清单互补：这里是「为什么」，不能只有清单没有理由。
    pub notes: Vec<String>,
    /// 整体跳过时的原因（网格不可用 / 尺寸不合理），null 表示逐参数烘焙。
    pub skip_reason: Option<String>,
    pub frame: Option<BodyFrame>,
}

/// 从骨架推参考系：骨盆中轴 + 静止包围盒高度 + 半宽。
pub fn body_frame(skeleton: &Skeleton, mesh: &MeshLod) -> Option<BodyFrame> {
    let pelvis_idx = skeleton
        .find("pelvis")
        .or_else(|| skeleton.find("hips"))
        .or_else(|| skeleton.find("root"))?;
    let origin = skeleton.rest_global_of(pelvis_idx).translation;

    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for t in skeleton.rest_global() {
        lo = lo.min(t.translation.y);
        hi = hi.max(t.translation.y);
    }
    let mut half_width = 0.0f32;
    for v in &mesh.vertices {
        lo = lo.min(v.position.y);
        hi = hi.max(v.position.y);
        half_width = half_width.max((v.position.x - origin.x).abs());
    }
    for t in skeleton.rest_global() {
        half_width = half_width.max((t.translation.x - origin.x).abs());
    }
    if hi <= lo {
        return None;
    }
    Some(BodyFrame {
        origin: Vec3::new(origin.x, origin.y, origin.z),
        foot_y: lo,
        // 骨端比皮肤短一截：按 1.08 补足到头顶（静息骨高 ≈ 0.93 身高，这是行业常见比例）
        height: (hi - lo) * 1.08,
        half_width: half_width.max(1e-3),
    })
}

/// 竖向段拉伸的一维映射：`[lo, hi]` 按 `1+k` 拉长，`[hi, 1]` 按比例压缩回 1。
/// 端点（0 / 1）位移恒为 0 —— 接地锚定与总高不变由此保证。
fn axial_y_offset(level: f32, lo: f32, hi: f32, k: f32) -> f32 {
    let span = (hi - lo).max(1e-6);
    let rest = (1.0 - hi).max(1e-6);
    if level <= lo {
        0.0
    } else if level <= hi {
        (level - lo) * k
    } else {
        let drop = span * k;
        let scale = (rest - drop) / rest;
        // 段内终点位移 drop，往上按压缩比例回落，到 level=1 恰好回到 0
        drop + (level - hi) * (scale - 1.0)
    }
}

/// 横向段拉伸：中轴到 `hi` 之间按 `1+k` 外扩，`hi..1` 压缩回边界 1。
fn axial_x_offset(lat: f32, lo: f32, hi: f32, k: f32) -> f32 {
    let span = (hi - lo).max(1e-6);
    let rest = (1.0 - hi).max(1e-6);
    if lat <= lo {
        0.0
    } else if lat <= hi {
        (lat - lo) * k
    } else {
        let push = span * k;
        let scale = (rest - push) / rest;
        push + (lat - hi) * (scale - 1.0)
    }
}

/// 生成全部体型形态键（按 [`BodyCatalog`] 的 morph 参数，P4 起 35 个）。
///
/// 解剖块参数（胸肌 / 腹直肌等）依赖骨架关节位置，这里一次性解析成
/// [`AnatomyAnchors`] 再交给 [`bake_body_shape_keys_with`]。
pub fn bake_body_shape_keys(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    catalog: &BodyCatalog,
    opts: &BodyFieldOptions,
) -> BodyFieldBake {
    let mut bake = BodyFieldBake::default();
    let Some(frame) = body_frame(skeleton, mesh) else {
        bake.skipped = catalog
            .params
            .iter()
            .filter(|p| p.morph.is_some())
            .map(|p| p.id.to_string())
            .collect();
        return bake;
    };
    bake.frame = Some(frame);

    // 尺寸不合理 = 占位网格 / 度量错误：宁可不烘，也不要在假网格上伪造形变。
    // 判据：网格垂直跨度占身高比例 < 50%（真人主体必然覆盖脚到颈）。
    let mut my_lo = f32::INFINITY;
    let mut my_hi = f32::NEG_INFINITY;
    for v in &mesh.vertices {
        my_lo = my_lo.min(v.position.y);
        my_hi = my_hi.max(v.position.y);
    }
    let mesh_ratio = if mesh.vertices.is_empty() {
        0.0
    } else {
        (my_hi - my_lo) / frame.height.max(1e-6)
    };
    if mesh_ratio < 0.5 {
        bake.skip_reason = Some(format!(
            "网格垂直跨度只有身高的 {:.0}%（{} 顶点），判定为占位网格，不烘焙体型形态键",
            mesh_ratio * 100.0,
            mesh.vertices.len()
        ));
        bake.skipped = catalog
            .params
            .iter()
            .filter(|p| p.morph.is_some())
            .map(|p| p.id.to_string())
            .collect();
        return bake;
    }

    let anchors = AnatomyAnchors::from_skeleton(skeleton);
    bake_body_shape_keys_with(mesh, frame, anchors.as_ref(), catalog, opts)
}

/// 在**给定参考系**上烘焙体型形态键（M5.2 起服装复用此入口）。
///
/// 身体与服装必须共用同一个 [`BodyFrame`]，产出的 delta 才「同源」：同一空间位置
/// 必得同一位移，服装才会与身体同步鼓起 / 拉长。服装网格自身只覆盖一小段身体，
/// 若让它按自己的包围盒推 frame，归一化高度与半宽都与身体不一致，同参数拉满时
/// 衣服与身体必然错位——这是本函数与 [`bake_body_shape_keys`] 拆开的原因。
///
/// 与 [`bake_body_shape_keys`] 的差异只有一处：**不做占位网格判定**。服装本来就只
/// 覆盖局部段落，用「垂直跨度 ≥ 50% 身高」去卡它只会把正常衣服判成占位。
pub fn bake_body_shape_keys_on(
    mesh: &MeshLod,
    frame: BodyFrame,
    catalog: &BodyCatalog,
    opts: &BodyFieldOptions,
) -> BodyFieldBake {
    bake_body_shape_keys_with(mesh, frame, None, catalog, opts)
}

/// 带解剖锚点的烘焙入口：**身体与服装共用**，才能让肌肉鼓包与衣服同步。
///
/// `anchors == None` 时解剖块参数会被跳过并写明原因（不是静默丢键）：不知道关节
/// 在哪就不能假装知道，否则胸肌会长到脖子上去。
pub fn bake_body_shape_keys_with(
    mesh: &MeshLod,
    frame: BodyFrame,
    anchors: Option<&AnatomyAnchors>,
    catalog: &BodyCatalog,
    opts: &BodyFieldOptions,
) -> BodyFieldBake {
    let mut bake = BodyFieldBake {
        frame: Some(frame),
        ..Default::default()
    };
    let n = mesh.vertices.len();
    let guard_y = frame.foot_y + frame.height * opts.head_guard;
    let center = Vec3::new(frame.origin.x, frame.origin.y, frame.origin.z);

    for param in &catalog.params {
        let Some(name) = param.morph else { continue };
        let Some(region) = region_of(param.id) else {
            bake.skipped.push(param.id.to_string());
            continue;
        };

        // ---- 解剖块：先把「这一参数作用在哪几个球心」算出来 ----
        let mut blocks: Vec<(Vec3, f32)> = Vec::new();
        if let Some(spec) = region.anatomy {
            let Some(anchors) = anchors else {
                bake.skipped.push(param.id.to_string());
                bake.notes.push(format!(
                    "参数 `{}` 是解剖块（锚点 {}），但本次烘焙没有骨架锚点，跳过",
                    param.id,
                    spec.anchor.label()
                ));
                continue;
            };
            let sides: &[f32] = if spec.pair { &[-1.0, 1.0] } else { &[1.0] };
            let mut missing = false;
            for &side in sides {
                let Some(base) = anchors.resolve(spec.anchor, side) else {
                    missing = true;
                    break;
                };
                let mirror = if spec.pair { side } else { 1.0 };
                let origin = base + Vec3::new(spec.offset.x * mirror, spec.offset.y, spec.offset.z);
                let rows = spec.rows.max(1) as i32;
                for r in 0..rows {
                    let dy = (r as f32 - (rows as f32 - 1.0) * 0.5) * spec.row_gap;
                    blocks.push((origin + Vec3::new(0.0, dy, 0.0), side));
                }
            }
            if missing {
                bake.skipped.push(param.id.to_string());
                bake.notes.push(format!(
                    "参数 `{}` 的锚点骨 `{}` 在骨架里找不到，跳过",
                    param.id,
                    spec.anchor.label()
                ));
                continue;
            }
        }

        let mut target = MorphTarget::new(name, n);
        let mut touched = 0usize;
        let mut peak = 0.0f32;
        let amp_mult = opts.amplitude_scale;

        for (vi, v) in mesh.vertices.iter().enumerate() {
            let p = v.position;
            if !region.affects_head && p.y >= guard_y {
                continue; // 头部带：体型绝不碰脸
            }
            let level = frame.level(p.y).clamp(0.0, 1.5);
            let lat = frame.lateral(p.x);

            let dpos = match region.shape {
                BodyShape::Radial => {
                    let dy = (level - region.lo) / region.hi.max(1e-4);
                    let w = (-(dy * dy) * opts.band_falloff).exp();
                    if w < 1e-3 {
                        continue;
                    }
                    let radial = Vec3::new(p.x - center.x, 0.0, p.z - center.z);
                    let len = radial.length();
                    if len < 1e-4 {
                        continue;
                    }
                    if region.lateral_only && lat < 0.25 {
                        continue;
                    }
                    let amp = region.amount * amp_mult * w;
                    if amp < 1e-4 {
                        continue;
                    }
                    radial.normalize() * amp
                }
                BodyShape::AxialY => {
                    if region.lateral_only && lat < 0.35 {
                        continue;
                    }
                    let k = region.amount * amp_mult;
                    let off = axial_y_offset(level, region.lo, region.hi, k);
                    if off.abs() < 1e-5 {
                        continue;
                    }
                    Vec3::new(0.0, off * frame.height, 0.0)
                }
                BodyShape::AxialX => {
                    if region.lateral_only && lat < 0.30 {
                        continue;
                    }
                    let k = region.amount * amp_mult;
                    let off = axial_x_offset(lat, region.lo, region.hi, k);
                    if off.abs() < 1e-5 {
                        continue;
                    }
                    let sign = frame.lateral_sign(p.x);
                    Vec3::new(off * frame.half_width * sign, 0.0, 0.0)
                }
                BodyShape::AxialZ => {
                    // 只有脚部高度带、且离中轴有前后延展的顶点才参与
                    let dy = (level - region.hi) / region.hi.max(1e-4);
                    let w = (-(dy * dy) * opts.band_falloff).exp();
                    if w < 0.05 {
                        continue;
                    }
                    let z = p.z - center.z;
                    if z.abs() < 1e-4 || lat < 0.05 {
                        continue;
                    }
                    let k = region.amount * amp_mult * w;
                    // 脚尖外移、脚跟也外移：按 |z| 的平方根分配，靠近踝关节处位移小
                    let weight = (z.abs() / (frame.half_width * 1.6)).clamp(0.0, 1.0);
                    Vec3::new(0.0, 0.0, z.signum() * z.abs() * k * weight)
                }
                BodyShape::HeadUniform => {
                    let k = region.amount * amp_mult;
                    if level < region.lo - 0.05 {
                        continue;
                    }
                    let pivot_y = frame.foot_y + region.lo * frame.height;
                    let pivot = Vec3::new(center.x, pivot_y, center.z);
                    let rel = p - pivot;
                    // 颈点以下迅速衰减，避免把肩膀一起放大
                    let w = ((level - region.lo) / 0.06).clamp(0.0, 1.0);
                    if w < 1e-3 {
                        continue;
                    }
                    rel * k * w
                }
                BodyShape::ShoulderSlope => {
                    if lat < 0.20 {
                        continue;
                    }
                    let dy = (level - (region.lo + region.hi) * 0.5)
                        / ((region.hi - region.lo) * 0.5).max(1e-4);
                    let w = (-(dy * dy) * opts.band_falloff).exp();
                    if w < 1e-3 {
                        continue;
                    }
                    // 外侧下沉更多：横向权重 × 高度带权重
                    let amp = region.amount * amp_mult * w * lat;
                    if amp < 1e-4 {
                        continue;
                    }
                    Vec3::new(0.0, -amp, 0.0)
                }
                BodyShape::Anatomy => {
                    let Some(spec) = region.anatomy else {
                        continue;
                    };
                    // 多个块取权重最大者（腹直肌 6 块、左右胸肌各一块），不做叠加，
                    // 叠加会让块与块的交界处出现双倍位移的硬棱。
                    let mut best: Option<(f32, f32)> = None;
                    for &(block_center, side) in &blocks {
                        let rel = p - block_center;
                        let t2 = rel.length_squared() / (spec.radius * spec.radius).max(1e-8);
                        if t2 > 9.0 {
                            continue;
                        }
                        let mut w = (-t2).exp();
                        // 朝向门控：把鼓包锁在身体前 / 后 / 侧，不绕圈
                        if spec.facing != AnatomyFacing::Any {
                            let dir = match spec.facing {
                                AnatomyFacing::Front => Vec3::Z,
                                AnatomyFacing::Back => -Vec3::Z,
                                AnatomyFacing::Side => Vec3::new(side, 0.0, 0.0),
                                AnatomyFacing::Any => Vec3::ZERO,
                            };
                            let h = Vec3::new(rel.x, 0.0, rel.z).normalize_or_zero();
                            let edge = spec.spread.clamp(0.02, std::f32::consts::PI).cos();
                            let cos = h.dot(dir);
                            if cos <= edge {
                                continue;
                            }
                            w *= ((cos - edge) / (1.0 - edge).max(1e-3)).clamp(0.0, 1.0);
                        }
                        // 锐度：ridge 越大越「脊 / 沟」，越小越圆丘
                        let sharp = 1.0 + spec.ridge.clamp(0.0, 1.0) * 5.0;
                        w = w.powf(sharp);
                        if w < 1e-3 {
                            continue;
                        }
                        if best.map(|(bw, _)| w > bw).unwrap_or(true) {
                            best = Some((w, side));
                        }
                    }
                    let Some((w, _side)) = best else { continue };
                    // 隆起方向 = 皮肤法线；法线退化（占位网格）时回落径向
                    let mut normal = v.normal;
                    if normal.length_squared() < 0.25 {
                        normal = Vec3::new(p.x - center.x, 0.0, p.z - center.z).normalize_or_zero();
                    }
                    if normal.length_squared() < 1e-6 {
                        continue;
                    }
                    normal.normalize() * (spec.depth * amp_mult * w)
                }
            };

            let amp = dpos.length();
            if amp < 1e-5 {
                continue;
            }
            let clamped = if amp > opts.max_delta {
                dpos * (opts.max_delta / amp)
            } else {
                dpos
            };
            // 法线随轮廓外扩轻微倾斜（球面外扩时法线不变，这里给 30% 的斜量让着色过渡自然）
            let dnormal = if matches!(region.shape, BodyShape::Radial) {
                -Vec3::new(clamped.x, 0.0, clamped.z).normalize_or_zero()
                    * (clamped.length() / frame.height.max(1e-3))
                    * 0.30
            } else {
                Vec3::ZERO
            };
            target.deltas[vi] = MorphDelta {
                position: clamped,
                normal: dnormal,
                tangent: Vec3::ZERO,
            };
            touched += 1;
            peak = peak.max(clamped.length());
        }

        if touched == 0 {
            bake.skipped.push(param.id.to_string());
            continue;
        }
        debug_assert!(name.starts_with(BODY_MORPH_PREFIX));
        bake.stats.push(BodyMorphStat {
            name: name.to_string(),
            param: param.id.to_string(),
            touched,
            peak,
        });
        bake.targets.push(target);
    }
    bake
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_core::Transform;
    use nh_mesh::Vertex;

    fn rig() -> Skeleton {
        let mut s = Skeleton::new("field_rig");
        let root = s.add_bone("root", None, Transform::IDENTITY).unwrap();
        let pelvis = s
            .add_bone(
                "pelvis",
                Some(root),
                Transform::from_translation(Vec3::new(0.0, 0.95, 0.0)),
            )
            .unwrap();
        let spine = s
            .add_bone(
                "spine_01",
                Some(pelvis),
                Transform::from_translation(Vec3::new(0.0, 0.15, 0.0)),
            )
            .unwrap();
        let spine2 = s
            .add_bone(
                "spine_02",
                Some(spine),
                Transform::from_translation(Vec3::new(0.0, 0.12, 0.0)),
            )
            .unwrap();
        let spine3 = s
            .add_bone(
                "spine_03",
                Some(spine2),
                Transform::from_translation(Vec3::new(0.0, 0.10, 0.0)),
            )
            .unwrap();
        let neck = s
            .add_bone(
                "neck_01",
                Some(spine3),
                Transform::from_translation(Vec3::new(0.0, 0.12, 0.0)),
            )
            .unwrap();
        // head 骨端停在 1.69（≈ 0.93 × 网格顶 1.70），body_frame 会再按 1.08 补足到头顶；
        // 骨端比网格高太多会把身高算大，头带（>= 0.90 身高）就一个顶点都落不进去了。
        s.add_bone(
            "head",
            Some(neck),
            Transform::from_translation(Vec3::new(0.0, 0.25, 0.0)),
        )
        .unwrap();
        // 左右对称的四肢 / 锁骨链：解剖块锚点要靠这些骨定位（P3 起必需）
        for (sign, suffix) in [(-1.0f32, "l"), (1.0f32, "r")] {
            let clav = s
                .add_bone(
                    &format!("clavicle_{suffix}"),
                    Some(spine3),
                    Transform::from_translation(Vec3::new(sign * 0.04, 0.05, 0.02)),
                )
                .unwrap();
            let arm = s
                .add_bone(
                    &format!("upperarm_{suffix}"),
                    Some(clav),
                    Transform::from_translation(Vec3::new(sign * 0.10, -0.02, 0.0)),
                )
                .unwrap();
            let fore = s
                .add_bone(
                    &format!("lowerarm_{suffix}"),
                    Some(arm),
                    Transform::from_translation(Vec3::new(sign * 0.05, -0.28, 0.0)),
                )
                .unwrap();
            let _ = fore;
            let thigh = s
                .add_bone(
                    &format!("thigh_{suffix}"),
                    Some(pelvis),
                    Transform::from_translation(Vec3::new(sign * 0.09, -0.05, 0.0)),
                )
                .unwrap();
            s.add_bone(
                &format!("calf_{suffix}"),
                Some(thigh),
                Transform::from_translation(Vec3::new(sign * 0.02, -0.42, 0.0)),
            )
            .unwrap();
        }
        s
    }

    /// 人造「圆柱人」：绕骨盆中轴一圈顶点 + 头部顶点，用于验证高度带与头部闸门。
    /// 横向 24 段：窄角解剖块（胸沟 spread 0.32）在 8 段圆上会被角度门控整列切掉，
    /// 分辨率至少要接近真实资产才有代表性。
    fn cylinder_mesh(rings: usize) -> MeshLod {
        let mut m = MeshLod::new();
        for i in 0..rings {
            let y = 0.05 + (i as f32) * 1.65 / (rings as f32);
            for k in 0..24 {
                let a = k as f32 * std::f32::consts::TAU / 24.0;
                m.vertices.push(Vertex {
                    position: Vec3::new(0.16 * a.cos(), y, 0.01 + 0.12 * a.sin()),
                    ..Vertex::default()
                });
            }
        }
        m
    }

    #[test]
    fn bakes_all_35_targets_on_body_mesh() {
        let catalog = BodyCatalog::default_human();
        let mesh = cylinder_mesh(60);
        let bake = bake_body_shape_keys(&mesh, &rig(), &catalog, &BodyFieldOptions::default());
        assert!(
            bake.skipped.is_empty(),
            "未烘焙: {:?} / {:?}",
            bake.skipped,
            bake.notes
        );
        assert_eq!(bake.targets.len(), 35, "35 个 morph 参数应全部烘焙成功");
        assert!(bake.notes.is_empty(), "不应有跳过说明: {:?}", bake.notes);
        assert_eq!(bake.stats.len(), 35);
        for t in &bake.targets {
            assert!(t.name.starts_with(BODY_MORPH_PREFIX));
            assert_eq!(t.len(), mesh.vertices.len());
            assert!(
                t.deltas.iter().any(|d| d.position.length() > 1e-4),
                "{} 烘出来是空位移",
                t.name
            );
        }
    }

    #[test]
    fn head_band_is_untouched_by_body_params() {
        let catalog = BodyCatalog::default_human();
        let mesh = cylinder_mesh(60);
        let bake = bake_body_shape_keys(&mesh, &rig(), &catalog, &BodyFieldOptions::default());
        let frame = bake.frame.unwrap();
        for t in &bake.targets {
            // 头身比 / 颈长是唯一允许动头部的两个
            if t.name == "nh_body_head_ratio" || t.name == "nh_body_neck_length" {
                continue;
            }
            for (vi, v) in mesh.vertices.iter().enumerate() {
                if frame.level(v.position.y) > 0.93 {
                    assert_eq!(t.deltas[vi].position, Vec3::ZERO, "{} 把头部带歪了", t.name);
                }
            }
        }
    }

    #[test]
    fn shoulder_width_peaks_near_shoulder_band() {
        let catalog = BodyCatalog::default_human();
        let mesh = cylinder_mesh(60);
        let bake = bake_body_shape_keys(&mesh, &rig(), &catalog, &BodyFieldOptions::default());
        let t = bake
            .targets
            .iter()
            .find(|t| t.name == "nh_body_shoulder_width")
            .unwrap();
        let frame = bake.frame.unwrap();
        let (mut best_i, mut best) = (0usize, 0.0f32);
        for (i, d) in t.deltas.iter().enumerate() {
            if d.position.length() > best {
                best = d.position.length();
                best_i = i;
            }
        }
        let level = frame.level(mesh.vertices[best_i].position.y);
        assert!(
            (level - 0.80).abs() < 0.10,
            "肩宽峰值应在 0.80 身高附近，实际 {level}"
        );
    }

    #[test]
    fn length_morphs_are_ground_anchored() {
        let catalog = BodyCatalog::default_human();
        let mesh = cylinder_mesh(60);
        let bake = bake_body_shape_keys(&mesh, &rig(), &catalog, &BodyFieldOptions::default());
        let frame = bake.frame.unwrap();
        let foot_level = 0.0;
        let top_level = 1.0;
        for name in [
            "nh_body_leg_length",
            "nh_body_calf_length",
            "nh_body_torso_length",
            "nh_body_neck_length",
        ] {
            let t = bake.targets.iter().find(|t| t.name == name).unwrap();
            let (mut foot_max, mut top_max) = (0.0f32, 0.0f32);
            for (vi, v) in mesh.vertices.iter().enumerate() {
                let lv = frame.level(v.position.y);
                if lv <= foot_level + 1e-3 {
                    foot_max = foot_max.max(t.deltas[vi].position.length());
                }
                if lv >= top_level - 1e-3 {
                    top_max = top_max.max(t.deltas[vi].position.length());
                }
            }
            assert!(
                foot_max < 1e-3,
                "{name} 把脚底抬离地面 {foot_max:.4}m（违反接地锚定）"
            );
            assert!(
                top_max < 1e-3,
                "{name} 改了头顶高度 {top_max:.4}m（总高应不变）"
            );
        }
    }

    #[test]
    fn placeholder_mesh_reports_honest_skip() {
        // 三点占位三角形，且位置全在脚底附近 → 躯干带无顶点，应如实进 skipped
        let mut mesh = MeshLod::new();
        for p in [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.1, 0.0, 0.0),
            Vec3::new(0.0, 0.02, 0.0),
        ] {
            mesh.vertices.push(Vertex {
                position: p,
                ..Vertex::default()
            });
        }
        let bake = bake_body_shape_keys(
            &mesh,
            &rig(),
            &BodyCatalog::default_human(),
            &BodyFieldOptions::default(),
        );
        assert!(bake.targets.is_empty(), "占位网格不应伪造形变");
        assert_eq!(bake.skipped.len(), 35);
        assert!(
            bake.skip_reason
                .as_deref()
                .unwrap_or("")
                .contains("占位网格"),
            "必须如实说明跳过原因: {:?}",
            bake.skip_reason
        );
    }
}
