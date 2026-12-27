//! 规范动作片段 ID（canonical clip ID）解析。
//!
//! 合并动作包里的片段名是「动作集前缀 + 动作名 + 可选重复后缀」：
//! `GreatSword_Common_Run_Loop`、`GreatSword_Strafe_Walk_F (2)`。脚本 / 场景只应写
//! 动作名（`Common_Run_Loop`），换一个动作集前缀（`WeaponMaster_LongSword_...`）或换包
//! 时不用改脚本。本模块只做**名字解析**，不碰片段数据。
//!
//! # 解析顺序（`pick_clip_index`）
//!
//! 1. **原始片段名**忽略大小写精确匹配（含 ` (n)` 的旧写法照旧直达）；
//! 2. **规范名**匹配：两侧都去掉末尾 ` (n)` 重复后缀，再对候选片段名剥掉首个 `_` 前的
//!    动作集前缀（`GreatSword_Common_Idle` → `Common_Idle`），与查询名忽略大小写比较；
//! 3. **后缀回退**（仅当查询名本身含 `_`）：候选片段名以 `_<查询名>` 结尾（前一个字符
//!    必须是 `_`）时命中，覆盖动作集前缀本身含下划线的情况
//!    （`WeaponMaster_LongSword_Common_Run_Loop`）。单 token 查询不做后缀匹配，避免
//!    `Idle` 误命中 `Common_Idle` 这类不同动作名。
//!
//! 同一层出现多个候选时：查询自带 ` (n)` 先按同序号副本消歧；否则优先无 ` (n)` 的
//! 基础名；仍多义（多个基础名 / 多个同序号副本）一律返回 `None` —— 不猜。

/// 末尾重复后缀 ` (n)`：`"Walk (2)"` → `("Walk", Some(2))`。
///
/// 只认形如「空格 + 左括号 + 纯数字 + 右括号」的尾巴；`n == 0` 不算重复序号。
pub fn split_duplicate_suffix(raw: &str) -> (&str, Option<u32>) {
    if let Some(rest) = raw.strip_suffix(')') {
        if let Some(open) = rest.rfind(" (") {
            let digits = &rest[open + 2..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = digits.parse::<u32>() {
                    if n >= 1 {
                        return (&raw[..open], Some(n));
                    }
                }
            }
        }
    }
    (raw, None)
}

/// 剥掉首个 `_` 前的动作集前缀：`GreatSword_Common_Idle` → `Common_Idle`。
///
/// 没有 `_`、`_` 在开头或结尾时原样返回（不把空串 / 残缺名当规范名）。
pub fn strip_action_set_prefix(name: &str) -> &str {
    match name.find('_') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[i + 1..],
        _ => name,
    }
}

/// 规范动作 ID：剥掉 ` (n)` 重复后缀与首个 `_` 前的动作集前缀。
pub fn canonical_clip_id(raw: &str) -> String {
    let (base, _) = split_duplicate_suffix(raw);
    strip_action_set_prefix(base).to_string()
}

/// `base` 是否以「`_` + `query`」结尾（忽略大小写，且不把纯 `query` 自身算命中）。
fn ends_with_token(base: &str, query: &str) -> bool {
    if query.is_empty() || base.len() <= query.len() {
        return false;
    }
    let cut = base.len() - query.len();
    base.as_bytes()[cut - 1] == b'_' && base[cut..].eq_ignore_ascii_case(query)
}

/// 在候选片段名里解析查询名，返回命中的下标；多义 / 未命中返回 `None`。
///
/// `names` 是同一个资产前缀下的原始片段名（`anim_clips` 去掉 `"<prefix>/"` 后的部分）。
pub fn pick_clip_index(names: &[&str], query: &str) -> Option<usize> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    // 1) 原始名精确（忽略大小写）
    if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(query)) {
        return Some(i);
    }
    let (q_base, q_dup) = split_duplicate_suffix(query);

    // 候选集 -> 下标；消歧规则见模块文档
    let choose = |cands: Vec<(usize, Option<u32>)>| -> Option<usize> {
        if cands.is_empty() {
            return None;
        }
        if let Some(qd) = q_dup {
            let same: Vec<usize> = cands
                .iter()
                .filter(|(_, d)| *d == Some(qd))
                .map(|(i, _)| *i)
                .collect();
            if same.len() == 1 {
                return Some(same[0]);
            }
            if same.len() > 1 {
                return None;
            }
        }
        let bases: Vec<usize> = cands
            .iter()
            .filter(|(_, d)| d.is_none())
            .map(|(i, _)| *i)
            .collect();
        match bases.len() {
            1 => Some(bases[0]),
            n if n > 1 => None,
            _ => {
                // 全是 ` (n)` 副本：唯一才取
                if cands.len() == 1 {
                    Some(cands[0].0)
                } else {
                    None
                }
            }
        }
    };

    // 2) 规范名匹配：候选剥前缀后与查询（剥重复后缀）相等
    let canonical: Vec<(usize, Option<u32>)> = names
        .iter()
        .enumerate()
        .filter_map(|(i, raw)| {
            let (base, dup) = split_duplicate_suffix(raw);
            let canon = strip_action_set_prefix(base);
            canon.eq_ignore_ascii_case(q_base).then_some((i, dup))
        })
        .collect();
    if let Some(i) = choose(canonical) {
        return Some(i);
    }

    // 3) 后缀回退（仅多 token 查询）：候选（剥重复后缀）以 `_<查询名>` 结尾
    if !q_base.contains('_') {
        return None;
    }
    let suffix: Vec<(usize, Option<u32>)> = names
        .iter()
        .enumerate()
        .filter_map(|(i, raw)| {
            let (base, dup) = split_duplicate_suffix(raw);
            ends_with_token(base, q_base).then_some((i, dup))
        })
        .collect();
    choose(suffix)
}
