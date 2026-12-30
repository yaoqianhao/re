//! 纯骨架 GLB 导出：只含关节节点树 + skin，不含任何网格几何。
//!
//! 与 `export::skeleton_to_json` 分工互补：
//! - JSON 给 UE 核对骨骼顺序 / 改名 / socket（人眼可读）；
//! - GLB 给 DCC（Blender 等）直接打开成 Armature（二进制、可直接导入）。
//!
//! 之所以仍然写 `skins` 而不是只写节点树：DCC 侧判定「这是骨架」的依据是 skin
//! 里的 `joints` 列表，单纯的节点树在 Blender 里只会被导成 Empty 层级，不是骨骼。
//! 因此这里保留 `skins[0]`，`joints` 覆盖全部骨骼，`inverseBindMatrices` 由
//! rest 全局变换求逆得到（与运行时绑定矩阵同口径），`skeleton` 指向根骨。

use glam::Mat4;
use nh_core::Result;
use nh_skeleton::Skeleton;
use serde_json::{json, Value};
use std::path::Path;

use crate::glb_write::to_bytes;

/// 骨架 GLB 里 extras 的 schema 标记，便于下游辨认「这是纯骨架文件」。
pub const SKELETON_GLB_SCHEMA: &str = "nh-skeleton-glb/1";

fn trs_json(t: &nh_core::Transform) -> Value {
    json!({
        "translation": [t.translation.x, t.translation.y, t.translation.z],
        "rotation": [t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w],
        "scale": [t.scale.x, t.scale.y, t.scale.z],
    })
}

fn global_mat4(skeleton: &Skeleton, index: u16) -> Mat4 {
    let t = skeleton.rest_global_of(index);
    Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation)
}

/// 只含骨架的 glTF 文档 + 对应的二进制块。
///
/// 返回 `(json, bin)`：`bin` 里全部是 `inverseBindMatrices`（每骨 64 字节，列主序）。
pub fn skeleton_gltf_parts(skeleton: &Skeleton) -> (Value, Vec<u8>) {
    let n = skeleton.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots: Vec<usize> = Vec::new();
    for (i, b) in skeleton.bones().iter().enumerate() {
        match b.parent {
            Some(p) => children[p as usize].push(i),
            None => roots.push(i),
        }
    }

    let nodes: Vec<Value> = skeleton
        .bones()
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let mut node = trs_json(&b.rest_local);
            let obj = node.as_object_mut().expect("trs 必须是对象");
            obj.insert("name".into(), json!(b.name));
            if !children[i].is_empty() {
                obj.insert("children".into(), json!(children[i]));
            }
            node
        })
        .collect();

    let mut bin: Vec<u8> = Vec::with_capacity(n * 64);
    for i in 0..n {
        let g = global_mat4(skeleton, i as u16);
        let ibm = if g.determinant().abs() > 1e-12 {
            g.inverse()
        } else {
            Mat4::IDENTITY
        };
        for f in ibm.to_cols_array() {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }

    let joints: Vec<usize> = (0..n).collect();
    let skin_root = roots.first().copied().unwrap_or(0);

    let json = json!({
        "asset": { "version": "2.0", "generator": "neohuman nh skeleton-glb" },
        "scene": 0,
        "scenes": [{ "name": skeleton.name(), "nodes": roots }],
        "nodes": nodes,
        "skins": [{
            "name": skeleton.name(),
            "joints": joints,
            "skeleton": skin_root,
            "inverseBindMatrices": 0,
        }],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
        "accessors": [{
            "bufferView": 0,
            "componentType": 5126,
            "count": n,
            "type": "MAT4",
        }],
        "extras": {
            "nh_schema": SKELETON_GLB_SCHEMA,
            "bone_count": n,
            "root_bones": roots.iter().map(|i| skeleton.bone(*i as u16).name.clone()).collect::<Vec<_>>(),
        },
    });

    (json, bin)
}

/// 骨架 → GLB 字节（无网格，仅关节树 + skin）。
pub fn skeleton_to_glb(skeleton: &Skeleton) -> Result<Vec<u8>> {
    let (json, bin) = skeleton_gltf_parts(skeleton);
    to_bytes(&json, &bin)
}

/// 骨架 → 写盘。
pub fn save_skeleton_glb(path: impl AsRef<Path>, skeleton: &Skeleton) -> Result<()> {
    std::fs::write(path, skeleton_to_glb(skeleton)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_core::Transform;

    fn skel() -> Skeleton {
        let mut s = Skeleton::new("SK_Test");
        s.add_bone("root", None, Transform::IDENTITY).unwrap();
        s.add_bone(
            "pelvis",
            Some(0),
            Transform::from_translation(glam::Vec3::new(0.0, 1.0, 0.0)),
        )
        .unwrap();
        s.add_bone(
            "head",
            Some(1),
            Transform::from_translation(glam::Vec3::new(0.0, 0.6, 0.0)),
        )
        .unwrap();
        s
    }

    #[test]
    fn gltf_has_skin_with_all_joints() {
        let s = skel();
        let (json, bin) = skeleton_gltf_parts(&s);
        assert_eq!(json["skins"][0]["joints"].as_array().unwrap().len(), 3);
        assert_eq!(json["skins"][0]["skeleton"], 0);
        assert_eq!(json["scenes"][0]["nodes"][0], 0);
        assert_eq!(json["nodes"][1]["children"][0], 2);
        assert_eq!(bin.len(), 3 * 64);
        assert!(json["meshes"].is_null(), "纯骨架不应带 meshes");
    }

    #[test]
    fn ibm_is_inverse_of_rest_global() {
        let s = skel();
        let (_, bin) = skeleton_gltf_parts(&s);
        // 第 2 根骨（head）rest_global 平移应为 (0, 1.6, 0)，其逆矩阵平移为 (0, -1.6, 0)
        let off = 2 * 64;
        let m: Vec<f32> = (0..16)
            .map(|i| f32::from_le_bytes(bin[off + i * 4..off + i * 4 + 4].try_into().unwrap()))
            .collect();
        // 列主序：第 4 列（索引 12..15）是平移
        assert!((m[13] + 1.6).abs() < 1e-5, "got {}", m[13]);
    }

    #[test]
    fn glb_roundtrip_parses() {
        let s = skel();
        let bytes = skeleton_to_glb(&s).unwrap();
        let f = crate::glb::GlbFile::from_bytes(&bytes).unwrap();
        assert_eq!(f.len("nodes"), 3);
        assert_eq!(f.len("skins"), 1);
        assert_eq!(f.json["extras"]["nh_schema"], SKELETON_GLB_SCHEMA);
    }
}
