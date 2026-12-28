//! `serde_json::Value` 上的最小读写助手：GUI 编辑器用它逐字段读写配置，
//! 不改动的键保持原样。浮点写入统一四舍五入到 5 位小数，避免 f32 → f64 的
//! 长尾（例如 0.1 写成 0.10000000149011612）。

use serde_json::{json, Value};

fn tidy(value: f32) -> f64 {
    let rounded = (value as f64 * 100_000.0).round() / 100_000.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// 取出（必要时创建）一个对象字段。
pub fn ensure_object<'a>(value: &'a mut Value, key: &str) -> &'a mut Value {
    if !value.is_object() {
        *value = json!({});
    }
    let needs = value.get(key).map(|v| !v.is_object()).unwrap_or(true);
    if needs {
        value[key] = json!({});
    }
    &mut value[key]
}

/// 取出（必要时创建）一个数组字段。
pub fn ensure_array<'a>(value: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if !value.is_object() {
        *value = json!({});
    }
    let needs = value.get(key).map(|v| !v.is_array()).unwrap_or(true);
    if needs {
        value[key] = json!([]);
    }
    value
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .expect("ensure_array 后必为数组")
}

pub fn remove_key(value: &mut Value, key: &str) {
    if let Some(map) = value.as_object_mut() {
        map.remove(key);
    }
}

pub fn num_or(value: &Value, key: &str, default: f32) -> f32 {
    value
        .get(key)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(default)
}

pub fn set_num(value: &mut Value, key: &str, v: f32) {
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = json!(tidy(v));
}

pub fn int_or(value: &Value, key: &str, default: i64) -> i64 {
    value
        .get(key)
        .and_then(Value::as_i64)
        .or_else(|| value.get(key).and_then(Value::as_f64).map(|v| v as i64))
        .unwrap_or(default)
}

pub fn set_int(value: &mut Value, key: &str, v: i64) {
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = json!(v);
}

pub fn bool_or(value: &Value, key: &str, default: bool) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(default)
}

pub fn set_bool(value: &mut Value, key: &str, v: bool) {
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = json!(v);
}

pub fn str_or(value: &Value, key: &str, default: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_owned()
}

pub fn set_str(value: &mut Value, key: &str, v: &str) {
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = json!(v);
}

pub fn vec3_or(value: &Value, key: &str, default: [f32; 3]) -> [f32; 3] {
    let Some(arr) = value.get(key).and_then(Value::as_array) else {
        return default;
    };
    let mut out = default;
    for (slot, raw) in out.iter_mut().zip(arr.iter()) {
        if let Some(n) = raw.as_f64() {
            *slot = n as f32;
        }
    }
    out
}

pub fn set_vec3(value: &mut Value, key: &str, v: [f32; 3]) {
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = json!([tidy(v[0]), tidy(v[1]), tidy(v[2])]);
}

pub fn vec4_or(value: &Value, key: &str, default: [f32; 4]) -> [f32; 4] {
    let Some(arr) = value.get(key).and_then(Value::as_array) else {
        return default;
    };
    let mut out = default;
    for (slot, raw) in out.iter_mut().zip(arr.iter()) {
        if let Some(n) = raw.as_f64() {
            *slot = n as f32;
        }
    }
    out
}

pub fn set_vec4(value: &mut Value, key: &str, v: [f32; 4]) {
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = json!([tidy(v[0]), tidy(v[1]), tidy(v[2]), tidy(v[3])]);
}

pub fn str_list(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn set_str_list(value: &mut Value, key: &str, items: &[String]) {
    if !value.is_object() {
        *value = json!({});
    }
    let arr: Vec<Value> = items.iter().map(|s| json!(s)).collect();
    value[key] = Value::Array(arr);
}

/// 把 `{"weapon": 0.5}` 这类 `BTreeMap<String, f32>` 格式化为 `"weapon:0.5"`。
pub fn map_f32_to_text(value: &Value, key: &str) -> String {
    let Some(map) = value.get(key).and_then(Value::as_object) else {
        return String::new();
    };
    map.iter()
        .filter_map(|(k, v)| v.as_f64().map(|n| format!("{k}:{}", tidy(n as f32))))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 解析 `"weapon:0.5, fire:1.2"`；空文本返回 `Some(空表)`，格式错误返回 `None`。
pub fn parse_map_f32_text(text: &str) -> Option<Vec<(String, f32)>> {
    let mut out = Vec::new();
    for raw in text.split(',') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let (k, v) = token.split_once(':')?;
        let key = k.trim();
        if key.is_empty() {
            return None;
        }
        let value: f32 = v.trim().parse().ok()?;
        out.push((key.to_owned(), value));
    }
    Some(out)
}

pub fn write_map_f32(value: &mut Value, key: &str, rows: &[(String, f32)]) {
    if rows.is_empty() {
        remove_key(value, key);
        return;
    }
    let mut map = serde_json::Map::new();
    for (k, v) in rows {
        map.insert(k.clone(), json!(tidy(*v)));
    }
    if !value.is_object() {
        *value = json!({});
    }
    value[key] = Value::Object(map);
}

pub fn tags_text(value: &Value, key: &str) -> String {
    str_list(value, key).join(", ")
}

pub fn write_tags_text(value: &mut Value, key: &str, text: &str) {
    let items: Vec<String> = text
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if items.is_empty() {
        remove_key(value, key);
    } else {
        set_str_list(value, key, &items);
    }
}
