use r3e_core::Scene;

use crate::mesh::{self, InstanceRaw};
use crate::postfx::PostFxStats;
use crate::ssao::SsaoStats;

use super::*;

impl Renderer {
    /// 绘制一帧。场景的任何变化都会在下一帧生效，不需要重建管线。
    pub fn render(&mut self, scene: &Scene) {
        self.render_report(scene);
    }

    /// Returns whether a surface frame was acquired and submitted.
    pub fn render_report(&mut self, scene: &Scene) -> bool {
        self.material_cache
            .sync_uv_overrides(&scene.material_uv_overrides);
        let Some(frame) = self.acquire_surface_frame() else {
            if let Some(particles) = &mut self.gpu_particle_pass {
                // 离屏步不渲阴影，恢复禁用 dummy（避免沿用上一帧的旧阴影视图）。
                particles.set_shadow_resources(None, None, None);
                particles.set_fog_volumes(&self.queue, &scene.fog_volumes);
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("gpu-particle-offscreen-step"),
                        });
                self.gpu_particle_errors.extend(particles.encode(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &scene.camera,
                    &self.depth_view,
                ));
                self.queue.submit(Some(encoder.finish()));
            }
            return false;
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.render_to_view(scene, &view);
        self.queue.present(frame);
        true
    }

    /// 取一帧 swapchain 纹理。`None` = 本帧应跳过（surface 失效 / 非致命错误）。
    /// 供 [`Self::render`] 与 [`Self::capture_frame`] 共用同一段错误处理。
    pub(crate) fn acquire_surface_frame(&mut self) -> Option<wgpu::SurfaceTexture> {
        // 离屏构造（启动器内嵌预览）没有 swapchain，直接走上屏跳过路径。
        let surface = self.surface.as_ref()?;
        match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => Some(f),
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                surface.configure(&self.device, &self.config);
                Some(f)
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                log::warn!("surface 已失效，重新配置");
                surface.configure(&self.device, &self.config);
                None
            }
            other => {
                log::debug!("跳帧: {other:?}");
                None
            }
        }
    }

    /// 把场景渲染到任意目标视图；窗口与截图共用此实现，画面逐像素同源。
    /// 阴影 / 遮蔽 / 后处理 / 文本 / UI 全部包含。
    pub(crate) fn render_to_view(&mut self, scene: &Scene, view: &wgpu::TextureView) {
        // 扩展二十二：先把上一轮读回的深度取回来（非阻塞），再看本帧有没有金字塔可用。
        // 关闭时这里只做一次 `enabled` 判断，不 poll、不动 buffer。
        let occlusion_settings = scene.occlusion.sanitized();
        self.occlusion.begin_frame(&self.device, occlusion_settings);
        // 扩展三十五：本帧暂存写入计数归零（`prepare_instances` 里攒包、`flush` 落槽）
        self.staging.begin_frame();
        // G4-P3：先把材质反射视图重置为白图，prepare_instances 创建的 bind group
        // 才不会在 RTT pass 里绑定正在写入的纹理（wgpu usage 冲突）。
        self.prepare_planar_reflections(scene);
        // 扩展三十六：形变表有变动（新网格带形状 / 换资产库）就整表重写一次
        self.upload_morph_table();
        let plan = self.prepare_instances(scene);
        // P5 + P4-3：只写本帧真实用到的前缀；尾部旧值不被任何 morph_offset 引用
        let (weight_words, slot_words) = morph_alloc::upload_words(
            self.morph_instance_slots.len() / mesh::MORPH_SLOT_ATTR_WORDS,
        );
        if weight_words > 0 {
            let weights = bytemuck::cast_slice(&self.morph_instance_weights[..weight_words]);
            let slots = bytemuck::cast_slice(&self.morph_instance_slots[..slot_words]);
            self.queue
                .write_buffer(&self.morph_weight_buffer, 0, weights);
            self.queue.write_buffer(&self.morph_slot_buffer, 0, slots);
        }
        let groups = plan.groups;
        let blend_start = plan.blend_start;
        let transparent_start = plan.transparent_start;
        let (culled, cull_unknown) = (plan.culled, plan.cull_unknown);
        let morph_instances = plan.morph_instances;
        let morph_overflow = plan.morph_instance_overflow;
        // 扩展三十八 / 四十：互斥归一化计数 + 逐形状余量合计 + 掩码读数
        let (morph_normalized, morph_cull_inflate) =
            (plan.morph_normalized, plan.morph_cull_inflate);
        let (morph_masked, morph_masked_shapes) = (plan.morph_masked, plan.morph_masked_shapes);
        self.prepare_materials(&groups);
        // M2-C03b：地形通道的上传与 uniform。没有地形时这一步零动作。
        self.prepare_terrain(scene);
        // B8-b：splat 的收集 / 排序 / 上传。没有 splat 的场景不建 pass、零命令。
        self.prepare_splats(scene);
        if (!self.particle_sprites.is_empty()
            || !self.particle_additive_sprites.is_empty()
            || !self.textured_particle_sprites.is_empty())
            && self.particle_pass.is_none()
        {
            self.particle_pass = Some(crate::particle::ParticlePass::new(&self.device));
        }
        if let Some(particles) = &mut self.particle_pass {
            let mut camera = scene.camera;
            camera.aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
            // 不能用 take：--capture-frame 会在本帧渲染后再离屏重渲一次，
            // 取空后截图帧就丢掉贴图雾。prepare 只读这份数据，保留它即可。
            let textured = &self.textured_particle_sprites;
            let provider = self.particle_texture_provider.as_ref();
            particles.prepare(
                &self.device,
                &self.queue,
                &camera,
                &mut self.particle_sprites,
                &mut self.particle_additive_sprites,
                textured,
                provider,
            );
        }
        // 方案 C：连续 ribbon 拖尾。有数据时按需创建 pass 并上传顶点/索引。
        if !self.trail_ribbon_vertices.is_empty() && !self.trail_ribbon_indices.is_empty() {
            if self.trail_ribbon_pass.is_none() {
                self.trail_ribbon_pass =
                    Some(crate::trail_ribbon::TrailRibbonPass::new(&self.device));
            }
            if let Some(ribbons) = &mut self.trail_ribbon_pass {
                let mut camera = scene.camera;
                camera.aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
                ribbons.prepare(
                    &self.device,
                    &self.queue,
                    &camera,
                    &self.trail_ribbon_vertices,
                    &self.trail_ribbon_indices,
                );
            }
        }
        // 阶段 D：先把本帧的阴影贴图渲好，主通道再采样它
        // 扩展二十四：多带一份「每级保留哪些实例」的掩码
        let shadow_plan = self.prepare_shadow(
            scene,
            &groups,
            plan.scene_bounds,
            scene.light,
            &scene.camera,
            &plan.caster_bounds,
            &plan.caster_nodes,
        );
        // 扩展十五：局部光源表每帧重传（灯可以被脚本逐帧移动，缓存反而要判等）
        let local_lights = self.prepare_local_lights(scene);
        // 扩展十八 C：本帧要跑深度 pass 的局部阴影层（空 = 没有灯投影）
        let (local_shadow_layers, local_shadow_casters) = self.prepare_local_shadow(scene);

        let bg = scene.background;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("r3e-encoder"),
            });
        if let Some(particles) = &mut self.gpu_particle_pass {
            let mut camera = scene.camera;
            camera.aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
            // B6 L2：把本帧方向光级联阴影资源推入粒子 pass（uniform 每帧由 prepare_shadow 重写）。
            particles.set_shadow_resources(
                Some(&self.shadow_view),
                Some(&self.shadow_sampler),
                Some(&self.shadow_uniform),
            );
            // B6 L3：场景体积表每帧同步，粒子雾片与主 pass 网格共享同一组 Box/Sphere 数据。
            particles.set_fog_volumes(&self.queue, &scene.fog_volumes);
            self.gpu_particle_errors.extend(particles.encode(
                &self.device,
                &self.queue,
                &mut encoder,
                &camera,
                &self.depth_view,
            ));
        }
        // B7f：紧跟 GPU 粒子模拟之后注入 froxel 格。此时双缓冲的 current 已切到
        // 本帧结果，grid 会在后面被 volume fog 的 raymarch 采样；关闭时零命令。
        let froxel_settings = scene
            .volumetric_fog
            .map(|settings| settings.froxel)
            .unwrap_or_default();
        let froxel_sources = self
            .gpu_particle_pass
            .as_ref()
            .map(|pass| pass.froxel_sources())
            .unwrap_or_default();
        self.froxel.encode(
            &self.device,
            &self.queue,
            &mut encoder,
            &froxel_sources,
            &froxel_settings,
        );
        log::debug!(
            "[B7f] froxel enabled={} sources={} dim={} scanned={}",
            froxel_settings.enabled,
            froxel_sources.len(),
            froxel_settings.resolution,
            self.froxel.stats().scanned
        );

        // B13：NS 流体烟雾紧接 froxel 之后求解（粒子源模式读 froxel 格）。
        // 解出的密度由 volfog 采样；关闭时零 GPU 命令。
        let fluid_settings = scene
            .volumetric_fog
            .map(|settings| settings.fluid)
            .unwrap_or_default();
        self.fluid_smoke.encode(
            &self.device,
            &self.queue,
            &mut encoder,
            &fluid_settings,
            self.froxel.density_buffer(),
            froxel_settings.resolution,
        );

        // 扩展三十五：把本帧暂存环里的块拷贝录进编码器 —— 之前 `prepare_*` 阶段
        self.staging
            .record(&mut encoder, &self.instance_buffer, &self.joint_buffer);

        // G4-P3：平面反射 RTT 编码进主 encoder（主 pass 之前）。
        // 用镜像相机渲染场景到独立纹理，主 pass 再按屏幕坐标采样。
        let (planar_draws, planar_instances) =
            self.encode_planar_reflections(scene, &groups, &mut encoder);
        // G4-P2：六面捕获编码进主 encoder（与 staging.record 同编码器），
        // 这样 instance buffer 的拷贝与捕获绘制按队列顺序执行。
        self.begin_capture(&groups, scene.frame, &mut encoder);

        let stride = std::mem::size_of::<InstanceRaw>() as u64;
        let mut shadow_draws = 0u32;

        // 阶段 D / 扩展十六：方向光阴影。每级一次 pass，只写进对应层的深度图，
        for level in 0..shadow_plan.levels as usize {
            let runs = shadow_runs(&groups, shadow_plan.masks.get(level).map(|m| m.as_slice()));
            shadow_draws += self.draw_shadow_pass(
                &mut encoder,
                "r3e-shadow-pass",
                &self.shadow_layer_views[level],
                &self.shadow_pass_bind_groups[level],
                ShadowSubmit {
                    groups: &groups,
                    runs: &runs,
                    stride,
                },
            );
        }

        // 扩展十八 C：局部光源阴影（点光 6 面 / 聚光 1 面），无灯投影时整段跳过。
        let local_runs = shadow_runs(&groups, None);
        for layer in &local_shadow_layers {
            let idx = *layer as usize;
            shadow_draws += self.draw_shadow_pass(
                &mut encoder,
                "r3e-local-shadow-pass",
                &self.local_shadow_layer_views[idx],
                &self.local_shadow_pass_bind_groups[idx],
                ShadowSubmit {
                    groups: &groups,
                    runs: &local_runs,
                    stride,
                },
            );
        }

        // 扩展十九：深度预通道。主通道的深度挂在 4× 附件上、不能给遮蔽通道采样,
        let depth_prepass_draws =
            // 深度预通道只覆盖不透明段：BLEND / 透射都不写深度。
            self.draw_depth_prepass(&mut encoder, &groups[..blend_start]);

        // C-4：散射 LUT pre-pass。单采样深度已由预通道写好，这里把散射材质
        // 分区画进独立 LUT（alpha=0 清屏；散射材质 surface_alpha≈1 作门控），
        // 供卷积 pass 做屏幕空间 Burley 扩散。无散射材质时整段跳过（零迁移）。
        let has_scatter = self.mesh_cache.has_asset_scatter_volume()
            || scene
                .materials
                .iter()
                .any(|m| m.extras.scatter_strength > 0.0 && m.extras.thickness > 0.0);
        if has_scatter {
            let (lut_msaa, lut_depth, lut_resolve, clear) = self.scatter_pass.lut_target();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-scatter-lut-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: lut_msaa,
                    depth_slice: None,
                    resolve_target: Some(lut_resolve),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    // 独立 4× 深度（清屏 1.0 + Less）：散射几何自遮挡正确；
                    // 遮挡物盖住的区域由卷积端主深度一致性判据剔除。
                    view: lut_depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            // C-4：LUT pre-pass 用 `scatter_lut.x = 1` 的那份相机 uniform。
            pass.set_bind_group(0, &self.camera_lut_bind_group, &[]);
            pass.set_bind_group(2, &self.joint_bind_group, &[]);
            pass.set_bind_group(3, &self.shadow_bind_group, &[]);
            // 只画散射材质分区：变体管线照常切换，非散射分区零 draw。
            // 不透明段 + 半透明段都要画：散射材质常带 transmission（骷髅正是），
            // 归属半透明段，只画不透明段会让 LUT 整张是空的。
            self.draw_group_range_filtered(
                &mut pass,
                &groups[..blend_start],
                false,
                true,
                false,
                true,
            );
            // 同一 pass 里第二次调用 draw_group_range：它内部的 current_state 会
            // 重置成「主管线」，而 pass 的实际 pipeline 可能停在上一次调用最后设的
            // 变体管线上。若本段第一组材质是主材质，就不会重设 pipeline，于是主
            // layout 的 bind group 撞上变体 layout → wgpu 校验失败（101）。
            // 调用前显式复位到与 325 相同的基础管线，消灭状态错位。
            pass.set_pipeline(&self.pipeline);
            self.draw_group_range_filtered(
                &mut pass,
                &groups[blend_start..],
                true,
                true,
                false,
                true,
            );
        }

        // 扩展二十二：把这张单采样深度整张 copy 到回读缓冲，供**后续帧**做遮挡判定。
        let depth_readback = occlusion_settings.enabled
            && self.occlusion.encode_readback(
                &self.device,
                &mut encoder,
                &self.depth_texture,
                self.size.0,
                self.size.1,
                scene.frame,
            );

        let has_transmission = scene.materials.iter().any(|m| m.extras.transmission > 0.0)
            || self.mesh_cache.has_asset_transmission();
        if has_transmission && transparent_start < groups.len() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-backface-depth-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.backface_depth_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 1.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.backface_test_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0), // Less 测试下 1.0（远平面）= 未覆盖
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.backface_pipeline);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(2, &self.joint_bind_group, &[]);
            pass.set_bind_group(3, &self.backface_shadow_bind_group, &[]);
            // 背面厚度 pass 只画几何：group1 绑默认材质，避免变体 bind group 撞主 layout。
            self.draw_group_range(&mut pass, &groups[transparent_start..], false, false, true);
        }

        // 天空盒参数：必须在 begin_render_pass 之外 write_buffer（渲染期间写 uniform
        // 会与 pass 的隐式借用冲突）。反投影矩阵取主相机 uniform 的逆。
        let sky_enabled = self
            .env_probe
            .as_ref()
            .is_some_and(|probe| probe.background);
        if sky_enabled {
            let probe = self.env_probe.as_ref().expect("sky_enabled 已判 Some");
            let mips = probe.stats.mip_levels.max(1);
            let params = crate::skybox::SkyboxParams {
                rotation_deg: probe.rotation_deg,
                blur: probe.sky_blur,
                mip_levels: mips,
                intensity: probe.stats.intensity,
                inv_view_proj: self.last_camera_uniform.inv_view_proj,
                eye: [
                    self.last_camera_uniform.camera_pos[0],
                    self.last_camera_uniform.camera_pos[1],
                    self.last_camera_uniform.camera_pos[2],
                ],
            };
            self.skybox.upload(&self.queue, &params);
        }
        let (transparent_draws, transparent_instances);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-main-pass"),
                // 扩展十三：主通道写离屏 HDR 目标（Rgba16Float，线性），
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa_color_view,
                    depth_slice: None,
                    resolve_target: Some(self.postfx.hdr_view()),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg.x as f64,
                            g: bg.y as f64,
                            b: bg.z as f64,
                            a: bg.w as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    // 多重采样深度：只服务于本通道的深度测试，
                    // 内容用完即弃（单采样深度已由预通道写好）
                    view: &self.msaa_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            // 天空盒：先于一切几何铺满画面（参考的 drawEnvironmentMap 就插在这里）。
            // `sky_enabled == false` 时一个命令都不发，画面逐字节不变。
            self.skybox.draw(&mut pass, sky_enabled);

            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(2, &self.joint_bind_group, &[]);
            // 阶段 D：主通道采样上一步渲好的阴影贴图
            pass.set_bind_group(3, &self.shadow_bind_group, &[]);
            // 不透明段：写深度、顺序无关，分组顺序即首次出现顺序
            let (opaque_draws, opaque_instances) =
                self.draw_group_range(&mut pass, &groups[..blend_start], false, true, false);

            // M2-C03b：地形是不透明几何，插在不透明段之后、半透明段之前。
            let terrain_draws = self.draw_terrain(&mut pass);
            if terrain_draws > 0 {
                // B7c：地形用独立管线/layout，draw 会覆盖 group 0 为地形相机表（368 字节）。
                pass.set_bind_group(0, &self.camera_bind_group, &[]);
            }

            // BLEND 段：不写深度、由远及近混合。**必须在 snapshot 拷贝之前**画 ——
            // 参考 `renderer.js:1140-1200` 把 opaque 和 BLEND 一起画进
            // `opaqueFramebuffer`，那张图同时是画面底色与透射采样源。BLEND 若
            // 排到透射之后，凡是被 BLEND 面积挡住的背景（α 洞外的橙色块）都进不了
            // snapshot，透射看过去就是空的（TransmissionOrderTest 中列）。
            // 没有 BLEND 批次时区间为空，一次 draw 都不发（零迁移）。
            let (mut blend_draws, mut blend_instances) = if blend_start < transparent_start {
                pass.set_pipeline(&self.transparent_pipeline);
                self.draw_group_range(
                    &mut pass,
                    &groups[blend_start..transparent_start],
                    true,
                    true,
                    false,
                )
            } else {
                (0, 0)
            };
            // 画完把 pipeline 复位：后面 drop(pass) 前不再用，但保持与旧路径一致。
            pass.set_pipeline(&self.pipeline);

            // B 级：不透明段 + BLEND 段画完，MSAA resolve 已完成。此时把画面 HDR 拷进
            // snapshot，供透射折射采样（不能采到自己）。随后另开 pass 画透射段。
            drop(pass);
            // KHR_materials_unlit 掩码通道：只把 unlit 批次写进 R8 掩码，
            // 复刻参考渲染器 MRT 的 `toneMapFlag`（1 = unlit → 只做 linearTosRGB）。
            //
            // 用主通道同一份单采样深度 `depth_view` 做遮挡判定（预通道已写好），
            // 掩码本身是 REPLACE 写入，不需要混合与 MSAA。没有 unlit 批次时
            // 整段跳过 —— 不提交空 pass，普通资产零开销。
            if self.mesh_cache.has_unlit_material() {
                let mut mask_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("r3e-unlit-mask-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.unlit_mask_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            // Load：深度由深度预通道写好，这里只测试不覆盖。
                            // Store：后续 SSAO / god rays 还要读这份深度，不能 Discard。
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                mask_pass.set_bind_group(0, &self.camera_bind_group, &[]);
                mask_pass.set_bind_group(2, &self.joint_bind_group, &[]);
                mask_pass.set_bind_group(3, &self.shadow_bind_group, &[]);
                self.draw_unlit_mask(&mut mask_pass, &groups);
            }
            if has_transmission {
                // 必须在同一个 encoder 里 copy：单独 submit 会先于主 pass 执行，
                // 采到上一帧被后处理改写过的 HDR。
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: self.postfx.hdr_texture(),
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.scene_snapshot,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: self.size.0.max(1),
                        height: self.size.1.max(1),
                        depth_or_array_layers: 1,
                    },
                );
                // 生成 snapshot mip 链（粗糙透射按 roughness 采样不同 mip）。
                self.snapshot_mip_pass
                    .encode(&self.device, &self.queue, &mut encoder);
                self.shadow_bind_group = create_shadow_bind_group(
                    &self.device,
                    &self.shadow_layout,
                    ShadowBindInputs {
                        view: &self.shadow_view,
                        sampler: &self.shadow_sampler,
                        uniform: &self.shadow_uniform,
                        lights: &self.lights_buffer,
                        local_view: &self.local_shadow_view,
                        local_uniform: &self.local_shadow_uniform,
                        scene_color: &self.scene_snapshot_view,
                        trans_sampler: &self.trans_sampler,
                        backface_depth: &self.backface_depth_view,
                    },
                );
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("r3e-transparent-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa_color_view,
                    depth_slice: None,
                    resolve_target: Some(self.postfx.hdr_view()),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.msaa_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(2, &self.joint_bind_group, &[]);
            pass.set_bind_group(3, &self.shadow_bind_group, &[]);
            // 扩展十九：半透明段。绘制顺序已在 `prepare_instances` 里排成
            // 「由远及近」，这里换成不写深度的管线按同一顺序提交，混合才正确。
            // 透射段按参考渲染器语义绘制：`KHR_materials_transmission` 的材质默认
            // `alphaMode = OPAQUE`，在参考里走「关混合 + depthMask(true)」的普通管线
            // （`renderer.js:2297-2303`），写深度，后面的 BLEND 透明段据深度正常遮挡。
            // 过去 r3e 把整段塞进不写深度的透明管线，导致后合成的 BLEND 平面
            // 穿透玻璃画在它前面（TransmissionOrderTest 中列 / 左列变成浅灰白）。
            pass.set_pipeline(&self.pipeline);
            let transparent =
                self.draw_group_range(&mut pass, &groups[transparent_start..], false, true, false);
            transparent_draws = transparent.0;
            transparent_instances = transparent.1;
            // BLEND 段最终合成：参考渲染器主画面顺序是 opaque → transmission → transparent
            // （`renderer.js:1322-1413`），BLEND 平面必须叠在玻璃透射结果之上。前面
            // snapshot 前那次 BLEND 绘制只是为了让折射采样源里有它，玻璃在本 pass
            // 里会把那一层盖掉，所以这里按同一分组再混一遍。
            if blend_start < transparent_start {
                // 只解状态错位、不改常态画面：608 的 draw_group_range 结束时 pass
                // 通常停在主 pipeline 上，本次调用的 current_state 也重置为「主管线」，
                // 两者本就一致；偶尔停在变体管线上时，第一组主材质不重设 pipeline
                // 就会让主 layout 的 bind group 撞上变体 layout（AnimationPointerUVs /
                // GlassVaseFlowers 的 101 崩溃根因）。复位到主 pipeline 既能消掉残留，
                // 又与常态逐字节相同 —— 不能用 transparent_pipeline，那会把 BLEND
                // 段的剔除/深度行为改掉，实测与参考的 parity 反而变差。
                pass.set_pipeline(&self.pipeline);
                let (again_draws, again_instances) = self.draw_group_range(
                    &mut pass,
                    &groups[blend_start..transparent_start],
                    true,
                    true,
                    false,
                );
                blend_draws += again_draws;
                blend_instances += again_instances;
            }
            if let Some(particles) = &self.particle_pass {
                particles.draw(&mut pass);
            }
            if let Some(ribbons) = &self.trail_ribbon_pass {
                ribbons.draw(&mut pass);
            }
            if let Some(particles) = &self.gpu_particle_pass {
                particles.draw(&mut pass);
            }

            let draw_calls = opaque_draws + blend_draws + transparent_draws + terrain_draws;
            let instances = opaque_instances + blend_instances + transparent_instances;

            self.stats = RenderStats {
                draw_calls,
                instances,
                planar_draws,
                planar_instances,
                culled,
                cull_unknown,
                shadow_draws,
                shadow_cascades: shadow_plan.levels,
                shadow_casters: shadow_plan.tested,
                shadow_culled: shadow_plan.culled,
                shadow_pruned: shadow_plan.pruned,
                shadow_branch_pruned: shadow_plan.branch_pruned,
                shadow_box_tests: shadow_plan.box_tests,
                caster_tree_builds: self.caster_tree_builds,
                cull: CullStats {
                    tree_builds: self.cull_tree_builds,
                    box_tests: plan.cull_box_tests,
                    instance_tests: plan.cull_instance_tests,
                    pruned: plan.cull_pruned,
                    branch_pruned: plan.cull_branch_pruned,
                },
                frame_index: scene.frame,
                text_glyphs: 0,
                text_draws: 0,
                text_missing: 0,
                ui_quads: 0,
                ui_draws: 0,
                postfx: PostFxStats::default(),
                ssao: SsaoStats::default(),
                volumetric_fog: crate::volfog::VolFogStats::default(),
                god_rays: crate::god_rays::GodRaysStats::default(),
                edge: crate::edge_pass::EdgeStats::default(),
                scatter: crate::scatter_pass::ScatterStats::default(),
                froxel: crate::froxel::FroxelStats::default(),
                fluid_smoke: crate::fluid_smoke::FluidSmokeStats::default(),
                // B8-b：splat 的收集读数在 `prepare_splats` 里定型，这里原样带出
                splat: self.splat_stats,
                local_lights,
                local_shadow_casters,
                local_shadow_layers: local_shadow_layers.len() as u32,
                transparent_draws,
                transparent_instances,
                depth_prepass_draws,
                occlusion: self.occlusion.stats(),
                // 扩展二十三：探针状态在装载时就定了，逐帧原样带出
                env_probe: self.env_probe_stats(),
                // 扩展三十一：上传读数在上传那一刻就定型，这里原样抄进来
                instance_upload: self.instance_upload,
                // 扩展三十二：关节矩阵的脏段读数，同样是上传时定型
                joint_upload: self.joint_upload,
                // 扩展三十五：暂存环（一帧一次写入 + 多帧飞行）的累计读数
                upload_staging: self.staging.snapshot(),
                morph_floats: self.morph_floats,
                morph_uploads: self.morph_uploads,
                morph_dropped: self.mesh_cache.morph_dropped(),
                morph_table_dropped_shapes: self.mesh_cache.morph_table_dropped(),
                // 扩展三十六：真正参与形变的实例数（权重非零且网格带形状）
                morph_instances,
                // 扩展三十八：其中权重被互斥组归一化过的数量，以及本帧余量合计
                morph_normalized,
                morph_cull_inflate,
                morph_masked,
                morph_masked_shapes,
                morph_instance_overflow: morph_overflow,
            };
        }

        // 扩展十三：后处理链在文本 / UI 之前收口。
        let postfx_settings = scene.postfx.unwrap_or_default();
        // C-4 屏幕空间次表面散射：主通道画完、体积雾之前做屏幕空间扩散。
        // 半径取资产库材质表的最大值（attenuationDistance × scatterStrength）——
        // 不能从 scene.materials 算：那是场景 JSON 的材质表，材质全在资产里的
        // 场景（R1 全部）它是空的，从它算半径恒 0（实测像素零变化）。
        let (scatter_radius, _scatter_strength) = self.mesh_cache.asset_scatter_params();
        if scatter_radius > 0.0 {
            self.scatter_pass.render(
                &self.queue,
                &mut encoder,
                self.postfx.hdr_view(),
                scatter_radius,
                // 遮挡判据：散射表面与主深度差的 NDC 阈值。
                0.02,
                &scene.camera,
            );
        }
        self.stats.scatter = self.scatter_pass.stats();
        // B7a L4：体积雾场夹在「主通道画完」与「composite 写 surface」之间。
        let volfog_settings = scene.volumetric_fog.unwrap_or_default();
        self.volfog.render(
            &self.device,
            &self.queue,
            &mut encoder,
            self.postfx.hdr_view(),
            &scene.camera,
            scene.time,
            &volfog_settings,
            self.froxel.density_buffer(),
            self.fluid_smoke.density_buffer(),
            self.fluid_smoke.density_offset(),
        );
        self.stats.volumetric_fog = self.volfog.stats();
        self.stats.froxel = self.froxel.stats();
        self.stats.fluid_smoke = self.fluid_smoke.stats();
        // B8 屏幕空间 God Rays：volfog 之后、SSAO 与 composite 之前。
        let god_uv = scene.god_rays.and_then(|g| g.light_uv).unwrap_or_else(|| {
            let sun_dir = scene.environment.map(|e| e.sun_dir).unwrap_or_else(|| {
                let d = scene.light.direction;
                [-d.x, -d.y, -d.z]
            });
            crate::god_rays::project_sun_uv(&scene.camera, sun_dir)
        });
        self.god_rays.render(
            &self.device,
            &self.queue,
            &mut encoder,
            self.postfx.hdr_view(),
            scene.god_rays.as_ref(),
            god_uv,
            scene.camera.aspect,
        );
        self.stats.god_rays = self.god_rays.stats();
        // 扩展十七：遮蔽夹在「主通道画完」与「composite 写 surface」之间。
        // 早一步深度还没写满，晚一步就没有第二个通道能把它乘回颜色了。
        self.ssao.render(
            &self.queue,
            &mut encoder,
            &scene.camera,
            &postfx_settings.ssao,
        );
        self.stats.ssao = self.ssao.stats();
        // 世代号没变就不会重建绑定组，可以放心每帧调
        let (ao_key, ao_view) = if self.stats.ssao.enabled {
            (self.ssao.generation(), Some(self.ssao.ao_view()))
        } else {
            (0, None)
        };
        // P9 造边：描边 / 遮挡高亮以加法写回 HDR（composite 之前），
        // 只在场景开了 postfx.edge 时提交；关闭态零命令。
        self.edge_pass.render(
            &self.device,
            &self.queue,
            &mut encoder,
            self.postfx.hdr_view(),
            &postfx_settings.edge,
        );
        self.stats.edge = self.edge_pass.stats();
        self.postfx.bind_ao(&self.device, ao_key, ao_view);
        // KHR_materials_unlit 掩码：只有本帧确实跑了掩码 pass 才绑，否则绑 1×1 黑占位
        // （否则会读到上一帧遗留的掩码）。
        let unlit_view = if self.mesh_cache.has_unlit_material() {
            Some(&self.unlit_mask_view)
        } else {
            None
        };
        let unlit_key = (self.size.0 as u64) << 32 | self.size.1 as u64;
        self.postfx
            .bind_unlit_mask(&self.device, unlit_key, unlit_view);
        self.postfx.render(
            &self.device,
            &self.queue,
            &mut encoder,
            view,
            &postfx_settings,
        );
        self.stats.postfx = self.postfx.stats();
        // B8-b / A-1：splat 在 composite **之后**才叠上去。
        //
        // 它不是「场景里的一块亮面」，而是显示域图层：`colorSpace` 只有
        // `srgb_rec709_display` / `lin_rec709_display`，值本身就是屏幕上该有的读数。
        // 所以既不该被雾 / 遮蔽 / 描边改写，也不该被本帧的 exposure / tonemap 乘一遍
        // —— 那样同一个 splat 在换曝光时会变暗变亮，而它的颜色是数据给定的。
        self.encode_splats(&mut encoder, view);

        // M1 文字渲染：主通道画完后叠加屏幕空间文本。
        let texts = if scene.text_enabled {
            &scene.texts[..]
        } else {
            &[][..]
        };

        // M1 最小 UI：与文本同构的独立 passes。层次关系只需调换两个通道的提交顺序：
        let uis = if scene.ui_enabled {
            &scene.ui[..]
        } else {
            &[][..]
        };
        if scene.ui_above_text {
            self.ui.render(
                &self.device,
                &self.queue,
                &mut encoder,
                view,
                uis,
                self.size,
            );
            self.text.render(
                &self.device,
                &self.queue,
                &mut encoder,
                view,
                texts,
                self.size,
            );
        } else {
            self.text.render(
                &self.device,
                &self.queue,
                &mut encoder,
                view,
                texts,
                self.size,
            );
            self.ui.render(
                &self.device,
                &self.queue,
                &mut encoder,
                view,
                uis,
                self.size,
            );
        }
        // 统计在真正提交后读取，避免拿到上一帧的数值
        let text_stats = self.text.stats();
        self.stats.text_glyphs = text_stats.glyphs;
        self.stats.text_draws = text_stats.draw_calls;
        self.stats.text_missing = text_stats.missing;
        let ui_stats = self.ui.stats();
        self.stats.ui_quads = ui_stats.quads;
        self.stats.ui_draws = ui_stats.draw_calls;

        self.queue.submit(Some(encoder.finish()));
        // G4-P2：主 submit 完成后才读回捕获像素并重建 cube array。
        self.finish_capture();
        // 扩展三十五：槽 → 实例/关节的块拷贝已随本帧提交，此刻才允许把影子
        // 对齐到本帧内容；提交前更新会让「没提交的帧」永久漏传（扩展三十一不变量）。
        self.staging
            .commit_shadows(&mut self.instance_shadow, &mut self.joint_shadow);

        // 扩展二十二：命令提交后才挂 map_async —— 此时 copy 已入队，
        // 回调在下一次 `poll` 里被触发，本帧绝不等待 GPU。
        if depth_readback {
            self.occlusion.after_submit();
        }
    }
}
