//! M1 端到端验收：**脚本 `set_pos` → 实体 → 蒙皮网格模型矩阵**这条链必须真的通。
//!
//! 修复前的病灶：脚本写的是资产实例根（实体），渲染层却只认网格节点自己的
//! `node.world` —— 两者不在同一条父链上，于是「位置数据对了、画面一动不动」。
//! core 侧 `r3e-core/tests/anim_entity_drive.rs` 守的是矩阵算式本身；本文件从
//! **脚本面**往下打穿一遍，守的是「真入口（`set_pos` / `move_by` / `set_rot`）写下去，
//! 渲染层这一帧拿到的实例变换确实跟着动」——只算矩阵对、入口写错节点，画面照样不动。
//!
//! 全程 headless：不开窗口、不建 GPU，只跑 `Scene` + `ScriptHost`。
//!
//! 三条不变量：
//!
//! 1. **写实体 = 网格整体平移**：`set_pos` 把实体从 −5.6 挪到 +5.0，模型矩阵平移列
//!    必须跟着走 10.6 m（这正是组 A「黑块 bbox 平移 300+ px」的矩阵成因）。
//! 2. **位移不进骨架**：实体位移是整块网格的刚体外壳，关节矩阵必须逐位不变。
//! 3. **写不存在的节点是空操作**：不许静默改到别人的模型上。

use std::cell::RefCell;
use std::rc::Rc;

use glam::{EulerRot, Mat4, Quat, Vec3};
use r3e_core::{InputState, ObjectDesc, Scene, SkinInstance, Transform};
use r3e_doc::Document;
use r3e_physics::{Physics, PhysicsFacade};
use r3e_script::ScriptHost;

/// 实体名（脚本里 `set_pos("tiger", ...)` 指的就是它 = 资产实例根）。
const ENTITY: &str = "tiger";
/// 网格节点名（真实导入路径里它是**独立根**，自带同一份实例变换）。
const MESH: &str = "diaojingbaihu";
/// 初始摆放：与组 A 起点同口径。
const BASE: [f32; 3] = [-5.6, 0.0, 0.0];

fn bits(m: Mat4) -> [u32; 16] {
    m.to_cols_array().map(f32::to_bits)
}

fn mat_diff(a: Mat4, b: Mat4) -> f32 {
    a.to_cols_array()
        .iter()
        .zip(b.to_cols_array().iter())
        .fold(0.0f32, |acc, (x, y)| acc.max((x - y).abs()))
}

/// 场景 + 脚本宿主：结构与 `app::spawn_asset_nodes` 一致（实体根 → 骨骼树；网格独立根）。
#[allow(dead_code)]
struct Fixture {
    host: ScriptHost,
    doc: Rc<RefCell<Document>>,
    /// 实体节点 id（位置唯一权威）。
    entity: u64,
    mesh: u64,
}

impl Fixture {
    fn new() -> Self {
        let mut scene = Scene::new();
        let entity = scene
            .spawn(ObjectDesc {
                name: ENTITY.into(),
                visible: Some(false),
                position: Some(BASE),
                ..ObjectDesc::default()
            })
            .expect("spawn 实体");
        let mesh = scene
            .spawn(ObjectDesc {
                name: MESH.into(),
                mesh: Some("tiger".into()),
                parent: None,
                position: Some(BASE),
                ..ObjectDesc::default()
            })
            .expect("spawn 网格");
        let hips = scene
            .spawn(ObjectDesc {
                name: "tiger/hips".into(),
                parent: Some(ENTITY.into()),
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

        // 与 `bind_asset_skins` 同序：先记实体基线，再抓关节、再 align。
        scene.update_world_transforms();
        let entity_world = scene.get(entity).expect("实体存在").world;
        let mesh_world = scene.get(mesh).expect("网格存在").world;
        let hips_world = scene.get(hips).expect("hips 存在").world;
        let spine_world = scene.get(spine).expect("spine 存在").world;
        let mut skin = SkinInstance::new("tiger", mesh);
        skin.bind_entity(entity, entity_world, mesh_world);
        skin.add_joint(hips, 0, "hips", hips_world, mesh_world);
        skin.add_joint(spine, 1, "hips/spine", spine_world, mesh_world);
        let index = scene.add_skin(skin);
        assert!(scene.align_skin_frame(index), "静止姿态下应能固定相对基准");
        scene.update_world_transforms();

        let doc = Rc::new(RefCell::new(Document::new(scene)));
        let physics = Rc::new(RefCell::new(Physics::new()));
        let input = Rc::new(RefCell::new(InputState::default()));
        let host = ScriptHost::new(Rc::clone(&doc), PhysicsFacade::wrap(physics), input);
        Self {
            host,
            doc,
            entity,
            mesh,
        }
    }

    /// 跑一段脚本（顶层语句会在 `load_str` 里立刻执行），随后像运行时那样推一次世界变换。
    fn run(&mut self, src: &str) {
        self.host
            .load_str(src, "m1_entity_drive.rhai")
            .unwrap_or_else(|e| panic!("脚本执行失败：{e}"));
        self.doc
            .borrow_mut()
            .write(|scene| scene.update_world_transforms());
    }

    /// 渲染层这一帧会用的实例变换（与 `renderer/instancing.rs` 同一条算式）。
    fn model(&self) -> Mat4 {
        let doc = self.doc.borrow();
        let scene = doc.as_scene();
        let skin = scene.skin_of(self.mesh).expect("蒙皮存在");
        let entity_now = skin.entity.and_then(|e| scene.get(e).map(|n| n.world));
        let mesh_world = scene.get(self.mesh).expect("网格存在").world;
        skin.model_world(entity_now, mesh_world)
    }

    fn mesh_world(&self) -> Mat4 {
        self.doc
            .borrow()
            .as_scene()
            .get(self.mesh)
            .expect("网格存在")
            .world
    }

    fn joints(&self) -> Vec<Mat4> {
        let doc = self.doc.borrow();
        doc.as_scene()
            .skin_of(self.mesh)
            .expect("蒙皮存在")
            .joint_matrices
            .clone()
    }
}

/// ① `set_pos` 写实体 → 模型矩阵整体平移（组 A 的矩阵成因）。
#[test]
fn script_set_pos_moves_skinned_model() {
    let mut fx = Fixture::new();
    let idle = fx.model();
    fx.run(r#"set_pos("tiger", 5.0, 0.0, 0.0);"#);
    let model = fx.model();
    let dx = model.w_axis.x - idle.w_axis.x;
    assert!(
        (dx - 10.6).abs() < 1e-4,
        "实体应从 −5.6 挪到 +5.0（10.6 m），模型只动了 {dx}"
    );
    assert!(
        (model.w_axis.y - idle.w_axis.y).abs() < 1e-5
            && (model.w_axis.z - idle.w_axis.z).abs() < 1e-5,
        "纯 x 位移不该带出 y/z 偏移：{:?}",
        model.w_axis
    );
    // 网格节点自己的世界矩阵没被带动 —— 旧口径正是被它钉死在原地。
    assert!(
        mat_diff(fx.mesh_world(), idle) < 1e-6,
        "网格节点世界矩阵不该跟着实体位移变化（否则 M1 会重复施加位移）"
    );
    // 除平移列外，方位与缩放保持静止口径：整体刚体平移，不缩水不拉伸。
    let expect = Mat4::from_cols(idle.x_axis, idle.y_axis, idle.z_axis, model.w_axis);
    assert!(
        mat_diff(expect, model) < 1e-5,
        "实体纯平移时模型矩阵除平移列外必须与静止口径一致"
    );
}

/// ② `move_by` 累加在同一份实体上，`set_pos` 直接吸附（都走同一个位置入口）。
#[test]
fn script_move_by_accumulates_and_set_pos_snaps() {
    let mut fx = Fixture::new();
    let idle = fx.model();
    fx.run(
        r#"
        move_by("tiger", 1.0, 0.0, 0.0);
        move_by("tiger", 1.0, 0.0, 0.0);
        "#,
    );
    let moved = fx.model().w_axis.x - idle.w_axis.x;
    assert!(
        (moved - 2.0).abs() < 1e-4,
        "两次 +1.0 应累加出 2.0 m，实际 {moved}"
    );
    fx.run(r#"set_pos("tiger", -5.6, 0.0, 0.0);"#);
    assert!(
        mat_diff(fx.model(), idle) < 1e-4,
        "set_pos 吸附回原点后模型矩阵应回到静止口径"
    );
}

/// ③ 实体位移是刚体外壳：关节矩阵必须逐位不变（渗进去就是「网格跟了、骨架没跟」）。
#[test]
fn script_set_pos_keeps_joint_matrices_bitwise() {
    let mut fx = Fixture::new();
    let before = fx.joints();
    assert!(!before.is_empty(), "蒙皮应有求解出的关节矩阵");
    fx.run(r#"set_pos("tiger", 5.0, 0.0, 0.0);"#);
    let after = fx.joints();
    assert_eq!(before.len(), after.len());
    for (i, (a, b)) in before.iter().zip(after.iter()).enumerate() {
        assert_eq!(
            bits(*a),
            bits(*b),
            "实体平移后第 {i} 个关节矩阵变脏了 —— 位移渗进了骨架"
        );
    }
}

/// ④ `set_rot` 写实体 → 模型整体刚体旋转（地形飞行/转身同理），网格不被拉伸。
#[test]
fn script_set_rot_rotates_skinned_model() {
    let mut fx = Fixture::new();
    let idle = fx.model();
    fx.run(r#"set_rot("tiger", 0.0, 90.0, 0.0);"#);
    let model = fx.model();
    // 绕实体自身原点转 90°：平移列不动
    assert!(
        (model.w_axis.x - idle.w_axis.x).abs() < 1e-4
            && (model.w_axis.y - idle.w_axis.y).abs() < 1e-4
            && (model.w_axis.z - idle.w_axis.z).abs() < 1e-4,
        "绕自身原点旋转不该把实体挪走：{:?} -> {:?}",
        idle.w_axis,
        model.w_axis
    );
    // 转了 90°：模型 X 轴不再指向世界 X
    let along_x = model.x_axis.x.abs();
    assert!(
        along_x < 1e-3,
        "绕 Y 转 90° 后模型 X 轴不该还指向世界 X（分量 {along_x}）"
    );
    // 刚体：三个轴都不许被拉伸
    for (name, axis) in [
        ("x", model.x_axis.truncate()),
        ("y", model.y_axis.truncate()),
        ("z", model.z_axis.truncate()),
    ] {
        assert!(
            (axis.length() - 1.0).abs() < 1e-4,
            "刚体旋转不该拉伸 {name} 轴：|axis| = {}",
            axis.length()
        );
    }
}

/// ⑤ 写不存在的节点是空操作：不许静默改到别人模型上、也不许 panic。
///
/// 返回值语义也一并钉住：写不到节点必须报 `false`，否则脚本会以为位移生效了，
/// 上层再按「已移动」做后续判定（碰撞、相机跟随）就全歪了。
#[test]
fn unknown_entity_write_is_harmless() {
    let mut fx = Fixture::new();
    let idle = fx.model();
    fx.run(r#"set_pos("ghost", 99.0, 0.0, 0.0);"#);
    assert_eq!(
        bits(fx.model()),
        bits(idle),
        "对不存在的实体写位置，不能影响已有蒙皮的模型矩阵"
    );
    // 脚本里 throw：只要有一条返回值语义不符，`load_str` 就报错、`run` 直接失败。
    fx.run(
        r#"
        if set_pos("ghost", 1.0, 0.0, 0.0) {
            throw "set_pos 对不存在的节点不该返回 true";
        }
        if !set_pos("tiger", 1.0, 0.0, 0.0) {
            throw "set_pos 对存在的实体应返回 true";
        }
        "#,
    );
    assert!(
        (fx.model().w_axis.x - 1.0).abs() < 1e-4,
        "存在的实体应被写成功，模型 x 应到 1.0，实际 {}",
        fx.model().w_axis.x
    );
}
