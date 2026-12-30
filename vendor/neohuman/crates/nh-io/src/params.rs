//! 参数声明表（`nh-param-decl/1`）：能力清单的机器可读版本 + 落地前校验。
//!
//! 为什么单独成模块：`nh-asset/3` 早期只写了 `capabilities.*.params` 的**计数**，
//! 下游（UE 蓝图、编辑器面板、自动化脚本）拿不到「有哪些参数、各自区间与驱动通道」，
//! 只能反过来读 Rust 常量或猜。参数表本身就是平台对外的能力契约，必须随资产一起
//! 序列化进 `extras.neohuman.parameters`，并且能被 `verify` 独立复核。
//!
//! 本模块只负责**已序列化 JSON 的校验**（不依赖 `nh-customize` / `nh-body` 的类型，
//! 避免 IO 层反向依赖上层），构造侧在 `nh-cli` 的 `emit`。
//!
//! 校验口径（都是「跨工具、跨版本仍然成立」的硬约束）：
//! - `schema` 必须是 [`PARAM_DECL_SCHEMA`]；
//! - `items` 非空，且 `count` 与 `items` 实长一致（计数是给下游快速判断用的，不许漂）；
//! - `id` 非空且**全局唯一**（捏脸与体型共用一个命名空间，重名即参数覆盖）；
//! - `min <= default <= max`、`channel ∈ {bone, morph, material}`；
//! - `groups` 各分组计数之和等于 `items` 长度（分组视图与明细不许对不上）。

use crate::verify::Level;
use serde_json::Value;
use std::collections::BTreeMap;

/// 参数声明表版本。新增字段走版本号，不改语义。
pub const PARAM_DECL_SCHEMA: &str = "nh-param-decl/1";

/// 允许的驱动通道。
/// `root` = 根节点外部缩放（身高唯一通道，运行时由宿主施加，不写资产内骨骼 TRS）。
pub const CHANNELS: [&str; 4] = ["bone", "morph", "material", "root"];

/// 允许的参数集合（捏脸 / 体型）。
pub const SETS: [&str; 2] = ["face_shape", "body_shape"];

/// 校验结果：与 `verify` 的 issue 同构，便于直接并入体检报告。
#[derive(Clone, Debug)]
pub struct DeclIssue {
    pub level: Level,
    pub code: &'static str,
    pub detail: String,
}

fn add(out: &mut Vec<DeclIssue>, level: Level, code: &'static str, detail: String) {
    out.push(DeclIssue {
        level,
        code,
        detail,
    });
}

fn list_capped(items: &[String]) -> String {
    let shown = items.iter().take(5).cloned().collect::<Vec<_>>().join("、");
    if items.len() > 5 {
        format!("{shown}（仅列前 5）")
    } else {
        shown
    }
}

/// 校验一份参数声明表。返回 `(执行的检查项数, 问题列表)`。
///
/// 调用方（`verify`）负责把 checks 累加进总体计数、把问题按级别并入报告；
/// 全部通过时不返回 Info，由调用方自己记一条汇总。
pub fn validate(decl: &Value) -> (usize, Vec<DeclIssue>) {
    let mut checks = 0usize;
    let mut issues: Vec<DeclIssue> = Vec::new();

    if !decl.is_object() {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_TYPE",
            "parameters 不是对象，无法解析参数声明表".into(),
        );
        return (1, issues);
    }

    checks += 1;
    let schema = decl["schema"].as_str().unwrap_or("");
    if schema != PARAM_DECL_SCHEMA {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_SCHEMA",
            format!("parameters.schema = {schema:?}，应为 {PARAM_DECL_SCHEMA}"),
        );
    }

    checks += 1;
    let items = decl["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_EMPTY",
            "parameters.items 为空：契约必须随资产声明完整参数表".into(),
        );
        return (checks, issues);
    }

    checks += 1;
    if let Some(c) = decl["count"].as_u64() {
        if c as usize != items.len() {
            add(
                &mut issues,
                Level::Error,
                "PARAM_DECL_COUNT",
                format!("parameters.count = {c}，但 items 实为 {} 项", items.len()),
            );
        }
    }

    // ---- id：非空 + 全局唯一
    checks += 1;
    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    let mut empty = 0usize;
    for it in &items {
        match it["id"].as_str() {
            Some(id) if !id.trim().is_empty() => {
                *ids.entry(id.to_string()).or_insert(0) += 1;
            }
            _ => empty += 1,
        }
    }
    if empty > 0 {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_ID_EMPTY",
            format!("{empty}/{} 个参数缺 id，下游无法按名寻址", items.len()),
        );
    }
    checks += 1;
    let dups: Vec<String> = ids
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(k, n)| format!("`{k}`×{n}"))
        .collect();
    if !dups.is_empty() {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_DUP_ID",
            format!(
                "{} 个参数 id 重复（全局命名空间内重名会互相覆盖）：{}",
                dups.len(),
                list_capped(&dups)
            ),
        );
    }

    // ---- 逐项：区间 / 通道 / 所属集合
    checks += 1;
    let mut bad_range: Vec<String> = Vec::new();
    let mut bad_channel: Vec<String> = Vec::new();
    let mut bad_set: Vec<String> = Vec::new();
    for it in &items {
        let id = it["id"].as_str().unwrap_or("?");
        let (lo, hi, def) = (
            it["min"].as_f64(),
            it["max"].as_f64(),
            it["default"].as_f64(),
        );
        let range_ok = match (lo, hi, def) {
            (Some(lo), Some(hi), Some(d)) => lo <= hi && d >= lo && d <= hi,
            _ => false,
        };
        if !range_ok {
            bad_range.push(format!("`{id}`"));
        }
        let ch = it["channel"].as_str().unwrap_or("");
        if !CHANNELS.contains(&ch) {
            bad_channel.push(format!("`{id}`={ch}"));
        }
        let set = it["set"].as_str().unwrap_or("");
        if !SETS.contains(&set) {
            bad_set.push(format!("`{id}`={set}"));
        }
    }
    if !bad_range.is_empty() {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_RANGE",
            format!(
                "{} 项区间非法（需 min ≤ default ≤ max）：{}",
                bad_range.len(),
                list_capped(&bad_range)
            ),
        );
    }
    if !bad_channel.is_empty() {
        add(
            &mut issues,
            Level::Error,
            "PARAM_DECL_CHANNEL",
            format!(
                "{} 项 channel 不在 {CHANNELS:?} 内：{}",
                bad_channel.len(),
                list_capped(&bad_channel)
            ),
        );
    }
    if !bad_set.is_empty() {
        add(
            &mut issues,
            Level::Warn,
            "PARAM_DECL_SET",
            format!(
                "{} 项 set 不在 {SETS:?} 内（下游按集合分组时会丢弃）：{}",
                bad_set.len(),
                list_capped(&bad_set)
            ),
        );
    }

    // ---- 分组视图与明细一致
    if let Some(gs) = decl["groups"].as_array() {
        checks += 1;
        let sum: u64 = gs.iter().filter_map(|g| g["params"].as_u64()).sum();
        if sum as usize != items.len() {
            add(
                &mut issues,
                Level::Warn,
                "PARAM_DECL_GROUP_SUM",
                format!(
                    "parameters.groups 计数之和 {sum} != items 实长 {}",
                    items.len()
                ),
            );
        }
    }

    (checks, issues)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: &str, set: &str, group: &str, ch: &str) -> Value {
        json!({
            "id": id,
            "label": id,
            "set": set,
            "group": group,
            "type": "float",
            "channel": ch,
            "min": 0.0,
            "max": 1.0,
            "default": 0.5,
        })
    }

    fn decl(items: Vec<Value>) -> Value {
        json!({
            "schema": PARAM_DECL_SCHEMA,
            "count": items.len(),
            "groups": [{"set": "face_shape", "group": "g", "params": items.len()}],
            "items": items,
        })
    }

    #[test]
    fn unique_decl_passes() {
        let d = decl(vec![
            item("a", "face_shape", "g", "bone"),
            item("b", "body_shape", "g", "morph"),
        ]);
        let (checks, issues) = validate(&d);
        assert!(checks >= 4);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn duplicate_id_is_error() {
        let d = decl(vec![
            item("same", "face_shape", "g", "bone"),
            item("same", "body_shape", "g", "morph"),
        ]);
        let (_, issues) = validate(&d);
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_DUP_ID"));
    }

    #[test]
    fn empty_id_is_error() {
        let d = decl(vec![item("", "face_shape", "g", "bone")]);
        let (_, issues) = validate(&d);
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_ID_EMPTY"));
    }

    #[test]
    fn count_and_group_mismatch_is_caught() {
        let mut d = decl(vec![item("a", "face_shape", "g", "bone")]);
        d["count"] = json!(2);
        d["groups"] = json!([{"set": "face_shape", "group": "g", "params": 3}]);
        let (_, issues) = validate(&d);
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_COUNT"));
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_GROUP_SUM"));
    }

    #[test]
    fn bad_range_and_channel_are_caught() {
        let mut it = item("a", "face_shape", "g", "telepathy");
        it["default"] = json!(9.0);
        let (_, issues) = validate(&decl(vec![it]));
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_RANGE"));
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_CHANNEL"));
    }

    #[test]
    fn wrong_schema_is_error() {
        let mut d = decl(vec![item("a", "face_shape", "g", "bone")]);
        d["schema"] = json!("nh-param-decl/0");
        let (_, issues) = validate(&d);
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_SCHEMA"));
    }

    #[test]
    fn empty_items_is_error_not_silence() {
        let d = decl(vec![]);
        let (_, issues) = validate(&d);
        assert!(issues.iter().any(|i| i.code == "PARAM_DECL_EMPTY"));
    }
}
