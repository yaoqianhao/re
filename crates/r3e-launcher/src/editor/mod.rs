//! 装配编辑器的纯逻辑层（不依赖 egui）：场景 / 战斗模板 / 控制器脚本的
//! 读取、编辑与回写。所有改动都在 `serde_json::Value` 上就地完成，保留未编辑字段
//! （手写格式中的注释、额外键、动画事件 payload 等不会丢失）。
//! GUI 装配编辑器取消后，这里仅由 `--editor-smoke` 与单测消费，故允许未用项。
#![allow(dead_code)]

pub mod combat;
pub mod controller;
pub mod json_util;
pub mod scene;

use std::path::{Path, PathBuf};

/// 场景同目录下的同名 `.rhai` 伴生脚本（与 `jobs.rs` 的约定一致）。
pub fn companion_script(scene: &Path) -> Option<PathBuf> {
    let name = scene.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".r3e.json")
        .or_else(|| name.strip_suffix(".json"))?;
    let script = scene.with_file_name(format!("{stem}.rhai"));
    script.is_file().then_some(script)
}

/// 从伴生脚本的 `import "xxx" as ...;` 解析控制器模块路径（同目录 `xxx.rhai`）。
pub fn controller_module(companion: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(companion).ok()?;
    let marker = "import \"";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    let mut module = rest[..end].trim().to_owned();
    if module.is_empty() {
        return None;
    }
    if !module.ends_with(".rhai") {
        module.push_str(".rhai");
    }
    let path = companion.with_file_name(module);
    path.is_file().then_some(path)
}

/// 递归扫描子目录下的指定扩展名文件，返回相对仓库根的 `/` 路径清单（已排序）。
pub fn scan_assets(root: &Path, subdir: &str, exts: &[&str]) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, exts: &[&str], out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, exts, out);
            } else {
                let matched = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| exts.iter().any(|want| e.eq_ignore_ascii_case(want)))
                    .unwrap_or(false);
                if matched {
                    if let Ok(rel) = path.strip_prefix(root) {
                        out.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join(subdir), root, exts, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn companion_and_controller_module_resolve() {
        let root = repo_root();
        let scene = root.join("scenes/combat_verify.r3e.json");
        let companion = companion_script(&scene).expect("combat_verify 应有伴生脚本");
        assert!(companion.ends_with("combat_verify.rhai"));
        let module = controller_module(&companion).expect("应解析出控制器模块");
        assert!(module.ends_with("greatsword_controller.rhai"));
    }

    #[test]
    fn scan_assets_lists_fx_and_templates() {
        let root = repo_root();
        let fx = scan_assets(&root, "assets/combat/fx", &["ron"]);
        assert!(fx.iter().any(|p| p == "assets/combat/fx/hit_spark.ron"));
        assert!(fx
            .iter()
            .any(|p| p == "assets/combat/fx/sword_qi_burst.ron"));
        let templates = scan_assets(&root, "assets/combat", &["json"]);
        assert!(templates.iter().any(|p| p == "assets/combat/sword_qi.json"));
    }
}
