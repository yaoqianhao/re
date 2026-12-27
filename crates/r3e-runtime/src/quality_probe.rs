//! M2 F13 / F15：几何穿透检测 + 动画质量 HUD（clamped / foot error / 穿透）。
//!
//! 独立成模块是为了守住 `probe.rs` 的 lint-size 上限；对外仍从
//! `r3e_runtime::probe` 重导出。检测器**只读诊断、默认不影响位移管线**：
//! 按 [`PENETRATION_SAMPLE_EVERY`] 帧节流采样关键点（关节世界位置 + 蒙皮极值顶点），
//! 与地形三角面 / 静态碰撞体盒做几何相交判定，把结果并进 HUD。

use std::cell::{Cell, RefCell};

use glam::{Mat4, Vec3};
use r3e_asset::AssetLibrary;
use r3e_character::{
    KeyPoint, KeyPointKind, PenetrationDetector, PenetrationStats, TerrainTriangle,
};
use r3e_core::{anim_ik::IK_FOOT_ERROR_LIMIT, Aabb, Scene, TerrainPatch, MAX_JOINTS_PER_VERTEX};

/// F13 几何穿透采样间隔（帧）：30 帧 ≈ 0.5 s；被动运行，不阻塞位移管线。
pub const PENETRATION_SAMPLE_EVERY: u64 = 30;

/// 顶点归属关键关节的权重下限（与脚底判据同口径）。
const KEY_WEIGHT_MIN: f32 = 0.5;

thread_local! {
    /// F13/F15 几何穿透检测器（线程局部；只统计不上报失败）。
    static PENETRATION_DETECTOR: RefCell<PenetrationDetector> =
        RefCell::new(PenetrationDetector::new());
    static PENETRATION_FRAME: Cell<u64> = const { Cell::new(0) };
}

/// 动画质量 HUD 快照：三类违约计数与峰值（F15）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AnimQualityHud {
    pub frame: u64,
    /// IK 解算 clamped 次数（可达性被夹紧）。
    pub clamped: u64,
    /// 解算残差峰值（米）。
    pub max_foot_error: f32,
    /// 残差超过 [`IK_FOOT_ERROR_LIMIT`] 的次数。
    pub foot_error_over_limit: u64,
    /// F13 几何穿透累计命中关键点数。
    pub penetration_hits: u64,
    /// F13 历史最大穿透深度（米）。
    pub penetration_max_depth: f32,
    /// F13 最近一次采样的命中数。
    pub penetration_last_hits: u32,
    /// F13 最近一帧最深命中的关键点类别（排查用）。
    pub penetration_last_kind: Option<KeyPointKind>,
}

impl AnimQualityHud {
    /// 由三类统计直接拼出快照（HUD 展示与断言共用一个口径）。
    pub fn from_parts(
        frame: u64,
        clamped: u64,
        max_foot_error: f32,
        foot_error_over_limit: u64,
        pen: PenetrationStats,
    ) -> Self {
        Self {
            frame,
            clamped,
            max_foot_error,
            foot_error_over_limit,
            penetration_hits: pen.hits,
            penetration_max_depth: pen.max_depth,
            penetration_last_hits: pen.last_hits,
            penetration_last_kind: pen.last_kind,
        }
    }

    /// 一行可读 HUD（日志 / 验收脚本共用）。
    pub fn hud_line(&self) -> String {
        format!(
            "[动画 HUD] 帧 {}：clamped {} 次 / foot error 峰值 {:.4}m（阈值 {:.4}m，超限 {} 次） / 穿透命中 {} 次（峰值 {:.4}m，最近帧 {}，部位 {}）",
            self.frame,
            self.clamped,
            self.max_foot_error,
            IK_FOOT_ERROR_LIMIT,
            self.foot_error_over_limit,
            self.penetration_hits,
            self.penetration_max_depth,
            self.penetration_last_hits,
            self.penetration_last_kind.map(|k| k.label()).unwrap_or("无"),
        )
    }

    /// 违约列表；空表示三类计数与峰值全部干净。
    pub fn violations(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.clamped > 0 {
            out.push(format!("IK clamped {} 次", self.clamped));
        }
        if self.foot_error_over_limit > 0 || self.max_foot_error > IK_FOOT_ERROR_LIMIT {
            out.push(format!(
                "foot error 峰值 {:.4}m > 阈值 {:.4}m（超限 {} 次）",
                self.max_foot_error, IK_FOOT_ERROR_LIMIT, self.foot_error_over_limit
            ));
        }
        if self.penetration_hits > 0 {
            out.push(format!(
                "几何穿透命中 {} 次（峰值 {:.4}m）",
                self.penetration_hits, self.penetration_max_depth
            ));
        }
        out
    }

    /// 验收断言：三类任一违约即返回可复现的失败信息。
    pub fn assert_clean(&self) -> Result<(), String> {
        let v = self.violations();
        if v.is_empty() {
            Ok(())
        } else {
            Err(v.join("；"))
        }
    }
}

/// 汇总场景内全部 IK 统计与线程局部穿透检测器，生成当前 HUD 快照。
pub fn anim_quality_hud(frame: u64, scene: &Scene) -> AnimQualityHud {
    let mut clamped = 0u64;
    let mut max_err = 0.0f32;
    let mut over_limit = 0u64;
    for inst in &scene.animations {
        let s = inst.ik.stats();
        clamped += s.clamped;
        over_limit += s.foot_error_over_limit;
        if s.max_error > max_err {
            max_err = s.max_error;
        }
    }
    let pen = PENETRATION_DETECTOR.with(|d| d.borrow().stats());
    AnimQualityHud::from_parts(frame, clamped, max_err, over_limit, pen)
}

/// 清空穿透探针累计（换场景 / 测试重跑用）。
pub fn reset_penetration_probe() {
    PENETRATION_DETECTOR.with(|d| d.borrow_mut().reset());
    PENETRATION_FRAME.with(|f| f.set(0));
}

/// 当前穿透统计快照。
pub fn penetration_stats() -> PenetrationStats {
    PENETRATION_DETECTOR.with(|d| d.borrow().stats())
}

/// 把关节路径末段名映射成 F13 关键点类别（与 F09 脚锚点同口径）。
fn key_point_kind(path: &str) -> Option<KeyPointKind> {
    let leaf = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    // `ik_*` 是绑定/解算辅助骨（如 UE4 的 `ik_foot_root`、`ik_hand_gun`）：
    // 它们常挂在骨架原点或持有工具坐标系，不参与蒙皮，也不代表可穿透的肢体，
    // 名字里带 foot/hand 只是辅助用途；纳入关键点会把「身体相对根的偏移」误报成穿地。
    if leaf.starts_with("ik_") {
        return None;
    }
    if leaf.contains("toe") || leaf.contains("ball") || leaf.contains("claw") {
        Some(KeyPointKind::Toe)
    } else if leaf.contains("foot") || leaf.contains("ankle") {
        Some(KeyPointKind::Sole)
    } else if leaf.contains("calf") || leaf.contains("shin") || leaf.contains("knee") {
        Some(KeyPointKind::Knee)
    } else if leaf.contains("lowerarm") || leaf.contains("forearm") || leaf.contains("elbow") {
        Some(KeyPointKind::Elbow)
    } else if leaf.contains("hand") || leaf.contains("wrist") {
        Some(KeyPointKind::Hand)
    } else if leaf.contains("weapon")
        || leaf.contains("sword")
        || leaf.contains("blade")
        || leaf.contains("tip")
    {
        Some(KeyPointKind::WeaponTip)
    } else {
        None
    }
}

/// 从所有蒙皮实例提取关键点：关节世界位置 + 归属该关节的蒙皮极值顶点。
///
/// 只取关节原点会漏掉「骨头在墙外、皮肉/鞋底扎进去」的情况，所以每个关键关节
/// 额外取一个最低顶点（脚底扎地）和最远顶点（手脚/武器端扎墙）。
fn key_points_of(scene: &Scene, library: &AssetLibrary) -> Vec<KeyPoint> {
    let mut out = Vec::new();
    for skin in &scene.skins {
        let mut slots: Vec<(usize, KeyPointKind, Vec3)> = Vec::new();
        for (slot, binding) in skin.bindings.iter().enumerate() {
            let Some(joint) = scene.get(binding.node) else {
                continue;
            };
            // 用场景关节节点的世界位置；不能用 `model * joint_matrix * 原点`
            // （蒙皮矩阵作用在网格局部顶点上，原点不是关节位置）。
            let Some(kind) = key_point_kind(&joint.name) else {
                continue;
            };
            let origin = joint.world.w_axis.truncate();
            if !origin.is_finite() {
                continue;
            }
            out.push(KeyPoint::new(kind, origin));
            slots.push((slot, kind, origin));
        }
        if slots.is_empty() {
            continue;
        }
        let Some(node) = scene.get(skin.mesh_node) else {
            continue;
        };
        let Some(mesh) = library.mesh_data(node.mesh) else {
            continue;
        };
        let model = skin.model_world(
            skin.entity.and_then(|e| scene.get(e)).map(|n| n.world),
            node.world,
        );
        for &(slot, kind, origin) in &slots {
            let mut low: Option<(f32, Vec3)> = None;
            let mut far: Option<(f32, Vec3)> = None;
            for v in &mesh.vertices {
                let owned = (0..MAX_JOINTS_PER_VERTEX)
                    .any(|k| v.joints[k] as usize == slot && v.weights[k] > KEY_WEIGHT_MIN);
                if !owned {
                    continue;
                }
                let mut blended = Mat4::ZERO;
                let mut used = false;
                for k in 0..MAX_JOINTS_PER_VERTEX {
                    let j = v.joints[k] as usize;
                    let w = v.weights[k];
                    if w <= 0.0 || j >= skin.joint_matrices.len() {
                        continue;
                    }
                    blended += skin.joint_matrices[j] * w;
                    used = true;
                }
                if !used {
                    continue;
                }
                let world =
                    model.transform_point3(blended.transform_point3(Vec3::from(v.position)));
                if !world.is_finite() {
                    continue;
                }
                if low.is_none_or(|(y, _)| world.y < y) {
                    low = Some((world.y, world));
                }
                let d = world.distance_squared(origin);
                if far.is_none_or(|(cur, _)| d > cur) {
                    far = Some((d, world));
                }
            }
            if let Some((_, p)) = low {
                out.push(KeyPoint::new(kind, p));
            }
            if let Some((_, p)) = far {
                if low.is_none_or(|(_, lp)| lp.distance_squared(p) > 1e-6) {
                    out.push(KeyPoint::new(kind, p));
                }
            }
        }
    }
    out
}

/// 把地形块栅格转成世界空间三角面（供 F13 几何穿透判定）。
fn terrain_triangles_of(terrain: &[TerrainPatch]) -> Vec<TerrainTriangle> {
    let mut out = Vec::new();
    for patch in terrain {
        let [w, d] = patch.size;
        if !(w > 0.0 && d > 0.0) {
            continue;
        }
        let (ox, oz) = (patch.origin[0], patch.origin[1]);
        let [rx, ry] = patch.resolution;
        let valid_grid = !patch.heights.is_empty()
            && rx >= 2
            && ry >= 2
            && patch.heights.len() == (rx * ry) as usize;
        if !valid_grid {
            let a = Vec3::new(ox, 0.0, oz);
            let b = Vec3::new(ox + w, 0.0, oz);
            let c = Vec3::new(ox, 0.0, oz + d);
            let e = Vec3::new(ox + w, 0.0, oz + d);
            out.push(TerrainTriangle::new(a, b, c));
            out.push(TerrainTriangle::new(b, e, c));
            continue;
        }
        let mut grid = Vec::with_capacity((rx * ry) as usize);
        for iy in 0..ry {
            let z = oz + d * (iy as f32 / (ry - 1) as f32);
            for ix in 0..rx {
                let x = ox + w * (ix as f32 / (rx - 1) as f32);
                grid.push(Vec3::new(x, patch.height_at(ix, iy), z));
            }
        }
        for iy in 0..ry - 1 {
            for ix in 0..rx - 1 {
                let p00 = grid[(iy * rx + ix) as usize];
                let p10 = grid[(iy * rx + ix + 1) as usize];
                let p01 = grid[((iy + 1) * rx + ix) as usize];
                let p11 = grid[((iy + 1) * rx + ix + 1) as usize];
                out.push(TerrainTriangle::new(p00, p10, p01));
                out.push(TerrainTriangle::new(p10, p11, p01));
            }
        }
    }
    out
}

/// 场景里声明了 physics 的非动态节点世界 AABB（静态碰撞体，口径同 F11）。
fn static_scene_boxes(scene: &Scene) -> Vec<Aabb> {
    let mut out = Vec::new();
    for node in scene.iter() {
        let Some(phys) = node.physics.as_ref() else {
            continue;
        };
        if phys.body.trim().eq_ignore_ascii_case("dynamic") {
            continue;
        }
        let s = node.transform.scale;
        let scale = Vec3::new(s.x.abs(), s.y.abs(), s.z.abs());
        if !scale.is_finite() || scale.min_element() <= 0.0 {
            continue;
        }
        let declared = phys
            .half_extents
            .filter(|h| h.iter().all(|v| v.is_finite() && *v > 0.0));
        let half = match declared {
            Some(h) => Vec3::from_array(h),
            None => scale * 0.5,
        };
        if !half.is_finite() || half.min_element() <= 0.0 {
            continue;
        }
        let center = node.world.w_axis.truncate();
        if center.is_finite() {
            out.push(Aabb::from_center_half(center, half));
        }
    }
    out
}

/// 按 [`PENETRATION_SAMPLE_EVERY`] 节流采样一帧并打印动画质量 HUD。
pub fn tick_penetration_probe(frame: u64, scene: &Scene, library: &AssetLibrary) -> u32 {
    let due = PENETRATION_FRAME.with(|last| last.get() == 0)
        || PENETRATION_FRAME
            .with(|last| frame.saturating_sub(last.get()) >= PENETRATION_SAMPLE_EVERY);
    if !due {
        return 0;
    }
    PENETRATION_FRAME.with(|last| last.set(frame));
    if scene.skins.is_empty() {
        return 0;
    }
    let points = key_points_of(scene, library);
    if points.is_empty() {
        return 0;
    }
    let triangles = terrain_triangles_of(&scene.terrain);
    let boxes = static_scene_boxes(scene);
    let hits = PENETRATION_DETECTOR.with(|d| d.borrow_mut().tick(&points, &triangles, &boxes));
    let hud = anim_quality_hud(frame, scene);
    if hits > 0 {
        log::warn!("{}", hud.hud_line());
    } else {
        log::info!("{}", hud.hud_line());
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ik_helper_bones_are_not_penetration_key_points() {
        // UE4 辅助骨挂在骨架原点/工具坐标系，名字带 foot/hand 但不是可穿透肢体：
        // 纳入关键点会把「身体相对根的偏移」误报成脚底穿地。
        assert_eq!(key_point_kind("GreatSword/root/ik_foot_root"), None);
        assert_eq!(key_point_kind("GreatSword/root/ik_foot_l"), None);
        assert_eq!(key_point_kind("GreatSword/root/ik_hand_gun"), None);
        // 真实肢体仍按 F13 口径归类。
        assert_eq!(
            key_point_kind("root/pelvis/thigh_l/calf_l/foot_l"),
            Some(KeyPointKind::Sole)
        );
        assert_eq!(
            key_point_kind("root/foot_l/ball_l"),
            Some(KeyPointKind::Toe)
        );
        assert_eq!(
            key_point_kind("root/hand_r/weapon_tip"),
            Some(KeyPointKind::WeaponTip)
        );
    }
}
