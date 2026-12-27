//! 角色移动端口（M2 · B01）：把「走一步」拆成水平意图 + 竖直结算两次查询。
//!
//! P0.5a 起过滤/接触追踪实现拆到 [`character_trace`](super::character_trace)，
//! 这里保留公开类型与 [`CharacterPort`] 默认入口。

use glam::Vec3;

pub use super::character_trace::{ContactHit, MoveTrace, SettleTrace, MAX_CONTACTS};
use super::{Capsule, PhysicsQueryPort, QueryFilter};

/// 贴面余量：贴墙停下 / 抬升落回时故意留出的极小间隙。
///
/// 取值同时要满足两个约束：大到能让下一次查询不再判定「起点重叠」，
/// 小到肉眼与断言都当它不存在。改这个常量会直接移动相关单测的期望值。
pub(crate) const SKIN: f32 = 1e-3;

/// 一次角色移动意图。
///
/// 只带方向与跳：速度、重力、坡度的裁决全在角色控制器（`r3e-character`）里，
/// 端口层不做任何「这一步该不该走」的业务判断。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoveIntent {
    /// 期望移动方向：只取水平分量（`y` 一律忽略），零长度表示原地。
    pub wish_dir: Vec3,
    /// 本帧是否请求起跳（是否真能起跳由控制器按 `grounded` 裁决）。
    pub jump: bool,
    /// 本帧**外力产生的位移**（世界空间，米）：击退、风、载具拖带、传送补正。
    ///
    /// 语义是位移不是速度（方案 §18.5.3「外力叠加」）：上层按自己的衰减曲线算好
    /// 「这一帧该被推多远」，执行层只负责把它和脚本意图**矢量相加**后走同一套碰撞
    /// 与地形结算，因此外力撞墙会被裁剪、被地形贴合，不会变成第二条位置写入口。
    /// 竖直分量同样过竖直结算：向上的风会被顶棚挡住，向下的冲击会被地面接住。
    pub external: Vec3,
    /// 期望水平速率覆盖（D1）：`Some(v)` 有限且 `>= 0` 时用 `v * min(|wish|, 1)`；
    /// 缺省 / 非法回退旧行为 `move_speed * min(|wish|, 1)`。
    pub wish_speed: Option<f32>,
    /// 编译后的查询过滤条件（C19/C20）：默认 = `["default"]` + 空 filter。
    pub filter: QueryFilter,
}

/// 一次角色移动的结果。
///
/// `position` 是**胶囊中心**的新位置，不是脚底；脚底 = `position.y - (half_height + radius)`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveOutcome {
    /// 胶囊中心的新世界坐标。
    pub position: Vec3,
    /// 本帧结束后是否踩实。
    pub grounded: bool,
    /// 踩实时的表面法线；悬空为 `Vec3::ZERO`。
    pub ground_normal: Vec3,
    /// 水平移动是否被挡住（含「起点就重叠」的拒动）。
    pub blocked: bool,
    /// 本帧靠台阶抬升吃掉的高度差；没抬过为 `0.0`。
    pub step_up: f32,
    /// 本帧收集到的接触命中（最多 4 条，按发生顺序）。
    pub contacts: [ContactHit; MAX_CONTACTS],
    /// 有效接触条数（`0..=4`）。
    pub contact_count: u8,
    /// 过滤条件非缺省但端口不支持：调用方应报告 `filter_unsupported`。
    pub filter_unsupported: bool,
}

impl MoveOutcome {
    /// 原地不动：被拒绝 / 无输入时的统一返回值。
    pub fn idle(position: Vec3) -> Self {
        Self {
            position,
            grounded: false,
            ground_normal: Vec3::ZERO,
            blocked: false,
            step_up: 0.0,
            contacts: MoveTrace::EMPTY,
            contact_count: 0,
            filter_unsupported: false,
        }
    }
}

/// 角色移动端口：在 [`PhysicsQueryPort`] 之上补两条**移动**语义。
///
/// 与查询端口的分工：查询端口回答「这里能不能站」，本 trait 回答「这一步该走到哪」。
/// 两条都是带默认实现的纯函数，后端**零改动**即可用——这正是 B01 选「端口并列」
/// 而不是「塞进 [`PhysicsQueryPort`] 超 trait」的原因：超 trait 一改，
/// 三套后端与全部测试 mock 都要跟着实现，代价与收益不成比例。
///
/// 默认实现只依赖 [`CapsulePort::capsule_sweep`] / [`CapsulePort::capsule_overlap`]，
/// 因此 `Null` 后端天然「全都走不动」：既不 panic，也不假装成功。
pub trait CharacterPort: PhysicsQueryPort {
    /// 水平移动：先看脚下前方是不是坡，再直扫，被挡住再试一次台阶抬升，
    /// 都过不去就贴着障碍停下。
    ///
    /// 返回 `(新中心, 是否被挡, 台阶抬升量)`。
    /// * `dir` 的 `y` 分量被忽略；零长度方向直接返回原位置。
    /// * `distance <= 0` / 非有限：返回原位置（不是错误，是「这一帧没打算动」）。
    /// * `capsule` 退化（半径非正 / 坐标非有限）：返回原位置并标记被挡。
    /// * `min_up_dot`＝`cos(坡度上限)`：低于它的斜坡不许上行（原地不动并报 `blocked`）。
    fn move_horizontal(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        distance: f32,
        max_step: f32,
        min_up_dot: f32,
    ) -> (Vec3, bool, f32) {
        let traced = self.move_horizontal_traced(
            capsule,
            dir,
            distance,
            max_step,
            min_up_dot,
            &QueryFilter::default(),
        );
        (traced.position, traced.blocked, traced.step_up)
    }

    /// 带过滤条件与接触收集的水平移动（[`CharacterPort::move_horizontal`] 的扩展版）。
    fn move_horizontal_traced(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        distance: f32,
        max_step: f32,
        min_up_dot: f32,
        filter: &QueryFilter,
    ) -> MoveTrace {
        super::character_trace::move_horizontal_traced(
            self, capsule, dir, distance, max_step, min_up_dot, filter,
        )
    }

    /// 竖直结算：上升先顶上，下降先按本帧位移扫掠、再按 `snap` 吸附。
    ///
    /// 返回 `(新中心, 是否踩实, 表面法线)`。
    /// * `velocity_y > 0`：向上扫掠，撞到顶就贴住，并恒报「未踩实」。
    /// * 其余情况先按 `|velocity_y| * dt` 下落；没踩到地面再用 `snap` 向下补一次
    ///   （下楼梯 / 走下缓坡时不做这一步就会一格一格地弹）。
    fn settle_vertical(
        &self,
        capsule: &Capsule,
        velocity_y: f32,
        dt: f32,
        snap: f32,
    ) -> (Vec3, bool, Vec3) {
        let traced =
            self.settle_vertical_traced(capsule, velocity_y, dt, snap, &QueryFilter::default());
        (traced.position, traced.grounded, traced.normal)
    }

    /// 带过滤条件与接触收集的竖直结算（[`CharacterPort::settle_vertical`] 的扩展版）。
    fn settle_vertical_traced(
        &self,
        capsule: &Capsule,
        velocity_y: f32,
        dt: f32,
        snap: f32,
        filter: &QueryFilter,
    ) -> SettleTrace {
        super::character_trace::settle_vertical_traced(self, capsule, velocity_y, dt, snap, filter)
    }
}

/// 一切具备查询能力的端口都自动具备移动能力：后端无需为角色控制器多写一行。
///
/// `?Sized` 是有意加的：`&dyn PhysicsQueryPort` 也要能直接调这两条默认方法，
/// 否则控制器签名就得从 `&dyn` 改成泛型，`r3e-character` 会被单态化绑死。
impl<T: PhysicsQueryPort + ?Sized> CharacterPort for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{CapsulePort, CastRay, GroundPort, GroundSample, PortCaps, RaycastPort};

    /// 一个什么都没实现的端口：所有默认实现都必须返回空，不能凭空造结果。
    struct Bare;

    impl RaycastPort for Bare {}
    impl CapsulePort for Bare {}
    impl GroundPort for Bare {}

    impl PhysicsQueryPort for Bare {
        fn port_caps(&self) -> PortCaps {
            PortCaps::NONE
        }
    }

    #[test]
    fn cast_ray_normalizes_and_steps_along_dir() {
        let ray = CastRay::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 5.0), 10.0);
        // 非单位方向也要按世界距离推进
        assert!((ray.normalized_dir() - Vec3::Z).length() < 1e-6);
        assert!((ray.point_at(3.0) - Vec3::new(0.0, 1.0, 3.0)).length() < 1e-6);
    }

    #[test]
    fn cast_ray_flags_degenerate_inputs() {
        let zero_dir = CastRay::new(Vec3::ZERO, Vec3::ZERO, 5.0);
        assert!(zero_dir.is_degenerate(), "零方向应判退化");
        let zero_dist = CastRay::new(Vec3::ZERO, Vec3::Z, 0.0);
        assert!(zero_dist.is_degenerate(), "零距离应判退化");
        let negative = CastRay::new(Vec3::ZERO, Vec3::Z, -1.0);
        assert!(negative.is_degenerate(), "负距离应判退化");
        let nan = CastRay::new(Vec3::ZERO, Vec3::Z, f32::NAN);
        assert!(nan.is_degenerate(), "NaN 距离应判退化");
        let ok = CastRay::new(Vec3::ZERO, Vec3::Z, 1.0);
        assert!(!ok.is_degenerate());
    }

    #[test]
    fn capsule_reports_height_and_aabb() {
        let c = Capsule::new(Vec3::new(0.0, 2.0, 0.0), 0.6, 0.4);
        // 整体高度 = 2 * (半高 + 半径)
        assert!((c.height() - 2.0).abs() < 1e-6);
        let (min, max) = c.aabb();
        assert!((min - Vec3::new(-0.4, 1.0, -0.4)).length() < 1e-6);
        assert!((max - Vec3::new(0.4, 3.0, 0.4)).length() < 1e-6);
        assert!(!c.is_degenerate());
    }

    #[test]
    fn capsule_rejects_non_positive_radius_and_nan() {
        assert!(
            Capsule::new(Vec3::ZERO, 0.5, 0.0).is_degenerate(),
            "零半径无效"
        );
        assert!(
            Capsule::new(Vec3::ZERO, 0.5, -0.3).is_degenerate(),
            "负半径无效"
        );
        assert!(
            Capsule::new(Vec3::new(f32::NAN, 0.0, 0.0), 0.5, 0.4).is_degenerate(),
            "非有限中心无效"
        );
        assert!(
            Capsule::new(Vec3::ZERO, f32::INFINITY, 0.4).is_degenerate(),
            "非有限半高无效"
        );
    }

    #[test]
    fn ground_sample_flat_is_walkable_up_only() {
        let flat = GroundSample::flat(-2.5);
        assert!((flat.height + 2.5).abs() < 1e-6);
        assert_eq!(flat.normal, Vec3::Y);
        assert_eq!(flat.body, None);
        assert_eq!(flat.node, None);
        assert!(flat.is_walkable(0.5), "平地必须可站");
        let steep = GroundSample {
            height: 0.0,
            normal: Vec3::new(1.0, 0.0, 0.0),
            body: Some(7),
            node: None,
            surface_velocity: Vec3::ZERO,
        };
        assert!(!steep.is_walkable(0.5), "垂直面不可站");
    }

    #[test]
    fn port_caps_keys_are_stable() {
        assert_eq!(PortCaps::NONE.summary(), "none");
        assert!(PortCaps::NONE.is_empty());
        assert_eq!(
            PortCaps::FULL.summary(),
            "raycast,capsule,ground,collision_filter,sensors,penetration,channels"
        );
        assert!(!PortCaps::FULL.is_empty());
        assert!(PortCaps::FULL.has("capsule"));
        assert!(PortCaps::FULL.has("ground"));
        assert!(!PortCaps::NONE.has("raycast"), "未知/未申报的键必须 false");

        let partial = PortCaps {
            raycast: true,
            ..PortCaps::NONE
        };
        assert_eq!(partial.enabled_keys(), vec!["raycast"]);
        assert_eq!(partial.summary(), "raycast");
    }

    #[test]
    fn default_impls_pretend_nothing() {
        let bare = Bare;
        assert!(bare
            .cast_ray(&CastRay::new(Vec3::ZERO, Vec3::Z, 10.0))
            .is_none());
        assert!(bare
            .capsule_overlap(&Capsule::new(Vec3::ZERO, 0.5, 0.4))
            .is_empty());
        assert!(bare
            .capsule_sweep(&Capsule::new(Vec3::ZERO, 0.5, 0.4), Vec3::Y, 10.0)
            .is_none());
        assert!(bare.sample_ground(0.0, 0.0).is_none());
        assert_eq!(bare.port_caps(), PortCaps::NONE);
    }

    #[test]
    fn port_is_object_safe_and_injectable() {
        // 上层只拿 &dyn：这正是角色控制器 / 脚本注入的形态
        let bare = Bare;
        let ports: Vec<&dyn PhysicsQueryPort> = vec![&bare];
        for port in ports {
            assert_eq!(port.port_caps().summary(), "none");
            assert!(port.sample_ground(1.0, 1.0).is_none());
        }
    }
}
