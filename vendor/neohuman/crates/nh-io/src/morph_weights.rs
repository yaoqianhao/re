//! 形态键库权重回写：把「当前激活的库键」权重写进 GLB 的 `meshes[].weights`。
//!
//! 与 [`crate::body_apply`] 的 morph 段同一套匹配口径（按 mesh 的
//! `extras.targetNames` 名表对名），但独立成一条函数而不是塞进体型通道：
//!
//! - 体型键是 `nh_body_*` 一整套、由 `apply_body_shape` 统一写；
//! - 库键是**用户当前拖出来的那几条**，数量与名字都随面板变，且可能落在牙/眼网格上；
//! - 两条通道同时存在时，合成的 `meshes[].weights` 必须都保住，不能后写的那条
//!   把先写的那条覆盖回 0 —— 这也是必须读-改-写、而不是整体赋值的理由。
//!
//! 匹配不到的键进 `pending` 并在回执里报出来：说明注入那一步没把这批 target
//! 加到对应网格上（多网格资产的顶点域切分错位），而不是「键不存在」。

use nh_core::Result;
use serde_json::json;

use crate::{extras, GlbFile};

/// 库键权重回执：写进 GLB 的键与没找到落点的键。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MorphWeightReport {
    pub applied: Vec<(String, f32)>,
    pub pending: Vec<(String, f32)>,
}

impl MorphWeightReport {
    pub fn is_clean(&self) -> bool {
        self.pending.is_empty()
    }

    /// 一行回执（状态行 / 配方一起用）。
    pub fn summary(&self) -> String {
        if self.applied.is_empty() && self.pending.is_empty() {
            return "形态键：无激活键".to_string();
        }
        let mut text = format!("形态键 {} 条已写权重", self.applied.len());
        if !self.pending.is_empty() {
            let names: Vec<&str> = self.pending.iter().map(|(name, _)| name.as_str()).collect();
            text.push_str(&format!(
                "，{} 条没找到落点（{}）",
                self.pending.len(),
                names.join("/")
            ));
        }
        text
    }
}

/// 把一组 `(键名, 权重)` 按名写进每个含该名的 mesh 的 `weights`。
///
/// 读-改-写：已有的权重数组先读出来，只改本轮命中的槽位，其余原样保留。
/// `nodes[].weights` 也同步写一份 —— 不少查看器只读节点级权重。
pub fn apply_morph_weights(
    file: &GlbFile,
    weights: &[(String, f32)],
) -> Result<(GlbFile, MorphWeightReport)> {
    let mut json = file.json.clone();
    let mut report = MorphWeightReport {
        applied: Vec::new(),
        pending: weights
            .iter()
            .map(|(name, value)| (name.clone(), *value))
            .collect(),
    };
    let mesh_count = json["meshes"].as_array().map(|a| a.len()).unwrap_or(0);
    for mi in 0..mesh_count {
        let Some(names) = json["meshes"][mi]["extras"]["targetNames"].as_array() else {
            continue;
        };
        let names: Vec<String> = names
            .iter()
            .map(|value| value.as_str().unwrap_or_default().to_string())
            .collect();
        if names.is_empty() {
            continue;
        }
        let mut target_count = names.len();
        let mut current: Vec<f32> = json["meshes"][mi]["weights"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
            .unwrap_or_default();
        if current.len() > target_count {
            target_count = current.len();
        }
        current.resize(target_count, 0.0);
        let mut touched = false;
        for (name, value) in weights {
            if let Some(pos) = names.iter().position(|candidate| candidate == name) {
                current[pos] = *value;
                if !report.applied.iter().any(|(done, _)| done == name) {
                    report.applied.push((name.clone(), *value));
                }
                report.pending.retain(|(pending, _)| pending != name);
                touched = true;
            }
        }
        if touched {
            json["meshes"][mi]["weights"] = json!(current);
            for ni in 0..json["nodes"].as_array().map(|a| a.len()).unwrap_or(0) {
                if json["nodes"][ni]["mesh"].as_u64() == Some(mi as u64) {
                    json["nodes"][ni]["weights"] = json!(current);
                }
            }
        }
    }
    // 契约记录：产物里哪个库版本、哪些键被写成了多少。
    extras::set(
        &mut json,
        "face_morph_library",
        json!({
            "schema": nh_face::LIBRARY_SCHEMA,
            "weights": report
                .applied
                .iter()
                .map(|(name, value)| json!({ "name": name, "weight": value }))
                .collect::<Vec<_>>(),
            "pending": report
                .pending
                .iter()
                .map(|(name, value)| json!({ "name": name, "weight": value }))
                .collect::<Vec<_>>(),
        }),
    );
    Ok((
        GlbFile {
            json,
            bin: file.bin.clone(),
            version: file.version,
        },
        report,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> GlbFile {
        GlbFile {
            json: json!({
                "meshes": [
                    {
                        "extras": { "targetNames": ["shape_part_teeth_upper_incisor_size_l", "shape_global_head_height_up"] },
                        "weights": [0.0, 0.0]
                    },
                    {
                        "extras": { "targetNames": ["shape_part_eyeball_size_l"] },
                        "weights": [0.25]
                    }
                ],
                "nodes": [
                    { "mesh": 0 },
                    { "mesh": 1 }
                ]
            }),
            bin: Vec::new(),
            version: 2,
        }
    }

    #[test]
    fn writes_weights_per_mesh_and_keeps_existing() {
        let weights = vec![
            ("shape_global_head_height_up".to_string(), 0.6),
            ("shape_part_eyeball_size_l".to_string(), 0.4),
        ];
        let (out, report) = apply_morph_weights(&file(), &weights).unwrap();
        assert!(report.is_clean(), "{report:?}");
        // f32 → serde_json 会写成 0.6000000238418579，按浮点比较而不是逐字比。
        let weight_of = |json: &serde_json::Value, mesh: usize, slot: usize| -> f64 {
            json["meshes"][mesh]["weights"]
                .as_array()
                .and_then(|weights| weights.get(slot))
                .and_then(|value| value.as_f64())
                .unwrap_or(f64::NAN)
        };
        assert!((weight_of(&out.json, 0, 1) - 0.6).abs() < 1e-6);
        assert_eq!(weight_of(&out.json, 0, 0), 0.0);
        // 节点级权重同步（不少查看器只读节点级）。
        let node_weight = out.json["nodes"][0]["weights"]
            .as_array()
            .and_then(|weights| weights.get(1))
            .and_then(|value| value.as_f64())
            .unwrap_or(f64::NAN);
        assert!((node_weight - 0.6).abs() < 1e-6);
        // 已有权重（0.25）必须保住，只改命中的那条。
        assert!((weight_of(&out.json, 1, 0) - 0.4).abs() < 1e-6);
        assert_eq!(
            out.json["extras"]["neohuman"]["face_morph_library"]["schema"],
            json!(nh_face::LIBRARY_SCHEMA)
        );
    }

    #[test]
    fn unknown_name_goes_pending_not_error() {
        let weights = vec![("shape_part_tongue_width".to_string(), 0.9)];
        let (out, report) = apply_morph_weights(&file(), &weights).unwrap();
        assert_eq!(report.applied.len(), 0);
        assert_eq!(report.pending, weights);
        assert!(report.summary().contains("没找到落点"));
        assert_eq!(
            out.json["extras"]["neohuman"]["face_morph_library"]["pending"][0]["name"],
            json!("shape_part_tongue_width")
        );
    }
}
