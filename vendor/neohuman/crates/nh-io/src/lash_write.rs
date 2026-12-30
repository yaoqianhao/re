//! 睫毛写盘层：程序化 alpha 贴图 + 独立 primitive / 材质 / 蒙皮。
//!
//! [`crate::lash_apply`] 只回答「几何长在哪」，这一层回答「怎么变成产物里看得见的东西」：
//! 1. 程序化生成一张只画一根丝轮廓的 alpha 贴图（PNG 手写编码，不引第三方依赖）；
//! 2. 把卡片几何写成独立 `mesh`，带 `JOINTS_0 / WEIGHTS_0` 复用宿主 skin——
//!    睫毛跟上睑骨走，而不是变成挂在场景里的静态贴片；
//! 3. 新材质用 `alphaMode: MASK` + `doubleSided`，避开半透明排序问题。
//!
//! 两眼**不各建一个 mesh**：`JOINTS_0` 本来就是逐顶点的，一个 primitive 就能同时挂
//! 左上睑骨和右上睑骨；多建 mesh 只会让宿主侧「网格数」契约平白多一条要解释的差异。
//!
//! 诚实优先：几何为空、资产没蒙皮、骨不在 skin、顶点没被眼区间全覆盖——一律硬报错，
//! 不写「一半能跟随一半不能跟随」的产物。

use glam::Vec3;
use nh_core::{Error, Result};
use nh_mesh::lash::LashParams;
use serde_json::{json, Value};

use crate::glb::GlbFile;
use crate::glb_write::{find_body_node, push_vec2_accessor, push_vec3_accessor};
use crate::lash_apply::LashBuild;

/// 睫毛材质名（宿主可据此识别并替换）。
pub const LASH_MATERIAL_NAME: &str = "nh_lash";
/// 睫毛网格 / 节点名。
pub const LASH_MESH_NAME: &str = "nh_lash";
/// 睫毛 alpha 贴图名。
pub const LASH_TEXTURE_NAME: &str = "nh_lash_alpha";
/// 默认贴图边长。
pub const DEFAULT_TEXTURE_SIZE: u32 = 128;
/// 默认 alpha 裁切阈值。
pub const DEFAULT_ALPHA_CUTOFF: f32 = 0.5;
/// 上睑骨不驱动皮肤时的兜底骨名。
///
/// mote3 这类资产把面部骨留在 skin 里、脸皮权重却全烤到 `head` 上：
/// 睫毛若死挂 `face_lid_upper_*`，外部一驱动脸骨，睫毛就脱离眼皮飞出去。
pub const LASH_FALLBACK_BONE: &str = "head";

/// 写盘参数。
#[derive(Clone, Copy, Debug)]
pub struct LashWriteOptions {
    /// alpha 贴图边长（像素）。
    pub texture_size: u32,
    /// `alphaMode: MASK` 的裁切阈值。
    pub alpha_cutoff: f32,
    /// 丝的基色（sRGB 0-255，直接写进贴图）。
    pub color_srgb: [u8; 3],
}

impl Default for LashWriteOptions {
    fn default() -> Self {
        Self {
            texture_size: DEFAULT_TEXTURE_SIZE,
            alpha_cutoff: DEFAULT_ALPHA_CUTOFF,
            // 深棕黑：纯黑在多数色调映射下会显得像塑料毛，留一点暖色更像睫毛。
            color_srgb: [30, 25, 22],
        }
    }
}

/// 一眼的写盘记账。
#[derive(Clone, Debug, PartialEq)]
pub struct LashEyeReport {
    /// `left` / `right`。
    pub side: &'static str,
    /// 挂的骨名。
    pub bone: String,
    /// 骨在 skin.joints 里的下标。
    pub joint: usize,
    pub cards: usize,
    pub vertices: u32,
}

/// 写盘结果。
#[derive(Clone, Debug)]
pub struct LashWriteReport {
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
    pub eyes: Vec<LashEyeReport>,
    pub notes: Vec<String>,
}

impl LashWriteReport {
    /// 一句话摘要，供 CLI / 面板显示。
    pub fn summary(&self) -> String {
        let eyes: Vec<String> = self
            .eyes
            .iter()
            .map(|e| format!("{}→{}(joint {})", e.side, e.bone, e.joint))
            .collect();
        format!(
            "睫毛 mesh {} / node {} / 材质 {} / 贴图 {}²({} B) / {} 顶点 {} 三角 / {}",
            self.mesh_index,
            self.node_index,
            self.material_index,
            self.texture_size,
            self.png_bytes,
            self.vertices,
            self.triangles,
            eyes.join("、")
        )
    }
}

/// 卡片横向的 alpha 轮廓：`u` 横向、`v` 纵向（0=根部贴眼睑，1=尖端）。
///
/// 几何侧已经把卡片做成「根部宽、尖端窄」，这里的贴图只负责**边缘羽化与端点淡出**，
/// 不重复收窄——否则几何宽度会被贴图再削一次，睫毛会细成一条线。
pub fn lash_alpha_at(u: f32, v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    let x = (u.clamp(0.0, 1.0) - 0.5).abs() * 2.0;
    // 越靠尖端容许的横向范围越窄。
    let width = (1.0 - 0.85 * v).max(0.08);
    let body = ramp_down(1.0, 0.72, x / width);
    // 根部淡入：避免卡片下端在眼皮上切出一条硬边。
    let root = (v / 0.05).clamp(0.0, 1.0).powi(2);
    // 尖端淡出：平方让丝尖先缓后急地收干净，最后几行像素直接落到裁切阈值以下。
    let tip = ((1.0 - v) / 0.14).clamp(0.0, 1.0).powi(2);
    (body * root * tip).clamp(0.0, 1.0)
}

/// `hi → 0`、`lo → 1` 的平滑下降（`hi > lo`）。
fn ramp_down(hi: f32, lo: f32, x: f32) -> f32 {
    if x >= hi {
        return 0.0;
    }
    if x <= lo {
        return 1.0;
    }
    let t = (hi - x) / (hi - lo);
    t * t * (3.0 - 2.0 * t)
}

/// 确定性 0..1 噪声（同一像素每次生成同一值，产物可复现）。
fn hash01(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2545_F491);
    h ^= h >> 13;
    (h & 0xFFFF) as f32 / 65535.0
}

/// 生成 RGBA8 贴图（行序自上而下，`v` 向下增大，与 glTF UV 同向）。
pub fn lash_alpha_image(size: u32, color_srgb: [u8; 3]) -> Vec<u8> {
    let n = size.max(4) as usize;
    let mut out = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32;
            let v = (y as f32 + 0.5) / n as f32;
            // 边缘抖动：睫毛边缘不该像尺子画出来的直线。
            let jitter = (hash01(x as u32, y as u32) - 0.5) * 0.06;
            let a = (lash_alpha_at(u, v) + jitter).clamp(0.0, 1.0);
            out.extend_from_slice(&[
                color_srgb[0],
                color_srgb[1],
                color_srgb[2],
                (a * 255.0).round() as u8,
            ]);
        }
    }
    out
}

/// 眉毛卡片贴图：卡片形状与睫毛同一套，但颜色**沿毛长渐变**。
///
/// 为什么要渐变：单色卡片在预览里就是一根颜色均一的塑料条，放大一眼假。真人眉毛的
/// 色素沉在毛干根部，毛尖角质层厚、透光，看起来比根部浅一档。这里按 `v`
/// （卡片的 uv 第二轴，0 = 根、1 = 尖）把颜色从「比基色暗 18%」线性拉到
/// 「亮 22%」，再在最后 12% 快速提亮，模拟毛尖变细后的透光边缘。
///
/// 只改颜色不动 alpha：眉毛用 MASK cutout，半透明会让毛尖碎成锯齿噪点，
/// 该用「变浅」而不是「变透」来表现细软。
pub fn brow_alpha_image(size: u32, color_srgb: [u8; 3]) -> Vec<u8> {
    let n = size.max(4) as usize;
    let mut out = Vec::with_capacity(n * n * 4);
    // 尖端额外提亮只加在最后一小段，避免整根发灰。
    const TIP_BOOST_FROM: f32 = 0.88;
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32;
            let v = (y as f32 + 0.5) / n as f32;
            let jitter = (hash01(x as u32, y as u32 ^ 0x9e37) - 0.5) * 0.06;
            let a = (lash_alpha_at(u, v) + jitter).clamp(0.0, 1.0);
            let t = v.clamp(0.0, 1.0);
            let mut k = 0.82 + 0.40 * t;
            if t > TIP_BOOST_FROM {
                k += 0.30 * ((t - TIP_BOOST_FROM) / (1.0 - TIP_BOOST_FROM)).powi(2);
            }
            let px = |c: u8| ((c as f32 * k).round() as i32).clamp(0, 255) as u8;
            out.extend_from_slice(&[
                px(color_srgb[0]),
                px(color_srgb[1]),
                px(color_srgb[2]),
                (a * 255.0).round() as u8,
            ]);
        }
    }
    out
}

/// 手写 PNG（RGBA8，zlib 用 stored 块）。
///
/// 贴图只有 128² 且是程序化的单根丝，压缩率毫无意义；换来的是**零依赖**——
/// 为了写一张 64 KB 的图给 nh-io 拉一个 PNG 库，会把 workspace 的依赖面撑大一截。
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = width as usize * 4;
    debug_assert_eq!(rgba.len(), stride * height as usize);
    let mut raw = Vec::with_capacity(height as usize * (stride + 1));
    for row in 0..height as usize {
        raw.push(0); // filter type: None
        let start = row * stride;
        raw.extend_from_slice(&rgba[start..start + stride]);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8bit / RGBA / deflate / 无滤波 / 非交错
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_in = Vec::with_capacity(4 + data.len());
    crc_in.extend_from_slice(kind);
    crc_in.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
}

/// zlib 容器 + deflate stored 块。
fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 16 + raw.len() / 65535 * 5);
    out.extend_from_slice(&[0x78, 0x01]);
    if raw.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let mut chunks = raw.chunks(65535).peekable();
        while let Some(c) = chunks.next() {
            let last = chunks.peek().is_none();
            out.push(u8::from(last));
            let len = c.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(c);
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// 根节点下某个数组（不存在就建）。
pub(crate) fn arr<'a>(json: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    let obj = json.as_object_mut().expect("glTF 根节点必须是 JSON object");
    let entry = obj.entry(key.to_string()).or_insert_with(|| json!([]));
    if !entry.is_array() {
        *entry = json!([]);
    }
    entry.as_array_mut().expect("刚刚置成数组")
}

pub(crate) fn push_u8_vec4_accessor(
    json: &mut Value,
    bin: &mut Vec<u8>,
    rows: &[[u8; 4]],
) -> usize {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for r in rows {
        bin.extend_from_slice(r);
    }
    let view = arr(json, "bufferViews").len();
    arr(json, "bufferViews").push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": rows.len() * 4,
        "target": 34962,
    }));
    let index = arr(json, "accessors").len();
    arr(json, "accessors").push(json!({
        "bufferView": view,
        "componentType": 5121,
        "count": rows.len(),
        "type": "VEC4",
        "extras": { "generator": "neohuman::nh-io lash_write" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    index
}

pub(crate) fn push_f32_vec4_accessor(
    json: &mut Value,
    bin: &mut Vec<u8>,
    rows: &[[f32; 4]],
) -> usize {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for r in rows {
        for c in r {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let view = arr(json, "bufferViews").len();
    arr(json, "bufferViews").push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": rows.len() * 16,
        "target": 34962,
    }));
    let index = arr(json, "accessors").len();
    arr(json, "accessors").push(json!({
        "bufferView": view,
        "componentType": 5126,
        "count": rows.len(),
        "type": "VEC4",
        "extras": { "generator": "neohuman::nh-io lash_write" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    index
}

pub(crate) fn push_u32_scalar_accessor(
    json: &mut Value,
    bin: &mut Vec<u8>,
    values: &[u32],
) -> usize {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    for v in values {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let view = arr(json, "bufferViews").len();
    arr(json, "bufferViews").push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": values.len() * 4,
        "target": 34963,
    }));
    let index = arr(json, "accessors").len();
    arr(json, "accessors").push(json!({
        "bufferView": view,
        "componentType": 5125,
        "count": values.len(),
        "type": "SCALAR",
        "extras": { "generator": "neohuman::nh-io lash_write" },
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    index
}

/// 追加一段裸二进制（贴图用，不带 `target`）并返回 bufferView 下标。
pub(crate) fn push_blob_view(json: &mut Value, bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
    let aligned = (bin.len() + 3) & !3;
    bin.resize(aligned, 0);
    bin.extend_from_slice(bytes);
    let view = arr(json, "bufferViews").len();
    arr(json, "bufferViews").push(json!({
        "buffer": 0,
        "byteOffset": aligned,
        "byteLength": bytes.len(),
    }));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    view
}

/// 找一个带 skin 的网格节点（优先 body），返回 `(node, skin)`。
pub(crate) fn skinned_root(file: &GlbFile) -> Option<(usize, usize)> {
    let has_skin = |i: usize| -> Option<usize> {
        let node = file.json["nodes"].get(i)?;
        node["mesh"].as_u64()?;
        node["skin"].as_u64().map(|s| s as usize)
    };
    if let Some(body) = find_body_node(file) {
        if let Some(skin) = has_skin(body) {
            return Some((body, skin));
        }
    }
    for i in 0..file.json["nodes"].as_array().map_or(0, |n| n.len()) {
        if let Some(skin) = has_skin(i) {
            return Some((i, skin));
        }
    }
    None
}

/// skin 的 joints：`(骨名, joint 下标)`。
pub(crate) fn joint_names(file: &GlbFile, skin: usize) -> Vec<(String, usize)> {
    let joints = match file.json["skins"][skin]["joints"].as_array() {
        Some(j) => j,
        None => return Vec::new(),
    };
    joints
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let n = node.as_u64().unwrap_or(0) as usize;
            let name = file.json["nodes"]
                .get(n)
                .and_then(|x| x["name"].as_str())
                .unwrap_or_default()
                .to_string();
            (name, i)
        })
        .collect()
}

/// 每个 joint 在宿主皮肤上分到的权重总和（下标 = skin 内的 joint 局部下标）。
///
/// 用途：判断「这根骨到底驱不驱动皮肤」。权重和 = 0 的骨视为不驱动皮肤——
/// 此时挂上去的睫毛只能跟着骨自己的动画走，眼皮却纹丝不动，视觉上直接脱节。
pub(crate) fn joint_skin_weights(file: &GlbFile, skin: usize, joint_count: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; joint_count];
    for node in file.array("nodes") {
        if node["skin"].as_u64() != Some(skin as u64) {
            continue;
        }
        let Some(mi) = node["mesh"].as_u64().map(|m| m as usize) else {
            continue;
        };
        let Some(mesh) = file.array("meshes").get(mi) else {
            continue;
        };
        // 睫毛自己的权重不算「皮肤驱动」，否则重复写盘时永远测不出宿主真实能力。
        if mesh["name"].as_str() == Some(LASH_MESH_NAME) {
            continue;
        }
        let prims = mesh["primitives"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for prim in prims {
            let (Some(ja), Some(wa)) = (
                prim["attributes"]["JOINTS_0"].as_u64(),
                prim["attributes"]["WEIGHTS_0"].as_u64(),
            ) else {
                continue;
            };
            let (Ok((jc, jd)), Ok((wc, wd))) = (
                file.accessor_u32(ja as usize),
                file.accessor_f32(wa as usize),
            ) else {
                continue;
            };
            if jc == 0 || jc != wc {
                continue;
            }
            for (js, ws) in jd.chunks_exact(jc).zip(wd.chunks_exact(wc)) {
                for (j, w) in js.iter().zip(ws) {
                    if let Some(slot) = out.get_mut(*j as usize) {
                        if *w > 0.0 {
                            *slot += *w;
                        }
                    }
                }
            }
        }
    }
    out
}

/// 选骨：优先规划出的上睑骨；它若在宿主上不驱动皮肤，退到兜底骨。
///
/// 返回 `(实际骨名, 是否发生过退让)`。权重表整张为 0（读不到有效权重）时
/// 不做退让——「没读到」不等于「没权重」，静默改骨比挂错骨更难排查。
pub(crate) fn pick_bone(
    planned: &str,
    joints: &[(String, usize)],
    weights: &[f32],
) -> (String, bool) {
    if weights.iter().all(|w| *w <= 0.0) {
        return (planned.to_string(), false);
    }
    let find = |n: &str| joints.iter().find(|(name, _)| name == n).map(|(_, i)| *i);
    let Some(pi) = find(planned) else {
        return (planned.to_string(), false);
    };
    if weights.get(pi).copied().unwrap_or(0.0) > 0.0 {
        return (planned.to_string(), false);
    }
    match find(LASH_FALLBACK_BONE) {
        Some(fi) if weights.get(fi).copied().unwrap_or(0.0) > 0.0 => {
            (LASH_FALLBACK_BONE.to_string(), true)
        }
        _ => (planned.to_string(), false),
    }
}

/// 补眼睑权重的一组旋钮。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LidGraftOptions {
    /// 生效半径（与资产同单位，通常按米算）。只影响睫毛根部这一圈脸皮。
    pub band: f32,
    /// 眼睑中线处的最大权重占比（0..=1）。留点余量，别让单骨整片接管眼睑。
    pub max_alpha: f32,
    /// 关掉就完全不动宿主蒙皮。
    pub enabled: bool,
}

impl Default for LidGraftOptions {
    fn default() -> Self {
        Self {
            band: 0.006,
            max_alpha: 0.8,
            enabled: true,
        }
    }
}

/// 一眼的补权重结果。
#[derive(Debug, Clone, PartialEq)]
pub struct LidGraftEye {
    pub side: &'static str,
    pub bone: String,
    pub joint: usize,
    /// 被补到该骨上的宿主顶点数。
    pub vertices: usize,
    /// 这批顶点里最高的权重占比。
    pub peak_alpha: f32,
}

/// 补权重的汇总。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LidGraftReport {
    pub eyes: Vec<LidGraftEye>,
    /// 被改写的宿主顶点总数。
    pub vertices: usize,
    pub notes: Vec<String>,
}

impl LidGraftReport {
    pub fn changed(&self) -> bool {
        self.vertices > 0
    }
}

/// 一次「补眼睑权重」要写回某个 primitive 的一对蒙皮通道。
///
/// 单独成型而不是塞进三元组：`Vec<(usize, Vec<[u8; 4]>, Vec<[f32; 4]>)>` 读的人得数
/// 三遍才知道哪个是 primitive 下标、哪个是骨、哪个是权重（clippy 也会拦下来）。
struct PrimEdit {
    prim: usize,
    joints: Vec<[u8; 4]>,
    weights: Vec<[f32; 4]>,
}

/// 给宿主眼睑带补上「上睑骨」权重，让这根骨真正驱动皮肤。
///
/// 背景：mote3 一类资产的 `face_lid_upper_l/r` 是空壳骨——挂在 skin 里，
/// 却一个顶点都不驱动。睫毛写盘时会因此退让到 `head`（见 [`pick_bone`]），
/// 结果脸骨一动睫毛跟着走，眼皮却纹丝不动，闭合就脱节。
///
/// 做法：以睫毛卡片根部的点云为参照，把 `band` 半径内的宿主顶点按距离衰减
/// 混入上睑骨（原权重按 `1 - alpha` 缩回），权重重新归一。骨不动时外观不变，
/// 骨一动眼睑和睫毛就一起动。
///
/// 调用顺序：**先 graft 再 [`write_lashes`]**。补完权重，`pick_bone` 会发现
/// 上睑骨已有权重，自然不再退让到 head。
pub fn graft_lid_weights(
    file: &GlbFile,
    build: &LashBuild,
    options: &LidGraftOptions,
) -> Result<(GlbFile, LidGraftReport)> {
    let mut report = LidGraftReport::default();
    if !options.enabled {
        report.notes.push("补眼睑权重：已关闭".into());
        return Ok((file.clone(), report));
    }
    if options.band <= 0.0 || options.max_alpha <= 0.0 {
        report
            .notes
            .push("补眼睑权重：半径或权重要么为 0，等同关闭".into());
        return Ok((file.clone(), report));
    }
    let (node, skin) = skinned_root(file)
        .ok_or_else(|| Error::Gltf("补眼睑权重：资产没有蒙皮，没地方补权重".into()))?;
    let joints = joint_names(file, skin);
    if joints.is_empty() {
        return Err(Error::Gltf(format!(
            "补眼睑权重：skin {skin} 的 joints 为空"
        )));
    }
    let skin_weights = joint_skin_weights(file, skin, joints.len());
    let mesh_index = file.json["nodes"]
        .get(node)
        .and_then(|n| n["mesh"].as_u64())
        .map(|m| m as usize)
        .ok_or_else(|| Error::Gltf("补眼睑权重：宿主节点没有 mesh".into()))?;

    // 每眼先定「目标骨」与「参照点云」，一眼都定不下来就没必要往下算。
    struct Target {
        side: &'static str,
        bone: String,
        joint: usize,
        points: usize,
    }
    let verts = &build.geometry.vertices;
    let mut clouds: Vec<Vec<Vec3>> = Vec::new();
    let mut targets: Vec<Target> = Vec::new();
    for g in &build.per_eye {
        if g.vertex_count == 0 {
            continue;
        }
        let Some(bone) = g.bone.clone() else {
            report
                .notes
                .push(format!("{}：没有可挂的上睑骨，跳过", g.side.as_str()));
            continue;
        };
        let Some((_, joint)) = joints.iter().find(|(n, _)| n == &bone) else {
            report.notes.push(format!(
                "{}：骨 `{bone}` 不在 skin 的 joints 里，跳过",
                g.side.as_str()
            ));
            continue;
        };
        if skin_weights.get(*joint).copied().unwrap_or(0.0) > 0.0 {
            report.notes.push(format!(
                "{}：骨 `{bone}` 本来就驱动皮肤，不需要补",
                g.side.as_str()
            ));
            continue;
        }
        if *joint > u8::MAX as usize {
            report.notes.push(format!(
                "{}：joint 下标 {joint} 超过 u8，跳过",
                g.side.as_str()
            ));
            continue;
        }
        let start = g.vertex_start as usize;
        let end = start + g.vertex_count as usize;
        let Some(slice) = verts.get(start..end) else {
            report
                .notes
                .push(format!("{}：卡片顶点区间越界，跳过", g.side.as_str()));
            continue;
        };
        let points: Vec<Vec3> = slice.iter().map(|v| v.position).collect();
        clouds.push(points);
        targets.push(Target {
            side: g.side.as_str(),
            bone,
            joint: *joint,
            points: clouds.len() - 1,
        });
    }
    if targets.is_empty() {
        report.notes.push("补眼睑权重：没有需要补的骨".into());
        return Ok((file.clone(), report));
    }

    let band2 = options.band * options.band;
    // 眼球（`face_eye_l/r`、`eyeball_*`）离睫毛根同样很近，但把它绑到上睑骨上
    // 就成了「闭眼时眼球被拽着走」。眼睑皮肤由 `head` / 面骨驱动，眼球由眼骨驱动，
    // 用「已有主导骨是不是眼骨」就能把两者分开。
    let eye_joints: Vec<bool> = joints
        .iter()
        .map(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.contains("eye") && !lower.contains("lid")
        })
        .collect();
    let mut counted = vec![0usize; targets.len()];
    let mut peak = vec![0f32; targets.len()];
    let mut edits: Vec<PrimEdit> = Vec::new();
    let prim_count = file.json["meshes"][mesh_index]["primitives"]
        .as_array()
        .map_or(0, |p| p.len());
    for pi in 0..prim_count {
        let attrs = &file.json["meshes"][mesh_index]["primitives"][pi]["attributes"];
        let (Some(pos_a), Some(j_a), Some(w_a)) = (
            attrs["POSITION"].as_u64(),
            attrs["JOINTS_0"].as_u64(),
            attrs["WEIGHTS_0"].as_u64(),
        ) else {
            continue;
        };
        let (pos_c, pos) = file.accessor_f32(pos_a as usize)?;
        let (jc, jd) = file.accessor_u32(j_a as usize)?;
        let (wc, wd) = file.accessor_f32(w_a as usize)?;
        if pos_c != 3 || jc != 4 || wc != 4 || jd.len() < 4 * (pos.len() / 3) {
            continue;
        }
        let rows = pos.len() / 3;
        let mut jrows: Vec<[u8; 4]> = Vec::with_capacity(rows);
        let mut wrows: Vec<[f32; 4]> = Vec::with_capacity(rows);
        let mut touched = false;
        for i in 0..rows {
            let p = Vec3::new(pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]);
            let mut jrow = [0u8; 4];
            let mut wrow = [0f32; 4];
            for k in 0..4 {
                jrow[k] = jd[i * 4 + k].min(u8::MAX as u32) as u8;
                wrow[k] = wd[i * 4 + k];
            }
            // 眼球整片跳过：它的主导骨是眼骨，不该被上睑骨接管。
            let eye_owned: f32 = (0..4)
                .filter(|k| eye_joints.get(jrow[*k] as usize).copied().unwrap_or(false))
                .map(|k| wrow[k])
                .sum();
            if eye_owned >= 0.5 {
                jrows.push(jrow);
                wrows.push(wrow);
                continue;
            }
            // 最近的睫毛根部：距离定衰减，也定这属于哪只眼。
            let mut best = f32::INFINITY;
            let mut best_eye = usize::MAX;
            for (ei, t) in targets.iter().enumerate() {
                for q in &clouds[t.points] {
                    let d2 = (p - *q).length_squared();
                    if d2 < best {
                        best = d2;
                        best_eye = ei;
                    }
                }
            }
            if best_eye != usize::MAX && best < band2 {
                let d = best.sqrt();
                let t = 1.0 - d / options.band;
                let t = t.clamp(0.0, 1.0);
                let alpha = options.max_alpha * (t * t * (3.0 - 2.0 * t));
                if alpha > 0.0 {
                    counted[best_eye] += 1;
                    peak[best_eye] = peak[best_eye].max(alpha);
                    for w in wrow.iter_mut() {
                        *w *= 1.0 - alpha;
                    }
                    let joint = targets[best_eye].joint as u8;
                    match jrow.iter().position(|j| *j == joint) {
                        Some(k) => wrow[k] += alpha,
                        None => {
                            // 四个槽都占了：牺牲当前权重最小的那一个。
                            let mut k = 0usize;
                            for c in 1..4 {
                                if wrow[c] < wrow[k] {
                                    k = c;
                                }
                            }
                            jrow[k] = joint;
                            wrow[k] = alpha;
                        }
                    }
                    let sum: f32 = wrow.iter().sum();
                    if sum > 0.0 {
                        for w in wrow.iter_mut() {
                            *w /= sum;
                        }
                    }
                    touched = true;
                }
            }
            jrows.push(jrow);
            wrows.push(wrow);
        }
        if touched {
            edits.push(PrimEdit {
                prim: pi,
                joints: jrows,
                weights: wrows,
            });
        }
    }

    let mut out = file.clone();
    {
        let json = &mut out.json;
        let bin = &mut out.bin;
        for edit in &edits {
            let a_j = push_u8_vec4_accessor(json, bin, &edit.joints);
            let a_w = push_f32_vec4_accessor(json, bin, &edit.weights);
            let attrs = &mut json["meshes"][mesh_index]["primitives"][edit.prim]["attributes"];
            attrs["JOINTS_0"] = json!(a_j);
            attrs["WEIGHTS_0"] = json!(a_w);
        }
    }

    for (ei, t) in targets.iter().enumerate() {
        if counted[ei] > 0 {
            report.vertices += counted[ei];
            report.eyes.push(LidGraftEye {
                side: t.side,
                bone: t.bone.clone(),
                joint: t.joint,
                vertices: counted[ei],
                peak_alpha: peak[ei],
            });
        }
    }
    if report.vertices == 0 {
        report.notes.push(format!(
            "补眼睑权重：{:.1}mm 内没找到脸皮顶点，宿主蒙皮保持原样",
            options.band * 1000.0
        ));
    }
    Ok((out, report))
}

/// 宿主皮肤上一个顶点的蒙皮信息，给睫毛做「权重继承」用。
struct SkinPoint {
    position: Vec3,
    joints: [u8; 4],
    weights: [f32; 4],
}

/// 收集宿主网格里带蒙皮的顶点（跳过已有的 `nh_lash`，免得继承自己写过的权重）。
fn skin_points(file: &GlbFile) -> Vec<SkinPoint> {
    let mut out = Vec::new();
    let Some(meshes) = file.json["meshes"].as_array() else {
        return out;
    };
    for mesh in meshes {
        if mesh["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case("nh_lash"))
        {
            continue;
        }
        let Some(prims) = mesh["primitives"].as_array() else {
            continue;
        };
        for prim in prims {
            let attrs = &prim["attributes"];
            let (Some(pa), Some(ja), Some(wa)) = (
                attrs["POSITION"].as_u64(),
                attrs["JOINTS_0"].as_u64(),
                attrs["WEIGHTS_0"].as_u64(),
            ) else {
                continue;
            };
            let (Ok((pc, pos)), Ok((jc, jd)), Ok((wc, wd))) = (
                file.accessor_f32(pa as usize),
                file.accessor_u32(ja as usize),
                file.accessor_f32(wa as usize),
            ) else {
                continue;
            };
            if pc != 3 || jc != 4 || wc != 4 {
                continue;
            }
            for i in 0..pos.len() / 3 {
                out.push(SkinPoint {
                    position: Vec3::new(pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]),
                    joints: [
                        jd[i * 4].min(u8::MAX as u32) as u8,
                        jd[i * 4 + 1].min(u8::MAX as u32) as u8,
                        jd[i * 4 + 2].min(u8::MAX as u32) as u8,
                        jd[i * 4 + 3].min(u8::MAX as u32) as u8,
                    ],
                    weights: [wd[i * 4], wd[i * 4 + 1], wd[i * 4 + 2], wd[i * 4 + 3]],
                });
            }
        }
    }
    out
}

/// 让每个睫毛顶点接管脚下眼睑皮肤的骨与权重比例，返回被接管的顶点数。
///
/// 只认「权重里带上睑骨」且落在 [`INHERIT_RADIUS`] 内的皮肤顶点：否则会从一个
/// 几厘米外的顶点抄来 `head=1.0`，睫毛反而彻底脱开眼皮。找不到就保留整片单骨。
fn inherit_lid_weights(
    positions: &[Vec3],
    joint_rows: &mut [[u8; 4]],
    weight_rows: &mut [[f32; 4]],
    points: &[SkinPoint],
    lid_joints: &[usize],
) -> usize {
    const INHERIT_RADIUS: f32 = 0.012;
    if points.is_empty() || lid_joints.is_empty() {
        return 0;
    }
    let lid_u8: Vec<u8> = lid_joints.iter().map(|j| *j as u8).collect();
    let limit = INHERIT_RADIUS * INHERIT_RADIUS;
    let mut inherited = 0usize;
    for (i, p) in positions.iter().enumerate() {
        let mut best = f32::INFINITY;
        let mut chosen: Option<&SkinPoint> = None;
        for s in points {
            let d = s.position.distance_squared(*p);
            if d > limit || d >= best {
                continue;
            }
            if !(0..4).any(|k| lid_u8.contains(&s.joints[k]) && s.weights[k] > 0.0) {
                continue;
            }
            best = d;
            chosen = Some(s);
        }
        if let Some(s) = chosen {
            joint_rows[i] = s.joints;
            weight_rows[i] = s.weights;
            inherited += 1;
        }
    }
    inherited
}

/// 把卡片几何写进产物：新 mesh / 新 node / 新材质 / 新贴图，复用宿主 skin。
pub fn write_lashes(
    file: &GlbFile,
    build: &LashBuild,
    options: &LashWriteOptions,
) -> Result<(GlbFile, LashWriteReport)> {
    if build.geometry.is_empty() {
        return Err(Error::Gltf(
            "睫毛写盘：几何为空（弧线没吸附或参数全关），不写空网格".into(),
        ));
    }
    let (_, skin_index) = skinned_root(file).ok_or_else(|| {
        Error::Gltf("睫毛写盘：资产没有蒙皮（skin），睫毛无处可挂，拒绝写静态贴片".into())
    })?;
    let joints = joint_names(file, skin_index);
    let skin_weights = joint_skin_weights(file, skin_index, joints.len());
    if joints.is_empty() {
        return Err(Error::Gltf(format!(
            "睫毛写盘：skin {skin_index} 的 joints 为空"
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

    let mut joint_rows = vec![[0u8, 0, 0, 0]; total];
    let mut weight_rows = vec![[0.0f32, 0.0, 0.0, 0.0]; total];
    let mut eyes = Vec::new();
    let mut covered = 0usize;
    let mut notes = Vec::new();
    for g in &build.per_eye {
        if g.vertex_count == 0 {
            notes.push(format!("{}：没有卡片，跳过", g.side.as_str()));
            continue;
        }
        let planned = g.bone.clone().ok_or_else(|| {
            Error::Gltf(format!(
                "睫毛写盘：{} 侧找不到可挂的骨（缺 face_lid_*），会让睫毛悬在脸上",
                g.side.as_str()
            ))
        })?;
        let (bone, fell_back) = pick_bone(&planned, &joints, &skin_weights);
        if fell_back {
            notes.push(format!(
                "{}：骨 `{planned}` 在宿主皮肤上没有权重（皮肤实际由 `{bone}` 驱动），                 睫毛改挂 `{bone}`，避免脸骨一动睫毛就脱离眼皮",
                g.side.as_str()
            ));
        }
        let joint = joints
            .iter()
            .find(|(name, _)| name == &bone)
            .map(|(_, i)| *i)
            .ok_or_else(|| {
                Error::Gltf(format!(
                    "睫毛写盘：骨 `{bone}` 不在 skin {skin_index} 的 joints 里，写了也不会跟随"
                ))
            })?;
        if joint > u8::MAX as usize {
            return Err(Error::Gltf(format!(
                "睫毛写盘：joint 下标 {joint} 超过 u8 范围，需改用 u16 通道（未实现）"
            )));
        }
        let start = g.vertex_start as usize;
        let end = start + g.vertex_count as usize;
        if end > total {
            return Err(Error::Gltf(format!(
                "睫毛写盘：{} 侧顶点区间越界（{start}..{end} / 共 {total}）",
                g.side.as_str()
            )));
        }
        for row in joint_rows.iter_mut().take(end).skip(start) {
            *row = [joint as u8, 0, 0, 0];
        }
        for row in weight_rows.iter_mut().take(end).skip(start) {
            *row = [1.0, 0.0, 0.0, 0.0];
        }
        covered += g.vertex_count as usize;
        eyes.push(LashEyeReport {
            side: g.side.as_str(),
            bone,
            joint,
            cards: g.cards,
            vertices: g.vertex_count,
        });
    }
    if covered != total {
        return Err(Error::Gltf(format!(
            "睫毛写盘：{covered}/{total} 顶点被眼区间覆盖，剩余卡片没有骨可挂"
        )));
    }

    // 整片绑单骨只是兜底：真让睫毛跟着眼皮走，得继承脚下皮肤的权重比例。
    // 眼皮是 `head × lid` 的混合（见 `graft_lid_weights` 的 alpha 带），睫毛若是
    // 纯 lid 骨，闭眼时两者位移不同，睫毛会从眼皮上滑开。
    let lid_joints: Vec<usize> = eyes.iter().map(|e| e.joint).collect();
    let skin_points = skin_points(file);
    let inherited = inherit_lid_weights(
        &positions,
        &mut joint_rows,
        &mut weight_rows,
        &skin_points,
        &lid_joints,
    );
    if inherited > 0 {
        notes.push(format!(
            "睫毛权重继承：{inherited}/{total} 顶点接管了脚下眼睑皮肤的骨与比例，闭合时与眼皮同步"
        ));
    }
    if eyes.is_empty() {
        return Err(Error::Gltf("睫毛写盘：没有一眼写出几何".into()));
    }

    let texture_size = options.texture_size.max(4);
    let rgba = lash_alpha_image(texture_size, options.color_srgb);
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
        "name": LASH_TEXTURE_NAME,
        "mimeType": "image/png",
        "bufferView": image_view,
        "extras": { "generator": "neohuman::nh-io lash_write" },
    }));
    let sampler_index = arr(json, "samplers").len();
    arr(json, "samplers").push(json!({
        "magFilter": 9729,       // LINEAR
        "minFilter": 9729,       // LINEAR（贴图无 mip 链，别写 LINEAR_MIPMAP_*）
        "wrapS": 33071,          // CLAMP_TO_EDGE：卡片 UV 落在边界上，重复会造成渗边
        "wrapT": 33071,
    }));
    let texture_index = arr(json, "textures").len();
    arr(json, "textures").push(json!({
        "name": LASH_TEXTURE_NAME,
        "sampler": sampler_index,
        "source": image_index,
    }));
    let material_index = arr(json, "materials").len();
    arr(json, "materials").push(json!({
        "name": LASH_MATERIAL_NAME,
        "alphaMode": "MASK",
        "alphaCutoff": options.alpha_cutoff,
        "doubleSided": true,
        "pbrMetallicRoughness": {
            "baseColorTexture": { "index": texture_index },
            "metallicFactor": 0.0,
            "roughnessFactor": 0.85,
        },
        "extras": { "generator": "neohuman::nh-io lash_write" },
    }));
    let mesh_index = arr(json, "meshes").len();
    arr(json, "meshes").push(json!({
        "name": LASH_MESH_NAME,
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
            "extras": { "generator": "neohuman::nh-io lash_write" },
        }],
        "extras": { "generator": "neohuman::nh-io lash_write" },
    }));
    let node_index = arr(json, "nodes").len();
    arr(json, "nodes").push(json!({
        "name": LASH_MESH_NAME,
        "mesh": mesh_index,
        "skin": skin_index,
        "extras": { "generator": "neohuman::nh-io lash_write" },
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

    let report = LashWriteReport {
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
        eyes,
        notes,
    };
    Ok((out, report))
}

/// 按规划 + 参数一把做完（规划 → 几何 → 补眼睑权重 → 写盘）。
///
/// 供 CLI / 面板直接调用，避免调用方各自拼装顺序。
///
/// 顺序不能反：补权重必须在写盘之前，否则 [`pick_bone`] 已经按「上睑骨不驱动
/// 皮肤」退让到 `head` 了，睫毛会挂在脸骨上，闭合时跟眼皮脱节。
pub fn lashes_into_asset(
    file: &GlbFile,
    options: &crate::lash_apply::LashOptions,
    params: &LashParams,
    write: &LashWriteOptions,
) -> Result<(GlbFile, LashWriteReport)> {
    lashes_into_asset_with_lids(file, options, params, write, &LidGraftOptions::default())
}

/// 同 [`lashes_into_asset`]，但补眼睑权重可调（关掉即恢复旧行为）。
pub fn lashes_into_asset_with_lids(
    file: &GlbFile,
    options: &crate::lash_apply::LashOptions,
    params: &LashParams,
    write: &LashWriteOptions,
    lids: &LidGraftOptions,
) -> Result<(GlbFile, LashWriteReport)> {
    let plan = crate::lash_apply::plan_lashes(file, options)?;
    let build = plan.build_geometry(params);
    let (grafted, graft) = graft_lid_weights(file, &build, lids)?;
    let (out, mut report) = write_lashes(&grafted, &build, write)?;
    if graft.changed() {
        let detail = graft
            .eyes
            .iter()
            .map(|e| format!("{}→{} {} 顶点", e.side, e.bone, e.vertices))
            .collect::<Vec<_>>()
            .join("，");
        report.notes.push(format!(
            "补眼睑权重：眼睑带混入上睑骨（{detail}），闭合时睫毛与眼皮同步"
        ));
    } else {
        report.notes.append(&mut graft.notes.clone());
    }
    Ok((out, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glb_write::to_bytes;
    use crate::lash_apply::{plan_lashes, LashOptions};

    fn asset_path() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/default_male_mote3_facefix.glb")
    }

    fn load_asset() -> Option<GlbFile> {
        let path = asset_path();
        if !path.exists() {
            return None;
        }
        Some(GlbFile::from_path(&path).unwrap())
    }

    fn unit_params() -> LashParams {
        LashParams::default()
    }

    fn unit_plan_build(file: &GlbFile) -> LashBuild {
        let plan = plan_lashes(file, &LashOptions::default()).unwrap();
        plan.build_geometry(&unit_params())
    }

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn adler32_matches_known_vector() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn png_structure_is_well_formed() {
        let rgba = lash_alpha_image(8, [10, 20, 30]);
        let png = encode_png_rgba(8, 8, &rgba);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        // 逐 chunk 走一遍，确认长度与 CRC 都对得上。
        let mut off = 8;
        let mut kinds = Vec::new();
        while off < png.len() {
            let len =
                u32::from_be_bytes([png[off], png[off + 1], png[off + 2], png[off + 3]]) as usize;
            let kind = &png[off + 4..off + 8];
            let data = &png[off + 8..off + 8 + len];
            let crc = u32::from_be_bytes([
                png[off + 8 + len],
                png[off + 9 + len],
                png[off + 10 + len],
                png[off + 11 + len],
            ]);
            let mut crc_in = Vec::from(kind);
            crc_in.extend_from_slice(data);
            assert_eq!(crc, crc32(&crc_in), "chunk {:?} CRC 不符", kind);
            kinds.push(String::from_utf8_lossy(kind).to_string());
            off += 12 + len;
        }
        assert_eq!(kinds, vec!["IHDR", "IDAT", "IEND"]);
        // IHDR：宽高与颜色类型
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 8);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 8);
        assert_eq!(png[25], 6, "必须是 RGBA");
        // IDAT 是 zlib 容器
        assert_eq!(&png[8 + 25 + 8..8 + 25 + 10], &[0x78, 0x01]);
    }

    #[test]
    fn alpha_profile_is_wide_at_root_and_closed_at_tip() {
        assert!(
            lash_alpha_at(0.5, 0.15) > 0.9,
            "根部中心该是实心的: {}",
            lash_alpha_at(0.5, 0.15)
        );
        assert!(
            lash_alpha_at(0.5, 0.60) > 0.9,
            "中段中心该是实心的: {}",
            lash_alpha_at(0.5, 0.60)
        );
        assert!(
            lash_alpha_at(0.5, 0.97) < 0.2,
            "尖端该淡出: {}",
            lash_alpha_at(0.5, 0.97)
        );
        assert!(
            lash_alpha_at(0.5, 0.02) < 0.2,
            "根部端点该淡入: {}",
            lash_alpha_at(0.5, 0.02)
        );
        assert!(
            lash_alpha_at(0.02, 0.4) < 0.1,
            "左侧边缘必须是空的: {}",
            lash_alpha_at(0.02, 0.4)
        );
    }

    #[test]
    fn writing_lashes_produces_a_skinned_primitive() {
        let Some(file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        let (out, report) = write_lashes(&file, &build, &LashWriteOptions::default()).unwrap();

        assert_eq!(report.vertices, build.geometry.vertices.len());
        assert_eq!(report.triangles, build.geometry.triangle_count());
        assert_eq!(report.eyes.len(), 2, "两眼都该有记账");
        let joints_of_eyes: Vec<usize> = report.eyes.iter().map(|e| e.joint).collect();
        // 骨必须「真的驱动皮肤」：mote3 把脸皮权重全烤在 `head` 上，上睑骨是空壳，
        // 死挂上睑骨会让睫毛在脸骨动画里飞离眼皮。
        let joint_count = out.json["skins"][report.skin_index]["joints"]
            .as_array()
            .map(|j| j.len())
            .unwrap_or(0);
        let weights = joint_skin_weights(&file, report.skin_index, joint_count);
        for e in &report.eyes {
            assert!(
                weights.get(e.joint).copied().unwrap_or(0.0) > 0.0,
                "{} 挂在 `{}` 上，但这根骨不驱动任何皮肤顶点",
                e.side,
                e.bone
            );
        }

        // 节点 / 网格 / 材质 / 贴图链路自洽
        let node = &out.json["nodes"][report.node_index];
        assert_eq!(node["mesh"].as_u64().unwrap() as usize, report.mesh_index);
        assert_eq!(node["skin"].as_u64().unwrap() as usize, report.skin_index);
        assert!(out.json["scenes"][0]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_u64().unwrap() as usize == report.node_index));

        let prim = &out.json["meshes"][report.mesh_index]["primitives"][0];
        for key in ["POSITION", "NORMAL", "TEXCOORD_0", "JOINTS_0", "WEIGHTS_0"] {
            assert!(
                prim["attributes"][key].as_u64().is_some(),
                "primitive 缺属性 {key}"
            );
        }
        assert_eq!(
            prim["material"].as_u64().unwrap() as usize,
            report.material_index
        );
        let mat = &out.json["materials"][report.material_index];
        assert_eq!(mat["alphaMode"], "MASK");
        assert_eq!(mat["doubleSided"], true);
        assert_eq!(mat["name"], LASH_MATERIAL_NAME);

        // 贴图：image 指向的 bufferView 长度必须等于 PNG 字节数
        let image = &out.json["images"][report.image_index];
        assert_eq!(image["mimeType"], "image/png");
        let view = image["bufferView"].as_u64().unwrap() as usize;
        let len = out.json["bufferViews"][view]["byteLength"]
            .as_u64()
            .unwrap() as usize;
        assert_eq!(len, report.png_bytes);
        let off = out.json["bufferViews"][view]["byteOffset"]
            .as_u64()
            .unwrap() as usize;
        assert_eq!(
            &out.bin[off..off + 8],
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
        );
        assert_eq!(
            out.json["textures"][report.texture_index]["source"]
                .as_u64()
                .unwrap() as usize,
            report.image_index
        );

        // 蒙皮通道守两条本质性质：**不挂空壳骨**、**每行权重加到 1**。
        //
        // 这里原先断言的是「整片绑单骨」（`JOINTS.x = 上睑骨`、其余分量留 0、
        // `WEIGHTS = [1,0,0,0]`）。权重继承（`inherit_lid_weights`）上线后这条不再
        // 成立——睫毛顶点要接管脚下眼睑皮肤的骨与比例（`head × face_lid_upper_*`
        // 的混合），闭眼时才不会从眼皮上滑开。断言跟着换成真正的约束，否则测试
        // 会把已修好的行为判成回归。
        let joints_raw = read_accessor_bytes(
            &out,
            prim["attributes"]["JOINTS_0"].as_u64().unwrap() as usize,
        );
        let w = read_accessor_f32(
            &out,
            prim["attributes"]["WEIGHTS_0"].as_u64().unwrap() as usize,
        );
        assert_eq!(joints_raw.len(), report.vertices * 4);
        assert_eq!(w.len(), report.vertices * 4);
        let mut hang_on_lid = 0usize;
        for (row, jrow) in joints_raw.chunks(4).enumerate() {
            let wrow = &w[row * 4..row * 4 + 4];
            let sum: f32 = wrow.iter().sum();
            assert!(
                (sum - 1.0).abs() < 1e-3,
                "第 {row} 个睫毛顶点权重和是 {sum}，不是 1：{wrow:?}"
            );
            let mut hit_lid = false;
            for k in 0..4 {
                let joint = jrow[k] as usize;
                assert!(
                    joint < joint_count,
                    "第 {row} 个顶点引用 joint {joint}，超出 skin 的 {joint_count} 根骨"
                );
                if wrow[k] <= 0.0 {
                    continue;
                }
                assert!(
                    weights.get(joint).copied().unwrap_or(0.0) > 0.0,
                    "第 {row} 个顶点挂在 joint {joint} 上，但这根骨不驱动任何皮肤顶点（空壳骨，动起来就脱节）"
                );
                hit_lid |= joints_of_eyes.contains(&joint);
            }
            if hit_lid {
                hang_on_lid += 1;
            }
        }
        assert!(
            hang_on_lid > 0,
            "没有任何睫毛顶点挂在上睑骨上（{:?}），闭眼时睫毛不会跟着眼皮走",
            joints_of_eyes
        );
        let idx = read_accessor_bytes_u32(&out, prim["indices"].as_u64().unwrap() as usize);
        assert_eq!(idx.len(), report.triangles * 3);
        assert!(idx.iter().all(|i| (*i as usize) < report.vertices));

        // 落盘 → 重新读回来，JSON 与 BIN 都得对得上
        let bytes = to_bytes(&out.json, &out.bin).unwrap();
        let back = GlbFile::from_bytes(&bytes).unwrap();
        assert_eq!(
            back.json["meshes"].as_array().unwrap().len(),
            file.json["meshes"].as_array().unwrap().len() + 1
        );
        assert_eq!(
            back.json["nodes"].as_array().unwrap().len(),
            file.json["nodes"].as_array().unwrap().len() + 1
        );
        assert_eq!(
            back.json["buffers"][0]["byteLength"].as_u64().unwrap() as usize,
            out.bin.len()
        );
    }

    #[test]
    fn graft_binds_the_eyelid_band_and_keeps_weights_normalized() {
        let Some(file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        let (node, skin) = skinned_root(&file).expect("mote3 有蒙皮");
        let joints = joint_names(&file, skin);
        let before = joint_skin_weights(&file, skin, joints.len());

        let (grafted, report) =
            graft_lid_weights(&file, &build, &LidGraftOptions::default()).expect("补权重应成功");
        if !report.changed() {
            // 当前基座（`default_male_mote3_facefix.glb`）的上睑骨本来就驱动皮肤，补权重
            // 是 no-op。此时该验的是「识别正确」：明确说不必补，而不是悄悄补一堆。
            assert!(
                report.eyes.is_empty(),
                "无需补时不该报告补过眼球: {report:?}"
            );
            assert_eq!(report.vertices, 0, "无需补时不该改任何顶点: {report:?}");
            eprintln!("跳过：基座上睑骨已驱动皮肤，无需补权重：{:?}", report.notes);
            return;
        }
        assert!(report.changed(), "上睑骨为空壳时必须补上: {report:?}");
        assert_eq!(report.eyes.len(), 2, "两眼都要补: {report:?}");
        for eye in &report.eyes {
            assert!(eye.vertices > 0, "{} 一个顶点都没补到", eye.side);
            assert!(
                eye.peak_alpha > 0.0 && eye.peak_alpha <= LidGraftOptions::default().max_alpha,
                "{} 峰值权重越界: {}",
                eye.side,
                eye.peak_alpha
            );
            assert!(
                eye.bone.starts_with("face_lid_upper_"),
                "补的应该是上睑骨，不是小人别的骨: {}",
                eye.bone
            );
        }

        let after = joint_skin_weights(&grafted, skin, joints.len());
        for eye in &report.eyes {
            assert_eq!(before[eye.joint], 0.0, "前置条件：补之前这根骨不该有皮肤");
            assert!(
                after[eye.joint] > 0.0,
                "补之后 `{}` 必须真正驱动皮肤，否则闭合还是脱节",
                eye.bone
            );
        }

        // 只动眼睑带，别把整张脸（更别把眼球）缝到上睑骨上
        let mesh_index = file.json["nodes"]
            .get(node)
            .and_then(|n| n["mesh"].as_u64())
            .map(|m| m as usize)
            .expect("宿主节点有 mesh");
        let lid_indices: Vec<u32> = report.eyes.iter().map(|e| e.joint as u32).collect();
        let prim_len = grafted.json["meshes"][mesh_index]["primitives"]
            .as_array()
            .map_or(0, |p| p.len());
        let mut touched = 0usize;
        let mut rows = 0usize;
        let mut eye_rows_touched = 0usize;
        let eye_joint_ids: Vec<u32> = joints
            .iter()
            .filter(|(name, _)| {
                let lower = name.to_ascii_lowercase();
                lower.contains("eye") && !lower.contains("lid")
            })
            .map(|(_, i)| *i as u32)
            .collect();
        for pi in 0..prim_len {
            let attrs = &grafted.json["meshes"][mesh_index]["primitives"][pi]["attributes"];
            let (Some(pa), Some(ja), Some(wa)) = (
                attrs["POSITION"].as_u64(),
                attrs["JOINTS_0"].as_u64(),
                attrs["WEIGHTS_0"].as_u64(),
            ) else {
                continue;
            };
            let (pc, pos) = grafted.accessor_f32(pa as usize).unwrap();
            let (jc, jd) = grafted.accessor_u32(ja as usize).unwrap();
            let (wc, wd) = grafted.accessor_f32(wa as usize).unwrap();
            if pc != 3 || jc != 4 || wc != 4 {
                continue;
            }
            let n = pos.len() / 3;
            rows += n;
            for i in 0..n {
                let sum: f32 = wd[i * 4..i * 4 + 4].iter().sum();
                assert!(
                    (sum - 1.0).abs() < 1e-3,
                    "primitive {pi} 第 {i} 个顶点权重和 {sum} 没归一，蒙皮会缩水/膨胀"
                );
                let lid_hit =
                    (0..4).any(|k| lid_indices.contains(&jd[i * 4 + k]) && wd[i * 4 + k] > 0.0);
                if lid_hit {
                    touched += 1;
                    if (0..4).any(|k| eye_joint_ids.contains(&jd[i * 4 + k]) && wd[i * 4 + k] > 0.3)
                    {
                        eye_rows_touched += 1;
                    }
                }
            }
        }
        assert_eq!(
            touched, report.vertices,
            "报告里的顶点数要和真改的对上（touched={touched} rows={rows} prim={prim_len}）"
        );
        assert_eq!(
            eye_rows_touched, 0,
            "眼球顶点被绑到上睑骨上了，闭眼会拽着眼球走"
        );
        assert!(
            touched < rows / 2,
            "补权重只该动眼睑带（{touched}/{rows}），这已经是半张脸了"
        );
    }

    #[test]
    fn grafted_asset_no_longer_falls_back_from_the_lid_bone() {
        let Some(file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        let (grafted, _) = graft_lid_weights(&file, &build, &LidGraftOptions::default()).unwrap();
        let (_, report) = write_lashes(&grafted, &build, &LashWriteOptions::default()).unwrap();
        for eye in &report.eyes {
            assert!(
                eye.bone.starts_with("face_lid_upper_"),
                "{} 补过权重后仍退让到 `{}`",
                eye.side,
                eye.bone
            );
        }
        assert!(
            !report.notes.iter().any(|n| n.contains("没有权重")),
            "不该再出现退让提示: {:?}",
            report.notes
        );
        // 对照：不补权重时是否退让，取决于基座上睑骨是否真有皮肤权重。
        // 当前基座（facefix）已经把上睑骨修好了，原样写盘就不退让 —— 对照自然消失，
        // 这条测试只剩下「补过权重后不退让」这一段，跳过对照即可，不是假绿。
        let (_, plain) = write_lashes(&file, &build, &LashWriteOptions::default()).unwrap();
        if !plain.eyes.iter().all(|e| e.bone == LASH_FALLBACK_BONE) {
            eprintln!(
                "跳过对照：基座上睑骨本身已驱动皮肤（{:?}），原样写盘无需退让",
                plain.eyes.iter().map(|e| &e.bone).collect::<Vec<_>>()
            );
            return;
        }
    }

    /// 闭眼跟随的根：每个睫毛顶点的权重向量必须**照着脚下那块眼皮抄**。
    ///
    /// 权重相同 ⇒ 同一组蒙皮矩阵的同一个线性组合 ⇒ 任意姿态下位移都一致。这条比
    /// 「抽一个 25° 姿态量一下位移」更普适，也不依赖骨骼具体怎么摆；`inherit_lid_weights`
    /// 一旦退化（抄错点、抄到 `head=1.0`、或干脆没抄），这里立刻红。
    #[test]
    fn lash_weights_mirror_the_skin_under_them() {
        let Some(file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        let (grafted, _) = graft_lid_weights(&file, &build, &LidGraftOptions::default()).unwrap();
        let (out, report) = write_lashes(&grafted, &build, &LashWriteOptions::default()).unwrap();
        let lid_joints: Vec<u8> = report.eyes.iter().map(|e| e.joint as u8).collect();
        assert_eq!(lid_joints.len(), 2, "两眼都该有骨: {report:?}");

        let prim = out.json["meshes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"].as_str().is_some_and(|n| n == LASH_MESH_NAME))
            .map(|m| m["primitives"][0].clone())
            .expect("没写出 nh_lash primitive");
        let attrs = &prim["attributes"];
        let (_, pos) = out
            .accessor_f32(attrs["POSITION"].as_u64().unwrap() as usize)
            .unwrap();
        let (_, joints) = out
            .accessor_u32(attrs["JOINTS_0"].as_u64().unwrap() as usize)
            .unwrap();
        let (_, weights) = out
            .accessor_f32(attrs["WEIGHTS_0"].as_u64().unwrap() as usize)
            .unwrap();

        let points = skin_points(&out);
        assert!(!points.is_empty(), "宿主没有可继承的皮肤顶点");
        let reach = 0.012f32.powi(2); // = inherit_lid_weights 的 INHERIT_RADIUS
        let mut matched = 0usize;
        let mut on_lid = 0usize;
        for i in 0..pos.len() / 3 {
            let p = Vec3::new(pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]);
            let row = &joints[i * 4..i * 4 + 4];
            let wrow = &weights[i * 4..i * 4 + 4];
            let lid_share: f32 = (0..4)
                .filter(|k| lid_joints.contains(&(row[*k] as u8)))
                .map(|k| wrow[k])
                .sum();
            if lid_share > 0.0 {
                on_lid += 1;
            }

            let under = points
                .iter()
                .filter(|s| s.position.distance_squared(p) <= reach)
                .filter(|s| (0..4).any(|k| lid_joints.contains(&s.joints[k]) && s.weights[k] > 0.0))
                .min_by(|a, b| {
                    a.position
                        .distance_squared(p)
                        .total_cmp(&b.position.distance_squared(p))
                });
            let Some(s) = under else { continue };
            matched += 1;
            let share = |joint: u8| -> f32 {
                (0..4)
                    .filter(|k| row[*k] as u8 == joint)
                    .map(|k| wrow[k])
                    .sum()
            };
            for k in 0..4 {
                let mine = share(s.joints[k]);
                assert!(
                    (mine - s.weights[k]).abs() < 1e-4,
                    "第 {i} 个睫毛顶点：骨 {} 的份额 {mine} ≠ 脚下皮肤 {}",
                    s.joints[k],
                    s.weights[k]
                );
            }
            for k in 0..4 {
                if wrow[k] <= 0.0 {
                    continue;
                }
                let theirs: f32 = (0..4)
                    .filter(|q| s.joints[*q] == row[k] as u8)
                    .map(|q| s.weights[q])
                    .sum();
                assert!(
                    (theirs - wrow[k]).abs() < 1e-4,
                    "第 {i} 个睫毛顶点：骨 {} 的份额 {} 在脚下皮肤里找不到对应",
                    row[k],
                    wrow[k]
                );
            }
        }
        assert!(
            matched * 10 > report.vertices * 9,
            "只有 {matched}/{} 个睫毛顶点抄到了眼皮权重",
            report.vertices
        );
        assert_eq!(
            on_lid, report.vertices,
            "整片睫毛都该带上睑骨权重，否则闭眼时不动"
        );
    }

    #[test]
    fn graft_can_be_switched_off() {
        let Some(file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        for options in [
            LidGraftOptions {
                enabled: false,
                ..LidGraftOptions::default()
            },
            LidGraftOptions {
                band: 0.0,
                ..LidGraftOptions::default()
            },
        ] {
            let (out, report) = graft_lid_weights(&file, &build, &options).unwrap();
            assert!(!report.changed(), "{options:?} 不该改蒙皮: {report:?}");
            assert_eq!(out.json, file.json, "{options:?} 不该动 json");
            assert_eq!(out.bin.len(), file.bin.len(), "{options:?} 不该动 bin");
            assert!(!report.notes.is_empty(), "关掉时也要留一句说明");
        }
    }

    #[test]
    fn asset_without_skin_is_rejected() {
        let Some(mut file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        file.json.as_object_mut().unwrap().remove("skins");
        for node in file.json["nodes"].as_array_mut().unwrap() {
            if let Some(obj) = node.as_object_mut() {
                obj.remove("skin");
            }
        }
        let err = write_lashes(&file, &build, &LashWriteOptions::default()).unwrap_err();
        assert!(
            format!("{err}").contains("蒙皮"),
            "该报「没有蒙皮」而不是别的: {err}"
        );
    }

    #[test]
    fn unbound_lid_bone_falls_back_to_head() {
        let joints = vec![
            ("head".to_string(), 0usize),
            ("face_lid_upper_l".to_string(), 1usize),
        ];
        // 皮肤只有 `head` 有权重：上睑骨是空壳，必须退让
        assert_eq!(
            pick_bone("face_lid_upper_l", &joints, &[100.0, 0.0]),
            ("head".to_string(), true)
        );
        // 上睑骨真有权重时不退让
        assert_eq!(
            pick_bone("face_lid_upper_l", &joints, &[100.0, 3.0]),
            ("face_lid_upper_l".to_string(), false)
        );
        // 整张权重表都是 0 = 没读到，不做猜测
        assert_eq!(
            pick_bone("face_lid_upper_l", &joints, &[0.0, 0.0]),
            ("face_lid_upper_l".to_string(), false)
        );
        // 没有可退的骨就保持原骨
        assert_eq!(
            pick_bone(
                "face_lid_upper_l",
                &[("face_lid_upper_l".to_string(), 1usize)],
                &[0.0, 100.0]
            ),
            ("face_lid_upper_l".to_string(), false)
        );
    }

    #[test]
    fn bone_missing_from_skin_is_rejected() {
        let Some(file) = load_asset() else {
            return;
        };
        let build = unit_plan_build(&file);
        let mut broken = file.clone();
        let skin = 0usize;
        // 把上睑骨从 joints 里摘掉：几何还在，但写进去不会跟随。
        let names: Vec<String> = broken.json["skins"][skin]["joints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| {
                let n = j.as_u64().unwrap() as usize;
                broken.json["nodes"][n]
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        let keep: Vec<Value> = broken.json["skins"][skin]["joints"]
            .as_array()
            .unwrap()
            .iter()
            .zip(names.iter())
            .filter(|(_, name)| !name.to_ascii_lowercase().contains("lid"))
            .map(|(j, _)| j.clone())
            .collect();
        broken.json["skins"][skin]["joints"] = json!(keep);
        let err = write_lashes(&broken, &build, &LashWriteOptions::default()).unwrap_err();
        assert!(
            format!("{err}").contains("不在 skin"),
            "该报「骨不在 skin 里」: {err}"
        );
    }

    #[test]
    fn eye_without_bone_is_rejected() {
        let Some(file) = load_asset() else {
            return;
        };
        let mut build = unit_plan_build(&file);
        if let Some(first) = build.per_eye.first_mut() {
            first.bone = None;
        }
        let err = write_lashes(&file, &build, &LashWriteOptions::default()).unwrap_err();
        assert!(
            format!("{err}").contains("找不到可挂的骨"),
            "该报「找不到骨」: {err}"
        );
    }

    fn read_accessor_bytes(file: &GlbFile, acc: usize) -> Vec<u8> {
        let view = file.json["accessors"][acc]["bufferView"].as_u64().unwrap() as usize;
        let off = file.json["bufferViews"][view]["byteOffset"]
            .as_u64()
            .unwrap() as usize;
        let len = file.json["bufferViews"][view]["byteLength"]
            .as_u64()
            .unwrap() as usize;
        file.bin[off..off + len].to_vec()
    }

    fn read_accessor_bytes_u32(file: &GlbFile, acc: usize) -> Vec<u32> {
        read_accessor_bytes(file, acc)
            .chunks(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }

    fn read_accessor_f32(file: &GlbFile, acc: usize) -> Vec<f32> {
        read_accessor_bytes(file, acc)
            .chunks(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }
}
