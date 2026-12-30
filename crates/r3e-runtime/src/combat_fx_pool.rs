//! 战斗命中特效的粒子池（H4）：资产解析缓存（Arc）+ 同 key 上限（LRU 淘汰最旧）
//! + 全局硬上限 + TTL 到期销毁。
//!
//! 命中粒子以世界坐标直生（`node = None`），不建场景节点、不触发场景重建，
//! 因此场景重载时要由 app 显式调用 [`FxParticlePool::clear`] 统一收摊。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Mat4, Vec3};
use particle_core::EffectAsset;
use r3e_core::Scene;

use crate::combat_fx::FxParticleSpawn;
use crate::particle::{ParticleBackend, ParticleInstanceId, ParticleSystem};

/// 全局同时存活上限（所有 key 合计），防止连续命中/脚本刷粒子把 CPU world 撑爆。
pub const MAX_ACTIVE_FX_PARTICLES: usize = 24;

struct PoolEntry {
    id: ParticleInstanceId,
    key: String,
    ttl_remaining: f32,
}

/// 命中粒子池。
#[derive(Default)]
pub struct FxParticlePool {
    cache: BTreeMap<PathBuf, Arc<EffectAsset>>,
    entries: Vec<PoolEntry>,
}

impl FxParticlePool {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前存活实例数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 已缓存的资产数（诊断 / 测试）。
    pub fn cached_assets(&self) -> usize {
        self.cache.len()
    }

    /// 生成一个命中粒子实例；缓存未命中才读盘解析。超限时先淘汰最旧实例。
    pub fn spawn(
        &mut self,
        particles: &mut ParticleSystem,
        scene: &Scene,
        req: &FxParticleSpawn,
        path: &Path,
    ) -> Result<(), String> {
        self.retain_existing(particles);
        let effect = if let Some(cached) = self.cache.get(path) {
            cached.clone()
        } else {
            let loaded = particle_core::load_effect(path)
                .map_err(|e| format!("cannot load particle effect {}: {e}", path.display()))?;
            let arc = Arc::new(loaded);
            self.cache.insert(path.to_path_buf(), arc.clone());
            arc
        };

        let max_active = req.max_active.max(1) as usize;
        let same_key = self.entries.iter().filter(|e| e.key == req.key).count();
        let mut evicted: Vec<ParticleInstanceId> = Vec::new();
        if same_key >= max_active {
            let need = same_key - max_active + 1;
            for entry in self.entries.iter().filter(|e| e.key == req.key).take(need) {
                evicted.push(entry.id);
            }
        }
        while self
            .entries
            .iter()
            .filter(|e| !evicted.contains(&e.id))
            .count()
            >= MAX_ACTIVE_FX_PARTICLES
        {
            let Some(oldest) = self
                .entries
                .iter()
                .find(|e| !evicted.contains(&e.id))
                .map(|e| e.id)
            else {
                break;
            };
            evicted.push(oldest);
        }
        for id in &evicted {
            let _ = particles.destroy(*id);
        }
        self.entries.retain(|e| !evicted.contains(&e.id));

        let transform = Mat4::from_translation(Vec3::from_array(req.pos))
            * Mat4::from_scale(Vec3::splat(req.scale.max(0.01)));
        let backend = ParticleBackend::parse(&req.backend).unwrap_or_default();
        let id = if let Some(tint) = req.tint {
            // 颜色参数入口：缓存资产只读共享，染色在实例副本上覆盖 emitter 初始色。
            let mut tinted = (*effect).clone();
            for emitter in &mut tinted.emitters {
                emitter.initial_color = tint;
            }
            particles.spawn_effect_with_backend(tinted, scene, None, transform, backend)?
        } else {
            particles.spawn_cached_effect(effect, scene, None, transform, backend)?
        };
        self.entries.push(PoolEntry {
            id,
            key: req.key.clone(),
            ttl_remaining: req.ttl_sec,
        });
        Ok(())
    }

    /// 推进 TTL：到期销毁实例；返回清理后存活数量。
    pub fn tick(&mut self, particles: &mut ParticleSystem, dt: f32) -> usize {
        self.retain_existing(particles);
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let mut expired: Vec<ParticleInstanceId> = Vec::new();
        for entry in &mut self.entries {
            entry.ttl_remaining -= dt;
            if entry.ttl_remaining <= 0.0 {
                expired.push(entry.id);
            }
        }
        for id in &expired {
            let _ = particles.destroy(*id);
        }
        self.entries.retain(|e| !expired.contains(&e.id));
        self.entries.len()
    }

    /// 销毁全部命中粒子并保留资产缓存（场景重载 / `fx_clear` 扩展用）。
    pub fn clear(&mut self, particles: &mut ParticleSystem) {
        for entry in self.entries.drain(..) {
            let _ = particles.destroy(entry.id);
        }
    }

    fn retain_existing(&mut self, particles: &ParticleSystem) {
        self.entries.retain(|e| particles.contains(e.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat_fx::FxParticleSpawn;
    use r3e_doc::parse_scene;

    fn empty_scene() -> Scene {
        parse_scene(r#"{"version":1,"name":"fx_pool_test","camera":{"position":[0,1,5],"target":[0,1,0],"up":[0,1,0],"fov_deg":60},"nodes":[]}"#)
            .expect("scene")
    }

    fn effect_path() -> PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/combat/fx/hit_spark.ron")
    }

    fn req() -> FxParticleSpawn {
        FxParticleSpawn {
            key: "slash_hit:spark".to_string(),
            effect: "assets/combat/fx/hit_spark.ron".to_string(),
            pos: [1.0, 2.0, 3.0],
            backend: "cpu".to_string(),
            ttl_sec: 0.2,
            max_active: 2,
            scale: 1.0,
            tint: None,
        }
    }

    #[test]
    fn pool_caches_asset_enforces_key_cap_and_ttl() {
        let mut particles = ParticleSystem::default();
        let scene = empty_scene();
        let path = effect_path();
        let mut pool = FxParticlePool::new();
        for _ in 0..3 {
            pool.spawn(&mut particles, &scene, &req(), &path)
                .expect("spawn");
        }
        assert_eq!(pool.len(), 2, "同 key 上限 2 应淘汰最旧");
        assert_eq!(pool.cached_assets(), 1, "同一路径只解析一次");
        let alive = pool.tick(&mut particles, 0.25);
        assert_eq!(alive, 0);
        assert_eq!(particles.len(), 0);
    }

    #[test]
    fn pool_tint_override_keeps_asset_cache_and_spawns() {
        let mut particles = ParticleSystem::default();
        let scene = empty_scene();
        let path = effect_path();
        let mut pool = FxParticlePool::new();
        let mut tinted = req();
        tinted.key = "hit_water:spark".to_string();
        tinted.tint = Some([0.12, 0.52, 1.0, 1.0]);
        pool.spawn(&mut particles, &scene, &tinted, &path)
            .expect("tinted spawn");
        pool.spawn(&mut particles, &scene, &req(), &path)
            .expect("untinted spawn");
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.cached_assets(), 1, "染色不应重复解析粒子资产");
    }

    #[test]
    fn pool_missing_effect_reports_error_without_panicking() {
        let mut particles = ParticleSystem::default();
        let scene = empty_scene();
        let mut pool = FxParticlePool::new();
        let err = pool
            .spawn(
                &mut particles,
                &scene,
                &req(),
                Path::new("assets/combat/fx/__missing__.ron"),
            )
            .expect_err("missing effect must error");
        assert!(err.contains("cannot load particle effect"), "{err}");
        assert_eq!(pool.len(), 0);
        assert_eq!(particles.len(), 0);
    }
}
