//! 服装贴合（对标 Blender `Shrinkwrap` 修改器，M6.1）。
//!
//! # 为什么需要这一层
//!
//! 本项目原有的「贴体」能力只有两条：`fit.auto` 按区域包围盒做刚体缩放/对位，
//! 以及 `nh_garment_reshape` 把**已经陷进身体**的顶点沿最近体表方向推出来。
//! 两者都只解决「穿进去」，不解决「浮在外面」：
//!
//! - 外部导入的服装往往是照**另一具身体**做的，肩宽、胸围、腿长都对不上；
//! - `fit.auto` 只能保证包围盒尺度一致，中间曲率（胸→腰→臀的起伏）完全不管；
//! - 宽松衣摆、袖口、领口离体表几十毫米，视觉上像套了个壳。
//!
//! 因此需要一条「把顶点吸附到目标体表、并保留给定间隙」的通道，这正是
//! Blender `Shrinkwrap` 修改器的核心语义。本模块只做**纯几何**：
//! 输入点集 + 目标表面索引 + 参数，输出逐点位移与体检数字，不碰 GLB、不碰骨架。
//!
//! # 与 Blender 修改器的对应关系
//!
//! | Blender | 本项目 | 说明 |
//! |---|---|---|
//! | Wrap Method: Nearest Surface Point | [`WrapMode::NearestSurface`] | 默认；沿最近体表点吸附 |
//! | Wrap Method: Project（Along Axis） | [`WrapMode::Project`] + [`ShrinkwrapOptions::axis`] | 沿轴双向投射，取最近命中 |
//! | Offset | [`ShrinkwrapOptions::offset_m`] | 正 = 体表外，负 = 体表内 |
//! | Vertex Group（权重） | [`ShrinkwrapOptions::weight`] | 0..1 充当整体强度 |
//! | （无） | [`ShrinkwrapOptions::max_distance_m`] | 超距不吸，避免把宽松衣摆压扁 |
//! | （无） | [`ShrinkwrapOptions::include_inner`] | 双面壳的内里是否也吸（默认不吸，保留厚度） |
//!
//! **不提供的模式**：Blender 的 `Nearest Vertex` 与 `Target Normal Project`。前者在
//! 本项目的人体网格上（~2 万顶点、边长 ~5mm）与最近表面点的差异远小于 2mm 间隙预算；
//! 后者要求目标法线「有意义地统一」，而本项目身体是分段闭壳、法线在腋下/胯下并不可靠，
//! 照着做只会把衣服吸到错误的一侧。宁可不做，也不伪造一个看起来像的模式。
//!
//! # 边界（必须如实告知调用方）
//!
//! - 这是**约束吸附**，不是布料仿真：吸完的衣服等于体表的一层壳，宽松造型会消失。
//!   需要保留宽松度时用 `max_distance_m` 只吸「贴身段」。
//! - 吸附不保证自交：衣摆两侧同时吸到腿上时，前后面片可能在中线处穿插。
//! - 平滑（[`ShrinkwrapOptions::smooth`]）会摊平位移，代价是间隙不再严格等于 `offset_m`；
//!   默认 0，只在视觉突刺明显时才开。

use glam::Vec3;

use crate::proximity::SurfaceIndex;

/// 吸附方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapMode {
    /// 最近表面点（Blender: Nearest Surface Point）。对任意初始位置都成立。
    NearestSurface,
    /// 沿指定轴双向投射，取最近命中（Blender: Project / Along Axis）。
    Project,
}

/// 轴向投影使用的轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectAxis {
    X,
    Y,
    Z,
}

impl ProjectAxis {
    pub fn key(self) -> &'static str {
        match self {
            ProjectAxis::X => "x",
            ProjectAxis::Y => "y",
            ProjectAxis::Z => "z",
        }
    }

    pub fn unit(self) -> Vec3 {
        match self {
            ProjectAxis::X => Vec3::X,
            ProjectAxis::Y => Vec3::Y,
            ProjectAxis::Z => Vec3::Z,
        }
    }
}

/// 贴合参数。
#[derive(Clone, Copy, Debug)]
pub struct ShrinkwrapOptions {
    /// 吸附方式。
    pub mode: WrapMode,
    /// 投影轴；[`WrapMode::NearestSurface`] 时忽略。
    pub axis: ProjectAxis,
    /// 目标间隙（米）：正 = 体表外，负 = 体表内。
    pub offset_m: f32,
    /// 最大吸附位移（米）。`None` = 不限；超出即**保持原位**并计入 `skipped_far`。
    pub max_distance_m: Option<f32>,
    /// 位移强度 0..1（Blender 的顶点组权重的整体版本）。
    pub weight: f32,
    /// 邻接平滑迭代次数。位移场参与平滑、位置不参与。
    pub smooth: usize,
    /// 是否也吸附「壳内侧」顶点（法线与体表外法向反向）。默认 false：保留双面壳厚度。
    pub include_inner: bool,
}

impl Default for ShrinkwrapOptions {
    fn default() -> Self {
        Self {
            mode: WrapMode::NearestSurface,
            axis: ProjectAxis::Z,
            // 2mm：与 `nh_body::ReshapeOptions::margin_m`、verify 的 HEAD_MARGIN_M 同一口径。
            offset_m: 0.002,
            max_distance_m: None,
            weight: 1.0,
            smooth: 0,
            include_inner: false,
        }
    }
}

/// 贴合结果。
#[derive(Clone, Debug)]
pub struct ShrinkwrapOutcome {
    /// 与输入等长的逐点位移（未吸附的点为零向量）。
    pub deltas: Vec<Vec3>,
    /// 实际发生位移的顶点数。
    pub snapped: usize,
    /// 因超出 `max_distance_m` 被跳过（保持原位）的顶点数。
    pub skipped_far: usize,
    /// 因判定为壳内侧被跳过（保持原位）的顶点数。
    pub skipped_inner: usize,
    /// 投射模式没有任何命中的顶点数。
    pub missed: usize,
    /// 最大位移（米）。
    pub max_shift_m: f32,
    /// 平均位移（米，按吸附点算）。
    pub mean_shift_m: f32,
    /// 吸附前的最小有符号距离（米）。
    pub before_min_signed: f32,
    /// 吸附后的最小有符号距离（米）。
    pub after_min_signed: f32,
}

/// 沿三角邻接摊平位移场（各向同性拉普拉斯；只有位移参与平滑）。
fn smooth_displacements(deltas: &mut [Vec3], neighbors: &[Vec<u32>], iterations: usize) {
    if iterations == 0 {
        return;
    }
    let mut acc = vec![Vec3::ZERO; deltas.len()];
    for _ in 0..iterations {
        for (i, nb) in neighbors.iter().enumerate() {
            if nb.is_empty() {
                acc[i] = deltas[i];
                continue;
            }
            let mut sum = Vec3::ZERO;
            for &j in nb {
                sum += deltas[j as usize];
            }
            acc[i] = deltas[i] * 0.5 + (sum / nb.len() as f32) * 0.5;
        }
        deltas.copy_from_slice(&acc);
    }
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

/// 沿轴双向投射，返回（命中点、朝外法向）。两个方向都命中时取更近的那个。
fn project_hit(surface: &SurfaceIndex, p: Vec3, axis: Vec3, inside: bool) -> Option<(Vec3, Vec3)> {
    let pos = surface.raycast_bvh(p, axis);
    let neg = surface.raycast_bvh(p, -axis);
    let hit = match (pos, neg) {
        (Some(a), Some(b)) => {
            if a.distance <= b.distance {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    // `raycast` 把法线翻到「朝向射线来向」的一侧：点在体外时它就是外法向；
    // 点在体内时必须翻回来，否则 offset 会把人往身体里带。
    let normal = if inside { -hit.normal } else { hit.normal };
    if normal.length_squared() <= 1e-14 {
        return None;
    }
    Some((hit.point, normal))
}

/// 把一批点吸附到目标表面。
///
/// 参数全部在**同一坐标系**下：`points` / `surface` 必须同空间（调用方负责换算）。
/// `normals` 用于壳内侧判别（长度不足按「无法线」处理，即不豁免）；
/// `indices` 只用于平滑时的三角邻接（为空则不平滑）。
///
/// 返回的 `deltas` 与 `points` 等长，调用方自行决定是写成形态键还是直接改顶点。
pub fn shrinkwrap(
    points: &[Vec3],
    normals: &[Vec3],
    indices: &[u32],
    surface: &SurfaceIndex,
    opts: &ShrinkwrapOptions,
) -> ShrinkwrapOutcome {
    let n = points.len();
    let mut out = ShrinkwrapOutcome {
        deltas: vec![Vec3::ZERO; n],
        snapped: 0,
        skipped_far: 0,
        skipped_inner: 0,
        missed: 0,
        max_shift_m: 0.0,
        mean_shift_m: 0.0,
        before_min_signed: f32::INFINITY,
        after_min_signed: f32::INFINITY,
    };
    if n == 0 || surface.vertex_count() == 0 {
        out.before_min_signed = 0.0;
        out.after_min_signed = 0.0;
        return out;
    }

    let weight = opts.weight.clamp(0.0, 1.0);
    let axis = opts.axis.unit();
    let mut shift_sum = 0.0f64;
    let mut snapped = vec![false; n];

    for i in 0..n {
        let p = points[i];
        let hit = surface.query(p);

        // 壳内侧：内里贴着皮肤才是正确造型，默认不吸，避免把衣服厚度压成 0。
        let is_inner = normals
            .get(i)
            .copied()
            .is_some_and(|nv| surface.is_inner_facing(hit, nv));
        if is_inner && !opts.include_inner {
            out.skipped_inner += 1;
            continue;
        }
        // 口径与 `nh_mesh::SurfaceIndex::measure_oriented` 一致：壳内侧豁免点
        // 不参与「最坏间隙」统计，否则内衬故意贴皮会把 before_min 拉到负值。
        out.before_min_signed = out.before_min_signed.min(hit.signed);

        let target_hit = match opts.mode {
            WrapMode::NearestSurface => {
                if hit.normal.length_squared() <= 1e-14 {
                    None
                } else {
                    Some((hit.closest, hit.normal))
                }
            }
            WrapMode::Project => project_hit(surface, p, axis, hit.inside),
        };
        let Some((target_surface, normal)) = target_hit else {
            out.missed += 1;
            continue;
        };

        let target = target_surface + normal * opts.offset_m;
        let shift = (target - p) * weight;
        let len = shift.length();
        if len <= 1e-9 {
            continue;
        }
        if let Some(max) = opts.max_distance_m {
            if len > max {
                out.skipped_far += 1;
                continue;
            }
        }
        out.deltas[i] = shift;
        snapped[i] = true;
        out.snapped += 1;
        out.max_shift_m = out.max_shift_m.max(len);
        shift_sum += len as f64;
    }

    if opts.smooth > 0 && !indices.is_empty() {
        let neighbors = build_neighbors(indices, n);
        smooth_displacements(&mut out.deltas, &neighbors, opts.smooth);
        // 平滑会把位移摊给「本来没吸」的顶点，等于绕开最大距离/壳内侧豁免：
        // 显式清零，保证未吸附的点真的不动。
        out.snapped = 0;
        out.max_shift_m = 0.0;
        shift_sum = 0.0;
        for i in 0..n {
            if !snapped[i] {
                out.deltas[i] = Vec3::ZERO;
                continue;
            }
            let len = out.deltas[i].length();
            if len > 1e-9 {
                out.snapped += 1;
                out.max_shift_m = out.max_shift_m.max(len);
                shift_sum += len as f64;
            } else {
                snapped[i] = false;
            }
        }
    }

    // 复测：以最终位移为准，契约数字不靠估算。
    for i in 0..n {
        if !snapped[i] {
            continue;
        }
        let hit = surface.query(points[i] + out.deltas[i]);
        out.after_min_signed = out.after_min_signed.min(hit.signed);
    }
    if !out.before_min_signed.is_finite() {
        out.before_min_signed = 0.0;
    }
    if !out.after_min_signed.is_finite() {
        out.after_min_signed = 0.0;
    }
    out.mean_shift_m = if out.snapped == 0 {
        0.0
    } else {
        (shift_sum / out.snapped as f64) as f32
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 边长为 1、以原点为中心、封闭的立方体（与 `proximity` 测试同构）。
    fn unit_cube() -> (Vec<Vec3>, Vec<u32>) {
        let pos = vec![
            Vec3::new(-0.5, -0.5, -0.5),
            Vec3::new(0.5, -0.5, -0.5),
            Vec3::new(0.5, 0.5, -0.5),
            Vec3::new(-0.5, 0.5, -0.5),
            Vec3::new(-0.5, -0.5, 0.5),
            Vec3::new(0.5, -0.5, 0.5),
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(-0.5, 0.5, 0.5),
        ];
        let idx = vec![
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 3, 7, 6, 3, 6, 2, 0, 4, 7, 0, 7,
            3, 1, 2, 6, 1, 6, 5,
        ];
        (pos, idx)
    }

    fn cube_index() -> SurfaceIndex {
        let (pos, idx) = unit_cube();
        SurfaceIndex::build(&pos, &idx).expect("build")
    }

    /// 体外点沿最近表面吸到 `offset` 处。
    #[test]
    fn nearest_surface_snaps_to_offset() {
        let index = cube_index();
        let opts = ShrinkwrapOptions {
            offset_m: 0.01,
            ..Default::default()
        };
        let out = shrinkwrap(&[Vec3::new(2.0, 0.0, 0.0)], &[], &[], &index, &opts);
        assert_eq!(out.snapped, 1);
        let p = Vec3::new(2.0, 0.0, 0.0) + out.deltas[0];
        assert!(
            (p - Vec3::new(0.51, 0.0, 0.0)).length() < 1e-5,
            "吸附后位置 {p:?}"
        );
        assert!(
            (out.deltas[0].length() - 1.49).abs() < 1e-5,
            "位移 {}",
            out.deltas[0].length()
        );
        let signed = index.query(p).signed;
        assert!(
            (signed - 0.01).abs() < 1e-5,
            "吸附后间隙 {signed}，应等于 offset"
        );
        assert!((out.after_min_signed - signed).abs() < 1e-6);
    }

    /// 体内点也必须被吸到体外（负 offset 才允许留在体内）。
    #[test]
    fn inside_point_is_pushed_out() {
        let index = cube_index();
        let opts = ShrinkwrapOptions {
            offset_m: 0.002,
            ..Default::default()
        };
        let out = shrinkwrap(&[Vec3::new(0.2, 0.1, 0.0)], &[], &[], &index, &opts);
        assert_eq!(out.snapped, 1);
        let signed = index.query(Vec3::new(0.2, 0.1, 0.0) + out.deltas[0]).signed;
        assert!(signed > 0.0, "吸附后仍在体内：{signed}");
        // 立方体角点的角度加权伪法线不是严格 ±X，offset 会带来不到 1mm 的偏差；
        // 容差按「体表伪法线插值」的真实精度给，不假装是解析解。
        assert!(
            (signed - 0.002).abs() < 5e-4,
            "间隙 {signed}，应在 2mm 附近"
        );
    }

    /// 负 offset 表示「吸到体表以内」，用于内衬/贴花。
    #[test]
    fn negative_offset_snaps_inside() {
        let index = cube_index();
        let opts = ShrinkwrapOptions {
            offset_m: -0.01,
            ..Default::default()
        };
        let out = shrinkwrap(&[Vec3::new(2.0, 0.0, 0.0)], &[], &[], &index, &opts);
        let signed = index.query(Vec3::new(2.0, 0.0, 0.0) + out.deltas[0]).signed;
        assert!((signed + 0.01).abs() < 1e-5, "间隙 {signed}，应为 -offset");
    }

    /// 超距不吸：宽松衣摆不能被压扁。
    #[test]
    fn max_distance_skips_far_vertices() {
        let index = cube_index();
        let opts = ShrinkwrapOptions {
            offset_m: 0.002,
            max_distance_m: Some(0.05),
            ..Default::default()
        };
        let points = vec![Vec3::new(0.55, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0)];
        let out = shrinkwrap(&points, &[], &[], &index, &opts);
        assert_eq!(out.snapped, 1, "只有 5mm 外的点该被吸");
        assert_eq!(out.skipped_far, 1);
        assert_eq!(out.deltas[1], Vec3::ZERO, "超距点必须原地不动");
    }

    /// 壳内侧默认不吸（保留衣服厚度），显式打开后与外表点同口径。
    #[test]
    fn inner_shell_is_skipped_unless_requested() {
        let index = cube_index();
        let points = vec![Vec3::new(0.6, 0.0, 0.0)];
        let normals = vec![Vec3::new(-1.0, 0.0, 0.0)]; // 朝内
        let skip = shrinkwrap(
            &points,
            &normals,
            &[],
            &index,
            &ShrinkwrapOptions::default(),
        );
        assert_eq!(skip.snapped, 0);
        assert_eq!(skip.skipped_inner, 1);
        assert_eq!(skip.deltas[0], Vec3::ZERO);
        assert_eq!(
            skip.before_min_signed, 0.0,
            "豁免的壳内侧点不应参与最坏间隙统计"
        );

        let opts = ShrinkwrapOptions {
            include_inner: true,
            offset_m: 0.01,
            ..Default::default()
        };
        let take = shrinkwrap(&points, &normals, &[], &index, &opts);
        assert_eq!(take.snapped, 1);
        assert_eq!(take.skipped_inner, 0);
    }

    /// 轴向投射：沿 X 打穿整个立方体时，取正负方向中更近的命中面。
    #[test]
    fn project_axis_takes_nearer_side() {
        let index = cube_index();
        let opts = ShrinkwrapOptions {
            mode: WrapMode::Project,
            axis: ProjectAxis::X,
            offset_m: 0.01,
            ..Default::default()
        };
        // 位于 +X 面外 1.5m：+X 方向无命中，-X 方向命中 0.5，应落在 +0.51 附近。
        let out = shrinkwrap(&[Vec3::new(2.0, 0.2, 0.1)], &[], &[], &index, &opts);
        let p = Vec3::new(2.0, 0.2, 0.1) + out.deltas[0];
        assert!(
            (p.x - 0.51).abs() < 2e-3 && (p.y - 0.2).abs() < 0.01 && (p.z - 0.1).abs() < 0.01,
            "命中点 {p:?}，应在 +X 面外 1cm 处"
        );

        // 体内点：两侧都有命中，取更近的那一面。
        let mid = shrinkwrap(
            &[Vec3::new(0.2, 0.0, 0.0)],
            &[],
            &[],
            &index,
            &ShrinkwrapOptions {
                mode: WrapMode::Project,
                axis: ProjectAxis::X,
                offset_m: 0.0,
                ..Default::default()
            },
        );
        let p2 = Vec3::new(0.2, 0.0, 0.0) + mid.deltas[0];
        assert!(
            (p2.x - 0.5).abs() < 1e-5,
            "应向更近的 +X 面（0.3m）而不是 -X 面（0.7m），实际 {p2:?}"
        );
    }

    /// 权重按比例缩小位移，用于「只贴一半」。
    #[test]
    fn weight_blends_displacement() {
        let index = cube_index();
        let full = shrinkwrap(
            &[Vec3::new(2.0, 0.0, 0.0)],
            &[],
            &[],
            &index,
            &ShrinkwrapOptions::default(),
        );
        let half = shrinkwrap(
            &[Vec3::new(2.0, 0.0, 0.0)],
            &[],
            &[],
            &index,
            &ShrinkwrapOptions {
                weight: 0.5,
                ..Default::default()
            },
        );
        assert!(
            (half.deltas[0].length() - full.deltas[0].length() * 0.5).abs() < 1e-5,
            "半权重位移 {} vs 全量 {}",
            half.deltas[0].length(),
            full.deltas[0].length()
        );
    }

    /// 平滑不得把位移摊给「本该不动的点」（最大距离/壳内侧豁免的边界）。
    #[test]
    fn smoothing_never_moves_unsnapped_vertices() {
        // 两个相邻顶点：一个在体外 5mm（会被吸），一个在 1m 外（超距不吸）。
        let points = vec![
            Vec3::new(0.55, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.55, 0.1, 0.0),
        ];
        let idx = vec![0u32, 1, 2];
        let index = cube_index();
        let opts = ShrinkwrapOptions {
            offset_m: 0.002,
            max_distance_m: Some(0.1),
            smooth: 3,
            ..Default::default()
        };
        let out = shrinkwrap(&points, &[], &idx, &index, &opts);
        assert_eq!(out.deltas[1], Vec3::ZERO, "超距点平滑后仍须为 0");
        assert!(out.deltas[0].length() > 0.0);
    }

    /// 空输入与退化表面不回 panic，数字落到 0。
    #[test]
    fn empty_input_is_neutral() {
        let index = cube_index();
        let out = shrinkwrap(&[], &[], &[], &index, &ShrinkwrapOptions::default());
        assert_eq!(out.snapped, 0);
        assert_eq!(out.before_min_signed, 0.0);
        assert_eq!(out.after_min_signed, 0.0);
    }
}
