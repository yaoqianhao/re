//! `KHR_lights_punctual` 导入（P1-C）。
//!
//! 这一层只负责「把 glTF 的灯搬到引擎的灯的语义上」，不做任何取舍：
//!
//! * **一盏灯 = 一个挂了灯的节点**。扩展根部的 `lights[]` 是定义表，同一个定义可以被
//!   多个节点引用（Khronos 的 `LightVisibility` 就是把一盏灯挂到三个节点上），按节点
//!   展开才是场景里真实存在的灯数。
//! * **位置与朝向走和顶点同一套世界变换**（`diag(1,1,-1)` 镜像 + 节点层级）。镜像会翻转
//!   手性，但法线与光方向一起被翻，几何与光照的相对关系因此保持不变；如果灯不走这套
//!   变换，模型与灯就会落在两个不同的空间里，表现为「灯从背面照」。
//! * **强度 1:1 原值带出，不乘任何标定系数**。glTF 规定方向光的 intensity 是 lux、点光
//!   与聚光是 candela；引擎的方向光是「辐照度乘数」、局部光是「沿 1/d² 衰减的发光强度」，
//!   两者在同一个渲染式下与 lux / candela 同值（漫反射都带 `/π`，局部衰减都是 `1/d²`）。
//!   换句话说：这里少乘的那个系数，正是别处不该存在的那个系数。
//! * **`range` 缺省不编一个假距离**：glTF 的「无截断」在引擎里只能靠足够大的半径近似，
//!   所以原样留 `None`，由运行时按 [`MAX_LIGHT_RANGE`](r3e_core::MAX_LIGHT_RANGE) 兜底。

use std::collections::HashMap;

use r3e_core::{Mat4, Vec3};

use crate::asset_types::{LightAsset, LightAssetKind};
use crate::gltf_axes::mirror_matrix;

/// glTF 灯「沿节点本地 -Z 射出」——`KHR_lights_punctual` 采用的固定朝向。
const LIGHT_FORWARD: Vec3 = Vec3::NEG_Z;

/// 读整份文档的灯，按节点展开成场景可用的列表（顺序 = 节点下标升序）。
///
/// `worlds` 是 glTF 空间的节点世界矩阵（[`gltf_import::world_matrices`] 的产物）；
/// 这里先乘镜像再分解，保证与网格顶点走的是同一个变换。
pub(crate) fn import_lights(
    document: &gltf::Document,
    worlds: &[Mat4],
    path_of: &HashMap<u32, String>,
) -> Vec<LightAsset> {
    let mirror = mirror_matrix();
    let mut out: Vec<LightAsset> = Vec::new();
    for node in document.nodes() {
        let Some(light) = node.light() else {
            continue;
        };
        let index = node.index();
        let world = worlds.get(index).copied().unwrap_or(Mat4::IDENTITY);
        let to_engine = mirror * world;
        let position = to_engine.transform_point3(Vec3::ZERO);
        let direction = to_engine.transform_vector3(LIGHT_FORWARD);
        // 节点缩放退化成 0 时方向无法归一，退回「朝下」——和 `LocalLight::sanitized`
        // 对零向量的处理保持一致，不留下 NaN 让下游判空。
        let direction = if direction.length_squared() > 1e-12 {
            direction.normalize()
        } else {
            Vec3::NEG_Y
        };

        let (kind, inner_deg, outer_deg) = match light.kind() {
            gltf::khr_lights_punctual::Kind::Directional => (LightAssetKind::Directional, 0.0, 0.0),
            gltf::khr_lights_punctual::Kind::Point => (LightAssetKind::Point, 0.0, 0.0),
            gltf::khr_lights_punctual::Kind::Spot {
                inner_cone_angle,
                outer_cone_angle,
            } => (
                LightAssetKind::Spot,
                inner_cone_angle.to_degrees(),
                outer_cone_angle.to_degrees(),
            ),
        };

        // 方向光不受距离衰减，`range` 一律丢掉；点光/聚光的 range 必须是有限正数才算数。
        let range = match kind {
            LightAssetKind::Directional => None,
            _ => light.range().filter(|r| r.is_finite() && *r > 0.0),
        };

        out.push(LightAsset {
            name: name_of(&node, &light, path_of, index),
            kind,
            color: light.color(),
            intensity: light.intensity(),
            range,
            inner_deg,
            outer_deg,
            position: position.to_array(),
            direction: direction.to_array(),
            node_index: index as u32,
            // 灯**定义**的下标：`KHR_animation_pointer` 打的是 lights[]，不是节点
            light_index: light.index() as u32,
        });
    }
    out
}

/// 灯的显示名：优先节点层级路径（同一盏灯挂多个节点时天然不重名），
/// 其次灯自己的名字，最后退回下标。
fn name_of(
    node: &gltf::Node<'_>,
    light: &gltf::khr_lights_punctual::Light<'_>,
    path_of: &HashMap<u32, String>,
    index: usize,
) -> String {
    if let Some(path) = path_of.get(&(index as u32)) {
        if !path.trim().is_empty() {
            return path.clone();
        }
    }
    if let Some(name) = node.name() {
        if !name.trim().is_empty() {
            return name.to_string();
        }
    }
    if let Some(name) = light.name() {
        if !name.trim().is_empty() {
            return name.to_string();
        }
    }
    format!("light{index}")
}
