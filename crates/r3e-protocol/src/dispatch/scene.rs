//! `scene.*` / `anim.*` 臂。
//!
//! 命中不到本组时交给 [`super::media::dispatch_media`]，不在本文件回错误。

use super::*;
use crate::verify::{VerifyQuery, VerifyTarget};

pub(super) fn dispatch_scene(
    api: &mut dyn EngineApi,
    id: Option<Value>,
    params: &Value,
    method: &str,
    raw: &str,
) -> Response {
    match method {
        "scene.list" => {
            let filter = param(params, "filter").and_then(Value::as_str);
            let limit = match param(params, "limit") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(n) => Some(n as usize),
                    None => {
                        return Response::fail(
                            id,
                            RpcFailure::invalid_params("参数 `limit` 应为非负整数"),
                        )
                    }
                },
            };
            match api.scene_list(filter, limit) {
                Ok(nodes) => Response::ok(id, json!({ "count": nodes.len(), "nodes": nodes })),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.get" => match with_node(params, |node| api.scene_get(node)) {
            Ok(r) => Response::ok(id, r),
            Err(f) => Response::fail(id, f),
        },
        "scene.settransform" => {
            let patch = match (
                opt_f32_array::<3>(params, "position"),
                opt_f32_array::<4>(params, "rotation"),
                opt_f32_array::<3>(params, "scale"),
            ) {
                (Ok(p), Ok(r), Ok(s)) => TransformPatch {
                    position: p,
                    rotation: r,
                    scale: s,
                },
                (Err(f), _, _) | (_, Err(f), _) | (_, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params(
                        "position / rotation / scale 至少要给一个（否则这次调用没有意义）",
                    ),
                );
            }
            match with_node(params, |node| api.scene_set_transform(node, patch)) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.spawn" => {
            let object = param(params, "object")
                .or_else(|| param(params, "desc"))
                .cloned()
                .unwrap_or(Value::Null);
            if !object.is_object() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params("缺少对象参数 `object`（物件描述）"),
                );
            }
            match api.scene_spawn(object) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.remove" => match with_node(params, |node| api.scene_remove(node)) {
            Ok(r) => Response::ok(id, r),
            Err(f) => Response::fail(id, f),
        },
        // 材质契约：metallic / roughness / emissive 三个字段可分别给，
        // 一个都不给视为无意义调用；具体收敛由宿主材质结构完成。
        "scene.setmaterial" => {
            let patch = match (
                opt_f32(params, "metallic"),
                opt_f32(params, "roughness"),
                opt_f32_array::<3>(params, "emissive"),
            ) {
                (Ok(m), Ok(r), Ok(e)) => MaterialPatch {
                    metallic: m,
                    roughness: r,
                    emissive: e,
                },
                (Err(f), _, _) | (_, Err(f), _) | (_, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params(
                        "metallic / roughness / emissive 至少要给一个（否则这次调用没有意义）",
                    ),
                );
            }
            match with_node(params, |node| api.scene_set_material(node, patch)) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 环境探针契约：字段可分别给，一个都不给视为无意义调用；
        // `enabled = false` 是唯一的「清空」入口，与「什么都没给」区分开。
        "scene.setenvironment" => {
            let patch = match (
                opt_bool(params, "enabled"),
                opt_f32_array::<3>(params, "sky_zenith"),
                opt_f32_array::<3>(params, "sky_horizon"),
                opt_f32_array::<3>(params, "ground"),
                opt_f32_array::<3>(params, "sun_dir"),
                opt_f32_array::<3>(params, "sun_color"),
                opt_f32(params, "sun_intensity"),
                opt_f32(params, "intensity"),
            ) {
                (
                    Ok(enabled),
                    Ok(zenith),
                    Ok(horizon),
                    Ok(ground),
                    Ok(dir),
                    Ok(sun),
                    Ok(si),
                    Ok(i),
                ) => EnvironmentPatch {
                    enabled,
                    sky_zenith: zenith,
                    sky_horizon: horizon,
                    ground,
                    sun_dir: dir,
                    sun_color: sun,
                    sun_intensity: si,
                    intensity: i,
                },
                (Err(f), ..)
                | (_, Err(f), ..)
                | (_, _, Err(f), ..)
                | (_, _, _, Err(f), ..)
                | (_, _, _, _, Err(f), ..)
                | (_, _, _, _, _, Err(f), ..)
                | (_, _, _, _, _, _, Err(f), _)
                | (_, _, _, _, _, _, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params(
                        "environment 补丁至少要给一个字段（或 enabled=false 清空）",
                    ),
                );
            }
            match api.scene_set_environment(patch) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 反射探针契约（扩展二十三）：字段可分别给，一个都不给视为无意义调用。
        // 与 set_environment 的区别是「两条独立的线」：这里只动 environment_map 段，
        // 解析天空 / SH 系数一律不碰；`enabled = false` 只翻开关、保留路径。
        // 路径解析（相对场景目录 → 绝对路径）与文件读取都在宿主侧完成，本层只搬字符串。
        "scene.setenvironmentmap" => {
            let patch = match (
                opt_bool(params, "enabled"),
                opt_str(params, "equirect"),
                opt_str_list(params, "faces"),
                opt_i32(params, "face_size"),
                opt_i32(params, "mip_levels"),
                opt_f32(params, "intensity"),
            ) {
                (Ok(enabled), Ok(equirect), Ok(faces), Ok(face_size), Ok(mips), Ok(intensity)) => {
                    EnvironmentMapPatch {
                        enabled,
                        equirect: equirect.map(str::to_string),
                        faces,
                        face_size,
                        mip_levels: mips,
                        intensity,
                    }
                }
                (Err(f), ..)
                | (_, Err(f), ..)
                | (_, _, Err(f), ..)
                | (_, _, _, Err(f), ..)
                | (_, _, _, _, Err(f), ..)
                | (_, _, _, _, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params(
                        "environment_map 补丁至少要给一个字段（或 enabled=false 临时关闭）",
                    ),
                );
            }
            match api.scene_set_environment_map(patch) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 后处理契约（扩展十三）：字段可分别给，一个都不给视为无意义调用；
        // `enabled = false` 是唯一的「清空」入口。`tonemap` 名字的合法性由宿主判定。
        "scene.setpostfx" => {
            let patch = match (
                opt_bool(params, "enabled"),
                opt_f32(params, "exposure"),
                opt_str(params, "tonemap"),
                opt_bool(params, "bloom_enabled"),
                opt_f32(params, "bloom_threshold"),
                opt_f32(params, "bloom_knee"),
                opt_f32(params, "bloom_intensity"),
                opt_bool(params, "fxaa"),
            ) {
                (
                    Ok(enabled),
                    Ok(exposure),
                    Ok(tonemap),
                    Ok(bloom_enabled),
                    Ok(bloom_threshold),
                    Ok(bloom_knee),
                    Ok(bloom_intensity),
                    Ok(fxaa),
                ) => PostFxPatch {
                    enabled,
                    exposure,
                    tonemap: tonemap.map(str::to_string),
                    bloom_enabled,
                    bloom_threshold,
                    bloom_knee,
                    bloom_intensity,
                    fxaa,
                },
                (Err(f), ..)
                | (_, Err(f), ..)
                | (_, _, Err(f), ..)
                | (_, _, _, Err(f), ..)
                | (_, _, _, _, Err(f), ..)
                | (_, _, _, _, _, Err(f), ..)
                | (_, _, _, _, _, _, Err(f), _)
                | (_, _, _, _, _, _, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params(
                        "postfx 补丁至少要给一个字段（或 enabled=false 清空）",
                    ),
                );
            }
            match api.scene_set_postfx(patch) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 环境光遮蔽契约（扩展十七）：字段可分别给，一个都不给视为无意义调用；
        // 与 set_postfx 不同，`enabled = false` 只关遮蔽，后处理段其余设置保留。
        "scene.setssao" => {
            // 显式 `null` 一律视为「没给」：不少 JSON 客户端会把未填字段序列化成 `null`。
            let enabled = match param(params, "enabled") {
                None | Some(Value::Null) => Ok(None),
                Some(_) => opt_bool(params, "enabled"),
            };
            let patch = match (
                enabled,
                opt_num(params, "radius"),
                opt_num(params, "bias"),
                opt_num(params, "intensity"),
                opt_i32(params, "samples"),
            ) {
                (Ok(enabled), Ok(radius), Ok(bias), Ok(intensity), Ok(samples)) => SsaoPatch {
                    enabled,
                    radius,
                    bias,
                    intensity,
                    samples,
                },
                (Err(f), ..)
                | (_, Err(f), ..)
                | (_, _, Err(f), ..)
                | (_, _, _, Err(f), ..)
                | (_, _, _, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(id, RpcFailure::invalid_params("ssao 补丁至少要给一个字段"));
            }
            match api.scene_set_ssao(patch) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 动画混合树契约（扩展十八 A）：`scene.anim_layers` 只读，`scene.anim_layer_set`
        // 补丁式写入。模式名 / 遮罩串原样透传，认不认识由宿主的 `LayerMode::parse`
        // 与遮罩解析决定——本层同样不认识 `r3e_core` 的任何类型。
        "scene.animlayers" => {
            // `opt_str` 已把显式 null 当「未给」：编辑器面板常把「没选实例」序列化成 null。
            let instance = match opt_str(params, "instance") {
                Ok(v) => v.map(|s| s.to_string()),
                Err(f) => return Response::fail(id, f),
            };
            let limit = match param(params, "limit") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(n) => Some(n as usize),
                    None => {
                        return Response::fail(
                            id,
                            RpcFailure::invalid_params("参数 `limit` 应为非负整数"),
                        )
                    }
                },
            };
            match api.scene_anim_layers(instance.as_deref(), limit) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.animlayerset" => {
            let instance = match require_str(params, "instance") {
                Ok(s) if !s.trim().is_empty() => s.to_string(),
                Ok(_) => {
                    return Response::fail(
                        id,
                        RpcFailure::invalid_params("参数 `instance` 不能为空"),
                    )
                }
                Err(f) => return Response::fail(id, f),
            };
            // `layer` 缺省 = 第一层，与脚本侧「空名取第一层」保持一致。
            let layer = match opt_str(params, "layer") {
                Ok(v) => v.unwrap_or_default().to_string(),
                Err(f) => return Response::fail(id, f),
            };
            let patch = match (
                opt_num(params, "weight"),
                opt_str(params, "mode"),
                opt_str(params, "mask"),
                opt_num(params, "speed"),
                opt_str(params, "clip"),
                opt_str(params, "sync"),
                opt_str(params, "sync_source"),
                opt_num(params, "clip_offset"),
                opt_num(params, "clip_speed"),
                opt_bool(params, "clip_looping"),
            ) {
                (
                    Ok(weight),
                    Ok(mode),
                    Ok(mask),
                    Ok(speed),
                    Ok(clip),
                    Ok(sync),
                    Ok(sync_source),
                    Ok(clip_offset),
                    Ok(clip_speed),
                    Ok(clip_looping),
                ) => AnimLayerPatch {
                    instance,
                    layer,
                    weight,
                    mode: mode.map(|s| s.to_string()),
                    mask: mask.map(|s| s.to_string()),
                    speed,
                    clip: clip.map(|s| s.to_string()),
                    sync: sync.map(|s| s.to_string()),
                    sync_source: sync_source.map(|s| s.to_string()),
                    clip_offset,
                    clip_speed,
                    clip_looping,
                },
                (Err(f), ..)
                | (_, Err(f), ..)
                | (_, _, Err(f), ..)
                | (_, _, _, Err(f), ..)
                | (_, _, _, _, Err(f), ..)
                | (_, _, _, _, _, Err(f), ..)
                | (_, _, _, _, _, _, Err(f), ..)
                | (_, _, _, _, _, _, _, Err(f), ..)
                | (_, _, _, _, _, _, _, _, Err(f), ..)
                | (_, _, _, _, _, _, _, _, _, Err(f)) => return Response::fail(id, f),
            };
            if patch.is_empty() {
                return Response::fail(
                    id,
                    RpcFailure::invalid_params("anim_layer_set 补丁至少要给一个字段"),
                );
            }
            match api.scene_anim_layer_set(patch) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.save" => {
            let path = match param(params, "path") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
                Some(_) => {
                    return Response::fail(
                        id,
                        RpcFailure::invalid_params("参数 `path` 应为非空字符串（可省略）"),
                    )
                }
            };
            match api.scene_save(path) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.shadow" => {
            let patch = match shadow_patch_from(params) {
                Ok(p) => p,
                Err(f) => return Response::fail(id, f),
            };
            match api.scene_shadow(patch) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 场景栈与存档契约（扩展十八 B）：只做参数校验，压栈 / 换资产库 / 重跑脚本
        // 的顺序全在宿主侧——传输层不认识 Scene，也不该知道"换场景要先换资产"。
        "scene.stack" => {
            let limit = match opt_limit(params) {
                Ok(l) => l,
                Err(f) => return Response::fail(id, f),
            };
            match api.scene_stack(limit) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.switch" => {
            let path = match require_str(params, "path") {
                Ok(s) if !s.trim().is_empty() => s,
                Ok(_) => {
                    return Response::fail(id, RpcFailure::invalid_params("参数 `path` 不能为空"))
                }
                Err(f) => return Response::fail(id, f),
            };
            match api.scene_switch(path) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.back" => match api.scene_back() {
            Ok(r) => Response::ok(id, r),
            Err(f) => Response::fail(id, f),
        },
        "scene.archive.save" => {
            let path = match param(params, "path") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
                Some(_) => {
                    return Response::fail(
                        id,
                        RpcFailure::invalid_params("参数 `path` 应为非空字符串（可省略）"),
                    )
                }
            };
            match api.scene_archive_save(path) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.archive.load" => {
            let path = match require_str(params, "path") {
                Ok(s) if !s.trim().is_empty() => s,
                Ok(_) => {
                    return Response::fail(id, RpcFailure::invalid_params("参数 `path` 不能为空"))
                }
                Err(f) => return Response::fail(id, f),
            };
            match api.scene_archive_load(path) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 材质表（M1-S4-D）：`name` 是主键，读写都以「行」为单位。
        // 与上面的 `scene.setMaterial`（节点内联材质补丁）是两件事：那个改某个节点
        // 自己的覆盖值，这两条改全场景共享的材质表。
        "scene.material.dynamics" => {
            let name = match require_str(params, "name") {
                Ok(s) => s.to_string(),
                Err(f) => return Response::fail(id, f),
            };
            let samples = match param(params, "samples") {
                Some(Value::Number(n)) => n.as_u64().unwrap_or(24).min(256) as u32,
                _ => 24,
            };
            let time = match param(params, "time") {
                Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) as f32,
                _ => 0.0,
            };
            match api.material_dynamics(&name, samples, time) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.material.setbudget" => {
            let budget = match param(params, "budget") {
                Some(Value::Number(n)) => n.as_u64().unwrap_or(13) as u32,
                _ => 13,
            };
            if budget > 12 {
                return Response::fail(id, RpcFailure::invalid_params("budget 必须在 0..=12"));
            }
            match api.material_setbudget(budget) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "scene.material.list" => match api.material_list() {
            Ok(r) => Response::ok(id, r),
            Err(f) => Response::fail(id, f),
        },
        "scene.material.upsert" => {
            let decl = match material_upsert_from(params) {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            match api.material_upsert(decl) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 三层体检（M1-S4-F）：只读，不建事务、不推版本、不动 StateHash。
        "scene.verify" => {
            let query = match verify_query_from(params) {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            match api.scene_verify(query) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // ---------------- M2-F05：动画诊断面 ----------------
        // 两条都是只读采样：读事件快照不消费队列、读 IK 计数不推进解算。参数键统一
        // 用 `instance`（不是 `node`）——诊断的对象是动画实例而不是节点，混用会让
        // 「实例名当节点名传」看起来能用、实际永远查不到。
        "anim.events" => {
            let instance = match opt_str(params, "instance") {
                Ok(v) => v.map(|s| s.to_string()),
                Err(f) => return Response::fail(id, f),
            };
            let limit = match param(params, "limit") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_u64() {
                    Some(n) => Some(n as usize),
                    None => {
                        return Response::fail(
                            id,
                            RpcFailure::invalid_params("参数 `limit` 应为非负整数"),
                        )
                    }
                },
            };
            match api.anim_events(instance.as_deref(), limit) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // `instance` 必填：IK 链是「某个实例的腿」，没有「全部实例」这个有意义的默认。
        "anim.ik" => {
            let instance = match anim_instance_arg(params) {
                Ok(s) => s,
                Err(f) => return Response::fail(id, f),
            };
            match api.anim_ik(instance) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // ---------------- 播放控制七条 ----------------
        // 参数名与脚本面的参数**同序同名**（`instance` / `clip` / `time` / `speed` /
        // `looping`），`instance` 一律必填且不许为空串：空串在宿主侧是「取第一个实例」
        // 的脚本默认行为，控制类命令把它暴露成协议就会变成「不写参数也能改别人」。
        "anim.info" => match anim_instance_arg(params) {
            Ok(instance) => match api.anim_info(instance) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            },
            Err(f) => Response::fail(id, f),
        },
        "anim.play" => match anim_instance_arg(params) {
            Ok(instance) => match api.anim_play(instance) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            },
            Err(f) => Response::fail(id, f),
        },
        "anim.stop" => match anim_instance_arg(params) {
            Ok(instance) => match api.anim_stop(instance) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            },
            Err(f) => Response::fail(id, f),
        },
        "anim.setclip" => {
            let instance = match anim_instance_arg(params) {
                Ok(s) => s,
                Err(f) => return Response::fail(id, f),
            };
            let clip = match require_str(params, "clip") {
                Ok(s) if !s.trim().is_empty() => s,
                Ok(_) => {
                    return Response::fail(id, RpcFailure::invalid_params("参数 `clip` 不能为空"))
                }
                Err(f) => return Response::fail(id, f),
            };
            match api.anim_set_clip(instance, clip) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "anim.settime" => {
            let instance = match anim_instance_arg(params) {
                Ok(s) => s,
                Err(f) => return Response::fail(id, f),
            };
            let time = match require_f32(params, "time") {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            match api.anim_set_time(instance, time) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "anim.setspeed" => {
            let instance = match anim_instance_arg(params) {
                Ok(s) => s,
                Err(f) => return Response::fail(id, f),
            };
            let speed = match require_f32(params, "speed") {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            match api.anim_set_speed(instance, speed) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "anim.setlooping" => {
            let instance = match anim_instance_arg(params) {
                Ok(s) => s,
                Err(f) => return Response::fail(id, f),
            };
            let looping = match opt_bool(params, "looping") {
                Ok(Some(v)) => v,
                Ok(None) => {
                    return Response::fail(id, RpcFailure::invalid_params("缺少布尔参数 `looping`"))
                }
                Err(f) => return Response::fail(id, f),
            };
            match api.anim_set_looping(instance, looping) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        _ => media::dispatch_media(api, id, params, method, raw),
    }
}

/// 取必填的动画实例名（`anim.*` 控制类命令共用）：缺失、非字符串、空串都在本层拒。
///
/// 空串单独拦：宿主层对空名沿用脚本口径「取第一个实例」，让协议面也能空着传，等于
/// 给了一条「不指名就改到第一个实例」的隐式入口。
fn anim_instance_arg(params: &Value) -> Result<&str, RpcFailure> {
    let instance = require_str(params, "instance")?;
    if instance.trim().is_empty() {
        return Err(RpcFailure::invalid_params("参数 `instance` 不能为空"));
    }
    Ok(instance)
}

/// 从 RPC 参数解析一份材质表行（[`MaterialUpsert`]，**整行声明而非补丁**）。
///
/// 没给的字段一律 `None`，由宿主取缺省——也就是说「没给法线贴图」的意思是
/// 「这一行没有法线贴图」，不是「别动原来的法线贴图」。想让现有贴图留下，就把
/// `scene.material.list` 读到的值原样传回来。
fn material_upsert_from(params: &Value) -> Result<MaterialUpsert, RpcFailure> {
    let name = match require_str(params, "name") {
        Ok(s) if !s.trim().is_empty() => s.to_string(),
        Ok(_) => return Err(RpcFailure::invalid_params("参数 `name` 不能为空")),
        Err(f) => return Err(f),
    };
    Ok(MaterialUpsert {
        name,
        metallic: opt_num(params, "metallic")?,
        roughness: opt_num(params, "roughness")?,
        emissive: opt_vec3(params, "emissive")?,
        albedo: opt_str(params, "albedo")?.map(str::to_string),
        normal: opt_str(params, "normal")?.map(str::to_string),
        metallic_roughness: opt_str(params, "metallicRoughness")?.map(str::to_string),
        occlusion: opt_str(params, "occlusion")?.map(str::to_string),
        emissive_map: opt_str(params, "emissiveMap")?.map(str::to_string),
        emissive_alpha_mask: opt_bool(params, "emissiveAlphaMask")?,
        uv_scale: opt_f32_array::<2>(params, "uvScale")?,
        parallax_strength: opt_num(params, "parallaxStrength")?,
        alpha_cutoff: opt_num(params, "alphaCutoff")?,
        uv_offset: opt_f32_array::<2>(params, "uvOffset")?,
        uv_rotation: opt_num(params, "uvRotation")?,
        // D6：animations 是对象（camelCase 的 12 通道声明），原样交给宿主校验。
        animations: params.get("animations").cloned(),
        // P8：可选声学材质覆盖（对象 {absorption, reflection} 或 null），原样交给宿主校验。
        acoustics: params.get("acoustics").cloned(),
        acoustics_mode: params.get("acousticsMode").cloned(),
    })
}

/// 从 RPC 参数解析 [`VerifyQuery`]（`scene.verify`，M1-S4-F）。
///
/// `targets` 的**形状**在这里管（数组、每项 `{name, at}`、`at` 必须是三元数组），
/// 数值是否有限留给宿主判——协议层的规矩是「形状错是调用方的错，语义错是场景的错」。
/// 空数组 / 缺省都合法：那是「只做场景自洽体检」。
fn verify_query_from(params: &Value) -> Result<VerifyQuery, RpcFailure> {
    let mut targets = Vec::new();
    match param(params, "targets") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                let name = match item.get("name").and_then(Value::as_str) {
                    Some(s) if !s.trim().is_empty() => s.to_string(),
                    _ => {
                        return Err(RpcFailure::invalid_params(format!(
                            "参数 `targets[{i}].name` 应为非空字符串"
                        )))
                    }
                };
                let Some(Value::Array(at)) = item.get("at") else {
                    return Err(RpcFailure::invalid_params(format!(
                        "参数 `targets[{i}].at` 应为三元数组"
                    )));
                };
                if at.len() != 3 {
                    return Err(RpcFailure::invalid_params(format!(
                        "参数 `targets[{i}].at` 应为三元数组"
                    )));
                }
                let mut xyz = [0.0f32; 3];
                for (axis, v) in at.iter().enumerate() {
                    let Some(n) = v.as_f64() else {
                        return Err(RpcFailure::invalid_params(format!(
                            "参数 `targets[{i}].at` 应为三元数组"
                        )));
                    };
                    xyz[axis] = n as f32;
                }
                targets.push(VerifyTarget { name, at: xyz });
            }
        }
        Some(_) => {
            return Err(RpcFailure::invalid_params("参数 `targets` 应为数组"));
        }
    }
    Ok(VerifyQuery {
        targets,
        limit: opt_limit(params)?,
    })
}
