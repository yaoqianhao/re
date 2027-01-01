//! r3e-audio —— 音频播放：非空间化基线 + 3D 空间化扩展。
//!
//! 设计要点：
//! * **非空间化基线不变**：不注册空间化时，[`Audio`] 的行为与历史版本逐位一致
//!   （有效音量 = 单条 × 总音量，倍速恒 1.0）。21 个 `audio_*` API 语义未改。
//! * **空间化是叠加层**（`§12` 第十项）：`spatial` 模块提供纯数学，[`Audio`] 用
//!   「声源 key → [`SpatialSource`]」旁挂表叠到同一实例上；挂节点只是记名字，坐标由 `app` 解析。
//! * **听者由活动相机推导**：`app` 每帧用 camera 位置 + 朝向喂 [`Audio::set_listener`]，
//!   本 crate 不依赖 `r3e-core`。
//! * **后端可替换**：真设备走 `rodio`（cpal + symphonia），无声卡走 `SilentBackend`；
//!   门面 [`Audio`] 对上层暴露同一套 API，引擎永远不会因为音频问题 panic。
//! * **单条音量 × 总音量**：门面存单条用户音量，下发有效音量，改总音量逐条重算，不依赖后端 master。
//! * **同名 key 重播**：再次 `play` 同一个 key 会停旧实例从头播（README / ARCHITECTURE 有载）。
//!
//! 范围外：HRTF / 双耳定位、混响、音频流式加载（整文件解码进内存，够演示用）；音效模式见 [`profile`]。
pub mod backend;
pub mod bus;
pub mod config;
mod host_adapter;
/// 能力面门面（M2-A03b）：把真门面适配成 `r3e_core::host` 契约。
pub use host_adapter::AudioFacade;
pub mod hrtf;
pub mod profile;
pub mod spatial;
pub mod spatial_fx;
mod spatial_processor;

use bus::{AudioBus, BusMix};
use config::default_config_path;
use spatial_fx::{
    elevation_from_listener, occlusion_gain, pan_from_listener, spatial_render, OutputLayout,
    SpatialRender,
};

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};

pub use backend::{AudioBackend, RodioBackend, SilentBackend};
pub use spatial::{
    DistanceModel, ListenerPose, SpatialSettings, SpatialSource, SpatialVizSource,
    MAX_DOPPLER_SHIFT, MAX_SPATIAL_SOURCES,
};

/// 单条 / 总音量上限。大于 1 会把后端推爆，统一夹到 1.0。
pub const MAX_VOLUME: f32 = 1.0;
/// 同时播放声部上限：超过后优先挤掉最早的非循环声部，全是循环声部时拒绝新声部。
pub const MAX_VOICES: usize = 24;

/// 多声部混音余量：≤4 路不衰减，之后按 sqrt(4/n) 自动降每路增益（最低 0.25），
/// 与每条声源的 lookahead 限幅配合，避免多路叠加在输出端削波。
pub(crate) fn mix_headroom_for(voices: usize) -> f32 {
    let n = voices.max(1) as f32;
    if n <= 4.0 {
        1.0
    } else {
        (4.0 / n).sqrt().max(0.25)
    }
}
/// `audio_play` 省略音量时的默认值。
pub const DEFAULT_VOLUME: f32 = 0.8;

/// 音频层错误：文案即给脚本 / 日志看的内容（不暴露 rodio 类型）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioError {
    message: String,
}

impl AudioError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AudioError {}

/// 音量清洗：NaN → 0（静音），负数 → 0，超界 → [`MAX_VOLUME`]。
///
/// 单独公开是为了让脚本侧边界测试和门面用同一套规则，不出现两份 clamp。
pub fn sanitize_volume(volume: f32) -> f32 {
    if volume.is_nan() {
        return 0.0;
    }
    volume.clamp(0.0, MAX_VOLUME)
}

/// 门面里记的一条声音：策略状态都在这里，后端只管出声。
#[derive(Debug, Clone)]
struct SoundMeta {
    /// 单条用户音量（不含总音量 / 总线音量）；`set_loop` 重启时按它重算有效音量。
    volume: f32,
    /// 所在总线（默认 `sfx`；界面 / 音乐用 `play_on` 指定）。
    bus: AudioBus,
    looping: bool,
    paused: bool,
    /// 重启（`set_loop`）需要重新打开文件，所以路径要留着。
    path: PathBuf,
}

/// 音频门面：引擎里唯一持有音频设备的地方。
pub struct Audio {
    backend: Box<dyn AudioBackend>,
    sounds: HashMap<String, SoundMeta>,
    master: f32,
    enabled: bool,
    device_ok: bool,
    last_error: Option<String>,
    error_count: u64,
    /// 空间化声源（旁挂表）：key 与 `sounds` 同名即生效，缺了就是平面声。
    spatial: HashMap<String, SpatialSource>,
    /// 听者位姿（`app` 每帧按活动相机覆盖）。
    listener: ListenerPose,
    /// 空间化总开关；关闭时所有衰减 / 多普勒退回平面语义。
    spatial_enabled: bool,
    /// 四条总线音量（bgm / sfx / ui / voice）。
    buses: BusMix,
    /// 配置文件路径（默认 `_ref/audio_settings.json`）。
    config_path: PathBuf,
    /// 当前 HRTF 选择（`builtin` / `demo` / 自定义路径），随音频配置持久化。
    hrtf_choice: String,
    /// 全局反射强度倍率（0..=1，乘到每条声源的反射能量上；设置页「反射强度」）。
    reflection_gain: f32,
    /// 几何声学探针开关（false = 运行时不发射探针射线，遮挡 / 反射归零）。
    probe_enabled: bool,
    /// 探针最近一帧的统计摘要（射线数 / 耗时 / LOD，运行时写入，供 HUD 与调试）。
    probe_stats: String,
    /// 听者频道覆盖（脚本 `audio_spatial_set_listener_channel`）；`None` = 跟随主视角视野频道。
    listener_channel_override: Option<Vec<String>>,
    /// 生效的听者频道名（运行时每帧写入，供 `audio_spatial_listener_channel` 回读）。
    listener_channel_effective: Vec<String>,
    /// 声学能量可视化开关（P9）：开 = 运行时在空间网格上渲染能量热图。
    energy_viz: bool,
    /// 能量场最近一次统计摘要（运行时写入，供 HUD / 调试读取）。
    energy_viz_stats: String,
}

impl Audio {
    /// 尝试打开默认设备；失败则静默降级（记一条 warn + `last_error`），引擎照常跑。
    pub fn open_default() -> Self {
        let mut audio = match RodioBackend::open() {
            Ok(backend) => Self::from_backend(Box::new(backend)),
            Err(e) => {
                log::warn!("音频设备不可用（{e}），本次运行音频降级为静默模式");
                Self::silent(e.message())
            }
        };
        if audio.config_path.exists() {
            audio.load_config();
        }
        audio
    }

    /// 直接给定后端（测试替身 / 未来换后端都走这里）。
    pub fn from_backend(backend: Box<dyn AudioBackend>) -> Self {
        let hrtf_choice = if backend.hrtf_info().contains("demo-hrtf") {
            "demo".to_string()
        } else {
            "builtin".to_string()
        };
        Self {
            backend,
            sounds: HashMap::new(),
            master: 1.0,
            enabled: true,
            device_ok: true,
            last_error: None,
            error_count: 0,
            spatial: HashMap::new(),
            listener: ListenerPose::default(),
            spatial_enabled: true,
            buses: BusMix::default(),
            config_path: default_config_path(),
            hrtf_choice,
            reflection_gain: 1.0,
            probe_enabled: true,
            probe_stats: String::new(),
            listener_channel_override: None,
            listener_channel_effective: vec![r3e_core::channel::DEFAULT_CHANNEL_NAME.to_string()],
            energy_viz: false,
            energy_viz_stats: String::new(),
        }
    }

    /// 静默后端：没有设备，但文件照样会被解码校验。
    pub fn silent(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            backend: Box::new(SilentBackend::new(reason.clone())),
            sounds: HashMap::new(),
            master: 1.0,
            enabled: true,
            device_ok: false,
            last_error: Some(reason),
            error_count: 0,
            spatial: HashMap::new(),
            listener: ListenerPose::default(),
            spatial_enabled: true,
            buses: BusMix::default(),
            config_path: default_config_path(),
            hrtf_choice: "builtin".to_string(),
            reflection_gain: 1.0,
            probe_enabled: true,
            probe_stats: String::new(),
            listener_channel_override: None,
            listener_channel_effective: vec![r3e_core::channel::DEFAULT_CHANNEL_NAME.to_string()],
            energy_viz: false,
            energy_viz_stats: String::new(),
        }
    }

    /// 后端名（`rodio` / `silent`）。
    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    /// 设备是否真的可用。false = 静默降级中，`play` 只做校验不出声。
    pub fn device_available(&self) -> bool {
        self.device_ok
    }

    /// 音频通道开关（脚本 `audio_set_enabled`）。
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// 关闭时顺带停掉所有声音，避免「关了还在响」。
    pub fn set_enabled(&mut self, on: bool) {
        if self.enabled == on {
            return;
        }
        self.enabled = on;
        if !on {
            self.backend.stop_all();
            self.sounds.clear();
        }
    }

    /// 总音量（0.0–1.0）。
    pub fn master_volume(&self) -> f32 {
        self.master
    }

    /// 当前混音余量系数（随在播声部数变化）。
    pub(crate) fn mix_headroom(&self) -> f32 {
        mix_headroom_for(self.sounds.len())
    }

    /// 按当前声部数与空间增益重算全部在播实例的有效音量。
    fn refresh_mix(&mut self) {
        let entries: Vec<(String, f32)> = self
            .sounds
            .iter()
            .map(|(key, meta)| (key.clone(), meta.volume))
            .collect();
        for (key, volume) in entries {
            self.set_volume(&key, volume);
        }
    }

    /// 改总音量：逐条重算有效音量下发，后端不需要支持 master。
    pub fn set_master_volume(&mut self, volume: f32) {
        self.master = sanitize_volume(volume);
        let master = self.master;
        let headroom = self.mix_headroom();
        let entries: Vec<(String, f32, AudioBus)> = self
            .sounds
            .iter()
            .map(|(key, meta)| (key.clone(), meta.volume, meta.bus))
            .collect();
        for (key, volume, bus) in entries {
            let effective =
                volume * master * self.buses.gain(bus) * self.spatial_gain_of(&key) * headroom;
            self.backend.set_volume(&key, effective);
        }
    }

    /// 播放一个文件。
    ///
    /// 语义：
    /// * 同名 key 已在播 → **停掉旧实例、从头重播**（不叠加、不拒绝）；
    /// * `volume` 走 [`sanitize_volume`]；
    /// * 文件打不开 / 解码失败 → `Err`（如实记错误，不 panic）；
    /// * 无设备 → 仍会解码校验，校验过就 `Ok`，但不会登记成「在播」。
    pub fn play(
        &mut self,
        key: &str,
        path: impl AsRef<Path>,
        volume: f32,
        looping: bool,
    ) -> Result<(), AudioError> {
        self.play_on(key, path, volume, looping, AudioBus::Sfx)
    }

    /// 指定总线播放（`bgm` / `sfx` / `ui` / `voice`）。
    pub fn play_on(
        &mut self,
        key: &str,
        path: impl AsRef<Path>,
        volume: f32,
        looping: bool,
        bus: AudioBus,
    ) -> Result<(), AudioError> {
        if !self.enabled {
            let err = self.note_error("音频已禁用（audio_set_enabled(false)）");
            return Err(err);
        }
        if key.trim().is_empty() {
            let err = self.note_error("音频 key 不能为空");
            return Err(err);
        }
        // 声部上限：新 key 超过上限时挤掉一个非循环声部；全是循环声部则拒绝。
        if !self.sounds.contains_key(key) && self.sounds.len() >= MAX_VOICES {
            let victim = self
                .sounds
                .iter()
                .find(|(k, m)| !m.looping && !self.spatial.contains_key(k.as_str()))
                .or_else(|| self.sounds.iter().find(|(_, m)| !m.looping))
                .map(|(k, _)| k.clone());
            match victim {
                Some(victim) => {
                    self.sounds.remove(&victim);
                    self.backend.stop(&victim);
                }
                None => {
                    let err = self.note_error(format!(
                        "同时播放声部已达上限（{MAX_VOICES}），`{key}` 未播放"
                    ));
                    return Err(err);
                }
            }
        }

        let path = path.as_ref();
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                let err = self.note_error(format!("打开音频文件失败（{}）：{e}", path.display()));
                return Err(err);
            }
        };

        let volume = sanitize_volume(volume);
        // 重播语义：先把旧实例停掉（后端内部也会再 stop 一次，幂等）
        self.backend.stop(key);
        self.sounds.remove(key);

        // 有效音量 = 单条 × 总音量 × 总线音量 × 空间化衰减 × 多声部混音余量
        let effective = volume
            * self.master
            * self.buses.gain(bus)
            * self.spatial_gain_of(key)
            * mix_headroom_for(self.sounds.len() + 1);
        let played = self.backend.play(key, file, effective, looping);
        if let Err(e) = played {
            return Err(self.note_error(e.message().to_string()));
        }

        // 静默后端不会真的出声（is_playing 恒 false）——此时不登记，避免「在播数」虚高
        if self.backend.is_playing(key) {
            self.sounds.insert(
                key.to_string(),
                SoundMeta {
                    volume,
                    bus,
                    looping,
                    paused: false,
                    path: path.to_path_buf(),
                },
            );
            if self.spatial.contains_key(key) {
                self.push_spatial_to_backend(key);
            }
            self.refresh_mix();
        }
        Ok(())
    }

    /// 用默认音量、不循环播放。
    pub fn play_default(&mut self, key: &str, path: impl AsRef<Path>) -> Result<(), AudioError> {
        self.play(key, path, DEFAULT_VOLUME, false)
    }

    /// 停止一条声音。
    pub fn stop(&mut self, key: &str) -> bool {
        let known = self.sounds.remove(key).is_some();
        let stopped = self.backend.stop(key);
        if known {
            self.refresh_mix();
        }
        known || stopped
    }

    /// 停掉全部。
    pub fn stop_all(&mut self) {
        self.sounds.clear();
        self.backend.stop_all();
    }

    /// 暂停（保留位置）。静默模式下返回 false。
    pub fn pause(&mut self, key: &str) -> bool {
        let ok = self.backend.pause(key);
        if ok {
            if let Some(meta) = self.sounds.get_mut(key) {
                meta.paused = true;
            }
        }
        ok
    }

    /// 从暂停处继续。
    pub fn resume(&mut self, key: &str) -> bool {
        let ok = self.backend.resume(key);
        if ok {
            if let Some(meta) = self.sounds.get_mut(key) {
                meta.paused = false;
            }
        }
        ok
    }

    /// 改单条音量（夹到 0–1，再乘总音量下发）。
    pub fn set_volume(&mut self, key: &str, volume: f32) -> bool {
        let volume = sanitize_volume(volume);
        let master = self.master;
        let spatial_gain = self.spatial_gain_of(key);
        let Some(meta) = self.sounds.get_mut(key) else {
            return false;
        };
        let bus_gain = self.buses.gain(meta.bus);
        meta.volume = volume;
        let headroom = self.mix_headroom();
        self.backend
            .set_volume(key, volume * master * bus_gain * spatial_gain * headroom)
    }

    /// 改循环标志。
    ///
    /// **会从头重播**：rodio 的循环是在解码源构造时决定的，改标志只能重新 append 一次；
    /// 这与「同名 key 重播」是同一套语义，文档里合并说明。
    pub fn set_loop(&mut self, key: &str, looping: bool) -> bool {
        let Some(meta) = self.sounds.get(key).cloned() else {
            return false;
        };
        if meta.looping == looping {
            return true;
        }

        let file = match File::open(&meta.path) {
            Ok(f) => f,
            Err(e) => {
                self.note_error(format!("重播失败（{}）：{e}", meta.path.display()));
                self.sounds.remove(key);
                self.backend.stop(key);
                return false;
            }
        };
        let effective = meta.volume
            * self.master
            * self.buses.gain(meta.bus)
            * self.spatial_gain_of(key)
            * self.mix_headroom();
        if let Some(m) = self.sounds.get_mut(key) {
            m.looping = looping;
            m.paused = false;
        }
        if let Err(e) = self.backend.play(key, file, effective, looping) {
            self.note_error(e.message().to_string());
            self.sounds.remove(key);
            return false;
        }
        true
    }

    /// 是否正在出声（暂停 / 播完都算 false）。
    pub fn is_playing(&mut self, key: &str) -> bool {
        match self.sounds.get(key) {
            Some(meta) if !meta.paused => self.backend.is_playing(key),
            _ => false,
        }
    }

    /// 是否暂停。
    pub fn is_paused(&self, key: &str) -> bool {
        self.sounds.get(key).map(|m| m.paused).unwrap_or(false)
    }

    /// 在播（含暂停）的实例数。
    pub fn active_count(&self) -> usize {
        self.sounds.len()
    }

    /// 当前实例 key（有序，方便日志对比）。
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.sounds.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// 回收已经播完的实例，返回被回收的 key。主循环每帧调一次。
    pub fn update(&mut self) -> Vec<String> {
        let finished = self.backend.update();
        let mut removed = false;
        for key in &finished {
            removed |= self.sounds.remove(key).is_some();
        }
        if removed {
            self.refresh_mix();
        }
        finished
    }

    /// 最近一条错误（含降级原因）。
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// 真正的失败次数（降级本身不计入）。
    pub fn error_count(&self) -> u64 {
        self.error_count
    }

    /// 一行状态摘要，进启动日志 / 收尾探针。
    pub fn status_line(&mut self) -> String {
        let playing = self
            .keys()
            .into_iter()
            .filter(|k| self.is_playing(k))
            .count();
        format!(
            "后端 {} / 设备 {} / 在播 {playing}（实例 {}） / 总音量 {:.2} / 开关 {} / 音效 {}（{}） / 总线 {} / 空间化 {} / 错误 {} / 最近 {}",
            self.backend.name(),
            if self.device_ok { "可用" } else { "不可用（静默降级）" },
            self.sounds.len(),
            self.master,
            if self.enabled { "开" } else { "关" },
            self.profile().label(),
            self.profile().name(),
            self.buses.brief(),
            self.spatial_brief(),
            self.error_count,
            self.last_error.as_deref().unwrap_or("无")
        )
    }

    // ------------------------------------------------------------------
    // 3D 空间化音频（§12 第十项）
    //
    // 旁挂式设计：`spatial` 表里没有的 key 一律按平面声处理，因此既有 21 个
    // `audio_*` API 的语义与历史版本逐位一致（不注册就完全不受影响）。
    // ------------------------------------------------------------------

    /// 空间化总开关（关掉 = 所有已注册声源退回平面音量 / 倍速 1.0）。
    pub fn spatial_enabled(&self) -> bool {
        self.spatial_enabled
    }

    /// 开关空间化：立即把在播实例的音量 / 倍速拉回平面值（或重新按位姿下发）。
    pub fn set_spatial_enabled(&mut self, on: bool) {
        if self.spatial_enabled == on {
            return;
        }
        self.spatial_enabled = on;
        for key in self.spatial_keys() {
            self.push_spatial_to_backend(&key);
        }
    }

    /// 设置听者位姿。非法输入（NaN / 零长度朝向）会被收敛成默认值，不进距离公式。
    pub fn set_listener(&mut self, pose: ListenerPose) {
        self.listener = ListenerPose::new(pose.position, pose.forward);
    }

    /// 当前听者位姿。
    pub fn listener(&self) -> ListenerPose {
        self.listener
    }

    /// 把 key 注册成 3D 声源。
    ///
    /// * 位置先落原点，随后用 [`Audio::set_source_position`] 由脚本喂，或交给 `app`
    ///   每帧按绑定节点解析后喂；
    /// * 已注册则只更新设置，**保留位姿**（脚本调完参数不用重新摆位置）；
    /// * 超过 [`MAX_SPATIAL_SOURCES`] 拒绝并记错误（不挤掉已有声源）。
    pub fn attach_spatial(&mut self, key: &str, settings: SpatialSettings) -> bool {
        if key.trim().is_empty() {
            return false;
        }
        let settings = settings.sanitized();
        if let Some(src) = self.spatial.get_mut(key) {
            src.settings = settings;
            return true;
        }
        if self.spatial.len() >= MAX_SPATIAL_SOURCES {
            self.note_error(format!(
                "空间化声源已达上限（{MAX_SPATIAL_SOURCES}），`{key}` 未注册"
            ));
            return false;
        }
        self.spatial.insert(
            key.to_string(),
            SpatialSource::new([0.0, 0.0, 0.0], settings),
        );
        true
    }

    /// 注册成 3D 声源并记住绑在哪个场景节点上（`app` 每帧解析该节点世界坐标）。
    ///
    /// `node` 只做记录：本 crate 不依赖 `r3e-core`，把节点名解析成坐标是 `app` 的职责。
    pub fn attach_spatial_node(
        &mut self,
        key: &str,
        node: &str,
        settings: SpatialSettings,
    ) -> bool {
        if !self.attach_spatial(key, settings) {
            return false;
        }
        if let Some(src) = self.spatial.get_mut(key) {
            src.node = if node.trim().is_empty() {
                None
            } else {
                Some(node.to_string())
            };
        }
        true
    }

    /// 声源绑定的场景节点名（未绑定 / 未注册 → `None`）。
    pub fn spatial_node(&self, key: &str) -> Option<&str> {
        self.spatial.get(key).and_then(|s| s.node.as_deref())
    }

    /// 所有「声源 key → 场景节点」绑定（按 key 有序，`app` 每帧据此解析坐标）。
    pub fn spatial_bindings(&self) -> Vec<(String, String)> {
        let mut bindings: Vec<(String, String)> = self
            .spatial
            .iter()
            .filter_map(|(key, src)| src.node.clone().map(|node| (key.clone(), node)))
            .collect();
        bindings.sort();
        bindings
    }

    /// 解除注册（**不影响播放**：声音继续以平面音量播着，只是不再被衰减）。
    pub fn detach_spatial(&mut self, key: &str) -> bool {
        if self.spatial.remove(key).is_none() {
            return false;
        }
        self.push_spatial_to_backend(key);
        true
    }

    /// 清空全部空间化声源（同样不影响播放）。
    pub fn clear_spatial(&mut self) {
        let keys = self.spatial_keys();
        self.spatial.clear();
        for key in keys {
            self.push_spatial_to_backend(&key);
        }
    }

    /// 设置声源世界坐标（非有限输入收敛到原点）。下一帧 [`Audio::tick_spatial`] 生效。
    pub fn set_source_position(&mut self, key: &str, position: [f32; 3]) -> bool {
        let position = spatial::sanitize_position(position);
        match self.spatial.get_mut(key) {
            Some(src) => {
                src.position = position;
                true
            }
            None => false,
        }
    }

    /// 声源当前世界坐标。
    pub fn source_position(&self, key: &str) -> Option<[f32; 3]> {
        self.spatial.get(key).map(|s| s.position)
    }

    /// 改某条声源的调参（不重置位姿）。
    pub fn set_spatial_settings(&mut self, key: &str, settings: SpatialSettings) -> bool {
        let settings = settings.sanitized();
        match self.spatial.get_mut(key) {
            Some(src) => {
                src.settings = settings;
                true
            }
            None => false,
        }
    }

    /// 某条声源的调参（未注册 → `None`）。
    pub fn spatial_settings(&self, key: &str) -> Option<SpatialSettings> {
        self.spatial.get(key).map(|s| s.settings)
    }

    /// 已注册声源的 key（有序）。
    pub fn spatial_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.spatial.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// 已注册声源数。
    pub fn spatial_count(&self) -> usize {
        self.spatial.len()
    }

    /// 某条声源最近一次算出的距离增益（未注册 / 关掉 → `1.0`）。
    pub fn spatial_gain(&self, key: &str) -> f32 {
        self.spatial_gain_of(key)
    }

    /// 某条声源最近一次算出的播放倍速（未注册 / 关掉 → `1.0`）。
    pub fn spatial_rate(&self, key: &str) -> f32 {
        self.spatial_rate_of(key)
    }

    /// 某条声源最近一次算出的到听者距离（米；未注册 → `None`）。
    pub fn spatial_distance(&self, key: &str) -> Option<f32> {
        self.spatial.get(key).map(|s| s.distance)
    }

    /// 推进一帧空间化：按听者位姿重算每条声源的衰减与多普勒，并下发到后端。
    ///
    /// 返回本次推进的声源数。`dt` 非有限或 <= 0 时只重算增益、不更新速度
    /// （暂停时相机还在动，距离衰减仍要跟着变），因此不会产生 NaN 或负倍速。
    pub fn tick_spatial(&mut self, dt: f32) -> usize {
        if self.spatial.is_empty() {
            return 0;
        }
        let dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.25)
        } else {
            0.0
        };
        let listener = self.listener;
        let mut keys = Vec::with_capacity(self.spatial.len());
        for (key, src) in self.spatial.iter_mut() {
            src.advance(listener, dt);
            keys.push(key.clone());
        }
        keys.sort();
        for key in &keys {
            self.push_spatial_to_backend(key);
        }
        keys.len()
    }

    /// 一行空间化摘要（进启动日志 / 收尾探针）。
    pub fn spatial_status_line(&self) -> String {
        let backend = if self.backend.supports_speed() {
            "倍速可用"
        } else {
            "倍速不支持（多普勒只算不下发）"
        };
        let nearest = self
            .spatial
            .iter()
            .min_by(|a, b| a.1.distance.total_cmp(&b.1.distance))
            .map(|(key, src)| {
                format!(
                    "{key} @ {:.1}m / gain {:.2} / rate {:.2}",
                    src.distance, src.gain, src.rate
                )
            })
            .unwrap_or_else(|| "无".to_string());
        format!(
            "空间化 {} / 听者 [{:.1}, {:.1}, {:.1}] / 声源 {}（上限 {}） / {} / 最近 {}",
            if self.spatial_enabled { "开" } else { "关" },
            self.listener.position[0],
            self.listener.position[1],
            self.listener.position[2],
            self.spatial.len(),
            MAX_SPATIAL_SOURCES,
            backend,
            nearest
        )
    }

    /// 后端是否支持实时变速（多普勒落地前提；静默后端返回 false）。
    pub fn supports_speed(&self) -> bool {
        self.backend.supports_speed()
    }

    /// 输出设备声道数（2 = 立体声，6/8 = 5.1/7.1 多声道布局映射）。
    pub fn output_channels(&self) -> u16 {
        self.backend.output_channels()
    }

    /// 输出布局名（`stereo` / `5.1` / `7.1`）。
    pub fn output_layout_name(&self) -> &'static str {
        OutputLayout::from_channels(self.output_channels()).name()
    }

    /// 某条在播声源当前的空间渲染参数（未注册 / 关闭空间化 / 异频道淡出完毕 → 中性）。
    pub fn spatial_render_of(&self, key: &str) -> SpatialRender {
        if !self.spatial_enabled {
            return SpatialRender::neutral();
        }
        match self.spatial.get(key) {
            Some(src) if src.channel_active || src.channel_gain > 1e-3 => {
                let pan = pan_from_listener(src.position, self.listener);
                let elevation = elevation_from_listener(src.position, self.listener);
                let mut settings = src.settings;
                settings.reflection = (settings.reflection * self.reflection_gain).clamp(0.0, 1.0);
                let mut render = spatial_render(src.distance, pan, elevation, settings);
                if let Some(delay) = src.reflection_delay_ms {
                    render.reflection_delay_ms = delay;
                }
                if let Some(hz) = src.reflection_lowpass_hz {
                    render.reflection_lowpass_hz = hz;
                }
                render.lowpass_hz = render.lowpass_hz.min(settings.medium_lowpass_hz);
                render.reflection_lowpass_hz =
                    render.reflection_lowpass_hz.min(settings.medium_lowpass_hz);
                render
            }
            _ => SpatialRender::neutral(),
        }
    }

    /// 距离增益 × 遮挡衰减 × 频道淡入淡出包络（关掉空间化 / 未注册 → 1.0，即平面语义）。
    fn spatial_gain_of(&self, key: &str) -> f32 {
        if !self.spatial_enabled {
            return 1.0;
        }
        match self.spatial.get(key) {
            Some(src) if src.gain.is_finite() => {
                let env = src.channel_gain.clamp(0.0, 1.0);
                let medium_gain = (1.0 - src.settings.medium_absorption.clamp(0.0, 1.0)).max(0.0);
                (src.gain.clamp(0.0, 1.0)
                    * occlusion_gain(src.settings.occlusion)
                    * env
                    * medium_gain)
                    .clamp(0.0, 1.0)
            }
            _ => 1.0,
        }
    }

    /// 播放倍速（夹在 `1/MAX_DOPPLER_SHIFT ..= MAX_DOPPLER_SHIFT`，绝不放出 0 或负数）。
    fn spatial_rate_of(&self, key: &str) -> f32 {
        if !self.spatial_enabled {
            return 1.0;
        }
        match self.spatial.get(key) {
            Some(src) if src.rate.is_finite() => {
                src.rate.clamp(1.0 / MAX_DOPPLER_SHIFT, MAX_DOPPLER_SHIFT)
            }
            _ => 1.0,
        }
    }

    /// 把某条声源当前的音量 / 倍速 / 空间渲染参数下发（未在播则啥也不做）。
    fn push_spatial_to_backend(&mut self, key: &str) {
        let gain = self.spatial_gain_of(key);
        let rate = self.spatial_rate_of(key);
        let render = self.spatial_render_of(key);
        let master = self.master;
        let Some((volume, bus)) = self.sounds.get(key).map(|m| (m.volume, m.bus)) else {
            return;
        };
        self.backend.set_volume(
            key,
            volume * master * self.buses.gain(bus) * gain * self.mix_headroom(),
        );
        self.backend.set_speed(key, rate);
        self.backend.set_spatial_render(key, render);
    }

    /// 设置某条空间化声源的 P3 效果参数（空气吸收 / 混响发送 / 混响半径 / 轻量双耳）。
    ///
    /// 未注册的 key 返回 `false`；参数走统一清洗（NaN / 越界自动收敛）。
    pub fn set_spatial_fx(
        &mut self,
        key: &str,
        air_absorption: f32,
        reverb_send: f32,
        reverb_radius: f32,
        hrtf: bool,
    ) -> bool {
        let Some(src) = self.spatial.get_mut(key) else {
            return false;
        };
        let mut settings = src.settings;
        settings.air_absorption = air_absorption;
        settings.reverb_send = reverb_send;
        settings.reverb_radius = reverb_radius;
        settings.hrtf = hrtf;
        src.settings = settings.sanitized();
        self.push_spatial_to_backend(key);
        true
    }

    /// 读取某条空间化声源的 P3 效果参数；未注册返回 `None`。
    pub fn spatial_fx(&self, key: &str) -> Option<(f32, f32, f32, bool)> {
        self.spatial.get(key).map(|src| {
            let s = src.settings;
            (s.air_absorption, s.reverb_send, s.reverb_radius, s.hrtf)
        })
    }

    /// 设置某条空间化声源的遮挡程度（0..1）：衰减 + 高频吸收低通，低频绕射保留。
    /// 运行时对绑定场景节点的声源会按物理射线自动写入；未绑定节点的声源可手动设置。
    pub fn set_spatial_occlusion(&mut self, key: &str, amount: f32) -> bool {
        let Some(src) = self.spatial.get_mut(key) else {
            return false;
        };
        let mut settings = src.settings;
        settings.occlusion = amount;
        src.settings = settings.sanitized();
        self.push_spatial_to_backend(key);
        true
    }

    /// 读取某条空间化声源的遮挡程度；未注册返回 `None`。
    pub fn spatial_occlusion(&self, key: &str) -> Option<f32> {
        self.spatial.get(key).map(|src| src.settings.occlusion)
    }

    /// Phase 2：写入介质（风 / 水体积）声学参数：吸收 0..=1 与低通截止 Hz。
    /// `lowpass_hz <= 0` 或非有限按中性 20kHz；未注册返回 `false`。
    pub fn set_spatial_medium(&mut self, key: &str, absorption: f32, lowpass_hz: f32) -> bool {
        let Some(src) = self.spatial.get_mut(key) else {
            return false;
        };
        let mut settings = src.settings;
        settings.medium_absorption = absorption;
        settings.medium_lowpass_hz = if lowpass_hz.is_finite() && lowpass_hz > 0.0 {
            lowpass_hz
        } else {
            crate::spatial_fx::NEUTRAL_LOWPASS_HZ
        };
        src.settings = settings.sanitized();
        self.push_spatial_to_backend(key);
        true
    }

    /// 读取某条空间化声源的介质参数 `(absorption, lowpass_hz)`；未注册返回 `None`。
    pub fn spatial_medium(&self, key: &str) -> Option<(f32, f32)> {
        self.spatial.get(key).map(|src| {
            (
                src.settings.medium_absorption,
                src.settings.medium_lowpass_hz,
            )
        })
    }

    /// 设置某条空间化声源的多路径反射能量（0..1，叠加进混响湿声与早期反射 tap）；未注册返回 `false`。
    pub fn set_spatial_reflection(&mut self, key: &str, amount: f32) -> bool {
        let Some(src) = self.spatial.get_mut(key) else {
            return false;
        };
        let mut settings = src.settings;
        settings.reflection = amount;
        src.settings = settings.sanitized();
        self.push_spatial_to_backend(key);
        true
    }

    /// 读取某条空间化声源的反射能量；未注册返回 `None`。
    pub fn spatial_reflection(&self, key: &str) -> Option<f32> {
        self.spatial.get(key).map(|src| src.settings.reflection)
    }

    /// 写入探针材质推导出的早期反射几何参数（延迟毫秒 / 反射路径低通 Hz）。
    ///
    /// 未注册返回 `false`；`None` 参数表示清除覆盖、回退距离默认值。
    pub fn set_spatial_reflection_geometry(
        &mut self,
        key: &str,
        delay_ms: Option<f32>,
        lowpass_hz: Option<f32>,
    ) -> bool {
        let Some(src) = self.spatial.get_mut(key) else {
            return false;
        };
        src.reflection_delay_ms = delay_ms.filter(|v| v.is_finite());
        src.reflection_lowpass_hz = lowpass_hz.filter(|v| v.is_finite());
        self.push_spatial_to_backend(key);
        true
    }

    /// 设置某条空间化声源是否位于听者当前场景频道内（场景频道体系接线）。
    ///
    /// `false`（异频道）时声源按 [`spatial::CHANNEL_FADE_SECS`] 淡出至静音且渲染回中性，
    /// 也不参与遮挡 / 反射探针；空间音频总开关关闭（平面混音）时不受此标记影响。
    /// 未注册返回 `false`。
    pub fn set_spatial_channel_active(&mut self, key: &str, active: bool) -> bool {
        let Some(src) = self.spatial.get_mut(key) else {
            return false;
        };
        if src.channel_active == active && src.channel_target == if active { 1.0 } else { 0.0 } {
            return true;
        }
        src.channel_active = active;
        src.channel_target = if active { 1.0 } else { 0.0 };
        self.push_spatial_to_backend(key);
        true
    }

    /// 某条空间化声源当前是否位于听者频道内；未注册返回 `None`。
    pub fn spatial_channel_active(&self, key: &str) -> Option<bool> {
        self.spatial.get(key).map(|src| src.channel_active)
    }

    /// 某条空间化声源当前的频道淡入淡出包络（0..=1）；未注册返回 `None`。
    pub fn spatial_channel_gain(&self, key: &str) -> Option<f32> {
        self.spatial.get(key).map(|src| src.channel_gain)
    }

    /// 空间化声源调试摘要（HUD / 日志用）；未注册返回空串。
    pub fn spatial_debug(&self, key: &str) -> String {
        let Some(src) = self.spatial.get(key) else {
            return String::new();
        };
        let s = src.settings;
        format!(
            "遮挡 {:.2} / 反射 {:.2} / 频道 {}",
            s.occlusion.clamp(0.0, 1.0),
            s.reflection.clamp(0.0, 1.0),
            if src.channel_active { "开" } else { "关" }
        )
    }

    /// 全局反射强度倍率（0..=1）；乘到每条声源的反射能量上。
    pub fn reflection_gain(&self) -> f32 {
        self.reflection_gain
    }

    /// 设置全局反射强度倍率并刷新全部空间声源渲染参数。
    pub fn set_reflection_gain(&mut self, gain: f32) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if (self.reflection_gain - gain).abs() < 1e-6 {
            return;
        }
        self.reflection_gain = gain;
        for key in self.spatial_keys() {
            self.push_spatial_to_backend(&key);
        }
    }

    /// 几何声学探针开关（false = 运行时不发射探针射线）。
    pub fn probe_enabled(&self) -> bool {
        self.probe_enabled
    }

    /// 开关几何声学探针；关闭时运行时跳过射线并把遮挡 / 反射归零。
    pub fn set_probe_enabled(&mut self, on: bool) {
        self.probe_enabled = on;
    }

    /// 写入探针统计摘要（运行时每帧调用；供 HUD / 调试读取）。
    pub fn set_probe_stats(&mut self, text: impl Into<String>) {
        self.probe_stats = text.into();
    }

    /// 最近一帧探针统计摘要（未运行探针时为空串）。
    pub fn probe_stats(&self) -> &str {
        &self.probe_stats
    }

    /// 声学能量可视化开关（P9）。
    pub fn energy_viz_enabled(&self) -> bool {
        self.energy_viz
    }

    /// 开关声学能量可视化；关闭时清空统计摘要。
    pub fn set_energy_viz_enabled(&mut self, on: bool) {
        self.energy_viz = on;
        if !on {
            self.energy_viz_stats.clear();
        }
    }

    /// 写入能量场统计摘要（运行时每次重算调用；供 HUD / 调试读取）。
    pub fn set_energy_viz_stats(&mut self, text: impl Into<String>) {
        self.energy_viz_stats = text.into();
    }

    /// 能量场统计摘要（未开启或未计算时为空串）。
    pub fn energy_viz_stats(&self) -> &str {
        &self.energy_viz_stats
    }

    /// 声学能量可视化用的声源快照（P9）：只收正在发声且频道有效的声源。
    ///
    /// `energy` 取在播音量 × 频道淡入淡出包络；关闭空间化时退回平面语义（全收）。
    pub fn spatial_viz_sources(&self) -> Vec<SpatialVizSource> {
        let mut out = Vec::new();
        for (key, src) in &self.spatial {
            if self.spatial_enabled && !(src.channel_active || src.channel_gain > 1e-3) {
                continue;
            }
            let volume = self
                .sounds
                .get(key)
                .filter(|meta| !meta.paused)
                .map(|meta| meta.volume)
                .unwrap_or(0.0);
            if volume <= 0.0 {
                continue;
            }
            let energy = volume
                * if self.spatial_enabled {
                    src.channel_gain.clamp(0.0, 1.0)
                } else {
                    1.0
                };
            let s = src.settings;
            out.push(SpatialVizSource {
                key: key.clone(),
                position: src.position,
                energy: energy.clamp(0.0, 1.0),
                occlusion: s.occlusion.clamp(0.0, 1.0),
                reflection: (s.reflection * self.reflection_gain).clamp(0.0, 1.0),
                min_distance: s.min_distance.max(0.01),
                max_distance: s.max_distance.max(s.min_distance + 0.01),
                model: s.model,
            });
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// 设置听者频道覆盖（逗号分隔的频道名；空串清除覆盖，回退主视角视野频道）。
    pub fn set_listener_channel(&mut self, text: &str) -> bool {
        let names: Vec<String> = text
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.listener_channel_override = if names.is_empty() { None } else { Some(names) };
        true
    }

    /// 听者频道覆盖（`None` = 跟随主视角视野频道）。
    pub fn listener_channel_override(&self) -> Option<Vec<String>> {
        self.listener_channel_override.clone()
    }

    /// 写入当前生效的听者频道（运行时每帧调用）。
    pub fn set_listener_channel_effective(&mut self, names: Vec<String>) {
        if !names.is_empty() {
            self.listener_channel_effective = names;
        }
    }

    /// 生效的听者频道串（覆盖优先，否则为运行时写入的视野频道；逗号分隔）。
    pub fn listener_channel_text(&self) -> String {
        let names = self
            .listener_channel_override
            .as_ref()
            .unwrap_or(&self.listener_channel_effective);
        names.join(",")
    }

    /// 「开（3 源）」这类短摘要，塞进 [`Audio::status_line`]。
    fn spatial_brief(&self) -> String {
        let state = if self.spatial_enabled { "开" } else { "关" };
        if self.spatial.is_empty() {
            format!("{state}（0 源）")
        } else {
            format!("{state}（{} 源）", self.spatial.len())
        }
    }

    fn note_error(&mut self, message: impl Into<String>) -> AudioError {
        let err = AudioError::new(message);
        self.error_count += 1;
        self.last_error = Some(err.message().to_string());
        err
    }
}

#[cfg(test)]
mod audio_tests;
