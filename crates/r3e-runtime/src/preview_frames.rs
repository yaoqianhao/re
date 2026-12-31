//! 预览取景：计算当前场景网格的世界空间包围盒，供工具视口做镜头预设。

use r3e_asset::AssetLibrary;
use r3e_core::{MeshRef, Scene};

use crate::preview_host::PreviewHost;

/// 遍历场景全部网格节点，返回世界空间 AABB 并集。
///
/// 每个网格的局部包围盒会合并 `morph_frame_aabb` 与静止姿态蒙皮包围盒，
/// 再按节点 `world` 变换八个角点，最后取并集；取不到任何网格时返回 `None`。
pub(crate) fn scene_frame_bounds(
    scene: &Scene,
    library: &AssetLibrary,
) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    let mut include = |point: glam::Vec3| {
        min[0] = min[0].min(point.x);
        min[1] = min[1].min(point.y);
        min[2] = min[2].min(point.z);
        max[0] = max[0].max(point.x);
        max[1] = max[1].max(point.y);
        max[2] = max[2].max(point.z);
        any = true;
    };
    for node in scene.iter() {
        let MeshRef::Asset { asset, mesh } = &node.mesh else {
            continue;
        };
        let Some(entry) = library.get(*asset) else {
            continue;
        };
        let Some(mesh_data) = entry.meshes.get(*mesh as usize) else {
            continue;
        };
        let mut lo = mesh_data.aabb_min;
        let mut hi = mesh_data.aabb_max;
        let mut grow = |a: [f32; 3], b: [f32; 3]| {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(a[axis]);
                hi[axis] = hi[axis].max(b[axis]);
            }
        };
        if let Some((a, b)) = mesh_data.morph_frame_aabb {
            grow(a, b);
        }
        if mesh_data.is_skinned() {
            if let Some((a, b)) = entry.static_skinned_aabb() {
                grow(a, b);
            }
        }
        for corner in 0..8 {
            let local = glam::Vec3::new(
                if corner & 1 == 0 { lo[0] } else { hi[0] },
                if corner & 2 == 0 { lo[1] } else { hi[1] },
                if corner & 4 == 0 { lo[2] } else { hi[2] },
            );
            let world = node.world.transform_point3(local);
            if world.is_finite() {
                include(world);
            }
        }
    }
    any.then_some((min, max))
}

impl PreviewHost {
    /// 当前预览场景网格的世界空间包围盒 `(min, max)`；无网格时返回 `None`。
    pub fn frame_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.with_scene(|scene| scene_frame_bounds(scene, &self.library))
    }

    /// 设置预览相机的垂直视场角（特写变焦用；运行期视图状态，同为运行期写点、不落盘）。
    pub fn set_camera_fov(&mut self, fov_deg: f32) {
        self.document.borrow_mut().write(|scene| {
            scene.camera.fov_deg = fov_deg.clamp(1.0, 179.0);
        });
    }

    /// 按骨骼短名批量查询场景节点的世界位置（与 `names` 同序；缺失项为 `None`）。
    ///
    /// 供工具视口做部位聚焦取景；骨骼节点按名字最后一段匹配（与捏脸形变同口径）。
    pub fn bone_world_positions(&self, names: &[&str]) -> Vec<Option<[f32; 3]>> {
        self.with_scene(|scene| {
            names
                .iter()
                .map(|name| {
                    scene.iter().find_map(|node| {
                        let last = node.name.rsplit('/').next().unwrap_or(node.name.as_str());
                        (last == *name).then(|| node.world.w_axis.truncate().to_array())
                    })
                })
                .collect()
        })
    }
}
