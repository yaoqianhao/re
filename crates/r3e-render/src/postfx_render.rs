//! 从 postfx.rs 拆出的 `impl PostFxPass` 方法组。

use super::*;

impl PostFxPass {
    /// 记录本帧的全部后处理命令。`target` 是 surface 视图（文本 / UI 稍后往它上面叠）。
    ///
    /// `settings` 会先过一遍 `sanitized()`：把「场景里写了什么」与「GPU 用的是什么」
    /// 收敛到同一处，避免 NaN 一路传进 uniform。
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        settings: &PostFxSettings,
    ) {
        let fx = settings.sanitized();
        self.applied = fx;

        let hdr_texel = [1.0 / self.size.0 as f32, 1.0 / self.size.1 as f32];
        let base = PostFxParams {
            exposure_scale: exposure_scale(fx.exposure),
            tonemap: fx.tonemap.code(),
            bloom_intensity: fx.bloom.intensity,
            bloom_enabled: u32::from(fx.bloom.enabled),
            fxaa_enabled: u32::from(fx.fxaa),
            hdr_texel,
            threshold: fx.bloom.threshold,
            knee: fx.bloom.knee,
            ..Default::default()
        };

        let mut pass_count = 0u32;
        if fx.bloom.enabled {
            // pass 1：HDR → 亮部（1/2）
            let params = PostFxParams {
                src_texel: hdr_texel,
                ..base
            };
            self.upload(queue, 0, params);
            self.fullscreen_pass(
                encoder,
                "r3e-postfx-prefilter",
                &self.prefilter_pipeline,
                0,
                &self.hdr_source.bind_group,
                &self.levels[0].view,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                device,
            );
            pass_count += 1;

            // pass 2..：逐级降采样（1/2 → 1/4 → 1/8）
            for level in 1..BLOOM_LEVELS {
                let src = &self.levels[level - 1];
                let src_texel = [1.0 / src.size.0 as f32, 1.0 / src.size.1 as f32];
                let params = PostFxParams { src_texel, ..base };
                self.upload(queue, level, params);
                self.fullscreen_pass(
                    encoder,
                    "r3e-postfx-downsample",
                    &self.downsample_pipeline,
                    level,
                    &self.levels[level - 1].source.bind_group,
                    &self.levels[level].view,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    device,
                );
                pass_count += 1;
            }

            // pass 2..：上采样加法回叠（1/8 → 1/4 → 1/2）
            for step in 0..BLOOM_LEVELS - 1 {
                let src_level = BLOOM_LEVELS - 1 - step; // 2, 1
                let dst_level = src_level - 1; // 1, 0
                let src_texel = {
                    let l = &self.levels[src_level];
                    [1.0 / l.size.0 as f32, 1.0 / l.size.1 as f32]
                };
                let params = PostFxParams { src_texel, ..base };
                // 每个 pass 一个独立参数槽：`write_buffer` 在本帧 submit 前统一生效，
                // 复用同一个槽会让先写的参数被后写的覆盖，所有 pass 都读到同一份数值。
                let slot = 1 + (BLOOM_LEVELS - 1) + step;
                self.upload(queue, slot, params);
                self.fullscreen_pass(
                    encoder,
                    "r3e-postfx-upsample",
                    &self.upsample_pipeline,
                    slot,
                    &self.levels[src_level].source.bind_group,
                    &self.levels[dst_level].view,
                    // Load：保留下采样阶段写进去的内容，本 pass 是「叠加」而非覆盖
                    wgpu::LoadOp::Load,
                    device,
                );
                pass_count += 1;
            }
        }

        // 最后一个 pass：composite → surface。
        let composite_slot = self.slots.len() - 1;
        self.upload(queue, composite_slot, base);
        self.fullscreen_pass(
            encoder,
            "r3e-postfx-composite",
            &self.composite_pipeline,
            composite_slot,
            &self.composite_source.bind_group,
            target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            device,
        );
        pass_count += 1;

        self.stats = PostFxStats {
            bloom_passes: pass_count - 1,
            composite_passes: 1,
            bloom_levels: if fx.bloom.enabled {
                BLOOM_LEVELS as u32
            } else {
                0
            },
        };
    }

    fn upload(&self, queue: &wgpu::Queue, slot: usize, params: PostFxParams) {
        queue.write_buffer(&self.slots[slot].buffer, 0, bytemuck::bytes_of(&params));
    }

    #[allow(clippy::too_many_arguments)]
    fn fullscreen_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        pipeline: &wgpu::RenderPipeline,
        slot: usize,
        source: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
        _device: &wgpu::Device,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.slots[slot].bind_group, &[]);
        pass.set_bind_group(1, source, &[]);
        // 单三角形覆盖全屏，无顶点/索引缓冲
        pass.draw(0..3, 0..1);
    }
}
