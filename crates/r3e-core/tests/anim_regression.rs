//! M2-F06 可玩性回归 4：角色在 `anim_terrain` 试验场里的行走三条判据（headless）。
//!
//! 口径来自 `docs/m2/M2_F_PLAN.md` §9 / §10：
//!
//! | 测试 | 判据 |
//! | --- | --- |
//! | [`feet_stay_on_the_ground`] | ① 贴地：双脚 `|foot_y - (ground + offset)|` 最大值 < 0.02m，悬空帧 0 |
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
//! # 步进顺序必须与运行时同序
//!
//! `update_animations` → 读本帧事件快照 → 把根运动累积器差分落到 `hero` →
//! `update_world_transforms`。这与 `r3e-runtime` 的 `RootMotionDriver` 一致：动画层只
//! 提取位移，"谁说了算 + 直写实体"在驱动侧。位移只有这一个来源，脚本侧不调
//! `physics_raycast` 也不调 `set_pos`，所以不存在「根运动 + 运动学」双位移。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use r3e_core::anim::{AnimBinding, AnimClip};
use r3e_core::anim_event_fire::FiredEvent;
use r3e_core::anim_ik::ground_height;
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

/// 实体（`hero`）的世界 x。首帧根运动不产位移，故从第二帧起走。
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
    prev_accum: Vec3,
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
        let hero_x0 = scene
            .get(hero)
            .map(|node| node.transform.position.x)
            .unwrap_or(0.0);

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
        instance.root_motion.set_decl(anim.root_motion.clone());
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
            prev_accum: Vec3::ZERO,
            offsets,
        };
        lab.scene.update_world_transforms();
        lab
    }

    /// 推一帧，返回本帧的事件快照（顺序即声明序，多实例按实例序）。
    fn step(&mut self) -> Vec<FiredEvent> {
        self.scene.update_animations(DT);
        let fired = self.scene.anim_events().to_vec();

        // 根运动落地：与 `r3e-runtime::anim_root_motion::RootMotionDriver` 同序同义。
        let now = self
            .scene
            .anim_instance(INSTANCE)
            .expect("实例在")
            .root_motion
            .accum();
        let delta = now - self.prev_accum;
        self.prev_accum = now;
        if delta.length_squared() > 0.0 {
            if let Some(node) = self.scene.get_mut(self.hero) {
                node.transform.position += delta;
            }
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
            // 判据口径是 `|foot_y - (ground + offset)|`，offset 取资产 `ik.chains[]` 的声明值。
            gs[leg] = lab.ground_under(leg).expect("脚必须始终踩在试验场地表内") + lab.offsets[leg];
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
        "有 {airborne} 个（帧, 腿）组合的脚踝偏离地面超过 {GROUND_LIMIT}m，最大 {worst:.6}m（第 {} 帧）",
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
