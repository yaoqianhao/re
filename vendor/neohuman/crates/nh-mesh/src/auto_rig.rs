//! 自动绑定：把预设骨架对齐到目标网格，并生成蒙皮权重。
//!
//! 设计取舍（本模块只有 `std` + `glam` + `nh-skeleton`，不引入任何第三方 crate）：
//! - **不做热扩散 / 体素化**：那类算法需要求解稀疏线性系统（第三方线性代数）或体素网格（内存爆炸）。
//!   这里用「骨段最近距离 + 反距离幂次衰减 + 拓扑邻域平滑」，在 9 万面以内的人形网格上足够稳。
//! - **手指数值粗糙但稳定**：手指骨段很短、彼此间距小于指节粗细，反距离权重会把权重
//!   摊到相邻手指上（这就是「已知粗糙位置」）。算法上保证：每顶点影响骨数 ≤ 4、权重和恒 1、
//!   零权重顶点数 0、任何输入都不 panic（所有除法都有 eps 兜底）。
//! - **面部骨 / IK 骨不参与自动权重**：面部 24 根 `face_*` 骨由 morph 驱动（见 `nh-face`），
//!   不参与蒙皮求解可以让脸跟随 `head` 整体形变；`ik_*` 是 IK 辅助骨，UE 里也只做约束。
//!
//! 坐标系约定与仓库一致：右手系、Y 轴朝上、单位为米；91 骨基准骨架朝向 +Z（见 `nh_skeleton::mannequin`）。

use crate::mesh::{MeshLod, SkeletalMesh};
use crate::vertex::{SkinWeights, Vertex};
use glam::{Quat, Vec3, Vec4};
use nh_skeleton::Skeleton;

/// 轴对齐包围盒（米）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
        }
    }
}

impl Bounds {
    /// 由顶点集合求包围盒；空集合返回零盒（`is_empty` 为真）。
    pub fn of_vertices(vertices: &[Vertex]) -> Self {
        let mut iter = vertices.iter().filter(|v| v.position.is_finite());
        let Some(first) = iter.next() else {
            return Self::default();
        };
        let mut min = first.position;
        let mut max = first.position;
        for v in iter {
            min = min.min(v.position);
            max = max.max(v.position);
        }
        Self { min, max }
    }

    /// 包围盒没有有效尺寸（空网格 / 退化网格）。
    pub fn is_empty(&self) -> bool {
        let size = self.size();
        size.x <= 1e-6 && size.y <= 1e-6 && size.z <= 1e-6
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn height(&self) -> f32 {
        self.size().y
    }
}

/// 对齐选项。
#[derive(Clone, Copy, Debug)]
pub struct FitOptions {
    /// 绕 Y 轴翻转 180°（模型朝向与预设相反时使用）。
    pub flip_facing: bool,
    /// 按手部几何估计「手臂下垂角」，把上臂链旋转到与模型姿态一致（T-pose / A-pose 对齐）。
    pub align_arms: bool,
    /// 目标身高覆盖（默认用包围盒高度）。
    pub height_override: Option<f32>,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            flip_facing: false,
            align_arms: true,
            height_override: None,
        }
    }
}

/// 对齐报告。
#[derive(Clone, Debug)]
pub struct FitReport {
    /// 等比缩放系数。
    pub scale: f32,
    /// 根骨平移（把骨架搬到模型位置）。
    pub offset: Vec3,
    /// 是否做过 180° 朝向翻转。
    pub flipped: bool,
    /// 上臂链实际旋转角（度，正数表示上调，负数表示下垂）。
    pub arm_delta_deg: f32,
    /// 预设骨架的基准身高（米）。
    pub preset_height: f32,
    /// 目标网格身高（米）。
    pub target_height: f32,
    /// 绑定后骨骼到表面的中位偏离（相对身高，0.02 = 2%）。None 表示无法度量（空网格）。
    pub bind_score: Option<f32>,
    /// 对齐过程中的补充说明（给 CLI 报告用）。
    pub notes: Vec<String>,
}

impl FitReport {
    /// 追加一条说明。
    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    /// 取走全部说明。
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }
}

/// 权重算法选项。
#[derive(Clone, Copy, Debug)]
pub struct WeightOptions {
    /// 候选骨数量（参与反距离计算的最近骨数）。
    pub candidates: usize,
    /// 反距离幂次；越大权重越集中在最近骨。
    pub falloff: f32,
    /// 拓扑邻域平滑遍数。
    pub smooth_passes: usize,
    /// 平滑强度 (0, 1]。
    pub smooth_lambda: f32,
}

impl Default for WeightOptions {
    fn default() -> Self {
        Self {
            candidates: 8,
            falloff: 4.0,
            smooth_passes: 2,
            smooth_lambda: 0.5,
        }
    }
}

/// 权重实测报告（验收数字全在这里）。
#[derive(Clone, Debug)]
pub struct WeightReport {
    pub vertex_count: usize,
    /// 骨架总骨数。
    pub bone_count: usize,
    /// 实际拿到非零权重的骨数。
    pub influenced_bones: usize,
    /// 每顶点影响骨数分布：下标 = 影响骨数（0..=4）。
    pub histogram: [usize; 5],
    /// 权重和相对 1 的最大偏差。
    pub max_sum_error: f32,
    /// 零权重顶点数（必须为 0）。
    pub zero_weight_vertices: usize,
    /// 最小非零权重。
    pub min_weight: f32,
    /// 平均影响骨数。
    pub mean_influences: f32,
    pub smooth_passes: usize,
    pub candidates: usize,
    pub falloff: f32,
}

impl WeightReport {
    pub fn summary(&self) -> String {
        format!(
            "顶点 {} | 骨 {} (影响 {}) | 影响骨数分布 0:{} 1:{} 2:{} 3:{} 4:{} | 平均 {:.2} | 权重和最大偏差 {:.3e} | 零权重 {} | 最小权重 {:.4}",
            self.vertex_count,
            self.bone_count,
            self.influenced_bones,
            self.histogram[0],
            self.histogram[1],
            self.histogram[2],
            self.histogram[3],
            self.histogram[4],
            self.mean_influences,
            self.max_sum_error,
            self.zero_weight_vertices,
            self.min_weight
        )
    }
}

/// 一次「对齐 + 赋权」的完整报告。
#[derive(Clone, Debug)]
pub struct BindReport {
    pub fit: FitReport,
    pub weights: WeightReport,
}

impl BindReport {
    pub fn summary(&self) -> String {
        format!(
            "缩放 {:.4} | 身高 {:.3}→{:.3} | 翻转 {} | 上臂对齐 {:+.1}° | {}",
            self.fit.scale,
            self.fit.preset_height,
            self.fit.target_height,
            if self.fit.flipped { "是" } else { "否" },
            self.fit.arm_delta_deg,
            self.weights.summary()
        )
    }
}

/// 骨段：一根骨参与距离计算的线段集合（有子骨则连成若干线段，无子骨退化为点）。
type Segments = Vec<(Vec3, Vec3)>;

fn point_segment_dist2(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= 1e-12 {
        return (p - a).length_squared();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length_squared()
}

/// 不参与自动权重的骨：面部骨（由 morph 驱动）、IK 辅助骨、根骨。
fn is_weight_excluded(name: &str) -> bool {
    name.starts_with("face_") || name.starts_with("ik_") || name == "root"
}

/// 骨架静止姿态的骨段集合（按骨索引对齐，被排除的骨为空）。
fn build_segments(skeleton: &Skeleton) -> Vec<Segments> {
    let globals = skeleton.rest_global();
    let mut segs: Vec<Segments> = vec![Vec::new(); skeleton.len()];
    for (i, bone) in skeleton.bones().iter().enumerate() {
        if is_weight_excluded(&bone.name) {
            continue;
        }
        let origin = globals[i].translation;
        let children = skeleton.children_of(i as u16);
        if children.is_empty() {
            segs[i].push((origin, origin));
        } else {
            for child in children {
                segs[i].push((origin, globals[child as usize].translation));
            }
        }
    }
    segs
}

/// 把预设骨架按包围盒等比缩放到目标网格上。
///
/// 只改根骨的局部变换（平移 + 统一缩放 + 可选 180° 翻转），子骨全部靠父级缩放继承，
/// 因此骨骼相对比例、手指长度、面部骨偏移都不会被破坏。
pub fn fit_preset(preset: &Skeleton, bounds: Bounds, opts: FitOptions) -> (Skeleton, FitReport) {
    let preset_height = nh_skeleton::mannequin::MANNEQUIN_HEIGHT;
    let target_height = opts.height_override.unwrap_or_else(|| bounds.height());
    if bounds.is_empty() || target_height <= 1e-6 {
        return (
            preset.clone(),
            FitReport {
                scale: 1.0,
                offset: Vec3::ZERO,
                flipped: false,
                arm_delta_deg: 0.0,
                bind_score: None,
                preset_height,
                target_height: target_height.max(0.0),
                notes: Vec::new(),
            },
        );
    }

    let scale = (target_height / preset_height).clamp(1e-4, 1e4);
    let flip = if opts.flip_facing {
        180f32.to_radians()
    } else {
        0.0
    };
    let flip_q = Quat::from_rotation_y(flip);

    // 预设骨架的包围盒基准（见 mannequin::MANNEQUIN_*）：把它的「脚底 / 中心」对到目标网格上。
    let preset_center = Vec3::new(
        nh_skeleton::mannequin::MANNEQUIN_CENTER_X,
        nh_skeleton::mannequin::MANNEQUIN_MIN_Y,
        nh_skeleton::mannequin::MANNEQUIN_CENTER_Z,
    );
    let target_anchor = Vec3::new(bounds.center().x, bounds.min.y, bounds.center().z);
    let offset = target_anchor - flip_q * (preset_center * scale);

    let fitted = rebuild_with_root(preset, scale, offset, flip_q);

    (
        fitted,
        FitReport {
            scale,
            offset,
            flipped: opts.flip_facing,
            arm_delta_deg: 0.0,
            bind_score: None,
            preset_height,
            target_height,
            notes: Vec::new(),
        },
    )
}

/// 按「根骨平移 + 统一缩放 + 可选翻转」重建骨架（保持父子顺序与局部旋转）。
fn rebuild_with_root(base: &Skeleton, scale: f32, offset: Vec3, flip_q: Quat) -> Skeleton {
    let mut builder = nh_skeleton::BoneBuilder::new();
    for bone in base.bones() {
        let mut t = bone.rest_local;
        if bone.parent.is_none() {
            t.translation = offset + flip_q * (t.translation * scale);
            t.rotation = (flip_q * t.rotation).normalize();
            t.scale *= scale;
        }
        builder.push(bone.name.clone(), bone.parent.map(|p| p as usize), t);
    }
    builder.build(base.name()).unwrap_or_else(|_| base.clone())
}

/// 复制骨架并替换指定骨的局部旋转。
fn rebuild_with_rotations(base: &Skeleton, overrides: &[(u16, Quat)]) -> Skeleton {
    let mut builder = nh_skeleton::BoneBuilder::new();
    for (i, bone) in base.bones().iter().enumerate() {
        let mut t = bone.rest_local;
        if let Some((_, q)) = overrides.iter().find(|(idx, _)| *idx as usize == i) {
            t.rotation = *q;
        }
        builder.push(bone.name.clone(), bone.parent.map(|p| p as usize), t);
    }
    builder.build(base.name()).unwrap_or_else(|_| base.clone())
}

/// 用网格几何估计手臂下垂角（度，正数表示手臂向外下方垂）。
///
/// 估计方式：取「手臂外侧区域」（|x| 超过半臂展的 55%、且高度在 35% 身高以上）的顶点，
/// 最小二乘拟合 `y = a·|x| + b`，下垂角 = atan(-a)。样本不足时返回 `None`（视为无法判定）。
fn estimate_mesh_arm_droop(vertices: &[Vertex], bounds: &Bounds) -> Option<f32> {
    if bounds.is_empty() {
        return None;
    }
    let half_span = bounds.size().x * 0.5;
    let threshold = half_span * 0.55;
    let y_floor = bounds.min.y + bounds.height() * 0.35;
    if threshold <= 1e-6 {
        return None;
    }
    let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (0f32, 0f32, 0f32, 0f32, 0f32);
    for v in vertices {
        let ax = v.position.x.abs();
        if ax < threshold || v.position.y < y_floor {
            continue;
        }
        n += 1.0;
        sx += ax;
        sy += v.position.y;
        sxx += ax * ax;
        sxy += ax * v.position.y;
    }
    if n < 20.0 {
        return None;
    }
    let denom = n * sxx - sx * sx;
    if denom.abs() < 1e-9 {
        return None;
    }
    let slope = (n * sxy - sx * sy) / denom;
    Some(((-slope).atan()).to_degrees())
}

/// 预设骨架自身的手臂下垂角：由 `upperarm_l` → `hand_l` 的骨向量直接算出。
fn preset_arm_droop(skeleton: &Skeleton) -> Option<f32> {
    let upper = skeleton.find("upperarm_l")?;
    let hand = skeleton.find("hand_l")?;
    let a = skeleton.rest_global_of(upper).translation;
    let b = skeleton.rest_global_of(hand).translation;
    let dx = (b.x - a.x).abs();
    if dx < 1e-6 {
        return None;
    }
    Some(((-(b.y - a.y) / dx).atan()).to_degrees())
}

/// 按网格姿态旋转左右上臂链，返回实际施加的旋转角（度）。
///
/// 只转 `upperarm_*`：前臂、手、手指都是它的子骨，会随父级一起摆到与模型一致的下垂角上。
/// 旋转角被限制在 ±40° 内，偏差小于 5° 视为无需对齐（避免对细节做无意义的抖动）。
fn align_pose(mut skeleton: Skeleton, vertices: &[Vertex], bounds: &Bounds) -> (Skeleton, f32) {
    let Some(mesh_droop) = estimate_mesh_arm_droop(vertices, bounds) else {
        return (skeleton, 0.0);
    };
    let Some(preset_droop) = preset_arm_droop(&skeleton) else {
        return (skeleton, 0.0);
    };
    let delta = (mesh_droop - preset_droop).clamp(-40.0, 40.0);
    if delta.abs() < 5.0 {
        return (skeleton, 0.0);
    }
    let theta = delta.to_radians();
    let mut overrides: Vec<(u16, Quat)> = Vec::new();
    for (index, name) in [
        (skeleton.find("upperarm_l"), "l"),
        (skeleton.find("upperarm_r"), "r"),
    ] {
        let Some(index) = index else { continue };
        let angle = if name == "l" { -theta } else { theta };
        let rotation = Quat::from_rotation_z(angle);
        let parent_world = skeleton
            .bones()
            .get(index as usize)
            .and_then(|b| b.parent)
            .map(|p| skeleton.rest_global_of(p).rotation)
            .unwrap_or(Quat::IDENTITY);
        let local = skeleton.bone(index).rest_local.rotation;
        let new_local = (parent_world.inverse() * rotation * parent_world * local).normalize();
        overrides.push((index, new_local));
    }
    if overrides.is_empty() {
        return (skeleton, 0.0);
    }
    skeleton = rebuild_with_rotations(&skeleton, &overrides);
    (skeleton, delta)
}

/// 粗略打分：骨骼探针点到最近网格顶点的距离中位数（相对身高）。
///
/// 用途是「两种姿态对齐方案二选一」的廉价判据——只需骨点 × 采样顶点，不必先算权重，
/// 100 万顶点量级的资产也只多花一次性把扫描。返回值越小说明骨架越贴着网格。
fn bones_mesh_score(skeleton: &Skeleton, vertices: &[Vertex], bounds: &Bounds) -> Option<f32> {
    let height = bounds.height();
    if vertices.is_empty() || height <= 1e-6 {
        return None;
    }
    let step = (vertices.len() / 250_000).max(1);
    let samples: Vec<Vec3> = vertices
        .iter()
        .step_by(step)
        .map(|v| v.position)
        .filter(|p| p.is_finite())
        .collect();
    // 低模资产也能量化：下限放到 8，否则 28 顶点的简单网格会「无法体检」而漏掉告警。
    if samples.len() < 8 {
        return None;
    }
    let mut probes: Vec<Vec3> = Vec::new();
    for segs in build_segments(skeleton) {
        for (a, b) in segs {
            probes.push(a);
            probes.push((a + b) * 0.5);
            probes.push(b);
        }
    }
    if probes.is_empty() {
        return None;
    }
    let mut dists = Vec::with_capacity(probes.len());
    for p in &probes {
        let mut best = f32::INFINITY;
        for q in &samples {
            let d = (*q - *p).length_squared();
            if d < best {
                best = d;
            }
        }
        if best.is_finite() {
            dists.push(best.sqrt() / height);
        }
    }
    if dists.is_empty() {
        return None;
    }
    dists.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(dists[dists.len() / 2])
}

/// 对 LOD 求自动权重（原地写入 `lod.weights` 并重建 section 的 bone_map）。
pub fn auto_weights(lod: &mut MeshLod, skeleton: &Skeleton, opts: WeightOptions) -> WeightReport {
    let segment_sets = build_segments(skeleton);
    let candidate_count = opts.candidates.clamp(1, 8);
    let falloff = opts.falloff.max(0.5);
    let vertex_count = lod.vertices.len();

    let bone_candidates: Vec<usize> = segment_sets
        .iter()
        .enumerate()
        .filter(|(_, segs)| !segs.is_empty())
        .map(|(i, _)| i)
        .collect();

    if vertex_count == 0 || bone_candidates.is_empty() {
        lod.weights = vec![SkinWeights::none(); vertex_count];
        return WeightReport {
            vertex_count,
            bone_count: skeleton.len(),
            influenced_bones: 0,
            histogram: [vertex_count, 0, 0, 0, 0],
            max_sum_error: 0.0,
            zero_weight_vertices: vertex_count,
            min_weight: 0.0,
            mean_influences: 0.0,
            smooth_passes: opts.smooth_passes,
            candidates: candidate_count,
            falloff,
        };
    }

    // ---- 1) 反距离权重（每顶点保留 candidates 个最近骨） ----
    let mut sparse: Vec<Vec<(u16, f32)>> = Vec::with_capacity(vertex_count);
    for v in &lod.vertices {
        let p = v.position;
        // 小顶堆式线性选择：候选数很小（≤8），直接维护有序数组。
        let mut best: Vec<(f32, u16)> = Vec::with_capacity(candidate_count + 1);
        for &bone in &bone_candidates {
            let mut d2 = f32::MAX;
            for &(a, b) in &segment_sets[bone] {
                d2 = d2.min(point_segment_dist2(p, a, b));
            }
            if !d2.is_finite() {
                continue;
            }
            if best.len() < candidate_count {
                best.push((d2, bone as u16));
                best.sort_by(|x, y| x.0.total_cmp(&y.0));
            } else if d2 < best[candidate_count - 1].0 {
                best[candidate_count - 1] = (d2, bone as u16);
                best.sort_by(|x, y| x.0.total_cmp(&y.0));
            }
        }

        if best.is_empty() {
            // 理论上不会发生（骨段非空），兜底挂根骨，保证不出现零权重顶点。
            sparse.push(vec![(0, 1.0)]);
            continue;
        }
        let mut pairs: Vec<(u16, f32)> = best
            .iter()
            .map(|&(d2, bone)| {
                let d = d2.sqrt();
                (bone, 1.0 / (d.powf(falloff) + 1e-9))
            })
            .collect();
        normalize_sparse(&mut pairs);
        sparse.push(pairs);
    }

    // ---- 2) 拓扑邻域平滑 ----
    if opts.smooth_passes > 0 {
        let adjacency = build_adjacency(lod);
        let lambda = opts.smooth_lambda.clamp(0.0, 1.0);
        for _ in 0..opts.smooth_passes {
            let previous = sparse.clone();
            for (vi, neighbors) in adjacency.iter().enumerate() {
                if neighbors.is_empty() {
                    continue;
                }
                let mut acc: Vec<(u16, f32)> = Vec::with_capacity(previous[vi].len() + 8);
                for &(bone, weight) in &previous[vi] {
                    acc.push((bone, weight * (1.0 - lambda)));
                }
                let share = lambda / neighbors.len() as f32;
                for &nb in neighbors {
                    for &(bone, weight) in &previous[nb as usize] {
                        acc.push((bone, weight * share));
                    }
                }
                let mut merged = merge_sparse(acc);
                normalize_sparse(&mut merged);
                sparse[vi] = merged;
            }
        }
    }

    // ---- 3) 截断到 4 影响并归一化 ----
    let mut histogram = [0usize; 5];
    let mut max_sum_error = 0f32;
    let mut zero_weight_vertices = 0usize;
    let mut min_weight = f32::MAX;
    let mut influence_sum = 0usize;
    let mut used_bones = std::collections::BTreeSet::new();

    let mut weights = Vec::with_capacity(vertex_count);
    for pairs in &sparse {
        let truncated = SkinWeights::from_pairs(
            &pairs
                .iter()
                .map(|&(bone, weight)| (bone, weight))
                .collect::<Vec<_>>(),
        );
        let count = truncated.count();
        histogram[count.min(4)] += 1;
        influence_sum += count;
        if count == 0 {
            zero_weight_vertices += 1;
        }
        for inf in truncated.iter() {
            min_weight = min_weight.min(inf.weight);
            used_bones.insert(inf.bone);
        }
        let error = (truncated.sum() - 1.0).abs();
        if count > 0 {
            max_sum_error = max_sum_error.max(error);
        }
        weights.push(truncated);
    }
    lod.weights = weights;
    for section in &mut lod.sections {
        section.rebuild_bone_map(&lod.weights);
    }

    let mean_influences = if vertex_count > 0 {
        influence_sum as f32 / vertex_count as f32
    } else {
        0.0
    };
    WeightReport {
        vertex_count,
        bone_count: skeleton.len(),
        influenced_bones: used_bones.len(),
        histogram,
        max_sum_error,
        zero_weight_vertices,
        min_weight: if min_weight.is_finite() {
            min_weight
        } else {
            0.0
        },
        mean_influences,
        smooth_passes: opts.smooth_passes,
        candidates: candidate_count,
        falloff,
    }
}

fn normalize_sparse(pairs: &mut Vec<(u16, f32)>) {
    let sum: f32 = pairs.iter().map(|p| p.1).filter(|w| w.is_finite()).sum();
    if !sum.is_finite() || sum <= 0.0 {
        let fallback = pairs.first().map(|p| p.0).unwrap_or(0);
        pairs.clear();
        pairs.push((fallback, 1.0));
        return;
    }
    for p in pairs.iter_mut() {
        p.1 /= sum;
    }
    pairs.retain(|p| p.1 > 0.0);
}

/// 合并同骨权重并按权重降序保留前 `MAX_INFLUENCES + 4` 项（平滑后再截断）。
fn merge_sparse(pairs: Vec<(u16, f32)>) -> Vec<(u16, f32)> {
    let mut sorted = pairs;
    sorted.sort_by_key(|p| p.0);
    let mut out: Vec<(u16, f32)> = Vec::with_capacity(sorted.len());
    for (bone, weight) in sorted {
        match out.last_mut() {
            Some(last) if last.0 == bone => last.1 += weight,
            _ => out.push((bone, weight)),
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.truncate(nh_core::MAX_INFLUENCES + 4);
    out
}

/// 由索引缓冲构建顶点一邻域（去重）。
fn build_adjacency(lod: &MeshLod) -> Vec<Vec<u32>> {
    let mut sets: Vec<Vec<u32>> = vec![Vec::new(); lod.vertices.len()];
    for section in &lod.sections {
        for tri in section.indices.chunks(3) {
            let (a, b, c) = (tri[0], tri[1], tri[2]);
            link(&mut sets, a, b);
            link(&mut sets, b, c);
            link(&mut sets, c, a);
        }
    }
    for neighbors in &mut sets {
        neighbors.sort_unstable();
        neighbors.dedup();
    }
    sets
}

fn link(sets: &mut [Vec<u32>], a: u32, b: u32) {
    let (ai, bi) = (a as usize, b as usize);
    if ai == bi || ai >= sets.len() || bi >= sets.len() {
        return;
    }
    sets[ai].push(b);
    sets[bi].push(a);
}

/// 一步到位：把预设骨架对齐到网格并写入权重，返回新的骨架与报告。
pub fn bind_preset(
    mesh: &mut SkeletalMesh,
    preset: &Skeleton,
    fit: FitOptions,
    weights: WeightOptions,
) -> BindReport {
    bind_preset_with_skeleton(mesh, preset, fit, weights).1
}

/// 同 `bind_preset`，但把对齐后的骨架一并返回：导出带蒙皮的 GLB 需要骨架的静止姿态
/// 与 `inverse_bind()` 矩阵，而 `BindReport` 里没有骨架本体。
pub fn bind_preset_with_skeleton(
    mesh: &mut SkeletalMesh,
    preset: &Skeleton,
    fit: FitOptions,
    weights: WeightOptions,
) -> (Skeleton, BindReport) {
    let bounds = mesh
        .lods
        .first()
        .map(|lod| Bounds::of_vertices(&lod.vertices))
        .unwrap_or_default();
    let (mut skeleton, mut fit_report) = fit_preset(preset, bounds, fit);
    // 姿态对齐（T-pose / A-pose）：按模型手臂的实际下垂角把上臂链摆过去，再据此算权重。
    if fit.align_arms {
        if let Some(lod) = mesh.lods.first() {
            // 姿态对齐是有风险的猜测：把 A-pose 骨架抬到 T-pose 能救 T-pose 资产，
            // 但对本来就匹配的资产会把手骨甩出网格（实测第三方 T-pose 角色 2.15% → 5.73%）。
            // 所以两套方案都打分，只采纳确实更贴合的那一套。
            let (aligned, delta) = align_pose(skeleton.clone(), &lod.vertices, &bounds);
            if delta.abs() > 1e-4 {
                let base_score = bones_mesh_score(&skeleton, &lod.vertices, &bounds);
                let new_score = bones_mesh_score(&aligned, &lod.vertices, &bounds);
                let keep_aligned = match (base_score, new_score) {
                    (Some(b), Some(n)) => n < b * 0.98,
                    _ => false,
                };
                if keep_aligned {
                    fit_report.arm_delta_deg = delta;
                    skeleton = aligned;
                    if let (Some(b), Some(n)) = (base_score, new_score) {
                        fit_report.note(format!(
                            "上臂按网格姿态对齐 {delta:+.1}°（骨骼-表面中位 {:.2}% → {:.2}%）",
                            b * 100.0,
                            n * 100.0
                        ));
                    }
                } else {
                    fit_report.arm_delta_deg = 0.0;
                    if let (Some(b), Some(n)) = (base_score, new_score) {
                        fit_report.note(format!(
                            "上臂对齐 {delta:+.1}° 会更差（{:.2}% → {:.2}%），已保留预设姿态",
                            b * 100.0,
                            n * 100.0
                        ));
                    }
                }
            }
        }
    }
    finish_bind(mesh, skeleton, fit_report, weights)
}

/// 骨-表面偏离的两档阈值（相对身高）。
///
/// 这个指标是「骨探针到最近顶点」的粗度量，受网格密度影响：低模/大块面人形天然在
/// 5% 上下，所以 5% 只作提示，不判断错绑。真正的错绑（骨架整套离体，如把躺倒资产
/// 硬套 Y-up 骨架，实测 191%）会拉高一个数量级，用 25% 兜住既灵敏又不会误报。
pub const BIND_SCORE_NOTE: f32 = 0.05;
/// 超过此值视为骨架与网格严重错位，必须显式告警。
pub const BIND_SCORE_ALERT: f32 = 0.25;

fn finish_bind(
    mesh: &mut SkeletalMesh,
    skeleton: Skeleton,
    mut fit_report: FitReport,
    weights: WeightOptions,
) -> (Skeleton, BindReport) {
    // 绑定后体检：把「骨离体」量化成一个可复现的数字，而不是只靠肉眼判断。
    // 注意这是「骨探针到最近顶点」的粗指标，低模/大块面资产天然偏高，所以只报数、
    // 不设硬阈值——真正的错绑判定要看 `verify` 与人工复核。
    if let Some(lod) = mesh.lods.first() {
        let bounds = Bounds::of_vertices(&lod.vertices);
        fit_report.bind_score = bones_mesh_score(&skeleton, &lod.vertices, &bounds);
        if let Some(score) = fit_report.bind_score {
            if score > BIND_SCORE_ALERT {
                fit_report.note(format!(
                    "告警：骨骼-表面中位偏离 {:.0}%，骨架与网格严重错位（疑似轴向/朝向未校正）。请开启 --auto-orient 重跑，或在上游把资产摆成 Y-up、面朝 +Z",
                    score * 100.0
                ));
            } else if score > BIND_SCORE_NOTE {
                fit_report.note(format!(
                    "提示：骨骼-表面中位偏离 {:.2}%，体型/姿态与预设差异较大，建议人工复核",
                    score * 100.0
                ));
            }
        }
    }
    mesh.skeleton_name = skeleton.name().to_string();
    let lod = mesh.lods.first_mut();
    let weight_report = match lod {
        Some(lod) => auto_weights(lod, &skeleton, weights),
        None => WeightReport {
            vertex_count: 0,
            bone_count: skeleton.len(),
            influenced_bones: 0,
            histogram: [0; 5],
            max_sum_error: 0.0,
            zero_weight_vertices: 0,
            min_weight: 0.0,
            mean_influences: 0.0,
            smooth_passes: weights.smooth_passes,
            candidates: weights.candidates,
            falloff: weights.falloff,
        },
    };
    (
        skeleton,
        BindReport {
            fit: fit_report,
            weights: weight_report,
        },
    )
}

// ---------------------------------------------------------------------------
// 外部导入资产的空间体检 + 自动对齐
//
// 外部资产进 `rig` 前必须满足：Y-up、面朝 +Z、身高与基准一致。位置由
// `load_static_mesh` + `fit_preset` 自动落地，本段补上「轴向 / 朝向 / 尺寸」三项。
// 全部判据只依赖几何本身（不读命名、不读元数据），因此对任意静态网格都成立。
// ---------------------------------------------------------------------------

/// 预设骨架的朝向约定：Y 轴朝上、面朝 **+Z**（同 `nh_skeleton::mannequin`）。
///
/// 2026-11-09 由 `-Z` 翻正：23 根面骨原先挂在 head 后侧，预览与 ROI 统计都取到了后脑，
/// 实测资产鼻唇突出在 +Z 侧，故此约定与面骨摆放一并改到 +Z。
pub const PRESET_FACING: Vec3 = Vec3::Z;

/// 外部资产对齐选项。
#[derive(Clone, Copy, Debug)]
pub struct AlignOptions {
    /// 自动纠正身体轴与前向（false 表示只体检、不动网格）。
    pub auto_orient: bool,
    /// 归一化身高（米）；None 表示保持原尺寸。
    pub target_height: Option<f32>,
    /// 自动纠正之后再翻 180°（手动兜底）。
    pub flip_facing: bool,
}

impl Default for AlignOptions {
    fn default() -> Self {
        Self {
            auto_orient: true,
            target_height: None,
            flip_facing: false,
        }
    }
}

/// 对齐体检结果：记录「检测到什么、纠正了多少」，用于报告复核与回归。
#[derive(Clone, Debug)]
pub struct AlignReport {
    /// 检测到的身体轴：`"X"` / `"Y"` / `"Z"`。
    pub up_axis: &'static str,
    /// 头在该轴的哪一端：`"+"` / `"-"`。
    pub head_side: &'static str,
    /// 原始坐标里的前向（如 `"-Z"`）；判不出时为 `"?"`。
    pub facing_before: &'static str,
    /// 摆正身体轴用掉的旋转角（度）。
    pub up_fix_deg: f32,
    /// 摆正前向用掉的偏航角（度，含 `--flip`）。
    pub yaw_fix_deg: f32,
    /// 实际作用到网格的统一缩放。
    pub scale: f32,
    /// 对齐前身高（米，沿检测到的身体轴）。
    pub height_before: f32,
    /// 对齐后身高（米，Y 轴，缩放后）。
    pub height_after: f32,
    /// 前向判定是否可信。
    pub facing_confident: bool,
    /// 体检备注。
    pub notes: Vec<String>,
}

impl Default for AlignReport {
    fn default() -> Self {
        Self {
            up_axis: "?",
            head_side: "?",
            facing_before: "?",
            up_fix_deg: 0.0,
            yaw_fix_deg: 0.0,
            scale: 1.0,
            height_before: 0.0,
            height_after: 0.0,
            facing_confident: false,
            notes: Vec::new(),
        }
    }
}

impl AlignReport {
    /// 是否真的动过网格。
    pub fn changed(&self) -> bool {
        (self.scale - 1.0).abs() > 1e-6 || self.up_fix_deg > 1e-4 || self.yaw_fix_deg > 1e-4
    }

    fn note(&mut self, msg: impl Into<String>) {
        self.notes.push(msg.into());
    }
}

/// 外部资产导入前的空间对齐：识别身高主导轴与朝向，必要时旋转，并按需归一化身高。
///
/// 只改 `lod` 的顶点/法线/切线（morph delta 一并变换），不碰骨骼、不影响蒙皮。
pub fn align_external_mesh(lod: &mut MeshLod, opts: AlignOptions) -> AlignReport {
    let mut report = AlignReport::default();
    if lod.vertices.is_empty() {
        report.note("网格无顶点，跳过对齐");
        return report;
    }
    let points: Vec<Vec3> = lod
        .vertices
        .iter()
        .map(|v| v.position)
        .filter(|p| p.is_finite())
        .collect();
    let bounds = bounds_of(&points);
    if bounds.is_empty() {
        report.note("包围盒退化（所有顶点重合），跳过对齐");
        return report;
    }

    // 1) 身高主导轴 = 包围盒最长轴。
    let size = bounds.size();
    let (axis_name, axis_len, axis) = if size.y >= size.x && size.y >= size.z {
        ("Y", size.y, Vec3::Y)
    } else if size.z >= size.x {
        ("Z", size.z, Vec3::Z)
    } else {
        ("X", size.x, Vec3::X)
    };
    report.up_axis = axis_name;
    report.height_before = axis_len;

    // 2) 头在哪一端：脚底（平）的末端薄片比头顶（尖）宽。
    let head_dir = detect_head_axis(&points, axis, &mut report.notes);
    report.head_side = if head_dir.dot(axis) >= 0.0 { "+" } else { "-" };

    // 3) 摆正身体轴到 +Y。
    let mut quat = Quat::IDENTITY;
    if opts.auto_orient {
        quat = Quat::from_rotation_arc(head_dir, Vec3::Y).normalize();
        if !quat.is_finite() {
            quat = Quat::IDENTITY;
        }
        report.up_fix_deg = quat.to_axis_angle().1.to_degrees().abs();
        if report.up_fix_deg > 0.5 && axis_name != "Y" {
            report.note(format!(
                "身体轴为 {} 轴（长 {:.3} m），已旋转 {:.1}° 摆正到 Y-up",
                axis_name, axis_len, report.up_fix_deg
            ));
        }
    } else {
        report.note("auto_orient 关闭：只体检，未旋转网格");
    }

    // 4) 前向：脚掌在水平面内沿前后明显长于左右，脚尖朝远离身体中心的一侧。
    let rotated: Vec<Vec3> = points.iter().map(|p| quat * *p).collect();
    let rb = bounds_of(&rotated);
    if opts.auto_orient {
        let (dir, conf) = detect_facing(&rotated, &rb);
        report.facing_before = facing_name(quat.inverse() * dir);
        report.facing_confident = conf >= 0.35;
        if report.facing_confident {
            // 把检测到的前向转到 +Z（PRESET_FACING）：+Z 的方位角为 0，故取反角。
            let yaw = -dir.x.atan2(dir.z);
            // 真人形很少严格左右对称（装备、姿势、扫描噪声都会拉扯对称轴），实测第三方
            // 资产在「本来就面朝 +Z」时残差最优解会偏 3°~5°。小于 8° 视为已对齐，
            // 不做无意义旋转，避免把好资产转到歪的位置上。
            const YAW_DEAD_ZONE_DEG: f32 = 8.0;
            if yaw.to_degrees().abs() > YAW_DEAD_ZONE_DEG {
                quat = Quat::from_rotation_y(yaw) * quat;
                report.yaw_fix_deg = yaw.to_degrees().abs();
                report.note(format!(
                    "前向原为 {}，已偏航 {:.1}° 转到 +Z",
                    report.facing_before, report.yaw_fix_deg
                ));
            } else if yaw.abs() > 1e-4 {
                report.note(format!(
                    "前向已接近 +Z（偏航残差 {:.1}°，在 {:.0}° 死区内），未旋转",
                    yaw.to_degrees().abs(),
                    YAW_DEAD_ZONE_DEG
                ));
            }
        } else {
            report.note(format!(
                "脚部形状不足以判定前向（置信度 {:.2}），未自动纠正朝向；必要时用 --flip 或上游把脸摆到 +Z",
                conf
            ));
        }
    } else {
        report.facing_before = "?";
    }

    if opts.flip_facing {
        quat = Quat::from_rotation_y(core::f32::consts::PI) * quat;
        report.yaw_fix_deg += 180.0;
        report.facing_confident = true;
        report.note("按 --flip 额外翻 180°".to_string());
    }

    // 5) 尺寸归一化（同时缩顶点，避免只缩骨架导致网格与骨全离体）。
    let rotated: Vec<Vec3> = points.iter().map(|p| quat * *p).collect();
    let rotated_bounds = bounds_of(&rotated);
    // 身高口径取「身高主导轴」的长度，不取 Y 尺寸：auto_orient 关闭时网格没摆正，
    // 躺倒资产（Z-up）的 Y 尺寸是身体厚度（0.3~0.4 m），拿它当身高会把整具人压扁。
    report.height_after = if opts.auto_orient {
        rotated_bounds.size().y
    } else {
        axis_len
    };
    let scale = match opts.target_height {
        Some(t) if t > 0.01 && report.height_after > 1e-6 => {
            let s = (t / report.height_after).clamp(0.001, 1000.0);
            report.note(format!(
                "身高 {:.3} m → {:.3} m（×{:.4}），网格与骨架同步缩放",
                report.height_after,
                report.height_after * s,
                s
            ));
            s
        }
        _ => 1.0,
    };
    report.scale = scale;
    report.height_after *= scale;

    // 缩放以「旋转后包围盒中心」为轴心：外部资产常常本来就远离原点（如以脚底为原点
    // 建在 120 m 外），直接乘 scale 会把它推到 12000 m，导出后在引擎里模型飞出场景。
    let pivot = Vec3::new(
        rotated_bounds.center().x,
        rotated_bounds.min.y,
        rotated_bounds.center().z,
    );

    for v in &mut lod.vertices {
        v.position = (quat * v.position - pivot) * scale + pivot;
        v.normal = (quat * v.normal).normalize_or_zero();
        let t = v.tangent;
        let t3 = (quat * Vec3::new(t.x, t.y, t.z)).normalize_or_zero();
        v.tangent = Vec4::new(t3.x, t3.y, t3.z, t.w);
    }
    for mt in &mut lod.morph_targets {
        for d in &mut mt.deltas {
            d.position = (quat * d.position) * scale;
            d.normal = (quat * d.normal).normalize_or_zero();
            d.tangent = (quat * d.tangent).normalize_or_zero();
        }
    }

    // 6) 落地归零：把网格摆回原点（水平居中、脚底贴 y=0），与预设基座同一口径。
    //    骨架由 fit_preset 按网格包围盒锚定，会自动跟随，不需要单独搬。
    //    归零与判轴无关：判定关掉只是「别替我转轴并朝向」，位置仍要落到与预设同一口径，
    //    否则外部资产在引擎里会出现在离原点几百米的位置。
    {
        let moved: Vec<Vec3> = lod
            .vertices
            .iter()
            .map(|v| v.position)
            .filter(|p| p.is_finite())
            .collect();
        let fb = bounds_of(&moved);
        if !fb.is_empty() {
            let shift = Vec3::new(-fb.center().x, -fb.min.y, -fb.center().z);
            let far = shift.length() > 1e-4;
            if far {
                for v in &mut lod.vertices {
                    v.position += shift;
                }
                report.note(format!(
                    "位置已归零：水平居中、脚底贴 y=0（原偏移 {:.3}, {:.3}, {:.3} m）",
                    -shift.x, -shift.y, -shift.z
                ));
            }
        }
    }

    report
}

/// 从一批模型空间点判定「资产前向」（脸朝向）的公开入口。
///
/// 与 [`detect_facing`] 是同一份实现，只是把包围盒这一步收进来，调用方（预览相机、
/// 后方裁剪、体检报告）不必各求一次包围盒、也不必知道镜像残差这套内部约定。
/// 返回 `(前向单位向量, 置信度)`；点太少或几何退化时退回 [`PRESET_FACING`] 且置信度为 0，
/// 调用方据此决定是否相信这个前向（置信度 0 意味着"按预设约定来"）。
pub fn detect_facing_of_points(points: &[Vec3]) -> (Vec3, f32) {
    let bounds = bounds_of(points);
    let (dir, conf) = detect_facing(points, &bounds);
    let dir = if dir.is_finite() && dir.length_squared() > 1e-12 {
        dir.normalize()
    } else {
        PRESET_FACING
    };
    (dir, conf)
}

fn bounds_of(points: &[Vec3]) -> Bounds {
    let mut iter = points.iter().copied().filter(|p| p.is_finite());
    let Some(first) = iter.next() else {
        return Bounds::default();
    };
    let mut min = first;
    let mut max = first;
    for p in iter {
        min = min.min(p);
        max = max.max(p);
    }
    Bounds { min, max }
}

fn axis_word(axis: Vec3) -> &'static str {
    if axis.dot(Vec3::X).abs() > 0.5 {
        "X"
    } else if axis.dot(Vec3::Y).abs() > 0.5 {
        "Y"
    } else {
        "Z"
    }
}

fn facing_name(v: Vec3) -> &'static str {
    let a = v.abs();
    if a.x >= a.z && a.x >= a.y {
        if v.x >= 0.0 {
            "+X"
        } else {
            "-X"
        }
    } else if a.z >= a.y {
        if v.z >= 0.0 {
            "+Z"
        } else {
            "-Z"
        }
    } else if v.y >= 0.0 {
        "+Y"
    } else {
        "-Y"
    }
}

/// 沿 `axis` 取某一端 `frac` 比例的薄片，返回该薄片在垂直平面上的跨度。
fn end_slab_span(points: &[Vec3], axis: Vec3, at_max: bool, frac: f32) -> f32 {
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in points {
        let t = p.dot(axis);
        lo = lo.min(t);
        hi = hi.max(t);
    }
    if !lo.is_finite() || hi - lo <= 1e-9 {
        return 0.0;
    }
    let cut = if at_max {
        hi - (hi - lo) * frac
    } else {
        lo + (hi - lo) * frac
    };
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut n = 0usize;
    for p in points {
        let t = p.dot(axis);
        if (at_max && t >= cut) || (!at_max && t <= cut) {
            min = min.min(*p);
            max = max.max(*p);
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let s = max - min;
    (s - axis * s.dot(axis)).length()
}

/// 判定头在 `axis` 的哪一端：脚底平、头顶尖，故末端薄片更宽的一端是脚。
fn detect_head_axis(points: &[Vec3], axis: Vec3, notes: &mut Vec<String>) -> Vec3 {
    let span_max = end_slab_span(points, axis, true, 0.03);
    let span_min = end_slab_span(points, axis, false, 0.03);
    if span_max <= 1e-6 || span_min <= 1e-6 {
        return axis;
    }
    let ratio = span_min / span_max;
    if ratio > 1.12 {
        axis // 起点端更宽 → 头在正端
    } else if ratio < 1.0 / 1.12 {
        -axis // 终点端更宽 → 头在负端
    } else {
        notes.push(format!(
            "两端末端宽度接近（{:.3} vs {:.3}），按默认假设头在 +{} 端",
            span_max,
            span_min,
            axis_word(axis)
        ));
        axis
    }
}

/// 以 `theta` 方向的水平轴为镜像轴时，点云关于该轴的对称性残差（0 = 完全对称）。
///
/// 用「排序后首尾配对求和」而不是直方图：直方图在分箱边界上会错位一格，
/// 让本应对称的基准资产算出非零残差；配对法连续、无分箱伪影。
fn mirror_residual(sample: &[Vec3], theta: f32) -> f32 {
    let (ax, az) = (theta.cos(), theta.sin());
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in sample {
        let u = p.x * ax + p.z * az;
        lo = lo.min(u);
        hi = hi.max(u);
    }
    let center = (lo + hi) * 0.5;
    let half = ((hi - lo) * 0.5).max(1e-6);
    let mut us: Vec<f32> = sample
        .iter()
        .map(|p| p.x * ax + p.z * az - center)
        .collect();
    us.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    let n = us.len();
    if n < 2 {
        return 0.0;
    }
    let mut acc = 0.0f32;
    for i in 0..n / 2 {
        acc += (us[i] + us[n - 1 - i]).abs();
    }
    acc / (n / 2) as f32 / half
}

/// 在 Y-up 空间里判定前向。
///
/// 判据不是「脚掌 PCA」，而是**左右镜像对称**：人形沿矢状面近似对称，沿冠状面
/// （前后）明显不对称（脚尖前伸、后脑与面部厚度不同）。对 0…180° 的候选水平轴
/// 逐一度量「以该轴为镜像轴时的质量残差」（32 档直方图首尾相减），残差最小的轴
/// 即左右轴，其垂直水平轴即前后轴；再用脚部最远端偏离躯干中心的方向定符号。
///
/// 这样说是因为前一版用脚部 PCA 主轴当前后轴，遇到**双脚分开**的人形（两脚间距
/// 方差 > 单脚长度方差）会把左右判成前后，基准资产被误转 90°。
fn detect_facing(points: &[Vec3], bounds: &Bounds) -> (Vec3, f32) {
    const STEPS: usize = 36; // 每 5° 一个候选轴
    let h = bounds.size().y.max(1e-6);

    // 抽样：最多 8000 个点，够稳且够快。
    let stride = (points.len() / 8000).max(1);
    let sample: Vec<Vec3> = points.iter().step_by(stride).copied().collect();
    if sample.len() < 64 {
        return (PRESET_FACING, 0.0);
    }

    // 粗扫 5°/档，再在最优档 ±5° 内细扫 0.25°/档，避免把 5° 量化误差带到偏航修正上。
    let mut residuals = [0.0f32; STEPS];
    for (step, slot) in residuals.iter_mut().enumerate() {
        let theta = core::f32::consts::PI * (step as f32) / (STEPS as f32);
        *slot = mirror_residual(&sample, theta);
    }
    let mut best = 0usize;
    for step in 1..STEPS {
        if residuals[step] < residuals[best] {
            best = step;
        }
    }
    let coarse = core::f32::consts::PI * (best as f32) / (STEPS as f32);
    let mut theta_side = coarse;
    let mut refined = residuals[best];
    const FINE: usize = 40; // ±5° / 0.25°
    for k in 0..=FINE {
        let theta =
            coarse - 5.0f32.to_radians() + 10.0f32.to_radians() * (k as f32) / (FINE as f32);
        let res = mirror_residual(&sample, theta);
        if res < refined {
            refined = res;
            theta_side = theta;
        }
    }
    let side = Vec3::new(theta_side.cos(), 0.0, theta_side.sin());
    // 前后轴 = 左右轴在水平面内逆时针转 90°。
    let front = Vec3::new(-side.z, 0.0, side.x);

    let r_side = refined;
    let r_front = mirror_residual(&sample, theta_side + core::f32::consts::FRAC_PI_2);
    // 前后越不对称、左右越对称，判据越可信。
    let conf = ((r_front - r_side) / r_front.max(1e-6) * 2.0).clamp(0.0, 1.0);
    if conf <= 0.0 {
        return (PRESET_FACING, 0.0);
    }

    // 身体水平中心取躯干段（30%~70% 身高）的质心：脚趾/裙摆不会把中心带偏。
    let (mut ox, mut oz, mut torso_n) = (0.0f32, 0.0f32, 0usize);
    for p in points {
        if p.y > bounds.min.y + 0.30 * h && p.y < bounds.min.y + 0.70 * h {
            ox += p.x;
            oz += p.z;
            torso_n += 1;
        }
    }
    if torso_n >= 16 {
        ox /= torso_n as f32;
        oz /= torso_n as f32;
    } else {
        ox = (bounds.min.x + bounds.max.x) * 0.5;
        oz = (bounds.min.z + bounds.max.z) * 0.5;
    }

    // 脚尖指向哪边，哪边就是前方。
    let mut foot: Vec<f32> = Vec::new();
    for p in points {
        if p.y < bounds.min.y + 0.10 * h {
            foot.push((p.x - ox) * front.x + (p.z - oz) * front.z);
        }
    }
    if foot.len() < 16 {
        return (PRESET_FACING, 0.0);
    }
    let along = foot_forward(&foot);
    let dir = if along >= 0.0 { front } else { -front };
    (dir, conf)
}

/// 脚部沿前后轴的偏移量指向哪半边，返回该偏移（正 = 候选 front 一侧）。
///
/// 主判据是**质量偏向**：脚掌与脚趾铺开的面远大于脚跟，中位数相对自身包围盒
/// 中点的偏移就指向脚尖。早先取的是「离躯干中心最远的那个脚部点」，遇到靴跟
/// 这类资产会翻车 —— mote3 脚尖铺到 +0.15 m、脚跟只探到 -0.11 m，但腰前襟把
/// 躯干重心带到 +0.086 m，脚跟那几十个点反而成了最远点，整具人被判成面朝背
/// 面，默认视角一打开就是后脑勺。质量几乎对称时（合成脚型、方块脚）退回极值
/// 判据：某端伸出尖角比整段均匀更说明朝向。
fn foot_forward(foot: &[f32]) -> f32 {
    let mut sorted = foot.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let (lo, hi) = (sorted[0], sorted[sorted.len() - 1]);
    let half = ((hi - lo) * 0.5).max(1e-6);
    let skew = (median - (lo + hi) * 0.5) / half;
    if skew.abs() >= 0.15 {
        return skew;
    }
    let mut far = 0.0f32;
    for t in foot {
        if t.abs() > far.abs() {
            far = *t;
        }
    }
    far
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshSection;
    use nh_skeleton::mannequin_91;

    /// 简化人形：脚掌（宽 0.5）＋脚尖（+X 凸出）＋躯干＋较窄的头。总高 1.8 m。
    fn proto_human() -> MeshLod {
        let mut lod = MeshLod::new();
        {
            let mut push = |x0: f32, x1: f32, y0: f32, y1: f32, z0: f32, z1: f32| {
                for i in 0..4 {
                    for j in 0..4 {
                        for k in 0..4 {
                            let t = |a: f32, b: f32, n: usize| a + (b - a) * (n as f32 / 3.0);
                            lod.vertices.push(Vertex {
                                position: Vec3::new(t(x0, x1, i), t(y0, y1, j), t(z0, z1, k)),
                                ..Default::default()
                            });
                        }
                    }
                }
            };
            push(-0.25, 0.25, 0.0, 0.10, -0.12, 0.12); // 脚掌
            push(0.25, 0.45, 0.0, 0.05, -0.05, 0.05); // 脚尖（朝 +X）
            push(-0.15, 0.15, 0.10, 1.70, -0.10, 0.10); // 躯干
            push(-0.10, 0.10, 1.70, 1.80, -0.09, 0.09); // 头（窄）
        }
        lod
    }

    #[test]
    fn auto_orient_brings_z_up_asset_back_to_y_up() {
        let mut lod = proto_human();
        // 模拟「Z-up 导出」：绕 X 转 -90°，身高落到 Z 轴、头朝 -Z。
        let q = Quat::from_rotation_x(-core::f32::consts::FRAC_PI_2);
        for v in &mut lod.vertices {
            v.position = q * v.position;
        }
        let report = align_external_mesh(&mut lod, AlignOptions::default());
        assert_eq!(report.up_axis, "Z");
        assert_eq!(report.head_side, "-");
        assert!(
            report.up_fix_deg > 80.0,
            "应转约 90°: {}",
            report.up_fix_deg
        );
        let b = Bounds::of_vertices(&lod.vertices);
        assert!(
            (b.size().y - 1.8).abs() < 0.02,
            "身高应回到 Y 轴: {:?}",
            b.size()
        );
        assert!(b.size().x < 0.35, "X 应是左右宽度: {:?}", b.size());
        assert!(b.size().z > 0.5, "Z 应含脚尖的前后长度: {:?}", b.size());
    }

    #[test]
    fn auto_orient_yaws_face_to_positive_z() {
        let mut lod = proto_human();
        let report = align_external_mesh(&mut lod, AlignOptions::default());
        assert_eq!(report.facing_before, "+X");
        assert!(report.facing_confident, "脚部形状应可判前向");
        assert!(
            (report.yaw_fix_deg - 90.0).abs() < 1.0,
            "应偏航 90°: {}",
            report.yaw_fix_deg
        );
        // 脚尖那块的第 i=3 个 x 顶点（原 (0.45, 0.05, 0.05)）应落到 +Z 侧。
        let toe = lod.vertices[127].position;
        assert!(toe.z > 0.2, "脚尖应朝 +Z: {:?}", toe);
        assert!(toe.x.abs() < 0.2, "脚尖应在中线附近: {:?}", toe);
    }

    #[test]
    fn auto_orient_normalizes_height_together_with_mesh() {
        let mut lod = proto_human();
        for v in &mut lod.vertices {
            v.position *= 100.0; // 厘米单位的资产，高 180
        }
        let report = align_external_mesh(
            &mut lod,
            AlignOptions {
                auto_orient: true,
                target_height: Some(1.826),
                flip_facing: false,
            },
        );
        let b = Bounds::of_vertices(&lod.vertices);
        assert!(
            (b.size().y - 1.826).abs() < 0.01,
            "网格应缩到 1.826 m: {}",
            b.size().y
        );
        assert!(
            (report.scale - 1.826 / 180.0).abs() < 1e-3,
            "{}",
            report.scale
        );
        assert!(report.changed());
    }

    /// 造一根竖直的「人形柱」：0.2m 宽的方柱，高 1.8m。
    fn column_mesh(width: f32, height: f32) -> SkeletalMesh {
        let mut lod = MeshLod::new();
        for i in 0..7 {
            let y = height * i as f32 / 6.0;
            for (x, z) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                lod.vertices.push(Vertex {
                    position: Vec3::new(x * width * 0.5, y, z * width * 0.5),
                    ..Default::default()
                });
            }
        }
        let mut indices = Vec::new();
        for i in 0..6u32 {
            let base = i * 4;
            indices.extend_from_slice(&[
                base,
                base + 1,
                base + 5,
                base,
                base + 5,
                base + 4,
                base + 1,
                base + 2,
                base + 6,
                base,
                base + 1,
                base + 2,
            ]);
        }
        lod.sections.push(MeshSection {
            material: 0,
            indices,
            bone_map: Vec::new(),
        });
        let mut mesh = SkeletalMesh::new("column", "preset");
        mesh.lods = vec![lod];
        mesh
    }

    #[test]
    fn fit_scales_preset_to_target_height() {
        let preset = mannequin_91();
        let mut mesh = column_mesh(0.3, 1.5);
        let report = bind_preset(
            &mut mesh,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        );
        assert!((report.fit.scale - 1.5 / nh_skeleton::mannequin::MANNEQUIN_HEIGHT).abs() < 1e-3);
        assert!(!report.fit.flipped);
    }

    #[test]
    fn weights_are_complete_and_normalized() {
        let preset = mannequin_91();
        let mut mesh = column_mesh(0.3, 1.8);
        let report = bind_preset(
            &mut mesh,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        );
        assert_eq!(report.weights.zero_weight_vertices, 0, "不允许零权重顶点");
        assert!(report.weights.max_sum_error < 1e-4);
        assert!(report.weights.histogram[0] == 0);
        assert!(report.weights.influenced_bones > 3);
        let lod = mesh.lod0();
        assert_eq!(lod.weights.len(), lod.vertices.len());
    }

    #[test]
    fn face_and_ik_bones_get_no_automatic_weight() {
        let preset = mannequin_91();
        let mut mesh = column_mesh(0.3, 1.8);
        bind_preset(
            &mut mesh,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        );
        for weights in &mesh.lod0().weights {
            for inf in weights.iter() {
                let name = &preset.bone(inf.bone).name;
                assert!(!name.starts_with("face_"), "面部骨不应参与自动权重：{name}");
                assert!(!name.starts_with("ik_"), "IK 骨不应参与自动权重：{name}");
            }
        }
    }

    #[test]
    fn empty_mesh_does_not_panic() {
        let preset = mannequin_91();
        let mut mesh = SkeletalMesh::new("empty", "preset");
        let report = bind_preset(
            &mut mesh,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        );
        assert_eq!(report.weights.vertex_count, 0);
    }

    #[test]
    fn flip_facing_mirrors_skeleton_offset_only() {
        let preset = mannequin_91();
        let mesh = column_mesh(0.3, 1.8);
        let bounds = Bounds::of_vertices(&mesh.lod0().vertices);
        let (flipped, report) = fit_preset(
            &preset,
            bounds,
            FitOptions {
                flip_facing: true,
                ..Default::default()
            },
        );
        assert!(report.flipped);
        let head = flipped.rest_global_of(flipped.find("head").unwrap());
        assert!(head.translation.is_finite());
    }

    #[test]
    fn auto_orient_off_still_normalizes_by_height_axis() {
        // 躺倒资产（身高在 Z 轴、Y 轴只剩 0.367 m 厚度）+ 关闭自动校正：
        // 归一化必须按身高主导轴走，否则会把 1.8 m 的人按 Y 厚度压成 0.37 m。
        let mut lod = proto_human();
        let q = Quat::from_rotation_x(-core::f32::consts::FRAC_PI_2);
        for v in &mut lod.vertices {
            v.position = q * v.position;
        }
        let report = align_external_mesh(
            &mut lod,
            AlignOptions {
                auto_orient: false,
                target_height: Some(1.826),
                flip_facing: false,
            },
        );
        assert_eq!(report.up_axis, "Z", "关闭校正仍要报出主导轴");
        assert_eq!(report.up_fix_deg, 0.0, "关闭校正不得旋转");
        assert!(
            (report.height_after - 1.826).abs() < 0.02,
            "身高应按主轴缩到 1.826: {}",
            report.height_after
        );
        let b = Bounds::of_vertices(&lod.vertices);
        assert!(
            (b.size().z - 1.826).abs() < 0.02,
            "Z 轴（原身高）应缩到 1.826: {:?}",
            b.size()
        );
        assert!(
            b.size().y < 0.40,
            "Y 轴应仍是身体厚度、未被当成身高: {:?}",
            b.size()
        );
    }

    #[test]
    fn auto_orient_off_still_recenters_position() {
        // 关闭自动校正当且仅当「不转轴、不改朝向」；位置仍要归零到与预设同一口径。
        let mut lod = proto_human();
        for v in &mut lod.vertices {
            v.position += Vec3::new(120.0, 5.0, -80.0);
        }
        let report = align_external_mesh(
            &mut lod,
            AlignOptions {
                auto_orient: false,
                target_height: None,
                flip_facing: false,
            },
        );
        let b = Bounds::of_vertices(&lod.vertices);
        assert!(b.center().x.abs() < 1e-3, "水平应居中: {:?}", b.center());
        assert!(b.center().z.abs() < 1e-3, "水平应居中: {:?}", b.center());
        assert!(b.min.y.abs() < 1e-3, "脚底应贴 y=0: {:?}", b.min);
        assert!(
            report.notes.iter().any(|n| n.contains("位置已归零")),
            "应记账归零: {:?}",
            report.notes
        );
    }

    #[test]
    fn bind_score_reported_for_low_poly_mesh() {
        // 28 顶点的极简网格此前会因采样下限 32 而「无法体检」，现在必须能给出数字。
        let preset = mannequin_91();
        let mut mesh = column_mesh(0.06, 1.8);
        let report = bind_preset(
            &mut mesh,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        );
        let score = report.fit.bind_score.expect("低模也应能量化骨-表面偏离");
        assert!(score.is_finite() && score > 0.0, "细杆偏离应为正: {score}");
    }

    #[test]
    fn bind_alerts_when_skeleton_fully_off_mesh() {
        // 1.2 m 宽的方柱等同于「骨架整套离体」：权重仍能算出、verify 也不报错，
        // 只有 bind_score 能把这个静默错绑抓出来。
        let preset = mannequin_91();
        let mut mesh = column_mesh(1.2, 1.8);
        let report = bind_preset(
            &mut mesh,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        );
        let score = report.fit.bind_score.expect("应能量化");
        assert!(score > BIND_SCORE_ALERT, "应触发告警档: {score}");
        assert!(
            report.fit.notes.iter().any(|n| n.contains("告警")),
            "应产出告警: {:?}",
            report.fit.notes
        );
    }

    #[test]
    fn bind_score_smaller_for_fitting_mesh_than_for_pole() {
        let preset = mannequin_91();
        let mut human = SkeletalMesh::new("proto", "preset");
        human.lods = vec![proto_human()];
        let good = bind_preset(
            &mut human,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        )
        .fit
        .bind_score
        .expect("应能量化");
        let mut pole = column_mesh(0.06, 1.8);
        let bad = bind_preset(
            &mut pole,
            &preset,
            FitOptions::default(),
            WeightOptions::default(),
        )
        .fit
        .bind_score
        .expect("应能量化");
        assert!(good < bad, "贴合人形的偏离应小于细杆: {good} vs {bad}");
    }
}
