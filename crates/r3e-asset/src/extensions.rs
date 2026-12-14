//! 五个 glTF 扩展的数据模型：`AssetEntry::extensions` 之外，消费方从这里取类型。
//!
//! 为什么要单开一个公开入口：这些类型都住在 `gltf_*` 这些**导入实现模块**里，
//! 而它们的生命周期远长于导入 —— 物理场景要喂给 `r3e-physics`，可悬停/可选中
//! 要喂给拾取，行为图要喂给 [`r3e_core::interactivity::GraphVm`]。让下游直接
//! `use r3e_asset::gltf_physics::...` 等于把「我们怎么解析 glTF」暴露成 API；
//! 这里转发一层，等于承诺「这几个类型是资产层契约，换解析方式不改名」。
//!
//! 顺带解决一个实际问题：`pub(crate)` 模块里没人调的辅助函数会被 `dead_code` 判死，
//! 而它们恰恰是**给消费者准备的**（例如 `first_hoverable` 就是拾取要用的那一步）。
//! 转发之后「有没有人用」由公开 API 决定，不再由本 crate 的调用点决定。

pub use crate::gltf_f64::{Float64Accessor, Float64Accessors, NarrowStats};
pub use crate::gltf_interaction::{first_hoverable, first_selectable, InteractionFlags};
pub use crate::gltf_physics::{
    collider_size, field_histogram, material_at, Collider, ColliderGeometry, ColliderSize,
    CollisionFilter, CombineRule, JointDrive, JointLimit, JointRef, Motion, PhysicsJoint,
    PhysicsMaterial, PhysicsScene, RigidBodySpec, Trigger,
};
pub use crate::gltf_physics_scene::{
    coverage, scene_body, BodyRole, Coverage, DropReason, Mapping, MeshRoles, Note, DEFAULT_DENSITY,
};
pub use crate::gltf_shapes::{ImplicitShape, ShapeDef};
pub use crate::gltf_xmp::{XmpPacket, XmpRef};

use crate::AssetEntry;

/// 把扩展数据渲染成报告段（`--dump-asset` 用）。
///
/// 没有加载到任何扩展时返回 `None`：普通资产的报告不该多出一段
/// 「物理: 无 / 行为图: 0」—— 那只会让 397 项像素回归的基准输出变噪声。
pub fn render_report(entry: &AssetEntry) -> Option<String> {
    use std::fmt::Write as _;

    let ext = &entry.extensions;
    if ext.is_empty() {
        return None;
    }
    let mut out = String::from("\n扩展:");
    if !ext.shapes.is_empty() {
        let mut by_type: std::collections::BTreeMap<&str, usize> = Default::default();
        for s in &ext.shapes {
            *by_type.entry(s.shape.type_name()).or_default() += 1;
        }
        let list: Vec<String> = by_type.iter().map(|(k, v)| format!("{k}×{v}")).collect();
        let _ = writeln!(
            out,
            "  隐式形状（KHR_implicit_shapes）: {} 个（{}）",
            ext.shapes.len(),
            list.join(" / ")
        );
    }
    if let Some(physics) = &ext.physics {
        // 字段直方图比「有 N 个刚体」更能说明资产用了哪半套语义：
        // 例如只有 motion 没有 collider 的资产，物理引擎那边会当纯运动学用。
        let hist: Vec<String> = field_histogram(physics)
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(k, n)| format!("{k}×{n}"))
            .collect();
        let _ = writeln!(
            out,
            "  物理（KHR_physics_rigid_bodies）: 刚体 {} / 关节 {} / 材质 {}  [{}]",
            physics.bodies.len(),
            physics.joints.len(),
            physics.materials.len(),
            hist.join(" ")
        );
        // 装配映射：与运行时装配走同一份 `scene_body` + `MeshRoles`，所以这里报的
        // 「能装几个」就是装配时会有的个数（按单位缩放计数，量值与实例无关）。
        let roles = crate::gltf_physics_scene::MeshRoles::new(
            &entry.nodes,
            entry.meshes.len(),
            &entry.animations,
        );
        let mapped =
            crate::gltf_physics_scene::coverage(physics, &ext.shapes, |node| roles.role(node));
        if !mapped.is_empty() {
            let _ = writeln!(out, "  装配映射: {}", mapped.summary());
        }
    }
    let declared = ext.interaction.declared_count();
    let _ = writeln!(
        out,
        "  交互标志（hoverability/selectability）: {declared} 个节点显式声明"
    );
    if !ext.graphs.is_empty() || !ext.graph_warnings.is_empty() {
        let _ = writeln!(
            out,
            "  行为图（KHR_interactivity）: {} 张，告警 {} 条",
            ext.graphs.len(),
            ext.graph_warnings.len()
        );
        for w in ext.graph_warnings.iter().take(4) {
            let _ = writeln!(out, "   - {w}");
        }
        if ext.graph_warnings.len() > 4 {
            let _ = writeln!(out, "   - ……其余 {} 条略", ext.graph_warnings.len() - 4);
        }
    }
    if ext.float64_accessors > 0 {
        let _ = writeln!(
            out,
            "  float64 accessor（KHR_accessor_float64）: {} 个，窄化后丢精度 {} 个分量，最大绝对值 {:e}",
            ext.float64_accessors, ext.float64_lossy_components, ext.float64_max_abs
        );
    }
    if !ext.xmp_packets.is_empty() {
        let _ = writeln!(
            out,
            "  XMP 元数据（KHR_xmp_json_ld）: {} 包，引用 {} 处",
            ext.xmp_packets.len(),
            ext.xmp_refs.len()
        );
        if let Some(t) = ext.xmp_packets[0].title() {
            let _ = writeln!(out, "   - 首包标题: {t}");
        }
        for r in ext.xmp_refs.iter().take(4) {
            let _ = writeln!(out, "   - {} → packet {}", r.target, r.packet);
        }
        if ext.xmp_refs.len() > 4 {
            let _ = writeln!(out, "   - ……其余 {} 处略", ext.xmp_refs.len() - 4);
        }
    }
    Some(out)
}
