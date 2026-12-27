//! 启动器 → 引擎的动作运动启动参数透传（P2 契约 §8.1）。
//!
//! 默认值不附加参数（`script` / 接触旋转关），非默认才显式传，减少无关命令行噪音；
//! 独立成顶层模块是因为 `profile.rs` / `ui.rs` 都已贴近 800 行门禁。

use crate::profile::{LauncherSettings, MotionWriteback};

/// 把启动器设置翻译成引擎 CLI 参数（供 `jobs::spawn_engine` 追加）。
pub(crate) fn motion_args(settings: &LauncherSettings) -> Vec<String> {
    let mut args = Vec::new();
    if settings.motion_writeback != MotionWriteback::Script {
        args.push("--motion-writeback".to_owned());
        args.push(settings.motion_writeback.as_str().to_owned());
    }
    if settings.motion_contact_rotation {
        args.push("--motion-contact-rotation".to_owned());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{load_settings, save_settings};

    #[test]
    fn motion_settings_defaults_and_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "r3e_launcher_motion_settings_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("建临时仓库根失败");
        let defaults = load_settings(&root);
        assert_eq!(defaults.motion_writeback, MotionWriteback::Script);
        assert!(!defaults.motion_contact_rotation);

        let saved = LauncherSettings {
            models_root: "Models".to_owned(),
            motion_writeback: MotionWriteback::Host,
            motion_contact_rotation: true,
        };
        save_settings(&root, &saved).expect("写设置失败");
        let loaded = load_settings(&root);
        assert_eq!(loaded.motion_writeback, MotionWriteback::Host);
        assert!(loaded.motion_contact_rotation);
        assert_eq!(loaded.models_root, "Models");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn motion_args_only_emit_non_defaults() {
        let script = LauncherSettings::default();
        assert!(motion_args(&script).is_empty());

        let host = LauncherSettings {
            motion_writeback: MotionWriteback::Host,
            ..LauncherSettings::default()
        };
        assert_eq!(
            motion_args(&host),
            vec!["--motion-writeback".to_owned(), "host".to_owned()]
        );

        let both = LauncherSettings {
            motion_writeback: MotionWriteback::Host,
            motion_contact_rotation: true,
            ..LauncherSettings::default()
        };
        assert_eq!(
            motion_args(&both),
            vec![
                "--motion-writeback".to_owned(),
                "host".to_owned(),
                "--motion-contact-rotation".to_owned()
            ]
        );
    }
}
