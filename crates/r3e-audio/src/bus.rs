//! 音频总线：音乐 / 音效 / 界面 / 语音四条分路音量。
//!
//! 有效音量 = 单条音量 × 总音量 × 所在总线音量 × 空间化增益；任何一路改动都会逐条重算下发。

use crate::{sanitize_volume, Audio};

/// 音频总线（声音分类）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioBus {
    /// 背景音乐 / 视频原声。
    Bgm,
    /// 游戏内音效。
    Sfx,
    /// 界面点击 / 菜单提示音。
    Ui,
    /// 语音 / 对白。
    Voice,
}

impl AudioBus {
    /// 全部总线（按固定顺序）。
    pub const ALL: [AudioBus; 4] = [AudioBus::Bgm, AudioBus::Sfx, AudioBus::Ui, AudioBus::Voice];

    /// 名字 → 总线（大小写不敏感，带常见别名）；认不出返回 `None`。
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "bgm" | "music" | "bgs" => Some(AudioBus::Bgm),
            "sfx" | "sound" | "effect" | "effects" => Some(AudioBus::Sfx),
            "ui" | "interface" | "menu" => Some(AudioBus::Ui),
            "voice" | "dialog" | "dialogue" | "speech" => Some(AudioBus::Voice),
            _ => None,
        }
    }

    /// 规范名（脚本 API / 配置文件）。
    pub fn name(self) -> &'static str {
        match self {
            AudioBus::Bgm => "bgm",
            AudioBus::Sfx => "sfx",
            AudioBus::Ui => "ui",
            AudioBus::Voice => "voice",
        }
    }

    /// 中文标签（设置页 / 状态行）。
    pub fn label(self) -> &'static str {
        match self {
            AudioBus::Bgm => "音乐",
            AudioBus::Sfx => "音效",
            AudioBus::Ui => "界面",
            AudioBus::Voice => "语音",
        }
    }

    fn index(self) -> usize {
        match self {
            AudioBus::Bgm => 0,
            AudioBus::Sfx => 1,
            AudioBus::Ui => 2,
            AudioBus::Voice => 3,
        }
    }
}

/// 四条总线的音量表（0.0–1.0）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BusMix {
    gains: [f32; 4],
}

impl Default for BusMix {
    fn default() -> Self {
        Self { gains: [1.0; 4] }
    }
}

impl BusMix {
    /// 取某路总线音量。
    pub fn gain(&self, bus: AudioBus) -> f32 {
        self.gains[bus.index()]
    }

    /// 设置某路总线音量（走统一清洗规则）。
    pub fn set(&mut self, bus: AudioBus, volume: f32) {
        self.gains[bus.index()] = sanitize_volume(volume);
    }

    /// 一行摘要（状态行用）。
    pub fn brief(&self) -> String {
        AudioBus::ALL
            .iter()
            .map(|b| format!("{} {:.2}", b.name(), self.gain(*b)))
            .collect::<Vec<_>>()
            .join(" / ")
    }
}

impl Audio {
    /// 某路总线的当前音量；未知总线名返回 `None`。
    pub fn bus_volume(&self, bus: &str) -> Option<f32> {
        let bus = AudioBus::parse(bus)?;
        Some(self.buses.gain(bus))
    }

    /// 改某路总线音量：立即重算该总线在播实例的有效音量并下发。
    pub fn set_bus_volume(&mut self, bus: &str, volume: f32) -> bool {
        let Some(bus) = AudioBus::parse(bus) else {
            self.note_error(format!(
                "未知音频总线 `{bus}`（可选 bgm / sfx / ui / voice）"
            ));
            return false;
        };
        let volume = sanitize_volume(volume);
        self.buses.set(bus, volume);
        let master = self.master;
        let gain = self.buses.gain(bus);
        let headroom = self.mix_headroom();
        let entries: Vec<(String, f32)> = self
            .sounds
            .iter()
            .filter(|(_, meta)| meta.bus == bus)
            .map(|(key, meta)| (key.clone(), meta.volume))
            .collect();
        for (key, volume) in entries {
            let effective = volume * master * gain * self.spatial_gain_of(&key) * headroom;
            self.backend.set_volume(&key, effective);
        }
        true
    }
}
