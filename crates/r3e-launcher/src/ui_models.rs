//! 模型库的「配置 / 重扫 / 选择」：从 `ui.rs` 拆出。
//!
//! 拆出的直接原因与 `ui_left.rs` / `ui_live.rs` 一样：模型库根目录改成可配置后，
//! `ui.rs` 顶到了 800 行门禁。这段逻辑只跟「目录 → 模型列表 → 选中」打交道，
//! 与面板绘制无耦合。

use super::*;

impl LauncherApp {
    /// 重扫模型库（文本框内容 → 目录 → 列表）。失败只报错，旧列表留着。
    pub(crate) fn rescan_models(&mut self) {
        let dir = resolve_output_dir(&self.root, &self.models_root);
        match scan_models(&dir) {
            Ok(models) => {
                self.models = models;
                self.scan_error = None;
                self.batch.clear();
                self.selected_model = self.models.first().map(|_| 0);
                self.selected_variant = self
                    .models
                    .first()
                    .map(ModelAsset::default_variant)
                    .unwrap_or(0);
            }
            Err(error) => self.scan_error = Some(error),
        }
    }

    /// 换模型库根目录：落盘（`_ref/launcher_settings.json`）+ 重扫。
    pub(crate) fn set_models_root(&mut self, path: PathBuf) {
        self.models_root = models_root_text(&self.root, &path);
        let settings = LauncherSettings {
            models_root: self.models_root.clone(),
            motion_writeback: self.motion.writeback,
            motion_contact_rotation: self.motion.contact_rotation,
        };
        if let Err(error) = save_settings(&self.root, &settings) {
            self.notice = Some(error);
        }
        self.rescan_models();
    }

    /// 打开「模型库目录 / 单个模型文件」选择器（两者共用同一个弹窗状态）。
    pub(crate) fn open_models_picker(&mut self, kind: PickKind) {
        let dir = resolve_output_dir(&self.root, &self.models_root);
        // 当前目录不存在（刚被删/盘符没了）时从仓库根开始翻，别让弹窗直接空着。
        let start = if dir.is_dir() { dir } else { self.root.clone() };
        let shortcuts = vec![
            ("仓库根".to_owned(), self.root.clone()),
            ("样例资产".to_owned(), default_models_root(&self.root)),
        ];
        self.models_picker.open_kind(&start, shortcuts, kind);
    }

    /// 每帧轮询模型选择器：目录 → 换模型库；模型文件 → 直接预览这一个模型。
    pub(crate) fn poll_models_picker(&mut self, context: &Context) {
        match self.models_picker.show(context) {
            Some(path) if path.is_dir() => {
                self.set_models_root(path);
                let notice = format!("模型库已切换到 {}", self.models_root);
                self.notice = Some(notice);
            }
            Some(path) => {
                // 同一个弹窗也服务「打开单个特效…」：`.ron` 走特效预览，其余按模型。
                if crate::filepick::is_effect_file(&path) {
                    self.start_live_effect(&path);
                } else {
                    self.start_live_model(&path);
                }
            }
            None => {}
        }
    }
}
