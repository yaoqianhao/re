//! 粒子特效预览：把一份 RON 特效装配成「一个能直接渲染的场景」+ 每帧推进。
//!
//! 与 `particle.rs` 的分工：那边是引擎运行期的粒子系统（挂节点、GPU/混合后端、
//! 脚本 RPC 全套）；这里只服务启动器左栏的「特效」页——一次跑一个特效，只走
//! CPU 后端，输出四组 CPU 几何（alpha / additive / 贴图 / ribbon）。
//!
//! 为什么不复用场景 JSON：特效资产（[`particle_core::EffectAsset`]）不自带包围盒，
//! 也没有相机 / 灯光 / 环境，装配一个真场景反而要先编一份最小 JSON 落盘。

use std::path::{Path, PathBuf};

use glam::Mat4;
use r3e_core::mesh::TextureImage;
use r3e_core::{EnvironmentSettings, Scene, Vec4};
use r3e_render::{ParticleSprite, RibbonVertex, TexturedSpriteGroup, UiImageProvider};

use crate::particle::{ParticleBackend, ParticleInstanceId, ParticleSystem};

/// 特效预览的固定机位：距离与仰角照抄 `assets/quality/stage3/fx21_scene_fluid_particles.json`，
/// 视线中心下移到世界原点附近——特效实例挂在原点，按该场景的 `y=1.4` 取景会整体偏下。
const CAMERA_POSITION: [f32; 3] = [4.2, 2.2, 6.4];
const CAMERA_TARGET: [f32; 3] = [0.0, 0.6, 0.0];
const CAMERA_FOV_DEG: f32 = 50.0;

/// 一帧要推给渲染器的粒子几何，字段与 `EngineApp` 的推送顺序一一对应。
pub struct ParticleDrawData {
    pub sprites: Vec<ParticleSprite>,
    pub additive: Vec<ParticleSprite>,
    pub textured: Vec<TexturedSpriteGroup>,
    pub ribbon_vertices: Vec<RibbonVertex>,
    pub ribbon_indices: Vec<u32>,
}

/// 预览里的一份粒子特效实例（CPU 后端）。
pub struct PreviewParticles {
    system: ParticleSystem,
    id: ParticleInstanceId,
    path: PathBuf,
    name: String,
    emitters: usize,
    elapsed: f32,
    /// 时间轴暂停位：只冻结本特效，不复用模型动画的 `anim_enabled`。
    paused: bool,
    /// 暂停下「单步」的待推进量（下一帧 `advance` 先消费它）。
    pending_step: Option<f32>,
}

/// 特效预览的场景：深色背景 + 一盏平行光 + 天空环境 + 固定机位。
///
/// 深色背景是「看发光体」的前提（能量丝 / 软雾在亮背景上直接糊掉）；灯光只用来
/// 给 alpha 混合的光点一点形体，强度刻意压低，避免盖过特效自身颜色。
pub fn effect_scene() -> Scene {
    let mut scene = Scene::new();
    scene.background = Vec4::new(0.02, 0.025, 0.035, 1.0);
    scene.light.color = glam::Vec3::new(1.0, 0.97, 0.94);
    scene.light.intensity = 1.0;
    scene.light.ambient = glam::Vec3::new(0.25, 0.26, 0.3);
    scene.environment = Some(EnvironmentSettings {
        sky_zenith: [0.10, 0.12, 0.18],
        sky_horizon: [0.16, 0.17, 0.20],
        ground: [0.05, 0.05, 0.06],
        ..Default::default()
    });
    scene.camera.position = glam::Vec3::from_array(CAMERA_POSITION);
    scene.camera.target = glam::Vec3::from_array(CAMERA_TARGET);
    scene.camera.fov_deg = CAMERA_FOV_DEG;
    scene
}

impl PreviewParticles {
    /// 读 RON → 起一个挂在世界原点的 CPU 实例。
    ///
    /// 与 `ParticleSystem::spawn` 的区别：特效只读一次（名字 / emitter 数要显示在
    /// 面板上），所以先 `load_effect` 再 `spawn_effect_with_backend`，省掉二次解析。
    pub fn open(path: &Path, scene: &Scene) -> Result<Self, String> {
        let effect = particle_core::load_effect(path)
            .map_err(|error| format!("解析特效 {} 失败：{error}", path.display()))?;
        let name = effect.name.clone();
        let emitters = effect.emitters.len();
        let mut system = ParticleSystem::default();
        let id = system
            .spawn_effect_with_backend(effect, scene, None, Mat4::IDENTITY, ParticleBackend::Cpu)
            .map_err(|error| format!("装配特效 {} 失败：{error}", path.display()))?;
        Ok(Self {
            system,
            id,
            path: path.to_path_buf(),
            name,
            emitters,
            elapsed: 0.0,
            paused: false,
            pending_step: None,
        })
    }

    /// 推进一帧；返回粒子系统报出的问题（挂到面板上，不 panic）。
    ///
    /// 两条短路：单步排在暂停之前（暂停下也要能前进一帧）；`dt <= 0` 不动
    /// （拖窗口 / 冻结时尤其明显）。
    pub fn advance(&mut self, scene: &Scene, dt: f32) -> Vec<String> {
        if let Some(step) = self.pending_step.take() {
            self.elapsed += step;
            return self.system.update(scene, step);
        }
        if self.paused || !dt.is_finite() || dt <= 0.0 {
            return Vec::new();
        }
        self.elapsed += dt;
        self.system.update(scene, dt)
    }

    /// 本帧的 CPU 几何（四组通道）。
    pub fn draw_data(&self, scene: &Scene) -> ParticleDrawData {
        let (sprites, additive) = self.system.sprites(scene);
        let (ribbon_vertices, ribbon_indices) = self.system.ribbon_meshes(scene);
        ParticleDrawData {
            sprites,
            additive,
            textured: self.system.textured_sprite_groups(scene),
            ribbon_vertices,
            ribbon_indices,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn emitters(&self) -> usize {
        self.emitters
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    /// 当前存活粒子数。只跑 CPU 后端，所以不需要 GPU 读回那条路。
    pub fn alive(&self) -> usize {
        self.system.alive_count(self.id).unwrap_or(0)
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// 暂停 / 继续。暂停只是不再推进，已发射的粒子留在世界里（看着像定格）。
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// 暂停下前进一帧（1/60 s）：下一帧的 [`PreviewParticles::advance`] 先消费它。
    ///
    /// 不入 `system` 的暂停位：单步是「预览时间轴」的动作，不是粒子系统的状态。
    pub fn step_once(&mut self) {
        self.pending_step = Some(1.0 / 60.0);
    }

    /// 清空已发射粒子、时间归零并继续播放（面板的「重播」）。
    ///
    /// 走 `ParticleSystem::stop` 而不是重建实例：`stop` 已经做了「清世界 + 停表 +
    /// 清 GPU 步进」，恢复只需把暂停位放开——两处口径不必各写一遍。
    pub fn replay(&mut self) -> Result<(), String> {
        self.system.stop(self.id)?;
        self.system.set_paused(self.id, false)?;
        self.elapsed = 0.0;
        self.paused = false;
        self.pending_step = None;
        Ok(())
    }

    pub fn intensity(&self) -> f32 {
        self.system.intensity(self.id).unwrap_or(1.0)
    }

    pub fn set_intensity(&mut self, value: f32) -> Result<(), String> {
        self.system.set_intensity(self.id, value)
    }

    /// 溶解阈值；特效没有 sprite 材质时返回 `None`（面板据此不画这根滑杆）。
    pub fn dissolve(&self) -> Option<f32> {
        self.system.dissolve_amount(self.id).ok()
    }

    /// 改写溶解阈值，保留 RON 里的 `dissolve_edge`（`edge = None`）。
    pub fn set_dissolve(&mut self, amount: f32) -> Result<(), String> {
        self.system.set_dissolve(self.id, amount, None)
    }
}

/// 特效贴图加载器：RON 里的 `texture_path` 是**相对特效文件**写的
/// （`fog_cloud.png` 就在特效旁边），而引擎侧那张 `FsUiImageProvider` 按工作目录
/// 解析——预览必须按特效所在目录解析，否则贴图雾一律退回纯色块。
pub struct EffectImageProvider {
    base: PathBuf,
}

impl EffectImageProvider {
    pub fn new(base: PathBuf) -> Self {
        Self { base }
    }
}

impl UiImageProvider for EffectImageProvider {
    fn load_ui_image(&self, path: &str) -> Result<TextureImage, String> {
        let candidate = Path::new(path);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.base.join(candidate)
        };
        r3e_asset::load_texture_image(&resolved)
            .ok_or_else(|| format!("无法解码特效贴图 `{}`", resolved.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_scene_looks_at_the_effect_origin() {
        let scene = effect_scene();
        // 机位不能落进目标点（否则视图矩阵退化），也不能远到看不清 0~2 单位的特效。
        let offset = scene.camera.position - scene.camera.target;
        assert!(offset.length() > 1.0 && offset.length() < 20.0);
        assert!((scene.camera.fov_deg - CAMERA_FOV_DEG).abs() < 1e-6);
        assert!(
            scene.environment.is_some(),
            "天空段要给出，否则环境旋钮无处可写"
        );
    }

    /// 真实特效跑一遍：装配成功、推进不出错、而且真的出粒子。
    ///
    /// 资产缺失时跳过（`assets/` 不是所有 checkout 都带完整夹具）。
    #[test]
    fn loop_probe_emits_particles() {
        let path = Path::new("assets/quality/stage3/loop_probe.ron");
        if !path.is_file() {
            return;
        }
        let scene = effect_scene();
        let mut particles = PreviewParticles::open(path, &scene).expect("特效应能装配");
        assert_eq!(particles.emitters(), 1);
        assert!(!particles.name().is_empty());
        // 0.25/s + life 2s：跑 6 秒至少该有一个活着的粒子。
        let mut errors = Vec::new();
        for _ in 0..360 {
            errors.extend(particles.advance(&scene, 1.0 / 60.0));
        }
        assert!(errors.is_empty(), "{errors:?}");
        assert!(particles.alive() >= 1, "6 秒后应当有存活粒子");
        let data = particles.draw_data(&scene);
        assert!(!(data.sprites.is_empty() && data.additive.is_empty()));
    }

    /// 时间轴：暂停不动、单步只走 1/60、重播清空并归零。
    #[test]
    fn timeline_pauses_steps_and_replays() {
        let path = Path::new("assets/quality/stage3/loop_probe.ron");
        if !path.is_file() {
            return;
        }
        let scene = effect_scene();
        let mut particles = PreviewParticles::open(path, &scene).expect("特效应能装配");

        particles.set_paused(true);
        for _ in 0..60 {
            particles.advance(&scene, 1.0 / 60.0);
        }
        assert_eq!(particles.elapsed(), 0.0, "暂停时时间轴不该走");
        assert_eq!(particles.alive(), 0, "暂停时不该出生粒子");

        // 单步穿透暂停：一次只推 1/60 秒。
        particles.step_once();
        particles.advance(&scene, 1.0 / 60.0);
        assert!((particles.elapsed() - 1.0 / 60.0).abs() < 1e-6);

        // 继续后按真实 dt 累计。
        particles.set_paused(false);
        particles.advance(&scene, 0.5);
        assert!((particles.elapsed() - (0.5 + 1.0 / 60.0)).abs() < 1e-5);

        // 重播：清空世界、归零并恢复播放。
        particles.advance(&scene, 0.5);
        particles.replay().expect("重播不该失败");
        assert_eq!(particles.alive(), 0);
        assert_eq!(particles.elapsed(), 0.0);
        assert!(!particles.paused());
    }

    /// 参数滑杆的两个写点：Intensity 恒可写，溶解只对带 sprite 材质的特效可写。
    #[test]
    fn intensity_and_dissolve_follow_the_system() {
        let path = Path::new("assets/quality/stage3/loop_probe.ron");
        if !path.is_file() {
            return;
        }
        let scene = effect_scene();
        let mut particles = PreviewParticles::open(path, &scene).expect("特效应能装配");

        particles.set_intensity(2.5).expect("写 Intensity");
        assert!((particles.intensity() - 2.5).abs() < 1e-6);
        assert!(particles.set_intensity(9.0).is_err(), "越界值必须被拒");

        // loop_probe 带 sprite renderer：溶解阈值存在，写回后能读出来。
        assert!(particles.dissolve().is_some(), "有 sprite 就该有溶解阈值");
        particles.set_dissolve(0.7).expect("写溶解");
        assert_eq!(particles.dissolve(), Some(0.7));
    }
}
