//! 场景 JSON 解读：结构摘要来自原始 JSON（保留 `$comment` 与引擎忽略的字段），
//! 校验与世界坐标来自 `r3e-doc` 的权威解析入口（不另造一套场景模型）。

use std::collections::BTreeSet;
use std::path::Path;

use r3e_doc::Document as SceneDocument;
use serde_json::Value;

use crate::model::{
    AssetItem, CameraSummary, Diagnostic, LightSummary, ObjectSummary, PhysicsSummary,
    SceneSummary, SectionsSummary,
};
use crate::startup::{input_dir, read_source};

/// 解读场景文件；返回（摘要，诊断）。文件不存在/解析失败时摘要为 `None`。
pub fn analyze_scene(scene_path: &Path, display: &str) -> (Option<SceneSummary>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let text = match read_source(scene_path) {
        Ok(text) => text,
        Err(err) => {
            diags.push(Diagnostic::error(
                "input.io",
                display,
                format!("读取场景 {} 失败：{err}", scene_path.display()),
            ));
            return (None, diags);
        }
    };
    let raw: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            diags.push(Diagnostic::error(
                "input.scene_parse",
                display,
                format!("场景 JSON 解析失败：{err}"),
            ));
            return (None, diags);
        }
    };
    // 权威解析 + 文档层校验：与编辑器 / CI 同一套入口与同一套 Issue 码。
    let parsed = match SceneDocument::from_json_str(&text) {
        Ok(mut doc) => {
            doc.set_base_dir(input_dir(scene_path));
            let issues = doc.validate();
            for issue in issues {
                let mut diag = Diagnostic::new(
                    &issue.severity.to_string(),
                    &format!("doc.{}", issue.code),
                    display,
                    None,
                    issue.msg.clone(),
                );
                if let Some(hint) = issue.hint.clone() {
                    diag = diag.with_hint(hint);
                }
                diags.push(diag);
            }
            Some(doc)
        }
        Err(err) => {
            diags.push(Diagnostic::error(
                "input.scene_parse",
                display,
                format!("场景结构校验失败：{err}"),
            ));
            None
        }
    };

    let scene_dir = input_dir(scene_path);
    let mut summary = SceneSummary {
        name: str_field(&raw, "name").unwrap_or_default(),
        comment: str_field(&raw, "$comment"),
        camera: parse_camera(raw.get("camera")),
        light: parse_light(raw.get("light")),
        physics: parse_physics(raw.get("physics")),
        input: raw.get("input").cloned().unwrap_or(Value::Null),
        objects: Vec::new(),
        assets: Vec::new(),
        sections: SectionsSummary {
            materials: array_len(&raw, "materials"),
            texts: array_len(&raw, "texts"),
            ui: array_len(&raw, "ui"),
            terrain: array_len(&raw, "terrain"),
            spawns: array_len(&raw, "spawns"),
            instances: array_len(&raw, "instances"),
            lights: array_len(&raw, "lights"),
            probes: array_len(&raw, "probes"),
            fog_volumes: array_len(&raw, "fog_volumes"),
            environment: present(&raw, "environment"),
            postfx: present(&raw, "postfx"),
            fog: present(&raw, "fog"),
            volumetric_fog: present(&raw, "volumetric_fog"),
            god_rays: present(&raw, "god_rays"),
            occlusion: present(&raw, "occlusion"),
            environment_map: present(&raw, "environment_map"),
        },
        notify_events: Vec::new(),
    };
    if summary.name.is_empty() {
        if let Some(doc) = parsed.as_ref() {
            summary.name = doc.name.clone();
        }
    }

    let mut event_names = BTreeSet::new();
    if let Some(objects) = raw.get("objects").and_then(Value::as_array) {
        for item in objects {
            let name = str_field(item, "name").unwrap_or_default();
            let position = vec3_field(item, "position").unwrap_or([0.0; 3]);
            let world_position = parsed
                .as_ref()
                .and_then(|doc| doc.find(&name))
                .map(|node| {
                    let p = node.world_position();
                    [p.x, p.y, p.z]
                })
                .unwrap_or(position);
            let physics = item
                .get("physics")
                .and_then(|p| p.get("body"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            summary.objects.push(ObjectSummary {
                name,
                parent: str_field(item, "parent"),
                mesh: str_field(item, "mesh"),
                visible: bool_field(item, "visible").unwrap_or(true),
                position,
                world_position,
                tags: str_list_field(item, "tags"),
                channels: str_list_field(item, "channels"),
                physics,
            });
        }
    }

    if let Some(assets) = raw.get("assets").and_then(Value::as_array) {
        for item in assets {
            let path_text = str_field(item, "path").unwrap_or_default();
            let resolved = scene_dir.join(&path_text);
            let anim = item.get("anim");
            let events = anim
                .and_then(|a| a.get("events"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut asset_event_names = Vec::new();
            for event in &events {
                if let Some(name) = str_field(event, "name") {
                    event_names.insert(name.clone());
                    asset_event_names.push(name);
                }
            }
            let mut notify_count = events.len();
            if resolved.is_file() {
                if let Some((count, names)) = crate::air_model::read_air_notifies(&resolved) {
                    notify_count += count;
                    for name in names {
                        if event_names.insert(name.clone()) {
                            asset_event_names.push(name);
                        }
                    }
                }
            }
            let ik_chains = anim
                .and_then(|a| a.get("ik"))
                .and_then(|ik| ik.get("chains"))
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            summary.assets.push(AssetItem {
                path: path_text,
                exists: resolved.is_file(),
                spawn: bool_field(item, "spawn").unwrap_or(false),
                clip: anim.and_then(|a| str_field(a, "clip")),
                speed: anim.and_then(|a| f32_field(a, "speed")),
                looping: anim.and_then(|a| bool_field(a, "looping")),
                fps: anim.and_then(|a| f32_field(a, "fps")),
                events: notify_count,
                event_names: asset_event_names,
                ik_chains,
            });
        }
    }
    summary.notify_events = event_names.into_iter().collect();
    (Some(summary), diags)
}

fn parse_camera(value: Option<&Value>) -> Option<CameraSummary> {
    let obj = value?;
    Some(CameraSummary {
        position: vec3_field(obj, "position").unwrap_or([0.0; 3]),
        target: vec3_field(obj, "target").unwrap_or([0.0; 3]),
        fov: f32_field(obj, "fov")
            .or_else(|| f32_field(obj, "fov_y_deg"))
            .unwrap_or(60.0),
    })
}

fn parse_light(value: Option<&Value>) -> Option<LightSummary> {
    let obj = value?;
    Some(LightSummary {
        direction: vec3_field(obj, "direction").unwrap_or([-0.3, -1.0, -0.2]),
        color: vec3_field(obj, "color").unwrap_or([1.0; 3]),
        intensity: f32_field(obj, "intensity").unwrap_or(1.0),
    })
}

fn parse_physics(value: Option<&Value>) -> Option<PhysicsSummary> {
    let obj = value?;
    Some(PhysicsSummary {
        enabled: bool_field(obj, "enabled").unwrap_or(false),
        backend: str_field(obj, "backend").unwrap_or_else(|| "rapier".to_owned()),
        gravity: vec3_field(obj, "gravity").unwrap_or([0.0, -9.81, 0.0]),
        ground: f32_field(obj, "ground").unwrap_or(0.0),
    })
}

pub(crate) fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn bool_field(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

pub(crate) fn f32_field(value: &Value, key: &str) -> Option<f32> {
    value.get(key).and_then(Value::as_f64).map(|v| v as f32)
}

fn vec3_field(value: &Value, key: &str) -> Option<[f32; 3]> {
    let arr = value.get(key)?.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([
        arr[0].as_f64()? as f32,
        arr[1].as_f64()? as f32,
        arr[2].as_f64()? as f32,
    ])
}

fn str_list_field(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn array_len(value: &Value, key: &str) -> usize {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

fn present(value: &Value, key: &str) -> bool {
    value.get(key).map(|v| !v.is_null()).unwrap_or(false)
}
