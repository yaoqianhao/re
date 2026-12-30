//! Notify：时间轴上的离散事件（M3 使用，数据模型先落定）。

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::doc::{AnimClip, NotifyId, TargetRef};

/// 事件分类；AIR 里导出为小写字符串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotifyCategory {
    Audio,
    Vfx,
    Gameplay,
    Camera,
    Custom(String),
}

impl NotifyCategory {
    /// 导出到 AIR 时用的分类字符串（`docs/03-data-model.md` §6.1）。
    #[must_use]
    pub fn as_air_str(&self) -> &str {
        match self {
            Self::Audio => "audio",
            Self::Vfx => "vfx",
            Self::Gameplay => "gameplay",
            Self::Camera => "camera",
            Self::Custom(name) => name,
        }
    }
}

/// 一条 Notify。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notify {
    pub id: NotifyId,
    pub time: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<f32>,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_category")]
    pub category: NotifyCategory,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub once_per_loop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
}

fn default_category() -> NotifyCategory {
    NotifyCategory::Gameplay
}

/// 播放时跨过 Notify 产生的一次命中。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotifyHit {
    pub notify_id: NotifyId,
    pub time: f32,
    pub name: String,
    pub payload: serde_json::Value,
    /// 区间事件：false = 进入（start），true = 离开（end）。
    #[serde(default)]
    pub ended: bool,
}

/// 计算一次前进跨过的 Notify（`prev < time <= now`）。
///
/// - `wrapped` 表示这一帧跨过了片段末尾：先扫 `(from, duration]`，再扫 `[0, to]`；
/// - 向后 scrub（`to < from` 且未循环）不产生命中；
/// - `once_per_loop` 的事件用 `fired` 去重，调用方按“整段播放”复用同一个集合；
/// - 区间事件在进入时产生 `ended=false`、离开 `end_time` 时产生 `ended=true`；
/// - 同一帧多事件按 `(time, id, ended)` 稳定排序。
#[must_use]
pub fn notify_hits(
    clip: &AnimClip,
    from: f32,
    to: f32,
    wrapped: bool,
    fired: &mut HashSet<NotifyId>,
) -> Vec<NotifyHit> {
    if !(from.is_finite() && to.is_finite()) {
        return Vec::new();
    }
    if !wrapped && to < from {
        return Vec::new();
    }
    let duration = clip.duration.max(0.0);
    let inside = |time: f32| {
        if wrapped {
            (time > from && time <= duration) || (time >= 0.0 && time <= to)
        } else {
            time > from && time <= to
        }
    };
    let mut events: Vec<(f32, u64, bool, &Notify)> = Vec::new();
    for notify in &clip.notifies {
        if inside(notify.time) {
            events.push((notify.time, notify.id.get(), false, notify));
        }
        if let Some(end) = notify.end_time {
            if end > notify.time && inside(end) {
                events.push((end, notify.id.get(), true, notify));
            }
        }
    }
    events.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let mut hits = Vec::with_capacity(events.len());
    for (time, _, ended, notify) in events {
        if notify.name.trim().is_empty() {
            continue;
        }
        if !ended && notify.once_per_loop && !fired.insert(notify.id) {
            continue;
        }
        hits.push(NotifyHit {
            notify_id: notify.id,
            time,
            name: notify.name.clone(),
            payload: notify.payload.clone(),
            ended,
        });
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::{notify_hits, Notify, NotifyCategory};
    use crate::doc::{AnimClip, ClipId, LoopMode};
    use std::collections::HashSet;

    fn clip(duration: f32, loop_mode: LoopMode, notifies: Vec<Notify>) -> AnimClip {
        AnimClip {
            id: ClipId(1),
            name: "Walk".to_string(),
            duration,
            loop_mode,
            tracks: Vec::new(),
            notifies,
            root_motion: None,
            color: [0, 0, 0],
        }
    }

    fn notify(id: u64, time: f32) -> Notify {
        Notify {
            id: super::NotifyId(id),
            time,
            end_time: None,
            name: format!("Event{id}"),
            category: NotifyCategory::Gameplay,
            payload: serde_json::Value::Null,
            once_per_loop: false,
            target: None,
            color: None,
        }
    }

    #[test]
    fn straight_playback_fires_once() {
        let clip = clip(1.0, LoopMode::Loop, vec![notify(1, 0.4)]);
        let mut fired = HashSet::new();
        let hits = notify_hits(&clip, 0.0, 1.0, false, &mut fired);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Event1");
    }

    #[test]
    fn loop_playback_fires_each_wrap() {
        let clip = clip(1.0, LoopMode::Loop, vec![notify(1, 0.4)]);
        let mut fired = HashSet::new();
        let mut count = 0;
        let mut previous = 0.0f32;
        for step in 1..=32 {
            let absolute = step as f32 * 0.1;
            let time = absolute % 1.0;
            let wrapped = time < previous;
            count += notify_hits(&clip, previous, time, wrapped, &mut fired).len();
            previous = time;
        }
        // 0.4 / 1.4 / 2.4 各一次（3.2 之前）。
        assert_eq!(count, 3);
    }

    #[test]
    fn once_per_loop_fires_only_once() {
        let mut event = notify(1, 0.4);
        event.once_per_loop = true;
        let clip = clip(1.0, LoopMode::Loop, vec![event]);
        let mut fired = HashSet::new();
        let mut count = 0;
        let mut previous = 0.0f32;
        for step in 1..=32 {
            let absolute = step as f32 * 0.1;
            let time = absolute % 1.0;
            let wrapped = time < previous;
            count += notify_hits(&clip, previous, time, wrapped, &mut fired).len();
            previous = time;
        }
        assert_eq!(count, 1);
    }

    #[test]
    fn backward_scrub_fires_nothing() {
        let clip = clip(1.0, LoopMode::Loop, vec![notify(1, 0.4)]);
        let mut fired = HashSet::new();
        assert!(notify_hits(&clip, 0.5, 0.2, false, &mut fired).is_empty());
    }

    #[test]
    fn same_time_is_ordered_by_id() {
        let clip = clip(1.0, LoopMode::Loop, vec![notify(2, 0.4), notify(1, 0.4)]);
        let mut fired = HashSet::new();
        let hits = notify_hits(&clip, 0.0, 1.0, false, &mut fired);
        assert_eq!(
            hits.iter().map(|hit| hit.name.as_str()).collect::<Vec<_>>(),
            ["Event1", "Event2"]
        );
    }

    #[test]
    fn event_at_duration_fires_on_wrap_once() {
        let clip = clip(1.0, LoopMode::Loop, vec![notify(1, 1.0)]);
        let mut fired = HashSet::new();
        let hits = notify_hits(&clip, 0.9, 0.1, true, &mut fired);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn interval_event_emits_start_and_end() {
        let mut event = notify(1, 0.2);
        event.end_time = Some(0.8);
        let clip = clip(1.0, LoopMode::Loop, vec![event]);
        let mut fired = HashSet::new();
        let hits = notify_hits(&clip, 0.0, 1.0, false, &mut fired);
        assert_eq!(hits.len(), 2);
        assert!(!hits[0].ended);
        assert_eq!(hits[0].time, 0.2);
        assert!(hits[1].ended);
        assert_eq!(hits[1].time, 0.8);
    }

    #[test]
    fn interval_end_fires_across_wrap_once() {
        let mut event = notify(1, 0.6);
        event.end_time = Some(1.0);
        let clip = clip(1.0, LoopMode::Loop, vec![event]);
        let mut fired = HashSet::new();
        let hits = notify_hits(&clip, 0.9, 0.05, true, &mut fired);
        assert_eq!(hits.iter().filter(|hit| hit.ended).count(), 1);
        assert_eq!(hits.iter().filter(|hit| !hit.ended).count(), 0);
        // 下一圈会再次越过 end（区间事件每圈结束一次），但 start 已被 fired 记录。
        let hits = notify_hits(&clip, 0.7, 0.1, true, &mut fired);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].ended);
    }

    #[test]
    fn air_category_is_lowercase() {
        assert_eq!(NotifyCategory::Audio.as_air_str(), "audio");
        assert_eq!(
            NotifyCategory::Custom("footstep".into()).as_air_str(),
            "footstep"
        );
    }

    #[test]
    fn notify_roundtrips() {
        let notify = Notify {
            id: super::NotifyId(7),
            time: 0.4,
            end_time: None,
            name: "Footstep".to_string(),
            category: NotifyCategory::Audio,
            payload: serde_json::json!({ "foot": "left" }),
            once_per_loop: true,
            target: None,
            color: None,
        };
        let json = serde_json::to_string(&notify).expect("serialize");
        let back: Notify = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(notify, back);
    }
}
