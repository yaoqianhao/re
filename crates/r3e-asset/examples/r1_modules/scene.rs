//! 场景 JSON 模板与 GIF 序列帧抓取（R1 抓帧脚本的一部分）。
//!
//! 单独成文件的原因：`r1_capture.rs` 已到 800 行上限，而这两段是「把参数拼成场景」
//! 与「12 帧 → 合成 → 清理」，与模型遍历 / 清单写入没有耦合。
//!
//! `capture_one_gif` 由调用方传入 `run`（跑一次 r3e 的命令执行器）与 `fixed_dt`，
//! 因此本模块不依赖主程序里的进程启动代码与常量。

use std::fs;
use std::path::Path;

use crate::camera_up;
use crate::r1_media::{frame_has_content, make_gif, GIF_DELAY_MS, GIF_FRAMES};

/// 跑一次 r3e 的命令执行器（与主程序的 `run_r3e` 同签名）。
///
/// 传进来而不是在本模块里启动进程：主程序那边有「临时日志 + 超时 + 兜底重试」的
/// 一整套，本模块只关心「序列帧怎么排」。
pub(crate) type Runner<'a> = dyn Fn(&[&str], u64) -> Result<String, String> + 'a;

// 抓帧脚本的模板参数就是这一组，拆结构体只会让两个调用点更长。
#[allow(clippy::too_many_arguments)]
pub(crate) fn scene_json(
    model: &str,
    asset_rel: &str,
    cam: [f32; 7],
    center: [f32; 3],
    scale: f32,
    skinned: bool,
    anim_time: Option<f32>,
    asset_lit: bool,
    // 片段名（大小写不敏感）：写进 `assets[].anim.clip`。
    //
    // morph 资产一个文件里有多条权重片段（`MorphStressTest` 三条），参考实现是
    // **按片段选择播放**（官方截图也是每条片段一个 GIF）。不选的话三条同时写同一组
    // 权重、后写者胜，画面对不上任何一条官方 GIF。
    clip: Option<&str>,
    // 启动器预览用：`postfx` 段的 JSON 对象文本（`{"tonemap":"aces",...}`）。
    // `None` 时模板逐字节不变，回归口径不受影响。
    postfx: Option<&str>,
) -> String {
    let f = |v: f32| format!("{v:.6}");
    // 阶段 A4：用场景 assets 段整体归一化 + spawn 全部网格。
    // 相机基于归一化后的 AABB（最大边=1），避免极小/极大尺度模型被裁剪。
    let asset_abs = std::fs::canonicalize(asset_rel)
        .map(|p| {
            // Windows canonicalize 返回 \\?\ 长路径前缀；r3e 的资产路径解析不认它，
            // 会导致 mesh provider 用不同 asset id、材质查找回退默认（emissive 全丢）。
            let s = p.to_string_lossy().replace('\\', "/");
            s.strip_prefix("//?/").unwrap_or(&s).to_string()
        })
        .unwrap_or_else(|_| asset_rel.to_string());
    // GIF 抓帧用 anim.time 直接跳相位并冻结（play=false）：
    // 每帧独立场景、固定 capture-after 3，避免长动画逐帧推进导致的巨量渲染。
    let anim = anim_time
        .map(|t| {
            let clip_field = clip
                .map(|c| {
                    format!(
                        r#", "clip": "{}""#,
                        c.replace('\\', "\\\\").replace('"', "\\\"")
                    )
                })
                .unwrap_or_default();
            format!(
                r#", "anim": {{ "time": {}, "play": false{clip_field} }}"#,
                f(t)
            )
        })
        .unwrap_or_default();
    let assets = format!(
        r#"{{ "path": "{asset_abs}", "scale": [{}, {}, {}], "position": [{}, {}, {}], "spawn": true{anim} }}"#,
        f(scale),
        f(scale),
        f(scale),
        f(-center[0] * scale),
        f(-center[1] * scale),
        f(-center[2] * scale),
    );
    // 资产自带 `KHR_lights_punctual` 灯时改用「只吃自带灯」口径：
    //   主光强度 0、ambient 0（否则模板的平行光/环境常数会叠在点光上）；
    //   environment 三色天空全 0 但保留 intensity=1 —— 它同时是 IBL 开关位
    //   （env_horizon.w > 0.5 才走 IBL 分支，天空置 0 则 IBL 贡献为 0，等价参考的
    //   「无环境贴图、只有 punctual 灯」）；背景压暗为近黑，避免天空占色。
    // 缺省分支（资产无灯）逐字节保持原样。
    let (light_line, env_line, bg_line) = if asset_lit {
        (
            r#""direction": [0, -1, 0], "color": [0, 0, 0], "intensity": 0.0, "ambient": [0, 0, 0]"#,
            r#"{"skyZenith": [0,0,0], "skyHorizon": [0,0,0], "ground": [0,0,0], "intensity": 1.0}"#,
            "[0.02, 0.025, 0.035, 1.0]",
        )
    } else {
        (
            r#""direction": [0.3, 1.0, 0.4], "color": [1.0, 0.97, 0.94], "intensity": 1.5, "ambient": [0.3, 0.3, 0.34]"#,
            r#"{"skyZenith": [0.35,0.45,0.65], "skyHorizon": [0.6,0.62,0.68], "ground": [0.2,0.18,0.16], "intensity": 1.0}"#,
            "[0.08, 0.1, 0.15, 1.0]",
        )
    };
    let postfx_line = postfx
        .map(|p| format!(r#", "postfx": {p}"#))
        .unwrap_or_default();
    format!(
        r#"{{
 "name": "R1 {model}",
 "camera": {{ "position": [{}, {}, {}], "target": [{}, {}, {}], "fov": {}, "up": {} }},
 "light": {{ {light_line} }},
 "environment": {env_line},
 "background": {bg_line},
 "assets": [{assets}],
 "objects": []{postfx_line}
}}"#,
        f(cam[0]),
        f(cam[1]),
        f(cam[2]),
        f(cam[3]),
        f(cam[4]),
        f(cam[5]),
        f(cam[6]),
        camera_up(cam, skinned),
    )
}

/// 抓 12 帧序列图并合成一张 GIF；`clip` 非空时写进 `assets[].anim.clip` 选片段。
///
/// 从 `capture_variant` 里拆出的唯一理由：morph 资产要**逐片段**出多张 GIF，
/// 而「12 帧 → 合成 → 清理」这段序列帧逻辑不能复制两份。
/// `frame_label` 既是序列帧文件名前缀，也是场景 `name`，因此单片段资产的
/// 产物与拆分前逐字节一致。
#[allow(clippy::too_many_arguments)]
pub(crate) fn capture_one_gif(
    frames_dir: &Path,
    frame_label: &str,
    gif_path: &Path,
    asset_arg: &str,
    cam: [f32; 7],
    center: [f32; 3],
    scale: f32,
    skinned: bool,
    lit: bool,
    duration: Option<f32>,
    clip: Option<&str>,
    run: &Runner<'_>,
    fixed_dt: f32,
    // 同 `scene_json` 的 `postfx`：启动器预览的开关要同时作用于 GIF 帧。
    postfx: Option<&str>,
) -> Result<(), String> {
    // 每帧用 anim.time 直接跳到目标相位并冻结（play=false），固定抓第 3 帧。
    // 不再逐帧推进到越来越大的 after —— 那是全量 17→41 分钟的根源。
    let delay_ms = duration
        .map(|d| ((d / GIF_FRAMES as f32) * 1000.0).round() as u32)
        .unwrap_or(GIF_DELAY_MS);
    let mut outcome = Ok(());
    for i in 0..GIF_FRAMES {
        let frame = frames_dir.join(format!("{frame_label}_{i:03}.png"));
        let _ = fs::remove_file(&frame);
        // 每帧都写一份独立场景：有时长按周期等分相位，无时长退回首帧。
        let t = duration.map_or(0.0, |d| d * i as f32 / GIF_FRAMES as f32);
        let p = frames_dir.join(format!("_scene_gif_{frame_label}_{i:03}.json"));
        if let Err(e) = fs::write(
            &p,
            scene_json(
                frame_label,
                asset_arg,
                cam,
                center,
                scale,
                skinned,
                Some(t),
                lit,
                clip,
                postfx,
            ),
        ) {
            outcome = Err(format!("写场景失败: {e}"));
            break;
        }
        let scene_for_frame = p.to_string_lossy().into_owned();
        let r = run(
            &[
                &scene_for_frame,
                "assets/quality/stage3/pbr_noop.rhai",
                "--window-size",
                "640x360",
                "--capture-frame",
                &frame.to_string_lossy(),
                "--capture-after",
                "3",
                "--fixed-dt",
                &format!("{fixed_dt:.8}"),
            ],
            120,
        );
        // GIF 帧是 640x360（静态图 1280x720），同样按像素判空白。
        let frame_ok = frame.is_file() && frame_has_content(&frame);
        if r.is_err() || !frame_ok {
            outcome = Err(format!("GIF 帧 {i} 失败: {r:?} frame_ok={frame_ok}"));
            break;
        }
    }
    if outcome.is_ok() {
        if let Err(e) = make_gif(frames_dir, frame_label, gif_path, delay_ms) {
            outcome = Err(format!("GIF 合成失败: {e}"));
        }
    }
    // 清理序列帧与逐帧场景（不入库）。失败路径同样清理：留着残帧会让下一轮
    // 「帧文件已存在」的判定失真。
    for i in 0..GIF_FRAMES {
        let _ = fs::remove_file(frames_dir.join(format!("{frame_label}_{i:03}.png")));
        let _ = fs::remove_file(frames_dir.join(format!("_scene_gif_{frame_label}_{i:03}.json")));
    }
    outcome
}
