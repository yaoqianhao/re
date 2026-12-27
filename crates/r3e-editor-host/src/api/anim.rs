//! 动画层列举与补丁（编辑器 RPC 宿主层）。
//!
//! 由 M0-S2 从单体 `api.rs` 搬入：`self` → `api`，其余语句未改写。

use r3e_core::anim_event_fire::FiredEvent;

use super::support::*;
use super::*;

/// 列出混合树层（扩展十八 A）。`instance` 缺省列出全部动画实例的层。
///
/// 显式点名却找不到实例时报参数错误：编辑器把实例名拼错时，回空列表会让人以为
/// 「这个实例没有层」，比直接说「没有这个实例」难排查得多。
pub(super) fn scene_anim_layers(
    api: &mut LocalEngineApi<'_>,
    instance: Option<&str>,
    limit: Option<usize>,
) -> Result<Value, RpcFailure> {
    let scene = api.scene.borrow();
    let mut layers = Vec::new();
    let (mut total, mut instances) = (0usize, 0usize);
    match instance {
        Some(name) => {
            let inst = scene.anim_instance(name).ok_or_else(|| {
                RpcFailure::invalid_params(format!("没有名为 `{name}` 的动画实例"))
            })?;
            instances = 1;
            total = inst.layers.len();
            for layer in inst.layers.iter().take(limit.unwrap_or(usize::MAX)) {
                layers.push(anim_layer_value(&inst.name, layer));
            }
        }
        None => {
            for inst in &scene.animations {
                instances += 1;
                total += inst.layers.len();
                for layer in &inst.layers {
                    layers.push(anim_layer_value(&inst.name, layer));
                }
            }
            layers.truncate(limit.unwrap_or(usize::MAX));
        }
    }
    Ok(json!({
        "count": total,
        "instances": instances,
        "limit": MAX_ANIM_LAYERS,
        "layers": layers,
    }))
}

/// 混合树层补丁（扩展十八 A）：与 `light_set` 不同，层**不能**凭空创建——
/// 层必须绑定片段，凭空建层等于建一个播不了任何动作的空层，因此层不存在一律报错。
/// 所有字符串先解析完再落地，写错的模式 / 片段不会留下半个被改过的层。
pub(super) fn scene_anim_layer_set(
    api: &mut LocalEngineApi<'_>,
    patch: AnimLayerPatch,
) -> Result<Value, RpcFailure> {
    let mode = match patch.mode.as_deref() {
        Some(name) => Some(LayerMode::parse(name).ok_or_else(|| {
            RpcFailure::invalid_params(format!(
                "未知叠加模式 `{name}`（可选：override / additive）"
            ))
        })?),
        None => None,
    };
    let mask = patch.mask.as_deref().map(bone_mask_of);
    let sync = match patch.sync.as_deref() {
        Some(name) => Some(LayerSync::parse(name).ok_or_else(|| {
            RpcFailure::invalid_params(format!("未知采样策略 `{name}`（可选：off / phase）"))
        })?),
        None => None,
    };
    api.scene.borrow_mut().write(|scene| -> Result<Value, RpcFailure> {
    if scene.anim_instance(&patch.instance).is_none() {
        return Err(RpcFailure::invalid_params(format!(
            "没有名为 `{}` 的动画实例",
            patch.instance
        )));
    }
    if let Some(clip) = patch.clip.as_deref() {
        if !scene.set_anim_layer_clip(&patch.instance, &patch.layer, clip) {
            return Err(RpcFailure::invalid_params(format!(
                "实例 `{}` 上没有层 `{}`，或片段 `{clip}` 解析不到",
                patch.instance, patch.layer
            )));
        }
    }
    if let Some(v) = patch.weight {
        if !scene.set_anim_layer_weight(&patch.instance, &patch.layer, v) {
            return Err(layer_missing(&patch.instance, &patch.layer));
        }
    }
    if let Some(v) = mode {
        if !scene.set_anim_layer_mode(&patch.instance, &patch.layer, v) {
            return Err(layer_missing(&patch.instance, &patch.layer));
        }
    }
    if let Some(v) = mask {
        if !scene.set_anim_layer_mask(&patch.instance, &patch.layer, v) {
            return Err(layer_missing(&patch.instance, &patch.layer));
        }
    }
    if let Some(v) = patch.speed {
        if !scene.set_anim_layer_speed(&patch.instance, &patch.layer, v) {
            return Err(layer_missing(&patch.instance, &patch.layer));
        }
    }
    if let Some(v) = sync {
        if !scene.set_anim_layer_sync_strategy(&patch.instance, &patch.layer, v) {
            return Err(layer_missing(&patch.instance, &patch.layer));
        }
    }
    // 扩展四十七：偏移要在 `clip` 之后应用——换片段会把层内收敛成单片段、偏移归零。
    if let Some(offset) = patch.clip_offset {
        let clip = patch.clip.as_deref().unwrap_or_default();
        if !scene.set_anim_layer_clip_phase_offset(&patch.instance, &patch.layer, clip, offset) {
            return Err(RpcFailure::invalid_params(format!(
                "实例 `{}` 的层 `{}` 上没有片段 `{clip}`（`clip_offset` 需配 `clip` 或作用于第一路）",
                patch.instance, patch.layer
            )));
        }
    }
    // 跨层相位源：核心层已在 setter 里挡掉源层不存在 / 自引用 / 成环，这里只透传。
    if let Some(source) = patch.sync_source.as_deref() {
        let source = if source.trim().is_empty() {
            None
        } else {
            Some(source)
        };
        if !scene.set_anim_layer_sync_source(&patch.instance, &patch.layer, source) {
            return Err(RpcFailure::invalid_params(format!(
                "实例 `{}` 的层 `{}` 无法跟随 `{}`（源层不存在、指向自己或成环）",
                patch.instance,
                patch.layer,
                source.unwrap_or("")
            )));
        }
    }
    // 扩展四十八：片段自带速率/循环，两种参数一起下发时只调一次 setter。
    if patch.clip_speed.is_some() || patch.clip_looping.is_some() {
        let clip = patch.clip.as_deref().unwrap_or_default();
        let current = scene.anim_layer_clip_playback(&patch.instance, &patch.layer, clip);
        // 只给循环标志时沿用当前速率；没设过就按原速 1.0，避免"只想停住"被顺手改成别的速度。
        let speed = patch.clip_speed.or(current.map(|(s, _)| s)).unwrap_or(1.0);
        // 只给速率时沿用当前循环标志；没设过默认循环。
        let looping = patch
            .clip_looping
            .or(current.map(|(_, l)| l))
            .unwrap_or(true);
        if !scene.set_anim_layer_clip_playback(&patch.instance, &patch.layer, clip, speed, looping)
        {
            return Err(RpcFailure::invalid_params(format!(
                "实例 `{}` 的层 `{}` 上没有片段 `{clip}`（`clip_speed` / `clip_looping` 需配 `clip` 或作用于第一路）",
                patch.instance, patch.layer
            )));
        }
    }
    let layer = scene
        .anim_layer(&patch.instance, &patch.layer)
        .ok_or_else(|| layer_missing(&patch.instance, &patch.layer))?;
    Ok(json!({
        "layer": anim_layer_value(&patch.instance, layer),
    }))
    })
}

// ---------------- M2-F05：动画事件队列 / 脚部 IK 诊断（两条只读 RPC） ----------------
//
// 两条都只**采样**运行期状态：读事件快照不消费队列、读 IK 计数不推进解算，因此
// 不动 `state_hash`、不进脏标记。字段命名沿用宿主既有风格（`snake_case`），与脚本面
// `r3e-script/src/api/anim_events.rs` 的 `event_map` / `chain_map` / `stats_map`
// **逐字段同名**——面板上的数一旦和脚本抓到的不是一回事，排查会先怀疑引擎。

/// 事件队列快照（`anim.events`）：`count` / `overflow` / `events[]`。
///
/// `count` 是**截断前**的总条数（`limit` 只截 `events` 数组）：否则调用方无法区分
/// 「真没事件」与「被我截掉了」。`limit` 省略即不截断。
pub(super) fn anim_events(
    api: &mut LocalEngineApi<'_>,
    instance: Option<&str>,
    limit: Option<usize>,
) -> Result<Value, RpcFailure> {
    let scene = api.scene.borrow();
    // 显式点名却查不到实例 → 参数错误；不点名 = 全部实例（合法的「没事件」）。
    if let Some(name) = instance {
        if scene.anim_instance(name).is_none() {
            return Err(RpcFailure::invalid_params(format!(
                "没有名为 `{name}` 的动画实例"
            )));
        }
    }
    let events: Vec<&FiredEvent> = match instance {
        Some(name) => scene
            .anim_events()
            .iter()
            .filter(|e| e.instance == name)
            .collect(),
        None => scene.anim_events().iter().collect(),
    };
    let count = events.len();
    let events: Vec<Value> = events
        .into_iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|e| {
            json!({
                "instance": e.instance,
                "clip": e.clip,
                "frame": e.frame,
                "name": e.name,
                // 与脚本面同口径：缺载荷给空串，判空即可，不必再分「没有」和「为空」。
                "payload": e.payload.clone().unwrap_or_default(),
                // M4 飞行专项：通知帧要切的运动模式（`walking` / `flying`）。
                // 同样缺省给空串：空串即「这条事件不切模式」，非空才交给角色库解析。
                "mode": e.mode.clone().unwrap_or_default(),
            })
        })
        .collect();
    Ok(json!({
        "count": count,
        "overflow": scene.anim_event_overflow(),
        "events": events,
    }))
}

/// 脚部 IK 声明与逐帧计数（`anim.ik`）：`instance` / `chains[]` / `stats{}`。
///
/// 实例不存在回参数错误（与 `anim.events` 同口径）：IK 链是「某条腿的声明」，
/// 回空数组会让人以为「实例在、只是没声明腿」。
pub(super) fn anim_ik(api: &mut LocalEngineApi<'_>, instance: &str) -> Result<Value, RpcFailure> {
    let scene = api.scene.borrow();
    let inst = scene
        .anim_instance(instance)
        .ok_or_else(|| RpcFailure::invalid_params(format!("没有名为 `{instance}` 的动画实例")))?;
    let chains: Vec<Value> = inst
        .ik
        .decl()
        .map(|decl| {
            decl.chains
                .iter()
                .map(|c| {
                    json!({
                        "hip": c.hip,
                        "knee": c.knee,
                        "foot": c.foot,
                        "ground_offset": c.ground_offset,
                        "weight": c.weight,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let stats = inst.ik.stats();
    Ok(json!({
        "instance": inst.name,
        "chains": chains,
        "stats": {
            "frames": stats.frames,
            "solved": stats.solved,
            "clamped": stats.clamped,
            "skipped_no_terrain": stats.skipped_no_terrain,
            "skipped_nonuniform_scale": stats.skipped_nonuniform_scale,
            "skipped_missing_node": stats.skipped_missing_node,
            "skipped_degenerate": stats.skipped_degenerate,
            "rejected_nonfinite": stats.rejected_nonfinite,
            "last_error": stats.last_error,
            "max_error": stats.max_error,
            "foot_error_over_limit": stats.foot_error_over_limit,
            "last_reach": stats.last_reach,
        },
    }))
}

// ---------------- 播放控制七条 ----------------
//
// `anim.info` 只读（走 `borrow()`，不推进版本）；其余六条**共用一个写点**：它们改的
// 是同一份运行期状态、回的是同一个状态回包，拆成六个 `document.write` 只会让写点
// 台账多记五笔，换不来任何隔离。
//
// 回包字段与脚本面 `anim_info` 的读数同源（`AnimInstance` / `MorphAnimInstance` 的
// 公开字段），因此 CLI 与脚本看到的时间 / 速度不会是两份口径。

/// `anim.*` 控制类命令的操作单（六条共用一个写点，见本段说明）。
pub(super) enum AnimOp<'a> {
    Play(&'a str),
    Stop(&'a str),
    SetClip { instance: &'a str, clip: &'a str },
    SetTime { instance: &'a str, time: f32 },
    SetSpeed { instance: &'a str, speed: f32 },
    SetLooping { instance: &'a str, looping: bool },
}

/// 实例状态（`anim.info`）：控制类回包的字段 + `clips`（该资产可切换的片段名）。
pub(super) fn anim_info(api: &mut LocalEngineApi<'_>, instance: &str) -> Result<Value, RpcFailure> {
    let scene = api.scene.borrow();
    let mut state = anim_state_value(&scene, instance)?;
    state["clips"] = json!(anim_clips_of(&scene, instance));
    Ok(state)
}

/// 执行一次播放控制并回读**调用之后**的状态。
///
/// 未命中（实例名或片段名解析不到）一律回参数错误并带上名字：回 `false` 会让调用方
/// 以为「命令发了、只是没效果」，而真正的原因是名字拼错了。
pub(super) fn anim_control(
    api: &mut LocalEngineApi<'_>,
    op: AnimOp<'_>,
) -> Result<Value, RpcFailure> {
    let mut document = api.scene.borrow_mut();
    document.write(|scene| -> Result<Value, RpcFailure> {
        let instance = op_instance(&op);
        let applied = match &op {
            AnimOp::Play(name) => scene.play_anim(name),
            AnimOp::Stop(name) => scene.stop_anim(name),
            AnimOp::SetClip { instance, clip } => {
                if !scene.set_anim_clip(instance, clip) {
                    return Err(RpcFailure::invalid_params(format!(
                        "实例 `{instance}` 解析不到片段 `{clip}`（片段名见 anim.info 的 `clips`）"
                    )));
                }
                true
            }
            AnimOp::SetTime { instance, time } => scene.set_anim_time(instance, *time),
            AnimOp::SetSpeed { instance, speed } => scene.set_anim_speed(instance, *speed),
            AnimOp::SetLooping { instance, looping } => scene.set_anim_looping(instance, *looping),
        };
        if !applied {
            return Err(no_instance(instance));
        }
        anim_state_value(scene, instance)
    })
}

/// 操作单作用的实例名。
fn op_instance<'a>(op: &AnimOp<'a>) -> &'a str {
    match op {
        AnimOp::Play(name) | AnimOp::Stop(name) => name,
        AnimOp::SetClip { instance, .. }
        | AnimOp::SetTime { instance, .. }
        | AnimOp::SetSpeed { instance, .. }
        | AnimOp::SetLooping { instance, .. } => instance,
    }
}

/// 节点动画实例优先，其次 morph 权重实例（与脚本面 `anim_instance` 的同名口径一致）。
fn anim_state_value(scene: &Scene, instance: &str) -> Result<Value, RpcFailure> {
    if let Some(inst) = scene.anim_instance(instance) {
        return Ok(json!({
            "instance": inst.name,
            "kind": "node",
            "clip": inst.clip.name,
            "playing": inst.playing,
            "speed": inst.speed,
            "looping": inst.looping,
            "time": inst.sample_time(),
            "duration": inst.clip.duration,
        }));
    }
    if let Some(m) = scene.morph_anim(instance) {
        return Ok(json!({
            "instance": m.name,
            "kind": "morph",
            "clip": m.clip.name,
            "playing": m.playing,
            "speed": m.speed,
            "looping": m.looping,
            "time": m.time,
            "duration": m.clip.duration,
        }));
    }
    Err(no_instance(instance))
}

/// 该实例所属资产下可切换的片段名。
///
/// 前缀取实例名的**第一段**（`<资产名>/<片段名>`），与核心侧 `find_anim_clip` 的解析
/// 范围严格一致：这里列出来的名字，`anim.setclip` 一定能切过去。节点动画与 morph
/// 各用各的片段表——两张表本来就可以不同名，混用会让人以为切换被拒是 bug。
fn anim_clips_of(scene: &Scene, instance: &str) -> Vec<String> {
    if let Some(inst) = scene.anim_instance(instance) {
        return scene.anim_clip_names(asset_of(&inst.name));
    }
    if let Some(m) = scene.morph_anim(instance) {
        return scene.morph_clip_names(asset_of(&m.name));
    }
    Vec::new()
}

/// 实例名（`<资产名>/<片段名>`）的资产段。
fn asset_of(instance_name: &str) -> &str {
    instance_name.split('/').next().unwrap_or("")
}

fn no_instance(instance: &str) -> RpcFailure {
    RpcFailure::invalid_params(format!("没有名为 `{instance}` 的动画实例"))
}
