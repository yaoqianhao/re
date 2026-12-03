//! 事件帧号越界的静态校验契约（M2-F05）。code：`anim.event_frame_out_of_range`。
//!
//! 与 `tests/prefab_issues.rs` 同一立场：负例从「合法场景」出发只破坏一个约束，断言
//! 必须出现指定 code；正向用例确认不误报。`assert_error` 的首个字符串实参恒为 code，
//! `xtask invariants` 按此扫源码，换写法会让能力清单漂移。
//!
//! 这里刻意把「不判的三类」覆盖到一类：声明带**别的片段名**时，时长在另一段片段上，
//! 静态层看不到，故 900 帧（30 s）也不该报——否则跨片段引用会被误杀。

use std::sync::Arc;

use r3e_core::anim::AnimInstance;
use r3e_core::anim_event::AnimEventDecl;
use r3e_core::{AnimClip, Scene};
use r3e_doc::{Document, Severity};

const CODE: &str = "anim.event_frame_out_of_range";

/// 2 秒片段：`frame / 30 < 2.0` 即 `frame < 60` 合法。
fn clip() -> Arc<AnimClip> {
    Arc::new(AnimClip {
        name: "walk".to_string(),
        duration: 2.0,
        tracks: Vec::new(),
    })
}

fn scene_with(events: Vec<AnimEventDecl>) -> Scene {
    let mut scene = Scene::new();
    let mut inst = AnimInstance::new("demo/walk", clip());
    inst.events = events;
    scene.add_anim_instance(inst);
    scene
}

fn codes(doc: &Document) -> Vec<&'static str> {
    doc.validate()
        .into_iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.code)
        .collect()
}

fn assert_error(doc: &Document, code: &str) {
    let found = codes(doc);
    assert!(found.contains(&code), "期望 {code}，实得 {found:?}");
}

/// 越界用例报出的那条 issue 的正文（挑第一条同 code 的）。
fn range_message(doc: &Document) -> String {
    doc.validate()
        .into_iter()
        .find(|i| i.code == CODE)
        .map(|i| i.msg)
        .expect("应报 anim.event_frame_out_of_range")
}

// ---------- 正向 ----------

/// 帧号都落在时长内、或声明指向别的片段：不报本 code。
#[test]
fn frames_within_duration_are_silent() {
    let doc = Document::new(scene_with(vec![
        // 59 / 30 = 1.967 s < 2.0 s，最后一个合法帧。
        AnimEventDecl {
            clip: None,
            frame: 59,
            name: "sfx.step".to_string(),
            payload: Some("footstep.wav".to_string()),
            mode: None,
        },
        // 900 帧折算 30 s，远超 2 s——但声明的是别的片段，时长静态层看不到，
        // 按「刻意不判」的第二类放过。
        AnimEventDecl {
            clip: Some("run".to_string()),
            frame: 900,
            name: "sfx.jump".to_string(),
            payload: None,
            mode: None,
        },
    ]));
    let found = codes(&doc);
    assert!(
        !found.contains(&CODE),
        "时长内帧号与跨片段声明都不该报本 code，实得 {found:?}"
    );
}

// ---------- 负向 ----------

/// 帧号折算出的起点已越过片段末尾：运行期永不触发，判 error 并点名路径。
#[test]
fn frame_past_duration_is_error() {
    let doc = Document::new(scene_with(vec![AnimEventDecl {
        clip: None,
        // 90 / 30 = 3.0 s ≥ 2.0 s。
        frame: 90,
        name: "sfx.explode".to_string(),
        payload: None,
        mode: None,
    }]));
    assert_error(&doc, "anim.event_frame_out_of_range");
    let message = range_message(&doc);
    assert!(
        message.contains("demo/walk") && message.contains("90"),
        "报错应点名到具体实例与帧号，实际：{message}"
    );
    assert!(
        message.contains("3.000") && message.contains("2.000"),
        "报错应同时给出折算时刻与片段时长，实际：{message}"
    );
}
