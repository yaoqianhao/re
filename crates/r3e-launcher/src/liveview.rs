//! 内嵌实时预览（wgpu 31 统一版）：引擎与启动器共用**同一个 wgpu 设备**，
//! 画面渲进一张原生纹理，再由 egui-wgpu 注册成 `TextureId` 直接贴到界面上。
//!
//! 与旧方案（子进程渲染 → CPU 读回 → 回环 TCP）的差别是本质性的：
//! * 帧不离开 GPU——没有每帧几 MB 的读回与管道拷贝，也没有同步等待；
//! * 没有第二个进程，场景在启动器里装配（`r3e_runtime::PreviewHost`），
//!   相机改动就是一次普通的场景写入；
//! * 启动器与引擎的 wgpu 版本必须同源：根 `[patch.crates-io]` 把 egui-wgpu 0.38.1
//!   换成 vendored 副本并升到 wgpu 31，与 workspace `wgpu = "31.0"` 对齐。

use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Context, Pos2, Rect, Sense};
use eframe::egui_wgpu::RenderState;
use eframe::wgpu;
use r3e_render::Renderer;
use r3e_runtime::preview_host::PreviewAnimCommand;
use r3e_runtime::preview_host::PreviewAnimation;
use r3e_runtime::preview_host::PreviewLights;
use r3e_runtime::preview_host::ScenePostFx;
use r3e_runtime::preview_particles::PreviewParticles;
use r3e_runtime::PreviewHost;

/// 一次预览会话：场景 + 渲染器 + 目标纹理。
struct Preview {
    host: PreviewHost,
    renderer: Renderer,
    /// 纹理本体必须留住：egui 那边只握着 `TextureView` 注册来的 `TextureId`。
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    texture_id: egui::TextureId,
    size: (u32, u32),
    /// 场景 JSON 自带的后处理段（勾掉「套用面板后处理」时回到这份值）。
    scene_postfx: Option<ScenePostFx>,
    /// 已经写进场景的那一份，用来避免重复写。
    applied_postfx: Option<ScenePostFx>,
    /// 已经写进场景的光源那一份（勾掉「套用面板光源」时要回到装配值，见 `restore_lights`）。
    applied_lights: Option<PreviewLights>,
}

/// 内嵌实时预览面板的全部状态。
pub struct LivePanel {
    /// eframe 的 wgpu 设备（`CreationContext::wgpu_render_state`）。
    /// 预览不自己开设备——开了就不是同一张卡上的同一条队列，纹理没法共享。
    gpu: Option<RenderState>,
    preview: Option<Preview>,
    /// 「先补一次场景再预览」的挂起标记。
    pending: bool,
    error: Option<String>,
    /// 目标帧率（只决定重绘节奏，不改变渲染内容）。
    pub fps: u32,
    /// 是否把参数面板的后处理参数套到预览上（关掉就看场景 JSON 原值）。
    apply_panel_postfx: bool,
    /// 是否把参数面板的光源旋钮套到预览上（关掉就回到装配时的打光）。
    apply_panel_lights: bool,
    /// 是否推进动画时间（关掉就冻结在当前播放头，便于对像素 / 看姿势）。
    anim_enabled: bool,
    /// 上一帧的时刻，用来算 `dt`（渲染节奏由 `fps` 控制，不按固定步长）。
    last_tick: Instant,
    /// 轨道相机：绕 `target` 的球坐标（度 / 场景单位）。
    azimuth: f32,
    elevation: f32,
    distance: f32,
    target: [f32; 3],
    /// 相机上一次下发的值，没变就不重复写场景。
    last_sent: Option<[f32; 6]>,
    frames: u64,
    fps_mark: (u64, Instant),
    measured_fps: f32,
    /// 验收用：渲满 N 帧后写一张 PNG 并退出（`--live-capture`）。
    capture: Option<(u64, std::path::PathBuf)>,
}

impl Default for LivePanel {
    fn default() -> Self {
        Self {
            gpu: None,
            preview: None,
            pending: false,
            error: None,
            fps: 60,
            apply_panel_postfx: true,
            apply_panel_lights: true,
            anim_enabled: true,
            last_tick: Instant::now(),
            azimuth: 35.0,
            elevation: 18.0,
            distance: 2.5,
            target: [0.0, 0.0, 0.0],
            last_sent: None,
            frames: 0,
            fps_mark: (0, Instant::now()),
            measured_fps: 0.0,
            capture: None,
        }
    }
}

impl LivePanel {
    /// 由 `LauncherApp::new` 注入 eframe 的 wgpu 设备。
    pub fn set_gpu(&mut self, gpu: Option<RenderState>) {
        self.gpu = gpu;
    }

    pub fn is_active(&self) -> bool {
        self.preview.is_some()
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn clear_pending(&mut self) {
        self.pending = false;
    }

    pub fn set_pending(&mut self) {
        self.pending = true;
    }

    /// 画「内嵌预览 / 停止」按钮；返回 true 表示用户点了开始。
    pub fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let mut start = false;
        ui.horizontal(|ui| {
            if let Some(preview) = &self.preview {
                if ui.button("停止内嵌预览").clicked() {
                    self.stop();
                    return;
                }
                ui.label(format!(
                    "实时 {}x{} / {:.0} fps",
                    preview.size.0, preview.size.1, self.measured_fps
                ));
            } else if ui.button("内嵌预览").clicked() {
                start = true;
            }
            ui.label("帧率");
            ui.add(egui::DragValue::new(&mut self.fps).range(1..=240));
            ui.checkbox(&mut self.apply_panel_postfx, "套用面板后处理")
                .on_hover_text("勾选时右侧面板的色调映射 / 曝光 / Bloom / SSAO / FXAA 实时作用到预览；取消则按场景 JSON 原值渲染");
            ui.checkbox(&mut self.apply_panel_lights, "套用面板光源")
                .on_hover_text("勾选时右侧「光源」的方位 / 高度 / 强度 / 色温 / 环境实时作用到预览；取消则回到场景装配时的打光");
        });
        start
    }

    /// 起内嵌预览。`scene` 必须是已存在的场景 JSON（`_scene_*_front.json`）。
    pub fn start(&mut self, scene: &Path, size: (u32, u32)) -> Result<(), String> {
        let host = PreviewHost::load(scene, None)?;
        self.install(host, size)
    }

    /// 用**单个** glb/gltf/fbx 起预览：不需要场景 JSON，也不要求 `<模型>/<变体>/` 排布。
    ///
    /// 启动器的「打开单个模型…」与「加载选中模型」都走这条；装配细节见
    /// [`PreviewHost::load_model`]（含按 AABB 归一化取景）。
    pub fn start_model(&mut self, model: &Path, size: (u32, u32)) -> Result<(), String> {
        let host = PreviewHost::load_model(model)?;
        self.install(host, size)
    }

    /// 用**单个** RON 粒子特效起预览（左栏「特效」页）。
    ///
    /// 装配细节见 [`PreviewHost::load_effect`]：场景是现造的固定取景，特效挂世界原点。
    pub fn start_effect(&mut self, effect: &Path, size: (u32, u32)) -> Result<(), String> {
        let host = PreviewHost::load_effect(effect)?;
        self.install(host, size)
    }

    /// 可变粒子实例：只用于播放控制（暂停 / 单步 / 重播），不含属性编辑。
    pub fn particles_mut(&mut self) -> Option<&mut PreviewParticles> {
        self.preview.as_mut()?.host.particles_mut()
    }

    /// 预览当前渲染尺寸（未预览时为 `None`）——「加载选中模型」按它热切换。
    pub fn size(&self) -> Option<(u32, u32)> {
        self.preview.as_ref().map(|preview| preview.size)
    }

    /// 装配好的场景 → 渲染器 / 原生纹理 / 轨道相机。`start` 与 `start_model` 共用。
    fn install(&mut self, host: PreviewHost, size: (u32, u32)) -> Result<(), String> {
        self.stop();
        self.error = None;
        if size.0 == 0 || size.1 == 0 {
            return Err("预览分辨率不能为 0".to_owned());
        }
        let gpu = self
            .gpu
            .clone()
            .ok_or_else(|| "启动器没有 wgpu 设备（需要 eframe 的 Wgpu 后端）".to_owned())?;
        // 场景自带的后处理段：勾掉「套用面板后处理」时回到这份值。
        let scene_postfx = host.with_scene(|scene| scene.postfx);

        // 与引擎同一 device / queue：这是「纹理能直接给 egui 用」的前提。
        let info = r3e_render::gfx::info_from_adapter(&gpu.adapter);
        let mut renderer = Renderer::new_offscreen(
            gpu.device.clone(),
            gpu.queue.clone(),
            info,
            gpu.target_format,
            size,
        );
        renderer.set_asset_library(host.asset_library());
        // 特效贴图（`fog_cloud.png` 一类）相对特效文件写，按同一基准解析；
        // 模型预览没有这一层（贴图走资产库），`None` 时保持渲染器原样。
        if let Some(provider) = host.image_provider() {
            renderer.set_ui_image_provider(provider);
        }

        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-launcher-preview"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.target_format,
            // RENDER_ATTACHMENT 给引擎画，TEXTURE_BINDING 给 egui 采样。
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let texture_id = gpu.renderer.write().register_native_texture(
            &gpu.device,
            &view,
            wgpu::FilterMode::Linear,
        );

        // 相机初值取场景里声明的相机：第一帧与「启动引擎」看到的画面一致。
        let (position, target) = host.with_scene(|scene| {
            (
                scene.camera.position.to_array(),
                scene.camera.target.to_array(),
            )
        });
        self.set_orbit(position, target);

        self.preview = Some(Preview {
            host,
            renderer,
            _texture: texture,
            view,
            texture_id,
            size,
            scene_postfx,
            applied_postfx: scene_postfx,
            // 装配时的打光由 `PreviewHost` 自己记住（`restore_lights`），这里只标记
            // 「面板光源尚未下发」，第一帧就会写一遍面板值。
            applied_lights: None,
        });
        self.frames = 0;
        self.last_sent = None;
        self.fps_mark = (0, Instant::now());
        Ok(())
    }

    pub fn stop(&mut self) {
        self.preview = None;
        self.last_sent = None;
        self.measured_fps = 0.0;
    }

    /// 场景相机 → 轨道参数。
    fn set_orbit(&mut self, position: [f32; 3], target: [f32; 3]) {
        let offset = [
            position[0] - target[0],
            position[1] - target[1],
            position[2] - target[2],
        ];
        let distance = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2])
            .sqrt()
            .max(0.05);
        self.target = target;
        self.distance = distance;
        self.azimuth = offset[0].atan2(offset[2]).to_degrees();
        self.elevation = (offset[1] / distance).clamp(-1.0, 1.0).asin().to_degrees();
    }

    /// 轨道参数 → 相机绝对位姿，写进场景。值没变就不写。
    fn apply_camera(&mut self) {
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let (sin_a, cos_a) = self.azimuth.to_radians().sin_cos();
        let (sin_e, cos_e) = self.elevation.to_radians().sin_cos();
        let command = [
            self.target[0] + self.distance * cos_e * sin_a,
            self.target[1] + self.distance * sin_e,
            self.target[2] + self.distance * cos_e * cos_a,
            self.target[0],
            self.target[1],
            self.target[2],
        ];
        if self.last_sent == Some(command) {
            return;
        }
        preview.host.set_camera(
            [command[0], command[1], command[2]],
            [command[3], command[4], command[5]],
        );
        self.last_sent = Some(command);
    }

    /// 面板光源 → 预览场景的 `light` / `environment`。只在值变化时写。
    ///
    /// 勾掉「套用面板光源」时调 [`PreviewHost::restore_lights`] 回到装配值——这里不能
    /// 像后处理那样「写 None」，因为光源不是一个可空的段。
    fn sync_lights(&mut self, panel: Option<PreviewLights>) {
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        if !self.apply_panel_lights {
            if preview.applied_lights.is_some() {
                preview.host.restore_lights();
                preview.applied_lights = None;
            }
            return;
        }
        let Some(wanted) = panel else {
            return;
        };
        if preview.applied_lights == Some(wanted) {
            return;
        }
        preview.host.set_lights(wanted);
        preview.applied_lights = Some(wanted);
    }

    /// 当前预览里的动画实例快照（面板没开预览时为空）。
    pub fn animations(&self) -> Vec<PreviewAnimation> {
        self.preview
            .as_ref()
            .map(|preview| preview.host.animations())
            .unwrap_or_default()
    }

    /// 下发一次动画控制（播放 / 换片段 / 跳时间 / 速度 / 循环）。
    pub fn control_animation(&mut self, command: PreviewAnimCommand) -> bool {
        self.preview
            .as_mut()
            .is_some_and(|preview| preview.host.control_animation(&command))
    }

    /// 命令行验收：切到指定片段并停在 `time`（`--live-anim-clip` 用）。
    pub fn freeze_animation_at(&mut self, clip: &str, time: f32) -> bool {
        self.preview
            .as_mut()
            .is_some_and(|preview| preview.host.freeze_animation_at(clip, time))
    }

    /// 面板上的「播放动画」开关。
    pub fn anim_enabled_mut(&mut self) -> &mut bool {
        &mut self.anim_enabled
    }

    /// 时间推进：交给 `PreviewHost::advance_animation`，全暂停时它一次不写场景。
    ///
    /// `dt` 按真实帧间隔算（预览的渲染节奏就是墙上时间），但夹在 0.1s 以内——
    /// 切场景 / 拖窗口卡一帧之后，动画不该一下跨过大半秒。返回值给粒子复用同一份
    /// `dt`：两条通道共用一个时钟，否则第二次取 `Instant::now()` 会拿到 ~0。
    fn drive_animation(&mut self) -> f32 {
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.last_tick).as_secs_f32();
        self.last_tick = now;
        let dt = dt.min(0.1);
        if !self.anim_enabled {
            return dt;
        }
        if let Some(preview) = self.preview.as_mut() {
            preview.host.advance_animation(dt);
        }
        dt
    }

    /// 粒子推进：与动画同一帧序（渲染前）。
    ///
    /// 冻结动画时把 `dt` 压成 0 而不是直接返回——特效自己的暂停位与「单步」
    /// 都在 `PreviewParticles::advance` 里判，这条通道不该替它做决定。
    fn drive_particles(&mut self, dt: f32) {
        let dt = if self.anim_enabled { dt } else { 0.0 };
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let errors = preview.host.advance_particles(dt);
        if let Some(error) = errors.first() {
            self.error = Some(error.clone());
        }
    }

    /// 把本帧粒子几何推给渲染器（模型预览没有粒子，一次不推）。
    ///
    /// 推送顺序与 `EngineApp` 的帧循环一致：alpha / additive / 贴图分组 / ribbon。
    fn push_particles(host: &PreviewHost, renderer: &mut Renderer) {
        let Some(data) = host.particle_draw_data() else {
            return;
        };
        renderer.set_particle_sprites(data.sprites);
        renderer.set_particle_additive_sprites(data.additive);
        renderer.set_textured_particle_sprites(data.textured);
        renderer.set_trail_ribbons(data.ribbon_vertices, data.ribbon_indices);
    }

    /// 面板参数 → 预览场景的后处理段。只在值变化时写：
    /// 渲染层虽然按相等性换 uniform，但每帧写场景会白碰一次 `Document` 的脏标记。
    ///
    /// `panel` 为 `None`（或勾掉「套用面板后处理」）时回到场景 JSON 原值。
    fn sync_postfx(&mut self, panel: Option<ScenePostFx>) {
        let apply = self.apply_panel_postfx;
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let wanted = if apply {
            panel.or(preview.scene_postfx)
        } else {
            preview.scene_postfx
        };
        if preview.applied_postfx == wanted {
            return;
        }
        preview.host.set_postfx(wanted);
        preview.applied_postfx = wanted;
    }

    /// 中间栏的实时画面：渲一帧 → 贴原生纹理 → 处理相机交互。
    ///
    /// `panel_postfx` / `panel_lights` 是参数面板当前的旋钮值，由调用方每帧传入
    /// （本模块不认识面板结构，只认场景侧的类型）。
    pub fn show_viewport(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        context: &Context,
        panel_postfx: Option<ScenePostFx>,
        panel_lights: Option<PreviewLights>,
    ) {
        self.sync_postfx(panel_postfx);
        self.sync_lights(panel_lights);
        // 动画在相机之前推：相机只影响视图矩阵，晚一帧无感；动画晚一帧会让
        // 本帧画的上一个姿势（`update_world_transforms` 必须在本帧渲染前跑到）。
        let dt = self.drive_animation();
        self.drive_particles(dt);
        self.apply_camera();
        // 渲染放在画 UI 之前：egui 这一帧采样的就是刚渲完的纹理。
        if let Some(preview) = self.preview.as_mut() {
            let Preview {
                host,
                renderer,
                view,
                ..
            } = preview;
            Self::push_particles(host, renderer);
            host.with_scene(|scene| renderer.render_to_texture(scene, view));
            self.frames += 1;
        }
        // 验收模式：渲满约定帧数就把真实 GPU 画面写盘，进程随即退出。
        if let Some((target, path)) = self.capture.clone() {
            if self.frames >= target {
                let code = self.write_capture(&path);
                std::process::exit(code);
            }
        }

        let size = egui::vec2(ui.available_width(), height.max(90.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().rect_filled(rect, 4.0, Color32::from_gray(18));

        if let Some(preview) = &self.preview {
            let scale = (rect.width() / preview.size.0 as f32)
                .min(rect.height() / preview.size.1 as f32)
                .max(0.0001);
            let image_rect = Rect::from_center_size(
                rect.center(),
                egui::vec2(preview.size.0 as f32, preview.size.1 as f32) * scale,
            );
            ui.painter().image(
                preview.texture_id,
                image_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "内嵌预览未启动",
                egui::FontId::proportional(16.0),
                Color32::GRAY,
            );
        }

        // 相机交互：左键拖拽转视角，滚轮推拉。
        let mut changed = false;
        if response.dragged() {
            let delta = response.drag_delta();
            self.azimuth -= delta.x * 0.4;
            self.elevation = (self.elevation + delta.y * 0.3).clamp(-88.0, 88.0);
            changed = true;
        }
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 && response.hovered() {
            self.distance = (self.distance * (1.0 - scroll * 0.0015)).clamp(0.2, 200.0);
            changed = true;
        }
        if changed {
            self.apply_camera();
        }

        let (mark_count, mark_time) = self.fps_mark;
        let elapsed = mark_time.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.measured_fps = self.frames.saturating_sub(mark_count) as f32 / elapsed;
            self.fps_mark = (self.frames, Instant::now());
        }
        // 按目标帧率要下一帧；没有输入时画面也持续刷新。
        context.request_repaint_after(Duration::from_secs_f32(1.0 / self.fps.max(1) as f32));
    }

    /// 给界面用的一句话状态（失败原因）。
    pub fn status_line(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 验收模式：渲满 `frames` 帧后把当前画面写成 PNG 并退出进程。
    pub fn set_capture(&mut self, path: std::path::PathBuf, frames: u32) {
        self.capture = Some((frames as u64, path));
    }

    /// 用渲染器自带的离屏抓帧写 PNG（与 `r3e.exe --capture-frame` 同一条读回路径）。
    fn write_capture(&mut self, path: &Path) -> i32 {
        let Some(preview) = self.preview.as_mut() else {
            eprintln!("内嵌预览未启动，无法抓帧");
            return 3;
        };
        let Preview { host, renderer, .. } = preview;
        match host.with_scene(|scene| renderer.capture_frame(scene)) {
            Ok(frame) => {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match image::save_buffer(
                    path,
                    &frame.rgba8,
                    frame.width,
                    frame.height,
                    image::ColorType::Rgba8,
                ) {
                    Ok(()) => {
                        println!("内嵌预览帧已写出：{}", path.display());
                        0
                    }
                    Err(error) => {
                        eprintln!("写出 {} 失败：{error}", path.display());
                        3
                    }
                }
            }
            Err(error) => {
                eprintln!("内嵌预览抓帧失败：{error}");
                3
            }
        }
    }

    /// 记一条错误（启动失败时由调用方填）。
    pub fn set_error(&mut self, message: String) {
        self.error = Some(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_round_trip_matches_camera() {
        let mut panel = LivePanel::default();
        panel.set_orbit([1.0, 2.0, 3.0], [0.0, 0.0, 0.0]);
        let (sin_a, cos_a) = panel.azimuth.to_radians().sin_cos();
        let (sin_e, cos_e) = panel.elevation.to_radians().sin_cos();
        let position = [
            panel.target[0] + panel.distance * cos_e * sin_a,
            panel.target[1] + panel.distance * sin_e,
            panel.target[2] + panel.distance * cos_e * cos_a,
        ];
        for (actual, expected) in position.iter().zip([1.0f32, 2.0, 3.0]) {
            assert!((actual - expected).abs() < 1e-3, "{position:?}");
        }
    }

    /// 没开预览时动画接口一律「无事发生」：面板不该因为读实例列表而 panic。
    #[test]
    fn animation_accessors_are_noop_before_preview_starts() {
        let mut panel = LivePanel::default();
        assert!(panel.animations().is_empty());
        assert!(!panel.control_animation(PreviewAnimCommand::Play {
            instance: "asset/live".to_owned(),
            playing: false,
        }));
        assert!(!panel.freeze_animation_at("live", 0.0));
        assert!(*panel.anim_enabled_mut(), "默认要播放动画");
    }
}
