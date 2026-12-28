//! 自研 Rhai 词法扫描器：在**不启用 `rhai` 的 `internals` 特性**的前提下，
//! 从源码中提取 import、函数区间、调用点、实参与字面量。
//!
//! 分工：语法合法性只认 `rhai::Engine::compile`；函数清单/参数只认 `AST::iter_functions()`；
//! 本模块只做词法级事实提取，不判断语法对错，也不执行任何代码。

use std::collections::{BTreeMap, HashSet};

/// 词法单元（空白与注释已被丢弃）。
#[derive(Debug, Clone, PartialEq)]
pub enum TokKind {
    Ident(String),
    Str(String),
    Num(String),
    Char(char),
    Punct(char),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokKind,
    pub line: usize,
}

/// 可折叠的常量值（只覆盖字面量与简单拼接）。
#[derive(Debug, Clone, PartialEq)]
pub enum ConstVal {
    Str(String),
    Num(f64),
    Bool(bool),
    Array(Vec<ConstVal>),
}

impl ConstVal {
    /// 报告/JSON 里的可读文本形态。
    pub fn render(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Num(n) => format_num(*n),
            Self::Bool(b) => b.to_string(),
            Self::Array(items) => {
                let parts: Vec<String> = items.iter().map(Self::render).collect();
                format!("[{}]", parts.join(", "))
            }
        }
    }
}

fn format_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportFact {
    pub module: String,
    pub alias: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnFact {
    pub name: String,
    pub line: usize,
    /// 函数体 `{ ... }` 的 token 下标范围（含 start，不含 end）。
    pub body_start: usize,
    pub body_end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallFact {
    pub caller: String,
    pub target: String,
    pub namespace: Option<String>,
    pub is_method: bool,
    pub line: usize,
    pub argc: usize,
    pub args: Vec<Option<ConstVal>>,
}

#[derive(Debug, Clone, Default)]
pub struct ScanFacts {
    pub imports: Vec<ImportFact>,
    pub functions: Vec<FnFact>,
    pub calls: Vec<CallFact>,
    /// 源码中出现的全部字符串字面量及其行号（按源码顺序，未排序）。
    pub strings: Vec<(String, usize)>,
}

/// 扫描一份 Rhai 源码。
pub fn scan(src: &str) -> ScanFacts {
    let tokens = tokenize(src);
    let imports = find_imports(&tokens);
    let functions = find_functions(&tokens);
    let call_specs = find_calls(&tokens);
    let mut facts = ScanFacts {
        imports,
        functions,
        calls: Vec::new(),
        strings: tokens
            .iter()
            .filter_map(|t| match &t.kind {
                TokKind::Str(s) => Some((s.clone(), t.line)),
                _ => None,
            })
            .collect(),
    };
    let fn_spans: Vec<(usize, usize, String)> = facts
        .functions
        .iter()
        .map(|f| (f.body_start, f.body_end, f.name.clone()))
        .collect();

    // 顶层作用域：跳过所有函数体。
    let mut top_calls = Vec::new();
    scan_scope(
        &tokens,
        0,
        tokens.len(),
        "<top-level>",
        &call_specs,
        &fn_spans,
        &mut top_calls,
    );
    facts.calls.extend(top_calls);
    for func in &facts.functions {
        let mut calls = Vec::new();
        scan_scope(
            &tokens,
            func.body_start,
            func.body_end,
            &func.name,
            &call_specs,
            &[],
            &mut calls,
        );
        facts.calls.extend(calls);
    }
    facts
}

// ---------------------------------------------------------------- 词法

const KEYWORDS: &[&str] = &[
    "if", "while", "for", "switch", "return", "fn", "let", "const", "import", "export", "try",
    "catch", "in", "as", "throw", "private", "break", "continue", "loop", "do", "until", "this",
    "true", "false", "null",
];

pub fn is_keyword(name: &str) -> bool {
    KEYWORDS.contains(&name)
}

fn tokenize(src: &str) -> Vec<Token> {
    let chars: Vec<char> = src.chars().collect();
    let mut tokens = Vec::new();
    let mut line = 1usize;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            let mut depth = 1usize;
            while i < chars.len() && depth > 0 {
                if chars[i] == '\n' {
                    line += 1;
                    i += 1;
                } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if c == '"' || c == '`' {
            let start_line = line;
            let quote = c;
            i += 1;
            let mut text = String::new();
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' {
                    if let Some(next) = chars.get(i + 1).copied() {
                        match next {
                            'n' => text.push('\n'),
                            't' => text.push('\t'),
                            'r' => text.push('\r'),
                            '0' => text.push('\0'),
                            '\\' => text.push('\\'),
                            '"' => text.push('"'),
                            '`' => text.push('`'),
                            '\'' => text.push('\''),
                            other => {
                                text.push('\\');
                                text.push(other);
                            }
                        }
                        if next == '\n' {
                            line += 1;
                        }
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                if ch == quote {
                    i += 1;
                    break;
                }
                if ch == '\n' {
                    line += 1;
                }
                text.push(ch);
                i += 1;
            }
            tokens.push(Token {
                kind: TokKind::Str(text),
                line: start_line,
            });
            continue;
        }
        if c == '\'' {
            // 字符字面量：'a' / '\n'
            let mut value = None;
            let mut j = i + 1;
            if j < chars.len() {
                if chars[j] == '\\' && j + 1 < chars.len() {
                    let ch = chars[j + 1];
                    value = Some(match ch {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        '0' => '\0',
                        other => other,
                    });
                    j += 2;
                } else {
                    value = Some(chars[j]);
                    j += 1;
                }
            }
            if chars.get(j) == Some(&'\'') {
                tokens.push(Token {
                    kind: TokKind::Char(value.unwrap_or('\0')),
                    line,
                });
                i = j + 1;
                continue;
            }
            tokens.push(Token {
                kind: TokKind::Punct('\''),
                line,
            });
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let mut raw = String::new();
            while i < chars.len() {
                let ch = chars[i];
                let digit_part = ch.is_ascii_alphanumeric() || ch == '_';
                let decimal_point = ch == '.'
                    && chars
                        .get(i + 1)
                        .map(|n| n.is_ascii_digit())
                        .unwrap_or(false)
                    && !raw.contains('.');
                if digit_part || decimal_point {
                    raw.push(ch);
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokKind::Num(raw),
                line,
            });
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let mut ident = String::new();
            while i < chars.len() {
                let ch = chars[i];
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    ident.push(ch);
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokKind::Ident(ident),
                line,
            });
            continue;
        }
        tokens.push(Token {
            kind: TokKind::Punct(c),
            line,
        });
        i += 1;
    }
    tokens
}

// ---------------------------------------------------------------- 结构提取

fn find_imports(tokens: &[Token]) -> Vec<ImportFact> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 3 < tokens.len() {
        let is_import = matches!(&tokens[i].kind, TokKind::Ident(s) if s == "import");
        if is_import {
            if let (TokKind::Str(module), TokKind::Ident(as_kw), TokKind::Ident(alias)) = (
                &tokens[i + 1].kind,
                &tokens[i + 2].kind,
                &tokens[i + 3].kind,
            ) {
                if as_kw == "as" {
                    out.push(ImportFact {
                        module: module.clone(),
                        alias: alias.clone(),
                        line: tokens[i].line,
                    });
                }
            }
        }
        i += 1;
    }
    out
}

fn find_functions(tokens: &[Token]) -> Vec<FnFact> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 2 < tokens.len() {
        let is_fn = matches!(&tokens[i].kind, TokKind::Ident(s) if s == "fn");
        if !is_fn {
            i += 1;
            continue;
        }
        let TokKind::Ident(name) = &tokens[i + 1].kind else {
            i += 1;
            continue;
        };
        // 跳过参数列表，找函数体左花括号。
        let mut j = i + 2;
        if !matches!(tokens.get(j).map(|t| &t.kind), Some(TokKind::Punct('('))) {
            i += 1;
            continue;
        }
        let Some(close) = matching(tokens, j, '(', ')') else {
            i += 1;
            continue;
        };
        j = close + 1;
        if !matches!(tokens.get(j).map(|t| &t.kind), Some(TokKind::Punct('{'))) {
            i += 1;
            continue;
        }
        let Some(end) = matching(tokens, j, '{', '}') else {
            i += 1;
            continue;
        };
        out.push(FnFact {
            name: name.clone(),
            line: tokens[i].line,
            body_start: j + 1,
            body_end: end,
        });
        i += 1;
    }
    out
}

/// 找到 `tokens[open_idx]` 对应开括号的闭括号下标（括号成对匹配）。
fn matching(tokens: &[Token], open_idx: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open_idx) {
        if let TokKind::Punct(c) = tok.kind {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
        }
    }
    None
}

struct CallSpec {
    target: String,
    namespace: Option<String>,
    is_method: bool,
    line: usize,
    arg_ranges: Vec<(usize, usize)>,
}

fn find_calls(tokens: &[Token]) -> BTreeMap<usize, CallSpec> {
    let mut map = BTreeMap::new();
    for i in 0..tokens.len() {
        let TokKind::Ident(name) = &tokens[i].kind else {
            continue;
        };
        if is_keyword(name) {
            continue;
        }
        if !matches!(
            tokens.get(i + 1).map(|t| &t.kind),
            Some(TokKind::Punct('('))
        ) {
            continue;
        }
        // 函数定义名 `fn foo(` 不是调用。
        if matches!(tokens.get(i.wrapping_sub(1)).map(|t| &t.kind), Some(TokKind::Ident(prev)) if prev == "fn")
        {
            continue;
        }
        let mut is_method = false;
        let mut namespace = None;
        if matches!(
            tokens.get(i.wrapping_sub(1)).map(|t| &t.kind),
            Some(TokKind::Punct('.'))
        ) {
            is_method = true;
        } else if i >= 3
            && matches!(tokens[i - 1].kind, TokKind::Punct(':'))
            && matches!(tokens[i - 2].kind, TokKind::Punct(':'))
        {
            if let TokKind::Ident(ns) = &tokens[i - 3].kind {
                if is_keyword(ns) {
                    continue;
                }
                namespace = Some(ns.clone());
            }
        }
        let Some(close) = matching(tokens, i + 1, '(', ')') else {
            continue;
        };
        let arg_ranges = split_args(tokens, i + 2, close);
        map.insert(
            i,
            CallSpec {
                target: name.clone(),
                namespace,
                is_method,
                line: tokens[i].line,
                arg_ranges,
            },
        );
    }
    map
}

fn split_args(tokens: &[Token], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if start >= end {
        return out;
    }
    let mut depth = 0i32;
    let mut arg_start = start;
    for (idx, token) in tokens.iter().enumerate().take(end).skip(start) {
        match token.kind {
            TokKind::Punct('(') | TokKind::Punct('[') | TokKind::Punct('{') => depth += 1,
            TokKind::Punct(')') | TokKind::Punct(']') | TokKind::Punct('}') => depth -= 1,
            TokKind::Punct(',') if depth == 0 => {
                out.push((arg_start, idx));
                arg_start = idx + 1;
            }
            _ => {}
        }
    }
    out.push((arg_start, end));
    // 允许尾随逗号（`foo(a, b,)`）：末尾空区间不算实参。
    if out.last().map(|&(a, b)| a >= b).unwrap_or(false) {
        out.pop();
    }
    out
}

fn scan_scope(
    tokens: &[Token],
    start: usize,
    end: usize,
    caller: &str,
    call_specs: &BTreeMap<usize, CallSpec>,
    skip_spans: &[(usize, usize, String)],
    out: &mut Vec<CallFact>,
) {
    let mut env: BTreeMap<String, ConstVal> = BTreeMap::new();
    let mut dirty: HashSet<String> = HashSet::new();
    let mut i = start;
    while i < end {
        if skip_spans.iter().any(|(a, b, _)| i >= *a && i < *b) {
            i += 1;
            continue;
        }
        // let/const 常量绑定
        if matches!(&tokens[i].kind, TokKind::Ident(s) if s == "let" || s == "const") {
            if let (Some(TokKind::Ident(name)), Some(TokKind::Punct('='))) = (
                tokens.get(i + 1).map(|t| &t.kind),
                tokens.get(i + 2).map(|t| &t.kind),
            ) {
                if let Some((val, next)) = eval_expr(tokens, i + 3, end, &env) {
                    let terminated = next >= end
                        || matches!(tokens.get(next).map(|t| &t.kind), Some(TokKind::Punct(';')))
                        || tokens[next].line > tokens[next - 1].line;
                    if terminated && !dirty.contains(name) && !env.contains_key(name) {
                        env.insert(name.clone(), val);
                    } else {
                        dirty.insert(name.clone());
                        env.remove(name);
                    }
                }
            }
            i += 1;
            continue;
        }
        // `name = ...` / `name += ...` 使常量失效（保守：该名字不再用于折叠）
        if let TokKind::Ident(name) = &tokens[i].kind {
            let is_binding = matches!(
                tokens.get(i.wrapping_sub(1)).map(|t| &t.kind),
                Some(TokKind::Ident(prev)) if prev == "let" || prev == "const"
            );
            let next_is_eq = matches!(
                tokens.get(i + 1).map(|t| &t.kind),
                Some(TokKind::Punct('='))
            ) && !matches!(
                tokens.get(i + 2).map(|t| &t.kind),
                Some(TokKind::Punct('='))
            );
            if !is_binding && next_is_eq && env.contains_key(name) {
                dirty.insert(name.clone());
                env.remove(name);
            }
        }
        if matches!(tokens[i].kind, TokKind::Punct('=')) {
            if let Some(TokKind::Ident(name)) = tokens.get(i.wrapping_sub(2)).map(|t| &t.kind) {
                if matches!(
                    tokens.get(i.wrapping_sub(1)).map(|t| &t.kind),
                    Some(TokKind::Punct('+'))
                        | Some(TokKind::Punct('-'))
                        | Some(TokKind::Punct('*'))
                        | Some(TokKind::Punct('/'))
                        | Some(TokKind::Punct('%'))
                ) && env.contains_key(name)
                {
                    dirty.insert(name.clone());
                    env.remove(name);
                }
            }
        }
        if let Some(spec) = call_specs.get(&i) {
            let mut args = Vec::with_capacity(spec.arg_ranges.len());
            for &(a, b) in &spec.arg_ranges {
                if a >= b {
                    args.push(None);
                    continue;
                }
                let folded = eval_expr(tokens, a, b, &env)
                    .filter(|(_, next)| *next == b)
                    .map(|(val, _)| val);
                args.push(folded);
            }
            out.push(CallFact {
                caller: caller.to_owned(),
                target: spec.target.clone(),
                namespace: spec.namespace.clone(),
                is_method: spec.is_method,
                line: spec.line,
                argc: spec.arg_ranges.len(),
                args,
            });
        }
        i += 1;
    }
}

/// 求值一个受限常量表达式：字面量 / 常量名 / 数组字面量 / 括号 / 纯字面量 `+`。
fn eval_expr(
    tokens: &[Token],
    start: usize,
    limit: usize,
    env: &BTreeMap<String, ConstVal>,
) -> Option<(ConstVal, usize)> {
    let (mut value, mut next) = eval_atom(tokens, start, limit, env)?;
    loop {
        if next >= limit {
            break;
        }
        let is_plus = matches!(tokens[next].kind, TokKind::Punct('+'));
        if !is_plus {
            break;
        }
        let Some((rhs, rhs_next)) = eval_atom(tokens, next + 1, limit, env) else {
            break;
        };
        value = match (value, rhs) {
            (ConstVal::Str(a), ConstVal::Str(b)) => ConstVal::Str(a + b.as_str()),
            (ConstVal::Str(a), other) => ConstVal::Str(a + other.render().as_str()),
            (ConstVal::Num(a), ConstVal::Num(b)) => ConstVal::Num(a + b),
            (left, _) => return Some((left, next)),
        };
        next = rhs_next;
    }
    Some((value, next))
}

fn eval_atom(
    tokens: &[Token],
    start: usize,
    limit: usize,
    env: &BTreeMap<String, ConstVal>,
) -> Option<(ConstVal, usize)> {
    if start >= limit {
        return None;
    }
    match &tokens[start].kind {
        TokKind::Str(s) => Some((ConstVal::Str(s.clone()), start + 1)),
        TokKind::Char(c) => Some((ConstVal::Str(c.to_string()), start + 1)),
        TokKind::Num(raw) => {
            let value = parse_num(raw)?;
            Some((ConstVal::Num(value), start + 1))
        }
        TokKind::Punct('-') => {
            if let Some(TokKind::Num(raw)) = tokens.get(start + 1).map(|t| &t.kind) {
                let value = parse_num(raw)?;
                Some((ConstVal::Num(-value), start + 2))
            } else {
                None
            }
        }
        TokKind::Punct('(') => {
            let (value, next) = eval_expr(tokens, start + 1, limit, env)?;
            if matches!(tokens.get(next).map(|t| &t.kind), Some(TokKind::Punct(')'))) {
                Some((value, next + 1))
            } else {
                None
            }
        }
        TokKind::Punct('[') => {
            let mut items = Vec::new();
            let mut cursor = start + 1;
            if matches!(
                tokens.get(cursor).map(|t| &t.kind),
                Some(TokKind::Punct(']'))
            ) {
                return Some((ConstVal::Array(items), cursor + 1));
            }
            loop {
                let (value, next) = eval_expr(tokens, cursor, limit, env)?;
                items.push(value);
                if next >= limit {
                    return None;
                }
                match &tokens[next].kind {
                    TokKind::Punct(',') => cursor = next + 1,
                    TokKind::Punct(']') => return Some((ConstVal::Array(items), next + 1)),
                    _ => return None,
                }
            }
        }
        TokKind::Ident(name) => match name.as_str() {
            "true" => Some((ConstVal::Bool(true), start + 1)),
            "false" => Some((ConstVal::Bool(false), start + 1)),
            _ if is_keyword(name) => None,
            _ => env.get(name).map(|val| (val.clone(), start + 1)),
        },
        _ => None,
    }
}

fn parse_num(raw: &str) -> Option<f64> {
    if let Some(hex) = raw.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).ok().map(|v| v as f64)
    } else if let Some(bin) = raw.strip_prefix("0b") {
        u64::from_str_radix(bin, 2).ok().map(|v| v as f64)
    } else if let Some(oct) = raw.strip_prefix("0o") {
        u64::from_str_radix(oct, 8).ok().map(|v| v as f64)
    } else {
        raw.replace('_', "").parse::<f64>().ok()
    }
}
