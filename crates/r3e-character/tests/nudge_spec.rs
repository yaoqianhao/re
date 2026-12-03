//! §19 F08：`nudge`（脚本位移的执行层入口）的判据。
//!
//! `nudge` 与 `step` 共用水平扫掠与竖直结算，但刻意关掉三件事：不跨台阶、不吸附、
//! 不碰竖直速度。这四条用例就是那三处「关掉」各自的守门人 —— 任意一处被放开，
//! 症状都会以「脚本挪完角色莫名抬高 / 莫名下沉 / 莫名继续掉」的形式出现，而调用点
//! 完全看不出来，所以必须钉在执行层。
//!
//! 用解析世界（[`common::World`]）而不是真后端：这里的判据是几何恒等式
//! （撞墙停在 `墙面 - 半径`、下沉停在 `地面`），能算到 1e-3，也不必为后端接触容差
//! 漂移留余量。真后端的「能不能站住」由 `step_spec` / `ground_spec` 另外守着。

mod common;

use common::*;
use glam::Vec3;
use r3e_character::CharacterRuntime;
use r3e_core::host::CharacterHost;
use r3e_core::{CharacterSpec, Node};

/// 单帧步长（秒）：能力面全是 f64 口径，与 `FIXED_DT` 同值。
const DT: f64 = 1.0 / 60.0;

/// 角色默认胶囊半径（米）：撞墙落点按它算。
fn radius() -> f32 {
    // 走 `CharacterSpec` 的默认值而不是硬编码数字：宿主侧 `SKIN_RATIO` 只收缩
    // **查询**半径，落点仍是碰撞半径口径。
    CharacterSpec::new().radius
}

/// 造一个带控制器配置的节点。
fn hero(pos: Vec3) -> Node {
    let mut n = Node::new(1, "hero");
    n.character = Some(CharacterSpec::new());
    n.transform.position = pos;
    n
}

/// 起点站平地、面朝 +X 前方 `wall_x` 处有一堵墙（顶面 3 米，足够高）。
fn with_wall(wall_x: f32) -> World {
    World::flat(0.0).with(Box3::slab(wall_x + 1.0, 0.0, 1.0, 2.0, 3.0))
}

#[test]
fn 撞墙时停在贴面而不是穿过去() {
    let wall_x = 1.0;
    let rt = CharacterRuntime::new(std::rc::Rc::new(with_wall(wall_x)));
    let node = hero(Vec3::ZERO);
    assert!(rt.bind(&node));

    let st = rt
        .nudge("hero", [5.0, 0.0, 0.0], DT)
        .expect("控制器已建立");

    // 贴面的「留白」等于胶囊**查询**半径：宿主配置把它按皮肤比例（10%）收缩过，
    // 所以落点比「墙面 - 碰撞半径」再贴进约 3 厘米。判据按区间写，不去钉那个比例 ——
    // 皮肤比例是可调参数，钉死了以后调参就会莫名其妙红。
    let gap = wall_x - st.position[0] as f32;
    assert!(
        gap <= radius() + 1e-2,
        "不能穿进墙面：留白 {gap} 已小于碰撞半径 {}",
        radius()
    );
    assert!(
        gap >= radius() * 0.85,
        "应当贴到墙面附近，实际留白 {gap}（墙面 x={wall_x}，落点 {}）",
        st.position[0]
    );
    assert!(st.blocked, "撞墙必须如实回 blocked，否则脚本侧无从发现");
    // 统计口径：nudge 不计 steps（不是一帧物理推进），但 blocked 要记账。
    let stats = rt.stats();
    assert_eq!(stats.steps, 0, "nudge 不是物理步进，不该计入 steps");
    assert_eq!(stats.blocked, 1, "被挡必须计入 blocked");
}

#[test]
fn 超长位移分段推进且不被八米截断() {
    // 平地无遮挡：20 米一次挪到位。若实现走了 `external` 的那条 8 米截断，
    // 这里会停在 8 米附近——这正是本用例要拦的「静默少挪」。
    let rt = CharacterRuntime::new(std::rc::Rc::new(World::flat(0.0)));
    let node = hero(Vec3::ZERO);
    assert!(rt.bind(&node));

    let st = rt
        .nudge("hero", [20.0, 0.0, 0.0], DT)
        .expect("控制器已建立");
    assert!(
        (st.position[0] as f32 - 20.0).abs() < 1e-2,
        "20 米位移应当完整落地，实际 {}",
        st.position[0]
    );
}

#[test]
fn 下沉被地形接住且不吸附() {
    let rt = CharacterRuntime::new(std::rc::Rc::new(World::flat(0.0)));
    let node = hero(Vec3::new(0.0, 3.0, 0.0));
    assert!(rt.bind(&node));

    // 1 米下沉：还在空中，既不该被吸附到地面（snap=0），也不该被判成落地。
    let st = rt
        .nudge("hero", [0.0, -1.0, 0.0], DT)
        .expect("控制器已建立");
    assert!(
        (st.position[1] as f32 - 2.0).abs() < 1e-2,
        "空中下沉 1 米应落在 y=2，实际 {}",
        st.position[1]
    );
    assert!(!st.grounded, "离地 2 米不该被判成踩实");

    // 5 米下沉：地面把角色接住，脚底停在 y=0，不许穿到地下。
    let st = rt
        .nudge("hero", [0.0, -5.0, 0.0], DT)
        .expect("控制器已建立");
    assert!(
        st.position[1].abs() < 1e-2,
        "下沉应被地面接在 y=0，实际 {}",
        st.position[1]
    );
    assert!(st.grounded, "落到地面后 grounded 应为真");
    assert_eq!(
        st.vertical_speed, 0.0,
        "nudge 不碰竖直速度：给脚本用的位移不该顺带改变「还往下掉多少」"
    );
}

#[test]
fn 非法位移与未注册角色都不产生副作用() {
    let rt = CharacterRuntime::new(std::rc::Rc::new(World::flat(0.0)));
    let node = hero(Vec3::ZERO);
    assert!(rt.bind(&node));

    let before = rt.state("hero").expect("已 bind").position;

    // 未注册的角色名：回 None，不偷偷建控制器。
    assert!(rt.nudge("nobody", [1.0, 0.0, 0.0], DT).is_none());

    // NaN 位移：整段丢弃，位置必须原样保留 —— 一帧 NaN 会把脚底坐标永久污染，
    // 之后所有胶囊查询都回「不可站」，症状离调用点很远。
    let st = rt
        .nudge("hero", [f64::NAN, f64::NAN, f64::NAN], DT)
        .expect("控制器已建立");
    assert_eq!(st.position, before, "非有限位移不该改动任何坐标");
    assert!(
        st.position.iter().all(|v| v.is_finite()),
        "坐标被污染成非有限值：{:?}",
        st.position
    );

    // dt 非法（0 / 负 / NaN）时按定步长兜底，而不是原地不动或炸掉。
    let st = rt
        .nudge("hero", [0.5, 0.0, 0.0], f64::NAN)
        .expect("控制器已建立");
    assert!(
        (st.position[0] as f32 - 0.5).abs() < 1e-2,
        "dt 非法时应按 FIXED_DT 兜底推进，实际 {}",
        st.position[0]
    );
}
