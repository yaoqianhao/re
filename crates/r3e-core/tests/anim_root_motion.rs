//! M2 契约：根运动只剩**落盘数据**，不再有任何运行期位移路径。
//!
//! 方案 v2.0（`docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md` §0 / §4.2）定稿：
//! 位置权威收敛为实体，动画根平移在采样阶段恒置零。F03 那套「提取 → 累积 → 直写实体 →
//! 姿态剥离」的代码路径已整段删除（`RootMotionState` / `RootMotionFrame` /
//! `r3e-runtime::anim_root_motion` 全部消失），本文件随之改写为**反向守卫**：
//!
//! | 测试 | 守什么 |
//! | --- | --- |
//! | [`root_translation_is_zeroed_and_base_position_kept`] | 根轨道带位移时，根节点位置一动不动（静态基准位）；旋转照常写 |
//! | [`multi_root_skeletons_are_all_zeroed`] | 多根骨架的每个根都被认出来并清零，不能只清第一个 |
//! | [`root_never_drifts_over_long_run`] | 6000 帧逐帧逐位相等：不存在任何积分路径可累积漂移 |
//! | [`missing_root_track_is_harmless`] | 声明了根轨道但 clip 里没有该轨道 → 不 panic、不写位置 |
//! | [`non_root_bindings_still_drive_translation`] | 「清零」不能误伤非根绑定（否则整个姿态塌成原地不动） |
//! | [`is_ignored_at_runtime_ignores_every_decl_shape`] | 任何形态的 `root_motion` 声明都恒被忽略 |
//! | [`decl_serde_omits_defaults_and_roundtrips`] | 落盘形态不变：缺省不输出键、往返逐字段相等 |
//!
//! 为什么留着这些测试而不是删掉整份文件：M2 的成果是「**行为消失**」，而行为消失是最容易
//! 被后人顺手改回来的一类改动。留着反向守卫，等于把「根平移必须为零」钉成可执行事实。

use std::sync::Arc;

use glam::{Quat, Vec3};
use r3e_core::anim::{AnimBinding, NO_TRACK};
use r3e_core::{AnimClip, AnimInstance, AnimKey, AnimTrack, ObjectDesc, RootMotionDecl, Scene};

// ---------------------------------------------------------------------------
// 夹具
// ---------------------------------------------------------------------------

/// 一条位置的线性根轨道：`0s` 在原点，`dur` 秒走到 `speed * dur`。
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
        step: false,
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
        step: false,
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

fn bits3(v: Vec3) -> [u32; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

fn bits4(q: Quat) -> [u32; 4] {
    q.to_array().map(f32::to_bits)
}

/// 造一个 `hero` + 子节点 `hero/body` 的最小骨架，`hero` 的静态基准位设成非原点，
/// 用来区分「位置被清零」和「位置被保留」——基准位是原点的话两者无法分辨。
fn hero_and_child(base: Vec3) -> (Scene, u64, u64) {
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
    scene.get_mut(hero).expect("hero 在").transform.position = base;
    (scene, hero, body)
}

// ---------------------------------------------------------------------------
// M1 核心：根平移恒置零，静态基准位不动
// ---------------------------------------------------------------------------

/// 根轨道同时带位移（+X 2 m/s）与旋转时：
///
/// 1. 根节点的**位置一动不动**——既不能被轨道写成 `2.0`，也不能被写成 `0.0`；
/// 2. 根节点的**旋转照常写**——清零只针对平移，误伤旋转会让整个骨架朝向失效。
///
/// 判别力：如果把清零写成「把采样位置直接写回」（`transform.position = ZERO`），
/// 基准位 `(3, 4, 5)` 会变成 `(0, 0, 0)`，第 1 条断言立刻红。
#[test]
fn root_translation_is_zeroed_and_base_position_kept() {
    let base = Vec3::new(3.0, 4.0, 5.0);
    let (mut scene, hero, _body) = hero_and_child(base);

    let ninety = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let clip = clip_of(
        "walk",
        2.0,
        vec![
            linear_root("Root", 2.0, Vec3::X * 2.0),
            rot_root("RootRot", 2.0, ninety),
        ],
    );
    let mut inst = AnimInstance::new("walk", clip);
    inst.bindings = vec![binding(hero, 0, "Root", 0), binding(hero, 0, "RootRot", 1)];
    scene.add_anim_instance(inst);

    scene.update_animations(0.5);

    let got = scene.find("hero").expect("hero").transform;
    assert_eq!(
        bits3(base),
        bits3(got.position),
        "根平移必须恒置零且保留静态基准位：位置 {:?} 被写动了（基准位 {:?}）",
        got.position,
        base
    );
    assert_ne!(
        bits4(Quat::IDENTITY),
        bits4(got.rotation),
        "根节点的旋转必须照常被动画驱动（清零只针对平移）"
    );
}

/// 多根骨架：两条互不为祖先的根轨道都要被认出来并清零。
///
/// 判别力：只清第一个根的实现会让第二条轨道把位置写进来（`z` 变成 2.0）。
#[test]
fn multi_root_skeletons_are_all_zeroed() {
    let base = Vec3::new(-7.0, 0.5, 1.0);
    let mut scene = Scene::new();
    for name in ["rig_a", "rig_b"] {
        scene
            .spawn(ObjectDesc {
                name: name.into(),
                ..ObjectDesc::default()
            })
            .expect("spawn 根");
    }
    let a = scene.find_id("rig_a").expect("rig_a");
    let b = scene.find_id("rig_b").expect("rig_b");
    scene.get_mut(a).expect("a 在").transform.position = base;
    scene.get_mut(b).expect("b 在").transform.position = base;

    let clip = clip_of(
        "walk",
        2.0,
        vec![
            linear_root("RigA", 2.0, Vec3::X * 2.0),
            linear_root("RigB", 2.0, Vec3::Z * 2.0),
        ],
    );
    let mut inst = AnimInstance::new("walk", clip);
    inst.bindings = vec![binding(a, 0, "RigA", 0), binding(b, 1, "RigB", 1)];
    scene.add_anim_instance(inst);

    scene.update_animations(0.5);

    let roots = scene
        .anim_instance("walk")
        .expect("实例在")
        .root_nodes
        .clone();
    assert_eq!(
        2,
        roots.len(),
        "两条互不为祖先的绑定都该被判为根：{roots:?}"
    );
    for (id, name) in [(a, "rig_a"), (b, "rig_b")] {
        assert_eq!(
            bits3(base),
            bits3(scene.get(id).expect("根在").transform.position),
            "{name} 的根平移没有被清零"
        );
    }
}

/// 「清零」必须只打根：非根绑定（`hero/body`）照常吃动画平移。
///
/// 判别力：若把清零条件写宽（例如按 `track == 0` 或按「无父节点」误判），`body.y`
/// 会停在 0 而不是 0.5。
#[test]
fn non_root_bindings_still_drive_translation() {
    let (mut scene, hero, body) = hero_and_child(Vec3::ZERO);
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
    scene.add_anim_instance(inst);

    scene.update_animations(0.5);

    let body_y = scene.find("hero/body").expect("body").transform.position.y;
    assert!(
        (body_y - 0.5).abs() < 1e-4,
        "非根绑定必须照常驱动：body.y={body_y}"
    );
}

/// 长跑 6000 帧（100 s，跨 50 个片段循环）：根节点位置每帧逐位等于基准位。
///
/// 这是「根位移积分路径已删除」最直接的证据——只要还有任何一处在累加位移，
/// 100 秒下来一定漂得出来，而且用 `to_bits` 比对连 1e-7 的渗漏都藏不住。
#[test]
fn root_never_drifts_over_long_run() {
    let base = Vec3::new(-5.6, 0.0, 0.25);
    let (mut scene, hero, _body) = hero_and_child(base);
    let clip = clip_of("walk", 4.0, vec![linear_root("Root", 4.0, Vec3::X)]);
    let mut inst = AnimInstance::new("walk", clip);
    inst.bindings = vec![binding(hero, 0, "Root", 0)];
    scene.add_anim_instance(inst);

    for frame in 1..=6000 {
        scene.update_animations(1.0 / 60.0);
        let got = scene.get(hero).expect("hero 在").transform.position;
        assert_eq!(
            bits3(base),
            bits3(got),
            "第 {frame} 帧根位置漂到 {:?}（基准位 {:?}）",
            got,
            base
        );
    }
}

/// 绑定表写了根轨道、但 clip 里根本没有这条轨道（`track = NO_TRACK`）：不 panic、不写位置。
#[test]
fn missing_root_track_is_harmless() {
    let base = Vec3::new(1.5, 2.5, -3.5);
    let (mut scene, hero, _body) = hero_and_child(base);
    let clip = clip_of("walk", 2.0, vec![]);
    let mut inst = AnimInstance::new("walk", clip);
    inst.bindings = vec![binding(hero, 0, "Root", NO_TRACK)];
    scene.add_anim_instance(inst);

    scene.update_animations(1.0 / 60.0);

    assert_eq!(
        bits3(base),
        bits3(scene.get(hero).expect("hero 在").transform.position),
        "轨道缺失时不得写位置"
    );
}

// ---------------------------------------------------------------------------
// 声明口径：认数据、不认行为
// ---------------------------------------------------------------------------

/// 任何形态的 `root_motion` 声明都恒被忽略：`is_ignored_at_runtime` 对 `Some(_)` 恒 true。
///
/// 判别力：如果将来有人把「声明存在 → 返回 false（即生效）」改回来，这条会红，
/// 逼迫他同时面对本文件其余测试（它们都建立在「声明不影响行为」之上）。
#[test]
fn is_ignored_at_runtime_ignores_every_decl_shape() {
    assert!(
        !r3e_core::is_ignored_at_runtime(&None),
        "没声明就谈不上忽略"
    );
    for decl in [
        RootMotionDecl::new("Root"),
        RootMotionDecl::new("Root").with_scale(0.01),
        RootMotionDecl::new("Root").with_yaw_only(true),
        RootMotionDecl::new("Root")
            .with_scale(0.01)
            .with_yaw_only(true),
    ] {
        assert!(
            r3e_core::is_ignored_at_runtime(&Some(decl.clone())),
            "声明 {decl:?} 必须被忽略（M2 起根运动不产生位移）"
        );
    }
}

// ---------------------------------------------------------------------------
// 落盘契约
// ---------------------------------------------------------------------------

/// 落盘契约：`scale` / `yaw_only` 取缺省时不输出键、`root_motion` 缺省时不输出键，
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
        "从场景文件读回来必须逐字段相等（数据仍在，只是没人消费）"
    );
}
