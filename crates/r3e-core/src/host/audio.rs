//! 音频能力面：60 条请求的封闭集合、`AudioHost` 契约与两个空实现。
//!
//! 拆自 `host.rs`（单文件曾超 800 行阈值），语义不变。

use std::any::Any;

// ======================================================================
// 音频
// ======================================================================

/// 一次音频请求：60 条脚本绑定的封闭集合。
pub enum AudioReq<'a> {
    PlayDefault {
        key: &'a str,
        path: &'a str,
    },
    Play {
        key: &'a str,
        path: &'a str,
        volume: f64,
        looping: bool,
    },
    Stop {
        key: &'a str,
    },
    StopAll,
    Pause {
        key: &'a str,
    },
    Resume {
        key: &'a str,
    },
    SetVolume {
        key: &'a str,
        volume: f64,
    },
    SetLoop {
        key: &'a str,
        looping: bool,
    },
    IsPlaying {
        key: &'a str,
    },
    IsPaused {
        key: &'a str,
    },
    ActiveCount,
    Keys,
    SetMasterVolume {
        volume: f64,
    },
    MasterVolume,
    SetEnabled {
        on: bool,
    },
    Enabled,
    DeviceAvailable,
    BackendName,
    LastError,
    ErrorCount,
    StatusLine,
    SpatialAttach {
        key: &'a str,
        min: f64,
        max: f64,
    },
    SpatialAttachEx {
        key: &'a str,
        min: f64,
        max: f64,
        model: &'a str,
        doppler: f64,
    },
    SpatialAttachNode {
        key: &'a str,
        node: &'a str,
        min: f64,
        max: f64,
    },
    SpatialDetach {
        key: &'a str,
    },
    SpatialClear,
    SpatialCount,
    SpatialKeys,
    SpatialSetPosition {
        key: &'a str,
        pos: [f64; 3],
    },
    SpatialPosition {
        key: &'a str,
    },
    SpatialSetModel {
        key: &'a str,
        model: &'a str,
    },
    SpatialModel {
        key: &'a str,
    },
    SpatialSetDoppler {
        key: &'a str,
        factor: f64,
    },
    SpatialDoppler {
        key: &'a str,
    },
    SpatialGain {
        key: &'a str,
    },
    SpatialRate {
        key: &'a str,
    },
    SpatialDistance {
        key: &'a str,
    },
    SpatialNode {
        key: &'a str,
    },
    SpatialSetListener {
        pos: [f64; 3],
        forward: [f64; 3],
    },
    SpatialListener,
    SpatialSetEnabled {
        on: bool,
    },
    SpatialEnabled,
    SpatialTick {
        dt: f64,
    },
    SupportsSpeed,
    SpatialStatusLine,
    /// 切换音效模式（standard / stereo / surround / hifi / bass）。
    SetProfile {
        name: &'a str,
    },
    /// 读取当前音效模式（规范名）。
    Profile,
    /// 指定总线播放（bgm / sfx / ui / voice）。
    PlayOn {
        key: &'a str,
        path: &'a str,
        volume: f64,
        looping: bool,
        bus: &'a str,
    },
    /// 设置某路总线音量。
    SetBusVolume {
        bus: &'a str,
        volume: f64,
    },
    /// 读取某路总线音量（未知总线返回 -1）。
    BusVolume {
        bus: &'a str,
    },
    /// 保存音频配置到配置文件。
    SaveConfig,
    /// 从配置文件读取并应用音频配置。
    LoadConfig,
    /// 设置空间化声源的 P3 效果参数（空气吸收 / 混响发送 / 混响半径 / 轻量双耳）。
    SpatialSetFx {
        key: &'a str,
        air_absorption: f64,
        reverb_send: f64,
        reverb_radius: f64,
        hrtf: bool,
    },
    /// 设置空间化声源的遮挡程度（0..1；衰减 + 高频吸收低通，低频绕射保留）。
    SpatialSetOcclusion {
        key: &'a str,
        amount: f64,
    },
    /// 加载外部 HRTF 数据集（目录或清单文件）；失败保留原数据集。
    HrtfLoad {
        path: &'a str,
    },
    /// 当前 HRTF 来源摘要（外部数据集或内置合成 HRIR）。
    HrtfInfo,
    /// 设置空间化声源的多路径反射能量（0..1，叠加到混响湿声）。
    SpatialSetReflection {
        key: &'a str,
        amount: f64,
    },
    /// 清除外部 HRTF 数据集，回退内置合成 HRIR。
    HrtfClear,
    /// 当前 HRTF 选择（`builtin` / `demo` / 自定义路径）。
    HrtfChoice,
    /// 空间化声源调试摘要（遮挡 / 反射实时值）。
    SpatialDebug {
        key: &'a str,
    },
    /// 设置听者频道覆盖（逗号分隔频道名；空串清除覆盖、回退主视角视野频道）。
    SpatialSetListenerChannel {
        channels: &'a str,
    },
    /// 当前生效的听者频道串（逗号分隔）。
    SpatialListenerChannel,
    /// 设置全局反射强度倍率（0..=1）。
    SpatialSetReflectionGain {
        gain: f64,
    },
    /// 读取全局反射强度倍率。
    SpatialReflectionGain,
    /// 开关几何声学探针（关 = 运行时不发射探针射线）。
    SpatialSetProbeEnabled {
        on: bool,
    },
    /// 读取几何声学探针开关。
    SpatialProbeEnabled,
    /// 最近一帧探针统计摘要（射线数 / 耗时 / LOD）。
    SpatialProbeStats,
    /// 开关声学能量可视化（P9）。
    SpatialSetEnergyViz {
        on: bool,
    },
    /// 读取声学能量可视化开关。
    SpatialEnergyViz,
    /// 能量场统计摘要（网格 / 峰值）。
    SpatialEnergyStats,
}

/// 音频应答。
pub enum AudioRsp {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Texts(Vec<String>),
    Floats(Vec<f64>),
    Pose {
        position: [f64; 3],
        forward: [f64; 3],
    },
    Unit,
}

/// 脚本对音频的全部诉求。实现方只需给出 `execute`。
pub trait AudioHost {
    fn execute(&self, req: AudioReq<'_>) -> AudioRsp;

    fn as_any(&self) -> &dyn Any;

    // ---- 非空间化 ----

    fn play_default(&self, key: &str, path: &str) -> bool {
        as_bool_a(self.execute(AudioReq::PlayDefault { key, path }))
    }

    fn play(&self, key: &str, path: &str, volume: f64, looping: bool) -> bool {
        as_bool_a(self.execute(AudioReq::Play {
            key,
            path,
            volume,
            looping,
        }))
    }

    fn stop(&self, key: &str) -> bool {
        as_bool_a(self.execute(AudioReq::Stop { key }))
    }

    fn stop_all(&self) {
        self.execute(AudioReq::StopAll);
    }

    fn pause(&self, key: &str) -> bool {
        as_bool_a(self.execute(AudioReq::Pause { key }))
    }

    fn resume(&self, key: &str) -> bool {
        as_bool_a(self.execute(AudioReq::Resume { key }))
    }

    fn set_volume(&self, key: &str, volume: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SetVolume { key, volume }))
    }

    fn set_loop(&self, key: &str, looping: bool) -> bool {
        as_bool_a(self.execute(AudioReq::SetLoop { key, looping }))
    }

    fn is_playing(&self, key: &str) -> bool {
        as_bool_a(self.execute(AudioReq::IsPlaying { key }))
    }

    fn is_paused(&self, key: &str) -> bool {
        as_bool_a(self.execute(AudioReq::IsPaused { key }))
    }

    fn active_count(&self) -> i64 {
        as_int_a(self.execute(AudioReq::ActiveCount))
    }

    fn keys(&self) -> Vec<String> {
        as_texts_a(self.execute(AudioReq::Keys))
    }

    fn set_master_volume(&self, volume: f64) {
        self.execute(AudioReq::SetMasterVolume { volume });
    }

    fn master_volume(&self) -> f64 {
        as_float_a(self.execute(AudioReq::MasterVolume))
    }

    fn set_enabled(&self, on: bool) {
        self.execute(AudioReq::SetEnabled { on });
    }

    fn enabled(&self) -> bool {
        as_bool_a(self.execute(AudioReq::Enabled))
    }

    fn device_available(&self) -> bool {
        as_bool_a(self.execute(AudioReq::DeviceAvailable))
    }

    fn backend_name(&self) -> String {
        as_text_a(self.execute(AudioReq::BackendName))
    }

    fn last_error(&self) -> String {
        as_text_a(self.execute(AudioReq::LastError))
    }

    fn error_count(&self) -> i64 {
        as_int_a(self.execute(AudioReq::ErrorCount))
    }

    fn status_line(&self) -> String {
        as_text_a(self.execute(AudioReq::StatusLine))
    }

    // ---- 3D 空间化 ----

    fn spatial_attach(&self, key: &str, min: f64, max: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialAttach { key, min, max }))
    }

    fn spatial_attach_ex(&self, key: &str, min: f64, max: f64, model: &str, doppler: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialAttachEx {
            key,
            min,
            max,
            model,
            doppler,
        }))
    }

    fn spatial_attach_node(&self, key: &str, node: &str, min: f64, max: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialAttachNode {
            key,
            node,
            min,
            max,
        }))
    }

    fn spatial_detach(&self, key: &str) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialDetach { key }))
    }

    fn spatial_clear(&self) {
        self.execute(AudioReq::SpatialClear);
    }

    fn spatial_count(&self) -> i64 {
        as_int_a(self.execute(AudioReq::SpatialCount))
    }

    fn spatial_keys(&self) -> Vec<String> {
        as_texts_a(self.execute(AudioReq::SpatialKeys))
    }

    fn spatial_set_position(&self, key: &str, pos: [f64; 3]) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetPosition { key, pos }))
    }

    /// 未注册返回 `None`（脚本侧映射成空数组）。
    fn spatial_position(&self, key: &str) -> Option<[f64; 3]> {
        match self.execute(AudioReq::SpatialPosition { key }) {
            AudioRsp::Floats(v) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        }
    }

    fn spatial_set_model(&self, key: &str, model: &str) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetModel { key, model }))
    }

    fn spatial_model(&self, key: &str) -> String {
        as_text_a(self.execute(AudioReq::SpatialModel { key }))
    }

    fn spatial_set_doppler(&self, key: &str, factor: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetDoppler { key, factor }))
    }

    fn spatial_doppler(&self, key: &str) -> f64 {
        as_float_a(self.execute(AudioReq::SpatialDoppler { key }))
    }

    fn spatial_gain(&self, key: &str) -> f64 {
        as_float_a(self.execute(AudioReq::SpatialGain { key }))
    }

    fn spatial_rate(&self, key: &str) -> f64 {
        as_float_a(self.execute(AudioReq::SpatialRate { key }))
    }

    /// 未注册返回 `-1.0`。
    fn spatial_distance(&self, key: &str) -> f64 {
        as_float_a(self.execute(AudioReq::SpatialDistance { key }))
    }

    fn spatial_node(&self, key: &str) -> String {
        as_text_a(self.execute(AudioReq::SpatialNode { key }))
    }

    fn spatial_set_listener(&self, pos: [f64; 3], forward: [f64; 3]) {
        self.execute(AudioReq::SpatialSetListener { pos, forward });
    }

    /// 听者位姿：`[px, py, pz, fx, fy, fz]`。
    fn spatial_listener(&self) -> [f64; 6] {
        match self.execute(AudioReq::SpatialListener) {
            AudioRsp::Pose { position, forward } => [
                position[0],
                position[1],
                position[2],
                forward[0],
                forward[1],
                forward[2],
            ],
            _ => [0.0; 6],
        }
    }

    fn spatial_set_enabled(&self, on: bool) {
        self.execute(AudioReq::SpatialSetEnabled { on });
    }

    fn spatial_enabled(&self) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialEnabled))
    }

    fn spatial_tick(&self, dt: f64) -> i64 {
        as_int_a(self.execute(AudioReq::SpatialTick { dt }))
    }

    fn supports_speed(&self) -> bool {
        as_bool_a(self.execute(AudioReq::SupportsSpeed))
    }

    fn spatial_status_line(&self) -> String {
        as_text_a(self.execute(AudioReq::SpatialStatusLine))
    }

    // ---- 音效模式 ----

    /// 按名字切换音效模式；未知名字返回 `false` 且模式不变。
    fn set_profile(&self, name: &str) -> bool {
        as_bool_a(self.execute(AudioReq::SetProfile { name }))
    }

    /// 当前音效模式的规范名（默认 `standard`）。
    fn profile(&self) -> String {
        as_text_a(self.execute(AudioReq::Profile))
    }

    // ---- 总线 / 配置持久化 ----

    /// 指定总线播放；未知总线返回 `false`。
    fn play_on(&self, key: &str, path: &str, volume: f64, looping: bool, bus: &str) -> bool {
        as_bool_a(self.execute(AudioReq::PlayOn {
            key,
            path,
            volume,
            looping,
            bus,
        }))
    }

    /// 设置某路总线音量；未知总线返回 `false`。
    fn set_bus_volume(&self, bus: &str, volume: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SetBusVolume { bus, volume }))
    }

    /// 读取某路总线音量；未知总线返回 `-1.0`。
    fn bus_volume(&self, bus: &str) -> f64 {
        as_float_a(self.execute(AudioReq::BusVolume { bus }))
    }

    /// 保存当前音频配置；失败返回 `false`。
    fn save_config(&self) -> bool {
        as_bool_a(self.execute(AudioReq::SaveConfig))
    }

    /// 读取并应用音频配置；文件不存在 / 失败返回 `false`。
    fn load_config(&self) -> bool {
        as_bool_a(self.execute(AudioReq::LoadConfig))
    }

    /// 设置空间化声源的 P3 效果参数；未注册的 key 返回 `false`。
    fn spatial_set_fx(
        &self,
        key: &str,
        air_absorption: f64,
        reverb_send: f64,
        reverb_radius: f64,
        hrtf: bool,
    ) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetFx {
            key,
            air_absorption,
            reverb_send,
            reverb_radius,
            hrtf,
        }))
    }

    /// 设置空间化声源的遮挡程度（0..1）；未注册 key 返回 `false`。
    fn spatial_set_occlusion(&self, key: &str, amount: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetOcclusion { key, amount }))
    }

    /// 加载外部 HRTF 数据集（目录或清单文件）；失败保留原数据集并返回 `false`。
    fn hrtf_load(&self, path: &str) -> bool {
        as_bool_a(self.execute(AudioReq::HrtfLoad { path }))
    }

    /// 当前 HRTF 来源摘要。
    fn hrtf_info(&self) -> String {
        as_text_a(self.execute(AudioReq::HrtfInfo))
    }

    /// 设置空间化声源的多路径反射能量（0..1）；未注册 key 返回 `false`。
    fn spatial_set_reflection(&self, key: &str, amount: f64) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetReflection { key, amount }))
    }

    /// 清除外部 HRTF 数据集，回退内置合成 HRIR。
    fn hrtf_clear(&self) -> bool {
        as_bool_a(self.execute(AudioReq::HrtfClear))
    }

    /// 当前 HRTF 选择（`builtin` / `demo` / 自定义路径）。
    fn hrtf_choice(&self) -> String {
        as_text_a(self.execute(AudioReq::HrtfChoice))
    }

    /// 空间化声源调试摘要（遮挡 / 反射实时值）；未注册返回空串。
    fn spatial_debug(&self, key: &str) -> String {
        as_text_a(self.execute(AudioReq::SpatialDebug { key }))
    }

    /// 设置听者频道覆盖（逗号分隔频道名；空串清除覆盖）。
    fn spatial_set_listener_channel(&self, channels: &str) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialSetListenerChannel { channels }))
    }

    /// 当前生效的听者频道串（逗号分隔）。
    fn spatial_listener_channel(&self) -> String {
        as_text_a(self.execute(AudioReq::SpatialListenerChannel))
    }

    /// 设置全局反射强度倍率（0..=1）。
    fn spatial_set_reflection_gain(&self, gain: f64) {
        self.execute(AudioReq::SpatialSetReflectionGain { gain });
    }

    /// 读取全局反射强度倍率。
    fn spatial_reflection_gain(&self) -> f64 {
        as_float_a(self.execute(AudioReq::SpatialReflectionGain))
    }

    /// 开关几何声学探针。
    fn spatial_set_probe_enabled(&self, on: bool) {
        self.execute(AudioReq::SpatialSetProbeEnabled { on });
    }

    /// 读取几何声学探针开关。
    fn spatial_probe_enabled(&self) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialProbeEnabled))
    }

    /// 最近一帧探针统计摘要（射线数 / 耗时 / LOD）。
    fn spatial_probe_stats(&self) -> String {
        as_text_a(self.execute(AudioReq::SpatialProbeStats))
    }

    /// 开关声学能量可视化（P9）。
    fn spatial_set_energy_viz(&self, on: bool) {
        self.execute(AudioReq::SpatialSetEnergyViz { on });
    }

    /// 读取声学能量可视化开关。
    fn spatial_energy_viz(&self) -> bool {
        as_bool_a(self.execute(AudioReq::SpatialEnergyViz))
    }

    /// 能量场统计摘要（网格 / 峰值）。
    fn spatial_energy_stats(&self) -> String {
        as_text_a(self.execute(AudioReq::SpatialEnergyStats))
    }
}

/// 函数式适配器（同物理：闭包即后端）。
impl<F> AudioHost for F
where
    F: for<'a> Fn(AudioReq<'a>) -> AudioRsp + 'static,
{
    fn execute(&self, req: AudioReq<'_>) -> AudioRsp {
        (self)(req)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 空实现：无声卡的宿主 / 单测的默认值，语义等同 `Audio::silent`。
pub struct NullAudioHost;

impl AudioHost for NullAudioHost {
    fn execute(&self, req: AudioReq<'_>) -> AudioRsp {
        match req {
            AudioReq::Keys | AudioReq::SpatialKeys => AudioRsp::Texts(Vec::new()),
            AudioReq::BackendName => AudioRsp::Text("silent".to_string()),
            AudioReq::LastError => AudioRsp::Text(String::new()),
            AudioReq::Profile => AudioRsp::Text("standard".to_string()),
            AudioReq::HrtfInfo => AudioRsp::Text("内置合成 HRIR".to_string()),
            AudioReq::HrtfChoice => AudioRsp::Text("builtin".to_string()),
            AudioReq::SpatialModel { .. }
            | AudioReq::SpatialNode { .. }
            | AudioReq::SpatialDebug { .. }
            | AudioReq::SpatialProbeStats
            | AudioReq::SpatialEnergyStats => AudioRsp::Text(String::new()),
            AudioReq::SpatialListenerChannel => AudioRsp::Text("default".to_string()),
            AudioReq::MasterVolume | AudioReq::BusVolume { .. } => AudioRsp::Float(1.0),
            AudioReq::SpatialDoppler { .. } | AudioReq::SpatialReflectionGain => {
                AudioRsp::Float(1.0)
            }
            AudioReq::SpatialGain { .. } | AudioReq::SpatialRate { .. } => AudioRsp::Float(1.0),
            AudioReq::SpatialDistance { .. } => AudioRsp::Float(-1.0),
            AudioReq::SpatialPosition { .. } => AudioRsp::Floats(Vec::new()),
            AudioReq::SpatialListener => AudioRsp::Pose {
                position: [0.0; 3],
                forward: [0.0, 0.0, -1.0],
            },
            AudioReq::Enabled | AudioReq::SpatialEnabled | AudioReq::SpatialProbeEnabled => {
                AudioRsp::Bool(true)
            }
            AudioReq::SpatialEnergyViz => AudioRsp::Bool(false),
            AudioReq::ActiveCount
            | AudioReq::ErrorCount
            | AudioReq::SpatialCount
            | AudioReq::SpatialTick { .. } => AudioRsp::Int(0),
            _ => AudioRsp::Bool(false),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn as_bool_a(rsp: AudioRsp) -> bool {
    matches!(rsp, AudioRsp::Bool(true))
}

fn as_int_a(rsp: AudioRsp) -> i64 {
    match rsp {
        AudioRsp::Int(v) => v,
        _ => 0,
    }
}

fn as_float_a(rsp: AudioRsp) -> f64 {
    match rsp {
        AudioRsp::Float(v) => v,
        AudioRsp::Int(v) => v as f64,
        _ => 0.0,
    }
}

fn as_text_a(rsp: AudioRsp) -> String {
    match rsp {
        AudioRsp::Text(v) => v,
        _ => String::new(),
    }
}

fn as_texts_a(rsp: AudioRsp) -> Vec<String> {
    match rsp {
        AudioRsp::Texts(v) => v,
        _ => Vec::new(),
    }
}

// ======================================================================
// 装配辅助
// ======================================================================

/// 默认静默音频（`ScriptHost::new` 三参数版用它）：不碰设备、不出声，
/// 状态行与 `Audio::silent(reason)` 同构 —— 单测 / 编辑器不需要声卡。
pub struct SilentAudioHost {
    reason: &'static str,
}

impl SilentAudioHost {
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl AudioHost for SilentAudioHost {
    fn execute(&self, req: AudioReq<'_>) -> AudioRsp {
        match req {
            AudioReq::Keys | AudioReq::SpatialKeys => AudioRsp::Texts(Vec::new()),
            AudioReq::BackendName => AudioRsp::Text("silent".to_string()),
            AudioReq::LastError => AudioRsp::Text(self.reason.to_string()),
            AudioReq::StatusLine => AudioRsp::Text(format!(
                "后端 silent / 设备 不可用（静默降级） / 在播 0（实例 0） / 总音量 1.00 / \
                 开关 开 / 空间化 0 条（开关 开） / 错误 0 / 最近 {}",
                self.reason
            )),
            AudioReq::SpatialStatusLine => {
                AudioRsp::Text(format!("空间化 0 条（开关 开） / 最近 {}", self.reason))
            }
            AudioReq::DeviceAvailable => AudioRsp::Bool(false),
            AudioReq::MasterVolume | AudioReq::BusVolume { .. } => AudioRsp::Float(1.0),
            AudioReq::Profile => AudioRsp::Text("standard".to_string()),
            AudioReq::HrtfInfo => AudioRsp::Text("内置合成 HRIR".to_string()),
            AudioReq::HrtfChoice => AudioRsp::Text("builtin".to_string()),
            AudioReq::SpatialDebug { .. } => AudioRsp::Text(String::new()),
            AudioReq::SpatialListenerChannel => AudioRsp::Text("default".to_string()),
            AudioReq::SpatialProbeStats | AudioReq::SpatialEnergyStats => {
                AudioRsp::Text(String::new())
            }
            AudioReq::Enabled | AudioReq::SpatialEnabled | AudioReq::SpatialProbeEnabled => {
                AudioRsp::Bool(true)
            }
            AudioReq::SpatialEnergyViz => AudioRsp::Bool(false),
            AudioReq::SpatialDoppler { .. } | AudioReq::SpatialReflectionGain => {
                AudioRsp::Float(1.0)
            }
            AudioReq::SpatialGain { .. } | AudioReq::SpatialRate { .. } => AudioRsp::Float(1.0),
            AudioReq::SpatialDistance { .. } => AudioRsp::Float(-1.0),
            AudioReq::SpatialModel { .. } | AudioReq::SpatialNode { .. } => {
                AudioRsp::Text(String::new())
            }
            AudioReq::SpatialPosition { .. } => AudioRsp::Floats(Vec::new()),
            AudioReq::SpatialListener => AudioRsp::Pose {
                position: [0.0; 3],
                forward: [0.0, 0.0, -1.0],
            },
            AudioReq::ActiveCount
            | AudioReq::ErrorCount
            | AudioReq::SpatialCount
            | AudioReq::SpatialTick { .. } => AudioRsp::Int(0),
            _ => AudioRsp::Bool(false),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
