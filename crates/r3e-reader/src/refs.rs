//! 交叉引用与诊断：模板 / 资源存在性、节点引用、notify 事件对照。
//! 只读文件系统，不修改任何输入。

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::model::{AssetRef, Diagnostic, SceneSummary, ScriptSummary, TemplateRef};
use crate::rhai_model::ScriptExtras;
use crate::startup::input_dir;

pub struct RefsInput<'a> {
    pub root: &'a Path,
    pub scene: Option<&'a SceneSummary>,
    pub scene_path: Option<&'a Path>,
    pub script: Option<&'a mut ScriptSummary>,
    pub script_display: &'a str,
    pub extras: &'a ScriptExtras,
    pub no_refs: bool,
}

/// 汇总交叉引用，并把事件匹配结果回写到脚本摘要的 `events_mentioned`。
pub fn analyze_refs(mut input: RefsInput<'_>) -> (crate::model::RefsSummary, Vec<Diagnostic>) {
    let mut summary = crate::model::RefsSummary::default();
    let mut diags = Vec::new();

    // ---- notify 事件对照（内存操作，不受 --no-refs 影响）
    if let (Some(scene), Some(script)) = (input.scene, input.script.as_deref_mut()) {
        let scene_events: BTreeSet<&str> = scene.notify_events.iter().map(String::as_str).collect();
        let script_strings: BTreeSet<&str> = input
            .extras
            .strings
            .iter()
            .map(|(_, _, s)| s.as_str())
            .collect();
        for event in &scene_events {
            if script_strings.contains(event) {
                summary.events_matched.push((*event).to_owned());
            } else {
                summary.events_scene_only.push((*event).to_owned());
            }
        }
        summary.events_matched.sort();
        summary.events_scene_only.sort();
        script.events_mentioned = summary.events_matched.clone();
    }

    if input.no_refs {
        return (summary, diags);
    }

    let scene_dir = input.scene_path.map(input_dir);

    // ---- 场景资产路径存在性
    if let Some(scene) = input.scene {
        for asset in &scene.assets {
            if !asset.exists {
                diags.push(
                    Diagnostic::warn(
                        "asset.missing",
                        "scene",
                        format!("场景资产不存在：{}", asset.path),
                    )
                    .with_hint("路径按场景文件所在目录解析（与引擎一致）"),
                );
            }
            summary.assets.push(AssetRef {
                path: asset.path.clone(),
                exists: asset.exists,
            });
        }
    }

    // ---- 脚本里出现的 assets/... 路径字面量
    if input.script.is_some() {
        let mut seen = BTreeSet::new();
        for (file, line, text) in &input.extras.strings {
            if !text.starts_with("assets/") || !seen.insert(text.clone()) {
                continue;
            }
            let under_root = input.root.join(text).is_file();
            let under_scene = scene_dir
                .as_ref()
                .map(|dir| dir.join(text).is_file())
                .unwrap_or(false);
            let exists = under_root || under_scene;
            summary.assets.push(AssetRef {
                path: text.clone(),
                exists,
            });
            if !exists {
                diags.push(
                    Diagnostic::warn(
                        "asset.missing",
                        file.clone(),
                        format!("脚本引用的资源不存在：{text}"),
                    )
                    .at_line(*line),
                );
            }
        }
    }

    // ---- 战斗 / 运动模板引用
    if let Some(script) = input.script.as_deref() {
        let mut refs: BTreeSet<(String, String)> = BTreeSet::new();
        for name in &script.templates.combat {
            refs.insert(("combat".to_owned(), name.clone()));
        }
        for name in &script.templates.motion {
            refs.insert(("motion".to_owned(), name.clone()));
        }
        for (kind, name) in refs {
            let dir = if kind == "combat" { "combat" } else { "motion" };
            let rel = format!("assets/{dir}/{name}.json");
            let path = input.root.join(&rel);
            let exists = path.is_file();
            let mut item = TemplateRef {
                kind: kind.clone(),
                name: name.clone(),
                path: rel.clone(),
                exists,
                hitboxes: None,
                hurtboxes: None,
                fx_profiles: None,
            };
            if exists {
                match std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                {
                    Some(value) => {
                        if kind == "combat" {
                            item.hitboxes = value
                                .get("hitboxes")
                                .and_then(Value::as_array)
                                .map(Vec::len);
                            item.hurtboxes = value
                                .get("hurtboxes")
                                .and_then(Value::as_array)
                                .map(Vec::len);
                            item.fx_profiles = value
                                .get("fx_profiles")
                                .and_then(Value::as_object)
                                .map(|map| map.len());
                        }
                    }
                    None => {
                        diags.push(Diagnostic::warn(
                            "template.missing",
                            input.script_display,
                            format!("模板 `{}` 存在但 JSON 解析失败：{}", name, rel),
                        ));
                    }
                }
            } else {
                diags.push(
                    Diagnostic::warn(
                        "template.missing",
                        input.script_display,
                        format!("脚本引用的模板不存在：{rel}"),
                    )
                    .with_hint(format!("{kind} 模板在启动时按 assets/{dir}/<名>.json 加载")),
                );
            }
            summary.templates.push(item);
        }
    }

    // ---- 节点引用存在性
    if let (Some(scene), Some(script)) = (input.scene, input.script.as_deref()) {
        let mut known: BTreeSet<String> = BTreeSet::new();
        for obj in &scene.objects {
            known.insert(obj.name.clone());
        }
        for created in &script.nodes.created {
            known.insert(created.clone());
        }
        for asset in &scene.assets {
            if let Some(stem) = asset_prefix(&asset.path) {
                known.insert(stem);
            }
        }
        for node in &script.nodes.referenced {
            let dynamic_created = script
                .nodes
                .created_prefixes
                .iter()
                .any(|prefix| node.starts_with(prefix));
            if !known.contains(node) && !dynamic_created {
                diags.push(
                    Diagnostic::warn(
                        "node.unknown",
                        input.script_display,
                        format!("脚本按字面量引用了节点 `{node}`，但场景、资产与 create_node_json 中都没有它"),
                    )
                    .with_hint("如果节点是运行期动态生成的，可忽略；否则检查拼写或补到场景 objects"),
                );
            }
        }
    }

    (summary, diags)
}

/// `WeaponMaster_GreatSword.air.bin` → `WeaponMaster_GreatSword`（资产 spawn 前缀）。
fn asset_prefix(path: &str) -> Option<String> {
    let file = path.rsplit('/').next()?;
    let stem = file.split('.').next()?;
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_owned())
    }
}
