//! 平台 cfg 收口守卫：除 `r3e-platform` 外，生产代码不得再按操作系统分叉。
//!
//! 例外只有 `r3e-app/src/lib.rs` 的 `android_main` —— Android 的 OS 入口符号，
//! 只能由最终产物 crate 导出（见 `r3e-platform` 库文档）。
//! 做法与 `r3e-render/tests/architecture_guard.rs` 相同：直接扫源码文本，最便宜。

use std::path::{Path, PathBuf};

/// `crates/` 目录（本 crate 的上一级）。
fn crates_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates 目录")
        .to_path_buf()
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// 整份都是测试模块的文件（`tests.rs` / `*_tests.rs`）不参与守卫。
fn is_test_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n == "tests.rs" || n.ends_with("_tests.rs"))
        .unwrap_or(false)
}

/// 读生产源码：`#[cfg(test)]` 之后的内容截掉（测试允许按平台构造夹具）。
fn production_source(path: &Path) -> String {
    if is_test_file(path) {
        return String::new();
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    match text.find("#[cfg(test)]") {
        Some(idx) => text[..idx].to_string(),
        None => text,
    }
}

/// 这一行是不是按操作系统分叉的 cfg（`#[cfg(target_os = ...)]` / `cfg!(windows)` 等）。
fn is_os_cfg_line(line: &str) -> bool {
    let code = line.trim_start();
    if code.starts_with("//") {
        return false;
    }
    // `windows_subsystem = "windows"` 是发布入口的链接器元数据（隐藏控制台），不是按 OS 分叉的逻辑。
    if code.contains("windows_subsystem") {
        return false;
    }
    code.contains("cfg")
        && (code.contains("target_os")
            || code.contains("target_family")
            || code.contains("windows")
            || code.contains("unix"))
}

#[test]
fn platform_cfg_lives_only_in_platform_crate_and_entry_symbol() {
    let root = crates_root();
    let entries = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("读不到 crates 目录 {}：{e}", root.display()));
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let crate_dir = entry.path();
        if crate_dir.is_dir() {
            rs_files(&crate_dir.join("src"), &mut files);
        }
    }

    let mut hits: Vec<String> = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(&root)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        // 平台层本体的分叉是合法的；`r3e-app/src/lib.rs` 只保留 `android_main` 入口符号。
        if rel.starts_with("r3e-platform/") || rel == "r3e-app/src/lib.rs" {
            continue;
        }
        for (idx, line) in production_source(file).lines().enumerate() {
            if is_os_cfg_line(line) {
                hits.push(format!("{rel}:{} {}", idx + 1, line.trim()));
            }
        }
    }

    assert!(
        hits.is_empty(),
        "平台 cfg 只允许出现在 r3e-platform（以及 r3e-app 的 android_main 入口符号），\
         请改走 r3e_platform 的 API 或 Platform 身份：\n{}",
        hits.join("\n")
    );
}
