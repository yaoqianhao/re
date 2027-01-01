//! `cargo xtask gen-capabilities`：从三源交叉生成 `docs/capabilities.json`（M0-S5 / S5-02）。
//!
//! 三源与各自职责：
//!
//! | 源 | 提供 |
//! |---|---|
//! | `r3e_core::cmd_spec::all()` | `commands[]`（name / domain / rpc / params / returns / reversible / cost / since） |
//! | `r3e_doc::ISSUE_CODES` | `invariants[]`（code / layer / severity） |
//! | `r3e_protocol::RPC_METHODS` | 对外 RPC 方法集的权威列表，用于与命令表 `rpc` 字段互校 |
//!
//! 生成时**立即校验**（任一不成立即非 0 退出，绝不写出半成品清单）：
//!
//! - 命令总数 == [`EXPECTED_COMMANDS`]、RPC 数 == [`r3e_protocol::RPC_METHODS`]`.len()`
//! - 命令表 `rpc` 集合与 `RPC_METHODS` 完全相等（多一条 / 少一条都红）
//! - 能力域集合与声明序一致（18 域，顺序即 `Domain` 枚举序）
//! - 不变量条数 == `ISSUE_CODES.len()`
//!
//! `--check` 模式：重新在内存里生成，与仓库内文件逐字节比对；不一致打印首个差异位置并非 0。
//! 用于 CI 拦「改了命令表却没重生成清单」这类静默漂移。

use std::fs;
use std::path::Path;

use r3e_core::cmd_spec::{self, Cost, Domain};
use r3e_doc::ISSUE_CODES;
use r3e_protocol::caps::{Capabilities, CommandCap, InvariantCap, Unsupported};
use r3e_protocol::{PROTOCOL_VERSION, RPC_METHODS};

/// 命令表应有条数（462 = 97 仅 RPC + 365 脚本独有；P4 移除 legacy `character_*` 九条）。
///
/// 故意硬编码：加命令是**有意识**的动作，改完必须同时更新本常量与
/// `docs/已完成/M0S5_PROTOCOL.md` §3 的 counts，避免「悄悄多一条没人知道」。
/// M1-S1：369 → 374（`tx.*` 五条纯 RPC）。M1-S2-B：374 → 377（`query.*` 三条纯 RPC）。
/// M1-S3-A：377 → 378（`tx.intent` 一条纯 RPC，意图名走宿主白名单、不进命令表）。
/// M1-S4-D：378 → 386（`physics.*` 三条 + `nav.*` 三条 + `scene.material.*` 两条纯 RPC）。
/// M1-S4-F：386 → 387（`scene.verify` 一条纯 RPC）。
/// M1-S4-H：387 → 388（`physics.bind` 一条纯 RPC）。
/// M1-S1-D：388 → 392（`scene.snapshot` / `mesh.stats` / `scene.validate` /
/// `physics.simulate` 四条纯 RPC，插件离线工具搬上引擎）。
/// M2-B01：392 → 398（`character.*` 六条纯 RPC + 六条脚本绑定，RPC 62 → 68）。
/// M2-C06：398 → 406（`terrain.*` 八条，七条脚本可见 + `terrain.mesh` 挂 `Meta`，
/// RPC 68 → 76，域数 17 → 18）。
/// M2-D04：406 → 413（`nav.smooth` / `nav.stats` / `nav.export` / `nav.import` /
/// `nav.probe` / `nav.nearest` / `nav.hash` 七条**全部带 rpc**，`DD-4` 档 A；
/// RPC 76 → 83，`script_only` 330 不变，域数 18 不变。
/// M2-E04：413 → 419（`prefab_define` / `prefab_spawn` / `prefab_spawn_many` /
/// `prefab_set_override` / `prefab_clear_override` / `prefab_info` 六条**全归
/// `Domain::Scene`**：RPC 83 → 85（只有 `prefab.spawn` / `prefab.info` 两条，
/// `P5` = B），`script_only` 330 → 334（`define` / `spawn_many` / `set_override` /
/// `clear_override` 四条**确有** `register_fn` 注册点），域数 18 不变）。
/// M2-F05：419 → 425（`anim_events` / `anim_event_overflow` / `anim_ik_chains` /
/// `anim_ik_set_chain` / `anim_ik_clear` / `anim_ik_stats` 六条**全归
/// `Domain::Anim`**：RPC 85 → 87（只有 `anim.events` / `anim.ik` 两条跨进程，额度按
/// 「事件队列一读、IK 一读」分配），`script_only` 334 → 338（另四条**确有**
/// `register_fn` 注册点，属「脚本可用、无 RPC」的真实能力面），域数 18 不变）。
/// M4：425 → 428（`character_mode` / `character_hover` / `character_flight` 三条
/// **全归 `Domain::Physics`**：与既有六条 `character.*` 同域，模式与悬停是运动学参数
/// 而不是动画参数）。RPC 87 → 90——三条都跨进程，P2=A+C 与 P3 开放命令面都要求脚本
/// 与编辑器面板看到**同一份**运行态；`script_only` 338 不变（三条确有 `register_fn`
/// 注册点，属「脚本 + RPC 双面」）；域数 18 不变。
/// B8-D3：436 → 438（`pick_hover_at` / `pick_select_at` 两条**全归 `Domain::Pick`**，
/// 域数不变）。B8-D2：438 → 440（`graph_select` / `graph_hover` 两条挂 `Domain::Scene`
/// 且纯脚本无 RPC，`script_only` 随 +2；没有新开 Interactivity 域，理由见
/// `cmd_spec/scene.rs` 的注释；域数仍 18）。
/// D-1b：440 → 443（`create_joint`（两个重载合并一条）/ `destroy_joint` /
/// `joint_count` 三条**全归 `Domain::Physics`**，纯脚本无 RPC，
/// `script_only` 348 → 351，域数不变）。
/// Morph-B1：443 → 445（`morph_clips` / `set_morph_clip` 两条**全归 `Domain::Anim`**，
/// 纯脚本无 RPC：morph 片段选择只走脚本，不进编辑器面板；`script_only` 351 → 353，
/// 域数不变。理由见 `cmd_spec/anim.rs` 的注释与方案 §15.2 P3-1）。
/// 资产预览：445 → 446（`asset.import` 一条**归 `Domain::Meta`**：它写资产库不写场景，
/// 没有脚本函数入口；RPC 92 → 93，`script_only` 与域数均不变）。
/// 动画播放控制：446 不变（`anim_info` / `play_anim` / `stop_anim` / `set_anim_clip` /
/// `set_anim_time` / `set_anim_speed` / `set_anim_looping` 七条**复用既有命令条目**，
/// 只把 `rpc` 从 `None` 换成 `Some`：RPC 93 → 100，`script_only` 353 → 346，域数不变）。
/// 这不是「新增能力」，而是把脚本侧早就有的播放控制补上跨进程入口。
/// 粒子 RPC：446 → 456（`particle` 域 7 条：6 条挂 `particle.*`、`set_particle_dissolve_with_edge`
/// 是脚本别名；另 3 条仿真推进 `pause_simulation` / `resume_simulation` / `step_frame`
/// 登记在 `sim.rs` 的 `Domain::Input`，纯脚本无 RPC。RPC 100 → 106，`script_only`
/// 346 → 350，域数 18 → 19——与 `M2_PLAN` 的 domains 目标 19 恰好对齐）。
/// GSC-IK：456 → 458（`anim_ik_enabled` / `anim_ik_set_enabled` 两条**全归
/// `Domain::Anim`**、纯脚本无 RPC；`script_only` 350 → 352，RPC 106 与域数 19 不变——
/// 脚部 IK 独立成 `r3e-anim-ik` 时补的运行期总开关）。
/// P2：458 → 471（`motion_*` 十三条**全归 `Domain::Physics`**、纯脚本无 RPC；
/// `script_only` 352 → 365，RPC 106 与域数 19 不变——动作运动模板统一入口）。
/// P4：471 → 462（移除 legacy `character_*` 九条，全部带 RPC：RPC 106 → 97；
/// `script_only` 365 与域数 19 不变）。
/// H2：462 → 483（`combat_*` 二十一条**全归 `Domain::Physics`**、纯脚本无 RPC；
/// `script_only` 365 → 386，RPC 97 与域数 19 不变——攻击受击判定脚本入口）。
/// H4：483 → 494（`fx_*` 十一条**全归 `Domain::Physics`**、纯脚本无 RPC；
/// `script_only` 386 → 397，RPC 97 与域数 19 不变——命中特效手动入口与探针）。
/// SETTINGS：494 → 499（`pad_layout` / `pad_set_layout` 归 `Domain::Input`，
/// `window_set_size` / `settings_set` / `settings_get` 归 `Domain::Render`；
/// 五条纯脚本无 RPC，`script_only` 397 → 402，RPC 97 与域数 19 不变——主菜单设置页用）。
/// SETTINGS-2：499 → 507（音效模式 `audio_set_profile` / `audio_profile` 归 `Domain::Audio`，
/// 键位绑定 `bind_get` / `bind_set` / `action_pressed` / `action_down` / `action_released` /
/// `input_capture` 归 `Domain::Input`；八条纯脚本无 RPC，`script_only` 402 → 410，
/// RPC 97 与域数 19 不变——设置页音效模式与自定义键位用）。
/// SETTINGS-3：507 → 509（暂停菜单 `set_world_paused` / `set_escape_exit` 归 `Domain::Input`；
/// 两条纯脚本无 RPC，`script_only` 410 → 412，RPC 97 与域数 19 不变）。
/// SETTINGS-4：509 → 514（音效方案 `audio_play_bus` / `audio_set_bus_volume` /
/// `audio_bus_volume` / `audio_save_config` / `audio_load_config` 归 `Domain::Audio`；
/// 五条纯脚本无 RPC，`script_only` 412 → 417，RPC 97 与域数 19 不变）。
/// P3：514 → 515（`audio_spatial_set_fx` 归 `Domain::Audio`，纯脚本无 RPC，
/// `script_only` 417 → 418，RPC 97 与域数 19 不变）。
/// P4：515 → 516（`audio_spatial_set_occlusion` 归 `Domain::Audio`，纯脚本无 RPC，
/// `script_only` 418 → 419，RPC 97 与域数 19 不变）。
/// P5：516 → 519（`audio_hrtf_load` / `audio_hrtf_info` / `audio_spatial_set_reflection`
/// 归 `Domain::Audio`，纯脚本无 RPC，`script_only` 419 → 422）。
/// P6：519 → 522（`audio_hrtf_clear` / `audio_hrtf_choice` / `audio_spatial_debug`
/// 归 `Domain::Audio`，纯脚本无 RPC，`script_only` 422 → 425）。
/// Phase1：522 → 543（介质体积四条 + 声学能量可视化三条 + 其他）；Phase2：543 → 549
/// （`fluid_sample_optical` / `fluid_sample_acoustic` / `fluid_is_underwater` /
/// `fluid_set_optical` / `fluid_set_acoustic` / `fluid_set_channels` 六条纯脚本无 RPC，
/// `script_only` 相应 +6）。Phase3：549 → 550（`fluid_sim_info` 一条纯脚本无 RPC，
/// `script_only` +1）。Phase5：550 → 552（`fluid_smoke_info` / `fluid_set_smoke`
/// 两条纯脚本无 RPC，`script_only` +2）。Phase6：552 → 557（`fluid_set_volume` /
/// `fluid_set_simulation` / `fluid_add` / `fluid_remove` / `fluid_clear` 五条纯脚本无 RPC，
/// `script_only` +5）。
const EXPECTED_COMMANDS: usize = 557;

/// 能力域声明序（与 [`Domain`] 枚举序一致，也是清单 `domains` 数组的顺序）。
const DOMAIN_ORDER: &[&str] = &[
    "scene",
    "scene_flow",
    "anim",
    "anim_blend",
    "anim_sync",
    "env",
    "render",
    "shadow",
    "ui",
    "text",
    "light",
    "audio",
    "physics",
    "input",
    "query",
    "pick",
    "terrain",
    "particle",
    "meta",
];

/// 明确「有条件支持」的条目（人工维护，M1 起逐条收口）。
const UNSUPPORTED: &[(&str, &str, &str)] = &[(
    "physics.backend.rapier",
    "feature 未开启时退回内置积分器，纸面参数与刚体休眠行为不同",
    "M1",
)];

/// 子命令入口。返回进程退出码（0 = 成功）。
pub fn run(root: &Path, check: bool) -> i32 {
    let caps = match build() {
        Ok(caps) => caps,
        Err(problems) => {
            eprintln!(
                "[gen-capabilities] 生成前置校验失败（{0} 项）：",
                problems.len()
            );
            for p in problems {
                eprintln!("  - {p}");
            }
            return 1;
        }
    };

    let text = match caps.to_json() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[gen-capabilities] 序列化失败：{e}");
            return 1;
        }
    };

    let path = match std::env::var_os("R3E_CAPS_OUT") {
        // 沙箱 / 环境实验友好：`R3E_CAPS_OUT` 指定落盘路径（相对仓库根或绝对路径均可），
        // 未设置时保持默认 `docs/capabilities.json`。
        Some(p) => root.join(p),
        None => root.join("docs/capabilities.json"),
    };
    let c = caps.counts;
    println!(
        "[gen-capabilities] commands={} rpc={} script_only={} domains={} invariants={}",
        c.commands, c.rpc, c.script_only, c.domains, c.invariants
    );

    if check {
        let old = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[gen-capabilities] 读不到 {}：{e}", path.display());
                return 1;
            }
        };
        if old == text {
            println!("[gen-capabilities] 清单与代码一致（{}）", path.display());
            return 0;
        }
        eprintln!(
            "[gen-capabilities] 清单漂移：{} 与代码不一致，请运行 `cargo xtask gen-capabilities`",
            path.display()
        );
        print_first_diff(&old, &text);
        return 1;
    }

    if let Err(e) = fs::write(&path, &text) {
        eprintln!("[gen-capabilities] 写入 {} 失败：{e}", path.display());
        return 1;
    }
    println!(
        "[gen-capabilities] 已写入 {}（{} 字节）",
        path.display(),
        text.len()
    );
    0
}

/// 组装并校验清单。返回 `Err(problems)` 表示三源自相矛盾，不得落盘。
fn build() -> Result<Capabilities, Vec<String>> {
    let mut problems = Vec::new();

    let commands: Vec<CommandCap> = cmd_spec::all()
        .map(|spec| CommandCap {
            name: spec.name.to_string(),
            domain: domain_name(spec.domain).to_string(),
            rpc: spec.rpc.map(str::to_string),
            params: spec.params.iter().map(|p| (*p).to_string()).collect(),
            returns: spec.returns.to_string(),
            reversible: spec.reversible,
            cost: cost_name(spec.cost).to_string(),
            since: spec.since.to_string(),
        })
        .collect();

    let invariants: Vec<InvariantCap> = ISSUE_CODES
        .iter()
        .map(|ic| InvariantCap {
            code: ic.code.to_string(),
            layer: ic.layer.to_string(),
            severity: ic.severity.to_string(),
        })
        .collect();

    let unsupported: Vec<Unsupported> = UNSUPPORTED
        .iter()
        .map(|(item, reason, since)| Unsupported {
            item: (*item).to_string(),
            reason: (*reason).to_string(),
            since: (*since).to_string(),
        })
        .collect();

    let caps = Capabilities::build(
        PROTOCOL_VERSION,
        DOMAIN_ORDER.iter().map(|d| (*d).to_string()).collect(),
        commands,
        invariants,
        unsupported,
    );

    // ---- 硬断言：三源必须互相对得上 ----
    if caps.counts.commands != EXPECTED_COMMANDS {
        problems.push(format!(
            "命令表 {} 条，期望 {EXPECTED_COMMANDS} 条（改命令表须同步本常量与 docs/已完成/M0S5_PROTOCOL.md §3）",
            caps.counts.commands
        ));
    }
    if caps.counts.rpc != RPC_METHODS.len() {
        problems.push(format!(
            "命令表 rpc 条目 {} 条，RPC_METHODS {} 条",
            caps.counts.rpc,
            RPC_METHODS.len()
        ));
    }

    let mut table_rpc: Vec<&str> = caps
        .commands
        .iter()
        .filter_map(|c| c.rpc.as_deref())
        .collect();
    table_rpc.sort_unstable();
    let mut methods: Vec<&str> = RPC_METHODS.to_vec();
    methods.sort_unstable();
    if table_rpc != methods {
        let missing: Vec<&str> = methods
            .iter()
            .copied()
            .filter(|m| !table_rpc.contains(m))
            .collect();
        let extra: Vec<&str> = table_rpc
            .iter()
            .copied()
            .filter(|m| !methods.contains(m))
            .collect();
        problems.push(format!(
            "命令表 rpc 与 RPC_METHODS 不一致：命令表缺 {missing:?}，RPC_METHODS 缺 {extra:?}"
        ));
    }

    let used_domains: Vec<String> = DOMAIN_ORDER
        .iter()
        .filter(|d| caps.commands.iter().any(|c| &c.domain == *d))
        .map(|d| (*d).to_string())
        .collect();
    if used_domains.len() != DOMAIN_ORDER.len() {
        let unused: Vec<&str> = DOMAIN_ORDER
            .iter()
            .copied()
            .filter(|d| !used_domains.iter().any(|u| u == d))
            .collect();
        problems.push(format!(
            "以下能力域没有任何命令（枚举多余或漏登记）：{unused:?}"
        ));
    }

    if caps.counts.invariants != ISSUE_CODES.len() {
        problems.push(format!(
            "不变量 {} 条，ISSUE_CODES {} 条",
            caps.counts.invariants,
            ISSUE_CODES.len()
        ));
    }

    problems.extend(caps.check_self());

    if problems.is_empty() {
        Ok(caps)
    } else {
        Err(problems)
    }
}

/// 能力域的 snake_case 名（清单对外形态）。
fn domain_name(domain: Domain) -> &'static str {
    match domain {
        Domain::Scene => "scene",
        Domain::SceneFlow => "scene_flow",
        Domain::Anim => "anim",
        Domain::AnimBlend => "anim_blend",
        Domain::AnimSync => "anim_sync",
        Domain::Env => "env",
        Domain::Render => "render",
        Domain::Shadow => "shadow",
        Domain::Ui => "ui",
        Domain::Text => "text",
        Domain::Light => "light",
        Domain::Audio => "audio",
        Domain::Physics => "physics",
        Domain::Input => "input",
        Domain::Query => "query",
        Domain::Pick => "pick",
        Domain::Terrain => "terrain",
        Domain::Particle => "particle",
        Domain::Meta => "meta",
    }
}

/// 代价量级的小写名（清单对外形态）。
fn cost_name(cost: Cost) -> &'static str {
    match cost {
        Cost::Cheap => "cheap",
        Cost::Linear => "linear",
        Cost::Heavy => "heavy",
    }
}

/// 打印首个差异（行号 + 两侧文本），让 `--check` 红灯可直接定位。
fn print_first_diff(old: &str, new: &str) {
    for (i, (a, b)) in old.lines().zip(new.lines()).enumerate() {
        if a != b {
            eprintln!("  首个差异在第 {} 行：", i + 1);
            eprintln!("    仓库: {a}");
            eprintln!("    生成: {b}");
            return;
        }
    }
    eprintln!(
        "  行内容一致但长度不同：仓库 {} 行 / 生成 {} 行",
        old.lines().count(),
        new.lines().count()
    );
}
