use crate::channel::FaceChannel;
use crate::mixer::FaceState;

/// 面部状态来源的统一抽象：预设、面捕、眨眼、口型都实现它。
pub trait FaceDriver {
    fn name(&self) -> &str;
    /// 推进 dt 秒并返回当前面部位姿。
    fn update(&mut self, dt: f32) -> FaceState;
}

/// 固定姿态（用于编辑器里摆表情做标定）。
pub struct StaticDriver {
    name: String,
    state: FaceState,
}

impl StaticDriver {
    pub fn new(state: FaceState) -> Self {
        Self {
            name: "static".into(),
            state,
        }
    }

    pub fn set(&mut self, state: FaceState) {
        self.state = state;
    }
}

impl FaceDriver for StaticDriver {
    fn name(&self) -> &str {
        &self.name
    }

    fn update(&mut self, _dt: f32) -> FaceState {
        self.state.clone()
    }
}

/// 程序化眨眼：不依赖外部数据，保证角色"活着"。
/// 曲线为 关→微停→开的三角包络，比纯 sine 更接近真实眨眼。
pub struct BlinkDriver {
    pub enabled: bool,
    /// 两次眨眼的间隔范围（秒）。
    pub interval_range: (f32, f32),
    /// 单次眨眼总时长（秒）。
    pub duration: f32,
    /// 左右眼是否同步（false 时左右各带 30~80ms 延迟）。
    pub synchronous: bool,
    phase: f32,
    wait: f32,
    seed: u32,
    left: f32,
    right: f32,
}

impl Default for BlinkDriver {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_range: (2.5, 6.5),
            duration: 0.16,
            synchronous: true,
            phase: -1.0,
            wait: 1.5,
            seed: 0x9E37_79B9,
            left: 0.0,
            right: 0.0,
        }
    }
}

impl BlinkDriver {
    pub fn new() -> Self {
        Self::default()
    }

    fn rand01(&mut self) -> f32 {
        // xorshift32，避免引入 rand 依赖
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x % 10_000) as f32 / 10_000.0
    }

    fn envelope(&self, phase: f32) -> f32 {
        if !(0.0..=1.0).contains(&phase) {
            return 0.0;
        }
        if phase < 0.4 {
            // 闭合
            smoothstep(phase / 0.4)
        } else if phase < (0.4 + 0.1) {
            1.0
        } else {
            // 睁开
            1.0 - smoothstep((phase - 0.5) / 0.5)
        }
    }

    pub fn current(&self) -> (f32, f32) {
        (self.left, self.right)
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl FaceDriver for BlinkDriver {
    fn name(&self) -> &str {
        "blink"
    }

    fn update(&mut self, dt: f32) -> FaceState {
        let mut state = FaceState::neutral();
        if !self.enabled {
            self.left = 0.0;
            self.right = 0.0;
            return state;
        }

        if self.phase < 0.0 {
            self.wait -= dt;
            if self.wait <= 0.0 {
                let (a, b) = self.interval_range;
                let r = self.rand01();
                self.wait = a + (b - a) * r;
                self.phase = 0.0;
            }
        } else {
            self.phase += dt / self.duration.max(1e-3);
            if self.phase > 1.0 {
                self.phase = -1.0;
                self.left = 0.0;
                self.right = 0.0;
            } else {
                let e = self.envelope(self.phase);
                self.left = e;
                self.right = if self.synchronous {
                    e
                } else {
                    self.envelope(self.phase - 0.05)
                };
            }
        }

        state.set(FaceChannel::from_name("eyeBlinkLeft").unwrap(), self.left);
        state.set(FaceChannel::from_name("eyeBlinkRight").unwrap(), self.right);
        state
    }
}

/// 口型驱动：吃一个外部音频包络（0..1），输出下颌与口型通道。
/// 真正的音素映射（ML 驱动）应实现 `FaceDriver` 后替换本类，接口不变。
pub struct LipSyncDriver {
    pub amplitude: f32,
    pub gain: f32,
    /// 平滑半衰期（秒），避免逐帧跳变。
    pub smoothing: f32,
    current: f32,
}

impl Default for LipSyncDriver {
    fn default() -> Self {
        Self {
            amplitude: 0.0,
            gain: 1.15,
            smoothing: 0.045,
            current: 0.0,
        }
    }
}

impl LipSyncDriver {
    pub fn new() -> Self {
        Self::default()
    }
}

impl FaceDriver for LipSyncDriver {
    fn name(&self) -> &str {
        "lipsync"
    }

    fn update(&mut self, dt: f32) -> FaceState {
        let target = (self.amplitude * self.gain).clamp(0.0, 1.0);
        let alpha = if self.smoothing <= 1e-5 {
            1.0
        } else {
            1.0 - 0.5f32.powf(dt / self.smoothing)
        };
        self.current += (target - self.current) * alpha;

        let mut state = FaceState::neutral();
        state.set(FaceChannel::from_name("jawOpen").unwrap(), self.current);
        // 音量大时嘴角轻微外拉，模拟开口时的口型变化
        let stretch = (self.current * 0.25).min(0.3);
        if stretch > 1e-4 {
            state.set(FaceChannel::from_name("mouthStretchLeft").unwrap(), stretch);
            state.set(
                FaceChannel::from_name("mouthStretchRight").unwrap(),
                stretch,
            );
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blink_eventually_fires() {
        let mut d = BlinkDriver::new();
        d.interval_range = (0.1, 0.1);
        let mut peak = 0.0f32;
        for _ in 0..200 {
            let s = d.update(0.01);
            peak = peak.max(s.get(FaceChannel::from_name("eyeBlinkLeft").unwrap()));
        }
        assert!(peak > 0.9, "blink never reached full closure: {peak}");
    }

    #[test]
    fn lipsync_smooths() {
        let mut d = LipSyncDriver::new();
        d.amplitude = 1.0;
        let mut last = 0.0;
        for _ in 0..60 {
            last = d
                .update(0.016)
                .get(FaceChannel::from_name("jawOpen").unwrap());
        }
        assert!(last > 0.9 && last <= 1.0);
    }
}
