//! Wavefront OBJ → AIR（只导入，不导出）。
//!
//! OBJ 是最简单的一类交换格式：纯文本，只有几何与材质引用，没有骨骼、蒙皮、
//! 动画，也没有单位/轴系声明。所以这里是一条直译链：
//!
//! - `o` / `g` 决定网格边界（一个对象 = 一个 `AirMesh` + 一个节点）；
//! - `usemtl` 决定 `material_parts` 的分段，与 glTF 的 primitive、FBX 的材质槽
//!   在下游是同一种东西（`parts::split_by_parts` 会继续按部件拆开）；
//! - `f` 的角点按 `(v, vt, vn)` 三元组去重：UV 接缝与硬边处必须拆顶点，与 FBX
//!   导入同一口径；
//! - UV：OBJ 的 `vt` 原点在左下、AIR 要左上，导入期统一 `v' = 1 - v`；
//! - 法线：有 `vn` 就用；整块没有时按面法线（面积加权）平滑兜底，并在 issues 里说明；
//! - 材质：读 `mtllib` 指向的 .mtl（`Kd` / `Ke` / `Ns` / `Pr` / `Pm` + `map_*`），
//!   贴图字节经 `fetch` 读进来随 AIR 内嵌——与 FBX / glTF 的外部贴图交付方式一致。
//!
//! 不做的事：不导入平滑组（`s`）、不生成切线、不做单位换算（OBJ 没有单位声明）、
//! 不猜轴系（统一按 +Y 向上，`source.native_up_axis` 如实写 `+Y`）。

use std::collections::{HashMap, HashSet};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use crate::air::*;
use crate::util;

/// 一个 OBJ 对象（`o` / `g`）在解析期的原始数据：按 `usemtl` 分段保存角点。
#[derive(Debug, Default)]
struct ObjObject {
    name: String,
    sections: Vec<Section>,
    /// 该对象引用到的位置下标（源顶点数统计用）。
    used_positions: HashSet<usize>,
    /// 源文件里的面数（多边形数，不是三角形数）。
    polygon_count: u32,
    /// 角点解析失败 / 不足三个角点的面数。
    bad_faces: u32,
}

#[derive(Debug, Default)]
struct Section {
    material: Option<String>,
    /// 已三角化的角点，三个一组。
    corners: Vec<Corner>,
}

/// OBJ 面里的一个角点：`v` / `v/vt` / `v//vn` / `v/vt/vn`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Corner {
    position: usize,
    uv: Option<usize>,
    normal: Option<usize>,
}

/// 一份 .mtl 里的材质定义（解析期的中间形态）。
#[derive(Debug, Clone)]
struct MtlMaterial {
    name: String,
    base_color: [f32; 4],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    /// `(AIR 槽位, 已解析成工作区相对路径的贴图路径)`。
    maps: Vec<(&'static str, String)>,
    /// 是否已经由 `Pr` 显式给了粗糙度（否则才用 `Ns` 反推）。
    has_roughness: bool,
}

impl MtlMaterial {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.8,
            emissive: [0.0, 0.0, 0.0],
            maps: Vec::new(),
            has_roughness: false,
        }
    }
}

/// 一条 OBJ 导入的入口。
///
/// `hint` 是源资产在工作区内的相对路径（`mtllib` / `map_*` 按它的目录解析）；
/// `fetch` 与 FBX / glTF 相同：插件侧经宿主 `host/fs.read`、视口侧直接读盘、
/// 离线工具可以传 `&mut |_| None`（此时外部贴图只留元数据）。
pub fn import(
    doc: &mut AirDoc,
    bytes: &[u8],
    hint: &str,
    embed_textures: bool,
    fetch: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    doc.source.bytes = bytes.len() as u64;
    doc.source.container = "obj".to_string();
    // OBJ 没有单位与轴系声明：按最常见的约定导入，并把这句写进 issues，
    // 免得「模型躺倒」被当成导入 bug 排查。
    doc.source.native_up_axis = Some("+Y".to_string());
    doc.source.native_unit_meters = Some(1.0);
    doc.note("OBJ 不带单位与轴系声明：按 1 单位 = 1 米、+Y 向上导入；Z-up 资产请在导出前转轴");

    // 视口传进来的 `hint` 是 `to_string_lossy()` 的原生路径（Windows 上是反斜杠），
    // 而 `mtllib` / `map_*` 的拼接按正斜杠切目录，这里统一一次。
    let hint = hint.replace('\\', "/");
    let dir = parent_dir(&hint);
    let default_name = {
        let stem = util::stem(&hint);
        if stem.is_empty() {
            "mesh".to_string()
        } else {
            stem
        }
    };

    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut mtllibs: Vec<String> = Vec::new();
    let mut objects: Vec<ObjObject> = Vec::new();
    // `usemtl` 是全局状态：切对象不会把它重置（OBJ 规范如此）。
    let mut current_material: Option<String> = None;
    // 出现过 `o` 之后，`g` 不再另起对象（同一个对象里的分组不是新对象）。
    let mut has_object_decl = false;

    for (line_no, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = split_key(line) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "v" => {
                if let Some(value) = parse_floats(rest, 3) {
                    positions.push([value[0], value[1], value[2]]);
                }
            }
            "vt" => {
                if let Some(value) = parse_floats(rest, 2) {
                    uvs.push([value[0], value[1]]);
                }
            }
            "vn" => {
                if let Some(value) = parse_floats(rest, 3) {
                    normals.push([value[0], value[1], value[2]]);
                }
            }
            "o" | "g" => {
                let name = rest.trim();
                // `o` 与 `g` 的分工：优先 `o`；只有整个文件都没写 `o` 时才用 `g`
                // 当对象名（3ds Max 那类导出器）。
                if key.eq_ignore_ascii_case("o") {
                    has_object_decl = true;
                    objects.push(ObjObject {
                        name: if name.is_empty() {
                            format!("object{}", objects.len() + 1)
                        } else {
                            name.to_string()
                        },
                        ..Default::default()
                    });
                } else if !has_object_decl {
                    // 同一个 `g` 连续出现（或空名字）不重复建对象。
                    if objects.last().map(|o| o.name.as_str()) != Some(name) {
                        objects.push(ObjObject {
                            name: if name.is_empty() {
                                default_name.clone()
                            } else {
                                name.to_string()
                            },
                            ..Default::default()
                        });
                    }
                }
            }
            "usemtl" => {
                let name = rest.trim();
                current_material = if name.is_empty() {
                    None
                } else {
                    Some(name.to_string())
                };
            }
            "mtllib" => push_mtllibs(rest.trim(), &mut mtllibs),
            "f" => {
                let object = current_object(&mut objects, &default_name);
                // 材质段：相邻同材质共用一个段，`usemtl` 切换时新开一段。
                // 第一个面之前没写过 `usemtl` 的，就是一段无材质几何。
                let needs_section = match object.sections.last() {
                    Some(section) => section.material.as_deref() != current_material.as_deref(),
                    None => true,
                };
                if needs_section {
                    object.sections.push(Section {
                        material: current_material.clone(),
                        corners: Vec::new(),
                    });
                }
                let corners = parse_face(rest, positions.len(), uvs.len(), normals.len());
                match corners {
                    Some(corners) if corners.len() >= 3 => {
                        // 多边形按扇形切三角：0,1,2 / 0,2,3 …（与 FBX 的扇形切分同口径）。
                        let section = object.sections.last_mut().expect("上面刚保证存在");
                        for i in 1..corners.len() - 1 {
                            section
                                .corners
                                .extend([corners[0], corners[i], corners[i + 1]]);
                        }
                        for corner in corners {
                            object.used_positions.insert(corner.position);
                        }
                        object.polygon_count += 1;
                    }
                    Some(_) => {
                        object.bad_faces += 1;
                        if object.bad_faces == 1 {
                            doc.note(format!(
                                "OBJ 第 {} 行的面不足三个角点，已跳过（后续同类面不再逐条报）",
                                line_no + 1
                            ));
                        }
                    }
                    None => {
                        object.bad_faces += 1;
                        if object.bad_faces == 1 {
                            doc.note(format!(
                                "OBJ 第 {} 行的面索引无法解析，已跳过（后续同类面不再逐条报）",
                                line_no + 1
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // ---- 材质库 ----
    let mut mtl_materials: Vec<MtlMaterial> = Vec::new();
    for lib in &mtllibs {
        let resolved = join_path(&dir, lib);
        let Some(bytes) = fetch(&resolved) else {
            doc.note(format!(
                "材质库 `{resolved}` 无法读取（不在工作区、或已被删除），材质按默认白色导入"
            ));
            continue;
        };
        let lib_dir = parent_dir(&resolved);
        parse_mtl(
            &String::from_utf8_lossy(&bytes),
            &lib_dir,
            &mut mtl_materials,
        );
    }

    // ---- 材质与贴图 ----
    let mut material_index_of: HashMap<String, u32> = HashMap::new();
    let mut texture_cache: HashMap<(String, &'static str), Option<u32>> = HashMap::new();
    for mtl in &mtl_materials {
        if material_index_of.contains_key(&mtl.name) {
            continue;
        }
        let index = doc.materials.len() as u32;
        let mut material = AirMaterial {
            index,
            name: mtl.name.clone(),
            base_color: mtl.base_color,
            metallic: mtl.metallic.clamp(0.0, 1.0),
            roughness: mtl.roughness.clamp(0.0, 1.0),
            emissive_factor: mtl.emissive,
            // `AirMaterial::default()` 是 0，serde 的缺省才是 1：这里显式给 1，
            // 否则法线/遮蔽贴图会被乘成 0（看上去就是「贴图没生效」）。
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            ..Default::default()
        };
        for (slot, path) in &mtl.maps {
            let Some(tex) =
                load_texture(doc, &mut texture_cache, slot, path, embed_textures, fetch)
            else {
                continue;
            };
            match *slot {
                slot::BASE_COLOR => material.base_color_texture = Some(tex),
                slot::NORMAL => material.normal_texture = Some(tex),
                slot::METALLIC => material.metallic_texture = Some(tex),
                slot::ROUGHNESS => material.roughness_texture = Some(tex),
                slot::OCCLUSION => material.occlusion_texture = Some(tex),
                slot::EMISSIVE => {
                    material.emissive_texture = Some(tex);
                    // 自发光贴图不把 factor 抬起来的话乘出来还是黑（与 glTF 侧同口径）。
                    if material.emissive_factor.iter().all(|value| *value <= 0.0) {
                        material.emissive_factor = [1.0, 1.0, 1.0];
                    }
                }
                _ => {}
            }
        }
        doc.materials.push(material);
        material_index_of.insert(mtl.name.clone(), index);
    }

    // `usemtl` 引用了 .mtl 里没有的名字：补一份默认材质并说明，别让整块几何
    // 因为「材质找不到」而丢掉颜色/被拆成无材质段。
    let mut unknown_materials: Vec<String> = Vec::new();
    for object in &objects {
        for section in &object.sections {
            let Some(name) = &section.material else {
                continue;
            };
            if material_index_of.contains_key(name) || unknown_materials.contains(name) {
                continue;
            }
            unknown_materials.push(name.clone());
        }
    }
    for name in unknown_materials {
        let index = doc.materials.len() as u32;
        doc.materials.push(AirMaterial {
            index,
            name: name.clone(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            roughness: 0.8,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            ..Default::default()
        });
        material_index_of.insert(name.clone(), index);
        doc.note(format!(
            "材质 `{name}`（usemtl）在 mtllib 里没有定义，已按默认材质导入"
        ));
    }

    // ---- 网格与节点 ----
    for object in &objects {
        if object.polygon_count == 0 {
            continue;
        }
        let Some(mesh) = build_mesh(object, &positions, &uvs, &normals, &material_index_of, doc)
        else {
            continue;
        };
        let mesh_index = doc.meshes.len() as u32;
        let node_index = doc.nodes.len() as u32;
        doc.nodes.push(AirNode {
            index: node_index,
            name: object.name.clone(),
            path: object.name.clone(),
            parent: None,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: Some(mesh_index),
            skin: None,
        });
        doc.meshes.push(mesh);
    }

    if doc.meshes.is_empty() {
        doc.note("OBJ 里没有可用的面数据（只找到顶点/法线/UV 或空文件）");
    }

    // 收尾（统计 + 校验）由公共入口统一执行，这里不重复 `finalize`。
    Ok(())
}

/// 当前应写入的对象：没有就按文件名建一个（OBJ 允许整个文件不写 `o`/`g`）。
fn current_object<'a>(objects: &'a mut Vec<ObjObject>, default_name: &str) -> &'a mut ObjObject {
    if objects.is_empty() {
        objects.push(ObjObject {
            name: default_name.to_string(),
            ..Default::default()
        });
    }
    objects.last_mut().expect("上面刚保证非空")
}

/// 把一行拆成 `(关键字, 其余文本)`；空行与注释已被调用方过滤。
fn split_key(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.splitn(2, char::is_whitespace);
    let key = parts.next()?;
    if key.is_empty() {
        return None;
    }
    Some((key, parts.next().unwrap_or("")))
}

/// 解析至少 `count` 个浮点（多余分量忽略：`v x y z w` 的 w、`vt u v w` 的 w）。
fn parse_floats(text: &str, count: usize) -> Option<Vec<f32>> {
    let values: Vec<f32> = text
        .split_whitespace()
        .take(count)
        .filter_map(|token| token.parse::<f32>().ok())
        .collect();
    (values.len() == count).then_some(values)
}

/// `mtllib` 允许一行列多个文件（`mtllib a.mtl b.mtl`），按空白分词。
///
/// 文件名带空格的情况只能靠「整行是一个存在的文件」来救，而那需要在读盘失败后
/// 再回退，收益不抵复杂度——OBJ 导出器基本不写带空格的材质库名。
fn push_mtllibs(rest: &str, out: &mut Vec<String>) {
    for token in rest.split_whitespace() {
        out.push(token.to_string());
    }
}

/// 解析一个面行里的全部角点；任何一段索引坏掉就整面丢弃（宁可少一个面，
/// 也不要把索引错位到别的顶点上）。
fn parse_face(
    rest: &str,
    position_count: usize,
    uv_count: usize,
    normal_count: usize,
) -> Option<Vec<Corner>> {
    let mut corners = Vec::new();
    for token in rest.split_whitespace() {
        let mut fields = token.split('/');
        let position = resolve_index(fields.next()?, position_count)?;
        let uv = match fields.next() {
            Some(raw) if !raw.is_empty() => Some(resolve_index(raw, uv_count)?),
            _ => None,
        };
        let normal = match fields.next() {
            Some(raw) if !raw.is_empty() => Some(resolve_index(raw, normal_count)?),
            _ => None,
        };
        corners.push(Corner {
            position,
            uv,
            normal,
        });
    }
    (!corners.is_empty()).then_some(corners)
}

/// OBJ 索引：正数从 1 开始，负数相对「当前已读入的数量」（`-1` 是最后一个）。
fn resolve_index(raw: &str, count: usize) -> Option<usize> {
    let index: i64 = raw.trim().parse().ok()?;
    if index > 0 {
        let index = index as usize - 1;
        (index < count).then_some(index)
    } else if index < 0 {
        let index = count as i64 + index;
        (index >= 0).then_some(index as usize)
    } else {
        // 0 不是合法 OBJ 索引。
        None
    }
}

/// 把一个对象的角点摊成 `AirMesh`：按 `(v, vt, vn)` 去重、按材质段切三角区段。
fn build_mesh(
    object: &ObjObject,
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    normals: &[[f32; 3]],
    material_index_of: &HashMap<String, u32>,
    doc: &mut AirDoc,
) -> Option<AirMesh> {
    let mut mesh = AirMesh {
        name: object.name.clone(),
        node: object.name.clone(),
        aabb_min: [f32::INFINITY; 3],
        aabb_max: [f32::NEG_INFINITY; 3],
        ..Default::default()
    };
    let mut dedupe: HashMap<Corner, u32> = HashMap::new();
    let mut missing_uv = 0usize;
    let mut has_uv = false;

    for section in &object.sections {
        if section.corners.is_empty() {
            continue;
        }
        let triangle_offset = (mesh.indices.len() / 3) as u32;
        for corner in &section.corners {
            let index = match dedupe.get(corner) {
                Some(&index) => index,
                None => {
                    let index = mesh.positions.len() as u32;
                    let position = positions.get(corner.position).copied().unwrap_or([0.0; 3]);
                    for axis in 0..3 {
                        mesh.aabb_min[axis] = mesh.aabb_min[axis].min(position[axis]);
                        mesh.aabb_max[axis] = mesh.aabb_max[axis].max(position[axis]);
                    }
                    mesh.positions.push(position);
                    mesh.normals.push(
                        corner
                            .normal
                            .and_then(|normal| normals.get(normal).copied())
                            .unwrap_or([0.0; 3]),
                    );
                    match corner.uv.and_then(|uv| uvs.get(uv).copied()) {
                        Some([u, v]) => {
                            // OBJ 的 UV 原点在左下，AIR 在左上。
                            mesh.uvs.push([u, 1.0 - v]);
                            has_uv = true;
                        }
                        None => {
                            mesh.uvs.push([0.0, 0.0]);
                            missing_uv += 1;
                        }
                    }
                    dedupe.insert(*corner, index);
                    index
                }
            };
            mesh.indices.push(index);
        }
        let triangle_count = (mesh.indices.len() / 3) as u32 - triangle_offset;
        let (material, material_name) = match &section.material {
            Some(name) => (material_index_of.get(name).copied(), name.clone()),
            None => (None, String::new()),
        };
        mesh.material_parts.push(MaterialPart {
            material,
            material_name,
            triangle_offset,
            triangle_count,
        });
    }

    if mesh.indices.is_empty() || mesh.positions.is_empty() {
        return None;
    }
    if !mesh.aabb_min.iter().all(|value| value.is_finite()) {
        mesh.aabb_min = [0.0; 3];
        mesh.aabb_max = [0.0; 3];
    }
    mesh.source_vertex_count = object.used_positions.len() as u32;
    mesh.source_face_count = object.polygon_count;
    mesh.source_triangle_count = (mesh.indices.len() / 3) as u32;

    let generated = fill_missing_normals(&mut mesh);
    if generated > 0 {
        doc.note(format!(
            "网格 `{}` 有 {generated} 个顶点没有 vn 法线，已按面法线（面积加权）平滑生成",
            mesh.name
        ));
    }
    if !has_uv {
        doc.note(format!(
            "网格 `{}` 没有 vt 纹理坐标：贴上贴图也只会采样到一个纹素",
            mesh.name
        ));
    } else if missing_uv > 0 {
        doc.note(format!(
            "网格 `{}` 有 {missing_uv} 个角点没有纹理坐标，已按 (0, 0) 补齐",
            mesh.name
        ));
    }
    Some(mesh)
}

/// 没有 `vn` 的顶点按面法线（面积加权）补：法线缺失会渲染成纯黑面，
/// 平滑兜底至少能看清形状。
fn fill_missing_normals(mesh: &mut AirMesh) -> usize {
    let mut accum = vec![[0.0f32; 3]; mesh.positions.len()];
    for triangle in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [
            mesh.positions[triangle[0] as usize],
            mesh.positions[triangle[1] as usize],
            mesh.positions[triangle[2] as usize],
        ];
        // 不除 2：叉积长度本身就是面积权重，省一次归一化。
        let face = util::cross(
            [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
            [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
        );
        for index in triangle {
            let slot = &mut accum[*index as usize];
            slot[0] += face[0];
            slot[1] += face[1];
            slot[2] += face[2];
        }
    }
    let mut generated = 0usize;
    for (index, normal) in mesh.normals.iter_mut().enumerate() {
        let is_zero =
            normal.iter().all(|value| *value == 0.0) || !normal.iter().all(|v| v.is_finite());
        if is_zero {
            *normal = util::normalize(accum[index], [0.0, 1.0, 0.0]);
            generated += 1;
        } else {
            *normal = util::normalize(*normal, [0.0, 1.0, 0.0]);
        }
    }
    generated
}

/// 读一张贴图并登记进 `doc.textures`；读不到返回 `None`（只记 issue，不阻断导入）。
///
/// 缓存键是 `(路径, 槽位)`：同一张图被基色与法线两个槽引用时，两条元数据
/// 各自保留槽位名（与 FBX 侧同口径），但字节只编码一次。
fn load_texture(
    doc: &mut AirDoc,
    cache: &mut HashMap<(String, &'static str), Option<u32>>,
    slot: &'static str,
    path: &str,
    embed_textures: bool,
    fetch: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> Option<u32> {
    let key = (path.to_string(), slot);
    if let Some(cached) = cache.get(&key) {
        return *cached;
    }
    let Some(data) = fetch(path) else {
        doc.note(format!(
            "外部贴图 `{path}` 无法读取（不在工作区、或已被删除）"
        ));
        cache.insert(key, None);
        return None;
    };
    let (width, height, mime_type) = util::probe_image_size(&data)
        .map(|(width, height, mime)| (Some(width), Some(height), mime.to_string()))
        .unwrap_or((None, None, String::new()));
    let index = doc.textures.len() as u32;
    doc.textures.push(AirTexture {
        index,
        name: path.rsplit('/').next().unwrap_or(path).to_string(),
        slot: slot.to_string(),
        mime_type,
        width,
        height,
        bytes: data.len() as u64,
        // 与 glTF / FBX 一致：外部贴图也标记为 embedded（AIR 是自包含交付）。
        embedded: true,
        data_base64: embed_textures.then(|| BASE64.encode(&data)),
        source_path: Some(path.to_string()),
    });
    cache.insert(key, Some(index));
    Some(index)
}

/// 解析 .mtl 文本。`dir` 是该 .mtl 所在目录（`map_*` 的路径相对它）。
fn parse_mtl(text: &str, dir: &str, out: &mut Vec<MtlMaterial>) {
    let mut current: Option<MtlMaterial> = None;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = split_key(line) else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        match key.as_str() {
            "newmtl" => {
                if let Some(done) = current.take() {
                    out.push(done);
                }
                let name = rest.trim();
                current = Some(MtlMaterial::new(if name.is_empty() {
                    "material"
                } else {
                    name
                }));
            }
            "kd" => {
                if let (Some(material), Some(values)) = (current.as_mut(), parse_floats(rest, 3)) {
                    let alpha = material.base_color[3];
                    material.base_color = [
                        srgb_to_linear(values[0]),
                        srgb_to_linear(values[1]),
                        srgb_to_linear(values[2]),
                        alpha,
                    ];
                }
            }
            "ke" => {
                if let (Some(material), Some(values)) = (current.as_mut(), parse_floats(rest, 3)) {
                    material.emissive = [
                        srgb_to_linear(values[0]),
                        srgb_to_linear(values[1]),
                        srgb_to_linear(values[2]),
                    ];
                }
            }
            // Ns 是 Phong 镜面指数：`sqrt(2 / (Ns + 2))` 是常用的粗糙度反推。
            "ns" => {
                if let (Some(material), Some(values)) = (current.as_mut(), parse_floats(rest, 1)) {
                    if !material.has_roughness && values[0] > 0.0 {
                        material.roughness = (2.0 / (values[0] + 2.0)).sqrt().clamp(0.02, 1.0);
                    }
                }
            }
            // Blender 的 OBJ 导出器写 Pr / Pm（PBR 粗糙度 / 金属度），优先于 Ns。
            "pr" => {
                if let (Some(material), Some(values)) = (current.as_mut(), parse_floats(rest, 1)) {
                    material.roughness = values[0];
                    material.has_roughness = true;
                }
            }
            "pm" => {
                if let (Some(material), Some(values)) = (current.as_mut(), parse_floats(rest, 1)) {
                    material.metallic = values[0];
                }
            }
            "d" => {
                if let Some(material) = current.as_mut() {
                    if let Some(value) = last_float(rest) {
                        material.base_color[3] = value;
                    }
                }
            }
            // `Tr` 是透明度的旧写法：alpha = 1 - Tr。
            "tr" => {
                if let Some(material) = current.as_mut() {
                    if let Some(value) = last_float(rest) {
                        material.base_color[3] = 1.0 - value;
                    }
                }
            }
            "map_kd" => push_map(&mut current, rest, dir, slot::BASE_COLOR),
            "map_ka" => push_map(&mut current, rest, dir, slot::OCCLUSION),
            "map_ke" => push_map(&mut current, rest, dir, slot::EMISSIVE),
            "map_pr" => push_map(&mut current, rest, dir, slot::ROUGHNESS),
            "map_pm" => push_map(&mut current, rest, dir, slot::METALLIC),
            "map_bump" | "bump" | "map_norm" | "norm" => {
                push_map(&mut current, rest, dir, slot::NORMAL)
            }
            _ => {}
        }
    }
    if let Some(done) = current.take() {
        out.push(done);
    }
}

/// `map_*` 的取值可能带选项（`-s 1 1 1 tex.png`），取最后一个词当文件名。
fn push_map(material: &mut Option<MtlMaterial>, rest: &str, dir: &str, slot: &'static str) {
    let Some(material) = material.as_mut() else {
        return;
    };
    let Some(token) = rest.split_whitespace().last() else {
        return;
    };
    if token.is_empty() {
        return;
    }
    let path = join_path(dir, token);
    material.maps.push((slot, path));
}

/// 行内最后一个能解析成浮点的词（`d 0.5` / `Tr 0.3`；`d -halo 0.5` 也能取到值）。
fn last_float(rest: &str) -> Option<f32> {
    rest.split_whitespace()
        .filter_map(|token| token.parse::<f32>().ok())
        .last()
}

/// sRGB → 线性。MTL 的 `Kd` / `Ke` 是显示空间颜色，AIR 要线性空间。
fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// 工作区相对路径拼目录：`rel` 是绝对路径（含盘符或前导 `/`）时原样返回。
fn join_path(dir: &str, rel: &str) -> String {
    let rel = rel.replace('\\', "/");
    let trimmed = rel.trim_start_matches("./");
    if trimmed.is_empty() {
        return dir.to_string();
    }
    let is_absolute =
        trimmed.starts_with('/') || trimmed.get(1..2).map(|colon| colon == ":").unwrap_or(false);
    if is_absolute || dir.is_empty() {
        trimmed.to_string()
    } else {
        format!("{dir}/{trimmed}")
    }
}

fn parent_dir(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 最小 OBJ：一个四边形 + 两个三角面 + UV + 法线 + 材质 + 外部贴图。
    const QUAD_OBJ: &str = "\
# 最小 OBJ 夹具
mtllib quad.mtl
o Quad
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
vn 0 0 1
usemtl Red
f 1/1/1 2/2/1 3/3/1 4/4/1
";

    const QUAD_MTL: &str = "\
newmtl Red
Kd 0.5 0.25 0.125
Ke 0.1 0.2 0.3
Ns 96
map_Kd quad_color.png
map_Bump -s 1 1 1 quad_normal.png
";

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    fn import_quad(embed: bool) -> AirDoc {
        let mut doc = AirDoc::new("obj", "models/quad.obj");
        let mut fetch = |path: &str| -> Option<Vec<u8>> {
            match path {
                "models/quad.mtl" => Some(QUAD_MTL.as_bytes().to_vec()),
                "models/quad_color.png" => Some(png(2, 2)),
                "models/quad_normal.png" => Some(png(2, 2)),
                _ => None,
            }
        };
        import(
            &mut doc,
            QUAD_OBJ.as_bytes(),
            "models/quad.obj",
            embed,
            &mut fetch,
        )
        .expect("导入最小 OBJ");
        doc.finalize();
        doc
    }

    #[test]
    fn quad_is_triangulated_and_uv_flipped() {
        let doc = import_quad(true);
        assert_eq!(doc.meshes.len(), 1);
        let mesh = &doc.meshes[0];
        assert_eq!(mesh.positions.len(), 4, "四边形按角点去重后应是 4 个顶点");
        assert_eq!(mesh.indices.len(), 6, "四边形必须切成 2 个三角形");
        assert_eq!(mesh.source_face_count, 1, "源面数是多边形数而不是三角形数");
        assert_eq!(mesh.source_triangle_count, 2);
        // UV 原点从左下翻到左上：源 vt (0,0) → (0,1)。
        assert_eq!(mesh.uvs[0], [0.0, 1.0]);
        assert_eq!(mesh.uvs[2], [1.0, 0.0]);
        // 法线是 vn 原样（已归一化）。
        assert_eq!(mesh.normals[0], [0.0, 0.0, 1.0]);
        assert_eq!(doc.nodes.len(), 1);
        assert_eq!(doc.nodes[0].name, "Quad");
        assert_eq!(doc.nodes[0].mesh, Some(0));
        assert!(doc.errors.is_empty(), "不该有阻断级问题：{:?}", doc.errors);
    }

    #[test]
    fn material_and_textures_come_from_mtl() {
        let doc = import_quad(true);
        assert_eq!(doc.materials.len(), 1);
        let material = &doc.materials[0];
        assert_eq!(material.name, "Red");
        // Kd 按 sRGB → 线性转换。
        assert!(
            (material.base_color[0] - 0.2140).abs() < 1e-3,
            "Kd R = {}",
            material.base_color[0]
        );
        assert!(material.base_color_texture.is_some(), "map_Kd 应落到基色槽");
        assert!(material.normal_texture.is_some(), "map_Bump 应落到法线槽");
        assert!(
            (material.roughness - 0.1429).abs() < 0.01,
            "Ns 96 反推的粗糙度 = {}",
            material.roughness
        );
        assert_eq!(doc.textures.len(), 2);
        assert!(doc.textures.iter().all(|texture| texture.embedded));
        assert!(doc
            .textures
            .iter()
            .all(|texture| texture.data_base64.is_some()));
        assert_eq!(doc.textures[0].width, Some(2));
        assert_eq!(doc.textures[0].mime_type, "image/png");
    }

    #[test]
    fn embed_textures_false_keeps_metadata_only() {
        let doc = import_quad(false);
        assert_eq!(doc.textures.len(), 2);
        assert!(doc
            .textures
            .iter()
            .all(|texture| texture.data_base64.is_none()));
        assert!(doc.textures.iter().all(|texture| texture.bytes > 0));
    }

    #[test]
    fn negative_indices_and_polygons_are_supported() {
        let obj = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
f -4 -3 -2 -1
";
        let mut doc = AirDoc::new("obj", "poly.obj");
        import(&mut doc, obj.as_bytes(), "poly.obj", false, &mut |_| None).expect("导入");
        doc.finalize();
        assert_eq!(doc.meshes.len(), 1);
        assert_eq!(doc.meshes[0].indices, vec![0, 1, 2, 0, 2, 3]);
        // 没有 vn：法线必须被补成非零单位向量。
        assert!(doc.meshes[0].normals.iter().all(|n| {
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            (length - 1.0).abs() < 1e-4
        }));
        assert!(
            doc.issues.iter().any(|issue| issue.contains("vn")),
            "补法线要写进 issues"
        );
    }

    #[test]
    fn objects_and_material_sections_become_meshes_and_parts() {
        let obj = "\
mtllib a.mtl
o Body
v 0 0 0
v 1 0 0
v 0 1 0
v 1 1 0
usemtl Skin
f 1 2 3
usemtl Cloth
f 2 4 3
o Prop
v 2 0 0
v 3 0 0
v 2 1 0
usemtl Skin
f 5 6 7
";
        let mtl = "newmtl Skin\nKd 1 1 1\nnewmtl Cloth\nKd 0 0 1\n";
        let mut doc = AirDoc::new("obj", "scene.obj");
        let mut fetch =
            |path: &str| -> Option<Vec<u8>> { (path == "a.mtl").then(|| mtl.as_bytes().to_vec()) };
        import(&mut doc, obj.as_bytes(), "scene.obj", false, &mut fetch).expect("导入");
        doc.finalize();
        assert_eq!(doc.meshes.len(), 2);
        assert_eq!(doc.nodes.len(), 2);
        // 第一个对象按 usemtl 拆成两段材质。
        assert_eq!(doc.meshes[0].material_parts.len(), 2);
        assert_eq!(doc.meshes[0].material_parts[0].material_name, "Skin");
        assert_eq!(doc.meshes[0].material_parts[1].material_name, "Cloth");
        assert_eq!(doc.meshes[0].material_parts[1].triangle_offset, 1);
        assert_eq!(doc.nodes[1].name, "Prop");
        assert!(doc.errors.is_empty(), "{:?}", doc.errors);
    }

    #[test]
    fn missing_mtl_reports_issue_and_keeps_geometry() {
        let obj = "usemtl Ghost\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        let mut doc = AirDoc::new("obj", "ghost.obj");
        import(&mut doc, obj.as_bytes(), "ghost.obj", false, &mut |_| None).expect("导入");
        doc.finalize();
        assert_eq!(doc.meshes.len(), 1);
        assert_eq!(doc.materials.len(), 1);
        assert_eq!(doc.materials[0].name, "Ghost");
        assert!(doc.issues.iter().any(|issue| issue.contains("Ghost")));
        assert!(doc.errors.is_empty(), "{:?}", doc.errors);
    }

    #[test]
    fn group_names_are_used_when_no_object_declaration_exists() {
        let obj = "\
g Chair
v 0 0 0
v 1 0 0
v 0 1 0
f 1 2 3
";
        let mut doc = AirDoc::new("obj", "chair.obj");
        import(&mut doc, obj.as_bytes(), "chair.obj", false, &mut |_| None).expect("导入");
        assert_eq!(doc.nodes[0].name, "Chair");
    }

    #[test]
    fn windows_style_hint_resolves_mtl_next_to_the_asset() {
        // 视口传进来的是 `to_string_lossy()` 的原生路径（反斜杠），拼接必须按正斜杠走，
        // 否则 `parent_dir` 切不出目录、`mtllib` 会被当成当前目录下的文件。
        let mut doc = AirDoc::new("obj", r"models\quad.obj");
        let mut seen: Vec<String> = Vec::new();
        let mut fetch = |path: &str| -> Option<Vec<u8>> {
            seen.push(path.to_string());
            (path == "models/quad.mtl").then(|| QUAD_MTL.as_bytes().to_vec())
        };
        import(
            &mut doc,
            QUAD_OBJ.as_bytes(),
            r"models\quad.obj",
            false,
            &mut fetch,
        )
        .expect("导入最小 OBJ");
        assert_eq!(seen.first().map(String::as_str), Some("models/quad.mtl"));
        assert_eq!(doc.materials.len(), 1);
        assert_eq!(doc.materials[0].name, "Red");
    }

    #[test]
    fn obj_without_faces_is_reported_not_fatal() {
        let obj = "v 0 0 0\nv 1 0 0\n";
        let mut doc = AirDoc::new("obj", "empty.obj");
        import(&mut doc, obj.as_bytes(), "empty.obj", false, &mut |_| None).expect("导入");
        doc.finalize();
        assert!(doc.meshes.is_empty());
        assert!(doc.issues.iter().any(|issue| issue.contains("面数据")));
    }
}
