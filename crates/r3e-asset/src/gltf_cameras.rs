//! `cameras`（核心规范）导入。
//!
//! 与 `KHR_lights_punctual` 同构：根部的 `cameras[]` 是**定义表**，真正的相机是「挂了
//! `camera` 的节点」—— 同一个定义可以被多个节点引用，按节点展开才是场景里的相机数。
//!
//! 朝向同样是「沿节点本地 **-Z**」（glTF 约定，与灯一致），位置 / 朝向走和顶点、灯完全
//! 同一套世界变换（`diag(1,1,-1)` 镜像 + 节点层级）。
//!
//! **默认不接管渲染相机**。`Cameras` 这类模型只是把相机摆出来当示例，glTF 里相机节点
//! 本身没有几何、也不参与着色；自动套用会凭空改掉所有带相机的资产的构图（R1 里 16 个
//! 模型 / 32 个变体的像素基线全变）。所以这里只**导数据**，运行期由 `Scene::apply_asset_camera`
//! 显式启用 —— 零迁移优先。

use std::collections::HashMap;

use r3e_core::{Mat4, Vec3};

use crate::asset_types::{CameraAsset, CameraKind};
use crate::gltf_axes::mirror_matrix;

/// glTF 相机「沿节点本地 -Z 看」——与灯同一个固定朝向。
const CAMERA_FORWARD: Vec3 = Vec3::NEG_Z;

/// 读整份文档的相机，按节点展开成列表（顺序 = 节点下标升序）。
pub(crate) fn import_cameras(
    document: &gltf::Document,
    worlds: &[Mat4],
    path_of: &HashMap<u32, String>,
) -> Vec<CameraAsset> {
    let mirror = mirror_matrix();
    let mut out: Vec<CameraAsset> = Vec::new();
    for node in document.nodes() {
        let Some(camera) = node.camera() else {
            continue;
        };
        let index = node.index();
        let world = worlds.get(index).copied().unwrap_or(Mat4::IDENTITY);
        let to_engine = mirror * world;
        let position = to_engine.transform_point3(Vec3::ZERO);
        let direction = to_engine.transform_vector3(CAMERA_FORWARD);
        // 缩放退化成 0 时方向无法归一：退回 -Z，不留 NaN 给下游。
        let direction = if direction.length_squared() > 1e-12 {
            direction.normalize()
        } else {
            Vec3::NEG_Z
        };
        // 右 / 上向量也带出来：节点的缩放/切变会让「视野比例」与 `xmag/ymag` 不一致，
        // 消费方要还原宽高比时得有三个轴。
        let up = to_engine.transform_vector3(Vec3::Y);
        let up = if up.length_squared() > 1e-12 {
            up.normalize()
        } else {
            Vec3::Y
        };
        let right = to_engine.transform_vector3(Vec3::X);
        let right = if right.length_squared() > 1e-12 {
            right.normalize()
        } else {
            Vec3::X
        };

        let kind = match camera.projection() {
            gltf::camera::Projection::Perspective(p) => CameraKind::Perspective {
                // glTF `yfov` 是弧度；引擎相机用角度制，这里就换算掉，别让下游猜单位。
                yfov_deg: p.yfov().to_degrees(),
                aspect: p.aspect_ratio(),
                znear: p.znear(),
                zfar: p.zfar(),
            },
            gltf::camera::Projection::Orthographic(o) => CameraKind::Orthographic {
                xmag: o.xmag(),
                ymag: o.ymag(),
                znear: o.znear(),
                zfar: o.zfar(),
            },
        };

        out.push(CameraAsset {
            name: node
                .name()
                .or_else(|| camera.name())
                .map(str::to_string)
                .or_else(|| path_of.get(&(index as u32)).cloned())
                .unwrap_or_else(|| format!("camera{index}")),
            node_index: index as u32,
            kind,
            position: position.to_array(),
            direction: direction.to_array(),
            up: up.to_array(),
            right: right.to_array(),
        });
    }
    out
}
