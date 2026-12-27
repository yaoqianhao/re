//! 脚部两骨骼 IK 独立模块（`M2 F04` 起的整套 IK 系统，从 `r3e-core` 抽出）。
//!
//! # 这是什么
//!
//! 大腿（髋）→ 小腿（膝）→ 脚踝的解析解及其配套：场景侧声明（`assets[].anim.ik`）、
//! 运行期状态与**总开关**、两骨骼解算、脚掌贴坡对齐、地面 / 静态支撑盒采样，以及
//! 「一帧一条腿」的整段求解 [`solve_leg_frame`]。
//!
//! # 边界（为什么能独立）
//!
//! 本 crate **不依赖任何引擎 crate**（只依赖 `glam` / `serde` / `schemars`）：场景遍历、
//! 节点矩阵与蒙皮绑定读取留在 `r3e-core::scene::anim_ik` 适配层，地形与碰撞体只经
//! [`HeightField`] / [`SupportBox`] 两个端口进入本模块。因此同一套解算可被无窗口测试、
//! 回放器或后续工具单独复用。
//!
//! # 开关
//!
//! 两层开关叠加成「是否真的跑」[`IkState::is_active`]：
//! * 声明级 [`IkDecl::enabled`]（场景 JSON `anim.ik.enabled`，缺省 `true`）；
//! * 运行期 [`IkState::set_enabled`]（脚本 `anim_ik_set_enabled`）。
//!
//! 关闭后 [`IkState::begin_frame`] 直接返回 `false`：不解算、不计数、不写姿态；适配层
//! 会把上一帧写回前的快照还原并清空（[`IkState::take_rests`]），动画回到原样。
//!
//! # 约定
//!
//! * 目标点是**脚底**：`y = 地表 + 脚掌厚度 / n.y + ground_offset`（`n.y` 封底 0.5）；
//! * 解算结果非有限一律拒绝，绝不写回 NaN；
//! * 目标超出可达距离夹到 `L1 + L2 - IK_REACH_EPS` 并计 `clamped`；
//! * 脚掌朝向在离地 `IK_FOOT_AIRBORNE_EPS` 内按 `contact` 软切换到与地表平行（覆盖
//!   动画 pitch，不是叠加）。

mod decl;
mod leg;
mod solve;
mod state;
mod support;

pub use decl::{
    sole_thickness, IkChainDecl, IkDecl, DEFAULT_IK_EXTRA_OFFSET, DEFAULT_IK_GROUND_OFFSET,
    DEFAULT_IK_WEIGHT, IK_SOLE_THICKNESS_MAX,
};
pub use leg::{solve_leg_frame, LegFrame, LegFrameOutcome, LegFrameSolved};
pub use solve::{
    blend_rotation, foot_align_rotation, foot_flat_local, is_uniform_scale, quat_from_matrix,
    solve_two_bone, world_scale, LegPose, LegSolution, IK_CLAMP_EPS, IK_DEGENERATE_EPS,
    IK_FOOT_AIRBORNE_EPS, IK_MAX_FOOT_PITCH, IK_REACH_EPS, IK_UNIFORM_SCALE_EPS,
};
pub use state::{ChainRest, IkSkip, IkState, IkStats, IK_FOOT_ERROR_LIMIT};
pub use support::{
    ground_height, ground_hit, ground_normal, HeightField, SupportBox, GROUND_NORMAL_STEP,
    IK_SUPPORT_CONTACT_TOL,
};

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::*;

    /// 声明缺省 `enabled = true` 且不落盘；显式关掉才输出键；往返逐字段相等。
    #[test]
    fn decl_enabled_defaults_true_and_only_off_serializes() {
        let on = IkDecl::new(vec![IkChainDecl::new("hip", "knee", "foot")]);
        assert!(on.enabled, "缺省开启");
        let json = serde_json::to_string(&on).expect("序列化");
        assert!(
            !json.contains("enabled"),
            "缺省 true 不输出 enabled 键：{json}"
        );

        let mut off = on.clone();
        off.enabled = false;
        let off_json = serde_json::to_string(&off).expect("序列化");
        assert!(
            off_json.contains("\"enabled\":false"),
            "关闭必须落盘：{off_json}"
        );
        let back: IkDecl = serde_json::from_str(&off_json).expect("反序列化");
        assert_eq!(back, off, "往返相等");

        // 旧场景只有 chains 键：解析后缺省开启
        let legacy: IkDecl =
            serde_json::from_str(r#"{"chains":[{"hip":"h","knee":"k","foot":"f"}]}"#)
                .expect("旧格式");
        assert!(legacy.enabled && legacy.chains.len() == 1);
    }

    /// 开关：声明关 / 运行期关都不算活跃；运行期可覆盖；待还原快照让阶段继续跑。
    #[test]
    fn state_switch_gates_begin_frame_and_keeps_rest_stage() {
        let mut off = IkDecl::new(vec![IkChainDecl::new("h", "k", "f")]);
        off.enabled = false;
        let mut st = IkState::default();
        st.set_decl(Some(off));
        assert!(!st.is_enabled(), "声明级关闭应同步到运行期开关");
        assert!(!st.begin_frame(), "关闭时不计帧");
        assert_eq!(0, st.frames());

        st.set_enabled(true);
        assert!(st.begin_frame(), "运行期覆盖后开始跑");
        assert_eq!(1, st.frames());

        // 有关节快照待还原：即便已关，适配层也要进阶段还原一次
        let rest = ChainRest {
            hip: (1, Quat::IDENTITY),
            knee: (2, Quat::IDENTITY),
            foot: (3, Quat::IDENTITY),
        };
        st.set_rest(0, Some(rest));
        st.set_enabled(false);
        assert!(!st.is_active());
        assert!(st.needs_stage(), "还有快照要还原");
        assert_eq!(1, st.take_rests().len());
        assert!(!st.needs_stage(), "快照取走后不再进阶段");
    }

    /// 腿帧求解：平地目标 = 地表 + 脚掌厚度 / n.y + 偏移；权重 0 原样返回当前旋转。
    #[test]
    fn leg_frame_solves_flat_target_and_respects_zero_weight() {
        let hip = Vec3::new(0.0, 0.9, 0.0);
        let knee = Vec3::new(0.0, 0.45, 0.0);
        let foot = Vec3::new(0.0, 0.02, 0.0);
        let pose = LegPose {
            hip,
            knee,
            foot,
            hip_rotation: Quat::IDENTITY,
            knee_rotation: Quat::IDENTITY,
            hip_parent_rotation: Quat::IDENTITY,
        };
        let current = [Quat::IDENTITY; 3];
        let frame = LegFrame {
            pose,
            current,
            ground: 0.0,
            normal: Vec3::Y,
            sole: 0.1,
            ground_offset: 0.05,
            weight: 1.0,
            bind_world: None,
        };
        let LegFrameOutcome::Solved(solved) = solve_leg_frame(&frame) else {
            panic!("可达目标应解出");
        };
        assert!(solved.hip_local.is_finite() && solved.knee_local.is_finite());
        // 目标点 y = 地表 0 + 脚掌厚度 0.1 + 偏移 0.05 = 0.15；髋在 0.9 → 可达距离 0.75
        let target = Vec3::new(foot.x, 0.15, foot.z);
        assert!((solved.reach - (hip - target).length()).abs() < 1e-3);
        assert!(solved.error < 1e-5 && !solved.clamped, "可达目标不应夹紧");

        // 权重 0：解算照跑，但三个旋转逐位等于当前值
        let zero = LegFrame {
            weight: 0.0,
            ..frame
        };
        let LegFrameOutcome::Solved(z) = solve_leg_frame(&zero) else {
            panic!("权重 0 仍应解出");
        };
        assert_eq!(z.hip_local, current[0]);
        assert_eq!(z.knee_local, current[1]);
        assert_eq!(z.foot_local, current[2]);
    }

    /// 地面支撑采样：地形高度与支撑盒顶取更高者；高于脚底的盒是障碍物不算支撑。
    #[test]
    fn ground_hit_takes_higher_support_and_ignores_box_above_foot() {
        struct Flat(f32);
        impl HeightField for Flat {
            fn height_at(&self, _x: f32, _z: f32) -> Option<f32> {
                Some(self.0)
            }
        }
        struct Box3(Vec3, Vec3);
        impl SupportBox for Box3 {
            fn support_bounds(&self) -> Option<(Vec3, Vec3)> {
                Some((self.0, self.1))
            }
        }
        let terrain = [Flat(0.1)];
        let low = Box3(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.5, 1.0));
        let high = Box3(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0));
        let (h, n) = ground_hit(&terrain, &[low], 0.0, 0.0, 0.8).expect("低盒可踩");
        assert!((h - 0.5).abs() < 1e-6, "盒顶高于地形时取盒顶");
        assert_eq!(n, Vec3::Y, "盒顶法线朝上");
        let (h, _) = ground_hit(&terrain, &[high], 0.0, 0.0, 0.8).expect("地形兜底");
        assert!((h - 0.1).abs() < 1e-6, "高于脚底的盒不算支撑，退回地形");
        assert!(ground_hit::<Flat, Box3>(&[], &[], 0.0, 0.0, 0.8).is_none());
    }
}
