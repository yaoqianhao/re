//! glTF 轴约定检测（Z-up → Y-up）。
//!
//! 部分 glTF 资产（Khronos 的 RiggedFigure / CesiumMan / RiggedSimple 等）用
//! 根节点 `Z_UP` 的 matrix（绕 X ±90°）把骨架空间从 Z-up 转到 Y-up。
//! glTF 规范下蒙皮顶点处于骨架空间、忽略 mesh 节点变换；若跳过这个轴约定矩阵，
//! 顶点留在 Z-up 而骨骼 bind_world 已是 Y-up，蒙皮空间错位导致俯视/形变错乱。
//!
//! 这里只识别「纯旋转、无平移无缩放」的轴约定矩阵——一般节点变换按规范忽略。

use r3e_core::Mat4;

/// 判断一个世界矩阵是否为轴约定矩阵：纯旋转（含行列式 ±1）、无平移、无缩放。
pub(crate) fn is_axis_convention(m: Mat4) -> bool {
    let c = m.to_cols_array();
    // 平移列必须为零（轴约定是纯旋转，不带位移）
    if c[12].abs() > 1e-5 || c[13].abs() > 1e-5 || c[14].abs() > 1e-5 {
        return false;
    }
    // 三个基向量长度必须为 1（无缩放）
    for i in 0..3 {
        let len2 = c[i * 4] * c[i * 4] + c[i * 4 + 1] * c[i * 4 + 1] + c[i * 4 + 2] * c[i * 4 + 2];
        if (len2 - 1.0).abs() > 1e-5 {
            return false;
        }
    }
    m != Mat4::IDENTITY
}

// ---------------------------------------------------------------------------
// glTF → 引擎的 Z 镜像
// ---------------------------------------------------------------------------
//
// 引擎与 glTF 的 +Z 朝向相反（引擎 +Z 指向观察者，glTF 的 -Z 才是「前方」），
// 所以导入时统一做一次 `diag(1, 1, -1, 1)` 镜像：顶点、法线、切线、灯的位置与朝向
// 全部走这一份矩阵，才不会出现「模型翻转了但灯没翻」这种半套变换。
//
// 注意这是一次**反射**（行列式 -1）：它会同时翻转三角形环绕序与法线。
// 环绕序不需要在这里单独处理 —— 顶点数据统一过 `normalize::bake_transform`，
// 它在 `determinant() < 0` 时会调 `flip_winding`（见 `air::normalize`），
// 于是几何与法线一起翻，重新回到同侧；`gltf_conformance.rs` 的
// `imported_winding_agrees_with_normals` 钉住这条不变量。
//
// 只翻法线、不翻索引（或反之）才会出现「从法线那一侧看被剔除」——
// 单面平面从正面消失正是这个症状。目前不存在这种半套变换。

/// glTF TRS → 引擎（镜像 Z + 反向转）。
pub(crate) fn mirror_translation(t: [f32; 3]) -> [f32; 3] {
    [t[0], t[1], -t[2]]
}

/// 四元数随 Z 镜像：绕 +Z 的镜像把轴分量 x、y 取反、角度取反 ⇒ `(x,y,z,w) → (-x,-y,z,w)`。
pub(crate) fn mirror_rotation(r: [f32; 4]) -> [f32; 4] {
    [-r[0], -r[1], r[2], r[3]]
}

/// 镜像 Z 的 4x4 矩阵：`diag(1, 1, -1, 1)`。
pub(crate) fn mirror_matrix() -> Mat4 {
    Mat4::from_cols_array_2d(&[
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_z_up_matrix() {
        // RiggedFigure 的 Z_UP 根节点：列主序绕 X +90°，无平移无缩放
        let cols = [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        assert!(is_axis_convention(Mat4::from_cols_array(&cols)));
    }

    #[test]
    fn rejects_translation_and_scale() {
        let mut m = Mat4::IDENTITY;
        let mut arr = m.to_cols_array();
        arr[12] = 1.0; // 平移
        m = Mat4::from_cols_array(&arr);
        assert!(!is_axis_convention(m));

        let mut arr2 = [0.0f32; 16];
        arr2[0] = 1.0;
        arr2[5] = 1.0;
        arr2[10] = 1.0;
        arr2[15] = 1.0;
        arr2[0] = 2.0; // 缩放
        assert!(!is_axis_convention(Mat4::from_cols_array(&arr2)));
        assert!(!is_axis_convention(Mat4::IDENTITY));
    }

    #[test]
    fn z_up_skinned_model_becomes_y_up() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("glTF-Sample-Assets/Models/RiggedFigure/glTF/RiggedFigure.gltf");
        if !path.exists() {
            return;
        }
        let entry = crate::import_gltf(&path).expect("导入 RiggedFigure 失败");
        let m = &entry.meshes[0];
        let size = [
            m.aabb_max[0] - m.aabb_min[0],
            m.aabb_max[1] - m.aabb_min[1],
            m.aabb_max[2] - m.aabb_min[2],
        ];
        assert!(
            size[1] > size[2],
            "Y-up 转换后身高(y={})应大于厚度(z={})：{size:?}",
            size[1],
            size[2]
        );
    }
}
