//! 唇色贴图染色：把「面板上的唇色」折算成一个**只落在嘴唇上**的 UV 遮罩，
//! 再把唇色混进那部分像素。
//!
//! # 为什么不能像 `skin_tone` 那样只写 `baseColorFactor`
//!
//! `baseColorFactor` 是整张乘的：嘴唇变红，**整张脸一起变红**。面板上「我要这个
//! 人的唇色偏深」落到产物里应该只动嘴唇那几十个像素，所以需要一层「哪些像素算
//! 嘴唇」的判定——与 `skin_paint` 用色彩学判皮肤不同，嘴唇在贴图上没有色彩特征
//! （整张脸是一块肤色，唇部根本没画在上面），只能用 **UV 几何**判定。
//!
//! # 唇部 UV 不是猜的，是从唇骨权重顶点上标出来的
//!
//! `default_male_mote3_facefix.glb` 的 `mesh0/prim0`（`lambert12`，即 `YangFaceD`
//! 那张脸皮贴图）里，绑在 `face_lip_upper_l/r`、`face_lip_lower_l/r`、
//! `face_lip_corner_l/r` 六根骨上的顶点共 317 个，它们的 UV 密集落在
//! `(0.50, 0.68..0.76)`；把这批顶点按「唇形多边形 + 软边」在两版参数上渲染比对，
//! 最终确定 [`LipFrame::base`] 的那组数（中心 `(0.500, 0.720)`、半宽 `0.068`、
//! 上唇 `0.034`、下唇 `0.050`）——上下唇贴合、不多咬一圈人中、也不漏唇角。
//!
//! # 为什么返回权重而不是布尔
//!
//! 嘴唇没有硬边界（唇缘到皮肤是渐变的），0/1 掩码会留下肉眼可见的一圈硬边。
//! 所以本模块的判定返回 `f32 ∈ [0,1]`，边缘按 [`LipFrame::feather`] 平滑过渡。
//!
//! # 与视口的一致性
//!
//! 视口（`nh-studio` 的 `MaterialSet::albedo_with`）与导出（`nh_io::lip_apply`
//! 的贴图烘焙）调的是**同一组** `LipFrame::weight` / `LipPaint::shade_linear`：
//! 两边各写一份「唇色怎么混」，就是"面板看着对、Blender 打开差一档"的来源。

use crate::appearance::{linear_to_srgb, srgb_to_linear};
use glam::{Vec2, Vec3};

/// 唇色滑杆的参考亮度（线性域）。
///
/// 混色时把目标色按「像素自身亮度 / 这个参考亮度」缩放，等于**保留嘴唇原有的
/// 明暗纹理**（唇珠高光、唇缝阴影都还在），只换色相与饱和。取 0.5 是因为
/// 阳光下的皮肤线性亮度就在这个量级：目标色不会因为基准选错而整体发亮/发黑。
pub const LIP_REF_LUMA: f32 = 0.5;

/// 唇部 UV 几何：一组以「唇中心 + 半宽 + 上下厚度」描述的椭圆族。
///
/// 全部在归一化 UV 空间（0..1），与 `TEXCOORD_0` 同域，因此与贴图分辨率无关。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LipFrame {
    pub center: Vec2,
    /// 唇角到中心的横向半宽。
    pub half_width: f32,
    /// 中心线上唇厚度（往上）。
    pub upper: f32,
    /// 中心线下唇厚度（往下）。
    pub lower: f32,
    /// 唇峰凹陷强度：0 = 上缘是一条平缓椭圆，1 = 中央明显下凹（M 形）。
    pub bow: f32,
    /// 软边宽度（相对归一化距离，0.1 = 唇缘 10% 过渡带）。
    pub feather: f32,
}

impl Default for LipFrame {
    fn default() -> Self {
        Self::base()
    }
}

impl LipFrame {
    /// 实测标定的基准唇形（见模块文档）。
    pub const fn base() -> Self {
        Self {
            center: Vec2::new(0.500, 0.720),
            half_width: 0.068,
            upper: 0.034,
            lower: 0.050,
            bow: 0.35,
            feather: 0.28,
        }
    }

    /// 按捏脸参数缩放基准唇形：嘴宽拉宽遮罩、上/下唇厚改上下厚度、唇峰改凹陷。
    ///
    /// 缩放而不是重新标定：唇部几何本来就跟着唇骨走，参数改的是"这块肉被拉成
    /// 什么样"，UV 遮罩跟着同一组倍率走，才能做到「唇形拉宽，唇色跟着变宽」。
    pub fn scaled(&self, mouth_width: f32, upper: f32, lower: f32, bow: f32) -> Self {
        Self {
            half_width: (self.half_width * mouth_width).clamp(1e-3, 0.4),
            upper: (self.upper * upper).clamp(1e-3, 0.4),
            lower: (self.lower * lower).clamp(1e-3, 0.4),
            bow: (self.bow * bow).clamp(0.0, 1.0),
            ..*self
        }
    }

    /// 几何是否可用（厚度全为 0 时不染色，避免除零与"整张脸都算唇"）。
    pub fn is_valid(&self) -> bool {
        self.half_width > 1e-4
            && self.upper > 1e-4
            && self.lower > 1e-4
            && self.center.is_finite()
            && self.feather > 0.0
    }

    /// 上唇缘在某个横向位置的相对高度（0 = 唇角收成一点，1 = 中心最厚）。
    ///
    /// 椭圆收窄 `sqrt(1-dx²)` 保证唇角尖细；再乘一个居中的高斯凹陷做出唇峰之间的
    /// 缺口（M 形的两峰与中间那道沟正是靠这一项）。
    pub fn upper_edge(&self, dx: f32) -> f32 {
        let dx = dx.clamp(-1.0, 1.0);
        let span = (1.0 - dx * dx).max(0.0).sqrt();
        // 凹陷只做轻微起伏（最多 12%）：`upper` 是**唇峰处**的厚度，上缘整体要覆盖
        // 整片上唇；压太深会把唇峰之间的那截上唇漏出遮罩，染色后看着像缺了一块。
        // M 形本身由几何骨 `lip_cupid_bow` 驱动，不指望 UV 遮罩去表达。
        let dip = self.bow * (-(dx / 0.22) * (dx / 0.22)).exp() * 0.12;
        (span * (1.0 - dip)).max(1e-3)
    }

    /// 下唇缘相对深度：下唇中间最饱满，向两侧收窄（比上唇更圆钝）。
    pub fn lower_edge(&self, dx: f32) -> f32 {
        let dx = dx.clamp(-1.0, 1.0);
        let span = (1.0 - dx * dx).max(0.0).sqrt();
        let bulge = 1.0 + self.bow * 0.12 * (1.0 - dx * dx);
        (span * bulge).max(1e-3)
    }

    /// 某 UV 处的唇部权重（0 = 不在唇上，1 = 唇内部）。
    pub fn weight(&self, uv: Vec2) -> f32 {
        if !self.is_valid() || !uv.is_finite() {
            return 0.0;
        }
        let dx = (uv.x - self.center.x) / self.half_width;
        if dx.abs() >= 1.0 {
            return 0.0;
        }
        let dv = uv.y - self.center.y;
        // 归一化到「唇缘 = 1」的距离：上唇走上缘、下唇走下缘，中间连成一片。
        let d = if dv < 0.0 {
            -dv / (self.upper * self.upper_edge(dx))
        } else {
            dv / (self.lower * self.lower_edge(dx))
        };
        if !(d < 1.0) {
            return 0.0;
        }
        let t = ((1.0 - d) / self.feather).clamp(0.0, 1.0);
        let core = t * t * (3.0 - 2.0 * t);
        // 横向收窄：唇闭合线（dv = 0）在唇角处仍是「唇」，但真实唇角只有一点点，
        // 不收窄的话唇角会拖出一条满权重的横带，染色后像画了口红框。
        let taper = (1.0 - dx * dx).max(0.0).powf(0.45);
        (core * taper).min(1.0)
    }
}

/// 唇色 + 唇形：一次算好传给渲染/烘焙，避免每个像素都重算参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LipPaint {
    pub frame: LipFrame,
    /// 目标色（线性 rgb），来自 `lip_tint` 那条曲线。
    pub tint: Vec3,
    /// 混色强度 0..1（= 唇色滑杆值，0 表示贴图原样）。
    pub strength: f32,
}

impl LipPaint {
    /// 唇色 0..1 → 混色用的线性 rgb。与 `nh_io::material_apply::lip_tint_rgb`
    /// 同一条曲线（那边是导出侧的同一份事实，两边不许各写一套）。
    pub fn tint_rgb(value: f32) -> Vec3 {
        const LOW: Vec3 = Vec3::new(0.55, 0.30, 0.30);
        const MID: Vec3 = Vec3::new(0.78, 0.42, 0.42);
        const HIGH: Vec3 = Vec3::new(0.86, 0.24, 0.28);
        let t = value.clamp(0.0, 1.0);
        if t <= 0.5 {
            LOW.lerp(MID, t / 0.5)
        } else {
            MID.lerp(HIGH, (t - 0.5) / 0.5)
        }
    }

    pub fn new(frame: LipFrame, color: f32) -> Self {
        Self {
            frame,
            tint: Self::tint_rgb(color),
            strength: color.clamp(0.0, 1.0),
        }
    }

    /// 任意 sRGB 唇色 → 混色用的线性 rgb。
    ///
    /// 与 [`Self::tint_rgb`] 的关系：那条曲线是**单滑杆时代**的表达（0..1 → 一段
    /// 粉→红），只能表达色相约 0° 的一条窄带。命名预设与调色盘要的是任意色，
    /// 于是改成"面板上放 sRGB、混色前转线性"，与 [`crate::appearance::srgb_to_linear`]
    /// 同一套编码，视口与导出照旧共用 [`Self::shade_linear`]。
    pub fn tint_of_srgb(srgb: [u8; 3]) -> Vec3 {
        Vec3::new(
            srgb_to_linear(srgb[0]),
            srgb_to_linear(srgb[1]),
            srgb_to_linear(srgb[2]),
        )
    }

    /// 按面板色构造：色彩来自 sRGB，混色强度来自唇色滑杆。
    pub fn from_srgb(frame: LipFrame, srgb: [u8; 3], strength: f32) -> Self {
        Self {
            frame,
            tint: Self::tint_of_srgb(srgb),
            strength: strength.clamp(0.0, 1.0),
        }
    }

    /// 滑杆在 0（或几何无效）时不做任何事：调用方据此跳过整张贴图的烘焙，
    /// 保证「没动唇色」时产物逐字节等于原图。
    pub fn is_identity(&self) -> bool {
        self.strength <= 1e-4 || !self.frame.is_valid()
    }

    /// 目标色按像素亮度缩放后的混色结果（线性域）。
    ///
    /// `base.lerp(target, w * strength)`：`w = 0` 时逐分量原样返回，唇缘以外
    /// 一个像素都不动；`w = 1` 且滑杆拉满时整块换色。
    pub fn shade_linear(&self, base: Vec3, uv: Vec2) -> Vec3 {
        let w = self.frame.weight(uv);
        if w <= 0.0 || self.is_identity() {
            return base;
        }
        let luma = 0.2126 * base.x + 0.7152 * base.y + 0.0722 * base.z;
        let target = self.tint * (luma / LIP_REF_LUMA);
        base.lerp(target, (w * self.strength).clamp(0.0, 1.0))
    }

    /// 贴图像素着色（sRGB 8 位，导出侧用）。
    pub fn shade_srgb8(&self, px: [u8; 3], uv: Vec2) -> [u8; 3] {
        let w = self.frame.weight(uv);
        if w <= 0.0 || self.is_identity() {
            return px;
        }
        let base = Vec3::new(
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        );
        let out = self.shade_linear(base, uv);
        [
            linear_to_srgb(out.x),
            linear_to_srgb(out.y),
            linear_to_srgb(out.z),
        ]
    }
}

/// 命名唇色预设：面板上「一排色块」的数据源。
///
/// # 为什么是 sRGB 而不是线性
///
/// 面板要画色块、要显示 `#RRGGBB`、要让人用取色器照着输，这些全是 sRGB 语言；
/// 线性只活在混色那一步（[`LipPaint::tint_of_srgb`]）。两边各存一份必然出现
/// "色块是这只红、嘴唇是那只红"的偏差。
///
/// # 为什么不复用 `LipPaint::tint_rgb` 的曲线
///
/// 那条曲线只有粉→红一段（色相约 0°），表达不了豆沙、玫红、裸棕这些偏黄/偏紫的
/// 唇色。预设是**面板事实**，曲线是**旧滑杆语义**，两者并存：旧滑杆仍按曲线取色，
/// 选了预设/调色盘则按 sRGB 取色。
///
/// 第一档 `natural_pink` 的 sRGB 恰好等于 `tint_rgb(0.5)` 的编码结果，
/// 因此「默认唇色」与老资产、老截图逐像素一致（有测试守着）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LipSwatch {
    /// 进配方/JSON 的稳定 id（改名不许动它）。
    pub id: &'static str,
    /// 面板上的中文名。
    pub label: &'static str,
    /// 面板色块色（sRGB 8 位）。
    pub srgb: [u8; 3],
}

/// 八档命名唇色，顺序即面板顺序（第一档 = 默认）。
pub const LIP_SWATCHES: [LipSwatch; 8] = [
    LipSwatch {
        id: "natural_pink",
        label: "自然粉",
        srgb: [229, 173, 173],
    },
    LipSwatch {
        id: "bean_paste",
        label: "豆沙",
        srgb: [192, 138, 138],
    },
    LipSwatch {
        id: "coral",
        label: "珊瑚",
        srgb: [240, 128, 110],
    },
    LipSwatch {
        id: "peach",
        label: "蜜桃",
        srgb: [244, 167, 155],
    },
    LipSwatch {
        id: "true_red",
        label: "正红",
        srgb: [211, 32, 46],
    },
    LipSwatch {
        id: "rose_red",
        label: "玫红",
        srgb: [214, 76, 134],
    },
    LipSwatch {
        id: "oxblood",
        label: "深枣",
        srgb: [126, 34, 51],
    },
    LipSwatch {
        id: "nude_brown",
        label: "裸棕",
        srgb: [181, 130, 114],
    },
];

/// 按 id 找预设（配方回读用）。
pub fn find_lip_swatch(id: &str) -> Option<usize> {
    LIP_SWATCHES.iter().position(|swatch| swatch.id == id)
}

/// 按 sRGB 找预设：命中就返回下标。
///
/// 调色盘拖到某个预设的颜色上时，面板会重新点亮那一格——不这么做，用户会以为
/// 自己选的是"自定义"，其实颜色与某一档一模一样。
pub fn nearest_lip_swatch(srgb: [u8; 3]) -> Option<usize> {
    LIP_SWATCHES.iter().position(|swatch| swatch.srgb == srgb)
}

/// sRGB 8 位 → HSV（h ∈ 0..360，s/v ∈ 0..1）。
///
/// 调色盘用 HSV 而不是 RGB 三根滑杆：唇色改动主要是"换色相 + 提饱和度"，
/// RGB 下这三件事耦合在一起，拖红通道整块会发灰。
pub fn srgb_to_hsv(srgb: [u8; 3]) -> (f32, f32, f32) {
    let r = f32::from(srgb[0]) / 255.0;
    let g = f32::from(srgb[1]) / 255.0;
    let b = f32::from(srgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= 1e-6 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    (h.clamp(0.0, 360.0), s, max)
}

/// HSV → sRGB 8 位（与 [`srgb_to_hsv`] 互为逆运算，量化到最近整数）。
pub fn hsv_to_srgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let enc = |channel: f32| ((channel + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [enc(r1), enc(g1), enc(b1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> LipFrame {
        LipFrame::base()
    }

    #[test]
    fn center_hits_and_far_pixels_do_not() {
        let f = frame();
        assert!(f.weight(f.center) > 0.99, "唇中心必须满权重");
        assert_eq!(f.weight(Vec2::new(0.50, 0.50)), 0.0, "额头不该被染色");
        assert_eq!(f.weight(Vec2::new(0.50, 0.90)), 0.0, "下巴不该被染色");
        assert_eq!(f.weight(Vec2::new(0.20, 0.72)), 0.0, "脸颊不该被染色");
        assert_eq!(f.weight(Vec2::new(0.80, 0.72)), 0.0, "右脸颊不该被染色");
    }

    /// 上下唇厚度不对称：中心往下 0.04 仍在上唇厚度之外、但属于下唇（> 上唇 0.034）。
    #[test]
    fn lower_lip_is_thicker_than_upper() {
        let f = frame();
        let up = f.weight(Vec2::new(0.5, 0.720 - 0.025));
        let down = f.weight(Vec2::new(0.5, 0.720 + 0.042));
        assert!(up > 0.25, "上唇 0.025 处应在唇内，实得 {up}");
        assert!(down > 0.25, "下唇 0.042 处应在唇内，实得 {down}");
        // 对称位置的对比才是「下唇更厚」的证据：往下 0.042 有颜色、往上同样 0.042 没有了。
        assert_eq!(f.weight(Vec2::new(0.5, 0.720 - 0.042)), 0.0);
        // 唇缝上下沿中心线两侧都还得有肉，不能因为唇缝而剃光（无唇缝掩膜的贴图底色仍是肤色）。
        assert!(f.weight(Vec2::new(0.5, 0.720)) > 0.95);
    }

    /// 唇峰只做**轻微**起伏：遮罩负责「这片是嘴唇」，M 形由几何骨 `lip_cupid_bow` 驱动。
    ///
    /// 因此这里守的不是「中央必须比两侧低」，而是相反的边界：起伏幅度不许大，
    /// 一旦超过 15% 就会把唇峰之间那截上唇漏出遮罩，染色后看着像缺了一块。
    #[test]
    fn cupids_bow_keeps_uppers_covered() {
        let f = frame();
        for bow in [0.0_f32, 0.35, 1.0] {
            let f = LipFrame { bow, ..f };
            let center = f.upper_edge(0.0);
            let flank = f.upper_edge(0.30);
            assert!(
                (center - flank).abs() < 0.15,
                "bow={bow} 时上缘起伏过大（中央 {center} / 侧翼 {flank}）"
            );
            assert!(center > 0.8, "bow={bow} 时中央上缘被压太扁：{center}");
        }
        // 无唇峰 = 纯椭圆，中央恰为 1.0。
        let flat = LipFrame { bow: 0.0, ..f };
        assert!((flat.upper_edge(0.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn corners_taper_to_nothing() {
        let f = frame();
        let w_mid = f.weight(Vec2::new(0.5, 0.72));
        let w_corner = f.weight(Vec2::new(0.5 + 0.066, 0.72));
        assert!(w_mid > 0.9 && w_corner < 0.35, "唇角应当收尖：{w_corner}");
    }

    #[test]
    fn edge_is_soft_not_a_hard_cut() {
        let f = frame();
        // 沿中心线往下扫描：必须存在一个 0 < w < 1 的过渡带。
        let mut middle = 0;
        for i in 0..200 {
            let y = 0.720 + 0.001 * i as f32;
            let w = f.weight(Vec2::new(0.5, y));
            if w > 0.05 && w < 0.95 {
                middle += 1;
            }
        }
        assert!(middle >= 3, "唇缘缺少软边过渡（中间态像素 {middle} 个）");
    }

    #[test]
    fn scaled_frame_follows_shape_params() {
        let f = frame().scaled(1.2, 0.8, 1.3, 1.0);
        assert!((f.half_width - 0.068 * 1.2).abs() < 1e-6);
        assert!((f.upper - 0.034 * 0.8).abs() < 1e-6);
        assert!((f.lower - 0.050 * 1.3).abs() < 1e-6);
        // 嘴宽拉宽后，原来在唇外 0.070 处应当进唇。
        assert!(f.weight(Vec2::new(0.5 + 0.070, 0.720)) > 0.0);
        assert_eq!(frame().weight(Vec2::new(0.5 + 0.070, 0.720)), 0.0);
    }

    #[test]
    fn tint_curve_matches_export_side() {
        assert_eq!(LipPaint::tint_rgb(0.0), Vec3::new(0.55, 0.30, 0.30));
        assert_eq!(LipPaint::tint_rgb(1.0), Vec3::new(0.86, 0.24, 0.28));
        let mid = LipPaint::tint_rgb(0.5);
        assert!((mid - Vec3::new(0.78, 0.42, 0.42)).length() < 1e-5);
    }

    #[test]
    fn zero_color_leaves_pixels_untouched() {
        let paint = LipPaint::new(frame(), 0.0);
        let px = [210, 170, 150];
        assert_eq!(paint.shade_srgb8(px, Vec2::new(0.5, 0.72)), px);
        assert!(paint.is_identity());
    }

    #[test]
    fn full_color_makes_lips_redder_and_keeps_outside() {
        let paint = LipPaint::new(frame(), 1.0);
        let skin = [214, 176, 158];
        let lip = paint.shade_srgb8(skin, Vec2::new(0.5, 0.72));
        assert!(lip[0] > skin[0] - 40, "红通道不该被压没：{lip:?}");
        assert!(lip[1] < skin[1], "绿通道应下降（变红）：{lip:?}");
        assert!(lip[2] < skin[2], "蓝通道应下降（变红）：{lip:?}");
        // 唇外一个像素都不许动。
        assert_eq!(paint.shade_srgb8(skin, Vec2::new(0.50, 0.50)), skin);
    }

    /// 明明同亮度：唇色只换色相，不该把整块唇变得又黑又红。
    #[test]
    fn shading_preserves_brightness_scale() {
        let paint = LipPaint::new(frame(), 0.5);
        let base = Vec3::new(0.30, 0.22, 0.19);
        let out = paint.shade_linear(base, Vec2::new(0.5, 0.72));
        let lb = 0.2126 * base.x + 0.7152 * base.y + 0.0722 * base.z;
        let lo = 0.2126 * out.x + 0.7152 * out.y + 0.0722 * out.z;
        // 半强度混色：亮度变化应当在一档以内，而不是翻倍或灭掉。
        assert!(lo > lb * 0.5 && lo < lb * 1.5, "亮度 {lb} → {lo}");
        assert!(out.x / out.y > base.x / base.y, "应当更红：{out:?}");
    }

    #[test]
    fn invalid_frame_is_identity() {
        let broken = LipFrame {
            upper: 0.0,
            ..LipFrame::base()
        };
        let paint = LipPaint::new(broken, 1.0);
        assert!(paint.is_identity());
        assert_eq!(
            paint.shade_srgb8([200, 160, 140], Vec2::new(0.5, 0.72)),
            [200, 160, 140]
        );
    }

    /// 默认预设必须与老滑杆 0.5 档**逐通道同色**：否则一进面板就变色，
    /// 历史截图/历史资产的对比全成了假差异。
    #[test]
    fn default_swatch_matches_legacy_half_slider() {
        let legacy = LipPaint::tint_rgb(0.5);
        let encoded = [
            linear_to_srgb(legacy.x),
            linear_to_srgb(legacy.y),
            linear_to_srgb(legacy.z),
        ];
        assert_eq!(
            LIP_SWATCHES[0].srgb, encoded,
            "第一档预设必须是 tint_rgb(0.5) 的编码结果"
        );
        // 面板色绕着线性转一圈，误差只允许是 8 位量化级别。
        let back = LipPaint::tint_of_srgb(LIP_SWATCHES[0].srgb);
        assert!((back - legacy).length() < 0.02, "往返偏差过大：{back:?}");
    }

    /// 色板顺序即面板顺序，id 稳定且不重复，且八档各不相同。
    #[test]
    fn swatch_table_is_well_formed() {
        assert_eq!(LIP_SWATCHES.len(), 8);
        for (i, a) in LIP_SWATCHES.iter().enumerate() {
            assert_eq!(find_lip_swatch(a.id), Some(i), "{} 的 id 找不到自己", a.id);
            assert_eq!(nearest_lip_swatch(a.srgb), Some(i), "{} 的色重复了", a.id);
            for b in &LIP_SWATCHES[i + 1..] {
                assert_ne!(a.srgb, b.srgb, "{} 与 {} 同色", a.id, b.id);
            }
            assert!(!a.label.is_empty());
        }
        assert_eq!(find_lip_swatch("no_such"), None);
        assert_eq!(nearest_lip_swatch([1, 2, 3]), None);
    }

    /// HSV ↔ sRGB 必须往返得回来（调色盘拖完再读面板不能漂）。
    #[test]
    fn hsv_round_trips_every_swatch() {
        for swatch in LIP_SWATCHES {
            let (h, s, v) = srgb_to_hsv(swatch.srgb);
            assert!((0.0..=360.0).contains(&h));
            assert!((0.0..=1.0).contains(&s));
            assert!((0.0..=1.0).contains(&v));
            assert_eq!(hsv_to_srgb(h, s, v), swatch.srgb, "{} 往返漂了", swatch.id);
        }
        // 灰阶没有色相，但仍要还原成原灰。
        assert_eq!(hsv_to_srgb(0.0, 0.0, 0.5), [128, 128, 128]);
        // 越界输入不许炸（滑杆可能被拖到边界外）。
        let _ = hsv_to_srgb(-30.0, 1.5, -0.2);
    }

    /// 任意 sRGB 唇色只落在唇上，且默认强度（0.5）也要看得见。
    #[test]
    fn custom_swatch_paints_lips_only() {
        let paint = LipPaint::from_srgb(frame(), [211, 32, 46], 0.5);
        let skin = [214, 176, 158];
        let lip = paint.shade_srgb8(skin, Vec2::new(0.5, 0.72));
        assert_ne!(lip, skin, "选了正红，唇心必须有变化");
        assert!(lip[1] < skin[1], "绿通道应下降（变红）：{lip:?}");
        assert_eq!(
            paint.shade_srgb8(skin, Vec2::new(0.50, 0.50)),
            skin,
            "唇外一个像素都不许动"
        );
    }
}
