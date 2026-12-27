//! 后处理 + 叠加层（splat / 文本 / UI）的逐帧编码。
//!
//! 从 `frame.rs` 拆出：`render_to_view` 的后半段只依赖 `scene`、`encoder` 与输出
//! `view`，与前半段收集/阴影无共享局部变量，拆开后两边都离 800 行门禁有余量。

use super::*;
use r3e_core::Scene;

impl Renderer {
    /// 副通道收口：散射、体积雾、God Rays、SSAO、描边、composite、splat、文本与 UI。
    pub(crate) fn encode_post_and_overlays(
        &mut self,
        scene: &Scene,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        draw_overlays: bool,
    ) {
        let camera = self.active_camera(scene);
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
                encoder,
                self.postfx.hdr_view(),
                scatter_radius,
                // 遮挡判据：散射表面与主深度差的 NDC 阈值。
                0.02,
                &camera,
            );
        }
        self.stats.scatter = self.scatter_pass.stats();
        // B7a L4：体积雾场夹在「主通道画完」与「composite 写 surface」之间。
        let volfog_settings = scene.volumetric_fog.unwrap_or_default();
        self.volfog.render(
            &self.device,
            &self.queue,
            encoder,
            self.postfx.hdr_view(),
            &camera,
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
            crate::god_rays::project_sun_uv(&camera, sun_dir)
        });
        self.god_rays.render(
            &self.device,
            &self.queue,
            encoder,
            self.postfx.hdr_view(),
            scene.god_rays.as_ref(),
            god_uv,
            camera.aspect,
        );
        self.stats.god_rays = self.god_rays.stats();
        // 扩展十七：遮蔽夹在「主通道画完」与「composite 写 surface」之间。
        // 早一步深度还没写满，晚一步就没有第二个通道能把它乘回颜色了。
        self.ssao
            .render(&self.queue, encoder, &camera, &postfx_settings.ssao);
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
            encoder,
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
        self.postfx
            .render(&self.device, &self.queue, encoder, view, &postfx_settings);
        self.stats.postfx = self.postfx.stats();
        // B8-b / A-1：splat 在 composite **之后**才叠上去。
        //
        // 它不是「场景里的一块亮面」，而是显示域图层：`colorSpace` 只有
        // `srgb_rec709_display` / `lin_rec709_display`，值本身就是屏幕上该有的读数。
        // 所以既不该被雾 / 遮蔽 / 描边改写，也不该被本帧的 exposure / tonemap 乘一遍
        // —— 那样同一个 splat 在换曝光时会变暗变亮，而它的颜色是数据给定的。
        self.encode_splats(encoder, view);
        if draw_overlays {
            self.encode_screen_overlays(scene, encoder, view);
        }
    }

    /// 全局屏幕空间叠加层（文本 + UI，C23：不按频道过滤）：单视图在 postfx 之后
    /// 调用一次；多视图在所有视口合成到最终目标之后只调用一次。
    pub(crate) fn encode_screen_overlays(
        &mut self,
        scene: &Scene,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) {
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
            self.ui
                .render(&self.device, &self.queue, encoder, view, uis, self.size);
            self.text
                .render(&self.device, &self.queue, encoder, view, texts, self.size);
        } else {
            self.text
                .render(&self.device, &self.queue, encoder, view, texts, self.size);
            self.ui
                .render(&self.device, &self.queue, encoder, view, uis, self.size);
        }
        // 统计在真正提交后读取，避免拿到上一帧的数值
        let text_stats = self.text.stats();
        self.stats.text_glyphs = text_stats.glyphs;
        self.stats.text_draws = text_stats.draw_calls;
        self.stats.text_missing = text_stats.missing;
        let ui_stats = self.ui.stats();
        self.stats.ui_quads = ui_stats.quads;
        self.stats.ui_draws = ui_stats.draw_calls;
    }
}
