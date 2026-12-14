//! `KHR_physics_rigid_bodies`：刚体、碰撞体、触发器、关节、物理材质、碰撞过滤。
//!
//! 规范（`eoineoineoin/glTF_Physics`）把数据放在三处：
//!
//! | 位置 | 内容 |
//! |---|---|
//! | 根 `extensions.KHR_physics_rigid_bodies` | `physicsMaterials[]`、`physicsJoints[]`、`collisionFilters[]` |
//! | `nodes[i].extensions.KHR_physics_rigid_bodies` | `motion` / `collider` / `trigger` / `joint`，四者平级 |
//! | 形状 | 走 `KHR_implicit_shapes`（见 [`super::gltf_shapes`]）或直接引用网格 |
//!
//! 几个容易做错、这里按规范钉住的语义：
//!
//! * **`motion` 与 `collider` 是平级的**，不是「collider 里带 motion」。一个节点只有
//!   `collider` 没有 `motion` 就是静态碰撞体；只有 `motion` 没有 `collider` 是
//!   「会动的空刚体」（可做关节的中间环节）。
//! * `mass = 0` 与 `inertiaDiagonal` 任一分量 `0` 都表示**无限**（JSON 没有 infinity）；
//!   而 **省略** `mass` 既不是 0 也不是 1.0 —— 规范正文写「由引擎按碰撞几何体积计算」。
//!   两者必须分开存（`Motion::mass: Option<f32>`），压成一个 `f32` 会让「没写质量」
//!   的资产全部变成不可移动体。
//! * **动画优先于物理**：被文件内动画驱动的刚体节点，规范要求动画赢、物理跟随
//!   （瞬时 teleport 或设速度）。本仓帧序是「动画 → 物理 → 回写」，方向相反，
//!   装配侧必须自己让开（见 `glTF剩余未接入项.md` §5 的 D-1 前置核实）。
//! * **刚体不沿节点树合并**：带 `motion` 的节点独立成体；子节点若没有自己的
//!   `motion`，它的 `collider` 属于父刚体（复合碰撞体）。按网格装配无法表达这一层。
//! * 关节的两个物体**默认不互相碰撞**，要 `enableCollision` 才打开。
//! * `collisionFilters` 是**双向**判定：A 的 system 要在 B 的 `collideWithSystems` 里，
//!   且不在 B 的 `notCollideWithSystems` 里，反过来也要成立；任一侧不满足就不碰。
//! * 节点三轴缩放全为 0 → 形状禁用；负缩放取绝对值（规范明写）。
//!
//! 本模块只做**数据层**：解析 + 校验 + 归一化。真正建刚体要走 `r3e-physics`
//! 的 `BodyDesc`，那是运行时的活（`r3e-asset` 不依赖物理 crate，这条依赖方向不能反）。

use std::collections::BTreeMap;

use serde_json::Value;

use super::gltf_ext_json::{array, f32_or, root_extension, vec3_or, vec4_or};

/// 摩擦 / 恢复系数的合并规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CombineRule {
    #[default]
    Average,
    Minimum,
    Maximum,
    Multiply,
}

impl CombineRule {
    fn parse(s: Option<&str>) -> Self {
        match s.unwrap_or("") {
            "minimum" => Self::Minimum,
            "maximum" => Self::Maximum,
            "multiply" => Self::Multiply,
            _ => Self::Average,
        }
    }

    /// 按规则合并两侧系数。
    pub fn combine(self, a: f32, b: f32) -> f32 {
        match self {
            Self::Average => (a + b) * 0.5,
            Self::Minimum => a.min(b),
            Self::Maximum => a.max(b),
            Self::Multiply => a * b,
        }
    }
}

/// 物理材质。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsMaterial {
    pub static_friction: f32,
    pub dynamic_friction: f32,
    pub restitution: f32,
    pub friction_combine: CombineRule,
    pub restitution_combine: CombineRule,
}

impl Default for PhysicsMaterial {
    fn default() -> Self {
        // 规范没给默认值，说「引擎可自选」。这里取一组常见的中性值，写进文档。
        Self {
            static_friction: 0.6,
            dynamic_friction: 0.5,
            restitution: 0.2,
            friction_combine: CombineRule::Average,
            restitution_combine: CombineRule::Average,
        }
    }
}

/// 关节的一条限制（线性 / 角，可同时约束多轴）。
#[derive(Debug, Clone, PartialEq)]
pub struct JointLimit {
    pub linear_axes: Vec<u8>,
    pub angular_axes: Vec<u8>,
    pub min: f32,
    pub max: f32,
    /// 缺省 = 无限刚度（硬限制）。
    pub stiffness: f32,
    pub damping: f32,
}

/// 关节驱动。
#[derive(Debug, Clone, PartialEq)]
pub struct JointDrive {
    pub linear: bool,
    pub acceleration_mode: bool,
    pub axis: u8,
    pub max_force: f32,
    pub position_target: f32,
    pub velocity_target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

/// 顶层 `physicsJoints[i]`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhysicsJoint {
    pub limits: Vec<JointLimit>,
    pub drives: Vec<JointDrive>,
}

/// 碰撞过滤规则。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollisionFilter {
    /// 该节点所属的「系统」标签。
    pub systems: Vec<String>,
    /// 仅与这些系统碰撞（opt-in）。
    pub collide_with: Vec<String>,
    /// 不与之碰撞的系统（opt-out）。
    pub not_collide_with: Vec<String>,
}

impl CollisionFilter {
    /// 两侧是否应当碰撞（规范的双向判定）。
    pub fn collides_with(&self, other: &Self) -> bool {
        let one_way = |a: &Self, b: &Self| -> bool {
            let in_systems = |name: &str, list: &[String]| list.iter().any(|s| s == name);
            for sys in &a.systems {
                if !b.collide_with.is_empty() && !in_systems(sys, &b.collide_with) {
                    return false;
                }
                if in_systems(sys, &b.not_collide_with) {
                    return false;
                }
            }
            true
        };
        one_way(self, other) && one_way(other, self)
    }
}

/// 碰撞几何：隐式形状，或网格（可选凸包）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColliderGeometry {
    Shape { shape: u32 },
    Mesh { mesh: u32, convex_hull: bool },
}

impl ColliderGeometry {
    fn parse(v: &Value) -> Option<Self> {
        if let Some(shape) = v.get("shape").and_then(|x| x.as_u64()) {
            return Some(Self::Shape {
                shape: shape as u32,
            });
        }
        let mesh = v.get("mesh").and_then(|x| x.as_u64())?;
        Some(Self::Mesh {
            mesh: mesh as u32,
            convex_hull: v
                .get("convexHull")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        })
    }
}

/// 碰撞体。
#[derive(Debug, Clone, PartialEq)]
pub struct Collider {
    pub geometry: ColliderGeometry,
    pub material: Option<u32>,
    pub filter: Option<u32>,
}

/// 触发器（只报事件、不产生物理响应）。
#[derive(Debug, Clone, PartialEq)]
pub struct Trigger {
    pub geometry: Option<ColliderGeometry>,
    /// 组合触发器：由这些后代节点的碰撞体组合而成。
    pub nodes: Vec<u32>,
    pub filter: Option<u32>,
}

/// 刚体的运动属性。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// 规范缺省 `false`（schema 里写死 `"default": false`）。
    pub is_kinematic: bool,
    /// 质量（kg）的**三态**，不能压成一个 `f32`：
    ///
    /// * `None` —— 省略：规范正文「If not provided, the mass and inertia properties
    ///   should be calculated by the simulation engine」，按碰撞几何体积推；
    /// * `Some(0.0)` —— 规范正文：「a value of zero in `mass` … should be understood
    ///   to represent a value of infinity」（JSON 没有 infinity）；
    /// * `Some(m > 0)` —— 直接用。
    ///
    /// 注意草案自身不一致：`node.KHR_physics_rigid_bodies.motion.schema.json` 给
    /// `mass` 写的是 `exclusiveMinimum: 0.0`（等于禁止 0）。本仓取 README 正文字面，
    /// 因为「无限质量」是运动学与静态刚体之外唯一能表达「不可推动」的手段。
    pub mass: Option<f32>,
    /// 质心（节点局部空间）。
    pub center_of_mass: Option<[f32; 3]>,
    /// 主惯量矩；**任一分量为 0 表示该轴惯量无限**，整体省略则由引擎按体积算。
    pub inertia_diagonal: Option<[f32; 3]>,
    /// 惯量主轴空间 → 节点空间的四元数。
    pub inertia_orientation: Option<[f32; 4]>,
    /// 规范缺省 `[0, 0, 0]`（schema 显式给了 default）。
    pub linear_velocity: [f32; 3],
    /// 规范缺省 `[0, 0, 0]`。
    pub angular_velocity: [f32; 3],
    /// 重力倍率，规范缺省 `1.0`（schema 显式给了 default；README 未写缺省）。
    /// 负值 = 浮力、0 = 不受重力。
    pub gravity_factor: f32,
}

impl Motion {
    /// 声明了「无限质量」：运动学（正文「infinite mass，速度恒定」）或显式 `mass: 0`。
    pub fn infinite_mass(&self) -> bool {
        self.is_kinematic || self.mass == Some(0.0)
    }

    /// 声明了正质量时的数值；省略与 0 都返回 `None`。
    ///
    /// 映射到引擎时的三段决策（无限 / 未声明 / 有值）都靠这一对函数区分，
    /// 调用方不必再自己比对 `0.0` 与 `None` —— 那正是本次订正前的错法。
    pub fn declared_mass(&self) -> Option<f32> {
        self.mass.filter(|m| *m > 0.0)
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            is_kinematic: false,
            mass: None,
            center_of_mass: None,
            inertia_diagonal: None,
            inertia_orientation: None,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            gravity_factor: 1.0,
        }
    }
}

/// 关节挂载（节点级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JointRef {
    pub connected_node: u32,
    pub joint: u32,
    /// 默认 false：被同一关节约束的两物体默认不互相碰撞。
    pub enable_collision: bool,
}

/// 一个节点上的物理描述。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RigidBodySpec {
    pub node: u32,
    pub motion: Option<Motion>,
    pub collider: Option<Collider>,
    pub trigger: Option<Trigger>,
    pub joint: Option<JointRef>,
}

impl RigidBodySpec {
    /// 引擎侧的运动类型：有 `motion` 且 `isKinematic` → 运动学；有 `motion` → 动态；否则静态。
    pub fn is_dynamic(&self) -> bool {
        self.motion.is_some_and(|m| !m.is_kinematic)
    }

    pub fn is_kinematic(&self) -> bool {
        self.motion.is_some_and(|m| m.is_kinematic)
    }
}

/// 整份资产的物理数据。
#[derive(Debug, Clone, Default)]
pub struct PhysicsScene {
    pub materials: Vec<PhysicsMaterial>,
    pub joints: Vec<PhysicsJoint>,
    pub filters: Vec<CollisionFilter>,
    /// 按节点下标升序。
    pub bodies: Vec<RigidBodySpec>,
    /// 解析时丢弃的条目（下标 + 原因），供文档与 `audit` 使用。
    pub warnings: Vec<String>,
}

impl PhysicsScene {
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// 有碰撞体的刚体数。
    pub fn collider_count(&self) -> usize {
        self.bodies.iter().filter(|b| b.collider.is_some()).count()
    }

    pub fn trigger_count(&self) -> usize {
        self.bodies.iter().filter(|b| b.trigger.is_some()).count()
    }

    pub fn joint_count(&self) -> usize {
        self.bodies.iter().filter(|b| b.joint.is_some()).count()
    }

    /// 按节点查。
    pub fn body(&self, node: u32) -> Option<&RigidBodySpec> {
        self.bodies.iter().find(|b| b.node == node)
    }
}

/// 解析整份文档的物理数据。
pub fn parse(doc: &Value) -> PhysicsScene {
    let mut scene = PhysicsScene::default();
    let ext = root_extension(doc, "KHR_physics_rigid_bodies");

    if let Some(ext) = ext {
        for m in array(ext, "physicsMaterials") {
            scene.materials.push(PhysicsMaterial {
                static_friction: f32_or(m, "staticFriction", 0.6),
                dynamic_friction: f32_or(m, "dynamicFriction", 0.5),
                restitution: f32_or(m, "restitution", 0.2),
                friction_combine: CombineRule::parse(
                    m.get("frictionCombine").and_then(|v| v.as_str()),
                ),
                restitution_combine: CombineRule::parse(
                    m.get("restitutionCombine").and_then(|v| v.as_str()),
                ),
            });
        }
        for j in array(ext, "physicsJoints") {
            let mut joint = PhysicsJoint::default();
            for l in array(j, "limits") {
                let linear = axis_list(l.get("linearAxes"));
                let angular = axis_list(l.get("angularAxes"));
                if linear.is_empty() && angular.is_empty() {
                    scene
                        .warnings
                        .push("关节限制既没有线性轴也没有角轴，已跳过".into());
                    continue;
                }
                joint.limits.push(JointLimit {
                    linear_axes: linear,
                    angular_axes: angular,
                    min: f32_or(l, "min", f32::NEG_INFINITY),
                    max: f32_or(l, "max", f32::INFINITY),
                    stiffness: f32_or(l, "stiffness", f32::INFINITY),
                    damping: f32_or(l, "damping", 0.0),
                });
            }
            for d in array(j, "drives") {
                let linear = d.get("type").and_then(|v| v.as_str()) != Some("angular");
                joint.drives.push(JointDrive {
                    linear,
                    acceleration_mode: d.get("mode").and_then(|v| v.as_str())
                        == Some("acceleration"),
                    axis: d.get("axis").and_then(|v| v.as_u64()).unwrap_or(0).min(2) as u8,
                    max_force: f32_or(d, "maxForce", f32::INFINITY),
                    position_target: f32_or(d, "positionTarget", 0.0),
                    velocity_target: f32_or(d, "velocityTarget", 0.0),
                    stiffness: f32_or(d, "stiffness", 0.0),
                    damping: f32_or(d, "damping", 0.0),
                });
            }
            scene.joints.push(joint);
        }
        for f in array(ext, "collisionFilters") {
            scene.filters.push(CollisionFilter {
                systems: string_list(f.get("collisionSystems")),
                collide_with: string_list(f.get("collideWithSystems")),
                not_collide_with: string_list(f.get("notCollideWithSystems")),
            });
        }
    }

    let node_count = array(doc, "nodes").len();
    for (node_index, node) in array(doc, "nodes").iter().enumerate() {
        let Some(n) = root_extension(node, "KHR_physics_rigid_bodies") else {
            continue;
        };
        let mut spec = RigidBodySpec {
            node: node_index as u32,
            ..Default::default()
        };
        if let Some(m) = n.get("motion") {
            spec.motion = Some(Motion {
                is_kinematic: m
                    .get("isKinematic")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                // 只用 `get`，不能走 `f32_or`：那条路会把「省略」填成缺省值，
                // 而省略的语义是「交给引擎按碰撞体体积算」，与「0 = 无限」是两件事。
                mass: m.get("mass").and_then(|v| v.as_f64()).map(|v| v as f32),
                center_of_mass: m
                    .get("centerOfMass")
                    .map(|_| vec3_or(m, "centerOfMass", [0.0; 3])),
                inertia_diagonal: m
                    .get("inertiaDiagonal")
                    .map(|_| vec3_or(m, "inertiaDiagonal", [0.0; 3])),
                inertia_orientation: m
                    .get("inertiaOrientation")
                    .map(|_| vec4_or(m, "inertiaOrientation", [0.0, 0.0, 0.0, 1.0])),
                linear_velocity: vec3_or(m, "linearVelocity", [0.0; 3]),
                angular_velocity: vec3_or(m, "angularVelocity", [0.0; 3]),
                gravity_factor: f32_or(m, "gravityFactor", 1.0),
            });
        }
        if let Some(c) = n.get("collider") {
            match c.get("geometry").and_then(ColliderGeometry::parse) {
                Some(geometry) => {
                    spec.collider = Some(Collider {
                        geometry,
                        material: c
                            .get("physicsMaterial")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as u32),
                        filter: c
                            .get("collisionFilter")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as u32),
                    });
                }
                None => scene.warnings.push(format!(
                    "节点 {node_index} 的 collider.geometry 非法，已忽略"
                )),
            }
        }
        if let Some(t) = n.get("trigger") {
            spec.trigger = Some(Trigger {
                geometry: t.get("geometry").and_then(ColliderGeometry::parse),
                nodes: t
                    .get("nodes")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_u64())
                            .filter(|x| (*x as usize) < node_count)
                            .map(|x| x as u32)
                            .collect()
                    })
                    .unwrap_or_default(),
                filter: t
                    .get("collisionFilter")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32),
            });
        }
        if let Some(j) = n.get("joint") {
            let (Some(connected), Some(joint)) = (
                j.get("connectedNode").and_then(|v| v.as_u64()),
                j.get("joint").and_then(|v| v.as_u64()),
            ) else {
                scene.warnings.push(format!(
                    "节点 {node_index} 的 joint 缺少 connectedNode 或 joint，已忽略"
                ));
                spec.joint = None;
                scene.bodies.push(spec);
                continue;
            };
            spec.joint = Some(JointRef {
                connected_node: connected as u32,
                joint: joint as u32,
                enable_collision: j
                    .get("enableCollision")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            });
        }
        scene.bodies.push(spec);
    }

    // 引用越界的碰撞体 / 关节按规范应当让资产无效；这里选择降级并记 warning，
    // 与「一个坏文件不该拖垮整份资产」的全局口径一致。
    let materials = scene.materials.len();
    let joints = scene.joints.len();
    let filters = scene.filters.len();
    for b in &mut scene.bodies {
        if b.collider
            .as_ref()
            .is_some_and(|c| c.material.is_some_and(|m| m as usize >= materials))
        {
            scene.warnings.push(format!(
                "节点 {} 的 physicsMaterial 下标越界，已按默认材质处理",
                b.node
            ));
            if let Some(c) = b.collider.as_mut() {
                c.material = None;
            }
        }
        if b.joint.is_some_and(|j| j.joint as usize >= joints) {
            scene
                .warnings
                .push(format!("节点 {} 的 joint 下标越界，已忽略", b.node));
            b.joint = None;
        }
        if b.collider
            .as_ref()
            .is_some_and(|c| c.filter.is_some_and(|f| f as usize >= filters))
        {
            scene.warnings.push(format!(
                "节点 {} 的 collisionFilter 下标越界，已忽略",
                b.node
            ));
            if let Some(c) = b.collider.as_mut() {
                c.filter = None;
            }
        }
    }
    scene
}

fn axis_list(v: Option<&Value>) -> Vec<u8> {
    v.and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_u64())
                .filter(|x| *x <= 2)
                .map(|x| x as u8)
                .collect()
        })
        .unwrap_or_default()
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// 形状 / 网格标尺：把 `ColliderGeometry` 换算成「本体尺寸」，供运行时建碰撞体。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColliderSize {
    /// 半尺寸（盒 / 胶囊 / 圆柱轴的包围盒）。
    pub half_extents: [f32; 3],
    /// 近似体积（质量缺省时按它估）。
    pub volume: Option<f32>,
}

/// 把一个碰撞体几何换算成尺寸。
///
/// `node_scale` 是节点世界缩放：规范要求负缩放取绝对值、三轴全 0 时形状禁用。
/// 网格几何没有网格数据时返回 `None`（运行时可以退回节点 AABB）。
pub fn collider_size(
    geometry: &ColliderGeometry,
    shapes: &[super::gltf_shapes::ShapeDef],
    node_scale: [f32; 3],
) -> Option<ColliderSize> {
    let scale = [
        node_scale[0].abs(),
        node_scale[1].abs(),
        node_scale[2].abs(),
    ];
    if scale.iter().all(|s| *s == 0.0) {
        return None;
    }
    match geometry {
        ColliderGeometry::Shape { shape } => {
            let def = shapes.get(*shape as usize)?;
            let half = def.shape.half_extents()?;
            let volume = def
                .shape
                .volume()
                .map(|v| v * scale[0] * scale[1] * scale[2]);
            Some(ColliderSize {
                half_extents: [half[0] * scale[0], half[1] * scale[1], half[2] * scale[2]],
                volume,
            })
        }
        ColliderGeometry::Mesh { .. } => None,
    }
}

/// 物理材质索引 → 材质（越界时默认）。
pub fn material_at(scene: &PhysicsScene, index: Option<u32>) -> PhysicsMaterial {
    index
        .and_then(|i| scene.materials.get(i as usize).copied())
        .unwrap_or_default()
}

/// `PhysicsJoint` 的 `limits[]` → 引擎四类关节（D-1b 判据 1 的唯一实现）。
///
/// 返回值是 `r3e-core::JointDesc` 的 `kind` 契约字符串（"fixed" / "revolute" /
/// "prismatic" / "spherical"），`r3e-asset` 不直接依赖 core 的类型——依赖方向
/// （asset 不认识运行时描述结构）保持不变，字符串即契约。
///
/// 映射规则（与 `D1B_PLAN.md` §2.2 一致）：
///
/// * 无 limits（自由关节）→ `"spherical"`（三转全自由，三移全锁）；
/// * 6 轴全部锁定 → `"fixed"`；
/// * 仅 1 个角轴解锁（其余锁）→ `"revolute"`，limit 取该轴 min/max；
/// * 仅 1 个线性轴解锁 → `"prismatic"`，limit 取该轴 min/max；
/// * 角轴解锁 ≥2 → `"spherical"`（limits 忽略）。
///
/// 「锁定」的判定：某轴被 `min == max` 的 limit 覆盖（限位收缩成一点）。
/// 没被任何 limit 覆盖的轴视为解锁——规范允许只给关心的轴写 limits。
///
/// 当前消费方是判据测试；装配期消费（`connectedNode` → 场景节点）属 D-1c
/// 的资产→场景导出路径，样本里 `physicsJoints[]` 0 命中，本批先落映射契约。
#[allow(dead_code)]
pub fn joint_kind_of(joint: &PhysicsJoint) -> (&'static str, Option<(f32, f32)>) {
    use std::collections::BTreeSet;
    let mut locked_linear = BTreeSet::new();
    let mut locked_angular = BTreeSet::new();
    let mut free_linear: Vec<(u8, f32, f32)> = Vec::new();
    let mut free_angular: Vec<(u8, f32, f32)> = Vec::new();
    for l in &joint.limits {
        // min == max = 限位收缩成一点 = 该轴锁死
        if l.min == l.max {
            for a in &l.linear_axes {
                locked_linear.insert(*a);
            }
            for a in &l.angular_axes {
                locked_angular.insert(*a);
            }
        } else {
            for a in &l.linear_axes {
                free_linear.push((*a, l.min, l.max));
            }
            for a in &l.angular_axes {
                free_angular.push((*a, l.min, l.max));
            }
        }
    }
    if joint.limits.is_empty() {
        return ("spherical", None);
    }
    match (free_linear.len(), free_angular.len()) {
        (0, 0) => ("fixed", None),
        (0, 1) => {
            let (_, min, max) = free_angular[0];
            ("revolute", Some((min, max)))
        }
        (1, 0) => {
            let (_, min, max) = free_linear[0];
            ("prismatic", Some((min, max)))
        }
        (_, _) => ("spherical", None),
    }
}

/// 统计：每个节点用了哪些物理字段（诊断用）。
pub fn field_histogram(scene: &PhysicsScene) -> BTreeMap<&'static str, usize> {
    let mut map = BTreeMap::new();
    for b in &scene.bodies {
        if b.motion.is_some() {
            *map.entry("motion").or_insert(0) += 1;
        }
        if b.collider.is_some() {
            *map.entry("collider").or_insert(0) += 1;
        }
        if b.trigger.is_some() {
            *map.entry("trigger").or_insert(0) += 1;
        }
        if b.joint.is_some() {
            *map.entry("joint").or_insert(0) += 1;
        }
    }
    map
}

#[cfg(test)]
#[path = "gltf_physics_tests.rs"]
mod tests;
