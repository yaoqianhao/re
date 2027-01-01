//! 声学能量可视化（P9）：把空间声源的能量分布算成一张热力场网格。
//!
//! 纯计算 + 输出 `ParticleSprite`（走渲染器既有的 additive sprite 通道，不新增管线）：
//! * 水平切片 `GRID_N × GRID_N` 个采样点，能量 = 各在播声源按距离衰减模型叠加；
//! * 每个采样点对每个声源做一次频道过滤射线：被挡则按命中材质透射系数衰减（墙体投影），
//!   未挡则叠加少量反射增益；
//! * 颜色蓝 → 青 → 绿 → 黄 → 红表示能量由弱到强；地面软光片 + 竖直拉伸光柱（高度 ∝ 强度）
//!   同时给出「强度 / 密度」的直观分布。

use glam::Vec3;
use r3e_audio::{spatial::attenuation, DistanceModel, SpatialSettings};
use r3e_core::NodeId;
use r3e_render::ParticleSprite;

use crate::acoustics::SurfaceHit;

/// 网格边长采样点数（17×17 = 289 个采样点）。
pub const GRID_N: usize = 17;
/// 低于该能量的采样点不绘制（避免整屏底噪）。
pub const MIN_VISIBLE_ENERGY: f32 = 0.012;
/// 更新间隔帧数：场计算按 2 帧节流，移动声源仍然跟手且每帧射线开销减半。
pub const UPDATE_INTERVAL_FRAMES: u64 = 2;

/// 单个声源在可视化里的输入。
#[derive(Debug, Clone, Copy)]
pub struct VizSource {
    pub position: Vec3,
    /// 发射能量（在播音量 × 频道包络，0..=1）。
    pub energy: f32,
    /// 多路径反射能量（0..=1）。
    pub reflection: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub model: DistanceModel,
    /// 绑定的场景节点（射线跳过自身）。
    pub node: Option<NodeId>,
}

/// 一次场计算的统计摘要。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EnergyFieldStats {
    pub lit: usize,
    /// 被墙体遮挡（至少一条声源射线命中）的采样点数；探针关时为 0。
    pub shadowed: usize,
    /// 全网格能量总和（均值 = total / GRID_N²），用于观察开关前后整体变化。
    pub total_energy: f32,
    /// 落在水体介质内的采样点数（Phase 2）。
    pub water_cells: usize,
    pub peak_energy: f32,
    pub peak_pos: [f32; 3],
    pub half_extent: f32,
    pub slice_y: f32,
}

/// 场计算结果：可渲染 sprite + 统计。
#[derive(Debug, Default)]
pub struct EnergyField {
    pub sprites: Vec<ParticleSprite>,
    pub stats: EnergyFieldStats,
}

/// 能量 → 热力颜色（蓝 → 青 → 绿 → 黄 → 红）。
pub fn heat_color(t: f32) -> [f32; 3] {
    const STOPS: [(f32, [f32; 3]); 5] = [
        (0.0, [0.02, 0.08, 0.45]),
        (0.25, [0.0, 0.55, 1.0]),
        (0.5, [0.10, 0.95, 0.35]),
        (0.75, [1.0, 0.82, 0.08]),
        (1.0, [1.0, 0.18, 0.08]),
    ];
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    for pair in STOPS.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            let k = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            return [
                c0[0] + (c1[0] - c0[0]) * k,
                c0[1] + (c1[1] - c0[1]) * k,
                c0[2] + (c1[2] - c0[2]) * k,
            ];
        }
    }
    STOPS[STOPS.len() - 1].1
}

fn falloff_settings(src: &VizSource) -> SpatialSettings {
    SpatialSettings {
        min_distance: src.min_distance.max(0.01),
        max_distance: src.max_distance.max(src.min_distance + 0.01),
        model: src.model,
        ..SpatialSettings::default()
    }
}

/// 计算能量场：`cast(origin, dir, max_t, skip)` 返回最近命中（含材质声学）。
pub fn build_energy_field<F>(sources: &[VizSource], listener: Vec3, cast: F) -> EnergyField
where
    F: FnMut(Vec3, Vec3, f32, Option<NodeId>) -> Option<SurfaceHit>,
{
    build_energy_field_with_medium(sources, listener, cast, |_| (1.0, false))
}

/// Phase 2：带介质衰减的能量场；`medium(pos)` 返回 `(透射系数 0..=1, 是否水体)`。
pub fn build_energy_field_with_medium<F, M>(
    sources: &[VizSource],
    listener: Vec3,
    mut cast: F,
    mut medium: M,
) -> EnergyField
where
    F: FnMut(Vec3, Vec3, f32, Option<NodeId>) -> Option<SurfaceHit>,
    M: FnMut(Vec3) -> (f32, bool),
{
    let mut field = EnergyField::default();
    let active: Vec<&VizSource> = sources.iter().filter(|s| s.energy > 1e-4).collect();
    if active.is_empty() {
        return field;
    }
    // 场中心取声源几何中心（不再被听者位置拉偏），范围覆盖声源周围一圈墙体，
    // 这样墙后投影（探针开）与自由场（探针关）都能落在网格里可见。
    let mut center = Vec3::ZERO;
    for src in &active {
        center += src.position;
    }
    center /= active.len() as f32;
    let max_d = active
        .iter()
        .map(|s| {
            Vec3::new(s.position.x, 0.0, s.position.z).distance(Vec3::new(center.x, 0.0, center.z))
        })
        .fold(0.0f32, f32::max);
    let half_extent = (max_d + 7.0).clamp(7.0, 14.0);
    let slice_y = (listener.y * 0.25).clamp(0.55, 1.4);
    let spacing = half_extent * 2.0 / (GRID_N as f32 - 1.0);
    let settings: Vec<SpatialSettings> = active.iter().map(|s| falloff_settings(s)).collect();

    let mut stats = EnergyFieldStats {
        half_extent,
        slice_y,
        ..Default::default()
    };
    let mut total_energy = 0.0f32;
    let mut shadowed_cells = 0usize;
    for iz in 0..GRID_N {
        let z = center.z - half_extent + spacing * iz as f32;
        for ix in 0..GRID_N {
            let x = center.x - half_extent + spacing * ix as f32;
            let pos = Vec3::new(x, slice_y, z);
            let mut total = 0.0f32;
            let mut cell_shadowed = false;
            for (src, cfg) in active.iter().zip(settings.iter()) {
                let delta = pos - src.position;
                let d = delta.length();
                let direct = src.energy * attenuation(d, *cfg);
                if direct <= 1e-5 {
                    continue;
                }
                let contrib = if d > 0.05 {
                    match cast(src.position, delta, d - 0.02, src.node) {
                        Some(hit) => {
                            cell_shadowed = true;
                            // 墙体遮挡：按命中表面透射系数衰减（硬墙投影清晰，吸声面更暗）。
                            let transmission = (0.14
                                + 0.10 * hit.acoustics.reflection
                                + 0.06 * (1.0 - hit.acoustics.absorption))
                                .clamp(0.08, 0.35);
                            direct * transmission
                        }
                        None => direct * (1.0 + 0.22 * src.reflection),
                    }
                } else {
                    direct
                };
                total += contrib;
            }
            let (medium_trans, in_water) = medium(pos);
            total *= medium_trans;
            if in_water {
                stats.water_cells += 1;
            }
            total_energy += total;
            if cell_shadowed {
                shadowed_cells += 1;
            }
            if total > stats.peak_energy {
                stats.peak_energy = total;
                stats.peak_pos = pos.to_array();
            }
            if total < MIN_VISIBLE_ENERGY {
                continue;
            }
            let t = total.clamp(0.0, 1.0).powf(0.55);
            let rgb = heat_color(t);
            stats.lit += 1;
            // 地面软光片：相邻圆片叠加成连续热力图。
            field.sprites.push(ParticleSprite::point(
                pos.to_array(),
                spacing * 1.35,
                [
                    rgb[0] * (0.6 + 1.4 * t),
                    rgb[1] * (0.6 + 1.4 * t),
                    rgb[2] * (0.6 + 1.4 * t),
                    0.08 + 0.28 * t,
                ],
            ));
            // 竖直光柱：高度 ∝ 能量强度，提供第三维读数。
            if t > 0.06 {
                let height = 0.15 + 2.2 * t;
                field.sprites.push(ParticleSprite {
                    position: [x, slice_y + height * 0.5, z],
                    size: spacing * 0.22,
                    color: [
                        rgb[0] * (1.2 + 1.8 * t),
                        rgb[1] * (1.2 + 1.8 * t),
                        rgb[2] * (1.2 + 1.8 * t),
                        0.18 + 0.35 * t,
                    ],
                    stretch: [0.0, 1.0, 0.0, height],
                });
            }
        }
    }
    stats.total_energy = total_energy;
    stats.shadowed = shadowed_cells;
    field.stats = stats;
    field
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::AcousticsMaterial;

    fn src(pos: [f32; 3]) -> VizSource {
        VizSource {
            position: Vec3::from_array(pos),
            energy: 0.9,
            reflection: 0.3,
            min_distance: 1.0,
            max_distance: 24.0,
            model: DistanceModel::Inverse,
            node: None,
        }
    }

    #[test]
    fn heat_color_stays_in_range_and_increases_red() {
        for i in 0..=20 {
            let c = heat_color(i as f32 / 20.0);
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        let cold = heat_color(0.05);
        let hot = heat_color(0.95);
        assert!(hot[0] > cold[0], "高能量端应偏红");
        assert!(cold[2] > hot[2], "低能量端应偏蓝");
    }

    #[test]
    fn empty_sources_produce_no_sprites() {
        let field = build_energy_field(&[], Vec3::ZERO, |_, _, _, _| None);
        assert!(field.sprites.is_empty());
        assert_eq!(field.stats.lit, 0);
    }

    #[test]
    fn near_source_brighter_than_far_and_wall_casts_shadow() {
        // 听者高度 4.4 → 切面 1.1m 与声源 (y=1.0) 错开，确保近场采样点也走遮挡射线。
        let sources = [src([0.0, 1.0, 0.0])];
        let open = build_energy_field(&sources, Vec3::new(0.0, 4.4, 6.0), |_, _, _, _| None);
        assert!(open.stats.lit > 10, "开放场应有可见网格点");
        // 近声源一侧与远端的峰值差异：峰值应落在声源附近。
        assert!(open.stats.peak_energy > 0.5);
        let peak_xz = (open.stats.peak_pos[0].powi(2) + open.stats.peak_pos[2].powi(2)).sqrt();
        assert!(peak_xz < 3.0, "峰值应靠近声源，实际 {peak_xz}");
        // 全遮挡（高反射硬墙）：能量应明显低于开放场。
        let blocked = build_energy_field(&sources, Vec3::new(0.0, 4.4, 6.0), |_, _, _, _| {
            Some(SurfaceHit::with_material(
                1.0,
                Vec3::Z,
                AcousticsMaterial {
                    absorption: 0.1,
                    reflection: 0.95,
                },
            ))
        });
        assert!(
            blocked.stats.peak_energy < open.stats.peak_energy * 0.5,
            "墙体遮挡后峰值应显著下降：开放 {} / 遮挡 {}",
            open.stats.peak_energy,
            blocked.stats.peak_energy
        );
        assert!(blocked.stats.lit > 0);
        assert_eq!(open.stats.shadowed, 0, "自由场不应有遮挡点");
        assert!(blocked.stats.shadowed > 10, "墙体遮挡应命中网格点");
        assert!(blocked.stats.total_energy < open.stats.total_energy * 0.6);
    }

    #[test]
    fn sprites_include_ground_cells_and_vertical_bars() {
        let sources = [src([2.0, 1.0, 0.0]), src([-3.0, 1.0, 1.0])];
        let field = build_energy_field(&sources, Vec3::new(0.0, 4.2, 8.0), |_, _, _, _| None);
        assert!(field.stats.lit > 20);
        let bars = field
            .sprites
            .iter()
            .filter(|s| s.stretch[3] > 0.0 && s.stretch[1] == 1.0)
            .count();
        assert!(bars > 0, "应有竖直光柱");
        assert!(
            field.sprites.len() >= field.stats.lit,
            "每个亮点至少一张光片"
        );
    }
}
