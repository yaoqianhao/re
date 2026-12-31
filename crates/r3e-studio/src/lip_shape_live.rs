//! 唇形四轴（唇峰 / 上唇弧度 / 下唇弧度 / 唇前突）的实时顶点位移预览。
//!
//! 与烘焙 `nh_io::apply_lip_shape` 同一套几何口径（同一常数 / 区域权重 / 偶对称剖面），
//! 只是位移直接原地写进已上传网格的 GPU 顶点缓冲，不重传整库、不落盘。
//! 模型装载时从资产库快照检出脸皮分区与嘴裂开口边界环一次；拖动滑杆只做
//! O(脸皮顶点数) 的线性合成。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use r3e_runtime::preview_geometry::{MeshPositionUpdate, PreviewMeshGeometry, PreviewMeshKey};

use crate::app::StudioApp;

const LIP_CUPID_SCALE: f32 = 0.009;
const LIP_ARC_SCALE: f32 = 0.007;
const LIP_POUT_SCALE: f32 = 0.010;

/// 网格首帧尚未上传 GPU 时的最大补刷次数（约 1 秒）。
const MAX_UPLOAD_RETRIES: u8 = 60;

#[derive(Clone, Copy, Debug)]
struct LipRegion {
    center: [f32; 3],
    half_w: f32,
    top_v: f32,
    bottom_v: f32,
    h_up: f32,
    h_low: f32,
}

impl LipRegion {
    /// 唇部区域权重：`(upper, lower, lateral_bell, lateral_pout)`。
    fn weights(&self, position: [f32; 3]) -> (f32, f32, f32, f32) {
        let u = position[0] - self.center[0];
        let v = position[1] - self.center[1];
        let depth = position[2] - self.center[2];
        if depth < -0.035 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let x = u.abs() / self.half_w.max(1e-4);
        let lateral = (1.0 - (x / 1.02).powi(2)).clamp(0.0, 1.0).powf(0.75);
        let lateral_pout = (1.0 - (x / 1.10).powi(2)).clamp(0.0, 1.0).powf(0.80);
        let upper = if v >= self.top_v - 0.0008 {
            (1.0 - (v - self.top_v) / self.h_up)
                .clamp(0.0, 1.0)
                .powf(0.55)
        } else {
            0.0
        };
        let lower = if v <= self.bottom_v + 0.0008 {
            (1.0 - (self.bottom_v - v) / self.h_low)
                .clamp(0.0, 1.0)
                .powf(0.55)
        } else {
            0.0
        };
        (upper, lower, lateral, lateral_pout)
    }

    /// 该顶点对四个轴（相对 1.0 的增量）的位移系数：`[cupid_y, uarc_y, larc_y, pout_z]`。
    fn coefficients(&self, position: [f32; 3]) -> [f32; 4] {
        let (upper, lower, lateral, lateral_pout) = self.weights(position);
        if upper <= 0.0 && lower <= 0.0 {
            return [0.0; 4];
        }
        let u = position[0] - self.center[0];
        let x = (u.abs() / self.half_w.max(1e-4)).clamp(0.0, 1.6);
        let peak = (-0.5 * ((x - 0.37) / 0.20).powi(2)).exp();
        let dip = (-0.5 * (x / 0.17).powi(2)).exp();
        let cupid_profile = peak - 0.45 * dip;
        let bell = (1.0 - (x / 1.0).min(1.0).powi(2))
            .clamp(0.0, 1.0)
            .powf(1.10);
        [
            LIP_CUPID_SCALE * upper * lateral * cupid_profile,
            LIP_ARC_SCALE * upper * lateral * bell,
            -LIP_ARC_SCALE * lower * lateral * bell,
            LIP_POUT_SCALE * (upper + lower).clamp(0.0, 1.0) * lateral_pout,
        ]
    }
}

/// 从脸皮顶点与三角形索引里检出嘴裂开口边界环（与 `nh_io::apply_lip_shape` 同口径）。
fn detect_lip_region(positions: &[[f32; 3]], face_indices: &[u32]) -> Option<LipRegion> {
    let mut used: HashSet<u32> = HashSet::new();
    for tri in face_indices.chunks_exact(3) {
        for &vertex in tri {
            used.insert(vertex);
        }
    }
    let mut lo_all = [f32::INFINITY; 3];
    let mut hi_all = [f32::NEG_INFINITY; 3];
    for &index in &used {
        let Some(p) = positions.get(index as usize) else {
            continue;
        };
        for axis in 0..3 {
            lo_all[axis] = lo_all[axis].min(p[axis]);
            hi_all[axis] = hi_all[axis].max(p[axis]);
        }
    }
    if !lo_all[0].is_finite() {
        return None;
    }
    let mid_x = (lo_all[0] + hi_all[0]) * 0.5;
    let mid_y = (lo_all[1] + hi_all[1]) * 0.5;

    // 只被一个三角形使用的边 = 开口边界。
    let mut edge_count: HashMap<(u32, u32), u32> = HashMap::new();
    for tri in face_indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]];
        if a == b || b == c || c == a {
            continue;
        }
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let key = (p.min(q), p.max(q));
            *edge_count.entry(key).or_insert(0) += 1;
        }
    }
    let mut adjacency: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&(a, b), &count) in &edge_count {
        if count == 1 {
            adjacency.entry(a).or_default().push(b);
            adjacency.entry(b).or_default().push(a);
        }
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut best: Option<(f32, LipRegion)> = None;
    for &start in adjacency.keys() {
        if !visited.insert(start) {
            continue;
        }
        let mut stack = vec![start];
        let mut points: Vec<[f32; 3]> = Vec::new();
        while let Some(vertex) = stack.pop() {
            if let Some(p) = positions.get(vertex as usize) {
                points.push(*p);
            }
            if let Some(neighbors) = adjacency.get(&vertex) {
                for &next in neighbors {
                    if visited.insert(next) {
                        stack.push(next);
                    }
                }
            }
        }
        if points.len() < 12 || points.len() > 256 {
            continue;
        }
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in &points {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(p[axis]);
                hi[axis] = hi[axis].max(p[axis]);
            }
        }
        let width = hi[0] - lo[0];
        let height = hi[1] - lo[1];
        let center_x = (lo[0] + hi[0]) * 0.5;
        let center_y = (lo[1] + hi[1]) * 0.5;
        if !(0.030..=0.075).contains(&width)
            || !(0.002..=0.035).contains(&height)
            || (center_x - mid_x).abs() > 0.012
            || center_y > mid_y
        {
            continue;
        }
        if best.as_ref().map_or(true, |(current, _)| width > *current) {
            let half_w = (width * 0.5).clamp(0.016, 0.040);
            let h_up = (half_w * 2.0 * 0.17).clamp(0.0065, 0.0105);
            let h_low = (half_w * 2.0 * 0.21).clamp(0.0080, 0.0125);
            best = Some((
                width,
                LipRegion {
                    center: [center_x, center_y, (lo[2] + hi[2]) * 0.5],
                    half_w,
                    top_v: hi[1] - center_y,
                    bottom_v: lo[1] - center_y,
                    h_up,
                    h_low,
                },
            ));
        }
    }
    best.map(|(_, region)| region)
}

/// 脸皮网格的唇形位移基线与系数表。
pub(crate) struct LipShapeLive {
    key: PreviewMeshKey,
    rest: Vec<[f32; 3]>,
    coeffs: Vec<[f32; 4]>,
    applied: [f32; 4],
    has_applied: bool,
    /// 网格尚未上传 GPU 时暂存的待写顶点位置。
    pending: Option<Vec<[f32; 3]>>,
    retries: u8,
}

impl LipShapeLive {
    /// 模型装载时从网格快照构建；找不到脸皮或嘴裂环返回 `None`（安静降级）。
    pub(crate) fn build(geometries: &[PreviewMeshGeometry]) -> Option<Self> {
        for geometry in geometries {
            let mut face_indices: Vec<u32> = Vec::new();
            for part in &geometry.parts {
                if crate::lip_bake::is_face_skin_material(&part.material) {
                    face_indices.extend_from_slice(&part.indices);
                }
            }
            if face_indices.len() < 36 {
                continue;
            }
            let Some(region) = detect_lip_region(&geometry.positions, &face_indices) else {
                continue;
            };
            let mut allowed = vec![false; geometry.positions.len()];
            for &index in &face_indices {
                if let Some(cell) = allowed.get_mut(index as usize) {
                    *cell = true;
                }
            }
            let coeffs = geometry
                .positions
                .iter()
                .enumerate()
                .map(|(index, position)| {
                    if allowed[index] {
                        region.coefficients(*position)
                    } else {
                        [0.0; 4]
                    }
                })
                .collect();
            return Some(Self {
                key: geometry.key,
                rest: geometry.positions.clone(),
                coeffs,
                // 默认配方四轴增量为 0，等价于静止基线，无需首帧回写。
                applied: [0.0; 4],
                has_applied: true,
                pending: None,
                retries: 0,
            });
        }
        None
    }

    fn target_positions(&self, deltas: [f32; 4]) -> Vec<[f32; 3]> {
        target_positions(&self.rest, &self.coeffs, deltas)
    }

    fn pending_update(&self) -> Option<MeshPositionUpdate> {
        self.pending.as_ref().map(|positions| MeshPositionUpdate {
            key: self.key,
            positions: positions.clone(),
        })
    }
}

/// 静止基线 + 四轴系数 → 位移后的顶点位置（位移只含 Y / Z）。
fn target_positions(rest: &[[f32; 3]], coeffs: &[[f32; 4]], deltas: [f32; 4]) -> Vec<[f32; 3]> {
    let mut positions = rest.to_vec();
    for (position, coeff) in positions.iter_mut().zip(coeffs) {
        if *coeff == [0.0; 4] {
            continue;
        }
        position[1] += coeff[0] * deltas[0] + coeff[1] * deltas[1] + coeff[2] * deltas[2];
        position[2] += coeff[3] * deltas[3];
    }
    positions
}

impl StudioApp {
    /// 模型切换后重建唇形实时位移的静止基线与系数表。
    pub(crate) fn rebuild_lip_shape_live(&mut self) {
        self.lip_shape_live = LipShapeLive::build(&self.viewport.mesh_geometries());
    }

    /// 按当前配方值刷新唇峰 / 上唇弧度 / 下唇弧度 / 唇前突的顶点位移。
    pub(crate) fn apply_lip_shape_live(&mut self) {
        if self.live_suppressed {
            return;
        }
        let Some(live) = self.lip_shape_live.as_mut() else {
            return;
        };
        let values = self.recipe.face_recipe(&self.face_catalog).values;
        let get = |id: &str| values.get(id).copied().unwrap_or(1.0);
        let deltas = [
            (get("lip_cupid_bow") - 1.0).clamp(-0.21, 0.21),
            (get("lip_upper_arc") - 1.0).clamp(-0.21, 0.21),
            (get("lip_lower_arc") - 1.0).clamp(-0.21, 0.21),
            (get("lip_pout") - 1.0).clamp(-0.21, 0.21),
        ];
        if live.has_applied && live.pending.is_none() && live.applied == deltas {
            return;
        }
        let positions = live.target_positions(deltas);
        live.applied = deltas;
        live.has_applied = true;
        live.retries = 0;
        let update = MeshPositionUpdate {
            key: live.key,
            positions,
        };
        if self.viewport.update_mesh_positions(&update) {
            live.pending = None;
            return;
        }
        if self.viewport.is_active() {
            live.pending = Some(update.positions);
            if let Some(ctx) = &self.ui_ctx {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
    }

    /// 每帧补刷：模型首帧网格尚未上传 GPU 时，下一帧重试把唇形位移写进顶点缓冲。
    pub(crate) fn flush_lip_shape_live(&mut self) {
        if self.live_suppressed {
            return;
        }
        let Some(live) = self.lip_shape_live.as_mut() else {
            return;
        };
        let Some(update) = live.pending_update() else {
            return;
        };
        if self.viewport.update_mesh_positions(&update) {
            live.pending = None;
            live.retries = 0;
            return;
        }
        live.retries = live.retries.saturating_add(1);
        if live.retries >= MAX_UPLOAD_RETRIES {
            live.pending = None;
            return;
        }
        if let Some(ctx) = &self.ui_ctx {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region() -> LipRegion {
        LipRegion {
            center: [0.0, 0.0, 0.0],
            half_w: 0.025,
            top_v: 0.006,
            bottom_v: -0.006,
            h_up: 0.008,
            h_low: 0.010,
        }
    }

    #[test]
    fn coefficients_are_symmetric_and_follow_axis_directions() {
        let region = region();
        let left = region.coefficients([0.009, 0.006, 0.0]);
        let right = region.coefficients([-0.009, 0.006, 0.0]);
        assert_eq!(left, right, "唇峰剖面必须关于中线偶对称");
        assert!(left[0] > 0.0, "唇峰应在两侧峰位向上位移");
        assert!(left[1] > 0.0, "上唇弧度中心应向上拱");
        assert_eq!(left[2], 0.0, "上唇点不应拿到下唇弧度系数");
        assert!(left[3] > 0.0, "唇前突应沿 +Z 推出");

        let lower = region.coefficients([0.0, -0.006, 0.0]);
        assert_eq!(lower[0], 0.0, "下唇点不应拿到唇峰系数");
        assert_eq!(lower[1], 0.0, "下唇点不应拿到上唇弧度系数");
        assert!(lower[2] < 0.0, "下唇弧度增大应向下位移");
        assert!(lower[3] > 0.0);

        let outside = region.coefficients([0.04, 0.006, 0.0]);
        assert_eq!(outside, [0.0; 4], "嘴角外（x 超半宽 1.02 倍）不参与位移");
    }

    #[test]
    fn target_positions_only_move_face_skin_vertically_or_forward() {
        let region = region();
        let rest = vec![
            [0.009, 0.006, 0.0],
            [-0.009, 0.006, 0.0],
            [0.0, -0.006, 0.0],
            [0.06, 0.0, 0.0],
        ];
        let coeffs: Vec<[f32; 4]> = rest.iter().map(|p| region.coefficients(*p)).collect();
        let moved = target_positions(&rest, &coeffs, [0.2, 0.2, 0.2, 0.2]);
        assert_eq!(moved[3], rest[3], "脸皮外顶点不应移动");
        for index in 0..3 {
            assert_eq!(moved[index][0], rest[index][0], "位移只含 Y / Z");
            assert_ne!(moved[index], rest[index], "唇区顶点必须产生位移");
        }
        assert_eq!(moved[0][1], moved[1][1], "左右唇峰 Y 位移必须对称");
        assert_eq!(moved[0][2], moved[1][2], "左右唇峰 Z 位移必须对称");
        assert!(moved[0][1] > rest[0][1], "唇峰 + 上弧应抬升上唇");
        assert!(moved[2][1] < rest[2][1], "下唇应向下位移");
        assert!(moved[0][2] > rest[0][2], "唇前突应前移");
        let zero = target_positions(&rest, &coeffs, [0.0; 4]);
        assert_eq!(zero, rest, "四轴归零必须回到静止基线");
    }
}
