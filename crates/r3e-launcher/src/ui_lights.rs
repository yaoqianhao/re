//! 右栏「光源」折叠区：内嵌预览的实时打光旋钮。
//!
//! 单独成文件是为了不把 `ui.rs` 顶过 800 行门禁；这里只有绘制，没有状态机——
//! 值存在 `RenderProfile::lights`（随参数档落盘），下发在 `liveview.rs::sync_lights`。

use super::*;

impl LauncherApp {
    /// 光源面板。**只有内嵌预览开着才有意义**，但控件始终显示：先调好再起预览也成立。
    pub(crate) fn show_light_parameters(&mut self, ui: &mut egui::Ui) {
        let lights = &mut self.profile.lights;
        ui.collapsing("光源（实时）", |ui| {
            if ui
                .button("重置打光")
                .on_hover_text("回到默认的侧上方中性光")
                .clicked()
            {
                *lights = LightSettings::default();
            }
            drag_value(ui, "方位角°", &mut lights.yaw_deg, -180.0..=180.0);
            drag_value(ui, "高度角°", &mut lights.pitch_deg, -10.0..=90.0);
            drag_value(ui, "太阳强度", &mut lights.sun_intensity, 0.0..=8.0);
            drag_value(ui, "色温", &mut lights.warmth, 0.0..=1.0);
            drag_value(ui, "环境强度", &mut lights.env_intensity, 0.0..=4.0);
            drag_value(ui, "环境光", &mut lights.ambient, 0.0..=2.0);
            ui.label(
                egui::RichText::new("勾掉预览条上的「套用面板光源」可回到场景原值")
                    .small()
                    .weak(),
            );
        });
    }
}
