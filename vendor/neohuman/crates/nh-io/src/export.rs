//! 导出：把内部结构落成「可回归 UE 的中间表示」。
//!
//! 之所以不直接写 GLB：UE 侧真正卡人的是**骨骼顺序、命名、socket、morph 名称**，
//! 这几样用 JSON 显式列出比二进制更好核对；几何与动画仍走标准 glTF 导出（后续接
//! `gltf` 写出器即可），二者互不阻塞。

use nh_core::{Result, Transform};
use nh_face::FaceRig;
use nh_skeleton::Skeleton;
use serde_json::{json, Value};
use std::path::Path;

fn t_json(t: &Transform) -> Value {
    json!({
        "translation": [t.translation.x, t.translation.y, t.translation.z],
        "rotation": [t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w],
        "scale": [t.scale.x, t.scale.y, t.scale.z],
    })
}

/// 骨架规格（对齐 UE `FReferenceSkeleton` 的可读镜像）。
pub fn skeleton_spec(skeleton: &Skeleton) -> Value {
    let bones: Vec<Value> = skeleton
        .bones()
        .iter()
        .enumerate()
        .map(|(i, b)| {
            json!({
                "index": i,
                "name": b.name,
                "parent": b.parent,
                "parent_name": b.parent.map(|p| skeleton.bone(p).name.clone()),
                "kind": format!("{:?}", b.kind),
                "rest_local": t_json(&b.rest_local),
                "rest_global": t_json(&skeleton.rest_global_of(i as u16)),
            })
        })
        .collect();

    let sockets: Vec<Value> = skeleton
        .sockets()
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "bone": s.bone,
                "bone_name": skeleton.bone(s.bone).name,
                "relative": t_json(&s.relative),
            })
        })
        .collect();

    let virtual_bones: Vec<Value> = skeleton
        .virtual_bones()
        .iter()
        .map(|v| {
            json!({
                "name": v.name,
                "source": skeleton.bone(v.source).name,
                "target": skeleton.bone(v.target).name,
            })
        })
        .collect();

    json!({
        "name": skeleton.name(),
        "bone_count": skeleton.len(),
        "bone_order": "parent-before-child (UE FReferenceSkeleton 约束)",
        "bones": bones,
        "sockets": sockets,
        "virtual_bones": virtual_bones,
    })
}

pub fn skeleton_to_json(skeleton: &Skeleton) -> Result<String> {
    Ok(serde_json::to_string_pretty(&skeleton_spec(skeleton))?)
}

pub fn write_skeleton_json(path: impl AsRef<Path>, skeleton: &Skeleton) -> Result<()> {
    std::fs::write(path, skeleton_to_json(skeleton)?)?;
    Ok(())
}

/// 面部装置规格：每条通道驱动哪根骨骼、绕哪个轴、最大角度。
/// UE 侧可据此生成 Control Rig 或 Live Link 映射表。
pub fn face_profile(r: &FaceRig) -> Value {
    let bindings: Vec<Value> = r
        .bindings
        .iter()
        .map(|b| {
            json!({
                "bone": b.name,
                "bone_index": b.bone,
                "channel": b.channel.map(|c| c.name()),
                "axis": [b.axis.x, b.axis.y, b.axis.z],
                "max_degrees": b.max_angle_rad.to_degrees(),
                "invert": b.invert,
                "aux_channels": b
                    .aux
                    .iter()
                    .map(|d| {
                        json!({
                            "channel": d.channel.name(),
                            "axis": [d.axis.x, d.axis.y, d.axis.z],
                            "weight": d.weight,
                        })
                    })
                    .collect::<Vec<_>>(),
                "rest_local": t_json(&b.rest),
            })
        })
        .collect();

    json!({
        "head_bone_index": r.head,
        "face_root_index": r.face_root,
        "scale": r.scale,
        "binding_count": r.bindings.len(),
        "driver_protocol": "Apple ARKit ARFaceAnchor.BlendShapeLocation (52 channels)",
        "bindings": bindings,
    })
}

pub fn face_rig_to_json(r: &FaceRig) -> Result<String> {
    Ok(serde_json::to_string_pretty(&face_profile(r))?)
}

pub fn write_face_profile_json(path: impl AsRef<Path>, r: &FaceRig) -> Result<()> {
    std::fs::write(path, face_rig_to_json(r)?)?;
    Ok(())
}

/// 生成 UE 重新导入时的核对清单（贴到项目 README / 提交说明里）。
pub fn ue_import_checklist(skeleton: &Skeleton, face_bone_count: usize) -> String {
    let face_root = skeleton.find("face_root");
    format!(
        "# UE 重新导入核对清单\n\n\
- [ ] 骨骼数 = {}（其中 face_* 面部骨 {} 根，全部挂在 `head` 之下）\n\
- [ ] 骨骼顺序父先子后，`face_root` 索引 = {:?}（必须 > 所有身体骨骼索引）\n\
- [ ] 动画导入选项：`Import Animations` + `Use T0 As Ref Pose` 关闭\n\
- [ ] 面捕：Live Link Face → ARKit 52 通道名必须与本项目 `nh_face::ARKIT_52` 逐字一致\n\
- [ ] 捏脸：Blend Shape 名称与 `nh_customize::FaceShapeCatalog` 中 morph 名一致\n\
- [ ] 换装：`.uasset` 中 socket 名与本项目 `Skeleton::install_default_sockets` 生成的清单一致\n",
        skeleton.len(),
        face_bone_count,
        face_root
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_face::FaceRig;
    use nh_skeleton::Skeleton;

    fn skel() -> Skeleton {
        let mut s = Skeleton::new("SK_Test");
        s.add_bone("root", None, Transform::IDENTITY).unwrap();
        s.add_bone(
            "head",
            Some(0),
            Transform::from_translation(glam::Vec3::new(0.0, 1.6, 0.0)),
        )
        .unwrap();
        s
    }

    #[test]
    fn spec_lists_bones_with_parent_names() {
        let s = skel();
        let spec = skeleton_spec(&s);
        assert_eq!(spec["bone_count"], 2);
        assert_eq!(spec["bones"][1]["parent_name"], "root");
    }

    #[test]
    fn face_profile_serializes_channels() {
        let mut s = skel();
        let rig = FaceRig::install(&mut s, "head", 1.0).unwrap();
        let v = face_profile(&rig);
        assert_eq!(v["head_bone_index"], 1);
        let arr = v["bindings"].as_array().unwrap();
        assert!(arr.iter().any(|b| b["channel"] == "jawOpen"));
    }
}
