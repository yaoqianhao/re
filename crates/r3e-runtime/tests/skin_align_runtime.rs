//! §18.7 / M6：运行时侧一致性断言的接线段验收。
//!
//! `r3e-core/tests/skin_align_probe.rs` 把判据本身（漂移怎么算、阈值怎么分档、峰值怎么留）
//! 钉死了；本文件补另一半：**探针接进场景之后，读到的数对不对**。
//!
//! 两件事必须能被真复现：
//!
//! 1. 走生产算式（`skin.model_world`）时，实体怎么动漂移都是 0 —— 断言不许自己抖；
//! 2. 一旦有人把网格路径改回「只认 `node.world`」，实体一动漂移立刻爆阈值 —— 这条
//!    就是 §18 那个「数据对了、画面不动」病灶的硬件级守门。
//!
//! 全程不开窗口、不建 GPU：只吃矩阵。

use glam::{Quat, Vec3};
use r3e_core::{
    Aabb, AlignProbe, LocomotionKind, MeshRef, ObjectDesc, Scene, SkinInstance, Transform,
};
use r3e_runtime::probe::{collect_and_observe, ALIGN_HUD_EVERY};

/// 资产实例的基础摆放。
const BASE: Vec3 = Vec3::new(-5.6, 0.0, 0.0);
/// 蒙皮网格的局部包围盒：边长 2 m 的立方体，中心在原点。
fn local_box() -> Aabb {
    Aabb::new(Vec3::splat(-1.0), Vec3::splat(1.0))
}

/// 最小骨架：实体根（位置权威）+ 独立网格节点 + 一块蒙皮。
struct Rig {
    scene: Scene,
    entity: u64,
}

impl Rig {
    fn new() -> Self {
        let mut scene = Scene::new();
        let entity = scene
            .spawn(ObjectDesc {
                name: "hero".into(),
                visible: Some(false),
                position: Some(BASE.to_array()),
                ..ObjectDesc::default()
            })
            .expect("spawn 实体");
        let mesh = scene
            .spawn(ObjectDesc {
                name: "hero_mesh".into(),
                mesh: Some("hero".into()),
                parent: None,
                position: Some(BASE.to_array()),
                ..ObjectDesc::default()
            })
            .expect("spawn 网格");
        scene.update_world_transforms();
        let entity_world = scene.get(entity).expect("实体存在").world;
        let mesh_world = scene.get(mesh).expect("网格存在").world;
        let mut skin = SkinInstance::new("hero", mesh);
        skin.bind_entity(entity, entity_world, mesh_world);
        scene.add_skin(skin);
        scene.update_world_transforms();
        Self { scene, entity }
    }

    fn move_entity(&mut self, position: Vec3) {
        if let Some(node) = self.scene.get_mut(self.entity) {
            node.transform = Transform::new(position, Quat::IDENTITY, Vec3::ONE);
        }
        self.scene.update_world_transforms();
    }
}

fn mesh_box(_: MeshRef) -> Option<Aabb> {
    Some(local_box())
}

/// ① 生产算式下：实体从 −5.6 拖到 +5.0，每帧采样漂移都必须是 0，HUD 按时刷一行。
#[test]
fn entity_driven_mesh_keeps_zero_drift() {
    let mut rig = Rig::new();
    let mut probe = AlignProbe::new(LocomotionKind::Ground);
    let mut hud_frame = 0u64;
    // 空场景/首个采样点：基准第一次建立，不该记违约。
    let bad = collect_and_observe(
        &mut probe,
        &mut hud_frame,
        0,
        &rig.scene,
        mesh_box,
        |skin, entity_world, mesh_world| skin.model_world(Some(entity_world), mesh_world),
    );
    assert_eq!(bad, 0, "基准帧不该有违约");

    // 走到第 300 帧：既覆盖多个采样点，也刚好够刷一次 HUD。
    let path = [0.0f32, 3.0, 5.0, -2.5, 0.0, 1.5, -1.0, 4.0, 2.0, -5.6];
    for (i, x) in path.into_iter().enumerate() {
        rig.move_entity(Vec3::new(x, 0.0, 0.0));
        let frame = (i as u64 + 1) * 30;
        let bad = collect_and_observe(
            &mut probe,
            &mut hud_frame,
            frame,
            &rig.scene,
            mesh_box,
            |skin, entity_world, mesh_world| skin.model_world(Some(entity_world), mesh_world),
        );
        assert_eq!(bad, 0, "第 {frame} 帧实体已驱动网格，漂移应为 0");
    }
    let stats = probe.stats();
    assert!(
        stats.samples >= 10,
        "应记到 ≥10 个采样点，实际 {}",
        stats.samples
    );
    assert_eq!(stats.violations, 0, "生产算式下不许出现违约");
    assert!(
        stats.peak < LocomotionKind::Ground.threshold(),
        "峰值 {} 应低于地面阈值",
        stats.peak
    );
    assert_eq!(hud_frame, 300, "跑满 10 个采样点（300 帧）应刷过一次 HUD");
}

/// ② 坏实现（网格只认自己的 `node.world`，不看实体）：漂移必须爆阈值并计数。
///
/// 这正是修复前的口径 —— 断言存在的意义就是让这种回退当场红掉。
#[test]
fn mesh_left_behind_trips_threshold_and_counts() {
    let mut rig = Rig::new();
    let mut probe = AlignProbe::new(LocomotionKind::Ground);
    let mut hud_frame = 0u64;
    // 基准帧：两种口径一致，先建好基准。
    collect_and_observe(
        &mut probe,
        &mut hud_frame,
        0,
        &rig.scene,
        mesh_box,
        |_skin, _entity_world, mesh_world| mesh_world,
    );

    rig.move_entity(Vec3::new(BASE.x + 3.0, 0.0, 0.0));
    let bad = collect_and_observe(
        &mut probe,
        &mut hud_frame,
        30,
        &rig.scene,
        mesh_box,
        |_skin, _entity_world, mesh_world| mesh_world,
    );
    assert_eq!(bad, 1, "实体走 3 m、网格不动，应正好命中 1 个违约蒙皮");
    let stats = probe.stats();
    assert_eq!(stats.violations, 1, "违约计数要累加");
    assert!(
        (stats.peak - 3.0).abs() < 1e-3,
        "峰值应等于脱节距离 3.0 m，实际 {}",
        stats.peak
    );
    // 场景里没有任何东西被探针改动：它只读。
    let entity_world = rig.scene.get(rig.entity).expect("实体存在").world;
    assert!(
        (entity_world.w_axis.truncate() - Vec3::new(BASE.x + 3.0, 0.0, 0.0)).length() < 1e-5,
        "探针不许改实体位置"
    );
}

/// ③ HUD 节拍与采样节拍解耦：采样每 30 帧一次，HUD 每 10 个采样点（300 帧）刷一次。
#[test]
fn hud_refreshes_once_per_ten_samples() {
    let rig = Rig::new();
    assert_eq!(ALIGN_HUD_EVERY, 300, "HUD 节拍应等于 10 个采样周期");
    let mut probe = AlignProbe::new(LocomotionKind::Flying);
    let mut hud_frame = 0u64;
    // 第 30 帧首个采样点：hud_frame 仍为 0（距上次 30 < 300）。
    collect_and_observe(
        &mut probe,
        &mut hud_frame,
        30,
        &rig.scene,
        mesh_box,
        |skin, entity_world, mesh_world| skin.model_world(Some(entity_world), mesh_world),
    );
    assert_eq!(hud_frame, 0, "第 2 个采样点还不到 HUD 节拍");
    // 第 300 帧：刚好满 10 个采样点，HUD 刷一次并把节拍推上去。
    collect_and_observe(
        &mut probe,
        &mut hud_frame,
        300,
        &rig.scene,
        mesh_box,
        |skin, entity_world, mesh_world| skin.model_world(Some(entity_world), mesh_world),
    );
    assert_eq!(hud_frame, 300, "满 10 个采样点必须刷 HUD");
    let line = probe.hud_line();
    assert!(
        line.contains("飞行 0.150m"),
        "飞行档阈值应显示 0.150m：{line}"
    );
}
