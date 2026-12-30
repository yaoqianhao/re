//! 眉毛几何层的**规划**：把「一条眉该长在哪、朝向哪、挂哪根骨」算出来。
//!
//! 分层与睫毛完全对称（`lash_apply` 规划 + `lash_write` 写盘 + `nh-mesh` 生成几何），
//! 理由也一样：规划要读资产（骨节点、脸皮三角形、面部朝向），写盘只碰 glTF 容器，
//! 两件事混在一个函数里，任何一侧的改动都会牵出一整片回归。
//!
//! 与睫毛最大的不同在于**朝向从哪来**。睫毛可以靠「眼球球心 + 眼周表面点」定出
//! `front`（脸只会在眼球前方张一圈，平均方向很稳）；眉毛没有这种结构——眉骨埋在
//! 皮下一圈全是皮，拿邻近点求平均会退化成零向量。所以这里改用两条眉骨：
//!
//! - `right`：左右眉骨连线（横向必然如此）；
//! - `front`：**头部质心指向眉骨中点**的方向。眉骨是长在头表面的，从头的中心指向
//!   眉骨的方向必然朝外且略带前倾，既不依赖眼球，也不吃「Z 朝前 / Y 朝上」这类
//!   只对某一家导出器成立的约定；
//! - `up`：`right × front`（右手系），再按「头在身体上方」校一次符号。
//!
//! 眉弧的尺度也不写死毫米：整条弧按**两眉骨间距**缩放（真人眉长约该间距的 0.78 倍），
//! 于是同一份配方能同时落在 1.6 m 女性头模与 2 m 男性头模上。

use crate::glb::GlbFile;
use crate::glb_write::{read_mesh_indices, read_mesh_vertices_in_node_space};
use crate::lash_apply::{is_eye_node, mesh_nodes, MeshNode};
use glam::Vec3;
use nh_core::{Error, Result};
use nh_customize::{BrowShape, BrowSpec};
use nh_mesh::brow::{build_brows, BrowArc, BrowGeometry, BrowParams, BrowSample, BrowStyle};
use nh_mesh::proximity::SurfaceIndex;

/// 眉长相对「两眉骨间距」的比例。真人眉长约 5 cm、眉骨间距约 6.3 cm，取 0.78。
const LENGTH_PER_IPD: f32 = 0.78;

/// 眉带下缘到**上睑缘**的距离，相对两眉骨间距。
///
/// 这是本轮修的「眉位偏高」的判据：mote3 的 `face_brow_l/r` 落在眉骨嵴**顶上**，
/// 直接拿它当锚点等于把眉毛钉在眶上缘最高处——实测该点到上睑 2.9 cm，
/// 真人只有 1.0～1.5 cm（≈0.16～0.23 倍 IPD）。渲染出来就是"眉毛悬在眼睛上方"，
/// 视觉上显得凶且不像人。取 0.15 落在解剖区间内侧，配合 `arch/2` 正好让**下缘**
/// 而非中心对上这个间距。
const BROW_LID_GAP_PER_IPD: f32 = 0.15;

/// 弧高相对眉长的比例区间（`height` 参数 0→1 映射到这两端）。
const ARCH_LOW: f32 = 0.06;
const ARCH_HIGH: f32 = 0.20;

/// 眉尾抬升相对眉长的**最大**量（`tilt` 从 0.5 往两端各取一半）。
const TILT_RANGE: f32 = 0.18;

/// 峰位左右移动的可达范围：`peak` 0→1 把弧的峰从眉长 25% 处推到 71% 处。
///
/// 用**指数**而不是线性插值，是因为峰位本质上是「参数域上的位置」，
/// 对 `arch_profile(u)` 做 `u -> u^k` 的幂扭曲，峰位移动量与 `k` 的几何关系
/// 才和人的直觉一致（拖一格，弧顶挪一格）。
const PEAK_WARP: f32 = 2.0;

/// 眉距相对眉骨间距的**最大**单侧位移比例（`gap` 0→1 使两眉头相向靠近 ±15% 间距）。
const GAP_RANGE: f32 = 0.15;

/// 上下/前后偏移相对眉长的**最大**位移比例（`off_y` / `off_z` 0→1）。
///
/// 取眉长的 0.3 倍：成年眉长约 5 cm，于是单侧最大 ±1.5 cm —— 足够把眉毛从
/// 「压在眉骨上」挪到「额下边缘」，再大就会脱离眉骨、被皮面法线带歪。
const OFFSET_PER_LENGTH: f32 = 0.30;

/// 理想弧沿脸朝向推出的距离（米）。眉骨在皮下，必须在皮肤外侧起射线才能回打到眉区，
/// 3 cm 覆盖任何成年头模的眉部皮下深度。
const PROBE_OUT: f32 = 0.03;

/// 眉区参与吸附的脸皮三角形半径 = 该系数 × 眉长。
const PATCH_PER_LENGTH: f32 = 1.4;

/// 一侧眉。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowSide {
    Left,
    Right,
}

impl BrowSide {
    /// 小写字符串（与契约 / 报告共用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// 沿 `right` 轴的符号（`Left` 一侧为正）。
    fn sign(self) -> f32 {
        match self {
            Self::Left => 1.0,
            Self::Right => -1.0,
        }
    }
}

/// 面部基向量（眉毛版）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowBasis {
    /// 左 → 右。
    pub right: Vec3,
    /// 下 → 上。
    pub up: Vec3,
    /// 脸内 → 脸外。
    pub front: Vec3,
}

/// 规划参数。标量全为**相对量**，理由同睫毛：跨资产只有相对量站得住。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowOptions {
    pub style: BrowStyle,
    pub thickness: f32,
    pub length: f32,
    pub height: f32,
    pub tilt: f32,
    pub density: f32,
    /// 峰位：0.5 = 各档位的原生峰位，向两端把弧顶往眉头/眉尾推。
    pub peak: f32,
    /// 眉距：0.5 = 落在眉骨原位，大于 0.5 两眉分开、小于 0.5 靠近。
    pub gap: f32,
    /// 上下偏移（沿面部 `up`；贴皮前施加，会跟着皮面走）。
    pub off_y: f32,
    /// 前后偏移（沿面部 `front`；**贴皮之后**施加，否则会被贴皮射线吃掉）。
    pub off_z: f32,
    /// 顺毛上偏量（几何层参数，配方不暴露）。
    pub sweep_up: f32,
    /// 每条眉的采样点数（弧上取多少个理想点去打射线）。
    pub samples: usize,
    /// 吸附允许的最大偏离（米）；超过视为该点没贴上。
    pub max_gap: f32,
    /// 头部半径（米），用于把顶点分成「头」与「身体」两堆。
    pub head_radius: f32,
}

impl Default for BrowOptions {
    fn default() -> Self {
        Self {
            style: BrowStyle::GentleArch,
            thickness: 0.5,
            length: 0.5,
            height: 0.5,
            tilt: 0.5,
            density: 0.5,
            peak: 0.5,
            gap: 0.5,
            off_y: 0.5,
            off_z: 0.5,
            sweep_up: 0.42,
            samples: 15,
            max_gap: 0.02,
            head_radius: 0.16,
        }
    }
}

/// 配方档位 → 几何档位。
///
/// `None` 没有几何对应（代表「不画自定义眉，保留底图」），调用方不该走到这里；
/// 兜底返回 `GentleArch` 而不是 panic：宁可多长一层常规眉，也不能让整单 emit 报废。
pub fn mesh_style(shape: BrowShape) -> BrowStyle {
    match shape {
        BrowShape::Straight => BrowStyle::Straight,
        BrowShape::Arch => BrowStyle::Arch,
        BrowShape::Round => BrowStyle::Round,
        BrowShape::Angled => BrowStyle::Angled,
        BrowShape::Flat => BrowStyle::Flat,
        BrowShape::Willow => BrowStyle::Willow,
        BrowShape::Sword => BrowStyle::Sword,
        BrowShape::Crescent => BrowStyle::Crescent,
        BrowShape::None | BrowShape::GentleArch => BrowStyle::GentleArch,
    }
}

/// 配方规格 → 规划参数。
///
/// `height` / `tilt` 在配方里是 `[0,1]` 的相对量（0.5 = 原位），几何层也吃相对量，
/// 所以这里只做档位映射，不做毫米换算——换算发生在 [`plan_brows`] 里，因为它需要
/// 先从资产里量出眉骨间距。
pub fn options_from_spec(spec: &BrowSpec) -> BrowOptions {
    BrowOptions {
        style: mesh_style(spec.shape),
        thickness: spec.thickness.clamp(0.0, 1.0),
        length: spec.length.clamp(0.0, 1.0),
        height: spec.height.clamp(0.0, 1.0),
        tilt: spec.tilt.clamp(0.0, 1.0),
        density: spec.density.clamp(0.0, 1.0),
        peak: spec.peak.clamp(0.0, 1.0),
        gap: spec.gap.clamp(0.0, 1.0),
        off_y: spec.off_y.clamp(0.0, 1.0),
        off_z: spec.off_z.clamp(0.0, 1.0),
        ..BrowOptions::default()
    }
}

/// 卡片几何生成参数（由规划参数 + 资产尺度换算而来）。
pub fn params_from_options(options: &BrowOptions) -> BrowParams {
    BrowParams {
        style: options.style,
        thickness: options.thickness,
        length: options.length,
        density: options.density,
        sweep_up: options.sweep_up,
    }
}

/// 一侧眉的规划结果。
#[derive(Clone, Debug)]
pub struct BrowSidePlan {
    pub side: BrowSide,
    /// 挂的骨名；`None` = 资产里没有 `face_brow_*`，几何改挂 `head`。
    pub bone: Option<String>,
    /// 吸附后的真实弧线（模型空间）。
    pub arc: BrowArc,
    /// 理想采样点数。
    pub sampled: usize,
    /// 没贴上的采样点数（射线打空或被 `max_gap` 拒收）。
    pub dropped: usize,
    /// 理想弧长（米，贴皮前）。
    pub ideal_length: f32,
}

impl BrowSidePlan {
    /// 贴皮后的实际弧长（米）。
    pub fn arc_length(&self) -> f32 {
        self.arc.arc_length()
    }
}

/// 整副眉的规划结果。
#[derive(Clone, Debug)]
pub struct BrowPlan {
    pub basis: BrowBasis,
    pub sides: Vec<BrowSidePlan>,
    /// 两眉骨间距（米）——全部尺度的来源，报告里要能看见。
    pub ipd: f32,
    /// 参与吸附的脸皮顶点数。
    pub surface_vertices: usize,
    /// 参与吸附的脸皮三角形数。
    pub surface_triangles: usize,
    pub notes: Vec<String>,
}

/// 一侧的卡片区间：写盘按这个区间整根赋骨。
#[derive(Clone, Debug)]
pub struct BrowCardGroup {
    pub side: BrowSide,
    pub bone: Option<String>,
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub index_start: u32,
    pub index_count: u32,
    pub cards: usize,
}

/// 几何 + 逐侧区间。
#[derive(Clone, Debug, Default)]
pub struct BrowBuild {
    pub geometry: BrowGeometry,
    pub per_side: Vec<BrowCardGroup>,
}

impl BrowPlan {
    /// 按参数现生成几何。权重不在这里给（`Vertex` 不含权重），调用方按
    /// [`BrowBuild::per_side`] 的区间整侧挂骨。
    pub fn build_geometry(&self, options: &BrowOptions) -> BrowBuild {
        let params = params_from_options(options);
        let mut build = BrowBuild::default();
        for side in &self.sides {
            let g = build_brows(&side.arc, &params);
            let vertex_start = build.geometry.vertices.len() as u32;
            let index_start = build.geometry.indices.len() as u32;
            build.geometry.vertices.extend(g.vertices.iter().copied());
            build
                .geometry
                .indices
                .extend(g.indices.iter().map(|i| i + vertex_start));
            build.geometry.cards += g.cards;
            build.per_side.push(BrowCardGroup {
                side: side.side,
                bone: side.bone.clone(),
                vertex_start,
                vertex_count: g.vertices.len() as u32,
                index_start,
                index_count: g.indices.len() as u32,
                cards: g.cards,
            });
        }
        build
    }
}

/// 名字像眉骨的节点（`face_brow_l` / `brow_L` / `eyebrow.R`）。
///
/// **不靠名字决定左右**：mote3 的 `face_brow_l` 实际落在 `-x` 侧（与网格左右镜像），
/// 所以名字只用来记审计，分侧以坐标为唯一依据。同一个坑在睫毛那边已经踩过一次
/// （见 `lash_apply::lid_bones`）。
fn brow_bones(file: &GlbFile) -> Vec<(String, Vec3)> {
    let Some(nodes) = file.json["nodes"].as_array() else {
        return Vec::new();
    };
    let world = crate::verify::world_matrices(nodes);
    let mut out = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Some(name) = n["name"].as_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.contains("brow") || lower.contains("eyebrow")) {
            continue;
        }
        if lower.contains("lash") {
            continue;
        }
        if let Some(m) = world.get(i) {
            out.push((name.to_string(), m.w_axis.truncate()));
        }
    }
    out
}

/// 挑出两根眉骨，返回 (左, 右) 与间距。
///
/// 多于两根时取彼此最远的一对：有些资产会额外挂 `brow_inner` / `brow_outer` 辅助骨，
/// 最远的一对才是左右主骨。
fn pick_brow_pair(bones: &[(String, Vec3)], right: Vec3) -> Option<(usize, usize, f32)> {
    if bones.len() < 2 {
        return None;
    }
    let mut best: Option<(usize, usize, f32)> = None;
    for i in 0..bones.len() {
        for j in (i + 1)..bones.len() {
            let a = bones[i].1;
            let b = bones[j].1;
            // 必须分居两侧，否则「最远的一对」可能落在同一侧的两个辅助骨上。
            let sa = a.dot(right);
            let sb = b.dot(right);
            if sa.signum() == sb.signum() {
                continue;
            }
            let d = a.distance(b);
            if best.is_none_or(|(_, _, bd)| d > bd) {
                best = Some((i, j, d));
            }
        }
    }
    best
}

/// 上睑骨骼（世界位置）。
///
/// 只认 `upper` 不认 `lower`：下睑比上睑低 1 cm 左右，拿错一侧眉位会整体偏高。
/// 名字里同时出现 `bow` 的排除（有的 rig 有 `face_lid_upper_brow_l` 之类辅助骨，
/// 那是眉骨命名撞车，不是睑缘）。
fn upper_lid_bones(file: &GlbFile) -> Vec<(String, Vec3)> {
    let Some(nodes) = file.json["nodes"].as_array() else {
        return Vec::new();
    };
    let world = crate::verify::world_matrices(nodes);
    let mut out = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Some(name) = n["name"].as_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.contains("lid") || lower.contains("eyelid")) || !lower.contains("upper") {
            continue;
        }
        if lower.contains("brow") {
            continue;
        }
        if let Some(m) = world.get(i) {
            out.push((name.to_string(), m.w_axis.truncate()));
        }
    }
    out
}

/// 挑出与 `anchor` 同侧（沿 `right` 同号）最近的上睑骨。
///
/// 同侧优先、最近次之：个别资产会给上睑挂 `inner`/`outer` 两根，取最近的那根
/// 才贴近该侧眉弧中点的真实睑缘高度；两侧都不对号时回退到全局最近。
fn nearest_upper_lid(lids: &[(String, Vec3)], anchor: Vec3, right: Vec3) -> Option<(String, Vec3)> {
    let want = (anchor).dot(right).signum();
    let mut best: Option<(String, Vec3, f32)> = None;
    for (name, p) in lids {
        let s = p.dot(right).signum();
        // 同侧加一个「近」的偏置：把距离压到 1/4，同侧骨就总排在异侧之前。
        let d = p.distance(anchor) * if s == want { 0.25 } else { 1.0 };
        if best.as_ref().is_none_or(|(_, _, bd)| d < *bd) {
            best = Some((name.clone(), *p, d));
        }
    }
    best.map(|(n, p, _)| (n, p))
}

/// 眉弧的理想点（贴皮前）：沿 `right` 铺开、按档位曲线抬高、按 `tilt` 斜置。
///
/// `arch_height` 是**全高**（峰到谷的落差），落点时取 `(profile - 0.5) * arch_height`，
/// 于是 `profile` 的两端与峰值分别落在基线的上下各半——眉骨锚点因此大致居中，
/// 不会被整条弧顶到额头上去。
///
/// `peak` 不另建曲线，而是对参数域做幂扭曲 `u -> u^k` 再喂给 `arch_profile`：
/// 档位曲线本身不变（不同眉型的弧度手感保留），弧顶沿眉长滑动。`k=1` 即原位，
/// 这是唯一能让「换峰位不改弧高」的做法——直接改 lift 会让峰变高或变矮。
#[allow(clippy::too_many_arguments)]
fn brow_ideal_points(
    anchor: Vec3,
    side: BrowSide,
    length: f32,
    arch_height: f32,
    tilt: f32,
    peak: f32,
    off_y: f32,
    basis: &BrowBasis,
    samples: usize,
    style: BrowStyle,
) -> Vec<Vec3> {
    let n = samples.max(2);
    let tilt_amt = (tilt - 0.5) * 2.0 * TILT_RANGE * length;
    let lift_shift = (off_y - 0.5) * 2.0 * OFFSET_PER_LENGTH * length;
    let warp = PEAK_WARP.powf(2.0 * (peak - 0.5));
    (0..n)
        .map(|i| {
            let u = i as f32 / (n - 1) as f32;
            // `along` 从 -L/2（眉头，靠中线）到 +L/2（眉尾，外侧）。
            let along = (u - 0.5) * length * side.sign();
            let lift = (style.arch_profile(u.powf(warp)) - 0.5) * arch_height;
            anchor
                + basis.right * along
                + basis.up * (lift + (u - 0.5) * tilt_amt + lift_shift)
                + basis.front * PROBE_OUT
        })
        .collect()
}

/// 眉区脸皮三角形 → `SurfaceIndex`（只保留眉部附近的三角形）。
///
/// 为什么要先筛：mote3 的 face 网格 6.6 万顶点，全量建索引只为打十几条射线不划算，
/// 而且全量索引会让「最近的三角形」落到后脑勺上——射线起点在脸外侧，理论上打不到，
/// 但一旦起始点因为尺度估错落进头内，全量索引就会给出一个完全错误的命中。
fn brow_surface(
    file: &GlbFile,
    nodes: &[MeshNode],
    skip_nodes: &[usize],
    center: Vec3,
    radius: f32,
) -> Result<(SurfaceIndex, usize, usize)> {
    let radius2 = radius * radius;
    let mut positions: Vec<Vec3> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut vertex_base = 0u32;
    for n in nodes {
        if skip_nodes.contains(&n.node) {
            continue;
        }
        let verts = read_mesh_vertices_in_node_space(file, n.node, n.mesh, None)?;
        let tris = read_mesh_indices(file, n.mesh)?;
        let base = vertex_base;
        positions.extend(verts.iter().map(|v| v.position));
        for tri in tris.as_chunks::<3>().0 {
            let (a, b, c) = (tri[0], tri[1], tri[2]);
            if a as usize >= verts.len() || b as usize >= verts.len() || c as usize >= verts.len() {
                continue;
            }
            let centroid = (verts[a as usize].position
                + verts[b as usize].position
                + verts[c as usize].position)
                * (1.0 / 3.0);
            if centroid.distance_squared(center) > radius2 {
                continue;
            }
            indices.extend_from_slice(&[base + a, base + b, base + c]);
        }
        vertex_base += verts.len() as u32;
    }
    if indices.len() < 24 {
        return Err(Error::Gltf(
            "brow: 眉区脸皮三角形不足（不足 8 个），无法把眉毛吸附到脸上".into(),
        ));
    }
    let surface = SurfaceIndex::build(&positions, &indices)?;
    Ok((surface, positions.len(), indices.len() / 3))
}

/// 附件层网格（睫毛/眉毛）不能当脸皮：它们贴着脸长，射线会先打到它们身上。
fn is_attachment_node(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("lash") || lower.contains("brow") || lower.contains("nh_")
}

/// 规划整副眉。
///
/// 失败条件：找不到两根眉骨（没有它就无尺度、无朝向）、眉区三角形不足、
/// 两侧弧线一个点都没贴上。前两条属「资产先天不满足」，调用方应降级而不是硬失败
/// （与睫毛一致，见 `emit` 的 4b0 段）。
pub fn plan_brows(file: &GlbFile, options: &BrowOptions) -> Result<BrowPlan> {
    let nodes = mesh_nodes(file);
    if nodes.is_empty() {
        return Err(Error::Gltf("brow: 资产里没有任何带网格的节点".into()));
    }
    let mut notes = Vec::new();

    // ---- 1. 骨骼：两根眉骨 + 头/身质心
    let bones = brow_bones(file);
    if bones.len() < 2 {
        return Err(Error::Gltf(format!(
            "brow: 只找到 {} 个眉骨节点（需要 2 个：左右各一）",
            bones.len()
        )));
    }
    // 先用「离身体质心最远的那对」占位求初版 right，再用它做精确分侧。
    // right 的初值只需要一个不带符号的方向，用第一对骨连线即可。
    let raw_right = (bones[0].1 - bones[1].1)
        .try_normalize()
        .ok_or_else(|| Error::Gltf("brow: 两个眉骨重合，无法确定左右".into()))?;
    let (ia, ib, ipd) = pick_brow_pair(&bones, raw_right)
        .ok_or_else(|| Error::Gltf("brow: 眉骨全都落在同侧，无法配对".into()))?;
    if !(0.02..=0.20).contains(&ipd) {
        notes.push(format!(
            "两眉骨间距 {:.1} cm 超出常规区间（2～20 cm），眉毛尺度可能异常",
            ipd * 100.0
        ));
    }
    let bone_a = bones[ia].clone();
    let bone_b = bones[ib].clone();

    // ---- 2. 质点：全身质心 vs 头部质心（定 `up` 的符号）
    let brow_mid = (bone_a.1 + bone_b.1) * 0.5;
    let mut body_sum = Vec3::ZERO;
    let mut body_count = 0usize;
    let mut head_sum = Vec3::ZERO;
    let mut head_count = 0usize;
    for n in &nodes {
        if is_attachment_node(&n.name) {
            continue;
        }
        let Ok(verts) = read_mesh_vertices_in_node_space(file, n.node, n.mesh, None) else {
            continue;
        };
        for v in &verts {
            body_sum += v.position;
            body_count += 1;
            if v.position.distance_squared(brow_mid) <= options.head_radius * options.head_radius {
                head_sum += v.position;
                head_count += 1;
            }
        }
    }
    if body_count == 0 || head_count == 0 {
        return Err(Error::Gltf("brow: 资产顶点为空，无法推面部基向量".into()));
    }
    let body_centroid = body_sum / body_count as f32;
    let head_centroid = head_sum / head_count as f32;

    // ---- 3. 基向量：front 由**眉区皮面法线**给，不用「头心 → 眉骨中点」
    //
    // 后者在 mote3 上会给出 front≈+Y：眉骨位于头部质心**上方**，这条连线实际指向
    // 斜上，射线于是从头顶往下打，眉毛被吸到额头顶、落在头皮下方 1.5 cm 处（实测
    // 卡片 z≈0.062 而该处皮面 z≈0.077），渲染时被皮肤整个吃掉。
    // 皮面法线是"脸朝哪"的唯一硬证据；扣掉竖直分量后即为正脸朝向。
    let skip: Vec<usize> = nodes
        .iter()
        .filter(|n| is_eye_node(&n.name) || is_attachment_node(&n.name))
        .map(|n| n.node)
        .collect();
    let length = LENGTH_PER_IPD * ipd * (0.72 + 0.56 * options.length.clamp(0.0, 1.0));
    let patch = length * PATCH_PER_LENGTH;
    let (surface, surface_vertices, surface_triangles) = brow_surface(
        file,
        &nodes,
        &skip,
        brow_mid,
        patch + options.head_radius * 0.5,
    )?;

    let mut normal_sum = Vec3::ZERO;
    for (_, anchor) in [&bone_a, &bone_b] {
        let hit = surface.query(*anchor);
        if hit.normal.length_squared() > 1e-12 {
            normal_sum += hit.normal;
        }
    }
    // 资产按 Y-up 出图（clone 约定），竖直轴直接取世界 +Y。
    let up_hint = Vec3::Y;
    let face_normal = normal_sum
        .try_normalize()
        .ok_or_else(|| Error::Gltf("brow: 眉骨附近没有可用的脸皮法线，推不出脸朝向".into()))?;
    let mut front = (face_normal - up_hint * face_normal.dot(up_hint))
        .try_normalize()
        .ok_or_else(|| Error::Gltf("brow: 眉区皮肤几乎水平，推不出正脸朝向".into()))?;
    // 绕序不保证朝外，符号用「头心 → 眉骨中点」的**水平分量**定：水平面上脸总在头
    // 的同一侧，这个符号是稳的（它的竖直分量才不可靠）。
    let mut toward_face = brow_mid - head_centroid;
    toward_face -= up_hint * toward_face.dot(up_hint);
    if toward_face.dot(front) < 0.0 {
        front = -front;
    }
    let mut right = (bone_a.1 - bone_b.1)
        .try_normalize()
        .ok_or_else(|| Error::Gltf("brow: 两个眉骨重合，推不出左右".into()))?;
    // 眉骨连线未必严格垂直于 front（有的 rig 眉骨带内外高低差），先扣掉前向分量。
    if let Some(r) = (right - front * right.dot(front)).try_normalize() {
        right = r;
    }
    let mut up = right
        .cross(front)
        .try_normalize()
        .ok_or_else(|| Error::Gltf("brow: 面部基向量共面退化".into()))?;
    // `up` 的符号由「头在身体上方」这个物理事实定，不吃坐标系约定。
    let head_up = head_centroid - body_centroid;
    if up.dot(head_up) < 0.0 {
        up = -up;
        right = -right; // 保持右手系：right × up 必须仍然朝 front
        front = right.cross(up).try_normalize().unwrap_or(front);
    }
    let basis = BrowBasis { right, up, front };

    // ---- 4. 分侧：按坐标符号，不按名字
    let side_a = if (bone_a.1 - brow_mid).dot(basis.right) >= 0.0 {
        BrowSide::Left
    } else {
        BrowSide::Right
    };
    let mut pairs = vec![(side_a, bone_a), (side_a.flip(), bone_b)];

    // ---- 5. 脸皮已在上一步建好（`surface`），这里只做逐侧吸附
    // 档位弧高倍率见 `BrowStyle::arch_gain`：不同 shape 要能"一眼看出不一样"，
    // 光靠 profile 换峰位在 6 mm 量级的弧高上分辨不出来。
    let height = (ARCH_LOW + (ARCH_HIGH - ARCH_LOW) * options.height.clamp(0.0, 1.0))
        * options.style.arch_gain();
    // 眉距：两眉骨间距的 ±15%，把每侧锚点沿 `right` 向外（`gap>0.5`）或向内推。
    // 推的是**锚点**而不是整条弧：弧长仍由 `length` 定，于是「拉开眉距」不会
    // 顺手把眉画长——两个滑块各管一件事，组合才不会互相打架。
    let gap_shift = (options.gap - 0.5) * 2.0 * GAP_RANGE * ipd;
    // 前后偏移在贴皮之后才施加：贴皮射线从脸外侧回打，若先把理想弧推出去，
    // 射线起点离脸更远，回打依然落在同一处皮肤上，滑块就等于没有效果。
    let depth_shift = (options.off_z - 0.5) * 2.0 * OFFSET_PER_LENGTH * length;
    let lids = upper_lid_bones(file);
    let mut lid_shift_note: Option<String> = None;
    let mut sides = Vec::new();
    for (side, (bone_name, anchor)) in pairs.drain(..) {
        let outward = if (anchor - brow_mid).dot(basis.right) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let anchor = anchor + basis.right * (outward * gap_shift);
        // 垂直校准：把眉带**中心**压到「上睑缘 + 目标间距 + 半个弧高」。
        // 眉骨锚点本身偏高（见 BROW_LID_GAP_PER_IPD），这里减掉那段骨性误差；
        // `off_y` 的滑块仍在其后叠加，微调手感不变。
        let anchor = match nearest_upper_lid(&lids, anchor, basis.right) {
            Some((lid_name, lid)) => {
                let have = (anchor - lid).dot(basis.up);
                let want = BROW_LID_GAP_PER_IPD * ipd + height * length * 0.5;
                let shift = want - have;
                if lid_shift_note.is_none() {
                    lid_shift_note = Some(format!(
                        "眉位垂直校准（基准 {}）：眉带下缘距上睑改为 {:.2} cm（原 {:.2} cm，弧高 {:.2} cm）",
                        lid_name,
                        (want - height * length * 0.5) * 100.0,
                        (have - height * length * 0.5) * 100.0,
                        height * length * 100.0
                    ));
                }
                anchor + basis.up * shift
            }
            None => {
                notes.push(format!(
                    "{}: 资产没有 upper 上睑骨，眉位只能沿用眉骨锚点（可能偏高）",
                    side.as_str()
                ));
                anchor
            }
        };
        let ideal = brow_ideal_points(
            anchor,
            side,
            length,
            height * length,
            options.tilt,
            options.peak,
            options.off_y,
            &basis,
            options.samples,
            options.style,
        );
        let mut samples: Vec<BrowSample> = Vec::new();
        let mut dropped = 0usize;
        for p in &ideal {
            // 从脸外侧沿 -front 回打：这样命中的是**最外层**皮面。若改成最近点查询，
            // 眉骨下方的皮下组织会成为「最近点」，眉毛会被拽进肉里。
            match surface.raycast(*p, -basis.front) {
                Some(hit) if hit.distance <= options.max_gap + PROBE_OUT => {
                    // `RayHit::normal` 已按射线来向校正为朝外，不需要再翻符号。
                    // 但退化法线（零向量）要兜底成 `front`，否则下游 `try_normalize` 全空。
                    let normal = hit.normal.try_normalize().unwrap_or(basis.front);
                    samples.push(BrowSample {
                        // 只有位置吃 `off_z`：法线必须留在皮面上，否则卡片会翻面。
                        position: hit.point + basis.front * depth_shift,
                        normal,
                        tangent: basis.right * side.sign(),
                    });
                }
                Some(_) => dropped += 1,
                None => dropped += 1,
            }
        }
        if samples.len() < 2 {
            notes.push(format!(
                "{}: 理想弧一个点都没贴上（丢点 {dropped}），该侧不出眉毛",
                side.as_str()
            ));
            continue;
        }
        // 切向改由**相邻实际命中点**给：理想弧的切向是水平的，但真实眉区在额骨上
        // 有起伏，用理想切向会让毛流与皮肤走向错开几度，正脸能看出「毛是浮着的」。
        for i in 0..samples.len() {
            let prev = samples[i.saturating_sub(1)].position;
            let next = samples[(i + 1).min(samples.len() - 1)].position;
            if let Some(t) = (next - prev).try_normalize() {
                samples[i].tangent = t;
            }
        }
        // 弧线走向必须从眉头到眉尾：`right * side.sign()` 是约定方向，实测中点切向
        // 与该约定反号就整条翻转（坐标系手性问题，几何层无法自证）。
        let mid = samples[samples.len() / 2].tangent;
        if mid.dot(basis.right * side.sign()) < 0.0 {
            samples.reverse();
            for s in &mut samples {
                s.tangent = -s.tangent;
            }
            notes.push(format!("{}: 弧线走向与左右约定反号，已翻转", side.as_str()));
        }
        sides.push(BrowSidePlan {
            side,
            bone: Some(bone_name),
            // `up` 必须一起带下去：几何层靠它决定毛朝哪边长。规划解出的 `basis.up`
            // 是「头在上、脸朝前」推出来的可靠值，比 `normal × tangent` 稳。
            arc: BrowArc {
                samples,
                up: Some(basis.up),
            },
            sampled: ideal.len(),
            dropped,
            ideal_length: length,
        });
    }
    if sides.is_empty() {
        return Err(Error::Gltf(
            "brow: 两条眉弧都吸附失败，检查 head_radius / max_gap 与网格尺度".into(),
        ));
    }
    if sides.len() == 1 {
        notes.push("只规划出一侧眉毛：另一侧吸附失败".into());
    }
    if dropped_all(&sides) > 0 {
        notes.push(format!(
            "共有 {} 个理想点没贴上脸皮（超出 max_gap 或射线打空），已跳过",
            dropped_all(&sides)
        ));
    }
    if let Some(n) = lid_shift_note {
        notes.push(n);
    }

    Ok(BrowPlan {
        basis,
        sides,
        ipd,
        surface_vertices,
        surface_triangles,
        notes,
    })
}

fn dropped_all(sides: &[BrowSidePlan]) -> usize {
    sides.iter().map(|s| s.dropped).sum()
}

impl BrowSide {
    /// 另一侧。
    pub fn flip(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// 从资产直接规划（便于调用方一行接入）。
pub fn brows_from_asset(file: &GlbFile, spec: &BrowSpec) -> Result<BrowPlan> {
    plan_brows(file, &options_from_spec(spec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_strings_and_flip() {
        assert_eq!(BrowSide::Left.as_str(), "left");
        assert_eq!(BrowSide::Right.flip(), BrowSide::Left);
        assert_eq!(BrowSide::Left.flip(), BrowSide::Right);
    }

    #[test]
    fn shape_maps_to_style() {
        assert_eq!(mesh_style(BrowShape::Straight), BrowStyle::Straight);
        assert_eq!(mesh_style(BrowShape::Arch), BrowStyle::Arch);
        assert_eq!(mesh_style(BrowShape::Round), BrowStyle::Round);
        assert_eq!(mesh_style(BrowShape::Angled), BrowStyle::Angled);
        assert_eq!(mesh_style(BrowShape::Flat), BrowStyle::Flat);
        // `none` 没有几何对应，兜底到自然弯眉（宁可多一层，也不硬失败）。
        assert_eq!(mesh_style(BrowShape::None), BrowStyle::GentleArch);
    }

    #[test]
    fn options_from_spec_clamps() {
        let spec = BrowSpec {
            shape: BrowShape::Arch,
            thickness: 2.0,
            length: -1.0,
            height: 0.7,
            tilt: 0.3,
            density: 0.9,
            peak: 1.4,
            gap: -0.2,
            off_y: 0.25,
            off_z: 3.0,
            ..BrowSpec::default()
        };
        let o = options_from_spec(&spec);
        assert_eq!(o.thickness, 1.0, "越界必须夹紧");
        assert_eq!(o.length, 0.0);
        assert_eq!(o.height, 0.7);
        assert_eq!(o.density, 0.9);
        assert_eq!(o.peak, 1.0, "峰位越界夹到 1.0");
        assert_eq!(o.gap, 0.0, "眉距下越界夹到 0");
        assert_eq!(o.off_y, 0.25, "区间内的偏移原样透传");
        assert_eq!(o.off_z, 1.0, "前后偏移越界夹到 1.0");
        assert_eq!(o.style, BrowStyle::Arch);
    }

    /// 理想弧必须落在脸正前方（`front` 一侧），且长度随参数缩放。
    #[test]
    fn ideal_points_sit_in_front_of_the_face() {
        let basis = BrowBasis {
            right: Vec3::X,
            up: Vec3::Y,
            front: Vec3::Z,
        };
        let anchor = Vec3::new(0.03, 1.70, 0.06);
        let pts = brow_ideal_points(
            anchor,
            BrowSide::Left,
            0.05,
            0.008,
            0.5,
            0.5,
            0.5,
            &basis,
            9,
            BrowStyle::GentleArch,
        );
        assert_eq!(pts.len(), 9);
        for p in &pts {
            assert!(
                (p.z - anchor.z - PROBE_OUT).abs() < 1e-5,
                "理想点必须整体推到皮外再回打射线"
            );
        }
        // 眉头在内侧（x 小），眉尾在外侧（x 大）。
        assert!(pts[0].x < pts[8].x, "左眉应沿 +x 由眉头走到眉尾");
    }
}
