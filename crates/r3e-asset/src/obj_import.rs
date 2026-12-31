//! Wavefront OBJ 导入器：只吃静态三角网格（v / vt / vn / f / o / usemtl）。
//!
//! 坐标约定：OBJ 无官方轴系，本素材（Blender 导出）为 Z-up、正面朝 -Y；
//! 导入时统一旋转到引擎约定 +X right / +Y up / +Z front，并保持 CCW 绕序：
//! `(x, y, z) -> (x, z, -y)`。UV 原点从左下翻到左上：`v' = 1 - v`。
//! 顶点没有 `vn` 时按共享位置法线做平滑补算；不缩放单位（OBJ 本身无单位），
//! 单位换算交给上层工具（如毛发组装的「单位缩放」）。

use std::collections::HashMap;
use std::path::Path;

use r3e_core::AssetId;

use crate::{AssetEntry, AssetError, MaterialInfo, MaterialPart, MeshAsset, NodeAsset};

#[derive(Debug, Clone, Copy)]
struct Corner {
    pos: usize,
    uv: Option<usize>,
    normal: Option<usize>,
}

#[derive(Debug, Default)]
struct RawObj {
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    normals: Vec<[f32; 3]>,
    faces: Vec<(Vec<Corner>, Option<String>)>,
    name: String,
    raw_face_count: usize,
}

fn engine_point(p: [f32; 3]) -> [f32; 3] {
    [p[0], p[2], -p[1]]
}

fn parse_index(token: &str, len: usize) -> Result<usize, String> {
    let raw: i64 = token.parse().map_err(|_| format!("非法索引 `{token}`"))?;
    if raw > 0 {
        let idx = (raw - 1) as usize;
        if idx >= len {
            return Err(format!("索引 {raw} 越界（当前数量 {len}）"));
        }
        Ok(idx)
    } else if raw < 0 {
        let idx = len as i64 + raw;
        if idx < 0 || idx as usize >= len {
            return Err(format!("负索引 {raw} 越界（当前数量 {len}）"));
        }
        Ok(idx as usize)
    } else {
        Err("索引 0 非法（OBJ 索引从 1 开始）".to_owned())
    }
}

fn parse_face_token(
    token: &str,
    pos_len: usize,
    uv_len: usize,
    normal_len: usize,
) -> Result<Corner, String> {
    let mut parts = token.split('/');
    let pos_text = parts.next().unwrap_or("");
    let pos = parse_index(pos_text, pos_len)?;
    let uv = match parts.next() {
        Some(text) if !text.is_empty() => Some(parse_index(text, uv_len)?),
        _ => None,
    };
    let normal = match parts.next() {
        Some(text) if !text.is_empty() => Some(parse_index(text, normal_len)?),
        _ => None,
    };
    Ok(Corner { pos, uv, normal })
}

fn parse_obj(text: &str, fallback_name: &str) -> Result<RawObj, String> {
    let mut raw = RawObj {
        name: fallback_name.to_owned(),
        ..Default::default()
    };
    let mut current_material: Option<String> = None;
    let mut saw_name = false;
    for (line_no, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(tag) = tokens.next() else { continue };
        let at = |msg: String| format!("第 {} 行：{msg}", line_no + 1);
        match tag {
            "v" => {
                let coords: Vec<f32> = tokens
                    .take(3)
                    .map(|t| {
                        t.parse::<f32>()
                            .map_err(|_| at(format!("非法顶点坐标 `{t}`")))
                    })
                    .collect::<Result<_, _>>()?;
                if coords.len() < 3 {
                    return Err(at("v 行不足 3 个分量".to_owned()));
                }
                raw.positions
                    .push(engine_point([coords[0], coords[1], coords[2]]));
            }
            "vt" => {
                let coords: Vec<f32> = tokens
                    .take(2)
                    .map(|t| t.parse::<f32>().map_err(|_| at(format!("非法 UV `{t}`"))))
                    .collect::<Result<_, _>>()?;
                let u = coords.first().copied().unwrap_or(0.0);
                let v = coords.get(1).copied().unwrap_or(0.0);
                raw.uvs.push([u, 1.0 - v]);
            }
            "vn" => {
                let coords: Vec<f32> = tokens
                    .take(3)
                    .map(|t| t.parse::<f32>().map_err(|_| at(format!("非法法线 `{t}`"))))
                    .collect::<Result<_, _>>()?;
                if coords.len() < 3 {
                    return Err(at("vn 行不足 3 个分量".to_owned()));
                }
                raw.normals
                    .push(engine_point([coords[0], coords[1], coords[2]]));
            }
            "f" => {
                let corners: Vec<Corner> = tokens
                    .map(|tok| {
                        parse_face_token(tok, raw.positions.len(), raw.uvs.len(), raw.normals.len())
                            .map_err(at)
                    })
                    .collect::<Result<_, _>>()?;
                if corners.len() < 3 {
                    return Err(at("f 行少于 3 个顶点".to_owned()));
                }
                raw.raw_face_count += 1;
                raw.faces.push((corners, current_material.clone()));
            }
            "usemtl" => {
                let name = tokens.collect::<Vec<_>>().join(" ");
                current_material = (!name.trim().is_empty()).then(|| name.trim().to_owned());
            }
            "o" | "g" if !saw_name => {
                let name = tokens.collect::<Vec<_>>().join(" ");
                if !name.trim().is_empty() {
                    raw.name = name.trim().to_owned();
                    saw_name = true;
                }
            }
            _ => {}
        }
    }
    if raw.positions.is_empty() || raw.faces.is_empty() {
        return Err("OBJ 里没有可用的顶点或面".to_owned());
    }
    Ok(raw)
}

fn face_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ]
}

fn normalize(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-12 && len.is_finite() {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        fallback
    }
}

fn build_mesh(raw: &RawObj, display: &str) -> Result<(MeshAsset, Vec<MaterialInfo>), String> {
    // 1) 平滑法线累加（没有 vn 时兜底；有 vn 的角点仍用显式法线）。
    let mut accum = vec![[0.0f32; 3]; raw.positions.len()];
    for (corners, _) in &raw.faces {
        for i in 1..corners.len() - 1 {
            let p0 = raw.positions[corners[0].pos];
            let p1 = raw.positions[corners[i].pos];
            let p2 = raw.positions[corners[i + 1].pos];
            let n = face_normal(p0, p1, p2);
            for corner in [corners[0], corners[i], corners[i + 1]] {
                let a = &mut accum[corner.pos];
                a[0] += n[0];
                a[1] += n[1];
                a[2] += n[2];
            }
        }
    }
    let smooth: Vec<[f32; 3]> = accum
        .into_iter()
        .map(|n| normalize(n, [0.0, 1.0, 0.0]))
        .collect();

    // 2) 角点去重成顶点表；三角形逐面扇形拆分。
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut tri_materials: Vec<Option<String>> = Vec::new();
    let mut lookup: HashMap<(usize, usize, usize), u32> = HashMap::new();
    for (corners, material) in &raw.faces {
        let mut face_indices = Vec::with_capacity(corners.len());
        for corner in corners {
            let key = (
                corner.pos,
                corner.uv.unwrap_or(usize::MAX),
                corner.normal.unwrap_or(usize::MAX),
            );
            let index = if let Some(&existing) = lookup.get(&key) {
                existing
            } else {
                let index = positions.len() as u32;
                lookup.insert(key, index);
                positions.push(raw.positions[corner.pos]);
                let normal = match corner.normal {
                    Some(ni) => normalize(raw.normals[ni], [0.0, 1.0, 0.0]),
                    None => smooth[corner.pos],
                };
                normals.push(normal);
                uvs.push(corner.uv.map(|i| raw.uvs[i]).unwrap_or([0.0, 0.0]));
                index
            };
            face_indices.push(index);
        }
        for i in 1..face_indices.len() - 1 {
            indices.extend_from_slice(&[face_indices[0], face_indices[i], face_indices[i + 1]]);
            tri_materials.push(material.clone());
        }
    }

    // 3) 连续同材质三角形合并为 MaterialPart；为每个 usemtl 名建材质。
    let mut materials: Vec<MaterialInfo> = Vec::new();
    let mut parts: Vec<MaterialPart> = Vec::new();
    let total_tris = indices.len() / 3;
    let mut start = 0usize;
    while start < total_tris {
        let mat_name = tri_materials[start].clone();
        let mut end = start + 1;
        while end < total_tris && tri_materials[end] == mat_name {
            end += 1;
        }
        let (material_index, label) = match &mat_name {
            Some(name) => {
                let index = match materials.iter().position(|m| &m.name == name) {
                    Some(existing) => existing as u32,
                    None => {
                        let index = materials.len() as u32;
                        materials.push(MaterialInfo {
                            index,
                            name: name.clone(),
                            base_color: [1.0, 1.0, 1.0, 1.0],
                            metallic: 0.0,
                            roughness: 0.6,
                            double_sided: true,
                            ..Default::default()
                        });
                        index
                    }
                };
                (Some(index), name.clone())
            }
            None => (None, String::new()),
        };
        parts.push(MaterialPart {
            material_index,
            material_name: label,
            triangle_offset: start as u32,
            triangle_count: (end - start) as u32,
            variant_materials: Vec::new(),
        });
        start = end;
    }

    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(p[axis]);
            max[axis] = max[axis].max(p[axis]);
        }
    }
    let aabb = if positions.is_empty() {
        ([0.0; 3], [0.0; 3])
    } else {
        (min, max)
    };
    let triangle_count = indices.len() / 3;
    let mesh = MeshAsset {
        name: raw.name.clone(),
        node_path: raw.name.clone(),
        positions,
        normals,
        uvs,
        uvs1: Vec::new(),
        colors: Vec::new(),
        indices,
        primitive_mode: 4,
        has_explicit_normals: true,
        instance_trs: Vec::new(),
        material_parts: parts,
        aabb_min: aabb.0,
        aabb_max: aabb.1,
        node_local_matrix: r3e_core::Mat4::IDENTITY.to_cols_array_2d(),
        source_path: display.to_owned(),
        joints: Vec::new(),
        weights: Vec::new(),
        skin: None,
        morph: r3e_core::morph::MorphSet::default(),
        morph_weights: Vec::new(),
        morph_frame_aabb: None,
        source_vertex_count: raw.positions.len(),
        source_face_count: raw.raw_face_count,
        source_triangle_count: triangle_count,
    };
    Ok((mesh, materials))
}

/// 导入 OBJ 为引擎 `AssetEntry`（静态三角网格、无骨骼 / 动画 / 贴图）。
pub fn import_obj(path: &Path) -> Result<AssetEntry, AssetError> {
    let display = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|err| AssetError::Load {
        path: display.clone(),
        message: format!("读取 OBJ 失败：{err}"),
    })?;
    let fallback = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("mesh")
        .to_owned();
    let raw = parse_obj(&text, &fallback).map_err(|message| AssetError::Load {
        path: display.clone(),
        message: format!("解析 OBJ 失败：{message}"),
    })?;
    let (mesh, materials) = build_mesh(&raw, &display).map_err(|message| AssetError::Load {
        path: display.clone(),
        message: format!("构建 OBJ 网格失败：{message}"),
    })?;
    let nodes = vec![NodeAsset {
        index: 0,
        name: mesh.node_path.clone(),
        path: mesh.node_path.clone(),
        parent: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh: Some(0),
        visible: true,
    }];
    Ok(AssetEntry {
        id: AssetId::from_path(&display),
        source_path: display,
        meshes: vec![mesh],
        materials,
        textures: Vec::new(),
        nodes,
        lights: Vec::new(),
        cameras: Vec::new(),
        material_variants: Vec::new(),
        animations: Vec::new(),
        morph_animations: Vec::new(),
        morph_stats: Default::default(),
        color_animations: Vec::new(),
        uv_animations: Vec::new(),
        visibility_animations: Vec::new(),
        intensity_animations: Vec::new(),
        camera_animations: Vec::new(),
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        skins: Vec::new(),
        extensions: crate::AssetExtensions::default(),
    })
}

/// OBJ 导入器（注册到 [`crate::ImporterRegistry`]）。
#[derive(Debug, Default, Clone, Copy)]
pub struct ObjImporter;

impl crate::AssetImporter for ObjImporter {
    fn name(&self) -> &'static str {
        "obj"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["obj"]
    }

    fn import(&self, path: &Path) -> Result<AssetEntry, AssetError> {
        import_obj(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let base = std::env::var("CARGO_TARGET_TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("r3e-obj-tests");
        std::fs::create_dir_all(&base).expect("create scratch dir");
        base.join(tag)
    }

    const QUAD_OBJ: &str = "\
# test quad
o quad
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
f 1/1 2/2 3/3 4/4
";

    #[test]
    fn parses_quad_flips_uv_and_rotates_z_up_to_y_up() {
        let dir = scratch_dir("quad");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("quad.obj");
        std::fs::write(&path, QUAD_OBJ).expect("write fixture");
        let entry = import_obj(&path).expect("import quad");
        assert_eq!(entry.meshes.len(), 1);
        let mesh = &entry.meshes[0];
        assert_eq!(mesh.triangle_count(), 2, "quad 应拆成 2 个三角形");
        assert_eq!(mesh.positions.len(), 4);
        // Z-up (x,y,z) -> Y-up (x,z,-y)：原 y=1 的顶点到 -Z。
        assert!(mesh
            .positions
            .iter()
            .all(|p| p[1].abs() < 1e-6 && (p[2] <= 0.0 || p[2].abs() < 1e-6)));
        // UV 原点从左下翻到左上：原 vt (0,0) -> (0,1)。
        assert!(mesh.uvs.contains(&[0.0, 1.0]));
        assert!(mesh.uvs.contains(&[1.0, 0.0]));
        // 无法线输入时必须有补算后的单位法线。
        for normal in &mesh.normals {
            let len =
                (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-5, "法线未归一：{normal:?}");
        }
        assert!(entry.materials.is_empty());
    }

    #[test]
    fn usemtl_splits_parts_and_creates_materials() {
        let dir = scratch_dir("usemtl");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("parts.obj");
        std::fs::write(
            &path,
            "\
v 0 0 0
v 1 0 0
v 0 1 0
v 0 0 1
usemtl hair_a
f 1 2 3
usemtl hair_b
f 1 2 4
",
        )
        .expect("write fixture");
        let entry = import_obj(&path).expect("import parts");
        let mesh = &entry.meshes[0];
        assert_eq!(entry.materials.len(), 2);
        assert_eq!(mesh.material_parts.len(), 2);
        assert_eq!(entry.materials[0].name, "hair_a");
        assert_eq!(entry.materials[1].name, "hair_b");
        assert_eq!(mesh.material_parts[0].material_index, Some(0));
        assert_eq!(mesh.material_parts[1].material_index, Some(1));
        assert_eq!(mesh.material_parts[0].triangle_count, 1);
    }

    #[test]
    fn negative_indices_are_resolved() {
        let dir = scratch_dir("negative");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("neg.obj");
        std::fs::write(
            &path,
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nf -3/-3 -2/-2 -1/-1\n",
        )
        .expect("write fixture");
        let entry = import_obj(&path).expect("import negative");
        assert_eq!(entry.meshes[0].triangle_count(), 1);
        assert_eq!(entry.meshes[0].positions.len(), 3);
    }

    #[test]
    fn empty_obj_is_rejected_with_reason() {
        let dir = scratch_dir("empty");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("empty.obj");
        std::fs::write(&path, "# nothing here\n").expect("write fixture");
        let error = import_obj(&path).expect_err("空 OBJ 必须报错");
        assert!(error.to_string().contains("OBJ"), "{error}");
    }
}
