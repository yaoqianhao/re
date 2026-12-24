//! `Renderer::resize`：窗口/离屏目标换尺寸时重建所有「绑定尺寸」的附件。
//!
//! 从 `buffers.rs` 拆出：这里关心的是「哪些资源与尺寸强耦合」，与缓冲创建
//! 本身不是一件事；分开也让 buffers 回到 800 行以内。

use super::*;

impl Renderer {
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if (width, height) == self.size {
            return;
        }
        self.size = (width, height);
        self.config.width = width;
        self.config.height = height;
        // 离屏构造没有 swapchain：只重建尺寸相关附件，不配置 surface。
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
        let (depth_texture, depth_view) = create_depth_target(&self.device, width, height);
        self.depth_texture = depth_texture;
        self.depth_view = depth_view;
        // 扩展二十二：金字塔绑的是旧尺寸的深度，换尺寸后必须作废，
        // 否则会拿旧画面的 tile 去剔新画面的物件（误剔）
        self.occlusion.reset();
        // 扩展十九：MSAA 附件与窗口同尺寸，必须一起重建，否则 resolve 目标尺寸对不上
        let (msaa_color, msaa_color_view, msaa_depth, msaa_depth_view) =
            create_msaa_targets(&self.device, width, height);
        self._msaa_color = msaa_color;
        self.msaa_color_view = msaa_color_view;
        self._msaa_depth = msaa_depth;
        self.msaa_depth_view = msaa_depth_view;
        // KHR_materials_unlit 掩码目标：与 HDR 同尺寸，必须一起重建。
        let (unlit_mask_texture, unlit_mask_view) =
            create_unlit_mask_target(&self.device, width, height);
        self.unlit_mask_texture = unlit_mask_texture;
        self.unlit_mask_view = unlit_mask_view;
        // 后处理的离屏目标必须一起重建：纹理不能原地 resize，
        // 不重建就会继续按旧尺寸采样，画面被拉成旧分辨率的内容。
        self.postfx.resize(&self.device, width, height);
        // 遮蔽图与深度图同尺寸，必须跟着一起换
        self.ssao
            .resize(&self.device, width, height, &self.depth_view);
        // B7a：散射图是半分辨率，深度绑定组也握着旧视图，必须一起重建
        self.volfog
            .resize(&self.device, width, height, &self.depth_view);
        // B8：遮挡图是半分辨率，两个绑定组都握着旧视图，必须一起重建
        self.god_rays.resize(
            &self.device,
            (width, height),
            self.postfx.hdr_view(),
            &self.depth_view,
        );
        // P9 造边的深度绑定组握着旧视图，必须一起重建。
        self.edge_pass
            .resize(&self.device, (width, height), &self.depth_view);
        // C-4 散射 LUT 与深度绑定组同样握着旧视图，一起重建。
        self.scatter_pass
            .resize(&self.device, (width, height), &self.depth_view);
        // 透射快照与 mip pass 都与尺寸强耦合（层数按尺寸算）：
        // 每帧 copy 的 extent 与透射绑定组都按 `self.size` 走，不换会撞校验。
        let (snapshot, snapshot_view, snapshot_mip_pass) =
            transmission_pass::create_scene_snapshot(&self.device, (width, height));
        self.scene_snapshot = snapshot;
        self.scene_snapshot_view = snapshot_view;
        self.snapshot_mip_pass = snapshot_mip_pass;
        log::debug!("窗口尺寸变化: {width}x{height}");
    }
}
