//! 项目根 / 默认目录探测：所有工具共用同一口径，不各写一套。

use std::path::{Path, PathBuf};

/// 找含 `assets/` 的项目根：优先复用引擎运行时的 `find_project_root`（cwd → exe → 编译期路径），
/// 它未命中时再按当前目录逐级向上兜底（例如从子目录启动且 exe 不在仓库内）。
pub fn discover_repo_root() -> Option<PathBuf> {
    let root = r3e_runtime::find_project_root();
    if root.join("assets").is_dir() {
        return Some(root);
    }
    std::env::current_dir()
        .ok()
        .and_then(|current| detect_project_root(&current))
}

/// 从给定文件或目录向上最多 6 层找含 `assets/` 的目录。
pub fn detect_project_root(path: &Path) -> Option<PathBuf> {
    let start = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    let mut current = Some(start);
    for _ in 0..6 {
        let dir = current?;
        if dir.join("assets").is_dir() {
            return Some(dir);
        }
        current = dir.parent().map(Path::to_path_buf);
    }
    None
}

/// 文件选择器的默认起始目录：优先项目 `assets/`，否则当前目录。
pub fn default_start_dir() -> PathBuf {
    discover_repo_root()
        .map(|root| root.join("assets"))
        .filter(|dir| dir.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_root_by_assets_marker() {
        let root = std::env::temp_dir().join(format!("r3e-toolkit-root-{}", std::process::id()));
        let nested = root.join("assets").join("models");
        std::fs::create_dir_all(&nested).expect("create temp tree");
        let file = nested.join("a.glb");
        std::fs::write(&file, b"x").expect("write temp file");
        assert_eq!(detect_project_root(&file), Some(root.clone()));
        let _ = std::fs::remove_dir_all(root);
    }
}
