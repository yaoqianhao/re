//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;

impl EngineApp {
    pub(crate) fn step_and_render(&mut self) {
        self.pump_console();
        if self.quality_error.is_some() {
            return;
        }
        self.drain_editor_jobs();
        // 编辑器 / 脚本排队的场景命令在这里落地：本帧脚本 tick 之前，
        // 保证 `on_update` 看到的是切完之后的世界，而不是切一半的。
        self.apply_pending_scene_command();
        // 脚本排队的窗口分辨率请求同样在帧首落地（winit 改尺寸后由 Resized 事件重建 surface）。
        self.apply_pending_window_request();
        if self.particle_scene_rebuilt.replace(false) {
            if self.quality_capture.is_some() {
                self.fail_quality("scene was rebuilt during capture");
                return;
            }
            let removed = self.particles.remove_attached();
            if removed > 0 {
                log::warn!("场景重建：移除了 {removed} 个绑定节点的粒子实例");
            }
            self.clear_combat_fx_particles();
        }
        self.poll_gamepad();
        // 触屏虚拟控件：摇杆头回中 / 首次触摸后出现控件都在这里同步（带缓存比较，
        // 没变就不写场景，避免每帧触发 UI 重传）。
        self.sync_touch_overlay();
        if self.quality_capture.is_some() && self.input.borrow().pad.connected {
            self.fail_quality("a gamepad is connected");
            return;
        }

        let now = Instant::now();
        let measured_duration = now - self.last_frame;
        let measured = measured_duration.as_secs_f32();
        self.last_frame = now;
        // 固定步优先：headless / 回归用例要的是「同一输入必然同一输出」，
        // 墙钟 dt 会把机器负载带进物理与动画，同一份基线在不同机器上跑不出同一结果。
        // `--time-scale` 再对仿真 dt 做缩放（慢放/快放）：渲染仍按墙钟节奏跑，
        // 脚本/物理/粒子共用这条缩放后的 dt，整条仿真链同步变速。
        let dt = match self.fixed_dt {
            Some(fixed) => fixed.max(0.0) * self.time_scale,
            None => measured.clamp(0.0, 0.1) * self.time_scale,
        };
        self.last_dt_ms = dt * 1000.0;
        // P0-4：帧时间样本进环形缓冲。dt 是「上一帧提交到本帧开始」的真实间隔，
        // 天然含了上一帧的渲染与 present，所以分位数反映的是端到端节奏而不是某一段。
        self.frame_times.push(self.last_dt_ms);

        // 0) UI 指针交互：命中测试 / hover / 按下捕获在本帧输入清掉之前算完，
        //    这样脚本 on_update 读到的就是本帧事件，相机也据此决定要不要吃这次拖动。
        //    放在暂停判断之外：暂停时点 UI（按钮切换状态）仍然要有反馈。
        self.update_ui_interaction();

        // 0b) 拾取包围盒表（扩展三十四）：脚本下次 `pick_at` 之前必须已经有本帧网格的盒子。
        //     放在暂停判断之外——暂停时点选物件是常用操作（选中、查看），不该等恢复。
        self.sync_pick_bounds();

        let mut particle_update_ms = 0.0;
        // 单帧步进：暂停状态下消费一次登记的请求，把这一帧当成普通帧推进
        // （脚本/物理/粒子都走完整 update，之后仍保持暂停）。
        let step_frame = self.paused && self.step_frame_pending;
        if step_frame {
            self.step_frame_pending = false;
            log::info!("单帧步进：推进一帧仿真（保持暂停）");
        }
        // 暂停菜单：冻结场景世界但保留脚本 tick（暂停菜单要响应按键 / 点击）。
        let world_frozen = self.world_paused && !step_frame;
        if !self.paused || step_frame {
            self.time += dt as f64;
            self.frame_index += 1;

            // 1) 脚本：可能生成 / 销毁 / 修改物件
            //
            // 事务期脚本静默（`-32013` 的处置，见 docs/ARCHITECTURE.md §3.1.2「事务与
            // 脚本互斥」）：脚本每帧都写场景，而事务的冲突判据是「全场景哈希 == base」，
            // 于是活场景上的 `tx.commit` 必然报警。放宽哈希会让真实并发冲突漏检，因此
            // 这里选择让脚本在未决事务期间停下——这期间世界本就该静止（提交完自动恢复）。
            // 注意：`tx_session()` 的借用必须在 `tick` 之前结束（`tick` 会可变借文档）。
            let tx_open = self.scene.borrow().tx_session().is_some();
            if !tx_open {
                let fps = if self.last_dt_ms > 0.0 {
                    1000.0 / self.last_dt_ms as f64
                } else {
                    0.0
                };
                self.scripts
                    .tick(dt as f64, self.time, self.frame_index, fps);
                if !world_frozen {
                    // H2：脚本之后同帧自动结算战斗判定；脚本本帧已显式 combat_resolve 时由宿主跳过。
                    self.combat.frame_end(dt as f64);
                    // H4：消费命中表现描述符（粒子/音效/手柄震动），须在 particles.update 之前。
                    self.drive_combat_fx(dt);
                }
            }
            if self.quality_capture.is_some() {
                if let Some(error) = self.scripts.last_error.clone() {
                    self.fail_quality(format!("script failed: {error}"));
                    return;
                }
            }

            if !world_frozen {
                // 2) 键盘驱动的相机移动（FP5-B：场景声明 `input.camera = "script"` 时
                //    `apply_camera_input` 内部整段让路，脚本通过 `camera(...)` 独占相机）
                self.apply_camera_input(dt);

                {
                    let time = self.time as f32;
                    let frame = self.frame_index;
                    self.scene.borrow_mut().write(|scene| {
                        scene.time = time;
                        scene.frame = frame;
                    });
                }

                // 2.5) 动画：先推进播放器并把局部 TRS 写回节点，再进行物理与世界矩阵
                // （顺序与 docs/ASSETS.md 4.4 一致：脚本之后、物理之前）
                //
                // 2.6) 行为图紧随动画：图同样写运行态 TRS（`pointer/set`），也必须在物理与
                // 世界矩阵之前。放在动画之后是有意的——交互层的结果覆盖动画轨迹，
                // 否则「图让物件跟着指针动」会被动画每帧拽回去。没有图时 `tick_graphs`
                // 一次判空就返回，旧场景的帧序完全不变。
                self.scene.borrow_mut().write(|s| {
                    s.update_animations(dt);
                    s.tick_graphs(dt);
                });

                // 3) 物理：先把场景里声明了 physics 的物件绑成刚体，再推进模拟
                self.sync_physics_bindings();
                {
                    let mut physics = self.physics.borrow_mut();
                    self.scene
                        .borrow_mut()
                        .write(|scene| physics.step(dt, scene));
                }
                // Phase 3：网格水体求解场快照写回共享槽（脚本 / 渲染同帧可读）。
                // Phase 4：消费本帧入水扰动事件，推进水花粒子（受流场拖曳 + 重力弹道）。
                {
                    let (fields, splashes) = {
                        let physics = self.physics.borrow();
                        (
                            physics.fluid_fields(),
                            physics.fluid_step_report().splashes.clone(),
                        )
                    };
                    {
                        let scene_ref = self.scene.borrow();
                        self.fluid_spray.update(dt, &scene_ref, &fields, &splashes);
                        // Phase 5：流体示踪粒子受合并流场拖曳（风 / 水 + 网格水面流）。
                        self.fluid_particles.update(dt, &scene_ref, &fields);
                        // Phase 5：构建耦合场（流场速度 + 粒子密度）并写共享统计槽；
                        // 放在更新阶段保证 headless / 脚本同帧可读，渲染阶段直接消费。
                        let coupling = self.fluid_particles.coupling_field(&scene_ref, &fields);
                        *self.fluid_coupling_stats.borrow_mut() =
                            coupling.as_ref().map(|c| c.stats()).unwrap_or_default();
                        self.pending_fluid_coupling = coupling;
                    }
                    *self.fluid_fields.borrow_mut() = fields;
                }

                // 4) 重算世界矩阵
                self.scene
                    .borrow_mut()
                    .write(|s| s.update_world_transforms());
                // 4.5) 粒子：世界矩阵当帧有效后再推进模拟，绑定节点的位置不会慢一帧。
                let particle_start = self.quality_capture.as_ref().map(|_| Instant::now());
                let particle_errors = self.particles.update(&self.scene.borrow(), dt);
                if let Some(start) = particle_start {
                    particle_update_ms = start.elapsed().as_secs_f64() * 1000.0;
                }
                for error in particle_errors {
                    log::error!("{error}");
                    self.fail_quality(format!("particle update failed: {error}"));
                }
                if self.quality_error.is_some() {
                    return;
                }

                // 4.6) §18.7 一致性断言（M6）：世界矩阵刚定稿，此刻量「实体 × 网格」漂移才准。
                self.sample_skin_align();
            }
        }

        // 音频空间化（§12 第十项）：听者跟着活动相机走、声源位置从绑定节点灌，
        // 再推进一帧算增益 / 倍速。必须排在 `update_world_transforms` 之后——
        // 否则读到的是上一帧的世界矩阵，快速移动的声源会有一步延迟（多普勒直接用错速度）。
        self.drive_spatial_audio(dt);
        // P9：声学能量可视化（开关在音频侧；关闭时清空缓存，零渲染开销）。
        self.update_acoustic_energy_viz();

        // 音频回收：播完的实例在这里清账。放在暂停分支之外——暂停时也要回收，
        // 否则停掉的声音会一直占着「在播」名额。
        {
            let reaped = self.audio.borrow_mut().update();
            if !reaped.is_empty() {
                log::debug!("音频实例播完回收: {:?}", reaped);
            }
        }

        // 反射探针（扩展二十三）：必须在 render 之前同步。配置没变就什么都不做，
        // 因此未配置探针的场景这一步恒为空转，画面与扩展十二逐像素一致。
        self.sync_env_probe();
        self.sync_local_probes();
        self.sync_terrain_draw();

        let mut quality_render_error = None;
        let mut render_call_ms = 0.0;
        // H4：渲染前叠加镜头震动（渲染后立刻恢复，拾取/音频/下一帧看到的仍是未震动相机）。
        let shake_base = self.begin_camera_shake();
        if let (Some(renderer), Some(window)) = (self.renderer.as_mut(), self.window.as_ref()) {
            // P2：单视图光学频道同步——主视角 actor 的生效视野频道交给 render（默认频道无 actor）。
            renderer.set_view_channels(crate::motion_host::render_view_mask(&*self.motion));
            let scene = self.scene.borrow();
            let view = r3e_render::ViewFilter::for_scene(&scene, renderer.view_channels());
            let (mut sprites, mut additive_sprites) = self.particles.sprites_in_view(&scene, &view);
            // Phase 4：入水水花粒子同时使用既有 alpha（水珠）与 additive（飞溅高光）通道。
            sprites.extend(self.fluid_spray.sprites());
            additive_sprites.extend(self.fluid_spray.additive_sprites());
            // Phase 5：流体示踪粒子（受流场拖曳，同时给烟雾注入密度）。
            sprites.extend(self.fluid_particles.sprites());
            renderer.set_particle_sprites(sprites);
            // Phase 3：网格水体求解场交给渲染层（水面 pass 上传高度 / 流速纹理）。
            renderer.set_fluid_fields(self.fluid_fields.borrow().clone());
            // Phase 5：本帧耦合场交给烟雾 compute（更新阶段已构建并统计）。
            renderer.set_fluid_coupling(self.pending_fluid_coupling.take());
            if self.audio.borrow().energy_viz_enabled() {
                additive_sprites.extend_from_slice(&self.acoustic_viz_sprites);
            }
            renderer.set_particle_additive_sprites(additive_sprites);
            let textured_groups = self.particles.textured_sprite_groups_in_view(&scene, &view);
            renderer.set_textured_particle_sprites(textured_groups);
            let (ribbon_vertices, ribbon_indices) =
                self.particles.ribbon_meshes_in_view(&scene, &view);
            renderer.set_trail_ribbons(ribbon_vertices, ribbon_indices);
            let gpu_frames = self.particles.gpu_frames(&scene);
            for (id, error) in renderer.set_gpu_particle_frames(gpu_frames) {
                self.particles.report_gpu_error(id, &error);
                quality_render_error = Some(format!("GPU particle setup failed: {error}"));
            }
            let render_start = self.quality_capture.as_ref().map(|_| Instant::now());
            // 预览流：画面走离屏目标 → stdout，不碰 swapchain（窗口是隐藏的）；
            // 普通窗口运行仍是原来的上屏路径，两者共用 `render_to_view`，逐像素同源。
            let rendered = if let Some(preview) = self.preview.as_mut() {
                let ok = preview_stream::emit_frame(preview, &scene, renderer);
                if !ok {
                    self.exit_pending = true;
                }
                ok
            } else {
                renderer.render_report(&scene)
            };
            if let Some(start) = render_start {
                render_call_ms = start.elapsed().as_secs_f64() * 1000.0;
            }
            if !rendered {
                quality_render_error = Some("surface frame was not rendered".to_owned());
            }
            for (id, error) in renderer.take_gpu_particle_errors() {
                self.particles.report_gpu_error(id, &error);
                quality_render_error = Some(format!("GPU particle rendering failed: {error}"));
            }
            let stats = renderer.stats();
            let pad_tag = {
                let i = self.input.borrow();
                if i.pad.connected {
                    format!("手柄 {}", i.pad.name)
                } else {
                    "手柄未连接".to_string()
                }
            };
            let phys_tag = {
                let p = self.physics.borrow();
                if p.enabled() {
                    format!("物理 {} / {} 刚体", p.kind().name(), p.body_count())
                } else {
                    "物理关".to_string()
                }
            };
            let audio_tag = {
                let a = self.audio.borrow();
                if a.device_available() {
                    format!("音频 {} 实例", a.active_count())
                } else {
                    "音频静默".to_string()
                }
            };
            // §18.7 HUD：标题栏常驻「对齐峰值 / 阈值」与违约次数，肉眼就能判命中。
            let align_tag = {
                let s = self.align_probe.stats();
                format!(
                    "对齐 {:.3}m / 阈值 {:.3}m / 违约 {}",
                    s.peak, s.threshold, s.violations
                )
            };
            // 预览流下窗口是隐藏的，标题栏没人看：这行每帧一次系统调用，跳过。
            if self.preview.is_none() {
                window.set_title(&format!(
                    "r3e — Rust 3D Engine  |  {} 物件 / {} draw / {:.1} ms  |  {}  |  {}  |  {}  |  {}  |  {}",
                    stats.instances,
                    stats.draw_calls,
                    self.last_dt_ms,
                    if self.paused {
                        "已暂停"
                    } else {
                        "运行中"
                    },
                    pad_tag,
                    phys_tag,
                    audio_tag,
                    align_tag
                ));
            }
        } else if self.quality_capture.is_some() {
            quality_render_error = Some("window or renderer unavailable".to_owned());
        }
        self.end_camera_shake(shake_base);
        if let Some(error) = quality_render_error {
            self.fail_quality(error);
            if self.quality_error.is_some() {
                return;
            }
        }

        if self.quality_capture.is_some() {
            let camera = self.scene.borrow().camera.position.to_array();
            if !camera.iter().all(|coordinate| coordinate.is_finite()) {
                self.fail_quality("camera position is not finite");
                return;
            }
            let capture = self.quality_capture.as_mut().expect("capture exists");
            if capture.record(
                Instant::now(),
                crate::quality_capture::Frame::new(
                    self.frame_index,
                    self.time,
                    measured_duration.as_secs_f64() * 1000.0,
                    particle_update_ms,
                    render_call_ms,
                    camera,
                ),
            ) {
                match capture.write() {
                    Ok(()) => {
                        log::info!("quality capture completed");
                        self.quality_complete = true;
                        self.exit_pending = true;
                    }
                    Err(error) => self.fail_quality(error),
                }
            }
        }

        // 视觉回归产图：跑到约定帧后截一张就退，供基准图生成与像素比对使用
        if !self.capture_done && self.frame_index >= self.capture_after {
            if let Some(path) = self.capture_frame.clone() {
                self.capture_frame_now(&path);
            }
        }

        // 无人值守验证：跑到第 30 帧打印一次探针，到达 --run-seconds 后打印收尾探针并退出
        if !self.probe_logged && self.frame_index >= 30 {
            self.probe_logged = true;
            self.log_anim_probe("起始");
            self.log_cull_probe("起始");
        }
        if let Some(secs) = self.run_seconds {
            self.run_elapsed += self.last_dt_ms / 1000.0;
            if self.run_elapsed >= secs {
                log::info!(
                    "已运行 {:.2}s（--run-seconds {:.2}），打印收尾探针后退出",
                    self.run_elapsed,
                    secs
                );
                self.log_anim_probe("收尾");
                self.log_cull_probe("收尾");
                self.exit_pending = true;
            }
        }

        // 帧末清掉边沿与增量：下一帧的 pressed / released 只反映新事件
        self.input.borrow_mut().end_frame();
    }

    /// 每帧把「世界」翻译成「耳朵」：听者 ← 活动相机，声源 ← 绑定节点，然后结算一次。
    ///
    /// 三条约束：听者只跟随 `Scene::camera`（不另维护一份，免得手柄 / 脚本推的位置对不上）；
    /// 节点位置先于 `tick_spatial`（多普勒用的是本帧真实位移）；暂停时 `dt == 0`
    /// 被 `tick_spatial` 当 0 处理，速度归零、倍速回 1，不会拖偏声调。
    ///
    /// 探针调度（P7）：按距离选 LOD（近全量 / 中降档 / 远稀疏）、按 LOD 间隔分帧、
    /// 每帧射线预算 [`crate::acoustics::PROBE_RAY_BUDGET_PER_FRAME`] 内轮转绑定表；
    /// 探针结果经 [`crate::acoustics::smooth_acoustics`] 时间平滑后写入音频，
    /// 材质推导的反射延迟 / 低通经 `set_spatial_reflection_geometry` 下发。
    pub(crate) fn drive_spatial_audio(&mut self, dt: f32) {
        // 听者：位置直接取相机，朝向取 `target - position`（与 view 矩阵同一套语义）
        let listener_pos = {
            let scene = self.scene.borrow();
            let camera = &scene.camera;
            let forward = (camera.target - camera.position).normalize_or_zero();
            let pose = ListenerPose::new(camera.position.to_array(), forward.to_array());
            self.audio.borrow_mut().set_listener(pose);
            camera.position
        };

        // 声源：绑定到节点的，位置每帧从世界矩阵灌下去（节点可能在动 / 被物理推）；
        // P4/P5：从听者向声源发物理射线，被其他碰撞体挡住则写入遮挡（衰减 + 高频吸收低通），
        // 多路径反射能量写入反射（早期反射 tap + 混响湿声）。
        //
        // 频道体系接线（C20）：空间音频与场景物体的交互统一按听者当前频道过滤——
        // 听者频道默认 = 主视角生效视野频道（与渲染 ViewFilter 同源，默认 `default`），
        // 脚本可用 `audio_spatial_set_listener_channel` 覆盖。
        // 声源节点不在听者频道内则淡出静音且不做声学交互；遮挡 / 绕射 / 反射射线只与
        // 同频道（或 `"*"` 全频道共享）的表面交互，异频道物体不挡声也不反射。
        let view_mask = crate::motion_host::render_view_mask(&*self.motion);
        let bindings = self.audio.borrow().spatial_bindings();
        if bindings.is_empty() {
            self.audio.borrow_mut().set_probe_stats(String::new());
        }
        if !bindings.is_empty() {
            let scene = self.scene.borrow();
            let physics = self.physics.borrow();
            let registry = scene.channel_registry();
            // 听者频道：脚本覆盖优先，否则主视角视野频道；生效频道串写回音频供 HUD 回读。
            let (active_mask, effective_names) = {
                let audio = self.audio.borrow();
                match audio.listener_channel_override() {
                    Some(names) => {
                        let mask = r3e_core::channel_mask_lenient(&names, &registry);
                        (mask, names)
                    }
                    None => (view_mask, channel_names_for_mask(view_mask, &registry)),
                }
            };
            self.audio
                .borrow_mut()
                .set_listener_channel_effective(effective_names);
            let probe_on = self.audio.borrow().probe_enabled();
            // Phase 2：按听者生效频道筛选风/水介质体积（C20：channels ∩ active ≠ ∅）。
            let medium_volumes = crate::medium::visible_volumes(&scene, active_mask, &registry);
            // 物理查询只按碰撞门类放行（Solid / Channel 阻挡，Sensor / None 忽略），
            // 频道可见性由 `channel_filtered_cast` 按场景节点当前 channels 逐命中判定。
            let filter = r3e_physics::port::QueryFilter {
                active_channels: r3e_core::ChannelMask::ALL,
                ..Default::default()
            };
            self.acoustic_frame += 1;
            let frame = self.acoustic_frame;
            let mut audio = self.audio.borrow_mut();
            let n = bindings.len();
            let start = self.acoustic_cursor % n;
            let mut processed = 0usize;
            let mut rays = 0usize;
            let mut probe_us = 0.0f64;
            let (mut full, mut mid, mut far) = (0usize, 0usize, 0usize);
            for step in 0..n {
                let (key, node) = &bindings[(start + step) % n];
                let Some(n_ref) = scene.find(node) else {
                    continue;
                };
                let in_channel =
                    r3e_core::channels_visible(&n_ref.channels, active_mask, &registry);
                audio.set_spatial_channel_active(key, in_channel);
                let pos = n_ref.world.w_axis.truncate();
                audio.set_source_position(key, pos.to_array());
                if !in_channel || !probe_on {
                    audio.set_spatial_occlusion(key, 0.0);
                    audio.set_spatial_reflection(key, 0.0);
                    audio.set_spatial_reflection_geometry(key, None, None);
                    self.acoustic_state.remove(key);
                    continue;
                }
                let dist = (pos - listener_pos).length();
                // 介质声学：即使探针关闭，水下 / 风 / 雾体积仍会闷化与衰减声音。
                let medium =
                    crate::medium::acoustic_between(&medium_volumes, listener_pos, pos, dist);
                audio.set_spatial_medium(key, medium.absorption, medium.lowpass_hz);
                let lod = crate::acoustics::probe_lod_for(dist);
                match lod {
                    crate::acoustics::ProbeLod::Full => full += 1,
                    crate::acoustics::ProbeLod::Mid => mid += 1,
                    crate::acoustics::ProbeLod::Far => far += 1,
                }
                let due = match self
                    .acoustic_state
                    .get(key)
                    .and_then(|s| s.last_probe_frame)
                {
                    None => true,
                    Some(last) => frame.saturating_sub(last) >= lod.interval_frames() as u64,
                };
                if !due {
                    continue;
                }
                // 每帧射线预算：至少推进一条，之后超预算的留到下一帧轮转。
                if processed > 0
                    && rays + lod.ray_cost() > crate::acoustics::PROBE_RAY_BUDGET_PER_FRAME
                {
                    continue;
                }
                let ray_count = std::cell::Cell::new(0usize);
                let mut cast = crate::acoustics::channel_filtered_cast(
                    &scene,
                    &registry,
                    active_mask,
                    n_ref.id,
                    |origin, dir, max_t| {
                        if max_t <= 0.0 {
                            return None;
                        }
                        ray_count.set(ray_count.get() + 1);
                        let ray = r3e_physics::port::CastRay::new(origin, dir, max_t);
                        r3e_physics::port::RaycastPort::cast_ray_filtered(&*physics, &ray, &filter)
                            .map(|hit| (hit.node, hit.distance, hit.normal))
                    },
                );
                let probe_start = Instant::now();
                let probe =
                    crate::acoustics::probe_acoustics_lod(listener_pos, pos, &mut cast, lod);
                probe_us += probe_start.elapsed().as_secs_f64() * 1e6;
                rays += ray_count.get();
                processed += 1;
                let prev = self
                    .acoustic_state
                    .get(key)
                    .map(|s| s.smoothed)
                    .unwrap_or_default();
                let smoothed = crate::acoustics::smooth_acoustics(prev, probe, dt);
                self.acoustic_state.insert(
                    key.clone(),
                    AcousticSourceState {
                        smoothed,
                        last_probe_frame: Some(frame),
                    },
                );
                let medium_gain = (1.0 - 0.5 * medium.absorption).clamp(0.0, 1.0);
                audio.set_spatial_occlusion(key, smoothed.occlusion);
                audio.set_spatial_reflection(key, smoothed.reflection * medium_gain);
                let delay = if medium.speed_of_sound > 1.0 {
                    (dist * 0.5 / medium.speed_of_sound * 1000.0).clamp(4.0, 80.0)
                } else {
                    r3e_audio::spatial_fx::reflection_delay_ms(dist)
                };
                let base_lp = (smoothed.reflection > 1e-3
                    && smoothed.reflection_lowpass_hz
                        < crate::acoustics::NEUTRAL_REFLECTION_LOWPASS_HZ - 1.0)
                    .then_some(smoothed.reflection_lowpass_hz);
                let lowpass = match (base_lp, medium.lowpass_hz < 19_500.0) {
                    (Some(a), true) => Some(a.min(medium.lowpass_hz)),
                    (Some(a), false) => Some(a),
                    (None, true) => Some(medium.lowpass_hz),
                    (None, false) => None,
                };
                audio.set_spatial_reflection_geometry(key, Some(delay), lowpass);
            }
            self.acoustic_cursor = (start + 1) % n;
            // 清理已解除绑定的声源状态
            self.acoustic_state
                .retain(|k, _| bindings.iter().any(|(key, _)| key == k));
            let stats = if probe_on {
                format!(
                    "{}源（全{} 中{} 远{}）· 本帧探针 {} 路 · 射线 {} · {:.2}ms",
                    n,
                    full,
                    mid,
                    far,
                    processed,
                    rays,
                    probe_us / 1000.0
                )
            } else {
                "探针关".to_string()
            };
            audio.set_probe_stats(stats);
        }

        if self.audio.borrow().spatial_count() > 0 {
            self.audio.borrow_mut().tick_spatial(dt);
        }
    }

    /// P9：重算声学能量场（节流 [`crate::acoustic_viz::UPDATE_INTERVAL_FRAMES`] 帧）。
    ///
    /// 网格能量来自在播空间声源，遮挡投影复用频道过滤射线（与探针同一套材质 / 频道语义）；
    /// 结果写进 `acoustic_viz_sprites` 供渲染器 additive sprite 通道叠加。
    pub(crate) fn update_acoustic_energy_viz(&mut self) {
        let (viz_on, spatial_on, probe_on) = {
            let audio = self.audio.borrow();
            (
                audio.energy_viz_enabled(),
                audio.spatial_enabled(),
                audio.probe_enabled(),
            )
        };
        if !viz_on {
            self.acoustic_viz_sprites.clear();
            self.acoustic_viz_frame = 0;
            return;
        }
        // 空间音频关闭 = 平面混音，没有空间能量分布可言：清空能量场并提示（重新开启立即重算）。
        if !spatial_on {
            self.acoustic_viz_sprites.clear();
            self.acoustic_viz_frame = 0;
            self.audio
                .borrow_mut()
                .set_energy_viz_stats("空间音频关：能量场暂停（按 V 开启空间音频）".to_string());
            return;
        }
        let due = self.acoustic_viz_frame == 0
            || self.frame_index.saturating_sub(self.acoustic_viz_frame)
                >= crate::acoustic_viz::UPDATE_INTERVAL_FRAMES;
        if !due {
            return;
        }
        let viz = self.audio.borrow().spatial_viz_sources();
        if viz.is_empty() {
            self.acoustic_viz_sprites.clear();
            self.acoustic_viz_frame = self.frame_index;
            self.audio
                .borrow_mut()
                .set_energy_viz_stats("能量场：无在播空间声源".to_string());
            return;
        }
        let bindings = self.audio.borrow().spatial_bindings();
        let node_ids: std::collections::HashMap<String, u64> = bindings
            .into_iter()
            .filter_map(|(key, node)| self.scene.borrow().find(&node).map(|n| (key, n.id)))
            .collect();
        let sources: Vec<crate::acoustic_viz::VizSource> = viz
            .into_iter()
            .map(|s| crate::acoustic_viz::VizSource {
                position: Vec3::from_array(s.position),
                energy: s.energy,
                reflection: s.reflection,
                min_distance: s.min_distance,
                max_distance: s.max_distance,
                model: s.model,
                node: node_ids.get(&s.key).copied(),
            })
            .collect();
        let view_mask = crate::motion_host::render_view_mask(&*self.motion);
        let scene = self.scene.borrow();
        let physics = self.physics.borrow();
        let registry = scene.channel_registry();
        let active_mask = match self.audio.borrow().listener_channel_override() {
            Some(names) => r3e_core::channel_mask_lenient(&names, &registry),
            None => view_mask,
        };
        let filter = r3e_physics::port::QueryFilter {
            active_channels: r3e_core::ChannelMask::ALL,
            ..Default::default()
        };
        let listener = scene.camera.position;
        // Phase 2：能量场按当前生效频道叠加介质透射（水体变暗并标记水下采样点）。
        let medium_volumes = crate::medium::visible_volumes(&scene, active_mask, &registry);
        let field = crate::acoustic_viz::build_energy_field_with_medium(
            &sources,
            listener,
            |origin, dir, max_t, skip| {
                // 探针关闭：不发射遮挡 / 反射射线，能量场退化为自由场距离衰减（墙体不再投影）。
                if !probe_on {
                    return None;
                }
                let mut cast = crate::acoustics::channel_filtered_cast(
                    &scene,
                    &registry,
                    active_mask,
                    skip.unwrap_or(u64::MAX),
                    |o, d, m| {
                        let ray = r3e_physics::port::CastRay::new(o, d, m);
                        r3e_physics::port::RaycastPort::cast_ray_filtered(&*physics, &ray, &filter)
                            .map(|hit| (hit.node, hit.distance, hit.normal))
                    },
                );
                cast(origin, dir, max_t)
            },
            |pos| crate::medium::energy_transmission(&medium_volumes, pos),
        );
        self.acoustic_viz_sprites = field.sprites;
        self.acoustic_viz_frame = self.frame_index;
        let probe_tag = if probe_on {
            "探针开"
        } else {
            "探针关（无遮挡/反射）"
        };
        let mean_energy = field.stats.total_energy
            / (crate::acoustic_viz::GRID_N * crate::acoustic_viz::GRID_N) as f32;
        let water_tag = if field.stats.water_cells > 0 {
            format!(" · 水下 {} 点", field.stats.water_cells)
        } else {
            String::new()
        };
        let stats = format!(
            "网格 {}×{} · 亮 {} 点 · 遮挡 {} 点 · 峰值 {:.2} · 均值 {:.3} · 切面 {:.1}m · {}{}",
            crate::acoustic_viz::GRID_N,
            crate::acoustic_viz::GRID_N,
            field.stats.lit,
            field.stats.shadowed,
            field.stats.peak_energy,
            mean_energy,
            field.stats.slice_y,
            probe_tag,
            water_tag
        );
        self.audio.borrow_mut().set_energy_viz_stats(stats);
    }

    /// 帧首执行脚本排队的窗口尺寸请求（`window_set_size`）。
    ///
    /// 没有窗口（headless / 预览流）时请求直接丢弃；有窗口时交给 winit 改客户区尺寸，
    /// 随后的 `Resized` 事件会重建 surface 与渲染目标，脚本侧 `screen_width/height` 同步变化。
    pub(crate) fn apply_pending_window_request(&mut self) {
        let Some((w, h)) = self.scripts.take_window_size_request() else {
            return;
        };
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(w, h));
        log::info!("窗口分辨率请求：{w}x{h}");
    }

    /// 当前窗口的像素尺寸（未创建窗口时退回 0，命中测试会因此一律不命中）。
    pub(crate) fn screen_size(&self) -> (f32, f32) {
        self.window
            .as_ref()
            .map(|w| {
                let s = w.inner_size();
                (s.width as f32, s.height as f32)
            })
            .unwrap_or((0.0, 0.0))
    }
}

/// 把频道掩码还原成可读频道名列表（HUD / 调试回读听者生效频道用）。
fn channel_names_for_mask(
    mask: r3e_core::ChannelMask,
    registry: &r3e_core::ChannelRegistry,
) -> Vec<String> {
    if mask == r3e_core::ChannelMask::ALL {
        return vec!["*".to_string()];
    }
    let names: Vec<String> = registry
        .names()
        .iter()
        .enumerate()
        .filter(|(i, _)| mask.0 & (1u64 << *i) != 0)
        .map(|(_, name)| name.clone())
        .collect();
    if names.is_empty() {
        vec!["default".to_string()]
    } else {
        names
    }
}
