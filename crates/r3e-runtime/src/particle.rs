use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use particle_core::{
    EffectAsset, EmitterSourceKind, EmitterTrack, TrailEmitSettings, TrailWorld, UserParameter,
    WormholeShape,
};
use particle_runtime::{CpuParticleWorld, GpuEmitterSchedule, TrailSourceFrame};
use r3e_core::{NodeId, Scene};
use r3e_render::{
    build_ribbon_mesh, ParticleSprite, RibbonMesh, RibbonVertex, TexturedSpriteGroup,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ParticleInstanceId(u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParticleBackend {
    #[default]
    Cpu,
    /// 强制全部 emitter 走 GPU（沿用旧语义：覆盖资产里的 track）。
    Wgpu,
    /// 尊重资产里每个 emitter 的 `track`：CPU  emitter 走 CPU world + trail，
    /// GPU emitter 走 wgpu simulator。用于 FX-21A「CPU 丝 + GPU 软雾」共存。
    Mixed,
}

impl ParticleBackend {
    /// 解析后端名（`cpu` / `wgpu` / `mixed`；空串 = 引擎缺省 `cpu`）。
    ///
    /// 脚本 `spawn_particle_effect`、命令行 `--particle-backend` 与 RPC
    /// `particle.spawn` 共用这一条：三条入口各写一份，迟早出现「同一个词在 CLI
    /// 认、在 RPC 不认」的静默失配。
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "" | "cpu" => Ok(Self::Cpu),
            "wgpu" => Ok(Self::Wgpu),
            "mixed" => Ok(Self::Mixed),
            other => Err(format!(
                "unknown particle backend '{other}'（可选 cpu / wgpu / mixed）"
            )),
        }
    }
}

struct Instance {
    effect: Arc<EffectAsset>,
    world: CpuParticleWorld,
    node: Option<(NodeId, String)>,
    transform: Mat4,
    paused: bool,
    backend: ParticleBackend,
    generation: u64,
    gpu_step: Option<f32>,
    gpu_failed: bool,
    /// FX-22 单粒子拖尾（仅 CPU 路径；GPU 实例带拖尾字段时 spawn 即报错）。
    trail: Option<TrailWorld>,
}

#[derive(Default)]
pub struct ParticleSystem {
    instances: BTreeMap<ParticleInstanceId, Instance>,
    next_id: u64,
}

impl ParticleSystem {
    pub fn spawn(
        &mut self,
        path: &Path,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_with_backend(path, scene, node, transform, ParticleBackend::Cpu)
    }

    pub fn spawn_with_backend(
        &mut self,
        path: &Path,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        let effect = particle_core::load_effect(path)
            .map_err(|error| format!("cannot load particle effect {}: {error}", path.display()))?;
        self.spawn_effect_with_backend(effect, scene, node, transform, backend)
            .map_err(|error| {
                format!(
                    "cannot instantiate particle effect {}: {error}",
                    path.display()
                )
            })
    }

    /// 复用已解析的粒子资产（战斗命中特效等高频短命实例）：不重新读盘/解析，
    /// 每次只按后端克隆一份（Wgpu 会在 [`Self::spawn_effect_with_backend`] 内强制 track）。
    pub fn spawn_cached_effect(
        &mut self,
        effect: Arc<EffectAsset>,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_effect_with_backend((*effect).clone(), scene, node, transform, backend)
    }

    /// 实例是否仍在系统中（特效 TTL / LRU 清理用）。
    pub fn contains(&self, id: ParticleInstanceId) -> bool {
        self.instances.contains_key(&id)
    }

    pub fn spawn_effect(
        &mut self,
        effect: EffectAsset,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_effect_with_backend(effect, scene, node, transform, ParticleBackend::Cpu)
    }

    pub fn spawn_effect_with_backend(
        &mut self,
        mut effect: EffectAsset,
        scene: &Scene,
        node: Option<NodeId>,
        transform: Mat4,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        particle_core::validate_effect(&effect).map_err(|error| error.to_string())?;
        if backend == ParticleBackend::Wgpu {
            for emitter in &mut effect.emitters {
                emitter.track = EmitterTrack::Gpu;
            }
            // 方案 C：emit_from_trail 依赖 CPU 侧父丝快照注入；Wgpu backend
            // 强制全 GPU 后无此数据，明确拒绝而不是静默不出生。
            if let Some(emitter) = effect
                .emitters
                .iter()
                .find(|emitter| emitter.source.kind == EmitterSourceKind::Trail)
            {
                return Err(format!(
                    "emitter '{}' uses emit_from_trail which is not supported on the Wgpu backend",
                    emitter.name
                ));
            }
        }
        // Mixed 保留 RON 里声明的 track；GPU 校验器已改为只检查 GPU track
        // 的 emitter，因此 CPU 丝带 emitter 不会被误判为"未标记为 GPU"。
        if backend == ParticleBackend::Wgpu || backend == ParticleBackend::Mixed {
            particle_runtime::gpu::wgpu_backend::validate_effect(&effect)?;
        }
        if effect
            .user_params
            .get("Intensity")
            .is_some_and(|parameter| !parameter.default.is_finite())
        {
            return Err("particle Intensity must be finite".into());
        }
        if !transform.is_finite() {
            return Err("particle transform must be finite".into());
        }
        let node = node
            .map(|id| {
                scene
                    .get(id)
                    .map(|node| (id, node.name.clone()))
                    .ok_or_else(|| format!("particle attachment node {id} does not exist"))
            })
            .transpose()?;
        for emitter in &effect.emitters {
            if emitter
                .modules
                .iter()
                .any(|module| module.enabled && module.id == "emitter_state")
            {
                return Err(format!(
                    "emitter_state is not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.source.is_mesh() {
                return Err(format!(
                    "mesh source is not supported for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter
                .renderers
                .iter()
                .any(|r| r.enabled && r.kind != "sprite" && r.kind != "trail")
            {
                return Err(format!(
                    "only sprite and trail renderers are supported for emitter '{}'",
                    emitter.name
                ));
            }
            // FX-22：拖尾字段校验 + GPU 路径显式拒绝（决策 §5——GPU 无历史
            // 缓冲读回，静默忽略会变成「资产声明了拖尾但看不到」，违反契约
            // 的「不静默」口径）。trail 是独立 renderer kind，校验其字段组。
            for renderer in &emitter.renderers {
                if renderer.kind != "trail" {
                    continue;
                }
                if let Some(trail) = renderer.trail_asset() {
                    trail.validate().map_err(|error| {
                        format!(
                            "emitter '{}': invalid particle trail: {error}",
                            emitter.name
                        )
                    })?;
                    // 只有真正跑在 GPU 上的 emitter 才拒绝 trail：Mixed 下
                    // CPU emitter 的 trail 是合法且必须保留的。
                    if backend == ParticleBackend::Wgpu || emitter.track == EmitterTrack::Gpu {
                        return Err(format!(
                            "particle trails are not supported on the GPU backend (emitter '{}')",
                            emitter.name
                        ));
                    }
                }
            }
            if emitter.obstacles.iter().any(|o| o.enabled) {
                return Err(format!(
                    "obstacles are not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.max_frame_contacts != particle_core::DEFAULT_MAX_FRAME_CONTACTS
                && emitter.max_frame_contacts != particle_core::UNLIMITED_FRAME_CONTACTS
            {
                return Err(format!(
                    "custom frame contact limits are not implemented for emitter '{}'",
                    emitter.name
                ));
            }
            if emitter.wormholes.iter().any(|w| {
                w.enabled && (w.a.shape == WormholeShape::Mesh || w.b.shape == WormholeShape::Mesh)
            }) {
                return Err(format!(
                    "mesh wormholes are not supported for emitter '{}'",
                    emitter.name
                ));
            }
        }
        let next = self
            .next_id
            .checked_add(1)
            .ok_or("particle instance IDs exhausted")?;
        let id = ParticleInstanceId(next);
        self.next_id = next;
        self.instances.insert(
            id,
            Instance {
                world: CpuParticleWorld::new(effect.seed),
                node,
                transform,
                paused: false,
                backend,
                generation: 0,
                gpu_step: None,
                gpu_failed: false,
                trail: {
                    let has_trail = effect.emitters.iter().any(|emitter| {
                        emitter
                            .renderers
                            .iter()
                            .any(|renderer| renderer.kind == "trail")
                    });
                    has_trail.then(TrailWorld::new)
                },
                effect: Arc::new(effect),
            },
        );
        Ok(id)
    }

    pub fn set_paused(&mut self, id: ParticleInstanceId, paused: bool) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        if !paused && instance.gpu_failed {
            return Err("GPU particle instance failed; stop it before restarting".into());
        }
        instance.paused = paused;
        Ok(())
    }

    pub fn set_transform(&mut self, id: ParticleInstanceId, transform: Mat4) -> Result<(), String> {
        if !transform.is_finite() {
            return Err("particle transform must be finite".into());
        }
        self.instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?
            .transform = transform;
        Ok(())
    }

    pub fn intensity(&self, id: ParticleInstanceId) -> Result<f32, String> {
        let instance = self.instances.get(&id).ok_or("unknown particle instance")?;
        Ok(instance
            .effect
            .user_params
            .get("Intensity")
            .map_or(1.0, |parameter| parameter.default.clamp(0.0, 3.0)))
    }

    pub fn set_intensity(&mut self, id: ParticleInstanceId, value: f32) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        if !value.is_finite() || !(0.0..=3.0).contains(&value) {
            return Err("particle Intensity must be finite and between 0 and 3".into());
        }
        Arc::make_mut(&mut instance.effect)
            .user_params
            .entry("Intensity".into())
            .or_insert_with(UserParameter::default)
            .default = value;
        Ok(())
    }

    /// FX-21B runtime 通道：读取实例首个 sprite 材质的溶解阈值。
    pub fn dissolve_amount(&self, id: ParticleInstanceId) -> Result<f32, String> {
        self.instances
            .get(&id)
            .ok_or_else(|| "unknown particle instance".to_owned())?
            .effect
            .sprite_dissolve_amount()
            .ok_or_else(|| "particle instance has no sprite renderer".to_owned())
    }

    /// FX-21B runtime 通道：改写实例所有 sprite 材质的溶解参数。
    ///
    /// `edge=None` 保留 RON 里的 `dissolve_edge`。改写走 `Arc::make_mut`，
    /// 下一帧 `gpu_frames()` 送出的 `effect` 即带新材质，GPU draw 在
    /// `encode()` 时重新解析，无需重建 simulator / 重 spawn。
    pub fn set_dissolve(
        &mut self,
        id: ParticleInstanceId,
        amount: f32,
        edge: Option<f32>,
    ) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        Arc::make_mut(&mut instance.effect).set_sprite_dissolve(amount, edge)?;
        Ok(())
    }

    pub fn stop(&mut self, id: ParticleInstanceId) -> Result<(), String> {
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or("unknown particle instance")?;
        instance.generation = instance
            .generation
            .checked_add(1)
            .ok_or("particle instance generation exhausted")?;
        instance.world.clear();
        instance.paused = true;
        instance.gpu_step = None;
        instance.gpu_failed = false;
        Ok(())
    }

    pub fn destroy(&mut self, id: ParticleInstanceId) -> Result<(), String> {
        self.instances
            .remove(&id)
            .ok_or("unknown particle instance")?;
        Ok(())
    }

    /// 当前实例数量（脚本按序号寻址的合法范围上界）。
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// 与 `len` 配套的判空（clippy::len_without_is_empty）。
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// 按序号（创建顺序，0 基）取内部实例 id。
    pub fn id_at(&self, index: u32) -> Option<ParticleInstanceId> {
        self.instances
            .keys()
            .nth(usize::try_from(index).ok()?)
            .copied()
    }

    /// 按序号取实例 id，越界即调用错误（脚本命令槽与 RPC 六条共用的寻址口径）。
    ///
    /// 两边各写一份「序号 → id」的换算，迟早有一边漏改而把命令落到别的实例上；
    /// 序号越界的错误文案也在这里统一，日志里一眼能看出是哪条入口报的。
    pub fn id_by_index(&self, index: u32) -> Result<ParticleInstanceId, String> {
        self.id_at(index)
            .ok_or_else(|| format!("particle index {index} out of range"))
    }

    /// 内部实例 id → 序号（创建顺序）；未知 id 返回 `None`。
    pub fn index_of(&self, id: ParticleInstanceId) -> Option<u32> {
        u32::try_from(self.instances.keys().position(|key| *key == id)?).ok()
    }

    pub(crate) fn remove_attached(&mut self) -> usize {
        let before = self.instances.len();
        self.instances.retain(|_, instance| instance.node.is_none());
        before - self.instances.len()
    }

    pub fn alive_count(&self, id: ParticleInstanceId) -> Result<usize, String> {
        let instance = self.instances.get(&id).ok_or("unknown particle instance")?;
        if instance.backend == ParticleBackend::Wgpu {
            return Err("GPU particle counts are not available without readback".into());
        }
        Ok(instance.world.alive_count())
    }
}

#[cfg(test)]
#[path = "particle_tests.rs"]
mod tests;

// impl 方法组外移，避免单文件超 800 行。
#[path = "particle_query.rs"]
mod particle_query;
