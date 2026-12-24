//! 可选加载的场景清单：扫盘得到「能直接喂给内嵌预览」的场景 JSON。
//!
//! 启动器原先只能预览「当前选中模型 / 变体」那一条路径（`_scene_*_front.json`），
//! 想看一眼已经生成过的其它场景就得改模型、改变体、甚至重跑抓图。这里把磁盘上
//! 现成的场景收成一份清单，选中即可切换。
//!
//! 扫描范围（互不重叠，因此不需要按路径去重）：
//! 1. `<输出目录>/R1/_frames`：抓图与「生成场景」的产物；
//! 2. `<仓库根>/scenes`：手写场景的固定投放目录（不存在就跳过）。
//!
//! 只收 `.json`。数量上限 [`MAX_SCENES`]：目录里堆了几百个历史产物时，
//! 只保留最近修改的那些 —— 想点的几乎总是最近生成的那个。

use std::fs;
use std::path::{Path, PathBuf};

use crate::profile::resolve_output_dir;

/// 清单上限：按修改时间倒序只留这么多条。
pub const MAX_SCENES: usize = 200;

/// 清单条目的来源，UI 上做区分（同一个文件名两处都可能出现）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneSource {
    /// 输出目录里由抓图管线生成的场景。
    Generated,
    /// `scenes/` 下手写的场景。
    Custom,
}

impl SceneSource {
    /// 列表里的来源缩写。
    pub fn tag(self) -> &'static str {
        match self {
            Self::Generated => "生成",
            Self::Custom => "手写",
        }
    }
}

/// 一条可加载的场景。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneEntry {
    pub path: PathBuf,
    /// 列表里显示的名字：去掉 `_scene_` 前缀（见 [`label_of`]）。
    pub label: String,
    pub source: SceneSource,
    /// 文件修改时间（Unix 秒；取不到按 0），用于「最近的排前面」。
    pub modified: u64,
}

/// 场景清单 + 选择状态（挂一个字段到 `LauncherApp` 上，见 `ui.rs`）。
///
/// 扫盘是 IO，只在启动、点「刷新」、任务结束时发生；`ui()` 每帧只读这份 Vec。
#[derive(Debug, Default)]
pub struct ScenePicker {
    pub entries: Vec<SceneEntry>,
    /// 下拉里选中的路径（可能已被删除，加载时会报错）。
    pub pick: Option<PathBuf>,
    /// 手动路径输入框的内容。
    pub input: String,
    /// 正在预览的场景（由 `start_live_with` 写入，用于顶栏显示）。
    pub current: Option<PathBuf>,
    /// 「浏览…」用的内置文件选择弹窗。
    pub picker: crate::filepick::FilePicker,
}

impl ScenePicker {
    /// 重扫清单；选中项按路径保留，不在了就退回第一条。
    pub fn refresh(&mut self, root: &Path, output_dir: &str) {
        self.entries = scan(root, output_dir);
        self.pick = self
            .pick
            .take()
            .filter(|path| self.entries.iter().any(|entry| &entry.path == path))
            .or_else(|| self.entries.first().map(|entry| entry.path.clone()));
    }

    /// 给某个路径找一条清单条目（找不到返回 `None`）。
    pub fn find(&self, path: &Path) -> Option<&SceneEntry> {
        self.entries.iter().find(|entry| entry.path == path)
    }
}

/// 扫出所有可加载场景，最近的在前。
///
/// 除了本次输出目录，还会扫 `_ref/launcher_runs/*` 下的历史运行目录：
/// `default_output_dir` 每次启动都换一个时间戳目录，只扫本次的话清单在
/// 启动时永远是空的（上一轮生成的场景全在兄弟目录里）。
pub fn scan(root: &Path, output_dir: &str) -> Vec<SceneEntry> {
    let mut entries = Vec::new();
    collect(
        &frames_dir(&resolve_output_dir(root, output_dir)),
        SceneSource::Generated,
        &mut entries,
    );
    if let Ok(read) = fs::read_dir(root.join("_ref").join("launcher_runs")) {
        for run in read.filter_map(Result::ok) {
            collect(
                &frames_dir(&run.path()),
                SceneSource::Generated,
                &mut entries,
            );
        }
    }
    collect(&root.join("scenes"), SceneSource::Custom, &mut entries);
    rank(entries)
}

/// 抓图管线释放场景 JSON 的固定位置。
fn frames_dir(output: &Path) -> PathBuf {
    output.join("R1").join("_frames")
}

fn collect(dir: &Path, source: SceneSource, out: &mut Vec<SceneEntry>) {
    let Ok(read) = fs::read_dir(dir) else {
        // 目录不存在是常态（还没生成过场景 / 没有手写场景），不是错误。
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() || !is_json(&path) {
            continue;
        }
        let modified = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        out.push(SceneEntry {
            label: label_of(&path),
            path,
            source,
            modified,
        });
    }
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

/// `_scene_ABeautifulGame_glTF-Binary_front.json` → `ABeautifulGame_glTF-Binary_front`。
///
/// 只剥 `_scene_` 前缀：模型名、变体名、视图名本身用 `_` 连接，再拆会把
/// `Pawn_Top` 这类名字拆碎。
pub fn label_of(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    stem.strip_prefix("_scene_").unwrap_or(&stem).to_owned()
}

/// 去重 + 排序 + 截断（纯函数，便于测试）。
///
/// 去重按**显示名**（`label`）而不是路径：同一模型 / 变体 / 视图每跑一次抓图
/// 就多一份同名场景，路径不同但内容一样，列成十条重复项没有意义 —— 只留最新的
/// 那份。
fn rank(mut entries: Vec<SceneEntry>) -> Vec<SceneEntry> {
    // 同名的一批里挑最新的：先按 label 分组，组内按修改时间倒序。
    entries.sort_by(|left, right| {
        left.label
            .cmp(&right.label)
            .then_with(|| right.modified.cmp(&left.modified))
    });
    entries.dedup_by(|current, previous| current.label == previous.label);
    entries.sort_by(|left, right| {
        right
            .modified
            .cmp(&left.modified)
            .then_with(|| left.label.cmp(&right.label))
    });
    entries.truncate(MAX_SCENES);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str, modified: u64) -> SceneEntry {
        SceneEntry {
            path: PathBuf::from(format!("/tmp/{label}.json")),
            label: label.to_owned(),
            source: SceneSource::Generated,
            modified,
        }
    }

    #[test]
    fn label_strips_only_the_scene_prefix() {
        assert_eq!(
            label_of(Path::new("_scene_Pawn_Top_glTF-Binary_front.json")),
            "Pawn_Top_glTF-Binary_front"
        );
        // 手写场景没有前缀，原样保留。
        assert_eq!(label_of(Path::new("boardroom.json")), "boardroom");
    }

    #[test]
    fn rank_puts_recent_first_and_caps_length() {
        let ranked = rank(vec![entry("old", 10), entry("new", 30), entry("mid", 20)]);
        assert_eq!(
            ranked.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
            ["new", "mid", "old"]
        );

        let many: Vec<SceneEntry> = (0..MAX_SCENES as u64 + 5)
            .map(|index| entry(&format!("s{index:04}"), index))
            .collect();
        let capped = rank(many);
        assert_eq!(capped.len(), MAX_SCENES);
        // 截断保留的是最新的那批。
        assert_eq!(capped[0].label, format!("s{:04}", MAX_SCENES + 4));
    }

    #[test]
    fn rank_keeps_newest_of_same_label() {
        // 同一个模型跑多次抓图会产生同名但不同路径的场景，只留最新那份。
        let twice = vec![entry("dup", 5), entry("dup", 9), entry("other", 1)];
        let ranked = rank(twice);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].label, "dup");
        assert_eq!(ranked[0].modified, 9, "同名场景必须保留最新的");
    }

    #[test]
    fn json_filter_is_case_insensitive() {
        assert!(is_json(Path::new("a.JSON")));
        assert!(is_json(Path::new("a.json")));
        assert!(!is_json(Path::new("a.png")));
        assert!(!is_json(Path::new("a")));
    }
}
