//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;

impl EngineApp {
    pub(crate) fn enable_quality_capture(
        &mut self,
        capture: crate::quality_capture::QualityCapture,
    ) -> Result<(), String> {
        if let Some(error) = &self.script_load_error {
            return Err(format!("script initialization failed: {error}"));
        }
        if let Some(error) = &self.scripts.last_error {
            return Err(format!("script initialization failed: {error}"));
        }
        self.fixed_dt = Some(HEADLESS_FIXED_DT);
        self.quality_capture = Some(capture);
        Ok(())
    }

    pub(crate) fn quality_result(&self) -> Result<(), String> {
        if let Some(error) = &self.quality_error {
            Err(error.clone())
        } else if self.quality_capture.is_some() && !self.quality_complete {
            Err("quality capture ended before completion".into())
        } else {
            Ok(())
        }
    }

    pub(crate) fn fail_quality(&mut self, error: impl Into<String>) {
        if self.quality_capture.is_some() && self.quality_error.is_none() {
            let error = error.into();
            log::error!("quality capture invalidated: {error}");
            self.quality_error = Some(error);
            self.exit_pending = true;
        }
    }

    /// 处理终端输入：一行 Rhai 代码，立即作用于当前场景。
    pub(crate) fn pump_console(&mut self) {
        while let Ok(line) = self.console.try_recv() {
            let line = line.trim().to_string();
            if line.is_empty() {
                continue;
            }
            // 预览流：`@` 开头的控制行是相机指令，且**不暂停**脚本——拖相机时
            // 动画要继续跑；普通控制台行暂停脚本是给逐帧调试用的，两者不能混。
            if self.preview.is_some() && line.starts_with('@') {
                if !self.apply_preview_command(&line) {
                    log::warn!("预览流指令无法解析: {line}");
                }
                continue;
            }
            if self.quality_capture.is_some() {
                self.fail_quality("console input received");
                return;
            }
            if !self.paused {
                self.paused = true;
                log::info!("收到控制台指令，已暂停脚本驱动（空格恢复）");
            }
            match self.scripts.eval(&line) {
                Ok(value) => {
                    if value.is_unit() {
                        println!("[repl] ok");
                    } else {
                        println!("[repl] {value}");
                    }
                }
                Err(e) => println!("[repl] 执行失败: {e}"),
            }
        }
    }

    /// 消化本帧待处理的编辑器请求：一条请求 = 一次调度，结果由服务端回写。
    ///
    /// 每帧最多 `rpc_max_per_frame` 条，避免编辑器的高频请求把一帧拖成几百毫秒；
    /// 剩下的留在服务端有界队列里，溢出时服务端会明确回 `BUSY` 而不是无限堆内存。
    pub(crate) fn drain_editor_jobs(&mut self) {
        // 服务端临时摘下：`EngineAccess` 要 `&mut self.scripts` / `&mut self.renderer`，
        // 而服务端就住在 `self` 里。摘出来即独占，归还时没有别名借用。
        let Some(mut service) = self.editor.take() else {
            return;
        };
        let fps = if self.last_dt_ms > 0.0 {
            1000.0 / self.last_dt_ms
        } else {
            0.0
        };
        // 先算好落盘目录：`capture_dir()` 借用整个 `self`，不能和下面
        // `self.renderer.as_mut()` 同时出现在同一个结构体字面量里。
        let capture_dir = self.capture_dir();
        // 网格来源要单独提到循环外：`assets` 的 `RefCell` 借用只在这一行发生，
        // 不跟着每份 `EngineAccess` 走，免得与 `&mut self.scripts` 抢守卫。
        let meshes: Arc<dyn MeshProvider> =
            Arc::clone(&self.assets.borrow()) as Arc<dyn MeshProvider>;
        for _ in 0..self.rpc_max_per_frame {
            let access = EngineAccess {
                scene: &self.scene,
                physics: &self.physics,
                audio: &self.audio,
                meshes: Some(Arc::clone(&meshes)),
                // 资产库槽位：`asset.import` 靠它换库，因此给的是槽位本身而不是快照。
                assets: Some(&self.assets),
                scripts: &mut self.scripts,
                renderer: self.renderer.as_mut(),
                // 粒子实例表给的是**同一份**：编辑器 spawn 的实例下一帧就由主循环
                // 推进、由渲染器画出来，不存在第二套实例表。
                particles: Some(&mut self.particles),
                frame_ms: self.frame_times.snapshot(),
                capture_dir: capture_dir.clone(),
                scene_label: self.scene_path.display().to_string(),
                script_label: self.script_path.display().to_string(),
                frames: self.frame_index,
                fps,
                uptime_ms: (self.time * 1000.0).round() as u64,
                paused: self.paused,
            };
            // `poll_one` 返回 false 表示「没有待办了」，本帧到此为止。
            if !service.poll_one(access) {
                break;
            }
        }
        self.editor = Some(service);
    }

    /// `capture.frame` 不传 path 时的落盘目录：场景文件旁的 `captures/`。
    ///
    /// 放在场景目录而不是进程 cwd，是为了「打开哪个场景，截图就落在哪个工程里」，
    /// 回归基线也能顺手找到上一轮的画面。
    pub(crate) fn capture_dir(&self) -> PathBuf {
        let base = self
            .scene_path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("captures")
    }

    /// 窗口尺寸：`--window-size` 给的是**物理像素**（不随 DPI 缩放变），
    /// 未指定时沿用历史口径 1280x720 逻辑尺寸。
    pub(crate) fn window_attrs_size(&self) -> winit::dpi::Size {
        match self.window_size {
            Some((width, height)) => {
                winit::dpi::PhysicalSize::new(width.max(1), height.max(1)).into()
            }
            None => winit::dpi::LogicalSize::new(1280.0, 720.0).into(),
        }
    }

    /// `--capture-frame`：跑到 `--capture-after` 帧后截一张图并退出。
    ///
    /// 复用 [`crate::capture::capture_to_file`]——回归用例拍到的图必须与编辑器
    /// `capture.frame` 拍到的是同一口径（同一段离屏渲染 + 落盘 + 空文件自检），
    /// 否则「基线」就没有意义。所以这条链路住在 runtime，而不是编辑器宿主里。
    pub(crate) fn capture_frame_now(&mut self, path: &Path) {
        self.capture_done = true;
        let target = match absolute_path(path) {
            Ok(target) => target,
            Err(err) => {
                log::error!("[capture] 第 {} 帧截图失败: {err}", self.frame_index);
                self.exit_pending = true;
                std::process::exit(2);
            }
        };
        // 渲染器与场景是不同字段，可以同时借；没有渲染器（无窗口 / GPU 未就绪）
        // 一律按失败上报，绝不能让 exit(0) 掩盖「一张图都没拍出来」。
        let result = match self.renderer.as_mut() {
            Some(renderer) => {
                let scene = self.scene.borrow();
                capture_to_file(renderer, &scene, &target)
            }
            None => Err("渲染器未初始化（窗口 / GPU 未就绪），当前进程无法截图".to_string()),
        };
        match result {
            Ok(info) => {
                // 一起打出本帧的绘制统计：像素基线挂掉时，先要能区分
                // 「画了但颜色不对」和「一个 draw 都没提交」。
                let draws = self
                    .renderer
                    .as_ref()
                    .map(|r| r.stats())
                    .map(|s| {
                        format!(
                            " | draws={} instances={} culled={} cull_unknown={} \
                             morph={}/{}f norm={} inflate={:.3} mask={}/{} dropped={}",
                            s.draw_calls,
                            s.instances,
                            s.culled,
                            s.cull_unknown,
                            s.morph_instances,
                            s.morph_floats,
                            s.morph_normalized,
                            s.morph_cull_inflate,
                            s.morph_masked,
                            s.morph_masked_shapes,
                            // 方案 §4.6：追加字段，原有 token 顺序与语义不动
                            s.morph_dropped
                        )
                    })
                    .unwrap_or_default();
                log::info!(
                    "[capture] 第 {} 帧截图完成: t={:.3}s dt={:.3}ms {}x{} {} bytes -> {}{}",
                    self.frame_index,
                    self.time,
                    self.last_dt_ms,
                    info.width,
                    info.height,
                    info.bytes,
                    info.path.display(),
                    draws
                )
            }
            Err(err) => {
                // 截图失败必须是非零退出码：回归脚本靠退出码 + 文件存在性区分
                // 「本机没有 GPU，跳过」和「拍了但坏了」。
                log::error!("[capture] 第 {} 帧截图失败: {err}", self.frame_index);
                self.exit_pending = true;
                std::process::exit(2);
            }
        }
        self.exit_pending = true;
    }
}
