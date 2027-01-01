//! 几何声学探针（P5）：基于物理射线的遮挡 / 绕射 / 多路径反射近似。
//!
//! * 直达路径被挡：向四周偏转若干射线寻找绕射通路，找到则按偏转角衰减遮挡值
//!   （而不是直接判全遮挡）；否则完全遮挡；
//! * 多路径：从听者向四周发扇形射线，命中表面后从命中点再向声源做可见性检测，
//!   可见即认为存在一次反射路径，按路径长度 / 入射角 / 表面声学材质累加反射能量，
//!   并按材质吸声系数加权出反射路径的低通截止频率；
//! * 距离 LOD：近处全量采样、中距离降档、远处只发少量射线；运行时按帧射线预算
//!   轮转分帧，避免每帧对所有声源全量发射线；
//! * 时间平滑：遮挡 / 反射 / 反射低通在运行时做指数平滑，快变时半程直通。
//!
//! 探针只做射线查询（由调用方注入 `cast`），不依赖具体物理后端，便于单测。

use glam::Vec3;
use r3e_core::{AcousticsMaterial, ChannelMask, ChannelRegistry, NodeId, Scene};

/// 反射扇形采样（Full LOD）：绕直达方向的倾角（弧度）与每圈方位数（3×8 = 24 条射线）。
///
/// 旧实现只有 2 档倾角 × 2 轴 × 2 方向共 8 条，斜向下打到地面再绕开遮挡物的路径
/// （如演示场景里被柱子挡住的「后侧声源」）全部落空，反射恒为 0。
const REFLECTION_TILTS_FULL: [f32; 3] = [0.3, 0.6, 0.9];
const REFLECTION_TILTS_MID: [f32; 2] = [0.4, 0.75];
const REFLECTION_TILTS_FAR: [f32; 1] = [0.55];
/// 单条反射路径能量权重（按 8 → 24 条射线折算，避免开放场景直接饱和到 1）。
const REFLECTION_RAY_ENERGY: f32 = 0.10;
/// 频道感知射线最多跨过的被过滤命中数（防异常查询死循环）。
const MAX_CAST_SKIPS: usize = 16;
/// 每帧探针射线预算（运行时分帧轮转的软上限）。
pub const PROBE_RAY_BUDGET_PER_FRAME: usize = 48;
/// 遮挡 / 反射时间平滑时间常数（秒）。
pub const ACOUSTIC_SMOOTH_TAU: f32 = 0.12;
/// 相邻帧变化超过该阈值时走快变直通（半程一步），避免穿门 / 瞬移时长时间拖尾。
pub const ACOUSTIC_FAST_DELTA: f32 = 0.65;
/// 无反射时的反射路径低通截止（Hz）。
pub const NEUTRAL_REFLECTION_LOWPASS_HZ: f32 = 20_000.0;

/// 几何声学探针结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcousticResult {
    /// 直达声遮挡程度（0 = 无遮挡，1 = 完全遮挡；有绕射通路时落在中间）。
    pub occlusion: f32,
    /// 一次反射 / 多路径能量（0..1，叠加到混响湿声与早期反射 tap）。
    pub reflection: f32,
    /// 是否存在绕射通路。
    pub diffracted: bool,
    /// 反射路径低通截止频率（Hz）：按命中表面的吸声系数与路径长度加权。
    pub reflection_lowpass_hz: f32,
}

impl Default for AcousticResult {
    fn default() -> Self {
        Self {
            occlusion: 0.0,
            reflection: 0.0,
            diffracted: false,
            reflection_lowpass_hz: NEUTRAL_REFLECTION_LOWPASS_HZ,
        }
    }
}

/// 一次射线命中表面：距离、法线与表面声学材质。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    pub distance: f32,
    pub normal: Vec3,
    pub acoustics: AcousticsMaterial,
}

impl SurfaceHit {
    /// 缺省硬表面材质的命中（测试 / 无材质信息时使用）。
    pub fn new(distance: f32, normal: Vec3) -> Self {
        Self {
            distance,
            normal,
            acoustics: AcousticsMaterial::default(),
        }
    }

    pub fn with_material(distance: f32, normal: Vec3, acoustics: AcousticsMaterial) -> Self {
        Self {
            distance,
            normal,
            acoustics: acoustics.sanitized(),
        }
    }
}

/// 探针距离 LOD：越远采样越稀、更新越慢。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeLod {
    /// 近处：全量绕射 + 24 条反射射线，每帧更新。
    Full,
    /// 中距离：2 档倾角 × 8 方位 + 少量绕射射线，每 2 帧更新。
    Mid,
    /// 远处：1 档倾角 × 4 方位 + 单档绕射，每 3 帧更新。
    Far,
}

impl ProbeLod {
    /// 稳定名称（HUD / 统计摘要用）。
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "全",
            Self::Mid => "中",
            Self::Far => "远",
        }
    }

    /// 单次探针的射线开销估计（绕射上限 + 反射射线数）。
    pub fn ray_cost(self) -> usize {
        match self {
            Self::Full => 12 + 3 * 8,
            Self::Mid => 4 + 2 * 8,
            Self::Far => 4 + 4,
        }
    }

    /// 更新间隔帧数（运行时分帧用）。
    pub fn interval_frames(self) -> u32 {
        match self {
            Self::Full => 1,
            Self::Mid => 2,
            Self::Far => 3,
        }
    }

    fn tilts(self) -> &'static [f32] {
        match self {
            Self::Full => &REFLECTION_TILTS_FULL,
            Self::Mid => &REFLECTION_TILTS_MID,
            Self::Far => &REFLECTION_TILTS_FAR,
        }
    }

    fn azimuths(self) -> usize {
        match self {
            Self::Full | Self::Mid => 8,
            Self::Far => 4,
        }
    }

    fn ray_energy(self) -> f32 {
        // 按射线数折算，保证不同 LOD 的反射能量量级一致（Full 24 条 → 0.10）。
        REFLECTION_RAY_ENERGY * (24.0 / (self.tilts().len() * self.azimuths()) as f32)
    }

    fn diffraction_angles(self) -> &'static [f32] {
        match self {
            Self::Full => &[0.15, 0.3, 0.5],
            Self::Mid => &[0.25, 0.5],
            Self::Far => &[0.4],
        }
    }
}

/// 按听者到声源的距离选 LOD：<12m 全量、<24m 中档、其余远档。
pub fn probe_lod_for(distance: f32) -> ProbeLod {
    if !distance.is_finite() || distance < 12.0 {
        ProbeLod::Full
    } else if distance < 24.0 {
        ProbeLod::Mid
    } else {
        ProbeLod::Far
    }
}

/// 射线查询回调：`(origin, 单位方向, 最大距离) -> Option<SurfaceHit>`。
pub fn probe_acoustics<F>(listener: Vec3, source: Vec3, cast: F) -> AcousticResult
where
    F: FnMut(Vec3, Vec3, f32) -> Option<SurfaceHit>,
{
    probe_acoustics_lod(listener, source, cast, ProbeLod::Full)
}

/// 按指定 LOD 运行几何声学探针。
pub fn probe_acoustics_lod<F>(
    listener: Vec3,
    source: Vec3,
    mut cast: F,
    lod: ProbeLod,
) -> AcousticResult
where
    F: FnMut(Vec3, Vec3, f32) -> Option<SurfaceHit>,
{
    let delta = source - listener;
    let dist = delta.length();
    if !dist.is_finite() || dist < 0.3 {
        return AcousticResult::default();
    }
    let dir = delta / dist;
    let max_t = (dist - 0.2).max(0.0);
    let blocked = cast(listener, dir, max_t).is_some();

    let up = if dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
    let right = dir.cross(up).normalize_or_zero();
    let up2 = right.cross(dir).normalize_or_zero();

    let mut occlusion = 0.0f32;
    let mut diffracted = false;
    if blocked {
        let mut best = 0.0f32;
        for ang in lod.diffraction_angles() {
            for axis in [right, up2] {
                for sign in [-1.0f32, 1.0] {
                    let d = (dir * ang.cos() + axis * (sign * ang.sin())).normalize_or_zero();
                    if d == Vec3::ZERO {
                        continue;
                    }
                    if cast(listener, d, max_t).is_none() {
                        let q = (1.0 - ang / 0.65).clamp(0.0, 1.0);
                        best = best.max(q);
                    }
                }
            }
        }
        if best > 0.0 {
            diffracted = true;
            occlusion = (1.0 - 0.55 * best).clamp(0.35, 0.85);
        } else {
            occlusion = 1.0;
        }
    }

    // 一次反射 / 多路径：绕直达方向做环形扇形采样（含斜向下打到地面 / 侧墙的路径），
    // 命中表面后检查「命中点 → 声源」是否可见；能量乘表面材质系数，低通按吸声系数加权。
    let mut energy = 0.0f32;
    let mut cutoff_sum = 0.0f32;
    let mut cutoff_weight = 0.0f32;
    let ray_len = dist.clamp(4.0, 30.0);
    let energy_per_ray = lod.ray_energy();
    let azimuths = lod.azimuths();
    for tilt in lod.tilts() {
        let (st, ct) = tilt.sin_cos();
        for k in 0..azimuths {
            let phi = std::f32::consts::TAU * k as f32 / azimuths as f32;
            let (sp, cp) = phi.sin_cos();
            let lateral = right * cp + up2 * sp;
            let d = (dir * ct + lateral * st).normalize_or_zero();
            if d == Vec3::ZERO {
                continue;
            }
            let Some(hit) = cast(listener, d, ray_len) else {
                continue;
            };
            if !hit.distance.is_finite() || hit.distance <= 0.05 || hit.distance > ray_len {
                continue;
            }
            let p = listener + d * hit.distance;
            let to_src = source - p;
            let sd = to_src.length();
            if !sd.is_finite() || sd < 0.05 {
                continue;
            }
            let sn = to_src / sd;
            let origin = p + hit.normal * 0.03;
            if cast(origin, sn, (sd - 0.1).max(0.0)).is_none() {
                let mat = hit.acoustics.sanitized();
                let factor = mat.energy_factor();
                let path_ratio = (hit.distance + sd) / dist.max(0.01);
                let atten = (1.0 / (1.0 + 0.25 * (path_ratio - 1.0))).clamp(0.2, 1.0);
                let facing = hit.normal.dot(-d).abs().clamp(0.0, 1.0);
                let w = energy_per_ray * atten * facing * factor;
                energy += w;
                let path_len = hit.distance + sd;
                cutoff_sum += w * reflection_lowpass_for(mat.absorption, path_len);
                cutoff_weight += w;
            }
        }
    }

    let reflection_lowpass_hz = if cutoff_weight > 1e-6 {
        (cutoff_sum / cutoff_weight).clamp(1200.0, NEUTRAL_REFLECTION_LOWPASS_HZ)
    } else {
        NEUTRAL_REFLECTION_LOWPASS_HZ
    };
    AcousticResult {
        occlusion,
        reflection: energy.clamp(0.0, 1.0),
        diffracted,
        reflection_lowpass_hz,
    }
}

/// 反射路径低通截止：吸声系数越高、路径越长，高频损耗越大。
pub fn reflection_lowpass_for(absorption: f32, path_m: f32) -> f32 {
    let a = if absorption.is_finite() {
        absorption.clamp(0.0, 1.0)
    } else {
        0.1
    };
    let base = NEUTRAL_REFLECTION_LOWPASS_HZ * 0.08_f32.powf(a);
    let dist = if path_m.is_finite() && path_m > 0.0 {
        1.0 / (1.0 + path_m * 0.02)
    } else {
        1.0
    };
    (base * dist).clamp(1200.0, NEUTRAL_REFLECTION_LOWPASS_HZ)
}

/// 遮挡 / 反射 / 反射低通的时间平滑：指数逼近目标，相邻帧变化过大时走半程快变直通。
///
/// `dt <= 0`（暂停 / 首帧）保持上一帧值不变。
pub fn smooth_acoustics(prev: AcousticResult, target: AcousticResult, dt: f32) -> AcousticResult {
    if !dt.is_finite() || dt <= 0.0 {
        return prev;
    }
    let dt = dt.min(0.25);
    let alpha = |delta: f32| {
        if delta.abs() > ACOUSTIC_FAST_DELTA {
            0.5
        } else {
            1.0 - (-dt / ACOUSTIC_SMOOTH_TAU).exp()
        }
    };
    let a_occ = alpha(target.occlusion - prev.occlusion);
    let a_ref = alpha(target.reflection - prev.reflection);
    let a_lp = alpha(
        (target.reflection_lowpass_hz - prev.reflection_lowpass_hz) / NEUTRAL_REFLECTION_LOWPASS_HZ,
    );
    AcousticResult {
        occlusion: prev.occlusion + (target.occlusion - prev.occlusion) * a_occ,
        reflection: prev.reflection + (target.reflection - prev.reflection) * a_ref,
        diffracted: target.diffracted,
        reflection_lowpass_hz: prev.reflection_lowpass_hz
            + (target.reflection_lowpass_hz - prev.reflection_lowpass_hz) * a_lp,
    }
}

/// 频道感知射线包装：把「最近命中」的原始查询包成「按听者当前频道过滤后」的查询。
///
/// 空间音频开启后，一切与场景物体的交互（声源节点绑定、遮挡 / 绕射 / 反射射线）都走
/// 场景频道体系（`Node.channels ∩ active_channels ≠ ∅`）：
/// * 命中节点不在听者当前频道 → 视为不存在，沿射线继续向前找下一个表面；
/// * `skip`（声源自身节点）同样跳过，不把声源自己当成遮挡 / 反射面；
/// * 场景表里没有的命中（地形 / 隐式地面，语义等价 `"*"`）视为全频道共享；
/// * 命中表面的声学材质从场景节点读取（场景外命中用缺省硬表面材质）。
///
/// 原始查询回调 `raw(origin, dir, max_t) -> Option<(node, distance, normal)>`。
pub fn channel_filtered_cast<'a, F>(
    scene: &'a Scene,
    registry: &'a ChannelRegistry,
    active: ChannelMask,
    skip: NodeId,
    mut raw: F,
) -> impl FnMut(Vec3, Vec3, f32) -> Option<SurfaceHit> + 'a
where
    F: FnMut(Vec3, Vec3, f32) -> Option<(NodeId, f32, Vec3)> + 'a,
{
    move |origin, dir, max_t| {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO || !max_t.is_finite() || max_t <= 0.0 {
            return None;
        }
        let mut origin = origin;
        let mut traveled = 0.0f32;
        let mut budget = max_t;
        for _ in 0..MAX_CAST_SKIPS {
            if budget <= 0.0 {
                return None;
            }
            let (node, dist, normal) = raw(origin, dir, budget)?;
            if !dist.is_finite() || dist < 0.0 {
                return None;
            }
            let hidden = node != skip
                && scene
                    .get(node)
                    .is_some_and(|n| !r3e_core::channels_visible(&n.channels, active, registry));
            if node != skip && !hidden {
                // P8：命中表面声学材质走统一解析（节点覆盖 / 材质表 / 光学推导 / 缺省）。
                let acoustics = scene.acoustics_of(node);
                return Some(SurfaceHit {
                    distance: traveled + dist,
                    normal,
                    acoustics,
                });
            }
            let step = dist + 0.02;
            if step >= budget {
                return None;
            }
            traveled += step;
            budget -= step;
            origin += dir * step;
        }
        None
    }
}

#[cfg(test)]
#[path = "acoustics_tests.rs"]
mod tests;
