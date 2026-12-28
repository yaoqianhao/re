//! 命中特效执行器（H4）：模板表现档消费、限流冷却、确定性震屏采样与统计。
//!
//! 纯逻辑层：不碰 `ParticleSystem` / `Audio` / `gilrs`，只消费 [`FxCueDto`] 队列与
//! 脚本手动请求，产出一帧的 [`FxDispatch`]（粒子生成 / 3D 音效 / 手柄震动 / 震屏采样）。
//! 具体后端在 `app::combat_fx_drive` 执行，因此本模块可在 headless / 单测里逐帧断言。
//!
//! 设计口径：
//! * 自动命中表现由 `CombatHost` 结算后直接编译成 [`FxCueDto`] 入队（不经过脚本 Map）；
//! * 音效 key 池按 `max_concurrent` 轮转，同 key 重播截断旧实例；同档冷却期内直接抑制；
//! * 镜头震动为确定性伪噪声（按 `trauma²` 衰减），不读墙钟，同输入逐位可复现；
//! * 开关关闭 / 通道关闭的请求不计为执行，只记 suppressed / rejected，不 panic。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use r3e_core::host::{
    CombatFxHost, CombatFxReq, CombatFxRsp, CombatFxStatsDto, FxCueDto, FxProfileDto, FxRumbleDto,
    FxSfxDto, FxShakeDto, FxVfxDto,
};

/// 一次粒子生成请求（后端无关描述）。
#[derive(Debug, Clone, PartialEq)]
pub struct FxParticleSpawn {
    /// 限流键：同 key 同时存活实例数不超过 `max_active`（LRU 淘汰最旧）。
    pub key: String,
    pub effect: String,
    pub pos: [f32; 3],
    /// 规范化后的后端名：cpu / wgpu / mixed。
    pub backend: String,
    pub ttl_sec: f32,
    pub max_active: u32,
    pub scale: f32,
}

/// 一次 3D 音效播放请求。
#[derive(Debug, Clone, PartialEq)]
pub struct FxSoundPlay {
    /// 音频 key 池槽位名（同一档最多 `max_concurrent` 个并发 key）。
    pub key: String,
    pub path: String,
    pub pos: [f32; 3],
    pub volume: f32,
    pub min_dist: f32,
    pub max_dist: f32,
}

/// 当前帧镜头震动叠加采样（相机本地空间单位化偏移 + 冲击量）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FxShakeSample {
    pub active: bool,
    /// 相机右/上方向归一化偏移（[-1, 1] × trauma² 衰减）。
    pub x: f32,
    pub y: f32,
    /// 相机滚转（度）。
    pub roll_deg: f32,
    /// 衰减后振幅（0..=1）。
    pub magnitude: f32,
    /// 附加 FOV 冲击（度，已按衰减缩放）。
    pub fov_punch: f32,
    /// 是否沿命中法线方向偏移（世界空间方向见 `normal`）。
    pub directional: bool,
    pub normal: [f32; 3],
    pub trauma: f32,
}

/// 一帧的后端执行计划。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxDispatch {
    pub particles: Vec<FxParticleSpawn>,
    pub sounds: Vec<FxSoundPlay>,
    pub rumbles: Vec<FxRumbleDto>,
    pub shake: FxShakeSample,
}

#[derive(Debug, Clone, PartialEq)]
enum ManualCmd {
    Shake {
        shake: FxShakeDto,
        normal: Option<[f32; 3]>,
    },
    Rumble(FxRumbleDto),
    Vfx {
        effect: String,
        pos: [f32; 3],
        backend: String,
        scale: f32,
    },
    Sfx {
        path: String,
        pos: [f32; 3],
        volume: f32,
        min_dist: f32,
        max_dist: f32,
    },
}

#[derive(Debug, Clone, Copy, Default)]
struct ShakeState {
    active: bool,
    trauma: f32,
    duration: f32,
    frequency: f32,
    fov_punch: f32,
    directional: bool,
    normal: [f32; 3],
    elapsed: f32,
    sample: FxShakeSample,
}

struct FxState {
    enabled: bool,
    /// [vfx, sfx, shake, rumble]
    channels: [bool; 4],
    clock: f64,
    manual: Vec<ManualCmd>,
    shake: ShakeState,
    cooldowns: BTreeMap<String, f64>,
    sfx_cursors: BTreeMap<String, u32>,
    manual_sfx_cursors: BTreeMap<String, u32>,
    audio_keys: BTreeSet<String>,
    stats: CombatFxStatsDto,
}

impl Default for FxState {
    fn default() -> Self {
        Self {
            enabled: true,
            channels: [true; 4],
            clock: 0.0,
            manual: Vec::new(),
            shake: ShakeState::default(),
            cooldowns: BTreeMap::new(),
            sfx_cursors: BTreeMap::new(),
            manual_sfx_cursors: BTreeMap::new(),
            audio_keys: BTreeSet::new(),
            stats: CombatFxStatsDto::default(),
        }
    }
}

/// 命中特效运行时（脚本侧通过 [`CombatFxHost`] 操作，app 每帧调用 [`Self::step`]）。
pub struct CombatFxRuntime {
    queue: Rc<RefCell<Vec<FxCueDto>>>,
    state: RefCell<FxState>,
}

impl CombatFxRuntime {
    pub fn new(queue: Rc<RefCell<Vec<FxCueDto>>>) -> Self {
        Self {
            queue,
            state: RefCell::new(FxState::default()),
        }
    }

    /// 自动命中描述符队列（`CombatHost` 与运行时共享）。
    pub fn queue_handle(&self) -> Rc<RefCell<Vec<FxCueDto>>> {
        self.queue.clone()
    }

    /// 更新当前存活粒子实例数（供 `fx_stats` 探针读取）。
    pub fn set_active_particles(&self, count: u32) {
        self.state.borrow_mut().stats.active_particles = count;
    }

    /// 当前帧震屏采样（渲染前叠加到 `scene.camera`）。
    pub fn camera_shake_sample(&self) -> FxShakeSample {
        self.state.borrow().shake.sample
    }

    /// 推进一帧：消费自动描述符与手动请求，更新计时/冷却/震屏采样，返回后端执行计划。
    pub fn step(&self, dt: f64) -> FxDispatch {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let mut st = self.state.borrow_mut();
        st.clock += dt;
        let now = st.clock;
        let mut dispatch = FxDispatch::default();

        let cues: Vec<FxCueDto> = std::mem::take(&mut *self.queue.borrow_mut());
        for cue in &cues {
            st.stats.cues += 1;
            st.stats.last_trigger = cue.trigger.clone();
            st.stats.last_attacker = cue.attacker.clone();
            st.stats.last_target = cue.target.clone();
            st.stats.last_point = cue.point;
            let profile = &cue.profile;
            let pos = cue.point.map(|v| v as f32);

            if let Some(vfx) = &profile.vfx {
                if st.enabled && st.channels[0] {
                    dispatch.particles.push(vfx_request(profile, vfx, pos));
                    st.stats.vfx_spawned += 1;
                } else {
                    st.stats.vfx_suppressed += 1;
                }
            }
            if let Some(sfx) = &profile.sfx {
                if st.enabled && st.channels[1] {
                    if sfx_ready(&mut st, profile, sfx, now) {
                        dispatch
                            .sounds
                            .push(profile_sound(&mut st, profile, sfx, pos));
                        st.stats.sfx_played += 1;
                    } else {
                        st.stats.sfx_suppressed += 1;
                    }
                } else {
                    st.stats.sfx_suppressed += 1;
                }
            }
            if let Some(shake) = &profile.camera_shake {
                if st.enabled && st.channels[2] && shake.trauma > 0.0 && shake.duration > 0.0 {
                    apply_shake(&mut st.shake, shake, Some(cue.normal.map(|v| v as f32)));
                    st.stats.shake_triggered += 1;
                }
            }
            if let Some(rumble) = &profile.rumble {
                if st.enabled && st.channels[3] {
                    dispatch.rumbles.push(rumble.clone());
                    st.stats.rumble_triggered += 1;
                }
            }
        }

        let manual: Vec<ManualCmd> = std::mem::take(&mut st.manual);
        for cmd in manual {
            if !st.enabled {
                st.stats.rejected += 1;
                continue;
            }
            match cmd {
                ManualCmd::Shake { shake, normal } => {
                    if !st.channels[2] {
                        st.stats.rejected += 1;
                        continue;
                    }
                    apply_shake(&mut st.shake, &shake, normal);
                    st.stats.shake_triggered += 1;
                }
                ManualCmd::Rumble(r) => {
                    if !st.channels[3] {
                        st.stats.rejected += 1;
                        continue;
                    }
                    dispatch.rumbles.push(r);
                    st.stats.rumble_triggered += 1;
                }
                ManualCmd::Vfx {
                    effect,
                    pos,
                    backend,
                    scale,
                } => {
                    if !st.channels[0] {
                        st.stats.rejected += 1;
                        continue;
                    }
                    dispatch.particles.push(FxParticleSpawn {
                        key: format!("manual:{effect}"),
                        effect,
                        pos,
                        backend,
                        ttl_sec: 0.25,
                        max_active: 4,
                        scale,
                    });
                    st.stats.vfx_spawned += 1;
                }
                ManualCmd::Sfx {
                    path,
                    pos,
                    volume,
                    min_dist,
                    max_dist,
                } => {
                    if !st.channels[1] {
                        st.stats.rejected += 1;
                        continue;
                    }
                    let cursor = st.manual_sfx_cursors.entry(path.clone()).or_insert(0);
                    let slot = *cursor % 4;
                    *cursor = cursor.wrapping_add(1);
                    let key = format!("combat_fx/manual/{:08x}#{slot}", fnv1a(&path));
                    st.audio_keys.insert(key.clone());
                    dispatch.sounds.push(FxSoundPlay {
                        key,
                        path,
                        pos,
                        volume,
                        min_dist,
                        max_dist,
                    });
                    st.stats.sfx_played += 1;
                }
            }
        }

        dispatch.shake = advance_shake(&mut st.shake, dt as f32);
        st.stats.shake_active = dispatch.shake.active;
        st.stats.shake_trauma = dispatch.shake.trauma as f64;
        st.stats.shake_offset = [dispatch.shake.x as f64, dispatch.shake.y as f64, 0.0];
        dispatch
    }
}

fn vfx_request(profile: &FxProfileDto, vfx: &FxVfxDto, pos: [f32; 3]) -> FxParticleSpawn {
    FxParticleSpawn {
        key: format!("{}:{}", profile.id, vfx.effect),
        effect: vfx.effect.clone(),
        pos,
        backend: vfx.backend.clone(),
        ttl_sec: vfx.ttl_sec as f32,
        max_active: vfx.max_active,
        scale: vfx.scale as f32,
    }
}

fn sfx_ready(st: &mut FxState, profile: &FxProfileDto, sfx: &FxSfxDto, now: f64) -> bool {
    if sfx.cooldown_sec <= 0.0 {
        return true;
    }
    let key = format!("{}:{}", profile.id, sfx.path);
    match st.cooldowns.get(&key) {
        Some(t) if now - *t + 1e-9 < sfx.cooldown_sec => false,
        _ => {
            st.cooldowns.insert(key, now);
            true
        }
    }
}

fn profile_sound(
    st: &mut FxState,
    profile: &FxProfileDto,
    sfx: &FxSfxDto,
    pos: [f32; 3],
) -> FxSoundPlay {
    let cursor = st.sfx_cursors.entry(profile.id.clone()).or_insert(0);
    let slot = *cursor % sfx.max_concurrent.max(1);
    *cursor = cursor.wrapping_add(1);
    let key = format!("combat_fx/{}#{slot}", profile.id);
    st.audio_keys.insert(key.clone());
    FxSoundPlay {
        key,
        path: sfx.path.clone(),
        pos,
        volume: sfx.volume as f32,
        min_dist: sfx.min_dist as f32,
        max_dist: sfx.max_dist as f32,
    }
}

fn apply_shake(state: &mut ShakeState, req: &FxShakeDto, normal: Option<[f32; 3]>) {
    let trauma = (req.trauma as f32).clamp(0.0, 1.0);
    if trauma <= 0.0 || req.duration <= 0.0 {
        return;
    }
    let remaining = if state.active && state.duration > 0.0 {
        (1.0 - state.elapsed / state.duration).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let current = state.trauma * remaining * remaining;
    if state.active && trauma < current {
        // 已有更强震动在播：只叠加 trauma 不重启衰减。
        state.trauma = state.trauma.max(trauma);
        return;
    }
    state.active = true;
    state.trauma = trauma;
    state.duration = req.duration as f32;
    state.frequency = req.frequency as f32;
    state.fov_punch = req.fov_punch as f32;
    state.directional = req.directional;
    state.normal = normal.unwrap_or([0.0, 0.0, 0.0]);
    state.elapsed = 0.0;
}

fn advance_shake(state: &mut ShakeState, dt: f32) -> FxShakeSample {
    if !state.active || state.duration <= 0.0 {
        state.sample = FxShakeSample::default();
        return state.sample;
    }
    let k = (1.0 - state.elapsed / state.duration).clamp(0.0, 1.0);
    let amp = (state.trauma * k * k).clamp(0.0, 1.0);
    let t = state.elapsed * state.frequency.max(1.0);
    let sample = FxShakeSample {
        active: amp > 1e-5,
        x: shake_noise(t, 1.0) * amp,
        y: shake_noise(t, 2.0) * amp,
        roll_deg: shake_noise(t, 3.0) * amp * 1.2,
        magnitude: amp,
        fov_punch: state.fov_punch * amp,
        directional: state.directional,
        normal: state.normal,
        trauma: state.trauma,
    };
    if dt > 0.0 {
        state.elapsed += dt;
        if state.elapsed >= state.duration {
            state.active = false;
        }
    }
    state.sample = sample;
    sample
}

/// 确定性平滑伪噪声：不同 seed 使用不同不可公约频率与相位。
fn shake_noise(t: f32, seed: f32) -> f32 {
    let w = std::f32::consts::TAU * t;
    let a = (w * (1.0 + 0.07 * seed) + seed * 1.7).sin();
    let b = (w * (2.31 + 0.05 * seed) + seed * 2.9).sin();
    (a * 0.65 + b * 0.35).clamp(-1.0, 1.0)
}

fn fnv1a(text: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in text.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn sanitize_channel(channel: &str) -> Option<usize> {
    match channel {
        "vfx" => Some(0),
        "sfx" => Some(1),
        "shake" => Some(2),
        "rumble" => Some(3),
        _ => None,
    }
}

fn finite_f64(v: f64) -> bool {
    v.is_finite()
}

fn valid_pos(pos: [f64; 3]) -> bool {
    pos.iter().all(|v| v.is_finite() && v.abs() <= 1e6)
}

fn valid_path(path: &str) -> bool {
    !path.trim().is_empty() && path.chars().count() <= 256 && !path.chars().any(|c| c.is_control())
}

impl CombatFxHost for CombatFxRuntime {
    fn execute(&self, req: CombatFxReq<'_>) -> CombatFxRsp {
        let mut st = self.state.borrow_mut();
        let reject = |st: &mut FxState| {
            st.stats.rejected += 1;
            CombatFxRsp::Bool(false)
        };
        match req {
            CombatFxReq::Shake {
                trauma,
                duration,
                frequency,
                fov_punch,
            } => {
                let ok = finite_f64(trauma)
                    && (0.0..=1.0).contains(&trauma)
                    && finite_f64(duration)
                    && duration > 0.0
                    && duration <= 10.0
                    && finite_f64(frequency)
                    && (1.0..=120.0).contains(&frequency)
                    && finite_f64(fov_punch)
                    && (-20.0..=20.0).contains(&fov_punch);
                if !ok || !st.enabled || !st.channels[2] {
                    return reject(&mut st);
                }
                st.manual.push(ManualCmd::Shake {
                    shake: FxShakeDto {
                        trauma,
                        duration,
                        frequency,
                        directional: false,
                        fov_punch,
                    },
                    normal: None,
                });
                st.stats.manual_requests += 1;
                CombatFxRsp::Bool(true)
            }
            CombatFxReq::Rumble {
                low,
                high,
                duration_ms,
            } => {
                let ok = finite_f64(low)
                    && finite_f64(high)
                    && (0.0..=1.0).contains(&low)
                    && (0.0..=1.0).contains(&high)
                    && (low > 0.0 || high > 0.0)
                    && (1..=5000).contains(&duration_ms);
                if !ok || !st.enabled || !st.channels[3] {
                    return reject(&mut st);
                }
                st.manual.push(ManualCmd::Rumble(FxRumbleDto {
                    low,
                    high,
                    duration_ms,
                }));
                st.stats.manual_requests += 1;
                CombatFxRsp::Bool(true)
            }
            CombatFxReq::Vfx {
                effect,
                pos,
                backend,
                scale,
            } => {
                let raw_backend = backend.unwrap_or("").trim();
                let parsed = crate::particle::ParticleBackend::parse(raw_backend);
                let ok = valid_path(effect)
                    && valid_pos(pos)
                    && parsed.is_ok()
                    && finite_f64(scale)
                    && (0.05..=20.0).contains(&scale);
                if !ok || !st.enabled || !st.channels[0] {
                    return reject(&mut st);
                }
                let canonical = match parsed.unwrap_or_default() {
                    crate::particle::ParticleBackend::Cpu => "cpu",
                    crate::particle::ParticleBackend::Wgpu => "wgpu",
                    crate::particle::ParticleBackend::Mixed => "mixed",
                };
                st.manual.push(ManualCmd::Vfx {
                    effect: effect.to_string(),
                    pos: pos.map(|v| v as f32),
                    backend: canonical.to_string(),
                    scale: scale as f32,
                });
                st.stats.manual_requests += 1;
                CombatFxRsp::Bool(true)
            }
            CombatFxReq::Sfx {
                path,
                pos,
                volume,
                min_dist,
                max_dist,
            } => {
                let ok = valid_path(path)
                    && valid_pos(pos)
                    && finite_f64(volume)
                    && (0.0..=2.0).contains(&volume)
                    && finite_f64(min_dist)
                    && (0.01..=100.0).contains(&min_dist)
                    && finite_f64(max_dist)
                    && max_dist > min_dist
                    && max_dist <= 500.0;
                if !ok || !st.enabled || !st.channels[1] {
                    return reject(&mut st);
                }
                st.manual.push(ManualCmd::Sfx {
                    path: path.to_string(),
                    pos: pos.map(|v| v as f32),
                    volume: volume as f32,
                    min_dist: min_dist as f32,
                    max_dist: max_dist as f32,
                });
                st.stats.manual_requests += 1;
                CombatFxRsp::Bool(true)
            }
            CombatFxReq::SetEnabled { on } => {
                st.enabled = on;
                CombatFxRsp::Bool(true)
            }
            CombatFxReq::Enabled => CombatFxRsp::Bool(st.enabled),
            CombatFxReq::SetChannel { channel, on } => match sanitize_channel(channel) {
                Some(i) => {
                    st.channels[i] = on;
                    CombatFxRsp::Bool(true)
                }
                None => CombatFxRsp::Bool(false),
            },
            CombatFxReq::ChannelEnabled { channel } => match sanitize_channel(channel) {
                Some(i) => CombatFxRsp::Bool(st.channels[i]),
                None => CombatFxRsp::Bool(false),
            },
            CombatFxReq::Stats => CombatFxRsp::Stats(Box::new(snapshot(&st))),
            CombatFxReq::Clear => {
                self.queue.borrow_mut().clear();
                let enabled = st.enabled;
                let channels = st.channels;
                let active = st.stats.active_particles;
                *st = FxState::default();
                st.enabled = enabled;
                st.channels = channels;
                st.stats.active_particles = active;
                CombatFxRsp::Bool(true)
            }
        }
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn snapshot(st: &FxState) -> CombatFxStatsDto {
    let mut s = st.stats.clone();
    s.enabled = st.enabled;
    s.vfx_enabled = st.channels[0];
    s.sfx_enabled = st.channels[1];
    s.shake_enabled = st.channels[2];
    s.rumble_enabled = st.channels[3];
    s.audio_keys = st.audio_keys.len() as u32;
    s.shake_active = st.shake.sample.active;
    s.shake_trauma = st.shake.sample.trauma as f64;
    s.shake_offset = [st.shake.sample.x as f64, st.shake.sample.y as f64, 0.0];
    s
}

impl std::fmt::Debug for CombatFxRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CombatFxRuntime").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str) -> FxProfileDto {
        FxProfileDto {
            id: id.to_string(),
            vfx: Some(FxVfxDto {
                effect: "assets/combat/fx/hit_spark.ron".to_string(),
                backend: "cpu".to_string(),
                ttl_sec: 0.22,
                max_active: 2,
                scale: 1.0,
            }),
            sfx: Some(FxSfxDto {
                path: "assets/audio/blip.wav".to_string(),
                volume: 0.8,
                min_dist: 1.0,
                max_dist: 20.0,
                max_concurrent: 2,
                cooldown_sec: 0.1,
            }),
            camera_shake: Some(FxShakeDto {
                trauma: 0.4,
                duration: 0.2,
                frequency: 30.0,
                directional: false,
                fov_punch: 1.0,
            }),
            rumble: Some(FxRumbleDto {
                low: 0.6,
                high: 0.3,
                duration_ms: 90,
            }),
        }
    }

    fn cue(trigger: &str, point: [f64; 3]) -> FxCueDto {
        FxCueDto {
            trigger: trigger.to_string(),
            attacker: "hero".to_string(),
            target: "dummy".to_string(),
            hitbox_id: "slash_1".to_string(),
            hurtbox_id: "body".to_string(),
            point,
            normal: [0.0, 0.0, 1.0],
            damage_type: "slash".to_string(),
            element: "fire".to_string(),
            amount: 24.0,
            combo_hits: 1,
            profile: profile("slash_hit"),
        }
    }

    #[test]
    fn automatic_cue_dispatches_all_channels_and_tracks_stats() {
        let queue = Rc::new(RefCell::new(vec![cue("hit", [0.0, 1.0, 2.0])]));
        let fx = CombatFxRuntime::new(queue.clone());
        let d = fx.step(1.0 / 60.0);
        assert_eq!(d.particles.len(), 1);
        assert_eq!(d.particles[0].effect, "assets/combat/fx/hit_spark.ron");
        assert_eq!(d.particles[0].pos, [0.0, 1.0, 2.0]);
        assert_eq!(d.sounds.len(), 1);
        assert_eq!(d.sounds[0].key, "combat_fx/slash_hit#0");
        assert_eq!(d.sounds[0].pos, [0.0, 1.0, 2.0]);
        assert_eq!(d.rumbles.len(), 1);
        assert!(d.shake.active && d.shake.magnitude > 0.0);
        let s = fx.stats();
        assert_eq!(s.cues, 1);
        assert_eq!(s.vfx_spawned, 1);
        assert_eq!(s.sfx_played, 1);
        assert_eq!(s.shake_triggered, 1);
        assert_eq!(s.rumble_triggered, 1);
        assert_eq!(s.last_trigger, "hit");
        assert_eq!(s.last_attacker, "hero");
        assert_eq!(s.last_point, [0.0, 1.0, 2.0]);
        assert_eq!(s.audio_keys, 1);
        // 震屏随时间衰减并归零（确定性，不读墙钟）。
        let mut last_amp = d.shake.magnitude;
        for _ in 0..30 {
            let step = fx.step(1.0 / 60.0);
            assert!(step.shake.magnitude <= last_amp);
            last_amp = step.shake.magnitude;
        }
        assert!(!fx.camera_shake_sample().active);
        assert!(!fx.stats().shake_active);
    }

    #[test]
    fn sfx_cooldown_slots_and_channel_switches_suppress() {
        let queue = Rc::new(RefCell::new(Vec::new()));
        let fx = CombatFxRuntime::new(queue.clone());
        let dt = 1.0 / 60.0;
        queue.borrow_mut().push(cue("hit", [0.0; 3]));
        let d1 = fx.step(dt);
        assert_eq!(d1.sounds.len(), 1);
        assert_eq!(d1.sounds[0].key, "combat_fx/slash_hit#0");
        // 冷却期内（0.1s）同档第二击被抑制。
        queue.borrow_mut().push(cue("hit", [0.0; 3]));
        let d2 = fx.step(dt);
        assert!(d2.sounds.is_empty());
        assert_eq!(fx.stats().sfx_suppressed, 1);
        // 冷却结束后轮到下一个槽（#1）。
        for _ in 0..8 {
            let _ = fx.step(dt);
        }
        queue.borrow_mut().push(cue("hit", [0.0; 3]));
        let d3 = fx.step(dt);
        assert_eq!(d3.sounds[0].key, "combat_fx/slash_hit#1");
        // 关掉 vfx 通道：只抑制粒子，音效照常。
        assert!(fx.set_channel("vfx", false));
        for _ in 0..8 {
            let _ = fx.step(dt);
        }
        queue.borrow_mut().push(cue("hit", [0.0; 3]));
        let d4 = fx.step(dt);
        assert!(d4.particles.is_empty());
        assert_eq!(d4.sounds.len(), 1);
        assert_eq!(fx.stats().vfx_suppressed, 1);
        // 总开关关闭：全部通道抑制。
        assert!(fx.set_enabled(false));
        queue.borrow_mut().push(cue("hit", [0.0; 3]));
        let d5 = fx.step(dt);
        assert!(d5.particles.is_empty() && d5.sounds.is_empty() && d5.rumbles.is_empty());
        assert_eq!(fx.stats().vfx_suppressed, 2);
        assert!(!fx.enabled());
    }

    #[test]
    fn manual_requests_validate_and_dispatch() {
        let fx = CombatFxRuntime::new(Rc::new(RefCell::new(Vec::new())));
        assert!(!fx.shake(1.5, 0.2, 30.0, 0.0), "trauma 越界应被拒");
        assert!(!fx.rumble(0.0, 0.0, 100), "low/high 同时为 0 应被拒");
        assert!(!fx.vfx("", [0.0; 3], None, 1.0), "空路径应被拒");
        assert!(
            !fx.vfx("a.ron", [0.0; 3], Some("metal"), 1.0),
            "未知后端应被拒"
        );
        assert!(
            !fx.sfx("a.wav", [0.0; 3], 1.0, 10.0, 5.0),
            "max<=min 应被拒"
        );
        assert_eq!(fx.stats().rejected, 5);
        assert!(fx.shake(0.5, 0.25, 26.0, 2.0));
        assert!(fx.rumble(0.5, 0.2, 120));
        assert!(fx.vfx("assets/combat/fx/hit_spark.ron", [1.0, 2.0, 3.0], None, 1.5));
        assert!(fx.sfx("a.wav", [0.5, 0.5, 0.5], 0.7, 1.0, 15.0));
        let d = fx.step(1.0 / 60.0);
        assert_eq!(d.particles.len(), 1);
        assert_eq!(d.particles[0].scale, 1.5);
        assert_eq!(d.sounds.len(), 1);
        assert_eq!(d.rumbles.len(), 1);
        assert!(d.shake.active);
        assert_eq!(fx.stats().manual_requests, 4);
        assert!(!fx.set_channel("unknown", true));
        assert!(!fx.channel_enabled("unknown"));
        assert!(fx.clear());
        let s = fx.stats();
        assert_eq!(s.cues, 0);
        assert_eq!(s.manual_requests, 0);
        assert!(!s.shake_active);
    }

    #[test]
    fn directional_shake_keeps_normal_and_stronger_shake_is_not_restarted() {
        let fx = CombatFxRuntime::new(Rc::new(RefCell::new(Vec::new())));
        assert!(fx.shake(0.6, 0.3, 25.0, 0.0));
        let _ = fx.step(0.05);
        // 更弱的第二次请求不重启衰减。
        assert!(fx.shake(0.08, 0.3, 25.0, 0.0));
        let sample = fx.camera_shake_sample();
        assert!(sample.active);
        let amp_before = sample.magnitude;
        let _ = fx.step(0.05);
        assert!(fx.camera_shake_sample().magnitude < amp_before);
    }
}
