//! 打开工程：读 `.a3d-anim.json`、定位源资产、校验 hash、重建快照。
//!
//! 源缺失时仍允许打开（只读查看关键帧/曲线），但 `ensure_exportable` 会拒绝导出；
//! 源 hash 不符时保留快照并标记状态，由 UI/CLI 决定「重新导入 / 保留工程」。

use std::path::{Path, PathBuf};

use r3e_anim_core::doc::{AnimDocument, SourceRef};

use crate::snapshot::AssetSnapshot;
use crate::{import_air, AssetError};

/// 源资产的校验状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceStatus {
    /// 存在且 hash 与工程记录一致。
    Ok,
    /// 源文件不存在；工程只能只读查看。
    Missing { path: PathBuf },
    /// 源文件存在但内容变了。
    HashMismatch { expected: String, actual: String },
    /// 工程没记录 hash（手写/旧工程），无法校验。
    Unverified { actual: String },
}

impl SourceStatus {
    /// 给 CLI / UI 展示的一句话。
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Ok => "源资产 hash 一致".to_string(),
            Self::Missing { path } => format!("源资产缺失: {}", path.display()),
            Self::HashMismatch { expected, actual } => {
                format!("源资产已变化（工程 {expected} / 实际 {actual}）")
            }
            Self::Unverified { actual } => {
                format!("工程未记录 sha256（实际 {actual}），无法校验")
            }
        }
    }
}

/// 打开后的工程：文档 + 可选的源资产快照。
#[derive(Debug)]
pub struct OpenedProject {
    pub doc: AnimDocument,
    pub project_path: PathBuf,
    pub source_path: PathBuf,
    pub source_status: SourceStatus,
    /// 源不可读/不可解析时为空。
    pub snapshot: Option<AssetSnapshot>,
}

impl OpenedProject {
    /// 只有源一致且快照可用时才允许导出。
    #[must_use]
    pub fn can_export(&self) -> bool {
        matches!(self.source_status, SourceStatus::Ok) && self.snapshot.is_some()
    }

    /// 取快照，不同步时返回原因。
    pub fn ensure_exportable(&self) -> Result<&AssetSnapshot, AssetError> {
        if let Some(snapshot) = &self.snapshot {
            if matches!(self.source_status, SourceStatus::Ok) {
                return Ok(snapshot);
            }
        }
        Err(AssetError::Project(format!(
            "不能导出：{}",
            self.source_status.describe()
        )))
    }
}

/// 打开一个 `.a3d-anim.json`。
pub fn open_project(path: &Path) -> Result<OpenedProject, AssetError> {
    let doc = r3e_anim_core::io::load(path)
        .map_err(|err| AssetError::Project(format!("读取工程失败: {err}")))?;
    let source_path = resolve_source_path(path, &doc.source);

    if !source_path.exists() {
        return Ok(OpenedProject {
            doc,
            project_path: path.to_path_buf(),
            source_path: source_path.clone(),
            source_status: SourceStatus::Missing { path: source_path },
            snapshot: None,
        });
    }

    let air = import_air(&source_path)?;
    let snapshot = AssetSnapshot::from_air(air);
    let actual = r3e_anim_core::hash::sha256_file(&source_path)
        .map_err(|err| AssetError::Project(format!("读取源资产失败: {err}")))?;
    let source_status = if doc.source.sha256.is_empty() {
        SourceStatus::Unverified { actual }
    } else if doc.source.sha256 != actual {
        SourceStatus::HashMismatch {
            expected: doc.source.sha256.clone(),
            actual,
        }
    } else {
        SourceStatus::Ok
    };

    Ok(OpenedProject {
        doc,
        project_path: path.to_path_buf(),
        source_path,
        source_status,
        snapshot: Some(snapshot),
    })
}

/// 源路径解析：相对路径按工程文件所在目录解析，绝对路径原样返回。
#[must_use]
pub fn resolve_source_path(project_path: &Path, source: &SourceRef) -> PathBuf {
    let path = Path::new(&source.path);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    project_path
        .parent()
        .map(|dir| dir.join(path))
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::{open_project, resolve_source_path, SourceStatus};
    use r3e_anim_core::doc::{AnimDocument, SourceRef};
    use std::path::{Path, PathBuf};

    fn source(path: &str) -> SourceRef {
        SourceRef {
            path: path.to_string(),
            sha256: String::new(),
            container: "glb".to_string(),
        }
    }

    #[test]
    fn relative_source_resolves_next_to_project() {
        let project = Path::new(r"E:\assets\hero.a3d-anim.json");
        let resolved = resolve_source_path(project, &source("hero.glb"));
        assert_eq!(resolved, PathBuf::from(r"E:\assets\hero.glb"));
    }

    #[test]
    fn absolute_source_is_kept() {
        let project = Path::new(r"E:\assets\hero.a3d-anim.json");
        let resolved = resolve_source_path(project, &source(r"D:\models\hero.glb"));
        assert_eq!(resolved, PathBuf::from(r"D:\models\hero.glb"));
    }

    #[test]
    fn missing_source_opens_read_only() {
        let project = std::env::temp_dir().join(format!(
            "anim-editor-open-{}.a3d-anim.json",
            std::process::id()
        ));
        let doc = AnimDocument::new(SourceRef {
            path: "definitely-missing.glb".to_string(),
            sha256: "00".to_string(),
            container: "glb".to_string(),
        });
        r3e_anim_core::io::save(&project, &doc).expect("save");

        let opened = open_project(&project).expect("open");
        assert!(matches!(opened.source_status, SourceStatus::Missing { .. }));
        assert!(opened.snapshot.is_none());
        assert!(!opened.can_export());
        assert!(opened.ensure_exportable().is_err());
        let _ = std::fs::remove_file(project);
    }
}
