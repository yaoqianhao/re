//! `particle.*` 臂（阶段 3 T2b）：`spawn` / `stop` / `destroy` /
//! `setintensity` / `setdissolve` / `setpaused`。
//!
//! 本组在兜底链里排在 `prefab` 之后、`inspect` 之前（`query` → `tx` → `scene`
//! → `media` → `physics` → `character` → `terrain` → `nav` → `prefab` → 本组
//! → `inspect`），命中不到就交给下一组。
//!
//! 参数只做**形状**校验（缺键 / 类型 / 空串）：序号越界、intensity 超 `0..=3`、
//! 溶解超 `0..=1` 全由宿主侧的 `ParticleSystem` 判——同一套规则抄两份，迟早静默
//! 失配。本层只负责把 JSON 变成「宿主听得懂的问题」。

use super::*;

pub(super) fn dispatch_particle(
    api: &mut dyn EngineApi,
    id: Option<Value>,
    params: &Value,
    method: &str,
    raw: &str,
) -> Response {
    match method {
        "particle.spawn" => {
            let effect = match require_str(params, "effect") {
                Ok(v) if !v.trim().is_empty() => v,
                Ok(_) => {
                    return Response::fail(id, RpcFailure::invalid_params("参数 `effect` 不能为空"))
                }
                Err(f) => return Response::fail(id, f),
            };
            // `node` / `backend` 三态：缺省 / `null` = 走缺省；空串一律拒——空串在
            // 节点名与后端名域里都不是合法写法，放过之后宿主只能猜「没给」。
            let node = match opt_str(params, "node") {
                Ok(None) => None,
                Ok(Some(v)) if !v.trim().is_empty() => Some(v),
                Ok(Some(_)) => {
                    return Response::fail(
                        id,
                        RpcFailure::invalid_params("参数 `node` 不能为空（不绑节点请省略）"),
                    )
                }
                Err(f) => return Response::fail(id, f),
            };
            let backend = match opt_str(params, "backend") {
                Ok(None) => None,
                Ok(Some(v)) if !v.trim().is_empty() => Some(v),
                Ok(Some(_)) => {
                    return Response::fail(
                        id,
                        RpcFailure::invalid_params("参数 `backend` 不能为空（用缺省请省略）"),
                    )
                }
                Err(f) => return Response::fail(id, f),
            };
            match api.particle_spawn(effect, node, backend) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        // 后五条都拿序号寻址：缺 `index` 是调用错误（不是「默认第 0 个」）。
        "particle.stop" | "particle.destroy" => {
            let index = match require_index(params) {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            let result = if method == "particle.stop" {
                api.particle_stop(index)
            } else {
                api.particle_destroy(index)
            };
            match result {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "particle.setintensity" => {
            let index = match require_index(params) {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            let value = match require_f32(params, "value") {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            match api.particle_set_intensity(index, value) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "particle.setdissolve" => {
            let index = match require_index(params) {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            let amount = match require_f32(params, "amount") {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            let edge = match opt_num(params, "edge") {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            match api.particle_set_dissolve(index, amount, edge) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        "particle.setpaused" => {
            let index = match require_index(params) {
                Ok(v) => v,
                Err(f) => return Response::fail(id, f),
            };
            let paused = match param(params, "paused") {
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Response::fail(
                        id,
                        RpcFailure::invalid_params("参数 `paused` 应为布尔值"),
                    )
                }
                None => {
                    return Response::fail(id, RpcFailure::invalid_params("缺少布尔参数 `paused`"))
                }
            };
            match api.particle_set_paused(index, paused) {
                Ok(r) => Response::ok(id, r),
                Err(f) => Response::fail(id, f),
            }
        }
        other => inspect::dispatch_inspect(api, id, params, other, raw),
    }
}

/// 必填的非负整数 `index`。
///
/// 走 `opt_uint` 再判空：`index: 2.5` 必须报参数错而不是被截成 2——截断之后操
/// 作的是「另一个实例」，回包完全看不出被改过。
fn require_index(params: &Value) -> Result<u32, RpcFailure> {
    match opt_uint(params, "index") {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(RpcFailure::invalid_params("缺少非负整数参数 `index`")),
        Err(f) => Err(f),
    }
}
