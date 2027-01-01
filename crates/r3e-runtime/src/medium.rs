//! 环境介质（风 / 水）与光、声耦合（Phase 2）。
//!
//! 真源仍是 `Scene::fluids`，这里只做两件事：
//! * 按当前活动频道（C20 规则：`channels ∩ active ≠ ∅`）筛出可见介质体积；
//! * 把介质采样成声学 / 光学参数，供空间音频、能量场与渲染水面消费。
//!
//! 缺省 / 未配置 `acoustic`、`optical` 的体积是中性（不改变声音与画面），
//! 所以 Phase 1 旧场景零迁移。

use glam::Vec3;
use r3e_core::{
    fluid_volume_visible, sample_fluid_acoustic, sample_fluid_optical, ChannelMask,
    ChannelRegistry, FluidKind, FluidOpticalSample, FluidVolume, Scene,
};

/// 空间音频使用的介质参数（按听者-声源路径采样）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcousticMedium {
    /// 综合吸收 / 衰减（0..=1）：由 `absorption_per_m * 路径长度` 与 `muffle` 取较大值。
    pub absorption: f32,
    /// 介质低通截止频率 Hz；中性为 20kHz。
    pub lowpass_hz: f32,
    /// 介质声速 m/s；`0` 表示沿用默认空气声速。
    pub speed_of_sound: f32,
    /// 听者 / 声源 / 路径中点是否处于水体。
    pub underwater: bool,
    /// 最大介质权重（0..=1）。
    pub weight: f32,
}

impl Default for AcousticMedium {
    fn default() -> Self {
        Self {
            absorption: 0.0,
            lowpass_hz: r3e_audio::spatial_fx::NEUTRAL_LOWPASS_HZ,
            speed_of_sound: 0.0,
            underwater: false,
            weight: 0.0,
        }
    }
}

/// 当前活动频道下可见的介质体积快照。
pub fn visible_volumes(
    scene: &Scene,
    active_channels: ChannelMask,
    registry: &ChannelRegistry,
) -> Vec<FluidVolume> {
    scene
        .fluids
        .iter()
        .filter(|v| fluid_volume_visible(v, active_channels, registry))
        .cloned()
        .collect()
}

/// 听者 → 声源路径上的介质声学参数（在两端与中点采样，取最显著值）。
pub fn acoustic_between(
    volumes: &[FluidVolume],
    listener: Vec3,
    source: Vec3,
    distance: f32,
) -> AcousticMedium {
    if volumes.is_empty() {
        return AcousticMedium::default();
    }
    let d = if distance.is_finite() && distance > 0.0 {
        distance
    } else {
        0.0
    };
    let mid = (listener + source) * 0.5;
    let mut out = AcousticMedium::default();
    for pos in [listener, mid, source] {
        let Some(s) = sample_fluid_acoustic(volumes, pos.to_array()) else {
            continue;
        };
        let path_abs = 1.0 - (-(s.absorption_per_m * d)).exp();
        let eff = (path_abs * 0.85).max(s.muffle * s.weight);
        out.absorption = out.absorption.max(eff.clamp(0.0, 0.95));
        if s.lowpass_hz > 0.0 {
            out.lowpass_hz = out.lowpass_hz.min(s.lowpass_hz);
        }
        if s.speed_of_sound > 1.0 {
            out.speed_of_sound = if out.speed_of_sound <= 0.0 {
                s.speed_of_sound
            } else {
                out.speed_of_sound.min(s.speed_of_sound)
            };
        }
        out.weight = out.weight.max(s.weight);
        if s.kind == FluidKind::Water && s.weight > 0.35 {
            out.underwater = true;
        }
    }
    out
}

/// 能量场采样点的介质透射系数与是否水下。
///
/// 声学吸收按 2.5 倍等效路径折算，光学消光按 0.35 倍折算；水体再额外乘 0.7。
pub fn energy_transmission(volumes: &[FluidVolume], pos: Vec3) -> (f32, bool) {
    if volumes.is_empty() {
        return (1.0, false);
    }
    let p = pos.to_array();
    let mut trans = 1.0_f32;
    let mut underwater = false;
    if let Some(a) = sample_fluid_acoustic(volumes, p) {
        let k = a.absorption_per_m * 2.5 + a.muffle * 0.8;
        trans *= (-k * a.weight).exp();
        if a.kind == FluidKind::Water && a.weight > 0.35 {
            underwater = true;
            trans *= 0.7;
        }
    }
    if let Some(o) = sample_fluid_optical(volumes, p) {
        trans *= (-(o.extinction * 0.35) * o.weight).exp();
        if o.kind == FluidKind::Water && o.weight > 0.35 {
            underwater = true;
        }
    }
    (trans.clamp(0.05, 1.0), underwater)
}

/// 相机位置若在水体内，返回该处光学参数（供 HUD / 调试；渲染侧独立按 ViewFilter 采样）。
pub fn underwater_optics(volumes: &[FluidVolume], camera_pos: Vec3) -> Option<FluidOpticalSample> {
    let s = sample_fluid_optical(volumes, camera_pos.to_array())?;
    (s.kind == FluidKind::Water && s.weight > 0.5).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::{FluidAcoustic, FluidOptical, FogVolumeShape};

    fn water() -> FluidVolume {
        FluidVolume {
            name: "pool".into(),
            channels: vec!["default".into(), "zone_b".into()],
            kind: FluidKind::Water,
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [4.0, 2.0, 4.0],
            feather: 0.0,
            density: 1.0,
            buoyancy: 1.6,
            optical: FluidOptical {
                underwater_fog: 0.5,
                ..FluidOptical::default()
            },
            acoustic: FluidAcoustic {
                absorption_per_m: 0.6,
                lowpass_hz: 800.0,
                speed_of_sound: 1480.0,
                muffle: 0.75,
            },
            ..FluidVolume::default()
        }
    }

    #[test]
    fn acoustic_between_muffles_and_lowers_lowpass_in_water() {
        let v = [water()];
        let m = acoustic_between(&v, Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.0, 3.0), 3.0);
        assert!(m.underwater);
        assert!(m.absorption > 0.5, "{}", m.absorption);
        assert!((m.lowpass_hz - 800.0).abs() < 1e-3);
        assert!((m.speed_of_sound - 1480.0).abs() < 1e-3);
        // 水体外完全中性
        let dry = acoustic_between(
            &v,
            Vec3::new(20.0, 5.0, 20.0),
            Vec3::new(22.0, 5.0, 20.0),
            2.0,
        );
        assert_eq!(dry, AcousticMedium::default());
    }

    #[test]
    fn energy_transmission_drops_in_water_and_channels_filter() {
        let v = [water()];
        let (t, in_water) = energy_transmission(&v, Vec3::new(0.0, 1.0, 0.0));
        assert!(t < 0.5, "water transmission {t}");
        assert!(in_water);
        let (t_out, water_out) = energy_transmission(&v, Vec3::new(20.0, 1.0, 0.0));
        assert_eq!((t_out, water_out), (1.0, false));

        let mut scene = Scene::new();
        scene.fluids.push(water());
        let reg = ChannelRegistry::from_names(["default", "zone_a", "zone_b"]).unwrap();
        let all = visible_volumes(&scene, ChannelMask::DEFAULT, &reg);
        assert_eq!(all.len(), 1, "default 频道可见");
        let only_a = r3e_core::channel_mask_lenient(&["zone_a".to_string()], &reg);
        assert!(visible_volumes(&scene, only_a, &reg).is_empty());
        let only_b = r3e_core::channel_mask_lenient(&["zone_b".to_string()], &reg);
        assert_eq!(visible_volumes(&scene, only_b, &reg).len(), 1);
    }
}
