//! AIR → FBX 7.4 ASCII 导出。
//!
//! 口径与 [`crate::fbx`] 导入互为逆过程：
//! - 文件声明 +Y up、+Z front、右手系、`UnitScaleFactor = 100`（1 单位 = 1 米），
//!   与 AIR 的右手续 / 米制一致，因此顶点、位移、缩放**不做数值换算**；
//! - FBX 的 UV 原点在左下，写盘时统一 `v' = 1 - v`（导入端同样翻转一次）；
//! - 节点 TRS 写 `Lcl Translation` / `Lcl Rotation`（XYZ 欧拉角，度）/ `Lcl Scaling`，
//!   三角形绕序保持 CCW（FBX 每面最后一个索引取反存负值）；
//! - 骨架写成 `Deformer: Skin` + 每关节一个 `Cluster`，`TransformLink` 写成
//!   `node_world × inverse(IBM)`，保证回读得到的 `inverseBindMatrices` 与 AIR 一致；
//! - 贴图以 `Video.Content` 内嵌（ASCII 的 base64 写法），导出文件自包含；
//! - TRS 动画写成 `AnimationStack → AnimationLayer → AnimationCurveNode → AnimationCurve`；
//!   FBX 没有 morph target / `KHR_animation_pointer` 的等价表达，这两类不会写进 FBX
//!   （通过 [`EncodeOutput::warnings`] 明确告知调用方）。
//!
//! 写出前会用自己的 FBX 导入器回读校验（[`verify`]），结构或抽样顶点对不上就报错。

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::air::*;
use crate::util;

/// 写出结果：字节与「哪些 AIR 特性没有写进 FBX」的提示。
pub struct EncodeOutput {
    pub bytes: Vec<u8>,
    pub warnings: Vec<String>,
}

/// 把 AIR 文档编码成 FBX 7.4 ASCII 字节。
pub fn encode_fbx(doc: &AirDoc) -> Result<Vec<u8>, String> {
    Ok(encode(doc)?.bytes)
}

/// 把 AIR 文档编码成 FBX，并返回降级提示。
pub fn encode(doc: &AirDoc) -> Result<EncodeOutput, String> {
    let (text, warnings) = build(doc)?;
    let bytes = text.into_bytes();
    verify(doc, &bytes)?;
    Ok(EncodeOutput { bytes, warnings })
}

const KTIME_PER_SECOND: f64 = 46_186_158_000.0;
const RENDER_FPS: f64 = 30.0;

struct Alloc {
    next: u64,
}

impl Alloc {
    fn new() -> Self {
        Self { next: 1_000_000 }
    }
    fn take(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }
}

/// ASCII FBX 字符串：去掉控制字符与引号，避免破坏语法。
fn esc(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| match c {
            '"' => '\'',
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    cleaned.trim().to_string()
}

fn n32(value: f32) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let value = if value == 0.0 { 0.0 } else { value };
    let mut s = format!("{value:.6}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".to_string();
    }
    s
}

fn n64(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let value = if value == 0.0 { 0.0 } else { value };
    let mut s = format!("{value:.6}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".to_string();
    }
    s
}

fn write_prop(out: &mut String, indent: &str, name: &str, kind: &str, flags: &str, values: &[f64]) {
    let _ = write!(
        out,
        "{indent}P: \"{}\", \"{kind}\", \"\", \"{flags}\"",
        esc(name)
    );
    for value in values {
        out.push(',');
        out.push_str(&n64(*value));
    }
    out.push('\n');
}

fn write_f32_array(out: &mut String, indent: &str, key: &str, values: &[f32]) {
    if values.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}{key}: *{} {{", values.len());
    let _ = write!(out, "{indent}\ta: ");
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&n32(*value));
    }
    out.push('\n');
    let _ = writeln!(out, "{indent}}}");
}

fn write_i64_array(out: &mut String, indent: &str, key: &str, values: &[i64]) {
    if values.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}{key}: *{} {{", values.len());
    let _ = write!(out, "{indent}\ta: ");
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{value}");
    }
    out.push('\n');
    let _ = writeln!(out, "{indent}}}");
}

fn write_i32_array(out: &mut String, indent: &str, key: &str, values: &[i32]) {
    if values.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}{key}: *{} {{", values.len());
    let _ = write!(out, "{indent}\ta: ");
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{value}");
    }
    out.push('\n');
    let _ = writeln!(out, "{indent}}}");
}

/// 从四元数拆出 FBX `Lcl Rotation` 的 XYZ 欧拉角（度）。
///
/// 公式与 ufbx 的 `ufbx_quat_to_euler(..., UFBX_ROTATION_ORDER_XYZ)` 一一对应，
/// 与 FBX SDK 的默认旋转顺序一致；回读时会还原成同一个四元数。
fn quat_to_euler_xyz(q: [f32; 4]) -> [f32; 3] {
    let q = util::normalize_quat(q);
    let (qx, qy, qz, qw) = (q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64);
    let eps = 0.999_999_9f64;
    let t = 2.0 * (qw * qy - qx * qz);
    let (vx, vy, vz);
    if t.abs() < eps {
        vy = t.asin();
        vz = (2.0 * (qw * qz + qx * qy)).atan2(2.0 * (qw * qw + qx * qx) - 1.0);
        vx = -(-2.0 * (qw * qx + qy * qz)).atan2(2.0 * (qw * qw + qz * qz) - 1.0);
    } else {
        vy = if t.is_sign_negative() {
            -std::f64::consts::FRAC_PI_2
        } else {
            std::f64::consts::FRAC_PI_2
        };
        vz = (-2.0 * t * (qw * qx - qy * qz)).atan2(t * (2.0 * qw * qy + 2.0 * qx * qz));
        vx = 0.0;
    }
    [
        (vx.to_degrees()) as f32,
        (vy.to_degrees()) as f32,
        (vz.to_degrees()) as f32,
    ]
}

fn unwrap_euler(current: [f32; 3], previous: Option<[f32; 3]>) -> [f32; 3] {
    let Some(prev) = previous else {
        return current;
    };
    let mut out = current;
    for axis in 0..3 {
        let mut value = current[axis];
        while value - prev[axis] > 180.0 {
            value -= 360.0;
        }
        while value - prev[axis] < -180.0 {
            value += 360.0;
        }
        out[axis] = value;
    }
    out
}

fn local_matrix(node: &AirNode) -> [f32; 16] {
    let q = util::normalize_quat(node.rotation);
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let [sx, sy, sz] = node.scale;
    let [tx, ty, tz] = node.position;
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        0.0,
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        0.0,
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
        0.0,
        tx,
        ty,
        tz,
        1.0,
    ];
    // 列主序：缩放作用在旋转矩阵的三列上
    [
        r[0] * sx,
        r[1] * sx,
        r[2] * sx,
        0.0,
        r[4] * sy,
        r[5] * sy,
        r[6] * sy,
        0.0,
        r[8] * sz,
        r[9] * sz,
        r[10] * sz,
        0.0,
        r[12],
        r[13],
        r[14],
        1.0,
    ]
}

fn compute_worlds(doc: &AirDoc) -> Vec<[f32; 16]> {
    let count = doc.nodes.len();
    let mut cache: Vec<Option<[f32; 16]>> = vec![None; count];
    fn resolve(
        nodes: &[AirNode],
        index: usize,
        cache: &mut Vec<Option<[f32; 16]>>,
        depth: usize,
    ) -> [f32; 16] {
        if index >= nodes.len() || depth > nodes.len() + 1 {
            return util::identity4();
        }
        if let Some(value) = cache[index] {
            return value;
        }
        let local = local_matrix(&nodes[index]);
        let world = match nodes[index].parent {
            Some(parent) if (parent as usize) < nodes.len() && parent as usize != index => {
                let parent_world = resolve(nodes, parent as usize, cache, depth + 1);
                util::mat4_mul(&parent_world, &local)
            }
            _ => local,
        };
        cache[index] = Some(world);
        world
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        out.push(resolve(&doc.nodes, index, &mut cache, 0));
    }
    out
}

fn node_name(node: &AirNode, index: usize) -> String {
    if node.name.is_empty() {
        format!("node{index}")
    } else {
        esc(&node.name)
    }
}

fn texture_by_index(doc: &AirDoc, index: u32) -> Option<&AirTexture> {
    doc.textures
        .iter()
        .find(|texture| texture.index == index)
        .or_else(|| doc.textures.get(index as usize))
}

fn texture_filename(texture: &AirTexture) -> String {
    let base = if !texture.name.is_empty() {
        texture.name.clone()
    } else if let Some(source) = &texture.source_path {
        source
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("texture")
            .to_string()
    } else {
        format!("texture_{}", texture.index)
    };
    if base
        .rsplit('.')
        .next()
        .map(|ext| ext.len() <= 4 && ext != base)
        .unwrap_or(false)
        && base.contains('.')
    {
        esc(&base)
    } else {
        let ext = match texture.mime_type.as_str() {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/ktx2" => "ktx2",
            _ => "png",
        };
        esc(&format!("{base}.{ext}"))
    }
}

struct TextureSink<'a> {
    doc: &'a AirDoc,
    alloc: Alloc,
    textures: Vec<String>,
    videos: Vec<String>,
    connections: Vec<String>,
    /// AIR 贴图下标 → (Texture 对象 id, 文件名)
    created: HashMap<u32, (u64, String)>,
    warnings: Vec<String>,
}

impl<'a> TextureSink<'a> {
    fn new(doc: &'a AirDoc) -> Self {
        Self {
            doc,
            alloc: Alloc { next: 9_000_000 },
            textures: Vec::new(),
            videos: Vec::new(),
            connections: Vec::new(),
            created: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    fn ensure(&mut self, texture_index: u32) -> Option<(u64, String)> {
        if let Some(existing) = self.created.get(&texture_index) {
            return Some(existing.clone());
        }
        let texture = texture_by_index(self.doc, texture_index)?;
        let encoded = texture.data_base64.as_deref();
        let Some(encoded) = encoded.filter(|value| !value.is_empty()) else {
            let warning = format!(
                "材质引用的贴图 #{} `{}` 没有内嵌字节，FBX 中已省略",
                texture.index, texture.name
            );
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
            return None;
        };
        let filename = texture_filename(texture);
        let object_name = esc(&format!(
            "{}_tex{}",
            if texture.name.is_empty() {
                "texture"
            } else {
                &texture.name
            },
            texture.index
        ));
        let texture_id = self.alloc.take();
        let video_id = self.alloc.take();
        let mut t = String::new();
        let _ = writeln!(
            t,
            "\tTexture: {}, \"Texture::{}\", \"\" {{",
            texture_id, object_name
        );
        t.push_str("\t\tType: \"TextureVideoClip\"\n");
        t.push_str("\t\tVersion: 202\n");
        let _ = writeln!(t, "\t\tTextureName: \"Texture::{}\"", object_name);
        let _ = writeln!(t, "\t\tMedia: \"Video::{object_name}\"");
        let _ = writeln!(t, "\t\tFileName: \"{filename}\"");
        let _ = writeln!(t, "\t\tRelativeFilename: \"{filename}\"");
        t.push_str("\t\tModelUVTranslation: 0,0\n");
        t.push_str("\t\tModelUVScaling: 1,1\n");
        t.push_str("\t\tTexture_Alpha_Source: \"None\"\n");
        t.push_str("\t\tCropping: 0,0,0,0\n");
        t.push_str("\t}\n");
        self.textures.push(t);

        let mut v = String::new();
        let _ = writeln!(
            v,
            "\tVideo: {}, \"Video::{object_name}\", \"Clip\" {{",
            video_id
        );
        v.push_str("\t\tType: \"Clip\"\n");
        v.push_str("\t\tProperties70:  {\n");
        let _ = writeln!(
            v,
            "\t\t\tP: \"Path\", \"KString\", \"XRefUrl\", \"\", \"{filename}\""
        );
        v.push_str("\t\t}\n");
        v.push_str("\t\tUseMipMap: 0\n");
        let _ = writeln!(v, "\t\tFilename: \"{filename}\"");
        let _ = writeln!(v, "\t\tRelativeFilename: \"{filename}\"");
        // ASCII FBX 的内嵌二进制：前导逗号 + base64 字符串
        let _ = writeln!(v, "\t\tContent: , \"{}\"", encoded);
        v.push_str("\t}\n");
        self.videos.push(v);

        // Video 是源、Texture 是宿主：`C: "OO", videoId, textureId`
        self.connections
            .push(format!("\tC: \"OO\", {video_id}, {texture_id}"));
        self.created.insert(texture_index, (texture_id, filename));
        Some((
            texture_id,
            texture_by_index(self.doc, texture_index)
                .map(texture_filename)
                .unwrap_or_default(),
        ))
    }
}

/// 核心构建，返回 FBX 文本与提示。
fn build(doc: &AirDoc) -> Result<(String, Vec<String>), String> {
    if doc.has_errors() {
        return Err("文档存在阻断级问题，不能导出 FBX".to_string());
    }
    let mut warnings: Vec<String> = Vec::new();

    // ---- 预分配各类对象 id ----
    let mut alloc = Alloc::new();
    let model_ids: Vec<u64> = (0..doc.nodes.len()).map(|_| alloc.take()).collect();
    let material_ids: Vec<u64> = (0..doc.materials.len()).map(|_| alloc.take()).collect();

    // 网格 → 节点（取第一个挂载它的节点）
    let mut mesh_node: Vec<Option<usize>> = vec![None; doc.meshes.len()];
    for (node_index, node) in doc.nodes.iter().enumerate() {
        if let Some(mesh_index) = node.mesh {
            if let Some(slot) = mesh_node.get_mut(mesh_index as usize) {
                if slot.is_none() {
                    *slot = Some(node_index);
                }
            }
        }
    }

    // ---- 几何 + 蒙皮 ----
    let mut geometries: Vec<String> = Vec::new();
    let mut deformers: Vec<String> = Vec::new();
    let mut connections: Vec<String> = Vec::new();
    let mut texture_sink = TextureSink::new(doc);

    // 材质对象及其贴图
    let mut materials_body: Vec<String> = Vec::new();
    for (index, material) in doc.materials.iter().enumerate() {
        let id = material_ids[index];
        let name = if material.name.is_empty() {
            format!("material{index}")
        } else {
            esc(&material.name)
        };
        let mut m = String::new();
        let _ = writeln!(m, "\tMaterial: {id}, \"Material::{name}\", \"\" {{");
        m.push_str("\t\tVersion: 102\n");
        m.push_str("\t\tShadingModel: \"phong\"\n");
        m.push_str("\t\tMultiLayer: 0\n");
        m.push_str("\t\tProperties70:  {\n");
        let base = material.base_color;
        write_prop(
            &mut m,
            "\t\t\t",
            "DiffuseColor",
            "Color",
            "A",
            &[base[0] as f64, base[1] as f64, base[2] as f64],
        );
        write_prop(&mut m, "\t\t\t", "DiffuseFactor", "Number", "A", &[1.0]);
        write_prop(
            &mut m,
            "\t\t\t",
            "Opacity",
            "Number",
            "A",
            &[base[3] as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "TransparencyFactor",
            "Number",
            "A",
            &[(1.0 - base[3]) as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "Metalness",
            "Number",
            "A",
            &[material.metallic as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "Roughness",
            "Number",
            "A",
            &[material.roughness as f64],
        );
        let shininess = (1.0 - material.roughness).max(0.0).powi(2) * 100.0;
        write_prop(
            &mut m,
            "\t\t\t",
            "Shininess",
            "Number",
            "A",
            &[shininess as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "ShininessExponent",
            "Number",
            "A",
            &[shininess as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "SpecularColor",
            "Color",
            "A",
            &[1.0, 1.0, 1.0],
        );
        write_prop(&mut m, "\t\t\t", "SpecularFactor", "Number", "A", &[0.5]);
        let e = material.emissive_factor;
        let emissive = e[0].abs() + e[1].abs() + e[2].abs() > 1e-6;
        write_prop(
            &mut m,
            "\t\t\t",
            "EmissiveColor",
            "Color",
            "A",
            &[e[0] as f64, e[1] as f64, e[2] as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "EmissiveFactor",
            "Number",
            "A",
            &[if emissive { 1.0 } else { 0.0 }],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "BumpFactor",
            "Number",
            "A",
            &[material.normal_scale as f64],
        );
        if material.double_sided {
            write_prop(&mut m, "\t\t\t", "DoubleSided", "bool", "A", &[1.0]);
        }
        m.push_str("\t\t}\n");
        m.push_str("\t}\n");
        materials_body.push(m);
        // 贴图槽 → FBX 材质属性名（与导入端 fbx_slot_tag 对齐）
        let slots: [(&str, Option<u32>); 6] = [
            ("DiffuseColor", material.base_color_texture),
            ("NormalMap", material.normal_texture),
            ("Metalness", material.metallic_texture),
            ("Roughness", material.roughness_texture),
            ("AmbientColor", material.occlusion_texture),
            ("EmissiveColor", material.emissive_texture),
        ];
        for (prop_name, texture_index) in slots {
            let Some(texture_index) = texture_index else {
                continue;
            };
            if let Some((texture_id, _)) = texture_sink.ensure(texture_index) {
                texture_sink
                    .connections
                    .push(format!("\tC: \"OP\", {texture_id}, {id}, \"{prop_name}\""));
            }
        }
        // AIR 里如果只有打包的 metallicRoughness 贴图，拆不出独立通道，按 Roughness 槽写一份并提示
        if let Some(packed) = material.metallic_roughness_texture {
            if material.metallic_texture.is_none() && material.roughness_texture.is_none() {
                if let Some((texture_id, _)) = texture_sink.ensure(packed) {
                    texture_sink
                        .connections
                        .push(format!("\tC: \"OP\", {texture_id}, {id}, \"Roughness\""));
                }
                let warning = format!(
                    "材质 `{}` 的打包金属度/粗糙度贴图在 FBX 中只保留为 Roughness 通道",
                    material.name
                );
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        }
    }

    // 先记下 FBX 纹理/视频对象；连接等所有模型连接完再统一输出
    let mut geometry_ids: Vec<Option<u64>> = vec![None; doc.meshes.len()];
    for (mesh_index, mesh) in doc.meshes.iter().enumerate() {
        let Some(node_index) = mesh_node[mesh_index] else {
            if !mesh.positions.is_empty() {
                let warning = format!("网格 `{}` 没有挂到任何节点，FBX 中已跳过", mesh.name);
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
            continue;
        };
        if mesh.positions.is_empty() {
            continue;
        }
        let triangle_count = mesh.indices.len() / 3;
        if triangle_count == 0 {
            let warning = format!("网格 `{}` 没有三角形（点/线图元），FBX 中已跳过", mesh.name);
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
            continue;
        }
        let geometry_id = alloc.take();
        geometry_ids[mesh_index] = Some(geometry_id);
        let model_id = model_ids[node_index];
        connections.push(format!("\tC: \"OO\", {geometry_id}, {model_id}"));

        let geom_name = if mesh.name.is_empty() {
            format!("mesh{mesh_index}")
        } else {
            esc(&mesh.name)
        };
        let vertex_count = mesh.positions.len();
        let clamp_index = |raw: u32| raw.min(vertex_count.saturating_sub(1) as u32) as i32;

        // 顶点 / 索引（每三角形最后一个索引取反存负值）
        let mut vertices_flat: Vec<f32> = Vec::with_capacity(vertex_count * 3);
        for p in &mesh.positions {
            vertices_flat.extend_from_slice(p);
        }
        let mut polygon_indices: Vec<i32> = Vec::with_capacity(triangle_count * 3);
        for tri in 0..triangle_count {
            for corner in 0..3 {
                let index = clamp_index(mesh.indices[tri * 3 + corner]);
                if corner == 2 {
                    polygon_indices.push(-index - 1);
                } else {
                    polygon_indices.push(index);
                }
            }
        }

        // 材质段：每个三角形属于哪个材质槽
        let mut triangle_material: Vec<Option<u32>> = vec![None; triangle_count];
        if mesh.material_parts.is_empty() {
            // 没有分区：整张网格用材质 0（如有）
            if !doc.materials.is_empty() {
                for slot in triangle_material.iter_mut() {
                    *slot = Some(0);
                }
            }
        } else {
            for part in &mesh.material_parts {
                let start = (part.triangle_offset as usize).min(triangle_count);
                let end = (start + part.triangle_count as usize).min(triangle_count);
                for tri in start..end {
                    triangle_material[tri] = part.material;
                }
            }
        }
        let mut used_materials: Vec<u32> = Vec::new();
        for material in triangle_material.iter().flatten() {
            if !used_materials.contains(material) {
                used_materials.push(*material);
            }
        }
        let mut material_layer: Vec<i32> = Vec::with_capacity(triangle_count);
        for material in &triangle_material {
            let Some(material) = material else {
                material_layer.push(0);
                continue;
            };
            let slot = doc
                .materials
                .iter()
                .position(|m| m.index == *material)
                .unwrap_or(*material as usize);
            let local = used_materials
                .iter()
                .position(|m| {
                    doc.materials
                        .iter()
                        .position(|mat| mat.index == *m)
                        .unwrap_or(*m as usize)
                        == slot
                })
                .unwrap_or(0) as i32;
            material_layer.push(local);
        }
        let used_slots: Vec<usize> = used_materials
            .iter()
            .map(|m| {
                doc.materials
                    .iter()
                    .position(|mat| mat.index == *m)
                    .unwrap_or(*m as usize)
            })
            .filter(|slot| *slot < doc.materials.len())
            .collect();
        for slot in &used_slots {
            connections.push(format!("\tC: \"OO\", {}, {model_id}", material_ids[*slot]));
        }

        let has_normals = mesh.normals.len() == vertex_count;
        let has_uvs = mesh.uvs.len() == vertex_count;
        let has_colors = mesh.colors.len() == vertex_count;

        let mut g = String::new();
        let _ = writeln!(
            g,
            "\tGeometry: {}, \"Geometry::{geom_name}\", \"Mesh\" {{",
            geometry_id
        );
        g.push_str("\t\tProperties70:  {\n");
        write_prop(
            &mut g,
            "\t\t\t",
            "Primary Visibility",
            "Visibility",
            "A+",
            &[1.0],
        );
        write_prop(&mut g, "\t\t\t", "Casts Shadows", "bool", "", &[1.0]);
        g.push_str("\t\t}\n");
        g.push_str("\t\tGeometryVersion: 124\n");
        write_f32_array(&mut g, "\t\t", "Vertices", &vertices_flat);
        write_i32_array(&mut g, "\t\t", "PolygonVertexIndex", &polygon_indices);
        if has_normals {
            let mut normals_flat: Vec<f32> = Vec::with_capacity(vertex_count * 3);
            for n in &mesh.normals {
                let normalized = util::normalize(*n, [0.0, 1.0, 0.0]);
                normals_flat.extend_from_slice(&normalized);
            }
            let mut corner_index: Vec<i32> = Vec::with_capacity(triangle_count * 3);
            for tri in 0..triangle_count {
                for corner in 0..3 {
                    corner_index.push(clamp_index(mesh.indices[tri * 3 + corner]));
                }
            }
            g.push_str("\t\tLayerElementNormal: 0 {\n");
            g.push_str("\t\t\tVersion: 101\n");
            g.push_str("\t\t\tName: \"Normals\"\n");
            g.push_str("\t\t\tMappingInformationType: \"ByPolygonVertex\"\n");
            g.push_str("\t\t\tReferenceInformationType: \"IndexToDirect\"\n");
            write_f32_array(&mut g, "\t\t\t", "Normals", &normals_flat);
            write_i32_array(&mut g, "\t\t\t", "NormalsIndex", &corner_index);
            g.push_str("\t\t}\n");
        }
        if has_uvs {
            let mut uvs_flat: Vec<f32> = Vec::with_capacity(vertex_count * 2);
            for uv in &mesh.uvs {
                // FBX 原点左下 → AIR/引擎原点左上
                uvs_flat.push(uv[0]);
                uvs_flat.push(1.0 - uv[1]);
            }
            let mut corner_index: Vec<i32> = Vec::with_capacity(triangle_count * 3);
            for tri in 0..triangle_count {
                for corner in 0..3 {
                    corner_index.push(clamp_index(mesh.indices[tri * 3 + corner]));
                }
            }
            g.push_str("\t\tLayerElementUV: 0 {\n");
            g.push_str("\t\t\tVersion: 101\n");
            g.push_str("\t\t\tName: \"UVMap\"\n");
            g.push_str("\t\t\tMappingInformationType: \"ByPolygonVertex\"\n");
            g.push_str("\t\t\tReferenceInformationType: \"IndexToDirect\"\n");
            write_f32_array(&mut g, "\t\t\t", "UV", &uvs_flat);
            write_i32_array(&mut g, "\t\t\t", "UVIndex", &corner_index);
            g.push_str("\t\t}\n");
        }
        if has_colors {
            let mut colors_flat: Vec<f32> = Vec::with_capacity(vertex_count * 4);
            for color in &mesh.colors {
                colors_flat.extend_from_slice(color);
            }
            let mut corner_index: Vec<i32> = Vec::with_capacity(triangle_count * 3);
            for tri in 0..triangle_count {
                for corner in 0..3 {
                    corner_index.push(clamp_index(mesh.indices[tri * 3 + corner]));
                }
            }
            g.push_str("\t\tLayerElementColor: 0 {\n");
            g.push_str("\t\t\tVersion: 101\n");
            g.push_str("\t\t\tName: \"Col\"\n");
            g.push_str("\t\t\tMappingInformationType: \"ByPolygonVertex\"\n");
            g.push_str("\t\t\tReferenceInformationType: \"IndexToDirect\"\n");
            write_f32_array(&mut g, "\t\t\t", "Colors", &colors_flat);
            write_i32_array(&mut g, "\t\t\t", "ColorIndex", &corner_index);
            g.push_str("\t\t}\n");
        }
        let has_material_layer = !used_materials.is_empty();
        if has_material_layer {
            g.push_str("\t\tLayerElementMaterial: 0 {\n");
            g.push_str("\t\t\tVersion: 101\n");
            g.push_str("\t\t\tName: \"\"\n");
            g.push_str("\t\t\tMappingInformationType: \"ByPolygon\"\n");
            g.push_str("\t\t\tReferenceInformationType: \"IndexToDirect\"\n");
            write_i32_array(&mut g, "\t\t\t", "Materials", &material_layer);
            g.push_str("\t\t}\n");
        }
        g.push_str("\t\tLayer: 0 {\n");
        g.push_str("\t\t\tVersion: 100\n");
        if has_normals {
            g.push_str("\t\t\tLayerElement:  {\n\t\t\t\tType: \"LayerElementNormal\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n");
        }
        if has_uvs {
            g.push_str("\t\t\tLayerElement:  {\n\t\t\t\tType: \"LayerElementUV\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n");
        }
        if has_colors {
            g.push_str("\t\t\tLayerElement:  {\n\t\t\t\tType: \"LayerElementColor\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n");
        }
        if has_material_layer {
            g.push_str("\t\t\tLayerElement:  {\n\t\t\t\tType: \"LayerElementMaterial\"\n\t\t\t\tTypedIndex: 0\n\t\t\t}\n");
        }
        g.push_str("\t\t}\n");
        g.push_str("\t}\n");
        geometries.push(g);

        // ---- 蒙皮（Skin + 每个关节一个 Cluster）----
        if let Some(skin_id_ref) = mesh.skin {
            let Some(skin) = doc
                .skins
                .iter()
                .find(|skin| skin.index == skin_id_ref)
                .or_else(|| doc.skins.get(skin_id_ref as usize))
            else {
                continue;
            };
            if mesh.joints.len() != vertex_count || mesh.weights.len() != vertex_count {
                let warning = format!("网格 `{}` 缺少与顶点对齐的关节/权重，蒙皮已跳过", mesh.name);
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
                continue;
            }
            let skin_id = alloc.take();
            let skin_name = if skin.name.is_empty() {
                format!("skin{mesh_index}")
            } else {
                esc(&skin.name)
            };
            let mut skin_text = String::new();
            let _ = writeln!(
                skin_text,
                "\tDeformer: {skin_id}, \"Deformer::{skin_name}\", \"Skin\" {{"
            );
            skin_text.push_str("\t\tVersion: 101\n");
            skin_text.push_str("\t\tLink_DeformAcuracy: 50\n");
            skin_text.push_str("\t}\n");
            deformers.push(skin_text);
            connections.push(format!("\tC: \"OO\", {skin_id}, {geometry_id}"));

            let worlds = compute_worlds(doc);
            let node_world = worlds
                .get(node_index)
                .copied()
                .unwrap_or_else(util::identity4);
            for (slot, joint_node) in skin.joints.iter().enumerate() {
                let joint_index = *joint_node as usize;
                if joint_index >= doc.nodes.len() {
                    continue;
                }
                let Some(&joint_model_id) = model_ids.get(joint_index) else {
                    continue;
                };
                let mut indexes: Vec<i32> = Vec::new();
                let mut weights: Vec<f32> = Vec::new();
                for vertex in 0..vertex_count {
                    let weight = mesh.weights[vertex][slot.min(3)];
                    let joint = mesh.joints[vertex][slot.min(3)] as usize;
                    if weight > 0.0 && joint == joint_index {
                        indexes.push(vertex as i32);
                        weights.push(weight);
                    }
                }
                let ibm = skin
                    .inverse_bind_matrices
                    .get(slot)
                    .copied()
                    .unwrap_or_else(util::identity4);
                let link = util::mat4_mul(&node_world, &util::mat4_invert(&ibm));
                let cluster_id = alloc.take();
                let joint_name = node_name(&doc.nodes[joint_index], joint_index);
                let mut c = String::new();
                let _ = writeln!(
                    c,
                    "\tDeformer: {cluster_id}, \"SubDeformer::{joint_name}\", \"Cluster\" {{"
                );
                c.push_str("\t\tVersion: 100\n");
                c.push_str("\t\tUserData: \"\", \"\"\n");
                write_i32_array(&mut c, "\t\t", "Indexes", &indexes);
                write_f32_array(&mut c, "\t\t", "Weights", &weights);
                write_f32_array(&mut c, "\t\t", "Transform", &node_world);
                write_f32_array(&mut c, "\t\t", "TransformLink", &link);
                c.push_str("\t\tProperties70:  {\n");
                write_prop(&mut c, "\t\t\t", "DeformPercent", "Number", "A", &[100.0]);
                c.push_str("\t\t}\n");
                c.push_str("\t}\n");
                deformers.push(c);
                connections.push(format!("\tC: \"OO\", {cluster_id}, {skin_id}"));
                // ufbx 从 Cluster 的 dst 连接里找骨骼节点，方向是 bone → cluster
                connections.push(format!("\tC: \"OO\", {joint_model_id}, {cluster_id}"));
            }
        }
    }

    // ---- 模型（节点）----
    let joint_nodes: Vec<usize> = doc
        .skins
        .iter()
        .flat_map(|skin| skin.joints.iter().map(|joint| *joint as usize))
        .collect();
    let mut models: Vec<String> = Vec::with_capacity(doc.nodes.len());
    for (index, node) in doc.nodes.iter().enumerate() {
        let id = model_ids[index];
        let name = node_name(node, index);
        let has_mesh = node
            .mesh
            .and_then(|mesh| geometry_ids.get(mesh as usize).copied().flatten())
            .is_some();
        let kind = if has_mesh {
            "Mesh"
        } else if joint_nodes.contains(&index) {
            "LimbNode"
        } else {
            "Null"
        };
        let euler = quat_to_euler_xyz(node.rotation);
        let mut m = String::new();
        let _ = writeln!(m, "\tModel: {id}, \"Model::{name}\", \"{kind}\" {{");
        m.push_str("\t\tVersion: 232\n");
        m.push_str("\t\tProperties70:  {\n");
        write_prop(
            &mut m,
            "\t\t\t",
            "Lcl Translation",
            "Lcl Translation",
            "A",
            &[
                node.position[0] as f64,
                node.position[1] as f64,
                node.position[2] as f64,
            ],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "Lcl Rotation",
            "Lcl Rotation",
            "A",
            &[euler[0] as f64, euler[1] as f64, euler[2] as f64],
        );
        write_prop(
            &mut m,
            "\t\t\t",
            "Lcl Scaling",
            "Lcl Scaling",
            "A",
            &[
                node.scale[0] as f64,
                node.scale[1] as f64,
                node.scale[2] as f64,
            ],
        );
        m.push_str("\t\t}\n");
        m.push_str("\t\tShading: T\n");
        m.push_str("\t\tCulling: \"CullingOff\"\n");
        m.push_str("\t}\n");
        models.push(m);
        let parent = match node.parent {
            Some(parent) if (parent as usize) < doc.nodes.len() && parent as usize != index => {
                model_ids[parent as usize]
            }
            _ => 0,
        };
        connections.push(format!("\tC: \"OO\", {id}, {parent}"));
    }

    // ---- 动画 ----
    let mut stacks: Vec<String> = Vec::new();
    let mut layers: Vec<String> = Vec::new();
    let mut curve_nodes: Vec<String> = Vec::new();
    let mut curves: Vec<String> = Vec::new();
    let mut max_duration = 0.0f64;

    if doc.morph_sets.iter().any(|set| !set.targets.is_empty()) {
        warnings.push("morph target / 混合形状没有写进 FBX（FBX 导出保留基础姿态）".to_string());
    }
    if doc
        .pointer_animations
        .iter()
        .any(|clip| !clip.tracks.is_empty())
    {
        warnings.push("KHR_animation_pointer 动画没有写进 FBX".to_string());
    }

    for clip in &doc.animations {
        if clip.tracks.is_empty() {
            continue;
        }
        // 所有轨道平移到从 0 开始（与导入端 trim_start_time 对齐）
        let start_time = clip
            .tracks
            .iter()
            .filter_map(|track| track.times.first().copied())
            .filter(|t| t.is_finite())
            .fold(f32::INFINITY, f32::min);
        let start_time = if start_time.is_finite() {
            start_time
        } else {
            0.0
        };
        let mut end_time = 0.0f32;
        let mut prepared: Vec<(u32, &'static str, Vec<f64>, Vec<[f32; 3]>)> = Vec::new();
        let mut seen: Vec<(u32, &'static str)> = Vec::new();
        for track in &clip.tracks {
            let fbx_property: &'static str = match track.property.as_str() {
                "translation" => "Lcl Translation",
                "rotation" => "Lcl Rotation",
                "scale" => "Lcl Scaling",
                other => {
                    let warning = format!("动画轨道属性 `{other}` 无法写进 FBX，已跳过");
                    if !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                    continue;
                }
            };
            if track.node as usize >= doc.nodes.len() || track.times.is_empty() {
                continue;
            }
            if track.times.len() != track.values.len() {
                continue;
            }
            if seen.contains(&(track.node, fbx_property)) {
                continue;
            }
            seen.push((track.node, fbx_property));

            let linear =
                track.interpolation == INTERPOLATION_LINEAR || track.interpolation.is_empty();
            let mut times: Vec<f64> = Vec::new();
            let mut values: Vec<[f32; 4]> = Vec::new();
            if linear {
                for (time, value) in track.times.iter().zip(track.values.iter()) {
                    if !time.is_finite() {
                        continue;
                    }
                    times.push((*time as f64 - start_time as f64).max(0.0));
                    values.push(*value);
                }
            } else {
                // step / cubic：按 30fps 重采样成密集线性帧（FBX 导出普遍这样做，
                // 回读时 ufbx 也按 30fps 烘焙，形状保持一致）
                let first = track.times.first().copied().unwrap_or(0.0) as f64;
                let last = track.times.last().copied().unwrap_or(0.0) as f64;
                let duration = (last - first).max(0.0);
                let steps = (duration * RENDER_FPS).ceil().max(1.0) as usize;
                for step in 0..=steps {
                    let local = (step as f64 / RENDER_FPS).min(duration);
                    let source_time = (first + local) as f32;
                    if let Some(value) = track.sample_at(source_time) {
                        times.push(local);
                        values.push(value);
                    }
                }
            }
            if times.is_empty() {
                continue;
            }
            let sample_end = times.last().copied().unwrap_or(0.0) as f32;
            end_time = end_time.max(sample_end);
            let rows: Vec<[f32; 3]> = if track.property == "rotation" {
                let mut rows = Vec::with_capacity(values.len());
                let mut previous: Option<[f32; 3]> = None;
                for value in &values {
                    let euler = unwrap_euler(quat_to_euler_xyz(*value), previous);
                    previous = Some(euler);
                    rows.push(euler);
                }
                rows
            } else {
                values
                    .iter()
                    .map(|value| [value[0], value[1], value[2]])
                    .collect()
            };
            prepared.push((track.node, fbx_property, times, rows));
        }
        if prepared.is_empty() {
            continue;
        }
        let clip_name = if clip.name.is_empty() {
            "Take 001".to_string()
        } else {
            esc(&clip.name)
        };
        max_duration = max_duration.max(end_time as f64);

        let stack_id = alloc.take();
        let mut s = String::new();
        let _ = writeln!(
            s,
            "\tAnimationStack: {stack_id}, \"AnimStack::{clip_name}\", \"\" {{"
        );
        s.push_str("\t\tProperties70:  {\n");
        write_prop(&mut s, "\t\t\t", "LocalStart", "KTime", "A", &[0.0]);
        write_prop(
            &mut s,
            "\t\t\t",
            "LocalStop",
            "KTime",
            "A",
            &[(end_time as f64 * KTIME_PER_SECOND).round()],
        );
        write_prop(&mut s, "\t\t\t", "ReferenceStart", "KTime", "A", &[0.0]);
        write_prop(
            &mut s,
            "\t\t\t",
            "ReferenceStop",
            "KTime",
            "A",
            &[(end_time as f64 * KTIME_PER_SECOND).round()],
        );
        s.push_str("\t\t}\n");
        s.push_str("\t}\n");
        stacks.push(s);
        connections.push(format!("\tC: \"OO\", {stack_id}, 0"));

        let layer_id = alloc.take();
        let mut l = String::new();
        let _ = writeln!(
            l,
            "\tAnimationLayer: {layer_id}, \"AnimLayer::BaseLayer\", \"\" {{"
        );
        l.push_str("\t}\n");
        layers.push(l);
        connections.push(format!("\tC: \"OO\", {layer_id}, {stack_id}"));

        for (node_index, fbx_property, times, rows) in prepared {
            let model_id = model_ids[node_index as usize];
            let curve_node_id = alloc.take();
            let node_suffix = if fbx_property == "Lcl Translation" {
                "T"
            } else if fbx_property == "Lcl Rotation" {
                "R"
            } else {
                "S"
            };
            let default = if fbx_property == "Lcl Scaling" {
                1.0
            } else {
                0.0
            };
            let mut cn = String::new();
            let _ = writeln!(
                cn,
                "\tAnimationCurveNode: {curve_node_id}, \"AnimCurveNode::{node_suffix}\", \"\" {{"
            );
            cn.push_str("\t\tProperties70:  {\n");
            for axis in ["X", "Y", "Z"] {
                write_prop(
                    &mut cn,
                    "\t\t\t",
                    &format!("d|{axis}"),
                    "Number",
                    "A",
                    &[default],
                );
            }
            cn.push_str("\t\t}\n");
            cn.push_str("\t}\n");
            curve_nodes.push(cn);
            connections.push(format!("\tC: \"OO\", {curve_node_id}, {layer_id}"));
            connections.push(format!(
                "\tC: \"OP\", {curve_node_id}, {model_id}, \"{fbx_property}\""
            ));

            for (axis_index, axis_name) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
                let curve_id = alloc.take();
                let key_times: Vec<i64> = times
                    .iter()
                    .map(|time| (time * KTIME_PER_SECOND).round() as i64)
                    .collect();
                let key_values: Vec<f32> = rows.iter().map(|row| row[axis_index]).collect();
                let mut cv = String::new();
                let _ = writeln!(
                    cv,
                    "\tAnimationCurve: {curve_id}, \"AnimCurve::{axis_name}\", \"\" {{"
                );
                cv.push_str("\t\tDefault: 0\n");
                cv.push_str("\t\tKeyVer: 4008\n");
                write_i64_array(&mut cv, "\t\t", "KeyTime", &key_times);
                write_f32_array(&mut cv, "\t\t", "KeyValueFloat", &key_values);
                // KeyAttrFlags / KeyAttrDataFloat / KeyAttrRefCount 是游程编码：
                // 三张表的条目数必须一致（一组 flag 覆盖 KeyAttrRefCount 个关键帧）
                write_i32_array(&mut cv, "\t\t", "KeyAttrFlags", &[24836]);
                write_f32_array(&mut cv, "\t\t", "KeyAttrDataFloat", &[0.0; 4]);
                write_i32_array(
                    &mut cv,
                    "\t\t",
                    "KeyAttrRefCount",
                    &[key_times.len() as i32],
                );
                cv.push_str("\t}\n");
                curves.push(cv);
                connections.push(format!(
                    "\tC: \"OP\", {curve_id}, {curve_node_id}, \"{axis_name}\""
                ));
            }
        }
    }

    // 把贴图对象的连接并入总连接表
    connections.extend(texture_sink.connections.drain(..));
    let texture_count = texture_sink.textures.len();
    let video_count = texture_sink.videos.len();

    // ---- 组装最终文本 ----
    let mut out = String::with_capacity(64 * 1024);
    out.push_str("; FBX 7.4.0 project file\n");
    let _ = writeln!(
        out,
        "; Created by ai-ide asset3d {} (AIR export)",
        env!("CARGO_PKG_VERSION")
    );
    out.push_str("; ----------------------------------------------------\n\n");

    // 1) FBXHeaderExtension（放在文件最前面，供容器嗅探识别为 ASCII FBX）
    out.push_str("FBXHeaderExtension:  {\n");
    out.push_str("\tFBXHeaderVersion: 1003\n");
    out.push_str("\tFBXVersion: 7400\n");
    out.push_str("\tCreationTimeStamp:  {\n");
    out.push_str("\t\tVersion: 1000\n");
    out.push_str("\t\tYear: 2026\n\t\tMonth: 12\n\t\tDay: 28\n");
    out.push_str("\t\tHour: 0\n\t\tMinute: 0\n\t\tSecond: 0\n\t\tMillisecond: 0\n");
    out.push_str("\t}\n");
    let _ = writeln!(
        out,
        "\tCreator: \"ai-ide asset3d {}\"",
        env!("CARGO_PKG_VERSION")
    );
    out.push_str("}\n\n");

    // 2) GlobalSettings
    out.push_str("GlobalSettings:  {\n");
    out.push_str("\tVersion: 1000\n");
    out.push_str("\tProperties70:  {\n");
    out.push_str("\t\tP: \"UpAxis\", \"int\", \"Integer\", \"\",1\n");
    out.push_str("\t\tP: \"UpAxisSign\", \"int\", \"Integer\", \"\",1\n");
    out.push_str("\t\tP: \"FrontAxis\", \"int\", \"Integer\", \"\",2\n");
    out.push_str("\t\tP: \"FrontAxisSign\", \"int\", \"Integer\", \"\",1\n");
    out.push_str("\t\tP: \"CoordAxis\", \"int\", \"Integer\", \"\",0\n");
    out.push_str("\t\tP: \"CoordAxisSign\", \"int\", \"Integer\", \"\",1\n");
    out.push_str("\t\tP: \"OriginalUpAxis\", \"int\", \"Integer\", \"\",1\n");
    out.push_str("\t\tP: \"OriginalUpAxisSign\", \"int\", \"Integer\", \"\",1\n");
    // UnitScaleFactor：1 单位 = 100 厘米 = 1 米，与 AIR 的米制一致
    out.push_str("\t\tP: \"UnitScaleFactor\", \"double\", \"Number\", \"\",100\n");
    out.push_str("\t\tP: \"OriginalUnitScaleFactor\", \"double\", \"Number\", \"\",100\n");
    out.push_str("\t\tP: \"TimeMode\", \"enum\", \"\", \"\",6\n");
    out.push_str("\t\tP: \"TimeSpanStart\", \"KTime\", \"Time\", \"\",0\n");
    let _ = writeln!(
        out,
        "\t\tP: \"TimeSpanStop\", \"KTime\", \"Time\", \"\",{}",
        (max_duration * KTIME_PER_SECOND).round() as i64
    );
    out.push_str("\t}\n");
    out.push_str("}\n\n");

    // 3) Documents / References
    let active_anim = doc
        .animations
        .iter()
        .find(|clip| !clip.tracks.is_empty())
        .map(|clip| {
            if clip.name.is_empty() {
                "Take 001".to_string()
            } else {
                esc(&clip.name)
            }
        })
        .unwrap_or_default();
    out.push_str("Documents:  {\n");
    out.push_str("\tCount: 1\n");
    out.push_str("\tDocument: 999999999, \"\", \"Scene\" {\n");
    out.push_str("\t\tProperties70:  {\n");
    out.push_str("\t\t\tP: \"SourceObject\", \"object\", \"\", \"\"\n");
    let _ = writeln!(
        out,
        "\t\t\tP: \"ActiveAnimStackName\", \"KString\", \"\", \"\", \"{active_anim}\""
    );
    out.push_str("\t\t}\n");
    out.push_str("\t\tRootNode: 0\n");
    out.push_str("\t}\n");
    out.push_str("}\n\n");
    out.push_str("References:  {\n}\n\n");

    // 4) Definitions
    let deformers_count = deformers.len();
    out.push_str("Definitions:  {\n");
    out.push_str("\tVersion: 100\n");
    let _ = writeln!(
        out,
        "\tCount: {}",
        1 + geometries.len()
            + models.len()
            + materials_body.len()
            + texture_count
            + video_count
            + deformers_count
            + stacks.len()
            + layers.len()
            + curve_nodes.len()
            + curves.len()
    );
    out.push_str("\tObjectType: \"GlobalSettings\" {\n\t\tCount: 1\n\t}\n");
    for (kind, count) in [
        ("Geometry", geometries.len()),
        ("Model", models.len()),
        ("Material", materials_body.len()),
        ("Texture", texture_count),
        ("Video", video_count),
        ("Deformer", deformers_count),
        ("AnimationStack", stacks.len()),
        ("AnimationLayer", layers.len()),
        ("AnimationCurveNode", curve_nodes.len()),
        ("AnimationCurve", curves.len()),
    ] {
        if count > 0 {
            let _ = writeln!(out, "\tObjectType: \"{kind}\" {{\n\t\tCount: {count}\n\t}}");
        }
    }
    out.push_str("}\n\n");

    // 5) Objects
    out.push_str("Objects:  {\n");
    for group in [
        &geometries,
        &models,
        &materials_body,
        &texture_sink.textures,
        &texture_sink.videos,
        &deformers,
        &stacks,
        &layers,
        &curve_nodes,
        &curves,
    ] {
        for item in group {
            out.push_str(item);
        }
    }
    out.push_str("}\n\n");

    // 6) Connections
    out.push_str("Connections:  {\n");
    for line in &connections {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("}\n\n");

    // 7) Takes
    out.push_str("Takes:  {\n");
    if !stacks.is_empty() {
        let mut seen_names: Vec<String> = Vec::new();
        for stack in &stacks {
            // 从 `AnimationStack: id, "AnimStack::name", ""` 里取名字
            let name = stack
                .split("\"AnimStack::")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap_or("Take 001")
                .to_string();
            if seen_names.contains(&name) {
                continue;
            }
            seen_names.push(name.clone());
            let _ = writeln!(out, "\tCurrent: \"{name}\"");
        }
        for name in &seen_names {
            let _ = writeln!(out, "\tTake: \"{name}\" {{");
            let _ = writeln!(out, "\t\tFileName: \"{name}.tak\"");
            let _ = writeln!(
                out,
                "\t\tLocalTime: 0,{}",
                (max_duration * KTIME_PER_SECOND).round() as i64
            );
            let _ = writeln!(
                out,
                "\t\tReferenceTime: 0,{}",
                (max_duration * KTIME_PER_SECOND).round() as i64
            );
            out.push_str("\t}\n");
        }
    }
    out.push_str("}\n");

    warnings.extend(texture_sink.warnings.drain(..));
    Ok((out, warnings))
}

/// 用自己的 FBX 导入器回读校验：结构、网格规模、抽样顶点位置/UV 与节点 TRS。
pub fn verify(doc: &AirDoc, bytes: &[u8]) -> Result<(), String> {
    let mut imported = AirDoc::new("fbx", "export.fbx");
    let mut fetch = |_path: &str| -> Option<Vec<u8>> { None };
    crate::fbx::import(&mut imported, bytes, "export.fbx", true, true, &mut fetch)
        .map_err(|err| format!("FBX 回读自检失败（不会写出坏文件）：{err}"))?;

    // ufbx 总是额外生成一个无名根节点（FBX 的隐式 root 0）；另外当源 AIR 的绑定姿态
    // 与节点静止姿态不一致时，导入器会按「骨架坐标系对齐」在骨骼根之上补对齐节点。
    // 这两种情况都会让回读节点数比 AIR 多，按名字匹配节点即可。
    let skip = if imported
        .nodes
        .first()
        .map(|n| n.name.is_empty())
        .unwrap_or(false)
    {
        1
    } else {
        0
    };
    let aligned_nodes = imported.nodes.len() > doc.nodes.len() + skip;
    if imported.nodes.len() < doc.nodes.len() + skip && imported.nodes.len() < doc.nodes.len() {
        let names: Vec<&str> = imported.nodes.iter().map(|n| n.name.as_str()).collect();
        return Err(format!(
            "FBX 回读自检失败：节点数 {} → {}（回读节点：{names:?}）",
            doc.nodes.len(),
            imported.nodes.len()
        ));
    }

    // ---- 节点：按名字匹配（ufbx 的节点顺序是层级遍历序，未必等于 AIR 的节点数组序）----
    let mut used_nodes = vec![false; imported.nodes.len()];
    for (index, a) in doc.nodes.iter().enumerate() {
        let wanted = node_name(a, index);
        let candidates: Vec<usize> = (skip..imported.nodes.len())
            .filter(|i| !used_nodes[*i] && imported.nodes[*i].name == wanted)
            .collect();
        let Some(&best) = candidates.iter().min_by(|x, y| {
            let bx = &imported.nodes[**x];
            let by = &imported.nodes[**y];
            let score = |b: &AirNode| -> f32 {
                let dpos: f32 = (0..3)
                    .map(|axis| (a.position[axis] - b.position[axis]).abs())
                    .sum();
                let dscale: f32 = (0..3)
                    .map(|axis| (a.scale[axis] - b.scale[axis]).abs())
                    .sum();
                let dot: f32 = (0..4).map(|i| a.rotation[i] * b.rotation[i]).sum();
                dpos + dscale + (1.0 - dot.abs())
            };
            score(bx).total_cmp(&score(by))
        }) else {
            return Err(format!(
                "FBX 回读自检失败：节点 `{wanted}`（#{index}）没有出现在回读结果里"
            ));
        };
        used_nodes[best] = true;
        let b = &imported.nodes[best];
        for axis in 0..3 {
            if (a.position[axis] - b.position[axis]).abs() > 2e-3
                || (a.scale[axis] - b.scale[axis]).abs() > 2e-3
            {
                return Err(format!(
                    "FBX 回读自检失败：节点 `{}` TRS 不一致 {:?}/{:?} → {:?}/{:?}",
                    a.name, a.position, a.scale, b.position, b.scale
                ));
            }
        }
        // 四元数允许 q 与 -q 等价
        let dot: f32 = (0..4).map(|i| a.rotation[i] * b.rotation[i]).sum();
        if dot.abs() < 0.999 {
            return Err(format!(
                "FBX 回读自检失败：节点 `{}` 旋转不一致 {:?} → {:?}",
                a.name, a.rotation, b.rotation
            ));
        }
    }

    // ---- 网格：FBX 导入按面角去重并重排顶点序，这里按名字配对 + 比较排序后的顶点云 ----
    let expected_meshes: Vec<&AirMesh> = doc
        .meshes
        .iter()
        .filter(|mesh| {
            !mesh.positions.is_empty() && mesh.indices.len() >= 3 && mesh_is_attached(doc, mesh)
        })
        .collect();
    let actual_meshes: Vec<&AirMesh> = imported
        .meshes
        .iter()
        .filter(|mesh| !mesh.positions.is_empty())
        .collect();
    if actual_meshes.len() != expected_meshes.len() {
        return Err(format!(
            "FBX 回读自检失败：网格数 {} → {}",
            expected_meshes.len(),
            actual_meshes.len()
        ));
    }
    let mut used_meshes = vec![false; actual_meshes.len()];
    for (mesh_index, a) in doc.meshes.iter().enumerate() {
        if a.positions.is_empty() || !mesh_is_attached(doc, a) {
            continue;
        }
        let wanted = if a.name.is_empty() {
            format!("mesh{mesh_index}")
        } else {
            a.name.clone()
        };
        let best = actual_meshes
            .iter()
            .enumerate()
            .find(|(i, b)| !used_meshes[*i] && b.name == wanted)
            .or_else(|| {
                actual_meshes
                    .iter()
                    .enumerate()
                    .find(|(i, b)| !used_meshes[*i] && b.positions.len() == a.positions.len())
            })
            .map(|(i, _)| i);
        let Some(best) = best else {
            return Err(format!(
                "FBX 回读自检失败：网格 `{wanted}` 没有出现在回读结果里"
            ));
        };
        used_meshes[best] = true;
        let b = actual_meshes[best];
        // FBX 不保存未参与任何三角形的孤立顶点，先取出源网格真正被引用的顶点
        let referenced = referenced_vertices(a);
        let source_positions: Vec<[f32; 3]> = referenced.iter().map(|&i| a.positions[i]).collect();
        let source_uvs: Vec<[f32; 2]> = if a.uvs.len() == a.positions.len() {
            referenced.iter().map(|&i| a.uvs[i]).collect()
        } else {
            Vec::new()
        };
        let source_corners = (a.indices.len() / 3) * 3;
        let imported_corners = b.indices.len();
        if source_corners != imported_corners {
            return Err(format!(
                "FBX 回读自检失败：网格 `{}` 三角形角点数 {} → {}",
                a.name, source_corners, imported_corners
            ));
        }
        if source_positions.len() != b.positions.len() {
            return Err(format!(
                "FBX 回读自检失败：网格 `{}` 顶点数 {} → {}",
                a.name,
                source_positions.len(),
                b.positions.len()
            ));
        }
        // FBX 导入会按面角重排顶点，写盘文本按 6 位小数取整，且导入端把几何从
        // 世界空间除回节点局部空间（节点带小缩放/大平移时会放大浮点误差），
        // 这里按容差做多重集匹配：容差只用于挡住舍入与矩阵往返误差，不放过错位。
        let max_abs = source_positions
            .iter()
            .flat_map(|p| p.iter().map(|v| v.abs()))
            .fold(0.0f32, f32::max)
            .max(1.0);
        let tol = (1e-3f32).max(max_abs * 1e-5);
        if !multiset_match3(&source_positions, &b.positions, tol) {
            return Err(format!(
                "FBX 回读自检失败：网格 `{}` 顶点位置集合不一致",
                a.name
            ));
        }
        if !source_uvs.is_empty()
            && b.uvs.len() == b.positions.len()
            && !multiset_match2(&source_uvs, &b.uvs, 2e-4)
        {
            return Err(format!("FBX 回读自检失败：网格 `{}` UV 集合不一致", a.name));
        }
    }
    if imported.materials.len() != doc.materials.len() {
        return Err(format!(
            "FBX 回读自检失败：材质数 {} → {}",
            doc.materials.len(),
            imported.materials.len()
        ));
    }

    // ---- 蒙皮：按关节名序列配对，IBM 逐槽比较 ----
    let imported_joint_names = |skin: &AirSkin| -> Vec<String> {
        skin.joints
            .iter()
            .map(|joint| {
                imported
                    .nodes
                    .get(*joint as usize)
                    .map(|node| node.name.clone())
                    .unwrap_or_default()
            })
            .collect()
    };
    let mut used_skins = vec![false; imported.skins.len()];
    for a in &doc.skins {
        let wanted: Vec<String> = a
            .joints
            .iter()
            .map(|joint| {
                doc.nodes
                    .get(*joint as usize)
                    .map(|node| node_name(node, *joint as usize))
                    .unwrap_or_default()
            })
            .collect();
        let candidates: Vec<(usize, &AirSkin)> = imported
            .skins
            .iter()
            .enumerate()
            .filter(|(i, b)| !used_skins[*i] && imported_joint_names(b) == wanted)
            .collect();
        let Some(&(best_index, b)) = candidates.iter().min_by(|(_, x), (_, y)| {
            let ibm_cost = |skin: &AirSkin| -> f32 {
                let mut cost = 0.0f32;
                for (slot, ibm) in a.inverse_bind_matrices.iter().enumerate() {
                    if let Some(other) = skin.inverse_bind_matrices.get(slot) {
                        cost += (0..16)
                            .map(|i| (ibm[i] - other[i]).abs())
                            .fold(0.0f32, f32::max);
                    }
                }
                cost
            };
            (x.name != a.name).cmp(&(y.name != a.name)).then(
                ibm_cost(x)
                    .partial_cmp(&ibm_cost(y))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
        }) else {
            return Err(format!(
                "FBX 回读自检失败：皮肤 `{}`（{} 关节）没有在回读结果中找到关节一致的对应",
                a.name,
                a.joints.len()
            ));
        };
        used_skins[best_index] = true;
        if aligned_nodes {
            // 导入器为避免绑定姿态与静止姿态打架，给骨骼加了整体对齐变换，
            // IBM 会被换算到对齐后的空间，这里不逐元素比对。
            continue;
        }
        // 导入器以「骨骼静止姿态」重建 IBM：inv(joint_world) * mesh_world（而非直接
        // 取 FBX 的 TransformLink）。FBX 侧我们写的是 TransformLink = mesh_world * inv(IBM)，
        // 因此回读 IBM 应等于这个按 AIR 世界矩阵算出的期望值。
        let worlds = compute_worlds(doc);
        let mesh_world = doc
            .meshes
            .iter()
            .position(|mesh| match mesh.skin {
                Some(id) => {
                    id == a.index
                        || doc
                            .skins
                            .get(id as usize)
                            .map(|skin| std::ptr::eq(skin, a))
                            .unwrap_or(false)
                }
                None => false,
            })
            .and_then(|mesh_index| {
                doc.nodes
                    .iter()
                    .position(|node| node.mesh == Some(mesh_index as u32))
            })
            .and_then(|node_index| worlds.get(node_index).copied())
            .unwrap_or_else(util::identity4);
        for slot in 0..a.inverse_bind_matrices.len() {
            let Some(joint_node) = a.joints.get(slot).copied() else {
                continue;
            };
            let joint_world = worlds
                .get(joint_node as usize)
                .copied()
                .unwrap_or_else(util::identity4);
            let expected = util::mat4_mul(&util::mat4_invert(&joint_world), &mesh_world);
            let Some(other) = b.inverse_bind_matrices.get(slot) else {
                continue;
            };
            for i in 0..16 {
                if (expected[i] - other[i]).abs() > 5e-3 {
                    return Err(format!(
                        "FBX 回读自检失败：皮肤 `{}` 关节 #{slot} 绑定矩阵不一致",
                        a.name
                    ));
                }
            }
        }
    }
    // 动画：片段名至少出现
    for clip in &doc.animations {
        let has_tracks = clip.tracks.iter().any(|track| {
            track.times.len() >= 2
                && matches!(
                    track.property.as_str(),
                    "translation" | "rotation" | "scale"
                )
                && (track.node as usize) < doc.nodes.len()
        });
        if has_tracks
            && !imported
                .animations
                .iter()
                .any(|other| other.name == clip.name)
        {
            return Err(format!(
                "FBX 回读自检失败：动画 `{}` 没有出现在回读结果里",
                clip.name
            ));
        }
    }
    // 内嵌贴图：FBX 只写材质引用到的贴图；引用到的贴图有字节，回读后也应带着字节
    let mut referenced_textures: Vec<u32> = Vec::new();
    for material in &doc.materials {
        for texture in [
            material.base_color_texture,
            material.normal_texture,
            material.metallic_texture,
            material.roughness_texture,
            material.metallic_roughness_texture,
            material.occlusion_texture,
            material.emissive_texture,
        ]
        .into_iter()
        .flatten()
        {
            if !referenced_textures.contains(&texture) {
                referenced_textures.push(texture);
            }
        }
    }
    let expected_embedded = referenced_textures
        .iter()
        .filter(|texture_id| {
            doc.textures
                .iter()
                .find(|texture| texture.index == **texture_id)
                .or_else(|| doc.textures.get(**texture_id as usize))
                .map(|texture| {
                    texture
                        .data_base64
                        .as_deref()
                        .map(|data| !data.is_empty())
                        .unwrap_or(false)
                })
                .unwrap_or(false)
        })
        .count();
    let imported_embedded = imported
        .textures
        .iter()
        .filter(|other| other.data_base64.is_some() && other.bytes > 0)
        .count();
    if imported_embedded < expected_embedded {
        return Err(format!(
            "FBX 回读自检失败：内嵌贴图丢失（应有 {expected_embedded} 张，回读 {imported_embedded} 张）"
        ));
    }
    Ok(())
}

/// 网格中被三角形实际引用到的顶点下标（升序）。
fn referenced_vertices(mesh: &AirMesh) -> Vec<usize> {
    let mut used = vec![false; mesh.positions.len()];
    for &index in mesh.indices.iter().take((mesh.indices.len() / 3) * 3) {
        if (index as usize) < used.len() {
            used[index as usize] = true;
        }
    }
    (0..used.len()).filter(|&i| used[i]).collect()
}

fn mesh_is_attached(doc: &AirDoc, mesh: &AirMesh) -> bool {
    match doc.meshes.iter().position(|m| std::ptr::eq(m, mesh)) {
        Some(index) => doc.nodes.iter().any(|node| node.mesh == Some(index as u32)),
        None => false,
    }
}

/// FBX 文本浮点写 6 位小数，回读值与源值只差舍入误差（≤ 1e-6）。
/// 先用「6 位定点整数」做精确多重集比对（O(n)，重复点再多也快）；
/// 遇到舍入边界导致整数键不一致时，再退回容差最近邻匹配。
fn quantize6(v: f32) -> i64 {
    (v as f64 * 1_000_000.0).round() as i64
}

fn exact_multiset3(a: &[[f32; 3]], b: &[[f32; 3]]) -> bool {
    let mut counts: HashMap<[i64; 3], i32> = HashMap::new();
    for p in a {
        *counts
            .entry([quantize6(p[0]), quantize6(p[1]), quantize6(p[2])])
            .or_insert(0) += 1;
    }
    for q in b {
        let key = [quantize6(q[0]), quantize6(q[1]), quantize6(q[2])];
        let Some(count) = counts.get_mut(&key) else {
            return false;
        };
        if *count <= 0 {
            return false;
        }
        *count -= 1;
    }
    counts.values().all(|&count| count == 0)
}

fn exact_multiset2(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    let mut counts: HashMap<[i64; 2], i32> = HashMap::new();
    for p in a {
        *counts
            .entry([quantize6(p[0]), quantize6(p[1])])
            .or_insert(0) += 1;
    }
    for q in b {
        let key = [quantize6(q[0]), quantize6(q[1])];
        let Some(count) = counts.get_mut(&key) else {
            return false;
        };
        if *count <= 0 {
            return false;
        }
        *count -= 1;
    }
    counts.values().all(|&count| count == 0)
}

/// 3D 点多集匹配（容差 `tol`，精确比对不通过时用网格分桶 + 邻格最近邻）。
fn multiset_match3(a: &[[f32; 3]], b: &[[f32; 3]], tol: f32) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if exact_multiset3(a, b) {
        return true;
    }
    let grid = tol.max(1e-6);
    let key = |p: [f32; 3]| -> [i64; 3] {
        [
            (p[0] / grid).floor() as i64,
            (p[1] / grid).floor() as i64,
            (p[2] / grid).floor() as i64,
        ]
    };
    let mut buckets: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for (index, point) in a.iter().enumerate() {
        buckets.entry(key(*point)).or_default().push(index);
    }
    let mut used = vec![false; a.len()];
    for q in b {
        let k = key(*q);
        let mut best: Option<(usize, f32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = buckets.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                        for &index in list {
                            if used[index] {
                                continue;
                            }
                            let p = a[index];
                            let delta = (0..3).map(|c| (p[c] - q[c]).abs()).fold(0.0f32, f32::max);
                            if delta <= tol && best.map(|(_, d)| delta < d).unwrap_or(true) {
                                best = Some((index, delta));
                            }
                        }
                    }
                }
            }
        }
        match best {
            Some((index, _)) => used[index] = true,
            None => return false,
        }
    }
    true
}

/// 2D 点多集匹配（UV 用）。
fn multiset_match2(a: &[[f32; 2]], b: &[[f32; 2]], tol: f32) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if exact_multiset2(a, b) {
        return true;
    }
    let grid = tol.max(1e-6);
    let key =
        |p: [f32; 2]| -> [i64; 2] { [(p[0] / grid).floor() as i64, (p[1] / grid).floor() as i64] };
    let mut buckets: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (index, point) in a.iter().enumerate() {
        buckets.entry(key(*point)).or_default().push(index);
    }
    let mut used = vec![false; a.len()];
    for q in b {
        let k = key(*q);
        let mut best: Option<(usize, f32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(list) = buckets.get(&[k[0] + dx, k[1] + dy]) {
                    for &index in list {
                        if used[index] {
                            continue;
                        }
                        let p = a[index];
                        let delta = (0..2).map(|c| (p[c] - q[c]).abs()).fold(0.0f32, f32::max);
                        if delta <= tol && best.map(|(_, d)| delta < d).unwrap_or(true) {
                            best = Some((index, delta));
                        }
                    }
                }
            }
        }
        match best {
            Some((index, _)) => used[index] = true,
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_doc() -> AirDoc {
        let mut doc = AirDoc::new("fbx", "tri.fbx");
        doc.nodes.push(AirNode {
            index: 0,
            name: "Root".to_string(),
            path: "Root".to_string(),
            parent: None,
            position: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            mesh: Some(0),
            skin: None,
        });
        doc.materials.push(AirMaterial {
            index: 0,
            name: "Skin".to_string(),
            base_color: [0.5, 0.25, 0.125, 1.0],
            metallic: 0.0,
            roughness: 0.75,
            ..Default::default()
        });
        let mut mesh = AirMesh::default();
        mesh.name = "tri".to_string();
        mesh.node = "Root".to_string();
        mesh.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        mesh.normals = vec![[0.0, 0.0, 1.0]; 3];
        mesh.uvs = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
        mesh.indices = vec![0, 1, 2];
        mesh.material_parts.push(MaterialPart {
            material: Some(0),
            material_name: "Skin".to_string(),
            triangle_offset: 0,
            triangle_count: 1,
        });
        mesh.aabb_min = [0.0, 0.0, 0.0];
        mesh.aabb_max = [1.0, 1.0, 0.0];
        mesh.source_vertex_count = 3;
        mesh.source_face_count = 1;
        mesh.source_triangle_count = 1;
        doc.meshes.push(mesh);
        doc.finalize();
        doc
    }

    #[test]
    fn fbx_round_trips_geometry_materials_and_node() {
        let doc = base_doc();
        let bytes = encode_fbx(&doc).expect("编码 FBX");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("; FBX 7.4.0 project file"));
        assert!(text.contains("FBXVersion: 7400"));
        let mut back = AirDoc::new("fbx", "export.fbx");
        let mut fetch = |_: &str| None;
        crate::fbx::import(&mut back, &bytes, "export.fbx", true, true, &mut fetch).expect("回读");
        assert_eq!(back.meshes.len(), 1);
        assert_eq!(back.meshes[0].positions, doc.meshes[0].positions);
        assert_eq!(back.meshes[0].uvs, doc.meshes[0].uvs);
        assert_eq!(back.meshes[0].indices, doc.meshes[0].indices);
        assert_eq!(back.materials.len(), 1);
        assert_eq!(back.materials[0].base_color[0..3], [0.5, 0.25, 0.125]);
        // ufbx 回读会在最前面补一个隐式根节点
        let root = back
            .nodes
            .iter()
            .find(|n| n.name == "Root")
            .expect("Root 节点");
        assert_eq!(root.position, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn euler_round_trips_arbitrary_rotations() {
        for (i, quat) in [
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.7071068, 0.7071068],
            [0.7071068, 0.0, 0.0, 0.7071068],
            [0.0, 0.7071068, 0.0, 0.7071068],
            [0.1, 0.2, 0.3, 0.9273618],
            [-0.4, 0.1, 0.2, 0.8907235],
        ]
        .into_iter()
        .enumerate()
        {
            let mut doc = base_doc();
            doc.nodes[0].rotation = quat;
            doc.nodes.push(AirNode {
                index: 1,
                name: format!("Child{i}"),
                path: format!("Root/Child{i}"),
                parent: Some(0),
                position: [0.0, 0.0, 0.0],
                rotation: quat,
                scale: [1.0, 1.0, 1.0],
                mesh: None,
                skin: None,
            });
            doc.finalize();
            // encode_fbx 内部会用导入器回读并校验每个节点的四元数
            encode_fbx(&doc).unwrap_or_else(|err| panic!("旋转 {quat:?} 往返失败：{err}"));
        }
    }

    #[test]
    fn rotation_animation_and_skinning_round_trip() {
        let mut doc = base_doc();
        doc.nodes[0].position = [0.0, 0.0, 0.0];
        doc.nodes[0].rotation = [0.0, 0.0, 0.0, 1.0];
        doc.meshes[0].joints = vec![[0, 1, 0, 0]; 3];
        doc.meshes[0].weights = vec![[1.0, 0.0, 0.0, 0.0]; 3];
        doc.meshes[0].skin = Some(0);
        doc.nodes[0].skin = Some(0);
        doc.nodes.push(AirNode {
            index: 1,
            name: "Bone".to_string(),
            path: "Root/Bone".to_string(),
            parent: Some(0),
            position: [0.0, 0.5, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            mesh: None,
            skin: None,
        });
        // 一致的绑定姿态：IBM = inverse(bone_world)
        let bone_world = local_matrix(&doc.nodes[1]);
        doc.skins.push(AirSkin {
            index: 0,
            name: "Rig".to_string(),
            joints: vec![0, 1],
            inverse_bind_matrices: vec![util::identity4(), util::mat4_invert(&bone_world)],
        });
        let mut rot = AirTrack {
            node: 1,
            property: "rotation".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: vec![0.0, 1.0 / 30.0, 2.0 / 30.0],
            values: vec![
                [0.0, 0.0, 0.0, 1.0],
                [0.0, 0.0, 0.258819, 0.9659258],
                [0.0, 0.0, 0.5, 0.8660254],
            ],
            ..Default::default()
        };
        rot.out_tangents = vec![[0.0; 4]; 3];
        rot.in_tangents = vec![[0.0; 4]; 3];
        let trans = AirTrack {
            node: 1,
            property: "translation".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: vec![0.0, 2.0 / 30.0],
            values: vec![[0.0, 0.5, 0.0, 0.0], [0.1, 0.6, 0.0, 0.0]],
            ..Default::default()
        };
        doc.animations.push(AirAnimation {
            name: "Wave".to_string(),
            duration: 2.0 / 30.0,
            tracks: vec![rot, trans],
            notifies: Vec::new(),
            root_motion: None,
        });
        doc.finalize();
        let bytes = encode_fbx(&doc).expect("编码 FBX");
        let mut back = AirDoc::new("fbx", "export.fbx");
        let mut fetch = |_: &str| None;
        crate::fbx::import(&mut back, &bytes, "export.fbx", true, true, &mut fetch).expect("回读");
        assert_eq!(back.skins.len(), 1);
        assert_eq!(back.skins[0].joints.len(), 2);
        assert_eq!(back.animations.len(), 1);
        assert_eq!(back.animations[0].name, "Wave");
        let bone_index = back
            .nodes
            .iter()
            .position(|node| node.name == "Bone")
            .expect("Bone 节点");
        let rot = back.animations[0]
            .tracks
            .iter()
            .find(|track| track.node as usize == bone_index && track.property == "rotation")
            .expect("旋转轨道");
        assert!(rot.times.len() >= 2, "旋转关键帧不足：{}", rot.times.len());
        let dot0: f32 = (0..4)
            .map(|i| rot.values[0][i] * [0.0, 0.0, 0.0, 1.0][i])
            .sum();
        let dot_end: f32 = (0..4)
            .map(|i| rot.values.last().unwrap()[i] * [0.0, 0.0, 0.5, 0.8660254][i])
            .sum();
        assert!(
            dot0.abs() > 0.995,
            "起始旋转 {first:?}",
            first = rot.values[0]
        );
        assert!(
            dot_end.abs() > 0.995,
            "结束旋转 {:?}",
            rot.values.last().unwrap()
        );
        let trans = back.animations[0]
            .tracks
            .iter()
            .find(|track| track.node as usize == bone_index && track.property == "translation")
            .expect("位移轨道");
        let start = trans.values[0];
        let end = *trans.values.last().unwrap();
        assert!(
            (start[0]).abs() < 2e-3 && (start[1] - 0.5).abs() < 2e-3 && (start[2]).abs() < 2e-3,
            "起始位移 {start:?}"
        );
        assert!(
            (end[0] - 0.1).abs() < 2e-3 && (end[1] - 0.6).abs() < 2e-3 && (end[2]).abs() < 2e-3,
            "结束位移 {end:?}"
        );
    }

    #[test]
    fn embedded_texture_round_trips() {
        let mut doc = base_doc();
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        doc.textures.push(AirTexture {
            index: 0,
            name: "base.png".to_string(),
            slot: slot::BASE_COLOR.to_string(),
            mime_type: "image/png".to_string(),
            width: Some(1),
            height: Some(1),
            bytes: 68,
            embedded: true,
            data_base64: Some(PNG.to_string()),
            source_path: None,
        });
        doc.materials[0].base_color_texture = Some(0);
        doc.finalize();
        let bytes = encode_fbx(&doc).expect("编码 FBX");
        let mut back = AirDoc::new("fbx", "export.fbx");
        let mut fetch = |_: &str| None;
        crate::fbx::import(&mut back, &bytes, "export.fbx", true, true, &mut fetch).expect("回读");
        assert_eq!(back.textures.len(), 1);
        assert!(back.textures[0].data_base64.is_some());
        assert_eq!(back.materials[0].base_color_texture, Some(0));
    }
}
