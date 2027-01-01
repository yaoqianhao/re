//! 场景流程图（Flow）：把「商标视频 / 图片 / 菜单 / 设置 / 引擎场景」当节点，
//! 用出边（`next`、菜单项 `target`、场景 `back`/`next`）串起来。
//!
//! 一份 `*.flow.json` 是唯一真源：GUI（`flow-editor`）与命令行（`r3e-opening`）
//! 都编辑/消费同一份结构；生成的 `scripts/flow_<name>.rhai` 与
//! `assets/flows/<name>.scene.json` 只是它的运行期投影。

use serde::{Deserialize, Serialize};
use std::path::Path;

/// 流程目录（手编 `*.flow.json` 与生成的 `*.scene.json`）。
pub const FLOWS_DIR: &str = "assets/flows";
/// 视频转码产物目录（图集 / 音轨 / 视频清单）。
pub const MEDIA_DIR: &str = "assets/flows/media";
/// 默认流程（开场样例）。
pub const DEFAULT_FLOW_REL: &str = "assets/flows/opening.flow.json";
/// 菜单点击反馈音效。
pub const CLICK_SFX_REL: &str = "assets/audio/blip.wav";

pub fn flow_rel(name: &str) -> String {
    format!("{FLOWS_DIR}/{name}.flow.json")
}

pub fn scene_rel(name: &str) -> String {
    format!("{FLOWS_DIR}/{name}.scene.json")
}

pub fn script_rel(name: &str) -> String {
    format!("scripts/flow_{name}.rhai")
}

/// 生成场景的 `name` 字段：脚本靠它判断「当前这一层是不是流程层」。
pub fn scene_name(name: &str) -> String {
    format!("flow_{name}")
}

/// 视频源 → 媒体文件主名（只留小写字母 / 数字 / `_` / `-`）。
pub fn media_stem(source: &str) -> String {
    let raw = Path::new(source)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "video".to_string()
    } else {
        cleaned
    }
}

pub fn media_manifest_rel(stem: &str) -> String {
    format!("{MEDIA_DIR}/{stem}.video.json")
}

pub fn media_atlas_rel(stem: &str) -> String {
    format!("{MEDIA_DIR}/{stem}_atlas.jpg")
}

pub fn media_audio_rel(stem: &str) -> String {
    format!("{MEDIA_DIR}/{stem}_audio.wav")
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Video,
    Image,
    Menu,
    Scene,
    Settings,
}

impl NodeKind {
    pub const ALL: [NodeKind; 5] = [
        NodeKind::Video,
        NodeKind::Image,
        NodeKind::Menu,
        NodeKind::Scene,
        NodeKind::Settings,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NodeKind::Video => "video",
            NodeKind::Image => "image",
            NodeKind::Menu => "menu",
            NodeKind::Scene => "scene",
            NodeKind::Settings => "settings",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            NodeKind::Video => "视频",
            NodeKind::Image => "图片",
            NodeKind::Menu => "菜单",
            NodeKind::Scene => "场景",
            NodeKind::Settings => "设置",
        }
    }
}

/// 设置页支持的选项键（模板按 key 分派到对应的引擎 API）。
///
/// 顺序即设置页默认排列：显示效果（分辨率 / 后处理）→ 音效（开关 / 音量 / 音效模式）
/// → 控制（手柄布局 / 键盘鼠标动作绑定）。
pub const SETTING_KEYS: [&str; 25] = [
    "resolution",
    "tonemap",
    "bloom",
    "fxaa",
    "ssao",
    "exposure",
    "sound",
    "volume",
    "audio_profile",
    "bgm_volume",
    "sfx_volume",
    "ui_volume",
    "audio_test",
    "spatial",
    "hrtf",
    "reflection",
    "probe",
    "energy_viz",
    "pad_layout",
    "bind.confirm",
    "bind.back",
    "bind.up",
    "bind.down",
    "bind.left",
    "bind.right",
];

/// 分辨率候选（模板内置这几档的像素映射；按 720p 默认窗口排在最前）。
pub const RESOLUTIONS: [&str; 5] = ["1280x720", "1600x900", "1920x1080", "2560x1440", "960x540"];

/// 音效模式候选（与 `r3e-audio` 的 `SoundProfile` 规范名一致）。
pub const AUDIO_PROFILES: [&str; 5] = ["standard", "stereo", "surround", "hifi", "bass"];

/// 总音量候选（百分比字符串，模板换算成 0..1 总音量）。
pub const VOLUMES: [&str; 5] = ["100", "80", "60", "40", "20"];

/// 分路音量候选（多一档 0%，可单独静音音乐 / 音效 / 界面）。
pub const BUS_VOLUMES: [&str; 6] = ["100", "80", "60", "40", "20", "0"];

/// 可自定义绑定的动作名（`bind.<动作>` 选项键与引擎 `action_*` 的动作名一致）。
pub const BIND_ACTIONS: [&str; 6] = ["confirm", "back", "up", "down", "left", "right"];

/// 是否是键位绑定选项键（`bind.<动作>`，候选值由运行时录入，不在 JSON 里枚举）。
pub fn is_binding_key(key: &str) -> bool {
    key.strip_prefix("bind.")
        .map(|action| BIND_ACTIONS.contains(&action))
        .unwrap_or(false)
}

/// 每个选项键允许的取值（校验用；模板对每个键都有对应处理）。
///
/// 绑定键（`bind.*`）没有固定候选值（由 `bind_set` 录入任意键 / 鼠标键），返回空表；
/// 校验时用 [`is_binding_key`] 区分「绑定键」与「不支持的键」。
pub fn option_choices_for(key: &str) -> &'static [&'static str] {
    match key {
        "resolution" => &RESOLUTIONS,
        "tonemap" => &["none", "reinhard", "aces"],
        "bloom" | "fxaa" | "ssao" => &["off", "on"],
        "sound" => &["on", "off"],
        "exposure" => &["0.0", "0.5", "1.0", "1.5"],
        "volume" => &VOLUMES,
        "audio_profile" => &AUDIO_PROFILES,
        "bgm_volume" | "sfx_volume" | "ui_volume" => &BUS_VOLUMES,
        // 试听是动作行：只有一个「播放」值，按 ←→ / 回车都会重播当前模式的测试音。
        "audio_test" => &["play"],
        "spatial" => &["on", "off"],
        "hrtf" => &["builtin", "demo"],
        "reflection" => &BUS_VOLUMES,
        "probe" => &["on", "off"],
        "energy_viz" => &["on", "off"],
        "pad_layout" => &["xbox", "playstation", "nintendo"],
        _ => &[],
    }
}

/// 设置页的一行：`key` 决定改哪项引擎设置，`choices` 是可循环切换的取值。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SettingOption {
    /// 引擎选项键（[`SETTING_KEYS`] 之一）。
    pub key: String,
    /// 设置页行标签。
    pub label: String,
    #[serde(default)]
    pub choices: Vec<String>,
}

/// 设置节点的默认选项：显示效果（分辨率 / 色调映射 / 泛光 / FXAA / SSAO / 曝光）、
/// 音效（开关 / 音量 / 音效模式）与控制（手柄布局 / 键盘鼠标动作绑定）。
pub fn default_settings_options() -> Vec<SettingOption> {
    let opt = |key: &str, label: &str| SettingOption {
        key: key.to_string(),
        label: label.to_string(),
        choices: option_choices_for(key)
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    };
    vec![
        opt("resolution", "分辨率"),
        opt("tonemap", "色调映射"),
        opt("bloom", "泛光"),
        opt("fxaa", "抗锯齿 FXAA"),
        opt("ssao", "环境光遮蔽 SSAO"),
        opt("exposure", "曝光 EV"),
        opt("sound", "音效开关"),
        opt("volume", "主音量"),
        opt("audio_profile", "音效模式"),
        opt("bgm_volume", "音乐音量"),
        opt("sfx_volume", "音效音量"),
        opt("ui_volume", "界面音量"),
        opt("audio_test", "试听音效"),
        opt("spatial", "空间音频"),
        opt("hrtf", "HRTF 数据集"),
        opt("reflection", "反射强度"),
        opt("probe", "声学探针"),
        opt("energy_viz", "能量可视化"),
        opt("pad_layout", "手柄布局"),
        opt("bind.confirm", "确认键"),
        opt("bind.back", "返回键"),
        opt("bind.up", "上移键"),
        opt("bind.down", "下移键"),
        opt("bind.left", "左移键"),
        opt("bind.right", "右移键"),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MenuItem {
    /// 菜单按钮文案（音效开关的「开」态文案）。
    pub label: String,
    /// `goto`（跳到 `target` 节点）或 `toggle_sound`（主音量开关）。
    #[serde(default = "default_action")]
    pub action: String,
    #[serde(default)]
    pub target: String,
    /// 音效开关的「关」态文案。
    #[serde(default)]
    pub alt_label: String,
}

fn default_action() -> String {
    "goto".to_string()
}

fn default_cell_width() -> u32 {
    400
}

fn default_volume() -> f32 {
    0.9
}

/// 流程节点：`kind` 决定用哪些字段，其余字段留默认值（JSON 里是扁平结构，GUI 好编辑）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlowNode {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    /// video / image 播完的去向；scene 节点的「下一场景」去向（可空）。
    #[serde(default)]
    pub next: String,
    // ---- video ----
    #[serde(default)]
    pub source: String,
    #[serde(default = "default_cell_width")]
    pub cell_width: u32,
    #[serde(default)]
    pub fade_in: f32,
    #[serde(default)]
    pub fade_out: f32,
    #[serde(default = "default_volume")]
    pub volume: f32,
    // ---- image ----
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub duration: f32,
    // ---- menu ----
    #[serde(default)]
    pub background: String,
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub items: Vec<MenuItem>,
    // ---- scene ----
    #[serde(default)]
    pub scene: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub back: String,
    #[serde(default)]
    pub back_label: String,
    #[serde(default)]
    pub next_label: String,
    // ---- settings ----
    #[serde(default)]
    pub options: Vec<SettingOption>,
}

impl FlowNode {
    /// 新建一个带可用默认值的节点（GUI「添加节点」用）。
    pub fn new(kind: NodeKind, id: &str, label: &str) -> Self {
        let mut node = Self {
            id: id.to_string(),
            label: label.to_string(),
            kind,
            next: String::new(),
            source: String::new(),
            cell_width: default_cell_width(),
            fade_in: 0.35,
            fade_out: 0.45,
            volume: default_volume(),
            image: String::new(),
            duration: 3.0,
            background: String::new(),
            hint: String::new(),
            items: Vec::new(),
            scene: String::new(),
            title: String::new(),
            back: String::new(),
            back_label: String::new(),
            next_label: String::new(),
            options: Vec::new(),
        };
        node.apply_kind_defaults(kind);
        node
    }

    /// 切换类型：保留 id / label，按新类型填默认素材与参数。
    pub fn set_kind(&mut self, kind: NodeKind) {
        self.kind = kind;
        self.apply_kind_defaults(kind);
    }

    fn apply_kind_defaults(&mut self, kind: NodeKind) {
        match kind {
            NodeKind::Video => {
                self.source = "assets/logo/rustlogovideo.mp4".to_string();
                self.cell_width = default_cell_width();
                self.fade_in = 0.35;
                self.fade_out = 0.45;
                self.volume = default_volume();
            }
            NodeKind::Image => {
                self.image = "assets/logo/warn.png".to_string();
                self.duration = 4.0;
                self.fade_in = 0.35;
                self.fade_out = 0.35;
            }
            NodeKind::Menu => {
                self.background = "assets/logo/rust.webp".to_string();
                self.hint = "点击按钮或按回车开始游戏".to_string();
                self.items = vec![MenuItem {
                    label: "开始游戏".to_string(),
                    action: "goto".to_string(),
                    target: String::new(),
                    alt_label: String::new(),
                }];
            }
            NodeKind::Scene => {
                self.scene = "assets/scene.json".to_string();
                // 场景节点默认不显示任何悬浮 UI；下面这些字段是暂停菜单的配置
                // （Esc / 手柄 Start / 返回键唤出，唤出时场景世界暂停）。
                self.title = "游戏暂停".to_string();
                self.hint = "Esc / Start 继续游戏 · ↑↓ 选择 · 回车确认".to_string();
                self.back_label = "返回主菜单".to_string();
                self.next_label = "下一场景".to_string();
            }
            NodeKind::Settings => {
                self.background = "assets/logo/rust.webp".to_string();
                self.title = "设置".to_string();
                self.hint =
                    "Tab 切换分类 · ↑↓ 选择 · ←→ 调整 · 回车绑定键位 · 退格返回 · 更改即时生效"
                        .to_string();
                self.back_label = "返回主菜单".to_string();
                self.options = default_settings_options();
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Flow {
    pub name: String,
    pub title: String,
    pub subtitle: String,
    /// 入口节点 id。
    pub entry: String,
    pub nodes: Vec<FlowNode>,
}

impl Flow {
    pub fn node(&self, id: &str) -> Option<&FlowNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// 读取并校验一份流程文件。
    pub fn load(path: &Path) -> Result<Flow, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读取流程 {} 失败: {e}", path.display()))?;
        let flow: Flow = serde_json::from_str(&text)
            .map_err(|e| format!("解析流程 {} 失败: {e}", path.display()))?;
        let issues = flow.validate_all();
        if let Some(first) = issues.first() {
            return Err(format!(
                "流程校验未通过（{} 项），首项: {first}",
                issues.len()
            ));
        }
        Ok(flow)
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        let text =
            serde_json::to_string_pretty(self).map_err(|e| format!("序列化流程失败: {e}"))?;
        Ok(format!("{text}\n"))
    }

    /// 从入口沿 `next` 走出的线性前缀（到第一个交互节点 menu / scene 为止）。
    pub fn linear_chain(&self) -> Vec<&FlowNode> {
        let mut chain = Vec::new();
        let mut cursor = self.entry.clone();
        let mut guard = 0usize;
        while guard < self.nodes.len() + 1 {
            guard += 1;
            let Some(node) = self.node(&cursor) else {
                break;
            };
            if chain.iter().any(|n: &&FlowNode| n.id == node.id) {
                break;
            }
            chain.push(node);
            if matches!(
                node.kind,
                NodeKind::Menu | NodeKind::Scene | NodeKind::Settings
            ) {
                break;
            }
            if node.next.is_empty() {
                break;
            }
            cursor = node.next.clone();
        }
        chain
    }

    /// 全部校验问题（空 = 通过）；`check` 与 GUI 校验页都读这里。
    pub fn validate_all(&self) -> Vec<String> {
        let mut issues = Vec::new();
        if self.name.trim().is_empty() {
            issues.push("name 不能为空".to_string());
        } else if !self
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            issues.push(format!("name 只能含字母/数字/_/-（收到 {}）", self.name));
        }
        if self.title.trim().is_empty() {
            issues.push("title 不能为空".to_string());
        }
        if self.nodes.is_empty() {
            issues.push("至少需要一个节点".to_string());
            return issues;
        }
        let mut seen = std::collections::BTreeSet::new();
        for node in &self.nodes {
            if node.id.trim().is_empty() {
                issues.push("存在 id 为空的节点".to_string());
            } else if !node
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                issues.push(format!("节点 id 只能含字母/数字/_/-（收到 {}）", node.id));
            } else if !seen.insert(node.id.clone()) {
                issues.push(format!("节点 id 重复: {}", node.id));
            }
            if node.label.trim().is_empty() {
                issues.push(format!("节点 {} 的 label 不能为空", node.id));
            }
        }
        if self.entry.trim().is_empty() {
            issues.push("entry 不能为空".to_string());
        } else if self.node(&self.entry).is_none() {
            issues.push(format!("entry 指向不存在的节点: {}", self.entry));
        }
        for node in &self.nodes {
            let who = if node.label.trim().is_empty() {
                node.id.as_str()
            } else {
                node.label.as_str()
            };
            let check_target = |field: &str, target: &str, issues: &mut Vec<String>| {
                if target.trim().is_empty() {
                    issues.push(format!("{who}: {field} 为空"));
                } else if self.node(target).is_none() {
                    issues.push(format!("{who}: {field} 指向不存在的节点 {target}"));
                }
            };
            match node.kind {
                NodeKind::Video => {
                    if node.source.trim().is_empty() {
                        issues.push(format!("{who}: source 不能为空"));
                    }
                    if !(64..=1024).contains(&node.cell_width) {
                        issues.push(format!("{who}: cell_width 应在 64..=1024"));
                    }
                    if !(0.0..=1.0).contains(&node.volume) || !node.volume.is_finite() {
                        issues.push(format!("{who}: volume 应在 0..=1"));
                    }
                    if node.fade_in < 0.0 || node.fade_out < 0.0 {
                        issues.push(format!("{who}: 淡入淡出不能为负"));
                    }
                    check_target("next", &node.next, &mut issues);
                }
                NodeKind::Image => {
                    if node.image.trim().is_empty() {
                        issues.push(format!("{who}: image 不能为空"));
                    }
                    if node.duration <= 0.0 {
                        issues.push(format!("{who}: duration 必须大于 0"));
                    }
                    if node.fade_in < 0.0
                        || node.fade_out < 0.0
                        || node.fade_in + node.fade_out > node.duration
                    {
                        issues.push(format!("{who}: 淡入淡出之和不能超过 duration"));
                    }
                    check_target("next", &node.next, &mut issues);
                }
                NodeKind::Menu => {
                    if node.background.trim().is_empty() {
                        issues.push(format!("{who}: background 不能为空"));
                    }
                    if node.hint.trim().is_empty() {
                        issues.push(format!("{who}: hint 不能为空"));
                    }
                    if node.items.is_empty() {
                        issues.push(format!("{who}: 至少需要一个菜单项"));
                    }
                    for (i, item) in node.items.iter().enumerate() {
                        if item.label.trim().is_empty() {
                            issues.push(format!("{who}: 第 {} 个菜单项 label 为空", i + 1));
                        }
                        match item.action.as_str() {
                            "goto" => check_target("菜单项 target", &item.target, &mut issues),
                            "toggle_sound" => {
                                if item.alt_label.trim().is_empty() {
                                    issues.push(format!("{who}: 音效开关菜单项需要 alt_label"));
                                }
                            }
                            other => issues.push(format!(
                                "{who}: 不支持的菜单动作 {other}（可选 goto / toggle_sound）"
                            )),
                        }
                    }
                }
                NodeKind::Scene => {
                    if node.scene.trim().is_empty() {
                        issues.push(format!("{who}: scene 不能为空"));
                    }
                    if node.title.trim().is_empty() {
                        issues.push(format!("{who}: title 不能为空"));
                    }
                    if node.hint.trim().is_empty() {
                        issues.push(format!("{who}: hint 不能为空"));
                    }
                    if node.back_label.trim().is_empty() {
                        issues.push(format!("{who}: back_label 不能为空"));
                    }
                    check_target("back", &node.back, &mut issues);
                    if !node.next.is_empty() {
                        check_target("next", &node.next, &mut issues);
                        if let Some(target) = self.node(&node.next) {
                            if target.kind != NodeKind::Scene {
                                issues.push(format!("{who}: next 只能指向场景节点"));
                            }
                        }
                        if node.next_label.trim().is_empty() {
                            issues.push(format!("{who}: 有下一场景时 next_label 不能为空"));
                        }
                    }
                }
                NodeKind::Settings => {
                    if node.background.trim().is_empty() {
                        issues.push(format!("{who}: background 不能为空"));
                    }
                    if node.title.trim().is_empty() {
                        issues.push(format!("{who}: title 不能为空"));
                    }
                    if node.hint.trim().is_empty() {
                        issues.push(format!("{who}: hint 不能为空"));
                    }
                    if node.back_label.trim().is_empty() {
                        issues.push(format!("{who}: back_label 不能为空"));
                    }
                    check_target("back", &node.back, &mut issues);
                    if node.options.is_empty() {
                        issues.push(format!("{who}: 至少需要一个设置选项"));
                    }
                    let mut keys = std::collections::BTreeSet::new();
                    for (i, opt) in node.options.iter().enumerate() {
                        let label = format!("{who}: 第 {} 个设置项", i + 1);
                        let is_bind = is_binding_key(&opt.key);
                        let allowed = option_choices_for(&opt.key);
                        if !is_bind && allowed.is_empty() {
                            issues.push(format!(
                                "{label} key `{}` 不支持（可选 {}）",
                                opt.key,
                                SETTING_KEYS.join(" / ")
                            ));
                        } else if !keys.insert(opt.key.clone()) {
                            issues.push(format!("{label} key `{}` 重复", opt.key));
                        }
                        if opt.label.trim().is_empty() {
                            issues.push(format!("{label} label 为空"));
                        }
                        // 绑定键的取值由运行时录入（bind_set），不校验候选值。
                        if is_bind {
                            continue;
                        }
                        let min_choices = if opt.key == "audio_test" { 1 } else { 2 };
                        if opt.choices.len() < min_choices {
                            issues.push(format!("{label} 至少需要 {min_choices} 个可选值"));
                        }
                        for c in &opt.choices {
                            if !allowed.is_empty() && !allowed.contains(&c.as_str()) {
                                issues.push(format!(
                                    "{label}（{}）的值 `{c}` 不支持（可选 {}）",
                                    opt.key,
                                    allowed.join(" / ")
                                ));
                            }
                        }
                    }
                }
            }
        }
        issues
    }

    pub fn validate(&self) -> Result<(), String> {
        match self.validate_all().into_iter().next() {
            Some(first) => Err(first),
            None => Ok(()),
        }
    }

    /// 时间线文本：线性链上每个节点的类型 / 时长 / 去向。
    pub fn format_timeline(&self, video_secs: &dyn Fn(&FlowNode) -> Option<f32>) -> String {
        let mut out = String::new();
        out.push_str("节点          类型    时长      去向\n");
        for node in self.linear_chain() {
            let (dur, next) = match node.kind {
                NodeKind::Video => (
                    video_secs(node)
                        .map(|s| format!("{s:.2}s"))
                        .unwrap_or_else(|| "见清单".to_string()),
                    node.next.clone(),
                ),
                NodeKind::Image => (format!("{:.2}s", node.duration), node.next.clone()),
                NodeKind::Menu => (
                    "交互".to_string(),
                    node.items
                        .iter()
                        .filter(|i| i.action == "goto")
                        .map(|i| i.target.clone())
                        .collect::<Vec<_>>()
                        .join(" / "),
                ),
                NodeKind::Scene => ("交互".to_string(), node.back.clone()),
                NodeKind::Settings => ("交互".to_string(), node.back.clone()),
            };
            out.push_str(&format!(
                "{:<12}  {:<6}  {:<8}  {}\n",
                node.id,
                node.kind.as_str(),
                dur,
                if next.is_empty() { "—" } else { &next }
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_stem_sanitizes() {
        assert_eq!(media_stem("assets/logo/rustlogovideo.mp4"), "rustlogovideo");
        assert_eq!(media_stem("a b/My Clip.MP4"), "my_clip");
        assert_eq!(media_stem(""), "video");
    }

    #[test]
    fn generated_paths_follow_name() {
        assert_eq!(flow_rel("opening"), "assets/flows/opening.flow.json");
        assert_eq!(scene_rel("opening"), "assets/flows/opening.scene.json");
        assert_eq!(script_rel("opening"), "scripts/flow_opening.rhai");
        assert_eq!(scene_name("opening"), "flow_opening");
        assert_eq!(
            media_atlas_rel("rustlogovideo"),
            "assets/flows/media/rustlogovideo_atlas.jpg"
        );
    }
}
