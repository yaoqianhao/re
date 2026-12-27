//! 一帧一条腿的整段求解：目标高度 → 两骨骼解 → 权重混合 → 脚掌贴地朝向。

use glam::{Quat, Vec3};

use crate::solve::{
    blend_rotation, foot_align_rotation, foot_flat_local, solve_two_bone, LegPose,
    IK_FOOT_AIRBORNE_EPS,
};

/// 一条腿链在一帧内的全部求解输入（宿主从场景 / 骨架取样后填入）。
#[derive(Debug, Clone, Copy)]
pub struct LegFrame {
    /// 髋 / 膝 / 脚踝的世界位置与世界旋转。
    pub pose: LegPose,
    /// 当前局部旋转 `[髋, 膝, 脚踝]`：权重混合的起点（也是「IK 前」的姿态）。
    pub current: [Quat; 3],
    /// 脚踝 `(x, z)` 处地表高度（米）。
    pub ground: f32,
    /// 地表法线（世界空间，盒顶支撑为 `+Y`）。
    pub normal: Vec3,
    /// 脚掌厚度（米，由绑定姿态实测或兜底常量）。
    pub sole: f32,
    /// 声明方在脚底之外再抬 / 压的量（米）。
    pub ground_offset: f32,
    /// 混合权重（0..=1）。
    pub weight: f32,
    /// 脚踝绑定姿态世界旋转（脚掌摆平基准）；没有蒙皮绑定时 `None`（保持动画朝向）。
    pub bind_world: Option<Quat>,
}

/// 一条腿一帧的求解结果。
#[derive(Debug, Clone, Copy)]
pub enum LegFrameOutcome {
    /// 腿长为零 / 目标与髋重合 / 输入非有限：跳过该腿。
    Degenerate,
    /// 解算或混合产出非有限值：拒绝写回（不污染节点）。
    Rejected,
    /// 解算成功（可能被夹紧）。
    Solved(LegFrameSolved),
}

/// 解算成功时的输出：三个局部旋转 + 诊断。
#[derive(Debug, Clone, Copy)]
pub struct LegFrameSolved {
    /// 混合后的髋局部旋转。
    pub hip_local: Quat,
    /// 混合后的膝局部旋转。
    pub knee_local: Quat,
    /// 混合后的脚踝局部旋转。
    pub foot_local: Quat,
    /// 是否因目标超出可达距离被夹紧。
    pub clamped: bool,
    /// 实际使用的可达距离（米）。
    pub reach: f32,
    /// 夹紧残差（米）。
    pub error: f32,
    /// 本次使用的脚掌厚度（米）。
    pub sole: f32,
}

/// 求解一条腿这一帧的姿态。
///
/// 目标点取**脚底**：`y = ground + sole / n.y + ground_offset`，`x` / `z` 沿用脚踝世界
/// 位置；`n.y` 封底 0.5 防止陡坡 / 脏法线把踝抬到离谱高度。脚掌朝向在离地
/// [`IK_FOOT_AIRBORNE_EPS`] 内按 `contact` 软切换为与地表平行（覆盖动画 pitch），
/// 抬脚时保持动画朝向。
pub fn solve_leg_frame(frame: &LegFrame) -> LegFrameOutcome {
    let lift = 1.0 / frame.normal.y.max(0.5);
    let target = Vec3::new(
        frame.pose.foot.x,
        frame.ground + frame.sole * lift + frame.ground_offset,
        frame.pose.foot.z,
    );
    let Some(solution) = solve_two_bone(&frame.pose, target) else {
        return LegFrameOutcome::Degenerate;
    };
    let hip_local = blend_rotation(frame.current[0], solution.hip_local_rotation, frame.weight);
    let knee_local = blend_rotation(frame.current[1], solution.knee_local_rotation, frame.weight);
    // 脚掌朝向：接地时把鞋底摆成与地表平行，脚踝高出目标超过余量就是在抬脚，
    // 按 `contact` 在余量内软切换，避免支撑相 → 摆动相瞬间瞬跳。
    let contact = (1.0 - (frame.pose.foot.y - target.y) / IK_FOOT_AIRBORNE_EPS).clamp(0.0, 1.0);
    let foot_local = match frame.bind_world {
        Some(bind) if frame.weight * contact > 0.0 => {
            let knee_world = frame.pose.hip_parent_rotation * hip_local * knee_local;
            foot_flat_local(bind, foot_align_rotation(frame.normal), knee_world)
                .map(|want| blend_rotation(frame.current[2], want, frame.weight * contact))
                .unwrap_or(frame.current[2])
        }
        _ => frame.current[2],
    };
    // 非有限值绝不写回（混合权重与上层数据都可能带进 NaN）
    if !hip_local.is_finite() || !knee_local.is_finite() || !foot_local.is_finite() {
        return LegFrameOutcome::Rejected;
    }
    LegFrameOutcome::Solved(LegFrameSolved {
        hip_local,
        knee_local,
        foot_local,
        clamped: solution.clamped,
        reach: solution.reach,
        error: solution.error,
        sole: frame.sole,
    })
}
