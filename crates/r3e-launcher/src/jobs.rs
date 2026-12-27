use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui::Context;
use serde::Deserialize;

use crate::profile::{write_postfx, PostFxSettings};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JobAction {
    Capture,
    Gif,
    Both,
    Engine,
    /// 只生成场景 JSON（`_scene_*_front.json`），不启动引擎窗口。
    /// 内嵌实时预览要用它：引擎进程由预览面板自己拉，场景必须先落地。
    Scene,
    /// 把输出目录已有的抓图拼成一张联系表（跑 `scripts/r1_contact_sheet.py`）。
    ContactSheet,
    /// 把参数面板的后处理参数推给正在运行的引擎（`--rpc-port` + `scene.set_postfx`）。
    RpcPostfx,
}

impl JobAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Capture => "截屏",
            Self::Gif => "抓 GIF",
            Self::Both => "截屏 + GIF",
            Self::Engine => "启动引擎",
            Self::Scene => "生成场景",
            Self::ContactSheet => "生成联系表",
            Self::RpcPostfx => "实时调参",
        }
    }
}

#[derive(Clone)]
pub struct JobRequest {
    pub action: JobAction,
    pub root: PathBuf,
    pub model: String,
    pub variant: String,
    pub out_dir: PathBuf,
    pub width: u32,
    pub height: u32,
    pub views: Vec<String>,
    pub postfx: PostFxSettings,
    /// 联系表只收这些模型（空 = 输出目录里已有的全部模型）。
    pub sheet_models: Vec<String>,
    /// 引擎 RPC 端口（0 = 不启用编辑器桥）与握手令牌，用于实时调参 / 控制台。
    pub rpc_port: u16,
    pub rpc_token: String,
    /// 「启动引擎」要打开的场景（`None` = 不传位置参数，引擎回落到
    /// `<root>/assets/scene.json`）。只有 [`JobAction::Engine`] 用它：
    /// 启动引擎不跑抓图，场景由启动器直接指定。
    pub scene: Option<PathBuf>,
}

#[derive(Clone)]
pub struct PngArtifact {
    pub view: String,
    pub path: PathBuf,
}

#[derive(Clone)]
pub struct JobArtifacts {
    pub model: String,
    pub variant: String,
    pub pngs: Vec<PngArtifact>,
    pub gif: Option<PathBuf>,
}

pub struct JobReport {
    pub result: Result<String, String>,
    pub artifacts: Option<JobArtifacts>,
}

pub enum JobMessage {
    Progress(String),
    Log(String),
    Finished(JobReport),
}

pub struct JobManager {
    sender: mpsc::Sender<JobMessage>,
    receiver: mpsc::Receiver<JobMessage>,
    child: Arc<Mutex<Option<Child>>>,
    cancel_requested: Arc<AtomicBool>,
    running: bool,
    /// 批量队列里还没开始的任务（单任务时为空）。
    queue: std::collections::VecDeque<JobRequest>,
    /// 批量任务总数（0 = 当前不是批量任务）。
    total: usize,
    /// 批量任务已完成数。
    completed: usize,
}

impl JobManager {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            child: Arc::new(Mutex::new(None)),
            cancel_requested: Arc::new(AtomicBool::new(false)),
            running: false,
            queue: std::collections::VecDeque::new(),
            total: 0,
            completed: 0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn start(&mut self, request: JobRequest, context: &Context) -> Result<(), String> {
        if self.running {
            return Err("已有抓图任务运行中，请等待完成或先取消".to_owned());
        }
        self.queue.clear();
        self.total = 0;
        self.completed = 0;
        self.spawn(request, context);
        Ok(())
    }

    /// 批量任务：串行跑完整队列。抓图进程本身并行会抢 GPU，串行反而更稳。
    pub fn start_batch(
        &mut self,
        mut requests: Vec<JobRequest>,
        context: &Context,
    ) -> Result<(), String> {
        if self.running {
            return Err("已有抓图任务运行中，请等待完成或先取消".to_owned());
        }
        if requests.is_empty() {
            return Err("批量任务为空".to_owned());
        }
        self.total = requests.len();
        self.completed = 0;
        self.queue.clear();
        let first = requests.remove(0);
        self.queue.extend(requests);
        self.spawn(first, context);
        Ok(())
    }

    fn spawn(&mut self, request: JobRequest, context: &Context) {
        self.running = true;
        self.cancel_requested.store(false, Ordering::Release);
        if self.total > 0 {
            send_message(
                &self.sender,
                context,
                JobMessage::Progress(format!(
                    "批量 {}/{}：{}（{}）",
                    self.completed + 1,
                    self.total,
                    request.model,
                    request.variant
                )),
            );
        }
        let sender = self.sender.clone();
        let child = Arc::clone(&self.child);
        let cancel_requested = Arc::clone(&self.cancel_requested);
        let context = context.clone();
        thread::spawn(move || {
            let report = run_request(request, &sender, &context, child, cancel_requested);
            send_message(&sender, &context, JobMessage::Finished(report));
        });
    }

    pub fn cancel(&self) -> Result<(), String> {
        if !self.running {
            return Err("当前没有可取消的任务".to_owned());
        }
        self.cancel_requested.store(true, Ordering::Release);
        let mut guard = self
            .child
            .lock()
            .map_err(|_| "子进程状态锁已失效".to_owned())?;
        if let Some(child) = guard.as_mut() {
            child
                .kill()
                .map_err(|error| format!("终止抓图进程失败：{error}"))?;
        }
        Ok(())
    }

    /// 收消息。批量模式下，一个任务结束后立刻拉起队列里的下一个（`running` 保持真）。
    pub fn drain_messages(&mut self, context: &Context) -> Vec<JobMessage> {
        let mut messages = Vec::new();
        while let Ok(message) = self.receiver.try_recv() {
            if matches!(&message, JobMessage::Finished(_)) {
                self.completed += 1;
                match self.queue.pop_front() {
                    Some(next) => self.spawn(next, context),
                    None => {
                        self.running = false;
                        self.total = 0;
                        self.completed = 0;
                    }
                }
            }
            messages.push(message);
        }
        messages
    }
}

fn send_message(sender: &mpsc::Sender<JobMessage>, context: &Context, message: JobMessage) {
    if sender.send(message).is_ok() {
        context.request_repaint();
    }
}

fn run_request(
    request: JobRequest,
    sender: &mpsc::Sender<JobMessage>,
    context: &Context,
    child: Arc<Mutex<Option<Child>>>,
    cancel_requested: Arc<AtomicBool>,
) -> JobReport {
    if request.action == JobAction::ContactSheet {
        return crate::tools::contact_sheet(&request, sender, context, child, cancel_requested);
    }
    if request.action == JobAction::RpcPostfx {
        return crate::tools::rpc_postfx(&request, sender, context, child, cancel_requested);
    }
    // 启动引擎：**不跑 r1 截屏**，直接把场景交给引擎窗口。
    // `scene` 为 `None` 时不传位置参数，引擎回落到 `assets/scene.json`
    // （`r3e-runtime` 的 `cli.rs`：positional 缺省即默认场景 + 默认脚本）。
    if request.action == JobAction::Engine {
        return JobReport {
            result: spawn_engine(&request, request.scene.as_deref()).map(|_| {
                match &request.scene {
                    Some(path) => format!("引擎已启动：{}", path.display()),
                    None => "引擎已启动（默认场景 assets/scene.json）".to_owned(),
                }
            }),
            artifacts: None,
        };
    }
    let views = if request.action == JobAction::Scene {
        vec!["front".to_owned()]
    } else {
        request.views.clone()
    };
    let postfx_path = match write_postfx(&request.out_dir, &request.postfx) {
        Ok(path) => path,
        Err(error) => {
            return JobReport {
                result: Err(error),
                artifacts: None,
            };
        }
    };
    let process_result = run_capture(
        &request,
        &views,
        &postfx_path,
        sender,
        context,
        child,
        cancel_requested,
    );
    if let Err(error) = process_result {
        return JobReport {
            result: Err(error),
            artifacts: None,
        };
    }

    match read_manifest_record(&request) {
        Ok(record) => {
            let artifacts = collect_artifacts(&request, &record);
            let result = evaluate_record(&request, &record);
            JobReport {
                result,
                artifacts: Some(artifacts),
            }
        }
        Err(error) => JobReport {
            result: Err(error),
            artifacts: None,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn run_capture(
    request: &JobRequest,
    views: &[String],
    postfx_path: &Path,
    sender: &mpsc::Sender<JobMessage>,
    context: &Context,
    child_slot: Arc<Mutex<Option<Child>>>,
    cancel_requested: Arc<AtomicBool>,
) -> Result<(), String> {
    if cancel_requested.load(Ordering::Acquire) {
        return Err("任务已取消".to_owned());
    }
    let executable = request
        .root
        .join("target")
        .join("debug")
        .join("examples")
        .join("r1_capture.exe");
    let size = format!("{}x{}", request.width, request.height);
    let mut command = Command::new(&executable);
    command
        .current_dir(&request.root)
        .arg("--model")
        .arg(&request.model)
        .arg("--variant")
        .arg(&request.variant)
        .arg("--out")
        .arg(&request.out_dir)
        .arg("--views")
        .arg(views.join(","))
        .arg("--size")
        .arg(size)
        .arg("--postfx")
        .arg(postfx_path);
    match request.action {
        JobAction::Capture | JobAction::Engine | JobAction::Scene => {
            command.arg("--no-gif").arg("--keep-frames");
        }
        JobAction::Gif => {
            command.arg("--gif-all");
        }
        JobAction::Both => {
            command.arg("--gif-all").arg("--keep-frames");
        }
        // 联系表与实时调参在 run_request 里已经提前返回，不会走到抓图。
        JobAction::ContactSheet | JobAction::RpcPostfx => {}
    }

    let log_path = process_log_path(&request.out_dir, "process");
    run_child(
        &mut command,
        "抓图",
        &log_path,
        sender,
        context,
        child_slot,
        cancel_requested,
    )
}

/// 进程日志路径：stdout/stderr 共用同一个文件，避免 Windows 管道缓冲区写满后互等。
pub(crate) fn process_log_path(out_dir: &Path, tag: &str) -> PathBuf {
    static LOG_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = LOG_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    out_dir.join(format!(
        "_launcher_{tag}_{}_{sequence}.log",
        std::process::id()
    ))
}

/// 起子进程 → 轮询 → 回收日志。抓图 / 联系表 / 实时调参三条外部工具共用这套编排：
/// 都怕管道缓冲区写满互等，也都需要把日志尾部实时回传给界面。
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_child(
    command: &mut Command,
    label: &str,
    log_path: &Path,
    sender: &mpsc::Sender<JobMessage>,
    context: &Context,
    child_slot: Arc<Mutex<Option<Child>>>,
    cancel_requested: Arc<AtomicBool>,
) -> Result<(), String> {
    if cancel_requested.load(Ordering::Acquire) {
        return Err("任务已取消".to_owned());
    }
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建日志目录 {} 失败：{error}", parent.display()))?;
    }
    let log_file = fs::File::create(log_path)
        .map_err(|error| format!("创建进程日志 {} 失败：{error}", log_path.display()))?;
    let error_file = log_file
        .try_clone()
        .map_err(|error| format!("克隆进程日志句柄失败：{error}"))?;
    command
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(error_file));

    send_message(
        sender,
        context,
        JobMessage::Progress(format!("正在{label}…")),
    );
    let program = command.get_program().to_string_lossy().into_owned();
    let child = command
        .spawn()
        .map_err(|error| format!("启动{label}失败（{program}）：{error}"))?;
    {
        let mut guard = child_slot.lock().map_err(|_| "子进程状态锁已失效")?;
        *guard = Some(child);
    }

    let mut last_log = String::new();
    let status = loop {
        if cancel_requested.load(Ordering::Acquire) {
            let mut guard = child_slot.lock().map_err(|_| "子进程状态锁已失效")?;
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
        let status = {
            let mut guard = child_slot.lock().map_err(|_| "子进程状态锁已失效")?;
            let child = guard.as_mut().ok_or("子进程句柄丢失")?;
            child
                .try_wait()
                .map_err(|error| format!("查询{label}进程失败：{error}"))?
        };
        if let Some(status) = status {
            break status;
        }
        let tail = read_log_tail(log_path);
        if tail != last_log {
            send_message(sender, context, JobMessage::Log(tail.clone()));
            last_log = tail;
        }
        thread::sleep(Duration::from_millis(120));
    };
    if let Ok(mut guard) = child_slot.lock() {
        guard.take();
    }
    let final_log = read_log_tail(log_path);
    if final_log != last_log {
        send_message(sender, context, JobMessage::Log(final_log));
    }
    let _ = fs::remove_file(log_path);

    if cancel_requested.load(Ordering::Acquire) {
        Err("任务已取消".to_owned())
    } else if status.success() {
        Ok(())
    } else {
        Err(format!("{label}进程异常退出：{status}"))
    }
}

/// 引擎 RPC 的默认端口（与 `r3e-plugin` 的 `DEFAULT_ADDR`、既有文档里的示例同值）。
pub const DEFAULT_RPC_PORT: u16 = 8787;

/// 从 [`DEFAULT_RPC_PORT`] 起找一个能绑定的本地端口交给引擎：`--rpc-port 0` 的真实
/// 端口不会回报给启动器（只落在引擎日志里），所以先由启动器占一个再传下去。
pub fn pick_free_port() -> u16 {
    for port in DEFAULT_RPC_PORT..=DEFAULT_RPC_PORT + 12 {
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    DEFAULT_RPC_PORT
}

fn read_log_tail(path: &Path) -> String {
    let Ok(bytes) = fs::read(path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().rev().take(60).collect();
    lines.reverse();
    lines.join("\n")
}

#[derive(Deserialize)]
struct ManifestRecord {
    model: String,
    variant: Option<String>,
    status: String,
    note: Option<String>,
    views: Option<Vec<String>>,
    gif: Option<String>,
}

fn read_manifest_record(request: &JobRequest) -> Result<ManifestRecord, String> {
    let path = request.out_dir.join("R1").join("_manifest.json");
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("读取抓图清单 {} 失败：{error}", path.display()))?;
    let records: Vec<ManifestRecord> = serde_json::from_str(&text)
        .map_err(|error| format!("解析抓图清单 {} 失败：{error}", path.display()))?;
    records
        .into_iter()
        .find(|record| {
            record.model == request.model && record.variant.as_deref() == Some(&request.variant)
        })
        .ok_or_else(|| "抓图清单中找不到本次模型与变体的记录".to_owned())
}

fn collect_artifacts(request: &JobRequest, record: &ManifestRecord) -> JobArtifacts {
    let model_dir = request.out_dir.join("R1").join(&request.model);
    let prefix = format!("{}_{}", request.model, request.variant);
    let pngs = record
        .views
        .iter()
        .flatten()
        .filter_map(|view| {
            let path = model_dir.join(format!("{prefix}__{view}.png"));
            path.is_file().then(|| PngArtifact {
                view: view.clone(),
                path,
            })
        })
        .collect();
    let gif = record
        .gif
        .as_ref()
        .map(|name| model_dir.join(name))
        .filter(|path| path.is_file());
    JobArtifacts {
        model: request.model.clone(),
        variant: request.variant.clone(),
        pngs,
        gif,
    }
}

fn evaluate_record(request: &JobRequest, record: &ManifestRecord) -> Result<String, String> {
    let note = record.note.as_deref().unwrap_or("");
    if record.status != "success" {
        let detail = if note.is_empty() {
            record.status.clone()
        } else {
            format!("{}：{note}", record.status)
        };
        return Err(detail);
    }
    if matches!(request.action, JobAction::Gif | JobAction::Both)
        && note.contains("GIF")
        && note.contains("失败")
    {
        return Err(note.to_owned());
    }
    let mut summary = match request.action {
        JobAction::Capture => "截屏完成".to_owned(),
        JobAction::Gif if record.gif.is_some() => "GIF 抓取完成".to_owned(),
        JobAction::Gif => "抓图完成（该资产无动画，未生成 GIF）".to_owned(),
        JobAction::Both if record.gif.is_some() => "截屏 + GIF 完成".to_owned(),
        JobAction::Both => "截屏完成（该资产无动画，未生成 GIF）".to_owned(),
        JobAction::Engine => "front 场景已生成".to_owned(),
        JobAction::Scene => "front 场景已生成（可内嵌预览）".to_owned(),
        // 联系表与实时调参不走抓图清单，这里只为匹配穷尽。
        JobAction::ContactSheet => "联系表已生成".to_owned(),
        JobAction::RpcPostfx => "调参已下发".to_owned(),
    };
    if !note.is_empty() {
        summary.push_str(&format!("（{note}）"));
    }
    Ok(summary)
}

/// 场景同目录下的同名 `.rhai` 视为该场景的伴生脚本。
///
/// 约定：`foo.r3e.json` → 同目录 `foo.rhai`。启动器把场景交给引擎时把伴生脚本
/// 一并作为第二位置参数传入，这样「选场景 → 启动引擎」就能直接跑带脚本的演示样例，
/// 而不是回落到仓库根 `scripts/main.rhai` 的默认演示脚本。
fn companion_script_for(scene: &Path, root: &Path) -> Option<PathBuf> {
    let resolved = if scene.is_absolute() {
        scene.to_path_buf()
    } else {
        root.join(scene)
    };
    let name = resolved.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".r3e.json")
        .or_else(|| name.strip_suffix(".json"))?;
    let script = resolved.with_file_name(format!("{stem}.rhai"));
    script.is_file().then_some(script)
}

fn spawn_engine(request: &JobRequest, scene: Option<&Path>) -> Result<(), String> {
    let executable = request.root.join("target").join("debug").join("r3e.exe");
    let size = format!("{}x{}", request.width, request.height);
    let mut command = Command::new(&executable);
    command.current_dir(&request.root);
    // 位置参数第一项才是场景；不传就由引擎用 `assets/scene.json`。
    if let Some(scene) = scene {
        command.arg(scene);
        if let Some(script) = companion_script_for(scene, &request.root) {
            command.arg(script);
        }
    }
    command
        .arg("--window-size")
        .arg(size)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // P2：动作运动模板开关透传（`_ref/launcher_settings.json` → CLI 参数；默认值不附加）。
    let motion_settings = crate::profile::load_settings(&request.root);
    for arg in crate::motion_launch::motion_args(&motion_settings) {
        command.arg(arg);
    }
    // 带 RPC 启动：端口由启动器先占好，令牌由「实时调参」原样带回。
    if request.rpc_port != 0 {
        command
            .arg("--rpc-port")
            .arg(request.rpc_port.to_string())
            .arg("--rpc-token")
            .arg(&request.rpc_token);
    }
    // 脱离启动器控制台（启动器退出后交互引擎仍继续运行）：平台差异收在
    // `r3e_platform::shell`，Windows 走 DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP，
    // 其它平台是空实现。
    r3e_platform::shell::detach_process(&mut command);
    command
        .spawn()
        .map_err(|error| format!("启动引擎 {} 失败：{error}", executable.display()))?;
    Ok(())
}

/// 用系统默认程序打开文件 / 用文件管理器打开目录（不存在就先建）。
///
/// 实现搬到 `r3e_platform::shell`：那里按平台给 `cmd /c start`、`explorer`、`open`、
/// `xdg-open`，并保留「目录优先 explorer 直连、失败再退回 shell」这条约定
/// （`cmd /c start` 把路径拼进命令行，目录不存在时错误只落在弹出的控制台里，
/// UI 侧只拿到 spawn 成功，用户看到的就是「什么也没发生」）。
pub use r3e_platform::shell::{open_directory, open_with_system};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companion_script_only_matches_sibling_with_same_stem() {
        let dir = std::env::temp_dir().join(format!("r3e_companion_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let scene = dir.join("demo_course.r3e.json");
        fs::write(&scene, "{}").unwrap();
        let script = dir.join("demo_course.rhai");
        fs::write(&script, "// demo").unwrap();
        let root = dir.parent().unwrap();
        assert_eq!(
            companion_script_for(&scene, root),
            Some(script.clone()),
            "同名 .rhai 应作为伴生脚本"
        );
        assert_eq!(
            companion_script_for(Path::new("demo_course.r3e.json"), &dir),
            Some(script),
            "相对场景路径按 root 解析后也应命中"
        );
        fs::remove_file(dir.join("demo_course.rhai")).unwrap();
        assert_eq!(
            companion_script_for(&scene, root),
            None,
            "脚本不存在时不得瞎传"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
