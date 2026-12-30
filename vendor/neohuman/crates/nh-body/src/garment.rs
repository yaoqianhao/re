//! 服装形态键集自动生成（M5.2）。
//!
//! # 为什么需要这一层
//!
//! 服装是**独立网格**，不继承身体的 [`MorphTarget`]。M1 之后体型全部走形态键，
//! 衣服如果自己没有同名键，身体一鼓肚子衣服就原地不动 —— 穿模从这里开始。
//!
//! # 同源契约
//!
//! 服装键与身体键**必须由同一个 [`BodyFrame`] + 同一套 [`region_of`] 生成**：
//! delta 只依赖「顶点空间位置」，因此身体表面点与紧贴其外的衣服点必然得到同一个
//! 位移向量。这是「衣服跟着身体一起变形、且间隙保持不变」的唯一可靠做法。
//!
//! 反例（禁止）：拿服装自己的包围盒推 frame。衣服只覆盖一小段身体，归一化高度
//! 与半宽都会与身体不同，同参数拉满时位移量差一截，间隙直接翻转成负值。
//!
//! # 稀疏化（M5.5 的前半）
//!
//! 每件衣服只覆盖若干高度带，腿围键对一件背心毫无意义。这里按「形态键作用带与
//! 服装覆盖区间是否有交集」裁掉无关键，避免每件服装白背 21 份全零 delta
//! （全零 target 在 glTF 里仍然是 `count × 3` 个 float，包体按件线性叠加）。
//!
//! # 外扩层（M5.3）
//!
//! 光同源还不够：身体表面与衣服表面贴在一起时，浮点误差与动画中间帧都会让两者
//! 交错。这里额外产出一个常驻权重 1 的偏移键 [`GARMENT_OFFSET_MORPH`]，沿顶点法线
//! 外推固定距离（默认 2mm），把「零间隙」变成「正间隙」。

use glam::Vec3;
use nh_mesh::{MeshLod, MorphDelta, MorphTarget, SurfaceIndex};

use crate::catalog::BodyCatalog;
use crate::field::{
    bake_body_shape_keys_with, region_of, AnatomyAnchors, BodyFieldOptions, BodyFrame,
    BodyMorphStat, BodyShape,
};

/// 服装常驻外扩键名。权重恒为 1，不参与捏脸/体型参数。
pub const GARMENT_OFFSET_MORPH: &str = "nh_garment_offset";

/// 服装表面贴合键名（M6.1，对标 Blender `Shrinkwrap`）。权重恒为 1，
/// **仅在配方显式写了 `fit.shrinkwrap` 且真的吸附到顶点时生成**。
///
/// 与重塑键的分工：重塑键把「陷进身体」的顶点推出来；本键把「浮在体表外」的顶点
/// 拉回指定间隙。方向相反、都由同一个最近体表查询驱动，但**顺序固定为
/// 贴合（snap）→ 重塑（reshape）**：先让衣服落到位，再用兜底护栏补残余穿模。
pub const GARMENT_SNAP_MORPH: &str = "nh_garment_snap";

/// 把配方里的 `fit.shrinkwrap` 翻成几何层参数（毫米 → 米、模式枚举映射）。
///
/// 为什么不把 [`nh_mesh::ShrinkwrapOptions`] 直接做成 serde 类型：`nh-customize`
/// 是纯配置层、不依赖 `nh-mesh`，真正的几何参数只在这一层才需要落地。
pub fn shrinkwrap_options(def: &nh_customize::ShrinkwrapDef) -> nh_mesh::ShrinkwrapOptions {
    use nh_customize::{FitAxis, ShrinkwrapMode};
    nh_mesh::ShrinkwrapOptions {
        mode: match def.mode {
            ShrinkwrapMode::NearestSurface => nh_mesh::WrapMode::NearestSurface,
            ShrinkwrapMode::Project => nh_mesh::WrapMode::Project,
        },
        axis: match def.axis.unwrap_or(FitAxis::Z) {
            FitAxis::X => nh_mesh::ProjectAxis::X,
            FitAxis::Y => nh_mesh::ProjectAxis::Y,
            FitAxis::Z => nh_mesh::ProjectAxis::Z,
        },
        offset_m: def.offset_mm / 1000.0,
        max_distance_m: def.max_distance_mm.map(|d| d / 1000.0),
        weight: def.weight,
        smooth: def.smooth as usize,
        include_inner: def.include_inner,
    }
}

/// 服装约束重塑键名（M5.6）。权重恒为 1，**仅在检测到穿模时生成**。///
/// 与 [`GARMENT_OFFSET_MORPH`] 的分工：
/// - 外扩键是「沿自身法线统一外推 2mm」，解决零间隙；
/// - 重塑键是「把仍落在身体内部（或不足间隙）的顶点沿最近体表方向推出去」，
///   解决装配位姿本身带来的入体。
///
/// 为什么重塑必须做成形态键而不是直接改 POSITION：改 POSITION 会动到资产的 rest
/// 造型与 UV 基线，宿主再也拿不到「未治理前的原样子」；做成常驻权重 1 的键则
/// 可随时关掉，且导出幂等（每次 emit 都从源资产重算，结果逐位一致）。
pub const GARMENT_RESHAPE_MORPH: &str = "nh_garment_reshape";

/// 服装约束重塑参数。
#[derive(Clone, Copy, Debug)]
pub struct ReshapeOptions {
    /// 目标最小间隙（米）。留一点正向余量，避免浮点抖动与动画中间帧又把顶点压回负值。
    pub margin_m: f32,
    /// 单顶点最大推出距离（米）。超出即封顶并如实计数，**不静默放大**。
    pub max_push_m: f32,
    /// 每轮之后的邻接平滑迭代次数：把推出量摊给相邻顶点，避免单点突刺。
    pub smooth_iterations: usize,
    /// 推出-复测轮数。平滑会削峰，需要多轮把残余径向间隙补回来。
    pub passes: usize,
}

impl Default for ReshapeOptions {
    fn default() -> Self {
        Self {
            // 2mm：对齐 roadmap P3「布料与皮肤之间保留 2mm 偏移层」。
            // 半毫米不够用——末轮已经收敛到 +0.05mm，但 emit 侧换一条路径（重读 GLB）
            // 复测仍有 -0.127mm 的漂移，直接判负；2mm 也给贴面顶点留出真实可见的间隙。
            margin_m: 0.002,
            // 120mm：覆盖本次实测最深的 -49.89mm，同时挡住异常法线导致的爆开。
            // 实测放宽到 200mm 会让头发顶点被推到 170mm 外「凑」达标（形态已毁），
            // 因此守住 120mm：宁可如实留 1 点残余、进 capped/inside 统计，也不伪造干净。
            max_push_m: 0.12,
            smooth_iterations: 3,
            passes: 4,
        }
    }
}

/// 重塑结果。`target` 为 None 表示「本来就没有穿模顶点」，不做任何几何改动。
#[derive(Clone, Debug)]
pub struct ReshapeOutcome {
    pub target: Option<MorphTarget>,
    /// 被改写位置的顶点数。
    pub pushed: usize,
    /// 实际最大推出距离（米）。
    pub max_push: f32,
    /// 触到 `max_push_m` 封顶的顶点数（>0 表示仍有残余穿模，必须如实披露）。
    pub capped: usize,
    /// 重塑前的最小有符号距离（米）。
    pub before_min_signed: f32,
    /// 重塑后的最小有符号距离（米）。
    pub after_min_signed: f32,
    /// 实际执行的轮数。
    pub passes: usize,
    /// 走「吸附到最近体表点 + margin」兜底的顶点数（夹缝里推不动的点）。
    pub snapped: usize,
}

/// 沿三角网格邻接关系摊平位移场（各向同性拉普拉斯平滑，位移量参与平滑、位置不参与）。
fn smooth_displacement(disp: &mut [Vec3], neighbors: &[Vec<u32>], iterations: usize) {
    if iterations == 0 {
        return;
    }
    let mut acc = vec![Vec3::ZERO; disp.len()];
    for _ in 0..iterations {
        for (i, nb) in neighbors.iter().enumerate() {
            if nb.is_empty() {
                acc[i] = disp[i];
                continue;
            }
            let mut sum = Vec3::ZERO;
            for &j in nb {
                sum += disp[j as usize];
            }
            acc[i] = disp[i] * 0.5 + (sum / nb.len() as f32) * 0.5;
        }
        disp.copy_from_slice(&acc);
    }
}

/// 由最近体表点求出「朝体外」的单位方向。
///
/// **符号必须按 `signed` 分情况**：`closest - p` 只在点位于体内（signed<0）时指向体外；
/// 点已在体外但间隙不足时，同一个向量指向的是体内——照抄就会把顶点越推越深
/// （实测残留恰好卡在 -0.496 mm，等于把 0.5 mm 的 margin 反着走了一遍）。
fn outward_dir(p: Vec3, closest: Vec3, signed: f32, fallback: Vec3) -> Option<Vec3> {
    let v = p - closest;
    let outward = if signed < 0.0 { -v } else { v };
    if outward.length_squared() > 1e-14 {
        return Some(outward.normalize());
    }
    if fallback.length_squared() > 1e-14 {
        return Some(fallback.normalize());
    }
    None
}

fn build_neighbors(indices: &[u32], vertex_count: usize) -> Vec<Vec<u32>> {
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); vertex_count];
    for tri in indices.as_chunks::<3>().0 {
        let (a, b, c) = (tri[0], tri[1], tri[2]);
        for (x, y) in [(a, b), (b, c), (c, a)] {
            if (x as usize) < vertex_count && (y as usize) < vertex_count && x != y {
                nb[x as usize].push(y);
                nb[y as usize].push(x);
            }
        }
    }
    for list in &mut nb {
        list.sort_unstable();
        list.dedup();
    }
    nb
}

/// 约束重塑：把落在身体表面以内（或间隙不足 `margin_m`）的服装顶点，沿**最近体表方向**
/// 推出去，并把位移摊平到邻域，最终产出一个权重恒 1 的形态键。
///
/// 参数全部在**同一个坐标系**下：`rest` / `posed` 必须已经换算到与 `surface` 相同的
/// 身体节点空间（调用方用 `read_mesh_vertices_in_node_space` 取数）。
///
/// # 边界（必须如实告知宿主）
///
/// 这是**约束投影**，不是物理仿真：它保证「没有顶点留在身体里」，代价是原本深深
/// 埋进躯干的下垂衣摆会被推到皮肤表面附近，视觉体积会被压扁。定位是兜底护栏，
/// 真正的解法仍是资产侧按部位重做 fit 尺度；因此 `pushed` / `max_push` / `capped`
/// 三个数字必须写进契约，不能只报一句 clean。
pub fn reshape_garment(
    rest: &[nh_mesh::Vertex],
    indices: &[u32],
    posed: &[Vec3],
    surface: &SurfaceIndex,
    opts: &ReshapeOptions,
) -> ReshapeOutcome {
    reshape_garment_masked(rest, indices, posed, surface, opts, &[])
}

/// 带「壳内侧豁免」的重塑：`exempt[i] == true` 的顶点**不参与位移场**。
///
/// 为什么必须豁免：服装是双面壳，内里顶点本来就贴着皮肤，甚至略微陷进皮肤才是正确造型。
/// 把它们一起推到体表外，会在衣服与身体之间撑出空腔、把内里顶到外表面之外，
/// 视觉上等于把衣服撑变形——外表面判据（H-1）和位移场必须是同一个口径。
///
/// `exempt` 长度不足或为空的索引一律视为「不豁免」。
pub fn reshape_garment_masked(
    rest: &[nh_mesh::Vertex],
    indices: &[u32],
    posed: &[Vec3],
    surface: &SurfaceIndex,
    opts: &ReshapeOptions,
    exempt: &[bool],
) -> ReshapeOutcome {
    let n = rest.len();
    let is_exempt = |i: usize| exempt.get(i).copied().unwrap_or(false);
    let mut out = ReshapeOutcome {
        target: None,
        pushed: 0,
        max_push: 0.0,
        capped: 0,
        before_min_signed: f32::INFINITY,
        after_min_signed: f32::INFINITY,
        passes: 0,
        snapped: 0,
    };
    if n == 0 || posed.len() != n || indices.is_empty() {
        return out;
    }
    let margin = opts.margin_m.max(0.0);
    let cap = opts.max_push_m.max(1e-6);

    // 先量一遍「治理前」：没有任何顶点不足间隙就完全不生成键，避免白背一份包体
    let mut need_any = false;
    for (i, p) in posed.iter().enumerate() {
        if is_exempt(i) {
            continue;
        }
        let hit = surface.query(*p);
        out.before_min_signed = out.before_min_signed.min(hit.signed);
        if hit.signed < margin {
            need_any = true;
        }
    }
    if !need_any {
        return out;
    }

    let neighbors = build_neighbors(indices, n);
    let mut disp = vec![Vec3::ZERO; n];
    let mut capped: Vec<bool> = vec![false; n];
    let limit = cap;

    for pass in 0..opts.passes.max(1) {
        out.passes = pass + 1;
        for i in 0..n {
            if is_exempt(i) {
                continue;
            }
            let p = posed[i] + disp[i];
            let hit = surface.query(p);
            if hit.signed >= margin {
                continue;
            }
            let need = margin - hit.signed;
            // 退化时退回顶点法线，再退回「远离体轴」的径向，保证总有可推方向
            let fallback = if rest[i].normal.length_squared() > 1e-14 {
                rest[i].normal
            } else {
                Vec3::new(p.x, 0.0, p.z)
            };
            let Some(dir) = outward_dir(p, hit.closest, hit.signed, fallback) else {
                continue;
            };
            // 封顶：已经推了这么多就到此为止，剩余量如实记 capped
            let used = disp[i].length();
            let room = (limit - used).max(0.0);
            if need > room + 1e-9 {
                capped[i] = true;
            }
            let step = need.min(room);
            if step > 0.0 {
                disp[i] += dir * step;
            }
        }
        if pass + 1 < opts.passes.max(1) {
            smooth_displacement(&mut disp, &neighbors, opts.smooth_iterations);
            // 平滑会把邻居位移摊进豁免点，等于绕开豁免把内里也推出去：显式清零。
            for (i, d) in disp.iter_mut().enumerate() {
                if is_exempt(i) {
                    *d = Vec3::ZERO;
                }
            }
        }
    }

    // 平滑会把一部分点又抹回体内，最后固定做「不平滑的补正」。
    //
    // 单方向 + 单轮不够：贴在下颌、颈根、耳后这类凹陷处的顶点，沿「最近点→自身」推一步
    // 会落进相邻另一片表面里，一轮之后仍在负侧（实测残留 11 点 / -0.397 mm）。因此这里
    // 做**贪心多方向 + 迭代到收敛**：每轮对每个不足间隙的点试两个方向（最近点外法向、
    // 顶点自身法线），用一次探测查询挑更有收益的那个，并把历史最优位移留存下来。
    // 这样只会越改越好，不会出现「补正反而更糟」的振荡。
    let mut best_signed: Vec<f32> = vec![f32::NEG_INFINITY; n];
    let mut best_disp: Vec<Vec3> = disp.clone();
    for i in 0..n {
        if is_exempt(i) {
            // 豁免点不参与任何补正：`f32::INFINITY` 让后续两段补正循环直接跳过它
            best_signed[i] = f32::INFINITY;
            best_disp[i] = Vec3::ZERO;
            continue;
        }
        let s = surface.query(posed[i] + disp[i]).signed;
        best_signed[i] = s;
        best_disp[i] = disp[i];
    }
    for _ in 0..12 {
        let mut progress = false;
        for i in 0..n {
            if best_signed[i] >= margin {
                continue;
            }
            let p = posed[i] + best_disp[i];
            let hit = surface.query(p);
            let need = (margin - hit.signed) * 1.2;
            let used = best_disp[i].length();
            let room = (limit - used).max(0.0);
            if need > room + 1e-9 {
                capped[i] = true;
            }
            let step = need.min(room);
            if step <= 1e-9 {
                continue;
            }
            let mut dirs: Vec<Vec3> = Vec::new();
            if let Some(d) = outward_dir(p, hit.closest, hit.signed, rest[i].normal) {
                dirs.push(d);
            }
            if rest[i].normal.length_squared() > 1e-14 {
                let nrm = rest[i].normal.normalize();
                if !dirs.iter().any(|d| (*d - nrm).length_squared() < 1e-8) {
                    dirs.push(nrm);
                }
            }
            for dir in dirs {
                let cand = best_disp[i] + dir * step;
                let s = surface.query(posed[i] + cand).signed;
                if s > best_signed[i] + 1e-9 {
                    best_signed[i] = s;
                    best_disp[i] = cand;
                    progress = true;
                }
            }
        }
        if !progress {
            break;
        }
    }
    // 最后一道：夹缝（下颌内侧、耳后、颈根）里的点沿方向推进会卡在局部极大——
    // 推一步就落进相邻另一片表面，四个方向都不涨，实测 24 点停在 -0.7 mm 不再动。
    // 这里改成「直接吸附到最近体表点 + 外法向 × 距离」，距离按倍数递增探测：
    // 单倍 margin 常常还在凹陷里（最近点本身就落在内壁），必须沿同一方向「逃逸」
    // 到体外为止。仍然逐点复测、受 max_push 封顶约束，不达标就保留历史最优位移，
    // 绝不硬塞。
    let mut snapped = 0usize;
    for i in 0..n {
        if best_signed[i] >= margin {
            continue;
        }
        let p = posed[i] + best_disp[i];
        let hit = surface.query(p);
        let Some(dir) = outward_dir(p, hit.closest, hit.signed, rest[i].normal) else {
            continue;
        };
        let mut best_cand: Option<Vec3> = None;
        let mut best_s = best_signed[i];
        let mut d = margin;
        while d <= limit + 1e-9 {
            let mut cand = hit.closest + dir * d - posed[i];
            // 单点还可能超出封顶：按比例缩到可用空间，宁可少推也不越过硬上限
            if cand.length() > limit {
                let scale = limit / cand.length();
                cand *= scale;
            }
            let s = surface.query(posed[i] + cand).signed;
            if s > best_s + 1e-9 {
                best_s = s;
                best_cand = Some(cand);
            }
            // 取「第一个达标的位置」而不是「一路找到最好」：后者会把头发推到离头皮
            // 十几厘米，几何虽然过闸门，形态已经变形。d 只按 1.25 倍细步递增，
            // 保证落在刚好出体的距离上。
            if best_s >= margin || cand.length() >= limit - 1e-9 {
                break;
            }
            d *= 1.25;
        }
        if let Some(cand) = best_cand {
            best_signed[i] = best_s;
            best_disp[i] = cand;
            snapped += 1;
        }
    }
    disp = best_disp;

    let mut target = MorphTarget::new(GARMENT_RESHAPE_MORPH, n);
    let mut max_push = 0.0f32;
    let mut pushed = 0usize;
    for (i, d) in disp.iter().copied().enumerate().take(n) {
        let len = d.length();
        if len > 1e-9 {
            pushed += 1;
            max_push = max_push.max(len);
        }
        target.deltas[i] = MorphDelta {
            position: d,
            normal: Vec3::ZERO,
            tangent: Vec3::ZERO,
        };
    }
    if pushed == 0 {
        return out;
    }

    // 复测（以最终位移为准，结果写进契约，不做估算）
    //
    // `capped` 的统计口径以**最终位移**为准：只要位移已经顶到 `max_push` 硬上限、且复测
    // 仍未达到 `margin`，就记一次 capped。前几轮的 `capped` 只在「想要的空间不够」时打标，
    // 而吸附阶段（`cand.length() > limit` 时按比例缩到上限）是静默截断的，实测出现过
    // 「位移 120.0mm 顶死上限、仍差 0.27mm」却上报 capped=0 的情况，契约数字失真。
    let mut after = f32::INFINITY;
    for i in 0..n {
        if is_exempt(i) {
            continue;
        }
        let hit = surface.query(posed[i] + disp[i]);
        after = after.min(hit.signed);
        let used = disp[i].length();
        // 容差放到 1mm：瘦小体型实测位移停在 119.9mm、仍差 0.27mm，
        // 按 1e-6 的严格等号会漏标，宿主就看不到「已经贴着上限但没达标」。
        if used >= limit - 1e-3 && hit.signed < margin {
            capped[i] = true;
        }
    }
    out.target = Some(target);
    out.pushed = pushed;
    out.max_push = max_push;
    out.capped = capped.iter().filter(|c| **c).count();
    out.after_min_signed = after;
    out.snapped = snapped;
    out
}

/// 服装烘焙选项。
#[derive(Clone, Debug)]
pub struct GarmentFieldOptions {
    /// 底层体形场参数。**必须与身体侧同值**，否则同源性被破坏。
    pub field: BodyFieldOptions,
    /// 沿法线的固定外扩距离（米）。
    pub offset_m: f32,
    /// 单顶点外扩上限（米），防止异常法线处爆开。
    pub offset_cap: f32,
    /// 是否按覆盖区间裁掉无关键。
    pub cull_outside_coverage: bool,
    /// 白名单：只烘这里列出的参数（id 或 morph 名都认，对应 `WearableDef::morph_follow`）。
    /// 为空 = 全部 21 个都烘。写进白名单但压根不是体型参数的 id 不报错——
    /// 装扮配方常与别的参数域混写，多写的项由装配套件侧校验。
    pub allow: Vec<String>,
}

impl Default for GarmentFieldOptions {
    fn default() -> Self {
        Self {
            field: BodyFieldOptions::default(),
            offset_m: 0.002,
            offset_cap: 0.006,
            cull_outside_coverage: true,
            allow: Vec::new(),
        }
    }
}

/// 服装键被裁的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CullReason {
    /// 该键的作用高度带与服装覆盖区间无交集。
    OutOfCoverage,
    /// 键在服装网格上命中 0 个顶点（几何上不体现，如实上报而不是伪造）。
    NoVertexTouched,
    /// 该件装扮没把这条参数写进 `morph_follow`，按配方主动放弃。
    NotRequested,
}

impl CullReason {
    pub fn key(self) -> &'static str {
        match self {
            CullReason::OutOfCoverage => "out_of_coverage",
            CullReason::NoVertexTouched => "no_vertex_touched",
            CullReason::NotRequested => "not_requested",
        }
    }
}

/// 服装键生成结果。
#[derive(Clone, Debug, Default)]
pub struct GarmentBake {
    /// 与身体同名的形态键（顺序沿用 catalog 顺序，保证可复现）。
    pub targets: Vec<MorphTarget>,
    /// 常驻外扩键。
    pub offset: Option<MorphTarget>,
    /// 逐键命中统计。
    pub stats: Vec<BodyMorphStat>,
    /// 被裁掉的键（含原因），交付时必须如实披露，不能当作「全部生效」。
    pub culled: Vec<(String, CullReason)>,
    /// 参考系（与身体侧同一个）。
    pub frame: Option<BodyFrame>,
    /// 服装顶点的高度覆盖区间（归一化 level）。
    pub coverage: Option<(f32, f32)>,
}

impl GarmentBake {
    /// 生成的键名，顺序 = catalog 顺序。
    pub fn target_names(&self) -> Vec<&str> {
        self.targets.iter().map(|t| t.name.as_str()).collect()
    }

    pub fn target_count(&self) -> usize {
        self.targets.len()
    }

    pub fn total_touched(&self) -> usize {
        self.stats.iter().map(|s| s.touched).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty() && self.offset.is_none()
    }

    /// 把身体侧的形态键权重映射成服装侧可用权重。
    ///
    /// 做法是按**名字**匹配：服装没有的键自然被丢弃（稀疏化的直接后果），
    /// 因此调用方不需要区分「这件衣服有哪些键」。
    pub fn weights_for(&self, body_weights: &[(String, f32)]) -> Vec<(String, f32)> {
        let mut out = Vec::new();
        for (name, value) in body_weights {
            if self.targets.iter().any(|t| &t.name == name) {
                out.push((name.clone(), *value));
            }
        }
        if self.offset.is_some() {
            out.push((GARMENT_OFFSET_MORPH.to_string(), 1.0));
        }
        out
    }
}

/// 形态键的作用高度带是否与服装覆盖区间有交集。
fn band_overlaps(shape: BodyShape, lo: f32, hi: f32, region_lo: f32, region_hi: f32) -> bool {
    match shape {
        // 高斯带：按中心 ± 3σ 估有效区间
        BodyShape::Radial => {
            let half = (region_hi.max(1e-4)) * 3.0;
            hi >= region_lo - half && lo <= region_lo + half
        }
        // 段拉伸 / 肩斜 / 头身比：区间本身的上下沿决定有效范围
        BodyShape::AxialY | BodyShape::ShoulderSlope | BodyShape::HeadUniform => {
            hi >= region_lo && lo <= region_hi.max(region_lo)
        }
        // 横向 / 前后向：由横向或 z 坐标闸门控制，与高度无关，一律保留
        BodyShape::AxialX | BodyShape::AxialZ => true,
        // 解剖块：作用范围由骨骼锚点决定，与归一化高度无关，一律保留。
        // 真没有顶点落在块内时，后续「0 顶点命中」的裁剪会把它剔掉，不会留下空键。
        BodyShape::Anatomy => true,
    }
}

/// 生成一件服装的完整形态键集。
///
/// `frame` 必须是**身体**的参考系（[`crate::field::body_frame`] 对基础身体网格求出的值），
/// 不能拿服装网格自己算。
pub fn bake_garment_shape_keys(
    garment: &MeshLod,
    frame: BodyFrame,
    catalog: &BodyCatalog,
    opts: &GarmentFieldOptions,
) -> GarmentBake {
    bake_garment_shape_keys_with(garment, frame, None, catalog, opts)
}

/// 带解剖锚点的服装烘焙入口（P3 起必需）。
///
/// 衣服没有骨架，只能借用**身体**的锚点表；不传锚点时胸肌 / 背阔肌这类解剖块键
/// 会整体缺失，衣服就不会跟着肌肉一起鼓——所以凡是烘焙过身体解剖块的管线，
/// 都必须把同一份 [`AnatomyAnchors`] 传进来。
pub fn bake_garment_shape_keys_with(
    garment: &MeshLod,
    frame: BodyFrame,
    anchors: Option<&AnatomyAnchors>,
    catalog: &BodyCatalog,
    opts: &GarmentFieldOptions,
) -> GarmentBake {
    let mut out = GarmentBake {
        frame: Some(frame),
        ..Default::default()
    };
    if garment.vertices.is_empty() {
        return out;
    }

    // ---- 1. 覆盖区间
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for v in &garment.vertices {
        let level = frame.level(v.position.y);
        lo = lo.min(level);
        hi = hi.max(level);
    }
    out.coverage = Some((lo, hi));

    // ---- 2. 全部键先按同一套场烘一遍（同源保证在这里）
    let full = bake_body_shape_keys_with(garment, frame, anchors, catalog, &opts.field);

    // ---- 3. 逐参数判定：覆盖裁剪优先于「0 顶点命中」
    // 判因顺序有讲究：一件背心缺腿围键，根因是「它不覆盖腿」，而不是「腿围在这件
    // 衣服上没顶点」。先说覆盖不足，交付时才能让人一眼判断是「正常稀疏」还是
    // 「参数压根没生效」。
    let mut kept: Vec<MorphTarget> = Vec::new();
    for param in &catalog.params {
        let Some(name) = param.morph else { continue };
        // 白名单同样认 morph 名：装扮配方里两种写法都有人用，认死一种会静默全裁
        if !opts.allow.is_empty()
            && !opts
                .allow
                .iter()
                .any(|a| a == param.id || param.morph == Some(a.as_str()))
        {
            out.culled
                .push((param.id.to_string(), CullReason::NotRequested));
            continue;
        }
        let region = region_of(param.id);
        if opts.cull_outside_coverage {
            if let Some(region) = region {
                if !band_overlaps(region.shape, lo, hi, region.lo, region.hi) {
                    out.culled
                        .push((param.id.to_string(), CullReason::OutOfCoverage));
                    continue;
                }
            }
        }
        match full.targets.iter().find(|t| t.name == name) {
            Some(target) => kept.push(target.clone()),
            None => out
                .culled
                .push((param.id.to_string(), CullReason::NoVertexTouched)),
        }
    }

    out.stats = full
        .stats
        .into_iter()
        .filter(|s| kept.iter().any(|t| t.name == s.name))
        .collect();
    out.targets = kept;

    // ---- 4. 常驻外扩键
    if opts.offset_m.abs() > 1e-9 {
        out.offset = Some(build_offset_target(garment, frame, opts));
    }

    out
}

/// 沿顶点法线外推固定距离。法线缺失 / 退化时退回「相对中轴的径向」。
fn build_offset_target(
    garment: &MeshLod,
    frame: BodyFrame,
    opts: &GarmentFieldOptions,
) -> MorphTarget {
    let n = garment.vertices.len();
    let mut target = MorphTarget::new(GARMENT_OFFSET_MORPH, n);
    let center = Vec3::new(frame.origin.x, 0.0, frame.origin.z);
    let dist = opts.offset_m.abs().min(opts.offset_cap.abs().max(1e-6));
    for (vi, v) in garment.vertices.iter().enumerate() {
        let mut dir = v.normal;
        if dir.length_squared() < 1e-12 {
            let radial = Vec3::new(v.position.x - center.x, 0.0, v.position.z - center.z);
            dir = if radial.length_squared() > 1e-12 {
                radial.normalize()
            } else {
                Vec3::Y
            };
        }
        target.deltas[vi] = MorphDelta {
            position: dir * dist,
            normal: Vec3::ZERO,
            tangent: Vec3::ZERO,
        };
    }
    target
}

#[cfg(test)]
mod tests {
    use super::*;
    use nh_mesh::Vertex;

    fn frame() -> BodyFrame {
        BodyFrame {
            origin: Vec3::new(0.0, 0.95, 0.0),
            foot_y: 0.0,
            height: 1.8,
            half_width: 0.25,
        }
    }

    fn ring(radius: f32, y: f32, segments: usize) -> Vec<Vertex> {
        (0..segments)
            .map(|i| {
                let a = std::f32::consts::TAU * (i as f32) / (segments as f32);
                let dir = Vec3::new(a.cos(), 0.0, a.sin());
                Vertex {
                    position: Vec3::new(dir.x * radius, y, dir.z * radius),
                    normal: dir,
                    ..Default::default()
                }
            })
            .collect()
    }

    fn catalog() -> BodyCatalog {
        BodyCatalog::default_human()
    }

    #[test]
    fn torso_garment_keeps_chest_drops_calf() {
        // 衣服只覆盖 1.15..1.55m（躯干）
        let mut garment = MeshLod::new();
        garment.vertices = ring(0.17, 1.15, 8);
        garment.vertices.extend(ring(0.17, 1.55, 8));
        let bake = bake_garment_shape_keys(
            &garment,
            frame(),
            &catalog(),
            &GarmentFieldOptions::default(),
        );
        let names = bake.target_names();
        assert!(names.contains(&"nh_body_chest_girth"), "{names:?}");
        assert!(!names.contains(&"nh_body_calf_girth"), "{names:?}");
        assert!(bake
            .culled
            .iter()
            .any(|(p, r)| p == "calf_girth" && *r == CullReason::OutOfCoverage));
        // 常驻外扩键必然存在，且长度 = 顶点数
        let offset = bake.offset.expect("offset target");
        assert_eq!(offset.deltas.len(), garment.vertices.len());
        assert!((offset.deltas[0].position.length() - 0.002).abs() < 1e-6);
    }

    fn tube(radius: f32, levels: &[f32], segments: usize) -> MeshLod {
        let mut mesh = MeshLod::new();
        for y in levels {
            mesh.vertices.extend(ring(radius, *y, segments));
        }
        mesh
    }

    #[test]
    fn same_position_yields_same_delta() {
        // 同源契约：身体表面点与紧贴其外的衣服点，同参数下的位移必须一致。
        //
        // 严格逐位相等的只有「只依赖绝对高度 / 径向方向」的键（围度、长度拉伸）；
        // 横向归一化类（臂展 / 手长）与绕 pivot 缩放类（头身比）的幅度按 lat / rel
        // 计算，衣服点比身体点外 2mm 会带来约 offset/half_width 量级的**放大**——
        // 方向朝外、间隙只增不减，属安全侧，因此这里断言「方向一致 + 幅度差 ≤ 5%」，
        // 而不是假装它们逐位相等。
        let levels = [0.55f32, 0.80, 1.05, 1.30, 1.55];
        let body = tube(0.16, &levels, 8);
        let garment = tube(0.162, &levels, 8);
        let cat = catalog();
        let opts = BodyFieldOptions::default();
        let body_bake = crate::field::bake_body_shape_keys_on(&body, frame(), &cat, &opts);
        let g_bake = bake_garment_shape_keys(
            &garment,
            frame(),
            &cat,
            &GarmentFieldOptions {
                cull_outside_coverage: false,
                offset_m: 0.0,
                ..Default::default()
            },
        );
        let mut compared = 0usize;
        for target in &body_bake.targets {
            let Some(g) = g_bake.targets.iter().find(|t| t.name == target.name) else {
                continue;
            };
            compared += 1;
            for (a, b) in target.deltas.iter().zip(g.deltas.iter()) {
                let (la, lb) = (a.position.length(), b.position.length());
                if la < 1e-6 || lb < 1e-6 {
                    assert!(
                        (la - lb).abs() < 1e-6,
                        "{} 一侧位移为零：{la} vs {lb}",
                        target.name
                    );
                    continue;
                }
                let dot = a.position.normalize().dot(b.position.normalize());
                assert!(dot > 0.999, "{} 方向不一致 dot={dot}", target.name);
                let rel = (la - lb).abs() / la.max(lb);
                assert!(rel <= 0.05, "{} 幅度差 {rel:.3} 超出 5%", target.name);
            }
        }
        assert!(compared >= 15, "只比到 {compared} 个键，同源覆盖面不足");
    }

    #[test]
    fn radial_key_matches_within_tolerance_across_offset() {
        // 围度类（Radial）只依赖高度带与径向方向：分量级差必须可忽略
        let levels = [1.05f32, 1.30, 1.45];
        let body = tube(0.16, &levels, 8);
        let garment = tube(0.162, &levels, 8);
        let cat = catalog();
        let opts = BodyFieldOptions::default();
        let body_bake = crate::field::bake_body_shape_keys_on(&body, frame(), &cat, &opts);
        let g_bake = bake_garment_shape_keys(
            &garment,
            frame(),
            &cat,
            &GarmentFieldOptions {
                cull_outside_coverage: false,
                offset_m: 0.0,
                ..Default::default()
            },
        );
        let mut checked = 0usize;
        for key in ["nh_body_chest_girth", "nh_body_waist_girth"] {
            let Some(a) = body_bake.targets.iter().find(|t| t.name == key) else {
                continue;
            };
            let Some(b) = g_bake.targets.iter().find(|t| t.name == key) else {
                continue;
            };
            checked += 1;
            for (da, db) in a.deltas.iter().zip(b.deltas.iter()) {
                assert!(
                    (da.position - db.position).length() < 1e-6,
                    "{key} delta 偏差过大：{:?} vs {:?}",
                    da.position,
                    db.position
                );
            }
        }
        assert_eq!(checked, 2, "围度键缺失，同源校验没跑到");
    }

    /// `fit.shrinkwrap` → 几何参数的毫米/米换算与枚举映射（配方写毫米、内核用米）。
    #[test]
    fn shrinkwrap_options_convert_mm_and_modes() {
        use nh_customize::{FitAxis, ShrinkwrapDef, ShrinkwrapMode};
        let def = ShrinkwrapDef {
            mode: ShrinkwrapMode::Project,
            offset_mm: 3.5,
            axis: Some(FitAxis::Y),
            max_distance_mm: Some(40.0),
            weight: 0.5,
            smooth: 2,
            include_inner: true,
        };
        let opts = shrinkwrap_options(&def);
        assert_eq!(opts.mode, nh_mesh::WrapMode::Project);
        assert_eq!(opts.axis, nh_mesh::ProjectAxis::Y);
        assert!((opts.offset_m - 0.0035).abs() < 1e-9);
        assert!((opts.max_distance_m.unwrap() - 0.04).abs() < 1e-9);
        assert_eq!(opts.smooth, 2);
        assert!(opts.include_inner);

        // 缺轴时按 Z（与 `ShrinkwrapDef::to_json` 的缺省口径一致）。
        let plain = shrinkwrap_options(&ShrinkwrapDef::default());
        assert_eq!(plain.mode, nh_mesh::WrapMode::NearestSurface);
        assert_eq!(plain.axis, nh_mesh::ProjectAxis::Z);
        assert!((plain.offset_m - 0.002).abs() < 1e-9);
        assert!(plain.max_distance_m.is_none());
    }

    #[test]
    fn weights_for_matches_by_name_and_pins_offset() {
        let mut garment = MeshLod::new();
        garment.vertices = ring(0.17, 1.36, 8);
        let bake = bake_garment_shape_keys(
            &garment,
            frame(),
            &catalog(),
            &GarmentFieldOptions::default(),
        );
        let body_weights = vec![
            ("nh_body_chest_girth".to_string(), 0.8),
            ("nh_body_calf_girth".to_string(), 0.5),
        ];
        let mapped = bake.weights_for(&body_weights);
        assert!(mapped
            .iter()
            .any(|(n, v)| n == "nh_body_chest_girth" && *v == 0.8));
        assert!(!mapped.iter().any(|(n, _)| n == "nh_body_calf_girth"));
        assert!(mapped
            .iter()
            .any(|(n, v)| n == GARMENT_OFFSET_MORPH && *v == 1.0));
    }

    #[test]
    fn allow_list_limits_baking_and_reports_not_requested() {
        let mut garment = MeshLod::new();
        garment.vertices = ring(0.17, 1.15, 8);
        garment.vertices.extend(ring(0.17, 1.55, 8));
        let bake = bake_garment_shape_keys(
            &garment,
            frame(),
            &catalog(),
            &GarmentFieldOptions {
                allow: vec!["chest_girth".to_string(), "waist_girth".to_string()],
                ..Default::default()
            },
        );
        let names = bake.target_names();
        assert_eq!(names, vec!["nh_body_chest_girth", "nh_body_waist_girth"]);
        let not_requested: Vec<&str> = bake
            .culled
            .iter()
            .filter(|(_, r)| *r == CullReason::NotRequested)
            .map(|(id, _)| id.as_str())
            .collect();
        assert!(
            not_requested.contains(&"calf_girth") && not_requested.len() >= 15,
            "白名单外的键必须如实记 not_requested：{not_requested:?}"
        );
    }

    #[test]
    fn empty_garment_is_reported_not_faked() {
        let garment = MeshLod::new();
        let bake = bake_garment_shape_keys(
            &garment,
            frame(),
            &catalog(),
            &GarmentFieldOptions::default(),
        );
        assert!(bake.is_empty());
        assert!(bake.coverage.is_none());
    }

    /// 单位球（半径 0.1m）表面的经纬网格，法线朝外，索引为三角形列表。
    fn sphere_surface(radius: f32, lat: usize, lon: usize) -> (Vec<Vec3>, Vec<u32>) {
        let mut pos = Vec::new();
        for i in 0..=lat {
            let theta = std::f32::consts::PI * (i as f32) / (lat as f32);
            for j in 0..=lon {
                let phi = std::f32::consts::TAU * (j as f32) / (lon as f32);
                pos.push(Vec3::new(
                    radius * theta.sin() * phi.cos(),
                    radius * theta.cos(),
                    radius * theta.sin() * phi.sin(),
                ));
            }
        }
        let row = lon + 1;
        let mut idx = Vec::new();
        for i in 0..lat {
            for j in 0..lon {
                let a = i * row + j;
                let b = a + 1;
                let c = a + row;
                let d = c + 1;
                idx.extend_from_slice(&[a as u32, b as u32, c as u32]);
                idx.extend_from_slice(&[b as u32, d as u32, c as u32]);
            }
        }
        (pos, idx)
    }

    #[test]
    fn capped_counts_vertices_that_hit_the_hard_limit() {
        // 深埋 80mm、上限只给 5mm：任何顶点都推不出去，必须**全部**记 capped。
        // 修正前这类「按比例缩到上限就静默截断」的点不会进 capped，契约数字失真。
        let (pos, idx) = sphere_surface(0.1, 24, 48);
        let surface = SurfaceIndex::build(&pos, &idx).expect("build sphere");

        let mut garment: Vec<nh_mesh::Vertex> = Vec::new();
        for k in 0..24 {
            let a = std::f32::consts::TAU * (k as f32) / 24.0;
            let dir = Vec3::new(a.cos(), 0.0, a.sin());
            garment.push(nh_mesh::Vertex {
                position: dir * 0.02,
                normal: dir,
                ..Default::default()
            });
        }
        let idx: Vec<u32> = (0..garment.len() as u32).collect();
        let posed: Vec<Vec3> = garment.iter().map(|v| v.position).collect();
        let opts = ReshapeOptions {
            margin_m: 0.002,
            max_push_m: 0.005,
            smooth_iterations: 0,
            passes: 2,
        };
        let out = reshape_garment(&garment, &idx, &posed, &surface, &opts);
        assert!(out.pushed > 0, "深埋顶点必须被处理：{out:?}");
        assert_eq!(
            out.capped, out.pushed,
            "顶到 max_push 硬上限且仍不足 margin 的顶点必须全部记 capped：{out:?}"
        );
        assert!(
            out.after_min_signed < opts.margin_m,
            "残余不足 margin 必须如实报出：{out:?}"
        );
        assert!(
            out.max_push <= opts.max_push_m + 1e-6,
            "封顶后单点位移不得越过硬上限：{out:?}"
        );
    }

    #[test]
    fn masked_reshape_leaves_exempt_vertices_untouched() {
        // H-1 的一致性要求：外表面判据豁免了壳内侧，位移场也必须豁免同一批点，
        // 否则内里会被推到体表外、在衣内撑出空腔。这里把一半顶点标成豁免（内里），
        // 断言它们位移恒为 0，且不计入 pushed、也不拉低 after_min_signed。
        let (pos, idx) = sphere_surface(0.1, 24, 48);
        let surface = SurfaceIndex::build(&pos, &idx).expect("build sphere");

        let mut garment: Vec<nh_mesh::Vertex> = Vec::new();
        for k in 0..24 {
            let a = std::f32::consts::TAU * (k as f32) / 24.0;
            let dir = Vec3::new(a.cos(), 0.0, a.sin());
            let r = if k % 2 == 0 { 0.02 } else { 0.03 };
            garment.push(nh_mesh::Vertex {
                position: dir * r,
                normal: dir,
                ..Default::default()
            });
        }
        let idx: Vec<u32> = (0..garment.len() as u32).collect();
        let posed: Vec<Vec3> = garment.iter().map(|v| v.position).collect();
        let exempt: Vec<bool> = (0..garment.len()).map(|i| i % 2 == 0).collect();
        let opts = ReshapeOptions {
            margin_m: 0.002,
            max_push_m: 0.12,
            smooth_iterations: 2,
            passes: 3,
        };

        let masked = reshape_garment_masked(&garment, &idx, &posed, &surface, &opts, &exempt);
        let target = masked.target.clone().expect("应有 reshape 键");
        for (i, d) in target.deltas.iter().enumerate() {
            if exempt[i] {
                assert_eq!(
                    d.position,
                    Vec3::ZERO,
                    "豁免顶点 {i} 的位移必须为 0（含平滑后）"
                );
            } else {
                assert!(
                    d.position.length() > 1e-4,
                    "非豁免顶点 {i} 应被推动：{:?}",
                    d.position
                );
            }
        }
        assert!(masked.pushed > 0);
        assert_eq!(
            masked.pushed,
            exempt.iter().filter(|e| !**e).count(),
            "pushed 只统计参与位移场的顶点"
        );
        assert!(
            masked.after_min_signed >= opts.margin_m - 1e-6,
            "外表面顶点应被推到 margin 之外：{masked:?}"
        );

        // 无豁免时同参数下应有更多顶点被推动（内里也一起推），证明掩码确实起作用。
        let full = reshape_garment(&garment, &idx, &posed, &surface, &opts);
        assert!(
            full.pushed > masked.pushed,
            "不带豁免时参与位移的顶点应更多：full={} masked={}",
            full.pushed,
            masked.pushed
        );
    }
}
