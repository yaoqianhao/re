//! 多视图/分屏逐视图渲染（契约 §6.6 后续阶段落地）。
//!
//! `Renderer::views` 非空时，每个 [`RenderView`] 独立走一遍完整单视图链路
//! （独立 `ViewFilter` → draw/阴影/局部光收集、独立相机 uniform、独立 postfx），
//! 结果写进各自的离屏目标后按 [`Viewport`] 合成到最终目标；文本/UI 是全局
//! 叠加层，在合成后只画一次。单视图默认路径（`views` 为空）保持原有直通行为。

use r3e_core::Scene;

use super::*;

/// 多视图/分屏运行态（集中存放，避免主结构装配文件继续膨胀）。
#[derive(Default)]
pub(crate) struct MultiViewState {
    /// 显式视图列表；空 = 单视图默认路径。
    pub(crate) views: Vec<crate::view::RenderView>,
    /// 逐视图渲染期间的相机覆盖与宽高比。
    pub(crate) camera: Option<r3e_core::Camera>,
    pub(crate) aspect: Option<f32>,
    /// 最近一次逐视图渲染统计。
    pub(crate) stats: Vec<RenderStats>,
    /// 逐视图离屏目标与合成通道（首次使用惰性创建）。
    pub(crate) targets: Vec<super::view_composite::ViewTarget>,
    pub(crate) composite: Option<super::view_composite::ViewCompositePass>,
}

impl Renderer {
    /// 显式视图列表非空时的渲染入口：逐视图独立渲染 → 视口合成 → 全局文本/UI。
    pub(crate) fn render_explicit_views(&mut self, scene: &Scene, output: &wgpu::TextureView) {
        let views = self.multi_view.views.clone();
        if views.is_empty() {
            self.render_single_to_view(scene, output, true);
            return;
        }
        let count = views.len();
        let format = self.config.format;
        let size = self.size;
        if self.multi_view.composite.is_none() {
            self.multi_view.composite = Some(
                crate::renderer::view_composite::ViewCompositePass::new(&self.device, format),
            );
        }
        crate::renderer::view_composite::ViewCompositePass::ensure_targets(
            &self.device,
            &mut self.multi_view.targets,
            count,
            size,
            format,
        );
        // 取出目标列表避免 `&mut self` 与目标借用冲突；渲染结束放回。
        let targets = std::mem::take(&mut self.multi_view.targets);

        let old_channels = self.view_channels;
        let old_camera = self.multi_view.camera;
        let old_aspect = self.multi_view.aspect;
        let mut stats = Vec::with_capacity(count);
        for (i, view) in views.iter().enumerate() {
            let rect = view.viewport.pixel_rect(size);
            if rect.is_empty() {
                stats.push(RenderStats {
                    view_channels: view.channels,
                    frame_index: scene.frame,
                    ..RenderStats::default()
                });
                continue;
            }
            // 每视图独立过滤 + 独立相机/宽高比；`render_single_to_view` 内所有
            // prepare/阴影/postfx 都读这两项，因此收集、光照、阴影自然隔离。
            self.view_channels = view.channels;
            self.multi_view.camera = Some(view.camera);
            self.multi_view.aspect = Some(rect.width as f32 / rect.height.max(1) as f32);
            self.render_single_to_view(scene, &targets[i].view, false);
            stats.push(self.stats);
        }
        self.view_channels = old_channels;
        self.multi_view.camera = old_camera;
        self.multi_view.aspect = old_aspect;

        let bg = scene.background;
        let clear = wgpu::Color {
            r: bg.x as f64,
            g: bg.y as f64,
            b: bg.z as f64,
            a: bg.w as f64,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("r3e-multi-view-encoder"),
            });
        if let Some(composite) = self.multi_view.composite.as_ref() {
            composite.encode(
                &self.device,
                &mut encoder,
                output,
                &targets,
                &views,
                size,
                clear,
            );
        }
        // 文本/UI 是全局叠加层（C23：不按频道过滤），合成后全屏只画一次。
        self.encode_screen_overlays(scene, &mut encoder, output);
        self.queue.submit(Some(encoder.finish()));

        self.multi_view.targets = targets;
        self.multi_view.stats = stats;
        // 兼容旧读数：`stats()` 反映主视图（第一个非空视图，否则第一个）几何统计，
        // 文本/UI 计数来自合成后的全局叠加层。
        let overlay = self.stats;
        if let Some(first) = self
            .multi_view
            .stats
            .iter()
            .find(|s| s.visible_objects > 0 || s.draw_calls > 0)
            .copied()
            .or_else(|| self.multi_view.stats.first().copied())
        {
            let mut primary = first;
            primary.text_glyphs = overlay.text_glyphs;
            primary.text_draws = overlay.text_draws;
            primary.text_missing = overlay.text_missing;
            primary.ui_quads = overlay.ui_quads;
            primary.ui_draws = overlay.ui_draws;
            self.stats = primary;
        }
    }
}
