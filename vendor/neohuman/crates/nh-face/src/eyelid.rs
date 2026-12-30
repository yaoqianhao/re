//! 眼皮类型程序化整形（单眼皮 / 双眼皮 / 内双 / 多层眼皮 / 肿泡眼）。
//!
//! 现有 `face_lid_upper_*` 骨只能整体抬/压上睑缘，做出「眼裂开合」与「上睑弧度」，
//! 无法表达上睑皮肤的局部褶沟、褶皱条数或眶隔脂肪鼓起；女基座的 Tifa 资产虽有
//! `shape_double_eyelid` 等 morph，但预览里眼部形态键统一清零（改由骨骼链驱动），
//! 男基座更是没有 morph 目标。因此这里与 `canthus.rs` 同口径：直接对蒙皮后的
//! 眼睑区域顶点做程序化位移，男女基座与导出产物共用同一套剖面。
//!
//! 坐标：以每侧眼眶实测框（`CanthusSide`）的 `center / outward / up / forward /
//! half_w / half_h` 建立归一化眼裂坐标：
//! - `u = (p-center)·outward / half_w`，内→外 -1..1；
//! - `v = (p-center)·up / half_h`，下→上 -1..1；眼裂上缘弧线 `arc = sqrt(1-u²)`，
//!   `t = v - arc` 即「在睑缘上方多远」（以 half_h 为单位）：t=0 是上睑缘，
//!   t≈0.25–0.45 是重睑线/睑板前区域，t>0.5 是眶部上睑皮肤。
//! 位移只沿 `forward`（凹/凸）和 `up`（轻微遮瞳/提睑）两向，左右对称由 `u` 的
//! 偶函数保证；眼球不在 `allowed` 里，不会改到眼球。

use glam::Vec3;

use crate::canthus::CanthusSide;

/// 上睑可修饰带（相对上睑缘，以 half_h 为单位）：
/// t=0 在上睑缘（睫毛根部/眼裂上边界），只向上覆盖到 t≈0.60（上睑睑板前皮肤），
/// 不碰到眶部/眉骨/眉弓。各类型的褶沟都落在这条上睑带内。
pub const UPPER_LID_BAND: (f32, f32) = (-0.10, 0.60);

fn gauss(x: f32, center: f32, sigma: f32) -> f32 {
    let z = (x - center) / sigma.max(1e-4);
    (-0.5 * z * z).exp()
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 未变换的几何轴版本：预览（已有 pose 变换后的 `CanthusSide`）与导出
/// （`nh_io::eyelid` 从 GLB 重新量出的世界轴 `up=+Y, forward=+Z`）共用。
///
/// `choice`：0=自然（不动），1=单眼皮，2=双眼皮，3=内双，4=多层眼皮，5=肿泡眼。
pub fn eyelid_offset_axes(
    center: Vec3,
    outward: Vec3,
    up: Vec3,
    forward: Vec3,
    half_w: f32,
    half_h: f32,
    position: Vec3,
    choice: usize,
) -> Vec3 {
    if choice == 0 || choice > 5 {
        return Vec3::ZERO;
    }
    if half_w <= 1e-4 || half_h <= 1e-4 {
        return Vec3::ZERO;
    }
    let delta = position - center;
    let u = delta.dot(outward) / half_w;
    let v = delta.dot(up) / half_h;
    // 前后向深度闸门：只处理睑缘附近的脸前皮肤，排除后脑勺/耳后/眼窝深处。
    let w = delta.dot(forward);
    if !(-0.025..=0.035).contains(&w) {
        return Vec3::ZERO;
    }
    if !(-1.02..=1.02).contains(&u) || v < -1.4 || v > 1.8 {
        return Vec3::ZERO;
    }
    let arc = (1.0 - u * u).max(0.0).sqrt();
    // 横向包络：睑缘中段最明显，内外眼角收为 0，避免把眼角/鼻梁/眉弓带进去。
    let lat = (1.0 - (u / 1.06).powi(2)).clamp(0.0, 1.0).powf(0.55);
    if lat <= 1e-4 {
        return Vec3::ZERO;
    }
    let t = v - arc;
    // 只修饰上睑本身：超出上睑带（眶部/眉弓/额头）全部归零。
    if !(UPPER_LID_BAND.0..=UPPER_LID_BAND.1).contains(&t) {
        return Vec3::ZERO;
    }
    let mut dw = 0.0f32; // 沿 forward，正=向前凸，负=向后凹
    let mut dv = 0.0f32; // 沿 up，负=略压上睑缘（更遮瞳）
    let mut below = 0.0f32; // 下睑轻浮肿（不乘上睑包络）

    match choice {
        // 单眼皮：上睑平顺鼓起、抹平重睑，上睑缘微压形成遮瞳。
        1 => {
            dw += lat * (0.0020 * gauss(t, 0.14, 0.16));
            dv += -0.0012 * lat * gauss(t, 0.00, 0.07);
        }
        // 双眼皮：褶沟落在上睑睑板前（紧邻上睑缘上方），沟上浅褶皱脊。
        2 => {
            dw += lat
                * (-0.0040 * gauss(t, 0.12, 0.075)
                    + 0.0012 * gauss(t, 0.26, 0.09)
                    + 0.0003 * gauss(t, 0.025, 0.05));
            dv += 0.00025 * lat * gauss(t, 0.10, 0.07);
        }
        // 内双：褶沟贴近上睑缘，内眼角侧压住、外半侧才明显。
        3 => {
            let outer = 0.15 + 0.85 * smoothstep(-0.45, 0.55, u);
            dw += lat
                * (-0.0036 * outer * gauss(t, 0.07, 0.07)
                    + 0.0008 * outer * gauss(t, 0.20, 0.09)
                    + 0.0006 * (1.0 - outer) * gauss(t, 0.15, 0.14));
            dv += -0.0010 * lat * (1.0 - outer) * gauss(t, 0.00, 0.07);
        }
        // 多层眼皮：上睑内三条平行浅沟，沟间只留很轻的起伏避免形成叠条。
        4 => {
            dw += lat
                * (-0.0029 * gauss(t, 0.05, 0.06)
                    - 0.0024 * gauss(t, 0.17, 0.065)
                    - 0.0017 * gauss(t, 0.30, 0.07)
                    + 0.0004 * gauss(t, 0.11, 0.055)
                    + 0.0004 * gauss(t, 0.235, 0.055));
        }
        // 肿泡眼：上睑睑板前整体饱满前凸 + 上睑缘下压，下睑轻浮肿。
        5 => {
            dw += lat * (0.0038 * gauss(t, 0.18, 0.17));
            dv += -0.0015 * lat * gauss(t, 0.00, 0.08);
            if v < 0.0 {
                let lower_t = -v - arc;
                if (0.0..=0.35).contains(&lower_t) {
                    below += 0.0014 * lat * gauss(lower_t, 0.12, 0.11);
                }
            }
        }
        _ => {}
    }

    // 上睑带两端平滑收为 0，避免硬截断在法线偏置里产生额外横线。
    let env = smoothstep(UPPER_LID_BAND.0, UPPER_LID_BAND.0 + 0.12, t)
        * (1.0 - smoothstep(0.42, UPPER_LID_BAND.1, t));
    let dw = dw * env + below;
    let dv = dv * env;

    let out_forward = forward.try_normalize().unwrap_or(Vec3::Z);
    let out_up = up.try_normalize().unwrap_or(Vec3::Y);
    out_forward * dw + out_up * dv
}

/// 用一侧已变换到姿态空间的眼眶框计算眼皮位移。
pub fn eyelid_offset_side(side: &CanthusSide, position: Vec3, choice: usize) -> Vec3 {
    eyelid_offset_axes(
        side.center,
        side.outward,
        side.up,
        side.forward,
        side.half_w,
        side.half_h,
        position,
        choice,
    )
}

/// 两侧叠加（左右眼框在空间上不重叠，直接求和）。
pub fn eyelid_offset_sides(sides: &[CanthusSide; 2], position: Vec3, choice: usize) -> Vec3 {
    eyelid_offset_side(&sides[0], position, choice)
        + eyelid_offset_side(&sides[1], position, choice)
}

/// 由同一位移场的局部梯度反推的「解析法线偏置」：对低模脸（男基座脸皮只有
/// 一千多顶点，直接搬顶点会拉出大三角面），不重算网格法线，而是在顶点上叠加
/// 平滑的受光偏转，让褶沟/鼓起在粗网格上也有连续阴影。
pub fn eyelid_normal_bias_side(
    side: &CanthusSide,
    position: Vec3,
    choice: usize,
    strength: f32,
) -> Vec3 {
    if choice == 0 || choice > 5 {
        return Vec3::ZERO;
    }
    let ex = (side.half_w * 0.035).max(1e-5);
    let ey = (side.half_h * 0.035).max(1e-5);
    let fx = |p: Vec3| eyelid_offset_side(side, p, choice).dot(side.forward);
    let slope_x =
        (fx(position + side.outward * ex) - fx(position - side.outward * ex)) / (2.0 * ex);
    let slope_y = (fx(position + side.up * ey) - fx(position - side.up * ey)) / (2.0 * ey);
    let mut bias = -(side.outward * slope_x + side.up * slope_y) * strength;
    let len = bias.length();
    if len > 1.6 {
        bias *= 1.6 / len;
    }
    bias
}

pub fn eyelid_normal_bias_sides(
    sides: &[CanthusSide; 2],
    position: Vec3,
    choice: usize,
    strength: f32,
) -> Vec3 {
    eyelid_normal_bias_side(&sides[0], position, choice, strength)
        + eyelid_normal_bias_side(&sides[1], position, choice, strength)
}

/// 顶点是否落在上/下睑可变形带内（相对某个眼眶框），给测试与调试用。
pub fn in_upper_band(side: &CanthusSide, position: Vec3) -> bool {
    let delta = position - side.center;
    let u = delta.dot(side.outward) / side.half_w.max(1e-4);
    let v = delta.dot(side.up) / side.half_h.max(1e-4);
    let arc = (1.0 - u * u).max(0.0).sqrt();
    u.abs() < 1.0 && (v - arc) > 0.0 && (v - arc) < 1.2
}

/// 把每个类型的峰值位移 / 峰值凹深汇总成一条调参摘要（测试/验收用）。
pub fn probe_profile(choice: usize) -> (f32, f32) {
    let side = CanthusSide {
        eye_bone: 0,
        center: Vec3::ZERO,
        outward: Vec3::X,
        up: Vec3::Y,
        forward: Vec3::Z,
        half_w: 0.014,
        half_h: 0.009,
    };
    let mut peak_out = 0.0f32;
    let mut peak_in = 0.0f32;
    for iu in (-20..=20).rev() {
        let u = iu as f32 / 20.0 * 1.0;
        let arc = (1.0 - u * u).max(0.0).sqrt();
        for it in 0..=120 {
            let t = it as f32 / 100.0;
            let v = arc + t;
            let p = side.outward * (u * side.half_w) + side.up * (v * side.half_h);
            let dw = eyelid_offset_side(&side, p, choice).dot(side.forward);
            if dw > peak_out {
                peak_out = dw;
            }
            if dw < peak_in {
                peak_in = dw;
            }
        }
    }
    (peak_out, peak_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side() -> CanthusSide {
        CanthusSide {
            eye_bone: 0,
            center: Vec3::new(0.03, 1.70, 0.08),
            outward: Vec3::X,
            up: Vec3::Y,
            forward: Vec3::Z,
            half_w: 0.014,
            half_h: 0.009,
        }
    }

    #[test]
    fn all_five_types_produce_distinct_visible_fields() {
        let s = side();
        let sample_above_lid = s.center + s.up * (s.half_h * 1.42);
        let natural = eyelid_offset_side(&s, sample_above_lid, 0);
        assert_eq!(natural, Vec3::ZERO, "自然档不应位移");
        let mut peaks = Vec::new();
        for choice in 1..=5 {
            let (out, inn) = probe_profile(choice);
            assert!(
                out > 0.0004 || inn < -0.0005,
                "类型 {choice} 场强过弱：凸 {out:.4} 凹 {inn:.4}"
            );
            assert!(
                out < 0.008 && inn > -0.008,
                "类型 {choice} 位移过冲：{out:.4}/{inn:.4}"
            );
            peaks.push((choice, out, inn));
        }
        // 双眼皮/多层必须有明显内陷沟（duck bill 折痕），单眼皮/肿泡以整体前凸为主。
        let double = peaks.iter().find(|(c, ..)| *c == 2).copied().unwrap();
        let multiple = peaks.iter().find(|(c, ..)| *c == 4).copied().unwrap();
        let monolid = peaks.iter().find(|(c, ..)| *c == 1).copied().unwrap();
        let puffy = peaks.iter().find(|(c, ..)| *c == 5).copied().unwrap();
        assert!(double.2 < -0.0030, "双眼皮需清晰凹沟，实际 {:.4}", double.2);
        assert!(
            multiple.2 < -0.0025,
            "多层眼皮需凹沟，实际 {:.4}",
            multiple.2
        );
        assert!(puffy.1 > 0.0035, "肿泡眼需整体前凸，实际 {:.4}", puffy.1);
        assert!(
            monolid.1 > 0.0015,
            "单眼皮需抹平前凸，实际 {:.4}",
            monolid.1
        );
    }

    #[test]
    fn field_is_symmetric_and_decays_outside_eye() {
        let s = side();
        let t = 0.07;
        let arc = (1.0f32 - 0.25 * 0.25).sqrt();
        let left = s.center + s.outward * (-0.25 * s.half_w) + s.up * ((arc + t) * s.half_h);
        let right = s.center + s.outward * (0.25 * s.half_w) + s.up * ((arc + t) * s.half_h);
        // 内双刻意偏外半侧，不参与同眼 u↔-u 对称检查；其余类型左右对称。
        for choice in [1usize, 2, 4, 5] {
            let a = eyelid_offset_side(&s, left, choice);
            let b = eyelid_offset_side(&s, right, choice);
            assert!(
                (a.z - b.z).abs() < 1e-5,
                "{choice} 左右不对称：{} vs {}",
                a.z,
                b.z
            );
        }
        // 内双：外半侧褶皱明显强于内侧。
        let inner = eyelid_offset_side(&s, left, 3).dot(s.forward);
        let outer = eyelid_offset_side(&s, right, 3).dot(s.forward);
        assert!(
            outer < inner - 0.0005,
            "内双应外强内弱：内 {inner} / 外 {outer}"
        );
        // 远离眼睛（脸颊/额头）不应被带动。
        let cheek = s.center - s.up * (s.half_h * 2.5);
        for choice in 1..=5 {
            assert_eq!(
                eyelid_offset_side(&s, cheek, choice),
                Vec3::ZERO,
                "类型 {choice} 带到了脸颊"
            );
        }
        let brow = s.center + s.up * (s.half_h * 3.2);
        for choice in 1..=5 {
            assert_eq!(
                eyelid_offset_side(&s, brow, choice),
                Vec3::ZERO,
                "类型 {choice} 带到了眉弓"
            );
        }
        // 只压上睑，不碰眼球中心/下睑深处。
        let eyeball = s.center + s.forward * 0.004;
        assert!(eyelid_offset_side(&s, eyeball, 2).length() < 1e-5);
    }
}
