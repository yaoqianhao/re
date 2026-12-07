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

    /// 按序号（创建顺序，0 基）取内部实例 id。
    pub fn id_at(&self, index: u32) -> Option<ParticleInstanceId> {
        self.instances
            .keys()
            .nth(usize::try_from(index).ok()?)
            .copied()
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

    /// 方案 C：从父丝上一帧快照构建 `TrailSourceFrame` 并注入 CPU world。
    ///
    /// - 只处理 `kind == Trail` 的 emitter（其余零迁移，不注入）。
    /// - 快照点是世界空间，CPU 粒子位置是局部空间——按实例 transform 逆变换。
    /// - 父 emitter 无 trail renderer / 快照为空 → 静默跳过（丝还没走过）。
    fn inject_trail_sources(instance: &mut Instance, scene: &Scene) {
        if instance.trail.is_none() {
            return;
        }
        let emitters_with_trail_source: Vec<(String, TrailEmitSettings, usize)> = {
            let effect = &instance.effect;
            let mut out = Vec::new();
            for (child_index, emitter) in effect.emitters.iter().enumerate() {
                if emitter.source.kind != EmitterSourceKind::Trail {
                    continue;
                }
                let Some(settings) = emitter.source.trail.clone() else {
                    continue;
                };
                // validate_effect 已保证父存在；这里再查一次避免运行时下标越界。
                let Some(parent_index) = effect
                    .emitters
                    .iter()
                    .position(|candidate| candidate.id == settings.parent_emitter)
                else {
                    continue;
                };
                out.push((emitter.id.clone(), settings, parent_index));
            }
            out
        };
        if emitters_with_trail_source.is_empty() {
            return;
        }

        // 与 sprites()/trail.update() 同口径的世界变换。
        let transform = match &instance.node {
            Some((node_id, name)) => match scene.get(*node_id) {
                Some(node) if node.name == *name && node.world.is_finite() => {
                    node.world * instance.transform
                }
                _ => instance.transform,
            },
            None => instance.transform,
        };
        let inverse = transform.inverse();

        let mut frames = Vec::new();
        let trail = instance.trail.as_ref().expect("checked above");
        for (child_id, settings, parent_index) in emitters_with_trail_source {
            let parent = &instance.effect.emitters[parent_index];
            // collect_emit_points_for 当前不读 asset；取父丝任一 trail 配置即可。
            let Some(trail_asset) = parent
                .renderers
                .iter()
                .find_map(|renderer| renderer.trail_asset())
            else {
                continue;
            };
            let mut points = trail.collect_emit_points_for(&trail_asset, parent_index);
            if points.is_empty() {
                continue;
            }
            for point in &mut points {
                point.position = inverse.transform_point3(point.position);
            }
            frames.push(TrailSourceFrame {
                parent_emitter: settings.parent_emitter,
                points,
            });
            let _ = child_id;
        }
        if !frames.is_empty() {
            instance.world.set_trail_sources(frames);
        }
    }

    pub fn update(&mut self, scene: &Scene, dt: f32) -> Vec<String> {
        let mut errors = Vec::new();
        for (id, instance) in &mut self.instances {
            if instance.paused {
                continue;
            }
            if instance.node.as_ref().is_some_and(|(id, name)| {
                scene
                    .get(*id)
                    .is_none_or(|node| node.name != *name || !node.world.is_finite())
            }) {
                instance.paused = true;
                errors.push(format!("particle instance {id:?}: attachment node is missing, replaced, or has an invalid transform"));
                continue;
            }
            if !dt.is_finite() || dt < 0.0 {
                instance.paused = true;
                errors.push(format!("particle instance {id:?}: invalid time step {dt}"));
                continue;
            }
            let result = if instance.backend == ParticleBackend::Wgpu {
                if instance.gpu_step.is_some() {
                    instance.paused = true;
                    errors.push(format!(
                        "particle instance {id:?}: previous GPU step has not been submitted"
                    ));
                    continue;
                }
                instance
                    .world
                    .update_with_gpu_tracks(&instance.effect, dt, &[])
            } else {
                // 方案 C：在 CPU world update 之前注入父丝「上一帧快照」。
                // 此刻 instance.trail 仍是上一帧末的状态——新粒子出生在本帧
                // world.update 内，用上一帧丝点可消除「先有子后有父」的循环
                // 依赖（延迟一帧，60fps 下无感）。
                Self::inject_trail_sources(&mut *instance, scene);

                // Mixed 复用 update_with_gpu_tracks：它只在 skip_gpu_particles
                // 分支跳过 GPU emitter 的 CPU 模拟并写 gpu_emitter_schedules，
                // CPU emitter 仍照常推进，因此一次调用同时喂饱两条渲染路径。
                let cpu_update = if instance.backend == ParticleBackend::Mixed {
                    instance.world.update_with_gpu_tracks(&instance.effect, dt, &[])
                } else {
                    instance.world.update(&instance.effect, dt)
                };
                if let Err(error) = cpu_update {
                    instance.paused = true;
                    errors.push(format!("particle instance {id:?}: {error}"));
                    continue;
                }
                // FX-22：拖尾采样（CPU 路径）。世界 update 后粒子状态已定格，
                // 按决策契约（世界空间、双条件采样、死亡即停采样）推进。
                if let Some(trail) = instance.trail.as_mut() {
                    // 与 sprites() 同口径：粒子位置是局部空间，世界采样必须
                    // 乘 node.world × instance.transform（否则轨迹错位到原点）。
                    let transform = match &instance.node {
                        Some((node_id, name)) => match scene.get(*node_id) {
                            Some(node) if node.name == *name && node.world.is_finite() => {
                                node.world * instance.transform
                            }
                            _ => instance.transform,
                        },
                        None => instance.transform,
                    };
                    let mut alive: Vec<(usize, u32, Vec3, f32, [f32; 4])> = Vec::new();
                    for particle in instance.world.particles.iter().filter(|p| p.alive) {
                        let emitter = &instance.effect.emitters[particle.emitter_index];
                        let has_trail = emitter
                            .renderers
                            .iter()
                            .any(|r| r.enabled && r.kind == "trail");
                        if !has_trail {
                            continue;
                        }
                        let world_position = transform.transform_point3(particle.position);
                        alive.push((
                            particle.emitter_index,
                            particle.random_seed,
                            world_position,
                            particle.size,
                            particle.color.to_array(),
                        ));
                    }
                    for emitter in &instance.effect.emitters {
                        for renderer in &emitter.renderers {
                            if let Some(asset) = renderer.trail_asset() {
                                for warning in trail.update(dt, &asset, &alive) {
                                    errors.push(format!("particle instance {id:?}: {warning}"));
                                }
                            }
                        }
                    }
                }
                Ok(())
            };
            if let Err(error) = result {
                instance.paused = true;
                errors.push(format!("particle instance {id:?}: {error}"));
            } else if instance.backend == ParticleBackend::Wgpu
                || instance.backend == ParticleBackend::Mixed
            {
                // Mixed 的 GPU 半边同样需要一帧 dt 才会被 GpuParticlePass 提交。
                instance.gpu_step = Some(dt);
            }
        }
        errors
    }

    /// CPU 粒子 sprite 收集，按 renderer 的 `blend_mode` 分成两个通道桶：
    ///
    /// - 返回值第一项：alpha 混合（`blend_mode == "alpha"`，默认）；
    /// - 返回值第二项：自发光叠加（`blend_mode == "additive"`）——能量丝/火花
    ///   等 HDR 发光体，相邻 sprite 光晕相互融合成连续介质并把亮度送进 bloom。
    pub fn sprites(&self, scene: &Scene) -> (Vec<ParticleSprite>, Vec<ParticleSprite>) {
        let mut sprites = Vec::new();
        let mut additive_sprites = Vec::new();
        for instance in self.instances.values() {
            if instance.backend == ParticleBackend::Wgpu {
                continue;
            }
            let transform = match &instance.node {
                Some((id, name)) => match scene.get(*id) {
                    Some(node) if node.name == *name && node.world.is_finite() => {
                        node.world * instance.transform
                    }
                    None => continue,
                    Some(_) => continue,
                },
                None => instance.transform,
            };
            let scale = transform
                .x_axis
                .truncate()
                .length()
                .max(transform.y_axis.truncate().length())
                .max(transform.z_axis.truncate().length());
            for particle in instance.world.particles.iter().filter(|p| p.alive) {
                let emitter = &instance.effect.emitters[particle.emitter_index];
                // FX-22 纯拖尾：trail renderer 打开 trail_only 后，本 emitter 的
                // 粒子本体（贴图 sprite 光点）不再进 sprite 通道；拖尾样本仍照常收集。
                if emitter.hides_particle_body() {
                    continue;
                }
                for renderer in emitter
                    .renderers
                    .iter()
                    .filter(|r| r.enabled && r.kind == "sprite")
                {
                    // CPU sprite 贴图路径：带 sprite_material.texture_path 的
                    // renderer 由 textured_sprite_groups() 单独收集，避免重复绘制。
                    if instance
                        .effect
                        .resolve_material(renderer)
                        .texture_path
                        .is_some()
                    {
                        continue;
                    }
                    let sprite = ParticleSprite {
                        position: transform.transform_point3(particle.position).to_array(),
                        size: particle.size * renderer.size_multiplier * scale,
                        color: particle.color.to_array(),
                        stretch: [0.0, 0.0, 0.0, 0.0],
                    };
                    if renderer.blend_mode.eq_ignore_ascii_case("additive") {
                        additive_sprites.push(sprite);
                    } else {
                        sprites.push(sprite);
                    }
                }
            }
            // FX-22：拖尾 sprite（CPU 路径，kind=="trail" 独立渲染器）。样本已在
            // update 时按世界空间采样、age 曲线调制（头宽尾细、尾端 alpha→0），
            // 这里直接转通道。
            if let Some(trail) = instance.trail.as_ref() {
                for emitter in &instance.effect.emitters {
                    for renderer in &emitter.renderers {
                        let Some(asset) = renderer.trail_asset() else {
                            continue;
                        };
                        // 方案 C：启用 ribbon 的 trail 由 ribbon_meshes() 单独收集，
                        // 这里跳过胶囊 sprite，避免同一轨迹被画两遍。
                        if renderer.trail_ribbon {
                            continue;
                        }
                        let additive =
                            renderer.blend_mode.eq_ignore_ascii_case("additive");
                        for (position, size, color, direction) in trail
                            .collect_sprites(&asset, |(_, seed)| {
                                // 每粒子相位偏移：random_seed 归一化到 0..1
                                // （黄金比例常数打散种子相关性）。
                                (seed as f32 * 0.618_034_0) % 1.0
                            })
                        {
                            let stretched_size = size * renderer.size_multiplier * scale;
                            // 段长系数：复粗后（width_curve ~1.0~1.3）单段约 0.15 世界单位，
                            // 6× 保证搭接（配合 shader 端部衰减 1.6 成连续发光丝带）。
                            // 方向为 ZERO（静止首样本）时长度 0，退化回圆片。
                            let segment_length = if direction != glam::Vec3::ZERO {
                                stretched_size * 6.0
                            } else {
                                0.0
                            };
                            let sprite = ParticleSprite {
                                position: position.to_array(),
                                size: stretched_size,
                                color,
                                stretch: [
                                    direction.x,
                                    direction.y,
                                    direction.z,
                                    segment_length,
                                ],
                            };
                            if additive {
                                additive_sprites.push(sprite);
                            } else {
                                sprites.push(sprite);
                            }
                        }
                    }
                }
            }
        }
        (sprites, additive_sprites)
    }

    /// CPU sprite 贴图路径：收集所有带 `sprite_material.texture_path` 的
    /// CPU sprite，按贴图路径分组。每组内 alpha/additive 分桶，材质 tint
    /// 直接乘进粒子颜色，使引擎 shader 的 `color × texel` 与 GPU 软雾口径一致。
    ///
    /// 与 `sprites()` 互斥：带贴图的 renderer 已在该方法里跳过；两者并集
    /// 恰为旧 `sprites()` 的全集，因此无贴图资产逐位不变。
    pub fn textured_sprite_groups(&self, scene: &Scene) -> Vec<TexturedSpriteGroup> {
        let mut groups: BTreeMap<String, TexturedSpriteGroup> = BTreeMap::new();
        for instance in self.instances.values() {
            if instance.backend == ParticleBackend::Wgpu {
                continue;
            }
            let transform = match &instance.node {
                Some((id, name)) => match scene.get(*id) {
                    Some(node) if node.name == *name && node.world.is_finite() => {
                        node.world * instance.transform
                    }
                    _ => continue,
                },
                None => instance.transform,
            };
            let scale = transform
                .x_axis
                .truncate()
                .length()
                .max(transform.y_axis.truncate().length())
                .max(transform.z_axis.truncate().length());
            for particle in instance.world.particles.iter().filter(|p| p.alive) {
                let emitter = &instance.effect.emitters[particle.emitter_index];
                if emitter.hides_particle_body() {
                    continue;
                }
                for renderer in emitter
                    .renderers
                    .iter()
                    .filter(|r| r.enabled && r.kind == "sprite")
                {
                    let material = instance.effect.resolve_material(renderer);
                    let Some(texture_path) = material.texture_path.as_deref() else {
                        continue;
                    };
                    let mut color = particle.color.to_array();
                    // 与 GPU 软雾同一口径：RGB 乘 emissive_intensity，
                    // alpha 只走 tint.a + 贴图 alpha（不在 shader 里重复放大）。
                    let emissive = material.emissive_intensity.max(0.0);
                    for channel in 0..3 {
                        color[channel] *= material.tint[channel] * emissive;
                    }
                    color[3] *= material.tint[3];
                    let sprite = ParticleSprite {
                        position: transform.transform_point3(particle.position).to_array(),
                        size: particle.size * renderer.size_multiplier * scale,
                        color,
                        stretch: [0.0, 0.0, 0.0, 0.0],
                    };
                    let group = groups.entry(texture_path.to_owned()).or_insert_with(|| {
                        TexturedSpriteGroup {
                            texture_path: texture_path.to_owned(),
                            alpha: Vec::new(),
                            additive: Vec::new(),
                        }
                    });
                    if material.blend_mode.eq_ignore_ascii_case("additive") {
                        group.additive.push(sprite);
                    } else {
                        group.alpha.push(sprite);
                    }
                }
            }
        }
        groups.into_values().collect()
    }

    /// 方案 C：收集所有启用 `trail_ribbon` 的 trail renderer，构建连续三角带。
    ///
    /// 返回 `(顶点, 索引)`；索引已按本帧所有 ribbon 的累计顶点基数偏移。
    /// 顶点颜色/半宽来自 core 的 `collect_ribbons`（与 sprite 路径同源调制），
    /// 世界位置已经过实例 transform（与 sprite 路径同口径）。缺省无 ribbon
    /// 时返回空集合——渲染侧不建 pass、不 draw，零迁移。
    pub fn ribbon_meshes(&self, scene: &Scene) -> (Vec<RibbonVertex>, Vec<u32>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for instance in self.instances.values() {
            let transform = match &instance.node {
                Some((node_id, name)) => scene
                    .get(*node_id)
                    .filter(|node| node.name == *name && node.world.is_finite())
                    .map(|node| node.world),
                None => Some(Mat4::IDENTITY),
            };
            let Some(transform) = transform else {
                continue;
            };
            let scale = transform
                .x_axis
                .truncate()
                .length()
                .max(transform.y_axis.truncate().length())
                .max(transform.z_axis.truncate().length());
            let Some(trail) = instance.trail.as_ref() else {
                continue;
            };
            for emitter in &instance.effect.emitters {
                for renderer in &emitter.renderers {
                    if !renderer.trail_ribbon {
                        continue;
                    }
                    let Some(asset) = renderer.trail_asset() else {
                        continue;
                    };
                    let width_scale = renderer.size_multiplier * scale;
                    let ribbons = trail.collect_ribbons(&asset, |(_, seed)| {
                        (seed as f32 * 0.618_034_0) % 1.0
                    });
                    for points in ribbons {
                        let base = vertices.len() as u32;
                        let mesh: RibbonMesh = build_ribbon_mesh(&points, base);
                        if mesh.vertices.is_empty() {
                            continue;
                        }
                        // ribbon 采样点在 trail 世界空间；按实例 transform 变到世界。
                        let mut world_points = Vec::with_capacity(points.len());
                        for p in mesh.vertices {
                            let world = transform.transform_point3(Vec3::new(
                                p.position_size[0],
                                p.position_size[1],
                                p.position_size[2],
                            ));
                            let mut wp = p;
                            wp.position_size[0] = world.x;
                            wp.position_size[1] = world.y;
                            wp.position_size[2] = world.z;
                            wp.position_size[3] = p.position_size[3] * width_scale;
                            world_points.push(wp);
                        }
                        vertices.extend_from_slice(&world_points);
                        indices.extend_from_slice(&mesh.indices);
                    }
                }
            }
        }
        (vertices, indices)
    }

    pub(crate) fn gpu_frames(
        &mut self,
        scene: &Scene,
    ) -> Vec<r3e_render::gpu_particle::GpuParticleFrame> {
        self.instances
            .iter_mut()
            .filter_map(|(id, instance)| {
                if !matches!(
                    instance.backend,
                    ParticleBackend::Wgpu | ParticleBackend::Mixed
                ) || instance.gpu_failed
                {
                    return None;
                }
                let node_transform = match &instance.node {
                    Some((node_id, name)) => scene
                        .get(*node_id)
                        .filter(|node| node.name == *name && node.world.is_finite())
                        .map(|node| node.world),
                    None => Some(Mat4::IDENTITY),
                };
                // 只为 GPU track 的 emitter 构造 schedule：混合 effect 里
                // CPU emitter 的索引不能进 schedule，否则 GPU config 构建会
                // 以 "GPU schedule references CPU emitter" 拒绝整个帧。
                // 全 GPU effect 下这里等价于旧的按索引补零逻辑（向后兼容）。
                let schedules: Vec<GpuEmitterSchedule> = (0..instance.effect.emitters.len())
                    .filter(|&index| {
                        instance.effect.emitters[index].track == EmitterTrack::Gpu
                    })
                    .map(|emitter_index| {
                        instance
                            .world
                            .gpu_emitter_schedules
                            .iter()
                            .find(|schedule| schedule.emitter_index == emitter_index)
                            .cloned()
                            .unwrap_or(GpuEmitterSchedule {
                                emitter_index,
                                rate: 0.0,
                                burst_count: 0,
                            })
                    })
                    .collect();
                Some(r3e_render::gpu_particle::GpuParticleFrame {
                    id: id.0,
                    generation: instance.generation,
                    effect: Arc::clone(&instance.effect),
                    schedules,
                    dt: instance.gpu_step.take(),
                    time: scene.time,
                    transform: node_transform.unwrap_or(Mat4::IDENTITY) * instance.transform,
                    visible: node_transform.is_some(),
                })
            })
            .collect()
    }

    pub(crate) fn report_gpu_error(&mut self, id: u64, error: &str) {
        if let Some(instance) = self.instances.get_mut(&ParticleInstanceId(id)) {
            instance.paused = true;
            instance.gpu_failed = true;
        }
        log::error!("GPU particle instance {id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use particle_core::{EmitterAsset, EmitterTrack, ModuleAsset, ModuleStage};
    use std::path::PathBuf;

    struct EffectFile(PathBuf);

    impl EffectFile {
        fn save(effect: &EffectAsset) -> Self {
            // Scratch dir under the cargo target directory: the system Temp
            // folder can be restricted for the GNU-linked test executables on
            // this machine (os error 5 on create/write), while the target
            // directory is always writable and cleaned by `cargo clean`.
            // CARGO_TARGET_TMPDIR is only set for integration tests, so fall
            // back to the manifest-relative target path for lib tests.
            let base = std::env::var("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
                .join("r3e-test-tmp");
            std::fs::create_dir_all(&base).expect("create target scratch dir");
            let directory = base.join(format!(
                "r3e-particle-{}-{}",
                std::process::id(),
                effect.emitters[0].id
            ));
            std::fs::create_dir(&directory)
                .unwrap_or_else(|error| panic!("cannot create {}: {error}", directory.display()));
            let path = directory.join("effect.ron");
            particle_core::save_effect(&path, effect).unwrap();
            Self(path)
        }
    }

    impl Drop for EffectFile {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_file(&self.0) {
                eprintln!("could not remove test effect {}: {error}", self.0.display());
            }
            if let Some(directory) = self.0.parent() {
                if let Err(error) = std::fs::remove_dir(directory) {
                    eprintln!(
                        "could not remove test directory {}: {error}",
                        directory.display()
                    );
                }
            }
        }
    }

    #[test]
    fn editor_export_loads_and_runs_multiple_emitters() {
        let mut effect = EffectAsset::default();
        let mut cpu_emitter = EmitterAsset::default();
        cpu_emitter.track = EmitterTrack::Cpu;
        cpu_emitter.initial_color = [0.2, 0.4, 0.6, 1.0];
        effect.emitters.push(cpu_emitter);
        for emitter in &mut effect.emitters {
            emitter.modules[0].parameters.insert("rate".into(), 10.0);
            emitter.modules[1].parameters.insert("speed".into(), 0.0);
        }
        effect.emitters[0].modules.push(ModuleAsset {
            id: "size_over_life".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: Some("life_fade".into()),
            color_gradient: None,
            curve_is_absolute: true,
            force_region: None,
        });
        effect.emitters[0].renderers[0].size_multiplier = 2.0;
        let file = EffectFile::save(&effect);

        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let id = particles
            .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 2);
        let sprites = (particles.sprites(&scene).0);
        assert_eq!(sprites.len(), 2);
        assert!((sprites[0].position[0] - 1.0).abs() < 1e-5);
        assert!((sprites[0].size - 1.9).abs() < 1e-5);
        assert!((sprites[1].color[0] - 0.2).abs() < 1e-5);
    }

    #[test]
    fn editor_export_reports_unsupported_features_and_file_errors() {
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "size_over_life".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: Some("life_fade".into()),
            color_gradient: None,
            curve_is_absolute: true,
            force_region: None,
        });
        effect.emitters[0].modules.push(ModuleAsset {
            id: "emitter_state".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: Default::default(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let error = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap_err();
        assert!(error.contains("emitter_state"));
        assert!(error.contains(&file.0.display().to_string()));
        assert!(particles.instances.is_empty());

        effect.emitters[0].modules.last_mut().unwrap().enabled = false;
        particle_core::save_effect(&file.0, &effect).unwrap();
        let id = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap();
        particles.destroy(id).unwrap();

        let text = std::fs::read_to_string(&file.0).unwrap();
        assert!(text.contains("\"life_fade\":"));
        let text = text.replacen("\"life_fade\":", "\"removed_curve\":", 1);
        std::fs::write(&file.0, text).unwrap();
        let error = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap_err();
        assert!(error.contains("unknown curve 'life_fade'"));
        assert!(error.contains(&file.0.display().to_string()));
        assert!(particles.instances.is_empty());

        std::fs::write(&file.0, "not a valid RON effect").unwrap();
        let error = particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap_err();
        assert!(error.contains(&file.0.display().to_string()));
        assert!(particles.instances.is_empty());
    }

    #[test]
    fn instances_advance_pause_transform_and_destroy() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .modules
            .iter_mut()
            .find(|m| m.id == "spawn_rate")
            .unwrap()
            .parameters
            .insert("rate".into(), 10.0);
        let id = particles
            .spawn_effect(effect, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 1);
        let before = (particles.sprites(&scene).0);
        assert_eq!(before.len(), 1);
        assert!(before[0].position[0] > 0.9);
        particles.set_paused(id, true).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!((particles.sprites(&scene).0), before);
        particles
            .set_transform(id, Mat4::from_translation(Vec3::X * 2.0))
            .unwrap();
        assert!(
            ((particles.sprites(&scene).0)[0].position[0] - before[0].position[0] - 1.0).abs() < 1e-5
        );
        particles.stop(id).unwrap();
        assert_eq!(particles.alive_count(id).unwrap(), 0);
        particles.set_paused(id, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 1);
        particles.destroy(id).unwrap();
        assert!((particles.sprites(&scene).0).is_empty());
        assert!(particles.alive_count(id).is_err());
    }

    #[test]
    fn intensity_is_independent_per_instance_and_controls_emission() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules[0]
            .parameters
            .insert("rate".into(), 10.0);
        let first = particles
            .spawn_effect(effect.clone(), &scene, None, Mat4::IDENTITY)
            .unwrap();
        let second = particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .unwrap();

        particles.set_intensity(first, 0.0).unwrap();
        particles.set_intensity(second, 2.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(first).unwrap(), 0);
        assert_eq!(particles.alive_count(second).unwrap(), 2);

        particles.set_intensity(first, 1.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(first).unwrap(), 1);
        assert_eq!(particles.alive_count(second).unwrap(), 4);
        assert_eq!(particles.intensity(second).unwrap(), 2.0);
        particles.stop(first).unwrap();
        particles.set_paused(first, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(first).unwrap(), 1);
    }

    #[test]
    fn intensity_rejects_invalid_values_without_changing_instance() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.user_params.remove("Intensity");
        let id = particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(particles.intensity(id).unwrap(), 1.0);
        for value in [f32::NAN, f32::INFINITY, -0.1, 3.1] {
            assert!(particles.set_intensity(id, value).is_err());
            assert_eq!(particles.intensity(id).unwrap(), 1.0);
        }
        particles.set_intensity(id, 3.0).unwrap();
        assert_eq!(particles.intensity(id).unwrap(), 3.0);
        particles.destroy(id).unwrap();
        assert!(particles.set_intensity(id, 1.0).is_err());
        assert!(particles.intensity(id).is_err());

        let mut invalid = EffectAsset::default();
        invalid.user_params.get_mut("Intensity").unwrap().default = f32::NAN;
        assert!(particles
            .spawn_effect(invalid, &scene, None, Mat4::IDENTITY)
            .unwrap_err()
            .contains("Intensity"));
    }

    #[test]
    fn intensity_does_not_change_one_shot_bursts() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: [("count".into(), 3.0)].into(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let id = particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .unwrap();
        particles.set_intensity(id, 0.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 3);
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 3);
    }

    #[test]
    fn dissolve_amount_runtime_channel_updates_next_gpu_frame() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].renderers[0].sprite_material = Some(particle_core::MaterialAsset {
            dissolve_amount: 0.0,
            dissolve_edge: 0.2,
            ..Default::default()
        });
        let id = particles
            .spawn_effect_with_backend(
                effect,
                &scene,
                None,
                Mat4::IDENTITY,
                ParticleBackend::Wgpu,
            )
            .unwrap();
        assert_eq!(particles.dissolve_amount(id).unwrap(), 0.0);

        particles.set_dissolve(id, 0.6, None).unwrap();
        let frames = particles.gpu_frames(&scene);
        let material = frames[0].effect.resolve_material(&frames[0].effect.emitters[0].renderers[0]);
        assert_eq!(material.dissolve_amount, 0.6);
        // edge=None 不动过渡带。
        assert_eq!(material.dissolve_edge, 0.2);

        particles.set_dissolve(id, 0.8, Some(0.05)).unwrap();
        let frames = particles.gpu_frames(&scene);
        let material = frames[0].effect.resolve_material(&frames[0].effect.emitters[0].renderers[0]);
        assert_eq!(material.dissolve_amount, 0.8);
        assert_eq!(material.dissolve_edge, 0.05);

        for (amount, edge) in [(f32::NAN, None), (1.1, None), (0.5, Some(-1.0))] {
            assert!(particles.set_dissolve(id, amount, edge).is_err());
        }
        assert_eq!(particles.dissolve_amount(id).unwrap(), 0.8);
        particles.destroy(id).unwrap();
        assert!(particles.set_dissolve(id, 0.3, None).is_err());
    }

    #[test]
    fn gpu_backend_uses_all_tracks_and_preserves_instance_lifecycle() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let mut effect = EffectAsset::default();
        let mut second = EmitterAsset::default();
        second.track = EmitterTrack::Cpu;
        effect.emitters.push(second);
        let id = particles
            .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
            .unwrap();
        assert!(particles.alive_count(id).unwrap_err().contains("GPU"));
        let initial = particles.gpu_frames(&scene);
        assert!(initial[0]
            .effect
            .emitters
            .iter()
            .all(|e| e.track == EmitterTrack::Gpu));
        assert!(initial[0].dt.is_none());
        assert_eq!(initial[0].schedules.len(), 2);
        particles.set_intensity(id, 2.0).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        let frame = particles.gpu_frames(&scene);
        assert_eq!(frame[0].dt, Some(0.1));
        assert_eq!(frame[0].schedules[0].rate, 300.0);
        assert_eq!(frame[0].schedules[1].rate, 300.0);
        particles.set_paused(id, true).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert!(particles.gpu_frames(&scene)[0].dt.is_none());
        particles.stop(id).unwrap();
        assert_eq!(particles.gpu_frames(&scene)[0].generation, 1);
        particles.set_paused(id, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.gpu_frames(&scene)[0].dt, Some(0.1));
        particles.report_gpu_error(id.0, "test failure");
        assert!(particles.gpu_frames(&scene).is_empty());
        assert!(particles.set_paused(id, false).is_err());
        particles.stop(id).unwrap();
        particles.set_paused(id, false).unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        assert_eq!(particles.gpu_frames(&scene)[0].generation, 2);
        particles.destroy(id).unwrap();
        assert!(particles.gpu_frames(&scene).is_empty());
    }

    #[test]
    fn gpu_backend_rejects_unsupported_collision_without_affecting_cpu() {
        let scene = Scene::default();
        let mut effect = EffectAsset::default();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "collision".into(),
            enabled: true,
            stage: ModuleStage::ParticleUpdate,
            parameters: Default::default(),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        let mut particles = ParticleSystem::default();
        assert!(particles
            .spawn_effect(effect.clone(), &scene, None, Mat4::IDENTITY)
            .is_ok());
        let error = particles
            .spawn_effect_with_backend(effect, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
            .unwrap_err();
        assert!(error.contains("collision"));
    }

    #[test]
    fn rejects_missing_attachment_and_mesh_source() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        assert!(particles
            .spawn_effect(
                EffectAsset::default(),
                &scene,
                Some(u64::MAX),
                Mat4::IDENTITY
            )
            .is_err());
        let mut effect = EffectAsset::default();
        effect.emitters[0].source.mesh_path = Some("missing.obj".into());
        assert!(particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .is_err());
    }

    #[test]
    fn attached_particles_follow_node_and_report_removal() {
        let mut scene = Scene::default();
        let node = scene
            .spawn(r3e_core::ObjectDesc {
                name: "emitter".into(),
                position: Some([5.0, 0.0, 0.0]),
                ..Default::default()
            })
            .unwrap();
        scene.update_world_transforms();
        let mut effect = EffectAsset::default();
        effect.emitters[0]
            .modules
            .iter_mut()
            .find(|m| m.id == "spawn_rate")
            .unwrap()
            .parameters
            .insert("rate".into(), 10.0);
        let mut particles = ParticleSystem::default();
        let id = particles
            .spawn_effect(effect, &scene, Some(node), Mat4::IDENTITY)
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());
        let before = (particles.sprites(&scene).0)[0].position;
        scene.get_mut(node).unwrap().transform.position.x += 3.0;
        scene.update_world_transforms();
        let after = (particles.sprites(&scene).0)[0].position;
        assert!((after[0] - before[0] - 3.0).abs() < 1e-5);
        scene.despawn_id(node);
        assert_eq!(particles.update(&scene, 0.1).len(), 1);
        assert!((particles.sprites(&scene).0).is_empty());
        assert_eq!(particles.alive_count(id).unwrap(), 1);
    }

    // ---------------- FX-22 单粒子拖尾（决策见 docs/FX22_TRAIL_DECISIONS.md） ----------------

    fn trail_effect(lifetime: f32, max_samples: usize) -> EffectAsset {
        let mut effect = EffectAsset::default();
        // EffectAsset::default() 自带 2 个 emitter（第二个 rate 缺省 150）——
        // 拖尾测试只留一个可控 emitter。
        effect.emitters.clear();
        let mut emitter = EmitterAsset::default();
        emitter.track = EmitterTrack::Cpu;
        emitter.initial_color = [1.0, 0.4, 0.85, 1.0];
        effect.emitters.push(emitter);
        for module in &mut effect.emitters[0].modules {
            module.parameters.insert("rate".into(), 0.0);
            module.parameters.insert("speed".into(), 0.0);
            module.parameters.insert("life".into(), 100.0);
        }
        // 单粒子：一次性 burst 1 个（delay 0 首帧即出生），之后 rate=0 不再发。
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".into(),
            enabled: true,
            stage: ModuleStage::EmitterUpdate,
            parameters: std::collections::BTreeMap::from([("count".into(), 1.0)]),
            curve: None,
            color_gradient: None,
            curve_is_absolute: false,
            force_region: None,
        });
        // 拖尾是独立 renderer kind（FX-22 新格式）：默认 renderer 是 sprite
        // 本体，另加一个 kind=="trail" 的 renderer 承载拖尾配置。
        effect.emitters[0].renderers.push({
            let mut trail_renderer = particle_core::RendererAsset::default();
            trail_renderer.kind = "trail".to_owned();
            trail_renderer.trail_lifetime = lifetime;
            trail_renderer.trail_max_samples = max_samples;
            // 时间条件放到极小（validate 要求 >0）：测试里每帧都记样本，
            // 确定性由固定 dt 保证。
            trail_renderer.trail_sample_interval = 1e-6;
            trail_renderer.trail_min_distance = 0.0;
            trail_renderer
        });
        effect
    }

    #[test]
    fn trail_sprites_accumulate_then_saturate_at_the_budget() {
        let effect = trail_effect(1.0, 8);
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let _id = particles
            .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();

        particles.update(&scene, 0.1);
        let base = (particles.sprites(&scene).0).len();
        assert!(base >= 1, "粒子本体应至少 1 个 sprite");

        // 稳态：lifetime 1.0 / dt 0.1 → 每条轨迹最多 ~10 个活样本，
        // 推远超 lifetime 后 sprite 数应饱和（环形覆盖 + 到期回收平衡）。
        let mut saturated = 0;
        for _ in 0..40 {
            particles.update(&scene, 0.1);
            saturated = (particles.sprites(&scene).0).len();
        }
        assert!(
            saturated > base,
            "拖尾应贡献额外 sprite: {saturated} vs 本体 {base}"
        );
        // 预算上界：本体 + 轨迹样本不超 max_samples + 1（本体粒子 1 个）。
        assert!(
            saturated <= base + 8 + 2,
            "拖尾样本应受 max_samples 预算约束: {saturated}"
        );
    }

    #[test]
    fn trail_only_hides_body_but_keeps_trail_samples() {
        let normal = trail_effect(1.0, 8);
        let mut pure = trail_effect(1.0, 8);
        pure.emitters[0].renderers[1].trail_only = true;

        let scene = Scene::default();
        let mut sprite_count = |effect: &EffectAsset| -> usize {
            let file = EffectFile::save(effect);
            let mut particles = ParticleSystem::default();
            let _id = particles
                .spawn(
                    &file.0,
                    &scene,
                    None,
                    Mat4::from_translation(Vec3::X),
                )
                .unwrap();
            particles.update(&scene, 0.1);
            (particles.sprites(&scene).0).len()
        };

        let with_body = sprite_count(&normal);
        let trail_only = sprite_count(&pure);
        assert_eq!(
            with_body - trail_only,
            1,
            "trail_only 只应少一个粒子本体 sprite，拖尾样本必须保留: {with_body} vs {trail_only}"
        );
        assert!(trail_only > 0, "纯拖尾仍应有轨迹样本");
    }

    #[test]
    fn vortex_bends_velocity_tangentially() {
        // 物理结论固化：vortex 是纯切向力，只拐弯速度方向、不提供向心
        // 分量——单靠它无法维持圆轨道（FX-22 人眼验证结论）。圆周观感
        // 由源运动保证，此测试只断言"速度方向确实被拐弯"。
        use particle_core::{ModuleAsset, ModuleStage};
        use particle_runtime::CpuParticleWorld;

        let mut effect = trail_effect(8.0, 128);
        // 弱化拖尾干扰，专注 vortex：移除 trail renderer。
        effect.emitters[0]
            .renderers
            .retain(|renderer| renderer.kind != "trail");
        effect.emitters[0].modules.clear();
        effect.emitters[0].modules.push(ModuleAsset {
            id: "spawn_burst".into(), enabled: true, stage: ModuleStage::EmitterUpdate,
            parameters: [("count".into(), 1.0)].into_iter().collect(),
            curve: None, color_gradient: None, curve_is_absolute: false, force_region: None,
        });
        effect.emitters[0].modules.push(ModuleAsset {
            id: "initialize_particle".into(), enabled: true, stage: ModuleStage::ParticleSpawn,
            parameters: [
                ("speed".into(), 1.1f32), ("life".into(), 8.0),
                ("direction_x".into(), 1.0), ("direction_y".into(), 0.0), ("direction_z".into(), 0.0),
                ("cone_angle".into(), 0.0),
            ].into_iter().collect(),
            curve: None, color_gradient: None, curve_is_absolute: false, force_region: None,
        });
        effect.emitters[0].modules.push(ModuleAsset {
            id: "vortex".into(), enabled: true, stage: ModuleStage::ParticleUpdate,
            parameters: [
                ("center_x".into(), 0.0f32), ("center_y".into(), 1.4), ("center_z".into(), 0.0),
                ("axis_x".into(), 0.0), ("axis_y".into(), 1.0), ("axis_z".into(), 0.0),
                ("strength".into(), 6.5), ("radius".into(), 4.0),
            ].into_iter().collect(),
            curve: None, color_gradient: None, curve_is_absolute: false, force_region: None,
        });
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let id = particles.spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::new(0.0, 1.4, 0.0))).unwrap();
        particles.update(&scene, 1.0 / 60.0);
        let before = particles.alive_count(id).unwrap();
        // 记录初始速度方向（用两个连续帧的位置差近似）
        particles.update(&scene, 1.0 / 60.0);
        let p_a = (particles.sprites(&scene).0)[0].position;
        particles.update(&scene, 1.0 / 60.0);
        let p_b = (particles.sprites(&scene).0)[0].position;
        for _ in 0..60 {
            particles.update(&scene, 1.0 / 60.0);
        }
        let p_c = (particles.sprites(&scene).0)[0].position;
        let dx1 = p_b[0] - p_a[0];
        let dz1 = p_b[2] - p_a[2];
        let dx2 = p_c[0] - p_a[0];
        let dz2 = p_c[2] - p_a[2];
        println!("[vortex-diag] alive={before} early_dir=({dx1:.3},{dz1:.3}) late_dir=({dx2:.3},{dz2:.3})");
        let turned = (dx1 * dz2 - dz1 * dx2).abs() > 0.01;
        assert!(turned, "vortex 应拐弯速度方向（切向力生效）");
    }

    #[test]
    fn trail_is_frozen_while_paused_and_gone_after_destroy() {
        let effect = trail_effect(5.0, 64);
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let id = particles
            .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        particles.update(&scene, 0.1);
        particles.update(&scene, 0.1);
        let frozen = (particles.sprites(&scene).0).len();

        // 实例暂停：轨迹完全静止（样本数不变）。
        particles.set_paused(id, true).unwrap();
        assert_eq!((particles.sprites(&scene).0).len(), frozen, "暂停时轨迹静止");

        // 实例销毁：轨迹立即消失（决策 §3）。
        particles.destroy(id).unwrap();
        assert!(
            (particles.sprites(&scene).0).is_empty(),
            "销毁实例后轨迹随实例消失"
        );
    }

    #[test]
    fn trail_on_gpu_backend_is_rejected_explicitly() {
        let mut effect = trail_effect(1.0, 64);
        effect.emitters[0].track = EmitterTrack::Gpu;
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        let error = particles
            .spawn_with_backend(&file.0, &scene, None, Mat4::IDENTITY, ParticleBackend::Wgpu)
            .unwrap_err();
        assert!(
            error.contains("trail"),
            "GPU + 拖尾应显式报错（不静默忽略）: {error}"
        );
    }

    #[test]
    fn mixed_backend_runs_cpu_trails_and_gpu_schedules_together() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();

        // CPU 丝层：burst 1 个粒子 + trail renderer。
        let mut effect = trail_effect(4.0, 64);
        effect.emitters[0].track = EmitterTrack::Cpu;

        // GPU 雾层：只有 sprite renderer，track = Gpu。
        let mut fog = EmitterAsset::default();
        fog.id = "fog".to_owned();
        fog.name = "Fog".to_owned();
        fog.track = EmitterTrack::Gpu;
        fog.capacity = 64;
        fog.modules
            .iter_mut()
            .find(|module| module.id == "spawn_rate")
            .unwrap()
            .parameters
            .insert("rate".into(), 12.0);
        fog.renderers.retain(|renderer| renderer.kind == "sprite");
        effect.emitters.push(fog);

        let id = particles
            .spawn_effect_with_backend(
                effect,
                &scene,
                None,
                Mat4::IDENTITY,
                ParticleBackend::Mixed,
            )
            .unwrap();
        assert!(particles.update(&scene, 0.1).is_empty());

        // CPU 半边：本体 + trail 样本都进入 sprite 通道，alive_count 可读。
        assert_eq!(particles.alive_count(id).unwrap(), 1);
        let (alpha, additive) = particles.sprites(&scene);
        assert!(
            alpha.len() + additive.len() >= 2,
            "CPU 丝层应同时产出本体与 trail sprite"
        );

        // GPU 半边：帧产出，schedule 只含 GPU emitter 并带上真实 rate。
        let frames = particles.gpu_frames(&scene);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].schedules.len(), 1);
        assert_eq!(frames[0].schedules[0].emitter_index, 1);
        assert_eq!(frames[0].schedules[0].rate, 12.0);
        assert_eq!(frames[0].dt, Some(0.1));
    }

    // ---- 方案 C：连续 ribbon 收集 ----

    #[test]
    fn ribbon_meshes_are_empty_by_default_zero_migration() {
        let effect = trail_effect(1.0, 8);
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        particles
            .spawn(&file.0, &scene, None, Mat4::from_translation(Vec3::X))
            .unwrap();
        particles.update(&scene, 0.1);
        let (vertices, indices) = particles.ribbon_meshes(&scene);
        assert!(
            vertices.is_empty() && indices.is_empty(),
            "trail_ribbon 缺省 false 时不得产出任何 ribbon 数据"
        );
    }

    #[test]
    fn ribbon_meshes_replace_capsule_sprites_when_enabled() {
        // 关闭时：胶囊 sprite 正常产出、无 ribbon。
        let effect = trail_effect(1.0, 8);
        let file = EffectFile::save(&effect);
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();
        particles
            .spawn(&file.0, &scene, None, Mat4::IDENTITY)
            .unwrap();
        for _ in 0..6 {
            particles.update(&scene, 0.05);
        }
        let (sprites_before, _) = particles.sprites(&scene);
        assert!(!sprites_before.is_empty(), "胶囊路径应先有轨迹样本");
        assert!(
            particles.ribbon_meshes(&scene).0.is_empty(),
            "关闭时无 ribbon"
        );

        // 启用 ribbon：重新 spawn 一份带 trail_ribbon 的 effect。
        let mut rib_effect = effect;
        rib_effect.emitters[0]
            .renderers
            .last_mut()
            .unwrap()
            .trail_ribbon = true;
        rib_effect.emitters[0].id = "ribbon-emitter".to_owned();
        let file2 = EffectFile::save(&rib_effect);
        let mut particles2 = ParticleSystem::default();
        particles2
            .spawn(&file2.0, &scene, None, Mat4::IDENTITY)
            .unwrap();
        for _ in 0..6 {
            particles2.update(&scene, 0.05);
        }
        let (vertices, indices) = particles2.ribbon_meshes(&scene);
        assert!(
            !vertices.is_empty() && !indices.is_empty(),
            "启用后应产出 ribbon 顶点/索引"
        );
        assert_eq!(indices.len() % 6, 0, "每段 ribbon 6 个索引（2 三角形）");
        assert!(
            indices.iter().copied().max().unwrap() < vertices.len() as u32,
            "索引不得越界"
        );
        let (sprites_after, _) = particles2.sprites(&scene);
        assert!(
            sprites_after.len() < sprites_before.len(),
            "启用 ribbon 后 trail 样本不再产出胶囊 sprite，只剩本体: {} vs {}",
            sprites_after.len(),
            sprites_before.len()
        );
    }


    // ---- 方案 C：emit_from_trail 桥接 ----

    #[test]
    fn emit_from_trail_spawns_child_on_parent_trail_point() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();

        let mut effect = trail_effect(4.0, 64);
        effect.emitters[0].id = "parent".to_owned();
        for module in &mut effect.emitters[0].modules {
            if module.id == "initialize_particle" {
                module.parameters.insert("speed".into(), 2.0);
                module.parameters.insert("life".into(), 100.0);
                module.parameters.insert("direction_y".into(), 1.0);
                module.parameters.insert("cone_angle".into(), 0.0);
            }
        }
        let child = child_for_parent("parent", 20.0);
        effect.emitters.push(child);
        let id = particles
            .spawn_effect_with_backend(
                effect,
                &scene,
                None,
                Mat4::IDENTITY,
                ParticleBackend::Cpu,
            )
            .unwrap();
        for _ in 0..5 {
            particles.update(&scene, 0.05);
        }
        let (alpha, additive) = particles.sprites(&scene);
        let sprites = alpha.iter().chain(additive.iter());
        // 子 sprite 使用紫色 initial_color；父丝是紫红——用位置判断：
        // 父丝点沿 +Y 到约 0.5，子应出生在父丝当前点附近（Y 明显 > 0.1）。
        let high_y = sprites.filter(|s| s.position[1] > 0.25).count();
        assert!(high_y > 0, "emit_from_trail 子粒子应出生在父丝移动后的位置");
        particles.destroy(id).unwrap();
    }

    fn child_for_parent(parent_id: &str, life: f32) -> EmitterAsset {
        let mut child = EmitterAsset::default();
        child.id = format!("child_{parent_id}");
        child.name = "Child".to_owned();
        child.track = EmitterTrack::Cpu;
        child.capacity = 32;
        child.initial_color = [1.0, 1.0, 1.0, 1.0];
        child.source = particle_core::EmitterSource {
            kind: EmitterSourceKind::Trail,
            trail: Some(TrailEmitSettings {
                parent_emitter: parent_id.to_owned(),
                mode: particle_core::TrailEmitMode::Newest,
                jitter: 0.0,
                velocity_mode: particle_core::TrailEmitVelocity::Cone,
                ..TrailEmitSettings::default()
            }),
            ..particle_core::EmitterSource::default()
        };
        for module in &mut child.modules {
            module.parameters.insert("rate".into(), 8.0);
            module.parameters.insert("speed".into(), 0.0);
            module.parameters.insert("life".into(), life);
        }
        child
    }

    #[test]
    fn emit_from_trail_rejects_invalid_config_and_gpu_backend() {
        let scene = Scene::default();
        let mut particles = ParticleSystem::default();

        // 父不存在 → validate_effect 报错。
        let mut effect = trail_effect(2.0, 32);
        effect.emitters.push(child_for_parent("missing", 1.0));
        assert!(particles
            .spawn_effect(effect, &scene, None, Mat4::IDENTITY)
            .is_err());

        // Wgpu backend 强制全 GPU 后含 Trail source → 显式拒绝。
        let mut effect = trail_effect(2.0, 32);
        effect.emitters[0].id = "p".to_owned();
        effect.emitters.push(child_for_parent("p", 1.0));
        let error = particles
            .spawn_effect_with_backend(
                effect,
                &scene,
                None,
                Mat4::IDENTITY,
                ParticleBackend::Wgpu,
            )
            .unwrap_err();
        assert!(error.contains("emit_from_trail"), "{error}");
    }

}
