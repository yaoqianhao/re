//! 内嵌预览的「起 / 换 / 找场景」：从 `ui.rs` 拆出。
//!
//! 拆分原因与 `ui_left.rs` 一致：单文件模型通道（`--live-model`、「打开单个模型…」、
//! 控制台 `:model`）把 `ui.rs` 推过 800 行门禁，而这段「开场 → 装配 → 热切换」
//! 与面板绘制没有耦合，整体搬走最省事。

use super::*;

impl LauncherApp {
    /// 命令行覆盖预览打光（`--live-sun yaw,pitch,intensity[,warmth]`）。
    ///
    /// 直接写面板参数：渲染只认 `profile.lights`，命令行不过是「另一个人先拖了滑块」。
    pub fn set_live_sun(&mut self, lights: LightSettings) {
        self.profile.lights = lights;
    }

    /// 命令行覆盖动画（`--live-anim-clip NAME[:SEC]`）：预览起来后切片段并停在那一刻。
    ///
    /// 只能挂待办：这条命令比预览早（场景是 `--live-model` 那一帧才装配的），如实现在
    /// `LauncherApp::new` 里下发会因为「还没有场景」直接失败。
    pub fn set_live_anim(&mut self, clip: String, time: f32) {
        self.pending_anim = Some((clip, time));
    }

    /// 把挂起的动画覆盖落地。预览没起来就保持挂起（等待别处先起预览）。
    pub(crate) fn apply_pending_anim(&mut self) {
        if !self.live.is_active() {
            return;
        }
        if let Some((clip, time)) = self.pending_anim.take() {
            if !self.live.freeze_animation_at(&clip, time) {
                self.notice = Some(format!("场景里没有片段 `{clip}`"));
            }
        }
    }

    /// 内嵌预览该用多大：命令行覆盖 > 当前预览尺寸（热切换别缩小窗口）> 面板分辨率。
    pub(crate) fn live_target_size(&self) -> (u32, u32) {
        self.live_size_override
            .or_else(|| self.live.size())
            .unwrap_or((self.profile.width, self.profile.height))
    }

    /// 当前选中模型 / 变体对应的预览场景 JSON（`截屏` 与 `生成场景` 都落在 `_frames/`）。
    pub(crate) fn live_scene_path(&self, model_index: usize) -> Option<PathBuf> {
        let model = self.models.get(model_index)?;
        let variant_index = if self.selected_model == Some(model_index) {
            self.selected_variant
        } else {
            model.default_variant()
        };
        let variant = model.variants.get(variant_index)?;
        Some(
            resolve_output_dir(&self.root, &self.output_dir)
                .join("R1")
                .join("_frames")
                .join(format!("_scene_{}_{}_front.json", model.name, variant.name)),
        )
    }

    /// 内嵌预览：场景已在就直接起；不在就先跑一次「生成场景」，
    /// 成功后由 `receive_jobs` 接着起预览（不要求用户点两次）。
    pub(crate) fn begin_live(&mut self, context: &Context) {
        if self.live.is_active() {
            return;
        }
        let Some(index) = self.selected_model else {
            self.notice = Some("请先选择一个模型".to_owned());
            return;
        };
        let Some(scene) = self.live_scene_path(index) else {
            self.notice = Some("当前模型没有可用变体".to_owned());
            return;
        };
        if scene.is_file() {
            self.start_live_with(&scene);
        } else if self.jobs.is_running() {
            self.notice = Some("已有任务运行中，等它结束后再点「内嵌预览」".to_owned());
        } else {
            self.live.set_pending();
            self.start_job(JobAction::Scene, context);
        }
    }

    /// 真正拉起预览（场景文件由调用方保证存在）。
    pub(crate) fn start_live_with(&mut self, scene: &std::path::Path) {
        let size = self.live_target_size();
        // 同进程 GPU 路径：场景由 PreviewHost 装配，渲染器用 eframe 的 wgpu 设备，
        // 画面是一张原生纹理——不再起子进程，也不再需要 RPC 端口。
        match self.live.start(scene, size) {
            Ok(()) => {
                self.notice = None;
                // 顶栏据此显示「正在预览：xxx」（`--live-scene` 直连也会走到）。
                self.scene.current = Some(scene.to_path_buf());
            }
            Err(error) => {
                self.live.set_error(error.clone());
                self.notice = Some(error);
            }
        }
    }

    /// 单个模型文件 → 内嵌预览。不跑 r1_capture，也不要求 `<模型>/<变体>/` 排布。
    pub(crate) fn start_live_model(&mut self, model: &std::path::Path) {
        let size = self.live_target_size();
        match self.live.start_model(model, size) {
            Ok(()) => {
                self.notice = None;
                self.scene.current = Some(model.to_path_buf());
            }
            Err(error) => {
                self.live.set_error(error.clone());
                self.notice = Some(error);
            }
        }
    }

    /// 预览开着时把画面换到「当前选中模型」：优先用已生成的场景 JSON，
    /// 没有就直接按变体目录里的 glb/gltf/fbx 起预览（单文件通道）。
    pub(crate) fn reload_live_selected(&mut self) {
        if !self.live.is_active() {
            self.notice = Some("先点「内嵌预览」把预览开起来".to_owned());
            return;
        }
        let Some(index) = self.selected_model else {
            self.notice = Some("请先在左栏选择一个模型".to_owned());
            return;
        };
        let Some(scene) = self.live_scene_path(index) else {
            self.notice = Some("当前模型没有可用变体".to_owned());
            return;
        };
        if scene.is_file() {
            self.start_live_with(&scene);
        } else if let Some(file) = self.selected_model_file() {
            self.start_live_model(&file);
        } else {
            self.notice = Some("该模型还没有场景 JSON：先点「生成场景」再加载".to_owned());
        }
    }

    /// 当前选中模型 / 变体目录里的第一个 glb/gltf/fbx（单文件预览的兜底入口）。
    fn selected_model_file(&self) -> Option<PathBuf> {
        let model = self.models.get(self.selected_model?)?;
        // 变体下标可能因为换库失效：越界就退回该模型的默认变体。
        let variant = model
            .variants
            .get(self.selected_variant)
            .or_else(|| model.variants.get(model.default_variant()))?;
        let dir = resolve_output_dir(&self.root, &self.models_root)
            .join(&model.name)
            .join(&variant.name);
        std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| crate::filepick::is_model_file(path))
    }
}
