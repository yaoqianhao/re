//! 音频设置持久化：`_ref/audio_settings.json`（缺失 / 损坏时回退默认值）。
//!
//! 不引入 serde 依赖：写入固定结构 JSON，读取用键名定位的宽容解析（认不出的字段忽略）。

use std::path::{Path, PathBuf};

use crate::bus::{AudioBus, BusMix};
use crate::profile::SoundProfile;
use crate::Audio;

/// 落盘音频配置（与 `Audio` 当前状态一一对应）。
#[derive(Debug, Clone, PartialEq)]
pub struct AudioConfig {
    pub enabled: bool,
    pub master: f32,
    pub profile: SoundProfile,
    pub buses: BusMix,
    pub spatial_enabled: bool,
    /// HRTF 选择：`builtin` / `demo` / 自定义清单或目录路径。
    pub hrtf: String,
    /// 全局反射强度倍率（0..=1）。
    pub reflection_gain: f32,
    /// 几何声学探针开关。
    pub probe_enabled: bool,
    /// 声学能量可视化开关（P9）。
    pub energy_viz: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            master: 1.0,
            profile: SoundProfile::Standard,
            buses: BusMix::default(),
            spatial_enabled: true,
            hrtf: "demo".to_string(),
            reflection_gain: 1.0,
            probe_enabled: true,
            energy_viz: false,
        }
    }
}

impl AudioConfig {
    /// 序列化成稳定格式的 JSON 文本。
    pub fn to_json(&self) -> String {
        let buses = AudioBus::ALL
            .iter()
            .map(|b| format!("    \"{}\": {:.4}", b.name(), self.buses.gain(*b)))
            .collect::<Vec<_>>()
            .join(",\n");
        let hrtf = self.hrtf.replace('\\', "/").replace('"', "");
        format!(
            "{{\n  \"enabled\": {},\n  \"master\": {:.4},\n  \"profile\": \"{}\",\n  \"spatial_enabled\": {},\n  \"hrtf\": \"{}\",\n  \"reflection_gain\": {:.4},\n  \"probe_enabled\": {},\n  \"energy_viz\": {},\n  \"buses\": {{\n{}\n  }}\n}}\n",
            self.enabled,
            self.master,
            self.profile.name(),
            self.spatial_enabled,
            hrtf,
            self.reflection_gain,
            self.probe_enabled,
            self.energy_viz,
            buses
        )
    }

    /// 宽容解析：缺字段 / 非法值逐项回退默认值。
    pub fn from_json(text: &str) -> Self {
        let mut cfg = Self::default();
        if let Some(v) = find_bool(text, "enabled") {
            cfg.enabled = v;
        }
        if let Some(v) = find_number(text, "master") {
            cfg.master = v;
        }
        if let Some(v) = find_string(text, "profile") {
            if let Some(p) = SoundProfile::parse(&v) {
                cfg.profile = p;
            }
        }
        if let Some(v) = find_bool(text, "spatial_enabled") {
            cfg.spatial_enabled = v;
        }
        if let Some(v) = find_string(text, "hrtf") {
            if !v.is_empty() {
                cfg.hrtf = v;
            }
        }
        if let Some(v) = find_number(text, "reflection_gain") {
            cfg.reflection_gain = v.clamp(0.0, 1.0);
        }
        if let Some(v) = find_bool(text, "probe_enabled") {
            cfg.probe_enabled = v;
        }
        if let Some(v) = find_bool(text, "energy_viz") {
            cfg.energy_viz = v;
        }
        for bus in AudioBus::ALL {
            if let Some(v) = find_number(text, bus.name()) {
                cfg.buses.set(bus, v);
            }
        }
        cfg
    }
}

/// 默认配置文件路径（相对工作目录）。
pub fn default_config_path() -> PathBuf {
    PathBuf::from("_ref").join("audio_settings.json")
}

impl Audio {
    /// 当前音频配置快照。
    pub fn config(&self) -> AudioConfig {
        let mut buses = BusMix::default();
        for bus in AudioBus::ALL {
            buses.set(bus, self.buses.gain(bus));
        }
        AudioConfig {
            enabled: self.enabled,
            master: self.master,
            profile: self.profile(),
            buses,
            spatial_enabled: self.spatial_enabled,
            hrtf: self.hrtf_choice.clone(),
            reflection_gain: self.reflection_gain,
            probe_enabled: self.probe_enabled,
            energy_viz: self.energy_viz,
        }
    }

    /// 应用一份配置（逐项生效并重算在播音量）。
    pub fn apply_config(&mut self, cfg: &AudioConfig) {
        self.set_enabled(cfg.enabled);
        self.set_master_volume(cfg.master);
        self.set_profile(cfg.profile);
        for bus in AudioBus::ALL {
            self.set_bus_volume(bus.name(), cfg.buses.gain(bus));
        }
        self.set_spatial_enabled(cfg.spatial_enabled);
        self.apply_hrtf_choice(&cfg.hrtf);
        self.set_reflection_gain(cfg.reflection_gain);
        self.set_probe_enabled(cfg.probe_enabled);
        self.set_energy_viz_enabled(cfg.energy_viz);
    }

    /// 配置文件路径。
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// 修改配置文件路径（测试 / 自定义部署用）。
    pub fn set_config_path(&mut self, path: impl Into<PathBuf>) {
        self.config_path = path.into();
    }

    /// 从配置文件读取并应用；文件不存在或读取失败返回 `false`（不记错误）。
    pub fn load_config(&mut self) -> bool {
        let Ok(text) = std::fs::read_to_string(&self.config_path) else {
            return false;
        };
        let cfg = AudioConfig::from_json(&text);
        self.apply_config(&cfg);
        true
    }

    /// 把当前状态写入配置文件；写失败记一条错误并返回 `false`。
    pub fn save_config(&mut self) -> bool {
        let path = self.config_path.clone();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    self.note_error(format!("创建音频配置目录失败（{}）：{e}", parent.display()));
                    return false;
                }
            }
        }
        let text = self.config().to_json();
        if let Err(e) = std::fs::write(&path, text) {
            self.note_error(format!("写入音频配置失败（{}）：{e}", path.display()));
            return false;
        }
        true
    }
}

fn value_after_key<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let colon = rest.find(':')?;
    let rest = rest[colon + 1..].trim_start();
    Some(rest)
}

fn find_number(text: &str, key: &str) -> Option<f32> {
    let rest = value_after_key(text, key)?;
    let end = rest
        .find(|c: char| {
            !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E')
        })
        .unwrap_or(rest.len());
    let value: f32 = rest[..end].parse().ok()?;
    value.is_finite().then_some(value)
}

fn find_bool(text: &str, key: &str) -> Option<bool> {
    let rest = value_after_key(text, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn find_string(text: &str, key: &str) -> Option<String> {
    let rest = value_after_key(text, key)?;
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_json_round_trips() {
        let mut cfg = AudioConfig {
            enabled: false,
            master: 0.6,
            profile: SoundProfile::Surround,
            spatial_enabled: false,
            hrtf: "assets/custom/hrtf.txt".to_string(),
            reflection_gain: 0.6,
            probe_enabled: false,
            energy_viz: true,
            ..AudioConfig::default()
        };
        cfg.buses.set(AudioBus::Bgm, 0.4);
        cfg.buses.set(AudioBus::Ui, 0.2);
        let json = cfg.to_json();
        let back = AudioConfig::from_json(&json);
        assert_eq!(back.enabled, cfg.enabled);
        assert!((back.master - 0.6).abs() < 1e-3);
        assert_eq!(back.profile, SoundProfile::Surround);
        assert!(!back.spatial_enabled);
        assert_eq!(back.hrtf, "assets/custom/hrtf.txt");
        assert!((back.reflection_gain - 0.6).abs() < 1e-3);
        assert!(!back.probe_enabled);
        assert!(back.energy_viz);
        assert!((back.buses.gain(AudioBus::Bgm) - 0.4).abs() < 1e-3);
        assert!((back.buses.gain(AudioBus::Ui) - 0.2).abs() < 1e-3);
        assert!((back.buses.gain(AudioBus::Sfx) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn corrupt_config_falls_back_to_defaults() {
        let cfg = AudioConfig::from_json("not json at all");
        assert_eq!(cfg, AudioConfig::default());
        let partial = AudioConfig::from_json("{\"profile\": \"nope\", \"master\": \"bad\"}");
        assert_eq!(partial.profile, SoundProfile::Standard);
        assert!((partial.master - 1.0).abs() < 1e-6);
    }

    #[test]
    fn audio_save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("r3e_audio_cfg_{}", std::process::id()));
        let path = dir.join("audio_settings.json");
        let mut audio = Audio::silent("测试注入：无音频设备");
        audio.set_config_path(&path);
        assert!(!audio.load_config(), "文件不存在应返回 false");
        audio.set_master_volume(0.55);
        assert!(audio.set_profile_name("hifi"));
        assert!(audio.set_bus_volume("sfx", 0.35));
        assert!(audio.save_config());

        let mut restored = Audio::silent("测试注入：无音频设备");
        restored.set_config_path(&path);
        assert!(restored.load_config());
        assert!((restored.master_volume() - 0.55).abs() < 1e-3);
        assert_eq!(restored.profile(), SoundProfile::HiFi);
        assert!((restored.bus_volume("sfx").unwrap_or(-1.0) - 0.35).abs() < 1e-3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
