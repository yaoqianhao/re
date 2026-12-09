use std::path::{Path, PathBuf};

use glam::Mat4;

use super::EngineApp;
use crate::particle::{ParticleBackend, ParticleInstanceId, ParticleSystem};
use r3e_core::SceneCommand;

impl EngineApp {
    pub fn spawn_particle(
        &mut self,
        path: &Path,
        node_name: Option<&str>,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_particle_with_backend(path, node_name, ParticleBackend::Cpu)
    }

    pub fn spawn_particle_with_backend(
        &mut self,
        path: &Path,
        node_name: Option<&str>,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        let scene = self.scene.borrow();
        let node = match node_name {
            Some(name) => Some(
                scene
                    .find_id(name)
                    .ok_or_else(|| format!("particle node '{name}' not found"))?,
            ),
            None => None,
        };
        self.particles
            .spawn_with_backend(path, &scene, node, Mat4::IDENTITY, backend)
    }

    pub fn particles(&self) -> &ParticleSystem {
        &self.particles
    }

    pub fn particles_mut(&mut self) -> &mut ParticleSystem {
        &mut self.particles
    }

    /// 当前存活的粒子实例数量（脚本按序号寻址的合法性口径）。
    pub fn particle_instance_count(&self) -> usize {
        self.particles.len()
    }

    /// 按序号（0 基，创建顺序）取内部实例 id；越界即脚本错误。
    fn particle_id_by_index(&self, index: u32) -> Result<ParticleInstanceId, String> {
        self.particles
            .id_at(index)
            .ok_or_else(|| format!("particle index {index} out of range"))
    }

    /// 停止指定序号实例的发射（存量粒子自然消亡）。
    pub fn stop_particle_at(&mut self, index: u32) -> Result<(), String> {
        let id = self.particle_id_by_index(index)?;
        self.particles.stop(id)
    }

    /// 立即销毁指定序号实例。
    pub fn destroy_particle_at(&mut self, index: u32) -> Result<(), String> {
        let id = self.particle_id_by_index(index)?;
        self.particles.destroy(id)
    }

    /// 改写指定序号实例的整体强度（SYS-09 外部参数）。
    pub fn set_particle_intensity_at(&mut self, index: u32, value: f32) -> Result<(), String> {
        let id = self.particle_id_by_index(index)?;
        self.particles.set_intensity(id, value)
    }

    /// FX-21B runtime 通道：改写指定序号实例的溶解阈值（edge=None 保留原值）。
    pub fn set_particle_dissolve_at(
        &mut self,
        index: u32,
        amount: f32,
        edge: Option<f32>,
    ) -> Result<(), String> {
        let id = self.particle_id_by_index(index)?;
        self.particles.set_dissolve(id, amount, edge)
    }

    /// 暂停/恢复指定序号实例。
    pub fn set_particle_paused_at(&mut self, index: u32, paused: bool) -> Result<(), String> {
        let id = self.particle_id_by_index(index)?;
        self.particles.set_paused(id, paused)
    }

    /// 查询指定序号实例的存活粒子数（CPU 路径准确；GPU 路径返回粒度提示错误）。
    pub fn alive_count_at(&self, index: u32) -> Result<usize, String> {
        let id = self.particle_id_by_index(index)?;
        self.particles.alive_count(id)
    }

    /// 执行一条粒子类场景命令（`apply_scene_command` 的粒子分派）。
    ///
    /// 返回给日志看的简述；spawn 返回新实例序号，其余返回实例序号。
    pub fn apply_particle_command(&mut self, cmd: &SceneCommand) -> Result<String, String> {
        match cmd {
            SceneCommand::ParticleSpawn {
                effect,
                node,
                backend,
            } => {
                let path = self.resolve_scene_path(effect);
                if !path.is_file() {
                    return Err(format!("particle effect `{}` not found", path.display()));
                }
                let backend = match backend.as_deref() {
                    None | Some("") | Some("cpu") => ParticleBackend::Cpu,
                    Some("wgpu") => ParticleBackend::Wgpu,
                    Some("mixed") => ParticleBackend::Mixed,
                    Some(other) => {
                        return Err(format!("unknown particle backend '{other}'"));
                    }
                };
                let id = self.spawn_particle_with_backend(&path, node.as_deref(), backend)?;
                Ok(format!(
                    "已 spawn 粒子 `{}`（实例序号 {}，{backend:?}）",
                    path.display(),
                    self.index_of(id),
                ))
            }
            SceneCommand::ParticleStop { index } => {
                self.stop_particle_at(*index)?;
                Ok(format!("实例 {index} 已停止发射"))
            }
            SceneCommand::ParticleDestroy { index } => {
                self.destroy_particle_at(*index)?;
                Ok(format!("实例 {index} 已销毁"))
            }
            SceneCommand::ParticleSetIntensity { index, value } => {
                if !value.is_finite() || *value < 0.0 {
                    return Err(format!("intensity 必须是非负有限数，收到 {value}"));
                }
                self.set_particle_intensity_at(*index, *value)?;
                Ok(format!("实例 {index} intensity = {value}"))
            }
            SceneCommand::ParticleSetDissolve {
                index,
                amount,
                edge,
            } => {
                self.set_particle_dissolve_at(*index, *amount, *edge)?;
                Ok(match edge {
                    Some(edge) => format!("实例 {index} dissolve = {amount} / edge = {edge}"),
                    None => format!("实例 {index} dissolve = {amount}"),
                })
            }
            SceneCommand::ParticleSetPaused { index, paused } => {
                self.set_particle_paused_at(*index, *paused)?;
                Ok(format!(
                    "实例 {index} {}",
                    if *paused { "已暂停" } else { "已恢复" }
                ))
            }
            _ => unreachable!("apply_particle_command 只接收粒子命令"),
        }
    }

    /// 内部实例 id → 序号（创建顺序）。
    fn index_of(&self, id: ParticleInstanceId) -> u32 {
        self.particles.index_of(id).unwrap_or(u32::MAX)
    }

    /// 兼容旧调用点：粒子效果路径解析（相对进程工作目录）。
    ///
    /// `resolve_scene_path` 会把相对路径锚到场景文件目录；粒子效果的
    /// `texture_path` 按工作目录解析，spawn 的 effect 路径保持同一口径。
    #[allow(dead_code)] // 兼容旧调用点的预留入口，当前主路径已改走 spawn 传参
    fn resolve_effect_path(&self, effect: &str) -> PathBuf {
        let path = PathBuf::from(effect);
        if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        }
    }
}
