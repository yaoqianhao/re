//! 右栏「动画（实时）」折叠区：内嵌预览里模型自带动画的播放与切换。
//!
//! 与「光源」面板同构：这里只有绘制，状态全在场景里（播放头 / 片段 / 速度由
//! `Scene` 的动画实例持有），下发走 `liveview.rs` → `PreviewHost::control_animation`。
//! 之所以不在这里另存一份副本：一台机器上同一时刻只有一份场景，两份状态迟早对不上
//! （用户在场景里改、面板还显示旧值）。
//!
//! 单个文件是为了不把 `ui.rs` 顶过 800 行门禁；模型只有一条动画时不显示「列表」，
//! 有多条（复数）时逐条成块，块之间用分隔线隔开。

use super::*;
use r3e_runtime::preview_host::{PreviewAnimCommand, PreviewAnimation};

impl LauncherApp {
    /// 动画面板。**只有内嵌预览开着才有内容**：动画实例是装配产物，没预览就没场景。
    pub(crate) fn show_animation_parameters(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("动画（实时）", |ui| {
            if !self.live.is_active() {
                ui.label(
                    egui::RichText::new("先点「内嵌预览」，模型自带动画会在这里列出")
                        .small()
                        .weak(),
                );
                return;
            }
            ui.checkbox(self.live.anim_enabled_mut(), "播放动画")
                .on_hover_text("取消只冻结时间推进（片段 / 播放头保持不变），便于对像素、看姿势");
            let listed = self.live.animations();
            if listed.is_empty() {
                ui.label(
                    egui::RichText::new("当前模型没有动画片段（静态网格，或资产里没导出动画）")
                        .small()
                        .weak(),
                );
                return;
            }
            // 控件按快照画、命令攒起来最后下发：拖滑块的过程中不该每像素写一次场景。
            let mut commands: Vec<PreviewAnimCommand> = Vec::new();
            for (index, anim) in listed.iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                show_instance(ui, anim, &mut commands);
            }
            for command in commands {
                self.live.control_animation(command);
            }
        });
    }
}

/// 一条动画实例的控件：片段下拉 + 播放/暂停 + 时间 + 速度 + 循环。
fn show_instance(
    ui: &mut egui::Ui,
    anim: &PreviewAnimation,
    commands: &mut Vec<PreviewAnimCommand>,
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&anim.instance).strong());
        let button = if anim.playing { "暂停" } else { "播放" };
        if ui.button(button).clicked() {
            commands.push(PreviewAnimCommand::Play {
                instance: anim.instance.clone(),
                playing: !anim.playing,
            });
        }
        if ui
            .button("从头")
            .on_hover_text("播放头回 0 并继续播放")
            .clicked()
        {
            commands.push(PreviewAnimCommand::Time {
                instance: anim.instance.clone(),
                time: 0.0,
            });
            commands.push(PreviewAnimCommand::Play {
                instance: anim.instance.clone(),
                playing: true,
            });
        }
    });

    // 片段下拉：换了才下发（`ComboBox` 每帧都会重画选中值，不能拿它当「变化」）。
    let mut picked = anim.clip.clone();
    egui::ComboBox::from_id_salt(("anim_clip", &anim.instance))
        .selected_text(&anim.clip)
        .show_ui(ui, |ui| {
            for clip in &anim.clips {
                ui.selectable_value(&mut picked, clip.clone(), clip);
            }
        });
    if !picked.eq_ignore_ascii_case(&anim.clip) {
        commands.push(PreviewAnimCommand::Clip {
            instance: anim.instance.clone(),
            clip: picked,
        });
    }

    let mut time = anim.time;
    ui.add(
        egui::Slider::new(&mut time, 0.0..=anim.duration.max(0.001))
            .text("时间")
            .suffix("s"),
    );
    if (time - anim.time).abs() > 1e-4 {
        commands.push(PreviewAnimCommand::Time {
            instance: anim.instance.clone(),
            time,
        });
    }

    ui.horizontal(|ui| {
        let mut speed = anim.speed;
        ui.label("速度");
        ui.add(
            egui::DragValue::new(&mut speed)
                .speed(0.01)
                .range(-4.0..=4.0),
        );
        if (speed - anim.speed).abs() > 1e-4 {
            commands.push(PreviewAnimCommand::Speed {
                instance: anim.instance.clone(),
                speed,
            });
        }
        let mut looping = anim.looping;
        ui.checkbox(&mut looping, "循环");
        if looping != anim.looping {
            commands.push(PreviewAnimCommand::Looping {
                instance: anim.instance.clone(),
                looping,
            });
        }
        ui.label(
            egui::RichText::new(format!("{:.2}s / {:.2}s", anim.time, anim.duration))
                .small()
                .weak(),
        );
    });
}
