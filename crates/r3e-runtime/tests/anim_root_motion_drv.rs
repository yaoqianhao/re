//! M2 F03 判据④：**根运动与脚本运动学的互斥**，以及「位移真的落到实体上」的闭环。
//!
//! core 侧（`r3e-core/tests/anim_root_motion.rs`）守的是「从轨道里取出来的对不对」，
//! 本文件守的是「取出来之后谁说了算、落到哪」：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `declared_beats_script_without_stacking` | ④ 显式声明与脚本同时启用时声明优先，**不叠加** |
//! | `undeclared_keeps_script_and_kills_nonfinite` | ④ 反向：没声明时脚本照常；非有限值不入位置 |
//! | `extracted_root_motion_drives_entity_without_slide` | ①③（运行时侧）实体位移与提取量对账，`drift ≈ 0` |
//! | `rebase_after_teleport_clears_accum` | 传送后累积器清零、基准位刷新 |
//! | `destroyed_entity_is_counted_not_panicked` | 实体没了要计数并停手，不是 panic / 不是继续写 |
//!
//! 全部不开窗口、不建 GPU：只吃 `Scene` 与 `Vec3`。

use glam::Vec3;
use r3e_core::anim::AnimBinding;
use r3e_core::{AnimClip, AnimInstance, AnimKey, AnimTrack, ObjectDesc, RootMotionDecl, Scene};
use r3e_runtime::anim_root_motion::{RootMotionDriver, RootMotionSource};

// ---------------------------------------------------------------------------
// 夹具
// ---------------------------------------------------------------------------

fn linear_root(path: &str, dur: f32, speed: Vec3) -> AnimTrack {
    AnimTrack {
        node_path: path.to_string(),
        node_index: 0,
        keys: vec![
            AnimKey {
                time: 0.0,
                position: Vec3::ZERO,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            },
            AnimKey {
                time: dur,
                position: speed * dur,
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        ],
    }
}

/// 造一个「一个实体 + 一条声明了根运动的走」的场景，返回 `(场景, 实体 id)`。
fn walking_scene(speed: Vec3, decl: Option<RootMotionDecl>) -> (Scene, u64) {
    let mut scene = Scene::new();
    scene
        .spawn(ObjectDesc {
            name: "hero".into(),
            ..ObjectDesc::default()
        })
        .expect("spawn hero");
    let hero = scene.find_id("hero").expect("hero 有 id");
    let clip = std::sync::Arc::new(AnimClip {
        name: "walk".into(),
        duration: 10.0,
        tracks: vec![linear_root("Root", 10.0, speed)],
    });
    let mut inst = AnimInstance::new("walk", clip);
    inst.bindings = vec![AnimBinding {
        node: hero,
        node_index: 0,
        path: "Root".into(),
        track: 0,
    }];
    inst.root_motion.set_decl(decl);
    scene.add_anim_instance(inst);
    (scene, hero)
}

/// 调用方先从场景里取出目标节点，再交给驱动（本模块只借这一个节点）。
fn step_with(
    driver: &mut RootMotionDriver,
    scene: &mut Scene,
    declared: Option<Vec3>,
    script: Vec3,
) -> r3e_runtime::anim_root_motion::RootMotionStep {
    let entity = driver.entity();
    let node = scene.get_mut(entity);
    driver.step(node, declared, script)
}

fn pos(scene: &Scene, id: u64) -> Vec3 {
    scene.get(id).expect("实体在").transform.position
}

// ---------------------------------------------------------------------------
// 判据④：声明优先、不叠加
// ---------------------------------------------------------------------------

/// 判据④：显式声明与脚本运动学同帧都「想动」时，只采纳声明那一段。
///
/// 判别力：脚本那一步是 `(0, 0, 5)`、声明是 `(1, 0, 0)`，两者方向不同，若实现成了
/// 相加，`z` 会变成 5、`x` 会变成 1；这条把「不叠加」钉在 z 轴上。
#[test]
fn declared_beats_script_without_stacking() {
    let (mut scene, hero) = walking_scene(Vec3::ZERO, Some(RootMotionDecl::new("Root")));
    let mut driver = RootMotionDriver::new(hero);

    let step = step_with(
        &mut driver,
        &mut scene,
        Some(Vec3::X),
        Vec3::new(0.0, 0.0, 5.0),
    );

    assert_eq!(RootMotionSource::Declared, step.source, "有声明就该走声明");
    assert!(step.suppressed_script, "脚本那一步必须被顶掉并标记");
    assert_eq!(Vec3::X, step.delta, "采纳的位移只能是声明那一段");
    assert_eq!(
        Vec3::X,
        pos(&scene, hero),
        "实体只向前走 1m，脚本的 5m 不得叠加"
    );
    assert_eq!(1, driver.stats().script_suppressed);
    assert_eq!(0, driver.stats().script_frames);
    assert_eq!(Vec3::X, driver.accum());
}

// ---------------------------------------------------------------------------
// 判据④ 反向 + 数值兜底
// ---------------------------------------------------------------------------

/// 没声明根运动时脚本运动学仍是位移真源（行为与 F03 之前一致）；
/// 同时 `NaN` / `inf` 位移在入口被抹成零，不许进实体位置扩散成整棵树 NaN。
#[test]
fn undeclared_keeps_script_and_kills_nonfinite() {
    let (mut scene, hero) = walking_scene(Vec3::ZERO, None);
    let mut driver = RootMotionDriver::new(hero);

    let step = step_with(&mut driver, &mut scene, None, Vec3::new(0.0, 0.0, 2.0));
    assert_eq!(RootMotionSource::Script, step.source);
    assert!(!step.suppressed_script, "没有声明就没什么可顶掉的");
    assert_eq!(Vec3::new(0.0, 0.0, 2.0), pos(&scene, hero));
    assert_eq!(1, driver.stats().script_frames);

    let before = pos(&scene, hero);
    let bad = step_with(
        &mut driver,
        &mut scene,
        Some(Vec3::new(f32::NAN, f32::INFINITY, 0.0)),
        Vec3::ZERO,
    );
    assert_eq!(Vec3::ZERO, bad.delta, "非有限位移必须被抹平");
    assert_eq!(before, pos(&scene, hero), "抹平后实体位置不得变");
    assert!(pos(&scene, hero).is_finite(), "实体位置必须保持有限");

    let idle = step_with(&mut driver, &mut scene, None, Vec3::ZERO);
    assert_eq!(
        RootMotionSource::None,
        idle.source,
        "两边都没动时来源应为 None"
    );
    assert_eq!(before, pos(&scene, hero));
}

// ---------------------------------------------------------------------------
// 闭环：提取 → 驱动，drift ≈ 0
// ---------------------------------------------------------------------------

/// 从「每帧真的跑一遍 `update_animations`」里取累积增量喂给驱动器，120 帧后：
///
/// * 实体位移 == core 侧的 `accum`（差 < 1e-4）——这就是「不滑步」的可执行读法；
/// * `drift ≈ 0`：说明没有第三方在同一个节点上偷偷再写一遍；
/// * 根节点自身位置仍停在基准位（剥离生效，否则世界位置会是双倍）。
#[test]
fn extracted_root_motion_drives_entity_without_slide() {
    let (mut scene, hero) = walking_scene(Vec3::X, Some(RootMotionDecl::new("Root")));
    let mut driver = RootMotionDriver::new(hero);
    let dt = 1.0 / 60.0;

    for _ in 0..120 {
        let before = scene
            .anim_instance("walk")
            .expect("实例在")
            .root_motion
            .accum();
        scene.update_animations(dt);
        let after = scene
            .anim_instance("walk")
            .expect("实例在")
            .root_motion
            .accum();
        step_with(&mut driver, &mut scene, Some(after - before), Vec3::ZERO);
    }

    let extracted = scene
        .anim_instance("walk")
        .expect("实例在")
        .root_motion
        .accum();
    let expected = 119.0 * dt;
    assert!(
        (extracted.x - expected).abs() < 1e-4,
        "提取量 {extracted:?} 与理论 {expected} 不符"
    );

    let moved = pos(&scene, hero);
    assert!(
        (moved.x - expected).abs() < 1e-4,
        "实体只该走提取出来的距离：x={} 期望 {expected}",
        moved.x
    );
    assert_eq!(0.0, moved.y);
    assert_eq!(0.0, moved.z);
    assert!(
        driver.drift(&scene).length() < 1e-5,
        "drift={:?} 说明有第三方在同时写这个节点（双写 = 滑步的第一现场）",
        driver.drift(&scene)
    );
    assert_eq!(
        0.0,
        scene.find("hero").expect("hero").transform.position.x - moved.x,
        "实体的局部平移就是驱动器写的那个值"
    );
}

// ---------------------------------------------------------------------------
// 传送
// ---------------------------------------------------------------------------

/// 传送 / 重生后必须 `rebase`：累积器清零、基准位取当前位置，`drift` 随之归零。
///
/// 不 rebase 的后果：`drift` 会在下一次对账时报出「瞬移那段距离」的假滑步，
/// 且 `base + accum` 与真实位置永远差一个传送向量。
#[test]
fn rebase_after_teleport_clears_accum() {
    let (mut scene, hero) = walking_scene(Vec3::X, Some(RootMotionDecl::new("Root")));
    let mut driver = RootMotionDriver::new(hero);
    step_with(&mut driver, &mut scene, Some(Vec3::X), Vec3::ZERO);
    assert_eq!(Vec3::X, driver.accum());

    // 传送：直接改实体位置
    scene.get_mut(hero).expect("实体在").transform.position = Vec3::new(100.0, 0.0, -3.0);
    assert!(
        driver.drift(&scene).length() > 90.0,
        "不 rebase 时 drift 会报出传送那段距离，正是要修掉的东西"
    );

    driver.rebase(&scene);
    assert_eq!(Vec3::ZERO, driver.accum(), "rebase 后累积器清零");
    assert_eq!(Some(Vec3::new(100.0, 0.0, -3.0)), driver.base());
    assert_eq!(
        Vec3::ZERO,
        driver.drift(&scene),
        "rebase 后对账必须严丝合缝"
    );

    step_with(
        &mut driver,
        &mut scene,
        Some(Vec3::new(0.0, 0.0, 1.0)),
        Vec3::ZERO,
    );
    assert_eq!(
        Vec3::new(100.0, 0.0, -2.0),
        pos(&scene, hero),
        "以新基准继续走"
    );
    assert_eq!(Vec3::new(0.0, 0.0, 1.0), driver.accum());
}

// ---------------------------------------------------------------------------
// 实体销毁
// ---------------------------------------------------------------------------

/// 实体销毁后驱动器要能安全停手：`apply` 返回 `false`、计一次 `missed_entity`，
/// 不 panic、不写野指针。这条防的是「动画实例还在推、实体已经没了」的常见崩溃点。
#[test]
fn destroyed_entity_is_counted_not_panicked() {
    let (mut scene, hero) = walking_scene(Vec3::X, Some(RootMotionDecl::new("Root")));
    let mut driver = RootMotionDriver::new(hero);
    step_with(&mut driver, &mut scene, Some(Vec3::X), Vec3::ZERO);

    assert!(scene.despawn("hero"), "despawn 应成功");

    let step = driver.resolve(Some(Vec3::X), Vec3::ZERO);
    let node = scene.get_mut(driver.entity());
    assert!(!driver.apply(node, step), "实体没了必须返回 false");
    assert_eq!(1, driver.stats().missed_entity);
    assert_eq!(
        Vec3::ZERO,
        driver.drift(&scene),
        "没实体时对账返回零向量而非 panic"
    );
}
