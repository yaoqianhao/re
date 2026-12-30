//! 捏脸静态形态键（`shape_*`）的程序化顶点级形变场生成器。
//!
//! 为什么需要它：`dist/assets/shape-keys-required.md` 要求 16 个 `shape_*` 静态形状键
//! （5 必须 + 11 可选）。这些形变是**纯几何的局部鼓包 / 凹陷**（鼻翼外扩、双眼皮褶、
//! 卧蚕、人中长度……），骨骼旋转做不出来；美术手搓又无法随 `FaceShapeCatalog` 的参数
//! 自动长出来。本模块把它们做成「锚定在面骨上、吸附到皮肤表面的紧凑形变场」：
//!
//! 1. **命名**：严格取自 [`SHAPE_KEYS`]，与 `FaceShapeCatalog` 的 `MorphDriver::morph`
//!    逐字一致，且全部 `shape_` 前缀——不占用 ARKit 52 通道名（两套命名空间互不冲突，
//!    否则面捕会把捏脸形变当成表情清掉）。
//! 2. **作用范围**：顶点必须同时满足「被面骨刷到权重」与「落在头部球内」，因此身体顶点
//!    增量恒为 0（与 [`crate::bake::bake_arkit_morphs`] 同一道闸门）。
//! 3. **幅度**：单键单顶点封顶 [`ShapeFieldOptions::max_delta`]；16 键全开时同顶点叠加
//!    由 [`enforce_stacked_budget`] 等比压缩到 [`ShapeFieldOptions::max_stacked`] 以内，
//!    保持各键方向比例不变（保形），避免极端组合把脸撕开。
//! 4. **几何基**：面骨偏移按 `+X 右 / +Y 上 / +Z 前` 声明，但实际资产可能是镜像 / 旋转过的
//!    head。这里不硬编码朝向：前向取面部顶点法线均值（正面法线在侧向与纵向互相抵消），
//!    右 / 上用叉乘补正交，左右侧由锚点实际坐标判定。
//! 5. **吸附**：面骨是「近似骨架」，皮肤表面离骨有 10~50mm（下巴最远）。形变场中心一律
//!    通过 [`SurfaceProbe::snap`] 吸附到最近的受权重顶点，保证捏的是看得见的皮，不是骨。

use glam::Vec3;
use nh_mesh::{MeshLod, MorphDelta, MorphTarget};
use nh_skeleton::Skeleton;

use crate::bake::FaceWeights;
use crate::band::BandOptions;
use crate::channel::ARKIT_52;
use crate::rig::FaceRig;

/// 必须建的 5 个形态键（纯形态键参数，缺了滑杆就是死的）。
///
/// 注意：M3 新增的 `pupil_size` 不在这里——瞳孔改走材质域 `mat_iris_scale`，
/// 几何层面没有对应形态键（见 `nh_customize::face_shape` 里的说明）。
pub const REQUIRED_SHAPE_KEYS: [&str; 5] = [
    "shape_alar_width",
    "shape_double_eyelid",
    "shape_eye_bag",
    "shape_nose_bridge_depth",
    "shape_philtrum_length",
];

/// 可选建的 15 个形态键（有骨骼近似，建了更精细）。
pub const OPTIONAL_SHAPE_KEYS: [&str; 15] = [
    "shape_cheekbone_high",
    "shape_chin_point",
    "shape_eye_depth",
    "shape_eye_position",
    "shape_eye_size",
    "shape_eye_tilt",
    "shape_face_fullness",
    "shape_face_width",
    "shape_forehead_slope",
    "shape_forehead_width",
    "shape_jaw_angle",
    "shape_mouth_corner_up",
    "shape_nose_height",
    "shape_nose_tip",
    "shape_nose_tip_up",
];

/// 形态键总数。
pub const SHAPE_KEY_COUNT: usize = 20;

/// 20 个形态键全集，顺序 = 交付清单顺序（必须 5 → 可选 15）。
pub const SHAPE_KEYS: [&str; SHAPE_KEY_COUNT] = [
    "shape_alar_width",
    "shape_double_eyelid",
    "shape_eye_bag",
    "shape_nose_bridge_depth",
    "shape_philtrum_length",
    "shape_cheekbone_high",
    "shape_chin_point",
    "shape_eye_depth",
    "shape_eye_position",
    "shape_eye_size",
    "shape_eye_tilt",
    "shape_face_fullness",
    "shape_face_width",
    "shape_forehead_slope",
    "shape_forehead_width",
    "shape_jaw_angle",
    "shape_mouth_corner_up",
    "shape_nose_height",
    "shape_nose_tip",
    "shape_nose_tip_up",
];

/// 形变场生成参数。
#[derive(Clone, Copy, Debug)]
pub struct ShapeFieldOptions {
    /// 头部球形闸门半径（米，× `rig.scale`）：球外顶点一律视为身体。
    pub head_radius: f32,
    /// 单键单顶点位移上限（米，× `rig.scale`）。
    pub max_delta: f32,
    /// 全部形态键叠加时同顶点位移上限（米，× `rig.scale`）。
    pub max_stacked: f32,
    /// 形变场中心吸附搜索半径（米，× `rig.scale`）：找不到皮肤顶点时退回骨点。
    pub snap_radius: f32,
    /// 单键可见性下限（米，× `rig.scale`）：峰值低于它的键整体抬到该值，避免「建了等于没建」。
    pub min_visible: f32,
    /// P3-2 A 稿程序化衰减带：`None` = 历史 `poly4` 紧凑支撑核（默认关态，产物与 18b901c
    /// 逐字节一致）；`Some` = 方案 §5 的 `exp` 衰减带（见 [`crate::band`]）。
    pub band: Option<BandOptions>,
}

impl Default for ShapeFieldOptions {
    fn default() -> Self {
        Self {
            head_radius: 0.26,
            // 单键 6mm：鼻翼外扩 / 下巴尖这类捏脸量级的极值，超过就不是「形状键」而是「变形」
            max_delta: 0.006,
            // 16 键同点叠加 20mm：约为头宽的 1/8，再大会出现自穿插
            max_stacked: 0.020,
            // 45mm：覆盖「下巴骨 → 颏部皮肤」这段最远的骨皮距离
            snap_radius: 0.045,
            // 3mm：与 ARKit 通道的可见性闸门同口径，低于这个量级在 UE 里看不出来
            min_visible: 0.003,
            // 默认关态：走历史 poly4 核，不进衰减带（保证不带开关时产物不变）
            band: None,
        }
    }
}

/// 头部局部坐标系（模型空间）：所有形变场都以它为基底声明偏移与方向。
#[derive(Clone, Debug)]
pub struct FaceFrame {
    /// 面骨根（`face_root`）位置，也是头部球形闸门的球心。
    pub origin: Vec3,
    /// +右（角色自身右侧）。
    pub right: Vec3,
    /// +上。
    pub up: Vec3,
    /// +前（脸朝向）。
    pub front: Vec3,
    /// 面部缩放（1.0 = 标准 15cm 耳距）。
    pub scale: f32,
    anchors: Vec<(String, Vec3)>,
}

impl FaceFrame {
    /// 从「网格 + 骨架 + 面骨绑定」推出坐标系与锚点。
    ///
    /// 前向用面部顶点法线加权均值；退化时回退到「眼线中点 → 鼻梁」方向。
    pub fn from_scene(
        mesh: &MeshLod,
        skeleton: &Skeleton,
        rig: &FaceRig,
        face: &FaceWeights,
    ) -> Option<Self> {
        let origin = skeleton.rest_global_of(rig.face_root).translation;
        let anchors: Vec<(String, Vec3)> = rig
            .bindings
            .iter()
            .map(|b| (b.name.clone(), skeleton.rest_global_of(b.bone).translation))
            .collect();

        let mut sum = Vec3::ZERO;
        let mut weight_sum = 0.0f32;
        for (vi, vtx) in mesh.vertices.iter().enumerate() {
            let Some(fw) = face.weights.get(vi) else {
                continue;
            };
            let w: f32 = fw.iter().map(|inf| inf.weight).sum();
            if w <= 1e-4 {
                continue;
            }
            sum += vtx.normal * w;
            weight_sum += w;
        }

        // 轴序优先用解剖锚点（双眼 / 眉唇 / 鼻尖）：它们来自面骨绑定，方向是确定的。
        //
        // 为什么不能只信法线：`sum(w · n)` 是**朝上面积主导**的量——头顶、额面大片朝上，
        // 下颌底面又少又小，两侧朝左右互相抵消，前后两面也互相抵消。真实资产实测
        // （default_mannequin_human）头区法线均值归一化后是 (−0.06, +1.00, −0.02)，
        // 即「头顶＝前」。原实现据此建出的坐标系整体转了 90°：`up` 落到世界 ±X、
        // `front` 落到世界 ±Y，于是所有 `at(anchor, lat, vert, fwd)` 偏移全部错位，
        // 20 个 shape 键里只有 snap 恰好碰到少数顶点（实测 1~33 个顶点，且方向与语义不符，
        // 如 `shape_mouth_corner_up` 的均值分量是 X+2.99 / Y+0.18）。
        //
        // 法线保留为兜底：面骨锚点缺失（自定义 rig）时才退回原路径。
        let normal_front = if weight_sum > 1e-6 {
            sum / weight_sum
        } else {
            Vec3::ZERO
        };
        let axes = Self::axes_from_anchors(&anchors).or_else(|| {
            if normal_front.length() < 1e-6 {
                return None;
            }
            let front = normal_front.normalize();
            let mut right = front.cross(Vec3::Y);
            if right.length() < 1e-3 {
                // 脸朝正上/正下时与 Y 轴平行，退化到 X 轴叉乘
                right = front.cross(Vec3::X);
            }
            if right.length() < 1e-6 {
                return None;
            }
            let right = right.normalize();
            let up = right.cross(front).normalize_or_zero();
            if up.length() < 1e-6 {
                return None;
            }
            Some((right, up, front))
        });
        let (right, up, front) = axes?;

        Some(Self {
            origin,
            right,
            up,
            front,
            scale: if rig.scale > 1e-4 { rig.scale } else { 1.0 },
            anchors,
        })
    }

    fn midpoint(anchors: &[(String, Vec3)], a: &str, b: &str) -> Option<Vec3> {
        Some((find(anchors, a)? + find(anchors, b)?) * 0.5)
    }

    /// 用面骨锚点建正交坐标轴，返回 `(right, up, front)`，满足解剖右手系 `right × up = front`。
    ///
    /// - `right`：右眼 − 左眼（退化：右耳 − 左耳），即角色自身的横向；
    /// - `up`：眉中点 − 唇中点（退化：眼中点 − 唇中点 / 眼中点 − 下颌），对 `right` 施密特正交；
    /// - `front`：`right × up`（右手系：右 × 上 = 前；写成 `up × right` 会得到 `−Z`，
    ///   再靠鼻尖翻转只会把 `right` 一起翻成 `−X`，横向轴就反了）；
    /// - 符号校验：鼻尖必须落在 `front` 正侧，否则按镜像资产翻转 `right` / `front`。
    ///
    /// 任一关键锚点缺失就返回 `None`，由调用方退回法线路径。
    fn axes_from_anchors(anchors: &[(String, Vec3)]) -> Option<(Vec3, Vec3, Vec3)> {
        let eye_r = find(anchors, "face_eye_r");
        let eye_l = find(anchors, "face_eye_l");
        let eye_mid = Self::midpoint(anchors, "face_eye_l", "face_eye_r");
        let lateral = match (eye_r, eye_l) {
            (Some(r), Some(l)) if (r - l).length() > 1e-4 => r - l,
            _ => {
                let ear_r = find(anchors, "face_ear_r");
                let ear_l = find(anchors, "face_ear_l");
                match (ear_r, ear_l) {
                    (Some(r), Some(l)) if (r - l).length() > 1e-4 => r - l,
                    _ => return None,
                }
            }
        };
        let right = lateral.normalize();

        let brow_mid = Self::midpoint(anchors, "face_brow_l", "face_brow_r");
        let lip_mid = Self::midpoint(anchors, "face_lip_upper_l", "face_lip_upper_r")
            .or_else(|| Self::midpoint(anchors, "face_lip_lower_l", "face_lip_lower_r"));
        let jaw = find(anchors, "face_jaw");
        let up_raw = brow_mid
            .zip(lip_mid)
            .map(|(b, l)| b - l)
            .or_else(|| eye_mid.zip(lip_mid).map(|(e, l)| e - l))
            .or_else(|| eye_mid.zip(jaw).map(|(e, j)| e - j))?;
        let up = up_raw - right * up_raw.dot(right);
        if up.length() < 1e-4 {
            return None;
        }
        let up = up.normalize();

        let mut front = right.cross(up).normalize_or_zero();
        if front.length() < 1e-6 {
            return None;
        }
        let mut right = right;
        // 鼻尖校验前向符号：镜像资产（右眼在世界 −X）会得到反向的 front
        if let Some(nose) = find(anchors, "face_nose") {
            let nose_dir = match eye_mid {
                Some(eye_mid) => nose - eye_mid,
                None => nose - find(anchors, "face_brow_l").unwrap_or(nose),
            };
            if nose_dir.dot(front) < 0.0 {
                right = -right;
                front = -front;
            }
        }
        Some((right, up, front))
    }

    /// 面骨锚点（模型空间）。
    pub fn anchor(&self, name: &str) -> Option<Vec3> {
        find(&self.anchors, name)
    }

    /// 锚点 +「右 / 上 / 前」偏移（米，会乘 `scale`）。
    pub fn at(&self, anchor: Vec3, lateral: f32, vertical: f32, forward: f32) -> Vec3 {
        anchor + (self.right * lateral + self.up * vertical + self.front * forward) * self.scale
    }

    /// 「右 / 上 / 前」方向向量（自动归一化）。
    pub fn dir(&self, lateral: f32, vertical: f32, forward: f32) -> Vec3 {
        (self.right * lateral + self.up * vertical + self.front * forward).normalize_or_zero()
    }

    /// 锚点在镜像平面哪一侧：`+1` 沿 `right` 正方向，`-1` 反之。
    ///
    /// 不依赖 `face_eye_l` / `face_eye_r` 的命名（不同资产可能镜像导出）。
    pub fn side(&self, p: Vec3) -> f32 {
        if (p - self.origin).dot(self.right) < 0.0 {
            -1.0
        } else {
            1.0
        }
    }
}

fn find(anchors: &[(String, Vec3)], name: &str) -> Option<Vec3> {
    anchors.iter().find(|(n, _)| n == name).map(|(_, p)| *p)
}

/// 「骨点 → 皮肤表面」吸附器：把解剖学探针落到真实受权重顶点上。
pub struct SurfaceProbe<'a> {
    pub frame: &'a FaceFrame,
    mesh: &'a MeshLod,
    face: &'a FaceWeights,
    radius: f32,
}

impl<'a> SurfaceProbe<'a> {
    pub fn new(
        frame: &'a FaceFrame,
        mesh: &'a MeshLod,
        face: &'a FaceWeights,
        radius: f32,
    ) -> Self {
        Self {
            frame,
            mesh,
            face,
            radius,
        }
    }

    fn covered(&self, vi: usize) -> bool {
        self.face
            .weights
            .get(vi)
            .map(|w| w.iter().any(|inf| inf.weight > 1e-4))
            .unwrap_or(false)
    }

    /// 返回离探针最近的受权重顶点位置。
    ///
    /// 两段式：先在 `radius` 内找；找不到（例如颏部骨点埋在下颌里、皮肤在外 5cm 处）
    /// 再退化为「全局最近受权重顶点」，但仍受 `4 × radius` 硬上限约束——防止把形变场
    /// 甩到耳朵或脖子上。都失败时原样返回探针（该键随后因无顶点受影响而跳过）。
    pub fn snap(&self, probe: Vec3) -> Vec3 {
        let mut best: Option<(f32, Vec3)> = None;
        for (vi, vtx) in self.mesh.vertices.iter().enumerate() {
            if !self.covered(vi) {
                continue;
            }
            let d = vtx.position.distance(probe);
            if d > self.radius {
                continue;
            }
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, vtx.position));
            }
        }
        if let Some((_, p)) = best {
            return p;
        }
        // 回退：全局最近受权重顶点（3D 距离，不要求落在半径内）
        let mut nearest: Option<(f32, Vec3)> = None;
        for (vi, vtx) in self.mesh.vertices.iter().enumerate() {
            if !self.covered(vi) {
                continue;
            }
            let d = vtx.position.distance(probe);
            if nearest.map(|(bd, _)| d < bd).unwrap_or(true) {
                nearest = Some((d, vtx.position));
            }
        }
        match nearest {
            Some((d, p)) if d <= self.radius * 4.0 => p,
            _ => probe,
        }
    }

    /// 沿「前 / 后」轴把探针投影到皮肤表面：**只修深度，不改高度与横向位置**。
    ///
    /// 与 [`Self::snap`] 的差别在于「找最近点」的度量：
    ///
    /// - `snap` 找三维最近点。额头这类「皮肤离骨远、上下又贴着眉弓」的部位，最近点往往是
    ///   下方 2~3cm 的眉骨顶点，于是额部形变场中心被搬到眉骨上——这正是「额宽只推动
    ///   24 个眉顶点」的成因。
    /// - `project` 先在探针的竖直 / 横向位置开一个管状邻域，再在管内挑前后距离最小的顶点，
    ///   场中心因此落在**同一个解剖高度**的皮肤上。
    ///
    /// 管半径 = `0.35 × snap_radius`；管内无顶点时退回 [`Self::snap`]。
    pub fn project(&self, probe: Vec3) -> Vec3 {
        let tube = self.radius * 0.35;
        let max_depth = self.radius * 2.0;
        let mut best: Option<(f32, f32, Vec3)> = None;
        for (vi, vtx) in self.mesh.vertices.iter().enumerate() {
            if !self.covered(vi) {
                continue;
            }
            let rel = vtx.position - probe;
            let depth = rel.dot(self.frame.front);
            let radial = (rel - self.frame.front * depth).length();
            if radial > tube || depth.abs() > max_depth {
                continue;
            }
            let key = (radial, depth.abs());
            if best.map(|(br, bd, _)| key < (br, bd)).unwrap_or(true) {
                best = Some((key.0, key.1, vtx.position));
            }
        }
        match best {
            Some((_, _, p)) => p,
            None => self.snap(probe),
        }
    }
}

/// 形变场推力方向。
#[derive(Clone, Copy, Debug)]
pub enum LobeDir {
    /// 固定方向（模型空间单位向量）。
    Fixed(Vec3),
    /// 从 lobe 中心向外径向膨胀（鼓包 / 缩瘤）。
    Radial,
}

/// 位移幅值沿某个轴的线性梯度。
///
/// 用于「矢状倾角」这类**梯度形变**：额骨鳞部越往上（越靠发际线）后推越多，眉间一带
/// 完全不动，两者之差才是倾角。若整块额头等量后推，量到的是「额头整体平移」，不是倾角。
///
/// 梯度只缩放推力幅值，不改核函数与影响半径，因此局部性、叠加预算、身体泄漏三道闸门
/// 的结论都不受影响。
#[derive(Clone, Copy, Debug)]
pub struct LobeGrad {
    /// 梯度轴（单位向量，通常为 `up` 或 `front`）。
    pub axis: Vec3,
    /// 轴原点（模型空间）。
    pub origin: Vec3,
    /// 沿轴距离 ≤ `from` 处因子 0（这一端不动）。
    pub from: f32,
    /// 沿轴距离 ≥ `to` 处因子 1（这一端推满）。
    pub to: f32,
}

impl LobeGrad {
    /// 线性因子，夹在 `[0, 1]`。
    pub fn factor(&self, p: Vec3) -> f32 {
        let span = self.to - self.from;
        if span.abs() < 1e-6 {
            return 1.0;
        }
        (((p - self.origin).dot(self.axis) - self.from) / span).clamp(0.0, 1.0)
    }
}

/// 单个局部形变场（紧凑支撑的平滑核）。
#[derive(Clone, Copy, Debug)]
pub struct Lobe {
    /// 场中心（模型空间，米）——已吸附到皮肤表面。
    pub center: Vec3,
    /// 影响半径（米）：半径外权重严格为 0，保证局部性。
    pub radius: f32,
    /// 推力方向。
    pub dir: LobeDir,
    /// 中心处最大位移（米）。
    pub amount: f32,
    /// 幅值的轴向梯度（`None` = 整场等幅推力）。
    pub grad: Option<LobeGrad>,
}

/// 形态键形变场的内核标签：紧凑支撑四次核 `w = (1 - t²)²`。
///
/// 与 [`Lobe::weight`] 严格一一对应，改核函数必须同步改这里——`extras.neohuman.p3_expression.bands.kernel`
/// 直接引用该标签，是下游判断「这个 GLB 的形变场用哪套衰减」的唯一依据。
pub const LOBE_KERNEL: &str = "poly4";

impl Lobe {
    /// 平滑权重：`t = d/r` 时 `w = (1 - t²)²`，中心 1、边界 0 且一阶导为 0（无硬边）。
    pub fn weight(&self, p: Vec3) -> f32 {
        let r = self.radius.max(1e-5);
        let t = (p - self.center).length() / r;
        if t.is_nan() || t >= 1.0 {
            return 0.0;
        }
        let s = 1.0 - t * t;
        s * s
    }

    /// 单位推力方向。
    pub fn unit(&self, p: Vec3) -> Vec3 {
        match self.dir {
            LobeDir::Fixed(d) => d,
            LobeDir::Radial => (p - self.center).normalize_or_zero(),
        }
    }

    /// 该点的幅值梯度因子（`1.0` = 等幅）。
    pub fn grad_factor(&self, p: Vec3) -> f32 {
        self.grad.map(|g| g.factor(p)).unwrap_or(1.0)
    }
}

/// 单个形态键的体检行：(名称, 最大位移 mm, 影响顶点数)。
pub type ShapeKeyStat = (String, f32, usize);

/// 叠加预算压缩结果。
#[derive(Clone, Copy, Debug, Default)]
pub struct StackBudget {
    /// 压缩前同顶点最大叠加位移（米）。
    pub before: f32,
    /// 压缩后同顶点最大叠加位移（米）。
    pub after: f32,
    /// 被压缩的顶点数。
    pub clamped: usize,
}

/// 形态键烘焙总览。
#[derive(Clone, Debug, Default)]
pub struct ShapeKeyBake {
    pub targets: Vec<MorphTarget>,
    pub budget: StackBudget,
    /// 叠加后同顶点最大位移（米）。
    pub stacked_max: f32,
    /// 身体顶点上的最大位移（米），应恒为 0。
    pub body_leak: f32,
    /// 可见性整形明细：`(键名, 整形前峰值, 整形后峰值)`，单位米。
    pub visibility: Vec<(String, f32, f32)>,
    /// P3-2 A 稿衰减带的 F2 判据实测（关态为空报告，`rows` 为空）。
    pub band: crate::band::BandReport,
}

/// 生成全部 16 个 `shape_*` morph，并统一压进叠加预算。
///
/// 返回顺序与 [`SHAPE_KEYS`] 一致；某个键在当前网格上没有任何顶点受影响时会被跳过
/// （例如该资产没有眼睑细节顶点），交由 `verify` 报 `MORPH_MISSING`。
pub fn bake_shape_key_morphs(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
) -> Vec<MorphTarget> {
    bake_shape_keys(mesh, skeleton, rig, face, opts).targets
}

/// 同上，但返回完整体检数据（叠加预算 / 身体泄漏），供报告与验收使用。
pub fn bake_shape_keys(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
) -> ShapeKeyBake {
    let mut out = ShapeKeyBake::default();
    let Some(frame) = FaceFrame::from_scene(mesh, skeleton, rig, face) else {
        return out;
    };
    if let Some(band) = opts.band {
        // ---- P3-2 A 稿：程序化衰减带（§5） ----
        // 走独立分支而非在 `shape_key_morph` 里分叉：关态的代码路径一个字节都没动。
        let adjacent = crate::band::MeshAdjacency::build(mesh);
        let mut rows = Vec::new();
        let mut fields = Vec::new();
        let mut no_field: Vec<(String, String)> = Vec::new();
        for name in SHAPE_KEYS.iter() {
            let probe = SurfaceProbe::new(&frame, mesh, face, opts.snap_radius * frame.scale);
            let Some(lobes) = shape_lobes(name, &probe) else {
                no_field.push((
                    (*name).to_string(),
                    "该资产在此键的解剖位置上找不到可投影表面（lobe 空）".to_string(),
                ));
                continue;
            };
            let Some(field) =
                crate::band::band_field(name, &lobes, mesh, face, &frame, &adjacent, opts, &band)
            else {
                no_field.push((
                    (*name).to_string(),
                    "场为空（R1 内无过闸门顶点或无位移）".to_string(),
                ));
                continue;
            };
            rows.push(crate::band::BandKeyStat::of(&field, &band));
            fields.push(field);
        }
        out.targets = fields
            .iter()
            .map(crate::band::BandField::to_target)
            .collect();
        let mut report = crate::band::BandReport::from_rows(
            rows,
            adjacent.edge_median() * 1000.0,
            band.smooth_passes,
        );
        report.opposite_violations = crate::band::opposite_pairs(&fields, &band);
        report.no_field = no_field;
        // §4.2 对 P3-2 的要求：关掉烘焙端强制抬升（`MIN_VISIBLE` 只报 warn 不整形）。
        // 因此这里**不**调用 `normalize_shape_visibility` / `lift_peak`，只把峰值过低的键
        // 记进 `below_visible` 让报告如实暴露，避免用抬升把 F2 的峰值区间验成假绿灯。
        report.below_visible = fields
            .iter()
            .filter(|f| f.peak() < opts.min_visible * frame.scale)
            .map(|f| (f.name.clone(), f.peak_mm()))
            .collect();
        out.band = report;
        out.budget = enforce_stacked_budget(&mut out.targets, band.max_stacked * frame.scale);
        out.stacked_max = stacked_extremes(&out.targets).0;
        out.body_leak = body_leak(&out.targets, face);
        return out;
    }
    out.targets = SHAPE_KEYS
        .iter()
        .filter_map(|name| shape_key_morph(name, &frame, mesh, face, opts))
        .collect();
    // 先做可见性整形，再压叠加预算：整形只抬「太弱」的键，压预算才是全局终裁。
    out.visibility = normalize_shape_visibility(
        &mut out.targets,
        opts.min_visible * frame.scale,
        opts.max_delta * frame.scale,
    );
    out.budget = enforce_stacked_budget(&mut out.targets, opts.max_stacked * frame.scale);
    out.stacked_max = stacked_extremes(&out.targets).0;
    out.body_leak = body_leak(&out.targets, face);
    out
}

/// 生成单个形态键的 morph target；无顶点受影响时返回 `None`。
pub fn shape_key_morph(
    name: &str,
    frame: &FaceFrame,
    mesh: &MeshLod,
    face: &FaceWeights,
    opts: &ShapeFieldOptions,
) -> Option<MorphTarget> {
    let probe = SurfaceProbe::new(frame, mesh, face, opts.snap_radius * frame.scale);
    let lobes = shape_lobes(name, &probe)?;
    if lobes.is_empty() {
        return None;
    }
    let head_radius = opts.head_radius * frame.scale;
    let cap = opts.max_delta * frame.scale;
    let mut target = MorphTarget::new(name, mesh.vertices.len());
    let mut touched = 0usize;

    for (vi, vtx) in mesh.vertices.iter().enumerate() {
        // 闸门 1：只作用于被面骨刷到权重的顶点——身体顶点权重为空，delta 恒为 0
        let covered = face
            .weights
            .get(vi)
            .map(|w| w.iter().any(|inf| inf.weight > 1e-4))
            .unwrap_or(false);
        if !covered {
            continue;
        }
        // 闸门 2：头部球内（防止权重污染把捏脸形变带到脖子）
        if (vtx.position - frame.origin).length() > head_radius {
            continue;
        }

        let mut dpos = Vec3::ZERO;
        let mut dnrm = Vec3::ZERO;
        for lobe in &lobes {
            let w = lobe.weight(vtx.position);
            if w <= 1e-6 {
                continue;
            }
            let step = lobe.unit(vtx.position) * (lobe.amount * w * lobe.grad_factor(vtx.position));
            dpos += step;
            // 鼓包边缘的法线朝峰值反方向倾斜：用位移的切向分量除以半径近似
            let tang = step - vtx.normal * step.dot(vtx.normal);
            dnrm -= tang / lobe.radius.max(1e-5) * 0.35;
        }

        let len = dpos.length();
        if len <= 1e-6 && dnrm.length() <= 1e-6 {
            continue;
        }
        let scale = if len > cap { cap / len } else { 1.0 };
        target.deltas[vi] = MorphDelta {
            position: dpos * scale,
            normal: dnrm * scale,
            tangent: Vec3::ZERO,
        };
        touched += 1;
    }

    if touched == 0 {
        None
    } else {
        Some(target)
    }
}

/// 16 个形态键的解剖学定义：每个键 = 若干锚定在面骨上的局部形变场。
///
/// 偏移 / 半径 / 位移均以「米」声明并按 `frame.scale` 缩放，数值按标准头
/// （耳距约 15cm）标定，与 `FACE_BONES` 的偏移同量级。
pub fn shape_lobes(name: &str, probe: &SurfaceProbe<'_>) -> Option<Vec<Lobe>> {
    // 库键（`nh-face-library/1`）优先：新键全部由 `library::FieldSpec` 声明，
    // 不走下面这份手写 match。老的 20 条键不在库里，行为与产物逐字节不变。
    if let Some(lobes) = crate::library::lobes(name, probe) {
        return Some(lobes);
    }
    let f = probe.frame;
    let s = f.scale;
    // 先把「骨点 + 偏移」的解剖学探针吸附到皮肤，再以皮肤点为场中心
    let lobe = |probe_point: Vec3, radius: f32, dir: LobeDir, amount: f32| Lobe {
        center: probe.snap(probe_point),
        radius: radius * s,
        dir,
        amount: amount * s,
        grad: None,
    };
    // 投影落点版：只修深度、不改解剖高度。额部 / 下颌角这类「皮肤离骨远、上下紧邻别的
    // 骨性隆起」的部位必须用它，否则 `snap` 会把场中心拽到最近的眉弓 / 下颌体顶点上。
    let proj =
        |probe_point: Vec3, radius: f32, dir: LobeDir, amount: f32, grad: Option<LobeGrad>| Lobe {
            center: probe.project(probe_point),
            radius: radius * s,
            dir,
            amount: amount * s,
            grad,
        };
    let at = |anchor: Vec3, lateral: f32, vertical: f32, forward: f32| {
        f.at(anchor, lateral, vertical, forward)
    };
    let mut out: Vec<Lobe> = Vec::new();

    match name {
        // ---- A. 必须建 ----
        "shape_alar_width" => {
            // 鼻翼外扩：两侧鼻翼沿 ±right 外推
            let nose = f.anchor("face_nose")?;
            for side in [-1.0f32, 1.0] {
                out.push(lobe(
                    at(nose, side * 0.012, -0.010, 0.006),
                    0.016,
                    LobeDir::Fixed(f.dir(side, 0.0, 0.0)),
                    0.0030,
                ));
            }
        }
        "shape_double_eyelid" => {
            // 双眼皮：睑上沟内陷为主（褶的「凹」），沟上沿只留一丝外凸做褶皱反光。
            //
            // §5.6 真因修复：原来凹 `−0.0018 m`、凸 `+0.0012 m` 两场几乎同心同径
            // （r 10.5 / 11.0mm、中心只差 5mm），而 `amount` 只当**相对权重**用
            // （按最大幅度归一后为 `−1.0 / +0.67`），于是同一批顶点上两场直接相消，
            // 净值只剩 `0.33 × A0_eff`；再叠 2 轮邻接平滑就掉到 0.53mm。
            // 修法是把配比拉到 `−1.0 / +0.11`（凹:凸 ≈ 9:1），净值回到 `0.89 × A0_eff`，
            // 峰值 `5 × 0.89 × 平滑折损` 自然落进 1.5–4.0mm；同时把两场半径统一到
            // 0.0125，让「凹→凸」的过渡不再跨两条边，平滑折损一并减小。
            // ——这是改键内配比，不是事后给峰值定标：`A0_eff` 与 5mm 上限一个都没动。
            for eye in [f.anchor("face_eye_l")?, f.anchor("face_eye_r")?] {
                out.push(lobe(
                    at(eye, 0.0, 0.0125, 0.002),
                    0.0200,
                    LobeDir::Fixed(f.dir(0.0, 0.0, -1.0)),
                    0.0018,
                ));
                out.push(lobe(
                    at(eye, 0.0, 0.0175, 0.001),
                    0.0200,
                    LobeDir::Fixed(f.dir(0.0, 0.0, 1.0)),
                    0.0002,
                ));
            }
        }
        "shape_eye_bag" => {
            // 卧蚕：下睑缘下方一条前凸的窄条
            for eye in [f.anchor("face_eye_l")?, f.anchor("face_eye_r")?] {
                out.push(lobe(
                    at(eye, 0.0, -0.0125, 0.004),
                    0.0135,
                    LobeDir::Fixed(f.dir(0.0, -0.25, 0.97)),
                    0.0024,
                ));
            }
        }
        "shape_nose_bridge_depth" => {
            // 鼻根深：鼻根下压 + 两侧鼻背抬起，形成更深的鼻根凹
            let nose = f.anchor("face_nose")?;
            out.push(lobe(
                at(nose, 0.0, 0.026, 0.008),
                0.026,
                LobeDir::Fixed(f.dir(0.0, 0.0, -1.0)),
                0.0032,
            ));
            for side in [-1.0f32, 1.0] {
                out.push(lobe(
                    at(nose, side * 0.014, 0.014, 0.006),
                    0.012,
                    LobeDir::Fixed(f.dir(0.0, 0.0, 1.0)),
                    0.0004,
                ));
            }
        }
        "shape_philtrum_length" => {
            // 人中长度：人中区下移 + 鼻小柱上提（两者反向，人中视觉上拉长）
            let nose = f.anchor("face_nose")?;
            out.push(lobe(
                at(nose, 0.0, -0.030, 0.012),
                0.014,
                LobeDir::Fixed(f.dir(0.0, -1.0, 0.0)),
                0.0028,
            ));
            out.push(lobe(
                at(nose, 0.0, -0.014, 0.010),
                0.010,
                LobeDir::Fixed(f.dir(0.0, 1.0, 0.0)),
                0.0010,
            ));
        }

        // ---- B. 可选建 ----
        // ---- C. M3 补口（额头 / 下颌线 / 眼位）----
        "shape_forehead_width" => {
            // 额宽：额骨鳞部到颧弓上缘**整片**横向展宽，不是「只推眉弓」。
            //
            // 解剖分三层，左右各一个场沿 ±right 外推：
            // 1. 眉间上（额骨下部、靠近中线）——幅度最小，中线不能拉裂；
            // 2. 额结节（额骨最宽处）——主承载；
            // 3. 颞线上缘 / 颧弓上缘（额骨外侧与颧弓的交界段）——接续侧缘轮廓。
            //
            // 三个落点都用 `project`（只修深度）：额部皮肤离额骨 8~15mm，且下方紧贴眉弓，
            // `snap` 会把场中心拽到眉骨顶点上——那就是原来「推 24 个眉顶点」的成因。
            // 落点按**额骨鳞部**的实际解剖高度铺开（额区皮肤实测 up 0.062~0.088、lat ≤ ±0.063），
            // 四层各管一段：眉间上 / 额结节 / 颞线上缘 · 颧弓上缘 / 顶结节外侧。
            let root = f.origin;
            for side in [-1.0f32, 1.0] {
                // 1. 眉间上（额骨下部，靠中线）：幅度最小，护住中线不拉裂
                out.push(proj(
                    at(root, side * 0.016, 0.064, 0.030),
                    0.020,
                    LobeDir::Fixed(f.dir(side, 0.18, 0.10)),
                    0.0012,
                    None,
                ));
                // 2. 额结节（额骨最宽处）：主承载
                out.push(proj(
                    at(root, side * 0.030, 0.076, 0.020),
                    0.024,
                    LobeDir::Fixed(f.dir(side, 0.05, 0.06)),
                    0.0028,
                    None,
                ));
                // 3. 颞线上缘 / 颧弓上缘：接续侧缘轮廓，略向下收
                out.push(proj(
                    at(root, side * 0.050, 0.068, 0.005),
                    0.022,
                    LobeDir::Fixed(f.dir(side, -0.10, 0.03)),
                    0.0022,
                    None,
                ));
                // 4. 顶结节外侧（额骨上缘）：横向收口，避免上缘出现台阶
                out.push(proj(
                    at(root, side * 0.026, 0.086, 0.010),
                    0.018,
                    LobeDir::Fixed(f.dir(side, 0.12, 0.0)),
                    0.0014,
                    None,
                ));
            }
        }
        "shape_forehead_slope" => {
            // 额倾：额骨鳞部的**矢状倾角**——后推量沿 `up` 线性增长：眉间一带因子 0
            // （完全不动）、发际线一带推满，两者之差才是倾角。
            //
            // 两个错误做法都在这里排掉：整块额头等量后推 = 额部整体平移，倾角不变；
            // 眉弓前后平移 3~4mm = 把「额骨倾角」做成了「眉骨位移」，眉骨还会连带眼睑。
            // 梯度区间必须落在**额骨鳞部真实高度**内（实测 up 0.062~0.088）：下端因子 0
            // （眉间一带不动，眉弓不进形变区），上端因子 1（发际线一带后推满）。原来的
            // from/to 写的是 0.076~0.126，上半段比头顶还高，全场因子最多只有 0.28，
            // 于是「倾角」量出来只有 1mm 量级的整体后移。
            let root = f.origin;
            let grad_up = |from: f32, to: f32| LobeGrad {
                axis: f.up,
                origin: root,
                from: from * s,
                to: to * s,
            };
            for side in [-1.0f32, 1.0] {
                // 半径收到 0.028：至少离开眉弓 3cm（眉弓前凸在 up≈0.072），场覆盖不到眉骨，
                // 额倾就不会退化成「眉骨前后平移」。
                out.push(proj(
                    at(root, side * 0.026, 0.080, 0.020),
                    0.028,
                    LobeDir::Fixed(f.dir(0.0, 0.0, -1.0)),
                    0.0050,
                    Some(grad_up(0.062, 0.090)),
                ));
            }
        }
        "shape_jaw_angle" => {
            // 下颌线角度：动的是**下颌升支与下颌体之间的夹角**，不是整块下颌骨绕 Y 的刚体
            // 偏转（绕 Y = 水平转向，脸会被扭歪，且角度一点没变）。
            //
            // 把下颌角当铰点：
            // - 升支段沿「后 + 微上」打开，梯度沿 `up` 增长；
            // - 下颌体段沿「下 + 微前」打开，梯度沿 `front` 增长；
            // 两段梯度都在铰点处归零，于是角张开、角点几乎不位移——这才是「角度」而非
            // 「整体平移 / 侧推」。
            //
            // 铰点在**下颌角（gonion）**：实测 up≈-0.095、lat ±0.070、front≈0.000。
            // 原来的落点挂在 `face_jaw`（up -0.025，即嘴的高度）上，推的是口周软组织，
            // 跟下颌线一点关系都没有。
            let root = f.origin;
            let grad_up = |from: f32, to: f32| LobeGrad {
                axis: f.up,
                origin: root,
                from: from * s,
                to: to * s,
            };
            for side in [-1.0f32, 1.0] {
                // 升支后缘（下颌角往上到关节段）：以角点为铰，越往上后移越多
                out.push(proj(
                    at(root, side * 0.074, -0.070, -0.012),
                    0.024,
                    LobeDir::Fixed(f.dir(side * 0.22, 0.30, -0.93)),
                    0.0026,
                    Some(grad_up(-0.093, -0.058)),
                ));
                // 下颌体下缘（角点往前到颏部段）：以角点为铰，越往下下移越多
                out.push(proj(
                    at(root, side * 0.048, -0.110, 0.012),
                    0.026,
                    LobeDir::Fixed(f.dir(side * 0.12, -0.93, 0.34)),
                    0.0022,
                    Some(grad_up(-0.092, -0.120)),
                ));
            }
        }
        "shape_eye_position" => {
            // 眼睛高低：拆两条驱动。
            // 1. 眼球本体走 `face_eye_*` 骨骼 translate（见 `nh_customize::face_shape`）；
            // 2. 眶周软组织走本键：上睑缘跟随最多、下睑缘跟一半、眶周弱跟随，眶缘 / 颧部不动。
            //
            // 原来「眼周整环等量上推」等于把眼睑和眶周一起搬：眼睑跟着走、眶缘不走，
            // 眼睛像贴在脸上；而眼睑完全绑在眼球骨上又会让眼裂随眼球硬移。分开之后，
            // 眼球由骨搬、眼睑由 morph 柔性跟随。
            for eye in [f.anchor("face_eye_l")?, f.anchor("face_eye_r")?] {
                out.push(proj(
                    at(eye, 0.0, 0.010, 0.002),
                    0.014,
                    LobeDir::Fixed(f.dir(0.0, 1.0, 0.0)),
                    0.0026,
                    None,
                ));
                out.push(proj(
                    at(eye, 0.0, -0.010, 0.002),
                    0.013,
                    LobeDir::Fixed(f.dir(0.0, 1.0, 0.0)),
                    0.0014,
                    None,
                ));
                out.push(proj(
                    at(eye, 0.0, 0.022, 0.001),
                    0.016,
                    LobeDir::Fixed(f.dir(0.0, 1.0, 0.0)),
                    0.0008,
                    None,
                ));
            }
        }
        "shape_cheekbone_high" => {
            // 颧骨高：颧骨体沿「上 + 略外 + 略前」隆起
            for cheek in [f.anchor("face_cheek_l")?, f.anchor("face_cheek_r")?] {
                let side = f.side(cheek);
                out.push(lobe(
                    at(cheek, side * 0.004, 0.012, 0.002),
                    0.024,
                    LobeDir::Fixed(f.dir(side * 0.15, 0.95, 0.28)),
                    0.0024,
                ));
            }
        }
        "shape_chin_point" => {
            // 下巴尖：颏部前突 + 两侧内收，做出「尖」
            let jaw = f.anchor("face_jaw")?;
            out.push(lobe(
                at(jaw, 0.0, -0.004, 0.014),
                0.014,
                LobeDir::Fixed(f.dir(0.0, 0.0, 1.0)),
                0.0022,
            ));
            for side in [-1.0f32, 1.0] {
                out.push(lobe(
                    at(jaw, side * 0.016, 0.0, 0.010),
                    0.015,
                    LobeDir::Fixed(f.dir(-side, 0.0, 0.0)),
                    0.0018,
                ));
            }
        }
        "shape_eye_depth" => {
            // 眼窝深：眼球周围整体后压
            for eye in [f.anchor("face_eye_l")?, f.anchor("face_eye_r")?] {
                out.push(lobe(
                    at(eye, 0.0, 0.0, 0.002),
                    0.023,
                    LobeDir::Fixed(f.dir(0.0, 0.0, -1.0)),
                    0.0030,
                ));
            }
        }
        "shape_eye_size" => {
            // 眼睛大小：上睑上抬 + 下睑下压（纵向开大）
            for eye in [f.anchor("face_eye_l")?, f.anchor("face_eye_r")?] {
                out.push(lobe(
                    at(eye, 0.0, 0.010, 0.001),
                    0.012,
                    LobeDir::Fixed(f.dir(0.0, 1.0, 0.0)),
                    0.0018,
                ));
                out.push(lobe(
                    at(eye, 0.0, -0.009, 0.001),
                    0.011,
                    LobeDir::Fixed(f.dir(0.0, -1.0, 0.0)),
                    0.0014,
                ));
            }
        }
        "shape_eye_tilt" => {
            // 眼角上挑：外眼角上提 + 内眼角微下压
            for eye in [f.anchor("face_eye_l")?, f.anchor("face_eye_r")?] {
                let side = f.side(eye);
                out.push(lobe(
                    at(eye, side * 0.015, 0.0, 0.001),
                    0.012,
                    LobeDir::Fixed(f.dir(side * 0.15, 0.99, 0.0)),
                    0.0024,
                ));
                out.push(lobe(
                    at(eye, -side * 0.014, 0.0, 0.001),
                    0.010,
                    LobeDir::Fixed(f.dir(0.0, -1.0, 0.0)),
                    0.0010,
                ));
            }
        }
        "shape_face_fullness" => {
            // 脸部肉感：颊部脂肪垫与下颌侧软组织整片增厚。
            //
            // §5.6 真因修复（三处，全在 lobe 层，不碰 A0_eff、不碰 5mm 上限）：
            // 1. **方向**：原来四个 lobe 都用 `Radial`，方向随顶点位置绕各自球心旋转，
            //    两个颊场在颊峰附近夹角就有 30–40°，2 轮邻接平滑把不同方向一平均，
            //    幅度直接掉到 `0.2 × A0_eff`；改成沿「颊部前外方向」的**固定方向场**后，
            //    整片颊区同向平移，平滑变成保常量算子，净幅度回到 `0.5 × A0_eff` 以上。
            // 2. **配比**：颌场原来 `0.0016`（归一 0.57），与颊场大面积重叠、方向不一致，
            //    把颊峰抵掉一截；让到 `0.0010`（归一 0.25），颊场抬到 `0.0040` 主承载。
            // 3. **半径**：颊场 34→38mm、颌场 24→26mm（局部性上限 40% 顶点内），让覆盖范围跟「软组织一整片」的
            //    解剖尺寸对齐（颊脂垫横径本身就有 45–50mm），核在颊峰附近才是平台而非尖峰。
            for cheek in [f.anchor("face_cheek_l")?, f.anchor("face_cheek_r")?] {
                let side = f.side(cheek);
                out.push(lobe(
                    at(cheek, 0.0, -0.004, 0.006),
                    0.038,
                    LobeDir::Fixed(f.dir(side * 0.55, -0.10, 1.0)),
                    0.0040,
                ));
            }
            let jaw = f.anchor("face_jaw")?;
            for side in [-1.0f32, 1.0] {
                out.push(lobe(
                    at(jaw, side * 0.022, 0.0, 0.004),
                    0.026,
                    LobeDir::Fixed(f.dir(side * 0.80, 0.0, 0.60)),
                    0.0010,
                ));
            }
        }
        "shape_face_width" => {
            // 脸宽：颧弓与下颌角沿 ±right 外推
            for cheek in [f.anchor("face_cheek_l")?, f.anchor("face_cheek_r")?] {
                let side = f.side(cheek);
                out.push(lobe(
                    at(cheek, side * 0.006, 0.0, 0.003),
                    0.032,
                    LobeDir::Fixed(f.dir(side, 0.0, 0.0)),
                    0.0032,
                ));
            }
            let jaw = f.anchor("face_jaw")?;
            for side in [-1.0f32, 1.0] {
                out.push(lobe(
                    at(jaw, side * 0.020, 0.0, 0.003),
                    0.020,
                    LobeDir::Fixed(f.dir(side, 0.0, 0.0)),
                    0.0020,
                ));
            }
        }
        "shape_mouth_corner_up" => {
            // 嘴角上翘：口角沿「上 + 略外」提拉
            for corner in [
                f.anchor("face_lip_corner_l")?,
                f.anchor("face_lip_corner_r")?,
            ] {
                let side = f.side(corner);
                out.push(lobe(
                    at(corner, side * 0.002, 0.0, 0.002),
                    0.012,
                    LobeDir::Fixed(f.dir(side * 0.20, 0.98, 0.0)),
                    0.0030,
                ));
            }
        }
        "shape_nose_height" => {
            // 鼻梁高：鼻背沿前向上抬（两段式，贴合鼻背曲率）
            let nose = f.anchor("face_nose")?;
            out.push(lobe(
                at(nose, 0.0, 0.022, 0.010),
                0.013,
                LobeDir::Fixed(f.dir(0.0, 0.0, 1.0)),
                0.0022,
            ));
            out.push(lobe(
                at(nose, 0.0, 0.006, 0.012),
                0.012,
                LobeDir::Fixed(f.dir(0.0, 0.0, 1.0)),
                0.0028,
            ));
        }
        "shape_nose_tip" => {
            // 鼻头大小：鼻尖径向膨胀为主（球）+ 尖部略上提（几乎可忽略的提亮）。
            //
            // §5.6 真因修复：原来径向 `0.0024` 与上提 `0.0008` 归一后是 `1.0 / 0.33`，
            // 上提场在鼻尖把径向场抵掉一部分，净值 `0.67 × A0_eff`；再叠平滑只剩 0.60mm。
            // 配比改成 `1.0 / 0.08`（径向:上提 ≈ 12:1），净值 `0.92 × A0_eff`。
            // 半径同时取 0.020 / 0.016：鼻尖曲率半径本就 15–25mm，14mm 的球只覆盖
            // 「鼻尖最前端 4–5 个顶点」，一平滑就平掉——半径扩到解剖量级后，核覆盖
            // 范围与鼻头实际体积一致，峰值才不再被平滑摊薄吃掉。
            let nose = f.anchor("face_nose")?;
            out.push(lobe(
                at(nose, 0.0, -0.008, 0.016),
                0.038,
                LobeDir::Radial,
                0.0024,
            ));
            out.push(lobe(
                at(nose, 0.0, -0.010, 0.012),
                0.024,
                LobeDir::Fixed(f.dir(0.0, 0.90, 0.35)),
                0.0002,
            ));
        }
        "shape_nose_tip_up" => {
            // 鼻尖上翘：鼻尖沿「上 + 前」旋转式上抬，鼻小柱根部微后收
            let nose = f.anchor("face_nose")?;
            out.push(lobe(
                at(nose, 0.0, -0.010, 0.014),
                0.013,
                LobeDir::Fixed(f.dir(0.0, 0.90, 0.35)),
                0.0026,
            ));
            out.push(lobe(
                at(nose, 0.0, -0.014, 0.006),
                0.012,
                LobeDir::Fixed(f.dir(0.0, -0.45, 0.30)),
                0.0010,
            ));
        }
        _ => return None,
    }

    Some(out)
}

/// 单键可见性整形：峰值低于 `min_visible` 的键**整体等比放大**到该值，
/// 但不超过 `max_delta`（捏脸形态键的量级上限）。
///
/// 只放大不缩小：形状「太明显」是美术该管的事，而「建了等于没建」是程序侧的缺陷
/// （`verify` 会判 `MORPH_TOO_WEAK`）。等比缩放不改方向、不改衰减核，因此场半径与
/// 通道独立性结论不受影响。
pub fn normalize_shape_visibility(
    targets: &mut [MorphTarget],
    min_visible: f32,
    max_delta: f32,
) -> Vec<(String, f32, f32)> {
    let mut gains = Vec::new();
    for target in targets.iter_mut() {
        let peak = target
            .deltas
            .iter()
            .map(|delta| delta.position.length())
            .fold(0.0f32, f32::max);
        if peak <= f32::EPSILON || peak >= min_visible {
            continue;
        }
        let gain = (min_visible / peak).min(max_delta / peak);
        if gain <= 1.0001 {
            continue;
        }
        for delta in target.deltas.iter_mut() {
            delta.position *= gain;
        }
        gains.push((target.name.clone(), peak, peak * gain));
    }
    gains
}

/// 叠加预算压缩：全部形态键同时为 1.0 时，逐顶点把叠加位移等比压到 `cap` 以内。
///
/// 等比压缩（而非按键截断）保证各键方向比例不变——脸不会因为极端组合被拉歪。
pub fn enforce_stacked_budget(targets: &mut [MorphTarget], cap: f32) -> StackBudget {
    let mut report = StackBudget::default();
    let count = targets.iter().map(|t| t.len()).min().unwrap_or(0);
    if count == 0 || cap <= 0.0 {
        return report;
    }
    for vi in 0..count {
        let mut stacked = Vec3::ZERO;
        for t in targets.iter() {
            stacked += t.deltas[vi].position;
        }
        let len = stacked.length();
        if len > report.before {
            report.before = len;
        }
        if len > cap {
            report.clamped += 1;
            let scale = cap / len;
            for t in targets.iter_mut() {
                t.deltas[vi].position *= scale;
                t.deltas[vi].normal *= scale;
            }
            report.after = report.after.max(cap);
        } else {
            report.after = report.after.max(len);
        }
    }
    report
}

/// 全部形态键叠加后的同顶点最大位移（米）与所在顶点索引。
pub fn stacked_extremes(targets: &[MorphTarget]) -> (f32, usize) {
    let count = targets.iter().map(|t| t.len()).min().unwrap_or(0);
    let mut worst = 0.0f32;
    let mut worst_index = 0usize;
    for vi in 0..count {
        let mut stacked = Vec3::ZERO;
        for t in targets.iter() {
            stacked += t.deltas[vi].position;
        }
        let len = stacked.length();
        if len > worst {
            worst = len;
            worst_index = vi;
        }
    }
    (worst, worst_index)
}

/// 未被面骨刷到权重的顶点（身体）上的最大形态键位移（米）：应恒为 0。
pub fn body_leak(targets: &[MorphTarget], face: &FaceWeights) -> f32 {
    let mut worst = 0.0f32;
    for t in targets {
        for (vi, d) in t.deltas.iter().enumerate() {
            let covered = face
                .weights
                .get(vi)
                .map(|w| w.iter().any(|inf| inf.weight > 1e-4))
                .unwrap_or(false);
            if covered {
                continue;
            }
            worst = worst.max(d.position.length());
        }
    }
    worst
}

/// 各形态键体检行：(名称, 最大位移 mm, 影响顶点数)，按名称排序。
pub fn summarize_shape_keys(targets: &[MorphTarget]) -> Vec<ShapeKeyStat> {
    let mut rows: Vec<ShapeKeyStat> = targets
        .iter()
        .map(|t| {
            let max = t
                .deltas
                .iter()
                .map(|d| d.position.length())
                .fold(0.0f32, f32::max);
            let touched = t
                .deltas
                .iter()
                .filter(|d| d.position.length() > 1e-6)
                .count();
            (t.name.clone(), max * 1000.0, touched)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

/// 命名空间冲突检查：返回同时出现在 [`SHAPE_KEYS`] 与 ARKit 52 通道里的名字（应为空）。
pub fn arkit_collisions() -> Vec<&'static str> {
    SHAPE_KEYS
        .iter()
        .copied()
        .filter(|name| {
            ARKIT_52
                .iter()
                .any(|arkit| arkit.eq_ignore_ascii_case(name))
        })
        .collect()
}

#[cfg(test)]
mod tests;
