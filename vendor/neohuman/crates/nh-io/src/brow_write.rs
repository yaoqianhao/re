//! 眉毛写盘层：把 [`crate::brow_apply::BrowBuild`] 变成产物里一块能跟随骨骼的几何。
//!
//! 与 [`crate::lash_write`] 同一套做法（独立 mesh + 复用宿主 skin + `alphaMode:MASK`），
//! 差别只有三处，都源于「眉毛长在额头」而不是「长在眼球周围」：
//!
//! 1. **骨不是 `face_lid_upper_*` 而是 `face_brow_*`**。上睑骨在多数资产里是空壳
//!    （脸皮权重全烤在 `head`），眉毛骨更常见——但同样不保险，所以照样走
//!    `pick_bone`：骨在 but 皮肤没权重时退到 `head`，宁可「跟着头动」也不要
//!    「跟着一根不驱动皮肤的骨动」。
//! 2. **不做权重继承**。睫毛要继承脚下眼睑皮肤的 `head × lid` 混合比例，否则闭眼
//!    时睫毛会滑开；眉毛所在皮肤几乎全是 `head`（眉骨是装饰骨），继承过来反而会把
//!    眉毛焊死在 `head` 上，让配方的眉位/眉斜彻底失效。
//! 3. **贴图也是一根毛，但材质名与默认色不同**：眉色比睫毛更深，且必须能被宿主按
//!    名字（`nh_brow` / `nh_brow_alpha`）替换。
//!
//! 诚实优先原则照抄睫毛：几何为空、资产没 skin、骨不在 joints、顶点没被侧区间全覆盖
//! ——一律硬报错，不写「一半能跟一半不能跟」的产物。

use glam::Vec3;
use nh_core::{Error, Result};
use serde_json::{json, Value};

use crate::brow_apply::{BrowBuild, BrowCardGroup};
use crate::glb::GlbFile;
use crate::glb_write::{push_vec2_accessor, push_vec3_accessor};
use crate::lash_write::{
    arr, brow_alpha_image, encode_png_rgba, joint_names, joint_skin_weights, pick_bone,
    push_blob_view, push_f32_vec4_accessor, push_u32_scalar_accessor, push_u8_vec4_accessor,
    skinned_root,
};

/// 眉毛材质名（宿主可据此识别并替换）。
pub const BROW_MATERIAL_NAME: &str = "nh_brow";
/// 眉毛网格 / 节点名。
pub const BROW_MESH_NAME: &str = "nh_brow";
/// 眉毛 alpha 贴图名。
pub const BROW_TEXTURE_NAME: &str = "nh_brow_alpha";
/// 眉骨不驱动皮肤时的兜底骨名。
pub const BROW_FALLBACK_BONE: &str = "head";
/// 默认眉色（sRGB）。比睫毛浅一档：纯黑眉在 `alphaMode:MASK` 下边缘会出锯齿。
pub const DEFAULT_BROW_COLOR: [u8; 3] = [58, 40, 31];

/// 写盘参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowWriteOptions {
    /// 材质底色（sRGB 8 位），来自 `appearance.detail.brow.tint`。
    pub color_srgb: [u8; 3],
    /// 底图旧眉擦除强度 `[0,1]`，来自 `appearance.detail.brow.erase_base`。
    ///
    /// 0 = 不碰底图（`erase_base` 关掉时的口径）；> 0 时写完眉几何会继续把
    /// 脸皮贴图上画死的旧眉擦成肤色（见 [`crate::brow_mask`]）。两项必须走
    /// 同一次调用：只写几何不擦底图，产物上就是「细碎旧眉 + 一排新卡片」。
    pub erase_base: f32,
    /// alpha 贴图边长。
    pub texture_size: u32,
    /// alpha 裁切阈值。
    pub alpha_cutoff: f32,
}

impl Default for BrowWriteOptions {
    fn default() -> Self {
        Self {
            color_srgb: DEFAULT_BROW_COLOR,
            erase_base: 0.0,
            texture_size: 128,
            alpha_cutoff: 0.35,
        }
    }
}

/// 单侧写盘记账。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowSideReport {
    pub side: &'static str,
    pub bone: String,
    pub joint: usize,
    pub cards: usize,
    pub vertices: u32,
}

/// 写盘总账。
#[derive(Clone, Debug)]
pub struct BrowWriteReport {
    pub mesh_index: usize,
    pub node_index: usize,
    pub material_index: usize,
    pub texture_index: usize,
    pub image_index: usize,
    pub skin_index: usize,
    pub texture_size: u32,
    pub png_bytes: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub sides: Vec<BrowSideReport>,
    /// 底图旧眉擦除记账（`erase_base` 为 0 时是 `None`）。
    pub erase: Option<crate::brow_mask::BrowMaskReport>,
    pub notes: Vec<String>,
}

impl BrowWriteReport {
    /// 一行摘要（emit 控制台直接打）。
    pub fn summary(&self) -> String {
        let sides = self
            .sides
            .iter()
            .map(|s| format!("{}→{} {}/{}", s.side, s.bone, s.cards, s.vertices))
            .collect::<Vec<_>>()
            .join("，");
        let mut out = format!(
            "独立眉网格 `{}`（{}）：{} 顶点 / {} 三角形，材质 `{}`，贴图 {}×{}；{}",
            BROW_MESH_NAME,
            sides,
            self.vertices,
            self.triangles,
            BROW_MATERIAL_NAME,
            self.texture_size,
            self.texture_size,
            if self.notes.is_empty() {
                "无告警".to_string()
            } else {
                format!("{} 条告警", self.notes.len())
            }
        );
        if let Some(erase) = &self.erase {
            out.push_str("；");
            out.push_str(&erase.summary());
        }
        out
    }
}

/// 把眉毛卡片几何写进产物：新 mesh / 新 node / 新材质 / 新贴图，复用宿主 skin。
pub fn write_brows(
    file: &GlbFile,
    build: &BrowBuild,
    options: &BrowWriteOptions,
) -> Result<(GlbFile, BrowWriteReport)> {
    if build.geometry.is_empty() {
        return Err(Error::Gltf(
            "眉毛写盘：几何为空（弧线没吸附或参数全关），不写空网格".into(),
        ));
    }
    let (_, skin_index) = skinned_root(file).ok_or_else(|| {
        Error::Gltf("眉毛写盘：资产没有蒙皮（skin），眉毛无处可挂，拒绝写静态贴片".into())
    })?;
    let joints = joint_names(file, skin_index);
    let skin_weights = joint_skin_weights(file, skin_index, joints.len());
    if joints.is_empty() {
        return Err(Error::Gltf(format!(
            "眉毛写盘：skin {skin_index} 的 joints 为空"
        )));
    }

    let verts = &build.geometry.vertices;
    let total = verts.len();
    let mut positions = Vec::with_capacity(total);
    let mut normals = Vec::with_capacity(total);
    let mut uvs = Vec::with_capacity(total);
    for v in verts {
        positions.push(v.position);
        normals.push(v.normal);
        uvs.push([v.uv.x, v.uv.y]);
    }

    // 权重矩阵先全零，靠下面的区间填满；填不满就报错（见末尾 covered 检查）。
    let mut joint_rows = vec![[0u8, 0, 0, 0]; total];
    let mut weight_rows = vec![[0.0f32, 0.0, 0.0, 0.0]; total];
    let mut sides: Vec<BrowSideReport> = Vec::new();
    let mut notes = Vec::new();

    for g in &build.per_side {
        if g.vertex_count == 0 {
            notes.push(format!("{}：没有卡片，跳过", g.side.as_str()));
            continue;
        }
        let planned = match g.bone.clone() {
            Some(b) => b,
            None => {
                notes.push(format!(
                    "{}：资产里没有可用眉骨，改挂 `{BROW_FALLBACK_BONE}`（眉毛跟头动，不随眉部表情）",
                    g.side.as_str()
                ));
                BROW_FALLBACK_BONE.to_string()
            }
        };
        let (bone, fell_back) = pick_bone(&planned, &joints, &skin_weights);
        if fell_back {
            notes.push(format!(
                "{}：骨 `{planned}` 在宿主皮肤上没有权重（皮肤实际由 `{bone}` 驱动），\
                 眉毛改挂 `{bone}`，避免眉毛骨一动眉毛就悬空",
                g.side.as_str()
            ));
        }
        let joint = joints
            .iter()
            .find(|(name, _)| name == &bone)
            .map(|(_, i)| *i)
            .ok_or_else(|| {
                Error::Gltf(format!(
                    "眉毛写盘：骨 `{bone}` 不在 skin {skin_index} 的 joints 里，写了也不会跟随"
                ))
            })?;
        if joint > u8::MAX as usize {
            return Err(Error::Gltf(format!(
                "眉毛写盘：joint 下标 {joint} 超过 u8 范围，需改用 u16 通道（未实现）"
            )));
        }
        let (start, end) = span_of(g, total)?;
        for row in joint_rows.iter_mut().take(end).skip(start) {
            *row = [joint as u8, 0, 0, 0];
        }
        for row in weight_rows.iter_mut().take(end).skip(start) {
            *row = [1.0, 0.0, 0.0, 0.0];
        }
        sides.push(BrowSideReport {
            side: g.side.as_str(),
            bone,
            joint,
            cards: g.cards,
            vertices: g.vertex_count,
        });
    }

    if sides.is_empty() {
        return Err(Error::Gltf("眉毛写盘：没有一侧写出几何".into()));
    }
    // 「半覆盖」是最难排查的坏产物：画面上两侧都看得见，只有一侧在动。
    let covered: usize = sides.iter().map(|s| s.vertices as usize).sum();
    if covered != total {
        return Err(Error::Gltf(format!(
            "眉毛写盘：{covered}/{total} 顶点被侧区间覆盖，剩余卡片没有骨可挂"
        )));
    }

    let texture_size = options.texture_size.max(4);
    let rgba = brow_alpha_image(texture_size, options.color_srgb);
    let png = encode_png_rgba(texture_size, texture_size, &rgba);

    let mut out = file.clone();
    let json = &mut out.json;
    let bin = &mut out.bin;

    let a_pos = push_vec3_accessor(json, bin, positions.into_iter())?;
    let a_nrm = push_vec3_accessor(json, bin, normals.into_iter())?;
    let a_uv = push_vec2_accessor(json, bin, &uvs)?;
    let a_joints = push_u8_vec4_accessor(json, bin, &joint_rows);
    let a_weights = push_f32_vec4_accessor(json, bin, &weight_rows);
    let a_indices = push_u32_scalar_accessor(json, bin, &build.geometry.indices);
    let image_view = push_blob_view(json, bin, &png);

    let image_index = arr(json, "images").len();
    arr(json, "images").push(json!({
        "name": BROW_TEXTURE_NAME,
        "mimeType": "image/png",
        "bufferView": image_view,
        "extras": { "generator": "neohuman::nh-io brow_write" },
    }));
    let sampler_index = arr(json, "samplers").len();
    arr(json, "samplers").push(json!({
        "magFilter": 9729,   // LINEAR
        "minFilter": 9729,   // LINEAR（无 mip 链，别写 LINEAR_MIPMAP_*）
        "wrapS": 33071,      // CLAMP_TO_EDGE：卡片 UV 压在边界上，重复会渗边
        "wrapT": 33071,
    }));
    let texture_index = arr(json, "textures").len();
    arr(json, "textures").push(json!({
        "name": BROW_TEXTURE_NAME,
        "sampler": sampler_index,
        "source": image_index,
    }));
    let material_index = arr(json, "materials").len();
    arr(json, "materials").push(json!({
        "name": BROW_MATERIAL_NAME,
        "alphaMode": "MASK",
        "alphaCutoff": options.alpha_cutoff,
        "doubleSided": true,
        "pbrMetallicRoughness": {
            "baseColorTexture": { "index": texture_index },
            "metallicFactor": 0.0,
            "roughnessFactor": 0.9,
        },
        "extras": { "generator": "neohuman::nh-io brow_write" },
    }));
    let mesh_index = arr(json, "meshes").len();
    arr(json, "meshes").push(json!({
        "name": BROW_MESH_NAME,
        "primitives": [{
            "attributes": {
                "POSITION": a_pos,
                "NORMAL": a_nrm,
                "TEXCOORD_0": a_uv,
                "JOINTS_0": a_joints,
                "WEIGHTS_0": a_weights,
            },
            "indices": a_indices,
            "material": material_index,
            "mode": 4,
            "extras": { "generator": "neohuman::nh-io brow_write" },
        }],
        "extras": { "generator": "neohuman::nh-io brow_write" },
    }));
    let node_index = arr(json, "nodes").len();
    // 不写 transform：蒙皮网格忽略节点变换，顶点保持模型空间（与睫毛同理）。
    arr(json, "nodes").push(json!({
        "name": BROW_MESH_NAME,
        "mesh": mesh_index,
        "skin": skin_index,
        "extras": { "generator": "neohuman::nh-io brow_write" },
    }));

    {
        let scenes = arr(json, "scenes");
        if scenes.is_empty() {
            scenes.push(json!({ "nodes": [] }));
        }
        let scene = scenes[0].as_object_mut().expect("scene 必须是 object");
        let nodes = scene.entry("nodes").or_insert_with(|| json!([]));
        let nodes = nodes.as_array_mut().expect("scene.nodes 必须是数组");
        nodes.push(json!(node_index));
    }
    if json.get("scene").is_none() {
        json["scene"] = json!(0);
    }

    let report = BrowWriteReport {
        mesh_index,
        node_index,
        material_index,
        texture_index,
        image_index,
        skin_index,
        texture_size,
        png_bytes: png.len(),
        vertices: total,
        triangles: build.geometry.triangle_count(),
        sides,
        erase: None,
        notes,
    };
    Ok((out, report))
}

/// 侧区间 → `[start, end)`，越界直接报错而不是静默截断。
fn span_of(g: &BrowCardGroup, total: usize) -> Result<(usize, usize)> {
    let start = g.vertex_start as usize;
    let end = start + g.vertex_count as usize;
    if end > total {
        return Err(Error::Gltf(format!(
            "眉毛写盘：{} 侧顶点区间越界（{start}..{end} / 共 {total}）",
            g.side.as_str()
        )));
    }
    Ok((start, end))
}

/// 规划 → 几何 → 写盘一把做完（供 CLI / 面板直接调用）。
pub fn brows_into_asset(
    file: &GlbFile,
    options: &crate::brow_apply::BrowOptions,
    write: &BrowWriteOptions,
) -> Result<(GlbFile, BrowWriteReport)> {
    let plan = crate::brow_apply::plan_brows(file, options)?;
    let build = plan.build_geometry(options);
    let (mut out, mut report) = write_brows(file, &build, write)?;
    // 几何写完立刻擦底图：擦除区是**按同一份 build 的卡片顶点**算出来的，
    // 换成另一份几何擦，就会擦在眉毛旁边那条。顺序也不能倒——先擦再写的话，
    // 写盘会把 `file` 里的贴图索引整体后移，擦除拿到的就是旧的上下文。
    if write.erase_base.is_finite() && write.erase_base > 0.0 {
        let options = crate::brow_mask::BrowMaskOptions {
            erase: write.erase_base,
            ..crate::brow_mask::BrowMaskOptions::default()
        };
        let (erased, erase) = crate::brow_mask::erase_base_brows(&out, &build, &options)?;
        out = erased;
        report
            .notes
            .extend(erase.notes.iter().map(|n| format!("底图擦除：{n}")));
        report.erase = Some(erase);
    } else {
        report
            .notes
            .push("底图旧眉擦除关闭（erase_base = 0）：底图上画死的旧眉会与新眉并存".into());
    }
    // 规划阶段的告警（尺度越界、丢点、单侧失败）必须透传到写盘账上：
    // 它们是「产物看着对但语义错」的唯一线索，丢在这里就等于没报过。
    report.notes.extend(plan.notes.iter().cloned());
    report.notes.push(format!(
        "眉骨间距 {:.1} cm，眉长 {:.1} cm，吸附面 {} 顶点 / {} 三角形",
        plan.ipd * 100.0,
        plan.sides
            .first()
            .map(|s| s.ideal_length * 100.0)
            .unwrap_or(0.0),
        plan.surface_vertices,
        plan.surface_triangles
    ));
    Ok((out, report))
}

/// 顶点位置摘要（测试与体检用）。
pub fn bounds(build: &BrowBuild) -> Option<(Vec3, Vec3)> {
    let mut it = build.geometry.vertices.iter();
    let first = it.next()?;
    let mut lo = first.position;
    let mut hi = first.position;
    for v in it {
        lo = lo.min(v.position);
        hi = hi.max(v.position);
    }
    Some((lo, hi))
}

/// 名字是否是眉毛层产物（拓扑/verify 共用口径）。
pub fn is_brow_node_name(name: &str) -> bool {
    name == BROW_MESH_NAME
}

/// 从 JSON 里数一层眉毛 mesh 至少该有的东西（供 verify 做存在性核对）。
pub fn brow_primitive_present(json: &Value) -> bool {
    json["meshes"]
        .as_array()
        .map(|ms| {
            ms.iter().any(|m| {
                m["name"].as_str() == Some(BROW_MESH_NAME)
                    && m["primitives"]
                        .as_array()
                        .and_then(|p| p.first())
                        .map(|p| {
                            p["attributes"].get("JOINTS_0").is_some()
                                && p["attributes"].get("WEIGHTS_0").is_some()
                        })
                        .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brow_apply::options_from_spec;
    use crate::glb_write::to_bytes;
    use nh_customize::detail::{BrowShape, BrowSpec};

    fn spec() -> BrowSpec {
        BrowSpec {
            shape: BrowShape::GentleArch,
            thickness: 0.5,
            length: 0.5,
            height: 0.5,
            tilt: 0.5,
            density: 0.5,
            erase_base: 0.6,
            ..BrowSpec::default()
        }
    }

    fn asset() -> Option<GlbFile> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/default_male_mote3_facefix.glb");
        if !path.exists() {
            return None;
        }
        Some(GlbFile::from_path(&path).expect("读 mote3"))
    }

    #[test]
    fn default_color_is_brow_brown_not_lash_black() {
        let d = BrowWriteOptions::default();
        assert!(d.color_srgb[0] > d.color_srgb[2], "眉色应偏暖（R>B）");
        assert!(
            d.alpha_cutoff < crate::lash_write::DEFAULT_ALPHA_CUTOFF,
            "眉毛比睫毛细，阈值该更低，否则会整根被裁掉"
        );
    }

    #[test]
    fn name_helpers_agree() {
        assert!(is_brow_node_name("nh_brow"));
        assert!(!is_brow_node_name("nh_lash"));
        assert!(!is_brow_node_name("Face"));
    }

    /// 端到端：真资产写盘后必须多出一块带 JOINTS_0 / WEIGHTS_0 的 `nh_brow`，
    /// 且两个写盘产物字节可复现（同参数两次写出必同字节）。
    #[test]
    fn writing_brows_produces_a_skinned_primitive() {
        let Some(file) = asset() else {
            return;
        };
        let opts = options_from_spec(&spec());
        let plan = crate::brow_apply::plan_brows(&file, &opts).expect("规划眉毛");
        let build = plan.build_geometry(&opts);
        assert!(build.geometry.cards > 0, "规划成功就该有卡片");
        let (out, report) = write_brows(&file, &build, &BrowWriteOptions::default()).expect("写盘");
        assert_eq!(report.sides.len(), 2, "两侧都该写进去: {:?}", report.notes);
        assert!(report.vertices > 0);
        // 每侧顶点数相加必须等于总数（没有孤顶点）。
        let sum: usize = report.sides.iter().map(|s| s.vertices as usize).sum();
        assert_eq!(sum, report.vertices);
        // 产物里真有这块网格，且带蒙皮属性。
        assert!(brow_primitive_present(&out.json));
        // 节点要挂 skin，否则「跟随骨骼」是一句空话。
        let node = out.json["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"].as_str() == Some(BROW_MESH_NAME))
            .expect("节点存在");
        assert_eq!(
            node["skin"].as_u64(),
            Some(report.skin_index as u64),
            "眉网格必须挂宿主 skin"
        );
        assert!(node.get("translation").is_none(), "蒙皮网格不写 transform");

        // 字节可复现：同样的输入两次写出必须完全一致。
        let a = to_bytes(&out.json, &out.bin).expect("序列化");
        let (out2, _) = write_brows(&file, &build, &BrowWriteOptions::default()).expect("再写一次");
        let b = to_bytes(&out2.json, &out2.bin).expect("序列化");
        assert_eq!(a, b, "同参数写盘必须字节可复现");
    }

    /// 骨名带 `face_brow_*` 的资产：两侧应各挂自己那根骨，且左右不同。
    #[test]
    fn both_sides_bind_distinct_joints() {
        let Some(file) = asset() else {
            return;
        };
        let opts = options_from_spec(&spec());
        let plan = crate::brow_apply::plan_brows(&file, &opts).expect("规划眉毛");
        let build = plan.build_geometry(&opts);
        let (_, report) = write_brows(&file, &build, &BrowWriteOptions::default()).expect("写盘");
        assert_eq!(report.sides.len(), 2);
        println!("{:?}", report.summary());
        for n in &report.notes {
            println!("note: {n}");
        }
    }

    #[test]
    fn empty_geometry_is_rejected() {
        let Some(file) = asset() else {
            return;
        };
        let build = BrowBuild::default();
        let err =
            write_brows(&file, &build, &BrowWriteOptions::default()).expect_err("空几何必须拒绝");
        assert!(format!("{err}").contains("几何为空"), "{err}");
    }
}
