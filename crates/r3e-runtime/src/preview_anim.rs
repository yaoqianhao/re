//! 内嵌预览的动画快照与控制命令类型（从 `preview_host.rs` 拆出，路径经其 re-export 保持兼容）。

/// 内嵌预览里的一条动画实例（只读快照，供启动器的动画面板用）。
///
/// 「复数」指的是同一模型可以有多条实例：每个资产实例一条节点动画（各自带一份可切换
/// 片段表），weights-only 资产另有一条 morph 实例。启动器只认这份快照，不直接摸 `Scene`。
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewAnimation {
    /// 实例名（`<资产前缀>/<片段名>`）：播放控制与切片段都按它寻址。
    pub instance: String,
    /// 当前片段名。
    pub clip: String,
    /// 当前片段时长（秒）。
    pub duration: f32,
    /// 播放头（秒，已按循环规则取模）。
    pub time: f32,
    pub playing: bool,
    pub speed: f32,
    pub looping: bool,
    /// 该实例所属前缀下的全部可切换片段名（含当前片段）。
    pub clips: Vec<String>,
    /// 权重（morph）实例：换片段走 `Scene::set_morph_clip`，节点动画走 `set_anim_clip`。
    pub morph: bool,
}

/// 预览动画的一次控制（启动器面板 → 场景）。
///
/// 控件本来就是离散动作，所以按「一次一件事」下发；`instance` 是
/// [`PreviewAnimation::instance`]，不用下标——重载场景后下标会变、名字不会。
#[derive(Debug, Clone, PartialEq)]
pub enum PreviewAnimCommand {
    /// 播放 / 暂停（暂停保留当前播放头）。
    Play { instance: String, playing: bool },
    /// 播放速度（负值倒放）。
    Speed { instance: String, speed: f32 },
    /// 是否循环。
    Looping { instance: String, looping: bool },
    /// 跳到指定时间（秒）。
    Time { instance: String, time: f32 },
    /// 换片段（时间归零并恢复播放，与 `Scene::set_anim_clip` 同口径）。
    Clip { instance: String, clip: String },
}

impl super::preview_host::PreviewHost {
    /// 是否有正在播放的动画实例（不分配、不克隆快照；视口空闲降频用）。
    ///
    /// `speed == 0` 的实例画面上不会变化，不算「需要连续重绘」。
    pub fn has_playing_animation(&self) -> bool {
        self.with_scene(|scene| {
            scene
                .animations
                .iter()
                .any(|inst| inst.playing && inst.speed.abs() > 1e-6)
                || scene
                    .morph_anims
                    .iter()
                    .any(|inst| inst.playing && inst.speed.abs() > 1e-6)
        })
    }

    /// 粒子是否处于播放态（存在特效实例且未暂停）。
    pub fn particles_playing(&self) -> bool {
        self.particles
            .as_ref()
            .is_some_and(|particles| !particles.paused())
    }
}
