//! IK 地面支撑采样（地形 + 场景静态碰撞体顶面取最高）。
//!
//! 解耦方式：本模块只认两个端口——[`HeightField`]（给 `(x, z)` 处地表高度）与
//! [`SupportBox`]（给轴对齐支撑盒的世界 min / max），宿主把 `TerrainPatch` / `Aabb`
//! 各实现一次即可，本 crate 不依赖 `r3e-core`。

use glam::Vec3;

/// 估计地表法线时的差分步长（米）。
///
/// 取 5cm —— 与脚掌半跨同量级，既不会被单格锯齿带偏，也不至于把坡道两端的过渡段抹平。
pub const GROUND_NORMAL_STEP: f32 = 0.05;

/// 场景碰撞体顶面被认作「脚下支撑面」的高度容差（米）。
///
/// 顶面高于脚底（容差外）是障碍物不是地面，不参与 IK 支撑采样。
pub const IK_SUPPORT_CONTACT_TOL: f32 = 1e-3;

/// 地面高度采样端口：在 `(x, z)` 处取样地表高度，不覆盖返回 `None`。
pub trait HeightField {
    /// `(x, z)` 处的地表高度（米）；点不落在覆盖范围内时返回 `None`。
    fn height_at(&self, x: f32, z: f32) -> Option<f32>;
}

/// 静态支撑盒端口：返回轴对齐世界包围盒的 `(min, max)`；空盒 / 脏数据返回 `None`。
pub trait SupportBox {
    /// 世界空间包围盒 `(min, max)`。
    fn support_bounds(&self) -> Option<(Vec3, Vec3)>;
}

/// 取脚踝 `(x, z)` 处的地表高度：遍历地表块，取第一块能采到的。
///
/// 没有地形、或点不落在任何一块地表内时返回 `None`——调用方据此跳过，不把「没有地面」
/// 当成「地面高度 0」（那会把脚硬拉到海平面）。
pub fn ground_height<H: HeightField>(terrain: &[H], x: f32, z: f32) -> Option<f32> {
    if !x.is_finite() || !z.is_finite() {
        return None;
    }
    terrain.iter().find_map(|patch| patch.height_at(x, z))
}

/// 取脚下地表法线（世界空间、已归一化、`y > 0`）；无地表覆盖时返回 `None`。
///
/// 按高度场中心差分估：`n = normalize(h(x-e,z) - h(x+e,z), 2e, h(x,z-e) - h(x,z+e))`。
/// 采样点落在块外时按中心点高度兜底（相当于该方向平坦），法线朝下（数据脏）返回 `None`。
pub fn ground_normal<H: HeightField>(terrain: &[H], x: f32, z: f32) -> Option<Vec3> {
    let center = ground_height(terrain, x, z)?;
    let e = GROUND_NORMAL_STEP;
    let sample = |dx: f32, dz: f32| ground_height(terrain, x + dx, z + dz).unwrap_or(center);
    let (hx0, hx1) = (sample(-e, 0.0), sample(e, 0.0));
    let (hz0, hz1) = (sample(0.0, -e), sample(0.0, e));
    let normal = Vec3::new(hx0 - hx1, 2.0 * e, hz0 - hz1);
    if !normal.is_finite() || normal.length() <= 1e-5 || normal.y <= 0.0 {
        return None;
    }
    Some(normal.normalize())
}

/// 取脚踝 `(x, z)` 处的**全部**支撑面：地形高度与场景静态碰撞体顶面取最高者。
///
/// * 地形仍按 [`ground_height`] / [`ground_normal`] 采样（坡面法线参与脚掌 pitch）；
/// * 静态碰撞体只认**覆盖 `(x, z)` 且顶面不高于 `foot_y + IK_SUPPORT_CONTACT_TOL`**
///   的轴对齐盒，法线为 `+Y`；
/// * 两者同时存在时取更高者；高度相等时优先地形（保留坡面法线）。
///
/// 没有任何地形或可行走碰撞体时返回 `None`，调用方据此计 `NoTerrain` 跳过。
pub fn ground_hit<H: HeightField, S: SupportBox>(
    terrain: &[H],
    supports: &[S],
    x: f32,
    z: f32,
    foot_y: f32,
) -> Option<(f32, Vec3)> {
    if !x.is_finite() || !z.is_finite() || !foot_y.is_finite() {
        return None;
    }
    let terrain_hit =
        ground_height(terrain, x, z).map(|h| (h, ground_normal(terrain, x, z).unwrap_or(Vec3::Y)));
    let mut box_top: Option<f32> = None;
    for b in supports {
        let Some((min, max)) = b.support_bounds() else {
            continue;
        };
        if !min.is_finite() || !max.is_finite() || min.x > max.x || min.y > max.y || min.z > max.z {
            continue;
        }
        if x < min.x || x > max.x || z < min.z || z > max.z {
            continue;
        }
        if max.y > foot_y + IK_SUPPORT_CONTACT_TOL {
            continue;
        }
        if box_top.map_or(true, |t| max.y > t) {
            box_top = Some(max.y);
        }
    }
    match (terrain_hit, box_top) {
        (Some((th, _)), Some(bh)) if bh > th => Some((bh, Vec3::Y)),
        (Some(t), _) => Some(t),
        (None, Some(bh)) => Some((bh, Vec3::Y)),
        (None, None) => None,
    }
}
