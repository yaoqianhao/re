//! 面部细节绘制的 UV 锚点。
//!
//! 男女基座的头部 UV 岛布局不同，直接把五官坐标写死迟早会漂到后脑勺上。这里从
//! 脸皮网格里读出眼洞边界环（脸皮网格在眼球处留有开口），用两只 `face_eye` 骨
//! 定位左右眼洞，得到眼裂中心 / 半宽 / 半高；眉、鼻、颊、额再按面部比例从眼位
//! 推导。全部坐标落在归一化 `TEXCOORD_0` 空间，与贴图分辨率无关。

use std::collections::HashMap;

use glam::{Mat4, Vec2};
use nh_io::glb::GlbFile;

/// 面部细节绘制锚点（归一化 UV，v 向下）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FaceDetailMap {
    /// 左右眼洞中心（按 u 升序：先画面左、再画面右）。
    pub eye_uv: [[f32; 2]; 2],
    /// 眼裂半宽 / 半高（两眼的平均）。
    pub eye_half: [f32; 2],
    /// 左右眉中心。
    pub brow_uv: [[f32; 2]; 2],
    /// 左右面颊中心。
    pub cheek_uv: [[f32; 2]; 2],
    /// 鼻梁 / 鼻头中心。
    pub nose_uv: [f32; 2],
    /// 额头中心。
    pub forehead_uv: [f32; 2],
}

impl FaceDetailMap {
    /// 男女基座实测的兜底布局（网格提取失败时使用）。
    pub fn fallback() -> Self {
        let eye_v = 0.547f32;
        Self {
            eye_uv: [[0.373, eye_v], [0.627, eye_v]],
            eye_half: [0.037, 0.003],
            brow_uv: [[0.373, eye_v - 0.060], [0.627, eye_v - 0.060]],
            cheek_uv: [[0.329, eye_v + 0.112], [0.671, eye_v + 0.112]],
            nose_uv: [0.5, eye_v + 0.082],
            forehead_uv: [0.5, eye_v - 0.24],
        }
    }

    fn from_eyes(centers: [[f32; 2]; 2], half: [f32; 2]) -> Self {
        let mut map = Self::fallback();
        map.eye_uv = centers;
        map.eye_half = half;
        for side in 0..2 {
            let [eu, ev] = centers[side];
            map.brow_uv[side] = [eu, ev - 0.060];
            map.cheek_uv[side] = [eu + (eu - 0.5) * 0.36, ev + 0.112];
        }
        let eye_v = (centers[0][1] + centers[1][1]) * 0.5;
        map.nose_uv = [0.5, eye_v + 0.082];
        map.forehead_uv = [0.5, eye_v - 0.24];
        map
    }

    /// 从已加载的 GLB 提取锚点；失败返回 `None`（调用方退回 [`Self::fallback`]）。
    pub fn extract(file: &GlbFile) -> Option<Self> {
        let joints = eye_joint_positions(file);
        let face_material = face_skin_material_index(file)?;
        let (positions, uvs, indices) = face_skin_geometry(file, face_material)?;
        let boundary = boundary_vertices(&indices);
        let mut groups: Vec<Vec<(glam::Vec3, [f32; 2])>> = vec![Vec::new(), Vec::new()];
        for vertex in boundary {
            let Some(&p) = positions.get(vertex) else {
                continue;
            };
            let Some(&uv) = uvs.get(vertex) else {
                continue;
            };
            let mut best = (f32::MAX, usize::MAX);
            for (index, joint) in joints.iter().enumerate() {
                let d = p.distance(*joint);
                if d < best.0 {
                    best = (d, index);
                }
            }
            if best.1 < 2 && best.0 < 0.023 {
                groups[best.1].push((p, uv));
            }
        }
        let mut eyes: Vec<(Vec2, [f32; 2])> = Vec::with_capacity(2);
        for group in groups {
            if group.len() < 4 {
                continue;
            }
            let mean_u = group.iter().map(|(_, uv)| uv[0]).sum::<f32>() / group.len() as f32;
            let mean_v = group.iter().map(|(_, uv)| uv[1]).sum::<f32>() / group.len() as f32;
            let min_u = group.iter().map(|(_, uv)| uv[0]).fold(f32::MAX, f32::min);
            let max_u = group.iter().map(|(_, uv)| uv[0]).fold(f32::MIN, f32::max);
            let min_v = group.iter().map(|(_, uv)| uv[1]).fold(f32::MAX, f32::min);
            let max_v = group.iter().map(|(_, uv)| uv[1]).fold(f32::MIN, f32::max);
            let half_w = (max_u - min_u) * 0.5;
            let half_h = (max_v - min_v) * 0.5;
            if (0.005..0.12).contains(&half_w) && (0.0005..0.06).contains(&half_h) {
                eyes.push((Vec2::new(mean_u, mean_v), [half_w, half_h]));
            }
        }
        if eyes.len() != 2 {
            return None;
        }
        eyes.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        let centers = [[eyes[0].0.x, eyes[0].0.y], [eyes[1].0.x, eyes[1].0.y]];
        let half = [
            (eyes[0].1[0] + eyes[1].1[0]) * 0.5,
            (eyes[0].1[1] + eyes[1].1[1]) * 0.5,
        ];
        Some(Self::from_eyes(centers, half))
    }

    /// 从磁盘上的 GLB 提取锚点。
    pub fn extract_from_path(path: &std::path::Path) -> Option<Self> {
        let file = GlbFile::from_path(path).ok()?;
        Self::extract(&file)
    }
}

fn face_skin_material_index(file: &GlbFile) -> Option<usize> {
    file.json
        .get("materials")?
        .as_array()?
        .iter()
        .position(|material| {
            material
                .get("name")
                .and_then(|v| v.as_str())
                .is_some_and(crate::lip_bake::is_face_skin_material)
        })
}

/// 两眼骨（`face_eye_l/r`）在网格空间的位置，来自 skin 的逆绑定矩阵。
fn eye_joint_positions(file: &GlbFile) -> Vec<glam::Vec3> {
    let mut out = Vec::new();
    let Some(skin) = file.json.get("skins").and_then(|v| v.get(0)) else {
        return out;
    };
    let Some(joints) = skin.get("joints").and_then(|v| v.as_array()) else {
        return out;
    };
    let Some(nodes) = file.json.get("nodes").and_then(|v| v.as_array()) else {
        return out;
    };
    let Some(ibm_accessor) = skin
        .get("inverseBindMatrices")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
    else {
        return out;
    };
    let mut names = Vec::new();
    for joint in joints {
        let Some(index) = joint.as_u64().map(|v| v as usize) else {
            return Vec::new();
        };
        let name = nodes
            .get(index)
            .and_then(|n| n.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        names.push(name.to_owned());
    }
    let Some(matrices) = read_matrices(file, ibm_accessor) else {
        return Vec::new();
    };
    for (slot, name) in names.iter().enumerate() {
        if name != "face_eye_l" && name != "face_eye_r" {
            continue;
        }
        let Some(matrix) = matrices.get(slot) else {
            continue;
        };
        let inverse = matrix.inverse();
        let t = inverse.w_axis;
        if t.x.is_finite() && t.y.is_finite() && t.z.is_finite() {
            out.push(t.truncate());
        }
    }
    out.truncate(2);
    out
}

fn read_matrices(file: &GlbFile, accessor: usize) -> Option<Vec<Mat4>> {
    let raw = read_accessor(file, accessor, 16)?;
    let mut out = Vec::with_capacity(raw.len() / 16);
    for chunk in raw.chunks_exact(16) {
        let m = Mat4::from_cols_array(&[
            chunk[0] as f32,
            chunk[1] as f32,
            chunk[2] as f32,
            chunk[3] as f32,
            chunk[4] as f32,
            chunk[5] as f32,
            chunk[6] as f32,
            chunk[7] as f32,
            chunk[8] as f32,
            chunk[9] as f32,
            chunk[10] as f32,
            chunk[11] as f32,
            chunk[12] as f32,
            chunk[13] as f32,
            chunk[14] as f32,
            chunk[15] as f32,
        ]);
        out.push(m);
    }
    Some(out)
}

fn read_accessor(file: &GlbFile, accessor: usize, comps: usize) -> Option<Vec<f64>> {
    let acc = file.json.get("accessors")?.get(accessor)?;
    if acc.get("componentType")?.as_u64()? != 5126 || acc.get("sparse").is_some() {
        return None;
    }
    let count = acc.get("count")?.as_u64()? as usize;
    let view_index = acc.get("bufferView")?.as_u64()? as usize;
    let view = file.json.get("bufferViews")?.get(view_index)?;
    let base = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let stride = view
        .get("byteStride")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .unwrap_or(comps * 4);
    let offset = base + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    if stride < comps * 4 || offset + count * stride > file.bin.len() {
        return None;
    }
    let mut out = Vec::with_capacity(count * comps);
    for i in 0..count {
        let row = offset + i * stride;
        for c in 0..comps {
            let p = row + c * 4;
            let bytes: [u8; 4] = file.bin.get(p..p + 4)?.try_into().ok()?;
            out.push(f32::from_le_bytes(bytes) as f64);
        }
    }
    Some(out)
}

fn read_indices(file: &GlbFile, accessor: usize) -> Option<Vec<u32>> {
    let acc = file.json.get("accessors")?.get(accessor)?;
    let comp = acc.get("componentType")?.as_u64()?;
    let count = acc.get("count")?.as_u64()? as usize;
    let view_index = acc.get("bufferView")?.as_u64()? as usize;
    let view = file.json.get("bufferViews")?.get(view_index)?;
    let base = view.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let offset = base + acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let width = match comp {
        5121 => 1,
        5123 => 2,
        5125 => 4,
        _ => return None,
    };
    if offset + count * width > file.bin.len() {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let p = offset + i * width;
        let value = match width {
            1 => u32::from(file.bin[p]),
            2 => u16::from_le_bytes([file.bin[p], file.bin[p + 1]]) as u32,
            _ => u32::from_le_bytes([
                file.bin[p],
                file.bin[p + 1],
                file.bin[p + 2],
                file.bin[p + 3],
            ]),
        };
        out.push(value);
    }
    Some(out)
}

type FaceGeometry = (Vec<glam::Vec3>, Vec<[f32; 2]>, Vec<u32>);

fn face_skin_geometry(file: &GlbFile, material: usize) -> Option<FaceGeometry> {
    let meshes = file.json.get("meshes")?.as_array()?;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for mesh in meshes {
        let Some(primitives) = mesh.get("primitives").and_then(|v| v.as_array()) else {
            continue;
        };
        for prim in primitives {
            if prim.get("material").and_then(|v| v.as_u64()) != Some(material as u64) {
                continue;
            }
            let Some(attrs) = prim.get("attributes") else {
                continue;
            };
            let (Some(pos_idx), Some(uv_idx), Some(ind_idx)) = (
                attrs.get("POSITION").and_then(|v| v.as_u64()),
                attrs.get("TEXCOORD_0").and_then(|v| v.as_u64()),
                prim.get("indices").and_then(|v| v.as_u64()),
            ) else {
                continue;
            };
            let (Some(pos), Some(uv), Some(tri)) = (
                read_accessor(file, pos_idx as usize, 3),
                read_accessor(file, uv_idx as usize, 2),
                read_indices(file, ind_idx as usize),
            ) else {
                continue;
            };
            if pos.len() % 3 != 0 || uv.len() % 2 != 0 {
                continue;
            }
            let base = positions.len() as u32;
            for p in pos.chunks_exact(3) {
                positions.push(glam::Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32));
            }
            for t in uv.chunks_exact(2) {
                uvs.push([t[0] as f32, t[1] as f32]);
            }
            for i in tri {
                indices.push(i + base);
            }
        }
    }
    if positions.is_empty() || indices.len() < 3 {
        return None;
    }
    Some((positions, uvs, indices))
}

fn boundary_vertices(indices: &[u32]) -> Vec<usize> {
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for tri in indices.chunks_exact(3) {
        let (a, b, c) = (tri[0], tri[1], tri[2]);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let key = if u < v { (u, v) } else { (v, u) };
            *edges.entry(key).or_insert(0) += 1;
        }
    }
    let mut vertices: Vec<usize> = edges
        .into_iter()
        .filter(|(_, count)| *count == 1)
        .flat_map(|((a, b), _)| [a as usize, b as usize])
        .collect();
    vertices.sort_unstable();
    vertices.dedup();
    vertices
}
