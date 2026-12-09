//! M1 契约：**蒙皮网格的实例变换由「实体」驱动**，网格节点自己的世界矩阵不再当权威。
//!
//! 修复前的病灶（`docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md` §1）：脚本
//! `set_pos` 写的是资产实例根（实体），而渲染层只认网格节点的 `node.world` ——
//! 网格节点根本不在那条父链上，于是「数据对了、画面不动」，表现为同动画相位下
//! 黑块 bbox 恒定、实体平移 10.6 m 也不动一格。
//!
//! 本文件把 M1 的三条硬件级不变量钉死：
//!
//! 1. **绑定时留基线**：`align_skin_frame` 必须把「实体世界矩阵」与「网格世界矩阵」
//!    一起记下来，作为后续组装的常量底座。
//! 2. **实体不动 = 逐位不变**：`entity_now · entity_bind⁻¹ · mesh_bind` 在实体不动时
//!    必须退化成 `mesh_bind`，且**逐位相等**——修复不许顺手改画面。
//! 3. **实体一动 = 整体跟随**：实体平移/旋转后，模型矩阵整体吃同一份刚体变换；
//!    而没有实体概念的蒙皮（脚本手搓、旧资产）仍走 `mesh_world` 旧路。
//!
//! 另外守一条正交不变量：**实体位移不许渗进关节矩阵**（`update_skinning` 用的是
//! 「相对网格节点的局部链」，实体只是整块网格的刚体外壳）。渗进去就会变成
//! 「网格跟了、骨架没跟 → 又一次穿模」。
//!
//! 全程不开窗口、不建 GPU：只吃矩阵。

use glam::{EulerRot, Mat4, Quat, Vec3};
use r3e_core::{ObjectDesc, Scene, SkinInstance, Transform};

/// 资产实例的基础摆放（平地上一只站在原点的角色）。
const BASE: Vec3 = Vec3::new(-5.6, 0.0, 0.0);

fn bits(m: Mat4) -> [u32; 16] {
    m.to_cols_array().map(f32::to_bits)
}

fn max_abs_diff(a: Mat4, b: Mat4) -> f32 {
    a.to_cols_array()
        .iter()
        .zip(b.to_cols_array().iter())
        .fold(0.0f32, |acc, (x, y)| acc.max((x - y).abs()))
}

fn translation(m: Mat4) -> Vec3 {
    m.w_axis.truncate()
}

/// 真实导入路径的结构：实体根（`assets[].position`）→ 骨骼树；网格节点是**独立根**、
/// 自己带一份同样的实例变换（顶点已烘焙到世界空间）。
struct Rig {
    scene: Scene,
    entity: u64,
    mesh: u64,
    hips: u64,
    spine: u64,
}

impl Rig {
    /// `with_entity = false` 模拟没有实体概念的蒙皮（脚本手搓 / 旧资产）。
    fn new(with_entity: bool) -> Self {
        let mut scene = Scene::new();
        let entity = scene
            .spawn(ObjectDesc {
                name: "tiger".into(),
                visible: Some(false),
                position: Some(BASE.to_array()),
                ..ObjectDesc::default()
            })
            .expect("spawn 实体");
        let mesh = scene
            .spawn(ObjectDesc {
                name: "diaojingbaihu".into(),
                mesh: Some("tiger".into()),
                parent: None,
                position: Some(BASE.to_array()),
                ..ObjectDesc::default()
            })
            .expect("spawn 网格");
        let hips = scene
            .spawn(ObjectDesc {
                name: "tiger/hips".into(),
                parent: Some("tiger".into()),
                ..ObjectDesc::default()
            })
            .expect("spawn hips");
        let spine = scene
            .spawn(ObjectDesc {
                name: "tiger/hips/spine".into(),
                parent: Some("tiger/hips".into()),
                ..ObjectDesc::default()
            })
            .expect("spawn spine");
        if let Some(node) = scene.find_mut("tiger/hips") {
            node.transform = Transform::new(
                Vec3::new(0.0, 1.25, 0.0),
                Quat::from_euler(EulerRot::XYZ, 0.15, -0.4, 0.05),
                Vec3::ONE,
            );
        }
        if let Some(node) = scene.find_mut("tiger/hips/spine") {
            node.transform = Transform::new(
                Vec3::new(0.0, 0.7, 0.1),
                Quat::from_euler(EulerRot::XYZ, -0.2, 0.3, 0.1),
                Vec3::ONE,
            );
        }
        let mut rig = Self {
            scene,
            entity,
            mesh,
            hips,
            spine,
        };
        rig.bind(with_entity);
        rig
    }

    /// 静止姿态下抓绑定矩阵建蒙皮（与 `bind_asset_skins` 同一顺序：先 bind_entity 再 align）。
    fn bind(&mut self, with_entity: bool) {
        self.scene.update_world_transforms();
        let mesh_world = self.scene.get(self.mesh).expect("网格存在").world;
        let entity_world = self.scene.get(self.entity).expect("实体存在").world;
        let hips_world = self.scene.get(self.hips).expect("hips 存在").world;
        let spine_world = self.scene.get(self.spine).expect("spine 存在").world;
        let mut skin = SkinInstance::new("tiger", self.mesh);
        if with_entity {
            skin.bind_entity(self.entity, entity_world, mesh_world);
        }
        skin.add_joint(self.hips, 0, "hips", hips_world, mesh_world);
        skin.add_joint(self.spine, 1, "hips/spine", spine_world, mesh_world);
        let index = self.scene.add_skin(skin);
        assert!(
            self.scene.align_skin_frame(index),
            "静止姿态下应能固定相对基准"
        );
        self.scene.update_world_transforms();
    }

    /// 脚本 `set_pos` 只写实体，网格节点自己的世界矩阵**不动**（这正是修复前画面不动的成因）。
    fn move_entity(&mut self, position: Vec3) {
        let rotation = self
            .scene
            .get(self.entity)
            .map(|n| n.transform.rotation)
            .unwrap_or(Quat::IDENTITY);
        if let Some(node) = self.scene.get_mut(self.entity) {
            node.transform = Transform::new(position, rotation, Vec3::ONE);
        }
        self.scene.update_world_transforms();
    }

    fn rotate_entity(&mut self, rotation: Quat) {
        let position = self
            .scene
            .get(self.entity)
            .map(|n| n.transform.position)
            .unwrap_or(Vec3::ZERO);
        if let Some(node) = self.scene.get_mut(self.entity) {
            node.transform = Transform::new(position, rotation, Vec3::ONE);
        }
        self.scene.update_world_transforms();
    }

    fn skin(&self) -> &SkinInstance {
        self.scene.skin_of(self.mesh).expect("蒙皮存在")
    }

    /// 渲染层这一帧会用的实例变换（`renderer/instancing.rs` 同一条算式）。
    fn model_now(&self) -> Mat4 {
        let skin = self.skin();
        let entity_now = skin.entity.and_then(|e| self.scene.get(e).map(|n| n.world));
        let mesh_world = self.scene.get(self.mesh).expect("网格存在").world;
        skin.model_world(entity_now, mesh_world)
    }

    fn mesh_world(&self) -> Mat4 {
        self.scene.get(self.mesh).expect("网格存在").world
    }

    fn matrices(&self) -> Vec<Mat4> {
        self.skin().joint_matrices.clone()
    }
}

/// ① 绑定时必须把实体与网格两份世界矩阵都留成常量底座。
#[test]
fn align_binds_entity_base_and_mesh_base() {
    let rig = Rig::new(true);
    let skin = rig.skin();
    assert_eq!(skin.entity, Some(rig.entity), "蒙皮要认出驱动它的实体");
    let entity_world = rig.scene.get(rig.entity).expect("实体存在").world;
    let mesh_world = rig.mesh_world();
    assert!(
        max_abs_diff(skin.entity_bind, entity_world) < 1e-6,
        "实体绑定矩阵应等于绑定时刻的实体世界矩阵"
    );
    assert!(
        max_abs_diff(skin.mesh_bind, mesh_world) < 1e-6,
        "网格绑定矩阵应等于绑定时刻的网格世界矩阵"
    );
}

/// ② 实体不动时，新算式必须**逐位**退化成旧口径 `mesh_world`（修复不许改画面）。
#[test]
fn idle_entity_degrades_to_mesh_world_bitwise() {
    let rig = Rig::new(true);
    let mesh_world = rig.mesh_world();
    assert_eq!(
        bits(rig.model_now()),
        bits(mesh_world),
        "实体不动时模型矩阵必须与网格世界矩阵逐位相同，否则等于顺手改了静止画面"
    );
}

/// ③ 实体平移多少，模型矩阵就平移多少 —— 这就是「黑块 bbox 整体平移」的矩阵成因。
#[test]
fn entity_translation_moves_model_by_same_delta() {
    let mut rig = Rig::new(true);
    let idle = rig.model_now();
    // 组 A 口径：实体 x 从 −5.6 挪到 +5.0（10.6 m）
    let target = Vec3::new(5.0, 0.0, 0.0);
    rig.move_entity(target);
    let model = rig.model_now();
    let delta = target - BASE;
    let moved = translation(model) - translation(idle);
    assert!(
        (moved - delta).length() < 1e-5,
        "实体平移 {delta:?}，模型只动了 {moved:?}"
    );
    // 网格节点自己的世界矩阵在脚本改实体后确实没动 —— 旧口径正是被它钉死在原地。
    assert!(
        max_abs_diff(rig.mesh_world(), idle) < 1e-6,
        "网格节点世界矩阵不该被实体位移带动（否则 M1 会在网格上重复施加位移）"
    );
    // 旋转/缩放不变，只平移：左上 3x3 与静止口径一致（整体刚体平移，不缩水不拉伸）
    let a = Mat4::from_cols(idle.x_axis, idle.y_axis, idle.z_axis, model.w_axis);
    assert!(
        max_abs_diff(a, model) < 1e-5,
        "实体纯平移时模型矩阵除平移列外必须与静止口径一致"
    );
}

/// ④ 实体旋转整体带动模型（地形飞行/转身同理），网格局部形状不许被拉伸。
#[test]
fn entity_rotation_carries_model_rigidly() {
    let mut rig = Rig::new(true);
    let rotation = Quat::from_euler(EulerRot::YXZ, 0.7, 0.0, 0.0);
    rig.rotate_entity(rotation);
    let model = rig.model_now();
    // 绕实体原点转：模型平移列不变（实体还在原地），但方向轴一起转了
    assert!(
        (translation(model) - BASE).length() < 1e-5,
        "绕自身原点旋转不该把实体挪走"
    );
    let expect_x = rotation * Vec3::X;
    assert!(
        (model.x_axis.truncate() - expect_x).length() < 1e-5,
        "模型 X 轴应随实体旋转"
    );
    // 刚体变换：三个轴的模长都不许被拉伸
    for (name, axis) in [
        ("x", model.x_axis.truncate()),
        ("y", model.y_axis.truncate()),
        ("z", model.z_axis.truncate()),
    ] {
        assert!(
            (axis.length() - 1.0).abs() < 1e-5,
            "刚体旋转不该拉伸 {name} 轴：|axis| = {}",
            axis.length()
        );
    }
}

/// ⑤ 实体被销毁（或取不到世界矩阵）时回落网格世界矩阵，不许塌到原点、也不许 panic。
///
/// 真实链路上这条很重要：`despawn` 级联会顺手把骨骼树带走、蒙皮随后被 prune；
/// 哪怕在 prune 之前的那一帧，渲染层也不许拿 `None` 去乘，必须原样退回 `mesh_world`。
#[test]
fn lost_entity_falls_back_to_mesh_world() {
    let mut rig = Rig::new(true);
    let mesh_world = rig.mesh_world();
    let (entity, entity_bind, mesh_bind) = {
        let s = rig.skin();
        (s.entity, s.entity_bind, s.mesh_bind)
    };
    assert!(entity.is_some(), "先确认实体确实绑上了");
    // 实体连同骨骼树一起销毁：蒙皮会被 prune，所以用「脱手快照」验这条算式。
    rig.scene.despawn("tiger");
    let entity_now = entity.and_then(|e| rig.scene.get(e).map(|n| n.world));
    assert!(entity_now.is_none(), "实体销毁后不该还能拿到世界矩阵");
    let mut orphan = SkinInstance::new("tiger", rig.mesh);
    orphan.entity = entity;
    orphan.entity_bind = entity_bind;
    orphan.mesh_bind = mesh_bind;
    assert_eq!(
        bits(orphan.model_world(entity_now, mesh_world)),
        bits(mesh_world),
        "实体缺席时必须逐位回落网格世界矩阵"
    );
}

/// ⑥ 没有实体概念的蒙皮（脚本手搓 / 旧资产）保持旧口径：`mesh_world` 原样透出。
#[test]
fn skin_without_entity_keeps_legacy_mesh_world() {
    let rig = Rig::new(false);
    assert_eq!(rig.skin().entity, None, "没绑实体的蒙皮不该凭空认一个实体");
    let mesh_world = rig.mesh_world();
    let noise = Mat4::from_translation(Vec3::new(9.0, 9.0, 9.0));
    assert_eq!(
        bits(rig.skin().model_world(Some(noise), mesh_world)),
        bits(mesh_world),
        "无实体蒙皮不许被外部传进来的矩阵影响"
    );
    assert_eq!(bits(rig.model_now()), bits(mesh_world));
}

/// ⑦ 实体位移不许渗进关节矩阵：实体只是整块网格的刚体外壳，骨架相对链该逐位不变。
#[test]
fn entity_move_does_not_drift_joint_matrices() {
    let mut rig = Rig::new(true);
    let before = rig.matrices();
    assert!(!before.is_empty(), "蒙皮应有求解出的关节矩阵");
    rig.move_entity(Vec3::new(5.0, 0.0, 0.0));
    let after = rig.matrices();
    assert_eq!(before.len(), after.len());
    for (i, (a, b)) in before.iter().zip(after.iter()).enumerate() {
        assert_eq!(
            bits(*a),
            bits(*b),
            "实体平移后第 {i} 个关节矩阵变脏了 —— 位移渗进了骨架，网格会跟、骨架不跟"
        );
    }
}
