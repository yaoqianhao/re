//! 两骨骼解析解、脚掌朝向与旋转 / 缩放辅助。

use glam::{Mat4, Quat, Vec3, Vec4};

/// 可达距离的夹紧余量（米）。
///
/// 不留余量时 `acos` 会在完全伸直处退化（`cos = 1` 的边缘抖动会让大腿方向跳变），
/// 且「脚正好落在 `L1 + L2`」这种整值在浮点下时而略超、时而不超，夹紧计数会抖。
pub const IK_REACH_EPS: f32 = 1e-4;

/// 判定父链「等比缩放」的相对阈值。
pub const IK_UNIFORM_SCALE_EPS: f32 = 1e-4;

/// 判定「一次求解改动了目标」的绝对阈值（米）。
pub const IK_CLAMP_EPS: f32 = 1e-6;

/// 判定「腿长为零 / 方向退化」的阈值（米）。
pub const IK_DEGENERATE_EPS: f32 = 1e-5;

/// 脚踝 pitch 校正的最大角度（弧度）：40°。
///
/// 限幅的理由是「宁可背一点也不要翻脚腕」：地表法线估计在块边界上会跳变，无限制地
/// 跟着法线转会让脚掌在接缝处瞬间翻到坡面角。
pub const IK_MAX_FOOT_PITCH: f32 = 0.698_131_7;

/// 判「这只脚已经离地」的余量（米）。
///
/// 脚踝高出「地表 + 脚掌厚度」超过它就按摆动相处理、不做 pitch 校正——半空中的脚
/// 也被扭平，走路会像踩空气。
pub const IK_FOOT_AIRBORNE_EPS: f32 = 0.02;

/// 一条腿的当前姿态（世界空间）。解算输入。
#[derive(Debug, Clone, Copy)]
pub struct LegPose {
    /// 髋（大腿根）世界位置。
    pub hip: Vec3,
    /// 膝世界位置。
    pub knee: Vec3,
    /// 脚踝世界位置。
    pub foot: Vec3,
    /// 髋的世界旋转（已归一化）。
    pub hip_rotation: Quat,
    /// 膝的世界旋转（已归一化）。
    pub knee_rotation: Quat,
    /// 髋的**父节点**世界旋转：把解出的世界旋转换回局部用。顶层取 [`Quat::IDENTITY`]。
    pub hip_parent_rotation: Quat,
}

impl LegPose {
    /// 三段位置与旋转都是有限值才算可用（NaN 会顺着 FK 传遍全身）。
    pub fn is_finite(&self) -> bool {
        is_finite(self.hip)
            && is_finite(self.knee)
            && is_finite(self.foot)
            && self.hip_rotation.is_finite()
            && self.knee_rotation.is_finite()
            && self.hip_parent_rotation.is_finite()
    }
}

/// 两骨骼解析解的输出：两个**局部**旋转 + 夹紧诊断。
#[derive(Debug, Clone, Copy)]
pub struct LegSolution {
    /// 髋的新局部旋转。
    pub hip_local_rotation: Quat,
    /// 膝的新局部旋转。
    pub knee_local_rotation: Quat,
    /// 是否因目标超出可达距离被夹紧。
    pub clamped: bool,
    /// 实际使用的可达距离（米）。
    pub reach: f32,
    /// 夹紧残差 `|实际目标 - 请求目标|`（米）；未夹紧时为 0。
    pub error: f32,
}

/// 两骨骼解析解：把 `pose` 这条腿的脚踝摆到 `target`。
///
/// 返回 `None` 表示这条腿不可能解（腿长为零、目标与髋重合、输入非有限），调用方按
/// `Degenerate` 计数后跳过——**绝不返回 NaN**。
pub fn solve_two_bone(pose: &LegPose, target: Vec3) -> Option<LegSolution> {
    if !pose.is_finite() || !is_finite(target) {
        return None;
    }
    let upper = pose.knee - pose.hip;
    let lower = pose.foot - pose.knee;
    let l1 = upper.length();
    let l2 = lower.length();
    if l1 <= IK_DEGENERATE_EPS || l2 <= IK_DEGENERATE_EPS {
        return None;
    }
    let to_target = target - pose.hip;
    let want = to_target.length();
    if want <= IK_DEGENERATE_EPS {
        return None;
    }
    let dir = to_target / want;

    // 夹紧到可达区间：上界留余量避开 acos 退化，下界避开「腿完全折叠」的奇异点
    let max_reach = (l1 + l2 - IK_REACH_EPS).max(IK_DEGENERATE_EPS);
    let min_reach = (l1 - l2).abs() + IK_REACH_EPS;
    let reach = want.clamp(min_reach.min(max_reach), max_reach);
    let clamped = (reach - want).abs() > IK_CLAMP_EPS;
    let solved_target = pose.hip + dir * reach;

    // 旋转平面：由「当前大腿方向 × 目标方向」给出；共线时取一个与目标垂直的轴，
    // 保证 knee 依然朝原方向弯（不翻转膝盖）。
    let upper_dir = upper / l1;
    let axis = {
        let raw = dir.cross(upper_dir);
        if raw.length() > IK_DEGENERATE_EPS {
            raw.normalize()
        } else {
            perpendicular(dir)
        }
    };
    // 余弦定理：大腿与「髋 → 目标」的夹角
    let cos_hip = ((l1 * l1 + reach * reach - l2 * l2) / (2.0 * l1 * reach)).clamp(-1.0, 1.0);
    let thigh_dir = Quat::from_axis_angle(axis, cos_hip.acos()) * dir;
    let hip_delta = rotation_from_to(upper_dir, thigh_dir);
    if !hip_delta.is_finite() {
        return None;
    }

    let hip_world = (hip_delta * pose.hip_rotation).normalize();
    let knee_new = pose.hip + thigh_dir * l1;

    // 小腿：髋部旋转已经带动了整条腿，只需再把它旋到「膝盖 → 目标」
    let lower_dir = lower / l2;
    let lower_after_hip = (hip_delta * lower_dir).normalize();
    let to_solved = solved_target - knee_new;
    let lower_dir_want = if to_solved.length() > IK_DEGENERATE_EPS {
        to_solved.normalize()
    } else {
        lower_after_hip
    };
    let knee_delta = rotation_from_to(lower_after_hip, lower_dir_want);

    let knee_world = (knee_delta * hip_delta * pose.knee_rotation).normalize();
    let hip_local = (pose.hip_parent_rotation.inverse() * hip_world).normalize();
    let knee_local = (hip_world.inverse() * knee_world).normalize();
    if !hip_world.is_finite() || !knee_world.is_finite() || !hip_local.is_finite() {
        return None;
    }
    if !knee_local.is_finite() {
        return None;
    }

    Some(LegSolution {
        hip_local_rotation: hip_local,
        knee_local_rotation: knee_local,
        clamped,
        reach,
        error: (solved_target - target).length(),
    })
}

/// 把「脚掌竖直朝上」摆到地表法线上的最小旋转，按 [`IK_MAX_FOOT_PITCH`] 限幅。
///
/// 返回的是**世界空间**的增量旋转。法线朝下 / 非有限 / 退化一律返回 [`Quat::IDENTITY`]。
pub fn foot_align_rotation(normal: Vec3) -> Quat {
    if !is_finite(normal) || normal.y <= 0.0 || normal.length() <= IK_DEGENERATE_EPS {
        return Quat::IDENTITY;
    }
    let rotation = rotation_from_to(Vec3::Y, normal);
    if !rotation.is_finite() {
        return Quat::IDENTITY;
    }
    let (axis, angle) = rotation.to_axis_angle();
    if angle <= IK_MAX_FOOT_PITCH {
        return rotation;
    }
    if !is_finite(axis) || axis.length() <= IK_DEGENERATE_EPS {
        return Quat::IDENTITY;
    }
    Quat::from_axis_angle(axis.normalize(), IK_MAX_FOOT_PITCH)
}

/// 脚掌「平贴地表」所需的脚踝局部旋转。
///
/// `bind_world` 是脚踝在绑定姿态下的世界旋转，`align` 是把世界 `+Y` 摆到地表法线上的
/// 增量。绑定姿态下鞋底平面水平，所以「绑定世界旋转整体左乘 align」给出的就是鞋底与
/// 坡面平行的**绝对**朝向；再换算回膝坐标系得到局部旋转。
///
/// 与「在动画朝向之上再叠一个 align」的区别：这里**覆盖**动画的脚掌 pitch，而不是叠加。
/// 走路动画蹬地相的脚掌本来就前倾 30° 以上，叠加坡面增量只会让脚尖继续插进地里。
///
/// 输入非有限时返回 `None`（调用方保持动画朝向），绝不返回 NaN。
pub fn foot_flat_local(bind_world: Quat, align: Quat, parent_world: Quat) -> Option<Quat> {
    if !bind_world.is_finite() || !align.is_finite() || !parent_world.is_finite() {
        return None;
    }
    let want_world = (align * bind_world).normalize();
    let want_local = (parent_world.inverse() * want_world).normalize();
    if !want_local.is_finite() {
        return None;
    }
    Some(want_local)
}

/// 按权重在旧局部旋转上混合目标旋转：`0` 原样返回（逐位不变），`1` 直接取目标。
pub fn blend_rotation(current: Quat, want: Quat, weight: f32) -> Quat {
    // 显式判 NaN：`weight` 来自资产，脏数据时宁可保留原姿态也不写进 NaN
    if weight.is_nan() || weight <= 0.0 {
        return current;
    }
    if weight >= 1.0 {
        want.normalize()
    } else {
        current.slerp(want, weight).normalize()
    }
}

/// 世界矩阵三轴的长度（缩放）。
pub fn world_scale(matrix: Mat4) -> Vec3 {
    Vec3::new(
        matrix.x_axis.truncate().length(),
        matrix.y_axis.truncate().length(),
        matrix.z_axis.truncate().length(),
    )
}

/// 世界矩阵是否等比缩放（三轴长度最大相对差不超过 [`IK_UNIFORM_SCALE_EPS`]）。
///
/// 非等比时局部 / 世界旋转之间带剪切，四元数换算不成立，IK 必须放弃。
pub fn is_uniform_scale(matrix: Mat4) -> bool {
    let scale = world_scale(matrix);
    if !is_finite(scale) || scale.min_element() <= IK_DEGENERATE_EPS {
        return false;
    }
    let max = scale.max_element();
    let min = scale.min_element();
    (max - min) / max <= IK_UNIFORM_SCALE_EPS
}

/// 从（等比缩放的）世界矩阵取旋转四元数，已归一化。
///
/// 不能直接交给 [`Quat::from_mat4`]：它要求正交矩阵，父链带缩放时（本资产根节点缩放
/// 0.1）提出来的四元数会整体失真。等比缩放只是把三个基轴乘了同一个因子，按轴长归一化
/// 即还原纯旋转。退化（零长轴 / 非有限值）返回单位四元数，避免把 NaN 带进求解。
pub fn quat_from_matrix(matrix: Mat4) -> Quat {
    let scale = world_scale(matrix);
    if !is_finite(scale) || scale.min_element() <= IK_DEGENERATE_EPS {
        return Quat::IDENTITY;
    }
    let orthogonal = Mat4::from_cols(
        matrix.x_axis / scale.x,
        matrix.y_axis / scale.y,
        matrix.z_axis / scale.z,
        Vec4::W,
    );
    Quat::from_mat4(&orthogonal).normalize()
}

fn rotation_from_to(from: Vec3, to: Vec3) -> Quat {
    let from = from.normalize_or_zero();
    let to = to.normalize_or_zero();
    if from.length_squared() <= 0.0 || to.length_squared() <= 0.0 {
        return Quat::IDENTITY;
    }
    Quat::from_rotation_arc(from, to)
}

fn perpendicular(v: Vec3) -> Vec3 {
    let seed = if v.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let out = v.cross(seed);
    if out.length() > IK_DEGENERATE_EPS {
        out.normalize()
    } else {
        Vec3::Y
    }
}

fn is_finite(v: Vec3) -> bool {
    v.is_finite()
}
