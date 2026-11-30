//! 动画诊断六条命令的「可枚举」契约（M2-F05 判据②）。
//!
//! `cmd_spec` 是脚本命令与 RPC 元数据的单一真源，因此命令面的判据在这里锁死：
//! 六条必须**全部**归 `Domain::Anim`（既有域，`domains` 仍 18）、`since` 均为
//! `M2-F05`、`rpc` 恰为 `anim.events` + `anim.ik` 两条。其余四条**故意无 RPC**：
//! 它们是逐帧诊断流与脚本内调味口，进表只会让跨进程能力面虚增。
//!
//! 「六条是不是真的有脚本注册点」由 `r3e-script/tests/cmd_spec_contract.rs` 的
//! `SOURCES` 文本核对，本 crate 不依赖 `r3e-script`（`xtask/dep_rules.json`）。
//! 三源（命令表 / RPC 方法表 / dispatch 臂）对齐由
//! `r3e-editor-host/tests/anim_three_sources.rs` 覆盖——那里同时依赖两个 crate。

use r3e_core::cmd_spec::{self, CommandSpec, Domain};

/// 六条命令，顺序即 `cmd_spec/anim.rs` 的声明顺序（＝脚本注册顺序）。
const ANIM_COMMANDS: [&str; 6] = [
    "anim_events",
    "anim_event_overflow",
    "anim_ik_chains",
    "anim_ik_set_chain",
    "anim_ik_clear",
    "anim_ik_stats",
];

fn f05_specs() -> Vec<&'static CommandSpec> {
    cmd_spec::all()
        .filter(|spec| spec.since == "M2-F05")
        .collect()
}

/// 判据②：六条可枚举、顺序稳定、归 `Domain::Anim`、`rpc` 恰两条。
#[test]
fn f05_anim_commands_are_enumerable() {
    let specs = f05_specs();
    let names: Vec<&str> = specs.iter().map(|spec| spec.name).collect();
    assert_eq!(
        names, ANIM_COMMANDS,
        "六条动画诊断命令的名字与顺序应与 `cmd_spec/anim.rs` 一致；顺序漂移会让脚本与\
         宿主两侧的 `by_name` 解析对不上"
    );

    for spec in &specs {
        assert_eq!(
            spec.domain,
            Domain::Anim,
            "`{}` 应归 Domain::Anim（诊断面挂在既有动画域，不新增 Domain 变体）",
            spec.name
        );
    }

    let rpcs: Vec<&str> = specs.iter().filter_map(|spec| spec.rpc).collect();
    assert_eq!(
        rpcs,
        vec!["anim.events", "anim.ik"],
        "六条里只有事件快照与 IK 诊断跨进程；其余四条是脚本内诊断流，`rpc` 必须为空"
    );
}
