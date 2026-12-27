//! 角色移动的过滤/接触追踪实现（P0.5a 从 `port/character.rs` 拆出，守住 800 行阈值）。
//!
//! 这里只放纯函数：查询走 [`PhysicsQueryPort`] 的 `*_filtered` 扩展，
//! 由 `CharacterPort` 的默认方法转发进来，方便单测与合成端口复用。

use glam::Vec3;

use super::character::SKIN;
use super::{Capsule, PhysicsQueryPort, PortHit, QueryFilter};
use crate::slope::{slope_verdict, SlopeVerdict};

/// 单次移动最多回传的接触条数（D11）。
pub const MAX_CONTACTS: usize = 4;

/// 一条移动接触命中（D11）：点 / 法线 / 来源 / 是否起点即重叠 / 表面速度。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ContactHit {
    /// 接触点（世界系）。
    pub point: Vec3,
    /// 接触法线（世界系，指向角色）。
    pub normal: Vec3,
    /// 后端刚体句柄。
    pub body: u64,
    /// 场景节点。
    pub node: r3e_core::NodeId,
    /// 查询起点已与目标重叠。
    pub started_inside: bool,
    /// `Channel` 且 `body:"kinematic"` 的表面速度（米/秒），其余为 ZERO。
    pub surface_velocity: Vec3,
}

fn push_contact(contacts: &mut [ContactHit; MAX_CONTACTS], count: &mut u8, hit: ContactHit) {
    let idx = *count as usize;
    if idx >= MAX_CONTACTS {
        return;
    }
    contacts[idx] = hit;
    *count += 1;
}

fn contact_from_hit<P: PhysicsQueryPort + ?Sized>(
    port: &P,
    hit: &PortHit,
    point: Vec3,
    normal: Vec3,
) -> ContactHit {
    ContactHit {
        point,
        normal,
        body: hit.body,
        node: hit.node,
        started_inside: hit.started_inside,
        surface_velocity: port.surface_velocity(hit.body),
    }
}

/// 水平移动的追踪结果（带接触列表与过滤支持标记）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveTrace {
    pub position: Vec3,
    pub blocked: bool,
    pub step_up: f32,
    pub contacts: [ContactHit; MAX_CONTACTS],
    pub contact_count: u8,
    pub filter_unsupported: bool,
}

/// 竖直结算的追踪结果（带接触列表、表面速度与过滤支持标记）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettleTrace {
    pub position: Vec3,
    pub grounded: bool,
    pub normal: Vec3,
    pub surface_velocity: Vec3,
    pub contacts: [ContactHit; MAX_CONTACTS],
    pub contact_count: u8,
    pub filter_unsupported: bool,
}

impl MoveTrace {
    pub(super) const EMPTY: [ContactHit; MAX_CONTACTS] = [ContactHit {
        point: Vec3::ZERO,
        normal: Vec3::ZERO,
        body: 0,
        node: 0,
        started_inside: false,
        surface_velocity: Vec3::ZERO,
    }; MAX_CONTACTS];
}

impl SettleTrace {
    pub(super) const EMPTY: [ContactHit; MAX_CONTACTS] = MoveTrace::EMPTY;
}

// ======================================================================
// 角色移动端口（M2 · B01）
// ======================================================================

/// 正面阻挡判据：命中法线与运动方向的对齐度超过它才算「撞上了」。
///
/// 贴在切向上的接触（站在地上横着走、沿着斜坡滑）法线垂直于运动方向，
/// 这类命中若当成阻挡，角色每一帧都会「被地面卡住」。
const BLOCK_DOT: f32 = 0.1;

/// 起点脱开探测的抬升量（米）。
///
/// 与 [`SKIN`] 分开是 B03 踩出来的：1 毫米的 `SKIN` 挪不动 `Rapier` 的起点重叠
/// 判定（parry 的接触预测距离缺省 2 mm，零间隙贴合一律报 penetrating），
/// 但把 `SKIN` 本身放大又会毒化所有「减去 SKIN」的结算换算（落回高度、贴墙距离
/// 全跟着漂）。所以脱开归脱开：单独给一个够大的抬升量，探完立刻把高度差减回去。
const DETACH: f32 = 1e-2;

/// 脱开探测的抬升上限（米）：探到这个高度还重叠，说明是真卡在几何里，不是贴面。
const DETACH_MAX: f32 = 5e-2;

/// 台阶落面的可站立判据：法线与竖直的夹角不超过 60°（与 `GroundSample::is_walkable`
/// 的常用口径一致）。斜面太陡不算台阶，省得角色顺着陡坡往上爬。
const WALKABLE_UP: f32 = 0.5;

/// 胶囊当前是否压在一个**朝上的面**上（贴面接触时用来判「脚下有地面」）。
///
/// 返回交集里最朝上的那个法线；没有朝上的面（嵌在墙里、悬在空中）返回 `None`。
/// 存在的理由：触面接触时向下扫掠一律返回 `started_inside`，没有距离可算，
/// 而「算不出距离」不等于「脚下没东西」。
fn support_normal<P: PhysicsQueryPort + ?Sized>(
    port: &P,
    capsule: &Capsule,
    filter: &QueryFilter,
) -> Option<(Vec3, Option<PortHit>)> {
    let mut best: Option<(Vec3, Option<PortHit>)> = None;
    for hit in port.capsule_overlap_filtered(capsule, filter) {
        let n = hit.normal.normalize_or_zero();
        if n.y >= WALKABLE_UP && best.map_or(true, |(b, _)| n.y > b.y) {
            best = Some((n, Some(hit)));
        }
    }
    best
}

/// 贴面接触时判「脚下有没有地面」的完整口径：先问交集，交集说不出来再问地表。
///
/// 两步是必要的。`Rapier` 在 penetrating 状态下给出的接触法线并不可靠 —— B05 的
/// 三级台阶段实测：站在平台顶面、脚前缘贴着台阶立面时，交集返回的两条法线都是
/// 零向量，`support_normal` 只能答「没有朝上的面」。而那里明明是平地。所以交集的
/// 法线拿不到时，退一步用 [`GroundPort::sample_ground`] 采一次脚下：采样高度与脚底
/// 相距在 [`DETACH_MAX`] 以内、且采样法线可站，就按踩实处理。
fn support_under<P: PhysicsQueryPort + ?Sized>(
    port: &P,
    capsule: &Capsule,
    filter: &QueryFilter,
) -> Option<(Vec3, Option<PortHit>)> {
    if let Some(found) = support_normal(port, capsule, filter) {
        return Some(found);
    }
    let foot = capsule.half_height.abs() + capsule.radius.abs();
    let feet = capsule.center.y - foot;
    let sample = port.sample_ground_filtered(capsule.center.x, capsule.center.z, filter)?;
    let normal = sample.normal.normalize_or_zero();
    if normal.y >= WALKABLE_UP && (sample.height - feet).abs() <= DETACH_MAX {
        let synthetic = PortHit {
            body: sample.body.unwrap_or(0),
            node: sample.node.unwrap_or(0),
            distance: 0.0,
            point: Vec3::new(capsule.center.x, sample.height, capsule.center.z),
            normal,
            started_inside: true,
        };
        return Some((normal, sample.body.map(|_| synthetic)));
    }
    None
}

/// 起点脱开量：抬到「与任何几何都不再重叠」为止，抬不动就返回 0。
///
/// 只用于查询前把胶囊从贴面接触里挪出来，调用方拿到返回值后必须把这段高度
/// 从结果里**减回去**（它是查询技巧，不是位移）。
fn detach_lift<P: PhysicsQueryPort + ?Sized>(
    port: &P,
    capsule: &Capsule,
    filter: &QueryFilter,
) -> f32 {
    let mut lift = DETACH;
    while lift <= DETACH_MAX {
        let probe = Capsule::new(
            capsule.center + Vec3::Y * lift,
            capsule.half_height,
            capsule.radius,
        );
        if port.capsule_overlap_filtered(&probe, filter).is_empty() {
            return lift;
        }
        lift *= 2.0;
    }
    0.0
}

/// 切向滑动的最小有效切向比例：低于它按「正面撞墙」处理，原地停住。
///
/// 不能只判「切向是否恰好为零」：胶囊扫掠报出的法线常带一点数值噪声
/// （正面撞长方盒时实测 z 分量会让切向看起来有 1~2%），归一化后会放大成满速侧滑。
const SLIDE_MIN_TANGENT: f32 = 0.05;

/// 把运动方向投影到障碍切平面（F14）：返回水平切向（**不归一化**）与长度。
///
/// 长度就是沿墙保留的速度比例：45° 斜撞墙保留 0.707 倍，正面撞墙趋近 0。
/// 不归一化是为了让正面撞墙天然停住、斜撞墙按比例减速，而不是被噪声放大成满速滑行。
fn slide_tangent(dir: Vec3, normal: Vec3) -> (Vec3, f32) {
    let raw = dir - normal * dir.dot(normal);
    let tangent = Vec3::new(raw.x, 0.0, raw.z);
    let len = tangent.length();
    if len <= SLIDE_MIN_TANGENT {
        return (Vec3::ZERO, 0.0);
    }
    (tangent / len, len.min(1.0))
}

/// 带过滤条件与接触收集的水平移动实现（[`CharacterPort::move_horizontal_traced`]）。
pub(crate) fn move_horizontal_traced<P: PhysicsQueryPort + ?Sized>(
    port: &P,
    capsule: &Capsule,
    dir: Vec3,
    distance: f32,
    max_step: f32,
    min_up_dot: f32,
    filter: &QueryFilter,
) -> MoveTrace {
    let here = capsule.center;
    let mut contacts = MoveTrace::EMPTY;
    let mut contact_count = 0u8;
    let done = |position,
                blocked,
                step_up,
                contacts: [ContactHit; MAX_CONTACTS],
                contact_count,
                filter_unsupported| MoveTrace {
        position,
        blocked,
        step_up,
        contacts,
        contact_count,
        filter_unsupported,
    };
    if capsule.is_degenerate() {
        return done(here, true, 0.0, contacts, contact_count, false);
    }
    if !port.supports_filter(filter) {
        return done(here, true, 0.0, contacts, contact_count, true);
    }
    let dir = Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
    if dir.length_squared() == 0.0 || !distance.is_finite() || distance <= 0.0 {
        return done(here, false, 0.0, contacts, contact_count, false);
    }
    let step = if max_step.is_finite() {
        max_step.max(0.0)
    } else {
        0.0
    };
    let min_up_dot = if min_up_dot.is_finite() {
        min_up_dot.clamp(0.0, 1.0)
    } else {
        1.0
    };

    // 坡面贴行：先于扫掠判定。斜坡上「贴着坡往前」会被扫掠报成撞墙，
    // 走得动走不动全看这里。
    let verdict = slope_verdict(port, capsule, dir, distance, step, min_up_dot, filter);
    if diag_here(here) {
        let toe = here + dir * capsule.radius.abs().max(SKIN);
        let g = port.sample_ground_filtered(toe.x, toe.z, filter);
        eprintln!(
            "[d] verdict={} here={:?} dist={:.4} step={:.3} toe=({:.3},{:.3}) ground={:?}",
            match &verdict {
                SlopeVerdict::Climb(..) => "Climb",
                SlopeVerdict::TooSteep => "TooSteep",
                SlopeVerdict::Flat => "Flat",
            },
            here,
            distance,
            step,
            toe.x,
            toe.z,
            g.map(|g| (g.height, g.normal))
        );
    }
    match verdict {
        SlopeVerdict::Climb(pos, rise) => {
            let toe = here + dir * capsule.radius.abs().max(SKIN);
            if let Some(g) = port.sample_ground_filtered(toe.x, toe.z, filter) {
                push_contact(
                    &mut contacts,
                    &mut contact_count,
                    ContactHit {
                        point: Vec3::new(toe.x, g.height, toe.z),
                        normal: g.normal,
                        body: g.body.unwrap_or(0),
                        node: g.node.unwrap_or(0),
                        started_inside: false,
                        surface_velocity: g.surface_velocity,
                    },
                );
            }
            return done(pos, false, rise, contacts, contact_count, false);
        }
        // F14：太陡不是「没意图」，而是这条方向的移动被坡度挡死，必须让上层看见。
        SlopeVerdict::TooSteep => return done(here, true, 0.0, contacts, contact_count, false),
        SlopeVerdict::Flat => {}
    }

    // 起点脱开：站稳的瞬间胶囊底面与地面零间隙，扫掠会把「贴着地面站着」
    // 判成 `started_inside`，若照「起点重叠 ⇒ 一步都不走」处理，角色一落地
    // 就再也迈不开腿 —— 这是 B02 在真后端上抓到的缺陷（Rapier / Builtin
    // 都表现为「站稳以后所有水平移动全被 blocked」）。所以先上抬 `SKIN`
    // 让接触让开：抬了仍与几何重叠，才说明真的卡在墙里，那时才拒动。
    let lift = detach_lift(port, capsule, filter);
    let lifted = Capsule::new(here + Vec3::Y * lift, capsule.half_height, capsule.radius);
    // `lift` 只是查询技巧，不该让角色每帧真的抬高那几毫米：凡是走
    // 「直接在原高度上结算」的分支，位置一律从 `here` 起算，不从 `from` 起算。
    let from = &lifted;

    if let Some(hit) = port.capsule_sweep_filtered(from, dir, distance, filter) {
        let n = hit.normal.normalize_or_zero();
        let tangential = n.dot(dir) > -BLOCK_DOT && n.y >= -BLOCK_DOT;
        if !tangential {
            push_contact(
                &mut contacts,
                &mut contact_count,
                contact_from_hit(port, &hit, hit.point, n),
            );
        }
        if diag_here(here) {
            eprintln!(
                "[d] sweep hit dist={:.4} n={:?} inside={}",
                hit.distance, hit.normal, hit.started_inside
            );
        }
        // 切向接触不是墙：贴着障碍侧面滑行时照旧走满这一帧。
        //
        // 「起点就重叠」也按同一把尺子量：只有法线**顶着运动方向**的重叠
        // 才算卡住（人嵌在墙里、确实该原地不动）；法线朝上的支撑面同样
        // 放过。贴地站立时胶囊底面与地面零间隙，后端很容易把它报成
        // `started_inside`，若照「重叠 ⇒ 一步不走」处理，角色一落地
        // 就再也迈不开腿 —— B03 在 `Rapier` 上实测到的正是这一条。
        // 「法线朝下」的接触不是切向滑行，是**顶到了东西**：胶囊底部是半圆，
        // 撞上某个上棱边（台阶顶角、坡末端的平台前缘）时，头一个接触点的法线
        // 朝外且朝下，与水平运动方向的夹角可能小于 90°。只看水平分量就会把它
        // 当成「贴着侧面滑过去」，于是本帧满格前进却一毫米都不抬 —— 脚随即沉进
        // 脚下的面，竖直结算判悬空，角色从坡上直接穿下去（M2 · B05 可玩性回归
        // 在「斜坡 → 平台」接缝上实测到的坠落）。朝下的接触一律交给后面的台阶
        // 抬升分支：那才是「前面有个小坎」的正确出口。
        if hit.started_inside {
            if tangential {
                return done(
                    here + dir * distance,
                    false,
                    0.0,
                    contacts,
                    contact_count,
                    false,
                );
            }
            return done(here, true, 0.0, contacts, contact_count, false);
        }
        if tangential {
            return done(
                here + dir * distance,
                false,
                0.0,
                contacts,
                contact_count,
                false,
            );
        }
        if step > SKIN {
            let lifted = Capsule::new(
                from.center + Vec3::Y * step,
                capsule.half_height,
                capsule.radius,
            );
            if port.capsule_overlap_filtered(&lifted, filter).is_empty() {
                let advance = port
                    .capsule_sweep_filtered(&lifted, dir, distance, filter)
                    .map(|h| {
                        if h.started_inside {
                            0.0
                        } else {
                            h.distance.min(distance)
                        }
                    })
                    .unwrap_or(distance);
                // 抬升后必须**真的站上更高的面**才算跨过台阶：原地没抬起来
                // （`rise == 0`）说明前面是墙而不是台阶 —— 墙不能被「抬一下
                // 再落回原处」蒙混过去。
                //
                // 落面用「地表采样」而不是从抬升点向下扫掠：胶囊底部是半圆，
                // 从高处往下扫时先碰到的是立面的**上棱边**（`Rapier` 实测法线
                // (-0.93, 0.37)），不是顶面 —— 于是脚会停在顶面下方半米处
                // 悬空，`grounded` 假、角色永远上不去台阶（B03 实测缺陷）。
                // 采样返回的就是该 `(x, z)` 处「能站住的最高表面」，正是语义。
                if advance > SKIN {
                    let ahead = lifted.center + dir * advance;
                    // 采样点探到**脚前缘**：胶囊中心走到台阶跟前时，中心还在
                    // 台阶外，只看中心会一直采到地面（`rise == 0`），台阶永远
                    // 迈不上去；脚前缘才是「能不能踩上去」的那个点。
                    let toe = ahead + dir * capsule.radius.abs();
                    if let Some(ground) = port.sample_ground_filtered(toe.x, toe.z, filter) {
                        let foot = capsule.half_height.abs() + capsule.radius.abs();
                        let rise = ground.height - (here.y - foot);
                        if ground.is_walkable(WALKABLE_UP) && rise > SKIN && rise <= step {
                            // 位置落到**脚前缘**那一点上：台阶边缘是「脚踩上去、
                            // 重心还在阶外」的过渡姿态，只抬高度不往前挪，下一帧
                            // 脚下就是空的 —— 竖直结算判 `grounded = false`，
                            // 重力把人拽回去，台阶又变成迈不过的墙（B03 实测）。
                            // 所以这一帧按「迈一步」处理：水平直接进到顶面覆盖区内。
                            let pos = Vec3::new(toe.x, ground.height + foot, toe.z);
                            push_contact(
                                &mut contacts,
                                &mut contact_count,
                                ContactHit {
                                    point: Vec3::new(toe.x, ground.height, toe.z),
                                    normal: ground.normal,
                                    body: ground.body.unwrap_or(0),
                                    node: ground.node.unwrap_or(0),
                                    started_inside: false,
                                    surface_velocity: ground.surface_velocity,
                                },
                            );
                            return done(pos, false, rise, contacts, contact_count, false);
                        }
                    }
                }
            }
        }

        // F14：撞墙不再「贴停就交差」。正面撞墙沿切向投影为零 → 仍然是停住；
        // 斜向撞墙把剩余位移投到障碍切平面再前推，最多两次（墙角/门框也能顺过去）。
        let contact = (hit.distance - SKIN).max(0.0).min(distance);
        let mut pos = here + dir * contact;
        let mut remaining = distance - contact;
        let mut normal = n;
        let mut current_dir = dir;
        for _ in 0..2 {
            if remaining <= SKIN {
                break;
            }
            let (slide_dir, keep) = slide_tangent(current_dir, normal);
            if keep <= 0.0 {
                break;
            }
            let slide_dist = remaining * keep;
            if slide_dist <= SKIN {
                break;
            }
            let probe = Capsule::new(pos + Vec3::Y * lift, capsule.half_height, capsule.radius);
            let Some(h) = port.capsule_sweep_filtered(&probe, slide_dir, slide_dist, filter) else {
                pos += slide_dir * slide_dist;
                break;
            };
            let n2 = h.normal.normalize_or_zero();
            if h.started_inside {
                break;
            }
            if n2.dot(slide_dir) > -BLOCK_DOT && n2.y >= -BLOCK_DOT {
                // 第二段是切向擦过：走满这一段的滑行距离。
                pos += slide_dir * slide_dist;
                break;
            }
            let adv = (h.distance - SKIN).max(0.0).min(slide_dist);
            if adv > 0.0 {
                push_contact(
                    &mut contacts,
                    &mut contact_count,
                    contact_from_hit(port, &h, h.point, n2),
                );
            }
            pos += slide_dir * adv;
            remaining -= adv / keep;
            current_dir = slide_dir;
            normal = n2;
            if adv <= 0.0 {
                break;
            }
        }
        return done(pos, true, 0.0, contacts, contact_count, false);
    }

    done(
        here + dir * distance,
        false,
        0.0,
        contacts,
        contact_count,
        false,
    )
}

/// 带过滤条件与接触收集的竖直结算实现（[`CharacterPort::settle_vertical_traced`]）。
pub(crate) fn settle_vertical_traced<P: PhysicsQueryPort + ?Sized>(
    port: &P,
    capsule: &Capsule,
    velocity_y: f32,
    dt: f32,
    snap: f32,
    filter: &QueryFilter,
) -> SettleTrace {
    let here = capsule.center;
    let mut contacts = SettleTrace::EMPTY;
    let mut contact_count = 0u8;
    let done = |position,
                grounded,
                normal,
                surface_velocity,
                contacts: [ContactHit; MAX_CONTACTS],
                contact_count,
                filter_unsupported| SettleTrace {
        position,
        grounded,
        normal,
        surface_velocity,
        contacts,
        contact_count,
        filter_unsupported,
    };
    if capsule.is_degenerate() {
        return done(
            here,
            false,
            Vec3::ZERO,
            Vec3::ZERO,
            contacts,
            contact_count,
            false,
        );
    }
    if !port.supports_filter(filter) {
        return done(
            here,
            false,
            Vec3::ZERO,
            Vec3::ZERO,
            contacts,
            contact_count,
            true,
        );
    }
    let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    let snap = if snap.is_finite() { snap.max(0.0) } else { 0.0 };

    if velocity_y > 0.0 && velocity_y.is_finite() {
        let rise = velocity_y * dt;
        // 起跳：站位贴地时脚下那块地面会把「向上扫掠」的起点判成重叠，
        // 直接扫会得到「头顶立刻撞死」的假结论 —— 先脱开再扫，扫完把脱开量减回去。
        let lift = detach_lift(port, capsule, filter);
        let probe = Capsule::new(here + Vec3::Y * lift, capsule.half_height, capsule.radius);
        let sweep_hit = port.capsule_sweep_filtered(&probe, Vec3::Y, rise + lift, filter);
        if let Some(hit) = &sweep_hit {
            if !hit.started_inside {
                push_contact(
                    &mut contacts,
                    &mut contact_count,
                    contact_from_hit(port, hit, hit.point, hit.normal),
                );
            }
        }
        let head = match &sweep_hit {
            Some(hit) if !hit.started_inside => (hit.distance - lift).max(0.0).min(rise),
            Some(_) => 0.0,
            None => (rise + lift - lift).max(0.0).min(rise),
        };
        return done(
            here + Vec3::Y * head,
            false,
            Vec3::ZERO,
            Vec3::ZERO,
            contacts,
            contact_count,
            false,
        );
    }

    let fall = if velocity_y.is_finite() {
        (-velocity_y * dt).max(0.0)
    } else {
        0.0
    };
    // 向下探测先把起点脱开：站在地上时「从接触位置直接下扫」踩在后端的预测
    // 距离边界上，Rapier 会给出不可靠结论（实测同一点位有时报 0.6 mm、有时
    // 直接「无命中」，后者让角色按自由落体往下掉，60 帧沉 1.8 厘米）。
    // 抬 `lift` 后扫 `reach + lift`，再把结果减掉 `lift` —— 与不抬等价，但不踩边界。
    let lift = detach_lift(port, capsule, filter);
    let probe_at =
        |center: Vec3| Capsule::new(center + Vec3::Y * lift, capsule.half_height, capsule.radius);
    let push_ground = |contacts: &mut [ContactHit; MAX_CONTACTS],
                       count: &mut u8,
                       normal: Vec3,
                       hit: &Option<PortHit>,
                       point: Vec3,
                       surface_velocity: Vec3| {
        if let Some(h) = hit {
            push_contact(
                contacts,
                count,
                ContactHit {
                    point,
                    normal,
                    body: h.body,
                    node: h.node,
                    started_inside: h.started_inside,
                    surface_velocity,
                },
            );
        }
    };
    if fall > 0.0 {
        if let Some(hit) =
            port.capsule_sweep_filtered(&probe_at(here), -Vec3::Y, fall + lift, filter)
        {
            if !hit.started_inside {
                let down = (hit.distance - lift).max(0.0).min(fall);
                // 净下落为 0：这一遍扫掠是「抬起 `lift` 之后才扫到的」，命中的是
                // 侧面（法线水平甚至朝下），并不是脚下那层地。照它的法线往外报，
                // 控制器会拿 `n.y < min_up_dot` 判悬空，`max_step` 当场归零 ——
                // 站在台阶前 0.35 米处就再也迈不动。这种时候回退到真实姿态，
                // 问一次「脚下有没有朝上的面」。
                if down <= 0.0 {
                    if let Some((normal, over)) = support_under(port, capsule, filter) {
                        let sv = over
                            .as_ref()
                            .map(|h| port.surface_velocity(h.body))
                            .unwrap_or(Vec3::ZERO);
                        push_ground(
                            &mut contacts,
                            &mut contact_count,
                            normal,
                            &over,
                            Vec3::new(here.x, here.y, here.z),
                            sv,
                        );
                        return done(
                            Vec3::new(here.x, here.y, here.z),
                            true,
                            normal,
                            sv,
                            contacts,
                            contact_count,
                            false,
                        );
                    }
                }
                let sv = port.surface_velocity(hit.body);
                push_contact(
                    &mut contacts,
                    &mut contact_count,
                    contact_from_hit(port, &hit, hit.point, hit.normal),
                );
                return done(
                    Vec3::new(here.x, here.y - down, here.z),
                    true,
                    hit.normal,
                    sv,
                    contacts,
                    contact_count,
                    false,
                );
            }
            // 起点就重叠：胶囊已经贴在（或略微嵌进）支撑面上。向下扫掠问不出
            // 距离，但这个交集**恰恰说明脚下有东西**。若照「没命中」放行，
            // 角色会被判悬空、重力逐帧累积，二十帧后沉进坡体并穿过地板 ——
            // B04 在 40° 坡上贴面行走时实测到的正是这一条。只认朝上的面：
            // 嵌在墙里不算踩实，那种情况照旧按悬空处理。
            // 探测用**未抬起**的真实姿态：抬 `lift` 是为了让扫掠起点干净，
            // 但它同时把胶囊从支撑面上摘了下去 —— 拿抬起后的姿态问「脚下有没有
            // 朝上的面」，站地贴面时会一律答「没有」。
            if let Some((normal, over)) = support_under(port, capsule, filter) {
                let sv = over
                    .as_ref()
                    .map(|h| port.surface_velocity(h.body))
                    .unwrap_or(Vec3::ZERO);
                push_ground(&mut contacts, &mut contact_count, normal, &over, here, sv);
                return done(here, true, normal, sv, contacts, contact_count, false);
            }
        }
    }
    let dropped = Vec3::new(here.x, here.y - fall, here.z);
    if snap > 0.0 {
        if let Some(hit) =
            port.capsule_sweep_filtered(&probe_at(dropped), -Vec3::Y, snap + lift, filter)
        {
            if !hit.started_inside {
                let down = (hit.distance - lift).max(0.0).min(snap);
                // 与 `fall` 分支同理：净下落 0 说明扫到的是侧面而不是地。
                if down <= 0.0 {
                    if let Some((normal, over)) = support_under(port, capsule, filter) {
                        let sv = over
                            .as_ref()
                            .map(|h| port.surface_velocity(h.body))
                            .unwrap_or(Vec3::ZERO);
                        push_ground(
                            &mut contacts,
                            &mut contact_count,
                            normal,
                            &over,
                            dropped,
                            sv,
                        );
                        return done(
                            Vec3::new(dropped.x, dropped.y, dropped.z),
                            true,
                            normal,
                            sv,
                            contacts,
                            contact_count,
                            false,
                        );
                    }
                }
                let sv = port.surface_velocity(hit.body);
                push_contact(
                    &mut contacts,
                    &mut contact_count,
                    contact_from_hit(port, &hit, hit.point, hit.normal),
                );
                return done(
                    Vec3::new(dropped.x, dropped.y - down, dropped.z),
                    true,
                    hit.normal,
                    sv,
                    contacts,
                    contact_count,
                    false,
                );
            }
            // 与上面 `fall` 分支同一把尺子：起点重叠就是脚下有东西。这里必须
            // 单独补一遍，因为「站稳（`fall` = 0）+ 脚前缘顶到台阶立面」会整个
            // 跳过 `fall` 分支，只剩吸附这一遍扫掠；缺了兜底，角色在台阶前
            // 丢掉 `grounded`，抬升能力随之归零（`max_step` 直接取 `grounded`），
            // 从此一步也迈不动 —— M2 · B05 可玩性回归实测：三级台阶段卡在
            // 第一级立面外 0.35 米处，`blocked` 恒真、`x` 再也不动。
            // 同 `fall` 分支：用未抬起的姿态问支撑面。
            if let Some((normal, over)) = support_under(
                port,
                &Capsule::new(dropped, capsule.half_height, capsule.radius),
                filter,
            ) {
                let sv = over
                    .as_ref()
                    .map(|h| port.surface_velocity(h.body))
                    .unwrap_or(Vec3::ZERO);
                push_ground(
                    &mut contacts,
                    &mut contact_count,
                    normal,
                    &over,
                    dropped,
                    sv,
                );
                return done(dropped, true, normal, sv, contacts, contact_count, false);
            }
        }
    }
    done(
        dropped,
        false,
        Vec3::ZERO,
        Vec3::ZERO,
        contacts,
        contact_count,
        false,
    )
}

/// 临时诊断开关（M2-B05 接缝排查用）：只对斜坡末端那一段打印，避免刷屏。
///
/// 定位完成后删掉本函数与两处 `diag_here` 调用。
pub(super) fn diag_here(here: Vec3) -> bool {
    std::env::var_os("R3E_CHAR_DIAG").is_some() && here.x > 5.3 && here.x < 5.7
}
