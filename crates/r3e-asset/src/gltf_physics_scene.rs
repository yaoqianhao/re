//! `KHR_physics_rigid_bodies` 的解析结果 → 场景侧的 [`PhysicsDesc`]。
//!
//! 为什么映射放在 `r3e-asset` 而不在运行时：输入只有三样 —— `PhysicsScene`、
//! `shapes[]`、节点缩放 —— 全都在资产里；而 `r3e-asset` 本来就在产出
//! `r3e_core::ColorTrack` / `UvTrack` 这类场景类型。放这里的好处是 `--dump-asset`
//! 与装配**共用同一份算法**，不会出现「报告说该有刚体、运行时没有」的两套口径。
//! 真正的建刚体仍走 `r3e_physics::Physics::bind_scene`（`r3e-asset` 不依赖物理 crate，
//! 这条依赖方向不能反）。
//!
//! 规范依据（2026-12-14 对 README 正文 + 官方 schema 核实，见
//! `docs/未完成/glTF剩余未接入项.md` §5「D-1 前置核实」）：
//!
//! * `mass` **省略** → 引擎按碰撞几何体积算；`0` → 无限；`> 0` → 直接用。三者不可合并。
//! * 带 `motion` 的节点是动态刚体；`isKinematic` = 无限质量、速度恒定。
//! * **动画优先于物理**：被文件内动画驱动的刚体节点，动画赢、物理跟随 —— 这里映射成
//!   运动学（引擎侧每帧从节点变换推位置），否则本仓「动画 → 物理 → 回写」的帧序会让
//!   物理覆盖动画。
//! * `trigger` 只报事件、不产生物理响应：**绝不能**建成实心碰撞体，只能丢弃并披露。

use r3e_core::anim::AnimClip;
use r3e_core::PhysicsDesc;

use super::asset_types::NodeAsset;
use super::gltf_physics::{
    collider_size, material_at, ColliderGeometry, PhysicsScene, RigidBodySpec,
};
use super::gltf_shapes::{ImplicitShape, ShapeDef};

/// 缺省密度（kg/m³）。
///
/// 规范只说「按碰撞几何体积计算」，没给密度；取水（1000）—— 与 Godot 的默认材质
/// 密度同口径，也是唯一有物理意义的常用基准。密度只影响**没声明 `mass`** 的刚体。
pub const DEFAULT_DENSITY: f32 = 1000.0;

/// 薄板的半厚（米）。无限薄的平面在物理世界里没有体积，半厚 0 又会被后端判成退化形状。
const PLATE_HALF_THICKNESS: f32 = 1e-3;

/// 一条没能装配成刚体的原因。
///
/// 每一种都要**计数披露**：静默丢弃会让「资产说有碰撞体、场景里却没有」变成悬案，
/// 而这正是 `bind_scene` 的 `skipped` 之外唯一能定位原因的入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// 只有 `trigger`、没有 `collider`：触发器不产生物理响应，建成刚体就是隐形墙。
    TriggerOnly,
    /// `motion` 与 `collider` 都没有：空节点 / 纯关节锚点，没有可装配的东西。
    NothingToBind,
    /// 形状下标越界、形状退化，或节点三轴缩放为 0（规范要求此时禁用形状）。
    NoShape,
    /// 无限平面（`plane` 没给 `sizeX` / `sizeZ`）：本仓没有无限碰撞体的表达。
    InfinitePlane,
}

impl DropReason {
    /// 一行中文说明（日志与报告共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TriggerOnly => "触发器不是实心体，已跳过",
            Self::NothingToBind => "既无 motion 也无 collider，无可装配",
            Self::NoShape => "形状越界 / 退化 / 三轴缩放为 0，已跳过",
            Self::InfinitePlane => "无限平面没有有限碰撞体，已跳过",
        }
    }
}

/// 映射成功时的**近似**说明：不是错误，但必须让用户看得见。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// 有限平面按薄板（box）近似。
    PlaneAsPlate,
    /// 圆台 / 圆锥按 `max(半径)` 的圆柱近似。
    TaperedAsCylinder,
    /// 两端半径不同的胶囊按 `max(半径)` 近似。
    UnevenCapsule,
    /// `convexHull` 无法表达，退化成节点网格的 AABB。
    ConvexHullAsBox,
    /// 三角网格碰撞体无法表达，退化成节点网格的 AABB。
    MeshAsBox,
    /// 显式 `mass: 0`（无限）在引擎侧没有对应表示，按静态处理。
    InfiniteMassAsStatic,
    /// 没声明 `mass`：按碰撞体体积 × [`DEFAULT_DENSITY`] 估。
    MassFromVolume,
    /// 没声明 `mass` 且没有体积（网格类形状）：退回 1.0。
    MassFallback,
    /// 该节点被资产内动画驱动：按运动学装配，让动画赢（规范要求）。
    AnimatedAsKinematic,
    /// 同时声明了 `collider` 与 `trigger`：按实心体装配，触发器语义丢失。
    TriggerIgnored,
}

impl Note {
    /// 一行中文说明（日志与报告共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PlaneAsPlate => "平面按薄板近似",
            Self::TaperedAsCylinder => "圆台按圆柱近似",
            Self::UnevenCapsule => "不等半径胶囊按最大半径近似",
            Self::ConvexHullAsBox => "凸包退化为网格 AABB",
            Self::MeshAsBox => "三角网格碰撞体退化为网格 AABB",
            Self::InfiniteMassAsStatic => "无限质量按静态处理",
            Self::MassFromVolume => "质量按体积 × 1000 kg/m³ 估算",
            Self::MassFallback => "质量无体积可估，退回 1.0",
            Self::AnimatedAsKinematic => "被动画驱动，按运动学装配",
            Self::TriggerIgnored => "collider 与 trigger 并存，按实心体装配",
        }
    }
}

/// 一个节点的映射结果。
///
/// 不派生 `PartialEq`：`PhysicsDesc` 是 `r3e_core` 的类型且未实现它，而测试只需要
/// 比对**丢弃原因**（`DropReason` 有 `PartialEq`），没有整份描述逐字段相等的需求。
#[derive(Debug, Clone)]
pub enum Mapping {
    /// 可以装配：`desc` 直接写进节点的 `physics` 段。
    Body { desc: PhysicsDesc, notes: Vec<Note> },
    /// 不能装配（且必须计数披露）。
    Dropped(DropReason),
}

/// 把一个刚体声明映射成场景侧的 `PhysicsDesc`。
///
/// `node_scale` 是**实例**缩放（`EXT_mesh_gpu_instancing` 会让同一份声明出现在
/// 不同缩放的实例上）：`PhysicsDesc::half_extents` 是**世界半尺寸**，
/// `BodyDesc::from_node_with` 的显式分支不会乘 `scale`，所以这里必须乘好。
pub fn scene_body(
    spec: &RigidBodySpec,
    scene: &PhysicsScene,
    shapes: &[ShapeDef],
    node_scale: [f32; 3],
    animated: bool,
) -> Mapping {
    let Some(collider) = spec.collider.as_ref() else {
        return Mapping::Dropped(if spec.trigger.is_some() {
            DropReason::TriggerOnly
        } else {
            DropReason::NothingToBind
        });
    };

    let mut notes: Vec<Note> = Vec::new();
    if spec.trigger.is_some() {
        notes.push(Note::TriggerIgnored);
    }

    let scale = [
        node_scale[0].abs(),
        node_scale[1].abs(),
        node_scale[2].abs(),
    ];
    if scale.iter().all(|s| *s == 0.0) {
        return Mapping::Dropped(DropReason::NoShape);
    }

    // 碰撞体形状：返回 (引擎的形状名, 世界半尺寸, 体积)。
    // 网格类形状给 `(None, None, None)`，交给 `bind_scene` 用节点网格 AABB 推断 ——
    // 它拿得到 `MeshProvider`，本层拿不到顶点。
    let (shape, half_extents, volume) = match &collider.geometry {
        ColliderGeometry::Shape { shape } => {
            let Some(def) = shapes.get(*shape as usize) else {
                return Mapping::Dropped(DropReason::NoShape);
            };
            match &def.shape {
                ImplicitShape::Plane { size_x, size_z, .. } => {
                    let (Some(sx), Some(sz)) = (size_x, size_z) else {
                        return Mapping::Dropped(DropReason::InfinitePlane);
                    };
                    notes.push(Note::PlaneAsPlate);
                    (
                        Some("box"),
                        Some([
                            sx * 0.5 * scale[0],
                            PLATE_HALF_THICKNESS,
                            sz * 0.5 * scale[2],
                        ]),
                        None,
                    )
                }
                ImplicitShape::ConvexMesh { .. } => {
                    notes.push(Note::ConvexHullAsBox);
                    (None, None, None)
                }
                ImplicitShape::Mesh { .. } => {
                    notes.push(Note::MeshAsBox);
                    (None, None, None)
                }
                other => {
                    let Some(size) = collider_size(&collider.geometry, shapes, node_scale) else {
                        return Mapping::Dropped(DropReason::NoShape);
                    };
                    match other {
                        ImplicitShape::Cylinder {
                            radius_top,
                            radius_bottom,
                            ..
                        } if radius_top != radius_bottom => notes.push(Note::TaperedAsCylinder),
                        ImplicitShape::Capsule {
                            radius_top,
                            radius_bottom,
                            ..
                        } if radius_top != radius_bottom => notes.push(Note::UnevenCapsule),
                        _ => {}
                    }
                    (
                        Some(engine_shape(other)),
                        Some(size.half_extents),
                        size.volume,
                    )
                }
            }
        }
        ColliderGeometry::Mesh { convex_hull, .. } => {
            if *convex_hull {
                notes.push(Note::ConvexHullAsBox);
            }
            (None, None, None)
        }
    };

    // 运动类型与质量：三段决策走 `Motion` 的两个判据，别自己比对 0.0 / None。
    let (body, mass) = match spec.motion {
        None => ("static", 1.0),
        // 规范：动画优先。运动学体由引擎每帧从节点变换推位置，正好是「物理跟随动画」。
        Some(m) if animated => {
            notes.push(Note::AnimatedAsKinematic);
            ("kinematic", m.declared_mass().unwrap_or(1.0))
        }
        Some(m) if m.is_kinematic => ("kinematic", m.declared_mass().unwrap_or(1.0)),
        Some(m) => {
            if let Some(declared) = m.declared_mass() {
                ("dynamic", declared)
            } else if m.mass == Some(0.0) {
                // 显式 `mass: 0` = 无限：引擎侧没有「无限质量的动态体」，按静态处理。
                notes.push(Note::InfiniteMassAsStatic);
                ("static", 1.0)
            } else {
                // 省略（或非法负值）：按体积 × 密度；没有体积就退 1.0，绝不按无限。
                match volume.filter(|v| *v > 0.0) {
                    Some(v) => {
                        notes.push(Note::MassFromVolume);
                        ("dynamic", v * DEFAULT_DENSITY)
                    }
                    None => {
                        notes.push(Note::MassFallback);
                        ("dynamic", 1.0)
                    }
                }
            }
        }
    };

    // 物理材质只在**显式声明**时落值：没声明就留 `None`，让引擎缺省（摩擦 0.6 /
    // 恢复 0.2）生效 —— 否则同一份资产会因为「写了一个等于缺省的值」而多出迁移面。
    let (friction, restitution) = match collider.material {
        Some(index) => {
            let material = material_at(scene, Some(index));
            (Some(material.dynamic_friction), Some(material.restitution))
        }
        None => (None, None),
    };

    Mapping::Body {
        desc: PhysicsDesc {
            body: body.to_string(),
            mass,
            restitution,
            friction,
            collider: shape.map(str::to_string),
            half_extents,
            ccd: None,
            // 关节装配（D-1b）走 bind_scene 的名字解析段，节点级映射暂不在此落
            joint: None,
            collision: None,
        },
        notes,
    }
}

/// 隐式形状 → 引擎的形状名（`ColliderShape::parse` 认得的那几个）。
fn engine_shape(shape: &ImplicitShape) -> &'static str {
    match shape {
        ImplicitShape::Sphere { .. } => "sphere",
        ImplicitShape::Cylinder { .. } => "cylinder",
        ImplicitShape::Capsule { .. } => "capsule",
        // box / plane / 网格类：引擎缺省就是 Box（网格类走不到这里）
        _ => "box",
    }
}

// ---------------------------------------------------------------------------
// 装配视图：谁代表哪个网格、哪些节点被动画驱动
// ---------------------------------------------------------------------------

/// 装配期的「网格 ↔ 节点」视图。
///
/// 三个消费者必须用**同一份**判定，否则「`--dump-asset` 说有 3 个刚体、场景里只有 1 个」
/// 这种账永远对不上：运行时装配（`r3e-runtime`）、报告段（`--dump-asset`）、以及
/// 将来的编辑器面板。
///
/// 为什么按**网格**而不是按节点：场景物件是按 `entry.meshes` 装配的（一个网格可能因
/// `EXT_mesh_gpu_instancing` 生成多个节点、也可能被多个 glTF 节点引用），所以「哪个
/// 节点代表这个网格」是装配侧唯一有效的寻址方式。
pub struct MeshRoles<'a> {
    nodes: &'a [NodeAsset],
    /// `mesh` → 代表它的 glTF 节点（**首个**声明者，与 `KHR_node_visibility` 同口径）。
    representatives: Vec<Option<u32>>,
    /// glTF 节点下标 → 是否被资产内动画驱动。
    animated: Vec<bool>,
}

impl<'a> MeshRoles<'a> {
    /// `mesh_count` = `entry.meshes.len()`；`animations` = `entry.animations`。
    pub fn new(nodes: &'a [NodeAsset], mesh_count: usize, animations: &[AnimClip]) -> Self {
        let mut representatives: Vec<Option<u32>> = vec![None; mesh_count];
        for node in nodes {
            let Some(mesh) = node.mesh else { continue };
            let Some(slot) = representatives.get_mut(mesh as usize) else {
                continue;
            };
            if slot.is_none() {
                *slot = Some(node.index);
            }
        }

        let width = nodes
            .iter()
            .map(|n| n.index as usize)
            .max()
            .map_or(0, |max| max + 1);
        let mut animated = vec![false; width];
        for clip in animations {
            for track in &clip.tracks {
                if let Some(slot) = animated.get_mut(track.node_index as usize) {
                    *slot = true;
                }
            }
        }

        Self {
            nodes,
            representatives,
            animated,
        }
    }

    /// 第 `mesh` 个网格由哪个 glTF 节点代表；`None` = 没有节点引用它。
    pub fn mesh_node(&self, mesh: usize) -> Option<u32> {
        self.representatives.get(mesh).copied().flatten()
    }

    /// 某节点被资产内动画驱动（规范「动画优先于物理」，映射要转运动学）。
    pub fn is_animated(&self, node: u32) -> bool {
        self.animated.get(node as usize).copied().unwrap_or(false)
    }

    /// 某个刚体声明在装配里的角色。
    pub fn role(&self, node: u32) -> BodyRole {
        match self
            .nodes
            .iter()
            .find(|n| n.index == node)
            .and_then(|n| n.mesh)
        {
            None => BodyRole::NoMesh,
            Some(mesh) if self.mesh_node(mesh as usize) != Some(node) => BodyRole::Shared,
            Some(_) => BodyRole::Representative {
                animated: self.is_animated(node),
            },
        }
    }
}

/// 一个刚体声明在装配里的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyRole {
    /// 由它代表所属网格装配。
    Representative { animated: bool },
    /// 同一网格已由另一个节点代表（共享网格 / 实例化），这条不单独装配。
    Shared,
    /// 没挂网格：本仓不可寻址（隐形墙 / 空刚体 / 关节中间环节）。
    NoMesh,
}

/// 物理装配的记账：能装几个、跳几个（按原因）、哪些近似。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub bodies: usize,
    pub dropped: usize,
    pub unmatched: usize,
    pub drops: Vec<(DropReason, usize)>,
    pub notes: Vec<(Note, usize)>,
}

impl Coverage {
    pub fn is_empty(&self) -> bool {
        self.bodies == 0 && self.dropped == 0 && self.unmatched == 0 && self.notes.is_empty()
    }

    /// 一行中文摘要（运行时日志与 `--dump-asset` 共用同一句话）。
    pub fn summary(&self) -> String {
        let mut out = format!("物理装配：刚体 {}", self.bodies);
        if self.dropped > 0 {
            out.push_str(&format!(
                "；跳过 {}（{}）",
                self.dropped,
                tally(&self.drops, |r| r.as_str())
            ));
        }
        if self.unmatched > 0 {
            out.push_str(&format!(
                "；{} 个刚体声明没有挂网格，本仓不可寻址，未装配",
                self.unmatched
            ));
        }
        if !self.notes.is_empty() {
            out.push_str(&format!("；近似：{}", tally(&self.notes, |n| n.as_str())));
        }
        out
    }
}

/// 按角色跑一遍映射，产出记账。
///
/// 计数一律按**单位缩放**：这里只回答「有多少条声明能落地」，量值与实例缩放无关
/// （逐实例的真值走 [`scene_body`]，它拿得到真实缩放）。
pub fn coverage(
    physics: &PhysicsScene,
    shapes: &[ShapeDef],
    role: impl Fn(u32) -> BodyRole,
) -> Coverage {
    let mut out = Coverage::default();
    for spec in &physics.bodies {
        match role(spec.node) {
            BodyRole::NoMesh => out.unmatched += 1,
            BodyRole::Shared => {}
            BodyRole::Representative { animated } => {
                match scene_body(spec, physics, shapes, [1.0; 3], animated) {
                    Mapping::Body { notes, .. } => {
                        out.bodies += 1;
                        for note in notes {
                            bump(&mut out.notes, note);
                        }
                    }
                    Mapping::Dropped(reason) => {
                        out.dropped += 1;
                        bump(&mut out.drops, reason);
                    }
                }
            }
        }
    }
    out
}

fn tally<T: Copy>(items: &[(T, usize)], name: impl Fn(T) -> &'static str) -> String {
    items
        .iter()
        .map(|(item, n)| format!("{}×{n}", name(*item)))
        .collect::<Vec<_>>()
        .join("，")
}

fn bump<T: Copy + PartialEq>(list: &mut Vec<(T, usize)>, item: T) {
    match list.iter_mut().find(|(existing, _)| *existing == item) {
        Some((_, count)) => *count += 1,
        None => list.push((item, 1)),
    }
}

#[cfg(test)]
#[path = "gltf_physics_scene_tests.rs"]
mod tests;
