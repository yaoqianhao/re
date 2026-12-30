//! 命中特效：`fx_*` 脚本命令（H4）。
//!
//! 十一条唯一命令全部只有脚本侧入口（不新增对外 RPC），挂 [`Domain::Physics`]
//! （与战斗判定同域）；自动命中表现由模板 `fx_profiles` 驱动，脚本侧只保留
//! 手动触发（震屏 / 手柄震动 / 粒子 / 音效）、开关与统计探针。
//! `fx_particle_ex` 有两处注册（6 参 / 追加 RGBA 颜色覆盖的 10 参重载）。

use super::{CommandSpec, Cost, Domain};

/// 本域全部命令。
pub(super) static ALL: &[CommandSpec] = &[
    CommandSpec {
        name: "fx_shake",
        rpc: None,
        domain: Domain::Physics,
        // 重载一：(trauma)；重载二：(trauma, duration)
        params: &["f64", "|", "f64", "f64"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_rumble",
        rpc: None,
        domain: Domain::Physics,
        params: &["f64", "f64", "i64"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_particle",
        rpc: None,
        domain: Domain::Physics,
        params: &["&str", "f64", "f64", "f64"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_particle_ex",
        rpc: None,
        domain: Domain::Physics,
        // 重载一：(effect, x, y, z, backend, scale)；重载二：追加 RGBA 颜色覆盖
        params: &[
            "&str", "f64", "f64", "f64", "&str", "f64", "|", "&str", "f64", "f64", "f64", "&str",
            "f64", "f64", "f64", "f64", "f64",
        ],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_sound",
        rpc: None,
        domain: Domain::Physics,
        params: &["&str", "f64", "f64", "f64"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_sound_ex",
        rpc: None,
        domain: Domain::Physics,
        params: &["&str", "f64", "f64", "f64", "f64", "f64", "f64"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_enabled",
        rpc: None,
        domain: Domain::Physics,
        params: &[],
        returns: "bool",
        reversible: true,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_set_enabled",
        rpc: None,
        domain: Domain::Physics,
        params: &["bool"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_set_channel",
        rpc: None,
        domain: Domain::Physics,
        params: &["&str", "bool"],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_stats",
        rpc: None,
        domain: Domain::Physics,
        params: &[],
        returns: "Map",
        reversible: true,
        cost: Cost::Cheap,
        since: "H4",
    },
    CommandSpec {
        name: "fx_clear",
        rpc: None,
        domain: Domain::Physics,
        params: &[],
        returns: "bool",
        reversible: false,
        cost: Cost::Cheap,
        since: "H4",
    },
];
