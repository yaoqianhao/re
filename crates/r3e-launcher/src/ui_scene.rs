//! 场景选择条（从 `ui.rs` 拆出）：把磁盘上现成的场景一键切进内嵌预览。
//!
//! 放在中栏预览上方 —— 「选中场景 → 加载 → 画面就在下面」，不需要先回左栏
//! 改模型 / 变体，也不需要重跑抓图。清单本身由 [`crate::scenes`] 扫盘得出。

use super::*;

impl LauncherApp {
    /// 重扫场景清单（IO 只在这里发生；`ui()` 每帧只读 Vec）。
    pub(crate) fn refresh_scenes(&mut self) {
        self.scene.refresh(&self.root, &self.output_dir);
    }

    /// 场景条：下拉清单 + 加载 / 刷新 + 任意路径输入。
    pub(crate) fn show_scene_bar(&mut self, ui: &mut egui::Ui) {
        let mut load: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            ui.label("场景");
            // 下拉里点选只改「候选」，真正切换要按「加载」：点错一下不会
            // 把正在调的相机 / 参数连同画面一起丢掉。
            let mut clicked: Option<usize> = None;
            let entries = &self.scene.entries;
            let pick = &self.scene.pick;
            let selected_text = match pick {
                Some(path) => match self.scene.find(path) {
                    Some(entry) => format!("[{}] {}", entry.source.tag(), entry.label),
                    None => format!("{}（已丢失）", path.display()),
                },
                None => "（未发现场景）".to_owned(),
            };
            egui::ComboBox::from_id_salt("scene_pick")
                .selected_text(selected_text)
                .width(260.0)
                .show_ui(ui, |ui| {
                    if entries.is_empty() {
                        ui.label("还没有场景：点上方「生成场景」，或把 JSON 放进 scenes/");
                    }
                    for (index, entry) in entries.iter().enumerate() {
                        let is_selected = pick.as_ref() == Some(&entry.path);
                        let text = format!("[{}] {}", entry.source.tag(), entry.label);
                        if ui.selectable_label(is_selected, text).clicked() {
                            clicked = Some(index);
                        }
                    }
                });
            if let Some(index) = clicked {
                self.scene.pick = entries.get(index).map(|entry| entry.path.clone());
            }
            let picked = self.scene.pick.clone();
            if ui
                .add_enabled(picked.is_some(), egui::Button::new("加载"))
                .clicked()
            {
                load = picked;
            }
            if ui.button("刷新").clicked() {
                self.refresh_scenes();
            }
            if let Some(current) = &self.scene.current {
                let name = current
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| current.display().to_string());
                ui.colored_label(Color32::LIGHT_GREEN, format!("正在预览：{name}"));
            }
        });
        ui.horizontal(|ui| {
            ui.label("路径");
            ui.add(
                egui::TextEdit::singleline(&mut self.scene.input)
                    .hint_text("任意场景 JSON（相对仓库根或绝对路径）")
                    .desired_width(330.0),
            );
            if ui.button("加载路径").clicked() {
                let text = self.scene.input.trim().to_owned();
                if text.is_empty() {
                    self.notice = Some("先填一个场景 JSON 路径".to_owned());
                } else {
                    load = Some(resolve_output_dir(&self.root, &text));
                }
            }
            if ui.button("浏览…").clicked() {
                // 起点：当前选中场景所在目录 → 其次 scenes/。
                let start = self
                    .scene
                    .pick
                    .as_ref()
                    .and_then(|path| path.parent())
                    .map(std::path::Path::to_path_buf)
                    .filter(|dir| dir.is_dir())
                    .unwrap_or_else(|| self.root.join("scenes"));
                let shortcuts = vec![
                    ("仓库 scenes/".to_owned(), self.root.join("scenes")),
                    (
                        "历史场景".to_owned(),
                        self.root.join("_ref").join("launcher_runs"),
                    ),
                    (
                        "本次输出".to_owned(),
                        resolve_output_dir(&self.root, &self.output_dir),
                    ),
                ];
                self.scene.picker.open(&start, shortcuts);
            }
            // 目录用 `open_directory`（explorer 直连、不经 shell）：`cmd /c start`
            // 在部分机器上被策略拦截时只会在弹出的控制台里报错，UI 看不到原因。
            let scenes_dir = self.root.join("scenes");
            let open = ui
                .button("打开 scenes/")
                .on_hover_text(scenes_dir.display().to_string());
            if open.clicked() {
                if let Err(error) = open_directory(&scenes_dir) {
                    self.notice = Some(error);
                }
            }
        });
        // 弹窗每帧都要画（它自己跨帧保留状态）；确认后直接加载。
        if let Some(path) = self.scene.picker.show(ui.ctx()) {
            load = Some(path);
        }
        if let Some(path) = load {
            self.load_scene(&path);
        }
    }

    /// 加载场景进内嵌预览；路径不存在 / 装配失败都落在 `notice` 上。
    fn load_scene(&mut self, path: &std::path::Path) {
        if !path.is_file() {
            self.notice = Some(format!("场景不存在：{}", path.display()));
            return;
        }
        // 手动路径也回填进清单选中项，下次开下拉就能看到它。
        self.scene.pick = Some(path.to_path_buf());
        self.start_live_with(path);
    }
}
