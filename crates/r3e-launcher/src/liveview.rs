//! 内嵌实时预览：拉起 `r3e.exe --preview-stream`，收回环 TCP 的帧，贴成 egui 纹理。
//!
//! 分工：引擎负责渲染（离屏 → 读回 → 发帧），启动器只负责显示与相机交互。
//! 相机指令通过子进程的 stdin 下发（`@cam px py pz tx ty tz`），引擎侧只在
//! 预览流模式下认这个前缀，普通控制台输入不受影响。
//!
//! 这里不链接任何引擎 crate（`xtask/dep_rules.json` 的 `r3e-launcher: allow []`），
//! 帧协议自己按字节解析：`"R3EP" | width u32 | height u32 | RGBA8`（小端）。

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use eframe::egui::{self, Color32, Context, Pos2, Rect, Sense, TextureHandle, TextureOptions};

/// 帧头魔数，与 `r3e-runtime::preview_stream` 保持一致。
const MAGIC: [u8; 4] = *b"R3EP";
/// 帧头字节数：魔数 + 宽 + 高。
const HEADER_BYTES: usize = 12;

struct Frame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct Session {
    child: Child,
    stdin: ChildStdin,
    latest: Arc<Mutex<Option<Frame>>>,
    /// 子进程侧连接已断（引擎退出或崩溃）。
    closed: Arc<AtomicBool>,
    /// 累计收到的帧数（算实际帧率用）。
    received: Arc<AtomicU64>,
    log_path: PathBuf,
    size: (u32, u32),
}

/// 内嵌实时预览面板的全部状态。
pub struct LivePanel {
    session: Option<Session>,
    /// 「先补一次场景再预览」的挂起标记：场景 JSON 不存在时置位，
    /// 等生成场景的任务成功后由界面回调接着起预览。
    pending: bool,
    /// 轨道相机：绕 `target` 的球坐标（方位角 / 仰角用度，距离用场景单位）。
    azimuth: f32,
    elevation: f32,
    distance: f32,
    target: [f32; 3],
    /// 目标帧率（只影响引擎侧节拍，改完下次启动生效）。
    pub fps: u32,
    texture: Option<TextureHandle>,
    texture_size: (u32, u32),
    error: Option<String>,
    /// 上次收到的帧数与该时刻，用于显示实测帧率。
    fps_mark: (u64, Instant),
    measured_fps: f32,
    /// 相机上一次下发的值，相同就不重复写 stdin。
    last_sent: Option<[f32; 6]>,
}

impl Default for LivePanel {
    fn default() -> Self {
        Self {
            session: None,
            pending: false,
            azimuth: 35.0,
            elevation: 18.0,
            distance: 2.5,
            target: [0.0, 0.0, 0.0],
            fps: 30,
            texture: None,
            texture_size: (0, 0),
            error: None,
            fps_mark: (0, Instant::now()),
            measured_fps: 0.0,
            last_sent: None,
        }
    }
}

impl Drop for LivePanel {
    fn drop(&mut self) {
        self.stop();
    }
}

impl LivePanel {
    pub fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// 累计收到的帧数（自检与状态显示用）。
    pub fn received_frames(&self) -> u64 {
        self.session
            .as_ref()
            .map(|session| session.received.load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn clear_pending(&mut self) {
        self.pending = false;
    }

    /// 登记「等场景生成好之后接着起预览」。
    pub fn set_pending(&mut self) {
        self.pending = true;
    }

    /// 画「内嵌预览 / 停止」按钮；返回 true 表示用户点了开始。
    pub fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let mut start = false;
        ui.horizontal(|ui| {
            if self.session.is_some() {
                if ui.button("停止内嵌预览").clicked() {
                    self.stop();
                }
                let size = self
                    .session
                    .as_ref()
                    .map(|session| session.size)
                    .unwrap_or((0, 0));
                ui.label(format!(
                    "实时 {}x{} / {:.0} fps",
                    size.0, size.1, self.measured_fps
                ));
            } else if ui.button("内嵌预览").clicked() {
                start = true;
            }
            ui.label("帧率");
            ui.add(egui::DragValue::new(&mut self.fps).range(1..=120));
        });
        start
    }

    /// 起内嵌预览。`scene` 必须是已存在的场景 JSON（`_scene_*_front.json`）。
    ///
    /// `rpc_port` 非 0 时顺带挂上编辑器桥：这样面板的「应用后处理」能直接打到
    /// 预览进程上，看到的就是改完参数的实时画面（不必再起一个引擎窗口）。
    pub fn start(
        &mut self,
        root: &Path,
        scene: &Path,
        size: (u32, u32),
        out_dir: &Path,
        rpc_port: u16,
        rpc_token: &str,
    ) -> Result<(), String> {
        self.stop();
        self.error = None;
        let exe = root.join("target").join("debug").join("r3e.exe");
        if !exe.is_file() {
            return Err(format!("找不到引擎可执行文件：{}", exe.display()));
        }
        if !scene.is_file() {
            return Err(format!("场景文件不存在：{}", scene.display()));
        }
        if size.0 == 0 || size.1 == 0 {
            return Err("预览分辨率不能为 0".to_owned());
        }
        let _ = std::fs::create_dir_all(out_dir);
        // 端口由启动器占：引擎是「连过来」的一方，它不知道自己该连哪儿。
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|error| format!("预览流端口绑定失败：{error}"))?;
        let port = listener
            .local_addr()
            .map_err(|error| format!("读取预览流端口失败：{error}"))?
            .port();
        // 引擎日志落文件：预览流占的是 TCP，stderr 仍是排查问题的唯一线索。
        let log_path = out_dir.join(format!("_launcher_liveview_{}.log", std::process::id()));
        let log = std::fs::File::create(&log_path)
            .map_err(|error| format!("创建预览日志 {} 失败：{error}", log_path.display()))?;
        let log_err = log
            .try_clone()
            .map_err(|error| format!("克隆预览日志句柄失败：{error}"))?;

        let mut command = Command::new(&exe);
        command
            .current_dir(root)
            .arg(scene)
            .arg("--window-size")
            .arg(format!("{}x{}", size.0, size.1))
            .arg("--preview-stream")
            .arg("--preview-port")
            .arg(port.to_string())
            .arg("--preview-fps")
            .arg(self.fps.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        if rpc_port != 0 {
            command
                .arg("--rpc-port")
                .arg(rpc_port.to_string())
                .arg("--rpc-token")
                .arg(rpc_token);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("启动引擎 {} 失败：{error}", exe.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法取得引擎 stdin".to_owned())?;

        // 相机初值取场景里声明的相机：这样内嵌预览的第一帧和「启动引擎」一致。
        if let Some((position, target)) = camera_from_scene(scene) {
            self.set_orbit(position, target);
        }

        let latest: Arc<Mutex<Option<Frame>>> = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let received = Arc::new(AtomicU64::new(0));
        {
            let latest = Arc::clone(&latest);
            let closed = Arc::clone(&closed);
            let received = Arc::clone(&received);
            thread::spawn(move || {
                // 引擎起来后会主动连过来；连不上就让面板显示「已断开」。
                let mut connection = match listener.accept() {
                    Ok((connection, _)) => connection,
                    Err(_) => {
                        closed.store(true, Ordering::Release);
                        return;
                    }
                };
                drop(listener);
                let mut header = [0u8; HEADER_BYTES];
                loop {
                    if read_exact(&mut connection, &mut header).is_err() {
                        break;
                    }
                    if header[..4] != MAGIC {
                        break;
                    }
                    let width = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
                    let height = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
                    let len = width as usize * height as usize * 4;
                    if width == 0 || height == 0 || len / 4 != width as usize * height as usize {
                        break;
                    }
                    let mut rgba = vec![0u8; len];
                    if read_exact(&mut connection, &mut rgba).is_err() {
                        break;
                    }
                    if let Ok(mut slot) = latest.lock() {
                        // 只留最新一帧：界面永远画「现在」，积压的旧帧直接丢掉。
                        *slot = Some(Frame {
                            width,
                            height,
                            rgba,
                        });
                    }
                    received.fetch_add(1, Ordering::Relaxed);
                }
                closed.store(true, Ordering::Release);
            });
        }

        self.session = Some(Session {
            child,
            stdin,
            latest,
            closed,
            received,
            log_path,
            size,
        });
        self.texture = None;
        self.texture_size = (0, 0);
        self.last_sent = None;
        self.fps_mark = (0, Instant::now());
        self.send_camera();
        Ok(())
    }

    pub fn stop(&mut self) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        let _ = session.child.kill();
        let _ = session.child.wait();
        let _ = std::fs::remove_file(&session.log_path);
        self.texture = None;
        self.texture_size = (0, 0);
        self.last_sent = None;
        self.measured_fps = 0.0;
    }

    /// 场景相机 → 轨道参数。
    fn set_orbit(&mut self, position: [f32; 3], target: [f32; 3]) {
        let offset = [
            position[0] - target[0],
            position[1] - target[1],
            position[2] - target[2],
        ];
        let distance = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2])
            .sqrt()
            .max(0.05);
        self.target = target;
        self.distance = distance;
        self.azimuth = offset[0].atan2(offset[2]).to_degrees();
        self.elevation = (offset[1] / distance).clamp(-1.0, 1.0).asin().to_degrees();
    }

    /// 轨道参数 → 相机绝对位姿，写进子进程 stdin。值没变就不发。
    fn send_camera(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let (sin_a, cos_a) = self.azimuth.to_radians().sin_cos();
        let (sin_e, cos_e) = self.elevation.to_radians().sin_cos();
        let position = [
            self.target[0] + self.distance * cos_e * sin_a,
            self.target[1] + self.distance * sin_e,
            self.target[2] + self.distance * cos_e * cos_a,
        ];
        let command = [
            position[0],
            position[1],
            position[2],
            self.target[0],
            self.target[1],
            self.target[2],
        ];
        if self.last_sent == Some(command) {
            return;
        }
        let line = format!(
            "@cam {:.4} {:.4} {:.4} {:.4} {:.4} {:.4}\n",
            command[0], command[1], command[2], command[3], command[4], command[5]
        );
        if session.stdin.write_all(line.as_bytes()).is_ok() {
            let _ = session.stdin.flush();
            self.last_sent = Some(command);
        }
    }

    /// 中间栏的实时画面：贴最新一帧 + 拖拽转视角 + 滚轮推拉。
    pub fn show_viewport(&mut self, ui: &mut egui::Ui, height: f32, context: &Context) {
        let size = egui::vec2(ui.available_width(), height.max(90.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().rect_filled(rect, 4.0, Color32::from_gray(18));

        if self.session.is_none() {
            return;
        }
        // 取走最新帧 + 两个读数：借用只在这一小段里，后面还要改相机 / 收摊。
        let (frame, received, closed) = {
            let session = self.session.as_mut().expect("上面已判空");
            let frame = session.latest.lock().ok().and_then(|mut slot| slot.take());
            (
                frame,
                session.received.load(Ordering::Relaxed),
                session.closed.load(Ordering::Acquire),
            )
        };
        if let Some(frame) = frame {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [frame.width as usize, frame.height as usize],
                &frame.rgba,
            );
            match self.texture.as_mut() {
                // 尺寸变了 `set` 会自行重建 GPU 纹理，不需要手动换句柄。
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => {
                    self.texture =
                        Some(context.load_texture("live-preview", image, TextureOptions::LINEAR));
                }
            }
            self.texture_size = (frame.width, frame.height);
        }

        if let Some(texture) = &self.texture {
            let texture_size = texture.size_vec2();
            let scale = (rect.width() / texture_size.x)
                .min(rect.height() / texture_size.y)
                .max(0.0001);
            let image_rect = Rect::from_center_size(rect.center(), texture_size * scale);
            ui.painter().image(
                texture.id(),
                image_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "等待引擎出帧…",
                egui::FontId::proportional(16.0),
                Color32::GRAY,
            );
        }

        // 相机交互：左键拖拽转视角，滚轮推拉。改了就立刻下发。
        let mut changed = false;
        if response.dragged() {
            let delta = response.drag_delta();
            self.azimuth -= delta.x * 0.4;
            self.elevation = (self.elevation + delta.y * 0.3).clamp(-88.0, 88.0);
            changed = true;
        }
        let scroll = ui.input(|input| input.raw_scroll_delta.y);
        if scroll.abs() > 0.01 && response.hovered() {
            self.distance = (self.distance * (1.0 - scroll * 0.0015)).clamp(0.2, 200.0);
            changed = true;
        }
        if changed {
            self.send_camera();
        }

        // 实测帧率：按收到帧数的增量算，引擎慢就如实显示慢。
        let (mark_count, mark_time) = self.fps_mark;
        let elapsed = mark_time.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.measured_fps = (received.saturating_sub(mark_count)) as f32 / elapsed;
            self.fps_mark = (received, Instant::now());
        }
        if closed {
            self.error =
                Some("引擎预览流已断开（可在输出目录查看 _launcher_liveview_*.log）".into());
            self.stop();
        }
        // 引擎出帧是异步的，不主动重绘界面就永远停在旧帧上。
        context.request_repaint_after(std::time::Duration::from_millis(33));
    }

    /// 给界面用的一句话状态（失败原因 / 断开提示）。
    pub fn status_line(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// 从场景 JSON 里读出相机位姿；读不出来时返回 `None`（用默认轨道参数）。
fn camera_from_scene(scene: &Path) -> Option<([f32; 3], [f32; 3])> {
    let text = std::fs::read_to_string(scene).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let camera = value.get("camera")?;
    let position = read_vec3(camera.get("position")?)?;
    let target = read_vec3(camera.get("target")?)?;
    Some((position, target))
}

fn read_vec3(value: &serde_json::Value) -> Option<[f32; 3]> {
    let items = value.as_array()?;
    if items.len() != 3 {
        return None;
    }
    Some([
        items[0].as_f64()? as f32,
        items[1].as_f64()? as f32,
        items[2].as_f64()? as f32,
    ])
}

fn read_exact(stream: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        match stream.read(&mut buffer[filled..])? {
            0 => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "预览流提前结束",
                ))
            }
            read => filled += read,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_round_trip_matches_camera() {
        let mut panel = LivePanel::default();
        panel.set_orbit([1.0, 2.0, 3.0], [0.0, 0.0, 0.0]);
        let (sin_a, cos_a) = panel.azimuth.to_radians().sin_cos();
        let (sin_e, cos_e) = panel.elevation.to_radians().sin_cos();
        let position = [
            panel.target[0] + panel.distance * cos_e * sin_a,
            panel.target[1] + panel.distance * sin_e,
            panel.target[2] + panel.distance * cos_e * cos_a,
        ];
        for (actual, expected) in position.iter().zip([1.0f32, 2.0, 3.0]) {
            assert!((actual - expected).abs() < 1e-3, "{position:?}");
        }
    }

    #[test]
    fn camera_from_scene_reads_position_and_target() {
        let path = std::env::temp_dir().join(format!("r3e_live_scene_{}.json", std::process::id()));
        std::fs::write(&path, r#"{"camera":{"position":[1,2,3],"target":[0,1,0]}}"#).unwrap();
        let (position, target) = camera_from_scene(&path).expect("必须能读出相机");
        assert_eq!(position, [1.0, 2.0, 3.0]);
        assert_eq!(target, [0.0, 1.0, 0.0]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn read_exact_reports_eof() {
        let mut data: &[u8] = b"ab";
        let mut buffer = [0u8; 4];
        assert!(read_exact(&mut data, &mut buffer).is_err());
    }
}
