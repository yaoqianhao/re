//! 动画播放 / 顶点形变 / 表情互斥 / 逐实例形状掩码。
//!
//! 由 M0-S2 从单体 `api.rs` 原样搬入，闭包体未做任何改写。

use super::*;

/// 注册「动画播放 / 顶点形变 / 表情互斥 / 逐实例形状掩码」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // ---------------- 动画（P3） ----------------
    // 一个「动画实例」= 一个资产实例 + 一个片段（导入时建好，名字为 `<资产名>/<片段名>`）。
    // 脚本侧只操作实例，不直接碰轨道；`anim_of(node)` 用于从骨骼节点反查它属于哪个实例。
    let c = ctx.clone();
    engine.register_fn("anims", move || -> Array {
        c.doc
            .borrow()
            .anim_names()
            .into_iter()
            .map(Dynamic::from)
            .collect()
    });

    let c = ctx.clone();
    engine.register_fn("anim_count", move || -> i64 {
        // 节点动画 + morph 权重实例：weights-only 资产只有后者，只数前者会报 0。
        c.doc.borrow().anim_count() as i64
    });

    let c = ctx.clone();
    engine.register_fn("anim_of", move |node: &str| -> String {
        let s = c.doc.borrow();
        let Some(id) = s.find_id(node) else {
            return String::new();
        };
        for inst in &s.animations {
            if inst.bindings.iter().any(|b| b.node == id) {
                return inst.name.clone();
            }
        }
        String::new()
    });

    let c = ctx.clone();
    engine.register_fn("play_anim", move |name: &str| -> bool {
        c.write(|s| s.play_anim(name))
    });

    let c = ctx.clone();
    engine.register_fn("stop_anim", move |name: &str| -> bool {
        c.write(|s| s.stop_anim(name))
    });

    let c = ctx.clone();
    engine.register_fn("set_anim_speed", move |name: &str, speed: f64| -> bool {
        c.write(|s| s.set_anim_speed(name, f32_of(speed)))
    });

    let c = ctx.clone();
    engine.register_fn("set_anim_time", move |name: &str, t: f64| -> bool {
        c.write(|s| s.set_anim_time(name, f32_of(t)))
    });

    let c = ctx.clone();
    engine.register_fn("anim_time", move |name: &str| -> f64 {
        c.doc
            .borrow()
            .anim_time(name)
            .map(|t| t as f64)
            .unwrap_or(0.0)
    });

    let c = ctx.clone();
    engine.register_fn(
        "set_anim_looping",
        move |name: &str, looping: bool| -> bool { c.write(|s| s.set_anim_looping(name, looping)) },
    );

    let c = ctx.clone();
    engine.register_fn("anim_playing", move |name: &str| -> bool {
        c.doc.borrow().anim_playing(name)
    });

    // ---------------- 顶点形变（扩展三十六） ----------------
    //
    // 脚本侧只做「登记绑定 + 改权重」两件事：形变在顶点着色器里算，
    // 权重变了下一帧就生效，不需要重建网格或重传缓冲。

    let c = ctx.clone();
    engine.register_fn("morph_bind", move |name: &str, target_count: i64| -> bool {
        if target_count <= 0 {
            return false;
        }
        c.write(|s| s.bind_morph_by_name(name, target_count as usize))
    });

    let c = ctx.clone();
    engine.register_fn(
        "morph_set",
        move |name: &str, index: i64, weight: f64| -> bool {
            if index < 0 {
                return false;
            }
            c.write(|s| s.set_morph_weight_by_name(name, index as usize, f32_of(weight)))
        },
    );

    let c = ctx.clone();
    engine.register_fn("morph_reset", move |name: &str| -> bool {
        c.write(|s| s.reset_morph(name))
    });

    let c = ctx.clone();
    engine.register_fn("morph_weight", move |name: &str, index: i64| -> f64 {
        if index < 0 {
            return -1.0;
        }
        c.doc
            .borrow()
            .morph_weight_by_name(name, index as usize)
            .map(|w| w as f64)
            .unwrap_or(-1.0)
    });

    let c = ctx.clone();
    engine.register_fn("morph_count", move |name: &str| -> i64 {
        c.doc
            .borrow()
            .morph_target_count(name)
            .map(|n| n as i64)
            .unwrap_or(-1)
    });

    // 权重是否全部为 0（渲染层据此跳过整段形变路径）。
    let c = ctx.clone();
    engine.register_fn("morph_active", move |name: &str| -> bool {
        let s = c.doc.borrow();
        s.find_id(name)
            .and_then(|node| s.morph_of(node))
            .map(|m| m.is_active())
            .unwrap_or(false)
    });

    // ---------------- 表情互斥（扩展三十八） ----------------
    //
    // 把若干形状划进同一个组，组内权重和超过 1 时渲染层等比压回 1。
    // 脚本里 group 写 -1 即「取出该形状」（对应 `NO_EXCLUSIVE_GROUP` 哨兵）。

    let c = ctx.clone();
    engine.register_fn(
        "morph_exclusive",
        move |name: &str, index: i64, group: i64| -> bool {
            if index < 0 || group < -1 || group > u8::MAX as i64 {
                return false;
            }
            let slot = if group < 0 {
                NO_EXCLUSIVE_GROUP
            } else {
                group as u8
            };
            c.write(|s| s.set_morph_exclusive_by_name(name, index as usize, slot))
        },
    );

    let c = ctx.clone();
    engine.register_fn("morph_group", move |name: &str, index: i64| -> i64 {
        if index < 0 {
            return -1;
        }
        match c.doc.borrow().morph_exclusive_by_name(name, index as usize) {
            Some(group) => group as i64,
            None => -1,
        }
    });

    // 归一化后的权重：与渲染层剔除吃的是同一份数，可直接断言「被压回 1」
    let c = ctx.clone();
    engine.register_fn("morph_norm", move |name: &str, index: i64| -> f64 {
        if index < 0 {
            return -1.0;
        }
        match c
            .doc
            .borrow()
            .morph_normalized_weight_by_name(name, index as usize)
        {
            Some(w) => w as f64,
            None => -1.0,
        }
    });

    // ---------------- 逐实例形状掩码（扩展四十） ----------------
    //
    // 同一个网格可以有十几个实例，各用一套形状子集：掩码第 i 位 = 形状 i 启用。
    // 掩码关空的实例整段摘掉形变（`morph_count` 写 0），半掩的实例权重按掩码归零。

    // 整块写掩码，返回生效值；没有绑定返回 -1。
    //
    // B4：掩码门面已扩到 64 位（与 `MORPH_SLOT_CAPACITY` 等宽），但脚本侧是 i64 ——
    // 第 63 位会让值变负、与「没有绑定 = -1」撞车。因此：
    // * 写入只接受 `0..=i64::MAX`（覆盖槽 0..62；槽 63 用 `morph_show` 单形状入口）；
    // * 读取遇到第 63 位启用时返回 **-2**（明确的「超出脚本可表达范围」），不再静默截断。
    //
    // B4 修订：出现 ≥ 网格形状数的位是**运行期错误**，不是裁剪 —— 静默裁掉高位
    // 会让调用方以为掩码写上了，渲染层只看到低几位。整次拒绝、掩码不动、错误里带原因。
    let c = ctx.clone();
    engine.register_fn(
        "morph_mask_set",
        move |name: &str, mask: i64| -> Result<i64, Box<rhai::EvalAltResult>> {
            if mask < 0 {
                return Ok(-1);
            }
            match c.write(|s| s.set_morph_mask_by_name(name, mask as u64)) {
                Ok(effective) => Ok(effective as i64),
                Err(r3e_core::MaskSetError::NoBinding) => Ok(-1),
                Err(err) => Err(Box::new(rhai::EvalAltResult::ErrorRuntime(
                    format!("morph_mask_set(`{name}`)：{err}").into(),
                    rhai::Position::NONE,
                ))),
            }
        },
    );

    let c = ctx.clone();
    engine.register_fn("morph_mask", move |name: &str| -> i64 {
        match c.doc.borrow().morph_mask_by_name(name) {
            Some(mask) if mask & (1u64 << 63) != 0 => -2,
            Some(mask) => mask as i64,
            None => -1,
        }
    });

    // 单个形状开 / 关：脚本里写这个比算位运算直观
    let c = ctx.clone();
    engine.register_fn(
        "morph_show",
        move |name: &str, index: i64, enabled: bool| -> bool {
            if index < 0 {
                return false;
            }
            c.write(|s| s.set_morph_shape_enabled_by_name(name, index as usize, enabled))
        },
    );

    let c = ctx.clone();
    engine.register_fn("morph_visible", move |name: &str, index: i64| -> bool {
        if index < 0 {
            return false;
        }
        c.doc
            .borrow()
            .morph_shape_enabled_by_name(name, index as usize)
            .unwrap_or(false)
    });

    let c = ctx.clone();
    engine.register_fn("anim_info", move |name: &str| -> String {
        let s = c.doc.borrow();
        if let Some(a) = s.anim_instance(name) {
            return format!(
                "{} / 片段 {} / {} 轨道 / 时长 {:.2}s / 当前 {:.2}s / 速度 {} / {} / {}",
                a.name,
                a.clip.name,
                a.track_count(),
                a.clip.duration,
                a.sample_time(),
                a.speed,
                if a.looping { "循环" } else { "单次" },
                if a.playing { "播放中" } else { "已暂停" }
            );
        }
        // morph 权重实例：没有绑定/轨道混合，读数只有「几目标 / 时长 / 当前时间」。
        if let Some(m) = s.morph_anim(name) {
            return format!(
                "{} / 权重片段 {} / {} 轨 / 时长 {:.2}s / 当前 {:.2}s / 速度 {} / {} / {}",
                m.name,
                m.clip.name,
                m.clip.track_count(),
                m.clip.duration,
                m.time,
                m.speed,
                if m.looping { "循环" } else { "单次" },
                if m.playing { "播放中" } else { "已暂停" }
            );
        }
        format!("没有名为 `{name}` 的动画实例")
    });

    let c = ctx.clone();
    engine.register_fn("anim_clip", move |name: &str| -> String {
        c.doc.borrow().anim_clip_name(name)
    });

    // 切片段：同一骨架的不同动作共用一个实例，避免重复 spawn 节点树。
    let c = ctx.clone();
    engine.register_fn("set_anim_clip", move |inst: &str, clip: &str| -> bool {
        c.write(|s| s.set_anim_clip(inst, clip))
    });

    // 带交叉淡入地切片段：`dur` 秒内旧动作逐渐淡出，避免 idle→run 这类切换硬跳。
    let c = ctx.clone();
    engine.register_fn(
        "set_anim_clip_fade",
        move |inst: &str, clip: &str, dur: f64| -> bool {
            c.write(|s| s.set_anim_clip_fade(inst, clip, dur as f32))
        },
    );

    // 过渡进度（新动作权重，1.0 = 已完成/无过渡），供脚本做状态机与日志验收。
    let c = ctx.clone();
    engine.register_fn("anim_fade", move |inst: &str| -> f64 {
        c.doc
            .borrow()
            .anim_fade_weight(inst)
            .map(|w| w as f64)
            .unwrap_or(1.0)
    });

    // 正在淡出的旧动作名（无过渡为空串）。
    let c = ctx.clone();
    engine.register_fn("anim_fade_from", move |inst: &str| -> String {
        c.doc.borrow().anim_fade_source(inst)
    });

    let c = ctx.clone();
    engine.register_fn("anim_clips", move |prefix: &str| -> Array {
        c.doc
            .borrow()
            .anim_clip_names(prefix)
            .into_iter()
            .map(Into::into)
            .collect()
    });

    // ---------------- morph 权重片段（B1，方案 §15.2 P3-1） ----------------
    //
    // weights-only 资产（`MorphStressTest` 一类的 `weights` 通道）的 `animations` 是空的，
    // `set_anim_clip` 经 `anim_instance` 解析永远返回 false。片段表挂在 morph 实例自己
    // 身上，所以切换要走这两条：`morph_clips(prefix)` 看有哪些、`set_morph_clip` 换。
    let c = ctx.clone();
    engine.register_fn("morph_clips", move |prefix: &str| -> Array {
        c.doc
            .borrow()
            .morph_clip_names(prefix)
            .into_iter()
            .map(Into::into)
            .collect()
    });

    // 切到同一资产的另一条权重片段：时间归零并恢复播放（与节点动画换片段同口径）。
    let c = ctx.clone();
    engine.register_fn("set_morph_clip", move |inst: &str, clip: &str| -> bool {
        c.write(|s| s.set_morph_clip(inst, clip))
    });
}
