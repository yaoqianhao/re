//! 指甲（P6）：5 根材质轴 + 程序化花纹。
//!
//! # 为什么指甲不挂在骨头上
//!
//! 前几轮（P2 眉、P5 耳）都是「骨驱动轴」，改的是顶点。指甲不是：它的形状由手部网格
//! 决定，能调的只有**表面**——底色、花纹、花纹颜色、花纹尺度、光泽。所以这五项全部
//! 是 [`crate::ParamKind::Material`]，只输出材质标量，不产生任何骨偏移或形态键。
//!
//! 与 `lip_color` 同理：它们写进 `extras.neohuman.material.resolved.nail`，由宿主按手部
//! UV 的指甲掩码混算（契约见 `docs/host-material-contract.md`）。本模块负责「参数 → 可复算
//! 的解析值」，**不臆造掩码**——掩码是美术资产的事实。
//!
//! 但只有 `resolved` 值 + 一张旁挂 png 是不够的：png 不会被任何引擎自动用上，
//! 打开 GLB 看到的仍是裸甲。所以导出侧还有一条腿——[`nh_io::paint_nail_textures`]
//! 把 [`pattern_tile`] 画进 **GLB 指甲材质自己的 baseColor 贴图**（派生 `*_nail` 图，
//! 规则见 `docs/host-material-contract.md` §10）。于是标准 glTF 宿主不写一行代码
//! 就能看见花纹，只有要做「换花纹不重导」的宿主才需要按掩码自己混算。
//!
//! # 花纹是生成出来的，不是贴图资产
//!
//! [`pattern_tile`] 是纯函数：给定花纹种类、两色、尺度、光泽，吐一张 RGBA 方形图。
//! 这样做的理由和 P3 的解剖块一致——不往仓库里塞二进制贴图，也让「花纹」可单测：
//! 条纹的周期、方格的数量、高光的亮度全都能断言，而不是"看起来像法式"。
//!
//! 花纹轴 `nail_pattern` 是**枚举轴**：0..1 的值按等宽区间落到六种花纹上，界面显示成
//! ●/○ 选项块，命令行仍可写任意浮点（取最近的档，见 [`NailPattern::from_value`]）。

use crate::appearance::srgb_to_linear;
use crate::ParamKind;
use glam::{Vec2, Vec3};

/// 指甲页的参数白名单（顺序即界面顺序）。
///
/// 五项缺一不可：少一项，指甲页就会空一格；多一项而这里没登记，`param_audit` 会把
/// 它报成「参数未登记到任何需求条目」。
pub const NAIL_PARAMS: [&str; 5] = [
    "nail_base",
    "nail_pattern",
    "nail_pattern_color",
    "nail_pattern_scale",
    "nail_gloss",
];

/// 花纹种类（六档，按 `nail_pattern` 的 0..1 等宽切分）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NailPattern {
    /// 纯色：只有底色，不画花纹。
    Solid,
    /// 法式：甲尖（图上沿）一道实心白边。
    French,
    /// 月牙：甲根（图下沿）一道月牙。
    Moon,
    /// 斜纹：45° 等宽条纹。
    Stripe,
    /// 格纹：棋盘方格。
    Checker,
    /// 渐变：底色到花纹色自上而下过渡。
    Gradient,
}

impl NailPattern {
    /// 全部花纹，顺序即 `nail_pattern` 值从 0 到 1 的顺序。
    pub const ALL: [NailPattern; 6] = [
        NailPattern::Solid,
        NailPattern::French,
        NailPattern::Moon,
        NailPattern::Stripe,
        NailPattern::Checker,
        NailPattern::Gradient,
    ];

    /// 稳定的英文 id（进契约 JSON，不许改）。
    pub fn id(self) -> &'static str {
        match self {
            NailPattern::Solid => "solid",
            NailPattern::French => "french",
            NailPattern::Moon => "moon",
            NailPattern::Stripe => "stripe",
            NailPattern::Checker => "checker",
            NailPattern::Gradient => "gradient",
        }
    }

    /// 界面上显示的档名。
    pub fn label(self) -> &'static str {
        match self {
            NailPattern::Solid => "纯色",
            NailPattern::French => "法式",
            NailPattern::Moon => "月牙",
            NailPattern::Stripe => "斜纹",
            NailPattern::Checker => "格纹",
            NailPattern::Gradient => "渐变",
        }
    }

    /// `nail_pattern` 的 0..1 值 → 花纹档（等宽切分，越界先 clamp）。
    ///
    /// 归属用**向下取整**：六档把 0..1 切成 6 个等宽区间，`[0, 1/6)` 就是第一档。
    /// 不能用 `round()`——档中心是 `(i + 0.5) / n`，对它四舍五入会整体后移一档
    /// （0 档中心 0.0833 × 6 = 0.5，`round()` 得 1，纯色永远选不回来）。
    /// 向下取整同样满足「拖到头看得见效果」：0.99 × 6 = 5.94 → 末档。
    pub fn from_value(value: f32) -> Self {
        let n = Self::ALL.len() as f32;
        let scaled = value.clamp(0.0, 1.0) * n;
        let index = (scaled.floor() as usize).min(Self::ALL.len() - 1);
        Self::ALL[index]
    }

    /// 该花纹在轴上的代表值（0..1，取档位中心）。
    pub fn to_value(self) -> f32 {
        let index = Self::ALL
            .iter()
            .position(|p| *p == self)
            .expect("ALL 必然包含自己");
        (index as f32 + 0.5) / Self::ALL.len() as f32
    }

    /// 从 id 反查（契约解析用）。
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// 指甲底色（0..1）：0 → 裸粉，0.5 → 蜜桃裸，1 → 深墨。
///
/// 只给三个锚点、中间线性插值：锚点多了容易在两档之间产生"脏色"，
/// 少而准的锚点比密集采样更像真实美甲色卡。
pub fn base_rgb(v: f32) -> [u8; 3] {
    const NUDE: [u8; 3] = [232, 190, 184];
    const PEACH: [u8; 3] = [226, 170, 158];
    const INK: [u8; 3] = [42, 38, 44];
    let t = v.clamp(0.0, 1.0);
    if t <= 0.5 {
        lerp_u8(NUDE, PEACH, t / 0.5)
    } else {
        lerp_u8(PEACH, INK, (t - 0.5) / 0.5)
    }
}

/// 花纹色（0..1）：0 → 瓷白，0.5 → 香槟金，1 → 正红。
pub fn accent_rgb(v: f32) -> [u8; 3] {
    const WHITE: [u8; 3] = [250, 248, 246];
    const GOLD: [u8; 3] = [214, 178, 96];
    const RED: [u8; 3] = [190, 32, 44];
    let t = v.clamp(0.0, 1.0);
    if t <= 0.5 {
        lerp_u8(WHITE, GOLD, t / 0.5)
    } else {
        lerp_u8(GOLD, RED, (t - 0.5) / 0.5)
    }
}

fn lerp_u8(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mut out = [0u8; 3];
    for i in 0..3 {
        let x = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t;
        out[i] = x.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 花纹图的边长（像素）。128 足够看清条纹与方格，又不至于让契约 JSON 变胖。
pub const TILE_SIZE: usize = 128;

/// 生成一张花纹图：RGBA8、行优先、`size × size`。
///
/// 坐标约定：`(0,0)` 是左上，**上沿是甲尖**（法式白边贴在上沿），下沿是甲根
/// （月牙贴在下沿）——与指甲真实的生长方向一致，贴到 UV 上不用再翻。
///
/// - `scale`：花纹密度，0.1..4.0。越大格子/条纹越密。
/// - `gloss`：0..1。在左上打一块椭圆高光，模拟甲油反光；0 完全不反光。
pub fn pattern_tile(
    pattern: NailPattern,
    base: [u8; 3],
    accent: [u8; 3],
    scale: f32,
    gloss: f32,
    size: usize,
) -> Vec<u8> {
    let s = size.max(4);
    let sc = scale.clamp(0.1, 4.0);
    let g = gloss.clamp(0.0, 1.0);
    let mut buf = vec![0u8; s * s * 4];

    for y in 0..s {
        let fy = y as f32 / s as f32;
        for x in 0..s {
            let fx = x as f32 / s as f32;
            let mut c = match pattern {
                NailPattern::Solid => base,
                NailPattern::French => {
                    if fy < 0.10 + 0.18 * (1.0 / sc).min(1.0) {
                        accent
                    } else {
                        base
                    }
                }
                NailPattern::Moon => {
                    // 甲根月牙：以 (0.5, 1.0) 为圆心的扁圆弧线。
                    let dx = (fx - 0.5) * 2.0;
                    let dy = fy - 1.0;
                    let r = (dx * dx + dy * dy * 2.4).sqrt();
                    let band = 0.55 * (1.0 / sc).clamp(0.35, 1.0);
                    if r < band {
                        accent
                    } else {
                        base
                    }
                }
                NailPattern::Stripe => {
                    // 45° 斜纹：周期随 scale 变密，半周期换色。
                    let period = 0.5 / sc;
                    let phase = ((fx + fy) / period).fract();
                    if phase < 0.5 {
                        accent
                    } else {
                        base
                    }
                }
                NailPattern::Checker => {
                    let cell = 0.25 / sc;
                    let ix = (fx / cell).floor() as i64;
                    let iy = (fy / cell).floor() as i64;
                    if (ix + iy).rem_euclid(2) == 0 {
                        base
                    } else {
                        accent
                    }
                }
                NailPattern::Gradient => lerp_u8(base, accent, fy),
            };

            if g > 0.0 {
                // 左上椭圆高光：中心 (0.36, 0.30)，半轴 (0.22, 0.34)。
                let ex = (fx - 0.36) / 0.22;
                let ey = (fy - 0.30) / 0.34;
                let d = (ex * ex + ey * ey).sqrt();
                if d < 1.0 {
                    let k = (1.0 - d) * 0.45 * g;
                    c = lerp_u8(c, [255, 253, 250], k);
                }
            }

            let i = (y * s + x) * 4;
            buf[i] = c[0];
            buf[i + 1] = c[1];
            buf[i + 2] = c[2];
            buf[i + 3] = 255;
        }
    }
    buf
}

/// 一片指甲在 UV 空间上的包围盒（`TEXCOORD_0` 域，已折回 U/V 接缝）。
///
/// 指甲是**同一张贴图上的若干独立 UV 岛**，不是一整块"指甲图"。要往上面画花纹，
/// 唯一的几何事实就是每片岛的包围盒，所以这个结构既被导出侧
/// （`nh_io::paint_nail_textures` 按像素重绘）用，也被视口侧
/// （`MaterialSet::nail_albedo` 按 UV 混算）用 —— 两边共用同一份包围盒求法，
/// 才不会出现"导出有花纹、视口花纹偏一格"。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NailPatch {
    pub u0: f32,
    pub u1: f32,
    pub v0: f32,
    pub v1: f32,
}

impl NailPatch {
    pub fn new(u0: f32, u1: f32, v0: f32, v1: f32) -> Self {
        Self { u0, u1, v0, v1 }
    }

    /// UV 横纵跨度。
    pub fn span(&self) -> Vec2 {
        Vec2::new(self.u1 - self.u0, self.v1 - self.v0)
    }

    /// 这个 UV 是否落在本片内（半开区间，与像素重绘的 `x0..x1` 边界一致）。
    pub fn contains(&self, uv: Vec2) -> bool {
        uv.x >= self.u0 && uv.x < self.u1 && uv.y >= self.v0 && uv.y < self.v1
    }

    /// 片内归一化坐标：左下角 `(0,0)`、右上角 `(1,1)`。
    ///
    /// 跨度为零时返回零向量而不是除出 NaN —— 退化片只该不画，不该污染整帧。
    pub fn unit(&self, uv: Vec2) -> Vec2 {
        let span = self.span();
        Vec2::new(
            if span.x > 0.0 {
                (uv.x - self.u0) / span.x
            } else {
                0.0
            },
            if span.y > 0.0 {
                (uv.y - self.v0) / span.y
            } else {
                0.0
            },
        )
    }

    /// 距包围盒边界的距离（**贴图像素**）：羽化宽度按像素标定，换算成 UV 要先乘贴图尺寸。
    ///
    /// `texel` 是贴图宽高。返回值可以为负（UV 在盒外），由调用方决定要不要用。
    pub fn edge_px(&self, uv: Vec2, texel: Vec2) -> f32 {
        let left = (uv.x - self.u0) * texel.x;
        let right = (self.u1 - uv.x) * texel.x;
        let bottom = (uv.y - self.v0) * texel.y;
        let top = (self.v1 - uv.y) * texel.y;
        left.min(right).min(bottom).min(top)
    }
}

/// 指甲花纹混算器：**一张 tile + 平铺/羽化规则**，是"指甲花纹长什么样"的唯一实现。
///
/// 导出侧（像素重绘）与视口侧（UV 混算）都只调这里，因此两处不会各写一套采样：
/// - 导出侧按整数像素遍历，`weight(edge_px)` 拿羽化权重、`texel(s, t)` 拿颜色；
/// - 视口侧按 UV 求片内坐标，`uv_weight` / `shade_linear` 做同一件事。
///
/// 唯一的有意差异是混色空间：像素重绘只能就地按 sRGB 字节混合（IO 不允许它多做一次
/// 传递函数），视口在线性空间混。羽化带宽度按像素只有个位数，两种混法在带内的差别
/// 是 1–2 个色阶，肉眼不可辨；盒内权重恒为 1，两边逐像素等价。
#[derive(Clone, Copy, Debug)]
pub struct NailPaint<'a> {
    /// `pattern_tile` 的输出（RGBA8，行优先，边长 `tile_side`）。
    pub tile: &'a [u8],
    pub tile_side: usize,
    /// 一片指甲上平铺几次 tile（花纹尺度轴由 tile 自己负责，这里只控制重复次数）。
    pub tiles_per_nail: f32,
    /// 边缘羽化宽度（贴图像素）；0 = 硬边。
    pub feather_px: f32,
}

impl<'a> NailPaint<'a> {
    /// 校验 tile 尺寸后构造。尺寸不成立返回 `None`（调用方据此整条通路不挂）。
    pub fn new(
        tile: &'a [u8],
        tile_side: usize,
        tiles_per_nail: f32,
        feather_px: f32,
    ) -> Option<Self> {
        if tile_side == 0 || tile.len() != tile_side * tile_side * 4 {
            return None;
        }
        Some(Self {
            tile,
            tile_side,
            tiles_per_nail: tiles_per_nail.max(0.0),
            feather_px: feather_px.max(0.0),
        })
    }

    /// 什么都不改：tile 为空、或一片指甲上铺 0 次。
    pub fn is_identity(&self) -> bool {
        self.tile.is_empty() || self.tiles_per_nail <= 0.0
    }

    /// 片内归一化坐标 → tile 上的 RGBA 四字节（最近邻，**与导出回写同一取整规则**）。
    pub fn texel(&self, s: f32, t: f32) -> [u8; 4] {
        let n = self.tile_side;
        // `% n` 而不是 assert：越界 UV 在图上就该绕回去（glTF REPEAT 语义）。
        let tu = ((s * self.tiles_per_nail).fract() * n as f32) as usize % n;
        let tv = ((t * self.tiles_per_nail).fract() * n as f32) as usize % n;
        let i = (tv * n + tu) * 4;
        [
            self.tile[i],
            self.tile[i + 1],
            self.tile[i + 2],
            self.tile[i + 3],
        ]
    }

    /// 羽化权重：距边界 `edge_px` 个像素处的混合比例（0 = 全底色，1 = 全花纹）。
    pub fn weight(&self, edge_px: f32) -> f32 {
        if self.feather_px <= 0.0 {
            return 1.0;
        }
        (edge_px / self.feather_px).clamp(0.0, 1.0)
    }

    /// 视口用：某 UV 在本片上的混合权重。盒外返回 0。
    pub fn uv_weight(&self, patch: &NailPatch, uv: Vec2, texel: Vec2) -> f32 {
        if self.is_identity() || !patch.contains(uv) {
            return 0.0;
        }
        self.weight(patch.edge_px(uv, texel))
    }

    /// 视口用：把花纹按片内坐标混到线性底色 `base` 上。
    ///
    /// `base` 已是线性空间（来自 `MaterialSet::albedo_with` 那条链路），tile 是
    /// sRGB 字节 → 逐通道转线性再插值，保证"花纹在暗肤色上不发脏"。
    pub fn shade_linear(&self, patch: &NailPatch, uv: Vec2, texel: Vec2, base: Vec3) -> Vec3 {
        let weight = self.uv_weight(patch, uv, texel);
        if weight <= 0.0 {
            return base;
        }
        let unit = patch.unit(uv);
        let px = self.texel(unit.x, unit.y);
        let paint = Vec3::new(
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        );
        base.lerp(paint, weight)
    }
}

/// 一档指甲预设：只写 [`NAIL_PARAMS`] 这五项。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NailPreset {
    /// 稳定 id（进契约与命令行，不许改）。
    pub id: &'static str,
    /// 界面上显示的档名。
    pub label: &'static str,
    /// 五项取值，顺序与 [`NAIL_PARAMS`] 一致。
    pub values: [f32; 5],
}

impl NailPreset {
    /// 参数 id → 值，便于面板与测试按名字取。
    pub fn pairs(&self) -> impl Iterator<Item = (&'static str, f32)> + '_ {
        NAIL_PARAMS.iter().copied().zip(self.values)
    }

    /// 这档花色对应的花纹档（`nail_pattern` 的档位换算）。
    pub fn pattern(&self) -> NailPattern {
        NailPattern::from_value(self.values[1])
    }
}

/// 三档预设：自然裸色 / 法式白边 / 烈焰红。
///
/// 刻意只给三档：指甲是"选一个就走"的字段，档位多了用户反而要一格格试。
pub fn presets() -> [NailPreset; 3] {
    [
        NailPreset {
            id: "natural",
            label: "自然裸色",
            // 底色偏裸粉、纯色花纹、金一点点光泽。
            values: [0.18, NailPattern::Solid.to_value(), 0.10, 0.50, 0.35],
        },
        NailPreset {
            id: "french",
            label: "法式白边",
            // 蜜桃裸底 + 瓷白法式边，花纹尺度略大（边更宽），中光泽。
            values: [0.42, NailPattern::French.to_value(), 0.02, 0.35, 0.55],
        },
        NailPreset {
            id: "crimson",
            label: "烈焰红",
            // 深墨底 + 正红斜纹，高光泽，花纹尺度小数（条纹更粗更醒目）。
            values: [0.72, NailPattern::Stripe.to_value(), 0.92, 0.30, 0.80],
        },
    ]
}

/// 按 id 找预设。
pub fn find(id: &str) -> Option<usize> {
    presets().iter().position(|p| p.id == id)
}

/// 当前五项值命中哪一档预设（逐项按容差比）。
///
/// 容差 1e-3：滑杆是连续量，套完预设后浮点回读会有末位误差；容差太小会让
/// "套了却点不亮"成为常态，太大则手调一点点还亮着，等于骗人。
pub fn matching(values: &[f32; 5]) -> Option<usize> {
    const TOL: f32 = 1e-3;
    presets().iter().position(|p| {
        p.values
            .iter()
            .zip(values.iter())
            .all(|(a, b)| (a - b).abs() <= TOL)
    })
}

/// 本模块需要的材质参数骨架：id / 标签 / 默认值。
///
/// 返回顺序与 [`NAIL_PARAMS`] 一致；`default` 落在各轴的"无明显修饰"处
/// （纯色 + 中性底色 + 中等尺度 + 低光泽），这样默认资产上指甲看起来是干净的。
pub fn param_defs() -> [(&'static str, &'static str, f32); 5] {
    [
        ("nail_base", "指甲底色", 0.18),
        ("nail_pattern", "指甲花纹", 0.10),
        ("nail_pattern_color", "花纹颜色", 0.10),
        ("nail_pattern_scale", "花纹尺度", 0.50),
        ("nail_gloss", "指甲光泽", 0.30),
    ]
}

/// 指甲五项参数是否全部是材质轴（P6 的硬约束）。
///
/// 单开成函数是为了让 GUI 侧与 `emit` 侧都能断言："指甲不该出现骨驱动"，
/// 一旦有人给指甲挂上 `bones`，这里立刻返回 false。
pub fn all_material(params: &[crate::FaceShapeParam]) -> bool {
    !params.is_empty()
        && params
            .iter()
            .all(|p| NAIL_PARAMS.contains(&p.id.as_str()) && p.kind == ParamKind::Material)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_order_matches_param_defs() {
        let ids: Vec<&str> = param_defs().iter().map(|(id, _, _)| *id).collect();
        assert_eq!(ids, NAIL_PARAMS.to_vec(), "白名单与定义必须同序");
    }

    #[test]
    fn pattern_axis_maps_six_equal_bins() {
        // 每档中心值必须能映射回自己，且相邻档位不串。
        for (i, p) in NailPattern::ALL.into_iter().enumerate() {
            assert_eq!(NailPattern::from_value(p.to_value()), p, "{i} 档自映射失败");
            assert_eq!(NailPattern::from_id(p.id()), Some(p));
        }
        assert_eq!(
            NailPattern::from_value(-1.0),
            NailPattern::Solid,
            "越界落到首档"
        );
        assert_eq!(
            NailPattern::from_value(2.0),
            NailPattern::Gradient,
            "越界落到末档"
        );
        // 0.99 必须落最后一档（滑杆拖到头要看得见效果）。
        assert_eq!(NailPattern::from_value(0.99), NailPattern::Gradient);
    }

    #[test]
    fn tile_has_expected_shape_and_opaque_alpha() {
        let buf = pattern_tile(
            NailPattern::Solid,
            [10, 20, 30],
            [200, 200, 200],
            1.0,
            0.0,
            16,
        );
        assert_eq!(buf.len(), 16 * 16 * 4);
        assert!(
            buf.chunks_exact(4).all(|px| px[3] == 255),
            "花纹图必须不透明"
        );
        // 纯色且无光泽：每一像素都是底色。
        assert!(buf
            .chunks_exact(4)
            .all(|px| px[0] == 10 && px[1] == 20 && px[2] == 30));
    }

    #[test]
    fn each_pattern_draws_something_different() {
        let base = [20, 20, 20];
        let accent = [230, 230, 230];
        let tiles: Vec<Vec<u8>> = NailPattern::ALL
            .into_iter()
            .map(|p| pattern_tile(p, base, accent, 1.0, 0.0, 32))
            .collect();
        for i in 0..tiles.len() {
            for j in (i + 1)..tiles.len() {
                assert_ne!(
                    tiles[i],
                    tiles[j],
                    "{} 与 {} 画出了同一张图",
                    NailPattern::ALL[i].id(),
                    NailPattern::ALL[j].id()
                );
            }
        }
    }

    #[test]
    fn scale_changes_stripe_density() {
        let count_runs = |scale: f32| {
            let buf = pattern_tile(
                NailPattern::Stripe,
                [0, 0, 0],
                [255, 255, 255],
                scale,
                0.0,
                64,
            );
            // 数第一行的明暗切换次数：条纹越密，切换越多。
            let mut runs = 0;
            let mut prev = None;
            for x in 0..64 {
                let bright = buf[x * 4] > 128;
                if prev != Some(bright) {
                    runs += 1;
                    prev = Some(bright);
                }
            }
            runs
        };
        assert!(
            count_runs(2.0) > count_runs(0.4),
            "scale 变大必须让条纹变密"
        );
    }

    #[test]
    fn gloss_brightens_the_tile() {
        let mean = |gloss: f32| {
            let buf = pattern_tile(
                NailPattern::Solid,
                [90, 80, 70],
                [200, 200, 200],
                1.0,
                gloss,
                32,
            );
            let sum: u32 = buf.chunks_exact(4).map(|px| u32::from(px[0])).sum();
            sum / 32 / 32
        };
        assert!(mean(0.9) > mean(0.0), "光泽必须真的提亮");
    }

    #[test]
    fn presets_only_touch_nail_axes_and_stay_in_range() {
        for p in presets() {
            for (id, v) in p.pairs() {
                assert!(NAIL_PARAMS.contains(&id), "预设写了非指甲轴 {id}");
                assert!((0.0..=1.0).contains(&v), "{} 的 {id}={v} 越界", p.id);
            }
            assert_eq!(
                find(p.id),
                Some(presets().iter().position(|q| q.id == p.id).unwrap())
            );
        }
        // 三档必须互相区分，否则面板上点亮哪一格都会亮。
        for i in 0..3 {
            for j in (i + 1)..3 {
                assert!(
                    matching(&presets()[i].values) != matching(&presets()[j].values),
                    "第 {i} 档与第 {j} 档撞了"
                );
            }
        }
    }

    #[test]
    fn matching_hits_its_own_preset_and_misses_when_nudged() {
        for (i, p) in presets().iter().enumerate() {
            assert_eq!(matching(&p.values), Some(i));
            let mut nudged = p.values;
            nudged[4] = (nudged[4] + 0.1).min(1.0);
            assert_eq!(matching(&nudged), None, "手调过就不该再命中预设");
        }
        assert_eq!(matching(&[0.5; 5]), None);
    }

    #[test]
    fn pattern_colours_are_distinct_at_anchors() {
        assert_ne!(base_rgb(0.0), base_rgb(1.0));
        assert_ne!(accent_rgb(0.0), accent_rgb(1.0));
        // 中点是两端之间的灰阶，不能比两端都暗或都亮到越界。
        let mid = accent_rgb(0.5);
        assert!(mid[0] > accent_rgb(1.0)[0], "香槟金应比正红亮");
    }
}
