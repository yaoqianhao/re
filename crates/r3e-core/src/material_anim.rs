//! 动态材质通道（MDEX D1）。
//!
//! 一套统一机制描述"材质的任意标量参数如何随时间变化"，供场景 PBR 材质
//! `SceneMaterialDecl::animations` 使用。设计要点：
//!
//! - 通道是 `(base, amp, speed, phase)` 四元组；`base` 取对应静态参数，
//!   `amp=0 && speed=0` 时求值恒等于 base —— 这是零迁移的硬件保证。
//! - `phase` 整数部分 = 波形编号（见 [`WaveKind`]），小数部分 = 初始相位 [0,1)。
//! - CPU 求值 [`mdex_channel_cpu`] 与 shader 真源 `edge_common.wgsl::mdex_channel`
//!   同公式，契约测试逐字锁定，保证编辑器预览与引擎渲染一致。
//!
//! 本模块只定义 D1 的**数据结构与纯函数**，不接线到渲染路径（D2+ 的事）。

use serde::{Deserialize, Serialize};

/// 波形编号。数值与 shader 真源 `mdex_wave` 的 switch case 一一对应，不可改动。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveKind {
    /// 0 · 正弦：呼吸、脉动、水波。
    #[default]
    Sine = 0,
    /// 1 · 三角：往复、扫描。
    Triangle = 1,
    /// 2 · 锯齿：线性推进、显影。
    Saw = 2,
    /// 3 · 方波：闪烁、开关。
    Pulse = 3,
    /// 4 · 值噪声：随机跳变、干扰。
    Noise = 4,
    /// 5 · 指数包络：一次性爆发、衰减。
    Envelope = 5,
}

impl WaveKind {
    pub const ALL: [Self; 6] = [
        Self::Sine,
        Self::Triangle,
        Self::Saw,
        Self::Pulse,
        Self::Noise,
        Self::Envelope,
    ];

    pub fn as_u32(self) -> u32 {
        self as u32
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sine => "Sine",
            Self::Triangle => "Triangle",
            Self::Saw => "Saw",
            Self::Pulse => "Pulse",
            Self::Noise => "Noise",
            Self::Envelope => "Envelope",
        }
    }
}

/// 一个动画通道的声明（不含 base —— base 来自场景材质的静态参数）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct ChannelDecl {
    /// 振幅。0 = 该通道关闭（缺省）。可为负（反向调制）。
    pub amp: f32,
    /// 角速度（rad/s）。0 = 静止（缺省）。
    pub speed: f32,
    /// 波形编号 0..5，对应 [`WaveKind`]。序列化为数字，与 shader 一致。
    /// schema 里显式声明 0..=5，外部工具写越界值时能被 JSON Schema 校验拦住，
    /// 而不是静默回退到 sine（运行时 sanitize 仍保留兜底，两层防线）。
    #[schemars(range(min = 0, max = 5))]
    pub wave: u32,
    /// 初始相位 [0,1)。缺省 0。
    pub phase: f32,
}

impl Default for ChannelDecl {
    fn default() -> Self {
        Self {
            amp: 0.0,
            speed: 0.0,
            wave: 0,
            phase: 0.0,
        }
    }
}

impl ChannelDecl {
    /// 收敛到合法区间：非有限归零、wave 超范围回 0、phase 夹到 [0,1)。
    ///
    /// 方案 §10：amp=0 时求值恒为 base，speed 再大也只是白算一遍波形。
    /// 这里顺手把 speed 也归零，走 shader 的 `amp==0 && speed==0` 直通分支，
    /// 省掉整段 wave 计算；`MaterialAnimations::sanitized()` 还会把这类
    /// 通道整个丢弃（Option=None），两层都不留死参数。
    pub fn sanitized(self) -> Self {
        let finite = |v: f32, fallback: f32| {
            if v.is_finite() {
                v
            } else {
                fallback
            }
        };
        let amp = finite(self.amp, 0.0);
        Self {
            amp,
            // amp==0 时 speed 无意义，归零以走直通分支。
            speed: if amp == 0.0 {
                0.0
            } else {
                finite(self.speed, 0.0)
            },
            wave: if self.wave <= 5 { self.wave } else { 0 },
            phase: finite(self.phase, 0.0).clamp(0.0, 0.999999),
        }
    }

    /// 是否完全静止（amp 与 speed 都为 0）。
    pub fn is_static(self) -> bool {
        self.amp == 0.0 && self.speed == 0.0
    }

    /// 打包成 shader 用的 `(base, amp, speed, phase)`，phase 整数部分编码波形。
    pub fn pack(self, base: f32) -> [f32; 4] {
        let s = self.sanitized();
        [base, s.amp, s.speed, s.wave as f32 + s.phase]
    }
}

/// 12 个可动通道的声明集合。全部 `None` = 完全静态（缺省，零迁移）。
///
/// 字段顺序与 shader `Material.channels[12]` 槽位一一对应，不要重排。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct MaterialAnimations {
    /// 槽 0 · 自发光强度（mul）。
    pub emissive: Option<ChannelDecl>,
    /// 槽 1 · 金属度（set）。
    pub metallic: Option<ChannelDecl>,
    /// 槽 2 · 粗糙度（set）。
    pub roughness: Option<ChannelDecl>,
    /// 槽 3 · alpha 裁剪阈值（set）。
    pub alpha: Option<ChannelDecl>,
    /// 槽 4 · RIM 强度（mul）。
    pub rim: Option<ChannelDecl>,
    /// 槽 5 · RIM 幂次（set）。
    pub rim_power: Option<ChannelDecl>,
    /// 槽 6 · 溶解阈值（set）。
    pub dissolve: Option<ChannelDecl>,
    /// 槽 7 · 溶解软度（set）。
    pub dissolve_softness: Option<ChannelDecl>,
    /// 槽 8 · uv 偏移 u（add）。
    pub uv_u: Option<ChannelDecl>,
    /// 槽 9 · uv 偏移 v（add）。
    pub uv_v: Option<ChannelDecl>,
    /// 槽 10 · 视差强度（set）。
    pub parallax: Option<ChannelDecl>,
    /// 槽 11 · 色相旋转（add）。
    pub tint_hue: Option<ChannelDecl>,
}

impl MaterialAnimations {
    /// MDEX D6：质量档位限流。按槽位优先级（数组顺序 = emissive → … → tintHue）
    /// 保留前 `max_channels` 个活跃通道，其余置 None。
    ///
    /// 为什么不按"振幅大小"排：那会让低档位下画面随参数漂移，档位切换不直观。
    /// 槽位顺序即语义优先级（发光 > 相变 > 流动 > 细节），是稳定口径。
    /// `max_channels=0` 返回全静态（等价于关掉 MDEX，零迁移）。
    pub fn capped(self, max_channels: usize) -> Self {
        if max_channels >= 12 {
            return self;
        }
        let mut slots = [
            self.emissive,
            self.metallic,
            self.roughness,
            self.alpha,
            self.rim,
            self.rim_power,
            self.dissolve,
            self.dissolve_softness,
            self.uv_u,
            self.uv_v,
            self.parallax,
            self.tint_hue,
        ];
        let mut kept = 0usize;
        for slot in slots.iter_mut() {
            if slot.is_some() {
                if kept < max_channels {
                    kept += 1;
                } else {
                    *slot = None;
                }
            }
        }
        Self {
            emissive: slots[0],
            metallic: slots[1],
            roughness: slots[2],
            alpha: slots[3],
            rim: slots[4],
            rim_power: slots[5],
            dissolve: slots[6],
            dissolve_softness: slots[7],
            uv_u: slots[8],
            uv_v: slots[9],
            parallax: slots[10],
            tint_hue: slots[11],
        }
    }

    /// 是否所有通道都静止（缺省或全 amp=0）。
    pub fn is_neutral(&self) -> bool {
        [
            self.emissive,
            self.metallic,
            self.roughness,
            self.alpha,
            self.rim,
            self.rim_power,
            self.dissolve,
            self.dissolve_softness,
            self.uv_u,
            self.uv_v,
            self.parallax,
            self.tint_hue,
        ]
        .iter()
        .all(|c| c.map_or(true, |d| d.is_static()))
    }

    /// 逐通道收敛。
    pub fn sanitized(self) -> Self {
        let clean =
            |c: Option<ChannelDecl>| c.map(ChannelDecl::sanitized).filter(|d| !d.is_static());
        Self {
            emissive: clean(self.emissive),
            metallic: clean(self.metallic),
            roughness: clean(self.roughness),
            alpha: clean(self.alpha),
            rim: clean(self.rim),
            rim_power: clean(self.rim_power),
            dissolve: clean(self.dissolve),
            dissolve_softness: clean(self.dissolve_softness),
            uv_u: clean(self.uv_u),
            uv_v: clean(self.uv_v),
            parallax: clean(self.parallax),
            tint_hue: clean(self.tint_hue),
        }
    }

    /// D4：按槽取通道声明（只读）。
    pub fn slot(&self, index: u32) -> Option<ChannelDecl> {
        match index {
            0 => self.emissive,
            1 => self.metallic,
            2 => self.roughness,
            3 => self.alpha,
            4 => self.rim,
            5 => self.rim_power,
            6 => self.dissolve,
            7 => self.dissolve_softness,
            8 => self.uv_u,
            9 => self.uv_v,
            10 => self.parallax,
            11 => self.tint_hue,
            _ => None,
        }
    }

    /// D4：按槽写通道声明。越界返回 false。
    pub fn set_slot(&mut self, index: u32, decl: Option<ChannelDecl>) -> bool {
        let target = match index {
            0 => &mut self.emissive,
            1 => &mut self.metallic,
            2 => &mut self.roughness,
            3 => &mut self.alpha,
            4 => &mut self.rim,
            5 => &mut self.rim_power,
            6 => &mut self.dissolve,
            7 => &mut self.dissolve_softness,
            8 => &mut self.uv_u,
            9 => &mut self.uv_v,
            10 => &mut self.parallax,
            11 => &mut self.tint_hue,
            _ => return false,
        };
        *target = decl;
        true
    }

    /// 活跃（非静止）通道数，供 HUD 与性能诊断。
    pub fn active_count(&self) -> usize {
        [
            self.emissive,
            self.metallic,
            self.roughness,
            self.alpha,
            self.rim,
            self.rim_power,
            self.dissolve,
            self.dissolve_softness,
            self.uv_u,
            self.uv_v,
            self.parallax,
            self.tint_hue,
        ]
        .iter()
        .filter(|c| c.is_some_and(|d| !d.is_static()))
        .count()
    }
}

/// 波形求值的 CPU 参考实现（与 shader 真源 `mdex_wave` 同公式）。
///
/// `wave` 传 [`WaveKind::as_u32`]；`x` 是已含相位的角变量。
#[allow(clippy::excessive_precision)] // 43758.5453 与 WGSL 逐字同源，见函数内说明
pub fn mdex_wave_cpu(wave: u32, x: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let t = (x / tau).fract();
    match wave {
        0 => x.sin(),
        1 => 1.0 - (t * 2.0 - 1.0).abs() * 2.0,
        2 => t * 2.0 - 1.0,
        3 => {
            if t >= 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        // 43758.5453 与 shader.wgsl / edge_common.wgsl 的 mdex_wave E4 逐字同源，
        // 改动精度会破坏 CPU/GPU 一致性（edge_common_contract 锁定该字面量）。
        4 => (((t * 64.0).floor() * 12.9898).sin() * 43758.5453).fract() * 2.0 - 1.0,
        _ => {
            let elapsed = x / std::f32::consts::TAU;
            if elapsed >= 1.0 {
                0.0
            } else {
                (-4.0 * elapsed.max(0.0)).exp()
            }
        }
    }
}

/// 通道求值的 CPU 参考实现（与 shader 真源 `mdex_channel` 同公式）。
///
/// `ch = (base, amp, speed, phase)`；phase 整数部分 = 波形，小数部分 = 初始相位。
pub fn mdex_channel_cpu(ch: [f32; 4], time: f32) -> f32 {
    if ch[1] == 0.0 && ch[2] == 0.0 {
        return ch[0];
    }
    let x = time * ch[2] + ch[3].fract() * std::f32::consts::TAU;
    ch[0] + ch[1] * mdex_wave_cpu(ch[3].floor() as u32, x)
}

/// MDEX D6：12 槽的静态 base 值，与 shader `pack_channels_with_base` 同源。
/// 引擎打包与编辑器曲线预览都从这张表取 base，避免两处口径分叉。
/// 对标量做与 `SceneMaterialDecl::sanitized` 同口径的第二道收敛，防止绕过文档层
/// 直接构造的 NaN / 越界值经通道表进入 GPU。
pub fn channel_bases(decl: &crate::SceneMaterialDecl) -> [f32; 12] {
    let surface = decl.params().sanitized();
    let unit = |v: f32, max_v: f32| {
        if !v.is_finite() || v < 0.0 {
            0.0
        } else {
            v.min(max_v)
        }
    };
    let rim_power = if !decl.rim_power.is_finite() {
        crate::RIM_POWER_MIN
    } else {
        decl.rim_power
            .clamp(crate::RIM_POWER_MIN, crate::RIM_POWER_MAX)
    };
    let edge_softness = if !decl.edge_softness.is_finite() || decl.edge_softness < 0.0 {
        0.05
    } else {
        decl.edge_softness.min(1.0)
    };
    [
        1.0, // 槽0 emissive 强度倍率（mul，base=1 表示不放大）
        surface.metallic,
        surface.roughness,
        unit(decl.alpha_cutoff, crate::ALPHA_CUTOFF_MAX),
        unit(decl.rim_intensity, crate::RIM_INTENSITY_MAX),
        rim_power,
        unit(decl.edge_threshold, crate::RIM_INTENSITY_MAX),
        edge_softness,
        0.0, // 槽8 uv_u（add）
        0.0, // 槽9 uv_v
        unit(decl.parallax_strength, crate::PARALLAX_STRENGTH_MAX),
        0.0, // 槽11 tint_hue（add）
    ]
}

/// MDEX D6：12 槽的名字与波形名，供编辑器 UI 与诊断 RPC 使用。
pub const CHANNEL_NAMES: [&str; 12] = [
    "emissive",
    "metallic",
    "roughness",
    "alpha",
    "rim",
    "rimPower",
    "dissolve",
    "dissolveSoftness",
    "uvU",
    "uvV",
    "parallax",
    "tintHue",
];

pub const WAVE_NAMES: [&str; 6] = ["sine", "triangle", "saw", "pulse", "noise", "envelope"];

/// MDEX4（D5）：把绝对时间映射到"自触发以来的时间"的 CPU 参考。
/// `trigger <= -1e30`（f32::MIN）表示未触发，原样返回 now。
pub fn mdex_triggered_time_cpu(now: f32, trigger: f32) -> f32 {
    if trigger <= -1.0e30 {
        now
    } else {
        (now - trigger).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_zero_and_period_anchors() {
        // sine(0)=0；saw 在周期首 -1、末接近 +1；pulse 二值。
        assert!(mdex_wave_cpu(0, 0.0).abs() < 1e-6);
        assert!((mdex_wave_cpu(2, 0.0) + 1.0).abs() < 1e-6, "saw 周期为 -1");
        assert!((mdex_wave_cpu(2, std::f32::consts::TAU * 0.999) - 1.0).abs() < 0.01);
        assert_eq!(mdex_wave_cpu(3, 0.0), -1.0);
        assert_eq!(mdex_wave_cpu(3, std::f32::consts::TAU * 0.6), 1.0);
    }

    #[test]
    fn static_channel_returns_base_exactly() {
        let ch = [0.42, 0.0, 0.0, 0.0];
        for t in [0.0, 1.0, 123.456] {
            assert_eq!(mdex_channel_cpu(ch, t), 0.42, "静止通道必须恒等于 base");
        }
    }

    #[test]
    fn channel_decl_sanitizes_non_finite() {
        let bad = ChannelDecl {
            amp: f32::NAN,
            speed: f32::INFINITY,
            wave: 99,
            phase: -1.0,
        }
        .sanitized();
        assert_eq!(bad.amp, 0.0);
        assert_eq!(bad.speed, 0.0);
        assert_eq!(bad.wave, 0);
        assert_eq!(bad.phase, 0.0);
    }

    #[test]
    fn sanitize_zero_amp_drops_speed_to_skip_wave_alu() {
        // 方案 §10：amp=0 时 speed 无意义，收敛后必须归零，
        // 好让 shader 的 `amp==0 && speed==0` 直通分支生效。
        let s = ChannelDecl {
            amp: 0.0,
            speed: 5.0,
            wave: 3,
            phase: 0.25,
        }
        .sanitized();
        assert_eq!(s.amp, 0.0);
        assert_eq!(s.speed, 0.0, "amp=0 时 speed 必须归零省 ALU");
        assert!(s.is_static());

        // 非有限 amp 也走同一分支（NAN → 0 → speed 归零）。
        let s2 = ChannelDecl {
            amp: f32::NAN,
            speed: 2.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s2.speed, 0.0);

        // 有振幅时 speed 必须保留。
        let s3 = ChannelDecl {
            amp: 0.5,
            speed: 2.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s3.speed, 2.0);
    }

    #[test]
    fn animations_default_is_neutral() {
        let a = MaterialAnimations::default();
        assert!(a.is_neutral());
        assert_eq!(a.active_count(), 0);
    }

    #[test]
    fn sanitized_drops_static_channels() {
        let a = MaterialAnimations {
            emissive: Some(ChannelDecl {
                amp: 0.3,
                speed: 2.0,
                ..Default::default()
            }),
            roughness: Some(ChannelDecl::default()),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(a.active_count(), 1, "静止通道应在收敛时被丢弃");
        assert!(a.roughness.is_none());
    }

    #[test]
    fn d6_capped_keeps_highest_priority_channels() {
        // D6：质量档位按槽位优先级截断，不是按振幅大小（档位切换不漂移）。
        let a = MaterialAnimations {
            emissive: Some(ChannelDecl {
                amp: 0.1,
                ..Default::default()
            }),
            metallic: Some(ChannelDecl {
                amp: 0.1,
                ..Default::default()
            }),
            roughness: Some(ChannelDecl {
                amp: 0.9,
                ..Default::default()
            }),
            tint_hue: Some(ChannelDecl {
                amp: 0.9,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(a.active_count(), 4);
        let capped = a.capped(2);
        assert_eq!(capped.active_count(), 2, "只保留前两个高优先级槽");
        assert!(capped.emissive.is_some());
        assert!(capped.metallic.is_some());
        assert!(capped.roughness.is_none(), "振幅再大也要被截断");
        assert!(capped.tint_hue.is_none());

        assert!(a.capped(0).is_neutral(), "budget=0 等价于关掉动态");
        assert_eq!(a.capped(12), a, "budget>=12 不变");
        assert_eq!(CHANNEL_NAMES.len(), 12);
        assert_eq!(
            WAVE_NAMES,
            ["sine", "triangle", "saw", "pulse", "noise", "envelope"]
        );
    }
}
