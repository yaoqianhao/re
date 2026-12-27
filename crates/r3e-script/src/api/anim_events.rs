//! 动画事件队列与两骨骼 IK 的脚本面（`M2 F05`）。
//!
//! 两个子域同处一个文件，因为它们共享同一条性质：**逐帧求值产物，不进落盘、不进
//! `state_hash`**。事件队列由 `update_animations` 写、脚本读（诊断流）；IK 声明由脚本
//! 写、`apply_foot_ik` 读（下一帧的输入）。所以这里只做「搬」：
//!
//! - 事件侧三个命令全是只读（`c.doc.borrow()`）：读不消费、不清空，脚本每帧读同一个
//!   快照不会让别的消费者漏事件；队列的帧内清空仍只由 `update_animations` 负责。
//! - IK 侧命令里只有 `anim_ik_set_chain` / `anim_ik_clear` / `anim_ik_set_enabled` 是写
//!   （`c.write`），且只改声明表与运行期开关，不解算、不碰姿态——IK 本体在独立 crate
//!   `r3e-anim-ik`，场景绑定在 `r3e_core::scene::anim_ik`。
//!
//! 实例名一律沿用 [`r3e_core::AnimInstance::name`]（`<资产名>/<片段名>`）；实例不存在
//! 时读命令给空 / 全零，写命令给 `false`，脚本据此判断该不该先建实例。

use r3e_core::anim_event_fire::FiredEvent;
use r3e_core::anim_ik::{IkChainDecl, IkStats};

use super::*;

/// 注册「动画事件队列 / 脚部 IK」域的脚本函数。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // ---------------- 动画事件队列（判据①③） ----------------
    //
    // 用法：宿主在 `update_animations` 之后读一帧事件，按 `name` 派发音效 / 特效；
    // `anim_event_overflow` 非零说明这一帧事件超过 `ANIM_EVENT_FRAME_CAP` 被丢弃过，
    // 属于场景配错了事件密度，该报而不是该补。

    // 全量快照：所有实例、实例序 + 声明序。
    let c = ctx.clone();
    engine.register_fn("anim_events", move || -> Array {
        let s = c.doc.borrow();
        s.anim_events().iter().map(event_map).collect()
    });

    // 单实例过滤（重载）：只留 `instance` 一个实例的事件，便于按实体派发。
    let c = ctx.clone();
    engine.register_fn("anim_events", move |inst: &str| -> Array {
        let s = c.doc.borrow();
        s.anim_events()
            .iter()
            .filter(|e| e.instance == inst)
            .map(event_map)
            .collect()
    });

    // 累计溢出条数（跨帧不清零的故障计数）。
    let c = ctx.clone();
    engine.register_fn("anim_event_overflow", move || -> i64 {
        c.doc.borrow().anim_event_overflow() as i64
    });

    // ---------------- 脚部 IK 声明与诊断（判据④⑤⑥） ----------------

    // 读声明：实例不存在时给空数组（与「链没声明」在脚本里同样是 `len() == 0`）。
    let c = ctx.clone();
    engine.register_fn("anim_ik_chains", move |inst: &str| -> Array {
        let chains = c.doc.borrow().anim_ik_chains(inst).unwrap_or_default();
        chains.iter().map(chain_map).collect()
    });

    // 写声明：追加一条腿链（髋 / 膝 / 脚三路径相同则原位替换）。
    let c = ctx.clone();
    engine.register_fn(
        "anim_ik_set_chain",
        move |inst: &str,
              hip: &str,
              knee: &str,
              foot: &str,
              ground_offset: f64,
              weight: f64|
              -> bool {
            let chain = IkChainDecl::new(hip, knee, foot)
                .with_offset(f32_of(ground_offset))
                .with_weight(f32_of(weight));
            c.write(|s| s.anim_ik_set_chain(inst, chain))
        },
    );

    // 清空声明：`ik` 回到「未声明」，下一帧起本实例不再参与解算；计数保留供对账。
    let c = ctx.clone();
    engine.register_fn("anim_ik_clear", move |inst: &str| -> bool {
        c.write(|s| s.anim_ik_clear(inst))
    });

    // 读 IK 总开关（实例不存在给 false）。
    let c = ctx.clone();
    engine.register_fn("anim_ik_enabled", move |inst: &str| -> bool {
        c.doc.borrow().anim_ik_enabled(inst)
    });

    // 写 IK 总开关：关闭后下一帧起不再解算，并把上一帧写回前的姿态还原一次；计数保留。
    let c = ctx.clone();
    engine.register_fn("anim_ik_set_enabled", move |inst: &str, on: bool| -> bool {
        c.write(|s| s.anim_ik_set_enabled(inst, on))
    });

    // 读计数：一次摊平十个字段，省得脚本连调十次访问器。
    let c = ctx.clone();
    engine.register_fn("anim_ik_stats", move |inst: &str| -> Map {
        stats_map(&c.doc.borrow().anim_ik_stats(inst).unwrap_or_default())
    });

    // 读第 N 条腿链本帧实际用的脚掌厚度（米）。F09 起脚踝目标高度是
    // 「地表 + 厚度 + ground_offset」，判据要拿真实厚度对账，而不是脚本里再抄一份常量；
    // 实例 / 链不存在或本帧没解算时给 0，与「厚度确实是 0」在 HUD 上同样是 0。
    let c = ctx.clone();
    engine.register_fn("anim_ik_sole", move |inst: &str, chain: i64| -> f64 {
        if chain < 0 {
            return 0.0;
        }
        c.doc
            .borrow()
            .anim_ik_sole(inst, chain as usize)
            .unwrap_or(0.0) as f64
    });
}

/// 一条已触发事件 → 脚本 Map（`instance` / `clip` / `frame` / `name` / `payload` / `mode`）。
///
/// `payload` 缺失时给空串：脚本侧判空即可，不必再区分「没有载荷」与「载荷为空」。
/// `mode` 同理：空串即「这条事件不切模式」，非空时脚本可以自己
/// 由低层 `CharacterHost`（保留的 legacy 边界）消费，词表见 `r3e_core::character`。
fn event_map(e: &FiredEvent) -> Dynamic {
    let mut out = Map::new();
    out.insert("instance".into(), Dynamic::from(e.instance.clone()));
    out.insert("clip".into(), Dynamic::from(e.clip.clone()));
    out.insert("frame".into(), Dynamic::from(e.frame as i64));
    out.insert("name".into(), Dynamic::from(e.name.clone()));
    out.insert(
        "payload".into(),
        Dynamic::from(e.payload.clone().unwrap_or_default()),
    );
    out.insert(
        "mode".into(),
        Dynamic::from(e.mode.clone().unwrap_or_default()),
    );
    Dynamic::from(out)
}

/// 一条腿链声明 → 脚本 Map。
fn chain_map(chain: &IkChainDecl) -> Dynamic {
    let mut out = Map::new();
    out.insert("hip".into(), Dynamic::from(chain.hip.clone()));
    out.insert("knee".into(), Dynamic::from(chain.knee.clone()));
    out.insert("foot".into(), Dynamic::from(chain.foot.clone()));
    out.insert(
        "ground_offset".into(),
        Dynamic::from(chain.ground_offset as f64),
    );
    out.insert("weight".into(), Dynamic::from(chain.weight as f64));
    Dynamic::from(out)
}

/// IK 计数快照 → 脚本 Map（十个字段，计数走 `i64`、最近值走 `f64`）。
fn stats_map(stats: &IkStats) -> Map {
    let mut out = Map::new();
    out.insert("frames".into(), Dynamic::from(stats.frames as i64));
    out.insert("solved".into(), Dynamic::from(stats.solved as i64));
    out.insert("clamped".into(), Dynamic::from(stats.clamped as i64));
    out.insert(
        "skipped_no_terrain".into(),
        Dynamic::from(stats.skipped_no_terrain as i64),
    );
    out.insert(
        "skipped_nonuniform_scale".into(),
        Dynamic::from(stats.skipped_nonuniform_scale as i64),
    );
    out.insert(
        "skipped_missing_node".into(),
        Dynamic::from(stats.skipped_missing_node as i64),
    );
    out.insert(
        "skipped_degenerate".into(),
        Dynamic::from(stats.skipped_degenerate as i64),
    );
    out.insert(
        "rejected_nonfinite".into(),
        Dynamic::from(stats.rejected_nonfinite as i64),
    );
    out.insert("last_error".into(), Dynamic::from(stats.last_error as f64));
    out.insert("max_error".into(), Dynamic::from(stats.max_error as f64));
    out.insert(
        "foot_error_over_limit".into(),
        Dynamic::from(stats.foot_error_over_limit as i64),
    );
    out.insert("last_reach".into(), Dynamic::from(stats.last_reach as f64));
    out
}
