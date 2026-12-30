//! 头部表面提取（M6.2）：给头部附件（头发 / 发冠）做表面贴合时，目标表面必须
//! **只有头**，不能是整具身体。
//!
//! # 为什么不能直接复用身体表面
//!
//! 长发的垂落段会扫过肩、背、锁骨。最近表面查询在整具身体上会把它吸到肩膀或胸口，
//! 结果不是「贴合」而是「头发被压成披肩」。头部附件要贴的是**头皮/颅骨**这一层，
//! 肩背段应当保持原样（超出 `max_distance_mm` 就不吸）。
//!
//! # 判据
//!
//! 与 `wardrobe_apply::partition_head_weights` 同源：顶点对 **`head` 子树**的蒙皮
//! 权重合计 ≥ [`HEAD_SURFACE_MIN_SHARE`] 视为头部表面；一个三角形必须三个顶点都满足，
//! 才进头部表面（避免边界三角形把最近点拉出头皮）。
//!
//! 取权重而不是「高度切一刀」：`head` 子树是拓扑事实，`y ≥ head 枢轴` 只是几何近似；
//! 而且本模块与装配期分区共用同一套子树定义，不会出现「装配说这是头、贴合说这是颈」。

use nh_core::{Error, Result};

use crate::glb::GlbFile;
use crate::glb_write::{parent_map, read_mesh_indices};

/// 头部表面的最小 head 子树权重。低于它的顶点（颈、肩、躯干）不进目标表面。
pub const HEAD_SURFACE_MIN_SHARE: f32 = 0.5;

/// 从身体网格里切出「头部表面」的三角形索引（顶点下标与 `read_mesh_indices` 同域）。
///
/// 返回 `(三角形索引, 入选顶点数)`。资产没有 `head` 节点 / 没有蒙皮时返回错误——
/// 头部附件贴合的前提是身体可识别，猜一个退化表面只会静默吸错。
pub fn head_triangle_indices(
    file: &GlbFile,
    body_node: usize,
    body_mesh: usize,
) -> Result<(Vec<u32>, usize)> {
    let json = &file.json;
    let nodes = json["nodes"]
        .as_array()
        .ok_or_else(|| Error::Gltf("头部表面：资产缺 nodes".into()))?;
    let parents = parent_map(nodes);

    // ---- 1. head 子树（拓扑，不按命名白名单）
    let head = nodes
        .iter()
        .position(|n| n["name"].as_str() == Some("head"))
        .ok_or_else(|| Error::Gltf("头部表面：骨架里没有 `head` 骨".into()))?;
    let under_head: Vec<bool> = (0..nodes.len())
        .map(|mut i| loop {
            if i == head {
                return true;
            }
            match parents[i] {
                Some(p) => i = p,
                None => return false,
            }
        })
        .collect();

    // ---- 2. skin joint 里哪些属于 head 子树
    let skin_index = nodes
        .get(body_node)
        .and_then(|n| n["skin"].as_u64())
        .unwrap_or(0) as usize;
    let joints: Vec<usize> = json["skins"]
        .get(skin_index)
        .and_then(|s| s["joints"].as_array())
        .map(|a| a.iter().map(|v| v.as_u64().unwrap_or(0) as usize).collect())
        .ok_or_else(|| Error::Gltf("头部表面：身体节点没有可用的 skin.joints".into()))?;
    let joint_in_head: Vec<bool> = joints
        .iter()
        .map(|n| under_head.get(*n).copied().unwrap_or(false))
        .collect();

    // ---- 3. 逐 primitive 标出「头部顶点」
    let prims = json["meshes"]
        .get(body_mesh)
        .and_then(|m| m["primitives"].as_array())
        .ok_or_else(|| Error::Gltf(format!("头部表面：mesh {body_mesh} 越界或缺 primitives")))?;
    let mut selected: Vec<bool> = Vec::new();
    for (pi, prim) in prims.iter().enumerate() {
        let pos_count = prim["attributes"]["POSITION"]
            .as_u64()
            .and_then(|a| json["accessors"].get(a as usize))
            .and_then(|a| a["count"].as_u64())
            .unwrap_or(0) as usize;
        let base = selected.len();
        selected.resize(base + pos_count, false);
        let joints_acc = prim["attributes"].get("JOINTS_0").and_then(|v| v.as_u64());
        let weights_acc = prim["attributes"].get("WEIGHTS_0").and_then(|v| v.as_u64());
        let (Some(ja), Some(wa)) = (joints_acc, weights_acc) else {
            continue;
        };
        let (jc, jdata) = file
            .accessor_u32(ja as usize)
            .map_err(|e| Error::Gltf(format!("头部表面：prim{pi} JOINTS_0 读取失败：{e}")))?;
        let (wc, wdata) = file
            .accessor_f32(wa as usize)
            .map_err(|e| Error::Gltf(format!("头部表面：prim{pi} WEIGHTS_0 读取失败：{e}")))?;
        if jc != 4 || wc != 4 {
            return Err(Error::Gltf(format!(
                "头部表面：prim{pi} 的 JOINTS_0/WEIGHTS_0 不是 4 分量（{jc}/{wc}）"
            )));
        }
        for v in 0..pos_count {
            let at = v * 4;
            if jdata.len() < at + 4 || wdata.len() < at + 4 {
                break;
            }
            let mut share = 0.0f32;
            for k in 0..4 {
                let ji = jdata[at + k] as usize;
                if joint_in_head.get(ji).copied().unwrap_or(false) {
                    share += wdata[at + k];
                }
            }
            selected[base + v] = share >= HEAD_SURFACE_MIN_SHARE;
        }
    }

    let picked = selected.iter().filter(|s| **s).count();
    if picked == 0 {
        return Ok((Vec::new(), 0));
    }

    // ---- 4. 只保留三个顶点全在头部的三角形
    let all = read_mesh_indices(file, body_mesh)?;
    let mut head_tris: Vec<u32> = Vec::with_capacity(all.len());
    for tri in all.as_chunks::<3>().0 {
        if tri
            .iter()
            .all(|v| selected.get(*v as usize).copied().unwrap_or(false))
        {
            head_tris.extend_from_slice(tri);
        }
    }
    Ok((head_tris, picked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 4 顶点 / 2 三角形：0,1,3 权重全在 head，2 在 neck。
    /// 因此只有 (0,1,3) 这个三角形属于头部表面。
    fn fixture() -> GlbFile {
        let mut bin: Vec<u8> = Vec::new();
        // POSITION：4 × VEC3
        for p in [
            [0.0f32, 1.6, 0.0],
            [0.1, 1.61, 0.0],
            [0.0, 1.5, 0.0],
            [0.0, 1.6, 0.1],
        ] {
            for v in p {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        // JOINTS_0：joint 0 = neck、joint 1 = head
        for j in [[1u16, 0, 0, 0], [1, 0, 0, 0], [0, 0, 0, 0], [1, 0, 0, 0]] {
            for v in j {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        // WEIGHTS_0
        for w in [
            [1.0f32, 0.0, 0.0, 0.0],
            [0.9, 0.1, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        ] {
            for v in w {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
        // 索引：三角 A 全 head；三角 B 含 neck
        for i in [0u16, 1, 3, 0, 2, 3] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let json = json!({
            "asset": {"version": "2.0", "generator": "head-surface-test"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [
                {"name": "root", "children": [1, 3]},
                {"name": "neck", "children": [2]},
                {"name": "head"},
                {"name": "body", "mesh": 0, "skin": 0}
            ],
            "skins": [{"joints": [1, 2]}],
            "meshes": [{"primitives": [{
                "attributes": {"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2},
                "indices": 3,
                "mode": 4
            }]}],
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 48},
                {"buffer": 0, "byteOffset": 48, "byteLength": 32},
                {"buffer": 0, "byteOffset": 80, "byteLength": 64},
                {"buffer": 0, "byteOffset": 144, "byteLength": 12}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5123, "count": 4, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC4"},
                {"bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR"}
            ]
        });
        GlbFile {
            json,
            bin,
            version: 2,
        }
    }

    #[test]
    fn keeps_only_triangles_fully_under_head() {
        let file = fixture();
        let (tris, picked) = head_triangle_indices(&file, 3, 0).expect("切头部表面");
        assert_eq!(picked, 3, "head 子树顶点应为 0/1/3");
        assert_eq!(tris, vec![0, 1, 3], "只保留三顶点全在 head 的三角形");
    }

    #[test]
    fn missing_head_bone_is_an_error() {
        let mut file = fixture();
        file.json["nodes"][2]["name"] = json!("head_alt");
        let err = head_triangle_indices(&file, 3, 0).expect_err("没有 head 骨必须报错");
        assert!(format!("{err}").contains("head"), "{err}");
    }
}
