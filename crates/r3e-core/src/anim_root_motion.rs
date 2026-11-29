//! 根运动（root motion，M2 F03）：把动画轨道上的根位移提出来，交给运行时驱动实体。
//!
//! # 为什么需要它
//!
//! 没有根运动时，「走」这个动作的位移写在根轨道的关键帧里：姿态写回把根节点按轨道
//! 摆过去、世界矩阵跟着走，看起来在前进，但**实体自身的局部平移没变**。一旦游戏侧
//! 也按速度推实体（脚本运动学 / 位移控制器），两者叠加就是**滑步**；反过来只留轨道
//! 位移，实体又跟不上地面碰撞。F03 的口径是：**位移从轨道里取出来、由实体自己走**。
//!
//! # 归属（D21 FP4 = 来源 B：显式声明）
//!
//! - 场景侧 `assets[].anim.root_motion = { path, scale, yaw_only }` 显式点名哪条轨道算根；
//! - 只有声明了的实例才改行为，未声明的实例逐帧姿态与 F02 完全一致（判据③）；
//! - 位移在 `b1`（运行时侧）直写实体局部平移，用累积器积分；
//! - 与脚本运动学同时启用时**显式声明优先**，脚本那一步被丢弃并计数，不叠加（判据④）。
//!
//! # 剥离（判据②）
//!
//! 被消费的根轨道在第二遍姿态写回时**不再写平移**（旋转 / 缩放照写）。不剥就等于
//! 「姿态里走一遍 + 实体再走一遍」，双倍位移即滑步。本模块只负责**定位**被消费的绑定
//! （[`RootMotionFrame::stripped`]），真正跳过平移由 `scene::anim` 的写回落盘处执行。
//!
//! # 回绕（判据⑤）
//!
//! 循环片段回绕时 `time` 从 `duration` 跳回 `0`，直接相减会得到一大段负位移。这里把
//! 那一帧拆成 `[prev, 末帧] + [首帧, cur]` 两段求和，位移因此连续。
//!
//! # yaw_only（判据⑥）
//!
//! 只取相对旋转里的**绕 Y** 分量，俯仰 / 滚转被丢弃并计数（[`RootMotionState::yaw_discarded`]）。
//! 输出旋转因此恒为纯 Y 轴四元数（`x == z == 0`），实体不会被动作里的点头 / 侧倾带歪。
//!
//! # 为什么不进 `state_hash`
//!
//! 累积器与上一帧采样点是**运行期求值产物**，与 `animations` 的播放进度同性质（F02 的
//! 事件快照同样不入哈希）。`state_hash.rs` 在 F01/F02 之后只剩 1 行额度，装不下
//! 「path + scale + yaw_only」三字段的混合；硬塞一行会让哈希覆盖变成半截口径，
//! 故本卡按 F02 先例**不入哈希**，落盘口径由 `AnimDecl.root_motion` 的 serde 用例守。

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::anim::{AnimBinding, AnimClip};

/// 根运动缩放的缺省值（1.0 = 轨道单位即米）。
pub const DEFAULT_ROOT_SCALE: f32 = 1.0;

/// 判定「俯仰 / 滚转被丢弃」的阈值（弧度）。
///
/// 关键帧之间做 slerp 时，纯 yaw 片段也可能漏出 1e-6 量级的 x/z 分量；阈值取 1e-4
/// 弧度（约 0.006°）既不会把真实点头当成噪声，也不会让浮点碎屑污染计数。
const YAW_EPS: f32 = 1e-4;

/// 回绕判定的时间容差（秒）：`time` 比上一帧小出这么多才算绕了一圈。
///
/// 取 1e-6 而不是 0：`advance` 是 `time += dt * speed` 的累加，理论上 `rem_euclid`
/// 之后恰好落在 0，但 `dt` 本身是 `1/60` 这种除不尽的浮点数，用严格 `<` 会在
/// 「刚好等于」的边界上漏判。
const WRAP_EPS: f32 = 1e-6;

/// 场景侧声明的根运动（`assets[].anim.root_motion`）。
///
/// 字段顺序即落盘顺序：`path` 必填，`scale` / `yaw_only` 取缺省时不输出，
/// 因此既有场景重存后逐字节不变。
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct RootMotionDecl {
    /// 根轨道的节点路径（大小写不敏感，与 [`AnimClip::track_index`] 同口径）。
    ///
    /// 必须是**轨道路径**而不是场景节点名：绑定发生在导入期，轨道是资产的原始视图。
    pub path: String,
    /// 位移缩放，缺省 1.0。FBX 以厘米建模时填 0.01 即可换回米。
    #[serde(default = "default_scale", skip_serializing_if = "is_default_scale")]
    pub scale: f32,
    /// 是否只取绕 Y 的偏航（丢弃俯仰 / 滚转），缺省 false。
    #[serde(default, skip_serializing_if = "is_false")]
    pub yaw_only: bool,
}

fn default_scale() -> f32 {
    DEFAULT_ROOT_SCALE
}

fn is_default_scale(v: &f32) -> bool {
    (*v - DEFAULT_ROOT_SCALE).abs() < 1e-6
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl Default for RootMotionDecl {
    fn default() -> Self {
        Self {
            path: String::new(),
            scale: DEFAULT_ROOT_SCALE,
            yaw_only: false,
        }
    }
}

impl RootMotionDecl {
    /// 声明一条根轨道（缺省缩放 1.0、全旋转参与）。
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            ..Self::default()
        }
    }

    /// 改缩放（链式，测试与脚本用）。
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// 只取偏航（链式）。
    pub fn with_yaw_only(mut self, yaw_only: bool) -> Self {
        self.yaw_only = yaw_only;
        self
    }
}

/// 上一帧的采样末端（位置 + 旋转），用于求差分。
#[derive(Debug, Clone, Copy)]
struct PrevSample {
    position: Vec3,
    rotation: Quat,
}

/// 一帧根运动提取的结果。
///
/// `delta` 已乘上声明里的 `scale`，可直接当实体的本帧位移用。
#[derive(Debug, Clone, Copy)]
pub struct RootMotionFrame {
    /// 本帧位移（米，已缩放）。
    pub delta: Vec3,
    /// 本帧绕 Y 的偏航增量（弧度，无回绕跳变）。
    pub delta_yaw: f32,
    /// 本帧旋转增量：`yaw_only` 时是纯 Y 轴四元数（`x == z == 0`），否则是完整相对旋转。
    pub delta_rotation: Quat,
    /// 本帧是否发生了片段回绕（位移已按两段拼接，仍连续）。
    pub wrapped: bool,
    /// 被消费的绑定下标（`AnimInstance::bindings` 中的位置）；`None` = 没找到对应绑定。
    ///
    /// 写回时该绑定只写旋转 / 缩放、不写平移，避免与实体位移叠加。
    pub stripped: Option<u32>,
}

/// 实例级根运动运行期状态：声明 + 累积器 + 上一帧采样点。
///
/// 累积器用 `f64` 内部存放：`f32` 直接累加 120 帧 0.025 量级的位移，末位误差会
/// 逼近判据①的 1e-4 门槛；`f64` 累加再一次性折回 `f32`，误差只有 1e-7 量级。
#[derive(Debug, Clone, Default)]
pub struct RootMotionState {
    decl: Option<RootMotionDecl>,
    /// 缓存的轨道下标（`AnimClip::tracks` 中的位置）。
    track: Option<u32>,
    /// 上一帧采样末端；`None` = 尚未起步（首帧只记基准、不产位移）。
    prev: Option<PrevSample>,
    /// 当前缓存轨道所属片段名，用于切片段时重置基准。
    clip_name: Option<String>,
    accum_exact: [f64; 3],
    yaw_accum: f32,
    frames: u64,
    wraps: u64,
    yaw_discarded: u64,
    /// 「声明了但片段里查不到这条轨道」的帧数（诊断用，不 panic）。
    skipped: u64,
}

impl RootMotionState {
    /// 装一条声明（装配期调用）。清掉轨道缓存与差分基准，**保留**累积器：
    /// 换声明不该把已经走过的距离抹掉。
    pub fn set_decl(&mut self, decl: Option<RootMotionDecl>) {
        self.decl = decl;
        self.track = None;
        self.prev = None;
        self.clip_name = None;
    }

    pub fn decl(&self) -> Option<&RootMotionDecl> {
        self.decl.as_ref()
    }

    /// 当前命中的轨道下标。
    pub fn track(&self) -> Option<u32> {
        self.track
    }

    /// 累积位移（米，已缩放）。判据①对账的就是它。
    pub fn accum(&self) -> Vec3 {
        Vec3::new(
            self.accum_exact[0] as f32,
            self.accum_exact[1] as f32,
            self.accum_exact[2] as f32,
        )
    }

    /// 累积位移的 `f64` 原值（长跑对账用，避免 `f32` 折回丢精度）。
    pub fn accum_exact(&self) -> [f64; 3] {
        self.accum_exact
    }

    /// 累积偏航（弧度）。
    pub fn yaw(&self) -> f32 {
        self.yaw_accum
    }

    /// 产出过位移的帧数。
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 回绕次数。
    pub fn wraps(&self) -> u64 {
        self.wraps
    }

    /// 被 `yaw_only` 丢弃俯仰 / 滚转的帧数。
    pub fn yaw_discarded(&self) -> u64 {
        self.yaw_discarded
    }

    /// 声明了根轨道但片段里找不到的帧数。
    pub fn skipped(&self) -> u64 {
        self.skipped
    }

    /// 把累积器清零（传送 / 重置实体时调用，避免下一帧补一大段位移）。
    pub fn reset_accum(&mut self) {
        self.accum_exact = [0.0; 3];
        self.yaw_accum = 0.0;
        self.frames = 0;
        self.wraps = 0;
        self.yaw_discarded = 0;
        self.prev = None;
    }

    /// 提取一帧：按 `(prev_time, time)` 求根轨道的位移增量并累积。
    ///
    /// 返回 `None` 的三种情形都不产位移、也不改累积器：
    /// ① 没声明根运动；② 声明的路径在片段里查不到；③ `time` 处采样为空（轨道没有关键帧）。
    pub fn step(
        &mut self,
        prev_time: f32,
        time: f32,
        clip: &AnimClip,
        bindings: &[AnimBinding],
    ) -> Option<RootMotionFrame> {
        let decl = self.decl.clone()?;
        let index = self.resolve_track(&decl, clip)?;
        let track = clip.tracks.get(index as usize)?;
        let cur = track.sample(time)?;

        // 切片段：姿态本身就可能跳变，这一帧只重设基准，不产位移
        let switched = self.clip_name.as_deref() != Some(clip.name.as_str());
        self.clip_name = Some(clip.name.clone());
        let prev = if switched { None } else { self.prev };

        let (mut delta_pos, delta_rotation, wrapped) = match prev {
            None => (Vec3::ZERO, Quat::IDENTITY, false),
            Some(prev) => self.diff(prev, prev_time, time, clip, track, cur),
        };
        delta_pos *= decl.scale;

        // yaw_only：丢掉俯仰 / 滚转，只留绕 Y
        let (mut yaw, pitch, roll) = delta_rotation.to_euler(EulerRot::YXZ);
        let delta_rotation = if decl.yaw_only {
            if pitch.abs() > YAW_EPS || roll.abs() > YAW_EPS {
                self.yaw_discarded += 1;
            }
            Quat::from_rotation_y(yaw)
        } else {
            delta_rotation
        };
        if yaw.abs() <= YAW_EPS {
            // 归零抹掉 -0.0 / 1e-9 这类碎屑，脚本侧拿到的偏航才是可比较的
            yaw = 0.0;
        }

        if prev.is_some() {
            self.accum_exact[0] += delta_pos.x as f64;
            self.accum_exact[1] += delta_pos.y as f64;
            self.accum_exact[2] += delta_pos.z as f64;
            self.yaw_accum += yaw;
            self.frames += 1;
            if wrapped {
                self.wraps += 1;
            }
        }
        self.prev = Some(PrevSample {
            position: cur.position,
            rotation: cur.rotation,
        });

        Some(RootMotionFrame {
            delta: delta_pos,
            delta_yaw: yaw,
            delta_rotation,
            wrapped,
            stripped: strip_target(bindings, index, &decl.path),
        })
    }

    /// 求 `(prev → cur)` 的位移 / 旋转增量，回绕时拆两段。
    fn diff(
        &self,
        prev: PrevSample,
        prev_time: f32,
        time: f32,
        clip: &AnimClip,
        track: &crate::anim::AnimTrack,
        cur: crate::Transform,
    ) -> (Vec3, Quat, bool) {
        let wrapped = time + WRAP_EPS < prev_time;
        if !wrapped {
            return (
                cur.position - prev.position,
                prev.rotation.inverse() * cur.rotation,
                false,
            );
        }
        // 回绕：`prev → 片段末` 与 `片段首 → cur` 两段相加
        let end = track.sample(clip.duration).unwrap_or(cur);
        let start = track.sample(0.0).unwrap_or(cur);
        let pos = (end.position - prev.position) + (cur.position - start.position);
        let rot =
            (prev.rotation.inverse() * end.rotation) * (start.rotation.inverse() * cur.rotation);
        (pos, rot, true)
    }

    /// 解析轨道下标：缓存命中要求「下标还是那条路径」，否则按路径重查（大小写不敏感）。
    fn resolve_track(&mut self, decl: &RootMotionDecl, clip: &AnimClip) -> Option<u32> {
        let cached = self.track.filter(|i| {
            clip.tracks
                .get(*i as usize)
                .is_some_and(|t| t.node_path.eq_ignore_ascii_case(&decl.path))
        });
        let index = cached.or_else(|| clip.track_index(&decl.path));
        match index {
            Some(i) => {
                self.track = Some(i);
                Some(i)
            }
            None => {
                self.track = None;
                self.prev = None;
                self.skipped += 1;
                None
            }
        }
    }
}

/// 找到「被消费的根轨道」对应的绑定下标。
///
/// 先按轨道下标精确匹配（最稳），退回路径匹配（同一骨架的另一个片段下标会变）。
/// 匹配不到说明这条根轨道没有绑定到任何节点：位移仍然累积，但姿态侧无物可剥。
fn strip_target(bindings: &[AnimBinding], track: u32, path: &str) -> Option<u32> {
    bindings
        .iter()
        .position(|b| b.track == track)
        .or_else(|| {
            bindings
                .iter()
                .position(|b| b.path.eq_ignore_ascii_case(path))
        })
        .map(|i| i as u32)
}
