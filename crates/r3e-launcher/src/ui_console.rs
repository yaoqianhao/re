//! 引擎控制台：把「命令行」搬进启动器，命令直接打给正在运行的引擎。
//!
//! 链路与「应用后处理」相同：启动器的依赖规则是 `allow: []`，不能链接协议层，
//! 所以每条命令都起一个 `r3e-cli` 子进程，自动补上 `--addr` / `--token`，
//! 再把它的 stdout / stderr 原样回显到控制台。这样控制台支持的语法与
//! `r3e-cli --help` 完全一致（`rpc` / `query` / `tx` 子命令都能用），不会漂移。
//!
//! 本地指令（不发给引擎）：`:help`、`:cmds`（列出 capabilities.json 里的 RPC 方法）、
//! `:clear`。

use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// 控制台一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// 用户输入的回显。
    Echo,
    /// 命令成功。
    Ok,
    /// 命令失败 / 无法启动。
    Err,
    /// 本地提示（帮助、方法表）。
    Note,
}

#[derive(Debug, Clone)]
pub struct ConsoleLine {
    pub kind: LineKind,
    pub text: String,
}

/// 一条命令的运行环境（每次提交时由 `LauncherApp` 现取，避免存两份端口）。
pub struct ConsoleEnv {
    pub root: PathBuf,
    pub cli: PathBuf,
    pub addr: String,
    pub token: String,
    pub ctx: Context,
}

/// 子线程执行完一条命令后的回报。
struct ConsoleReply {
    text: String,
    ok: bool,
}

/// 控制台状态（挂在 `LauncherApp` 上）。
pub struct Console {
    /// false = 底部显示进程日志，true = 显示引擎控制台。
    pub visible: bool,
    pub input: String,
    pub lines: Vec<ConsoleLine>,
    /// 已提交过的命令（↑/↓ 翻）。
    history: Vec<String>,
    history_pos: Option<usize>,
    /// 在途命令数（>0 时显示转圈）。
    pending: u32,
    tx: mpsc::Sender<ConsoleReply>,
    rx: mpsc::Receiver<ConsoleReply>,
    /// `docs/capabilities.json` 里的 RPC 方法名，`None` = 还没加载。
    rpc_methods: Option<Vec<String>>,
    /// 输出区最多留多少行，超出丢最早的。
    max_lines: usize,
}

impl Default for Console {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            visible: false,
            input: String::new(),
            lines: Vec::new(),
            history: Vec::new(),
            history_pos: None,
            pending: 0,
            tx,
            rx,
            rpc_methods: None,
            max_lines: 400,
        }
    }
}

impl Console {
    /// 收子线程的回报；返回是否收到新内容（调用方据此继续请求重绘）。
    pub fn drain(&mut self) -> bool {
        let mut got = false;
        while let Ok(reply) = self.rx.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            let kind = if reply.ok {
                LineKind::Ok
            } else {
                LineKind::Err
            };
            self.push(kind, reply.text);
            got = true;
        }
        got
    }

    /// 在途命令数（UI 显示转圈用）。
    pub fn pending(&self) -> u32 {
        self.pending
    }

    fn push(&mut self, kind: LineKind, text: String) {
        self.lines.push(ConsoleLine { kind, text });
        if self.lines.len() > self.max_lines {
            let drop = self.lines.len() - self.max_lines;
            self.lines.drain(..drop);
        }
    }

    /// 本地指令的回显：命令原文 + 一行结果。
    ///
    /// `:model` 这类指令由 `LauncherApp` 自己执行（要动预览、动左栏选择），
    /// 但「回显 / 进历史 / 清输入框」这三件事仍归控制台管，所以留这个入口。
    pub fn local_note(&mut self, command: &str, text: &str) {
        self.input.clear();
        self.history.push(command.to_owned());
        self.history_pos = None;
        self.push(LineKind::Echo, format!("> {command}"));
        self.push(LineKind::Note, text.to_owned());
    }

    /// 提交当前输入框里的命令。
    pub fn submit(&mut self, env: ConsoleEnv) {
        let command = self.input.trim().to_owned();
        if command.is_empty() {
            return;
        }
        self.input.clear();
        self.history.push(command.clone());
        self.history_pos = None;
        self.push(LineKind::Echo, format!("> {command}"));

        match command.as_str() {
            ":clear" => {
                self.lines.clear();
                return;
            }
            ":help" => {
                for line in HELP_LINES {
                    self.push(LineKind::Note, (*line).to_owned());
                }
                return;
            }
            ":cmds" => {
                match self.rpc_methods(&env.root) {
                    Ok(methods) => {
                        self.push(
                            LineKind::Note,
                            format!("共 {} 个 RPC 方法：", methods.len()),
                        );
                        for name in methods.clone() {
                            self.push(LineKind::Note, format!("  {name}"));
                        }
                    }
                    Err(error) => self.push(LineKind::Err, error),
                }
                return;
            }
            _ => {}
        }

        let args = split_words(&command);
        if args.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let context = env.ctx.clone();
        self.pending += 1;
        // 每条命令一个子进程：`r3e-cli` 自己负责握手、超时与错误文案。
        std::thread::spawn(move || {
            let mut process = std::process::Command::new(&env.cli);
            process
                .current_dir(&env.root)
                .args(&args)
                .arg("--addr")
                .arg(&env.addr);
            if !env.token.trim().is_empty() {
                process.arg("--token").arg(&env.token);
            }
            let reply = match process.output() {
                Ok(output) => {
                    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                    text.push_str(&String::from_utf8_lossy(&output.stderr));
                    let text = text.trim_end().to_owned();
                    ConsoleReply {
                        ok: output.status.success(),
                        text: if text.is_empty() {
                            if output.status.success() {
                                "（无输出，执行成功）".to_owned()
                            } else {
                                format!("命令失败，退出码 {:?}", output.status.code())
                            }
                        } else {
                            text
                        },
                    }
                }
                Err(error) => ConsoleReply {
                    ok: false,
                    text: format!(
                        "无法启动 {}：{error}\n先 `cargo build -p r3e-cli`，并确认「启动引擎（可调参）」已在跑",
                        env.cli.display()
                    ),
                },
            };
            // 发不出去只可能是启动器已经关掉，忽略即可。
            let _ = tx.send(reply);
            context.request_repaint();
        });
        env.ctx.request_repaint_after(Duration::from_millis(120));
    }

    /// 从 `docs/capabilities.json` 取全部 RPC 方法名（懒加载 + 缓存）。
    fn rpc_methods(&mut self, root: &std::path::Path) -> Result<Vec<String>, String> {
        if let Some(cached) = &self.rpc_methods {
            return Ok(cached.clone());
        }
        let path = root.join("docs").join("capabilities.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
        let json: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| format!("解析 {} 失败：{error}", path.display()))?;
        let mut methods = Vec::new();
        if let Some(commands) = json.get("commands").and_then(|value| value.as_array()) {
            for command in commands {
                if let Some(rpc) = command.get("rpc").and_then(|value| value.as_str()) {
                    methods.push(rpc.to_owned());
                }
            }
        }
        methods.sort();
        methods.dedup();
        self.rpc_methods = Some(methods.clone());
        Ok(methods)
    }

    /// ↑/↓ 翻历史命令。
    fn recall(&mut self, delta: i32) {
        if self.history.is_empty() {
            return;
        }
        let last = self.history.len() - 1;
        let next = match self.history_pos {
            None => last as i32 + delta,
            Some(pos) => pos as i32 + delta,
        }
        .clamp(0, last as i32) as usize;
        self.history_pos = Some(next);
        self.input = self.history[next].clone();
    }
}

const HELP_LINES: &[&str] = &[
    "命令直接交给 r3e-cli，语法与 `r3e-cli --help` 一致（--addr/--token 自动补）：",
    "  rpc <method> [--args '<json>']     直调 RPC 方法（只读或引擎侧无撤销的）",
    "  query find --args '<json>'         查询节点",
    "  query describe <node>              查节点详情",
    "  tx apply <op> --args '<json>'      可撤销的改动",
    "  tx intent <name> --args '<json>'   高层意图（一批命令 = 一格撤销）",
    "  --json                             机器可读输出",
    "本地指令：:help 本帮助 / :cmds 列出全部 RPC 方法 / :clear 清屏 / :model 预览切到左栏选中模型",
    "↑/↓ 翻历史；端口与令牌取自右侧「RPC 端口 / 令牌」",
];

/// 按空白切分命令行，支持单/双引号包住的整段（JSON 参数常带空格）。
pub fn split_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

impl LauncherApp {
    /// 底部两种视图：进程日志 / 引擎控制台（共用一块高度）。
    pub(crate) fn show_bottom_tabs(&mut self, ui: &mut egui::Ui) {
        // 子线程的回报靠每帧轮询收（wgpu/egui 都是单线程主循环）。
        if self.console.drain() {
            ui.ctx().request_repaint();
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.console.visible, false, "进程日志");
            ui.selectable_value(&mut self.console.visible, true, "引擎控制台");
            if self.console.visible {
                ui.separator();
                ui.label("端口");
                ui.add(egui::DragValue::new(&mut self.rpc_port).range(1..=65535));
                ui.label("令牌");
                ui.add(egui::TextEdit::singleline(&mut self.rpc_token).desired_width(56.0));
                let pending = self.console.pending();
                if pending > 0 {
                    ui.spinner();
                    ui.label(format!("{pending} 条在途"));
                }
            }
        });
        if self.console.visible {
            self.show_console(ui);
        } else {
            self.show_process_log(ui);
        }
    }

    fn show_process_log(&mut self, ui: &mut egui::Ui) {
        ui.label("进程日志（末尾 60 行）");
        egui::ScrollArea::vertical()
            .id_salt("process_log")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.log_lines.is_empty() {
                    ui.label("暂无日志");
                } else {
                    for line in &self.log_lines {
                        ui.label(line);
                    }
                }
            });
    }

    fn show_console(&mut self, ui: &mut egui::Ui) {
        let mut submit = false;
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.console.input)
                    .hint_text("rpc scene.set_postfx --args '{\"exposure\":1.2}'   :help")
                    .desired_width(ui.available_width() - 76.0),
            );
            // 有焦点时按回车直接执行，且不丢焦点（连打多条命令）。
            let enter = field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("执行").clicked() || enter {
                submit = true;
            }
            if field.has_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.console.recall(-1);
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.console.recall(1);
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("engine_console")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.console.lines.is_empty() {
                    ui.label("还没有命令。`:help` 看用法，`:cmds` 列出全部 RPC 方法。");
                }
                for line in &self.console.lines {
                    let color = match line.kind {
                        LineKind::Echo => Color32::LIGHT_BLUE,
                        LineKind::Ok => Color32::LIGHT_GREEN,
                        LineKind::Err => Color32::LIGHT_RED,
                        LineKind::Note => Color32::GRAY,
                    };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&line.text)
                                .monospace()
                                .size(12.0)
                                .color(color),
                        )
                        .wrap(),
                    );
                }
            });
        if submit {
            // `:model` 是启动器本地指令：把预览切到左栏选中的模型。它不走 `r3e-cli`——
            // 内嵌预览是同进程的 `PreviewHost`，没有 RPC 端口可打（启动器按依赖规则
            // 也不许链接协议层）。要打真引擎进程，用「启动引擎（可调参）」+ `rpc …`。
            let command = self.console.input.trim().to_owned();
            if command == ":model" {
                self.reload_live_selected();
                let text = self
                    .notice
                    .take()
                    .unwrap_or_else(|| "已把预览切到当前选中模型".to_owned());
                self.console.local_note(":model", &text);
                return;
            }
            let env = ConsoleEnv {
                root: self.root.clone(),
                cli: self.root.join("target").join("debug").join("r3e-cli.exe"),
                addr: format!("127.0.0.1:{}", self.rpc_port),
                token: self.rpc_token.clone(),
                ctx: ui.ctx().clone(),
            };
            self.console.submit(env);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_words_keeps_quoted_json_together() {
        assert_eq!(
            split_words(r#"rpc scene.set_postfx --args '{"exposure": 1.2, "fxaa": true}'"#),
            vec![
                "rpc",
                "scene.set_postfx",
                "--args",
                r#"{"exposure": 1.2, "fxaa": true}"#
            ]
        );
        assert_eq!(split_words("  query   find  "), vec!["query", "find"]);
        assert!(split_words("   ").is_empty());
    }
}
