//! 内嵌实时预览流（P4-A）：引擎每帧把画面以「帧头 + RGBA8」写给启动器。
//!
//! 为什么是「子进程 + 回环 TCP」而不是把引擎链进启动器：`xtask/dep_rules.json`
//! 给 `r3e-launcher` 定的规则是 `allow []`，它不许链接任何引擎 crate；而
//! egui-wgpu 依 wgpu 24、引擎依 wgpu 30，两块 GPU 设备的类型不兼容，也没法
//! 共享纹理。所以画面这样走：引擎离屏渲染 → 读回 CPU 像素 → 回环 TCP →
//! 启动器贴成 egui 纹理。用户看到的始终只有启动器那一个窗口，引擎窗口全程隐藏。
//!
//! 为什么不是 stdout：脚本宿主的 `print` / `println` 直接写 stdout，
//! 二进制帧与文本行混在一条管道里必然错位。TCP 是一条独立通道，
//! 引擎的日志与脚本输出照旧留在自己的 stderr 里。
//!
//! 帧格式（小端，字段紧密排列、无填充）：
//!
//! ```text
//! magic "R3EP" | width u32 | height u32 | width*height*4 字节 RGBA8
//! ```
//!
//! 行序自上而下；alpha 在读回时已补齐为 255（见 `Renderer::capture_frame`）。

use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use r3e_render::CapturedFrame;

use super::*;

/// 帧头魔数：启动器靠它识别帧边界，读到别的字节就说明流已错位。
pub(crate) const FRAME_MAGIC: [u8; 4] = *b"R3EP";
/// 帧头字节数：魔数 4 + 宽 4 + 高 4。
pub(crate) const FRAME_HEADER_BYTES: usize = 12;
/// `--preview-fps` 缺省帧率。
const DEFAULT_FPS: u32 = 30;
/// 帧率上限：读回是同步等待 GPU 的，再高只是空转。
const MAX_FPS: u32 = 240;
/// 相机指令前缀。保留 `@` 前缀给「非 Rhai 的控制行」，
/// 不带前缀的 stdin 行仍按原口径当脚本执行（交互式 REPL 不受影响）。
const CAMERA_PREFIX: &str = "@cam";

/// 预览流的写端与节拍器。
pub(crate) struct PreviewStream {
    /// 回环连接：启动器先 `TcpListener::bind`，本进程连上去后单向发帧。
    out: TcpStream,
    /// 目标帧间隔（`--preview-fps` 的倒数）。
    interval: Duration,
    /// 下一帧的起跑时刻；落后超过一整帧就重置，不补帧。
    next_slot: Instant,
    /// 已写出的帧数（首帧日志与收尾日志用）。
    pub(crate) frames: u64,
}

impl PreviewStream {
    /// 连上启动器。连接失败通常是「端口没人监听」（启动器没起来 / 端口写错），
    /// 由调用方决定报错方式。
    pub(crate) fn connect(port: u16, fps: Option<u32>) -> std::io::Result<Self> {
        let out = TcpStream::connect(("127.0.0.1", port))?;
        // 预览帧本来就是「过时即弃」，攒包只会加延迟。
        out.set_nodelay(true)?;
        Ok(Self {
            out,
            interval: interval_for(fps),
            next_slot: Instant::now(),
            frames: 0,
        })
    }

    /// 等到下一帧的时隙。渲染慢过目标帧率时把时隙重置到「现在」，
    /// 否则欠下的帧会越积越多，表现为「先卡一下再疯狂补帧」。
    pub(crate) fn wait_frame_slot(&mut self) {
        let now = Instant::now();
        if self.next_slot > now {
            std::thread::sleep(self.next_slot - now);
            self.next_slot += self.interval;
        } else {
            self.next_slot = now + self.interval;
        }
    }

    /// 写出一帧。父进程关掉管道（启动器退出）时返回 `Err`，由调用方收摊。
    pub(crate) fn emit(&mut self, frame: &CapturedFrame) -> std::io::Result<()> {
        let expected = frame.width as usize * frame.height as usize * 4;
        if frame.rgba8.len() != expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "像素长度 {} 与尺寸 {}x{} 不符",
                    frame.rgba8.len(),
                    frame.width,
                    frame.height
                ),
            ));
        }
        let mut header = [0u8; FRAME_HEADER_BYTES];
        header[..4].copy_from_slice(&FRAME_MAGIC);
        header[4..8].copy_from_slice(&frame.width.to_le_bytes());
        header[8..12].copy_from_slice(&frame.height.to_le_bytes());
        // 先写帧头再写像素：一次 `write_all` 一个块，连接是流式的，顺序天然保证。
        self.out.write_all(&header)?;
        self.out.write_all(&frame.rgba8)?;
        self.out.flush()?;
        self.frames += 1;
        Ok(())
    }
}

/// 目标帧率 → 帧间隔。0 与超大值都夹进 `[1, MAX_FPS]`，间隔因此恒 > 0。
fn interval_for(fps: Option<u32>) -> Duration {
    let fps = fps.unwrap_or(DEFAULT_FPS).clamp(1, MAX_FPS);
    Duration::from_secs_f32(1.0 / fps as f32)
}

/// 预览流模式下的一帧：离屏渲染 → 写 stdout。返回 false 表示该收摊了。
///
/// 这个函数不碰 swapchain：`render_report` 需要 surface 帧，而预览流是
/// 「隐藏窗口 + 离屏目标」，画面与 `--capture-frame` 完全同源。
pub(crate) fn emit_frame(
    preview: &mut PreviewStream,
    scene: &Scene,
    renderer: &mut Renderer,
) -> bool {
    let started = Instant::now();
    let frame = match renderer.capture_frame(scene) {
        Ok(frame) => frame,
        Err(error) => {
            log::error!("预览流渲染失败: {error}");
            return false;
        }
    };
    match preview.emit(&frame) {
        Ok(()) => {
            if preview.frames == 1 {
                log::info!(
                    "预览流首帧 {}x{} 已写出（离屏渲染 {:.1} ms）",
                    frame.width,
                    frame.height,
                    started.elapsed().as_secs_f32() * 1000.0
                );
            }
            true
        }
        Err(error) => {
            // 父进程已关闭管道 = 启动器退出（或被替换），这里直接收摊。
            log::info!("预览流写出失败（{error}），退出");
            false
        }
    }
}

/// 解析 `@cam px py pz tx ty tz`：6 个数，分隔符接受空格 / 制表 / 逗号。
///
/// 只认「相机绝对位姿」这一种指令：轨道角度、缩放、拖拽全在启动器侧算成
/// 位置与目标点再下发，引擎不必知道鼠标怎么用。
fn parse_camera_line(line: &str) -> Option<[f32; 6]> {
    let rest = line.trim().strip_prefix(CAMERA_PREFIX)?;
    let mut values = [0.0f32; 6];
    let mut count = 0;
    for token in rest.split([' ', ',', '\t']).filter(|t| !t.is_empty()) {
        if count >= values.len() {
            return None;
        }
        values[count] = token.parse().ok()?;
        count += 1;
    }
    (count == values.len() && values.iter().all(|v| v.is_finite())).then_some(values)
}

impl EngineApp {
    /// 处理一条预览流指令；返回是否认出来了。
    ///
    /// 与普通控制台输入分开：控制台行会暂停脚本驱动（方便逐帧调），
    /// 而预览流里拖相机时动画必须继续跑。
    pub(crate) fn apply_preview_command(&mut self, line: &str) -> bool {
        let Some(values) = parse_camera_line(line) else {
            return false;
        };
        self.scene.borrow_mut().write(|scene| {
            scene.camera.position = Vec3::from_array([values[0], values[1], values[2]]);
            scene.camera.target = Vec3::from_array([values[3], values[4], values[5]]);
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_line_accepts_spaces_and_commas() {
        assert_eq!(
            parse_camera_line("@cam 1 2 3 0 0 -1"),
            Some([1.0, 2.0, 3.0, 0.0, 0.0, -1.0])
        );
        assert_eq!(
            parse_camera_line("@cam 1,2,3,0,0.5,-1"),
            Some([1.0, 2.0, 3.0, 0.0, 0.5, -1.0])
        );
    }

    #[test]
    fn camera_line_rejects_wrong_arity_and_garbage() {
        assert_eq!(parse_camera_line("@cam 1 2 3"), None);
        assert_eq!(parse_camera_line("@cam 1 2 3 4 5 6 7"), None);
        assert_eq!(parse_camera_line("@cam 1 2 3 4 5 x"), None);
        assert_eq!(parse_camera_line("@cam 1 2 3 4 5 nan"), None);
        // 没有前缀的控制台行不属于相机指令
        assert_eq!(parse_camera_line("camera 1 2 3 4 5 6"), None);
    }

    #[test]
    fn frame_header_is_magic_plus_two_le_sizes() {
        let mut header = [0u8; FRAME_HEADER_BYTES];
        header[..4].copy_from_slice(&FRAME_MAGIC);
        header[4..8].copy_from_slice(&640u32.to_le_bytes());
        header[8..12].copy_from_slice(&360u32.to_le_bytes());
        assert_eq!(&header[..4], b"R3EP");
        assert_eq!(u32::from_le_bytes(header[4..8].try_into().unwrap()), 640);
        assert_eq!(u32::from_le_bytes(header[8..12].try_into().unwrap()), 360);
    }

    #[test]
    fn fps_is_clamped_into_sane_range() {
        // 0 与超大值都夹进 [1, MAX_FPS]；这决定了 interval 不会为 0。
        assert!(interval_for(Some(0)) >= Duration::from_secs_f32(1.0 / MAX_FPS as f32));
        assert_eq!(
            interval_for(Some(100_000)),
            Duration::from_secs_f32(1.0 / MAX_FPS as f32)
        );
        assert_eq!(
            interval_for(None),
            Duration::from_secs_f32(1.0 / DEFAULT_FPS as f32)
        );
    }
}
