//! 资产动画实例前缀（asset display stem）：与脚本 `anim_clips(prefix)` / `set_anim_clip`
//! 的实例前缀、材质 / 可见性 / 相机动画实例名同口径（方案 §6.2，G2）。
//!
//! `Path::file_stem` 对 `.air.bin` / `.air.json` 返回 `X.air`，会让 AIR 资产的前缀多出
//! `.air` 尾巴；这里统一剥掉，`WeaponMaster_GreatSword.air.bin` → `WeaponMaster_GreatSword`。

/// 由资产路径推导动画 / 实例前缀：`file_stem`，并去掉 AIR 容器残留的 `.air` 尾巴。
pub(crate) fn asset_display_stem(path_str: &str) -> String {
    let raw = std::path::Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset");
    let bytes = raw.as_bytes();
    if bytes.len() > 4 && raw.is_char_boundary(raw.len() - 4) {
        let tail = &raw[raw.len() - 4..];
        if tail.eq_ignore_ascii_case(".air") {
            let trimmed = &raw[..raw.len() - 4];
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::asset_display_stem;

    #[test]
    fn strips_air_suffix_from_file_stem() {
        assert_eq!(
            asset_display_stem("assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin"),
            "WeaponMaster_GreatSword"
        );
        assert_eq!(asset_display_stem("a/b/MODEL.AIR.JSON"), "MODEL");
        // 已经是干净名字 / 其它扩展名不受影响
        assert_eq!(asset_display_stem("assets/MODEL.air"), "MODEL");
        assert_eq!(asset_display_stem("assets/hero.FBX"), "hero");
        assert_eq!(asset_display_stem("assets/anim_keep.bin"), "anim_keep");
        assert_eq!(asset_display_stem(""), "asset");
    }
}
