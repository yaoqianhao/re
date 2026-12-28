//! 界面共享的小类型与路径工具（从 app.rs 拆出，守住单文件 800 行门禁）。

use std::path::{Path, PathBuf};

use r3e_reader::Diagnostic;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Report,
    Diagnostics,
    Source,
    Json,
}

impl Tab {
    pub(crate) const ALL: [Tab; 4] = [Tab::Report, Tab::Diagnostics, Tab::Source, Tab::Json];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Report => "报告",
            Self::Diagnostics => "诊断",
            Self::Source => "源码",
            Self::Json => "JSON",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagFilter {
    All,
    Error,
    Warn,
    Info,
}

impl DiagFilter {
    pub(crate) const ALL: [DiagFilter; 4] = [
        DiagFilter::All,
        DiagFilter::Error,
        DiagFilter::Warn,
        DiagFilter::Info,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
        }
    }

    pub(crate) fn accepts(self, diag: &Diagnostic) -> bool {
        match self {
            Self::All => true,
            Self::Error => diag.severity == "error",
            Self::Warn => diag.severity == "warn",
            Self::Info => diag.severity == "info",
        }
    }
}

pub(crate) fn path_text(path: Option<&Path>) -> String {
    path.map(|p| p.display().to_string()).unwrap_or_default()
}

pub(crate) fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// 两个路径是否指向同一文件（存在时按规范化路径比较，规避相对/绝对/分隔符差异）。
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(pa), Ok(pb)) => pa == pb,
        _ => false,
    }
}

/// 从选中的文件向上找含 `assets/` 的目录作为项目根（与 r3e-reader 的目录探测同口径）。
pub(crate) fn detect_project_root(path: &Path) -> Option<PathBuf> {
    let start = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    let mut dir = Some(start);
    for _ in 0..6 {
        let current = dir?;
        if current.join("assets").is_dir() {
            return (!current.as_os_str().is_empty()).then_some(current);
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    None
}

pub(crate) fn read_source_text(path: &Path) -> String {
    std::fs::read_to_string(path)
        .map(|text| {
            text.strip_prefix('\u{feff}')
                .map(str::to_owned)
                .unwrap_or(text)
        })
        .unwrap_or_default()
}
