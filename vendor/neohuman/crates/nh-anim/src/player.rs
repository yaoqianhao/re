use crate::pose::Pose;
use crate::sequence::AnimSequence;
use nh_skeleton::Skeleton;

/// 播放器：只管时间推进，采样交给 `AnimSequence`。
#[derive(Clone, Debug)]
pub struct AnimPlayer {
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
}

impl Default for AnimPlayer {
    fn default() -> Self {
        Self {
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: false,
        }
    }
}

impl AnimPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.time = 0.0;
    }

    pub fn seek(&mut self, time: f32, duration: f32) {
        self.time = if duration > 0.0 {
            time.clamp(0.0, duration)
        } else {
            0.0
        };
    }

    /// 推进时间，返回是否播放结束（非循环）。
    pub fn advance(&mut self, dt: f32, duration: f32) -> bool {
        if !self.playing || duration <= 0.0 {
            return false;
        }
        self.time += dt * self.speed;
        if self.looping {
            let mut t = self.time % duration;
            if t < 0.0 {
                t += duration;
            }
            self.time = t;
            false
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
            true
        } else if self.time < 0.0 {
            self.time = 0.0;
            self.playing = false;
            true
        } else {
            false
        }
    }

    pub fn sample(&self, sequence: &AnimSequence, skeleton: &Skeleton) -> Pose {
        sequence.sample(skeleton, self.time)
    }
}

/// 1D 混合空间（UE BlendSpace1D 的简化版）：按标量参数在多个序列间插值。
#[derive(Clone, Debug, Default)]
pub struct BlendSpace1D {
    /// (参数值, 序列索引)，参数值需升序。
    pub samples: Vec<(f32, usize)>,
}

impl BlendSpace1D {
    pub fn add(&mut self, param: f32, sequence_index: usize) {
        self.samples.push((param, sequence_index));
        self.samples.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    }

    /// 返回参与混合的 (序列索引, 权重)。
    pub fn weights(&self, param: f32) -> Vec<(usize, f32)> {
        if self.samples.is_empty() {
            return Vec::new();
        }
        if param <= self.samples[0].0 {
            return vec![(self.samples[0].1, 1.0)];
        }
        let last = self.samples.len() - 1;
        if param >= self.samples[last].0 {
            return vec![(self.samples[last].1, 1.0)];
        }
        for i in 0..last {
            let (p0, s0) = self.samples[i];
            let (p1, s1) = self.samples[i + 1];
            if param >= p0 && param <= p1 {
                let span = (p1 - p0).abs();
                let alpha = if span > 1e-6 {
                    (param - p0) / span
                } else {
                    0.0
                };
                return vec![(s0, 1.0 - alpha), (s1, alpha)];
            }
        }
        vec![(self.samples[last].1, 1.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_space_interpolates() {
        let mut bs = BlendSpace1D::default();
        bs.add(0.0, 0);
        bs.add(100.0, 1);
        let w = bs.weights(25.0);
        assert_eq!(w.len(), 2);
        assert!((w[0].1 - 0.75).abs() < 1e-5);
        assert!((w[1].1 - 0.25).abs() < 1e-5);
    }

    #[test]
    fn player_loops() {
        let mut p = AnimPlayer::new();
        p.play();
        assert!(!p.advance(1.2, 1.0));
        assert!((p.time - 0.2).abs() < 1e-5);
    }
}
