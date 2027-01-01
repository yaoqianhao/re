//! 生成器：把流程（Flow）+ 视频清单渲染成引擎可直接运行的
//! `scripts/flow_<name>.rhai` 与 `assets/flows/<name>.scene.json`，
//! 并做「生成物是否与流程同频」的漂移检查。

use std::path::Path;

use crate::flow::{self, Flow, FlowNode, NodeKind};
use crate::prepare::VideoManifest;

/// 流程脚本模板：`@@FLOW_DEF@@` 由 `render_flow_def` 注入节点表与视频清单。
pub const TEMPLATE: &str = include_str!("flow_template.rhai");

/// f32 → Rhai 数字字面量：保留小数位，去掉尾零，整数值保留 `.0`（Rhai 里 `4` 是整数）。
pub fn num(v: f32) -> String {
    if !v.is_finite() {
        return "0.0".to_string();
    }
    let mut s = format!("{:.4}", v);
    while s.ends_with('0') && !s.ends_with(".0") {
        s.pop();
    }
    s
}

/// 字符串 → Rhai 双引号字面量的内容（不含外层引号）。
pub fn rhai_str_content(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn q(s: &str) -> String {
    format!("\"{}\"", rhai_str_content(s))
}

/// 场景文件里 `name` 字段（= 运行时 `scene_json()` 里能匹配到的层名）；读不到就退回文件名。
pub fn marker_for_scene(root: &Path, scene_rel: &str) -> String {
    if let Ok(text) = std::fs::read_to_string(root.join(scene_rel)) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(name) = value.get("name").and_then(|n| n.as_str()) {
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
    }
    Path::new(scene_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("scene")
        .to_string()
}

fn node_map(root: &Path, node: &FlowNode) -> String {
    let label = q(&node.label);
    match node.kind {
        NodeKind::Video => format!(
            "#{{ \"kind\": \"video\", \"label\": {label}, \"next\": {}, \"video\": {}, \"fade_in\": {}, \"fade_out\": {}, \"volume\": {} }}",
            q(&node.next),
            q(&flow::media_stem(&node.source)),
            num(node.fade_in),
            num(node.fade_out),
            num(node.volume),
        ),
        NodeKind::Image => format!(
            "#{{ \"kind\": \"image\", \"label\": {label}, \"next\": {}, \"image\": {}, \"duration\": {}, \"fade_in\": {}, \"fade_out\": {} }}",
            q(&node.next),
            q(&node.image),
            num(node.duration),
            num(node.fade_in),
            num(node.fade_out),
        ),
        NodeKind::Menu => {
            let items: Vec<String> = node
                .items
                .iter()
                .map(|it| {
                    format!(
                        "#{{ \"label\": {}, \"action\": {}, \"target\": {}, \"alt_label\": {} }}",
                        q(&it.label),
                        q(&it.action),
                        q(&it.target),
                        q(&it.alt_label),
                    )
                })
                .collect();
            format!(
                "#{{ \"kind\": \"menu\", \"label\": {label}, \"background\": {}, \"hint\": {}, \"items\": [{}] }}",
                q(&node.background),
                q(&node.hint),
                items.join(", "),
            )
        }
        NodeKind::Scene => format!(
            "#{{ \"kind\": \"scene\", \"label\": {label}, \"scene\": {}, \"marker\": {}, \"title\": {}, \"hint\": {}, \"back\": {}, \"back_label\": {}, \"next\": {}, \"next_label\": {} }}",
            q(&node.scene),
            q(&marker_for_scene(root, &node.scene)),
            q(&node.title),
            q(&node.hint),
            q(&node.back),
            q(&node.back_label),
            q(&node.next),
            q(&node.next_label),
        ),
        NodeKind::Settings => {
            let options: Vec<String> = node
                .options
                .iter()
                .map(|o| {
                    let choices: Vec<String> = o.choices.iter().map(|c| q(c)).collect();
                    format!(
                        "#{{ \"key\": {}, \"label\": {}, \"choices\": [{}] }}",
                        q(&o.key),
                        q(&o.label),
                        choices.join(", "),
                    )
                })
                .collect();
            format!(
                "#{{ \"kind\": \"settings\", \"label\": {label}, \"background\": {}, \"title\": {}, \"hint\": {}, \"back\": {}, \"back_label\": {}, \"options\": [{}] }}",
                q(&node.background),
                q(&node.title),
                q(&node.hint),
                q(&node.back),
                q(&node.back_label),
                options.join(", "),
            )
        }
    }
}

/// 渲染注入模板的 `const FLOW_SCENE` + `fn flow_def()`（纯数据，Rhai map 字面量）。
pub fn render_flow_def(
    root: &Path,
    flow: &Flow,
    manifests: &[VideoManifest],
) -> Result<String, String> {
    for node in &flow.nodes {
        if node.kind == NodeKind::Video {
            let stem = flow::media_stem(&node.source);
            if !manifests.iter().any(|m| m.stem == stem) {
                return Err(format!(
                    "视频节点 {} 缺少清单（{}），请先运行 prepare",
                    node.id,
                    flow::media_manifest_rel(&stem)
                ));
            }
        }
    }
    // Rhai 对单个表达式的复杂度有上限，所以节点表不用一个大嵌套字面量，
    // 而是逐条赋值搭出来（每条都是小表达式）。
    let mut out = String::new();
    out.push_str(&format!(
        "const FLOW_SCENE = {};\nconst FLOW_SCENE_PATH = {};\n\nfn flow_def() {{\n",
        q(&flow::scene_name(&flow.name)),
        q(&flow::scene_rel(&flow.name))
    ));
    out.push_str("    let order = [];\n");
    for node in &flow.nodes {
        out.push_str(&format!("    order.push({});\n", q(&node.id)));
    }
    out.push_str("    let nodes = #{};\n");
    for node in &flow.nodes {
        out.push_str(&format!(
            "    nodes[{}] = {};\n",
            q(&node.id),
            node_map(root, node)
        ));
    }
    out.push_str("    let videos = #{};\n");
    for m in manifests {
        out.push_str(&format!(
            "    videos[{}] = #{{ \"atlas\": {}, \"audio\": {}, \"fps\": {}, \"frames\": {}, \"cols\": {}, \"rows\": {}, \"duration\": {} }};\n",
            q(&m.stem),
            q(&m.atlas),
            q(&m.audio),
            num(m.fps),
            m.frame_count,
            m.grid_cols,
            m.grid_rows,
            num(m.duration),
        ));
    }
    out.push_str(&format!(
        "    #{{ \"name\": {}, \"title\": {}, \"subtitle\": {}, \"entry\": {}, \"scene\": {}, \"scene_path\": {}, \"order\": order, \"nodes\": nodes, \"videos\": videos }}\n}}\n",
        q(&flow.name),
        q(&flow.title),
        q(&flow.subtitle),
        q(&flow.entry),
        q(&flow::scene_name(&flow.name)),
        q(&flow::scene_rel(&flow.name)),
    ));
    Ok(out)
}

/// 渲染流程脚本；任何未替换的占位符都会报错，避免生成出「看起来能跑」的半成品。
pub fn render_script(
    root: &Path,
    flow: &Flow,
    manifests: &[VideoManifest],
) -> Result<String, String> {
    let def = render_flow_def(root, flow, manifests)?;
    let out = TEMPLATE.replace("@@FLOW_DEF@@", &def);
    if let Some(pos) = out.find("@@") {
        let rest = &out[pos..];
        let end = rest[2..].find("@@").map(|i| i + 4).unwrap_or(rest.len());
        return Err(format!(
            "模板里还有未替换的占位符: {}",
            &rest[..end.min(rest.len())]
        ));
    }
    Ok(out)
}

/// 渲染流程层场景：纯黑背景 + 空物件表（流程画面全部走 2D UI / 文本通道）。
pub fn render_scene(flow: &Flow) -> Result<String, String> {
    let scene = serde_json::json!({
        "name": flow::scene_name(&flow.name),
        "background": [0.0, 0.0, 0.0, 1.0],
        "camera": { "position": [0.0, 1.0, 6.0], "target": [0.0, 1.0, 0.0], "fov": 55.0 },
        "objects": []
    });
    let text =
        serde_json::to_string_pretty(&scene).map_err(|e| format!("序列化流程场景失败: {e}"))?;
    Ok(format!("{text}\n"))
}

/// `build` 的结果：生成物路径、字节数与「本次是否真的改了内容」。
#[derive(Debug, Clone, PartialEq)]
pub struct BuildReport {
    pub script_path: String,
    pub scene_path: String,
    pub script_bytes: usize,
    pub scene_bytes: usize,
    pub script_changed: bool,
    pub scene_changed: bool,
}

fn write_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    let old = std::fs::read_to_string(path).ok();
    if old.as_deref() == Some(content) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("创建目录 {} 失败: {e}", dir.display()))?;
    }
    std::fs::write(path, content).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    Ok(true)
}

/// 生成脚本与场景（幂等：内容没变就不碰磁盘，mtime 不变也不会触发引擎热重载）。
pub fn build(root: &Path, flow: &Flow, manifests: &[VideoManifest]) -> Result<BuildReport, String> {
    let script = render_script(root, flow, manifests)?;
    let scene = render_scene(flow)?;
    let script_rel = flow::script_rel(&flow.name);
    let scene_rel = flow::scene_rel(&flow.name);
    let script_path = root.join(&script_rel);
    let scene_path = root.join(&scene_rel);
    let script_changed = write_if_changed(&script_path, &script)?;
    let scene_changed = write_if_changed(&scene_path, &scene)?;
    Ok(BuildReport {
        script_path: script_rel,
        scene_path: scene_rel,
        script_bytes: script.len(),
        scene_bytes: scene.len(),
        script_changed,
        scene_changed,
    })
}

/// 生成物漂移检查：流程改了却忘了 `build` 时给出可读的问题列表。
pub fn stale_issues(root: &Path, flow: &Flow, manifests: &[VideoManifest]) -> Vec<String> {
    let mut issues = Vec::new();
    let expect_script = match render_script(root, flow, manifests) {
        Ok(s) => s,
        Err(e) => {
            issues.push(e);
            return issues;
        }
    };
    let expect_scene = match render_scene(flow) {
        Ok(s) => s,
        Err(e) => {
            issues.push(e);
            return issues;
        }
    };
    let script_rel = flow::script_rel(&flow.name);
    let script_path = root.join(&script_rel);
    match std::fs::read_to_string(&script_path) {
        Ok(old) if old == expect_script => {}
        Ok(_) => issues.push(format!(
            "{script_rel} 与当前流程不同步（请重新运行 `r3e-opening build` 或 GUI 的「生成并校验」）"
        )),
        Err(_) => issues.push(format!("缺少生成脚本 {script_rel}")),
    }
    let scene_rel = flow::scene_rel(&flow.name);
    let scene_path = root.join(&scene_rel);
    match std::fs::read_to_string(&scene_path) {
        Ok(old) if old == expect_scene => {}
        Ok(_) => issues.push(format!(
            "{scene_rel} 与当前流程不同步（请重新运行 `r3e-opening build` 或 GUI 的「生成并校验」）"
        )),
        Err(_) => issues.push(format!("缺少生成场景 {scene_rel}")),
    }
    issues
}
