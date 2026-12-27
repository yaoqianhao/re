//! 从 particle.rs 拆出的 `impl ParticleSystem` 方法组。

use super::*;

impl ParticleSystem {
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
            for emitter in effect.emitters.iter() {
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
                    instance
                        .world
                        .update_with_gpu_tracks(&instance.effect, dt, &[])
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
        let view = r3e_render::ViewFilter::for_scene(scene, r3e_core::ChannelMask::DEFAULT);
        self.sprites_in_view(scene, &view)
    }

    /// 按视图频道收集 CPU 粒子 sprite（C21）：节点不可见或频道不相交则跳过。
    pub fn sprites_in_view(
        &self,
        scene: &Scene,
        view: &r3e_render::ViewFilter,
    ) -> (Vec<ParticleSprite>, Vec<ParticleSprite>) {
        let mut sprites = Vec::new();
        let mut additive_sprites = Vec::new();
        for instance in self.instances.values() {
            if instance.backend == ParticleBackend::Wgpu {
                continue;
            }
            let transform = match &instance.node {
                Some((id, name)) => match scene.get(*id) {
                    Some(node) if node.name == *name && node.world.is_finite() => {
                        if !view.node_visible(node) {
                            continue;
                        }
                        node.world * instance.transform
                    }
                    _ => continue,
                },
                None => {
                    if !view.channels_visible(&r3e_core::default_channels()) {
                        continue;
                    }
                    instance.transform
                }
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
                        let additive = renderer.blend_mode.eq_ignore_ascii_case("additive");
                        for (position, size, color, direction) in
                            trail.collect_sprites(&asset, |(_, seed)| {
                                // 每粒子相位偏移：random_seed 归一化到 0..1
                                // （黄金比例常数打散种子相关性）。
                                (seed as f32 * 0.618_034) % 1.0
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
                                stretch: [direction.x, direction.y, direction.z, segment_length],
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
        let view = r3e_render::ViewFilter::for_scene(scene, r3e_core::ChannelMask::DEFAULT);
        self.textured_sprite_groups_in_view(scene, &view)
    }

    pub fn textured_sprite_groups_in_view(
        &self,
        scene: &Scene,
        view: &r3e_render::ViewFilter,
    ) -> Vec<TexturedSpriteGroup> {
        let mut groups: BTreeMap<String, TexturedSpriteGroup> = BTreeMap::new();
        for instance in self.instances.values() {
            if instance.backend == ParticleBackend::Wgpu {
                continue;
            }
            let transform = match &instance.node {
                Some((id, name)) => match scene.get(*id) {
                    Some(node) if node.name == *name && node.world.is_finite() => {
                        if !view.node_visible(node) {
                            continue;
                        }
                        node.world * instance.transform
                    }
                    _ => continue,
                },
                None => {
                    if !view.channels_visible(&r3e_core::default_channels()) {
                        continue;
                    }
                    instance.transform
                }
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
        let view = r3e_render::ViewFilter::for_scene(scene, r3e_core::ChannelMask::DEFAULT);
        self.ribbon_meshes_in_view(scene, &view)
    }

    pub fn ribbon_meshes_in_view(
        &self,
        scene: &Scene,
        view: &r3e_render::ViewFilter,
    ) -> (Vec<RibbonVertex>, Vec<u32>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for instance in self.instances.values() {
            let transform = match &instance.node {
                Some((node_id, name)) => scene
                    .get(*node_id)
                    .filter(|node| {
                        node.name == *name && node.world.is_finite() && view.node_visible(node)
                    })
                    .map(|node| node.world),
                None => view
                    .channels_visible(&r3e_core::default_channels())
                    .then_some(Mat4::IDENTITY),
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
                    let ribbons =
                        trail.collect_ribbons(&asset, |(_, seed)| (seed as f32 * 0.618_034) % 1.0);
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
                let (node_transform, node_channels, node_visible) = match &instance.node {
                    Some((node_id, name)) => match scene
                        .get(*node_id)
                        .filter(|node| node.name == *name && node.world.is_finite())
                    {
                        Some(node) => (Some(node.world), node.channels.clone(), node.visible),
                        None => (None, Vec::new(), false),
                    },
                    None => (Some(Mat4::IDENTITY), r3e_core::default_channels(), true),
                };
                // 只为 GPU track 的 emitter 构造 schedule：混合 effect 里
                // CPU emitter 的索引不能进 schedule，否则 GPU config 构建会
                // 以 "GPU schedule references CPU emitter" 拒绝整个帧。
                // 全 GPU effect 下这里等价于旧的按索引补零逻辑（向后兼容）。
                let schedules: Vec<GpuEmitterSchedule> = (0..instance.effect.emitters.len())
                    .filter(|&index| instance.effect.emitters[index].track == EmitterTrack::Gpu)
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
                    channels: node_channels.clone(),
                    id: id.0,
                    generation: instance.generation,
                    effect: Arc::clone(&instance.effect),
                    schedules,
                    dt: instance.gpu_step.take(),
                    time: scene.time,
                    transform: node_transform.unwrap_or(Mat4::IDENTITY) * instance.transform,
                    visible: node_visible && node_transform.is_some(),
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
