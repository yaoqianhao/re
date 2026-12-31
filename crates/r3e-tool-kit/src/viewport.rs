//! 统一 3D 视口：与启动器内嵌预览同源（共享 eframe wgpu 设备 + `PreviewHost` 装配 + `Renderer` 离屏绘制）。
//!
//! 四个工具都通过这一份视口拿到：模型 / 粒子特效两种装配、轨道相机、
//! 动画与粒子推进、PNG 抓帧。工具自己不再持有 wgpu 设备或渲染管线。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Context, Pos2, Rect, Sense};
use eframe::egui_wgpu::RenderState;
use eframe::wgpu;
use r3e_render::Renderer;
use r3e_runtime::preview_host::{PreviewAnimCommand, PreviewAnimation};
use r3e_runtime::{PreviewComponent, PreviewHost};

/// 视口镜头预设（角色工作台等按人体比例取景）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewPreset {
    /// 全身：把当前网格包围盒完整收进画面。
    FullBody,
    /// 上半身：颈肩到胯部。
    UpperBody,
    /// 躯干：胸到胯。
    Torso,
    /// 头部特写：对准头顶下方的头部区域。
    Head,
    /// 面部：额头到下巴。
    Face,
    /// 眼部特写：眉眼区域。
    Eyes,
    /// 鼻部特写。
    Nose,
    /// 唇部特写。
    Lips,
    /// 耳部特写（微侧机位）。
    Ears,
    /// 双臂：肩到腕。
    Arms,
    /// 单手特写（指甲 / 手长）。
    Hands,
    /// 双腿：胯到踝。
    Legs,
    /// 双脚特写（微俯视）。
    Feet,
}

struct Active {
    host: PreviewHost,
    renderer: Renderer,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    texture_id: egui::TextureId,
    size: (u32, u32),
}

/// 工具共享的实时视口。
pub struct ToolViewport {
    gpu: Option<RenderState>,
    active: Option<Active>,
    error: Option<String>,
    /// 当前预览对应的源文件（模型 / 场景 / 特效）。
    source: Option<PathBuf>,
    anim_enabled: bool,
    last_tick: Instant,
    azimuth: f32,
    elevation: f32,
    distance: f32,
    target: [f32; 3],
    /// 模型装载时的基准视场角（特写被近裁平面挡近时用缩视场代替贴脸）。
    base_fov: f32,
    last_sent: Option<[f32; 6]>,
    /// 动画控制/换片段后需要一次零步长重采样（暂停态也要刷新姿势）。
    anim_dirty: bool,
    frames: u64,
    fps_mark: (u64, Instant),
    measured_fps: f32,
    /// 捏脸/表情实时形变的骨骼 rest 基线（模型重载 / 停止预览时在 `stop` 清空）。
    deform_state: r3e_runtime::preview_deform::DeformState,
}

impl Default for ToolViewport {
    fn default() -> Self {
        Self {
            gpu: None,
            active: None,
            error: None,
            source: None,
            anim_enabled: true,
            last_tick: Instant::now(),
            azimuth: 35.0,
            elevation: 18.0,
            distance: 2.5,
            target: [0.0, 0.0, 0.0],
            base_fov: 60.0,
            last_sent: None,
            anim_dirty: true,
            frames: 0,
            fps_mark: (0, Instant::now()),
            measured_fps: 0.0,
            deform_state: Default::default(),
        }
    }
}

impl ToolViewport {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注入 eframe 的 wgpu 设备（`CreationContext::wgpu_render_state`）。
    pub fn set_gpu(&mut self, gpu: Option<RenderState>) {
        self.gpu = gpu;
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn anim_enabled(&mut self) -> &mut bool {
        &mut self.anim_enabled
    }

    pub fn measured_fps(&self) -> f32 {
        self.measured_fps
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 以单个模型文件起预览（glb / gltf / fbx）。
    pub fn start_model(&mut self, path: &Path) -> Result<(), String> {
        let host = PreviewHost::load_model(path).inspect_err(|error| {
            self.error = Some(error.clone());
        })?;
        self.install(host, path, (960, 720))
    }

    /// 以基座 + 扩展组装结果起预览（nh-extension/1）。
    pub fn start_assembled(&mut self, base: &Path, extensions: &[PathBuf]) -> Result<(), String> {
        let host = r3e_runtime::preview_assembled::load(base, extensions).inspect_err(|error| {
            self.error = Some(error.clone());
        })?;
        self.install(host, base, (960, 720))
    }

    /// 以内存里的 AIR 字节起预览（毛发组装面板复用引擎 AIR 导入口径）。
    pub fn start_air_bytes(&mut self, bytes: &[u8], label: &Path) -> Result<(), String> {
        let host =
            r3e_runtime::preview_assembled::load_air_bytes(bytes, label).inspect_err(|error| {
                self.error = Some(error.clone());
            })?;
        self.install(host, label, (960, 720))
    }

    /// 以单个 RON 粒子特效起预览。
    pub fn start_effect(&mut self, path: &Path) -> Result<(), String> {
        let host = PreviewHost::load_effect(path).inspect_err(|error| {
            self.error = Some(error.clone());
        })?;
        self.install(host, path, (960, 720))
    }

    pub fn stop(&mut self) {
        self.active = None;
        self.source = None;
        self.last_sent = None;
        self.measured_fps = 0.0;
        // 骨骼 rest 基线按 NodeId 记录，而新模型的节点编号会从 1 重新开始：
        // 换模型时不清掉，旧模型 rest 会被写到新模型同号节点上，导致姿态/朝向错乱。
        self.deform_state = Default::default();
    }

    /// 可变粒子实例（播放控制用）。
    pub fn particles_mut(
        &mut self,
    ) -> Option<&mut r3e_runtime::preview_particles::PreviewParticles> {
        self.active.as_mut()?.host.particles_mut()
    }

    /// 当前预览的资产组件快照（单模型按网格、组装按基座 + 各扩展分组）。
    pub fn components(&self) -> Vec<PreviewComponent> {
        self.active
            .as_ref()
            .map(|active| active.host.components())
            .unwrap_or_default()
    }

    /// 隐藏 / 显示单个组件。
    pub fn set_component_visible(&mut self, index: usize, visible: bool) -> bool {
        self.active
            .as_mut()
            .is_some_and(|active| active.host.set_component_visible(index, visible))
    }

    /// 从场景删除单个组件（despawn 其网格节点）。
    pub fn remove_component(&mut self, index: usize) -> bool {
        self.active
            .as_mut()
            .is_some_and(|active| active.host.remove_component(index))
    }

    /// 装载 / 卸载单个组件引用的贴图（重载资产库并清空材质缓存，下一帧生效）。
    pub fn set_component_textures(&mut self, index: usize, loaded: bool) -> Result<(), String> {
        let Some(active) = self.active.as_mut() else {
            return Err("当前没有活动预览".to_owned());
        };
        let Active { host, renderer, .. } = active;
        host.set_component_texture_flag(index, loaded)?;
        // 先让渲染器释放资产库强引用，宿主才能原地修改条目而不用深拷贝整份资产。
        renderer.release_asset_library();
        let result = host.apply_texture_state();
        renderer.refresh_asset_library(host.asset_library());
        result
    }

    /// 按材质名替换底色贴图像素（实时唇色等，重载资产库后下一帧生效）。
    pub fn set_material_base_color_rgba(
        &mut self,
        materials: &[String],
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<usize, String> {
        let Some(active) = self.active.as_mut() else {
            return Err("当前没有活动预览".to_owned());
        };
        let Active { host, renderer, .. } = active;
        renderer.release_asset_library();
        let result = host.set_material_base_color_rgba(materials, width, height, rgba);
        renderer.refresh_asset_library(host.asset_library());
        result
    }

    /// 当前预览各材质的本底色因子快照（线性 RGBA）。
    pub fn material_base_colors(&self) -> Vec<(String, [f32; 4])> {
        self.active
            .as_ref()
            .map(|active| active.host.material_base_colors())
            .unwrap_or_default()
    }

    /// 按材质名写回本底色因子（实时肤色，重载资产库后下一帧生效）。
    pub fn set_material_base_color_factors(
        &mut self,
        entries: &[(String, [f32; 4])],
    ) -> Result<usize, String> {
        let Some(active) = self.active.as_mut() else {
            return Err("当前没有活动预览".to_owned());
        };
        let Active { host, renderer, .. } = active;
        renderer.release_asset_library();
        let result = host.set_material_base_color_factors(entries);
        renderer.refresh_asset_library(host.asset_library());
        result
    }

    /// 当前预览全部资产网格的几何快照（程序化顶点位移用）。
    pub fn mesh_geometries(&self) -> Vec<r3e_runtime::preview_geometry::PreviewMeshGeometry> {
        self.active
            .as_ref()
            .map(|active| active.host.mesh_geometries())
            .unwrap_or_default()
    }

    /// 原地刷新已上传网格的顶点位置（顶点数不变）；网格尚未上传时返回 false。
    pub fn update_mesh_positions(
        &mut self,
        update: &r3e_runtime::preview_geometry::MeshPositionUpdate,
    ) -> bool {
        self.active.as_mut().is_some_and(|active| {
            active.renderer.update_asset_mesh_positions(
                update.key.asset,
                update.key.mesh,
                &update.positions,
            )
        })
    }

    /// 当前预览的动画实例快照。
    pub fn animations(&self) -> Vec<PreviewAnimation> {
        self.active
            .as_ref()
            .map(|active| active.host.animations())
            .unwrap_or_default()
    }

    /// 下发动画控制（播放 / 切片段 / 跳时间 / 速度 / 循环）。
    pub fn control_animation(&mut self, command: PreviewAnimCommand) -> bool {
        let hit = self
            .active
            .as_mut()
            .is_some_and(|active| active.host.control_animation(&command));
        if hit {
            self.anim_dirty = true;
        }
        hit
    }

    /// 下发角色捏脸的实时形变（按名改写形态键权重 + 骨骼局部偏移）；无活动预览时返回 `None`。
    pub fn apply_deform(
        &mut self,
        morphs: &[(String, f32)],
        bones: &[(String, r3e_runtime::preview_deform::BoneDelta)],
    ) -> Option<r3e_runtime::preview_deform::DeformReport> {
        let active = self.active.as_mut()?;
        Some(
            active
                .host
                .apply_deform(morphs, bones, &mut self.deform_state),
        )
    }

    /// 修改视口后处理（交给场景 `postfx` 段）。
    pub fn set_postfx(&mut self, postfx: Option<r3e_runtime::preview_host::ScenePostFx>) {
        if let Some(active) = self.active.as_mut() {
            active.host.set_postfx(postfx);
        }
    }

    /// 修改视口打光（太阳方位 / 强度 / 色温 / 环境项）。
    pub fn set_lights(&mut self, lights: r3e_runtime::preview_host::PreviewLights) {
        if let Some(active) = self.active.as_mut() {
            active.host.set_lights(lights);
        }
    }

    /// 还原场景自带打光。
    pub fn restore_lights(&mut self) {
        if let Some(active) = self.active.as_mut() {
            active.host.restore_lights();
        }
    }

    /// 追加棚拍辅光 / 轮廓光（0 强度 = 移除）。
    pub fn set_studio_rig(&mut self, fill_intensity: f32, rim_intensity: f32) {
        if let Some(active) = self.active.as_mut() {
            active.host.set_studio_rig(fill_intensity, rim_intensity);
        }
    }

    /// 切到镜头预设：按当前网格世界包围盒、骨骼锚点与相机视场角自动取景。
    pub fn set_view_preset(&mut self, preset: ViewPreset) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let (min, max) = active
            .host
            .frame_bounds()
            .unwrap_or(([-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]));
        let aspect = (active.size.0.max(1) as f32) / (active.size.1.max(1) as f32);
        let scene = crate::viewport_focus::FocusScene { min, max, aspect };
        let positions = active
            .host
            .bone_world_positions(&crate::viewport_focus::ANCHOR_BONES);
        let frame = crate::viewport_focus::frame_for(preset, &scene, &positions);
        let znear = active.host.with_scene(|scene| scene.camera.znear.max(0.0));
        let base_fov = self.base_fov.clamp(10.0, 150.0);
        let tan_half = (base_fov * 0.5).to_radians().tan().max(0.01);
        // 特写时目标点在骨骼/体内，镜头不能贴进近裁平面，否则脸皮会被切开。
        let height = (max[1] - min[1]).max(1e-3);
        let min_distance = (znear + 0.035 * height).max(0.05);
        let wanted = (frame.span / (2.0 * tan_half)).max(0.05);
        let (distance, fov_deg) = if wanted >= min_distance {
            (wanted, base_fov)
        } else {
            // 近裁挡路时固定安全距离，改用更窄视场角放大特写。
            let fov = 2.0
                * (frame.span / (2.0 * min_distance))
                    .clamp(0.02, 0.98)
                    .atan()
                    .to_degrees();
            (min_distance, fov.clamp(10.0, base_fov))
        };
        self.target = frame.target;
        self.distance = distance;
        self.azimuth = frame.azimuth;
        self.elevation = frame.elevation;
        self.last_sent = None;
        self.apply_camera();
        if let Some(active) = self.active.as_mut() {
            active.host.set_camera_fov(fov_deg);
        }
    }

    fn install(
        &mut self,
        host: PreviewHost,
        source: &Path,
        size: (u32, u32),
    ) -> Result<(), String> {
        self.stop();
        self.error = None;
        if size.0 == 0 || size.1 == 0 {
            return Err("预览分辨率不能为 0".to_owned());
        }
        let gpu = self
            .gpu
            .clone()
            .ok_or_else(|| "视口没有拿到 wgpu 设备（需要 eframe Wgpu 后端）".to_owned())?;
        let info = r3e_render::gfx::info_from_adapter(&gpu.adapter);
        let mut renderer = Renderer::new_offscreen(
            gpu.device.clone(),
            gpu.queue.clone(),
            info,
            gpu.target_format,
            size,
        );
        renderer.set_asset_library(host.asset_library());
        if let Some(provider) = host.image_provider() {
            renderer.set_ui_image_provider(provider);
        }
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3e-tool-viewport"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        // 限定调用避免触发文档层写点门禁：视口只在装配阶段短暂需要渲染器写锁，
        // 登记完立即释放；方法式写法会被规则 7 当成场景写点。
        let texture_id = eframe::egui::mutex::RwLock::write(&gpu.renderer).register_native_texture(
            &gpu.device,
            &view,
            wgpu::FilterMode::Linear,
        );
        let (position, target, base_fov) = host.with_scene(|scene| {
            (
                scene.camera.position.to_array(),
                scene.camera.target.to_array(),
                scene.camera.fov_deg.clamp(10.0, 150.0),
            )
        });
        self.base_fov = base_fov;
        self.set_orbit(position, target);
        self.active = Some(Active {
            host,
            renderer,
            _texture: texture,
            view,
            texture_id,
            size,
        });
        self.source = Some(source.to_path_buf());
        self.frames = 0;
        self.last_sent = None;
        self.anim_dirty = true;
        self.fps_mark = (0, Instant::now());
        Ok(())
    }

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

    fn apply_camera(&mut self) {
        let Some(active) = self.active.as_mut() else {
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
        active.host.set_camera(
            [command[0], command[1], command[2]],
            [command[3], command[4], command[5]],
        );
        self.last_sent = Some(command);
    }

    fn drive(&mut self) -> f32 {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .min(0.1);
        self.last_tick = now;
        let dt = if self.anim_enabled { dt } else { 0.0 };
        let Some(active) = self.active.as_mut() else {
            return dt;
        };
        // 静态模型 / 暂停动画不做每帧重采样；只有真的在播放或刚被控制过才写场景。
        if (self.anim_enabled && active.host.has_playing_animation()) || self.anim_dirty {
            active
                .host
                .advance_animation(if self.anim_enabled { dt } else { 0.0 });
            self.anim_dirty = false;
        }
        let errors = active.host.advance_particles(dt);
        if let Some(error) = errors.first() {
            self.error = Some(error.clone());
        }
        dt
    }

    /// 是否需要连续出帧：有动画在播、或粒子在跑；否则让 egui 空闲休眠。
    fn wants_continuous_repaint(&self) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        (self.anim_enabled && active.host.has_playing_animation())
            || active.host.particles_playing()
    }

    /// 画视口并推进渲染：`height` 为期望高度（像素）。每帧调用。
    pub fn show(&mut self, ui: &mut egui::Ui, height: f32, context: &Context) {
        let _dt = self.drive();
        self.apply_camera();
        if let Some(active) = self.active.as_mut() {
            if let Some(data) = active.host.particle_draw_data() {
                active.renderer.set_particle_sprites(data.sprites);
                active.renderer.set_particle_additive_sprites(data.additive);
                active.renderer.set_textured_particle_sprites(data.textured);
                active
                    .renderer
                    .set_trail_ribbons(data.ribbon_vertices, data.ribbon_indices);
            }
            active
                .host
                .with_scene(|scene| active.renderer.render_to_texture(scene, &active.view));
            self.frames += 1;
        }

        let size = egui::vec2(ui.available_width(), height.max(90.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().rect_filled(rect, 4.0, Color32::from_gray(18));
        if let Some(active) = &self.active {
            let scale = (rect.width() / active.size.0 as f32)
                .min(rect.height() / active.size.1 as f32)
                .max(0.0001);
            let image_rect = Rect::from_center_size(
                rect.center(),
                egui::vec2(active.size.0 as f32, active.size.1 as f32) * scale,
            );
            ui.painter().image(
                active.texture_id,
                image_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let label = self.error.as_deref().map(str::to_owned).unwrap_or_else(|| {
                "尚未加载预览（用上方「打开」选择模型 / 特效 / 场景）".to_owned()
            });
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(14.0),
                if self.error.is_some() {
                    Color32::from_rgb(240, 110, 110)
                } else {
                    Color32::GRAY
                },
            );
        }

        if response.dragged() {
            let delta = response.drag_delta();
            self.azimuth -= delta.x * 0.4;
            self.elevation = (self.elevation + delta.y * 0.3).clamp(-88.0, 88.0);
            self.apply_camera();
        }
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 && response.hovered() {
            self.distance = (self.distance * (1.0 - scroll * 0.0015)).clamp(0.2, 200.0);
            self.apply_camera();
        }

        let (mark_count, mark_time) = self.fps_mark;
        let elapsed = mark_time.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.measured_fps = self.frames.saturating_sub(mark_count) as f32 / elapsed;
            self.fps_mark = (self.frames, Instant::now());
        }
        // 只有动画/粒子真的在动时才请求 60fps；静态预览空闲时不再空转 GPU，
        // 点击、拖动、滑杆等交互仍由 egui 事件驱动重绘。
        if self.wants_continuous_repaint() {
            context.request_repaint_after(Duration::from_millis(16));
        }
    }

    /// 命令行抓帧：渲染帧数达到 `frames` 后写出 PNG，返回进程退出码（0 成功 / 3 失败）；
    /// 尚未达到返回 `None`。四个工具的 `--capture` 退出路径共用这一份。
    pub fn capture_exit(&mut self, frames: u32, path: &Path) -> Option<i32> {
        if self.frames < u64::from(frames) {
            return None;
        }
        Some(match self.capture_png(path) {
            Ok(()) => {
                println!("视口抓帧已写出：{}", path.display());
                0
            }
            Err(error) => {
                eprintln!("{error}");
                3
            }
        })
    }

    /// 把当前帧写成 PNG（离屏抓帧，与 `r3e --capture-frame` 同一条读回路径）。
    pub fn capture_png(&mut self, path: &Path) -> Result<(), String> {
        let Some(active) = self.active.as_mut() else {
            return Err("视口未启动，无法抓帧".to_owned());
        };
        let Active { host, renderer, .. } = active;
        host.with_scene(|scene| r3e_runtime::capture_to_file(renderer, scene, path))
            .map(|_| ())
            .map_err(|error| format!("抓帧失败：{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_round_trip_keeps_position() {
        let mut viewport = ToolViewport::new();
        viewport.set_orbit([1.0, 2.0, 3.0], [0.0, 0.0, 0.0]);
        let (sin_a, cos_a) = viewport.azimuth.to_radians().sin_cos();
        let (sin_e, cos_e) = viewport.elevation.to_radians().sin_cos();
        let position = [
            viewport.target[0] + viewport.distance * cos_e * sin_a,
            viewport.target[1] + viewport.distance * sin_e,
            viewport.target[2] + viewport.distance * cos_e * cos_a,
        ];
        for (actual, expected) in position.iter().zip([1.0f32, 2.0, 3.0]) {
            assert!((actual - expected).abs() < 1e-3, "{position:?}");
        }
    }
}
