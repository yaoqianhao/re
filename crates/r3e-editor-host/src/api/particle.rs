//! 粒子实例控制（`particle.*` 六条，阶段 3 T2b）。
//!
//! 与 `nav.*` / `anim.*` 同一种分层：协议层是子 trait（`EngineApi: ParticleApi`），
//! 宿主这边一句委托，语义与回包整形都在本文件。真正的实例表在 `r3e-runtime` 的
//! [`ParticleSystem`] 里，由 [`LocalEngineApi::particles`] 按**同一份**借用递进来——
//! 编辑器 spawn 的实例下一帧就由主循环推进、由渲染器画出来。
//!
//! # 错误口径
//!
//! * 宿主没挂粒子系统（headless 测试）：`ENGINE_ERROR` + 「未接入」，绝不假装成功；
//! * 序号越界 / intensity 超 `0..=3` / 溶解超 `0..=1` / 效果文件不存在 / 节点名
//!   拼错：`INVALID_PARAMS`——这几类的下一步都是「改参数」，回成引擎错误会把调用方
//!   引向错误的方向。
//!
//! 范围校验一律交给 `ParticleSystem`（脚本命令槽走的是同一批方法），协议层不另抄
//! 一份：两处各写一遍，迟早出现「脚本能设 3.0、RPC 被拦在 2.9」的静默失配。

use glam::Mat4;
use r3e_runtime::particle::{ParticleBackend, ParticleInstanceId, ParticleSystem};

use super::support::*;
use super::*;

/// 宿主没挂粒子系统时的统一报错。
fn no_system() -> RpcFailure {
    RpcFailure::new(
        ENGINE_ERROR,
        "宿主未接入粒子系统（headless 装配），`particle.*` 不可用",
    )
}

/// 取粒子系统；没挂就明确报「不可用」。
fn system<'a>(api: &'a mut LocalEngineApi<'_>) -> Result<&'a mut ParticleSystem, RpcFailure> {
    api.particles.as_deref_mut().ok_or_else(no_system)
}

/// 序号寻址 + 错误整形：越界由 [`ParticleSystem::id_by_index`] 判，这里只换错误类型。
fn id_at(particles: &ParticleSystem, index: u32) -> Result<ParticleInstanceId, RpcFailure> {
    particles
        .id_by_index(index)
        .map_err(RpcFailure::invalid_params)
}

/// `particle.spawn`：加载 RON 效果并生成实例，回新实例序号。
///
/// 路径解析走 [`resolve_request_path`]：绝对路径照用，相对路径先按工作目录、再按
/// 当前场景文件所在目录——与编辑器里填 `lv2.json` 时用户心里那个"当前目录"一致。
/// 后端名先解析再 spawn：写错了不该等到加载完资产才发现。
pub(super) fn particle_spawn(
    api: &mut LocalEngineApi<'_>,
    effect: &str,
    node: Option<&str>,
    backend: Option<&str>,
) -> Result<Value, RpcFailure> {
    let backend_name = backend.unwrap_or("cpu");
    let backend_value = ParticleBackend::parse(backend_name).map_err(RpcFailure::invalid_params)?;
    let path = resolve_request_path(&api.scene_label, effect);
    if !path.is_file() {
        return Err(RpcFailure::invalid_params(format!(
            "粒子效果文件不存在：{}",
            path.display()
        )));
    }
    // 场景（读）与粒子表（写）是宿主的两块独立状态：分别借字段，互不挡路。
    let document = api.scene.borrow();
    let scene = document.as_scene();
    let node_id =
        match node {
            Some(name) => Some(scene.find_id(name).ok_or_else(|| {
                RpcFailure::invalid_params(format!("粒子绑定节点 `{name}` 不存在"))
            })?),
            None => None,
        };
    let particles = api.particles.as_deref_mut().ok_or_else(no_system)?;
    let id = particles
        .spawn_with_backend(&path, scene, node_id, Mat4::IDENTITY, backend_value)
        .map_err(RpcFailure::invalid_params)?;
    let index = particles.index_of(id).unwrap_or(u32::MAX);
    Ok(json!({
        "index": index,
        "effect": plain_abs_path(&path),
        "node": node,
        "backend": backend_name,
        "instances": particles.len(),
    }))
}

/// `particle.stop`：停止发射，存量粒子自然消亡（实例仍占序号）。
pub(super) fn particle_stop(api: &mut LocalEngineApi<'_>, index: u32) -> Result<Value, RpcFailure> {
    let particles = system(api)?;
    let id = id_at(particles, index)?;
    particles.stop(id).map_err(RpcFailure::invalid_params)?;
    Ok(json!({
        "index": index,
        "stopped": true,
        "instances": particles.len(),
    }))
}

/// `particle.destroy`：立即销毁实例（后面的实例序号整体前移）。
pub(super) fn particle_destroy(
    api: &mut LocalEngineApi<'_>,
    index: u32,
) -> Result<Value, RpcFailure> {
    let particles = system(api)?;
    let id = id_at(particles, index)?;
    particles.destroy(id).map_err(RpcFailure::invalid_params)?;
    Ok(json!({
        "index": index,
        "destroyed": true,
        "instances": particles.len(),
    }))
}

/// `particle.setintensity`：改写整体强度（`0..=3`，范围由 [`ParticleSystem`] 判）。
pub(super) fn particle_set_intensity(
    api: &mut LocalEngineApi<'_>,
    index: u32,
    value: f32,
) -> Result<Value, RpcFailure> {
    let particles = system(api)?;
    let id = id_at(particles, index)?;
    particles
        .set_intensity(id, value)
        .map_err(RpcFailure::invalid_params)?;
    Ok(json!({ "index": index, "intensity": value }))
}

/// `particle.setdissolve`：改写溶解阈值（`0..=1`），`edge` 省略即保留 RON 原值。
pub(super) fn particle_set_dissolve(
    api: &mut LocalEngineApi<'_>,
    index: u32,
    amount: f32,
    edge: Option<f32>,
) -> Result<Value, RpcFailure> {
    let particles = system(api)?;
    let id = id_at(particles, index)?;
    particles
        .set_dissolve(id, amount, edge)
        .map_err(RpcFailure::invalid_params)?;
    Ok(json!({ "index": index, "amount": amount, "edge": edge }))
}

/// `particle.setpaused`：暂停 / 恢复推进（GPU 仿真失败过的实例不许直接恢复）。
pub(super) fn particle_set_paused(
    api: &mut LocalEngineApi<'_>,
    index: u32,
    paused: bool,
) -> Result<Value, RpcFailure> {
    let particles = system(api)?;
    let id = id_at(particles, index)?;
    particles
        .set_paused(id, paused)
        .map_err(RpcFailure::invalid_params)?;
    Ok(json!({ "index": index, "paused": paused }))
}
