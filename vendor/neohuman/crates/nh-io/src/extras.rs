//! `extras.neohuman` 的统一写入口（读-改-写，绝不整体赋值）。
//!
//! 为什么单独成模块：GLB 的 `extras.neohuman` 被多条落地通道共同占用
//! （`nh-face/1` 的面骨元信息、`face_shape` 落地记录、`body_shape` 落地记录、
//! `wardrobe` 装扮记录、以及 emit 最后写入的完整契约）。历史缺陷是三处代码各自
//! `json["extras"]["neohuman"] = json!({...})` 整体赋值，后写的通道会把先写的子键
//! 整块清掉——捏脸记录在身上、体型记录一落地就消失，反过来又会让契约与资产对不上。
//!
//! 本模块只提供「按键写」这一种写法的三个薄封装，所有通道一律走它：
//! 读出现有对象 → 只覆盖本次负责的键 → 写回。未知键（未来版本写入的、第三方工具
//! 写入的）原样保留，这样多通道叠加与跨版本复跑都不会互相清空。

use nh_core::{Error, Result};
use serde_json::{Map, Value};

/// `extras` 下 neohuman 的命名空间键。
pub const EXTRAS_NS: &str = "neohuman";

/// 读出现有命名空间；不存在或不是对象时返回空表（不报错，保持宽松读取）。
pub fn read(json: &Value) -> Map<String, Value> {
    json.get("extras")
        .and_then(|e| e.get(EXTRAS_NS))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default()
}

/// 读取单个子键。
pub fn get<'a>(json: &'a Value, key: &str) -> Option<&'a Value> {
    json.get("extras")?.get(EXTRAS_NS)?.get(key)
}

/// 写回整张表（调用方负责先用 [`read`] 拿到旧表再改）。
pub fn write(json: &mut Value, info: Map<String, Value>) {
    if !json.get("extras").map(Value::is_object).unwrap_or(false) {
        json["extras"] = Value::Object(Map::new());
    }
    json["extras"][EXTRAS_NS] = Value::Object(info);
}

/// 按键写：读-改-写，只动 `key` 一个子键。
pub fn set(json: &mut Value, key: &str, value: Value) {
    let mut info = read(json);
    info.insert(key.to_string(), value);
    write(json, info);
}

/// 批量按键写（同一批只做一次读-改-写，避免中途出现半更新状态）。
pub fn set_many(json: &mut Value, entries: impl IntoIterator<Item = (&'static str, Value)>) {
    let mut info = read(json);
    for (k, v) in entries {
        info.insert(k.to_string(), v);
    }
    write(json, info);
}

/// 删除单个子键（用于「旧记录已失效」的显式清理，正常路径不应调用）。
pub fn remove(json: &mut Value, key: &str) -> Result<Option<Value>> {
    let mut info = read(json);
    let old = info.remove(key);
    if !json.get("extras").map(Value::is_object).unwrap_or(false) {
        return Err(Error::Gltf(format!(
            "extras 不是对象，拒绝写 `{EXTRAS_NS}.{key}`"
        )));
    }
    write(json, info);
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_merges_instead_of_replacing() {
        let mut j = json!({ "extras": { "neohuman": { "face_shape": { "brow": 1.0 } } } });
        set(&mut j, "body_shape", json!({ "height": 1.7 }));
        assert_eq!(j["extras"]["neohuman"]["face_shape"]["brow"], 1.0);
        assert_eq!(j["extras"]["neohuman"]["body_shape"]["height"], 1.7);
    }

    #[test]
    fn set_keeps_unknown_keys_from_other_tools() {
        let mut j = json!({ "extras": { "neohuman": { "vendor_tag": "keep-me" } } });
        set_many(
            &mut j,
            [("schema", json!("nh-asset/3")), ("total_joints", json!(91))],
        );
        assert_eq!(j["extras"]["neohuman"]["vendor_tag"], "keep-me");
        assert_eq!(j["extras"]["neohuman"]["schema"], "nh-asset/3");
        assert_eq!(j["extras"]["neohuman"]["total_joints"], 91);
    }

    #[test]
    fn set_creates_namespace_when_missing() {
        let mut j = json!({ "asset": { "version": "2.0" } });
        set(&mut j, "schema", json!("nh-face/1"));
        assert_eq!(j["extras"]["neohuman"]["schema"], "nh-face/1");
    }

    #[test]
    fn set_is_idempotent() {
        let mut a = json!({ "extras": {} });
        set(&mut a, "x", json!(1));
        let once = a.clone();
        set(&mut a, "x", json!(1));
        assert_eq!(a, once);
    }

    #[test]
    fn set_survives_non_object_extras() {
        let mut j = json!({ "extras": 7 });
        set(&mut j, "schema", json!("nh-face/1"));
        assert_eq!(j["extras"]["neohuman"]["schema"], "nh-face/1");
    }
}
