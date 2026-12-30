//! 导出侧程序化眼皮类型位移（单眼皮 / 双眼皮 / 内双 / 多层眼皮 / 肿泡眼）。
//!
//! 与预览同一套几何剖面：`nh_face::eyelid::eyelid_offset_axes` 是唯一实现；
//! 这里只负责从 GLB 重新量出脸皮/眼窝/睫毛 primitive 的 POSITION 与眼眶框，
//! 对允许顶点做位移。放在 `apply_face_shape` / `apply_eye_fit` / `apply_canthus_shape`
//! 之后执行，直接作用在最终产物坐标上（世界轴：up=+Y，脸前=+Z）。

use glam::Vec3;
use nh_core::Result;

use crate::canthus::{apply_offsets, detect_eye_sides, gather_eye_prims};
use crate::glb::GlbFile;

/// 对 GLB 里脸皮 / 眼窝 / 睫毛的 POSITION 施加所选眼皮类型位移；返回改动的顶点数。
///
/// `choice`：0=自然（不位移），1..=5 对应 `nh_customize::eyelid` 的五种类型。
pub fn apply_eyelid_shape(file: &mut GlbFile, choice: usize) -> Result<usize> {
    if choice == 0 {
        return Ok(0);
    }
    let prims = gather_eye_prims(file);
    if prims.is_empty() {
        return Ok(0);
    }
    let sides = detect_eye_sides(file, &prims)?;
    if sides.is_empty() {
        return Ok(0);
    }
    apply_offsets(file, &prims, &sides, true, |position, sides| {
        let mut offset = Vec3::ZERO;
        for side in sides {
            offset += nh_face::eyelid::eyelid_offset_axes(
                side.center,
                side.outward,
                Vec3::Y,
                Vec3::Z,
                side.half_w,
                side.half_h,
                position,
                choice,
            );
        }
        offset
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applying_double_eyelid_moves_face_skin() {
        let path = std::path::Path::new("../../assets/default_male_wardrobe.glb");
        if !path.exists() {
            return;
        }
        let mut file = GlbFile::from_path(path).expect("读取男基座");
        let changed = apply_eyelid_shape(&mut file, 2).expect("导出双眼皮位移");
        assert!(changed > 100, "双眼皮只改动了 {changed} 个顶点");
        // 0 = 自然不应改文件。
        let mut natural = GlbFile::from_path(path).expect("读取男基座");
        assert_eq!(apply_eyelid_shape(&mut natural, 0).unwrap(), 0);
    }
}
