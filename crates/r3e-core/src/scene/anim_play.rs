//! 播放控制（B1）：节点动画实例与 morph 权重实例共用一套名称解析。
//!
//! 拆出 `anim.rs` 的原因：`scene/anim.rs` 已接近 `xtask` lint-size 的 800 行阈值，而
//! 这一组方法只做「解析名字 → 改运行期状态」，与逐帧采样 / 写回没有共享逻辑。
//!
//! ## 空名口径（方案 §15.1-3 的收口）
//!
//! * **共用播放控制入口**（`play_anim` / `stop_anim` / `set_anim_speed` /
//!   `set_anim_looping` / `set_anim_time` / `anim_time` / `anim_playing`）
//!   的**空名只认第一个节点动画实例**，不回落 morph。
//!   理由：空名回落会让「有节点动画的资产」与「只有 morph 的资产」在同一次调用上
//!   作用到不同种类的对象 —— 同一个脚本换一个资产就从「停骨架」变成「停权重」，
//!   这种分叉比「空名不支持 morph」更难排查。weights-only 资产请用实例名
//!   （`anims()` 现在会列出它）或 [`Scene::set_morph_clip`]。
//! * **morph 专属入口**（[`Scene::set_morph_clip`] / [`Scene::morph_anim`]）的空名
//!   取第一个 morph 实例：这些函数只作用于 morph，不存在「作用到哪种对象」的歧义。
//!
//! ## 同前缀同步
//!
//! 非空名命中任一实例后，**同前缀**（`<资产名>/`）的另一类实例一起受控：节点动画与
//! 权重动画是同一个资产的两半，只动一半会错位（`stop_anim("X/Idle")` 之后权重还在
//! 自己往前跑）。

use super::*;
use crate::anim::MorphAnimInstance;

/// 实例名前缀：`<资产名>/<片段名>` 去掉最后一段；没有 `/` 时整串就是前缀。
fn prefix_of(instance_name: &str) -> String {
    match instance_name.rsplit_once('/') {
        Some((prefix, _)) => prefix.to_string(),
        None => instance_name.to_string(),
    }
}

impl Scene {
    /// 按名字找 morph 权重实例（名字或当前片段名，大小写不敏感）。
    ///
    /// 空名取第一个 —— 本函数只作用于 morph，不存在「作用到哪种对象」的歧义；
    /// 共用播放控制入口的空名口径见本文件头部。
    pub fn morph_anim(&self, name: &str) -> Option<&MorphAnimInstance> {
        if name.is_empty() {
            return self.morph_anims.first();
        }
        self.morph_anims
            .iter()
            .find(|m| m.name == name || m.clip.name.eq_ignore_ascii_case(name))
    }

    pub fn morph_anim_mut(&mut self, name: &str) -> Option<&mut MorphAnimInstance> {
        if name.is_empty() {
            return self.morph_anims.first_mut();
        }
        self.morph_anims
            .iter_mut()
            .find(|m| m.name == name || m.clip.name.eq_ignore_ascii_case(name))
    }

    /// 该资产前缀下全部可切换的 morph 片段名，按名称排序（脚本 `morph_clips`）。
    ///
    /// 与 [`Scene::anim_clip_names`] 同一套前缀口径：只认 `<prefix>/` 开头的实例名，
    /// 因此空前缀返回空表（不会「把所有资产的片段都算成同一个前缀」）。
    pub fn morph_clip_names(&self, prefix: &str) -> Vec<String> {
        let head = format!("{prefix}/");
        let mut out: Vec<String> = Vec::new();
        for inst in &self.morph_anims {
            if !inst.name.starts_with(&head) {
                continue;
            }
            for clip in &inst.clips {
                if !out.iter().any(|name| name == &clip.name) {
                    out.push(clip.name.clone());
                }
            }
        }
        out.sort();
        out
    }

    /// 把 morph 实例切到同一资产的另一条权重片段（脚本 `set_morph_clip`）。
    ///
    /// 为什么不复用 [`Scene::set_anim_clip`]：那条入口经 `find_anim_clip` →
    /// `anim_instance` 解析，weights-only 资产的 `animations` 是空的，永远返回
    /// `false`（方案 §15.1-3）。这里的可切换表挂在 morph 实例自己的 `clips` 上。
    ///
    /// 切片段**时间归零并恢复播放**（与节点动画换片段同口径）。
    pub fn set_morph_clip(&mut self, instance: &str, clip_name: &str) -> bool {
        let Some(inst) = self.morph_anim_mut(instance) else {
            return false;
        };
        match inst.find_clip(clip_name) {
            Some(clip) => {
                inst.set_clip(clip);
                true
            }
            None => false,
        }
    }

    /// 名称 → 实例前缀；两者都查不到返回 `None`。
    ///
    /// 空名只解析第一个节点动画实例（口径见本文件头部）。
    fn anim_prefix(&self, name: &str) -> Option<String> {
        let instance_name = if name.is_empty() {
            self.animations.first().map(|a| a.name.as_str())
        } else {
            self.anim_instance(name)
                .map(|a| a.name.as_str())
                .or_else(|| self.morph_anim(name).map(|m| m.name.as_str()))
        }?;
        Some(prefix_of(instance_name))
    }

    /// 四个「只改一个字段」的控制入口的共用实现：名称解析 + 同前缀 morph 同步。
    fn with_anim_target(
        &mut self,
        name: &str,
        node_op: impl Fn(&mut AnimInstance),
        morph_op: impl Fn(&mut MorphAnimInstance),
    ) -> bool {
        let Some(prefix) = self.anim_prefix(name) else {
            return false;
        };
        let head = format!("{prefix}/");
        let mut hit = false;
        for inst in &mut self.animations {
            if inst.name == name || inst.name.starts_with(&head) {
                node_op(inst);
                hit = true;
            }
        }
        for inst in &mut self.morph_anims {
            if inst.name == name || inst.name.starts_with(&head) {
                morph_op(inst);
                hit = true;
            }
        }
        hit
    }

    /// 同前缀的 morph 实例跟着换片段。
    ///
    /// **只有该资产确有同名权重片段时才换**：节点片段表与权重片段表本来就可以不同名，
    /// 「节点动画换了 idle → run」不该顺手把表情片段改成不存在的那条。
    fn sync_morph_clip(&mut self, prefix: &str, clip_name: &str) -> bool {
        let head = format!("{prefix}/");
        let mut hit = false;
        for inst in &mut self.morph_anims {
            if !inst.name.starts_with(&head) {
                continue;
            }
            if let Some(clip) = inst.find_clip(clip_name) {
                inst.set_clip(clip);
                hit = true;
            }
        }
        hit
    }

    /// 播放（从当前时间继续）。返回是否命中实例。
    pub fn play_anim(&mut self, name: &str) -> bool {
        self.with_anim_target(name, |i| i.playing = true, |m| m.playing = true)
    }

    /// 暂停并保留当前时间。
    ///
    /// 同前缀的 morph 实例一起暂停 —— 权重停在那一刻的样子，「冻结」才有意义。
    pub fn stop_anim(&mut self, name: &str) -> bool {
        self.with_anim_target(name, |i| i.playing = false, |m| m.playing = false)
    }

    /// 设置播放速度（负值为倒放）。
    pub fn set_anim_speed(&mut self, name: &str, speed: f32) -> bool {
        self.with_anim_target(name, |i| i.speed = speed, |m| m.speed = speed)
    }

    /// 设置是否循环。
    pub fn set_anim_looping(&mut self, name: &str, looping: bool) -> bool {
        self.with_anim_target(name, |i| i.looping = looping, |m| m.looping = looping)
    }

    /// 跳转到指定时间（秒）。超出片段范围时按循环/钳制规则处理。
    ///
    /// 同时同步同资产（同前缀）的 morph / 颜色轨道实例——三类轨道在
    /// `asset_scene` 里共用 `AnimDecl`，跳相位必须一起跳，否则颜色与姿态错位。
    pub fn set_anim_time(&mut self, name: &str, time: f32) -> bool {
        let Some(prefix) = self.anim_prefix(name) else {
            return false;
        };
        let head = format!("{prefix}/");
        let mut hit = false;
        for inst in &mut self.animations {
            if inst.name == name || inst.name.starts_with(&head) {
                inst.time = time;
                hit = true;
            }
        }
        for inst in &mut self.morph_anims {
            if inst.name == name || inst.name.starts_with(&head) {
                inst.time = time;
                hit = true;
            }
        }
        for inst in &mut self.color_anims {
            if inst.name.starts_with(&head) {
                inst.time = time;
            }
        }
        hit
    }

    /// 查询播放时间（秒），未命中返回 `None`。
    pub fn anim_time(&self, name: &str) -> Option<f32> {
        if let Some(inst) = self.anim_instance(name) {
            return Some(inst.sample_time());
        }
        if name.is_empty() {
            return None;
        }
        self.morph_anim(name).map(|m| m.time)
    }

    /// 是否在播放（节点动画实例优先，其次 morph）。
    pub fn anim_playing(&self, name: &str) -> bool {
        if let Some(inst) = self.anim_instance(name) {
            return inst.playing;
        }
        if name.is_empty() {
            return false;
        }
        self.morph_anim(name).map(|m| m.playing).unwrap_or(false)
    }

    /// 当前片段名（节点动画实例优先，其次 morph）；未命中返回空串。
    pub fn anim_clip_name(&self, name: &str) -> String {
        if let Some(inst) = self.anim_instance(name) {
            return inst.clip.name.clone();
        }
        if name.is_empty() {
            return String::new();
        }
        self.morph_anim(name)
            .map(|m| m.clip_name().to_string())
            .unwrap_or_default()
    }

    /// 把实例切换到同一资产的另一个片段（如 idle → run → atk）。
    ///
    /// 实例名形如 `<资产名>/<片段名>`，片段名从该资产已登记的片段里按名字（大小写不敏感）查找，
    /// 因此脚本可以写 `set_anim_clip("tirger/idle_loop", "run_loop")`。
    ///
    /// 只对**节点动画实例**生效：weights-only 资产请用 [`Scene::set_morph_clip`]。
    /// 同前缀的 morph 实例会跟着换到同名权重片段（存在时）。
    pub fn set_anim_clip(&mut self, instance: &str, clip_name: &str) -> bool {
        let Some(clip) = self.find_anim_clip(instance, clip_name) else {
            return false;
        };
        let Some(prefix) = self.anim_instance(instance).map(|a| prefix_of(&a.name)) else {
            return false;
        };
        if let Some(inst) = self.anim_instance_mut(instance) {
            inst.set_clip(clip);
        }
        self.sync_morph_clip(&prefix, clip_name);
        true
    }

    /// 带交叉淡入地切换片段，`duration` 为过渡秒数（`<= 0` 等价 [`Self::set_anim_clip`]）。
    ///
    /// morph 侧没有交叉淡入（权重是标量、逐帧全量写出），同前缀的权重片段一律硬切。
    pub fn set_anim_clip_fade(&mut self, instance: &str, clip_name: &str, duration: f32) -> bool {
        let Some(clip) = self.find_anim_clip(instance, clip_name) else {
            return false;
        };
        let Some(prefix) = self.anim_instance(instance).map(|a| prefix_of(&a.name)) else {
            return false;
        };
        if let Some(inst) = self.anim_instance_mut(instance) {
            inst.cross_fade(clip, duration);
        }
        self.sync_morph_clip(&prefix, clip_name);
        true
    }
}
