//! 入水水花粒子（Phase 4）：由网格求解器的入水扰动事件驱动。
//!
//! 纯 CPU、确定性（固定种子 LCG），不新增渲染管线：输出同时使用渲染器既有的
//! alpha（水珠主体）与 additive（快速飞溅高光）两个 `ParticleSprite` 通道。
//! 粒子受重力弹道 + 网格求解场流速拖曳，落入池底或寿命到期回收。
//! 数量与强度由 `FluidOptical::spray` 控制（0 = 关闭，旧场景零开销）。

use glam::Vec3;
use r3e_core::{FluidField, FluidKind, Scene};
use r3e_physics::FluidSplash;
use r3e_render::ParticleSprite;

/// 同时存在的最大水花粒子数（满载时按确定性随机槽位 O(1) 覆盖，不做线性搬移）。
pub const MAX_SPRAY_PARTICLES: usize = 1024;
/// 重力加速度（m/s²）。
const SPRAY_GRAVITY: f32 = -9.81;
/// 流场拖曳速率（1/s）。
const FLOW_COUPLING: f32 = 6.0;
/// 空气阻力（1/s）。
const AIR_DRAG: f32 = 0.55;

#[derive(Debug, Clone)]
struct Droplet {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    size: f32,
}

/// 水花粒子系统（每个 `EngineApp` 一份）。
#[derive(Debug)]
pub struct FluidSpray {
    droplets: Vec<Droplet>,
    rng: u32,
}

impl Default for FluidSpray {
    fn default() -> Self {
        Self::new()
    }
}

impl FluidSpray {
    pub fn new() -> Self {
        Self {
            droplets: Vec::new(),
            rng: 0x9E37_79B9,
        }
    }

    /// 清空全部粒子（切场景 / 重置）。
    pub fn clear(&mut self) {
        self.droplets.clear();
    }

    /// 当前粒子数。
    pub fn len(&self) -> usize {
        self.droplets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.droplets.is_empty()
    }

    fn next_u32(&mut self) -> u32 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.rng
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }

    /// 推进一帧：消费入水事件生成粒子，再对既有粒子做流场拖曳 + 重力积分。
    pub fn update(
        &mut self,
        dt: f32,
        scene: &Scene,
        fields: &[FluidField],
        splashes: &[FluidSplash],
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        // 1) 入水事件 → 水花粒子（按体积与 optical.spray 决定数量）。
        for splash in splashes {
            if splash.strength <= 1.0e-5 {
                continue;
            }
            let Some(volume) = scene.fluids.get(splash.volume_index as usize) else {
                continue;
            };
            if volume.kind != FluidKind::Water || volume.is_neutral() {
                continue;
            }
            let spray = volume.optical.clone().sanitized().spray;
            if spray <= 1.0e-3 {
                continue;
            }
            let count = ((splash.strength * 150.0 * spray).round() as usize).clamp(1, 24);
            let radius = splash.radius.max(0.1);
            for _ in 0..count {
                let ang = self.next_f32() * std::f32::consts::TAU;
                let spread = radius * (0.25 + self.next_f32() * 0.85);
                let out = 0.8 + self.next_f32() * 2.4;
                let up = 1.5 + self.next_f32() * 3.4;
                let pos = Vec3::new(
                    splash.position[0] + ang.cos() * spread * 0.5,
                    splash.position[1] + 0.05,
                    splash.position[2] + ang.sin() * spread * 0.5,
                );
                let vel = Vec3::new(
                    ang.cos() * out + splash.velocity[0] * 0.25,
                    up + splash.velocity[1].min(0.0) * 0.2,
                    ang.sin() * out + splash.velocity[2] * 0.25,
                );
                let life = 0.55 + self.next_f32() * 0.85;
                let size = 0.045 + self.next_f32() * 0.075;
                let droplet = Droplet {
                    pos,
                    vel,
                    age: 0.0,
                    life,
                    size,
                };
                if self.droplets.len() >= MAX_SPRAY_PARTICLES {
                    // 满载：确定性随机覆盖一个槽位（O(1)），避免 remove(0) 的 O(n) 搬移。
                    let idx = (self.next_u32() as usize) % self.droplets.len();
                    self.droplets[idx] = droplet;
                } else {
                    self.droplets.push(droplet);
                }
            }
        }
        // 2) 积分：流场拖曳 + 重力 + 空气阻力；落到底面 / 寿命到期回收。
        for d in &mut self.droplets {
            d.age += dt;
            if let Some(flow) = sample_flow(fields, d.pos) {
                let k = (FLOW_COUPLING * dt).clamp(0.0, 1.0);
                d.vel += (Vec3::from_array(flow) - d.vel) * (k * 0.5);
            }
            d.vel.y += SPRAY_GRAVITY * dt;
            d.vel *= (1.0 - AIR_DRAG * dt).clamp(0.0, 1.0);
            d.pos += d.vel * dt;
            if let Some(f) = fields.iter().find(|f| f.contains_xz(d.pos.x, d.pos.z)) {
                if d.pos.y < f.bottom_y {
                    d.age = d.life;
                }
            }
        }
        self.droplets.retain(|d| d.age < d.life);
    }

    /// 生成叠加通道的高光水花（快速飞溅的小水珠，仅存活前 45% 且速度较快）。
    pub fn additive_sprites(&self) -> Vec<ParticleSprite> {
        let mut out = Vec::new();
        for d in &self.droplets {
            let t = (d.age / d.life.max(1.0e-3)).clamp(0.0, 1.0);
            let speed = d.vel.length();
            if t > 0.45 || speed < 1.6 {
                continue;
            }
            let alpha = (1.0 - t / 0.45).max(0.0);
            let dir = if speed > 1.0e-4 {
                d.vel / speed
            } else {
                Vec3::Y
            };
            let stretch_len = (speed * 0.075).clamp(0.02, 0.45);
            out.push(ParticleSprite {
                position: d.pos.to_array(),
                size: d.size * 0.5,
                color: [0.72, 0.9, 1.0, alpha * 0.55],
                stretch: [dir.x, dir.y, dir.z, stretch_len],
            });
        }
        out
    }

    /// 生成渲染用 sprite（沿速度方向轻微拉伸，alpha 随寿命衰减）。
    pub fn sprites(&self) -> Vec<ParticleSprite> {
        let mut out = Vec::with_capacity(self.droplets.len());
        for d in &self.droplets {
            let t = (d.age / d.life.max(1.0e-3)).clamp(0.0, 1.0);
            let alpha = (1.0 - t).powf(0.7);
            let speed = d.vel.length();
            let dir = if speed > 1.0e-4 {
                d.vel / speed
            } else {
                Vec3::Y
            };
            let stretch_len = (speed * 0.045).clamp(0.0, 0.28);
            out.push(ParticleSprite {
                position: d.pos.to_array(),
                size: d.size * (0.7 + 0.3 * (1.0 - t)),
                color: [0.86, 0.95, 1.0, alpha * 0.9],
                stretch: [dir.x, dir.y, dir.z, stretch_len],
            });
        }
        out
    }
}

/// 采样世界点处的求解场流速：水柱内或贴近水面（飞溅水花仍被表层流拖曳）才受力。
fn sample_flow(fields: &[FluidField], pos: Vec3) -> Option<[f32; 3]> {
    for f in fields {
        let Some(surface) = f.surface_y(pos.x, pos.z) else {
            continue;
        };
        if pos.y <= surface + 0.75 && pos.y >= f.bottom_y {
            return f.velocity_at(pos.x, pos.z);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::{FluidSimulation, FluidVolume, FogVolumeShape};

    fn water_scene(spray: f32) -> Scene {
        let mut scene = Scene::new();
        let mut v = FluidVolume {
            name: "pool".into(),
            kind: FluidKind::Water,
            shape: FogVolumeShape::Box,
            center: [0.0, 1.0, 0.0],
            extents: [4.0, 1.0, 4.0],
            feather: 0.0,
            ..FluidVolume::default()
        };
        v.optical.spray = spray;
        v.simulation = FluidSimulation::default();
        scene.fluids.push(v);
        scene
    }

    fn field(vx: f32) -> FluidField {
        let mut f = FluidField::new(0, 8, 8, [-3.5, -3.5], [1.0, 1.0], 2.0, 0.0);
        f.vx.fill(vx);
        f
    }

    fn splash(strength: f32) -> FluidSplash {
        FluidSplash {
            volume_index: 0,
            position: [0.0, 2.0, 0.0],
            velocity: [0.0, -5.0, 0.0],
            strength,
            radius: 0.5,
        }
    }

    #[test]
    fn spray_disabled_spawns_nothing() {
        let scene = water_scene(0.0);
        let mut spray = FluidSpray::new();
        spray.update(1.0 / 60.0, &scene, &[field(0.0)], &[splash(0.08)]);
        assert!(spray.is_empty());
    }

    #[test]
    fn splash_spawns_droplets_that_arc_and_expire() {
        let scene = water_scene(1.2);
        let mut spray = FluidSpray::new();
        spray.update(1.0 / 60.0, &scene, &[field(0.0)], &[splash(0.08)]);
        assert!(
            spray.len() >= 4,
            "expected splash droplets: {}",
            spray.len()
        );
        assert!(spray.len() <= 24);
        let sprites = spray.sprites();
        assert_eq!(sprites.len(), spray.len());
        assert!(sprites.iter().all(|s| s.position[1] > 1.9));
        // 快速飞溅的新鲜水珠同时进入 additive 高光通道
        let additive = spray.additive_sprites();
        assert!(
            !additive.is_empty(),
            "fresh fast droplets should emit additive sprites"
        );
        assert!(additive.len() <= sprites.len());
        // 推进 0.25s：受重力先升后落，且全部存活
        for _ in 0..15 {
            spray.update(1.0 / 60.0, &scene, &[field(0.0)], &[]);
        }
        assert!(!spray.is_empty());
        let sprites = spray.sprites();
        let max_y = sprites
            .iter()
            .map(|s| s.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(max_y > 2.1, "droplets should arc upward: {max_y}");
        // 足够久后全部回收
        for _ in 0..240 {
            spray.update(1.0 / 60.0, &scene, &[field(0.0)], &[]);
        }
        assert!(spray.is_empty(), "droplets should expire: {}", spray.len());
    }

    #[test]
    fn flow_field_advects_droplets_and_is_deterministic() {
        let scene = water_scene(1.0);
        let run = |flow_vx: f32| {
            let mut spray = FluidSpray::new();
            spray.update(1.0 / 60.0, &scene, &[field(flow_vx)], &[splash(0.08)]);
            for _ in 0..20 {
                spray.update(1.0 / 60.0, &scene, &[field(flow_vx)], &[]);
            }
            spray.sprites()
        };
        let a = run(3.0);
        let b = run(3.0);
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.position, y.position);
            assert_eq!(x.size, y.size);
        }
        // additive 通道同样确定性
        let run_add = || {
            let mut spray = FluidSpray::new();
            spray.update(1.0 / 60.0, &scene, &[field(3.0)], &[splash(0.08)]);
            for _ in 0..5 {
                spray.update(1.0 / 60.0, &scene, &[field(3.0)], &[]);
            }
            spray.additive_sprites()
        };
        let add_a = run_add();
        let add_b = run_add();
        assert_eq!(add_a.len(), add_b.len());
        for (x, y) in add_a.iter().zip(add_b.iter()) {
            assert_eq!(x.position, y.position);
            assert_eq!(x.color, y.color);
        }
        // 相同种子下对比：有流场（+x 3 m/s）时粒子应整体比静水更向 +x 漂移
        let still = run(0.0);
        let mean_x = |sprites: &[ParticleSprite]| {
            sprites.iter().map(|s| s.position[0]).sum::<f32>() / sprites.len() as f32
        };
        let (flow_x, still_x) = (mean_x(&a), mean_x(&still));
        assert!(
            flow_x > still_x + 0.1,
            "flow should drift droplets +x: flow={flow_x} still={still_x}"
        );
    }

    #[test]
    fn particle_cap_is_respected() {
        let scene = water_scene(1.5);
        let mut spray = FluidSpray::new();
        for _ in 0..80 {
            spray.update(1.0 / 60.0, &scene, &[field(0.0)], &[splash(0.5)]);
        }
        assert!(spray.len() <= MAX_SPRAY_PARTICLES);
        assert!(spray.len() >= MAX_SPRAY_PARTICLES - 24);
    }
}
