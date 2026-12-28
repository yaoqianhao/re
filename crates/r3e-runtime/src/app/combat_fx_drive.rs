//! 命中特效的 app 侧驱动（H4）：把 `CombatFxRuntime` 的执行计划落到粒子 / 音频 /
//! 镜头震动 / 手柄震动四个后端。
//!
//! 放在 `app/` 子模块：`app.rs` 在 size_debt 名单里，这里只加方法不改主循环结构。

use super::*;

use crate::combat_fx::{FxShakeSample, FxSoundPlay};
use r3e_audio::SpatialSettings;
use r3e_core::host::FxRumbleDto;
use r3e_core::Camera;

impl EngineApp {
    /// 帧内推进命中特效（脚本 / 帧末结算之后、粒子 update 之前调用）。
    ///
    /// 顺序：先推进已有命中粒子 TTL，再生成新粒子（同帧即可被 `particles.update` 推进），
    /// 随后播 3D 音效、触发手柄震动；震屏采样留到渲染前叠加（见 `begin_camera_shake`）。
    pub(crate) fn drive_combat_fx(&mut self, dt: f32) {
        let dispatch = self.combat_fx.step(dt as f64);
        let _ = self.fx_particles.tick(&mut self.particles, dt);
        let spawns = dispatch.particles;
        for req in &spawns {
            let path = self.resolve_fx_asset(&req.effect);
            if !path.is_file() {
                log::warn!(
                    "[combat_fx] 粒子资产不存在: `{}`（解析为 {}）",
                    req.effect,
                    path.display()
                );
                continue;
            }
            let scene = self.scene.borrow();
            if let Err(e) = self
                .fx_particles
                .spawn(&mut self.particles, &scene, req, &path)
            {
                log::warn!("[combat_fx] 粒子生成失败 `{}`: {e}", req.effect);
            }
        }
        self.combat_fx
            .set_active_particles(self.fx_particles.len() as u32);

        for snd in &dispatch.sounds {
            self.play_fx_sound(snd);
        }
        for rumble in &dispatch.rumbles {
            self.play_rumble(rumble);
        }
    }

    /// 场景重建时清掉全部命中粒子（资产缓存保留）。
    pub(crate) fn clear_combat_fx_particles(&mut self) {
        self.fx_particles.clear(&mut self.particles);
        self.combat_fx.set_active_particles(0);
    }

    /// 命中特效资产路径解析：绝对/当前目录 → 项目根 → 场景目录。
    fn resolve_fx_asset(&self, path: &str) -> PathBuf {
        let candidate = PathBuf::from(path);
        if candidate.is_absolute() || candidate.exists() {
            return candidate;
        }
        let rooted = self.project_root.join(path);
        if rooted.exists() {
            return rooted;
        }
        self.resolve_scene_path(path)
    }

    fn play_fx_sound(&self, snd: &FxSoundPlay) {
        let path = self.resolve_fx_asset(&snd.path);
        if !path.is_file() {
            log::warn!(
                "[combat_fx] 音效资产不存在: `{}`（解析为 {}）",
                snd.path,
                path.display()
            );
            return;
        }
        let mut audio = self.audio.borrow_mut();
        audio.attach_spatial(&snd.key, SpatialSettings::new(snd.min_dist, snd.max_dist));
        audio.set_source_position(&snd.key, snd.pos);
        if let Err(e) = audio.play(&snd.key, &path, snd.volume.max(0.0), false) {
            log::warn!("[combat_fx] 播放音效 `{}` 失败: {e}", snd.path);
        }
    }

    fn play_rumble(&mut self, rumble: &FxRumbleDto) {
        let Some(gilrs) = self.gilrs.as_mut() else {
            return;
        };
        let ff_ids: Vec<gilrs::GamepadId> = gilrs
            .gamepads()
            .filter(|(_, pad)| pad.is_ff_supported())
            .map(|(id, _)| id)
            .collect();
        if ff_ids.is_empty() {
            return;
        }
        let low = (rumble.low.clamp(0.0, 1.0) * 65_500.0).round() as u16;
        let high = (rumble.high.clamp(0.0, 1.0) * 65_500.0).round() as u16;
        let duration = gilrs::ff::Ticks::from_ms(rumble.duration_ms.clamp(1, 5000));
        let mut builder = gilrs::ff::EffectBuilder::new();
        if low > 0 {
            builder.add_effect(gilrs::ff::BaseEffect {
                kind: gilrs::ff::BaseEffectType::Strong { magnitude: low },
                scheduling: gilrs::ff::Replay {
                    play_for: duration,
                    ..Default::default()
                },
                envelope: Default::default(),
            });
        }
        if high > 0 {
            builder.add_effect(gilrs::ff::BaseEffect {
                kind: gilrs::ff::BaseEffectType::Weak { magnitude: high },
                scheduling: gilrs::ff::Replay {
                    play_for: duration,
                    ..Default::default()
                },
                envelope: Default::default(),
            });
        }
        match builder.gamepads(&ff_ids).finish(gilrs) {
            Ok(effect) => {
                if let Err(e) = effect.play() {
                    log::warn!("[combat_fx] 手柄震动播放失败: {e}");
                } else {
                    self.rumble_effect = Some(effect);
                }
            }
            Err(e) => log::warn!("[combat_fx] 手柄震动效果创建失败: {e}"),
        }
    }

    /// 渲染前叠加当前帧镜头震动，返回未震动相机快照用于渲染后恢复。
    pub(crate) fn begin_camera_shake(&self) -> Option<Camera> {
        let sample = self.combat_fx.camera_shake_sample();
        if !sample.active {
            return None;
        }
        let mut base = None;
        self.scene.borrow_mut().write(|scene| {
            base = Some(scene.camera);
            apply_shake_to_camera(&mut scene.camera, &sample);
        });
        base
    }

    /// 渲染后把相机恢复为震动前的值（脚本 / 拾取 / 下一帧都以未震动相机为准）。
    pub(crate) fn end_camera_shake(&self, base: Option<Camera>) {
        if let Some(base) = base {
            self.scene.borrow_mut().write(|scene| scene.camera = base);
        }
    }
}

/// 相机本地空间震屏：trauma² 衰减量由 `FxShakeSample` 给出，本次只做方向映射。
fn apply_shake_to_camera(cam: &mut Camera, s: &FxShakeSample) {
    let fwd = (cam.target - cam.position).normalize_or_zero();
    let right = fwd.cross(cam.up).normalize_or_zero();
    let up = right.cross(fwd).normalize_or_zero();
    let offset = if s.directional {
        let n = glam::Vec3::from_array(s.normal);
        let planar = right * n.dot(right) + up * n.dot(up);
        let dir = if planar.length_squared() > 1e-6 {
            planar.normalize()
        } else {
            right * s.x + up * s.y
        };
        dir * (0.18 * s.magnitude)
    } else {
        right * (s.x * 0.18) + up * (s.y * 0.18)
    };
    cam.position += offset;
    cam.target += offset;
    if s.roll_deg.abs() > 1e-4 && fwd.length_squared() > 0.5 {
        let q = glam::Quat::from_axis_angle(fwd, s.roll_deg.to_radians());
        let rolled = q * up;
        if rolled.length_squared() > 1e-6 {
            cam.up = rolled.normalize();
        }
    }
    if s.fov_punch.abs() > 1e-4 {
        cam.fov_deg = (cam.fov_deg + s.fov_punch).clamp(5.0, 170.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn base_camera() -> Camera {
        Camera {
            position: Vec3::new(0.0, 2.0, 6.0),
            target: Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::Y,
            fov_deg: 60.0,
            ..Camera::default()
        }
    }

    #[test]
    fn shake_offset_is_camera_local_and_restorable() {
        let base = base_camera();
        let mut cam = base;
        let sample = FxShakeSample {
            active: true,
            x: 1.0,
            y: -0.5,
            roll_deg: 0.0,
            magnitude: 0.5,
            fov_punch: 2.0,
            directional: false,
            normal: [0.0; 3],
            trauma: 0.5,
        };
        apply_shake_to_camera(&mut cam, &sample);
        let delta = cam.position - base.position;
        // 位移应与视线方向垂直（不改变相机与目标的相对距离轴分量）且按 x/y*0.18 叠加。
        let fwd = (base.target - base.position).normalize();
        let right = fwd.cross(base.up).normalize();
        let up = right.cross(fwd).normalize();
        let expected = right * (0.18f32) + up * (-0.5f32 * 0.18);
        assert!(
            (delta - expected).length() < 1e-5,
            "actual {delta:?} expected {expected:?}"
        );
        assert!(delta.dot(fwd).abs() < 1e-5, "震屏不应沿视线推拉: {delta:?}");
        assert!((cam.target - base.target - delta).length() < 1e-5);
        assert!((cam.fov_deg - 62.0).abs() < 1e-4);
    }

    #[test]
    fn directional_shake_follows_normal_and_rolls_up_vector() {
        let base = base_camera();
        let mut cam = base;
        let sample = FxShakeSample {
            active: true,
            x: 0.0,
            y: 0.0,
            roll_deg: 2.0,
            magnitude: 0.8,
            fov_punch: -1.5,
            directional: true,
            normal: [1.0, 0.0, 0.0],
            trauma: 0.8,
        };
        apply_shake_to_camera(&mut cam, &sample);
        let delta = cam.position - base.position;
        assert!(delta.length() > 0.1, "方向震屏应有位移: {delta:?}");
        // 法线沿 +X，投影到相机平面仍是水平方向，位移应主要沿 X 且不含 Y。
        assert!(delta.x.abs() > 0.1 && delta.y.abs() < 1e-4, "{delta:?}");
        assert!((cam.up - base.up).length() > 1e-3, "滚转应扰动 up 向量");
        assert!((cam.up.length() - 1.0).abs() < 1e-4);
        assert!((cam.fov_deg - 58.5).abs() < 1e-4);
    }
}
