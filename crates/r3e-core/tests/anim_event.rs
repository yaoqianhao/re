//! M2 F01 判据：场景级动画事件轨道（整数帧号 + fps 缺省 30）的结构冻结守卫。
//!
//! 这一组测试守的是「落盘契约」而不是「播放行为」：事件如何被消费归 F02，
//! 本卡只负责让结构、帧号、顺序、缺省值与时间窗语义**不被后续提交悄悄改掉**。
//!
//! 判据映射（`docs/未完成/M2_F_PLAN.md` F01）：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `roundtrip_*` / `events_in_span_keeps_declaration_order` | ①⑥ 往返逐字段相等 + 保声明序 |
//! | `frame_*` | ② 整数接受、`12.0` 与 `-1` 拒收 |
//! | `empty_events_omit_key` / `legacy_scene_bytes_unchanged` | ③ 空集合不输出键 + 既有场景字节不变 |
//! | `fps_*` / `span_is_half_open` | ⑤ fps 缺省 30、显式 0 拒收、帧窗半开 |

use std::path::PathBuf;

use r3e_core::{
    event_fps, events_in_span, AnimDecl, AnimEventDecl, EventSpan, Scene, DEFAULT_EVENT_FPS,
};

/// 仓库根目录（`crates/r3e-core` 往上两层）。
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/r3e-core 之上应有两层目录")
        .to_path_buf()
}

/// 一条最小可用的事件声明。
fn ev(frame: u32, name: &str) -> AnimEventDecl {
    AnimEventDecl {
        clip: None,
        frame,
        name: name.to_string(),
        payload: None,
        mode: None,
    }
}

/// 把「一条 anim 声明」塞进最小场景 JSON 的 `assets[0].anim` 上。
fn scene_json(anim: &str) -> String {
    format!(r#"{{"name":"f01","objects":[],"assets":[{{"path":"models/x.fbx","anim":{anim}}}]}}"#)
}

/// 解析最小场景，返回其 `assets[0].anim`。
fn parse_anim(anim: &str) -> Result<AnimDecl, String> {
    let scene = Scene::from_json_str(&scene_json(anim))?;
    Ok(scene.assets[0]
        .anim
        .clone()
        .expect("assets[0].anim 应被解析出来"))
}

/// 解析「单条事件」：包成 `anim.events[0]` 走完整场景反序列化路径。
fn parse_event(item: &str) -> Result<AnimEventDecl, String> {
    let decl = parse_anim(&format!(r#"{{"events":[{item}]}}"#))?;
    Ok(decl.events[0].clone())
}

/// 判据①：序列化往返后逐字段相等，且数组**保声明序**（不按帧号排序）。
///
/// 特意让帧号逆序入数组（30 在前、10 在后）：若哪天有人在保存路径上加了
/// `sort_by_key(frame)`，顺序断言会立刻红。
#[test]
fn roundtrip_fields_equal_and_order_preserved() {
    let decl = AnimDecl {
        clip: Some("idle".into()),
        speed: Some(1.0),
        looping: Some(true),
        time: None,
        play: None,
        fps: Some(24),
        ik: None,
        events: vec![
            AnimEventDecl {
                clip: Some("idle".into()),
                frame: 30,
                name: "footstep".into(),
                payload: Some("sfx/step.wav".into()),
                mode: None,
            },
            ev(10, "start"),
        ],
        root_motion: None,
    };
    let mut scene = Scene::from_json_str(&scene_json(r#"{"clip":"idle"}"#)).unwrap();
    scene.assets[0].anim = Some(decl.clone());

    let text = scene.to_json_pretty().unwrap();
    let back = Scene::from_json_str(&text).unwrap();
    let got = back.assets[0].anim.clone().unwrap();

    // 逐字段相等（`AnimEventDecl` 派生了 PartialEq，比较含 clip/name/payload）。
    assert_eq!(got.fps, Some(24));
    assert_eq!(got.events, decl.events);
    // 落盘键名就是 `frame`（整数），不是 `time` / `t`。
    assert!(text.contains("\"frame\": 30"), "落盘应写整数帧号：{text}");
    // payload 有值才输出，`ev(10, ...)` 的 payload=None 不该出现空洞键。
    assert_eq!(1, text.matches("\"payload\"").count());
    // 保声明序：JSON 数组第一项仍是 frame=30。
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let frames: Vec<u64> = value["assets"][0]["anim"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["frame"].as_u64().unwrap())
        .collect();
    assert_eq!(vec![30, 10], frames, "保存不得重排事件顺序");
}

/// 判据①：往返一次与往返两次的落盘字节完全一致（幂等，不留累积漂移）。
#[test]
fn roundtrip_is_idempotent_bytes() {
    let anim = r#"{"clip":"idle","fps":60,"events":[
        {"frame":0,"name":"loop_start"},
        {"clip":"run","frame":45,"name":"footstep","payload":"sfx/run.wav"}
    ]}"#;
    let scene = Scene::from_json_str(&scene_json(anim)).unwrap();
    let once = scene.to_json_pretty().unwrap();
    let twice = Scene::from_json_str(&once)
        .unwrap()
        .to_json_pretty()
        .unwrap();
    assert_eq!(once, twice);
    assert_eq!(2, scene.assets[0].anim.as_ref().unwrap().events.len());
}

/// 判据②：整数帧号 `12` 正常接受。
#[test]
fn frame_integer_accepted() {
    let event = parse_event(r#"{"frame":12,"name":"hit"}"#).unwrap();
    assert_eq!(12, event.frame);
    assert_eq!("hit", event.name);
    let decl = parse_anim(r#"{"events":[{"frame":12,"name":"hit"}]}"#).unwrap();
    assert!(
        decl.fps.is_none(),
        "省略 fps 应保持 None（读取期按 30 折算）"
    );
}

/// 判据②：`12.0` 这种浮点写法必须拒收——写成 u32 就装不下浮点，也不许静默截断。
#[test]
fn frame_float_rejected() {
    let err = parse_event(r#"{"frame":12.0,"name":"hit"}"#).unwrap_err();
    assert!(
        err.contains("invalid type") || err.contains("u32"),
        "浮点帧号应报类型错误，实际：{err}"
    );
}

/// 判据②：负数帧号必须拒收（`-1` 转 u32 会绕成天文数字，必须死在解析期）。
#[test]
fn frame_negative_rejected() {
    let err = parse_event(r#"{"frame":-1,"name":"hit"}"#).unwrap_err();
    assert!(
        err.contains("invalid value") || err.contains("u32"),
        "负帧号应报值错误，实际：{err}"
    );
}

/// 判据③：事件为空时不输出 `events` 键（也不输出 `fps` 键），老场景重存不多出字段。
#[test]
fn empty_events_omit_key() {
    let decl = AnimDecl {
        clip: Some("idle".into()),
        ..AnimDecl::default()
    };
    let text = serde_json::to_string(&decl).unwrap();
    assert!(!text.contains("events"), "空事件不得输出键：{text}");
    assert!(!text.contains("fps"), "未指定 fps 不得输出键：{text}");
    assert_eq!(r#"{"clip":"idle"}"#, text, "既有字段形态不得变化");
}

/// 判据③：4 个既有 lab/示例场景（另加 `scene_anim` 与 `character_ramp` 共 6 个）
/// 读入再写出后，与 F01 落地前的引擎输出**逐字节相等**。
///
/// 基线快照由 `scene_snapshot_dump` 在改动前生成，存于
/// `tests/fixtures/scene_pretty_baseline/`。只比较 `\n` 归一后的字节：
/// git 在 Windows 上可能把快照检出成 CRLF，行尾差异不属于结构漂移。
#[test]
fn legacy_scene_bytes_unchanged() {
    const CASES: [&str; 6] = [
        "assets__scene.json",
        "assets__scene_anim.json",
        "assets__labs__character_stairs__stairs_lab.r3e.json",
        "assets__labs__nav_demo__nav_demo.r3e.json",
        "assets__labs__terrain_roam__terrain_roam.r3e.json",
        "assets__verify__character_ramp.r3e.json",
    ];
    let root = repo_root();
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scene_pretty_baseline");

    for case in CASES {
        let rel = case.replace("__", "/");
        let src = std::fs::read_to_string(root.join(&rel))
            .unwrap_or_else(|e| panic!("读取 {rel} 失败: {e}"));
        let scene = Scene::from_json_str(&src).unwrap_or_else(|e| panic!("解析 {rel} 失败: {e}"));
        let now = scene
            .to_json_pretty()
            .unwrap_or_else(|e| panic!("序列化 {rel} 失败: {e}"));
        let baseline = std::fs::read_to_string(fixtures.join(case))
            .unwrap_or_else(|e| panic!("读取基线 {case} 失败: {e}"));

        assert!(!now.contains("\"events\""), "{rel} 不该冒出 events 键");
        assert!(!now.contains("\"fps\""), "{rel} 不该冒出 fps 键");
        assert_eq!(
            baseline.replace("\r\n", "\n"),
            now.replace("\r\n", "\n"),
            "{rel} 的落盘字节相对 F01 之前发生了漂移"
        );
    }
}

/// 判据⑥：一次推进命中多条事件时，返回顺序仍是**声明序**，不按帧号重排。
///
/// 声明序是「作者意图序」（同一帧内的音效先后、过场先后都靠它），
/// 采样侧若需要按帧号排，是它自己的事，不能把落盘序改成帧号序。
#[test]
fn events_in_span_keeps_declaration_order() {
    let events = vec![ev(9, "late"), ev(6, "early"), ev(7, "middle")];
    let hits: Vec<&str> = events_in_span(&events, None, 0.0, 1.0)
        .into_iter()
        .map(|(i, e)| {
            assert_eq!(events[i].name, e.name);
            e.name.as_str()
        })
        .collect();
    assert_eq!(vec!["late", "early", "middle"], hits);
    // 只推进到 0.25s（= 第 7 帧窗内，30fps）时，第 9 帧还没到。
    let partial: Vec<u32> = events_in_span(&events, None, 0.0, 0.25)
        .into_iter()
        .map(|(_, e)| e.frame)
        .collect();
    assert_eq!(vec![6, 7], partial);
}

/// 判据⑤：省略 `fps` 时生效帧率为 30（`DEFAULT_EVENT_FPS`）。
#[test]
fn fps_default_is_30() {
    assert_eq!(30, DEFAULT_EVENT_FPS);
    assert_eq!(30, event_fps(None));
    assert_eq!(30, event_fps(Some(0)), "非法 0 也回落缺省，不除零");
    assert_eq!(60, event_fps(Some(60)));
    // 帧窗按 30fps 折算：第 3 帧 = [0.1, 0.1333...)。
    let span = EventSpan::new(3, event_fps(None));
    assert!((span.start - 0.1).abs() < 1e-6, "start={}", span.start);
    assert!((span.end - 4.0 / 30.0).abs() < 1e-6, "end={}", span.end);
}

/// 判据⑤：显式写 `"fps": 0` 必须拒收（否则运行期 `frame / fps` 直接除零）。
#[test]
fn fps_zero_rejected() {
    let err = parse_anim(r#"{"clip":"idle","fps":0}"#).unwrap_err();
    assert!(err.contains("fps"), "0 帧率的报错应点名 fps，实际：{err}");
    // 合法帧率照常接受。
    assert_eq!(Some(24), parse_anim(r#"{"fps":24}"#).unwrap().fps);
}

/// 判据⑤：帧窗是半开区间 `[n/fps, (n+1)/fps)`，边界归属下一帧。
///
/// 推进区间取左开右闭 `(from, to]`：`from` 是上一帧已处理过的时刻，
/// 所以「正好落在 from 上的事件」不能重复触发，「正好落在 to 上的」必须触发。
#[test]
fn span_is_half_open() {
    let span = EventSpan::new(12, 30); // [0.4, 0.4333...)
    assert!(span.contains(0.4), "左端应含");
    assert!(!span.contains(span.end), "右端不含（归属下一帧窗）");
    assert!((span.end - 13.0 / 30.0).abs() < 1e-6);

    let events = vec![ev(12, "boundary")];
    // to 正好压在窗起点：触发。
    assert_eq!(1, events_in_span(&events, None, 0.39, 0.4).len());
    // from 正好压在窗起点：不重复触发。
    assert!(events_in_span(&events, None, 0.4, 0.5).is_empty());
}
