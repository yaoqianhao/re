//! 脚本调用分类：引擎命令真相来自 `r3e_core::cmd_spec`（不另维护命令表），
//! 另维护一张小的 Rhai 内置函数白名单用于区分「语言内建」与「疑似拼错」。

use r3e_core::cmd_spec::{self, CommandSpec, Cost, Domain};

/// 引擎命令（排除只有 RPC 的 Meta 域）。
pub fn engine_spec(name: &str) -> Option<&'static CommandSpec> {
    cmd_spec::by_name(name).filter(|spec| spec.domain != Domain::Meta)
}

/// 域的中文/英文混排显示名（与 `Domain` 枚举一一对应）。
pub fn domain_name(domain: Domain) -> &'static str {
    match domain {
        Domain::Scene => "Scene",
        Domain::SceneFlow => "SceneFlow",
        Domain::Anim => "Anim",
        Domain::AnimBlend => "AnimBlend",
        Domain::AnimSync => "AnimSync",
        Domain::Env => "Env",
        Domain::Render => "Render",
        Domain::Shadow => "Shadow",
        Domain::Ui => "Ui",
        Domain::Text => "Text",
        Domain::Light => "Light",
        Domain::Audio => "Audio",
        Domain::Physics => "Physics",
        Domain::Input => "Input",
        Domain::Query => "Query",
        Domain::Pick => "Pick",
        Domain::Terrain => "Terrain",
        Domain::Particle => "Particle",
        Domain::Meta => "Meta",
    }
}

/// 代价量级显示名。
pub fn cost_name(cost: Cost) -> &'static str {
    match cost {
        Cost::Cheap => "Cheap",
        Cost::Linear => "Linear",
        Cost::Heavy => "Heavy",
    }
}

/// 解析 `params` 里的重载签名（按 `"|"` 元素分隔），返回每个签名的参数个数。
pub fn arity_overloads(spec: &CommandSpec) -> Vec<usize> {
    if spec.params.is_empty() {
        return vec![0];
    }
    let mut out = Vec::new();
    let mut count = 0usize;
    for item in spec.params {
        if *item == "|" {
            out.push(count);
            count = 0;
        } else {
            count += 1;
        }
    }
    out.push(count);
    out
}

/// 实参个数是否匹配任意一个重载签名。
pub fn arity_matches(spec: &CommandSpec, argc: usize) -> bool {
    arity_overloads(spec).contains(&argc)
}

/// 人类可读签名：`name(&str, &str)` / `name(f64) | name(&str)`。
pub fn signature_text(spec: &CommandSpec) -> String {
    let mut sigs: Vec<String> = Vec::new();
    if spec.params.is_empty() {
        sigs.push(format!("{}()", spec.name));
    } else {
        let mut current: Vec<&str> = Vec::new();
        for item in spec.params {
            if *item == "|" {
                sigs.push(format!("{}({})", spec.name, current.join(", ")));
                current.clear();
            } else {
                current.push(item);
            }
        }
        sigs.push(format!("{}({})", spec.name, current.join(", ")));
    }
    sigs.join(" / ")
}

/// Rhai 语言内建 / 标准包函数白名单（非方法形态）。
///
/// 注意：若同名引擎命令存在（如 `log`），调用分类会先命中引擎命令，本表只兜底
/// `print` / `println` / 数学与类型转换等语言自带函数，避免误报 `script.unknown_call`。
pub fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "print"
            | "println"
            | "debug"
            | "abs"
            | "sign"
            | "sqrt"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "exp"
            | "ln"
            | "log"
            | "log10"
            | "pow"
            | "floor"
            | "ceil"
            | "round"
            | "int"
            | "fraction"
            | "min"
            | "max"
            | "to_degrees"
            | "to_radians"
            | "type_of"
            | "to_string"
            | "to_debug"
            | "to_int"
            | "to_float"
            | "parse_int"
            | "parse_float"
            | "is_def_var"
            | "is_def_fn"
            | "range"
    )
}

/// 首参为节点名的常用节点命令（用于从字面量实参里提炼「脚本读写的节点」）。
pub const NODE_ARG_COMMANDS: &[&str] = &[
    "get_pos",
    "set_pos",
    "move_by",
    "set_scale",
    "set_rot",
    "set_color",
    "set_color4",
    "set_emissive",
    "set_visible",
    "set_material",
    "set_mesh",
    "exists",
    "remove_node",
    "set_alpha",
];

/// 首参为键名的输入查询命令。
pub const KEY_ARG_COMMANDS: &[&str] = &["key_down", "key_pressed", "key_released"];
