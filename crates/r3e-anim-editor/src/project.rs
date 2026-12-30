//! 动画工程的无头操作：新建/打开/保存、加删片段、轨道、关键帧、Notify 与目标解析。
//!
//! 文档模型直接使用迁移进 re 的 `r3e-anim-core`，不另造一套。

use std::path::{Path, PathBuf};

use r3e_anim_core::doc::{
    AnimClip, AnimDocument, AnimKey, AnimTrack, Channel, ClipId, Extrapolation, Interp, KeyId,
    KeyValue, LoopMode, NodeId, NotifyId, SourceRef, TargetRef, TrackId,
};
use r3e_anim_core::edit::{insert_key, remove_key};
use r3e_anim_core::eval::sample_track;
use r3e_anim_core::{Notify, NotifyCategory};

/// 返回带默认值的新片段 ID。
pub fn add_clip(doc: &mut AnimDocument) -> ClipId {
    let id = ClipId(doc.alloc_id());
    doc.clips.push(AnimClip {
        id,
        name: format!("clip_{}", doc.clips.len() + 1),
        duration: 1.0,
        loop_mode: LoopMode::Once,
        tracks: Vec::new(),
        notifies: Vec::new(),
        root_motion: None,
        color: [90, 160, 230],
    });
    doc.active_clip = Some(id);
    id
}

/// 为新工程自动建一个 1 秒片段（新建工程即处于可编辑状态）。
pub fn ensure_clip(doc: &mut AnimDocument) -> ClipId {
    if let Some(id) = doc.active_clip {
        if doc.clip(id).is_some() {
            return id;
        }
    }
    if let Some(clip) = doc.clips.first() {
        doc.active_clip = Some(clip.id);
        return clip.id;
    }
    add_clip(doc)
}

pub fn remove_clip(doc: &mut AnimDocument, id: ClipId) -> bool {
    let before = doc.clips.len();
    doc.clips.retain(|clip| clip.id != id);
    if doc.active_clip == Some(id) {
        doc.active_clip = doc.clips.first().map(|clip| clip.id);
    }
    doc.clips.len() != before
}

/// 追加一条默认轨道（节点 0 平移通道），返回轨道 ID。
pub fn add_track(doc: &mut AnimDocument, clip_id: ClipId) -> Option<TrackId> {
    let track_id = TrackId(doc.alloc_id());
    let clip = doc.clip_mut(clip_id)?;
    clip.tracks.push(AnimTrack {
        id: track_id,
        target: TargetRef::Node {
            id: NodeId(0),
            path: String::new(),
        },
        channel: Channel::Translation,
        keys: Vec::new(),
        muted: false,
        locked: false,
        extrapolation: Extrapolation::Constant,
    });
    Some(track_id)
}

pub fn remove_track(doc: &mut AnimDocument, clip_id: ClipId, track_id: TrackId) -> bool {
    let Some(clip) = doc.clip_mut(clip_id) else {
        return false;
    };
    let before = clip.tracks.len();
    clip.tracks.retain(|track| track.id != track_id);
    clip.tracks.len() != before
}

/// 适配通道的默认值。
pub fn default_value(channel: Channel) -> KeyValue {
    match channel {
        Channel::Translation | Channel::Scale => KeyValue::Vec3([0.0, 0.0, 0.0]),
        Channel::Rotation => KeyValue::Quat([0.0, 0.0, 0.0, 1.0]),
        Channel::MorphWeight => KeyValue::Scalar(0.0),
        Channel::Pointer { components } => KeyValue::from_array(components, [0.0; 4]),
        Channel::Visibility => KeyValue::Scalar(1.0),
    }
}

/// 在指定时间插入关键帧（默认沿用当前采样值，无采样时用通道默认值）。
pub fn add_key(
    doc: &mut AnimDocument,
    clip_id: ClipId,
    track_id: TrackId,
    time: f32,
) -> Option<KeyId> {
    let key_id = KeyId(doc.alloc_id());
    let clip = doc.clip_mut(clip_id)?;
    let track = clip.tracks.iter_mut().find(|track| track.id == track_id)?;
    let value = sample_track(track, time).unwrap_or_else(|| default_value(track.channel));
    insert_key(
        track,
        AnimKey {
            id: key_id,
            time: time.max(0.0),
            value,
            interp: Interp::Linear,
            tangent_mode: r3e_anim_core::doc::TangentMode::AutoClamped,
            in_tangent: r3e_anim_core::doc::Tangent::default(),
            out_tangent: r3e_anim_core::doc::Tangent::default(),
            weight: 1.0,
        },
    );
    Some(key_id)
}

pub fn delete_key(
    doc: &mut AnimDocument,
    clip_id: ClipId,
    track_id: TrackId,
    key_id: KeyId,
) -> bool {
    let Some(track) = find_track_mut(doc, clip_id, track_id) else {
        return false;
    };
    remove_key(track, key_id)
}

pub fn add_notify(doc: &mut AnimDocument, clip_id: ClipId, time: f32) -> Option<NotifyId> {
    let id = NotifyId(doc.alloc_id());
    let clip = doc.clip_mut(clip_id)?;
    clip.notifies.push(Notify {
        id,
        time: time.max(0.0),
        end_time: None,
        name: format!("notify_{}", clip.notifies.len() + 1),
        category: NotifyCategory::Gameplay,
        payload: serde_json::Value::Null,
        once_per_loop: false,
        target: None,
        color: None,
    });
    clip.notifies.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(id)
}

pub fn delete_notify(doc: &mut AnimDocument, clip_id: ClipId, id: NotifyId) -> bool {
    let Some(clip) = doc.clip_mut(clip_id) else {
        return false;
    };
    let before = clip.notifies.len();
    clip.notifies.retain(|notify| notify.id != id);
    clip.notifies.len() != before
}

pub fn find_track_mut(
    doc: &mut AnimDocument,
    clip_id: ClipId,
    track_id: TrackId,
) -> Option<&mut AnimTrack> {
    let clip = doc.clip_mut(clip_id)?;
    clip.tracks.iter_mut().find(|track| track.id == track_id)
}

/// 打开工程并返回已解析的源模型绝对路径（若存在）。
pub fn open_project(path: &Path) -> Result<(AnimDocument, Option<PathBuf>), String> {
    let doc = r3e_anim_core::io::load(path).map_err(|error| format!("读取工程失败：{error}"))?;
    let source = resolve_source(path, &doc.source.path);
    Ok((doc, source))
}

/// 保存工程；自动确保父目录存在。
pub fn save_project(path: &Path, doc: &AnimDocument) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
        }
    }
    r3e_anim_core::io::save(path, doc).map_err(|error| format!("保存工程失败：{error}"))
}

/// 源资产路径解析：相对路径以工程所在目录为基准。
pub fn resolve_source(project_path: &Path, source: &str) -> Option<PathBuf> {
    if source.trim().is_empty() {
        return None;
    }
    let candidate = PathBuf::from(source);
    let resolved = if candidate.is_absolute() {
        candidate
    } else {
        project_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(candidate)
    };
    resolved.is_file().then_some(resolved)
}

/// 新建工程时构造 `SourceRef`（按扩展名推断容器）。
pub fn source_ref(source_path: &str) -> SourceRef {
    let path = Path::new(source_path.trim());
    let container = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_else(|| "glb".to_owned());
    SourceRef {
        path: source_path.trim().to_owned(),
        sha256: String::new(),
        container,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_edits_clip_track_key_notify() {
        let mut doc = AnimDocument::new(source_ref("hero.glb"));
        let clip_id = ensure_clip(&mut doc);
        let track_id = add_track(&mut doc, clip_id).expect("add track");
        let key_id = add_key(&mut doc, clip_id, track_id, 0.25).expect("add key");
        let notify_id = add_notify(&mut doc, clip_id, 0.5).expect("add notify");
        let clip = doc.clip(clip_id).expect("clip");
        assert_eq!(clip.tracks.len(), 1);
        assert_eq!(clip.tracks[0].keys.len(), 1);
        assert_eq!(clip.tracks[0].keys[0].id, key_id);
        assert_eq!(clip.notifies.len(), 1);
        assert_eq!(clip.notifies[0].id, notify_id);
        assert!(delete_key(&mut doc, clip_id, track_id, key_id));
        assert!(delete_notify(&mut doc, clip_id, notify_id));
        assert!(remove_track(&mut doc, clip_id, track_id));
        assert!(remove_clip(&mut doc, clip_id));
        assert!(doc.clips.is_empty());
    }

    #[test]
    fn add_key_uses_channel_default() {
        let mut doc = AnimDocument::new(source_ref("hero.glb"));
        let clip_id = ensure_clip(&mut doc);
        let track_id = add_track(&mut doc, clip_id).expect("track");
        add_key(&mut doc, clip_id, track_id, 0.0).expect("key");
        let value = doc.clip(clip_id).unwrap().tracks[0].keys[0].value;
        assert!(matches!(value, KeyValue::Vec3(_)));
    }

    #[test]
    fn open_save_roundtrip() {
        let dir = std::env::temp_dir().join(format!("r3e-anim-editor-{}", std::process::id()));
        let path = dir.join("demo.json");
        let mut doc = AnimDocument::new(source_ref("hero.glb"));
        let clip_id = ensure_clip(&mut doc);
        add_track(&mut doc, clip_id).expect("track");
        save_project(&path, &doc).expect("save");
        let (loaded, _) = open_project(&path).expect("open");
        assert_eq!(loaded.clips.len(), 1);
        assert_eq!(loaded.clips[0].tracks.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
