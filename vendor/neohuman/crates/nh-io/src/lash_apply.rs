//! 睫毛接入层：由资产几何推眼睑弧 → 吸附真实脸皮 → 生成卡片几何。
//!
//! 这一段刻意不碰贴图、不写盘：先把「弧线从哪来、贴在哪」变成可由资产断言的事实，
//! 后面接 alpha 材质与产物契约才有真东西可挂。
//!
//! 三段职责：
//! 1. [`find_eye_anchors`]：从资产里认眼球，给出两眼中心/半径与面部基向量（右/上/前）；
//! 2. [`plan_lashes`]：以眼球为锚铺理想上睑椭圆 → 用 `nh_mesh::lash::project_lid` 吸附到脸皮；
//! 3. [`LashPlan::build_geometry`]：按 [`LashParams`] 出卡片几何，并按眼给出顶点/索引区间。
//!
//! 只认几何、不认贴图：mote3 这类资产的贴图上有眼，但贴图上的眼睛位置并不比眼球网格本身更权威；
//! 而引擎侧要的是「睫毛根部落在真实眼皮上」，这件事只有网格能回答。

use glam::Vec3;
use nh_core::{Error, Result};
use nh_customize::detail::{LashSpec, LashStyle};
use nh_mesh::lash::{
    build_lashes, project_lid_front_ball, LashGeometry, LashParams, LidArc, LidBall,
};
use nh_mesh::{SurfaceIndex, Vertex};

use crate::glb::GlbFile;
use crate::glb_write::{read_mesh_indices, read_mesh_vertices_in_node_space};

/// 眼睛的左右。定义基于资产自身的「右」轴，而不是命名习惯。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeSide {
    Left,
    Right,
}

impl EyeSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// 骨骼名后缀（`face_lid_upper_l` / `face_eye_r`）。
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Left => "l",
            Self::Right => "r",
        }
    }
}

/// 面部正交基：全部单位向量，右手系 `up = front × right`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceBasis {
    /// 指向「镜像后的 +X」——两侧眼睛连线的方向（符号由 `EyeSide` 一起定义）。
    pub right: Vec3,
    /// 头顶方向。
    pub up: Vec3,
    /// 脸朝向（鼻子指向）。
    pub front: Vec3,
}

/// 一只眼的几何锚点。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeAnchor {
    pub side: EyeSide,
    /// 眼球所在节点序号。
    pub node: usize,
    /// 眼球所在网格序号。
    pub mesh: usize,
    /// 眼球包围盒中心（模型空间）。
    pub center: Vec3,
    /// 眼球半径（米）。
    pub radius: f32,
}

/// 弧线规划参数。默认值由 mote3（1.7m 身高、眼球半径约 17mm）实测口径给，可按资产覆盖。
#[derive(Clone, Debug, PartialEq)]
pub struct LashOptions {
    /// 上睑弧采样点数（含两端）。
    pub samples: usize,
    /// 吸附容差（米）。超过就丢点，宁可少几根睫毛也不长出悬空卡片。
    pub max_gap: f32,
    /// 眼区半径（米）：只有落在两眼中点这个球内的脸皮三角形才参与吸附。
    pub head_radius: f32,
    /// 眼裂半宽 / 眼球半径（人类睑裂半宽约 15mm，眼球半径约 17mm）。
    pub lid_width: f32,
    /// 上睑弧高 / 眼球半径（上睑缘最高点约比眼球中心高 8-9mm）。
    pub lid_height: f32,
    /// 理想弧沿 `front` 的抬升 / 眼球半径。
    pub lid_offset: f32,
    /// 眼球半径合法区间（米）：资产里混进来的小球/小饰品不会被误当眼球。
    pub eye_radius: (f32, f32),
    /// 只在这些节点上找脸皮（空 = 除眼球节点外全用）。
    /// 睫毛落点相对眼球表面的抬升（米）：要越过眼睑皮肤本身的厚度，睫毛才会在眼皮外。
    pub ball_gap: f32,
    pub surface_nodes: Vec<usize>,
}

impl Default for LashOptions {
    fn default() -> Self {
        Self {
            samples: 21,
            max_gap: 0.035,
            head_radius: 0.13,
            lid_width: 0.85,
            lid_height: 0.5,
            lid_offset: 0.5,
            eye_radius: (0.004, 0.03),
            ball_gap: 0.0016,
            surface_nodes: Vec::new(),
        }
    }
}

/// 单眼规划结果。
#[derive(Clone, Debug)]
pub struct EyeLidPlan {
    pub anchor: EyeAnchor,
    /// 吸附前的理想点列（内眼角 → 外眼角）。
    pub ideal: Vec<Vec3>,
    /// 吸附后的弧线（可能因丢点而变短）。
    pub arc: LidArc,
    /// 参与吸附的理想点数。
    pub sampled: usize,
    /// 被丢弃的点数（超出容差或法线连兜底都没有）。
    pub dropped: usize,
    /// 用兜底法线的点数。
    pub normal_fallbacks: usize,
    /// 实际最大吸附距离（米）。
    pub max_gap: f32,
    /// 建议挂的骨骼名（找不到就是 `None`，由调用方退化到 head）。
    pub bone: Option<String>,
    /// 弧线是否被翻转：`tangent × normal` 与头顶方向反号时必须翻，否则睫毛朝眼下长。
    pub flipped: bool,
}

impl EyeLidPlan {
    /// 吸附比例：`1.0` 表示理想点全部落到脸皮上。
    pub fn keep_ratio(&self) -> f32 {
        if self.sampled == 0 {
            return 0.0;
        }
        (self.arc.samples.len() as f32) / self.sampled as f32
    }
}

/// 一眼一段的几何区间，供写盘时按卡片赋权重（同一根卡片整根挂一根骨）。
#[derive(Clone, Debug, PartialEq)]
pub struct EyeCardGroup {
    pub side: EyeSide,
    pub bone: Option<String>,
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub index_start: u32,
    pub index_count: u32,
    pub cards: usize,
}

/// 两眼合并后的几何 + 分组信息。
#[derive(Clone, Debug, Default)]
pub struct LashBuild {
    pub geometry: LashGeometry,
    pub per_eye: Vec<EyeCardGroup>,
}

/// 整个规划结果（不含几何，几何按参数现生成）。
#[derive(Clone, Debug)]
pub struct LashPlan {
    pub basis: FaceBasis,
    pub eyes: Vec<EyeLidPlan>,
    /// 参与吸附的脸皮顶点数。
    pub surface_vertices: usize,
    /// 参与吸附的脸皮三角形数。
    pub surface_triangles: usize,
    pub notes: Vec<String>,
}

impl LashPlan {
    /// 每眼弧长（米），用于面板显示与断言。
    pub fn arc_lengths(&self) -> Vec<(EyeSide, f32)> {
        self.eyes
            .iter()
            .map(|e| (e.anchor.side, e.arc.arc_length()))
            .collect()
    }

    /// 按参数生成卡片几何。权重不在这里给（`Vertex` 本身不带权重），
    /// 调用方按 [`LashBuild::per_eye`] 的区间逐卡片赋骨。
    pub fn build_geometry(&self, params: &LashParams) -> LashBuild {
        let mut build = LashBuild::default();
        // 卡片生长主方向 = 脸朝向：`params` 里那张"出厂默认"的 `Vec3::Z` 只在没有资产上下文
        // （纯几何单测）时才有意义，真实资产必须用这里推出的 `basis.front`。
        let mut params = *params;
        if let Some(front) = self.basis.front.try_normalize() {
            params.outward = front;
        }
        let params = &params;
        for eye in &self.eyes {
            let g = build_lashes(&eye.arc, params);
            let vertex_start = build.geometry.vertices.len() as u32;
            let index_start = build.geometry.indices.len() as u32;
            build.geometry.vertices.extend(g.vertices.iter().copied());
            build
                .geometry
                .indices
                .extend(g.indices.iter().map(|i| i + vertex_start));
            build.geometry.cards += g.cards;
            build.per_eye.push(EyeCardGroup {
                side: eye.anchor.side,
                bone: eye.bone.clone(),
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

/// 资产里的一个网格节点。
///
/// `pub(crate)`：其他附件几何层（眉毛 `brow_apply`）也要按同一份口径枚举网格，
/// 各层各写一遍就会出现「睫毛认得出眼球、眉毛把眼球当成脸皮」这种半途口径。
#[derive(Clone, Debug)]
pub(crate) struct MeshNode {
    pub(crate) node: usize,
    pub(crate) mesh: usize,
    pub(crate) name: String,
}

pub(crate) fn mesh_nodes(file: &GlbFile) -> Vec<MeshNode> {
    let nodes = match file.json["nodes"].as_array() {
        Some(n) => n,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Some(mesh) = n["mesh"].as_u64() else {
            continue;
        };
        out.push(MeshNode {
            node: i,
            mesh: mesh as usize,
            name: n["name"].as_str().unwrap_or_default().to_string(),
        });
    }
    out
}

/// 只认「眼球」：名字含 eye 且不含 lid/brow/lash/ball 之外的干扰项。
///
/// mote3 的眼球节点叫 `eye_l1` / `eye_r1`；正规 VRM 资产常见 `eye`、`Eye_L`、`eyeball_L`。
pub(crate) fn is_eye_node(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if !lower.contains("eye") {
        return false;
    }
    !["lid", "brow", "lash", "highlight"]
        .iter()
        .any(|k| lower.contains(k))
}

/// 包围盒中心 + 三向半径。空网格返回 `None`。
fn center_and_radius(verts: &[Vertex]) -> Option<(Vec3, f32)> {
    let first = verts.first()?.position;
    let (mut min, mut max) = (first, first);
    for v in verts {
        min = min.min(v.position);
        max = max.max(v.position);
    }
    let extent = max - min;
    let center = (min + max) * 0.5;
    let radius = (extent.x + extent.y + extent.z) / 6.0;
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    Some((center, radius))
}

/// 眼球候选：半径在合理区间内，且名字像眼睛的网格节点。
fn eye_candidates(file: &GlbFile, options: &LashOptions) -> Vec<(MeshNode, Vec3, f32)> {
    let (min_r, max_r) = options.eye_radius;
    let mut out = Vec::new();
    for node in mesh_nodes(file) {
        if !is_eye_node(&node.name) {
            continue;
        }
        let Ok(verts) = read_mesh_vertices_in_node_space(file, node.node, node.mesh, None) else {
            continue;
        };
        let Some((center, radius)) = center_and_radius(&verts) else {
            continue;
        };
        if radius < min_r || radius > max_r {
            continue;
        }
        out.push((node, center, radius));
    }
    out
}

/// 由资产几何推面部基向量。
///
/// 三向全部数据驱动，不吃「Z 朝前 / Y 朝上」这类约定：
/// - `right`：两侧眼球连线；
/// - `front`：眼周表面点相对眼球中心的平均方向（眼球嵌在脸里，脸只会在它前方张一圈）；
/// - `up`：头部质心减去全身质心（人不倒立时，头在上方）。
fn face_basis(
    eye_mid: Vec3,
    eyes: &[Vec3],
    near_points: &[Vec3],
    head_centroid: Vec3,
    body_centroid: Vec3,
) -> Option<FaceBasis> {
    let mut right = Vec3::ZERO;
    for (i, a) in eyes.iter().enumerate() {
        for b in eyes.iter().skip(i + 1) {
            right += *b - *a;
        }
    }
    let right = right.try_normalize()?;

    // `up` 只由「头在身体上方」这个物理事实给出（去掉左右分量即可）。
    // 不能先取「眼周近点平均方向」当 `front` 再用它正交化 `up`：mote3 上下眼睑与
    // 脸颊的顶点比上眼睑多，平均方向实测前倾 30°，拿歪掉的 `front` 去正交化，
    // 会把「上」一起扭成前上方，睫毛于是斜插向眼前，正脸只剩一条细边。
    let up_raw = head_centroid - body_centroid;
    let up = (up_raw - right * up_raw.dot(right)).try_normalize()?;

    // `front` = `right × up`（右手系），符号用「眼周点相对眼球中心的平均方向」校正。
    let mut probe = Vec3::ZERO;
    for p in near_points {
        probe += *p - eye_mid;
    }
    let mut front = right.cross(up).try_normalize()?;
    if front.dot(probe) < 0.0 {
        front = -front;
    }

    Some(FaceBasis { right, up, front })
}

/// 理想上睑弧：以眼球为圆心的椭圆，沿 `front` 抬起一点，等吸附把它压回真实眼皮。
///
/// `outward` 是「外眼角」相对眼球中心的方向沿 `right` 的符号（`+1` / `-1`），
/// 由眼球位于两眼中点的哪一侧决定，不靠左右命名。
fn lid_ideal_points(
    center: Vec3,
    radius: f32,
    outward: f32,
    basis: &FaceBasis,
    options: &LashOptions,
) -> Vec<Vec3> {
    let n = options.samples.max(2);
    let a = radius * options.lid_width;
    let b = radius * options.lid_height;
    let lift = radius * options.lid_offset;
    (0..n)
        .map(|i| {
            let t = i as f32 / (n - 1) as f32;
            // θ 从 π（内眼角）扫到 0（外眼角）：sin 恒正 = 只走上半弧。
            let theta = std::f32::consts::PI * (1.0 - t);
            center
                + basis.right * (outward * a * theta.cos())
                + basis.up * (b * theta.sin())
                + basis.front * lift
        })
        .collect()
}

/// 把吸附得到的表面法线统一翻到「朝外」一侧（`front` 是脸朝向）。
///
/// `project_lid` 取的是命中三角形的插值法线，而脸皮网格的绕序/法线并不保证朝外
/// （mote3 的眼睑三角面就有一半朝颅内侧）：法线朝内时 `build_lashes` 会把整片卡片
/// 顺着皮往颅骨里长，屏幕上只剩「睫毛在皮肤后面」——渲染层深度测试会把它整片吃掉，
/// 看上去像根本没接睫毛。判定用脸朝向而不是「点位减眼球中心」：眼睑点相对眼球
/// 主要在正上方，与眼球中心连线几乎垂直，点积在 0 附近抖动，`front` 才是稳定的外半空间。
fn orient_outward(arc: &mut LidArc, front: Vec3) -> usize {
    let mut flipped = 0;
    for s in &mut arc.samples {
        if s.normal.dot(front) < 0.0 {
            s.normal = -s.normal;
            flipped += 1;
        }
    }
    flipped
}

/// 保证 `tangent × normal` 与头顶同向；反了就整条弧线翻转。
///
/// `build_lashes` 用 `tangent × normal` 当外翘方向，方向给反时睫毛会朝眼下卷——
/// 那是坐标系手性问题，几何层无法自证，只能在这里按「头顶在上」这个唯一事实校正。
fn orient_arc(arc: &mut LidArc, up: Vec3) -> bool {
    let probe = arc
        .samples
        .get(arc.samples.len() / 2)
        .or_else(|| arc.samples.first());
    let Some(p) = probe else {
        return false;
    };
    let curl = p.tangent.cross(p.normal);
    if curl.dot(up) >= 0.0 {
        return false;
    }
    arc.samples.reverse();
    for s in &mut arc.samples {
        s.tangent = -s.tangent;
    }
    true
}

/// 眼区脸皮三角形 → `SurfaceIndex`（局部编号保持原样，只丢三角形）。
fn eye_surface(
    file: &GlbFile,
    nodes: &[MeshNode],
    eye_nodes: &[usize],
    eye_mid: Vec3,
    radius: f32,
    only: &[usize],
) -> Result<(SurfaceIndex, usize, usize)> {
    let radius2 = radius * radius;
    let mut positions: Vec<Vec3> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut vertex_base = 0u32;
    for n in nodes {
        if eye_nodes.contains(&n.node) {
            continue;
        }
        if !only.is_empty() && !only.contains(&n.node) {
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
            if centroid.distance_squared(eye_mid) > radius2 {
                continue;
            }
            indices.extend_from_slice(&[base + a, base + b, base + c]);
        }
        vertex_base += verts.len() as u32;
    }
    if indices.len() < 24 {
        return Err(Error::Gltf(
            "lash: 眼区脸皮三角形不足（不足 8 个），无法把睫毛吸附到脸上".into(),
        ));
    }
    let surface = SurfaceIndex::build(&positions, &indices)?;
    Ok((surface, positions.len(), indices.len() / 3))
}

/// 骨骼候选（上睑优先）：名字含 lid 或 eye，且不是下睑。
///
/// 位置由节点全局变换算出——mote3 的 `face_lid_upper_l` 实际落在 `-x` 侧（与网格左右镜像），
/// 所以配对以「位置分两侧 + 距离最近」为准，名字只用来记审计。
fn lid_bones(file: &GlbFile) -> Vec<(String, Vec3)> {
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
        if lower.contains("lower") {
            continue;
        }
        if !(lower.contains("lid") || lower.contains("eye")) {
            continue;
        }
        if let Some(m) = world.get(i) {
            out.push((name.to_string(), m.w_axis.truncate()));
        }
    }
    out
}

/// 给一只眼挑骨：按 `right` 轴分两侧，各取离锚点最近的候选。
fn pick_side(
    bones: &[(String, Vec3)],
    eye_center: Vec3,
    eye_mid: Vec3,
    basis: &FaceBasis,
    want_lid: bool,
) -> Option<String> {
    let side = (eye_center - eye_mid).dot(basis.right);
    let mut best: Option<(f32, &str)> = None;
    for (name, pos) in bones {
        let is_lid = name.to_ascii_lowercase().contains("lid");
        if want_lid && !is_lid {
            continue;
        }
        let s = (*pos - eye_mid).dot(basis.right);
        if s.signum() != side.signum() {
            continue;
        }
        let d = pos.distance(eye_center);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, name.as_str()));
        }
    }
    best.map(|(_, n)| n.to_string())
}

/// 给一只眼挑骨：先找上睑骨，找不到才退到眼球骨（眼球会随视线转，挂它睫毛整体会跟着跑）。
fn assign_bone(
    bones: &[(String, Vec3)],
    eye_center: Vec3,
    eye_mid: Vec3,
    basis: &FaceBasis,
) -> Option<String> {
    pick_side(bones, eye_center, eye_mid, basis, true)
        .or_else(|| pick_side(bones, eye_center, eye_mid, basis, false))
}

/// 从资产规划两只眼的睫毛弧。
pub fn plan_lashes(file: &GlbFile, options: &LashOptions) -> Result<LashPlan> {
    let nodes = mesh_nodes(file);
    if nodes.is_empty() {
        return Err(Error::Gltf("lash: 资产里没有任何带网格的节点".into()));
    }
    let mut candidates = eye_candidates(file, options);
    if candidates.len() < 2 {
        return Err(Error::Gltf(format!(
            "lash: 只找到 {} 个眼球网格（需要 2 个，半径区间 {:?} 米）；\
             资产若把眼球并进脸部网格，需要先拆分或显式指定节点",
            candidates.len(),
            options.eye_radius
        )));
    }
    // 半径最大的两个当眼球：眼白/虹膜通常比 eye highlight 之类的附属球大。
    candidates.sort_by(|a, b| b.2.total_cmp(&a.2));
    candidates.truncate(2);

    let eye_mid = (candidates[0].1 + candidates[1].1) * 0.5;
    let centers: Vec<Vec3> = candidates.iter().map(|c| c.1).collect();
    let eye_nodes: Vec<usize> = candidates.iter().map(|c| c.0.node).collect();

    // 眼周表面点：左右各取一圈脸皮，用于定 `front`；同时收集头部质心与全身质心定 `up`。
    let mut near_points: Vec<Vec3> = Vec::new();
    let mut body_sum = Vec3::ZERO;
    let mut body_count = 0usize;
    let mut head_sum = Vec3::ZERO;
    let mut head_count = 0usize;
    for n in &nodes {
        if eye_nodes.contains(&n.node) {
            continue;
        }
        let Ok(verts) = read_mesh_vertices_in_node_space(file, n.node, n.mesh, None) else {
            continue;
        };
        for v in &verts {
            body_sum += v.position;
            body_count += 1;
            let d2 = v.position.distance_squared(eye_mid);
            if d2 <= options.head_radius * options.head_radius {
                head_sum += v.position;
                head_count += 1;
            }
            let near = options.eye_radius.1 * 2.0;
            if d2 <= near * near {
                near_points.push(v.position);
            }
        }
    }
    if body_count == 0 || head_count == 0 || near_points.len() < 8 {
        return Err(Error::Gltf(
            "lash: 眼周没有足够的脸皮顶点，无法推面部基向量".into(),
        ));
    }
    let basis = face_basis(
        eye_mid,
        &centers,
        &near_points,
        head_sum / head_count as f32,
        body_sum / body_count as f32,
    )
    .ok_or_else(|| Error::Gltf("lash: 面部基向量退化（眼球/脸皮共面或点云不足）".into()))?;

    let (surface, surface_vertices, surface_triangles) = eye_surface(
        file,
        &nodes,
        &eye_nodes,
        eye_mid,
        options.head_radius,
        &options.surface_nodes,
    )?;

    let bones = lid_bones(file);
    let mut notes = Vec::new();
    let mut eyes = Vec::new();
    for (node, center, radius) in &candidates {
        let side = if (*center - eye_mid).dot(basis.right) > 0.0 {
            EyeSide::Left
        } else {
            EyeSide::Right
        };
        let outward = if side == EyeSide::Left { 1.0 } else { -1.0 };
        let ideal = lid_ideal_points(*center, *radius, outward, &basis, options);
        // 沿脸朝向打射线取最外层皮面：最近点吸附会把弧线拽进眼窝内壁。
        // 眼裂开口没有皮肤，射线会穿过去打到眼窝内壁；眼球球负责这一段。
        let ball = LidBall {
            center: *center,
            radius: *radius,
            gap: options.ball_gap,
        };
        let fit = project_lid_front_ball(
            &surface,
            &ideal,
            basis.front,
            basis.front,
            options.max_gap,
            Some(ball),
        );
        if fit.arc.samples.len() < 2 {
            notes.push(format!(
                "{}: 理想弧一个点都没吸附上（丢点 {}），该侧不出睫毛",
                side.as_str(),
                fit.dropped
            ));
            continue;
        }
        let mut arc = fit.arc;
        let inward = orient_outward(&mut arc, basis.front);
        if inward > 0 {
            notes.push(format!(
                "{}: {inward} 个采样点法线朝内（脸皮绕序不保证朝外），已翻到皮外",
                side.as_str()
            ));
        }
        let flipped = orient_arc(&mut arc, basis.up);
        if flipped {
            notes.push(format!(
                "{}: 弧线切向与外翘方向反号，已翻转（坐标系手性）",
                side.as_str()
            ));
        }
        let bone = assign_bone(&bones, *center, eye_mid, &basis);
        if bone.is_none() {
            notes.push(format!(
                "{}: 没找到可用眼睑骨，睫毛应挂 head（权重待第 3 步落实）",
                side.as_str()
            ));
        }
        eyes.push(EyeLidPlan {
            anchor: EyeAnchor {
                side,
                node: node.node,
                mesh: node.mesh,
                center: *center,
                radius: *radius,
            },
            sampled: ideal.len(),
            ideal,
            arc,
            dropped: fit.dropped,
            normal_fallbacks: fit.normal_fallbacks,
            max_gap: fit.max_gap,
            bone,
            flipped,
        });
    }
    if eyes.is_empty() {
        return Err(Error::Gltf(
            "lash: 两只眼的理想弧都吸附失败，检查 head_radius / max_gap 与网格尺度".into(),
        ));
    }
    if eyes.len() == 1 {
        notes.push("只规划出一侧睫毛：另一侧吸附失败".into());
    }

    Ok(LashPlan {
        basis,
        eyes,
        surface_vertices,
        surface_triangles,
        notes,
    })
}

/// 契约风格 → 几何生成器风格。
///
/// 两套枚举的职责不同：契约侧（`natural` / `long` / `curl` / `doll` / `anime`）是**面板档位**，
/// 描述"给用户看的那一档"；几何侧（`natural` / `volume` / `anime` / `sparse`）只提供**系数**
/// （间距、根部宽度、尖端钝度）。长度与翘度在几何侧另有独立标量，所以这里只做
/// 「哪一档的系数最接近」的映射，不重复表达长度：
///
/// - `long`：长度已由 `length` 表达，系数取中性档，避免"长"被算两遍；
/// - `curl`：翘度已由 `curl` 表达，但根部宽度该收窄，取 `anime` 的收窄系数；
/// - `doll`：娃娃睫毛主打浓密，映射到 `volume`；
/// - `none`：调用方不该把这一档传到几何生成（`LashSpec` 只在非 `none` 时存在），
///   兜底取 `natural`，宁可生成一层常规睫毛也不静默丢掉整层。
///
/// 放在这一层而不是各个调用方：写盘（`nh-cli`）与视口预览（`nh-studio`）必须用
/// **同一份**翻译，否则勾了同一档配方，预览与产物会长出两种睫毛。
pub fn mesh_style(style: LashStyle) -> nh_mesh::lash::LashStyle {
    match style {
        LashStyle::Long => nh_mesh::lash::LashStyle::Natural,
        LashStyle::Curl | LashStyle::Anime => nh_mesh::lash::LashStyle::Anime,
        LashStyle::Doll => nh_mesh::lash::LashStyle::Volume,
        LashStyle::Natural | LashStyle::None => nh_mesh::lash::LashStyle::Natural,
    }
}

/// 契约规格（配方里的 `appearance.detail.lashes`）→ 卡片几何生成参数。
///
/// `outward` / `up_hint` / `lift` 一律吃几何生成的默认值：真实朝向由 [`plan_lashes`]
/// 从资产里推出来的 [`FaceBasis`] 覆盖（[`LashPlan::build_geometry`] 里做），在这里预设
/// 等于写死一个资产无关的方向，反而会把睫毛长到脸侧。
///
/// 只翻几何参数，不碰写盘选项：`tint` 是材质层的事（`lash_write::LashWriteOptions`），
/// 由写盘一侧消化；视口预览则把它当作材质 `factor`。
pub fn params_from_spec(spec: &LashSpec) -> LashParams {
    LashParams {
        style: mesh_style(spec.style),
        density: spec.density,
        length: spec.length,
        curl: spec.curl,
        thickness: spec.thickness,
        ..LashParams::default()
    }
}

/// 便捷组合：规划 + 出几何。
pub fn lashes_from_asset(
    file: &GlbFile,
    options: &LashOptions,
    params: &LashParams,
) -> Result<(LashPlan, LashBuild)> {
    let plan = plan_lashes(file, options)?;
    let build = plan.build_geometry(params);
    Ok((plan, build))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_mesh::lash::LashStyle;

    fn basis() -> FaceBasis {
        FaceBasis {
            right: Vec3::X,
            up: Vec3::Y,
            front: Vec3::Z,
        }
    }

    fn unit_params() -> LashParams {
        LashParams {
            style: LashStyle::Natural,
            density: 0.5,
            length: 0.5,
            curl: 0.35,
            thickness: 0.5,
            ..LashParams::default()
        }
    }

    #[test]
    fn basis_is_orthonormal_from_point_clouds() {
        let eye_mid = Vec3::new(0.0, 1.70, 0.02);
        let eyes = [Vec3::new(-0.033, 1.70, 0.02), Vec3::new(0.033, 1.70, 0.02)];
        // 脸皮在眼球前方（+z）：一圈半径 3cm 的点。
        let near: Vec<Vec3> = (0..16)
            .map(|i| {
                let t = i as f32 / 16.0 * std::f32::consts::TAU;
                eye_mid + Vec3::new(0.03 * t.cos(), 0.03 * t.sin(), 0.012)
            })
            .collect();
        let head_centroid = Vec3::new(0.0, 1.75, 0.0);
        let body_centroid = Vec3::new(0.0, 1.10, 0.0);
        let b = face_basis(eye_mid, &eyes, &near, head_centroid, body_centroid).unwrap();
        assert!(b.right.dot(Vec3::X).abs() > 0.999);
        assert!(b.front.dot(Vec3::Z) > 0.9);
        assert!((b.front.dot(b.right)).abs() < 1e-5);
        assert!((b.up.dot(b.front)).abs() < 1e-5);
        assert!(b.up.y > 0.9);
    }

    #[test]
    fn ideal_arc_sits_above_the_eye_and_mirrors() {
        let opts = LashOptions::default();
        let radius = 0.017;
        let center = Vec3::new(0.034, 1.70, 0.02);
        let left = lid_ideal_points(center, radius, 1.0, &basis(), &opts);
        let right = lid_ideal_points(Vec3::new(-0.034, 1.70, 0.02), radius, -1.0, &basis(), &opts);
        assert_eq!(left.len(), opts.samples);
        // 理想点不落到眼下（两端即内外眼角，与眼球中心等高）、且在脸前方。
        for p in &left {
            assert!(
                p.y >= center.y - 1e-6,
                "上睑弧不该落到眼下: {p:?} vs {center:?}"
            );
            assert!(p.z > center.z);
        }
        // 中点最高，两端最低（椭圆上半弧）。
        let mid = left[opts.samples / 2];
        assert!(mid.y > left[0].y && mid.y > left[opts.samples - 1].y);
        // 两端分别是内眼角（靠近脸中线）与外眼角（朝外侧）；右侧镜像。
        let (inner, outer) = (left[0], left[opts.samples - 1]);
        assert!(inner.x < center.x, "内眼角应靠脸中线: {inner:?}");
        assert!(outer.x > center.x, "外眼角应朝外侧: {outer:?}");
        let right_center = -0.034f32;
        assert!(
            right[0].x > right_center,
            "右侧内眼角应靠脸中线: {:?}",
            right[0]
        );
        assert!(right[opts.samples - 1].x < right_center);
        // 左右相对偏移等幅、高度一致。
        for i in 0..opts.samples {
            assert!(
                ((left[i].x - center.x) + (right[i].x - right_center)).abs() < 1e-5,
                "第 {i} 个采样点左右不等幅"
            );
            assert!((left[i].y - right[i].y).abs() < 1e-5);
        }
    }

    #[test]
    fn orient_flips_when_cross_points_away_from_up() {
        // 切向沿 +X、法线沿 +Z 时，X×Z = -Y：与头顶反向，必须翻。
        let positions: Vec<Vec3> = (0..5)
            .map(|i| Vec3::new(i as f32 * 1e-3, 0.0, 0.0))
            .collect();
        let mut arc = LidArc::from_positions(&positions, Vec3::Z);
        assert!(orient_arc(&mut arc, Vec3::Y));
        let mid = arc.samples[arc.samples.len() / 2];
        assert!(mid.tangent.cross(mid.normal).dot(Vec3::Y) > 0.0);
        // 再翻一次应当稳定（已经是同向）。
        assert!(!orient_arc(&mut arc, Vec3::Y));
    }

    #[test]
    fn eye_node_recognition_skips_lids_and_brows() {
        assert!(is_eye_node("eye_l1"));
        assert!(is_eye_node("Eye_R"));
        assert!(is_eye_node("eyeball_L"));
        assert!(!is_eye_node("face_lid_upper_l"));
        assert!(!is_eye_node("face_brow_l"));
        assert!(!is_eye_node("eye_highlight"));
        assert!(!is_eye_node("head"));
    }

    #[test]
    fn bone_assignment_pairs_by_position_not_by_name() {
        let bones = vec![
            ("face_lid_upper_r".to_string(), Vec3::new(-0.05, 1.77, 0.02)),
            ("face_lid_upper_l".to_string(), Vec3::new(0.05, 1.77, 0.02)),
        ];
        let b = basis();
        let left = assign_bone(&bones, Vec3::new(0.034, 1.70, 0.02), Vec3::ZERO, &b).unwrap();
        let right = assign_bone(&bones, Vec3::new(-0.034, 1.70, 0.02), Vec3::ZERO, &b).unwrap();
        // +right 侧的眼配 +right 侧的骨：名字与实际侧可能相反，这里只保证两侧各一根。
        assert_eq!(left, "face_lid_upper_l");
        assert_eq!(right, "face_lid_upper_r");
        assert_ne!(left, right);

        // 眼球骨离锚点更近，但必须让位给上睑骨。
        let bones = vec![
            ("face_eye_l".to_string(), Vec3::new(0.034, 1.70, 0.02)),
            ("face_lid_upper_l".to_string(), Vec3::new(0.040, 1.74, 0.02)),
        ];
        assert_eq!(
            assign_bone(&bones, Vec3::new(0.034, 1.70, 0.02), Vec3::ZERO, &b).unwrap(),
            "face_lid_upper_l"
        );
    }

    #[test]
    fn build_geometry_offsets_each_eye_block() {
        let opts = LashOptions::default();
        let mut eyes = Vec::new();
        for (side, cx, outward) in [
            (EyeSide::Left, 0.034f32, 1.0f32),
            (EyeSide::Right, -0.034, -1.0),
        ] {
            let center = Vec3::new(cx, 1.70, 0.02);
            let ideal = lid_ideal_points(center, 0.017, outward, &basis(), &opts);
            // 直接把理想点当弧线（吸附在资产上做，这里只验拼装）。
            let mut arc = LidArc::from_positions(&ideal, Vec3::Z);
            orient_arc(&mut arc, Vec3::Y);
            eyes.push(EyeLidPlan {
                anchor: EyeAnchor {
                    side,
                    node: 0,
                    mesh: 0,
                    center,
                    radius: 0.017,
                },
                sampled: ideal.len(),
                ideal,
                arc,
                dropped: 0,
                normal_fallbacks: 0,
                max_gap: 0.0,
                bone: Some(format!("face_lid_upper_{}", side.suffix())),
                flipped: false,
            });
        }
        let plan = LashPlan {
            basis: basis(),
            eyes,
            surface_vertices: 0,
            surface_triangles: 0,
            notes: Vec::new(),
        };
        let build = plan.build_geometry(&unit_params());
        assert_eq!(build.per_eye.len(), 2);
        assert!(build.geometry.cards > 4);
        let first = &build.per_eye[0];
        let second = &build.per_eye[1];
        assert_eq!(first.index_start, 0);
        assert_eq!(second.index_start, first.index_count);
        assert_eq!(second.vertex_start, first.vertex_count);
        let total_verts = build.geometry.vertices.len() as u32;
        assert_eq!(second.vertex_start + second.vertex_count, total_verts);
        for idx in &build.geometry.indices {
            assert!(*idx < total_verts);
        }
        // 卡片数按眼记账且加起来等于总数。
        assert_eq!(
            first.cards + second.cards,
            build.geometry.cards,
            "per_eye 卡片数必须与总数对齐"
        );
    }

    fn asset_path() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/default_male_mote3_facefix.glb")
    }

    /// 真实资产验收：能认出两眼、弧线贴到脸皮上、卡片落在眼高度附近。
    #[test]
    fn mote3_asset_yields_lashes_on_the_lids() {
        let path = asset_path();
        if !path.exists() {
            return;
        }
        let file = GlbFile::from_path(&path).unwrap();
        let opts = LashOptions::default();
        let plan = plan_lashes(&file, &opts).unwrap();
        assert_eq!(plan.eyes.len(), 2, "两只眼都该规划出睫毛");
        for eye in &plan.eyes {
            assert!(
                eye.keep_ratio() >= 0.9,
                "{} 侧吸附率过低: {}/{}",
                eye.anchor.side.as_str(),
                eye.arc.samples.len(),
                eye.sampled
            );
            assert!(
                eye.max_gap <= opts.max_gap,
                "{} 侧吸附距离 {:?} 超过容差",
                eye.anchor.side.as_str(),
                eye.max_gap
            );
            assert!(eye.arc.arc_length() > 0.02, "上睑弧长应大于 2cm");
            // 弧线必须比眼球中心更靠近头顶。
            let up = |arc: &LidArc| {
                arc.samples
                    .iter()
                    .map(|s| (s.position - eye.anchor.center).dot(plan.basis.up))
                    .sum::<f32>()
                    / arc.samples.len() as f32
            };
            assert!(up(&eye.arc) > 0.0, "睫毛根部应该在上睑");
        }
        for eye in &plan.eyes {
            eprintln!(
                "[lash] {} 眼: 采样 {} 吸附 {}/{} 丢点 {} 兜底法线 {} max_gap {:.4}m 弧长 {:.1}cm 骨 {:?} 翻转 {}",
                eye.anchor.side.as_str(),
                eye.sampled,
                eye.arc.samples.len(),
                eye.sampled,
                eye.dropped,
                eye.normal_fallbacks,
                eye.max_gap,
                eye.arc.arc_length() * 100.0,
                eye.bone,
                eye.flipped
            );
        }
        eprintln!(
            "[lash] 脸皮三角形 {} 顶点 {} / notes {:?}",
            plan.surface_triangles, plan.surface_vertices, plan.notes
        );
        let build = plan.build_geometry(&unit_params());
        eprintln!(
            "[lash] 卡片 {} 顶点 {} 索引 {}",
            build.geometry.cards,
            build.geometry.vertices.len(),
            build.geometry.indices.len()
        );
        assert!(build.geometry.cards >= 10, "两根上睑至少十来根睫毛");
        assert!(build.geometry.vertices.len() >= build.geometry.cards * 4);
        // 卡片实际位置应在眼高度 ±3cm（别飞到别处）。
        let eye_y = plan.eyes[0].anchor.center.y;
        for v in &build.geometry.vertices {
            assert!(
                (v.position.y - eye_y).abs() < 0.03,
                "卡片顶点跑出眼周: {:?}",
                v.position
            );
        }
        // 两眼基向量必须单位正交。
        let b = plan.basis;
        assert!((b.right.length() - 1.0).abs() < 1e-4);
        assert!((b.up.length() - 1.0).abs() < 1e-4);
        assert!((b.front.length() - 1.0).abs() < 1e-4);
        assert!(b.right.dot(b.up).abs() < 1e-4);
    }

    #[test]
    fn asset_without_eyes_reports_instead_of_guessing() {
        // 一个只有 1 个节点、没有 eyes 的最小 glTF：应当明确报错而不是产出悬空睫毛。
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "scene": 0,
            "nodes": [{"name": "head", "mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{
                "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 1.0]
            }],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}]
        });
        let bin: Vec<u8> = (0..9).flat_map(|i| (i as f32).to_le_bytes()).collect();
        let file = GlbFile {
            json,
            bin,
            version: 2,
        };
        let err = plan_lashes(&file, &LashOptions::default()).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("眼球"), "错误应指明缺眼球: {msg}");
    }
}
