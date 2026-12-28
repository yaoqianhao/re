//! 「场景配置一览」自动摘要：只读已有摘要与模板 JSON 文件，把舞台/资产/脚本/
//! Rhai 绑定/模板实际角色收敛成一份速查，不执行脚本、不写文件。

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use crate::model::{
    AssetOverview, BindingOverview, Diagnostic, InputsSummary, OverviewSummary, RefsSummary,
    SceneSummary, ScriptOverview, ScriptSummary, SeverityCounts, StageOverview, TemplateOverview,
};

/// 汇总生成场景配置一览。
pub fn build_overview(
    root: &Path,
    inputs: &InputsSummary,
    scene: Option<&SceneSummary>,
    script: Option<&ScriptSummary>,
    refs: &RefsSummary,
    diagnostics: &[Diagnostic],
) -> OverviewSummary {
    let mut out = OverviewSummary {
        headline: String::new(),
        stage: build_stage(scene),
        assets: build_assets(scene),
        script: script.map(build_script),
        bindings: build_bindings(root, script),
        templates: build_templates(root, refs),
        notify_events: scene.map(|s| s.notify_events.clone()).unwrap_or_default(),
        events_matched: refs.events_matched.clone(),
        events_scene_only: refs.events_scene_only.clone(),
        diagnostics: SeverityCounts {
            error: diagnostics.iter().filter(|d| d.severity == "error").count(),
            warn: diagnostics.iter().filter(|d| d.severity == "warn").count(),
            info: diagnostics.iter().filter(|d| d.severity == "info").count(),
        },
    };
    out.headline = headline(inputs, &out);
    out
}

fn headline(inputs: &InputsSummary, ov: &OverviewSummary) -> String {
    let scene = if ov.stage.scene_name.is_empty() {
        inputs.scene.as_deref().unwrap_or("（无场景）")
    } else {
        ov.stage.scene_name.as_str()
    };
    let functions = ov.script.as_ref().map(|s| s.functions).unwrap_or(0);
    format!(
        "场景 {scene} ｜ 物件 {}（可见 {} / 隐藏 {}）｜ 资产 {} ｜ 脚本函数 {} ｜ 绑定 {} ｜ 模板 {} ｜ 诊断 error={} warn={}",
        ov.stage.objects_total,
        ov.stage.objects_visible,
        ov.stage.objects_hidden,
        ov.assets.len(),
        functions,
        ov.bindings.len(),
        ov.templates.len(),
        ov.diagnostics.error,
        ov.diagnostics.warn
    )
}

fn build_stage(scene: Option<&SceneSummary>) -> StageOverview {
    let Some(scene) = scene else {
        return StageOverview::default();
    };
    let visible = scene.objects.iter().filter(|o| o.visible).count();
    let mut channels = BTreeSet::new();
    for obj in &scene.objects {
        for ch in &obj.channels {
            if ch != "*" {
                channels.insert(ch.clone());
            }
        }
    }
    StageOverview {
        scene_name: scene.name.clone(),
        objects_total: scene.objects.len(),
        objects_visible: visible,
        objects_hidden: scene.objects.len() - visible,
        channels_declared: channels.into_iter().collect(),
        physics: scene.physics.as_ref().map(|p| {
            format!(
                "{} {}",
                p.backend,
                if p.enabled { "enabled" } else { "disabled" }
            )
        }),
        camera_fov: scene.camera.as_ref().map(|c| c.fov),
    }
}

fn build_assets(scene: Option<&SceneSummary>) -> Vec<AssetOverview> {
    let Some(scene) = scene else {
        return Vec::new();
    };
    scene
        .assets
        .iter()
        .map(|asset| {
            let role = if asset.path.ends_with(".air.bin") {
                "AIR 角色动画资产（骨骼/片段/动画事件）"
            } else {
                "场景可视/模型资产"
            };
            AssetOverview {
                path: asset.path.clone(),
                exists: asset.exists,
                role: role.to_owned(),
                actor_root: asset_prefix(&asset.path),
                clip: asset.clip.clone(),
                notify_events: asset.events,
                ik_chains: asset.ik_chains,
            }
        })
        .collect()
}

fn build_script(script: &ScriptSummary) -> ScriptOverview {
    let mut entrypoints = Vec::new();
    if script.entrypoints.on_start {
        entrypoints.push("on_start".to_owned());
    }
    if script.entrypoints.on_update {
        entrypoints.push("on_update".to_owned());
    }
    ScriptOverview {
        main: script
            .files
            .first()
            .map(|f| f.path.clone())
            .unwrap_or_default(),
        modules: script
            .files
            .iter()
            .skip(1)
            .map(|f| f.path.clone())
            .collect(),
        entrypoints,
        functions: script.functions.len(),
        engine_calls: script.summary.engine_calls,
        by_domain: script.summary.by_domain.clone(),
        keys: script.keys.clone(),
        created_nodes: script.nodes.created.len(),
        created_prefixes: script.nodes.created_prefixes.len(),
        referenced_nodes: script.nodes.referenced.len(),
    }
}

fn build_bindings(root: &Path, script: Option<&ScriptSummary>) -> Vec<BindingOverview> {
    let Some(script) = script else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for call in &script.calls {
        let kind = match call.target.as_str() {
            "combat_create" => "combat",
            "motion_create" => "motion",
            _ => continue,
        };
        let lits = &call.literal_args;
        let (actor, template, dynamic) = match lits.len() {
            0 => (None, None, true),
            1 => {
                // 单字面量：是已知模板名 → 绑定到角色视觉根；否则是 actor + 动态模板。
                if template_exists(root, kind, &lits[0]) {
                    (None, Some(lits[0].clone()), false)
                } else {
                    (Some(lits[0].clone()), None, true)
                }
            }
            _ => (Some(lits[0].clone()), Some(lits[1].clone()), false),
        };
        out.push(BindingOverview {
            call: call.target.clone(),
            actor,
            template,
            dynamic,
            caller: call.caller.clone(),
            line: Some(call.line),
        });
    }
    out.sort_by(|a, b| {
        (&a.call, a.line, &a.actor, &a.template).cmp(&(&b.call, b.line, &b.actor, &b.template))
    });
    out
}

fn template_exists(root: &Path, kind: &str, name: &str) -> bool {
    root.join("assets")
        .join(kind)
        .join(format!("{name}.json"))
        .is_file()
}

fn build_templates(root: &Path, refs: &RefsSummary) -> Vec<TemplateOverview> {
    refs.templates
        .iter()
        .map(|t| {
            let mut item = TemplateOverview {
                kind: t.kind.clone(),
                name: t.name.clone(),
                path: t.path.clone(),
                exists: t.exists,
                role: "模板缺失".to_owned(),
                summary: String::new(),
                actions: Vec::new(),
                hitboxes: t.hitboxes,
                hurtboxes: t.hurtboxes,
                fx_profiles: t.fx_profiles,
                motion_actions: None,
            };
            if !t.exists {
                item.summary = "模板文件不存在，启动时无法加载".to_owned();
                return item;
            }
            let parsed = std::fs::read_to_string(root.join(&t.path))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok());
            let Some(value) = parsed else {
                item.role = "模板 JSON 解析失败".to_owned();
                item.summary = "文件存在但 JSON 无法解析".to_owned();
                return item;
            };
            if t.kind == "combat" {
                fill_combat(&mut item, &value);
            } else {
                fill_motion(&mut item, &value);
            }
            item
        })
        .collect()
}

fn fill_combat(item: &mut TemplateOverview, v: &Value) {
    let hitboxes = v
        .get("hitboxes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let hurtboxes = v
        .get("hurtboxes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let fx = v
        .get("fx_profiles")
        .and_then(Value::as_object)
        .map(|m| m.len())
        .unwrap_or(0);
    item.hitboxes = Some(hitboxes.len());
    item.hurtboxes = Some(hurtboxes.len());
    item.fx_profiles = Some(fx);

    let mut actions = BTreeSet::new();
    let mut hb_texts = Vec::new();
    for hb in &hitboxes {
        let id = str_of(hb.get("id")).unwrap_or_else(|| "?".to_owned());
        let action = str_of(hb.get("action"));
        if let Some(a) = &action {
            actions.insert(a.clone());
        }
        let mut label = id;
        if let Some(a) = &action {
            label.push('@');
            label.push_str(a);
        }
        if let Some(w) = hb.get("window").and_then(Value::as_array) {
            if w.len() >= 2 {
                if let (Some(lo), Some(hi)) = (w[0].as_f64(), w[1].as_f64()) {
                    label.push_str(&format!("[{lo:.2}-{hi:.2}]s"));
                }
            }
        }
        if let Some(dmg) = hb.get("base_damage").and_then(Value::as_f64) {
            label.push_str(&format!(" dmg={}", trim_float(dmg)));
        }
        hb_texts.push(label);
    }
    let hr_texts: Vec<String> = hurtboxes
        .iter()
        .map(|hr| {
            let id = str_of(hr.get("id")).unwrap_or_else(|| "?".to_owned());
            let shape = hr
                .get("shape")
                .and_then(|s| s.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("?");
            format!("{id}:{shape}")
        })
        .collect();
    item.actions = actions.into_iter().collect();

    let hb_n = hitboxes.len();
    let hr_n = hurtboxes.len();
    item.role = if hb_n > 0 && hr_n > 0 {
        "角色战斗模板（受击体积+攻击判定）".to_owned()
    } else if hb_n > 0 {
        "攻击/投射物战斗模板（仅攻击判定，无受击体积）".to_owned()
    } else if hr_n > 0 {
        "受击目标模板（仅受击体积/耐久，无主动攻击）".to_owned()
    } else {
        "战斗模板（未声明判定体积）".to_owned()
    };
    let mut summary = format!("hitbox {hb_n}");
    if hb_n > 0 {
        summary.push_str(&format!("（{}）", hb_texts.join(", ")));
    }
    summary.push_str(&format!(" / hurtbox {hr_n}"));
    if hr_n > 0 {
        summary.push_str(&format!("（{}）", hr_texts.join(", ")));
    }
    summary.push_str(&format!(" / fx_profiles {fx}"));
    item.summary = summary;
}

fn fill_motion(item: &mut TemplateOverview, v: &Value) {
    let actions = v.get("actions").and_then(Value::as_object);
    let count = actions.map(|m| m.len()).unwrap_or(0);
    let mut names = BTreeSet::new();
    let mut velocity = 0usize;
    let mut lock_facing = 0usize;
    if let Some(map) = actions {
        for (name, cfg) in map {
            names.insert(name.clone());
            if cfg.get("lock_facing").and_then(Value::as_bool) == Some(true) {
                lock_facing += 1;
            }
            if cfg
                .get("drive")
                .and_then(|d| d.get("kind"))
                .and_then(Value::as_str)
                == Some("velocity")
            {
                velocity += 1;
            }
        }
    }
    item.motion_actions = Some(count);
    item.actions = names.into_iter().collect();
    item.role = "角色运动/动作驱动模板（几何/速度档/动作位移与转向）".to_owned();

    let tier_text = match v.get("tiers").and_then(Value::as_object) {
        Some(tiers) => ["walk", "run", "sprint"]
            .iter()
            .filter_map(|k| {
                tiers
                    .get(*k)
                    .and_then(Value::as_f64)
                    .map(|x| format!("{k}={}", trim_float(x)))
            })
            .collect::<Vec<_>>()
            .join("/"),
        None => "-".to_owned(),
    };
    let character = v.get("character");
    let radius = character
        .and_then(|c| c.get("radius"))
        .and_then(Value::as_f64);
    let height = character
        .and_then(|c| c.get("height"))
        .and_then(Value::as_f64);
    let jump = v.get("jump");
    let jump_h = jump.and_then(|j| j.get("height")).and_then(Value::as_f64);
    let jump_g = jump.and_then(|j| j.get("gravity")).and_then(Value::as_f64);

    let mut summary = format!(
        "动作 {count}（velocity 驱动 {velocity}，锁朝向 {lock_facing}）；速度档 {tier_text}"
    );
    if let (Some(r), Some(h)) = (radius, height) {
        summary.push_str(&format!(
            "；角色胶囊 r={} h={}",
            trim_float(r),
            trim_float(h)
        ));
    }
    if let (Some(h), Some(g)) = (jump_h, jump_g) {
        summary.push_str(&format!(
            "；跳跃 height={} gravity={}",
            trim_float(h),
            trim_float(g)
        ));
    }
    item.summary = summary;
}

fn str_of(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn trim_float(v: f64) -> String {
    if v.fract().abs() < 1e-6 {
        format!("{v:.0}")
    } else {
        format!("{v:.2}")
    }
}

fn asset_prefix(path: &str) -> Option<String> {
    let file = path.rsplit('/').next()?;
    let stem = file.split('.').next()?;
    (!stem.is_empty()).then(|| stem.to_owned())
}
