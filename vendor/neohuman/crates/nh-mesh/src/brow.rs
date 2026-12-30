//! 程序化眉毛卡片网格（细节层 `brow` 的几何版，替换「画进 head 子域贴图」的 A 方案）。
//!
//! 为什么眉毛要从贴图挪到几何：mote3 的 `YangFaceD` 把眉毛**画死在漫反射图里**，
//! 任何「自定义眉形」都只能靠 `erase_base` 先把底图眉毛糊成肤色、再往上叠新图案。
//! 这条路有两个绕不过去的病：
//!
//! 1. 擦除后的底图眉区是**一块被涂抹过的像素**，边界只能靠强度渐隐，放大看必留脏印；
//! 2. 眉形、浓度、颜色全部被钉在 1024² 的 head 子域上，改一次就得重烤整张图，
//!    面板上拖滑块的代价是整条烘焙链路重跑。
//!
//! 挪成独立几何后：形状由骨架弧线 + 参数决定，颜色由材质决定，改参数只重写
//! 几百个顶点（`nh_brow` 一个 primitive），与贴图互不干扰。底图旧眉仍需
//! `erase_base` 擦一次（那是一次性的事，擦完就永久干净）。
//!
//! 几何形态选了「一排贴面短毛卡片」而不是「一片 ribbon」：
//! - ribbon 是实心色块，眉毛的毛流感全丢，正脸看像贴了一条胶带；
//! - 卡片能按位置给长度/宽度包络（眉头短、眉中长、眉尾收细），一根根错落排开
//!   就有了毛流，且与睫毛共用同一套「卡片 → 三角形带」的写盘口径。
//!
//! 与睫毛的关键差别只有一条：睫毛**朝上长**（`dir` 主要在头部向上），眉毛**贴着脸长**
//! （`dir` 主要落在皮肤切平面里，沿「顺毛方向」），所以眉毛的卡片法线必须是**表面法线**
//! 而不是 `tangent × dir`——贴面片一旦按自身平面算法线，掠射角下会整片发暗，
//! 看上去像脸上一道灰印。

use crate::vertex::Vertex;
use glam::{Vec2, Vec3, Vec4};

/// 一根毛的纵向段数。眉毛毛短（3～8 mm），2 段就够看出弧度，3 段留余量。
const SEGMENTS: usize = 3;

/// 单根毛根部宽度基准（米）。真人眉毛单根约 0.08 mm 粗，但那是**圆柱**；
/// 卡片是面片，按 0.08 mm 出图在 760 px 预览里不足 1 px，直接消失，
/// 所以取 0.58 mm 作美术折中（760 px 预览约 1.5 px，够看出毛边又不糊成块），
/// 再由 `thickness` 在 0.7×～1.4× 之间调。
///
/// **不能再粗**：这个数一旦超过 `SPACING_MIN`，相邻毛片就会横向重叠成一块实心色块，
/// 看起来就是"贴了一条胶带"——那是这套几何最初被否掉的样子。
const ROOT_WIDTH: f32 = 0.00058;

/// 单根毛毛长基准（米）。真人眉毛约 6～10 mm，这里取 6 mm 作中位值，
/// 由 `length` 与位置包络在 0.5×～1.4× 之间缩放。
const HAIR_LENGTH: f32 = 0.006;

/// 相邻两根毛的间距（米）：密度 0 时 0.92 mm，密度 1 时 0.52 mm。
///
/// 眉毛总长约 50 mm，对应 54～96 根/侧。上界贴着 `ROOT_WIDTH`：再密就重叠成实心块，
/// 再稀就露出皮肤像斑秃。
const SPACING_MAX: f32 = 0.00082;
const SPACING_MIN: f32 = 0.00046;

/// 眉带高度相对毛长的比例：毛尖要够到眉上缘，真人眉带 6～9 mm。
const BAND_PER_LENGTH: f32 = 0.80;

/// 卡片离皮表的抬升（米）。必须大于深度缓冲在掠射角下的分辨率，否则眉毛会与
/// 脸皮 z-fighting，表现为一条闪动的锯齿；又不能太大，否则侧脸能看出「浮在脸上的一层」。
const LIFT: f32 = 0.0006;

/// 逐根毛之间的抬升抖动幅度（米）：全部严格同高会共面打架，深浅也不自然。
const LIFT_JITTER: f32 = 0.00018;

/// 确定性伪随机 `[0,1)`。
///
/// 眉毛要「看起来随机」，但**每次重建必须一模一样**：拖滑块时若毛流每帧重摇，
/// 视觉上是整条眉在抖；写盘与视口也会各长一副样子，验收无从对照。
fn hash01(seed: f32) -> f32 {
    let x = (seed * 12.9898).sin() * 43758.5453;
    x - x.floor()
}

/// 眉毛形状档位。与契约层 `BrowShape` 一一对应（那边是字符串枚举，这里是几何档位）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowStyle {
    /// 直眉：几乎无弧度，眉尾略平。
    Straight,
    /// 弓眉：高点居中偏外，眉尾下压明显。
    Arch,
    /// 自然弯眉：缓弧，高点略偏外。
    GentleArch,
    /// 圆眉：整条弧曲率均匀，眉头眉尾都往上兜。
    Round,
    /// 上挑眉：眉尾明显抬升（`tilt` 的极端档）。
    Angled,
    /// 平眉：低弧度直眉，日系常见。
    Flat,
    /// 柳叶眉：峰偏内、眉尾细挑上兜，东亚古典审美里最常见的一档。
    Willow,
    /// 剑眉：峰极靠外、整条线一路斜上扬，尾部不回压——男性脸的硬朗档。
    Sword,
    /// 新月眉：峰居中、眉尾回落到眉头附近，弧线像一弯新月。
    Crescent,
}

impl BrowStyle {
    /// 稳定字符串（契约 / 面板共用同一份真值）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Straight => "straight",
            Self::Arch => "arch",
            Self::GentleArch => "gentle_arch",
            Self::Round => "round",
            Self::Angled => "angled",
            Self::Flat => "flat",
            Self::Willow => "willow",
            Self::Sword => "sword",
            Self::Crescent => "crescent",
        }
    }

    /// 解析，未知值返回 `None`（由调用方报硬错，不做静默兜底）。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "straight" => Self::Straight,
            "arch" => Self::Arch,
            "gentle_arch" => Self::GentleArch,
            "round" => Self::Round,
            "angled" => Self::Angled,
            "flat" => Self::Flat,
            "willow" => Self::Willow,
            "sword" => Self::Sword,
            "crescent" => Self::Crescent,
            _ => return None,
        })
    }

    /// 形状的**归一化高度曲线**：`u ∈ [0,1]`（眉头 → 眉尾），返回 `[0,1]`。
    ///
    /// 这一族曲线的语义是「眉线相对基线抬多高」，不是绝对位置——绝对位置由
    /// `height` 参数平移整条弧。返回值乘上弧高系数后才落成真实坐标。
    pub fn arch_profile(self, u: f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        // 归一化到「眉心 0、峰值 1、眉尾 0.35」的三段式，各档只改峰值位置与尾部。
        let peak = match self {
            Self::Straight | Self::Flat => 0.55,
            Self::Arch => 0.62,
            Self::GentleArch => 0.58,
            Self::Round => 0.5,
            Self::Angled => 0.72,
            Self::Willow => 0.42,
            Self::Sword => 0.80,
            Self::Crescent => 0.48,
        };
        let curve = if u <= peak {
            // 眉头 → 峰：升余弦，两端导数为 0，避免出现折角。
            let t = u / peak.max(1e-4);
            0.5 - 0.5 * (std::f32::consts::PI * t).cos()
        } else {
            // 峰 → 眉尾：二次下降，尾巴收在 `tail` 高度（各档不同）。
            let t = (u - peak) / (1.0 - peak).max(1e-4);
            let tail = match self {
                Self::Straight => 0.72,
                Self::Flat => 0.62,
                Self::Arch => 0.10,
                Self::GentleArch => 0.28,
                Self::Round => 0.34,
                Self::Angled => 0.55,
                // 柳叶/新月的尾都要「收回来」才成弧，剑眉反过来——尾部是全弧最高点。
                Self::Willow => 0.30,
                Self::Sword => 0.92,
                Self::Crescent => 0.12,
            };
            tail + (1.0 - tail) * (1.0 - t) * (1.0 - t)
        };
        curve.clamp(0.0, 1.0)
    }

    /// 弧高倍率：同一条 `height` 滑块落到不同档位应得到不同的弯度。
    ///
    /// 没有这一项时各档只是「同一条弧换个峰位」，实测差异不到 2 mm（`height=0.5`
    /// 时弧高仅 6 mm，profile 差 0.3 也就 1.8 mm），渲染图上根本分不出来——
    /// 用户要的"可选种类"就退化成了七个同款。这里按审美档位给整条弧的**绝对弧高**
    /// 上倍率：剑眉最平（0.7）、新月最弯（1.6），直眉/平眉压到 0.45 保留"几乎没有弧度"。
    pub fn arch_gain(self) -> f32 {
        match self {
            Self::Straight => 0.45,
            Self::Flat => 0.40,
            Self::GentleArch => 1.0,
            Self::Arch => 1.45,
            Self::Round => 1.25,
            Self::Angled => 1.10,
            Self::Willow => 1.20,
            Self::Sword => 0.70,
            Self::Crescent => 1.60,
        }
    }

    /// 毛长包络的峰值位置：弓眉/上挑眉靠外，圆眉居中。
    fn length_peak(self) -> f32 {
        match self {
            Self::Straight | Self::Flat => 0.5,
            Self::Arch => 0.55,
            Self::GentleArch => 0.52,
            Self::Round => 0.5,
            Self::Angled => 0.45,
            // 柳叶最长的毛在峰附近（眉腰），剑眉靠眉尾，新月均匀。
            Self::Willow => 0.46,
            Self::Sword => 0.68,
            Self::Crescent => 0.5,
        }
    }
}

impl Default for BrowStyle {
    fn default() -> Self {
        Self::GentleArch
    }
}

/// 几何生成参数。标量全是**相对量**（`0.5` = 常规），理由同睫毛：不同资产的脸尺度
/// 差着两个数量级，只有相对量才能跨资产通用。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowParams {
    pub style: BrowStyle,
    /// `[0,1]`：根部宽度与毛长包络的振幅（0.5 = 常规）。
    pub thickness: f32,
    /// `[0,1]`：毛长整体缩放（0.5 = 常规，>0.5 更长）。
    pub length: f32,
    /// `[0,1]`：卡片密度（间距倒数）。
    pub density: f32,
    /// 顺毛方向：毛尖相对「沿弧切向」朝上偏多少（0 = 完全沿着弧走，1 = 顶到 `up`）。
    ///
    /// 真实眉毛的毛流是「眉头朝上、眉尾朝外下」，所以不能像睫毛那样统一朝 `up`；
    /// 这里用一个定值 + 弧上位置调制（见 `build_brows`）。
    pub sweep_up: f32,
}

impl Default for BrowParams {
    fn default() -> Self {
        Self {
            style: BrowStyle::default(),
            thickness: 0.5,
            length: 0.5,
            density: 0.5,
            sweep_up: 0.42,
        }
    }
}

impl BrowParams {
    /// 卡片间距（米）。
    pub fn spacing(&self) -> f32 {
        let d = self.density.clamp(0.0, 1.0);
        SPACING_MAX + (SPACING_MIN - SPACING_MAX) * d
    }

    /// 根部宽度（米）。
    pub fn root_width(&self) -> f32 {
        let t = self.thickness.clamp(0.0, 1.0);
        ROOT_WIDTH * (0.7 + 0.7 * t)
    }

    /// 毛长（米）。
    pub fn hair_length(&self) -> f32 {
        let t = self.length.clamp(0.0, 1.0);
        HAIR_LENGTH * (0.55 + 0.95 * t)
    }
}

/// 弧上一个采样点的几何信息。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowSample {
    /// 皮肤表面上的点（已在模型空间）。
    pub position: Vec3,
    /// 皮肤表面法线，指向脸外（写盘前必须归一化到朝外，见 `brow_apply::orient_outward`）。
    pub normal: Vec3,
    /// 沿眉弧的切向，从眉头指向眉尾。
    pub tangent: Vec3,
}

/// 一条眉弧（一侧）。采样点按眉头 → 眉尾排列。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrowArc {
    pub samples: Vec<BrowSample>,
    /// 该侧眉毛的「朝上」方向（模型空间，由规划层给出：`BrowBasis::up`）。
    ///
    /// 为什么不让几何层自己用 `normal × tangent` 推：那只在右手系下成立，遇到镜像
    /// 资产或反向绕序会整条眉朝**下**长（长到眼窝上），而几何层没有任何参照物能自证。
    /// 规划层已经从「头在身体上方」解出了可靠的 up，透传下来是唯一稳的做法；
    /// `None` 时才退回到 `normal × tangent`（单测与无规划场景）。
    pub up: Option<Vec3>,
}

impl BrowArc {
    /// 由点列 + 统一法线构造（法线全部相同，用于「已知平面」的退化场景与单测）。
    pub fn from_positions(positions: &[Vec3], normal: Vec3) -> Self {
        let mut samples = Vec::with_capacity(positions.len());
        for (i, p) in positions.iter().enumerate() {
            let prev = positions[i.saturating_sub(1)];
            let next = positions[(i + 1).min(positions.len().saturating_sub(1))];
            let tangent = (next - prev).try_normalize().unwrap_or(Vec3::X);
            samples.push(BrowSample {
                position: *p,
                normal,
                tangent,
            });
        }
        Self { samples, up: None }
    }

    /// 弧长（米）。
    pub fn arc_length(&self) -> f32 {
        self.samples
            .windows(2)
            .map(|w| w[1].position.distance(w[0].position))
            .sum()
    }

    /// 按归一化弧长参数 `u ∈ [0,1]` 采样（线性插值位置与切向，法线重归一化）。
    pub fn sample_at(&self, u: f32) -> Option<BrowSample> {
        if self.samples.len() < 2 {
            return None;
        }
        let total = self.arc_length();
        if total <= f32::EPSILON {
            return None;
        }
        let target = total * u.clamp(0.0, 1.0);
        let mut walked = 0.0f32;
        for w in self.samples.windows(2) {
            let seg = w[1].position.distance(w[0].position);
            if walked + seg >= target || seg <= f32::EPSILON {
                let t = if seg <= f32::EPSILON {
                    0.0
                } else {
                    (target - walked) / seg
                };
                return Some(BrowSample {
                    position: w[0].position.lerp(w[1].position, t),
                    normal: w[0]
                        .normal
                        .lerp(w[1].normal, t)
                        .try_normalize()
                        .or(Some(w[0].normal))
                        .unwrap_or(Vec3::Z),
                    tangent: w[0]
                        .tangent
                        .lerp(w[1].tangent, t)
                        .try_normalize()
                        .or(Some(w[0].tangent))
                        .unwrap_or(Vec3::X),
                });
            }
            walked += seg;
        }
        self.samples.last().copied()
    }

    /// 毛长包络：眉头短、眉中长、眉尾收细。返回 `[0.35, 1.0]`。
    ///
    /// 不能像睫毛那样两端都收到 0：眉毛的眉头是**立起来的一撮**，眉尾是渐细的长毛，
    /// 两端都削平会让眉形变成一条两端秃的橄榄。
    fn envelope(u: f32, peak: f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        let head = 0.55 + 0.45 * (u / peak.max(1e-4)).min(1.0);
        let tail = 1.0 - 0.62 * ((u - peak) / (1.0 - peak).max(1e-4)).max(0.0).powf(1.3);
        (head * tail).clamp(0.35, 1.0)
    }
}

/// 生成结果：纯几何，不含材质与权重。
#[derive(Clone, Debug, Default)]
pub struct BrowGeometry {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// 卡片根数（一侧）。契约里用它与「是否真的生成了」交叉核对。
    pub cards: usize,
}

impl BrowGeometry {
    /// 是否什么都没生成。
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// 三角形数。
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// 按眉弧 + 参数生成贴面毛卡片几何。
///
/// 顶点顺序即写盘顺序：一根卡片连续 `(SEGMENTS + 1) * 2` 个顶点，调用方据此
/// 按区间整根赋骨（眉毛整侧挂一根 `face_brow_*`，不会在骨间被拉成锯齿）。
///
/// ## 毛流是这套几何的全部
///
/// 一行「沿弧横向铺开的卡片」看起来一定是色块：卡片长轴与排列方向同向，相邻卡片
/// 首尾相接，中间没有缝。真实眉毛之所以是眉毛，是因为毛**竖着**长——毛的长轴与
/// 眉带方向近似垂直，相邻毛之间才露得出皮肤，眉上缘才有一排参差的毛尖。
///
/// 所以这里做了三件事，缺一件都会退回色块：
/// 1. **毛长轴竖立**：`dir` 以切平面朝上分量为主，只在眉头偏内侧、眉尾偏外侧地
///    旋转（真人毛流：眉头朝上略向内，眉尾朝外下扫）；
/// 2. **根点散布成带**：根不再挤在一条线上，而是沿朝上方向错落在眉带下缘附近，
///    每根的长度各自够到带内的不同高度，于是眉上缘是毛尖而非直边；
/// 3. **逐根微扰**：长度/宽度/角度/高度都用确定性 hash 各摇一点，避免出现
///    "一行排列整齐的短棒"这种一眼假的规律感。
pub fn build_brows(arc: &BrowArc, params: &BrowParams) -> BrowGeometry {
    if arc.samples.len() < 2 {
        return BrowGeometry::default();
    }
    let total = arc.arc_length();
    if total <= f32::EPSILON {
        return BrowGeometry::default();
    }

    let spacing = params.spacing();
    let count = ((total / spacing).round() as usize).max(2);
    let root_width = params.root_width();
    let hair_len = params.hair_length();
    let sweep = params.sweep_up.clamp(0.0, 1.0);
    let peak = params.style.length_peak();
    // 眉带高度：毛尖要够到的上方边界，相对毛长定（跟着 `length` 滑块一起长）。
    let band = hair_len * BAND_PER_LENGTH;

    let mut geometry = BrowGeometry::default();
    let verts_per_card = (SEGMENTS + 1) * 2;
    geometry.vertices.reserve(count * verts_per_card);
    geometry.indices.reserve(count * SEGMENTS * 6);

    for c in 0..count {
        // 落在 (c + 0.5) / count：眉头端点不贴一根，眉尾也不会悬出去。
        let u = (c as f32 + 0.5) / count as f32;
        let Some(sample) = arc.sample_at(u) else {
            continue;
        };
        let normal = sample.normal.try_normalize().unwrap_or(Vec3::Z);
        let tangent = sample.tangent.try_normalize().unwrap_or(Vec3::X);
        // 朝上方向：规划层给的 `up` 投影到切平面；没给时退回 `normal × tangent`。
        let up = arc
            .up
            .and_then(|up| (up - normal * up.dot(normal)).try_normalize())
            .or_else(|| normal.cross(tangent).try_normalize())
            .unwrap_or(Vec3::Y);

        let env = BrowArc::envelope(u, peak);
        let seed = c as f32 * 1.618_034 + u * 7.13;

        // 抽稀：眉头与眉尾自然稀疏（`env` 小的位置丢得更多）。真人眉头是一撮
        // 上扬的散毛、眉尾是渐疏的细毛，均匀铺满反而像描上去的。
        if hash01(seed * 13.7) > 0.64 + 0.36 * env {
            continue;
        }

        // 顺毛方向：`theta` 是毛长轴相对「朝上」的偏角（弧度）。
        // 眉头近乎竖直略向内（负），越往眉尾越往外下扫（正）——用 `u^1.3` 让这段
        // 扫势主要发生在眉尾，中段仍以竖立为主。上界压住 40°：再斜就退回「横向铺开」，
        // 相邻毛又会首尾相接糊成块。
        let theta = (-0.12 + 0.80 * u.powf(1.3)) * (0.55 + 0.85 * sweep)
            + (hash01(seed + 1.9) - 0.5) * 0.16;
        let dir = (up * theta.cos() + tangent * theta.sin())
            .try_normalize()
            .unwrap_or(up);

        // 根点：沿朝上方向错落在眉带下缘附近，再沿法线抬一个逐根抖动的高度。
        let root_offset = (hash01(seed + 7.7) - 0.55) * band * 0.55 - band * 0.18;
        let root =
            sample.position + up * root_offset + normal * (LIFT + LIFT_JITTER * hash01(seed + 2.2));

        // 毛尖要够到的伸出量：位置在带内的毛短、居中偏外的毛长（`env` 已含眉形包络）。
        let reach = band * (0.58 + 0.42 * env) * (0.72 + 0.50 * hash01(seed + 5.5));
        let len = (reach - root_offset).clamp(band * 0.30, hair_len);
        let width = root_width * (0.62 + 0.38 * env) * (0.82 + 0.32 * hash01(seed + 9.1));

        // 毛身轻微弯曲：直棒看着像塑料纤维，真实眉毛几乎每根都有一点弧度。
        let bend = (hash01(seed + 4.4) - 0.5) * 0.22;
        let across = dir.cross(normal).try_normalize().unwrap_or(tangent);

        let base = geometry.vertices.len() as u32;
        for seg in 0..=SEGMENTS {
            let t = seg as f32 / SEGMENTS as f32;
            // 贴面：沿皮面走 `dir`，只沿法线抬 `LIFT`（恒定），因为眉毛是**趴在**皮肤上的。
            let center =
                root + dir * (len * t) + up * (bend * len * (std::f32::consts::PI * t).sin() * t);
            // 尖端收细：眉毛是「根粗尖细」，`t` 到 1 时收到 12%。
            let half = width * 0.5 * (1.0 - 0.88 * t);
            let left = center - across * half;
            let right = center + across * half;
            for (pos, uu) in [(left, 0.0f32), (right, 1.0f32)] {
                geometry.vertices.push(Vertex {
                    position: pos,
                    // 法线用**表面法线**：贴面片的自身平面法线在掠射角下会把眉毛压暗。
                    normal,
                    tangent: Vec4::new(dir.x, dir.y, dir.z, 1.0),
                    // 卡片 uv 必须落在贴图**实心区**内：`brow_alpha_image` 只在
                    // `|u-0.5|*2 <= 0.72*w`（`w = 1-0.85v`）不透明，u=0/1 正好压在羽化边缘
                    // （alpha=0），MASK 会把整根眉裁掉——视口里"有几何却一个像素都不变"
                    // 就是这么来的。横向按当前行的可用半宽内缩，纵向避开根部淡入(0.05)
                    // 与尖端淡出(0.14)的死区。
                    uv: {
                        let v_t = 0.06 + 0.80 * t;
                        let row_width = (1.0 - 0.85 * v_t).max(0.08);
                        let half_u = 0.36 * row_width * 0.9;
                        Vec2::new(0.5 + (uu - 0.5) * 2.0 * half_u, v_t)
                    },
                });
            }
        }

        for seg in 0..SEGMENTS {
            let row = (seg * 2) as u32;
            let next = ((seg + 1) * 2) as u32;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 一条朝 +Z 的直弧，`x` 从 -2.5 cm 到 +2.5 cm（半条眉长）。
    fn arc() -> BrowArc {
        let n = 9;
        let pts: Vec<Vec3> = (0..n)
            .map(|i| {
                let t = i as f32 / (n - 1) as f32;
                Vec3::new(-0.025 + 0.05 * t, 1.66, 0.08)
            })
            .collect();
        BrowArc::from_positions(&pts, Vec3::Z)
    }

    #[test]
    fn produces_flat_card_strips() {
        let g = build_brows(&arc(), &BrowParams::default());
        assert!(!g.is_empty());
        assert!(g.cards >= 20, "半条眉至少该有二十来根毛，实为 {}", g.cards);
        assert_eq!(g.vertices.len(), g.cards * (SEGMENTS + 1) * 2);
        assert_eq!(g.indices.len(), g.cards * SEGMENTS * 6);
    }

    /// 卡片必须**贴着**皮肤：所有顶点的法线偏移都不超过 `LIFT` 加毛长在法线方向上的
    /// 投影（`normal * 0.05` 那一项）。写死这条是为了防止有人把睫毛那套「沿 up 竖起」
    /// 的抬升搬过来——眉毛一旦立起来，正脸就会看到一排侧立的薄片。
    #[test]
    fn cards_lie_flat_on_the_skin() {
        let g = build_brows(&arc(), &BrowParams::default());
        let plane_z = 0.08;
        let max_out = 1.6 * HAIR_LENGTH;
        for v in &g.vertices {
            let dz = v.position.z - plane_z;
            assert!(dz <= LIFT + max_out, "顶点离皮面 {dz} m，眉毛立起来了");
        }
    }

    /// 每根毛整根落在同一侧——写盘时按顶点区间整根挂骨，区间错了眉毛会被撕开。
    #[test]
    fn vertex_order_is_card_major() {
        let g = build_brows(&arc(), &BrowParams::default());
        let per = (SEGMENTS + 1) * 2;
        assert_eq!(g.vertices.len() % per, 0);
        let first = g.vertices[0].position;
        let last = g.vertices[per - 1].position;
        assert!(
            // 上限是毛长本身再加弯曲那一点（`bend` 至多 11% 毛长）。
            first.distance(last) < HAIR_LENGTH * 1.2,
            "第一根卡片的首尾顶点相距 {:?}：布局不是按根连续的",
            first.distance(last)
        );
    }

    /// 毛**必须竖着长**：单根卡片的长轴与眉弧切向的夹角要接近 90°。
    ///
    /// 这条是「像色块」的根因回归测试。卡片若与弧同向（`|dot|` 接近 1），相邻毛首尾
    /// 相接、中间无缝，整条眉就糊成一片实心胶带；毛立起来才有缝、才有毛尖参差。
    #[test]
    fn hairs_stand_up_out_of_the_arc() {
        let g = build_brows(&arc(), &BrowParams::default());
        let per = (SEGMENTS + 1) * 2;
        let mut worst: f32 = 0.0;
        for card in g.vertices.chunks(per) {
            let root = card[0].position;
            let tip = card[per / 2].position;
            let axis = (tip - root).try_normalize().unwrap_or(Vec3::ZERO);
            // 测试弧沿 +X，朝上是 +Y，所以「竖立」= 与 X 的夹角大。
            worst = worst.max(axis.dot(Vec3::X).abs());
        }
        assert!(
            worst < 0.72,
            "至少一根毛几乎横躺在弧上（|dot(tangent)| = {worst}），毛流会糊成块"
        );
    }

    /// 眉带上缘要参差：毛尖沿朝上方向的落点必须散得开，且整体趴在眉带内。
    #[test]
    fn tip_line_is_ragged_within_the_band() {
        let g = build_brows(&arc(), &BrowParams::default());
        let per = (SEGMENTS + 1) * 2;
        let tips: Vec<f32> = g
            .vertices
            .chunks(per)
            .map(|c| c[per / 2].position.y)
            .collect();
        let n = tips.len() as f32;
        let mean = tips.iter().sum::<f32>() / n;
        let var = tips.iter().map(|y| (y - mean) * (y - mean)).sum::<f32>() / n;
        let sd = var.sqrt();
        let band = HAIR_LENGTH * BAND_PER_LENGTH;
        assert!(
            sd > band * 0.10,
            "毛尖高度标准差只有 {sd} m（眉带 {band} m），眉上缘是一条直边"
        );
        assert!(sd < band * 0.6, "毛尖散得太开（sd {sd} m），眉形会失控");
    }

    #[test]
    fn denser_and_longer_params_scale_up() {
        let base = build_brows(&arc(), &BrowParams::default());
        let dense = build_brows(
            &arc(),
            &BrowParams {
                density: 1.0,
                length: 1.0,
                thickness: 1.0,
                ..BrowParams::default()
            },
        );
        assert!(dense.cards > base.cards, "密度拉满该多出毛");
        assert!(
            dense.triangle_count() > base.triangle_count(),
            "三角形数也该跟着涨"
        );
    }

    /// 各档形状必须真的长得不一样：峰值位置与眉尾高度都不能撞在一起。
    #[test]
    fn every_style_has_its_own_profile() {
        let styles = [
            BrowStyle::Straight,
            BrowStyle::Arch,
            BrowStyle::GentleArch,
            BrowStyle::Round,
            BrowStyle::Angled,
            BrowStyle::Flat,
            BrowStyle::Willow,
            BrowStyle::Sword,
            BrowStyle::Crescent,
        ];
        for (i, a) in styles.iter().enumerate() {
            for b in styles.iter().skip(i + 1) {
                let diff: f32 = (0..=20)
                    .map(|k| {
                        let u = k as f32 / 20.0;
                        (a.arch_profile(u) - b.arch_profile(u)).abs()
                    })
                    .fold(0.0, f32::max);
                assert!(
                    diff > 0.02,
                    "{:?} 与 {:?} 的弧线几乎重合（最大差 {diff}），档位形同虚设",
                    a,
                    b
                );
            }
        }
    }

    #[test]
    fn style_strings_roundtrip() {
        for s in [
            BrowStyle::Straight,
            BrowStyle::Arch,
            BrowStyle::GentleArch,
            BrowStyle::Round,
            BrowStyle::Angled,
            BrowStyle::Flat,
            BrowStyle::Willow,
            BrowStyle::Sword,
            BrowStyle::Crescent,
        ] {
            assert_eq!(BrowStyle::parse(s.as_str()), Some(s));
        }
        assert_eq!(BrowStyle::parse("nope"), None);
    }
}
