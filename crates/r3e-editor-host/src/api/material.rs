//! `scene.material.*` 两条的宿主实现（M1-S4-D，写路径事务化于 M1-S4-E 前置补债）。
//!
//! 材质表是**场景数据**（`Scene::materials`），写入只经命令层：
//! `upsert` 构造 [`CommandKind::UpsertMaterial`] 后根据当前是否处于事务分两条路走——
//!
//! * **无未决事务**：`Document::apply` —— 推版本、置脏、计写次，并**入撤销栈**。
//!   写场景的 RPC 不许绕开命令层直写：同一次会话里「别的写都能撤销、这一条不能」
//!   是明摆着的洞（S4-D 已知债，此处补齐）。
//! * **有未决事务**：改走 `tx.apply` 的同名 `op`，进影子场景。回包带
//!   `txId` / `staged` / `committed: false`，主场景一字节不动——事务未决时绝不提交。
//!
//! 与 `scene.setmaterial`（节点内联三标量）的分工：
//!
//! * `scene.setmaterial` 改的是「这个物件表面怎么反光」——写在节点里；
//! * `scene.material.upsert` 改的是「这份材质长什么样」——场景级表的一行，
//!   节点用 `materialRef` 按名字引用，改一行所有引用它的物件一起变。
//!
//! 语义口径（与 `patch.rs` 的 `*Patch` **不是一套**）：`MaterialUpsert` 是
//! **整行声明**而不是打补丁。没给的字段取缺省值，想保住现有贴图就把
//! `scene.material.list` 读到的值原样回传——这样「清掉贴图」与「别动贴图」
//! 不再共用 JSON 的 `null`，调用方不可能手滑清空一堆贴图。

use super::support::{optional_array, optional_bool, optional_f32, optional_str, required_str};
use super::tx::map_doc;
use super::*;
use r3e_core::{SceneMaterialDecl, SCENE_MATERIAL_MAX, TEXTURE_SLOTS};
use r3e_doc::CommandKind;

/// `tx.apply` 里这条写点的 `op` 名（与 RPC 方法名同名，事务里外一眼对得上）。
pub(super) const MATERIAL_UPSERT_OP: &str = "scene.material.upsert";

/// 一行材质的投影（`material.list` 单项与 `material.upsert` 回包同构）。
///
/// `users` 按 `materialRef` 反查物件名——「这份材质有没有人用」决定能不能删，
/// 比让调用方自己再查一遍全部节点省一圈；也顺带回答了「改了会牵连谁」。
fn material_row_value(scene: &Scene, decl: &SceneMaterialDecl) -> Value {
    let users: Vec<&str> = scene
        .iter()
        .filter(|node| node.material_ref.as_deref() == Some(decl.name.as_str()))
        .map(|node| node.name.as_str())
        .collect();
    // 贴图只列**声明了的**槽：`null` 和「这个槽没贴图」是同一件事，不必各写一遍。
    let mut textures = serde_json::Map::new();
    for (slot, path) in [
        (TEXTURE_SLOTS[0], decl.albedo.as_deref()),
        (TEXTURE_SLOTS[1], decl.normal.as_deref()),
        (TEXTURE_SLOTS[2], decl.metallic_roughness.as_deref()),
        (TEXTURE_SLOTS[3], decl.occlusion.as_deref()),
        (TEXTURE_SLOTS[4], decl.emissive_map.as_deref()),
    ] {
        if let Some(path) = path {
            textures.insert(slot.to_string(), json!(path));
        }
    }
    let (acoustics, source) = decl.resolved_acoustics();
    let acoustics_source = match source {
        r3e_core::AcousticsSource::Material => "explicit",
        _ => "derived",
    };
    json!({
        "name": decl.name,
        "metallic": decl.metallic,
        "roughness": decl.roughness,
        "emissive": decl.emissive,
        "emissiveAlphaMask": decl.emissive_alpha_mask,
        "textures": Value::Object(textures),
        "uvScale": decl.uv_scale,
        "uvOffset": decl.uv_offset,
        "uvRotation": decl.uv_rotation,
        "parallaxStrength": decl.parallax_strength,
        "alphaCutoff": decl.alpha_cutoff,
        "animations": animations_value(&decl.animations),
        // P8/P9：声学视图——按材质表方案解析出生效值，并回显方案与来源
        "acousticsMode": decl.acoustics_mode.map(|m| m.as_str()),
        "acoustics": {
            "absorption": acoustics.absorption,
            "reflection": acoustics.reflection,
            "source": acoustics_source,
        },
        "users": users,
    })
}

/// D6：把 12 通道声明投影成 RPC 值。只保留已声明（`Some`）的通道，
/// 未声明的不输出——编辑器据此知道哪些槽是活跃的，不必逐个判 null。
fn animations_value(anim: &r3e_core::MaterialAnimations) -> Value {
    let full = match serde_json::to_value(anim) {
        Ok(v) => v,
        Err(_) => return json!({}),
    };
    let mut out = serde_json::Map::new();
    if let Some(obj) = full.as_object() {
        for (k, v) in obj {
            if !v.is_null() {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// `scene.material.list`：整表只读投影。
pub(super) fn material_list(api: &mut LocalEngineApi<'_>) -> Result<Value, RpcFailure> {
    let document = api.scene.borrow();
    let scene: &Scene = &document;
    let materials: Vec<Value> = scene
        .materials
        .iter()
        .map(|decl| material_row_value(scene, decl))
        .collect();
    Ok(json!({
        "count": materials.len(),
        "materials": materials,
    }))
}

/// RPC 参数 → 整行声明（键名口径与 `scene.material.upsert` 的协议层解析一致）。
///
/// 协议层在派发前已按同一套键名解析过一遍；这里再解析一次是给 `tx.apply` 用的：
/// 那条路进来的是原始 `args`，而 `MaterialUpsert` 是纯数据（没有 serde 实现），
/// 只能自己搬。两处键名（`metallicRoughness` / `emissiveMap` / `uvScale`）保持一致，
/// 否则同一份参数在「直写」和「事务」两条路上会解析成两行不同的材质。
pub(super) fn upsert_from_args(args: &Value) -> Result<MaterialUpsert, RpcFailure> {
    Ok(MaterialUpsert {
        name: required_str(args, "name")?,
        metallic: optional_f32(args, "metallic")?,
        roughness: optional_f32(args, "roughness")?,
        emissive: optional_array::<3>(args, "emissive")?,
        albedo: optional_str(args, "albedo")?,
        normal: optional_str(args, "normal")?,
        metallic_roughness: optional_str(args, "metallicRoughness")?,
        occlusion: optional_str(args, "occlusion")?,
        emissive_map: optional_str(args, "emissiveMap")?,
        emissive_alpha_mask: optional_bool(args, "emissiveAlphaMask")?,
        uv_scale: optional_array::<2>(args, "uvScale")?,
        parallax_strength: optional_f32(args, "parallaxStrength")?,
        alpha_cutoff: optional_f32(args, "alphaCutoff")?,
        uv_offset: optional_array::<2>(args, "uvOffset")?,
        uv_rotation: optional_f32(args, "uvRotation")?,
        animations: args.get("animations").cloned(),
        acoustics: args.get("acoustics").cloned(),
        acoustics_mode: args.get("acousticsMode").cloned(),
    })
}

/// 整行声明 → 收敛后的表行；名字收敛后为空即参数错误。
///
/// 两条入口（本文件的 `material_upsert`、`tx.rs` 的 `tx.apply` 白名单）共用本函数：
/// 各写一遍收敛逻辑，迟早一边 trim 一边不 trim。收敛后才判空——名字只有空格 =
/// 空名，这种「看着有名字实际没有」早报比塞进表好。
pub(super) fn decl_from_upsert(decl: MaterialUpsert) -> Result<SceneMaterialDecl, RpcFailure> {
    let defaults = SceneMaterialDecl::default();
    let row = SceneMaterialDecl {
        name: decl.name,
        metallic: decl.metallic.unwrap_or(defaults.metallic),
        roughness: decl.roughness.unwrap_or(defaults.roughness),
        emissive: decl.emissive.unwrap_or(defaults.emissive),
        // PBR-5~8：RPC upsert 暂不暴露，保留缺省（关闭）；场景 JSON 可完整配置。
        extras: defaults.extras,
        albedo: decl.albedo,
        normal: decl.normal,
        metallic_roughness: decl.metallic_roughness,
        occlusion: decl.occlusion,
        emissive_map: decl.emissive_map,
        emissive_alpha_mask: decl
            .emissive_alpha_mask
            .unwrap_or(defaults.emissive_alpha_mask),
        uv_scale: decl.uv_scale.unwrap_or(defaults.uv_scale),
        uv_offset: decl.uv_offset.unwrap_or(defaults.uv_offset),
        uv_rotation: decl.uv_rotation.unwrap_or(defaults.uv_rotation),
        parallax_strength: decl.parallax_strength.unwrap_or(defaults.parallax_strength),
        alpha_cutoff: decl.alpha_cutoff.unwrap_or(defaults.alpha_cutoff),
        // 造边 RIM（P9）：RPC upsert 暂不暴露，保留缺省（关闭）。
        // 场景 JSON 的 postfx.edge 与材质 rim* 字段仍可完整配置。
        rim_intensity: defaults.rim_intensity,
        rim_power: defaults.rim_power,
        // 换边（P10）：RPC upsert 暂不暴露，保留缺省（关闭）。
        edge_mode: defaults.edge_mode,
        edge_threshold: defaults.edge_threshold,
        edge_softness: defaults.edge_softness,
        edge_speed: defaults.edge_speed,
        // D6：编辑器配置的 12 通道声明。协议层只搬 Value，这里做形状校验 +
        // core 侧 sanitize（非有限归零、wave 越界回 0、amp=0 时 speed 归零），
        // 与场景 JSON 走同一条收敛口径。
        animations: match decl.animations {
            Some(ref value) => {
                serde_json::from_value::<r3e_core::MaterialAnimations>(value.clone())
                    .map_err(|e| RpcFailure::invalid_params(format!("animations 格式错误：{e}")))?
                    .sanitized()
            }
            None => defaults.animations,
        },
        // P8：可选声学材质覆盖；形状校验 + core 侧 sanitize（缺省 / null = 光学推导）。
        acoustics: match decl.acoustics {
            Some(ref value) if !value.is_null() => Some(
                serde_json::from_value::<r3e_core::AcousticsMaterial>(value.clone())
                    .map_err(|e| RpcFailure::invalid_params(format!("acoustics 格式错误：{e}")))?
                    .sanitized(),
            ),
            _ => None,
        },
        // P9：声学方案（auto / defined / null）；非法字符串判参数错误。
        acoustics_mode: match decl.acoustics_mode {
            Some(ref value) if !value.is_null() => {
                let text = value.as_str().ok_or_else(|| {
                    RpcFailure::invalid_params("acousticsMode 必须是字符串（auto / defined）")
                })?;
                let mode = r3e_core::AcousticsMode::parse(text).ok_or_else(|| {
                    RpcFailure::invalid_params("acousticsMode 只能是 auto 或 defined")
                })?;
                Some(mode)
            }
            _ => None,
        },
    }
    .sanitized();
    if row.name.is_empty() {
        return Err(RpcFailure::invalid_params("材质名不能为空"));
    }
    Ok(row)
}

/// `scene.material.upsert`：同名整体覆盖、顺序不变，上限只拦新增。
///
/// 两条路都经命令层，区别只在「提交到主场景」还是「暂存到影子场景」。
pub(super) fn material_upsert(
    api: &mut LocalEngineApi<'_>,
    decl: MaterialUpsert,
) -> Result<Value, RpcFailure> {
    let row = decl_from_upsert(decl)?;
    let name = row.name.clone();
    let mut document = api.scene.borrow_mut();

    // 事务未决：进影子。这里**不**碰主场景，回包形状与 `tx.apply` 对齐，
    // 调用方一眼能看出「这条写还没落地」。
    if let Some(tx_id) = document.tx_session().map(|tx| tx.id().to_string()) {
        let staged = document
            .tx_apply(&tx_id, MATERIAL_UPSERT_OP, move |scene| {
                Ok(CommandKind::upsert_scene_material(scene, row))
            })
            .map_err(map_doc)?;
        return Ok(json!({
            "name": name,
            "txId": tx_id,
            "op": MATERIAL_UPSERT_OP,
            "staged": staged.staged,
            "committed": false,
        }));
    }

    // 表满先在宿主把话说清：命令层的 `Rejected` 会被映射成 `TX_REJECTED`，
    // 而这条 RPC 并没有在事务里，回事务错误码只会把调用方带偏。
    let created = document.scene_material(&name).is_none();
    if created && document.materials.len() >= SCENE_MATERIAL_MAX {
        return Err(RpcFailure::engine(format!(
            "材质表已满（上限 {SCENE_MATERIAL_MAX} 条）：`{name}` 未写入，先删掉没人用的材质"
        )));
    }

    let cmd = CommandKind::upsert_scene_material(&document, row);
    document.apply(&cmd).map_err(map_doc)?;
    let material = document
        .scene_material(&name)
        .map(|decl| material_row_value(&document, decl));
    Ok(json!({
        "name": name,
        "created": created,
        "count": document.materials.len(),
        "material": material,
    }))
}

/// MDEX D6：`scene.material.dynamics` —— 12 通道诊断 + 曲线预览（只读）。
///
/// 曲线用 core 的 `mdex_channel_cpu` 求值，与 shader 的 `mdex_channel` 同源：
/// 编辑器画出来的波形就是引擎跑出来的波形。base 取 `channel_bases`，
/// 与 `pack_channels_with_base` 同一张表。
pub(super) fn material_dynamics(
    api: &mut LocalEngineApi<'_>,
    name: &str,
    samples: u32,
    time: f32,
) -> Result<Value, RpcFailure> {
    use r3e_core::{channel_bases, mdex_channel_cpu, CHANNEL_NAMES, WAVE_NAMES};

    let document = api.scene.borrow();
    let scene: &Scene = &document;
    let decl = scene
        .scene_material(name)
        .ok_or_else(|| RpcFailure::engine(format!("材质 `{name}` 不存在")))?;
    let budget = scene.dynamics_channel_budget;
    let anim = decl.animations.capped(budget);
    let bases = channel_bases(decl);
    let slots = [
        anim.emissive,
        anim.metallic,
        anim.roughness,
        anim.alpha,
        anim.rim,
        anim.rim_power,
        anim.dissolve,
        anim.dissolve_softness,
        anim.uv_u,
        anim.uv_v,
        anim.parallax,
        anim.tint_hue,
    ];

    let mut channels = Vec::new();
    let mut active_count = 0usize;
    for (i, slot) in slots.iter().enumerate() {
        let active = slot.is_some();
        if active {
            active_count += 1;
        }
        let wave = slot.map(|d| d.wave).unwrap_or(0);
        let (at, curve) = match slot {
            Some(d) => {
                let ch = d.pack(bases[i]);
                let at = mdex_channel_cpu(ch, time);
                let n = samples.max(2);
                // 采样一个完整波周期（2π / speed；speed=0 时退化成一个常量窗口）。
                let period = if d.speed.abs() > 1e-6 {
                    std::f32::consts::TAU / d.speed.abs()
                } else {
                    std::f32::consts::TAU
                };
                let curve: Vec<f32> = (0..n)
                    .map(|k| {
                        let t = period * k as f32 / n as f32;
                        mdex_channel_cpu(ch, t)
                    })
                    .collect();
                (at, curve)
            }
            None => (bases[i], Vec::new()),
        };
        channels.push(json!({
            "slot": i,
            "name": CHANNEL_NAMES[i],
            "active": active,
            "wave": WAVE_NAMES.get(wave as usize).copied().unwrap_or("unknown"),
            "amp": slot.map(|d| d.amp).unwrap_or(0.0),
            "speed": slot.map(|d| d.speed).unwrap_or(0.0),
            "phase": slot.map(|d| d.phase).unwrap_or(0.0),
            "at": at,
            "curve": curve,
        }));
    }

    Ok(json!({
        "name": name,
        "activeCount": active_count,
        "capacity": budget,
        "budgetLimited": decl.animations.active_count() > active_count,
        "channels": channels,
    }))
}

/// MDEX D6：`scene.material.setbudget` —— 设置动态通道上限（会话状态）。
/// 不推版本、不进撤销栈；只影响之后的 pack（下帧生效）。
pub(super) fn material_setbudget(
    api: &mut LocalEngineApi<'_>,
    budget: u32,
) -> Result<Value, RpcFailure> {
    if budget > 12 {
        return Err(RpcFailure::invalid_params("budget 必须在 0..=12"));
    }
    let mut document = api.scene.borrow_mut();
    document.write(|scene| scene.dynamics_channel_budget = budget as usize);
    Ok(json!({ "budget": budget }))
}
