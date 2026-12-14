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
// glTF → 引擎：同向坐标系
// ---------------------------------------------------------------------------
//
// 引擎 / glTF 都是 +X 右、+Y 上，模型正面朝 +Z，相机沿 -Z 看。两者之间没有
// 手性差异，也不需要 `diag(1,1,-1)` 镜像。曾经引入的 Z 镜像把 glTF 中位于
// 物体后方的平面翻到引擎相机前方（TextureCoordinateTest 的背板遮住文字、
// PrimitiveModeNormalsTest 的标签底板遮住全部球体），还让单面标签平面背面朝
// 相机（SpecularTest 文字左右颠倒）；R1 三个样例据此判为不合格。
//
// 这里保留一组统一入口，让顶点、法线、相机、灯、splat 仍走同一份变换：
// 坐标系同向时它们恒等，将来若真要改轴，只需改这一处。恒等也意味着
// `bake_transform` 不再因为行列式为负而翻绕序，glTF 的 CCW 正面原样保留。

/// glTF 平移 → 引擎（同向，原值透传）。
pub(crate) fn to_engine_translation(t: [f32; 3]) -> [f32; 3] {
    t
}

/// glTF 四元数 → 引擎（同向，原值透传）。
pub(crate) fn to_engine_rotation(r: [f32; 4]) -> [f32; 4] {
    r
}

/// glTF → 引擎的世界变换（同向，单位矩阵）。
pub(crate) fn to_engine_matrix() -> Mat4 {
    Mat4::IDENTITY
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
