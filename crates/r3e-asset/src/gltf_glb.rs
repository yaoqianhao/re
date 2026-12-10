//! GLB 容器完整性检查（从 gltf_import.rs 拆出，控制文件行数）。

use std::path::Path;

use super::{header_len, load_error};
use crate::AssetError;

pub(super) fn check_integrity(path: &Path) -> Result<(), AssetError> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| load_error(path, format!("打不开文件: {e}")))?;
    let mut header = [0u8; 12];
    if let Err(e) = file.read_exact(&mut header) {
        return Err(load_error(
            path,
            format!(
                "文件不足 12 字节的 GLB 头（实际 {} 字节）: {e}",
                header_len(path)
            ),
        ));
    }
    if &header[0..4] != b"glTF" {
        return Err(load_error(
            path,
            "不是 GLB 容器（文件头缺少 `glTF` magic），若这是文本 glTF 请改用 .gltf 扩展名",
        ));
    }
    let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if version != 2 {
        return Err(load_error(
            path,
            format!("GLB 版本为 {version}，只支持 glTF 2.0"),
        ));
    }
    let declared = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as u64;
    let actual = header_len(path);
    if declared != actual {
        return Err(load_error(
            path,
            if declared > actual {
                format!("GLB 文件被截断：头部声明 {declared} 字节，实际只有 {actual} 字节（下载/复制可能未完成）")
            } else {
                format!("GLB 头部声明 {declared} 字节，文件实际 {actual} 字节（头部损坏或存在多余尾随数据）")
            },
        ));
    }
    Ok(())
}
