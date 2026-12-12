//! M2-F06 可玩性回归 4：角色在 `anim_terrain` 试验场里的行走三条判据（headless）。
//!
//! 口径来自 `docs/未完成/M2_F_PLAN.md` §9 / §10：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | [`feet_stay_on_the_ground`] | ① 贴地：双脚 `|foot_y - (ground + sole/n.y + offset)|` 最大值 < 0.02m，悬空帧 0 |
//! | [`event_frames_land_on_the_footfall_frames`] | ② 帧对齐：事件帧序列与足部触地极值帧逐项对齐，容差 ≤ 1 帧 |
//! | [`same_dt_is_bit_identical`] | ③ 确定性：同 dt 两个独立 `Scene` 各跑 600 帧，事件与 `foot_y` 轨迹逐位相等 |
//!
//! # 场景不是手搓的
//!
//! 地形高度场、骨骼节点树、`events` / `root_motion` / `ik` 声明全部从
//! `assets/labs/anim_terrain/anim_terrain.r3e.json` 反序列化，测试只补「动画轨道」：
//! 真实 FBX 的采样轨道无法在单测里导入，这里按同一份步态规格合成（见 [`foot_track`]）。
//! 资产写错（腿链接不上、事件帧写偏、根轨道路径对不上）测试会直接红。
//!
//! 注意资产里的 `root_motion` 声明在 M2 之后**只是一份数据**：`RootMotionDecl` 仍能
//! 反序列化，但运行期不再解析成任何位移行为（`is_ignored_at_runtime` 恒为 true）。
//!
//! # 步进顺序（M2 起：根位移不再驱动实体）
//!
//! `update_animations` → 读本帧事件快照 → 位移执行层推进 `hero` → `update_world_transforms`。
//!
//! M1/M2 之后位置权威只有一个：实体。根轨道在采样阶段被恒置零（`scene/anim.rs` 的
//! `root_nodes` 分支），`r3e-runtime::anim_root_motion::RootMotionDriver` 已随 F03 一并删除，
//! 所以测试里「读累积器差分写 hero」那段也必须删掉，改由本测试显式扮演**位移执行层**：
//! 每次步进把 `hero` 推到该到的位置（x 线性前移、y 贴地形），尺子与 [`root_track`] 完全相同。
//!
//! 这样断言口径一字未改（脚的世界 x 仍由 [`foot_world_x`] 标定），而且顺带多了一层守卫：
//! `root_track` 依然把 x 线性位移喂给根节点，**如果根平移没被清零**，`hero` 就会被叠加两次
//! 位移，脚的世界 x 立刻偏离 `foot_world_x`，判据①②③ 当场变红。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use r3e_core::anim::{AnimBinding, AnimClip};
use r3e_core::anim_event_fire::FiredEvent;
use r3e_core::anim_ik::{ground_height, ground_normal};
use r3e_core::{
    AnimDecl, AnimInstance, AnimKey, AnimTrack, ObjectDesc, Quat, Scene, TerrainPatch, Vec3,
};

/// 固定步长（与 `r3e-runtime` 的 `HEADLESS_FIXED_DT` 同值）。
const DT: f32 = 1.0 / 60.0;
/// 回归帧数：600 帧 = 10s，正好覆盖 16 个完整步态周期。
const FRAMES: usize = 600;
/// 片段时长（秒），与 [`FRAMES`] 对齐：`looping = false`，跑完不停播。
const CLIP_DURATION: f32 = 10.0;
/// 一个步态周期（秒）。
const GAIT_T: f32 = 0.6;
/// 一个周期前进的距离（米）：`0.6m / 0.6s = 1.0m/s`。
const GAIT_D: f32 = 0.6;
const SPEED: f32 = GAIT_D / GAIT_T;
/// 支撑相时长（秒），剩下 `GAIT_T - STANCE` 是摆动相。
const STANCE: f32 = 0.4;
/// 两条腿错开半个周期。
const HALF_GAIT: f32 = GAIT_T * 0.5;
/// 轨道关键帧步长（秒）：0.02 恰好整除相位边界 0.4 / 0.6，插值不糊掉拐点。
const KEY_STEP: f32 = 0.02;
/// 贴地容差（米），与 §10 一致。
const GROUND_LIMIT: f32 = 0.02;
/// 判「脚已经停住」的水平速度阈值（米/帧）：支撑相残留速度 ~1e-4，摆动相 ~3.9e-2。
const CONTACT_VEL: f32 = 0.02;
/// 帧对齐容差（帧），与 §10 一致。
const EVENT_TOLERANCE: usize = 1;
/// 动画实例名（`AnimInstance::new` 的第一参）。
const INSTANCE: &str = "walk";
/// 资产相对 `CARGO_MANIFEST_DIR` 的路径。
const LAB_REL: &str = "../../assets/labs/anim_terrain/anim_terrain.r3e.json";

// ---------------------------------------------------------------------------
// 资产
// ---------------------------------------------------------------------------

/// 试验场里测试用得到的三段（`$comment` / `spawns` / `materials` 不读）。
#[derive(serde::Deserialize)]
struct LabFile {
    terrain: Vec<TerrainPatch>,
    objects: Vec<ObjectDesc>,
    #[serde(default)]
    assets: Vec<LabAsset>,
}

#[derive(serde::Deserialize)]
struct LabAsset {
    #[serde(default)]
    anim: Option<AnimDecl>,
}

fn lab_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(LAB_REL)
}

fn read_lab() -> LabFile {
    let path = lab_path();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("读不到试验场资产 {}：{err}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|err| panic!("试验场资产反序列化失败：{err}"))
}

// ---------------------------------------------------------------------------
// 步态规格（动画轨道由它合成；脚的世界 x 只在摆动相动，支撑相钉死 = 脚不滑）
// ---------------------------------------------------------------------------

/// 第 `t` 秒时，「一个脚」在**世界系**该有的 x：支撑相钉在台阶上，摆动相线性前移。
fn gait_world_x(t: f32) -> f32 {
    let k = (t / GAIT_T).floor().max(0.0);
    let s = t - k * GAIT_T;
    let base = k * GAIT_D;
    if s <= STANCE {
        base
    } else {
        let u = ((s - STANCE) / (GAIT_T - STANCE)).min(1.0);
        base + GAIT_D * u
    }
}

/// 相位平移后的脚世界 x：`phase = 0` 左脚，`phase = -HALF_GAIT` 右脚（早半个周期落地）。
fn foot_world_x(t: f32, phase: f32) -> f32 {
    let shifted = t + phase;
    if shifted >= 0.0 {
        gait_world_x(shifted)
    } else {
        gait_world_x(shifted + GAIT_T) - GAIT_D
    }
}

/// 实体（`hero`）的世界 x 增量。首帧不产位移，故从第二帧起走。
///
/// M2 起这个函数**不再描述根运动累积器**，而是位移执行层的推进量：
/// 测试用它决定每帧把 `hero` 推到哪，`foot_track` 用它把脚的世界 x 折算回局部位置。
/// 两处必须共用同一把尺子，否则脚会被钉在错误的地形横坐标上（F06 首跑的坑）。
fn hero_model_x(t: f32) -> f32 {
    (SPEED * (t - DT)).max(0.0)
}

// ---------------------------------------------------------------------------
// 场景
// ---------------------------------------------------------------------------

struct Lab {
    scene: Scene,
    hero: u64,
    feet: [u64; 2],
    /// 位移执行层的推进计数（1 起，等于已推的物理帧数）。
    frame: usize,
    /// `hero` 的静态基准位（实体出生点，`set_pos` 之前的值）。
    hero_base: Vec3,
    /// 出生点处的地面高度，作为根轨道 y 的零点。
    ground_y0: f32,
    offsets: [f32; 2],
}

impl Lab {
    fn from_asset() -> Self {
        let lab = read_lab();
        let mut scene = Scene::new();
        scene.terrain = lab.terrain;

        for desc in lab.objects {
            scene
                .spawn(desc)
                .expect("试验场里的节点应该能 spawn（父节点必须写在子节点前面）");
        }
        let hero = scene.find_id("hero").expect("资产里应有 hero");
        let feet = [
            scene.find_id("foot_l").expect("资产里应有 foot_l"),
            scene.find_id("foot_r").expect("资产里应有 foot_r"),
        ];
        let hips = [
            scene.find_id("hip_l").expect("资产里应有 hip_l"),
            scene.find_id("hip_r").expect("资产里应有 hip_r"),
        ];

        // 实体起点：根轨道的 y 要按「世界 x」采样地形，必须知道起点在哪。
        // M2 起这个基准位也供位移执行层替身使用（每帧从基准位重新算出绝对位置）。
        let hero_base = scene
            .get(hero)
            .map(|node| node.transform.position)
            .unwrap_or(Vec3::ZERO);
        let hero_x0 = hero_base.x;
        let ground_y0 = ground_height(&scene.terrain, hero_x0, 0.0).unwrap_or(0.0);

        let anim = lab
            .assets
            .iter()
            .find_map(|asset| asset.anim.clone())
            .expect("资产的 anim 声明是本次回归的被测对象");

        // 髋节点相对 hero 的局部 x：脚踝轨道写的是 foot 自己的局部 position，
        // 得把这段偏移补掉，脚的世界 x 才等于步态规格给的值。
        let hip_dx = |id: u64| -> f32 {
            scene
                .get(id)
                .map(|node| node.transform.position.x)
                .unwrap_or(0.0)
        };

        // 脚踝节点相对膝的局部竖直偏移（负值 = 小腿长度）：轨道必须保留它，否则小腿塌成 0
        let foot_dy = [feet[0], feet[1]].map(|id| {
            scene
                .get(id)
                .map(|node| node.transform.position.y)
                .unwrap_or(0.0)
        });

        let mut tracks = vec![
            root_track(&scene.terrain, hero_x0),
            foot_track("foot_l", hip_dx(hips[0]), foot_dy[0], 0.0),
            foot_track("foot_r", hip_dx(hips[1]), foot_dy[1], -HALF_GAIT),
        ];
        let mut bindings = Vec::new();
        for (index, track) in tracks.iter().enumerate() {
            let node = if track.node_path.eq_ignore_ascii_case("Root") {
                Some(hero)
            } else {
                scene.find_id(&track.node_path)
            };
            if let Some(node) = node {
                bindings.push(AnimBinding {
                    node,
                    node_index: 0,
                    path: track.node_path.clone(),
                    track: index as u32,
                });
            }
        }

        let clip = Arc::new(AnimClip {
            name: INSTANCE.into(),
            duration: CLIP_DURATION,
            tracks: std::mem::take(&mut tracks),
        });
        let mut instance = AnimInstance::new(INSTANCE, clip);
        instance.bindings = bindings;
        instance.events = anim.events.clone();
        instance.event_fps = anim.fps;
        instance.looping = anim.looping.unwrap_or(false);
        instance.playing = anim.play.unwrap_or(true);
        instance.speed = anim.speed.unwrap_or(1.0);
        instance.time = anim.time.unwrap_or(0.0);
        // M2：`instance.root_motion` 字段已随 F03 一并删除，资产里的 `root_motion`
        // 声明在这里只做反序列化存在性检查，不再注入任何运行期行为。
        assert!(
            r3e_core::is_ignored_at_runtime(&anim.root_motion),
            "M2 契约：资产保留 root_motion 数据时运行期必须忽略它"
        );
        instance.ik.set_decl(anim.ik.clone());
        let offsets = anim
            .ik
            .as_ref()
            .map(|ik| {
                let pick = |name: &str| {
                    ik.chains
                        .iter()
                        .find(|chain| chain.foot == name)
                        .map(|chain| chain.ground_offset)
                        .unwrap_or(0.0)
                };
                [pick("foot_l"), pick("foot_r")]
            })
            .unwrap_or([0.0; 2]);
        scene.add_anim_instance(instance);

        let mut lab = Self {
            scene,
            hero,
            feet,
            frame: 0,
            hero_base,
            ground_y0,
            offsets,
        };
        lab.scene.update_world_transforms();
        lab
    }

    /// 推一帧，返回本帧的事件快照（顺序即声明序，多实例按实例序）。
    ///
    /// **M2 起动画不再产出位移**：根平移在采样阶段被恒置零，实体位置只有
    /// 「位移执行层」一个写入口（方案 §4.2）。本方法就是执行层的替身——
    /// 按 [`root_track`] 同一把尺子把 `hero` 推进到该到的位置：
    /// x 线性前移 `SPEED`，y 减去出生点地面高度后贴地形。
    fn step(&mut self) -> Vec<FiredEvent> {
        self.scene.update_animations(DT);
        let fired = self.scene.anim_events().to_vec();

        // 位移执行层：唯一的位置写入（对应 `r3e-script` 的 `write_entity_position`）
        self.frame += 1;
        let t = self.frame as f32 * DT;
        let x = hero_model_x(t);
        let y = ground_height(&self.scene.terrain, self.hero_base.x + x, 0.0)
            .unwrap_or(self.ground_y0)
            - self.ground_y0;
        if let Some(node) = self.scene.get_mut(self.hero) {
            node.transform.position = self.hero_base + Vec3::new(x, y, 0.0);
        }

        self.scene.update_world_transforms();
        fired
    }

    fn foot_world(&self, leg: usize) -> Vec3 {
        self.scene
            .get(self.feet[leg])
            .expect("脚踝节点在")
            .world
            .w_axis
            .truncate()
    }

    fn ground_under(&self, leg: usize) -> Option<f32> {
        let foot = self.foot_world(leg);
        ground_height(&self.scene.terrain, foot.x, foot.z)
    }

    fn hero_position(&self) -> Vec3 {
        self.scene
            .get(self.hero)
            .expect("hero 在")
            .transform
            .position
    }

    /// 第 `leg` 条腿链本帧真正用的脚掌厚度（F09 起脚踝 = 地面 + 厚度 + 声明微调）。
    fn ik_sole(&self, leg: usize) -> f32 {
        self.scene
            .anim_ik_sole(INSTANCE, leg)
            .unwrap_or(r3e_core::anim_ik::DEFAULT_IK_GROUND_OFFSET)
    }

    fn ik_stats(&self) -> r3e_core::anim_ik::IkStats {
        self.scene
            .anim_instance(INSTANCE)
            .expect("实例在")
            .ik
            .stats()
    }
}

/// `Root` 轨道：x 匀速前进，y 贴着试验场地形走（台阶 / 坡都在高度场里）。
///
/// 坑位（F06 首跑实测）：y 必须采**实体在世界系真正走到的那一点** `hero_x0 + SPEED * t`。
/// 首版按 `ground(SPEED * t)` 采样（少了起点 `-5m` 的偏移），等于让实体在世界原点附近的
/// 坡上「虚拟抬升」而脚还在 `x = -5` 的平地上，髋到目标点距离被拉到 1.03m（腿长 0.9m），
/// 每帧夹紧、脚被硬拽离地 0.94m。地形的横坐标必须和实体位移用同一把尺子。
fn root_track(terrain: &[TerrainPatch], hero_x0: f32) -> AnimTrack {
    let steps = (CLIP_DURATION / KEY_STEP).round() as usize;
    // 实体初始站立处的地面高度：根轨道写的是**位移**，落地高度以起点为零点。
    let y0 = ground_height(terrain, hero_x0, 0.0).unwrap_or(0.0);
    let keys = (0..=steps)
        .map(|i| {
            let t = i as f32 * KEY_STEP;
            let x = SPEED * t;
            let y = ground_height(terrain, hero_x0 + x, 0.0).unwrap_or(y0) - y0;
            AnimKey {
                time: t,
                position: Vec3::new(x, y, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            }
        })
        .collect();
    AnimTrack {
        node_path: "Root".into(),
        node_index: 0,
        keys,
        step: false,
    }
}

/// 脚踝轨道：只做水平位移（竖直方向交给脚 IK 解算器）。
///
/// 坑位（F06 二跑实测）：`position` 写的是**节点局部位置**，不是「相对默认位的偏移」。
/// 首版把 `y` / `z` 写成 0，等于把脚踝从小腿末端（`knee + (0, -0.75, 0)`）搬到了膝关节
/// 原点，小腿长度 `|knee → foot|` 从 0.75m 塌成 `|dx|`：可达距离 `L1 + L2` 掉到 0.9m，
/// 每帧都被夹紧（实测夹紧 481 次），贴地误差 0.25m、悬空 459 帧。竖直偏移必须原样保留。
fn foot_track(name: &str, hip_dx: f32, foot_dy: f32, phase: f32) -> AnimTrack {
    let steps = (CLIP_DURATION / KEY_STEP).round() as usize;
    let keys = (0..=steps)
        .map(|i| {
            let t = i as f32 * KEY_STEP;
            let local = foot_world_x(t, phase) - hero_model_x(t) - hip_dx;
            AnimKey {
                time: t,
                position: Vec3::new(local, foot_dy, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            }
        })
        .collect();
    AnimTrack {
        node_path: name.into(),
        node_index: 0,
        keys,
        step: false,
    }
}

// ---------------------------------------------------------------------------
// 轨迹采集
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Trace {
    /// `(物理帧号, 事件名, 实例名)`，物理帧从 1 起。
    events: Vec<(usize, String, String)>,
    /// 每帧双脚的脚踝世界 y。
    foot_y: Vec<[f32; 2]>,
    /// 每帧双脚的脚踝世界 x（触地检测用）。
    foot_x: Vec<[f32; 2]>,
    /// 每帧双脚脚下的地面高度。
    ground: Vec<[f32; 2]>,
    clamped: u64,
    skipped: u64,
}

fn run(frames: usize) -> Trace {
    let mut lab = Lab::from_asset();
    let mut trace = Trace::default();
    for frame in 1..=frames {
        for event in lab.step() {
            trace
                .events
                .push((frame, event.name.clone(), event.instance.clone()));
        }
        let mut ys = [0.0f32; 2];
        let mut xs = [0.0f32; 2];
        let mut gs = [0.0f32; 2];
        for leg in 0..2 {
            let foot = lab.foot_world(leg);
            xs[leg] = foot.x;
            ys[leg] = foot.y;
            // 判据口径是 `|foot_y - (ground + sole/n.y + offset)|`：F09 起脚部锚点是脚底，
            // F10 起坡度上按 `sole/n.y` 抬高（最低鞋底顶点沿坡上偏，脚下地表更高），
            // `sole` 取 IK 本帧真实用的值、`offset` 取资产 `ik.chains[]` 的声明微调量。
            // 少了 `sole` 就等于又拿脚踝当地表目标；不除 `n.y` 就是把 F10 的高度链当旧口径。
            let normal_y = ground_normal(&lab.scene.terrain, foot.x, foot.z)
                .map(|n| n.y)
                .unwrap_or(1.0);
            gs[leg] = lab.ground_under(leg).expect("脚必须始终踩在试验场地表内")
                + lab.ik_sole(leg) / normal_y
                + lab.offsets[leg];
        }
        trace.foot_x.push(xs);
        trace.foot_y.push(ys);
        trace.ground.push(gs);
    }
    let stats = lab.ik_stats();
    trace.clamped = stats.clamped;
    trace.skipped = stats.skipped_no_terrain
        + stats.skipped_nonuniform_scale
        + stats.skipped_missing_node
        + stats.skipped_degenerate
        + stats.rejected_nonfinite;
    trace
}

/// 按「水平速度由动转静」找触地帧：摆动相每帧走 `SPEED * DT ≈ 0.0167m`，
/// 支撑相残留 `~1e-4m`，阈值取 [`CONTACT_VEL`] 两边都留了 1 个数量级。
fn contact_frames(xs: &[f32]) -> Vec<usize> {
    let mut out = Vec::new();
    for i in 1..xs.len().saturating_sub(1) {
        let velocity = (xs[i] - xs[i - 1]).abs();
        let next_velocity = (xs[i + 1] - xs[i]).abs();
        if velocity > CONTACT_VEL && next_velocity <= CONTACT_VEL {
            // `xs[i]` 是第 `i + 1` 帧采集的，帧号从 1 起。
            out.push(i + 1);
        }
    }
    out
}

fn event_frames(trace: &Trace, suffix: &str) -> Vec<usize> {
    trace
        .events
        .iter()
        .filter(|(_, name, _)| name.ends_with(suffix))
        .map(|(frame, _, _)| *frame)
        .collect()
}

// ---------------------------------------------------------------------------
// 判据①贴地
// ---------------------------------------------------------------------------

#[test]
fn feet_stay_on_the_ground() {
    let trace = run(FRAMES);
    let mut worst = 0.0f32;
    let mut worst_at = (0usize, 0usize);
    let mut airborne = 0usize;

    for frame in 0..trace.foot_y.len() {
        for leg in 0..2 {
            let error = (trace.foot_y[frame][leg] - trace.ground[frame][leg]).abs();
            if error > worst {
                worst = error;
                worst_at = (frame + 1, leg);
            }
            if error > GROUND_LIMIT {
                airborne += 1;
            }
        }
    }

    println!(
        "判据① 贴地：最大误差 {:.6}m（第 {} 帧 / {} 腿），悬空帧 {}；IK 夹紧 {} 次、跳过 {} 次；hero 终点 x={:.3}",
        worst,
        worst_at.0,
        if worst_at.1 == 0 { "左" } else { "右" },
        airborne,
        trace.clamped,
        trace.skipped,
        {
            let mut lab = Lab::from_asset();
            for _ in 0..FRAMES {
                lab.step();
            }
            lab.hero_position().x
        }
    );

    assert!(
        trace.skipped == 0,
        "IK 有 {} 次跳过（无地形 / 缩放 / 节点解析 / 退化），贴地结论不成立",
        trace.skipped
    );
    assert!(
        trace.clamped == 0,
        "IK 有 {} 次把目标夹到可达边界（腿长不够），贴地误差里会混进夹紧残差",
        trace.clamped
    );
    assert!(
        airborne == 0,
        "有 {airborne} 个（帧, 腿）组合的脚底离地超过 {GROUND_LIMIT}m，最大 {worst:.6}m（第 {} 帧）",
        worst_at.0
    );
    assert!(
        worst < GROUND_LIMIT,
        "双脚贴地最大误差 {worst:.6}m 未达 {GROUND_LIMIT}m 以内"
    );
}

// ---------------------------------------------------------------------------
// 判据②帧对齐
// ---------------------------------------------------------------------------

#[test]
fn event_frames_land_on_the_footfall_frames() {
    let trace = run(FRAMES);
    assert!(!trace.events.is_empty(), "600 帧里一条事件都没触发");

    for (leg, suffix) in [".l", ".r"].iter().enumerate() {
        let label = if leg == 0 { "左" } else { "右" };
        let xs: Vec<f32> = trace.foot_x.iter().map(|pair| pair[leg]).collect();
        let contacts = contact_frames(&xs);
        let events = event_frames(&trace, suffix);

        let diffs: Vec<isize> = contacts
            .iter()
            .zip(events.iter())
            .map(|(contact, event)| *contact as isize - *event as isize)
            .collect();
        let worst = diffs.iter().map(|d| d.unsigned_abs()).max().unwrap_or(0);

        println!(
            "判据② 帧对齐（{label}脚）：触地帧 {:?}，事件帧 {:?}，逐项帧差 {:?}",
            contacts, events, diffs
        );

        assert_eq!(
            contacts.len(),
            events.len(),
            "{label}脚触地 {} 次、事件 {} 条，数量不齐说明事件表漏写或步态规格改了没同步",
            contacts.len(),
            events.len()
        );
        assert!(
            worst <= EVENT_TOLERANCE,
            "{label}脚最大帧差 {worst} 超过容差 {EVENT_TOLERANCE} 帧：触地 {:?} / 事件 {:?}",
            contacts,
            events
        );
    }
}

// ---------------------------------------------------------------------------
// 判据③确定性
// ---------------------------------------------------------------------------

#[test]
fn same_dt_is_bit_identical() {
    let first = run(FRAMES);
    let second = run(FRAMES);

    assert_eq!(
        first.events.len(),
        second.events.len(),
        "两次独立运行的触发事件数量就不一样（{} vs {}）",
        first.events.len(),
        second.events.len()
    );
    for (index, (a, b)) in first.events.iter().zip(second.events.iter()).enumerate() {
        assert_eq!(a, b, "第 {index} 条事件在两次运行间不同：{a:?} vs {b:?}");
    }

    let bits = |trace: &Trace| -> Vec<[u32; 2]> {
        trace
            .foot_y
            .iter()
            .map(|pair| [pair[0].to_bits(), pair[1].to_bits()])
            .collect()
    };
    let bits_first = bits(&first);
    let bits_second = bits(&second);
    assert_eq!(bits_first.len(), bits_second.len());
    for (index, (a, b)) in bits_first.iter().zip(bits_second.iter()).enumerate() {
        assert_eq!(
            a,
            b,
            "第 {} 帧的 foot_y 在两次运行间逐位不同：{:?} vs {:?}",
            index + 1,
            a.map(f32::from_bits),
            b.map(f32::from_bits)
        );
    }

    println!(
        "判据③ 确定性：{} 条事件、{} 帧 foot_y 轨迹两次运行逐位相等",
        first.events.len(),
        first.foot_y.len()
    );
}
