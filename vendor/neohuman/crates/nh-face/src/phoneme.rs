//! 音素口型层：把「音节 / 音素」映射成 ARKit 52 通道，产出时间轴并可实时采样。
//!
//! 设计取舍：
//! - **不内置词典**。中文文本 → 拼音需要几十 MB 词典，塞进窄依赖的骨架库不合适；
//!   本模块只接受「已经分好词/拼好的音节序列」，把文本前端（分词 + 拼音）留给上层或 `nh-cli`。
//! - **viseme 而非音素**。直接驱动 52 条通道，音素粒度会导致抖动；先归并到 16 个视觉口型单元
//!   （Microsoft/OCulus 通行分类），再由 viseme 表展开成通道，抖动由表内常量吸收。
//! - **协同发音（co-articulation）**。相邻 viseme 之间做 30~60ms 交叉淡化，否则口型会「一格一格跳」。

use crate::channel::FaceChannel;
use crate::driver::FaceDriver;
use crate::mixer::FaceState;

/// 16 个视觉口型单元。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Viseme {
    /// 静音 / 停顿
    Sil,
    /// b p m（双唇闭合）
    Pp,
    /// f（上门齿咬下唇）
    Ff,
    /// th（舌尖齿间）
    Th,
    /// d t（舌尖上齿龈）
    Dd,
    /// g k h（舌根）
    Kk,
    /// zh ch sh j q x（翘舌 / 舌面）
    Ch,
    /// z c s（平舌擦音）
    Ss,
    /// n l
    Nn,
    /// r / er（卷舌）
    Rr,
    /// a（最大开口）
    Aa,
    /// e / ê（半开）
    Ee,
    /// i（扁平）
    Ii,
    /// o（圆口）
    Oo,
    /// u / ü（撮口）
    Uu,
    /// 鼻音尾 ng / n（收口）
    Nasal,
}

impl Viseme {
    pub const ALL: [Viseme; 16] = [
        Viseme::Sil,
        Viseme::Pp,
        Viseme::Ff,
        Viseme::Th,
        Viseme::Dd,
        Viseme::Kk,
        Viseme::Ch,
        Viseme::Ss,
        Viseme::Nn,
        Viseme::Rr,
        Viseme::Aa,
        Viseme::Ee,
        Viseme::Ii,
        Viseme::Oo,
        Viseme::Uu,
        Viseme::Nasal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Viseme::Sil => "sil",
            Viseme::Pp => "PP",
            Viseme::Ff => "FF",
            Viseme::Th => "TH",
            Viseme::Dd => "DD",
            Viseme::Kk => "KK",
            Viseme::Ch => "CH",
            Viseme::Ss => "SS",
            Viseme::Nn => "NN",
            Viseme::Rr => "RR",
            Viseme::Aa => "aa",
            Viseme::Ee => "E",
            Viseme::Ii => "I",
            Viseme::Oo => "O",
            Viseme::Uu => "U",
            Viseme::Nasal => "nasal",
        }
    }

    /// 该口型的通道配方（通道, 相对强度）。强度会再乘 cue 的幅度。
    pub fn channels(self) -> &'static [(&'static str, f32)] {
        match self {
            Viseme::Sil => &[],
            Viseme::Pp => &[
                ("mouthClose", 0.40),
                ("mouthPressLeft", 0.30),
                ("mouthPressRight", 0.30),
            ],
            Viseme::Ff => &[
                ("mouthUpperUpLeft", 0.35),
                ("mouthUpperUpRight", 0.35),
                ("mouthRollLower", 0.30),
                ("jawOpen", 0.05),
            ],
            Viseme::Th => &[
                ("tongueOut", 0.30),
                ("mouthUpperUpLeft", 0.15),
                ("jawOpen", 0.15),
            ],
            Viseme::Dd => &[
                ("jawOpen", 0.20),
                ("mouthStretchLeft", 0.08),
                ("mouthStretchRight", 0.08),
            ],
            Viseme::Kk => &[
                ("jawOpen", 0.35),
                ("mouthStretchLeft", 0.15),
                ("mouthStretchRight", 0.15),
            ],
            Viseme::Ch => &[
                ("mouthPucker", 0.35),
                ("mouthFunnel", 0.25),
                ("jawOpen", 0.15),
                ("mouthShrugUpper", 0.10),
            ],
            Viseme::Ss => &[
                ("mouthStretchLeft", 0.20),
                ("mouthStretchRight", 0.20),
                ("mouthSmileLeft", 0.10),
                ("mouthSmileRight", 0.10),
                ("jawOpen", 0.08),
            ],
            Viseme::Nn => &[
                ("jawOpen", 0.15),
                ("mouthUpperUpLeft", 0.10),
                ("mouthUpperUpRight", 0.10),
            ],
            Viseme::Rr => &[
                ("mouthPucker", 0.22),
                ("mouthFunnel", 0.15),
                ("jawOpen", 0.12),
            ],
            Viseme::Aa => &[
                ("jawOpen", 0.78),
                ("mouthStretchLeft", 0.15),
                ("mouthStretchRight", 0.15),
            ],
            Viseme::Ee => &[
                ("jawOpen", 0.40),
                ("mouthStretchLeft", 0.25),
                ("mouthStretchRight", 0.25),
            ],
            Viseme::Ii => &[
                ("jawOpen", 0.18),
                ("mouthStretchLeft", 0.35),
                ("mouthStretchRight", 0.35),
                ("mouthSmileLeft", 0.20),
                ("mouthSmileRight", 0.20),
            ],
            Viseme::Oo => &[
                ("jawOpen", 0.50),
                ("mouthFunnel", 0.45),
                ("mouthPucker", 0.20),
            ],
            Viseme::Uu => &[
                ("jawOpen", 0.20),
                ("mouthPucker", 0.70),
                ("mouthFunnel", 0.20),
            ],
            Viseme::Nasal => &[("jawOpen", 0.13), ("mouthClose", 0.12)],
        }
    }
}

/// 拼音音节 → 口型序列（声母 + 韵母，最多 4 个 viseme）。
///
/// 只做「字母级」切分，不校验拼音合法性：`zhang` → zh / a / ng。
/// 这让调用方可以放心把分词结果直接丢进来，非法串退化为逐字母近似而不是报错。
pub fn pinyin_to_visemes(syllable: &str) -> Vec<(Viseme, f32)> {
    let s = syllable
        .trim()
        .to_ascii_lowercase()
        .replace(['ü', 'v'], "u")
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect::<String>();
    if s.is_empty() {
        return vec![(Viseme::Sil, 1.0)];
    }

    let mut out: Vec<(Viseme, f32)> = Vec::with_capacity(4);
    let mut i = 0;
    // 声母优先（双字母在前，避免 sh 被 s+h 拆开）
    let initial_order: [(&str, Viseme); 21] = [
        ("zh", Viseme::Ch),
        ("ch", Viseme::Ch),
        ("sh", Viseme::Ch),
        ("b", Viseme::Pp),
        ("p", Viseme::Pp),
        ("m", Viseme::Pp),
        ("f", Viseme::Ff),
        ("d", Viseme::Dd),
        ("t", Viseme::Dd),
        ("n", Viseme::Nn),
        ("l", Viseme::Nn),
        ("g", Viseme::Kk),
        ("k", Viseme::Kk),
        ("h", Viseme::Kk),
        ("j", Viseme::Ch),
        ("q", Viseme::Ch),
        ("x", Viseme::Ss),
        ("r", Viseme::Rr),
        ("z", Viseme::Ss),
        ("c", Viseme::Ss),
        ("s", Viseme::Ss),
    ];
    for (pat, vis) in initial_order {
        if s[i..].starts_with(pat) {
            out.push((vis, 0.85));
            i += pat.len();
            break;
        }
    }

    // 韵母：从头扫描字符组合
    let rest = &s[i..];
    let mut j = 0;
    let bytes: Vec<char> = rest.chars().collect();
    while j < bytes.len() {
        // 三字母优先：ang/eng/ing/ong 必须拆成「元音 + 鼻音尾」，否则 ng 会被当韵母吞掉
        let three: String = bytes[j..(j + 3).min(bytes.len())].iter().collect();
        if let Some((vowel, _)) = match three.as_str() {
            "ang" => Some((Viseme::Aa, 3)),
            "eng" => Some((Viseme::Ee, 3)),
            "ing" => Some((Viseme::Ii, 3)),
            "ong" => Some((Viseme::Oo, 3)),
            _ => None,
        } {
            out.push((vowel, 1.0));
            out.push((Viseme::Nasal, 0.45));
            j += 3;
            continue;
        }
        let two: String = bytes[j..(j + 2).min(bytes.len())].iter().collect();
        let one: String = bytes[j].to_string();
        let (vis, len) = match two.as_str() {
            "ao" | "ai" | "an" | "ia" | "ua" => (Viseme::Aa, 2),
            "ou" | "uo" => (Viseme::Oo, 2),
            "ei" | "en" | "ie" | "ue" => (Viseme::Ee, 2),
            "iu" | "ui" | "un" => (Viseme::Uu, 2),
            "er" => (Viseme::Rr, 2),
            "ng" => (Viseme::Nasal, 2),
            _ => match one.as_str() {
                "a" => (Viseme::Aa, 1),
                "o" => (Viseme::Oo, 1),
                "e" => (Viseme::Ee, 1),
                "i" => (Viseme::Ii, 1),
                "u" => (Viseme::Uu, 1),
                "n" => (Viseme::Nasal, 1),
                "r" => (Viseme::Rr, 1),
                _ => (Viseme::Ee, 1),
            },
        };
        // 韵母是口型主体，权重高于声母
        out.push((vis, 1.0));
        j += len;
    }

    if out.is_empty() {
        out.push((Viseme::Sil, 1.0));
    }
    out
}

/// 时间轴上的一个口型片段。
#[derive(Clone, Copy, Debug)]
pub struct VisemeCue {
    pub viseme: Viseme,
    pub start: f32,
    pub duration: f32,
    pub weight: f32,
}

impl VisemeCue {
    pub fn new(viseme: Viseme, start: f32, duration: f32, weight: f32) -> Self {
        Self {
            viseme,
            start,
            duration: duration.max(1e-3),
            weight: weight.clamp(0.0, 1.0),
        }
    }

    pub fn end(&self) -> f32 {
        self.start + self.duration
    }
}

/// 口型时间轴。按音节序列构建，采样时对相邻片段做交叉淡化。
#[derive(Clone, Debug, Default)]
pub struct VisemeTrack {
    pub cues: Vec<VisemeCue>,
    pub duration: f32,
}

impl VisemeTrack {
    /// 由拼音音节序列构建。`syllables` 为 (拼音, 时长秒)，调用方控制节奏（情感/语速）。
    pub fn from_pinyin(syllables: &[(&str, f32)]) -> Self {
        let mut cues = Vec::new();
        let mut t = 0.0;
        for (syl, dur) in syllables {
            let visemes = pinyin_to_visemes(syl);
            if visemes.is_empty() {
                t += *dur;
                continue;
            }
            // 单个音节内按权重分配时间，声母短、韵母长
            let total_w: f32 = visemes.iter().map(|(_, w)| *w).sum::<f32>().max(1e-3);
            for (vis, w) in visemes {
                let d = dur * (w / total_w);
                cues.push(VisemeCue::new(vis, t, d, 1.0));
                t += d;
            }
            // 音节间插入极短静音，避免两个字黏连
            cues.push(VisemeCue::new(Viseme::Sil, t, 0.02, 0.0));
            t += 0.02;
        }
        Self { cues, duration: t }
    }

    /// 直接由 cue 列表构建（面捕/AI 驱动时可跳过拼音层）。
    pub fn from_cues(cues: Vec<VisemeCue>) -> Self {
        let duration = cues.iter().map(|c| c.end()).fold(0.0, f32::max);
        Self { cues, duration }
    }

    /// 采样 t 时刻的口型混合：当前 cue 与下一个 cue 做 `blend_sec` 交叉淡化。
    pub fn sample(&self, t: f32, blend_sec: f32) -> Vec<(Viseme, f32)> {
        let mut acc: Vec<(Viseme, f32)> = Vec::new();
        let blend = blend_sec.max(1e-3);
        for cue in &self.cues {
            if t < cue.start - blend || t > cue.end() + blend {
                continue;
            }
            // 0..1 的窗口权重：进入 blend 区间渐入，退出渐出
            let ramp_in = ((t - (cue.start - blend)) / blend).clamp(0.0, 1.0);
            let ramp_out = (((cue.end() + blend) - t) / blend).clamp(0.0, 1.0);
            let w = ramp_in.min(ramp_out) * cue.weight;
            if w > 1e-4 {
                acc.push((cue.viseme, w));
            }
        }
        if acc.is_empty() {
            acc.push((Viseme::Sil, 0.0));
        }
        acc
    }

    /// 把采样结果写成 52 通道状态。
    pub fn apply_to(&self, t: f32, blend_sec: f32, state: &mut FaceState) {
        for (vis, w) in self.sample(t, blend_sec) {
            if w <= 1e-4 {
                continue;
            }
            for (name, amp) in vis.channels() {
                if let Some(ch) = FaceChannel::from_name(name) {
                    state.add(ch, amp * w);
                }
            }
        }
        state.clamp_all();
    }
}

/// 实时口型驱动：内部推进时间，逐帧产出 FaceState。
pub struct VisemeDriver {
    pub track: VisemeTrack,
    /// 当前播放时间（秒）。
    pub time: f32,
    /// 交叉淡化时长，30~60ms 比较自然。
    pub blend_sec: f32,
    /// 整体增益，用于和表情层混合时压过/让位。
    pub gain: f32,
    pub looping: bool,
}

impl VisemeDriver {
    pub fn new(track: VisemeTrack) -> Self {
        Self {
            track,
            time: 0.0,
            blend_sec: 0.04,
            gain: 1.0,
            looping: false,
        }
    }

    pub fn from_pinyin(syllables: &[(&str, f32)]) -> Self {
        Self::new(VisemeTrack::from_pinyin(syllables))
    }

    pub fn finished(&self) -> bool {
        self.time >= self.track.duration
    }
}

impl FaceDriver for VisemeDriver {
    fn name(&self) -> &str {
        "viseme"
    }

    fn update(&mut self, dt: f32) -> FaceState {
        let mut state = FaceState::neutral();
        if self.track.cues.is_empty() {
            return state;
        }
        if self.looping && self.track.duration > 1e-4 {
            self.time = (self.time + dt) % self.track.duration;
        } else {
            self.time += dt;
        }
        self.track.apply_to(self.time, self.blend_sec, &mut state);
        if (self.gain - 1.0).abs() > 1e-4 {
            for v in state.curves.iter_mut() {
                *v = (*v * self.gain).clamp(0.0, 1.0);
            }
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_viseme_uses_known_channels() {
        for v in Viseme::ALL {
            for (name, amp) in v.channels() {
                assert!(
                    FaceChannel::from_name(name).is_some(),
                    "{} 使用了未知通道 {name}",
                    v.name()
                );
                assert!(*amp >= 0.0 && *amp <= 1.0);
            }
        }
    }

    #[test]
    fn pinyin_splits_initial_and_final() {
        let v = pinyin_to_visemes("zhang");
        assert_eq!(v[0].0, Viseme::Ch, "zh 应映射为翘舌");
        assert_eq!(v[1].0, Viseme::Aa);
        assert_eq!(v.last().unwrap().0, Viseme::Nasal, "ng 应收为鼻音");

        assert_eq!(pinyin_to_visemes("ba")[0].0, Viseme::Pp);
        // n 是声母，ü 归一化为 u 后落在韵母位
        assert_eq!(
            pinyin_to_visemes("nv").last().unwrap().0,
            Viseme::Uu,
            "ü 归一化为 u"
        );
        assert_eq!(pinyin_to_visemes("lv").last().unwrap().0, Viseme::Uu);
        assert_eq!(pinyin_to_visemes("er")[0].0, Viseme::Rr);
    }

    #[test]
    fn track_covers_duration_and_silences_between_syllables() {
        let track = VisemeTrack::from_pinyin(&[("ni", 0.2), ("hao", 0.25)]);
        assert!(track.duration > 0.4);
        assert!(track.cues.iter().any(|c| c.viseme == Viseme::Sil));
        // 中间某点必须能采到东西
        let s = track.sample(0.1, 0.04);
        assert!(!s.is_empty());
    }

    #[test]
    fn open_vowel_drives_jaw() {
        let track = VisemeTrack::from_pinyin(&[("a", 0.2)]);
        let mut state = FaceState::neutral();
        track.apply_to(0.1, 0.02, &mut state);
        let jaw = state.get(FaceChannel::from_name("jawOpen").unwrap());
        assert!(jaw > 0.5, "a 应当明显张嘴，实际 {jaw}");
    }

    #[test]
    fn coarticulation_blends_adjacent_cues() {
        let track = VisemeTrack::from_pinyin(&[("a", 0.3), ("u", 0.3)]);
        let boundary = track.cues[0].end();
        let s = track.sample(boundary, 0.05);
        // 交界处应当同时含有 a 与 u 的成分
        assert!(s.len() >= 2, "交界处未被混合: {s:?}");
    }

    #[test]
    fn driver_advances_and_finishes() {
        let mut d = VisemeDriver::from_pinyin(&[("ma", 0.1)]);
        assert!(!d.finished());
        for _ in 0..20 {
            d.update(0.01);
        }
        assert!(d.finished());
        let st = d.update(0.01);
        assert!(st.energy() >= 0.0);
    }
}
