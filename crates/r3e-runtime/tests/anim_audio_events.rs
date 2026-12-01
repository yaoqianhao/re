//! M2-F06 判据②的**运行时半边**：`assets/labs/anim_terrain` 的走路脚本每帧按
//! `anim_events()` 快照派发音效，**音频调用次数必须等于事件条数**；把资产的 `events`
//! 声明摘掉之后，同一条脚本跑同样帧数必须**一次都不播**。
//!
//! core 侧（`r3e-core/tests/anim_regression.rs`）守的是「事件帧与触地帧对齐」，本文件守
//! 的是「对齐之后声音真的按事件响起来、没事件就绝不乱响」——两半合起来才是 §9 的判据②。
//!
//! # 为什么要过脚本面
//!
//! `r3e-runtime` 自己不放声音：事件 → 音效键的映射写在 lab 脚本 `walk.rhai` 里
//! （`play_step_sfx`）。所以这里不是「造个事件队列数一数」，而是**真跑脚本 + 真过
//! `AudioHost` 能力面**：脚本读场景这一帧的事件快照，`audio_play` 落到能力面上，
//! 测试在能力面出口数调用次数。脚本若哪天改成「每帧无条件播一次」，这条立刻红。
//!
//! # 无设备
//!
//! 计数用的 `AudioHost` 是本文件里的桩：只记 `Play` / `PlayDefault` 请求，不碰设备、
//! 不读 wav，因此 headless 可跑（与 F06 的「仅 headless 验证」口径一致）。

use std::any::Any;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use r3e_core::host::{AudioHost, AudioReq, AudioRsp};
use r3e_core::{AnimClip, AnimDecl, AnimInstance, InputState, ObjectDesc, Scene};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;

/// 固定步长（与 `r3e-runtime` 的 `HEADLESS_FIXED_DT` 同值）。
const DT: f32 = 1.0 / 60.0;
/// 回归帧数：600 帧 = 10s，与 core 侧判据①③同窗口。
const FRAMES: usize = 600;
/// 片段时长（秒）。
const CLIP_DURATION: f32 = 10.0;
/// 动画实例名（脚本里 `anim_ik_chains("walk")` 用的就是它）。
const INSTANCE: &str = "walk";

// ---------------------------------------------------------------------------
// 资产
// ---------------------------------------------------------------------------

/// 试验场里本测试用得到的两段（`terrain` 判据在 core 侧，这里不需要）。
///
/// 直接吃 `serde_json::Value` 再转成引擎类型：`r3e-runtime` 没有 `serde` 直接依赖，
/// 不为一条测试去动依赖图（dep-check 会记账）。
struct LabFile {
    objects: Vec<ObjectDesc>,
    anim: Option<AnimDecl>,
}

fn lab_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/labs/anim_terrain")
}

fn read_lab() -> LabFile {
    let path = lab_dir().join("anim_terrain.r3e.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("读不到试验场资产 {}：{err}", path.display()));
    let root: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("试验场资产不是合法 JSON：{err}"));

    let objects = serde_json::from_value::<Vec<ObjectDesc>>(
        root.get("objects")
            .cloned()
            .unwrap_or_else(|| panic!("资产缺 objects 段")),
    )
    .unwrap_or_else(|err| panic!("objects 段反序列化失败：{err}"));

    let anim = root
        .get("assets")
        .and_then(|assets| assets.as_array())
        .and_then(|assets| assets.iter().find_map(|asset| asset.get("anim").cloned()))
        .map(|value| {
            serde_json::from_value::<AnimDecl>(value)
                .unwrap_or_else(|err| panic!("anim 段反序列化失败：{err}"))
        });

    LabFile { objects, anim }
}

fn read_script() -> String {
    let path = lab_dir().join("scripts/walk.rhai");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("读不到脚本 {}：{err}", path.display()))
}

// ---------------------------------------------------------------------------
// 计数用的音频能力面
// ---------------------------------------------------------------------------

/// 只记「播了什么」的 `AudioHost`：不碰设备、不解码，headless 可跑。
#[derive(Default)]
struct CountingAudio {
    plays: RefCell<Vec<String>>,
}

impl CountingAudio {
    fn plays(&self) -> Vec<String> {
        self.plays.borrow().clone()
    }
}

impl AudioHost for CountingAudio {
    fn execute(&self, req: AudioReq<'_>) -> AudioRsp {
        match req {
            AudioReq::PlayDefault { key, path } | AudioReq::Play { key, path, .. } => {
                self.plays.borrow_mut().push(format!("{key}|{path}"));
                AudioRsp::Bool(true)
            }
            // 无设备：与真实静默后端同口径（`Audio::silent` 也报 false）。
            AudioReq::DeviceAvailable => AudioRsp::Bool(false),
            _ => AudioRsp::Unit,
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

// ---------------------------------------------------------------------------
// 夹具：真场景 + 真脚本 + 计数能力面
// ---------------------------------------------------------------------------

struct Fixture {
    host: ScriptHost,
    frame: usize,
    doc: Rc<RefCell<Document>>,
    audio: Rc<CountingAudio>,
    hero: u64,
}

impl Fixture {
    /// `keep_events = false` 时把资产 `events` 段摘掉，其余（对象树 / 时长 / 播放位）不变。
    fn new(keep_events: bool) -> Self {
        let lab = read_lab();
        let mut scene = Scene::new();
        for desc in lab.objects {
            scene
                .spawn(desc)
                .expect("试验场里的节点应该能 spawn（父节点必须写在子节点前面）");
        }
        let hero = scene.find_id("hero").expect("资产里应有 hero");
        let anim = lab
            .anim
            .clone()
            .expect("资产的 anim 声明是本次回归的被测对象");

        // 事件只跟实例的播放时间走，不依赖采样轨道：本测试不关心脚，只关心「事件 → 声音」。
        let clip = Arc::new(AnimClip {
            name: INSTANCE.into(),
            duration: CLIP_DURATION,
            tracks: Vec::new(),
        });
        let mut instance = AnimInstance::new(INSTANCE, clip);
        instance.events = if keep_events {
            anim.events.clone()
        } else {
            Vec::new()
        };
        instance.event_fps = anim.fps;
        instance.looping = anim.looping.unwrap_or(false);
        instance.playing = anim.play.unwrap_or(true);
        instance.speed = anim.speed.unwrap_or(1.0);
        instance.time = anim.time.unwrap_or(0.0);
        instance.root_motion.set_decl(anim.root_motion.clone());
        instance.ik.set_decl(anim.ik.clone());
        scene.add_anim_instance(instance);
        scene.update_world_transforms();

        let doc = Rc::new(RefCell::new(Document::new(scene)));
        let physics = Rc::new(RefCell::new(Physics::new()));
        let input = Rc::new(RefCell::new(InputState::default()));
        let audio = Rc::new(CountingAudio::default());
        let host = ScriptHost::new_with_audio(
            Rc::clone(&doc),
            PhysicsFacade::wrap(physics),
            input,
            Rc::clone(&audio) as Rc<dyn AudioHost>,
        );
        Self {
            host,
            frame: 0,
            doc,
            audio,
            hero,
        }
    }

    /// 载入 lab 脚本：`load_str` 会顺带跑一次 `on_start`，与运行时开机同路。
    fn load(&mut self) {
        let src = read_script();
        self.host
            .load_str(&src, "walk.rhai")
            .unwrap_or_else(|e| panic!("lab 脚本载入失败：{e}"));
    }

    /// 推一帧并派发声音，返回本帧事件条数。
    ///
    /// 顺序与运行时同：`update_animations` → 根运动差分落到实体 → `update_world_transforms`
    /// → 脚本 `on_update`（读这一帧的事件快照）。
    fn step(&mut self) -> usize {
        let before = self.prev_accum();
        {
            let mut doc = self.doc.borrow_mut();
            doc.write(|scene| scene.update_animations(DT));
            let now = doc
                .as_scene()
                .anim_instance(INSTANCE)
                .expect("实例在")
                .root_motion
                .accum();
            let delta = now - before;
            let hero = self.hero;
            doc.write(move |scene| {
                if delta.length_squared() > 0.0 {
                    if let Some(node) = scene.get_mut(hero) {
                        node.transform.position += delta;
                    }
                }
                scene.update_world_transforms();
            });
        }
        let fired = self.doc.borrow().as_scene().anim_events().to_vec();
        let frame = self.frame;
        self.frame += 1;
        let t = frame as f64 * DT as f64;
        self.host.tick(DT as f64, t, frame as u64, 1.0 / DT as f64);
        fired
            .iter()
            .filter(|e| e.name.starts_with("sfx.step."))
            .count()
    }

    fn prev_accum(&self) -> glam::Vec3 {
        self.doc
            .borrow()
            .as_scene()
            .anim_instance(INSTANCE)
            .expect("实例在")
            .root_motion
            .accum()
    }
}

// ---------------------------------------------------------------------------
// 判据②（运行时半边）
// ---------------------------------------------------------------------------

/// 判据②：**声音跟着事件响**。
///
/// 两段都要成立才算过：
///
/// 1. 资产照原样（`events` 段在）：600 帧里脚本每派发一条事件就调一次 `audio_play`，
///    调用次数 == 事件条数，且左右脚音效键的分布与事件表一致（`step_left` 16 / `step_right` 17）。
/// 2. 把 `events` 段摘掉（其余全同）：同一条脚本、同样 600 帧，**一次都不播**——
///    这条专治「脚本自己造节奏」「事件没了还在响」这类假绿。
#[test]
fn audio_calls_match_events_and_vanish_without_them() {
    // ---- ① 有事件：调用次数 == 事件条数 ----
    let mut loud = Fixture::new(true);
    loud.load();

    let mut events = 0usize;
    for _ in 0..FRAMES {
        events += loud.step();
    }
    let plays = loud.audio.plays();
    assert!(
        events > 0,
        "600 帧里一条脚步声事件都没有，判据没有判别力（先查资产的 events 段）"
    );
    assert_eq!(
        events,
        plays.len(),
        "音频调用次数（{}）必须等于事件条数（{}）",
        plays.len(),
        events
    );
    let left = plays.iter().filter(|p| p.starts_with("step_left|")).count();
    let right = plays
        .iter()
        .filter(|p| p.starts_with("step_right|"))
        .count();
    assert_eq!(events, left + right, "每条事件都必须落到左右脚音效键之一");
    assert!(
        left > 0 && right > 0,
        "左右脚都该有声音：左 {left} / 右 {right}"
    );
    assert!(
        left.abs_diff(right) <= 1,
        "左右脚落地次数应当轮换（差 ≤ 1）：左 {left} / 右 {right}"
    );

    // ---- ② 摘掉事件：同脚本零调用 ----
    let mut quiet = Fixture::new(false);
    quiet.load();
    let mut quiet_events = 0usize;
    for _ in 0..FRAMES {
        quiet_events += quiet.step();
    }
    assert_eq!(0, quiet_events, "摘掉 events 后不该再有任何脚步声事件");
    assert!(
        quiet.audio.plays().is_empty(),
        "摘掉 events 后音频调用必须是 0 次，实际 {} 次：{:?}",
        quiet.audio.plays().len(),
        quiet.audio.plays()
    );

    println!(
        "判据② 运行时：{} 帧共 {} 条脚步声事件 → {} 次 audio_play（左 {left} / 右 {right}）；\
         摘掉 events 后 0 条事件 → 0 次调用",
        FRAMES,
        events,
        plays.len()
    );
}
