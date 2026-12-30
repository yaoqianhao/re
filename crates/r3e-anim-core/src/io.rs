//! 工程文件读写：`<asset>.a3d-anim.json`。

use std::path::Path;

use crate::doc::{AnimDocument, FORMAT, VERSION};

/// 读写错误。
#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("读写工程文件失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("解析工程文件失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("不是 a3d-anim 工程（format = {0}）")]
    NotAnimDocument(String),
    #[error("工程版本 {found} 高于当前支持的 {supported}，请升级编辑器")]
    UnsupportedVersion { found: u32, supported: u32 },
}

/// 读工程并校验格式与版本。
pub fn load(path: impl AsRef<Path>) -> Result<AnimDocument, IoError> {
    let text = std::fs::read_to_string(path)?;
    // 有的编辑器会写 UTF-8 BOM；serde_json 不接受，读的时候去掉。
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let doc: AnimDocument = serde_json::from_str(text)?;
    if doc.format != FORMAT {
        return Err(IoError::NotAnimDocument(doc.format));
    }
    if doc.version > VERSION {
        return Err(IoError::UnsupportedVersion {
            found: doc.version,
            supported: VERSION,
        });
    }
    Ok(doc)
}

/// 写工程：先写临时文件再替换目标，避免半截文件。
pub fn save(path: impl AsRef<Path>, doc: &AnimDocument) -> Result<(), IoError> {
    let path = path.as_ref();
    let mut text = serde_json::to_string_pretty(doc)?;
    text.push('\n');
    let tmp = path.with_extension("a3d-anim.tmp");
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) if path.exists() => {
            // Windows 不允许 rename 覆盖已有文件；退化为删除再改名。
            std::fs::remove_file(path)?;
            std::fs::rename(&tmp, path)?;
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(err.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{load, save, IoError};
    use crate::doc::{AnimDocument, SourceRef};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "anim-editor-test-{}-{name}.a3d-anim.json",
            std::process::id()
        ));
        path
    }

    fn doc() -> AnimDocument {
        AnimDocument::new(SourceRef {
            path: "a.glb".to_string(),
            sha256: "00".to_string(),
            container: "glb".to_string(),
        })
    }

    #[test]
    fn save_then_load_roundtrips() {
        let path = temp_path("roundtrip");
        let original = doc();
        save(&path, &original).expect("save");
        let loaded = load(&path).expect("load");
        assert_eq!(original, loaded);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_foreign_format() {
        let path = temp_path("format");
        let mut value = serde_json::to_value(doc()).expect("to value");
        value["format"] = serde_json::Value::String("something-else".to_string());
        std::fs::write(&path, serde_json::to_string(&value).expect("json")).expect("write");
        assert!(matches!(load(&path), Err(IoError::NotAnimDocument(_))));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn save_load_save_is_byte_stable() {
        let first = temp_path("stable-a");
        let second = temp_path("stable-b");
        let doc = doc();
        save(&first, &doc).expect("save first");
        let loaded = load(&first).expect("load");
        save(&second, &loaded).expect("save second");
        let a = std::fs::read(&first).expect("read first");
        let b = std::fs::read(&second).expect("read second");
        assert_eq!(a, b, "save -> load -> save should be byte identical");
        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    #[test]
    fn accepts_utf8_bom() {
        let path = temp_path("bom");
        let text = serde_json::to_string(&doc()).expect("json");
        std::fs::write(&path, format!("\u{feff}{text}")).expect("write");
        let loaded = load(&path).expect("load with bom");
        assert_eq!(loaded.format, crate::doc::FORMAT);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_newer_version() {
        let path = temp_path("version");
        let mut value = serde_json::to_value(doc()).expect("to value");
        value["version"] = serde_json::Value::from(99);
        std::fs::write(&path, serde_json::to_string(&value).expect("json")).expect("write");
        assert!(matches!(
            load(&path),
            Err(IoError::UnsupportedVersion { found: 99, .. })
        ));
        let _ = std::fs::remove_file(path);
    }
}
