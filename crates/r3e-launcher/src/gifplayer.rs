//! 界面内 GIF 逐帧播放。
//!
//! 为什么不直接调系统程序打开：预览产物是一串 GIF，肉眼要在「同一窗口里切换模型 /
//! 对比参数」时反复看图，跳出窗口会打断对比节奏。这里把 GIF 解码成纹理序列，
//! 按每帧自带的延时定时换图——就是播放器该有的最小形态，不引第三方播放器。

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

use eframe::egui::{
    self, Color32, ColorImage, Context, Pos2, Rect, Sense, TextureHandle, TextureOptions,
};
use image::AnimationDecoder;

/// 帧数上限：GIF 帧是 640×360（约 0.9 MB/帧纹理），64 帧 ≈ 57 MB，够看一个动画周期。
/// 超出的部分丢弃并在界面上注明，避免一个畸形 GIF 把显存吃光。
const MAX_FRAMES: usize = 64;

struct GifFrame {
    texture: TextureHandle,
    /// 本帧显示时长（秒）。
    delay: f32,
}

/// 解码结果的一帧：像素 + 显示时长。与纹理解耦，便于脱离 GPU 测试解码逻辑。
pub struct DecodedFrame {
    pub image: image::RgbaImage,
    pub delay: f32,
}

/// 把 GIF 解码成帧序列；`truncated` 表示因超过 [`MAX_FRAMES`] 被截断。
pub fn decode_frames(path: &Path) -> Result<(Vec<DecodedFrame>, bool), String> {
    let file =
        File::open(path).map_err(|error| format!("打开 GIF {} 失败：{error}", path.display()))?;
    let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))
        .map_err(|error| format!("解码 GIF {} 失败：{error}", path.display()))?;
    let mut frames = Vec::new();
    let mut truncated = false;
    for (index, frame) in decoder.into_frames().enumerate() {
        if index >= MAX_FRAMES {
            truncated = true;
            break;
        }
        let frame = frame.map_err(|error| format!("读取 GIF 第 {index} 帧失败：{error}"))?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay_ms = if denominator == 0 {
            0.0
        } else {
            numerator as f32 / denominator as f32
        };
        frames.push(DecodedFrame {
            image: frame.into_buffer(),
            // 部分导出器把延时写成 0，直接照搬会让动画闪得看不清，按 10 fps 兜底。
            delay: (delay_ms / 1000.0).max(0.1),
        });
    }
    if frames.is_empty() {
        return Err(format!("GIF {} 没有可播放的帧", path.display()));
    }
    Ok((frames, truncated))
}

pub struct GifPlayer {
    frames: Vec<GifFrame>,
    index: usize,
    /// 当前帧已显示时长（秒）。
    elapsed: f32,
    pub playing: bool,
    truncated: bool,
}

impl GifPlayer {
    pub fn load(context: &Context, path: &Path) -> Result<Self, String> {
        let (decoded, truncated) = decode_frames(path)?;
        let frames = decoded
            .into_iter()
            .enumerate()
            .map(|(index, frame)| {
                let size = [frame.image.width() as usize, frame.image.height() as usize];
                let image = ColorImage::from_rgba_unmultiplied(size, frame.image.as_raw());
                GifFrame {
                    texture: context.load_texture(
                        format!("{}#{index}", path.to_string_lossy()),
                        image,
                        TextureOptions::LINEAR,
                    ),
                    delay: frame.delay,
                }
            })
            .collect();
        Ok(Self {
            frames,
            index: 0,
            elapsed: 0.0,
            playing: true,
            truncated,
        })
    }

    /// 按经过时间推进帧；返回是否还需要继续请求重绘（播放中就要）。
    fn advance(&mut self, delta: f32) -> bool {
        if !self.playing || self.frames.len() < 2 {
            return false;
        }
        self.elapsed += delta.max(0.0);
        while self.elapsed >= self.frames[self.index].delay {
            self.elapsed -= self.frames[self.index].delay;
            self.index = (self.index + 1) % self.frames.len();
        }
        true
    }

    pub fn show(&mut self, ui: &mut egui::Ui, height: f32) {
        let delta = ui.input(|input| input.stable_dt);
        let playing = self.advance(delta);
        let current_delay = self.frames[self.index].delay;

        ui.horizontal(|ui| {
            let label = if self.playing { "暂停" } else { "播放" };
            if ui.button(label).clicked() {
                self.playing = !self.playing;
            }
            if ui.button("上一帧").clicked() {
                self.playing = false;
                self.index = (self.index + self.frames.len() - 1) % self.frames.len();
                self.elapsed = 0.0;
            }
            if ui.button("下一帧").clicked() {
                self.playing = false;
                self.index = (self.index + 1) % self.frames.len();
                self.elapsed = 0.0;
            }
            ui.label(format!(
                "帧 {}/{}（{:.0} ms）",
                self.index + 1,
                self.frames.len(),
                current_delay * 1000.0
            ));
            if self.truncated {
                ui.colored_label(
                    Color32::YELLOW,
                    format!("超过 {MAX_FRAMES} 帧，只播放前 {MAX_FRAMES} 帧"),
                );
            }
        });

        let size = egui::vec2(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, 4.0, Color32::from_gray(20));
        let texture = &self.frames[self.index].texture;
        let texture_size = texture.resolution_vec2();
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

        if playing {
            // 下一帧到点再叫醒界面，避免空转烧 CPU。
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f32(current_delay.max(0.016)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// 三帧 GIF：解码后帧数与每帧延时都要如实还原（延时不还原，播放节奏就全错）。
    #[test]
    fn decodes_frame_count_and_delay() {
        let directory = std::env::temp_dir().join("r3e_launcher_gif_decode");
        let _ = fs::create_dir_all(&directory);
        let path = directory.join("three_frames.gif");
        {
            let file = File::create(&path).expect("建测试 GIF 失败");
            let mut encoder = image::codecs::gif::GifEncoder::new(file);
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .expect("设置循环失败");
            for shade in [0u8, 80, 160] {
                let frame = image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        frame,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(100, 1),
                    ))
                    .expect("写入测试帧失败");
            }
        }
        let (frames, truncated) = decode_frames(&path).expect("解码测试 GIF 失败");
        assert_eq!(frames.len(), 3, "帧数应与写入一致");
        assert!(!truncated, "三帧不该触发截断");
        for frame in &frames {
            assert!(
                (frame.delay - 0.1).abs() < 0.01,
                "延时应为 100 ms，实际 {}",
                frame.delay
            );
            assert_eq!(frame.image.dimensions(), (8, 8));
        }
        let _ = fs::remove_file(&path);
    }

    /// 缺文件必须是明确的错误串，而不是空帧列表（否则界面会显示空白预览）。
    #[test]
    fn missing_file_is_an_error() {
        let path = std::env::temp_dir().join("r3e_launcher_gif_not_exists.gif");
        let _ = fs::remove_file(&path);
        assert!(decode_frames(&path).is_err());
    }
}
