//! 有符号距离查询（M5.1）：量"服装顶点穿进身体没有"的尺子。
//!
//! 需求决策 2 要求「全参数严格无穿模」，判定口径定为**服装顶点到身体表面的有符号距离 ≥ 0**。
//! 这要求先有一把可信的尺子，否则约束无法验收，等于没有约束。本模块只解决两件事：
//!
//! 1. 任意点到三角网格的最近点：三角形 BVH + 分支限界，单次查询 O(log n) 量级，
//!    量级上允许"每件服装 × 每次求值"都跑一遍，不必预烘焙体素距离场。
//! 2. 内外符号：用**角度加权伪法线**（Bærentzen & Aanæs 2005），而不是最近三角形的面法线。
//!    服装顶点经常落在身体的边、顶点附近，面法线在那里会因"最近三角形选错"而整体翻转；
//!    角度加权伪法线在凹边、锐角处仍然稳定，这也是它对开放网格还能用的原因。
//!
//! 边界：本尺子只回答"点相对网格表面在哪一侧、多远"，不做自相交检测，
//! 也不判断服装自身厚度。服装若是单面片，负距离即代表该面片翻到身体内侧。

use glam::Vec3;
use nh_core::{Error, Result};

/// 单点查询结果。
#[derive(Clone, Copy, Debug)]
pub struct SurfaceHit {
    /// 有符号距离：身体外侧为正、内侧为负，单位与网格一致（米）。
    pub signed: f32,
    /// 绝对值距离。
    pub distance: f32,
    /// 是否落在身体内部。
    pub inside: bool,
    /// 身体表面上的最近点。
    pub closest: Vec3,
    /// 最近点处的体表外法向（单位向量；退化时为零向量）。
    ///
    /// 用途是「外露面判定」：服装是双面壳时，壳内侧顶点的法线与体表外法向反向，
    /// 它们贴着皮肤甚至略微陷进皮肤都是造型本身，不该被当成穿模。
    pub normal: Vec3,
    /// 最近三角形序号（调试用）。
    pub triangle: usize,
}

/// 射线命中结果。
#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    /// 命中距离（米，沿射线参数）。
    pub distance: f32,
    /// 命中点。
    pub point: Vec3,
    /// 命中处的插值法线，已校正为「朝向射线来的一侧」。
    pub normal: Vec3,
    /// 命中三角形序号（`SurfaceIndex::build` 排序后的序号）。
    pub triangle: usize,
}

/// 一个偏差超限的顶点。
#[derive(Clone, Copy, Debug)]
pub struct ClearancePoint {
    pub index: usize,
    pub signed: f32,
    pub position: Vec3,
}

/// 一批点相对某张网格的贴合报告。
#[derive(Clone, Debug)]
pub struct ClearanceReport {
    /// 检查点数。
    pub total: usize,
    /// 最小有符号距离（最坏的那个点）。
    pub min_signed: f32,
    /// 最坏点序号。
    pub min_index: usize,
    /// 最坏点坐标。
    pub min_at: Vec3,
    /// 严格穿进身体（signed < 0）的点数。
    pub inside_count: usize,
    /// 未达到安全偏移（signed < offset）的点数。
    pub below_count: usize,
    /// 「壳内侧」顶点数：这类点享受间隙豁免，但仍单独计数，避免豁免变成静默放过。
    ///
    /// 只有 [`SurfaceIndex::measure_oriented`] 系的调用会区分内外侧，
    /// 老口径 [`SurfaceIndex::measure`] 恒为 0。
    pub inner_exempt_count: usize,
    /// 本次要求的安全偏移。
    pub offset: f32,
    /// 最差的若干个点，按 signed 升序。
    pub worst: Vec<ClearancePoint>,
}

impl ClearanceReport {
    /// 是否满足「无穿模」：没有任何点落进身体，且都留够偏移。
    pub fn is_clean(&self) -> bool {
        self.below_count == 0
    }
}

#[derive(Clone, Copy, Debug)]
struct Tri {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    /// 三个顶点各自的角度加权法线，用于插值出稳健的伪法线。
    na: Vec3,
    nb: Vec3,
    nc: Vec3,
}

const LEAF_TRIANGLES: usize = 8;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// 叶子：三角形区间 [start, end)；内部节点：左右子节点下标。
    start: u32,
    end: u32,
    left: u32,
    right: u32,
}

impl Node {
    fn is_leaf(&self) -> bool {
        self.left == NONE
    }
}

/// 三角网格距离索引。
#[derive(Clone, Debug)]
pub struct SurfaceIndex {
    tris: Vec<Tri>,
    nodes: Vec<Node>,
    vertices: usize,
    /// 每条无向边是否恰好被两个三角形共享；封闭时符号最可靠。
    watertight: bool,
}

impl SurfaceIndex {
    /// 由顶点与索引构建索引。索引必须是三角形列表（长度 3 的倍数），越界即报错。
    pub fn build(positions: &[Vec3], indices: &[u32]) -> Result<Self> {
        if indices.is_empty() {
            return Err(Error::Mesh("clearance: 网格没有三角形".into()));
        }
        if !indices.len().is_multiple_of(3) {
            return Err(Error::Mesh(format!(
                "clearance: 索引数 {} 不是 3 的倍数",
                indices.len()
            )));
        }
        let tri_count = indices.len() / 3;
        for &i in indices {
            if i as usize >= positions.len() {
                return Err(Error::Mesh(format!(
                    "clearance: 索引 {i} 越界（顶点数 {}）",
                    positions.len()
                )));
            }
        }

        // 顶点法线：角度加权累加。叉积长度自带面积权重，再乘该顶点内角。
        let mut vn = vec![Vec3::ZERO; positions.len()];
        for t in 0..tri_count {
            let (i0, i1, i2) = (
                indices[t * 3] as usize,
                indices[t * 3 + 1] as usize,
                indices[t * 3 + 2] as usize,
            );
            let (a, b, c) = (positions[i0], positions[i1], positions[i2]);
            let n = (b - a).cross(c - a);
            for (vi, p, q) in [(i0, b, c), (i1, c, a), (i2, a, b)] {
                let (u, v) = (p - positions[vi], q - positions[vi]);
                let lu = u.length();
                let lv = v.length();
                let cos = if lu > 1e-12 && lv > 1e-12 {
                    (u.dot(v) / (lu * lv)).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                vn[vi] += n * cos.acos();
            }
        }
        let vn: Vec<Vec3> = vn
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                if v.length_squared() > 1e-20 {
                    v.normalize()
                } else {
                    // 孤立顶点（不被任何三角形引用）给一个占位法线，避免 NaN 传播。
                    let p = positions[i];
                    if p.length_squared() > 1e-20 {
                        p.normalize()
                    } else {
                        Vec3::Y
                    }
                }
            })
            .collect();

        let mut tris = Vec::with_capacity(tri_count);
        for t in 0..tri_count {
            let (i0, i1, i2) = (
                indices[t * 3] as usize,
                indices[t * 3 + 1] as usize,
                indices[t * 3 + 2] as usize,
            );
            tris.push(Tri {
                a: positions[i0],
                b: positions[i1],
                c: positions[i2],
                na: vn[i0],
                nb: vn[i1],
                nc: vn[i2],
            });
        }

        let centroids: Vec<Vec3> = tris.iter().map(|t| (t.a + t.b + t.c) / 3.0).collect();
        let mut order: Vec<u32> = (0..tri_count as u32).collect();
        let mut nodes = Vec::with_capacity(tri_count * 2);
        build_node(&tris, &centroids, &mut order, 0, 0, &mut nodes);
        let sorted: Vec<Tri> = order.iter().map(|&i| tris[i as usize]).collect();

        let watertight = is_watertight(indices);

        Ok(Self {
            tris: sorted,
            nodes,
            vertices: positions.len(),
            watertight,
        })
    }

    /// 顶点数。
    pub fn vertex_count(&self) -> usize {
        self.vertices
    }

    /// 三角形数。
    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// 网格是否封闭（每条边恰好两个三角形）。封闭时内外符号最可靠。
    pub fn is_watertight(&self) -> bool {
        self.watertight
    }

    /// BVH 节点数（体检/性能观测用）。
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// 查询点到网格的有符号距离。
    pub fn query(&self, p: Vec3) -> SurfaceHit {
        let mut best_d2 = f32::INFINITY;
        let mut best: Option<(usize, Vec3, [f32; 3])> = None;
        let mut stack: Vec<u32> = Vec::with_capacity(32);
        if !self.nodes.is_empty() {
            stack.push(0);
        }
        while let Some(ni) = stack.pop() {
            let node = self.nodes[ni as usize];
            if aabb_dist2(node.min, node.max, p) > best_d2 {
                continue;
            }
            if node.is_leaf() {
                for ti in node.start as usize..node.end as usize {
                    let t = &self.tris[ti];
                    let (closest, bary) = closest_on_triangle(p, t.a, t.b, t.c);
                    let d2 = (p - closest).length_squared();
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best = Some((ti, closest, bary));
                    }
                }
            } else {
                let l = self.nodes[node.left as usize];
                let r = self.nodes[node.right as usize];
                let dl = aabb_dist2(l.min, l.max, p);
                let dr = aabb_dist2(r.min, r.max, p);
                // 近的先走，先拿到较小的 best_d2 才能多剪枝。
                if dl <= dr {
                    if dr <= best_d2 {
                        stack.push(node.right);
                    }
                    if dl <= best_d2 {
                        stack.push(node.left);
                    }
                } else {
                    if dl <= best_d2 {
                        stack.push(node.left);
                    }
                    if dr <= best_d2 {
                        stack.push(node.right);
                    }
                }
            }
        }

        match best {
            Some((ti, closest, bary)) => {
                let t = &self.tris[ti];
                let pseudo = t.na * bary[0] + t.nb * bary[1] + t.nc * bary[2];
                let normal = if pseudo.length_squared() > 1e-12 {
                    pseudo
                } else {
                    // 伪法线在对消处退化，回落到面法线。
                    (t.b - t.a).cross(t.c - t.a)
                };
                let delta = p - closest;
                let distance = delta.length();
                let inside = delta.dot(normal) < 0.0;
                SurfaceHit {
                    signed: if inside { -distance } else { distance },
                    distance,
                    inside,
                    closest,
                    normal: unit_or_zero(normal),
                    triangle: ti,
                }
            }
            None => SurfaceHit {
                signed: 0.0,
                distance: 0.0,
                inside: false,
                closest: p,
                normal: Vec3::ZERO,
                triangle: 0,
            },
        }
    }

    /// 从 `origin` 沿 `dir` 投射射线，返回**最近的一次命中**（`dir` 不必归一化，距离按单位方向给出）。
    ///
    /// 为什么需要它：最近点查询面对「凹进去又翻出来」的部位（眼窝、耳廓、唇缝）会挑到
    /// 深处那一层皮——因为它确实更近。眼睑弧线吸附就吃过这个亏：睫毛根落在眼窝内壁上，
    /// 比真正的上眼皮靠后近一厘米，渲染时整片睫毛被皮肤深度测试吃掉。
    /// 沿「脸朝外」的方向从外往里打，才是"哪一层皮朝外"的唯一正确答案。
    ///
    /// 法线取命中三角形的插值法线，并校正为**朝向射线来的一侧**：资产绕序不保证朝外，
    /// 但"从外面打进来的第一个面，其外法线一定背着来向"这个几何事实是稳的。
    ///
    /// 这是**暴力版**（O(三角形数)）：只在少量查询（睫毛、眼睑）里用；批量投射走
    /// [`SurfaceIndex::raycast_bvh`]。
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<RayHit> {
        let d = dir.try_normalize()?;
        let mut best: Option<(f32, usize, f32, f32)> = None;
        for (ti, t) in self.tris.iter().enumerate() {
            let Some((dist, u, v)) = intersect_ray_tri(origin, d, t) else {
                continue;
            };
            if dist <= 1e-6 {
                continue;
            }
            if best.is_none_or(|(bd, ..)| dist < bd) {
                best = Some((dist, ti, u, v));
            }
        }
        let (distance, ti, u, v) = best?;
        Some(self.make_ray_hit(origin, d, distance, ti, u, v))
    }

    /// 走 BVH 的射线查询：与 [`SurfaceIndex::raycast`] 结果同口径，但只测可能命中的节点。
    ///
    /// 服装贴合（`nh_mesh::shrinkwrap` 的 Project 模式）要对每件衣服的每个顶点双向投射，
    /// 暴力版在 2 万顶点 × 6 万三角形上要跑几十秒；BVH 版是同一个答案的可用量级实现。
    pub fn raycast_bvh(&self, origin: Vec3, dir: Vec3) -> Option<RayHit> {
        let d = dir.try_normalize()?;
        let mut best: Option<(f32, usize, f32, f32)> = None;
        let mut stack: Vec<u32> = Vec::with_capacity(64);
        if !self.nodes.is_empty() {
            stack.push(0);
        }
        while let Some(ni) = stack.pop() {
            let node = self.nodes[ni as usize];
            let limit = best.map_or(f32::INFINITY, |(t, ..)| t);
            let t_enter = ray_aabb_t(origin, d, node.min, node.max, limit);
            if !t_enter.is_finite() {
                continue;
            }
            if node.is_leaf() {
                let start = node.start as usize;
                for (offset, tri) in self.tris[start..node.end as usize].iter().enumerate() {
                    let Some((dist, u, v)) = intersect_ray_tri(origin, d, tri) else {
                        continue;
                    };
                    if dist <= 1e-6 {
                        continue;
                    }
                    if best.is_none_or(|(bd, ..)| dist < bd) {
                        best = Some((dist, start + offset, u, v));
                    }
                }
            } else {
                // 近的先测：先入栈的会后出栈。
                let l = &self.nodes[node.left as usize];
                let r = &self.nodes[node.right as usize];
                let tl = ray_aabb_t(origin, d, l.min, l.max, limit);
                let tr = ray_aabb_t(origin, d, r.min, r.max, limit);
                if tl <= tr {
                    if tr.is_finite() {
                        stack.push(node.right);
                    }
                    if tl.is_finite() {
                        stack.push(node.left);
                    }
                } else {
                    if tl.is_finite() {
                        stack.push(node.left);
                    }
                    if tr.is_finite() {
                        stack.push(node.right);
                    }
                }
            }
        }
        let (distance, ti, u, v) = best?;
        Some(self.make_ray_hit(origin, d, distance, ti, u, v))
    }

    fn make_ray_hit(
        &self,
        origin: Vec3,
        d: Vec3,
        distance: f32,
        ti: usize,
        u: f32,
        v: f32,
    ) -> RayHit {
        let t = &self.tris[ti];
        let point = origin + d * distance;
        let w = 1.0 - u - v;
        let pseudo = t.na * w + t.nb * u + t.nc * v;
        let mut normal = if pseudo.length_squared() > 1e-12 {
            pseudo
        } else {
            (t.b - t.a).cross(t.c - t.a)
        };
        normal = unit_or_zero(normal);
        if normal.dot(d) > 0.0 {
            normal = -normal;
        }
        RayHit {
            distance,
            point,
            normal,
            triangle: ti,
        }
    }

    /// 查询一批点，产出贴合报告。
    ///
    /// `offset` 是要求的安全偏移（米），小于它就记为不达标；传 0 即只判"有没有穿"。
    pub fn measure(&self, points: &[Vec3], offset: f32, worst_n: usize) -> ClearanceReport {
        self.measure_inner(points, None, offset, worst_n)
    }

    /// 带顶点法线的贴合测量：**壳内侧顶点豁免间隙要求**（H-1）。
    ///
    /// 服装资产普遍是双面壳（外表面 + 内里），内里顶点本来就贴着皮肤、甚至略微陷进皮肤，
    /// 按外表面口径判穿模会把正常造型算成穿模。判定规则：
    ///
    /// - 顶点法线与「最近体表外法向」反向（点积 < 0）⇒ 视为壳内侧 ⇒ 跳过间隙/穿模判定，
    ///   但仍计入 [`ClearanceReport::inner_exempt_count`]，不允许静默消失；
    /// - 顶点法线长度² <= 1e-14、或体表法向退化 ⇒ **不豁免**，按原判据处理：
    ///   坏法线不能换来免检。
    ///
    /// `normals` 长度不足时缺失部分按「无法线」处理（不豁免）。
    pub fn measure_oriented(
        &self,
        points: &[Vec3],
        normals: &[Vec3],
        offset: f32,
        worst_n: usize,
    ) -> ClearanceReport {
        self.measure_inner(points, Some(normals), offset, worst_n)
    }

    /// 逐点给出「是否属于壳内侧、可豁免间隙判定」的掩码。
    ///
    /// 位移场（garment reshape）用它来避免把内里顶点也往外推 —— 内里顶点的正确形态
    /// 是贴着皮肤，被推出去就会在衣内撑出空腔，反而制造穿模。
    pub fn inner_exempt_mask(&self, points: &[Vec3], normals: &[Vec3]) -> Vec<bool> {
        points
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                normals
                    .get(i)
                    .copied()
                    .is_some_and(|n| self.is_inner_facing(self.query(p), n))
            })
            .collect()
    }

    /// 顶点是否朝内（与最近体表外法向反向）。退化法线一律判 `false`（不豁免）。
    pub fn is_inner_facing(&self, hit: SurfaceHit, vertex_normal: Vec3) -> bool {
        // 退化保护：顶点法线长度² <= 1e-14 时不豁免，按原判据处理。
        if vertex_normal.length_squared() <= 1e-14 {
            return false;
        }
        if hit.normal.length_squared() <= 1e-14 {
            return false;
        }
        vertex_normal.dot(hit.normal) < 0.0
    }

    fn measure_inner(
        &self,
        points: &[Vec3],
        normals: Option<&[Vec3]>,
        offset: f32,
        worst_n: usize,
    ) -> ClearanceReport {
        let mut min_signed = f32::INFINITY;
        let mut min_index = 0usize;
        let mut min_at = Vec3::ZERO;
        let mut inside_count = 0usize;
        let mut below_count = 0usize;
        let mut inner_exempt_count = 0usize;
        let mut worst: Vec<ClearancePoint> = Vec::new();

        for (i, &p) in points.iter().enumerate() {
            let hit = self.query(p);
            // 壳内侧顶点：豁免间隙/穿模判定，但单独计数。
            if let Some(ns) = normals {
                if ns
                    .get(i)
                    .copied()
                    .is_some_and(|n| self.is_inner_facing(hit, n))
                {
                    inner_exempt_count += 1;
                    continue;
                }
            }
            if hit.signed < min_signed {
                min_signed = hit.signed;
                min_index = i;
                min_at = p;
            }
            if hit.inside {
                inside_count += 1;
            }
            if hit.signed < offset {
                below_count += 1;
            }
            if worst_n > 0 && hit.signed < offset {
                worst.push(ClearancePoint {
                    index: i,
                    signed: hit.signed,
                    position: p,
                });
            }
        }

        if points.is_empty() {
            min_signed = 0.0;
        }
        // 全部点都被豁免（或点集为空）时没有可判定的样本：给 0 而不是 ∞，
        // 免得序列化出 null 让宿主读不到数；豁免比例是否失控由 verify 的安全阀兜住。
        if !min_signed.is_finite() {
            min_signed = 0.0;
        }
        worst.sort_by(|a, b| a.signed.total_cmp(&b.signed));
        worst.truncate(worst_n);

        ClearanceReport {
            total: points.len(),
            min_signed,
            min_index,
            min_at,
            inside_count,
            below_count,
            inner_exempt_count,
            offset,
            worst,
        }
    }
}

/// 归一化；长度不合法时退回零向量（调用方据此判定法线退化）。
fn unit_or_zero(v: Vec3) -> Vec3 {
    let len2 = v.length_squared();
    if len2 > 1e-24 && len2.is_finite() {
        v / len2.sqrt()
    } else {
        Vec3::ZERO
    }
}

fn build_node(
    tris: &[Tri],
    centroids: &[Vec3],
    order: &mut [u32],
    offset: usize,
    depth: usize,
    nodes: &mut Vec<Node>,
) -> u32 {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for &ti in order.iter() {
        let t = &tris[ti as usize];
        for v in [t.a, t.b, t.c] {
            min = min.min(v);
            max = max.max(v);
        }
    }
    let idx = nodes.len() as u32;
    nodes.push(Node {
        min,
        max,
        start: 0,
        end: 0,
        left: NONE,
        right: NONE,
    });

    // 叶子记的是 order 的最终位置区间：每次切分后 order 的后序位置等于其全局下标偏移，
    // sorted 数组再按 order 展开，因此区间 [offset, offset+len) 与 tris 下标一致。
    if order.len() <= LEAF_TRIANGLES || depth > 60 {
        nodes[idx as usize].start = offset as u32;
        nodes[idx as usize].end = (offset + order.len()) as u32;
        return idx;
    }

    // 按质心最长轴切分，取中位数，保证树平衡。
    let mut cmin = Vec3::splat(f32::INFINITY);
    let mut cmax = Vec3::splat(f32::NEG_INFINITY);
    for &ti in order.iter() {
        let c = centroids[ti as usize];
        cmin = cmin.min(c);
        cmax = cmax.max(c);
    }
    let ext = cmax - cmin;
    let axis = if ext.x >= ext.y && ext.x >= ext.z {
        0
    } else if ext.y >= ext.z {
        1
    } else {
        2
    };
    let mid = order.len() / 2;
    order.select_nth_unstable_by(mid, |a, b| {
        centroids[*a as usize][axis].total_cmp(&centroids[*b as usize][axis])
    });
    let (left_slice, right_slice) = order.split_at_mut(mid);
    let left = build_node(tris, centroids, left_slice, offset, depth + 1, nodes);
    let right = build_node(tris, centroids, right_slice, offset + mid, depth + 1, nodes);
    nodes[idx as usize].left = left;
    nodes[idx as usize].right = right;
    idx
}

/// 判断网格是否封闭：每条无向边恰好被两个三角形共享。
fn is_watertight(indices: &[u32]) -> bool {
    use std::collections::HashMap;
    let mut edges: HashMap<(u32, u32), u32> = HashMap::with_capacity(indices.len());
    for t in indices.as_chunks::<3>().0 {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let key = if a < b { (a, b) } else { (b, a) };
            *edges.entry(key).or_insert(0) += 1;
        }
    }
    !edges.is_empty() && edges.values().all(|&c| c == 2)
}

fn aabb_dist2(min: Vec3, max: Vec3, p: Vec3) -> f32 {
    let mut d = 0.0f32;
    for axis in 0..3 {
        let v = p[axis];
        if v < min[axis] {
            let t = min[axis] - v;
            d += t * t;
        } else if v > max[axis] {
            let t = v - max[axis];
            d += t * t;
        }
    }
    d
}

/// 射线与 AABB 的入射参数（Möller–Trumbore 之前的 slab 测试）。
///
/// 返回 `INFINITY` 表示不命中（或在 `t_limit` 之后才命中）。`d` 必须是单位向量。
/// 逐轴处理 `d[k] ≈ 0`：直接除会得到 `0 × ∞ = NaN`，把「射线平行于板且贴着边界」
/// 误判成不命中。
fn ray_aabb_t(o: Vec3, d: Vec3, min: Vec3, max: Vec3, t_limit: f32) -> f32 {
    let mut tmin = 0.0f32;
    let mut tmax = t_limit.max(0.0);
    for k in 0..3 {
        let dir = d[k];
        if dir.abs() < 1e-12 {
            if o[k] < min[k] || o[k] > max[k] {
                return f32::INFINITY;
            }
            continue;
        }
        let inv = 1.0 / dir;
        let t0 = (min[k] - o[k]) * inv;
        let t1 = (max[k] - o[k]) * inv;
        let (lo, hi) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
        tmin = tmin.max(lo);
        tmax = tmax.min(hi);
        if tmax < tmin {
            return f32::INFINITY;
        }
    }
    tmin
}

/// 射线与单个三角形求交（Möller–Trumbore，单面）。
/// 返回 `(沿单位方向的命中距离, 重心 u, 重心 v)`；`u+v <= 1`。
fn intersect_ray_tri(origin: Vec3, d: Vec3, t: &Tri) -> Option<(f32, f32, f32)> {
    let e1 = t.b - t.a;
    let e2 = t.c - t.a;
    let pv = d.cross(e2);
    let det = e1.dot(pv);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = origin - t.a;
    let u = tv.dot(pv) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qv = tv.cross(e1);
    let v = d.dot(qv) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let dist = e2.dot(qv) * inv;
    if dist <= 1e-6 {
        return None;
    }
    Some((dist, u, v))
}

/// 点到三角形的最近点，同时给出重心坐标（Ericson, Real-Time Collision Detection 5.1.5）。
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }

    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (a + ab * v + ac * w, [1.0 - v - w, v, w])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单位球（正二十面体递推细分，顶点全共享，因此是真正封闭的）。
    fn unit_sphere(subdivisions: usize) -> (Vec<Vec3>, Vec<u32>) {
        let t = (1.0 + 5.0f32.sqrt()) / 2.0;
        let mut pos = vec![
            Vec3::new(-1.0, t, 0.0),
            Vec3::new(1.0, t, 0.0),
            Vec3::new(-1.0, -t, 0.0),
            Vec3::new(1.0, -t, 0.0),
            Vec3::new(0.0, -1.0, t),
            Vec3::new(0.0, 1.0, t),
            Vec3::new(0.0, -1.0, -t),
            Vec3::new(0.0, 1.0, -t),
            Vec3::new(t, 0.0, -1.0),
            Vec3::new(t, 0.0, 1.0),
            Vec3::new(-t, 0.0, -1.0),
            Vec3::new(-t, 0.0, 1.0),
        ];
        for p in pos.iter_mut() {
            *p = p.normalize();
        }
        let mut idx: Vec<u32> = vec![
            0, 11, 5, 0, 5, 1, 0, 1, 7, 0, 7, 10, 0, 10, 11, 1, 5, 9, 5, 11, 4, 11, 10, 2, 10, 7,
            6, 7, 1, 8, 3, 9, 4, 3, 4, 2, 3, 2, 6, 3, 6, 8, 3, 8, 9, 4, 9, 5, 2, 4, 11, 6, 2, 10,
            8, 6, 7, 9, 8, 1,
        ];
        for _ in 0..subdivisions {
            use std::collections::HashMap;
            let mut cache: HashMap<(u32, u32), u32> = HashMap::new();
            let mut next: Vec<u32> = Vec::with_capacity(idx.len() * 4);
            for tri in idx.as_chunks::<3>().0 {
                let mut mid = [0u32; 3];
                for k in 0..3 {
                    let (a, b) = (tri[k], tri[(k + 1) % 3]);
                    let key = if a < b { (a, b) } else { (b, a) };
                    mid[k] = *cache.entry(key).or_insert_with(|| {
                        let m = ((pos[a as usize] + pos[b as usize]) * 0.5).normalize();
                        pos.push(m);
                        (pos.len() - 1) as u32
                    });
                }
                next.extend_from_slice(&[
                    tri[0], mid[0], mid[2], tri[1], mid[1], mid[0], tri[2], mid[2], mid[1], mid[0],
                    mid[1], mid[2],
                ]);
            }
            idx = next;
        }
        (pos, idx)
    }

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
            0, 2, 1, 0, 3, 2, // -z
            4, 5, 6, 4, 6, 7, // +z
            0, 1, 5, 0, 5, 4, // -y
            3, 7, 6, 3, 6, 2, // +y
            0, 4, 7, 0, 7, 3, // -x
            1, 2, 6, 1, 6, 5, // +x
        ];
        (pos, idx)
    }

    /// y=0 平面，两块三角形，法线 +Y。
    fn ground_plane() -> (Vec<Vec3>, Vec<u32>) {
        let pos = vec![
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
        ];
        let idx = vec![0, 2, 1, 0, 3, 2];
        (pos, idx)
    }

    #[test]
    fn sphere_distance_matches_analytic() {
        let (pos, idx) = unit_sphere(4);
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        assert!(index.is_watertight(), "球体应当封闭");

        let centre = index.query(Vec3::ZERO);
        assert!(centre.inside, "球心必须在内部");
        assert!(
            (centre.signed + 1.0).abs() < 2e-2,
            "球心 signed={}",
            centre.signed
        );

        let outside = index.query(Vec3::new(0.0, 2.0, 0.0));
        assert!(!outside.inside);
        assert!(
            (outside.signed - 1.0).abs() < 2e-2,
            "球外 signed={}",
            outside.signed
        );

        let shell = index.query(Vec3::new(0.0, 0.5, 0.0));
        assert!(shell.inside);
        assert!(
            (shell.signed + 0.5).abs() < 2e-2,
            "半程 signed={}",
            shell.signed
        );
    }

    #[test]
    fn cube_distance_matches_analytic() {
        let (pos, idx) = unit_cube();
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        assert!(index.is_watertight());

        let centre = index.query(Vec3::ZERO);
        assert!(centre.inside);
        assert!(
            (centre.signed + 0.5).abs() < 1e-4,
            "cube centre={}",
            centre.signed
        );

        let right = index.query(Vec3::new(2.0, 0.0, 0.0));
        assert!(!right.inside);
        assert!(
            (right.signed - 1.5).abs() < 1e-4,
            "cube right={}",
            right.signed
        );

        // 角落外侧：最近点是角顶点，符号由角度加权伪法线给出，必须仍为正。
        let corner = index.query(Vec3::new(1.0, 1.0, 1.0));
        assert!(!corner.inside, "角外侧被误判为内部");
        let want = (3.0f32).sqrt() * 0.5;
        assert!(
            (corner.signed - want).abs() < 1e-4,
            "corner={}",
            corner.signed
        );

        // 角内侧：最近点是面上的垂足（距离 0.1），符号必须为负。
        let inner_corner = index.query(Vec3::new(0.4, 0.4, 0.4));
        assert!(inner_corner.inside);
        assert!(
            (inner_corner.signed + 0.1).abs() < 1e-4,
            "inner corner={}",
            inner_corner.signed
        );
        assert!(
            ((inner_corner.closest - Vec3::new(0.4, 0.4, 0.4)).length() - 0.1).abs() < 1e-4,
            "inner closest={:?}",
            inner_corner.closest
        );
    }

    #[test]
    fn open_plane_keeps_orientation_from_winding() {
        let (pos, idx) = ground_plane();
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        assert!(!index.is_watertight(), "单面片不该被判为封闭");

        let above = index.query(Vec3::new(0.0, 0.3, 0.0));
        assert!(!above.inside, "平面上方应为正");
        assert!((above.signed - 0.3).abs() < 1e-4, "above={}", above.signed);

        let below = index.query(Vec3::new(0.0, -0.3, 0.0));
        assert!(below.inside, "平面下方应为负");
        assert!((below.signed + 0.3).abs() < 1e-4, "below={}", below.signed);
    }

    #[test]
    fn degenerate_inputs_are_rejected() {
        let pos = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
        assert!(SurfaceIndex::build(&pos, &[]).is_err(), "空索引应报错");
        assert!(
            SurfaceIndex::build(&pos, &[0, 1]).is_err(),
            "非三倍数应报错"
        );
        assert!(
            SurfaceIndex::build(&pos, &[0, 1, 9]).is_err(),
            "越界索引应报错"
        );
    }

    #[test]
    fn measure_counts_violations_and_orders_worst() {
        let (pos, idx) = unit_sphere(4);
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        // 三个点：球心（-1）、球面外 1mm（≈0）、球外 1m（+1）。
        let points = vec![
            Vec3::ZERO,
            Vec3::new(0.0, 1.001, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        ];
        let report = index.measure(&points, 0.002, 5);
        assert_eq!(report.total, 3);
        assert_eq!(report.inside_count, 1);
        assert!(report.min_signed < -0.9);
        assert_eq!(report.min_index, 0);
        assert_eq!(report.below_count, 2, "球心与贴面点都不达 2mm 偏移");
        assert!(!report.is_clean());
        assert_eq!(report.worst.len(), 2);
        assert_eq!(report.worst[0].index, 0);
        assert!(report.worst[0].signed <= report.worst[1].signed);

        let clean = index.measure(&[Vec3::new(0.0, 1.5, 0.0)], 0.002, 5);
        assert!(clean.is_clean());
    }

    #[test]
    fn query_stays_fast_on_dense_mesh() {
        let (pos, idx) = unit_sphere(5);
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        assert!(index.triangle_count() > 20000);
        let started = std::time::Instant::now();
        let mut acc = 0.0f32;
        for i in 0..20_000u32 {
            let t = i as f32 * 0.000_7;
            let p = Vec3::new(t.cos() * 1.2, (t * 1.7).sin() * 0.8, t.sin() * 1.2);
            acc += index.query(p).signed;
        }
        let elapsed = started.elapsed();
        println!(
            "proximity: {} tris / {} nodes, 20000 queries in {:?} (acc={acc:.3})",
            index.triangle_count(),
            index.node_count(),
            elapsed
        );
        assert!(acc.is_finite());
        assert!(
            elapsed.as_secs_f32() < 5.0,
            "2 万次查询耗时 {elapsed:?}，超出可用量级"
        );
    }

    /// H-1：壳内侧顶点（法线与最近体表外法向反向）豁免间隙判定，但必须计数。
    #[test]
    fn bvh_raycast_matches_bruteforce() {
        let (pos, idx) = unit_sphere(4);
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        let mut hits = 0usize;
        for i in 0..300u32 {
            let t = i as f32 * 0.37;
            let origin = Vec3::new(3.0 * t.cos(), 2.0, 3.0 * t.sin());
            let target = Vec3::new(0.2 * (t * 1.3).sin(), 0.3 * t.cos(), 0.1);
            let dir = target - origin;
            match (index.raycast_bvh(origin, dir), index.raycast(origin, dir)) {
                (Some(fast), Some(slow)) => {
                    hits += 1;
                    assert!(
                        (fast.distance - slow.distance).abs() < 1e-5,
                        "BVH 与暴力版命中距离不一致：{} vs {}",
                        fast.distance,
                        slow.distance
                    );
                    assert_eq!(fast.triangle, slow.triangle, "命中三角形应一致");
                    assert!((fast.point - slow.point).length() < 1e-4, "命中点应一致");
                }
                (None, None) => {}
                (a, b) => panic!("BVH 与暴力版命中判定不一致：{a:?} vs {b:?}"),
            }
        }
        assert!(hits > 100, "样本至少要有 100 次真实命中，实得 {hits}");
    }

    /// 从体内往外打：法线必须朝回射线来向（即体表外法向的反面），
    /// 这是「点在体内时 offset 方向要翻回来」的几何依据。
    #[test]
    fn bvh_raycast_inside_reports_normal_facing_origin() {
        let (pos, idx) = unit_cube();
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        let hit = index
            .raycast_bvh(Vec3::ZERO, Vec3::X)
            .expect("从体内打 +X 必须命中");
        assert!(
            (hit.distance - 0.5).abs() < 1e-5,
            "distance={}",
            hit.distance
        );
        assert!(
            hit.normal.x < -0.9,
            "体内射出的法线朝回原点，实际 {:?}",
            hit.normal
        );
    }

    /// H-1：壳内侧顶点（法线与最近体表外法向反向）豁免间隙判定，但必须计数。
    #[test]
    fn oriented_measure_exempts_inner_shell_and_counts_it() {
        let (pos, idx) = ground_plane();
        let index = SurfaceIndex::build(&pos, &idx).expect("build");

        let points = vec![
            Vec3::new(0.0, 0.001, 0.0),
            Vec3::new(0.0, -0.005, 0.0),
            Vec3::new(0.0, -0.02, 0.0),
        ];
        // 第一个朝外（+Y），后两个朝内（-Y）——模拟双面壳的内里顶点贴着/陷进皮肤。
        let normals = vec![
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
        ];

        let oriented = index.measure_oriented(&points, &normals, 0.002, 8);
        assert_eq!(oriented.inner_exempt_count, 2, "两个朝内顶点应被豁免");
        assert_eq!(oriented.inside_count, 0, "豁免的内里顶点不算入体");
        assert_eq!(oriented.below_count, 1, "朝外顶点仍按 2mm 判不达标");
        assert!(
            oriented.min_signed > 0.0,
            "min 只统计外表面顶点：{}",
            oriented.min_signed
        );
        assert!(!oriented.is_clean(), "外表面只留 1mm，未达 2mm 偏移要求");

        // 对照组：不带法线时按全量判据，内里顶点照样算入体。
        let plain = index.measure(&points, 0.002, 8);
        assert_eq!(plain.inner_exempt_count, 0);
        assert_eq!(plain.inside_count, 2);
        assert!(!plain.is_clean());

        // 掩码与报告口径必须一致。
        let mask = index.inner_exempt_mask(&points, &normals);
        assert_eq!(mask, vec![false, true, true]);
    }

    /// H-1 退化保护：法线长度² <= 1e-14 时不得豁免，按原判据处理。
    #[test]
    fn oriented_measure_never_exempts_degenerate_normals() {
        let (pos, idx) = ground_plane();
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        let points = vec![
            Vec3::new(0.0, -0.01, 0.0),
            Vec3::new(0.0, -0.01, 0.0),
            Vec3::new(0.0, -0.03, 0.0),
        ];
        let normals = vec![
            Vec3::ZERO,
            Vec3::new(1e-8, -1e-8, 0.0), // 长度² = 2e-16 <= 1e-14
            Vec3::new(0.0, -1.0, 0.0),
        ];
        let r = index.measure_oriented(&points, &normals, 0.002, 8);
        assert_eq!(r.inner_exempt_count, 1, "只有最后一个真朝内点可豁免");
        assert_eq!(r.inside_count, 2, "坏法线不能换来免检");
        assert!(r.min_signed < -0.001, "退化法线点必须参与 min 统计");
    }

    /// 法线数量不足时，缺失部分按「无法线」处理，不豁免。
    #[test]
    fn oriented_measure_treats_missing_normals_as_outer() {
        let (pos, idx) = ground_plane();
        let index = SurfaceIndex::build(&pos, &idx).expect("build");
        let points = vec![Vec3::new(0.0, -0.01, 0.0), Vec3::new(0.0, -0.01, 0.0)];
        let normals = vec![Vec3::new(0.0, -1.0, 0.0)];
        let r = index.measure_oriented(&points, &normals, 0.002, 8);
        assert_eq!(r.inner_exempt_count, 1);
        assert_eq!(r.inside_count, 1);
        assert_eq!(r.min_signed, -0.01);
    }
}
