//! 默认中文可读报告（CLI 与 GUI 的「报告」页签共用）。

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::model::{Analysis, ObjectSummary, SceneSummary, ScriptSummary};

/// 渲染整份中文文本报告。
pub fn render_text(analysis: &Analysis) -> String {
    let mut out = String::new();
    let has_scene_or_script = analysis.scene.is_some() || analysis.script.is_some();
    section_inputs(&mut out, analysis);
    if has_scene_or_script {
        section_overview(&mut out, analysis);
    }
    if let Some(scene) = &analysis.scene {
        section_scene(&mut out, scene);
    }
    if let Some(script) = &analysis.script {
        section_script(&mut out, script);
    }
    if let Some(air) = &analysis.air {
        section_air(&mut out, air);
    }
    if has_scene_or_script {
        section_refs(&mut out, analysis);
    }
    section_diagnostics(&mut out, analysis);
    out
}

fn section_inputs(out: &mut String, analysis: &Analysis) {
    out.push_str("== 启动输入 ==\n");
    let inputs = &analysis.inputs;
    let _ = writeln!(out, "项目根: {}", inputs.root);
    match &inputs.scene {
        Some(scene) => {
            let _ = writeln!(out, "场景:   {scene}");
        }
        None => out.push_str("场景:   （未加载）\n"),
    }
    match &inputs.script {
        Some(script) => {
            let tag = if inputs.companion {
                "（由场景同名推导）"
            } else {
                ""
            };
            let _ = writeln!(out, "脚本:   {script} {tag}");
        }
        None => out.push_str("脚本:   （无配套脚本）\n"),
    }
    if let Some(air) = &inputs.air {
        let _ = writeln!(out, "AIR:    {air}");
    }
    if !inputs.modules.is_empty() {
        let _ = writeln!(out, "模块:   {}", inputs.modules.join(", "));
    }
    out.push('\n');
}

fn section_overview(out: &mut String, analysis: &Analysis) {
    out.push_str("== 场景配置一览 ==\n");
    let ov = &analysis.overview;
    if !ov.headline.is_empty() {
        let _ = writeln!(out, "{}\n", ov.headline);
    }
    let stage = &ov.stage;
    let mut stage_parts = vec![format!(
        "场景: {}",
        if stage.scene_name.is_empty() {
            "-"
        } else {
            &stage.scene_name
        }
    )];
    stage_parts.push(format!(
        "物件 {}（可见 {} / 隐藏 {}）",
        stage.objects_total, stage.objects_visible, stage.objects_hidden
    ));
    if let Some(physics) = &stage.physics {
        stage_parts.push(format!("物理: {physics}"));
    }
    if !stage.channels_declared.is_empty() {
        stage_parts.push(format!("频道声明: {}", stage.channels_declared.join(", ")));
    }
    if let Some(fov) = stage.camera_fov {
        stage_parts.push(format!("相机 FOV {fov:.1}°"));
    }
    let _ = writeln!(out, "{}", stage_parts.join(" ｜ "));

    let _ = writeln!(out, "资产（{}）:", ov.assets.len());
    for asset in &ov.assets {
        let status = if asset.exists { "存在" } else { "缺失" };
        let mut line = format!("  - {} [{}] {}", asset.path, status, asset.role);
        if let Some(root) = &asset.actor_root {
            line.push_str(&format!("；视觉根 {root}"));
        }
        if let Some(clip) = &asset.clip {
            line.push_str(&format!("；初始片段 {clip}"));
        }
        if asset.notify_events > 0 {
            line.push_str(&format!("；notify {}", asset.notify_events));
        }
        if asset.ik_chains > 0 {
            line.push_str(&format!("；IK 链 {}", asset.ik_chains));
        }
        let _ = writeln!(out, "{line}");
    }

    if let Some(script) = &ov.script {
        let domains = domain_text_map(&script.by_domain);
        let _ = writeln!(
            out,
            "脚本: {} ｜ 入口 {} ｜ 函数 {} ｜ 模块 {} ｜ 引擎调用 {} 次 {domains}",
            if script.main.is_empty() {
                "-"
            } else {
                &script.main
            },
            if script.entrypoints.is_empty() {
                "无".to_owned()
            } else {
                script.entrypoints.join(", ")
            },
            script.functions,
            if script.modules.is_empty() {
                "无".to_owned()
            } else {
                script.modules.join(", ")
            },
            script.engine_calls
        );
        let _ = writeln!(
            out,
            "脚本资产: 创建节点 {}（动态前缀 {}）｜ 引用节点 {} ｜ 输入键 {}",
            script.created_nodes,
            script.created_prefixes,
            script.referenced_nodes,
            if script.keys.is_empty() {
                "无".to_owned()
            } else {
                script.keys.join(", ")
            }
        );
    }

    if !ov.bindings.is_empty() {
        let _ = writeln!(out, "Rhai 绑定（{}）:", ov.bindings.len());
        for binding in &ov.bindings {
            let actor = binding.actor.as_deref().unwrap_or("角色视觉根/脚本控制");
            let template = if binding.dynamic {
                "<运行期动态选择>".to_owned()
            } else {
                binding
                    .template
                    .clone()
                    .unwrap_or_else(|| "<未识别>".to_owned())
            };
            let line = binding.line.map(|l| format!(":{l}")).unwrap_or_default();
            let _ = writeln!(
                out,
                "  - {}: actor {} → 模板 {}（{}{}）",
                binding.call, actor, template, binding.caller, line
            );
        }
    }

    if !ov.templates.is_empty() {
        let _ = writeln!(out, "模板（{}）:", ov.templates.len());
        for item in &ov.templates {
            let status = if item.exists { "存在" } else { "缺失" };
            let _ = writeln!(
                out,
                "  - [{}] {} → {} [{}]",
                item.kind, item.name, item.path, status
            );
            let _ = writeln!(out, "      {}：{}", item.role, item.summary);
        }
    }

    if !ov.notify_events.is_empty()
        || !ov.events_matched.is_empty()
        || !ov.events_scene_only.is_empty()
    {
        let _ = writeln!(
            out,
            "notify 事件: 场景 {} 个（{}）｜ 脚本命中 {} ｜ 仅场景 {}",
            ov.notify_events.len(),
            if ov.notify_events.is_empty() {
                "-".to_owned()
            } else {
                ov.notify_events.join(", ")
            },
            if ov.events_matched.is_empty() {
                "-".to_owned()
            } else {
                ov.events_matched.join(", ")
            },
            if ov.events_scene_only.is_empty() {
                "-".to_owned()
            } else {
                ov.events_scene_only.join(", ")
            }
        );
    }
    let _ = writeln!(
        out,
        "诊断: error={} warn={} info={}\n",
        ov.diagnostics.error, ov.diagnostics.warn, ov.diagnostics.info
    );
}

fn domain_text_map(map: &std::collections::BTreeMap<String, usize>) -> String {
    if map.is_empty() {
        return "（无）".to_owned();
    }
    let parts: Vec<String> = map.iter().map(|(d, c)| format!("{d} {c}")).collect();
    format!("[{}]", parts.join(", "))
}

fn section_scene(out: &mut String, scene: &SceneSummary) {
    out.push_str("== 场景解读 ==\n");
    let _ = writeln!(out, "名称: {}", scene.name);
    if let Some(comment) = &scene.comment {
        let preview: String = comment.chars().take(120).collect();
        let more = if comment.chars().count() > 120 {
            "…"
        } else {
            ""
        };
        let _ = writeln!(out, "说明: {preview}{more}");
    }
    if let Some(cam) = &scene.camera {
        let _ = writeln!(
            out,
            "相机: pos=({:.2}, {:.2}, {:.2}) target=({:.2}, {:.2}, {:.2}) fov={:.1}°",
            cam.position[0],
            cam.position[1],
            cam.position[2],
            cam.target[0],
            cam.target[1],
            cam.target[2],
            cam.fov
        );
    }
    if let Some(light) = &scene.light {
        let _ = writeln!(
            out,
            "灯光: dir=({:.2}, {:.2}, {:.2}) intensity={:.2}",
            light.direction[0], light.direction[1], light.direction[2], light.intensity
        );
    }
    if let Some(phys) = &scene.physics {
        let _ = writeln!(
            out,
            "物理: enabled={} backend={} gravity=({:.2}, {:.2}, {:.2}) ground={:.2}",
            phys.enabled,
            phys.backend,
            phys.gravity[0],
            phys.gravity[1],
            phys.gravity[2],
            phys.ground
        );
    }
    if !scene.input.is_null() {
        let text = serde_json::to_string(&scene.input).unwrap_or_default();
        let _ = writeln!(out, "输入: {text}");
    }

    let visible = scene.objects.iter().filter(|o| o.visible).count();
    let _ = writeln!(
        out,
        "物件树（{} 个，可见 {} / 隐藏 {}）:",
        scene.objects.len(),
        visible,
        scene.objects.len() - visible
    );
    render_object_tree(out, &scene.objects);

    let _ = writeln!(out, "资产（{}）:", scene.assets.len());
    for asset in &scene.assets {
        let status = if asset.exists { "存在" } else { "缺失" };
        let clip = asset.clip.as_deref().unwrap_or("-");
        let _ = writeln!(
            out,
            "  - {} [{}] spawn={} clip={} 事件={} IK链={}",
            asset.path, status, asset.spawn, clip, asset.events, asset.ik_chains
        );
    }
    let sec = &scene.sections;
    let _ = writeln!(
        out,
        "其他段: materials={} texts={} ui={} terrain={} spawns={} instances={} lights={} probes={} fog_volumes={}",
        sec.materials,
        sec.texts,
        sec.ui,
        sec.terrain,
        sec.spawns,
        sec.instances,
        sec.lights,
        sec.probes,
        sec.fog_volumes
    );
    let flags: Vec<&str> = [
        (sec.environment, "environment"),
        (sec.postfx, "postfx"),
        (sec.fog, "fog"),
        (sec.volumetric_fog, "volumetric_fog"),
        (sec.god_rays, "god_rays"),
        (sec.occlusion, "occlusion"),
        (sec.environment_map, "environment_map"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| *name)
    .collect();
    if !flags.is_empty() {
        let _ = writeln!(out, "开关段: {}", flags.join(", "));
    }
    if !scene.notify_events.is_empty() {
        let _ = writeln!(out, "notify 事件: {}", scene.notify_events.join(", "));
    }
    out.push('\n');
}

fn render_object_tree(out: &mut String, objects: &[ObjectSummary]) {
    let mut children: HashMap<Option<&str>, Vec<usize>> = HashMap::new();
    for (i, obj) in objects.iter().enumerate() {
        children.entry(obj.parent.as_deref()).or_default().push(i);
    }
    let mut printed = vec![false; objects.len()];
    let roots = children.get(&None).cloned().unwrap_or_default();
    for idx in roots {
        render_obj(out, objects, &children, &mut printed, idx, 1);
    }
    // 悬空 parent 或环：兜底按原顺序输出，避免漏项。
    for idx in 0..objects.len() {
        if !printed[idx] {
            render_obj(out, objects, &children, &mut printed, idx, 0);
        }
    }
}

fn render_obj(
    out: &mut String,
    objects: &[ObjectSummary],
    children: &HashMap<Option<&str>, Vec<usize>>,
    printed: &mut [bool],
    idx: usize,
    depth: usize,
) {
    if printed[idx] || depth > 64 {
        return;
    }
    printed[idx] = true;
    let obj = &objects[idx];
    let indent = "  ".repeat(depth);
    let mut extras = Vec::new();
    if !obj.visible {
        extras.push("隐藏".to_owned());
    }
    if let Some(mesh) = &obj.mesh {
        extras.push(format!("mesh={mesh}"));
    }
    if let Some(physics) = &obj.physics {
        extras.push(format!("physics={physics}"));
    }
    if !obj.tags.is_empty() {
        extras.push(format!("tags=[{}]", obj.tags.join(",")));
    }
    if !obj.channels.is_empty() {
        extras.push(format!("channels=[{}]", obj.channels.join(",")));
    }
    let tail = if extras.is_empty() {
        String::new()
    } else {
        format!("  ({})", extras.join(" "))
    };
    let _ = writeln!(
        out,
        "{indent}- {} @ ({:.2}, {:.2}, {:.2}){tail}",
        obj.name, obj.world_position[0], obj.world_position[1], obj.world_position[2]
    );
    if let Some(kids) = children.get(&Some(obj.name.as_str())) {
        for &kid in kids {
            render_obj(out, objects, children, printed, kid, depth + 1);
        }
    }
}

fn section_air(out: &mut String, air: &crate::model::AirSummary) {
    out.push_str("== AIR 解读 ==\n");
    let _ = writeln!(
        out,
        "文件: {}（格式 {}，{} 字节）",
        air.path, air.format, air.file_bytes
    );
    let mut head = Vec::new();
    if let Some(version) = air.version {
        head.push(format!("AIRB v{version}"));
    }
    if let Some(version) = air.air_version {
        head.push(format!("AIR v{version}"));
    }
    if let Some(generator) = &air.generator {
        head.push(format!("生成器 {generator}"));
    }
    if let Some(blob) = air.blob_bytes {
        head.push(format!("blob {blob} 字节"));
    }
    if !head.is_empty() {
        let _ = writeln!(out, "{}", head.join(" ｜ "));
    }
    if let Some(source) = &air.source {
        let _ = writeln!(
            out,
            "来源: {}（{}，{} 字节）",
            source.path, source.container, source.bytes
        );
    }
    if let Some(units) = &air.units {
        let _ = writeln!(
            out,
            "单位: 1 单位 = {}m，up={} front={} right={}，uv={}，winding={}",
            units.meters_per_unit,
            units.up_axis,
            units.front_axis,
            units.right_axis,
            units.uv_origin,
            units.winding
        );
    }
    let stats = &air.stats;
    let _ = writeln!(
        out,
        "统计: 节点 {} ｜ 网格 {}（顶点 {} / 三角 {} / 几何 {} 字节）｜ 材质 {} ｜ 贴图 {} ｜ 蒙皮 {}（关节 {}）｜ 动画 {} ｜ 位移曲线 {} ｜ notify {} ｜ morph {} ｜ 软链 {} ｜ 碰撞体 {}",
        stats.nodes,
        stats.meshes,
        stats.vertices,
        stats.triangles,
        stats.geometry_bytes,
        stats.materials,
        stats.textures,
        stats.skins,
        stats.joints,
        stats.animations,
        stats.motions,
        stats.notifies,
        stats.morph_sets,
        stats.soft_chains,
        stats.colliders
    );
    if !air.meshes.is_empty() {
        let _ = writeln!(out, "网格（{}）:", air.meshes.len());
        for mesh in &air.meshes {
            let _ = writeln!(
                out,
                "  - {} @ {}：顶点 {} / 三角 {} / 材质分区 {}，AABB ({:.2},{:.2},{:.2})~({:.2},{:.2},{:.2})",
                mesh.name,
                mesh.node,
                mesh.vertices,
                mesh.triangles,
                mesh.material_parts,
                mesh.aabb_min[0],
                mesh.aabb_min[1],
                mesh.aabb_min[2],
                mesh.aabb_max[0],
                mesh.aabb_max[1],
                mesh.aabb_max[2]
            );
        }
    }
    if !air.materials.is_empty() {
        let _ = writeln!(out, "材质（{}）:", air.materials.len());
        for mat in &air.materials {
            let _ = writeln!(
                out,
                "  - {}：base=({:.2},{:.2},{:.2},{:.2}) metallic={:.2} roughness={:.2} tex={:?} double_sided={}",
                mat.name,
                mat.base_color[0],
                mat.base_color[1],
                mat.base_color[2],
                mat.base_color[3],
                mat.metallic,
                mat.roughness,
                mat.base_color_texture,
                mat.double_sided
            );
        }
    }
    if !air.textures.is_empty() {
        let _ = writeln!(out, "贴图（{}）:", air.textures.len());
        for tex in &air.textures {
            let size = match (tex.width, tex.height) {
                (Some(w), Some(h)) => format!("{w}x{h}"),
                _ => "-".to_owned(),
            };
            let _ = writeln!(
                out,
                "  - {} [{}] {} {} 字节 embedded={}",
                tex.name, tex.slot, tex.mime_type, size, tex.embedded
            );
        }
    }
    if !air.skins.is_empty() {
        let _ = writeln!(out, "蒙皮（{}）:", air.skins.len());
        for skin in &air.skins {
            let _ = writeln!(
                out,
                "  - {}：关节 {}，逆绑定矩阵 {}",
                skin.name, skin.joints, skin.inverse_bind_matrices
            );
        }
    }
    if !air.nodes.is_empty() {
        let _ = writeln!(out, "节点（{}）: 首层/前 12 个", air.nodes.len());
        for node in air.nodes.iter().take(12) {
            let _ = writeln!(
                out,
                "  - #{} {}（path={} parent={:?} mesh={:?} skin={:?}）",
                node.index, node.name, node.path, node.parent, node.mesh, node.skin
            );
        }
    }
    if !air.notify_names.is_empty() {
        let _ = writeln!(
            out,
            "notify 事件（共 {} 条，{} 种）: {}",
            air.notify_total,
            air.notify_names.len(),
            air.notify_names.join(", ")
        );
    }
    if !air.animations.is_empty() {
        let _ = writeln!(out, "动画（{}）:", air.animations.len());
        for anim in &air.animations {
            let mut line = format!(
                "  - {}：{:.4}s，tracks={}",
                anim.name, anim.duration, anim.tracks
            );
            if !anim.notifies.is_empty() {
                let items: Vec<String> = anim
                    .notifies
                    .iter()
                    .map(|n| {
                        let mut s = format!("{}@{:.4}", n.name, n.time);
                        if let Some(end) = n.end_time {
                            s.push_str(&format!("→{end:.4}"));
                        }
                        if n.once_per_loop {
                            s.push('*');
                        }
                        if !n.category.is_empty() {
                            s.push_str(&format!("[{}]", n.category));
                        }
                        if let Some(payload) = &n.payload {
                            let short: String = payload.chars().take(48).collect();
                            s.push_str(&format!(" payload={short}"));
                        }
                        s
                    })
                    .collect();
                line.push_str(&format!("；notify {}", items.join(", ")));
            }
            let _ = writeln!(out, "{line}");
        }
    }
    if !air.motions.is_empty() {
        let _ = writeln!(out, "位移曲线（{}）:", air.motions.len());
        for motion in &air.motions {
            let _ = writeln!(
                out,
                "  - {} [{} {}] {:.3}s samples={} total={:?} max_speed={:?}",
                motion.clip,
                motion.space,
                motion.unit,
                motion.duration,
                motion.samples,
                motion.total,
                motion.max_speed
            );
        }
    }
    if !air.issues.is_empty() {
        let _ = writeln!(out, "资产内 issues（{}）:", air.issues.len());
        for issue in &air.issues {
            let _ = writeln!(out, "  - {issue}");
        }
    }
    out.push('\n');
}

fn section_script(out: &mut String, script: &ScriptSummary) {
    out.push_str("== 脚本解读 ==\n");
    let _ = writeln!(out, "文件（{}）:", script.files.len());
    for file in &script.files {
        let _ = writeln!(
            out,
            "  - {}（{} 字节，{} 函数）",
            file.path, file.bytes, file.functions
        );
    }
    let _ = writeln!(
        out,
        "入口: on_start={} on_update={}",
        mark(script.entrypoints.on_start),
        mark(script.entrypoints.on_update)
    );
    let _ = writeln!(out, "函数（{}）:", script.functions.len());
    for func in &script.functions {
        let line = func.line.map(|l| format!("L{l} ")).unwrap_or_default();
        let vis = if func.public { "" } else { "private " };
        let _ = writeln!(
            out,
            "  - {line}{vis}{}({})",
            func.name,
            func.params.join(", ")
        );
    }
    if !script.imports.is_empty() {
        let _ = writeln!(out, "模块 import（{}）:", script.imports.len());
        for import in &script.imports {
            let status = match &import.resolved {
                Some(path) => format!("→ {path}（{} 函数）", import.functions),
                None => "→ 未解析".to_owned(),
            };
            let _ = writeln!(out, "  - {} as {} {status}", import.module, import.alias);
        }
    }
    let stats = &script.summary;
    let _ = writeln!(
        out,
        "引擎命令调用: {} 次（unknown {}，on_update 可达 {}） 域分布: {}",
        stats.engine_calls,
        stats.unknown_calls,
        stats.on_update_calls,
        domain_text(stats)
    );
    if !stats.non_reversible.is_empty() {
        let _ = writeln!(out, "不可逆命令: {}", stats.non_reversible.join(", "));
    }
    if !stats.on_update_heavy.is_empty() {
        let _ = writeln!(out, "on_update Heavy: {}", stats.on_update_heavy.join(", "));
    }
    if !script.nodes.referenced.is_empty() {
        let _ = writeln!(out, "脚本引用节点: {}", script.nodes.referenced.join(", "));
    }
    if !script.nodes.created.is_empty() {
        let _ = writeln!(out, "脚本创建节点: {}", script.nodes.created.join(", "));
    }
    if !script.keys.is_empty() {
        let _ = writeln!(out, "输入键: {}", script.keys.join(", "));
    }
    if !script.templates.combat.is_empty() {
        let _ = writeln!(out, "战斗模板引用: {}", script.templates.combat.join(", "));
    }
    if !script.templates.motion.is_empty() {
        let _ = writeln!(out, "运动模板引用: {}", script.templates.motion.join(", "));
    }
    if !script.events_mentioned.is_empty() {
        let _ = writeln!(
            out,
            "提及的 notify 事件: {}",
            script.events_mentioned.join(", ")
        );
    }
    if !script.calls.is_empty() {
        let _ = writeln!(out, "调用点（{}）:", script.calls.len());
        for call in &script.calls {
            let ns = call
                .namespace
                .as_ref()
                .map(|n| format!("{n}::"))
                .unwrap_or_default();
            let args = if call.literal_args.is_empty() {
                String::new()
            } else {
                format!(" 字面量=[{}]", call.literal_args.join(", "))
            };
            let _ = writeln!(
                out,
                "  - {}:{} {} -> {}{} [{}]{args}",
                call.file, call.line, call.caller, ns, call.target, call.kind
            );
        }
    }
    out.push('\n');
}

fn mark(flag: bool) -> &'static str {
    if flag {
        "✓"
    } else {
        "✗"
    }
}

fn domain_text(stats: &crate::model::ScriptStats) -> String {
    if stats.by_domain.is_empty() {
        return "（无）".to_owned();
    }
    let parts: Vec<String> = stats
        .by_domain
        .iter()
        .map(|(domain, count)| format!("{domain} {count}"))
        .collect();
    format!("[{}]", parts.join(", "))
}

fn section_refs(out: &mut String, analysis: &Analysis) {
    out.push_str("== 交叉引用 ==\n");
    let refs = &analysis.refs;
    if refs.templates.is_empty() {
        out.push_str("模板引用: （无）\n");
    } else {
        let _ = writeln!(out, "模板引用（{}）:", refs.templates.len());
        for item in &refs.templates {
            let status = if item.exists { "存在" } else { "缺失" };
            let extra = match (item.hitboxes, item.hurtboxes, item.fx_profiles) {
                (Some(h), Some(hr), Some(fx)) => {
                    format!(" hitbox={h} hurtbox={hr} fx_profiles={fx}")
                }
                _ => String::new(),
            };
            let _ = writeln!(
                out,
                "  - [{}] {} → {} [{}]{extra}",
                item.kind, item.name, item.path, status
            );
        }
    }
    let missing_assets: Vec<&str> = refs
        .assets
        .iter()
        .filter(|a| !a.exists)
        .map(|a| a.path.as_str())
        .collect();
    let _ = writeln!(
        out,
        "资源引用: {} 个（缺失 {}）",
        refs.assets.len(),
        missing_assets.len()
    );
    if !missing_assets.is_empty() {
        let _ = writeln!(out, "  缺失: {}", missing_assets.join(", "));
    }
    if !refs.events_matched.is_empty() {
        let _ = writeln!(out, "notify 事件命中: {}", refs.events_matched.join(", "));
    }
    if !refs.events_scene_only.is_empty() {
        let _ = writeln!(
            out,
            "场景定义但脚本未提及: {}",
            refs.events_scene_only.join(", ")
        );
    }
    out.push('\n');
}

fn section_diagnostics(out: &mut String, analysis: &Analysis) {
    let errors = analysis.count_severity("error");
    let warns = analysis.count_severity("warn");
    let infos = analysis.count_severity("info");
    let _ = writeln!(out, "== 诊断 ==\nerror={errors} warn={warns} info={infos}");
    if analysis.diagnostics.is_empty() {
        out.push_str("（无诊断）\n");
        return;
    }
    for diag in &analysis.diagnostics {
        let line = diag.line.map(|l| format!(":{l}")).unwrap_or_default();
        let _ = writeln!(
            out,
            "  [{}] {} {}{} — {}",
            diag.severity, diag.code, diag.path, line, diag.message
        );
        if let Some(hint) = &diag.hint {
            let _ = writeln!(out, "      建议: {hint}");
        }
    }
}
