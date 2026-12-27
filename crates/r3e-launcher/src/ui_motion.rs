//! 左栏「动作运动模板」配置面板（P2 契约 §8.1）。
//!
//! 独立成文件的原因与 `ui_left.rs` / `ui_models.rs` 一样：`ui.rs` 已贴近 800 行
//! 门禁（793），两个开关的面板、落盘与字段全部收在这里，`ui.rs` 只保一个字段。

use super::*;
use crate::profile::MotionWriteback;

/// 启动器持有的一份动作运动配置（与 `_ref/launcher_settings.json` 同步）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MotionPanel {
    pub(crate) writeback: MotionWriteback,
    pub(crate) contact_rotation: bool,
}

impl MotionPanel {
    /// 从已加载设置取初值。
    pub(crate) fn from_settings(settings: &LauncherSettings) -> Self {
        Self {
            writeback: settings.motion_writeback,
            contact_rotation: settings.motion_contact_rotation,
        }
    }
}

impl LauncherApp {
    /// 左栏「动作运动模板」两个开关；改动即落盘（启动引擎时按设置透传参数）。
    pub(crate) fn show_motion_panel(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading("动作运动模板");
        let mut writeback = self.motion.writeback;
        let mut contact_rotation = self.motion.contact_rotation;
        ui.label("写回模式")
            .on_hover_text("script：脚本写视觉根（默认）；host：运行时每帧写绑定节点 Transform");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut writeback, MotionWriteback::Script, "script");
            ui.selectable_value(&mut writeback, MotionWriteback::Host, "host");
        });
        ui.checkbox(&mut contact_rotation, "开启接触旋转")
            .on_hover_text("默认关（C8）；开启后运行时强制模板 rotation.enabled=true");
        if writeback != self.motion.writeback || contact_rotation != self.motion.contact_rotation {
            self.motion.writeback = writeback;
            self.motion.contact_rotation = contact_rotation;
            let settings = LauncherSettings {
                models_root: self.models_root.clone(),
                motion_writeback: writeback,
                motion_contact_rotation: contact_rotation,
            };
            if let Err(error) = save_settings(&self.root, &settings) {
                self.notice = Some(error);
            }
        }
    }
}
