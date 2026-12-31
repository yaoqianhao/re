//! 眼球贴图空间的合成着色：虹膜换色 / 虹膜花纹 / 瞳孔形状。
//!
//! # 为什么着色发生在贴图 UV 空间，而不是材质 `baseColorFactor`
//!
//! 默认基座的眼球是**一张灰阶贴图**（`YangEyes05`）：瞳孔近黑、虹膜深灰
//! （sRGB ≈ 17–30）、眼白近白（≈ 252）。三槽（眼白 / 虹膜 / 瞳孔）共用这张图，
//! 各占一块 UV 区域（实测虹膜圆心 u=0.25 / 0.75、v≈0.746、半径≈0.196）。
//!
//! 上一版把虹膜色写成 `baseColorFactor` 乘法，结果"虹膜怎么都不变色"：
//! 基色线性亮度只有 ≈0.007，乘任何颜色仍是近黑，肉眼与没改一样。眼白与瞳孔
//! 因为用的是混色（replace / lerp）才有反应 —— 这就是"眼白瞳孔跟着变、虹膜不动"
//! 的真因，不是开关没接上。
//!
//! 正确做法是**亮度归一化换色**：把贴图亮度当成纹理因子（`gain = lum / ref`），
//! 目标色乘上去 —— 灰阶贴图恰好就是为这种染色准备的，纹理（环纹、亮环）全部保留，
//! 色相完全由用户决定。
//!
//! # 花纹与瞳孔形状为什么也在这里
//!
//! 虹膜花纹与瞳孔形状本质是"眼内极坐标的函数"：以虹膜圆心为极点、半径归一化后，
//! `(r, θ)` 上画环纹/纤维/星芒，`r < pupil_ratio` 的区域内按形状函数判定瞳孔。
//! 视口（CPU 逐像素）与导出（回写贴图）调用**同一个** [`EyePaint::shade_iris`]，
//! 于是"预览所见 = 导出的贴图"，不存在两套实现互相漂移。
//!
//! 瞳孔槽的贴片几何是圆的，形状超出圆盘的部分由虹膜槽在同一极坐标下画出来；
//! 两槽算的是同一个函数，接缝处颜色天然一致。

use glam::{Vec2, Vec3};

/// 虹膜花纹样例。
///
/// 全部是 `(r, θ)` 的解析式，没有贴图依赖 —— 换资产、换分辨率都不会跑偏，
/// 也不给导出增加任何外部资源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrisWeave {
    /// 无花纹：只有贴图自带的环纹。
    Solid,
    /// 放射纤维：自瞳孔向外的细密条纹（真实虹膜最常见的一种）。
    Radial,
    /// 同心环：由内向外等距的分段环。
    Ring,
    /// 星芒：长短交替的放射光芒，中心区更亮。
    Starburst,
    /// 斑点：细碎颗粒，做异色瞳/花纹眼。
    Fleck,
    /// 漩涡：绕瞳孔旋转的螺旋线。
    Spiral,
}

impl IrisWeave {
    pub const ALL: [Self; 6] = [
        Self::Solid,
        Self::Radial,
        Self::Ring,
        Self::Starburst,
        Self::Fleck,
        Self::Spiral,
    ];

    /// 契约字符串（`appearance.json` 与 GLB `extras` 共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Radial => "radial",
            Self::Ring => "ring",
            Self::Starburst => "starburst",
            Self::Fleck => "fleck",
            Self::Spiral => "spiral",
        }
    }

    /// 面板上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Solid => "无花纹",
            Self::Radial => "放射纤维",
            Self::Ring => "同心环",
            Self::Starburst => "星芒",
            Self::Fleck => "斑点",
            Self::Spiral => "漩涡",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let key = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|w| w.as_str() == key)
    }

    /// `(r, θ)` → **压暗量** 0–1（0 = 保持原色，1 = 压到最暗）。
    ///
    /// 用"压暗量"而不是"明暗因子"是为了让 [`Self::Solid`] 天然为 0：
    /// 无花纹时必须逐像素恒等，浮点上也必须是 0，否则"关掉花纹"仍会让虹膜暗一档。
    /// 花纹只做减法（乘法压暗），不做加法 —— 提亮会撞上过曝白斑。
    ///
    /// `r` 是归一化半径（瞳孔边缘 ≈0.16、虹膜外缘 1.0），`θ` 弧度。
    /// 只在 `r ≤ 1` 内有意义 —— 圆外的像素不属于虹膜。
    pub fn mask(self, r: f32, theta: f32) -> f32 {
        match self {
            Self::Solid => 0.0,
            Self::Radial => {
                // 48 条纤维，半径方向带一点扭转（真实虹膜纤维不是笔直的）。
                let twist = r * 2.2;
                let s = (theta * 48.0 + twist).sin().max(0.0);
                // 只在瞳孔外缘到外缘之间渐显：瞳孔边上不该有纤维。
                fade(r, 0.16, 0.30) * (0.40 + 0.60 * s)
            }
            Self::Ring => {
                let s = (r * std::f32::consts::TAU * 5.0).sin().max(0.0);
                fade(r, 0.16, 0.26) * (0.45 + 0.55 * s)
            }
            Self::Starburst => {
                // 长短交替：cos(θ*12) 取幂后尖峰很窄，形成光芒。
                let c = (theta * 12.0).cos().max(0.0);
                let spike = c.powi(6);
                let soft = 0.5 + 0.5 * (theta * 36.0).cos();
                fade(r, 0.16, 0.34) * (0.55 * spike + 0.20 * soft)
            }
            Self::Fleck => {
                // 网格哈希颗粒：两套频率叠加，避免规则点阵感。
                let x = (theta * 9.0).sin() * 437.0 + r * 71.0;
                let y = (theta * 13.0).cos() * 311.0 + r * 137.0;
                let h = ((x * 12.9898 + y * 78.233).sin() * 43758.5453).fract();
                fade(r, 0.16, 0.24) * h.abs() * 0.9
            }
            Self::Spiral => {
                let s = (theta * 2.0 + r * 14.0).sin().max(0.0);
                fade(r, 0.16, 0.28) * (0.40 + 0.60 * s)
            }
        }
        .clamp(0.0, 1.0)
    }
}

/// 瞳孔形状。
///
/// 形状的判定全部在"虹膜半径归一化"的平面坐标里做：`p` 是相对虹膜圆心的位移
/// 除以虹膜半径，`pr` 是瞳孔半径（归一化）。超出瞳孔贴片圆盘的部分由虹膜槽
/// 画出来，所以这里不需要关心几何边界。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PupilForm {
    /// 圆形（资产原状）。
    Round,
    /// 竖缝（猫/爬行动物）。
    Slit,
    /// 横缝（羊/章鱼）。
    Horizontal,
    /// 星形（五角）。
    Star,
    /// 菱形。
    Diamond,
    /// 空心环（瞳孔只剩一圈）。
    Ring,
}

impl PupilForm {
    pub const ALL: [Self; 6] = [
        Self::Round,
        Self::Slit,
        Self::Horizontal,
        Self::Star,
        Self::Diamond,
        Self::Ring,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Round => "round",
            Self::Slit => "slit",
            Self::Horizontal => "horizontal",
            Self::Star => "star",
            Self::Diamond => "diamond",
            Self::Ring => "ring",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Round => "圆形",
            Self::Slit => "竖缝",
            Self::Horizontal => "横缝",
            Self::Star => "星形",
            Self::Diamond => "菱形",
            Self::Ring => "空心环",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let key = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|f| f.as_str() == key)
    }

    /// 平面位移 `p`（单位 = 虹膜半径）是否落在瞳孔内。返回 0–1 的覆盖度
    /// （边缘 0.03 个虹膜半径内线性过渡，供超采样外的抗锯齿用）。
    pub fn coverage(self, p: Vec2, pr: f32) -> f32 {
        let pr = pr.max(0.02);
        let (x, y) = (p.x.abs(), p.y.abs());
        match self {
            Self::Round => smooth_edge(p.length(), pr),
            // 竖椭圆：宽 0.30×pr、长 1.7×pr，两端收圆。
            Self::Slit => smooth_edge((x / 0.30).hypot(y / 1.7), pr),
            Self::Horizontal => smooth_edge((x / 1.7).hypot(y / 0.30), pr),
            Self::Star => {
                // 五角星：半径随角度在 0.72–1.0 之间起伏（尖角朝上）。
                let theta = p.y.atan2(p.x) - std::f32::consts::FRAC_PI_2;
                let wobble = 0.72 + 0.28 * (theta * 5.0).cos().max(0.0);
                smooth_edge(p.length(), pr * wobble)
            }
            Self::Diamond => smooth_edge((x + y) / 1.25, pr),
            Self::Ring => {
                // 环：内径 0.62×pr。内圈留白 = 不透瞳孔。
                let outer = smooth_edge(p.length(), pr);
                let inner = smooth_edge(p.length(), pr * 0.62);
                (outer - inner).max(0.0)
            }
        }
    }
}

/// `edge` 附近的线性过渡（宽度 3%）。
fn smooth_edge(value: f32, edge: f32) -> f32 {
    let w = (edge * 0.06).max(0.004);
    ((edge - value) / w).clamp(0.0, 1.0)
}

/// 从 `lo` 到 `hi` 的渐显，超出后保持 1。
fn fade(r: f32, lo: f32, hi: f32) -> f32 {
    ((r - lo) / (hi - lo).max(1e-4)).clamp(0.0, 1.0)
}

/// 一只（或一对）眼球在**贴图 UV 空间**的几何。
///
/// 全部由载入期从 GLB 顶点 UV 反算，不硬编码坐标：换资产、改分辨率、
/// 改 UV 排布都不会让花纹画到眼白上。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeFrame {
    /// 虹膜圆心（贴图 0–1 UV）。左右眼共槽时会各有一个 —— 一个槽覆盖两只眼。
    pub centers: [[f32; 2]; 4],
    /// 圆心个数（1 或 2，最多 4）。
    pub count: u8,
    /// 虹膜半径（UV，0–1 空间）。
    pub radius: f32,
    /// 瞳孔半径 / 虹膜半径（默认基座 ≈0.16）。
    pub pupil_ratio: f32,
    /// 虹膜基色的典型线性亮度：换色时用作归一化基准。
    pub ref_lum: f32,
    /// 虹膜不是独立贴片，而是**整颗眼球**（一张贴图里同时画了眼白/虹膜/瞳孔）。
    ///
    /// 这种资产的 UV 覆盖整张眼球贴图，`r > 1` 的像素是眼白而不是「圆外余量」；
    /// 着色时必须严格停在 `r = 1`，否则眼白会被染出一圈虹膜色。
    pub whole_eye: bool,
    /// 三槽分体（男基座）径向映射：瞳孔槽贴图半径上限（归一化到虹膜半径）。
    /// 0 表示 UV 连续（整眼贴图 / 常规分槽），不做映射。
    pub pupil_uv_limit: f32,
    /// 虹膜槽贴图内径（归一化到虹膜半径）；与 `pupil_uv_limit` 不等时两槽 UV 不连续。
    pub iris_uv_min: f32,
}

impl Default for EyeFrame {
    fn default() -> Self {
        Self {
            centers: [[0.0, 0.0]; 4],
            count: 0,
            radius: 0.2,
            pupil_ratio: 0.16,
            ref_lum: 0.008,
            whole_eye: false,
            pupil_uv_limit: 0.0,
            iris_uv_min: 0.0,
        }
    }
}

impl EyeFrame {
    pub fn is_valid(&self) -> bool {
        self.count > 0 && self.radius > 1e-3
    }

    /// UV → 相对虹膜圆心的位移（单位：虹膜半径）。
    ///
    /// 贴图是 `REPEAT`（三槽 UV 超过 1.0，例如 u=5.748），所以差值必须先折回
    /// 最近的整数周期：`rem_euclid` 后取到 `[-0.5, 0.5]` 的那一支，
    /// 否则一只眼会被算到另一只眼的圆心上。
    pub fn local(&self, uv: Vec2) -> Option<Vec2> {
        if !self.is_valid() {
            return None;
        }
        let mut best: Option<Vec2> = None;
        let mut best_r = f32::INFINITY;
        for i in 0..self.count as usize {
            let c = Vec2::new(self.centers[i][0], self.centers[i][1]);
            let dx = wrap_delta(uv.x - c.x);
            let dy = wrap_delta(uv.y - c.y);
            let p = Vec2::new(dx, dy) / self.radius;
            let r = p.length();
            if r < best_r {
                best_r = r;
                best = Some(p);
            }
        }
        best
    }

    /// 把 UV 归一化位移换算到「3D 虹膜平面」半径。
    ///
    /// 三槽分体的资产（男基座）里，瞳孔槽网格只采贴图内圈（UV 半径 ≤
    /// `pupil_uv_limit`），却铺在 3D 虹膜内径 `iris_uv_min` 的整块圆盘上；虹膜槽从
    /// `iris_uv_min` 起采样。若直接按贴图半径画形状，瞳孔槽会把形状放大
    /// `iris_uv_min / pupil_uv_limit` 倍并截断在槽边界上（竖缝/横缝/星形全变形），
    /// 与整眼贴图（女基座）对不上。这里把瞳孔槽区域线性扩张到 `iris_uv_min`，隐藏环
    /// 保持在内径，虹膜槽区域恒等 —— 两槽在接缝处连续，所见形状与整眼贴图一致。
    pub fn iris_plane(&self, p: Vec2) -> Vec2 {
        if self.pupil_uv_limit <= 1e-4 || self.iris_uv_min <= self.pupil_uv_limit {
            return p;
        }
        let t = p.length();
        if t <= 1e-6 {
            return p;
        }
        let d = if t <= self.pupil_uv_limit {
            t * (self.iris_uv_min / self.pupil_uv_limit)
        } else if t < self.iris_uv_min {
            self.iris_uv_min
        } else {
            t
        };
        p * (d / t)
    }
}

/// 折回最近的周期：结果落在 `[-0.5, 0.5)`。
fn wrap_delta(d: f32) -> f32 {
    let mut v = d - d.round();
    if v >= 0.5 {
        v -= 1.0;
    } else if v < -0.5 {
        v += 1.0;
    }
    v
}

/// 一次眼球着色请求（全部是**线性**颜色：面板上是 sRGB 8 位，进这里前已转过）。
///
/// 三层颜色彼此独立 —— 这是本轮的核心诉求：虹膜可以单独换色，眼白与瞳孔
/// 不必跟着走。`pupil_follow` 只是"瞳孔要不要顺手跟虹膜"的便捷档，默认关。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyePaint {
    /// 虹膜色（目标色，不是乘子）。
    pub iris: Vec3,
    /// 瞳孔色。
    pub pupil: Vec3,
    /// 眼白色。
    pub sclera: Vec3,
    /// 眼白混入强度 0–1；0 = 保持资产原色。
    pub sclera_mix: f32,
    /// 瞳孔是否跟随虹膜色（= 虹膜 × [`Self::PUPIL_DARKEN`]）。
    pub pupil_follow: bool,
    /// 虹膜花纹。
    pub weave: IrisWeave,
    /// 花纹强度 0–1。
    pub weave_strength: f32,
    /// 瞳孔形状。
    pub form: PupilForm,
    /// 瞳孔大小倍率（0.5–1.8）。
    pub pupil_scale: f32,
    /// 虹膜高光点强度（0 = 不画；细节层 `iris.highlight` 映射）。
    pub highlight: f32,
}

impl Default for EyePaint {
    fn default() -> Self {
        Self {
            iris: Vec3::new(0.10, 0.16, 0.24),
            pupil: Vec3::new(0.02, 0.02, 0.02),
            sclera: Vec3::ONE,
            sclera_mix: 0.0,
            pupil_follow: true,
            weave: IrisWeave::Solid,
            weave_strength: 0.55,
            form: PupilForm::Round,
            pupil_scale: 1.0,
            highlight: 0.0,
        }
    }
}

impl EyePaint {
    /// 瞳孔跟随虹膜时的压暗系数。
    ///
    /// 不取 0：全黑看不出任何颜色，用户会以为联动没生效。
    pub const PUPIL_DARKEN: f32 = 0.42;

    /// 换色时允许的亮度放大上限。
    ///
    /// 虹膜基色主体亮度 ≈0.007，贴图里那道亮环 ≈0.75（差 100 倍）。
    /// 不设上限的话亮环会被乘到过曝，看着像虹膜上有个洞；压到 2.0 之后
    /// 亮环表现为"比虹膜亮一档的高光"，仍看得见层次。
    const MAX_GAIN: f32 = 2.0;

    /// 换色时允许的亮度压缩下限。
    ///
    /// 贴图里旧瞳孔几乎是纯黑（不同槽位/左右眼会在 0–6/255 之间浮动）。如果让
    /// `gain` 随亮度一路降到 0，新画瞳孔形状之外会残留一块旧瞳孔的黑斑：男基座
    /// 左眼旧瞳孔是纯黑、右眼略灰，换亮色虹膜后左右就会一边黑一块、一边没有，
    /// 看起来瞳孔形状左右不对称。把最暗档压到 0.20 之后，旧瞳孔残留统一呈暗虹膜
    /// 色，新形状（竖缝/星形/空心环等）才是唯一可见的瞳孔轮廓。
    const MIN_GAIN: f32 = 0.20;

    /// 实际生效的瞳孔色。
    pub fn pupil_color(&self) -> Vec3 {
        if self.pupil_follow {
            self.iris * Self::PUPIL_DARKEN
        } else {
            self.pupil
        }
    }

    /// 实际生效的瞳孔半径（归一化到虹膜半径）。
    pub fn pupil_ratio(&self, frame: &EyeFrame) -> f32 {
        (frame.pupil_ratio * self.pupil_scale.clamp(0.2, 2.5)).clamp(0.02, 0.95)
    }

    /// 眼白着色：眼白贴图近白，混入目标色即可（乘法在这里等于没效果）。
    pub fn shade_sclera(&self, base: Vec3) -> Vec3 {
        base.lerp(self.sclera, self.sclera_mix.clamp(0.0, 1.0))
    }

    /// 虹膜 / 瞳孔着色。
    ///
    /// 虹膜槽与瞳孔槽都走这一个函数：两槽共用同一个虹膜圆心与半径，
    /// 算出来的颜色在接缝处一致，瞳孔贴片的圆形边界因此完全看不出来 ——
    /// 形状（竖缝、星形……）可以随时换。
    pub fn shade_iris(&self, frame: &EyeFrame, uv: Vec2, base: Vec3) -> Vec3 {
        let Some(p) = frame.local(uv) else {
            return base;
        };
        let p = frame.iris_plane(p);
        let r = p.length();
        if frame.whole_eye && r > 1.0 {
            // 整颗眼球：虹膜圆外就是眼白，原样保留（不能染出虹膜色环）。
            return base;
        }
        if r > 1.35 {
            // 圆外（槽上不该有像素落在这里的小余量）：保持原色，绝不污染眼白。
            return base;
        }
        let pr = self.pupil_ratio(frame);
        let pupil_mask = self.form.coverage(p, pr);
        if pupil_mask >= 1.0 {
            // 瞳孔内：贴图近黑，只能整块给色；乘一点贴图亮度保住高光点。
            let detail = luma(base).sqrt().clamp(0.0, 1.0);
            return mix(base, self.pupil_color() * (0.85 + 0.35 * detail), 0.94);
        }

        // 虹膜本体：亮度归一化换色（灰阶贴图 → 目标色，纹理全保留）。
        let tinted = self.recolor_iris(frame, base);

        // 花纹：只在虹膜环内生效，按压暗量乘下去（`Solid` 的压暗量恒为 0 → 逐像素恒等）。
        let weave = self.weave.mask(r, p.y.atan2(p.x));
        let strength = self.weave_strength.clamp(0.0, 1.0);
        let mut iris = tinted * (1.0 - strength * weave);

        // 高光点：左上方一枚软白点（瞳孔之外），强度由细节层 `iris.highlight` 给。
        let highlight = self.highlight.clamp(0.0, 1.0);
        if highlight > 1e-4 {
            let spot_center = Vec2::new(-0.38, -0.36);
            let d = (p - spot_center).length() / 0.24;
            let spot = (1.0 - d).clamp(0.0, 1.0).powf(1.4) * highlight;
            iris = iris.lerp(Vec3::splat(0.94), spot);
        }

        // 瞳孔边缘：形状掩码没吃满的像素按覆盖度混到瞳孔色，边缘不会出现硬阶梯。
        if pupil_mask > 0.0 {
            return mix(iris, self.pupil_color(), pupil_mask);
        }
        iris
    }

    /// 换色核心：把贴图亮度当成纹理因子，目标色乘上去。
    ///
    /// `gain = lum / ref_lum`，`ref_lum` 是载入期从贴图环带算出的中位亮度 ——
    /// 所以"用户选的色"就是虹膜主体的颜色，±环纹明暗都在。
    fn recolor_iris(&self, frame: &EyeFrame, base: Vec3) -> Vec3 {
        let lum = luma(base);
        let gain = (lum / frame.ref_lum.max(1e-5)).clamp(Self::MIN_GAIN, Self::MAX_GAIN);
        // 0.85 次幂：压一下中间调的对比，避免纹理过脏。
        self.iris * gain.powf(0.85)
    }
}

/// 线性亮度（Rec.709 权重）。
pub fn luma(c: Vec3) -> f32 {
    0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z
}

fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a.lerp(b, t.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> EyeFrame {
        EyeFrame {
            centers: [[0.25, 0.746], [0.748, 0.745], [0.0; 2], [0.0; 2]],
            count: 2,
            radius: 0.196,
            pupil_ratio: 0.162,
            ref_lum: 0.0069,
            whole_eye: false,
            pupil_uv_limit: 0.0,
            iris_uv_min: 0.0,
        }
    }

    fn base_iris() -> Vec3 {
        // sRGB 20 → 线性 ≈0.0069（虹膜主体实测亮度）。
        Vec3::splat(0.0069)
    }

    #[test]
    fn recolors_iris_gray_facet_to_chosen_color() {
        let paint = EyePaint {
            iris: Vec3::new(0.02, 0.05, 0.30),
            weave: IrisWeave::Solid,
            ..EyePaint::default()
        };
        // r = 0.5 的虹膜环上（圆心是瞳孔，取环上点才测得到虹膜色）。
        let uv = Vec2::new(5.748 + 0.5 * 0.196, 0.745); // 贴图里 u 超过 1，走 repeat
        let out = paint.shade_iris(&frame(), uv, base_iris());
        // 主体亮度归一化到 1.0，输出应当就是目标色（±纹理细节）。
        assert!((out.x - 0.02).abs() < 0.004, "{out:?}");
        assert!(out.z > 0.2, "蓝色要真的出来：{out:?}");
    }

    #[test]
    fn iris_color_actually_changes_with_choice() {
        let red = EyePaint {
            iris: Vec3::new(0.5, 0.02, 0.02),
            ..EyePaint::default()
        };
        let blue = EyePaint {
            iris: Vec3::new(0.02, 0.02, 0.5),
            ..EyePaint::default()
        };
        let uv = Vec2::new(0.748 + 0.5 * 0.196, 0.745);
        let (a, b) = (
            red.shade_iris(&frame(), uv, base_iris()),
            blue.shade_iris(&frame(), uv, base_iris()),
        );
        assert!(
            a.x > b.x * 5.0 && b.z > a.z * 5.0,
            "换色必须肉眼可辨：{a:?} {b:?}"
        );
    }

    #[test]
    fn pupil_shapes_differ_at_same_point() {
        let x_side = Vec2::new(0.10, 0.0); // 瞳孔右侧
        let y_up = Vec2::new(0.0, 0.10); // 瞳孔上方
                                         // 圆形两者都覆盖；竖缝只在纵向展开。
        assert_eq!(PupilForm::Round.coverage(x_side, 0.16), 1.0);
        assert_eq!(
            PupilForm::Slit.coverage(x_side, 0.16),
            0.0,
            "竖缝在 x 方向应当更窄"
        );
        assert!(PupilForm::Slit.coverage(y_up, 0.16) > 0.5);
        assert!(PupilForm::Star.coverage(y_up, 0.16) > 0.5, "星形尖端朝上");
        // 圆外一律不覆盖。
        assert_eq!(PupilForm::Round.coverage(Vec2::new(0.30, 0.0), 0.16), 0.0);
    }

    #[test]
    fn dark_old_pupil_does_not_leave_black_patch_outside_new_shape() {
        let paint = EyePaint {
            iris: Vec3::new(0.8, 0.55, 0.02),
            form: PupilForm::Slit,
            ..EyePaint::default()
        };
        // 虹膜内、竖缝之外：旧瞳孔位置（p.x = 0.10 虹膜半径）。
        let uv = Vec2::new(0.748 + 0.10 * 0.196, 0.745);
        let pure_black = paint.shade_iris(&frame(), uv, Vec3::ZERO);
        let near_black = paint.shade_iris(&frame(), uv, Vec3::splat(0.0010));
        assert!(
            pure_black.x > 0.1,
            "纯黑旧瞳孔不应把新瞳孔形状之外压成黑块：{pure_black:?}"
        );
        assert!(
            (pure_black - near_black).length() < 1e-5,
            "旧瞳孔底色 0 与近黑不应造成左右差异：{pure_black:?} vs {near_black:?}"
        );
    }

    #[test]
    fn split_slot_uv_maps_pupil_slot_to_iris_plane() {
        // 三槽分体（男基座）：瞳孔槽盖贴图半径 0..0.17，虹膜槽从 0.42 起；
        // 瞳孔槽在 3D 上铺满 0..0.42 的圆盘，着色必须按 3D 半径判定形状。
        let f = EyeFrame {
            centers: [[0.5, 0.5], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]],
            count: 1,
            radius: 0.2,
            pupil_ratio: 0.16,
            ref_lum: 0.0069,
            whole_eye: false,
            pupil_uv_limit: 0.17,
            iris_uv_min: 0.42,
        };
        let mapped = f.iris_plane(Vec2::new(0.085, 0.0));
        assert!((mapped.length() - 0.21).abs() < 1e-5, "{mapped:?}");
        assert!((f.iris_plane(Vec2::new(0.5, 0.0)).length() - 0.5).abs() < 1e-6);
        // 竖缝：贴图半径 0.06 → 虹膜平面 0.148；纵向落在缝内（黑），横向落在缝外（虹膜色）。
        let paint = EyePaint {
            iris: Vec3::new(0.02, 0.05, 0.30),
            pupil_follow: false,
            form: PupilForm::Slit,
            ..EyePaint::default()
        };
        let up = paint.shade_iris(&f, Vec2::new(0.5, 0.5 + 0.06 * 0.2), base_iris());
        assert!(up.max_element() < 0.03, "竖缝内应为瞳孔色：{up:?}");
        let side = paint.shade_iris(&f, Vec2::new(0.5 + 0.06 * 0.2, 0.5), base_iris());
        assert!(side.z > 0.1, "竖缝外应为虹膜色：{side:?}");
    }

    #[test]
    fn pupil_follow_only_when_enabled() {
        let mut paint = EyePaint {
            iris: Vec3::new(0.1, 0.2, 0.4),
            pupil: Vec3::new(0.9, 0.1, 0.1),
            pupil_follow: true,
            ..EyePaint::default()
        };
        assert!((paint.pupil_color() - paint.iris * 0.42).length() < 1e-5);
        paint.pupil_follow = false;
        assert!((paint.pupil_color() - Vec3::new(0.9, 0.1, 0.1)).length() < 1e-5);
    }

    #[test]
    fn sclera_mix_zero_keeps_original() {
        let paint = EyePaint {
            sclera: Vec3::new(1.0, 0.0, 0.0),
            sclera_mix: 0.0,
            ..EyePaint::default()
        };
        assert!((paint.shade_sclera(Vec3::splat(0.9)) - Vec3::splat(0.9)).length() < 1e-6);
    }

    #[test]
    fn left_eye_resolves_to_its_own_center() {
        let f = frame();
        let left = f.local(Vec2::new(5.2503, 0.7458)).unwrap();
        let right = f.local(Vec2::new(5.7482, 0.7448)).unwrap();
        assert!(left.length() < 0.05, "左眼中心应落到左圆心：{left:?}");
        assert!(right.length() < 0.05, "右眼中心应落到右圆心：{right:?}");
    }

    #[test]
    fn outside_iris_keeps_base_color() {
        let paint = EyePaint::default();
        let base = Vec3::new(0.9, 0.9, 0.9);
        // 眼白区域（v≈0.25）不该被虹膜着色碰到。
        let out = paint.shade_iris(&frame(), Vec2::new(0.75, 0.25), base);
        assert!((out - base).length() < 1e-6);
    }

    #[test]
    fn weave_mask_stays_in_unit_range() {
        for w in IrisWeave::ALL {
            for i in 0..64 {
                let r = i as f32 / 64.0;
                for j in 0..32 {
                    let t = j as f32 / 32.0 * std::f32::consts::TAU;
                    let m = w.mask(r, t);
                    assert!((0.0..=1.0).contains(&m), "{w:?} r={r} t={t} → {m}");
                }
            }
        }
    }

    #[test]
    fn weave_changes_pixels_only_when_enabled() {
        let strong = EyePaint {
            weave: IrisWeave::Radial,
            weave_strength: 1.0,
            ..EyePaint::default()
        };
        let plain = EyePaint {
            weave: IrisWeave::Solid,
            ..EyePaint::default()
        };
        let uv = Vec2::new(0.748 + 0.12, 0.745);
        let a = strong.shade_iris(&frame(), uv, base_iris());
        let b = plain.shade_iris(&frame(), uv, base_iris());
        assert!((a - b).length() > 1e-4, "花纹必须改变像素：{a:?} {b:?}");
    }

    #[test]
    fn pupil_scale_enlarges_pupil() {
        let small = EyePaint {
            form: PupilForm::Round,
            pupil_scale: 0.6,
            ..EyePaint::default()
        };
        let big = EyePaint {
            form: PupilForm::Round,
            pupil_scale: 1.6,
            ..EyePaint::default()
        };
        let p = Vec2::new(0.14, 0.0);
        assert_eq!(small.form.coverage(p, small.pupil_ratio(&frame())), 0.0);
        assert!(big.form.coverage(p, big.pupil_ratio(&frame())) >= 1.0);
    }
}
