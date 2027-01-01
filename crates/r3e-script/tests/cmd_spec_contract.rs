//! 契约：脚本侧 `register_fn` 与 `r3e_core::cmd_spec` 命令表必须一一对应。
//!
//! 命令表是「登记簿」，脚本侧 `bind_all` 仍是手写真实现。两边任何一侧单方面改名，
//! 这里就该红：
//! - 注册了表里没有的命令 → 新命令没登记，宿主 / 文档 / 事务都看不见它；
//! - 表里有但没注册 → 表在骗人，脚本调不到。
//!
//! 为什么扫源码而不是问 rhai：`Engine::gen_fn_signatures` 要 `metadata` feature，
//! 本工程只开了 `serde`；开 feature 会拉长编译并影响下游，性价比低于编译期包含源码。
//! `include_str!` 把源码钉进测试二进制，等价于「与被测代码同版本」，不是运行时读盘。

use std::collections::{BTreeMap, BTreeSet};

use r3e_core::cmd_spec;

/// 域文件 → 源码（顺序与 `crates/r3e-script/src/api/` 一致，新增域文件必须加进来）。
const SOURCES: &[(&str, &str)] = &[
    ("anim_blend", include_str!("../src/api/anim_blend.rs")),
    ("anim_events", include_str!("../src/api/anim_events.rs")),
    ("anim_morph", include_str!("../src/api/anim_morph.rs")),
    ("anim_sync", include_str!("../src/api/anim_sync.rs")),
    ("audio", include_str!("../src/api/audio.rs")),
    ("basic", include_str!("../src/api/basic.rs")),
    ("combat", include_str!("../src/api/combat.rs")),
    ("combat_fx", include_str!("../src/api/combat_fx.rs")),
    ("env", include_str!("../src/api/env.rs")),
    ("fluid", include_str!("../src/api/fluid.rs")),
    ("fluid_write", include_str!("../src/api/fluid_write.rs")),
    ("graph", include_str!("../src/api/graph.rs")),
    ("input", include_str!("../src/api/input.rs")),
    ("light", include_str!("../src/api/light.rs")),
    ("motion", include_str!("../src/api/motion.rs")),
    ("particle", include_str!("../src/api/particle.rs")),
    ("physics", include_str!("../src/api/physics.rs")),
    ("pick", include_str!("../src/api/pick.rs")),
    ("postfx", include_str!("../src/api/postfx.rs")),
    ("prefab", include_str!("../src/api/prefab.rs")),
    ("query", include_str!("../src/api/query.rs")),
    ("scene_flow", include_str!("../src/api/scene_flow.rs")),
    ("settings", include_str!("../src/api/settings.rs")),
    ("shadow", include_str!("../src/api/shadow.rs")),
    ("terrain", include_str!("../src/api/terrain.rs")),
    ("text", include_str!("../src/api/text.rs")),
    ("ui", include_str!("../src/api/ui.rs")),
];

/// 取出源码里 `register_fn("名字", ...)` 的全部名字（按出现顺序，不去重）。
fn registered_names(src: &str) -> Vec<&str> {
    const NEEDLE: &str = "register_fn(";
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(hit) = rest.find(NEEDLE) {
        let after = &rest[hit + NEEDLE.len()..];
        let trimmed = after.trim_start();
        let trimmed = match trimmed.strip_prefix("move") {
            Some(t) => t.trim_start(),
            None => trimmed,
        };
        if let Some(quoted) = trimmed.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                out.push(&quoted[..end]);
            }
        }
        rest = after;
    }
    out
}

fn source_registrations() -> BTreeMap<&'static str, usize> {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (_domain, src) in SOURCES {
        for name in registered_names(src) {
            *counts.entry(name).or_default() += 1;
        }
    }
    counts
}

#[test]
fn 每个注册的命令都在表里登记了() {
    let registered: BTreeSet<&str> = source_registrations().keys().copied().collect();
    let declared: BTreeSet<&str> = cmd_spec::script_names().collect();

    let missing: Vec<&&str> = registered.difference(&declared).collect();
    assert!(
        missing.is_empty(),
        "这些命令在脚本侧注册了、命令表里却没有：{missing:?}\n\
         新增命令时请同步在 `crates/r3e-core/src/cmd_spec/` 对应域文件里补一条 CommandSpec"
    );
}

#[test]
fn 表里的每条脚本命令都真的注册了() {
    let registered: BTreeSet<&str> = source_registrations().keys().copied().collect();
    let declared: BTreeSet<&str> = cmd_spec::script_names().collect();

    let phantom: Vec<&&str> = declared.difference(&registered).collect();
    assert!(
        phantom.is_empty(),
        "命令表里登记了、脚本侧根本没注册（表在骗人）：{phantom:?}"
    );
}

#[test]
fn 统计与测绘口径一致() {
    let counts = source_registrations();
    let total: usize = counts.values().sum();
    // 测绘结论：19 个域文件共 383 次注册、372 个唯一名字（11 处重载）。
    // M2-B01 起 `character` 域并入（+6 唯一名 / +6 次注册），M2-C06 起 `terrain` 域并入
    // （+7 唯一名 / +7 次注册，`terrain.mesh` 只在 RPC 侧、不进脚本），M2-E04 起
    // `prefab` 域并入（+6 唯一名 / +6 次注册，六条全进脚本、两条带 rpc）。M2-F05 起
    // `anim_events` 域并入（+6 唯一名 / +7 次注册，`anim_events` 自带一处重载：
    // 无参与单实例两版；六条里两条带 rpc）。M4 起 `character_mode` / `character_hover`
    // / `character_flight` 三条并入（+3 唯一名 / +3 次注册，三条带 rpc）。M2-F09 起
    // `anim_ik_sole` 并入 `anim` 域（+1 唯一名 / +1 次注册）。B8-D3 起 `pick_hover_at` /
    // `pick_select_at` 两条并入 `pick` 域（+2 唯一名 / +2 次注册）。B8-D2 起 `graph_select` /
    // `graph_hover` 两条自成 `graph` 域文件（+2 唯一名 / +2 次注册，域挂 `Domain::Scene`）。
    // Morph-B1 起 `morph_clips` / `set_morph_clip` 两条并入 `anim` 域（+2 唯一名 /
    // +2 次注册，均为纯脚本无 rpc）。FX-RPC 起 `particle` 域并入（+10 唯一名 /
    // +11 次注册，`spawn_particle_effect` 自带一处重载；六条粒子控制挂 rpc，
    // `set_particle_dissolve_with_edge` 是脚本别名，仿真推进三条登记在 `sim.rs`）。
    // FP2-A（方案 §6.4）起 `character_step` 增 5 参重载（`jump`）：唯一名不变（406），
    // 注册次数 420→421。GSC-IK 起 `anim_ik_enabled` / `anim_ik_set_enabled` 两条并入
    // `anim_events` 域（+2 唯一名 / +2 次注册，均为纯脚本无 rpc）。数字变了说明有人加了
    // 命令却没更新 `docs/已完成/M0S2_API_SPLIT.md` 的口径表。
    // P4：移除 legacy `character_*` 九条唯一名（十次注册，`character_step` 有 4/5 参重载），
    // 唯一名 421 → 412、注册次数 437 → 427。
    // H2：`combat` 域并入（+21 唯一名 / +26 次注册，五处重载：channel / hurtbox_channel /
    // phase / activate / debug_boxes），唯一名 412 → 433、注册次数 427 → 453。
    // H4：`combat_fx` 域并入（+11 唯一名 / +12 次注册，`fx_shake` 一处重载），
    // 唯一名 433 → 444、注册次数 453 → 465。
    // 颜色参数入口：`fx_particle_ex` 追加 10 参（含 RGBA）重载 +1 次注册 → 466，唯一名不变 444。
    // SETTINGS：`pad_layout` / `pad_set_layout`（input 域）+ `window_set_size` /
    // `settings_set` / `settings_get`（settings 域）五条纯脚本无重载 → 唯一名 449、注册次数 471。
    // SETTINGS-2：音效模式 `audio_set_profile` / `audio_profile`（audio 域）+ 键位绑定
    // `bind_get` / `bind_set` / `action_pressed` / `action_down` / `action_released` /
    // `input_capture`（input 域）八条纯脚本无重载 → 唯一名 457、注册次数 479。
    // SETTINGS-3：暂停菜单 `set_world_paused` / `set_escape_exit`（input 域）两条纯脚本无重载
    // → 唯一名 459、注册次数 481。
    // SETTINGS-4：音效方案 `audio_play_bus` / `audio_set_bus_volume` / `audio_bus_volume` /
    // `audio_save_config` / `audio_load_config`（audio 域）五条纯脚本无重载
    // → 唯一名 464、注册次数 486。
    // P3：`audio_spatial_set_fx`（audio 域）一条纯脚本无重载 → 唯一名 465、注册次数 487。
    // P4：`audio_spatial_set_occlusion`（audio 域）一条纯脚本无重载 → 唯一名 466、注册次数 488。
    // P5：`audio_hrtf_load` / `audio_hrtf_info` / `audio_spatial_set_reflection` 三条 → 唯一名 469、注册次数 491。
    // P6：`audio_hrtf_clear` / `audio_hrtf_choice` / `audio_spatial_debug` 三条 → 唯一名 472、注册次数 494。
    assert_eq!(
        counts.len(),
        507,
        "唯一命令数应为 507（H4 444 + SETTINGS 五条 + SETTINGS-2 八条 + SETTINGS-3 两条 + SETTINGS-4 五条 + P3 一条 + P4 一条 + P5 三条 + P6 三条 + P7 七条 + P8 六条 + P9 四条 + Phase1 四条 + Phase2 六条 + Phase3 一条 + Phase5 两条 + Phase6 五条）"
    );
    assert_eq!(
        total, 529,
        "注册次数应为 529（H4 466 + SETTINGS 五条 + SETTINGS-2 八条 + SETTINGS-3 两条 + SETTINGS-4 五条 + P3 一条 + P4 一条 + P5 三条 + P6 三条 + P7 七条 + P8 六条 + P9 四条 + Phase1 四条 + Phase2 六条 + Phase3 一条 + Phase5 两条 + Phase6 五条）"
    );
    assert_eq!(
        cmd_spec::script_names().count(),
        507,
        "命令表脚本条目数应与注册唯一名一致"
    );
}

#[test]
fn 域文件切分与域映射能对上() {
    // 每个域文件都必须有命令登记在自己的 Domain 上，别把整域错挂到 Scene。
    for (domain, src) in SOURCES {
        let names: BTreeSet<&str> = registered_names(src).into_iter().collect();
        assert!(
            !names.is_empty(),
            "域文件 `{domain}` 里没扫到任何 register_fn"
        );
        for name in names {
            let spec = cmd_spec::by_name(name).unwrap_or_else(|| {
                panic!("`{name}`（域文件 {domain}）在表里查不到");
            });
            assert!(
                spec.domain != r3e_core::cmd_spec::Domain::Meta,
                "`{name}`（域文件 {domain}）在表里被挂到了 Meta 域，脚本命令不该进 Meta"
            );
        }
    }
}
