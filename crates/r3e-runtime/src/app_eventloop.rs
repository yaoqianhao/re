//! winit ApplicationHandler 实现（从 app.rs 拆出）。

use super::*;

impl ApplicationHandler for EngineApp {
    /// Android 切后台 / 旋转 / 分屏：系统会销毁 surface，必须把「渲染器 + 窗口」一起丢掉
    /// （先 drop 渲染器：surface 归它持有），回前台由 [`Self::resumed`] 原路重建。
    ///
    /// 桌面平台不会收到这个回调，行为与之前逐位一致。
    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        if self.window.is_none() && self.renderer.is_none() {
            return;
        }
        log::info!("suspended：释放渲染器与窗口，等待 resumed 重建");
        self.renderer = None;
        self.window = None;
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = Window::default_attributes()
            .with_title("r3e — Rust 3D Engine")
            .with_inner_size(self.window_attrs_size())
            // 预览流：窗口只用来拿 GPU 设备（surface 一帧都不呈现），
            // 从第一个像素起就隐藏——用户只会看到启动器里内嵌的那块画面。
            .with_visible(self.preview.is_none());

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                log::error!("创建窗口失败: {e}");
                event_loop.exit();
                return;
            }
        };

        match Renderer::new(window.clone()) {
            Ok(mut renderer) => {
                log::info!("渲染器就绪: {}x{}", renderer.size().0, renderer.size().1);
                // 扩展四十三：后端 / 特性协商结果一行入日志，真机验收直接抓这一行。
                log::info!("{}", renderer.caps_line());
                if let Some(capture) = self.quality_capture.as_mut() {
                    capture.add_metadata("renderer", renderer.caps_line());
                    capture.add_metadata("present_mode", renderer.present_mode_name());
                    capture.add_metadata(
                        "window_pixels",
                        format!("{}x{}", renderer.size().0, renderer.size().1),
                    );
                    capture.add_metadata("scale_factor", window.scale_factor().to_string());
                }
                let library = self.assets.borrow().clone();
                if !library.is_empty() {
                    renderer.set_asset_library(library.clone());
                    log::info!(
                        "渲染层已接入资产库: {} 个资产 / {} 个资产节点",
                        library.len(),
                        self.asset_nodes.borrow().len()
                    );
                }
                // UI 图片：应用层提供解码器，渲染层只消费 TextureImage
                renderer.set_ui_image_provider(Arc::new(FsUiImageProvider {
                    root: self.project_root.clone(),
                }));
                // --font：显式指定字体（不指定时 TextPass 已自动加载系统中文字体）
                if !self.cli_fonts.is_empty() {
                    match renderer.load_text_fonts(&self.cli_fonts) {
                        Ok(()) => {
                            log::info!("文本字体已替换: {:?}", renderer.text().font_sources())
                        }
                        Err(e) => log::warn!("--font 加载失败，继续用系统字体: {e}"),
                    }
                }
                log::info!(
                    "文本通道就绪（字体 {:?}，图集 {} 页）",
                    renderer.text().font_sources(),
                    renderer.text().atlas_pages()
                );
                self.renderer = Some(renderer);
            }
            Err(e) => {
                log::error!("渲染器初始化失败: {e}");
                // 扩展四十三 / 四十四：钉了后端却起不来，不是「本机没显卡」（那种情况留给
                if r3e_render::backend_was_explicitly_requested()
                    || r3e_render::api_was_explicitly_requested()
                {
                    std::process::exit(3);
                }
                event_loop.exit();
                return;
            }
        }

        self.last_frame = Instant::now();
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let capturing = self
            .quality_capture
            .as_ref()
            .is_some_and(|capture| capture.started());
        if self.quality_capture.is_some()
            && !capturing
            && matches!(
                &event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::CursorMoved { .. }
            )
        {
            return;
        }
        if capturing {
            // Unattended automation cannot keep OS focus/cursor completely still.
            use quality_capture_guard::{capture_invalid_reason, CaptureEventClass};
            let unattended = std::env::var_os("R3E_QUALITY_UNATTENDED").is_some();
            let class = match &event {
                WindowEvent::CloseRequested => CaptureEventClass::Close,
                WindowEvent::Focused(false) => CaptureEventClass::FocusLost,
                WindowEvent::ScaleFactorChanged { .. } => CaptureEventClass::ScaleChanged,
                WindowEvent::Resized(size) => CaptureEventClass::Resized {
                    width: size.width,
                    height: size.height,
                },
                WindowEvent::KeyboardInput { .. } => CaptureEventClass::Keyboard,
                WindowEvent::MouseInput { .. } => CaptureEventClass::MouseButton,
                WindowEvent::MouseWheel { .. } => CaptureEventClass::MouseWheel,
                WindowEvent::CursorMoved { .. } => CaptureEventClass::CursorMoved,
                _ => CaptureEventClass::Other,
            };
            if let Some(reason) = capture_invalid_reason(class, unattended, self.window_size) {
                self.fail_quality(reason);
                event_loop.exit();
                return;
            }
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.handle_key(
                    event_loop,
                    event.logical_key,
                    event.physical_key,
                    event.state,
                    event.repeat,
                );
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_cursor_moved(position.x, position.y);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.handle_mouse_button(button, state);
            }
            WindowEvent::Focused(false) => {
                // 失焦后收不到松开事件，主动清掉鼠标 / 键盘 / 手柄的持续按下状态，
                // 避免按住键切窗口后卡键（键盘的边沿也一并清掉，不会补发一次"抬起"）
                self.input.borrow_mut().reset_held();
                // 触屏同理：摇杆与手势归属一并清掉，否则「按住摇杆切后台」会让角色一直走。
                self.touch.reset();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 60.0,
                };
                // FP5-B：快照永远更新（脚本 `scroll()` 可读）；相机缩放由 `apply_zoom`
                // 内部按 `input.camera` 门控。
                super::app_input::record_scroll(&mut self.input.borrow_mut(), amount);
                self.apply_zoom(amount);
            }
            WindowEvent::Touch(touch) => {
                // 触屏：物理像素换算与手势归属都在 handle_touch 里，相机/移动与鼠标同路。
                self.handle_touch(touch);
            }
            WindowEvent::RedrawRequested => {
                // 预览流由 `about_to_wait` 节拍驱动（隐藏窗口没有可靠的重绘事件），
                // 这里直接放行，免得同一帧被推进两次。
                if self.preview.is_some() {
                    return;
                }
                if self.quality_capture.is_some() {
                    use quality_capture_guard::capture_focus_valid;
                    let unattended = std::env::var_os("R3E_QUALITY_UNATTENDED").is_some();
                    let focused = self
                        .window
                        .as_ref()
                        .is_some_and(|window| window.has_focus());
                    if !capture_focus_valid(focused, unattended) {
                        if capturing {
                            self.fail_quality("window is not focused");
                            event_loop.exit();
                        }
                        return;
                    }
                    if self.window.as_ref().map(|window| {
                        let size = window.inner_size();
                        (size.width, size.height)
                    }) != self.window_size
                    {
                        self.fail_quality("actual window size differs from requested size");
                        event_loop.exit();
                        return;
                    }
                }
                self.watch_files();
                if self.quality_error.is_some() {
                    event_loop.exit();
                    return;
                }
                self.step_and_render();
                if self.exit_pending {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // 预览流：靠 `ControlFlow::Poll` 在这里按目标帧率推帧。不能用
        // `request_redraw` —— 隐藏窗口在 Windows 上没有 WM_PAINT，
        // 那条路会让流一帧都发不出来。
        if self.preview.is_some() {
            if self.exit_pending || self.renderer.is_none() {
                event_loop.exit();
                return;
            }
            if let Some(preview) = self.preview.as_mut() {
                preview.wait_frame_slot();
            }
            self.step_and_render();
            if self.exit_pending {
                event_loop.exit();
            }
            return;
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}
