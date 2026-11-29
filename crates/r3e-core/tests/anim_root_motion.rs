//! M2 F03 判据：**根运动提取**（`r3e_core::anim_root_motion`）的数据层守卫。
//!
//! F03 的口径是「位移从轨道里取出来、由实体自己走」，本文件守的是**取出来那一步**：
//! 取到的量对不对（①⑤⑥⑦）、该剥的有没有剥（②）、没声明的有没有被牵连（③⑧）、
//! 长跑会不会漂（⑨）、落盘形态有没有变（⑩）。「谁来走」是运行时的事，落在
//! `crates/r3e-runtime/tests/anim_root_motion_drv.rs`（判据④）。
//!
//! 判据映射（`docs/m2/M2_F_PLAN.md` §6）：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `accum_matches_theory_within_1e_4` | ① `accum` 与理论 `v·t` 差 < 1e-4 |
//! | `consumed_root_track_strips_translation_only` | ② 被消费的根轨道剥离平移、不重复驱动 |
//! | `undeclared_root_track_writes_bits_identically` | ③ 未声明时逐帧姿态与改动前逐位不变 |
//! | `wrap_keeps_delta_continuous` | ⑤ 回绕时位移连续不跳变 |
//! | `yaw_only_drops_pitch_and_roll` | ⑥ `yaw_only` 只取绕 Y，不引入俯仰滚转 |
//! | `scale_applies_to_extracted_delta` | 声明里的 `scale` 只缩放位移 |
//! | `missing_root_path_degrades_to_f02_behavior` | 声明了但轨道不存在 → 退化为旧行为、不 panic |
//! | `long_run_accumulator_keeps_precision` | 累积器长跑不漂（`f64` 内部累加） |
//! | `decl_serde_omits_defaults_and_roundtrips` | 落盘契约：缺省不输出键、往返逐字段相等 |

use std::sync::Arc;

use glam::{EulerRot, Quat, Vec3};
use r3e_core::anim::{wrap_time, AnimBinding};
use r3e_core::{
    AnimClip, AnimInstance, AnimKey, AnimTrack, ObjectDesc, RootMotionDecl, RootMotionState, Scene,
};

// ---------------------------------------------------------------------------
// 夹具
// ---------------------------------------------------------------------------

/// 一条位置的线性根轨道：`0s` 在原点，`dur` 秒走到 `speed * dur`。
///
/// 速度恒定是判据①的前提：只有这样「理论位移」才有一个不含插值误差的闭式值 `v·t`。
fn linear_root(path: &str, dur: f32, speed: Vec3) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index: 0,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            AnimKey {
                time: dur,
                position: speed * dur,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        ],
    }
}

/// 一条旋转轨道：`0s` 单位旋转，`dur` 秒转到 `q`。
fn rot_root(path: &str, dur: f32, q: Quat) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index: 0,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            AnimKey {
                time: dur,
                position: Vec3::ZERO,
                rotation: q,
                scale: Vec3::ONE,
            },
        ],
    }
}

fn clip_of(name: &str, duration: f32, tracks: Vec<AnimTrack>) -> Arc<AnimClip> {
    Arc::new(AnimClip {
        name: name.to_string(),
        duration,
        tracks,
    })
}

fn binding(node: u64, node_index: u32, path: &str, track: u32) -> AnimBinding {
    AnimBinding {
        node,
        node_index,
        path: path.to_string(),
        track,
    }
}

fn declared(path: &str) -> RootMotionState {
    let mut st = RootMotionState::default();
    st.set_decl(Some(RootMotionDecl::new(path)));
    st
}

/// 按「逐帧推进 + 循环取模」的方式驱动 `n` 帧，返回每帧的提取结果。
fn drive(
    st: &mut RootMotionState,
    clip: &AnimClip,
    bindings: &[AnimBinding],
    dt: f32,
    frames: usize,
) -> Vec<Option<r3e_core::RootMotionFrame>> {
    let mut out = Vec::with_capacity(frames);
    let mut raw = 0.0f32;
    let mut prev = 0.0f32;
    for _ in 0..frames {
        raw += dt;
        let cur = wrap_time(raw, true, clip.duration);
        out.push(st.step(prev, cur, clip, bindings));
        prev = cur;
    }
    out
}

fn bits3(v: Vec3) -> [u32; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

// ---------------------------------------------------------------------------
// 判据①：累积位移与理论值一致
// ---------------------------------------------------------------------------

/// 判据①：1 m/s 走 120 帧（2.0s），`accum.x` 与理论位移 `v·(t − 首帧)` 差 < 1e-4。
///
/// 首帧只立差分基准、不产位移（否则第一帧会凭空多出 `dt` 的位移），所以理论值是
/// `119 · dt` 而不是 `120 · dt`。
#[test]
fn accum_matches_theory_within_1e_4() {
    let clip = clip_of("walk", 10.0, vec![linear_root("Root", 10.0, Vec3::X)]);
    let mut st = declared("Root");
    let dt = 1.0 / 60.0;
    let frames = drive(&mut st, &clip, &[], dt, 120);

    assert_eq!(120, frames.len());
    assert!(
        frames.iter().all(|f| f.is_some()),
        "声明有效时每帧都该提取到"
    );
    let expected = 119.0 * dt;
    assert!(
        (st.accum().x - expected).abs() < 1e-4,
        "accum.x={} 与理论 {} 差超过 1e-4",
        st.accum().x,
        expected
    );
    assert_eq!(0.0, st.accum().y, "只有 +X 轨道不得渗到 Y");
    assert_eq!(0.0, st.accum().z, "只有 +X 轨道不得渗到 Z");
    assert_eq!(119, st.frames(), "首帧不产位移，之后每帧一次");
    assert_eq!(0, st.wraps(), "2.0s / 10.0s 不该回绕");
}

// ---------------------------------------------------------------------------
// 判据②：被消费的根轨道剥离平移
// ---------------------------------------------------------------------------

/// 判据②：根轨道被消费后**不再写平移**（旋转 / 缩放照写），同实例的另一条轨道照常驱动。
///
/// 判别力：`Body` 轨道沿 +Y，跑 0.5s 后必须真的到 `y = 0.5`；如果剥离逻辑误伤整条
/// 绑定表（把所有人都不写），这条断言会红。
#[test]
fn consumed_root_track_strips_translation_only() {
    let mut scene = Scene::new();
    scene
        .spawn(ObjectDesc {
            name: "hero".into(),
            ..ObjectDesc::default()
        })
        .expect("spawn hero");
    scene
        .spawn(ObjectDesc {
            name: "hero/body".into(),
            parent: Some("hero".into()),
            ..ObjectDesc::default()
        })
        .expect("spawn body");
    let hero = scene.find_id("hero").expect("hero 有 id");
    let body = scene.find_id("hero/body").expect("body 有 id");

    let clip = clip_of(
        "walk",
        2.0,
        vec![
            linear_root("Root", 2.0, Vec3::X),
            linear_root("Body", 2.0, Vec3::Y),
        ],
    );
    let mut inst = AnimInstance::new("walk", clip);
    inst.bindings = vec![binding(hero, 0, "Root", 0), binding(body, 1, "Body", 1)];
    inst.root_motion.set_decl(Some(RootMotionDecl::new("Root")));
    scene.add_anim_instance(inst);

    scene.update_animations(0.5);

    assert_eq!(
        bits3(Vec3::ZERO),
        bits3(scene.find("hero").expect("hero").transform.position),
        "被消费的根轨道不得再写平移，否则与实体位移叠加成双倍位移（滑步）"
    );
    let body_y = scene.find("hero/body").expect("body").transform.position.y;
    assert!(
        (body_y - 0.5).abs() < 1e-4,
        "未被消费的轨道必须照常驱动：body.y={body_y}"
    );
    let state = &scene.anim_instance("walk").expect("实例在").root_motion;
    assert_eq!(
        Some(0),
        state.track(),
        "剥离必须发生在「确认消费成功」之后：轨道要能解析到 0 号"
    );
    assert_eq!(0, state.frames(), "首帧只立差分基准，还不产位移");
}

// ---------------------------------------------------------------------------
// 判据③：未声明时逐帧姿态逐位不变
// ---------------------------------------------------------------------------

/// 判据③：未声明 `root_motion` 的实例，30 帧的根节点变换与「直接采样轨道」**逐位相等**。
///
/// 「直接采样轨道」就是 F02 的写回口径（`node.transform = track.sample(time)`），
/// 因此这是「与改动前逐位不变」的可执行化：不引入第三方基准文件，也不依赖浮点容差。
/// 对照组声明了根运动，同时断言它的累积器真的在长（证明上面的相等不是因为两边都没动）。
#[test]
fn undeclared_root_track_writes_bits_identically() {
    let build = |decl: Option<RootMotionDecl>| {
        let mut scene = Scene::new();
        scene
            .spawn(ObjectDesc {
                name: "hero".into(),
                ..ObjectDesc::default()
            })
            .expect("spawn hero");
        let hero = scene.find_id("hero").expect("hero 有 id");
        let clip = clip_of("walk", 4.0, vec![linear_root("Root", 4.0, Vec3::X)]);
        let mut inst = AnimInstance::new("walk", clip.clone());
        inst.bindings = vec![binding(hero, 0, "Root", 0)];
        inst.root_motion.set_decl(decl);
        scene.add_anim_instance(inst);
        (scene, clip)
    };

    let (mut plain, clip) = build(None);
    let (mut declared_scene, _) = build(Some(RootMotionDecl::new("Root")));

    for frame in 1..=30 {
        plain.update_animations(1.0 / 60.0);
        declared_scene.update_animations(1.0 / 60.0);

        let time = plain.anim_instance("walk").expect("实例在").sample_time();
        let expect = clip.tracks[0].sample(time).expect("轨道可采样");
        let got = plain.find("hero").expect("hero").transform;
        assert_eq!(
            bits3(expect.position),
            bits3(got.position),
            "第 {frame} 帧：未声明根运动时位置必须与轨道采样逐位相同"
        );
        assert_eq!(
            expect.rotation.to_array().map(f32::to_bits),
            got.rotation.to_array().map(f32::to_bits),
            "第 {frame} 帧：未声明根运动时旋转必须与轨道采样逐位相同"
        );
        assert_eq!(
            bits3(expect.scale),
            bits3(got.scale),
            "第 {frame} 帧：未声明根运动时缩放必须与轨道采样逐位相同"
        );
    }

    let plain_state = &plain.anim_instance("walk").expect("实例在").root_motion;
    assert_eq!(0, plain_state.frames(), "未声明时累积器不得动");
    assert_eq!(bits3(Vec3::ZERO), bits3(plain_state.accum()));

    let declared_state = &declared_scene
        .anim_instance("walk")
        .expect("实例在")
        .root_motion;
    assert!(
        declared_state.accum().x > 0.4,
        "对照组必须真的累积到位移，否则上面对比没有判别力：accum={}",
        declared_state.accum().x
    );
    assert_eq!(
        bits3(Vec3::ZERO),
        bits3(
            declared_scene
                .find("hero")
                .expect("hero")
                .transform
                .position
        ),
        "对照组的位置由实体驱动，姿态侧应停在基准位"
    );
}

// ---------------------------------------------------------------------------
// 判据⑤：回绕连续
// ---------------------------------------------------------------------------

/// 判据⑤：1.0s 片段循环跑 3 圈，**每一帧**的位移（含回绕那帧）都等于 `v·dt`。
///
/// 没有两段拼接时，回绕帧会得到 `-(duration − dt)` 量级的负位移（本例约 −0.95），
/// 实体表现就是「被弹回去」。
#[test]
fn wrap_keeps_delta_continuous() {
    let clip = clip_of("walk", 1.0, vec![linear_root("Root", 1.0, Vec3::X)]);
    let mut st = declared("Root");
    let dt = 0.05;
    let frames = drive(&mut st, &clip, &[], dt, 60);

    // 首帧只立基准，其余 59 帧每帧都应恰好走 v·dt
    for (i, frame) in frames.iter().enumerate().skip(1) {
        let f = frame.expect("每帧都该提取到");
        assert!(
            (f.delta.x - dt).abs() < 1e-4,
            "第 {i} 帧位移 {} 偏离 {dt}（回绕帧必须两段拼接）",
            f.delta.x
        );
    }
    assert_eq!(
        2,
        st.wraps(),
        "60 帧 × 0.05s = 3.0s 应绕 2 圈（第 3 圈未满）"
    );
    let expected = 59.0 * dt;
    assert!(
        (st.accum().x - expected).abs() < 1e-4,
        "回绕不得吃掉位移：accum={} 期望 {expected}",
        st.accum().x
    );
}

// ---------------------------------------------------------------------------
// 判据⑥：yaw_only
// ---------------------------------------------------------------------------

/// 判据⑥：`yaw_only = true` 时只取绕 Y 的偏航，俯仰 / 滚转被丢弃且计数。
///
/// 判别力：同一条轨道在全旋转模式下 `delta_rotation` 的 x / z 分量非零，说明上面的
/// 「x 与 z 都为零」确实是 `yaw_only` 干的，而不是这条轨道本来就只转 Y。
#[test]
fn yaw_only_drops_pitch_and_roll() {
    let q = Quat::from_euler(
        EulerRot::YXZ,
        90f32.to_radians(),
        25f32.to_radians(),
        10f32.to_radians(),
    );
    let clip = clip_of("turn", 2.0, vec![rot_root("Root", 2.0, q)]);

    let mut yaw_only = RootMotionState::default();
    yaw_only.set_decl(Some(RootMotionDecl::new("Root").with_yaw_only(true)));
    let mut full = declared("Root");

    // 第一帧立基准，第二帧取到「identity → q」的整段增量
    for st in [&mut yaw_only, &mut full] {
        st.step(0.0, 0.0, &clip, &[]);
    }
    let got = yaw_only.step(0.0, 2.0, &clip, &[]).expect("yaw_only 帧");
    let all = full.step(0.0, 2.0, &clip, &[]).expect("全旋转帧");

    assert!(
        got.delta_rotation.x.abs() < 1e-6 && got.delta_rotation.z.abs() < 1e-6,
        "yaw_only 输出必须是纯 Y 轴四元数，实得 {:?}",
        got.delta_rotation
    );
    assert!(
        (got.delta_yaw - 90f32.to_radians()).abs() < 1e-4,
        "偏航应为 90°，实得 {}",
        got.delta_yaw
    );
    assert_eq!(1, yaw_only.yaw_discarded(), "俯仰 / 滚转被丢弃要计数");

    assert!(
        all.delta_rotation.x.abs() > 1e-3 || all.delta_rotation.z.abs() > 1e-3,
        "全旋转模式必须保留 x / z 分量，否则上面对比无判别力：{:?}",
        all.delta_rotation
    );
    assert_eq!(0, full.yaw_discarded(), "全旋转模式不丢弃任何分量");
}

// ---------------------------------------------------------------------------
// 缩放
// ---------------------------------------------------------------------------

/// 声明的 `scale` 只缩放位移：`scale = 0.01`（厘米建模）后累积量是原始的 1%。
#[test]
fn scale_applies_to_extracted_delta() {
    let clip = clip_of("walk", 10.0, vec![linear_root("Root", 10.0, Vec3::X)]);
    let mut unit = declared("Root");
    let mut centi = RootMotionState::default();
    centi.set_decl(Some(RootMotionDecl::new("Root").with_scale(0.01)));

    drive(&mut unit, &clip, &[], 1.0 / 60.0, 120);
    drive(&mut centi, &clip, &[], 1.0 / 60.0, 120);

    assert!(unit.accum().x > 1.0, "1.0 缩放应得到米级位移");
    assert!(
        (centi.accum().x - unit.accum().x * 0.01).abs() < 1e-6,
        "0.01 缩放后应为 {}，实得 {}",
        unit.accum().x * 0.01,
        centi.accum().x
    );
}

// ---------------------------------------------------------------------------
// 无根轨道
// ---------------------------------------------------------------------------

/// 声明了但片段里查不到这条轨道：不产位移、不剥离、不 panic，姿态退回 F02 行为。
#[test]
fn missing_root_path_degrades_to_f02_behavior() {
    let clip = clip_of("walk", 2.0, vec![linear_root("Root", 2.0, Vec3::X)]);
    let mut st = declared("Missing/Root");
    let frames = drive(&mut st, &clip, &[], 0.5, 4);

    assert!(
        frames.iter().all(|f| f.is_none()),
        "找不到轨道时每帧都该返回 None"
    );
    assert_eq!(bits3(Vec3::ZERO), bits3(st.accum()));
    assert_eq!(0, st.frames());
    assert_eq!(
        4,
        st.skipped(),
        "每次查不到要计一次，便于日志定位拼错的路径"
    );

    // 场景侧：没剥成功，根节点照旧跟着轨道走
    let mut scene = Scene::new();
    scene
        .spawn(ObjectDesc {
            name: "hero".into(),
            ..ObjectDesc::default()
        })
        .expect("spawn hero");
    let hero = scene.find_id("hero").expect("hero 有 id");
    let mut inst = AnimInstance::new("walk", clip.clone());
    inst.bindings = vec![binding(hero, 0, "Root", 0)];
    inst.root_motion
        .set_decl(Some(RootMotionDecl::new("Missing/Root")));
    scene.add_anim_instance(inst);
    scene.update_animations(0.5);
    let x = scene.find("hero").expect("hero").transform.position.x;
    assert!(
        (x - 0.5).abs() < 1e-4,
        "剥离必须以「轨道找到了」为前提，实得 x={x}"
    );
}

// ---------------------------------------------------------------------------
// 长跑精度
// ---------------------------------------------------------------------------

/// 累积器用 `f64` 内部存放：2400 帧小步长下 `accum` 与理论差 < 1e-4。
///
/// 慢速（0.1 m/s，10s 走 1m）而非快速：位移量级小，`f32` 采样的差分误差就小，
/// 这条才测得到「累加」本身而不被采样精度淹没。
#[test]
fn long_run_accumulator_keeps_precision() {
    let clip = clip_of(
        "walk",
        100.0,
        vec![linear_root("Root", 100.0, Vec3::X * 0.1)],
    );
    let mut st = declared("Root");
    let dt = 1.0 / 240.0;
    drive(&mut st, &clip, &[], dt, 2400);

    let expected = 2399.0 * dt * 0.1;
    assert!(
        (st.accum().x - expected).abs() < 1e-4,
        "10s 长跑后 accum={} 与理论 {expected} 差超过 1e-4",
        st.accum().x
    );
    assert!(
        (st.accum_exact()[0] - st.accum().x as f64).abs() < 1e-5,
        "f64 内部累积折回 f32 只该有末位差，实得 {} vs {}",
        st.accum_exact()[0],
        st.accum().x
    );
    assert_eq!(2399, st.frames());
}

// ---------------------------------------------------------------------------
// 落盘契约
// ---------------------------------------------------------------------------

/// 落盘契钥：`scale` / `yaw_only` 取缺省时不输出键、`root_motion` 缺省时不输出键，
/// 往返逐字段相等。既有场景重存后字节因此不变。
#[test]
fn decl_serde_omits_defaults_and_roundtrips() {
    let bare = RootMotionDecl::new("Root");
    let text = serde_json::to_string(&bare).expect("序列化");
    assert_eq!(
        r#"{"path":"Root"}"#, text,
        "缺省 scale / yaw_only 不得输出键"
    );

    let full = RootMotionDecl::new("Root")
        .with_scale(0.01)
        .with_yaw_only(true);
    let text = serde_json::to_string(&full).expect("序列化");
    assert_eq!(
        r#"{"path":"Root","scale":0.01,"yaw_only":true}"#, text,
        "非缺省值要按声明序落盘"
    );
    let back: RootMotionDecl = serde_json::from_str(&text).expect("反序列化");
    assert_eq!(full, back, "往返后逐字段相等");

    let plain = r3e_core::AnimDecl {
        clip: Some("walk".into()),
        ..r3e_core::AnimDecl::default()
    };
    let text = serde_json::to_string(&plain).expect("序列化");
    assert!(
        !text.contains("root_motion"),
        "未声明根运动不得输出键：{text}"
    );
    assert_eq!(r#"{"clip":"walk"}"#, text, "既有字段形态不得变化");

    let with_rm = r3e_core::AnimDecl {
        clip: Some("walk".into()),
        root_motion: Some(full.clone()),
        ..r3e_core::AnimDecl::default()
    };
    let text = serde_json::to_string(&with_rm).expect("序列化");
    assert!(
        text.contains(r#""root_motion":{"path":"Root","scale":0.01,"yaw_only":true}"#),
        "声明要落成嵌套对象：{text}"
    );
    let scene = Scene::from_json_str(&format!(
        r#"{{"name":"f03","objects":[],"assets":[{{"path":"models/x.fbx","anim":{text}}}]}}"#
    ))
    .expect("场景应能解析");
    assert_eq!(
        Some(full),
        scene.assets[0].anim.clone().expect("anim 在").root_motion,
        "从场景文件读回来必须逐字段相等"
    );
}
