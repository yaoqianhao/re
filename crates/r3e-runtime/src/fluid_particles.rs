//! Phase 5：流体示踪粒子与烟雾耦合（运行时侧）。
//!
//! - 示踪粒子按 `volumetric_fog.fluid` 的发射器参数确定性生成（固定种子 LCG），
//!   受合并流场（解析风 / 水体积 + 网格求解场水面流）拖曳，输出为既有 alpha sprite；
//! - 每帧把粒子密度与流场打包成 `FluidCouplingField` 交给渲染层，由烟雾 compute
//!   `inject` 消费（风耦合 + 粒子密度注入）。
//!
//! 关闭态（`particle_emit_rate = 0` / 烟雾关闭 / 无耦合通道）零开销：不发射、不构建耦合场。

use glam::Vec3;
use r3e_core::{
    build_fluid_coupling_field, sample_combined_velocity, FluidCouplingField, FluidField, Scene,
};
use r3e_render::ParticleSprite;

/// 同时存在的最大示踪粒子数（满载时按确定性随机槽位 O(1) 覆盖）。
pub const MAX_FLUID_PARTICLES: usize = 1024;
/// 粒子速度向流场松弛的速率（1/s）。
const FLOW_DRAG: f32 = 5.0;
/// 轻微上浮（m/s²），让静止流场里的烟团仍有缓慢上升感。
const TRACER_BUOYANCY: f32 = 0.15;
/// 单帧最多新发射的粒子数，避免低帧率下爆发式补发。
const MAX_SPAWN_PER_FRAME: usize = 12;

#[derive(Debug, Clone)]
struct Tracer {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    size: f32,
}

/// 流体示踪粒子系统（每个 `EngineApp` 一份）。
#[derive(Debug)]
pub struct FluidParticles {
    particles: Vec<Tracer>,
    rng: u32,
    emit_accum: f32,
}

impl Default for FluidParticles {
    fn default() -> Self {
        Self::new()
    }
}

impl FluidParticles {
    pub fn new() -> Self {
        Self {
            particles: Vec::new(),
            rng: 0x5F37_59B9,
            emit_accum: 0.0,
        }
    }

    /// 清空全部粒子与发射累积（切场景 / 重置）。
    pub fn clear(&mut self) {
        self.particles.clear();
        self.emit_accum = 0.0;
    }

    /// 当前粒子数。
    pub fn len(&self) -> usize {
        self.particles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }

    fn next_u32(&mut self) -> u32 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.rng
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }

    /// 在发射器球内取一个确定性随机点。
    fn spawn_position(&mut self, center: [f32; 3], radius: f32) -> Vec3 {
        let theta = self.next_f32() * std::f32::consts::TAU;
        let cos_phi = self.next_f32() * 2.0 - 1.0;
        let sin_phi = (1.0 - cos_phi * cos_phi).max(0.0).sqrt();
        let r = radius * self.next_f32().cbrt();
        Vec3::new(
            center[0] + r * sin_phi * theta.cos(),
            center[1] + r * cos_phi,
            center[2] + r * sin_phi * theta.sin(),
        )
    }

    /// 推进一帧：先按发射率补发粒子，再对全部粒子做流场拖曳 + 寿命回收。
    pub fn update(&mut self, dt: f32, scene: &Scene, fields: &[FluidField]) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let Some(fog) = scene.volumetric_fog else {
            self.clear();
            return;
        };
        let smoke = fog.fluid.sanitized();
        if !smoke.enabled {
            self.clear();
            return;
        }
        // 1) 发射：按速率累积（上限 12 个/帧）。
        if smoke.particle_emit_rate > 0.0 {
            self.emit_accum += smoke.particle_emit_rate * dt;
            let mut spawned = 0usize;
            while self.emit_accum >= 1.0 && spawned < MAX_SPAWN_PER_FRAME {
                self.emit_accum -= 1.0;
                spawned += 1;
                let pos = self.spawn_position(smoke.emitter_center, smoke.emitter_radius);
                let flow = sample_combined_velocity(&scene.fluids, fields, pos.to_array());
                let jx = (self.next_f32() - 0.5) * 0.6;
                let jy = (self.next_f32() - 0.5) * 0.4;
                let jz = (self.next_f32() - 0.5) * 0.6;
                let vel = Vec3::new(
                    flow[0] * 0.5 + jx,
                    flow[1] * 0.5 + 0.25 + jy,
                    flow[2] * 0.5 + jz,
                );
                let life = smoke.particle_life * (0.7 + 0.6 * self.next_f32());
                let size = smoke.particle_size * (0.8 + 0.5 * self.next_f32());
                let tracer = Tracer {
                    pos,
                    vel,
                    age: 0.0,
                    life,
                    size,
                };
                if self.particles.len() >= MAX_FLUID_PARTICLES {
                    let idx = (self.next_u32() as usize) % self.particles.len();
                    self.particles[idx] = tracer;
                } else {
                    self.particles.push(tracer);
                }
            }
            // 累积上限防止长时间关闭后一帧爆量。
            self.emit_accum = self.emit_accum.clamp(0.0, MAX_SPAWN_PER_FRAME as f32);
        } else {
            self.emit_accum = 0.0;
        }
        // 2) 积分：流场拖曳 + 轻微上浮；寿命到期回收。
        for p in &mut self.particles {
            p.age += dt;
            let flow = sample_combined_velocity(&scene.fluids, fields, p.pos.to_array());
            let k = (FLOW_DRAG * dt).clamp(0.0, 1.0);
            p.vel += (Vec3::from_array(flow) - p.vel) * k;
            p.vel.y += TRACER_BUOYANCY * dt;
            p.pos += p.vel * dt;
        }
        self.particles.retain(|p| p.age < p.life);
    }

    /// 渲染用 sprite（alpha 通道）：随寿命淡入淡出并略微膨胀。
    pub fn sprites(&self) -> Vec<ParticleSprite> {
        let mut out = Vec::with_capacity(self.particles.len());
        for p in &self.particles {
            let t = (p.age / p.life.max(1.0e-3)).clamp(0.0, 1.0);
            let fade_in = (t * 8.0).clamp(0.0, 1.0);
            let alpha = (1.0 - t).powf(0.8) * fade_in;
            let size = p.size * (0.8 + 0.8 * t);
            out.push(ParticleSprite::point(
                p.pos.to_array(),
                size,
                [0.78, 0.84, 0.92, alpha * 0.5],
            ));
        }
        out
    }

    /// 耦合场粒子密度输入：`[x, y, z, weight]`，每条存活粒子权重 1.0。
    pub fn density_samples(&self) -> Vec<[f32; 4]> {
        self.particles
            .iter()
            .map(|p| [p.pos.x, p.pos.y, p.pos.z, 1.0])
            .collect()
    }

    /// 构建本帧耦合场；烟雾关闭 / 无耦合通道时返回 `None`（零开销）。
    pub fn coupling_field(
        &self,
        scene: &Scene,
        fields: &[FluidField],
    ) -> Option<FluidCouplingField> {
        let smoke = scene.volumetric_fog?.fluid.sanitized();
        if smoke.is_neutral() || !smoke.has_coupling() {
            return None;
        }
        let samples = self.density_samples();
        Some(build_fluid_coupling_field(
            &smoke,
            &scene.fluids,
            fields,
            &samples,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3e_core::{
        FluidKind, FluidSmokeSettings, FluidVolume, FogVolumeShape, VolumetricFogSettings,
    };

    fn wind_scene(rate: f32) -> Scene {
        let mut scene = Scene::new();
        scene.fluids.push(FluidVolume {
            name: "wind".into(),
            kind: FluidKind::Wind,
            shape: FogVolumeShape::Box,
            center: [2.0, 4.0, 0.0],
            extents: [8.0, 4.0, 4.0],
            feather: 0.1,
            velocity: [6.0, 0.0, 0.0],
            density: 0.0,
            ..FluidVolume::default()
        });
        scene.volumetric_fog = Some(VolumetricFogSettings {
            density: 0.0,
            fluid: FluidSmokeSettings {
                enabled: true,
                resolution: 16,
                bounds_min: [-4.0, 0.0, -4.0],
                bounds_max: [8.0, 8.0, 4.0],
                emitter_center: [0.0, 2.0, 0.0],
                emitter_radius: 0.5,
                emitter_strength: 0.0,
                density_scale: 1.0,
                wind_coupling: 2.0,
                particle_coupling: 1.5,
                particle_emit_rate: rate,
                particle_life: 2.0,
                particle_size: 0.15,
                ..FluidSmokeSettings::default()
            },
            ..VolumetricFogSettings::default()
        });
        scene
    }

    #[test]
    fn disabled_emits_nothing_and_builds_no_coupling() {
        let scene = wind_scene(0.0);
        let mut sys = FluidParticles::new();
        for _ in 0..30 {
            sys.update(1.0 / 60.0, &scene, &[]);
        }
        assert!(sys.is_empty(), "发射率为 0 时不应生成粒子");
        // 风耦合仍开启 → 耦合场存在，但粒子密度为 0。
        let field = sys
            .coupling_field(&scene, &[])
            .expect("风耦合开启时仍应构建耦合场");
        assert_eq!(field.stats().particle_density, 0.0);
        assert!(field.stats().max_wind_speed > 0.0);
        // 两个耦合通道都关闭 → 不构建耦合场（零开销）。
        let mut no_coupling = scene.clone();
        if let Some(fog) = no_coupling.volumetric_fog.as_mut() {
            fog.fluid.wind_coupling = 0.0;
            fog.fluid.particle_coupling = 0.0;
        }
        assert!(sys.coupling_field(&no_coupling, &[]).is_none());
        // 烟雾整体关闭（volumetric_fog = None）时清空。
        let mut off = scene.clone();
        off.volumetric_fog = None;
        sys.clear();
        sys.update(1.0 / 60.0, &wind_scene(40.0), &[]);
        sys.update(1.0 / 60.0, &off, &[]);
        assert!(sys.is_empty());
    }

    #[test]
    fn tracer_particles_are_advected_by_wind_and_feed_coupling_field() {
        let scene = wind_scene(60.0);
        let mut sys = FluidParticles::new();
        for _ in 0..120 {
            sys.update(1.0 / 60.0, &scene, &[]);
        }
        assert!(!sys.is_empty(), "60/s 发射 2 秒后应有存活粒子");
        assert!(sys.len() <= MAX_FLUID_PARTICLES);
        let field = sys
            .coupling_field(&scene, &[])
            .expect("耦合通道开启时应构建耦合场");
        let st = field.stats();
        assert_eq!(st.dim, 16);
        assert!(
            (st.max_wind_speed - 6.0).abs() < 0.5,
            "风场应进入耦合场: {st:?}"
        );
        assert!(
            st.particle_density > 0.5,
            "粒子密度应 splat 进耦合场: {st:?}"
        );
        // 粒子受 +X 风拖曳：平均 X 应明显 > 发射器中心 0。
        let mean_x: f32 =
            sys.density_samples().iter().map(|s| s[0]).sum::<f32>() / sys.len() as f32;
        assert!(mean_x > 0.5, "粒子应被风吹向 +X，mean_x={mean_x}");
        let sprites = sys.sprites();
        assert_eq!(sprites.len(), sys.len());
        assert!(sprites.iter().all(|s| s.color[3] > 0.0 && s.size > 0.0));
    }

    #[test]
    fn simulation_is_deterministic_and_capped() {
        let mut scene = wind_scene(400.0);
        // 发射率被收敛到 128/s，寿命 8s → 稳态 1024 个，触达容量上限。
        if let Some(fog) = scene.volumetric_fog.as_mut() {
            fog.fluid.particle_life = 8.0;
        }
        let run = || {
            let mut sys = FluidParticles::new();
            for _ in 0..900 {
                sys.update(1.0 / 60.0, &scene, &[]);
            }
            (
                sys.len(),
                sys.density_samples(),
                sys.sprites().iter().map(|s| s.position).collect::<Vec<_>>(),
            )
        };
        let a = run();
        let b = run();
        assert_eq!(a, b, "同输入两次数值轨迹应逐位一致");
        assert!(a.0 <= MAX_FLUID_PARTICLES, "粒子数不得超过容量上限");
        assert!(
            a.0 >= MAX_FLUID_PARTICLES - 32,
            "高发射率长寿命应把粒子数顶到容量上限附近: {}",
            a.0
        );
    }
}
