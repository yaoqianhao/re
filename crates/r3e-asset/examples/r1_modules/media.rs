//! R1 抓图的媒体侧工具：GIF 合成、资产是否含动画、官方是否给了 GIF、
//! 以及「这一帧到底有没有内容」的像素判据。
//!
//! 从 `r1_capture.rs` 拆出以控制主文件行数（`lint-size` 上限 800 行）。
//! 这里全是无状态的纯函数，只依赖 `image` 与文件系统。

use std::fs;
use std::path::Path;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame};

/// GIF 帧数：整周期等分 12 帧。
pub(crate) const GIF_FRAMES: u32 = 12;
/// 拿不到动画时长时的兜底帧间延时。
pub(crate) const GIF_DELAY_MS: u32 = 100;

/// 截图「有内容」判定：拿四角当背景色，统计明显偏离背景的像素占比。
///
/// 早先用 PNG 字节数（>25KB）当空白判据，对内容少的模型会误判：`UnlitTest`
/// 只有 24 个不发光小球，1280×720 的 PNG 压缩后 23KB，被判成「空白」，
/// 于是明明抓帧成功却记为失败。改成直接看像素后，空白图命中率是 0，
/// 稀疏内容只要占 0.15% 就不会被误杀。
pub(crate) fn frame_has_content(png: &Path) -> bool {
    let Ok(img) = image::open(png) else {
        return false;
    };
    let img = img.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return false;
    }
    // 四角差异大 ⇒ 画面没有纯色背景（模型铺满视图），直接算有内容。
    let c0 = img.get_pixel(0, 0);
    let c1 = img.get_pixel(w - 1, h - 1);
    let corner_delta: u32 = (0..3).map(|k| c0[k].abs_diff(c1[k]) as u32).sum();
    if corner_delta > 36 {
        return true;
    }
    let mut bg = [0u32; 3];
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        let p = img.get_pixel(x, y);
        for k in 0..3 {
            bg[k] += p[k] as u32;
        }
    }
    let bg = bg.map(|v| v / 4);
    let mut hit = 0usize;
    let mut total = 0usize;
    // 隔像素抽样：判「有没有内容」不需要全量，速度更关键。
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let p = img.get_pixel(x, y);
            let d: i32 = (0..3).map(|k| (p[k] as i32 - bg[k] as i32).abs()).sum();
            if d > 24 {
                hit += 1;
            }
            total += 1;
        }
    }
    total > 0 && (hit as f32) / (total as f32) > 0.0015
}

/// 资产里是否声明了 `animations`。
///
/// GLB 只扫前 512KB 的 JSON chunk（动画表一定在头部）；glTF 直接按文本找。
pub(crate) fn has_animations(asset: &Path) -> bool {
    let Ok(bytes) = fs::read(asset) else {
        return false;
    };
    if asset.extension().and_then(|e| e.to_str()) == Some("glb") {
        // GLB JSON chunk 在 header(12) + chunk header(8) 之后
        if bytes.len() < 20 {
            return false;
        }
        let n = (bytes.len() - 20).min(512 * 1024);
        let chunk = &bytes[20..20 + n];
        return chunk.windows(12).any(|w| w == b"\"animations\"");
    }
    let text = String::from_utf8_lossy(&bytes);
    text.contains("\"animations\"")
}

/// 资产里是否带 `KHR_lights_punctual` 灯。
///
/// 与 [`has_animations`] 同样的轻量扫法：GLB 只看开头 512KB 的 JSON chunk，glTF 按文本找。
/// 命中的模型在 R1 抓图里要改用「只吃资产自带灯」的口径——否则模板的平行光 + 解析天空
/// 会把点光测试面板整个洗成同色（PointLightIntensityTest 全片浅绿的根因）。
pub(crate) fn has_punctual_lights(asset: &Path) -> bool {
    let Ok(bytes) = fs::read(asset) else {
        return false;
    };
    if asset.extension().and_then(|e| e.to_str()) == Some("glb") {
        if bytes.len() < 20 {
            return false;
        }
        let n = (bytes.len() - 20).min(512 * 1024);
        let chunk = &bytes[20..20 + n];
        return chunk
            .windows(b"KHR_lights_punctual".len())
            .any(|w| w == b"KHR_lights_punctual");
    }
    let text = String::from_utf8_lossy(&bytes);
    text.contains("KHR_lights_punctual")
}

/// 官方样例本身是否给了 GIF。
///
/// 先看 `metadata.json` 的 `screenshot` 后缀；有些模型 metadata 指向 jpg，
/// 但官方在 `screenshot/` 另放了动画 GIF（如 `PotOfCoalsAnimationPointer.gif`）。
/// 调用处必须同时用 [`has_animations`] 守卫，否则静态模型附带的动图会被误判。
pub(crate) fn official_is_gif(model_dir: &Path) -> bool {
    let path = model_dir.join("metadata.json");
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let metadata_gif = v
        .get("screenshot")
        .and_then(|s| s.as_str())
        .map(|s| s.to_ascii_lowercase().ends_with(".gif"))
        .unwrap_or(false);
    if metadata_gif {
        return true;
    }
    fs::read_dir(model_dir.join("screenshot"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.path()
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("gif"))
        })
}

/// 把 `{label}_{i:03}.png` 序列帧合成 GIF（缩到 640×360 控制体积）。
pub(crate) fn make_gif(
    frames_dir: &Path,
    label: &str,
    out: &Path,
    delay_ms: u32,
) -> Result<(), String> {
    let mut frames: Vec<image::RgbaImage> = Vec::new();
    for i in 0..GIF_FRAMES {
        let p = frames_dir.join(format!("{label}_{i:03}.png"));
        let img = image::open(&p)
            .map_err(|e| format!("读序列帧失败 {}: {e}", p.display()))?
            .to_rgba8();
        // GIF 通常 256 色，缩放到 640×360 控制体积
        frames.push(image::imageops::resize(
            &img,
            640,
            360,
            image::imageops::FilterType::Lanczos3,
        ));
    }
    let file = fs::File::create(out).map_err(|e| format!("创建 GIF 失败: {e}"))?;
    let mut enc = GifEncoder::new_with_speed(file, 10);
    let _ = enc.set_repeat(Repeat::Infinite);
    for frame in &frames {
        let delay = Delay::from_numer_denom_ms(delay_ms, 1);
        let f = Frame::from_parts(frame.clone(), 0, 0, delay);
        enc.encode_frame(f)
            .map_err(|e| format!("GIF 编码失败: {e}"))?;
    }
    Ok(())
}
