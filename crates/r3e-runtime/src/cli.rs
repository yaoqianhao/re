//! 命令行解析与「无窗口」工具路径。
//!
//! 这一层以前长在 `main.rs` 里，与窗口创建、事件循环、编辑器桥的启动混在一处，
//! 导致「只想拿参数」也得把整个运行时链接进来。搬进 runtime 后它只有两个职责：
//! 把 `argv` 变成 [`CliOptions`]，以及在没有窗口的前提下把 dump / save 类工具跑完。

use std::path::{Path, PathBuf};

use crate::app::{dump_anim, save_scene_file, CliOptions};

/// 一次解析的结果：三个路径 + 选项 + 是否在要帮助。
#[derive(Debug, Clone)]
pub struct Parsed {
    pub root: PathBuf,
    pub scene_path: PathBuf,
    pub script_path: PathBuf,
    pub cli: CliOptions,
    /// `-h` / `--help`：调用方打印用法后直接返回，不要再启动窗口。
    pub help: bool,
}

pub fn find_project_root() -> PathBuf {
    // 1) 优先当前工作目录（用户在项目根目录执行 cargo run / r3e.exe）
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("assets").is_dir() {
            return cwd;
        }
    }
    // 2) 退化到可执行文件所在目录的上级
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            if let Some(d) = dir.clone() {
                if d.join("assets").is_dir() {
                    return d;
                }
                dir = d.parent().map(Path::to_path_buf);
            }
        }
    }
    // 3) 编译期路径兜底（测试从 crate 目录启动时需向上一级找到仓库根）
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut dir = Some(manifest.clone());
    for _ in 0..4 {
        if let Some(d) = dir.clone() {
            if d.join("assets").is_dir() {
                return d;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 解析 `on/off/true/false/1/0/yes/no`。
fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" | "enable" | "enabled" => Some(true),
        "off" | "false" | "0" | "no" | "disable" | "disabled" => Some(false),
        _ => None,
    }
}

fn parse_vec3(s: &str) -> Option<[f32; 3]> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 3 {
        return None;
    }
    let x = parts[0].trim().parse().ok()?;
    let y = parts[1].trim().parse().ok()?;
    let z = parts[2].trim().parse().ok()?;
    Some([x, y, z])
}

const USAGE: &str = "\
r3e —— Rust 3D Engine

用法:
  r3e [场景.json] [脚本.rhai] [选项]

物理选项（覆盖场景文件里的 physics 段）:
  --physics on|off          开关物理模拟
  --physics-backend NAME    物理后端: builtin | null | rapier（rapier 需 --features rapier 构建）
  --gravity x,y,z           重力加速度，默认 0,-9.81,0
  --ground Y                地面平面高度，默认 0
  --ccd on|off              逐刚体 CCD 缺省值，默认 on（需后端支持，见 --physics-backend）

资产选项（M1 静态网格）:
  --asset PATH              导入 FBX/glTF/GLB 并按资产内节点路径 spawn（可重复）
  --assets-root DIR         场景 assets 段相对路径的解析根（默认场景文件所在目录）
  --dump-asset PATH         按扩展名导入模型并打印资产报告后退出（不建窗口）
  --particle-effect PATH    加载 RON 粒子特效
  --particle-node NAME      将特效绑定到指定场景节点
  --particle-backend MODE   粒子模拟: cpu（默认）| wgpu | mixed（CPU 丝 + GPU 雾）

场景选项（M1 场景保存）:
  --save-scene PATH         读入场景后按引擎写法保存到 PATH 并退出（不建窗口）

动画选项（P3 节点动画）:
  --dump-anim PATH          按扩展名导入模型并打印各动画片段采样表后退出（不建窗口）
  --anim-clip NAME          配合 --dump-anim 只看指定片段
  --show-bones              把骨架节点画成小方块，肉眼确认节点动画
  --run-seconds SEC         窗口运行指定秒数后自动退出（无人值守验证）
  --quality-capture PATH    固定步窗口性能采样，保存新 CSV 后退出（不覆盖）
  --quality-instances N     采样时创建 N 个粒子实例（需 --particle-effect）

视觉回归选项（capture.frame 像素级基线）:
  --window-size WxH         窗口物理像素尺寸（不乘 DPI 缩放），如 640x360
  --capture-frame PATH      跑到约定帧后截图落盘为 PNG 并退出（基准图 / 实际图都由此产）
  --capture-after N         配合 --capture-frame：第 N 帧之后截图，默认 2
  --time-scale X            模拟时间缩放：0.25 = 四分之一速慢放（脚本/物理/粒子同步变速）

预览流选项（启动器内嵌实时预览，画面走回环 TCP 二进制帧）:
  --preview-stream          隐藏窗口，每帧画面写回环连接（需 --preview-port）
  --preview-port PORT       启动器监听的端口（引擎主动连 127.0.0.1:PORT）
  --preview-fps N           预览流目标帧率，默认 30；stdin 收 `@cam px py pz tx ty tz` 改相机

文本选项（M1 文字渲染）:
  --font PATH               指定文本字体（.ttf/.otf/.ttc，可重复，先给的优先）；不指定则自动找系统中文字体

动作运动模板选项（P2）:
  --motion-writeback MODE   写回模式: script（默认，脚本写节点）| host（运行时写节点）
  --motion-contact-rotation [on|off]  开启接触旋转（默认 off，C8；省略取值 = on）

编辑器桥选项（r3e-editor 的 JSON-RPC 2.0 over TCP + NDJSON）:
  --rpc-port PORT           监听端口，0 = 由系统分配；不指定则不启动桥
  --rpc-token TOKEN         握手令牌，客户端须原样带回（不指定则不校验）
  --rpc-max-per-frame N     每帧最多处理的请求数，默认 8

  -h, --help                显示本帮助
";

pub fn parse(argv: Vec<String>, root: PathBuf) -> Parsed {
    let mut help = false;
    let mut positional: Vec<String> = Vec::new();
    let mut cli = CliOptions::default();
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].clone();
        let take_value = |name: &str, i: &mut usize| -> Option<String> {
            if let Some(v) = arg.split_once('=').map(|(_, v)| v.to_string()) {
                *i += 1;
                return Some(v);
            }
            if *i + 1 < argv.len() {
                *i += 2;
                Some(argv[*i - 1].clone())
            } else {
                log::error!("参数 {name} 缺少取值");
                *i += 1;
                None
            }
        };
        match arg.split('=').next().unwrap_or("") {
            "-h" | "--help" => {
                help = true;
                i += 1;
                continue;
            }
            "--physics" => {
                if let Some(v) = take_value("--physics", &mut i) {
                    match parse_bool(&v) {
                        Some(b) => cli.physics = Some(b),
                        None => log::error!("--physics 取值应为 on/off，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--motion-writeback" => {
                if let Some(v) = take_value("--motion-writeback", &mut i) {
                    match v.trim().to_ascii_lowercase().as_str() {
                        "script" | "host" => {
                            cli.motion_writeback = Some(v.trim().to_ascii_lowercase())
                        }
                        _ => log::error!("--motion-writeback 取值应为 script|host，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--motion-contact-rotation" => {
                if let Some((_, v)) = arg.split_once('=') {
                    match parse_bool(v) {
                        Some(b) => cli.motion_contact_rotation = Some(b),
                        None => {
                            log::error!("--motion-contact-rotation 取值应为 on/off，收到 `{v}`")
                        }
                    }
                    i += 1;
                } else if i + 1 < argv.len() && parse_bool(&argv[i + 1]).is_some() {
                    cli.motion_contact_rotation = parse_bool(&argv[i + 1]);
                    i += 2;
                } else {
                    cli.motion_contact_rotation = Some(true);
                    i += 1;
                }
                continue;
            }
            "--physics-backend" | "--backend" => {
                if let Some(v) = take_value("--physics-backend", &mut i) {
                    cli.backend = Some(v);
                }
                continue;
            }
            "--gravity" => {
                if let Some(v) = take_value("--gravity", &mut i) {
                    match parse_vec3(&v) {
                        Some(g) => cli.gravity = Some(g),
                        None => log::error!("--gravity 取值应为 x,y,z，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--ccd" => {
                if let Some(v) = take_value("--ccd", &mut i) {
                    match parse_bool(&v) {
                        Some(b) => cli.ccd = Some(b),
                        None => log::error!("--ccd 取值应为 on/off，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--ground" => {
                if let Some(v) = take_value("--ground", &mut i) {
                    match v.trim().parse::<f32>() {
                        Ok(y) => cli.ground = Some(y),
                        Err(_) => log::error!("--ground 取值应为数字，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--asset" => {
                if let Some(v) = take_value("--asset", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--asset 需要非空的模型路径");
                    } else {
                        cli.assets.push(PathBuf::from(v));
                    }
                }
                continue;
            }
            "--particle-effect" => {
                if let Some(v) = take_value("--particle-effect", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--particle-effect 需要非空路径");
                    } else {
                        cli.particle_effect = Some(PathBuf::from(v));
                    }
                }
                continue;
            }
            "--particle-node" => {
                if let Some(v) = take_value("--particle-node", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--particle-node 需要非空节点名");
                    } else {
                        cli.particle_node = Some(v);
                    }
                }
                continue;
            }
            "--particle-backend" => {
                if let Some(v) = take_value("--particle-backend", &mut i) {
                    cli.particle_backend = Some(v);
                } else {
                    cli.particle_backend = Some(String::new());
                }
                continue;
            }
            "--assets-root" => {
                if let Some(v) = take_value("--assets-root", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--assets-root 需要非空目录");
                    } else {
                        cli.assets_root = Some(PathBuf::from(v));
                    }
                }
                continue;
            }
            "--dump-asset" => {
                if let Some(v) = take_value("--dump-asset", &mut i) {
                    cli.dump_asset = Some(PathBuf::from(v));
                }
                continue;
            }
            "--save-scene" => {
                if let Some(v) = take_value("--save-scene", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--save-scene 需要非空输出路径");
                    } else {
                        cli.save_scene = Some(PathBuf::from(v));
                    }
                }
                continue;
            }
            "--dump-anim" => {
                if let Some(v) = take_value("--dump-anim", &mut i) {
                    cli.dump_anim = Some(PathBuf::from(v));
                }
                continue;
            }
            "--anim-clip" | "--clip" => {
                if let Some(v) = take_value("--anim-clip", &mut i) {
                    cli.anim_clip = Some(v);
                }
                continue;
            }
            "--show-bones" | "--bones" => {
                cli.show_bones = true;
                i += 1;
                continue;
            }
            "--run-seconds" | "--seconds" => {
                if let Some(v) = take_value("--run-seconds", &mut i) {
                    match v.trim().parse::<f32>() {
                        Ok(secs) if secs > 0.0 => cli.run_seconds = Some(secs),
                        _ => log::error!("--run-seconds 取值应为正数秒，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--quality-capture" => {
                let value = take_value("--quality-capture", &mut i).unwrap_or_default();
                cli.quality_capture = Some(PathBuf::from(value));
                continue;
            }
            "--quality-instances" => {
                cli.quality_instances = Some(
                    take_value("--quality-instances", &mut i)
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(0),
                );
                continue;
            }
            "--font" => {
                if let Some(v) = take_value("--font", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--font 需要非空的字体文件路径");
                    } else {
                        cli.fonts.push(PathBuf::from(v));
                    }
                }
                continue;
            }
            "--rpc-port" => {
                if let Some(v) = take_value("--rpc-port", &mut i) {
                    match v.trim().parse::<u16>() {
                        Ok(port) => cli.rpc_port = Some(port),
                        Err(_) => log::error!("--rpc-port 取值应为 0..65535，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--rpc-token" => {
                if let Some(v) = take_value("--rpc-token", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--rpc-token 需要非空令牌");
                    } else {
                        cli.rpc_token = Some(v);
                    }
                }
                continue;
            }
            "--rpc-max-per-frame" => {
                if let Some(v) = take_value("--rpc-max-per-frame", &mut i) {
                    match v.trim().parse::<usize>() {
                        Ok(n) if n > 0 => cli.rpc_max_per_frame = Some(n),
                        _ => log::error!("--rpc-max-per-frame 取值应为正整数，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--window-size" => {
                if let Some(v) = take_value("--window-size", &mut i) {
                    match parse_window_size(&v) {
                        Some(size) => cli.window_size = Some(size),
                        None => log::error!("--window-size 取值为 WxH（如 640x360），收到 `{v}`"),
                    }
                }
                continue;
            }
            "--capture-frame" => {
                if let Some(v) = take_value("--capture-frame", &mut i) {
                    if v.trim().is_empty() {
                        log::error!("--capture-frame 需要非空的 PNG 路径");
                    } else {
                        cli.capture_frame = Some(PathBuf::from(v));
                    }
                }
                continue;
            }
            "--capture-after" => {
                if let Some(v) = take_value("--capture-after", &mut i) {
                    match v.trim().parse::<u32>() {
                        Ok(n) if n > 0 => cli.capture_after = Some(n),
                        _ => log::error!("--capture-after 取值应为正整数帧，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--headless-frames" => {
                if let Some(v) = take_value("--headless-frames", &mut i) {
                    match v.trim().parse::<u64>() {
                        Ok(n) if n > 0 => cli.headless_frames = Some(n),
                        _ => log::error!("--headless-frames 取值应为正整数帧，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--fixed-dt" => {
                if let Some(v) = take_value("--fixed-dt", &mut i) {
                    match v.trim().parse::<f32>() {
                        Ok(x) if x > 0.0 => cli.fixed_dt = Some(x),
                        _ => log::error!("--fixed-dt 取值应为正数秒，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--preview-stream" => {
                cli.preview_stream = true;
                i += 1;
                continue;
            }
            "--preview-port" => {
                if let Some(v) = take_value("--preview-port", &mut i) {
                    match v.trim().parse::<u16>() {
                        Ok(port) if port > 0 => cli.preview_port = Some(port),
                        _ => log::error!("--preview-port 取值应为 1..65535，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--preview-fps" => {
                if let Some(v) = take_value("--preview-fps", &mut i) {
                    match v.trim().parse::<u32>() {
                        Ok(n) if n > 0 => cli.preview_fps = Some(n),
                        _ => log::error!("--preview-fps 取值应为正整数帧率，收到 `{v}`"),
                    }
                }
                continue;
            }
            "--time-scale" => {
                if let Some(v) = take_value("--time-scale", &mut i) {
                    match v.trim().parse::<f32>() {
                        Ok(x) if x > 0.0 => cli.time_scale = Some(x),
                        _ => log::error!(
                            "--time-scale 取值应为正数（0.25 = 四分之一速），收到 `{v}`"
                        ),
                    }
                }
                continue;
            }
            other if other.starts_with("--") => {
                log::warn!("未知选项 `{arg}`，已忽略（--help 查看用法）");
                i += 1;
                continue;
            }
            _ => {}
        }
        positional.push(arg);
        i += 1;
    }

    let scene_path = positional
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("assets/scene.json"));
    let script_path = positional
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("scripts/main.rhai"));

    Parsed {
        root,
        scene_path,
        script_path,
        cli,
        help,
    }
}

/// 解析 `--window-size WxH`：分隔符接受 `x` / `X` / `*`，两边必须是正数。
///
/// 宽高都要求 ≥1：0 尺寸的窗口在部分后端会创建失败或拍到空图，
/// 与其让回归用例拿到一张 0 字节的 PNG，不如在命令行就拒掉这个取值。
fn parse_window_size(raw: &str) -> Option<(u32, u32)> {
    let text = raw.trim();
    let (width, height) = text
        .split_once(['x', 'X', '*'])
        .map(|(w, h)| (w.trim(), h.trim()))?;
    let width = width.parse::<u32>().ok()?;
    let height = height.parse::<u32>().ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// 跑「不需要窗口」的工具路径：`--dump-asset` / `--dump-anim` / `--save-scene`。
///
/// 返回 `Some(code)` 表示这条路径已经走完、调用方应当直接以该退出码结束；
/// `None` 表示没有这类选项，继续走窗口 / headless 流程。
pub fn run_offscreen_tools(parsed: &Parsed) -> Option<i32> {
    let cli = &parsed.cli;
    if cli.quality_capture.is_some()
        && (cli.dump_asset.is_some() || cli.dump_anim.is_some() || cli.save_scene.is_some())
    {
        eprintln!("--quality-capture cannot be used with offscreen tools");
        return Some(1);
    }

    // --dump-asset：无窗口路径，导入后打印报告直接退出
    if let Some(path) = cli.dump_asset.clone() {
        log::info!("资产导入: {}", path.display());
        return Some(match r3e_asset::dump_asset(&path) {
            Ok(report) => {
                println!("{report}");
                0
            }
            Err(e) => {
                eprintln!("资产导入失败: {e}");
                1
            }
        });
    }

    // --dump-anim：P3 数值验收，打印轨道采样表后退出
    if let Some(path) = cli.dump_anim.clone() {
        return Some(match dump_anim(&path, cli.anim_clip.as_deref()) {
            Ok(report) => {
                println!("{report}");
                0
            }
            Err(e) => {
                eprintln!("动画导入失败: {e}");
                1
            }
        });
    }

    // --save-scene：无窗口路径，读入场景后规范化保存直接退出
    if let Some(out) = cli.save_scene.clone() {
        return Some(match save_scene_file(&parsed.scene_path, &out) {
            Ok((nodes, bytes)) => {
                println!(
                    "场景已保存: {}（物件 {nodes} 个，{bytes} 字节）",
                    out.display()
                );
                0
            }
            Err(e) => {
                eprintln!("场景保存失败: {e}");
                1
            }
        });
    }

    None
}

/// 打印用法。
pub fn print_usage() {
    print!("{USAGE}");
}

/// 只是为了让 `Path` 在签名里可用（`run_offscreen_tools` 的调用方常已持有 `&Path`）。
#[allow(dead_code)]
fn _path_marker(_p: &Path) {}

#[cfg(test)]
mod tests {
    use super::{parse, parse_window_size};
    use std::path::PathBuf;

    #[test]
    fn quality_capture_accepts_both_forms_and_preserves_missing_value() {
        for args in [
            vec!["--quality-capture".to_owned(), "capture.csv".to_owned()],
            vec!["--quality-capture=capture.csv".to_owned()],
        ] {
            assert_eq!(
                parse(args, PathBuf::from(".")).cli.quality_capture,
                Some(PathBuf::from("capture.csv"))
            );
        }
        assert_eq!(
            parse(vec!["--quality-capture".into()], PathBuf::from("."))
                .cli
                .quality_capture,
            Some(PathBuf::new())
        );
    }
    #[test]
    fn particle_backend_accepts_both_forms_and_rejects_missing_value_at_startup() {
        for args in [
            vec!["--particle-backend".to_owned(), "wgpu".to_owned()],
            vec!["--particle-backend=wgpu".to_owned()],
        ] {
            assert_eq!(
                parse(args, PathBuf::from("."))
                    .cli
                    .particle_backend
                    .as_deref(),
                Some("wgpu")
            );
        }
        assert_eq!(
            parse(vec!["--particle-backend".into()], PathBuf::from("."))
                .cli
                .particle_backend
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn window_size_accepts_common_separators() {
        assert_eq!(parse_window_size("640x360"), Some((640, 360)));
        assert_eq!(parse_window_size(" 640 X 360 "), Some((640, 360)));
        assert_eq!(parse_window_size("1920*1080"), Some((1920, 1080)));
    }

    #[test]
    fn window_size_rejects_zero_and_garbage() {
        assert_eq!(parse_window_size("0x360"), None);
        assert_eq!(parse_window_size("640x"), None);
        assert_eq!(parse_window_size("640"), None);
        assert_eq!(parse_window_size("axb"), None);
        assert_eq!(parse_window_size(""), None);
    }
}
