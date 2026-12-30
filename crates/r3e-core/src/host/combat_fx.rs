//! 命中特效能力面（H4）：`fx_*` 脚本入口与命中表现描述符。
//!
//! 与 `CombatHost` 同一套路：`r3e-core` 只声明诉求 / 应答 / 扁平 DTO，
//! 真实现落在 `r3e-runtime` 的 `combat_fx`（模板表现档编译、限流冷却、粒子/音频/
//! 镜头震动/手柄震动的具体执行），`r3e-script` 不依赖 `r3e-combat` / 渲染 / 音频后端。
//!
//! 硬约束：
//! * DTO 只用 `f64` / `[f64; N]` / `bool` / `u32` / `u64` / `String`，不出现 `glam` / `Rc`；
//! * 默认实现与空实现永不 panic：未注入时全部手动请求返回 `false`、统计为零。

use std::any::Any;

/// 粒子表现描述（模板 `fx_profiles.<id>.vfx` 编译结果）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxVfxDto {
    pub effect: String,
    pub backend: String,
    pub ttl_sec: f64,
    pub max_active: u32,
    pub scale: f64,
    /// 粒子颜色覆盖（RGBA 0..=2）；None = 沿用粒子资产自带颜色。
    pub tint: Option<[f64; 4]>,
}

/// 音效表现描述（3D 空间化 + key 池）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxSfxDto {
    pub path: String,
    pub volume: f64,
    pub min_dist: f64,
    pub max_dist: f64,
    pub max_concurrent: u32,
    pub cooldown_sec: f64,
}

/// 镜头震动描述（trauma² 衰减 + 确定性噪声）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxShakeDto {
    pub trauma: f64,
    pub duration: f64,
    pub frequency: f64,
    pub directional: bool,
    pub fov_punch: f64,
}

/// 手柄震动描述（0..1 归一化双马达）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxRumbleDto {
    pub low: f64,
    pub high: f64,
    pub duration_ms: u32,
}

/// 单个表现档（由模板 `fx_profiles` 条目编译；`id` 保留便于统计与 key 池命名）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxProfileDto {
    pub id: String,
    pub vfx: Option<FxVfxDto>,
    pub sfx: Option<FxSfxDto>,
    pub camera_shake: Option<FxShakeDto>,
    pub rumble: Option<FxRumbleDto>,
}

/// 战斗命中产生的表现触发描述符（世界空间；宿主/自动结算直出，不经过脚本 Map）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FxCueDto {
    /// `"hit"` / `"block"` / `"guard_break"` / `"crit"`。
    pub trigger: String,
    pub attacker: String,
    pub target: String,
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub point: [f64; 3],
    pub normal: [f64; 3],
    pub damage_type: String,
    /// 命中方（hitbox）元素属性；无属性为空串。
    pub element: String,
    /// 受击方（hurtbox）元素属性；无属性为空串。
    pub hurt_element: String,
    /// 组合特效所属侧：`hit` / `hurt` / `reaction`（旧 hitbox.fx 路径固定 `hit`）。
    pub side: String,
    /// 组合反应语义标签（`overcome` / `generate` / `cancel` 等；无则空串）。
    pub relation: String,
    /// 组合/反应倍率（写入 profile 各通道缩放；旧路径固定 1.0）。
    pub fx_scale: f64,
    pub amount: f64,
    pub combo_hits: u32,
    pub profile: FxProfileDto,
}

/// 命中特效运行统计（脚本 `fx_stats()` 与无头验证探针共用）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatFxStatsDto {
    pub enabled: bool,
    pub vfx_enabled: bool,
    pub sfx_enabled: bool,
    pub shake_enabled: bool,
    pub rumble_enabled: bool,
    /// 已消费的自动命中描述符数量。
    pub cues: u64,
    pub vfx_spawned: u64,
    pub vfx_suppressed: u64,
    pub sfx_played: u64,
    pub sfx_suppressed: u64,
    pub shake_triggered: u64,
    pub rumble_triggered: u64,
    /// 被接受的手动 `fx_*` 请求数量。
    pub manual_requests: u64,
    /// 非法参数或被开关抑制的请求数量。
    pub rejected: u64,
    pub active_particles: u32,
    pub audio_keys: u32,
    pub shake_active: bool,
    pub shake_trauma: f64,
    pub shake_offset: [f64; 3],
    pub last_trigger: String,
    pub last_attacker: String,
    pub last_target: String,
    pub last_point: [f64; 3],
}

/// 脚本 / 宿主对命中特效能力面的诉求。
#[derive(Debug)]
pub enum CombatFxReq<'a> {
    /// 手动镜头震动。
    Shake {
        trauma: f64,
        duration: f64,
        frequency: f64,
        fov_punch: f64,
    },
    /// 手动手柄震动。
    Rumble {
        low: f64,
        high: f64,
        duration_ms: u32,
    },
    /// 手动生成世界坐标粒子特效（`backend` 为空 = cpu；`tint` 可选 RGBA 颜色覆盖）。
    Vfx {
        effect: &'a str,
        pos: [f64; 3],
        backend: Option<&'a str>,
        scale: f64,
        tint: Option<[f64; 4]>,
    },
    /// 手动播放 3D 音效。
    Sfx {
        path: &'a str,
        pos: [f64; 3],
        volume: f64,
        min_dist: f64,
        max_dist: f64,
    },
    /// 总开关。
    SetEnabled {
        on: bool,
    },
    Enabled,
    /// 分通道开关（`vfx` / `sfx` / `shake` / `rumble`）。
    SetChannel {
        channel: &'a str,
        on: bool,
    },
    ChannelEnabled {
        channel: &'a str,
    },
    Stats,
    /// 清空运行态（场景重载）。
    Clear,
}

/// 诉求应答。
#[derive(Debug, Clone, PartialEq)]
pub enum CombatFxRsp {
    Bool(bool),
    Stats(Box<CombatFxStatsDto>),
    Unit,
}

/// 脚本与宿主侧看到的命中特效能力面。
pub trait CombatFxHost {
    fn execute(&self, req: CombatFxReq<'_>) -> CombatFxRsp;

    fn as_any(&self) -> &dyn Any;

    fn shake(&self, trauma: f64, duration: f64, frequency: f64, fov_punch: f64) -> bool {
        matches!(
            self.execute(CombatFxReq::Shake {
                trauma,
                duration,
                frequency,
                fov_punch,
            }),
            CombatFxRsp::Bool(true)
        )
    }

    fn rumble(&self, low: f64, high: f64, duration_ms: u32) -> bool {
        matches!(
            self.execute(CombatFxReq::Rumble {
                low,
                high,
                duration_ms,
            }),
            CombatFxRsp::Bool(true)
        )
    }

    fn vfx(&self, effect: &str, pos: [f64; 3], backend: Option<&str>, scale: f64) -> bool {
        self.vfx_tinted(effect, pos, backend, scale, None)
    }

    /// 带颜色参数的手动粒子请求（`tint = Some([r, g, b, a])` 覆盖粒子初始色）。
    fn vfx_tinted(
        &self,
        effect: &str,
        pos: [f64; 3],
        backend: Option<&str>,
        scale: f64,
        tint: Option<[f64; 4]>,
    ) -> bool {
        matches!(
            self.execute(CombatFxReq::Vfx {
                effect,
                pos,
                backend,
                scale,
                tint,
            }),
            CombatFxRsp::Bool(true)
        )
    }

    fn sfx(&self, path: &str, pos: [f64; 3], volume: f64, min_dist: f64, max_dist: f64) -> bool {
        matches!(
            self.execute(CombatFxReq::Sfx {
                path,
                pos,
                volume,
                min_dist,
                max_dist,
            }),
            CombatFxRsp::Bool(true)
        )
    }

    fn set_enabled(&self, on: bool) -> bool {
        matches!(
            self.execute(CombatFxReq::SetEnabled { on }),
            CombatFxRsp::Bool(true)
        )
    }

    fn enabled(&self) -> bool {
        matches!(self.execute(CombatFxReq::Enabled), CombatFxRsp::Bool(true))
    }

    fn set_channel(&self, channel: &str, on: bool) -> bool {
        matches!(
            self.execute(CombatFxReq::SetChannel { channel, on }),
            CombatFxRsp::Bool(true)
        )
    }

    fn channel_enabled(&self, channel: &str) -> bool {
        matches!(
            self.execute(CombatFxReq::ChannelEnabled { channel }),
            CombatFxRsp::Bool(true)
        )
    }

    fn stats(&self) -> CombatFxStatsDto {
        match self.execute(CombatFxReq::Stats) {
            CombatFxRsp::Stats(s) => *s,
            _ => CombatFxStatsDto::default(),
        }
    }

    fn clear(&self) -> bool {
        matches!(self.execute(CombatFxReq::Clear), CombatFxRsp::Bool(true))
    }

    /// 帧末驱动钩子（runtime 宿主实现；默认空实现不做事）。
    fn frame_end(&self, _dt: f64) {}
}

/// 空实现：一切手动请求返回 `false`，统计为零，不 panic。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullCombatFxHost;

impl NullCombatFxHost {
    pub const fn new() -> Self {
        Self
    }
}

impl CombatFxHost for NullCombatFxHost {
    fn execute(&self, req: CombatFxReq<'_>) -> CombatFxRsp {
        match req {
            CombatFxReq::Enabled | CombatFxReq::ChannelEnabled { .. } => CombatFxRsp::Bool(false),
            CombatFxReq::Stats => CombatFxRsp::Stats(Box::default()),
            CombatFxReq::Shake { .. }
            | CombatFxReq::Rumble { .. }
            | CombatFxReq::Vfx { .. }
            | CombatFxReq::Sfx { .. }
            | CombatFxReq::SetEnabled { .. }
            | CombatFxReq::SetChannel { .. }
            | CombatFxReq::Clear => CombatFxRsp::Bool(false),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// 闭包即适配器。
impl<F> CombatFxHost for F
where
    F: for<'a> Fn(CombatFxReq<'a>) -> CombatFxRsp + 'static,
{
    fn execute(&self, req: CombatFxReq<'_>) -> CombatFxRsp {
        self(req)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_fx_host_rejects_manual_and_reports_zero_stats() {
        let h = NullCombatFxHost::new();
        assert!(!h.shake(0.5, 0.2, 30.0, 0.0));
        assert!(!h.rumble(0.5, 0.5, 100));
        assert!(!h.vfx("a.ron", [0.0; 3], None, 1.0));
        assert!(!h.sfx("a.wav", [0.0; 3], 1.0, 1.0, 10.0));
        assert!(!h.set_enabled(true));
        assert!(!h.enabled());
        assert!(!h.set_channel("vfx", true));
        assert!(!h.channel_enabled("vfx"));
        assert!(!h.clear());
        assert_eq!(h.stats(), CombatFxStatsDto::default());
        h.frame_end(0.016);
        assert!(h.as_any().downcast_ref::<NullCombatFxHost>().is_some());
    }

    #[test]
    fn closure_is_a_combat_fx_host() {
        let h = |req: CombatFxReq<'_>| match req {
            CombatFxReq::Shake { trauma, .. } => CombatFxRsp::Bool(trauma > 0.0),
            CombatFxReq::ChannelEnabled { channel } => CombatFxRsp::Bool(channel == "vfx"),
            CombatFxReq::Stats => CombatFxRsp::Stats(Box::new(CombatFxStatsDto {
                cues: 2,
                vfx_spawned: 1,
                ..CombatFxStatsDto::default()
            })),
            _ => CombatFxRsp::Bool(false),
        };
        assert!(h.shake(0.3, 0.2, 28.0, 0.0));
        assert!(!h.shake(0.0, 0.2, 28.0, 0.0));
        assert!(h.channel_enabled("vfx"));
        assert!(!h.channel_enabled("sfx"));
        assert_eq!(h.stats().cues, 2);
        assert_eq!(h.stats().vfx_spawned, 1);
    }
}
