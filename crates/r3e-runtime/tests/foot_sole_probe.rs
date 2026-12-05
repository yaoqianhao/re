//! §19 F09/B：脚底贴地判据必须**可证伪**。
//!
//! 旧判据（`anim_ik_stats.last_error`）量的是「脚踝有没有到达 IK 目标点」，目标点按
//! 脚底口径算好之后它必然近零 —— 它和「脚底有没有埋进地里」是两个量，谁都没法证伪谁。
//! 本文件钉住新判据（[`r3e_runtime::probe::sole_reading_of`]）的两面：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | `flat_sole_on_slope_reports_real_penetration` | 脚掌保持水平站在 30° 坡上 → 报出 ≈ 半跨·tanθ 的真实埋深 |
//! | `aligned_sole_on_slope_passes` | 同一坡上脚掌随坡旋转 → 埋深归零，判据不再误报 |
//! | `lifted_sole_counts_as_gap_not_penetration` | 脚悬空 → 埋深为负（记间隙），不误判成埋入 |
//! | `no_terrain_is_not_a_violation` | 地形未覆盖 → 无地表可比，不报违约 |

use glam::{Mat4, Vec3};
use r3e_core::{TerrainPatch, Vertex};
use r3e_runtime::probe::{sole_reading_of, FootSoleReading, FOOT_SOLE_TOLERANCE};

/// 脚掌半跨（沿坡向，米）：脚尖到脚跟的一半。
const HALF_SPAN: f32 = 0.05;
/// 脚掌半宽（横向，米）。
const HALF_WIDTH: f32 = 0.11;

/// 坡地：`h(x) = SLOPE_LIFT + tan(deg) · x`，覆盖 `[-4, 4]²`（与 `anim_ik_rig` 同口径）。
fn slope_terrain_deg(deg: f32) -> TerrainPatch {
    const N: u32 = 33;
    let mut patch = TerrainPatch::flat("slope", [-4.0, -4.0], [8.0, 8.0]);
    patch.resolution = [N, 2];
    let mut heights = Vec::with_capacity((N * 2) as usize);
    for _z in 0..2 {
        for x in 0..N {
            let world_x = -4.0 + (x as f32) * (8.0 / (N - 1) as f32);
            heights.push(deg.to_radians().tan() * world_x);
        }
    }
    patch.heights = heights;
    patch
}

/// 脚掌四角（网格局部空间，脚底面 `y = 0`），全部刚性绑在关节槽位 0。
fn sole_corners() -> Vec<Vertex> {
    let mut out = Vec::new();
    for &sx in &[-HALF_SPAN, HALF_SPAN] {
        for &sz in &[-HALF_WIDTH, HALF_WIDTH] {
            let mut v = Vertex::new([sx, 0.0, sz], [0.0, 1.0, 0.0], [0.0, 0.0]);
            v.joints = [0, 0, 0, 0];
            v.weights = [1.0, 0.0, 0.0, 0.0];
            out.push(v);
        }
    }
    out
}

fn read_with(joint: Mat4, terrain: Vec<TerrainPatch>) -> FootSoleReading {
    sole_reading_of(
        "test/skin",
        "foot_l",
        Mat4::IDENTITY,
        0.0,
        None,
        &[joint],
        &terrain,
        &sole_corners(),
    )
    .expect("四角都带权重，必有读数")
}

/// 判据的第一面：**它能在坏姿态上报出真实的埋深**。
///
/// 水平脚掌站在 30° 坡上（F09 落地后的实际观感：脚踝按脚底口径抬起来了，但脚掌仍恒为
/// 水平），坡面在脚尖处比脚底高出 `半跨 · tan30° ≈ 2.89cm`。旧判据看不到这一截，
/// 新判据必须报出来，且量级要对得上 —— 报得出「埋多少」才叫可证伪。
#[test]
fn flat_sole_on_slope_reports_real_penetration() {
    let deg = 30.0f32;
    let reading = read_with(Mat4::IDENTITY, vec![slope_terrain_deg(deg)]);
    let expect = HALF_SPAN * deg.to_radians().tan();
    assert_eq!(4, reading.vertices, "脚掌四角都该计入");
    assert!(
        (reading.penetration - expect).abs() < 1e-3,
        "水平脚掌在 {deg}° 坡上的埋深该 ≈ {expect:.4}m，实测 {:.4}m",
        reading.penetration
    );
    assert!(
        reading.is_violation(),
        "埋深 {:.4}m 超过阈值 {FOOT_SOLE_TOLERANCE}m 必须判违约",
        reading.penetration
    );
    // 水平脚掌的四个角等高，最低点 y 就是脚底面高度（这里取 0）；
    // 「埋」来自坡面在脚尖处比这个高度更高，即最低点坐标与埋深不是同一件事。
    assert!(
        (reading.sole_min_y - 0.0).abs() < 1e-4,
        "水平脚掌四角等高，最低点该在 0，实测 {:.4}m",
        reading.sole_min_y
    );
    assert!(
        (reading.ground_at_sole.unwrap_or(f32::NAN) + expect).abs() < 1e-3,
        "最低点（脚跟侧）正下方该是坡低端 -{expect:.4}m，实测 {:?}",
        reading.ground_at_sole
    );
    assert!(
        reading.worst.x > 0.0,
        "最深的顶点该在脚尖一侧，实测 x={:.4}",
        reading.worst.x
    );
}

/// 判据的第二面：**好姿态不许误报**。
///
/// 同一块 30° 坡，脚掌绕 z 轴旋转 30° 随坡贴合（这正是 F10 要做的事），
/// 四个角的埋深都必须落到阈值内 —— 否则判据只会一直红，等于没有判据。
#[test]
fn aligned_sole_on_slope_passes() {
    let deg = 30.0f32;
    let joint = Mat4::from_rotation_z(deg.to_radians());
    let reading = read_with(joint, vec![slope_terrain_deg(deg)]);
    assert!(
        reading.penetration.abs() < FOOT_SOLE_TOLERANCE,
        "脚掌随坡 {deg}° 旋转后埋深该在 ±{FOOT_SOLE_TOLERANCE}m 内，实测 {:.4}m",
        reading.penetration
    );
    assert!(
        !reading.is_violation(),
        "贴合姿态不得判违约（埋深 {:.4}m）",
        reading.penetration
    );
}

/// 悬空与埋入必须分得开：整体抬高 5cm 时埋深为负（记间隙），不写成「埋 0」。
#[test]
fn lifted_sole_counts_as_gap_not_penetration() {
    let flat = TerrainPatch::flat("flat", [-4.0, -4.0], [8.0, 8.0]);
    let reading = read_with(
        Mat4::from_translation(Vec3::new(0.0, 0.05, 0.0)),
        vec![flat],
    );
    assert!(
        (reading.penetration + 0.05).abs() < 1e-3,
        "悬空 5cm 该记埋深 -0.05m，实测 {:.4}m",
        reading.penetration
    );
    assert!(!reading.is_violation(), "悬空不是埋入");
    assert!(
        (reading.ground_at_sole.unwrap_or(f32::NAN) - 0.0).abs() < 1e-3,
        "平地上该采到地表 0"
    );
}

/// 没有地形覆盖时不能凭空判违约：`penetration` 记 0，`ground_at_sole` 为 `None`。
#[test]
fn no_terrain_is_not_a_violation() {
    let far = TerrainPatch::flat("far", [100.0, 100.0], [4.0, 4.0]);
    let reading = read_with(Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0)), vec![far]);
    assert!(
        reading.ground_at_sole.is_none(),
        "角色不在任何地表上，不该采到地面"
    );
    assert_eq!(0.0, reading.penetration, "无地表可比时埋深记 0");
    assert!(!reading.is_violation());
}
