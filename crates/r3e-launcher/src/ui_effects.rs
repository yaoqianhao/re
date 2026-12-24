//! 左栏「特效」页：扫描粒子特效 → 选中 → 内嵌预览。
//!
//! 与「资产」页同构（目录 + 过滤 + 列表），差别在产物：资产页选的是模型 / 场景，
//! 特效页选的是一份 RON 粒子特效（`particle_core::load_effect` 的输入）。
//! 拆成独立文件的原因与 `ui_left.rs` 一致：`ui.rs` 已贴着 800 行门禁。

use std::path::{Path, PathBuf};

use super::*;

/// 左栏顶部的分页。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum LeftTab {
    #[default]
    Assets,
    Effects,
}

/// 特效默认根目录：仓库里现有的 RON 特效夹具都在这儿。
const DEFAULT_EFFECTS_ROOT: &str = "assets/quality/stage3";
/// 递归深度上限（夹具是一层平铺，留一层余量就够）。
const MAX_DEPTH: usize = 2;
/// 列表条数上限：一次列太多会把左栏变成「翻不完」。
const MAX_EFFECTS: usize = 400;

/// 一个可预览的特效。
#[derive(Debug)]
pub(crate) struct EffectEntry {
    /// 相对特效根的路径（去 `.ron`，分隔符统一 `/`），兼作界面显示名。
    pub name: String,
    pub path: PathBuf,
}

/// 特效页的界面状态（挂在 `LauncherApp` 上）。
pub(crate) struct EffectsPanel {
    pub tab: LeftTab,
    pub root: String,
    pub list: Vec<EffectEntry>,
    pub error: Option<String>,
    pub note: Option<String>,
    pub selected: Option<usize>,
    /// 是否已扫过一次：切到特效页时才扫，启动时不白扫目录。
    scanned: bool,
    /// `--live-effect PATH` 挂在这里等第一帧（那会儿才拿得到 wgpu 设备）。
    pending: Option<PathBuf>,
}

impl Default for EffectsPanel {
    fn default() -> Self {
        Self {
            tab: LeftTab::default(),
            root: DEFAULT_EFFECTS_ROOT.to_owned(),
            list: Vec::new(),
            error: None,
            note: None,
            selected: None,
            scanned: false,
            pending: None,
        }
    }
}

/// 扫描目录下的 `.ron` 特效：递归但限深 / 限条数，按名字排序（重扫结果稳定）。
pub(crate) fn scan_effects(root: &Path) -> Result<Vec<EffectEntry>, String> {
    if !root.is_dir() {
        return Err(format!("特效目录不存在：{}", root.display()));
    }
    let mut out = Vec::new();
    collect_effects(root, root, 0, &mut out);
    out.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(out)
}

fn collect_effects(dir: &Path, base: &Path, depth: usize, out: &mut Vec<EffectEntry>) {
    if depth > MAX_DEPTH || out.len() >= MAX_EFFECTS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        // 子目录读不到（权限 / 竞态）就跳过这一枝：不该让整页报错。
        return;
    };
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        } else if crate::filepick::is_effect_file(&path) {
            files.push(path);
        }
    }
    files.sort();
    dirs.sort();
    for path in files {
        if out.len() >= MAX_EFFECTS {
            return;
        }
        // 显示名取相对根的路径：子目录里的特效不会与根目录的重名。
        let name = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .with_extension("")
            .to_string_lossy()
            .replace('\\', "/");
        out.push(EffectEntry { name, path });
    }
    for dir in dirs {
        collect_effects(&dir, base, depth + 1, out);
    }
}

impl LauncherApp {
    /// 让下一帧直接用单个 RON 特效起预览（`--live-effect` 用）。
    pub fn autostart_effect(&mut self, effect: PathBuf) {
        self.effects.pending = Some(effect);
    }

    /// 落地挂起的 `--live-effect`：装配要 wgpu 设备，而 `LauncherApp::new` 那会儿还起不了，
    /// 所以排到第一帧（与 `--live-model` 同一时序）。
    pub(crate) fn apply_pending_effect(&mut self) {
        if let Some(effect) = self.effects.pending.take() {
            self.start_live_effect(&effect);
        }
    }

    /// 重扫特效目录（文本框内容 → 目录 → 列表）。失败只报错，旧列表留着。
    pub(crate) fn rescan_effects(&mut self) {
        let dir = resolve_output_dir(&self.root, &self.effects.root);
        match scan_effects(&dir) {
            Ok(list) => {
                self.effects.selected = list.first().map(|_| 0);
                self.effects.list = list;
                self.effects.error = None;
                self.effects.scanned = true;
            }
            Err(error) => self.effects.error = Some(error),
        }
    }

    /// 左栏「特效」页。
    pub(crate) fn show_effects_tab(&mut self, ui: &mut egui::Ui) {
        if !self.effects.scanned && self.effects.error.is_none() {
            self.rescan_effects();
        }
        ui.label("特效目录")
            .on_hover_text("绝对路径，或相对仓库根；只收 .ron（引擎的粒子特效格式）");
        ui.add(
            egui::TextEdit::singleline(&mut self.effects.root)
                .hint_text(DEFAULT_EFFECTS_ROOT)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("重扫")
                .on_hover_text("按上面的目录重新扫描 .ron 特效")
                .clicked()
            {
                self.rescan_effects();
            }
            if ui.button("浏览目录…").clicked() {
                let dir = resolve_output_dir(&self.root, &self.effects.root);
                let start = if dir.is_dir() { dir } else { self.root.clone() };
                let shortcuts = vec![
                    ("仓库根".to_owned(), self.root.clone()),
                    ("特效夹具".to_owned(), self.root.join(DEFAULT_EFFECTS_ROOT)),
                ];
                self.models_picker
                    .open_kind(&start, shortcuts, PickKind::Directory);
            }
            if ui
                .button("打开单个特效…")
                .on_hover_text("直接选一个 .ron 起内嵌预览，不要求在上面的目录里")
                .clicked()
            {
                self.open_models_picker(PickKind::EffectRon);
            }
        });
        ui.separator();
        if let Some(error) = &self.effects.error {
            ui.colored_label(Color32::LIGHT_RED, error);
        }
        if let Some(note) = &self.effects.note {
            ui.colored_label(Color32::YELLOW, note);
        }
        // 正在跑的特效：名字 / 状态 / 时间轴 / 参数滑杆。
        let mut action_error: Option<String> = None;
        if let Some(particles) = self.live.particles_mut() {
            ui.label(format!("正在预览：{}", particles.name()));
            let paused = particles.paused();
            ui.horizontal_wrapped(|ui| {
                if ui.button(if paused { "继续" } else { "暂停" }).clicked() {
                    particles.set_paused(!paused);
                }
                if ui
                    .button("重播")
                    .on_hover_text("清空已发射粒子并从 0 秒重新开始")
                    .clicked()
                {
                    if let Err(error) = particles.replay() {
                        action_error = Some(error);
                    }
                }
                if ui
                    .add_enabled(paused, egui::Button::new("单步"))
                    .on_hover_text("暂停时前进 1/60 秒（观察单帧形态）")
                    .clicked()
                {
                    particles.step_once();
                }
                ui.label(format!(
                    "{} · {} emitter · {} 存活 · {:.1}s",
                    if paused { "暂停" } else { "播放" },
                    particles.emitters(),
                    particles.alive(),
                    particles.elapsed()
                ));
            });
            // 滑杆值每帧从粒子系统读回：本地副本一旦分叉，面板就会「显示 1.0、实际 0.4」。
            let mut intensity = particles.intensity();
            if ui
                .add(egui::Slider::new(&mut intensity, 0.0..=3.0).text("Intensity"))
                .on_hover_text("user_params.Intensity，与引擎脚本改的是同一份")
                .changed()
            {
                if let Err(error) = particles.set_intensity(intensity) {
                    action_error = Some(error);
                }
            }
            // 溶解只对带 sprite 材质的特效有意义：没有材质就没有阈值可写。
            if let Some(mut amount) = particles.dissolve() {
                if ui
                    .add(egui::Slider::new(&mut amount, 0.0..=1.0).text("溶解"))
                    .on_hover_text("改写 sprite 材质的溶解阈值，dissolve_edge 保留 RON 原值")
                    .changed()
                {
                    if let Err(error) = particles.set_dissolve(amount) {
                        action_error = Some(error);
                    }
                }
            }
        }
        if let Some(error) = action_error {
            self.effects.note = Some(error);
        }
        ui.label(format!("共 {} 个特效", self.effects.list.len()));
        let mut picked: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_salt("effect_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.effects.list.is_empty() {
                    ui.label("没有可预览的 .ron 特效");
                }
                for (index, entry) in self.effects.list.iter().enumerate() {
                    if ui
                        .selectable_label(self.effects.selected == Some(index), &entry.name)
                        .clicked()
                    {
                        picked = Some(index);
                    }
                }
            });
        // 点击（而不是每帧）才换特效：装配 + 起渲染是重活，不能放进列表循环里。
        if let Some(index) = picked {
            self.effects.selected = Some(index);
            let path = self.effects.list[index].path.clone();
            self.start_live_effect(&path);
        }
    }

    /// 单个 RON 特效 → 内嵌预览（特效页的唯一入口）。
    pub(crate) fn start_live_effect(&mut self, effect: &Path) {
        // 从命令行 / 资产页进来时也把左栏切到特效页，否则看着像「点了没反应」。
        self.effects.tab = LeftTab::Effects;
        let size = self.live_target_size();
        match self.live.start_effect(effect, size) {
            Ok(()) => {
                self.notice = None;
                self.effects.note = None;
                self.scene.current = Some(effect.to_path_buf());
            }
            Err(error) => {
                self.live.set_error(error.clone());
                self.effects.note = Some(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 临时目录里造一棵「一层 + 两层」的特效树，验过滤 / 限深 / 排序 / 命名。
    #[test]
    fn scan_effects_filters_sorts_and_limits_depth() {
        let root = std::env::temp_dir().join("r3e_launcher_effects_scan");
        let _ = std::fs::remove_dir_all(&root);
        let nested = root.join("sub").join("deeper").join("too_deep");
        std::fs::create_dir_all(&nested).expect("建临时目录");
        for (dir, name) in [
            (&root, "b_effect.ron"),
            (&root, "a_effect.RON"),
            (&root, "notes.txt"),
            (&root.join("sub"), "c_effect.ron"),
            (&nested, "hidden_by_depth.ron"),
        ] {
            std::fs::write(dir.join(name), "(name: \"probe\")").expect("写临时夹具");
        }

        let list = scan_effects(&root).expect("扫描临时目录");
        let names: Vec<&str> = list.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["a_effect", "b_effect", "sub/c_effect"]);
        assert!(list.iter().all(|entry| entry.path.is_file()));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_effects_reports_missing_directory() {
        let error = scan_effects(Path::new("definitely/not/here")).unwrap_err();
        assert!(error.contains("不存在"), "{error}");
    }
}
