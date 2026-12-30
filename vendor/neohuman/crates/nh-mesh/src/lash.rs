//! 程序化睫毛卡片网格（P2，用户拍板口径 B：不依赖美术交付睫毛模型）。
//!
//! 设计约束来自资产现实：`default_male_mote3_facefix.glb` **既没有睫毛网格，贴图上也没有睫毛**，
//! 所以睫毛只能由代码生成。这里刻意只做"几何"，不碰贴图、不碰权重：
//!
//! ```text
//! 眼睑弧线（上游从头部表面采样）  +  参数（style/density/length/curl/thickness）
//!         └────────────────────► build_lashes() ──► 顶点 + 索引（纯数据）
//!                                                        └─► 调用方赋蒙皮权重 / 材质 / 写盘
//! ```
//!
//! 为什么不把这些字段塞进贴图烘焙：睫毛要有**厚度与投影**，贴在眼睑平面上再高的分辨率也只是
//! 一根画出来的线；而且下睫毛被上睫毛压住时只有真实几何才能正确遮挡。这也是为什么本模块
//! 的输出是 `Vertex`（带 position/normal/tangent/uv），而不是一段 alpha 遮罩。
//!
//! 卡片本身是"一排收尖的四边形条带"：根部宽、尖端收细，沿弧线法线方向外伸并按 `curl` 外翘。
//! 一根卡片 `SEGMENTS + 1` 排顶点、`SEGMENTS * 2` 个三角形，尺寸量级与真实睫毛一致
//! （根宽 ~2 mm、长 3–12 mm），因此不需要 LOD——整只眼也就几百个三角形。

use crate::proximity::SurfaceIndex;
use crate::vertex::Vertex;
use glam::{Vec2, Vec3, Vec4};

/// 一根睫毛卡片的纵向段数。3 段足以让 `curl` 在轮廓上看出来，再多只是白烧顶点。
const SEGMENTS: usize = 3;

/// 根部宽度基数（米）。真人睫毛根宽约 0.1 mm，但卡片是**面片**不是圆柱，
/// 按 0.1 mm 出图会在 760 px 预览里彻底消失；取 1.6 mm 作美术折中，
/// 由 `thickness` 在 0.55×–1.45× 之间调节。
const ROOT_WIDTH: f32 = 0.0016;

/// 睫毛长度基数（米）。真人上睫毛 8–12 mm、下睫毛 5–7 mm，
/// 这里取 7 mm 作中性值，`length` 与样式系数在其上缩放。
const LENGTH_BASE: f32 = 0.007;

/// 卡片间距基数（米）。真人睫毛每毫米 1–2 根；密度 0 时约 2.9 mm 一根（稀疏），
/// 密度 1 时约 1.3 mm 一根（浓密），与 VRoid 的「まつ毛の濃さ」滑杆手感对齐。
const SPACING_MAX: f32 = 0.0029;
const SPACING_MIN: f32 = 0.0013;

/// 睫毛样式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LashStyle {
    /// 自然：中段稍长，末端收短。
    Natural,
    /// 浓密：整体加长加粗，尖端略钝。
    Volume,
    /// 二次元：明显上翘、尖端拉长，适合卡通脸。
    Anime,
    /// 稀疏：根数减半、长度偏短。
    Sparse,
}

impl LashStyle {
    /// 稳定字符串（契约 / 面板共用同一份真值）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::Volume => "volume",
            Self::Anime => "anime",
            Self::Sparse => "sparse",
        }
    }

    /// 解析，未知值返回 `None`（由调用方报硬错，不做静默兜底）。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "natural" => Self::Natural,
            "volume" => Self::Volume,
            "anime" => Self::Anime,
            "sparse" => Self::Sparse,
            _ => return None,
        })
    }

    /// 全部合法值，用于报错文案与面板选项。
    pub fn all() -> [Self; 4] {
        [Self::Natural, Self::Volume, Self::Anime, Self::Sparse]
    }

    /// 长度系数。
    fn length_scale(self) -> f32 {
        match self {
            Self::Natural => 1.0,
            Self::Volume => 1.22,
            Self::Anime => 1.15,
            Self::Sparse => 0.82,
        }
    }

    /// 根部宽度系数。
    fn width_scale(self) -> f32 {
        match self {
            Self::Natural => 1.0,
            Self::Volume => 1.3,
            Self::Anime => 0.95,
            Self::Sparse => 0.85,
        }
    }

    /// 根数系数（`Sparse` 直接砍半）。
    fn density_scale(self) -> f32 {
        match self {
            Self::Natural | Self::Volume | Self::Anime => 1.0,
            Self::Sparse => 0.55,
        }
    }

    /// 尖端收细程度：`Anime` 收得最狠，`Volume` 最钝。
    fn taper(self) -> f32 {
        match self {
            Self::Natural => 0.85,
            Self::Volume => 0.66,
            Self::Anime => 0.93,
            Self::Sparse => 0.80,
        }
    }
}

/// 一串睫毛的生成参数（全部已由契约层夹取到 `[0,1]`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LashParams {
    /// 样式。
    pub style: LashStyle,
    /// `[0,1]`，根数（间距反向映射）。
    pub density: f32,
    /// `[0,1]`，长度。
    pub length: f32,
    /// `[0,1]`，外翘程度；0 = 贴着眼睑平面。
    pub curl: f32,
    /// `[0,1]`，根部宽度。
    pub thickness: f32,
    /// 卡片向**脸外**（观察者一侧）生长的参考方向；`Vec3::Z` 为兜底，`lash_apply` 会填真实脸朝向。
    ///
    /// 为什么不能只沿表面法线长：睑缘是眼睑的转折线，法线在那儿几乎指向下方/侧方，
    /// 顺着它长出来的睫毛会立刻撞进上眼皮里（`nh-studio` 实测 1520² 画面上只赢得 1 个像素）。
    /// 真实睫毛是**朝前上方**翘出去的，所以生长主方向取脸朝向。
    pub outward: Vec3,
    /// 卡片整体沿表面法线离开皮肤的抬升（米）。
    ///
    /// 为什么需要它：睫毛根长在**睑缘**——整只眼睛最凹的那条折线上，
    /// 上下眼皮的皮肤都比它靠前。卡片若严格贴面，从正面看会被眼皮整片罩住
    /// （`nh-studio` 的 z-buffer 实测睫毛一个像素都写不进去）。真实睫毛本就
    /// 从睑缘"翻出来"，所以按毫米级抬升，既不飘也不埋。
    pub lift: f32,
    /// 头部向上的参考方向（世界 `+Y` 或骨架 up）。卡片必须朝这个方向生长：
    /// `tangent × normal` 的手性由资产坐标系决定，光靠叉乘会把睫毛画到下眼睑上去。
    pub up_hint: Vec3,
}

impl Default for LashParams {
    fn default() -> Self {
        Self {
            style: LashStyle::Natural,
            density: 0.5,
            length: 0.5,
            curl: 0.35,
            thickness: 0.5,
            lift: 0.0018,
            up_hint: Vec3::Y,
            outward: Vec3::Z,
        }
    }
}

impl LashParams {
    /// 间距（米）：密度越高越密。
    fn spacing(&self) -> f32 {
        (SPACING_MAX + (SPACING_MIN - SPACING_MAX) * self.density.clamp(0.0, 1.0))
            / self.style.density_scale()
    }

    /// 根部宽度（米）。
    fn root_width(&self) -> f32 {
        ROOT_WIDTH * (0.55 + 0.9 * self.thickness.clamp(0.0, 1.0)) * self.style.width_scale()
    }

    /// 长度（米）。
    fn card_length(&self) -> f32 {
        LENGTH_BASE * (0.45 + 0.55 * self.length.clamp(0.0, 1.0)) * self.style.length_scale()
    }
}

/// 眼睑弧线上的一个采样点。
///
/// 三向量的语义必须由上游保证：`tangent` 沿眼睑走向（从内眼角指向外眼角），
/// `normal` 是眼睑表面的外法线。卡片在 `tangent × normal` 决定的平面里外翘，
/// 所以调用方如果给反了 `tangent`，睫毛会朝反方向卷——这是几何层无法自证的事情，
/// 因此不做猜测，只在 `build_lashes` 文档里写明契约。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LidSample {
    /// 眼睑表面上的位置（模型空间）。
    pub position: Vec3,
    /// 表面外法线（内部会归一化）。
    pub normal: Vec3,
    /// 沿眼睑走向的切向（内部会归一化并与法线正交化）。
    pub tangent: Vec3,
}

impl LidSample {
    /// 归一化并正交化：法线退化为零向量时返回 `None`（不产出朝向随机的睫毛）。
    fn orthonormal(self) -> Option<(Vec3, Vec3)> {
        let n = self.normal.try_normalize()?;
        let t = self.tangent.try_normalize()?;
        let t = (t - n * t.dot(n)).try_normalize()?;
        Some((n, t))
    }
}

/// 上/下眼睑的一条完整弧线（从内眼角到外眼角，含两端）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LidArc {
    /// 采样点；少于 2 个视为无效弧线（`build_lashes` 返回空几何）。
    pub samples: Vec<LidSample>,
}

impl LidArc {
    /// 由位置 + 统一法线构造：`tangent` 按相邻点差分给出，两端用单侧差分。
    ///
    /// 这是给上游最简单的入口——拟合出的弧线通常只有位置，方向应当是几何自身的属性，
    /// 不该让调用方逐点算一遍再传进来。
    pub fn from_positions(positions: &[Vec3], normal: Vec3) -> Self {
        let n = match normal.try_normalize() {
            Some(n) => n,
            None => return Self::default(),
        };
        let samples = (0..positions.len())
            .map(|i| {
                let prev = positions[i.saturating_sub(1)];
                let next = positions[(i + 1).min(positions.len() - 1)];
                let tangent = (next - prev).try_normalize().unwrap_or(Vec3::X);
                LidSample {
                    position: positions[i],
                    normal: n,
                    tangent,
                }
            })
            .collect();
        Self { samples }
    }

    /// 累计弧长（米）；无效弧线为 0。
    pub fn arc_length(&self) -> f32 {
        self.samples
            .windows(2)
            .map(|w| w[0].position.distance(w[1].position))
            .sum()
    }

    /// 按弧长比例 `u ∈ [0,1]` 取一个正交化采样（线性插值位置与法线）。
    fn sample_at(&self, u: f32) -> Option<(Vec3, Vec3, Vec3)> {
        if self.samples.len() < 2 {
            return None;
        }
        let total = self.arc_length();
        if total <= f32::EPSILON {
            return None;
        }
        let target = u.clamp(0.0, 1.0) * total;
        let mut walked = 0.0;
        for w in self.samples.windows(2) {
            let seg = w[0].position.distance(w[1].position);
            if walked + seg >= target || seg <= f32::EPSILON {
                let t = if seg <= f32::EPSILON {
                    0.0
                } else {
                    ((target - walked) / seg).clamp(0.0, 1.0)
                };
                let pos = w[0].position.lerp(w[1].position, t);
                let normal = w[0].normal.lerp(w[1].normal, t).try_normalize()?;
                let tangent = w[0].tangent.lerp(w[1].tangent, t).try_normalize()?;
                let tangent = (tangent - normal * tangent.dot(normal)).try_normalize()?;
                return Some((pos, normal, tangent));
            }
            walked += seg;
        }
        let last = *self.samples.last()?;
        let (n, t) = last.orthonormal()?;
        Some((last.position, n, t))
    }

    /// 根部宽度沿弧线的整形权重：中段满宽、眼角两端收短收细。
    ///
    /// 真人睫毛在内外眼角处明显变短，均匀排布会让眼睛看起来像戴了假睫毛贴片。
    fn taper_weight(u: f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        // 以 0.5 为峰的抛物线，端点 0.45 → 中段 1.0。
        let bell = 1.0 - (2.0 * u - 1.0).powi(2);
        0.45 + 0.55 * bell
    }
}

/// 生成结果：纯几何，不含材质与权重。
#[derive(Clone, Debug, Default)]
pub struct LashGeometry {
    /// 顶点（三角形列表展开前的条带顶点）。
    pub vertices: Vec<Vertex>,
    /// 索引（每 3 个构成一个三角形）。
    pub indices: Vec<u32>,
    /// 卡片根数，便于调用方与契约做"是否真的生成了"的交叉核对。
    pub cards: usize,
}

impl LashGeometry {
    /// 是否什么都没生成。
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// 三角形数。
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// 按弧线与参数生成睫毛卡片几何。
///
/// 返回的顶点**不含蒙皮权重**（`Vertex` 本身也不带权重，权重按 index 对齐由调用方给），
/// 这里的顺序即写盘顺序：一根卡片连续 `(SEGMENTS + 1) * 2` 个顶点，可据此按卡片赋权重
/// （同一根卡片通常整根挂同一根骨，避免睫毛在骨间被拉成锯齿）。
pub fn build_lashes(arc: &LidArc, params: &LashParams) -> LashGeometry {
    if arc.samples.len() < 2 {
        return LashGeometry::default();
    }
    let total = arc.arc_length();
    if total <= f32::EPSILON {
        return LashGeometry::default();
    }

    let spacing = params.spacing();
    let count = ((total / spacing).round() as usize).max(1);
    let root_width = params.root_width();
    let card_len = params.card_length();
    let taper = params.style.taper();
    let curl = params.curl.clamp(0.0, 1.0);

    let mut geometry = LashGeometry::default();
    let verts_per_card = (SEGMENTS + 1) * 2;
    geometry.vertices.reserve(count * verts_per_card);
    geometry.indices.reserve(count * SEGMENTS * 6);

    for c in 0..count {
        // 卡片落在 (c + 0.5) / count 处：不让第一根贴在眼角端点上。
        let u = (c as f32 + 0.5) / count as f32;
        let Some((root, normal, tangent)) = arc.sample_at(u) else {
            continue;
        };
        // 卡片所在平面：`tangent` 定宽度方向，`up` 定"竖直向上"。
        // 为什么不用 `tangent × normal` 当主路径：叉乘结果随该点法线的局部倾角翻转，
        // 而眼睑弧上的法线是沿眼球球面滚动的，叉乘出来的"上"会左右横甩、甚至朝下或
        // 朝脸里（实测 40 张卡片里只有个位数朝上，正面渲染塌成一条眼线）。睫毛的
        // "上"应当来自稳定的头部向上，所以优先把 `up_hint` 投影到与 `tangent` 垂直的
        // 平面上，叉乘只作退化兜底。
        // `outward` 退化时退回表面法线，避免出现零向量。
        let out = params.outward.try_normalize().unwrap_or(normal);
        // "竖直向上"只从 `up_hint` 里扣除朝外的分量得到，**不**与局部切线正交化：
        // 椭圆睑弧在靠近内/外眼角处切线几乎竖直，跟切线正交化会把"上"投影到
        // 几乎为零的残余上，方向随即被叉乘兜底接管，睫毛在半只眼上长成了横躺。
        let up = params
            .up_hint
            .try_normalize()
            .and_then(|h| (h - out * h.dot(out)).try_normalize())
            .or_else(|| tangent.cross(normal).try_normalize())
            .unwrap_or(Vec3::Y);
        let shape = LidArc::taper_weight(u);
        let len = card_len * shape;
        let width = root_width * (0.55 + 0.45 * shape);

        let base = geometry.vertices.len() as u32;
        for seg in 0..=SEGMENTS {
            let t = seg as f32 / SEGMENTS as f32;
            // 生长方向：主方向朝上（`up`），尖端按 `curl` 逐步叠上朝脸外（观察者侧）的分量。
            // 生长方向必须主要落在 `up` 上：卡片平面由 `dir`（长）与 `tangent`（宽）张成，
            // 平面法线是 `tangent × dir`。若 `dir` 主要朝前，正脸时卡片是竖着的，
            // 投影面积趋近于零，睫毛在预览里会直接消失。
            let dir = (up + out * (curl * 0.9 * t) + normal * 0.08).normalize_or_zero();
            // 卡片法线由几何反推（取朝外的那个），保证光照与正/背面判定都和平面一致。
            let face = tangent
                .cross(dir)
                .try_normalize()
                .map(|n| if n.dot(out) < 0.0 { -n } else { n })
                .unwrap_or(normal);
            // 抬升沿「脸外」而不是皮肤法线：睑缘法线常常朝下/朝内，沿它抬升会把卡片推进眼窝；
            // 朝脸外抬升才保证卡片稳定脱离皮表、正脸可见。
            let center = root + out * params.lift + dir * (len * t);
            // 尖端收细：`taper` 越大收得越尖。
            let half = width * 0.5 * (1.0 - taper * t).max(0.06);
            let left = center - tangent * half;
            let right = center + tangent * half;
            for (pos, uv_u) in [(left, 0.0f32), (right, 1.0f32)] {
                geometry.vertices.push(Vertex {
                    position: pos,
                    normal: face,
                    tangent: Vec4::new(tangent.x, tangent.y, tangent.z, 1.0),
                    uv: Vec2::new(uv_u, t),
                });
            }
        }

        for seg in 0..SEGMENTS {
            let row = (seg * 2) as u32;
            let next = ((seg + 1) * 2) as u32;
            // 逆时针（从 `normal` 侧看）：左下 → 右下 → 右上，再补右下 → 右上 → 左上。
            geometry.indices.extend_from_slice(&[
                base + row,
                base + row + 1,
                base + next + 1,
                base + row,
                base + next + 1,
                base + next,
            ]);
        }
        geometry.cards += 1;
    }

    geometry
}

/// 决定一个眼睑采样点最终用哪条法线：表面法线优先，退化时才用兜底。
///
/// 返回 `None` 表示"这个点不能用"——朝向不可知时宁可少长一根睫毛，
/// 也不能让卡片朝随机方向飞出去。第二个返回值标记是否用了兜底（供记账）。
/// 射线与球的**进入点**；`dir` 需已归一化，起点在球外或球内都能处理。
fn ray_ball(origin: Vec3, dir: Vec3, center: Vec3, radius: f32) -> Option<Vec3> {
    if radius <= 0.0 {
        return None;
    }
    let oc = origin - center;
    let b = oc.dot(dir);
    let c = oc.length_squared() - radius * radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let root = disc.sqrt();
    let t = [-b - root, -b + root].into_iter().find(|t| *t > 0.0)?;
    Some(origin + dir * t)
}

fn pick_lid_normal(hit_normal: Vec3, fallback: Option<Vec3>) -> Option<(Vec3, bool)> {
    match hit_normal.try_normalize() {
        Some(n) => Some((n, false)),
        None => fallback?.try_normalize().map(|f| (f, true)),
    }
}

/// 眼睑弧线的拟合结果。
#[derive(Clone, Debug, Default)]
pub struct LidFit {
    /// 贴着真实表面重建出的弧线（可能比输入点少）。
    pub arc: LidArc,
    /// 目标点被吸附到表面的最大偏移（米）。偏大意味着理想曲线根本没贴住脸，
    /// 睫毛会长在空气里——这是必须回传给调用方看的事实，不能内部消化掉。
    pub max_gap: f32,
    /// 因表面法线退化而回退到兜底法线的点数。
    pub normal_fallbacks: usize,
    /// 由「沿脸朝向射线」定位到外表面的点数；其余点是最近点吸附的结果。
    pub ray_hits: usize,
    /// 其中「落在眼球球面（+偏移）上」的点数。
    ///
    /// 眼裂那一段没有皮肤，射线会穿过开口打到眼窝内壁，弧线随之陷进脸里；
    /// 这些点改由眼球球兜底，才是睫毛真正该长的地方。
    pub ball_hits: usize,
    /// 偏移超过容差、被丢弃的目标点数（弧线会因此变短）。
    pub dropped: usize,
}

/// 把一串"理想眼睑点"吸附到真实表面上，得到可直接喂给 [`build_lashes`] 的弧线。
///
/// 为什么不让调用方自己算：睫毛必须**贴在眼睑皮肤上**，而捏脸参数（眼型、眼睑开合）会
/// 改变表面位置，任何硬编码的眼睑坐标都会在极端参数下浮空或陷进眼球。这里用
/// [`SurfaceIndex`] 的最近点查询，把"眼在哪儿"从常量变成对当前网格的一次投影。
///
/// - `points`：从内眼角到外眼角的有序理想点列（模型空间）；
/// - `fallback_normal`：表面法线退化时的兜底朝向（通常取面部前向）；
/// - `max_gap`：允许的吸附距离（米），超过就丢点并计入 [`LidFit::dropped`]。
pub fn project_lid(
    surface: &SurfaceIndex,
    points: &[Vec3],
    fallback_normal: Vec3,
    max_gap: f32,
) -> LidFit {
    project_lid_inner(surface, points, fallback_normal, max_gap, None, None)
}

/// 与 [`project_lid`] 同一套口径，但**先沿 `front` 反向投射射线**找"最外层那张皮"。
///
/// 差别只在这里：眼睑是一片"凹进去再翻出来"的皮肤，最近点吸附会把弧线拽进眼窝内壁，
/// 长出来的睫毛比眼皮靠后将近一厘米，GUI 里永远看不见（被皮肤深度测试吃掉）。
/// 射线从 `p + front * far` 朝 `-front` 打，第一个命中面就是朝外的皮面。
///
/// 射线打空（眼形极端、理想点偏到脸外）时逐点回退到最近点吸附，不整体失败。
pub fn project_lid_front(
    surface: &SurfaceIndex,
    points: &[Vec3],
    front: Vec3,
    fallback_normal: Vec3,
    max_gap: f32,
) -> LidFit {
    project_lid_inner(
        surface,
        points,
        fallback_normal,
        max_gap,
        front.try_normalize(),
        None,
    )
}

/// 眼球球的参考面：`center` 球心、`radius` 眼球半径、`gap` 离线面的抬升。
///
/// 为什么要有这一层：眼裂开口处**没有皮肤**。射线从脸前打向眼区时，落在眼裂里的
/// 采样点会穿过开口命中眼窝内壁，弧线因此比眼皮靠后将近一厘米——GUI 里睫毛被
/// 皮肤整片盖住（`nh-studio` 实测 0 像素）。真实睫毛长在睑缘、贴着眼球，
/// 所以这一段的落点应以「眼球表面 + 一点点」为准，由它和皮面**谁更靠外**来决定取谁。
#[derive(Clone, Copy, Debug)]
pub struct LidBall {
    /// 球心（模型空间）。
    pub center: Vec3,
    /// 眼球半径（米）。
    pub radius: f32,
    /// 落点再往外抬升多少（米），用来越过眼睑皮肤本身的厚度。
    pub gap: f32,
}

/// 与 [`project_lid_front`] 同一套口径，额外允许眼球球作为「眼裂内的落点来源」。
///
/// 逐点比较射线先命中哪张面：先到者即为朝外的表面，因此该点是「眼球」还是「脸皮」
/// 由几何自己决定，不需要按内/外眼角硬分区。
pub fn project_lid_front_ball(
    surface: &SurfaceIndex,
    points: &[Vec3],
    front: Vec3,
    fallback_normal: Vec3,
    max_gap: f32,
    ball: Option<LidBall>,
) -> LidFit {
    project_lid_inner(
        surface,
        points,
        fallback_normal,
        max_gap,
        front.try_normalize(),
        ball,
    )
}

fn project_lid_inner(
    surface: &SurfaceIndex,
    points: &[Vec3],
    fallback_normal: Vec3,
    max_gap: f32,
    front: Option<Vec3>,
    ball: Option<LidBall>,
) -> LidFit {
    let mut fit = LidFit::default();
    if points.len() < 2 {
        return fit;
    }
    let fallback = fallback_normal.try_normalize();
    let mut positions = Vec::with_capacity(points.len());
    let mut normals = Vec::with_capacity(points.len());
    // 射线起点放在皮外足够远处；上限按 `max_gap` 放大，避免打到后脑勺。
    let far = max_gap * 4.0;

    for p in points {
        // 射线从远侧朝脸内打：脸皮与眼球球谁先被遇到，谁就是这一点的"外表面"。
        let ray = front.and_then(|f| {
            let skin = surface.raycast(*p + f * far, -f).and_then(|hit| {
                let gap = (hit.point - *p).length();
                (gap <= far).then_some((hit.point, hit.normal, gap, false))
            });
            // 起点必须和皮面射线一致放在脸外：理想点常常就落在眼球**内部**，
            // 从它出发求交会拿到眼球后壁，等于把睫毛又塞回眼窝一趟。
            let ball = ball.and_then(|b| {
                let hit = ray_ball(*p + f * far, -f, b.center, b.radius + b.gap)?;
                let gap = (hit - *p).length();
                let normal = (hit - b.center).try_normalize()?;
                (gap <= far).then_some((hit, normal, gap, true))
            });
            match (skin, ball) {
                (Some(s), Some(b)) => {
                    let ahead_s = (s.0 - *p).dot(f);
                    let ahead_b = (b.0 - *p).dot(f);
                    Some(if ahead_b >= ahead_s { b } else { s })
                }
                (Some(s), None) => Some(s),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        });
        let (closest, raw_normal, gap, from_ball) = match ray {
            Some((point, normal, gap, from_ball)) => {
                fit.ray_hits += 1;
                if from_ball {
                    fit.ball_hits += 1;
                }
                (point, normal, gap, from_ball)
            }
            None => {
                let hit = surface.query(*p);
                (hit.closest, hit.normal, hit.distance, false)
            }
        };
        if !gap.is_finite() || gap > max_gap {
            fit.dropped += 1;
            continue;
        }
        let _ = from_ball;
        let (normal, used_fallback) = match pick_lid_normal(raw_normal, fallback) {
            Some(pair) => pair,
            None => {
                // 连兜底都没有：宁可不长睫毛，也不要长出朝向随机的卡片。
                fit.dropped += 1;
                continue;
            }
        };
        if used_fallback {
            fit.normal_fallbacks += 1;
        }
        fit.max_gap = fit.max_gap.max(gap);
        positions.push(closest);
        normals.push(normal);
    }

    if positions.len() < 2 {
        fit.dropped += positions.len();
        return fit;
    }

    // 切向由相邻点的差分给出（两端单侧差分），与 `LidArc::from_positions` 同一口径，
    // 但法线保留逐点结果——贴合的弧线上法线本来就该逐点不同。
    let n = positions.len();
    let samples = (0..n)
        .map(|i| {
            let prev = positions[i.saturating_sub(1)];
            let next = positions[(i + 1).min(n - 1)];
            LidSample {
                position: positions[i],
                normal: normals[i],
                tangent: (next - prev).try_normalize().unwrap_or(Vec3::X),
            }
        })
        .collect();
    fit.arc = LidArc { samples };
    fit
}

/// 一步到位：吸附弧线 → 生成卡片几何。返回值里的 [`LidFit`] 必须一并交给调用方记账。
pub fn lashes_on_surface(
    surface: &SurfaceIndex,
    points: &[Vec3],
    fallback_normal: Vec3,
    max_gap: f32,
    params: &LashParams,
) -> (LashGeometry, LidFit) {
    let fit = project_lid(surface, points, fallback_normal, max_gap);
    let geometry = build_lashes(&fit.arc, params);
    (geometry, fit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// z=0 的方形平面（法线 ±Z），两块三角形。
    fn plane() -> SurfaceIndex {
        let positions = [
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(-1.0, 1.0, 0.0),
        ];
        let indices = [0u32, 1, 2, 0, 2, 3];
        SurfaceIndex::build(&positions, &indices).expect("平面应可建索引")
    }

    /// 沿 X 排开的一列理想眼睑点，悬浮在 z=0 平面上方 `lift` 米处。
    fn lid_points(n: usize, lift: f32) -> Vec<Vec3> {
        (0..n)
            .map(|i| {
                let t = i as f32 / (n - 1) as f32;
                Vec3::new((t - 0.5) * 0.03, 0.0, lift)
            })
            .collect()
    }

    #[test]
    fn project_lid_snaps_points_onto_the_surface() {
        let surface = plane();
        let fit = project_lid(&surface, &lid_points(9, 0.004), Vec3::Z, 0.01);
        assert_eq!(fit.arc.samples.len(), 9);
        assert_eq!(fit.dropped, 0);
        assert_eq!(fit.normal_fallbacks, 0);
        assert!(
            (fit.max_gap - 0.004).abs() < 1e-4,
            "最大吸附 {}",
            fit.max_gap
        );
        for s in &fit.arc.samples {
            assert!(s.position.z.abs() < 1e-5, "应贴在 z=0 上：{:?}", s.position);
            assert!((s.normal.length() - 1.0).abs() < 1e-4);
            assert!((s.normal.z.abs() - 1.0) < 1e-4, "法线应垂直于平面");
        }
        for s in &fit.arc.samples {
            assert!(
                (s.tangent.x.abs() - 1.0).abs() < 1e-3,
                "切向 {:?}",
                s.tangent
            );
            assert!(s.tangent.dot(s.normal).abs() < 1e-3, "切向须与法线正交");
        }
    }

    #[test]
    fn project_lid_drops_points_that_miss_the_surface() {
        let surface = plane();
        // 5 mm 容差下，5 cm 的悬空点应被丢掉而不是硬吸附。
        let mut points = lid_points(9, 0.004);
        points[4] = Vec3::new(0.0, 0.0, 0.05);
        let fit = project_lid(&surface, &points, Vec3::Z, 0.005);
        assert_eq!(fit.dropped, 1);
        assert_eq!(fit.arc.samples.len(), 8);
        assert!(fit.max_gap <= 0.005 + 1e-6);

        // 全部超限：弧线退化为空，不能产出悬空睫毛。
        let far: Vec<Vec3> = lid_points(9, 0.5);
        let empty = project_lid(&surface, &far, Vec3::Z, 0.005);
        assert_eq!(empty.dropped, 9);
        assert!(empty.arc.samples.is_empty());
        assert!(build_lashes(&empty.arc, &unit()).is_empty());
    }

    #[test]
    fn lid_normal_prefers_surface_then_fallback() {
        // 表面法线可用：原样采用，且不计回退。
        assert_eq!(
            pick_lid_normal(Vec3::new(0.0, 0.0, 3.0), Some(Vec3::Y)),
            Some((Vec3::Z, false))
        );
        // 表面法线退化且有兜底：用兜底，并标记回退。
        let (n, fell_back) = pick_lid_normal(Vec3::ZERO, Some(Vec3::new(0.0, 2.0, 0.0))).unwrap();
        assert_eq!(n, Vec3::Y);
        assert!(fell_back);
        // 两边都不可用：拒绝这个点，而不是随机给朝向。
        assert_eq!(pick_lid_normal(Vec3::ZERO, None), None);
        assert_eq!(pick_lid_normal(Vec3::ZERO, Some(Vec3::ZERO)), None);
    }

    #[test]
    fn project_lid_survives_degenerate_triangles() {
        // 三点共线（退化三角形）：查询不能 panic，弧线要么为空、要么法线全部归一。
        let positions = [
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
        ];
        let Ok(surface) = SurfaceIndex::build(&positions, &[0u32, 1, 2]) else {
            return;
        };
        let fit = project_lid(&surface, &lid_points(5, 0.0), Vec3::Y, 0.01);
        assert!(fit.dropped + fit.arc.samples.len() == 5);
        for s in &fit.arc.samples {
            assert!((s.normal.length() - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn end_to_end_on_surface_grows_outward() {
        let surface = plane();
        let (geometry, fit) = lashes_on_surface(
            &surface,
            &lid_points(15, 0.0),
            Vec3::Z,
            0.01,
            &LashParams {
                curl: 0.4,
                ..unit()
            },
        );
        assert_eq!(fit.dropped, 0);
        assert!(geometry.cards >= 8, "实测根数 {}", geometry.cards);
        for v in &geometry.vertices {
            assert!(v.position.z >= -1e-6);
            assert!(v.position.z < 0.03);
        }
    }

    /// 一条位于 XY 平面、沿 +X 走、法线 +Z 的 30 mm 弧线（近似上眼睑）。
    fn arc(len_mm: f32, sag_mm: f32) -> LidArc {
        let n = 17;
        let positions: Vec<Vec3> = (0..n)
            .map(|i| {
                let t = i as f32 / (n - 1) as f32;
                let x = (t - 0.5) * len_mm * 1e-3;
                // 抛物线拱形：模拟上眼睑的凸起。
                let y = -sag_mm * 1e-3 * (1.0 - (2.0 * t - 1.0).powi(2));
                Vec3::new(x, y, 0.0)
            })
            .collect();
        LidArc::from_positions(&positions, Vec3::Z)
    }

    fn unit() -> LashParams {
        LashParams {
            density: 0.5,
            length: 0.5,
            curl: 0.3,
            thickness: 0.5,
            ..LashParams::default()
        }
    }

    #[test]
    fn empty_or_degenerate_arc_yields_no_geometry() {
        assert!(build_lashes(&LidArc::default(), &unit()).is_empty());
        let one = LidArc {
            samples: vec![LidSample {
                position: Vec3::ZERO,
                normal: Vec3::Z,
                tangent: Vec3::X,
            }],
        };
        assert!(build_lashes(&one, &unit()).is_empty());
        // 全部点重合：弧长为 0，不能除零，也不能产出卡片。
        let same = LidArc::from_positions(&[Vec3::ONE; 5], Vec3::Z);
        assert!(build_lashes(&same, &unit()).is_empty());
    }

    #[test]
    fn degenerate_normal_is_skipped_not_randomized() {
        let positions: Vec<Vec3> = (0..5)
            .map(|i| Vec3::new(i as f32 * 1e-3, 0.0, 0.0))
            .collect();
        // 法线给零：`from_positions` 直接返回空弧线。
        assert!(LidArc::from_positions(&positions, Vec3::ZERO)
            .samples
            .is_empty());
        // 手工构造零法线样本：整体跳过，不产出朝外随机的卡片。
        let bad = LidArc {
            samples: positions
                .iter()
                .map(|p| LidSample {
                    position: *p,
                    normal: Vec3::ZERO,
                    tangent: Vec3::X,
                })
                .collect(),
        };
        assert!(build_lashes(&bad, &unit()).is_empty());
    }

    #[test]
    fn card_count_grows_with_density() {
        let a = arc(30.0, 4.0);
        let counts: Vec<usize> = [0.0, 0.25, 0.5, 0.75, 1.0]
            .iter()
            .map(|d| {
                build_lashes(
                    &a,
                    &LashParams {
                        density: *d,
                        ..unit()
                    },
                )
                .cards
            })
            .collect();
        assert!(counts[0] < counts[4], "密度 0 应比密度 1 稀：{counts:?}");
        for w in counts.windows(2) {
            assert!(w[0] <= w[1], "密度与根数必须单调不减：{counts:?}");
        }
        // 30 mm 眼睑在密度 0.5 下应是十几根的量级，而不是两三根或上百根。
        assert!((8..=24).contains(&counts[2]), "实测根数 {}", counts[2]);
    }

    #[test]
    fn sparse_style_halves_the_cards() {
        let a = arc(30.0, 4.0);
        let natural = build_lashes(&a, &unit()).cards;
        let sparse = build_lashes(
            &a,
            &LashParams {
                style: LashStyle::Sparse,
                ..unit()
            },
        )
        .cards;
        assert!(sparse < natural, "稀疏应更少：{sparse} vs {natural}");
    }

    #[test]
    fn length_and_thickness_move_the_extent() {
        let a = arc(30.0, 4.0);
        let extent = |p: &LashParams| {
            let g = build_lashes(&a, p);
            // 沿法线（+Z）的最大伸出量即"睫毛有多长"。
            g.vertices
                .iter()
                .map(|v| v.position.z)
                .fold(0.0f32, f32::max)
        };
        let short = extent(&LashParams {
            length: 0.0,
            ..unit()
        });
        let long = extent(&LashParams {
            length: 1.0,
            ..unit()
        });
        assert!(long > short * 1.3, "长度应显著拉开：{short} → {long}");

        let width_at_root = |p: &LashParams| {
            let g = build_lashes(&a, p);
            // 第一根卡片根部两个顶点的间距即根宽。
            g.vertices[0].position.distance(g.vertices[1].position)
        };
        let thin = width_at_root(&LashParams {
            thickness: 0.0,
            ..unit()
        });
        let thick = width_at_root(&LashParams {
            thickness: 1.0,
            ..unit()
        });
        assert!(thick > thin * 1.4, "粗细应拉开根宽：{thin} → {thick}");
    }

    #[test]
    fn curl_bends_tips_off_the_lid_plane() {
        let a = arc(30.0, 4.0);
        // 取某排左右两顶点的**中点**：单看左边缘顶点会带上半个根宽 + 端部切线分量。
        let row_center = |g: &LashGeometry, row: usize| {
            let i = row * 2;
            (g.vertices[i].position + g.vertices[i + 1].position) * 0.5
        };
        let delta_of = |curl: f32| {
            let g = build_lashes(&a, &LashParams { curl, ..unit() });
            row_center(&g, SEGMENTS) - row_center(&g, 0)
        };
        let flat = delta_of(0.0);
        let curled = delta_of(1.0);
        // `curl = 0`：尖端沿 `up_hint`（+Y）竖直向上生长，朝观察者（+Z）的分量很小。
        // 这正是「上睫毛从睑缘往上翘」的基准姿态——方向必须由稳定的头部向上给出，
        // 不能靠 `tangent × normal`，否则正面投影会塌成一条眼线。
        assert!(
            flat.y > 0.0 && flat.y > flat.z.abs() * 4.0,
            "curl=0 应竖直向上：{flat:?}"
        );
        // `curl = 1`：尖端额外朝观察者翻出去，+Z 分量至少多出 1 mm。
        assert!(
            curled.z > flat.z + 1e-3,
            "curl=1 应明显外翘：{flat:?} → {curled:?}"
        );
    }

    #[test]
    fn tips_are_narrower_than_roots() {
        let a = arc(30.0, 4.0);
        let g = build_lashes(&a, &unit());
        let root = g.vertices[0].position.distance(g.vertices[1].position);
        let tip_idx = SEGMENTS * 2;
        let tip = g.vertices[tip_idx]
            .position
            .distance(g.vertices[tip_idx + 1].position);
        assert!(tip < root * 0.5, "尖端应收细：根 {root} / 尖 {tip}");
        assert!(tip > 0.0, "尖端不能退化成一点（会丢掉半个三角形）");
    }

    #[test]
    fn indices_are_in_range_and_cover_every_vertex() {
        let a = arc(30.0, 4.0);
        let g = build_lashes(&a, &unit());
        assert!(!g.is_empty());
        assert_eq!(g.vertices.len(), g.cards * (SEGMENTS + 1) * 2);
        assert_eq!(g.triangle_count(), g.cards * SEGMENTS * 2);
        let n = g.vertices.len() as u32;
        assert!(g.indices.iter().all(|i| *i < n), "索引越界");
        // 每个顶点都必须被至少一个三角形引用，否则白拿一份顶点数据。
        let mut used = vec![false; g.vertices.len()];
        for i in &g.indices {
            used[*i as usize] = true;
        }
        assert!(used.iter().all(|u| *u), "存在未被引用的顶点");
    }

    #[test]
    fn normals_and_uvs_stay_in_domain() {
        let a = arc(30.0, 4.0);
        let g = build_lashes(&a, &unit());
        for v in &g.vertices {
            assert!((v.normal.length() - 1.0).abs() < 1e-4, "法线未归一化");
            assert!((0.0..=1.0).contains(&v.uv.x) && (0.0..=1.0).contains(&v.uv.y));
        }
        // v 从 0（根）到 1（尖）单向递增，贴图渐变才不会倒着走。
        let first_card: Vec<f32> = g.vertices[..(SEGMENTS + 1) * 2]
            .iter()
            .map(|v| v.uv.y)
            .collect();
        assert!(first_card.windows(2).all(|w| w[0] <= w[1]));
        assert!((first_card[0] - 0.0).abs() < 1e-6);
        assert!((first_card[first_card.len() - 1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn card_size_stays_in_human_range() {
        let a = arc(30.0, 4.0);
        let p = LashParams {
            length: 1.0,
            thickness: 1.0,
            ..unit()
        };
        let g = build_lashes(&a, &p);
        let root = g.vertices[0].position.distance(g.vertices[1].position);
        assert!(
            (0.001..=0.004).contains(&root),
            "根宽 {root} m 超出人眼量级"
        );
        // 整串睫毛应落在眼睑外侧几毫米内，不能甩到脸颊上。
        let max_out = g
            .vertices
            .iter()
            .map(|v| v.position.z.abs())
            .fold(0.0f32, f32::max);
        assert!(max_out < 0.02, "最长伸出 {max_out} m 不合理");
    }

    #[test]
    fn end_cards_are_shorter_than_middle_ones() {
        let a = arc(40.0, 4.0);
        let g = build_lashes(&a, &unit());
        let card_len = |c: usize| {
            let row = c * (SEGMENTS + 1) * 2;
            let root = g.vertices[row].position;
            let tip = g.vertices[row + SEGMENTS * 2].position;
            root.distance(tip)
        };
        let mid = card_len(g.cards / 2);
        assert!(
            card_len(0) < mid && card_len(g.cards - 1) < mid,
            "眼角两端应短于中段：{} / {} / {}",
            card_len(0),
            mid,
            card_len(g.cards - 1)
        );
    }

    #[test]
    fn style_is_stable_and_round_trips() {
        for s in LashStyle::all() {
            assert_eq!(LashStyle::parse(s.as_str()), Some(s));
        }
        assert_eq!(LashStyle::parse("doll"), None);
    }
}
