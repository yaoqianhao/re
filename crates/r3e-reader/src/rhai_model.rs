//! Rhai 脚本静态模型：
//! * 语法校验与函数清单来自 `rhai` 公共 API（`Engine::compile` / `AST::iter_functions()`）；
//! * import / 调用点 / 字面量来自 [`crate::rhai_scan`] 的词法扫描；
//! * 调用分类 / 统计 / 引用提炼在文件加载完成后统一汇总。

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::commands;
use crate::model::{
    CallSummary, Diagnostic, Entrypoints, FunctionSummary, ImportSummary, NodesSummary,
    ScriptFileSummary, ScriptStats, ScriptSummary, TemplatesSummary,
};
use crate::rhai_scan::{self, CallFact, ConstVal, FnFact, ScanFacts};
use crate::startup::{display_path, input_dir, read_source};

/// 交叉校验所需的额外事实（字符串字面量及位置）。
#[derive(Debug, Clone, Default)]
pub struct ScriptExtras {
    /// (文件显示路径, 行号, 字符串字面量值)
    pub strings: Vec<(String, usize, String)>,
}

pub struct ScriptOutcome {
    pub summary: Option<ScriptSummary>,
    pub diagnostics: Vec<Diagnostic>,
    pub extras: ScriptExtras,
}

#[derive(Debug, Clone)]
struct FuncMeta {
    name: String,
    params: Vec<String>,
    public: bool,
    line: Option<usize>,
}

#[derive(Debug, Clone)]
struct ImportLink {
    module: String,
    alias: String,
    target: Option<usize>,
}

#[derive(Debug, Clone)]
struct FileData {
    display: String,
    alias: Option<String>,
    bytes: usize,
    lines: usize,
    funcs: Vec<FuncMeta>,
    facts: ScanFacts,
    imports: Vec<ImportLink>,
}

struct Loader {
    files: Vec<FileData>,
    index: HashMap<PathBuf, usize>,
    stack: HashSet<PathBuf>,
    diags: Vec<Diagnostic>,
    root: PathBuf,
}

impl Loader {
    fn load_file(&mut self, path: &Path, alias: Option<String>) -> Option<usize> {
        let key = path.to_path_buf();
        if let Some(&idx) = self.index.get(&key) {
            return Some(idx);
        }
        let display = display_path(&self.root, path);
        if self.stack.contains(&key) {
            self.diags.push(Diagnostic::warn(
                "module.cycle",
                &display,
                format!("import 循环引用：{}", path.display()),
            ));
            return None;
        }
        let is_main = alias.is_none() && self.files.is_empty();
        let text = match read_source(path) {
            Ok(text) => text,
            Err(err) => {
                if is_main {
                    self.diags.push(Diagnostic::error(
                        "input.io",
                        &display,
                        format!("读取脚本 {} 失败：{err}", path.display()),
                    ));
                } else {
                    self.diags.push(Diagnostic::warn(
                        "module.missing",
                        &display,
                        format!("读取模块 {} 失败：{err}", path.display()),
                    ));
                }
                return None;
            }
        };
        let ast = match rhai::Engine::new().compile(&text) {
            Ok(ast) => ast,
            Err(err) => {
                self.diags.push(Diagnostic::error(
                    "input.script_compile",
                    &display,
                    format!("Rhai 编译失败：{err}"),
                ));
                return None;
            }
        };
        let facts = rhai_scan::scan(&text);
        let metas: Vec<(String, Vec<String>, bool)> = ast
            .iter_functions()
            .map(|meta| {
                (
                    meta.name.to_string(),
                    meta.params.iter().map(|p| (*p).to_owned()).collect(),
                    meta.access == rhai::FnAccess::Public,
                )
            })
            .collect();
        let lines = match_lines(&facts.functions, &metas);
        let funcs: Vec<FuncMeta> = metas
            .into_iter()
            .zip(lines)
            .map(|((name, params, public), line)| FuncMeta {
                name,
                params,
                public,
                line,
            })
            .collect();
        let lines_count = text.lines().count();
        let bytes = text.len();
        let raw_imports = facts.imports.clone();

        let idx = self.files.len();
        self.files.push(FileData {
            display: display.clone(),
            alias,
            bytes,
            lines: lines_count,
            funcs,
            facts,
            imports: Vec::new(),
        });
        self.index.insert(key.clone(), idx);
        self.stack.insert(key.clone());

        let base_dir = input_dir(path);
        let mut links = Vec::with_capacity(raw_imports.len());
        for import in raw_imports {
            let module_path = resolve_module_path(&base_dir, &import.module);
            let target = if module_path.is_file() {
                self.load_file(&module_path, Some(import.alias.clone()))
            } else {
                let module_display = display_path(&self.root, &module_path);
                self.diags.push(
                    Diagnostic::warn(
                        "module.missing",
                        &display,
                        format!(
                            "import \"{}\" as {} 找不到模块文件 {}",
                            import.module, import.alias, module_display
                        ),
                    )
                    .at_line(import.line)
                    .with_hint("按 FileModuleResolver 口径：相对脚本目录的 <模块名>.rhai"),
                );
                None
            };
            links.push(ImportLink {
                module: import.module,
                alias: import.alias,
                target,
            });
        }
        self.stack.remove(&key);
        self.files[idx].imports = links;
        Some(idx)
    }
}

fn resolve_module_path(base_dir: &Path, module: &str) -> PathBuf {
    let normalized = module.replace("::", "/");
    if normalized.ends_with(".rhai") {
        base_dir.join(normalized)
    } else {
        base_dir.join(format!("{normalized}.rhai"))
    }
}

fn match_lines(facts: &[FnFact], metas: &[(String, Vec<String>, bool)]) -> Vec<Option<usize>> {
    let mut used = vec![false; facts.len()];
    let mut out = Vec::with_capacity(metas.len());
    for (name, _, _) in metas {
        let mut found = None;
        for (i, fact) in facts.iter().enumerate() {
            if !used[i] && fact.name == *name {
                used[i] = true;
                found = Some(fact.line);
                break;
            }
        }
        out.push(found);
    }
    out
}

/// 解读主脚本及其 import 模块。
pub fn analyze_script(script_path: &Path, root: &Path) -> ScriptOutcome {
    let mut loader = Loader {
        files: Vec::new(),
        index: HashMap::new(),
        stack: HashSet::new(),
        diags: Vec::new(),
        root: root.to_path_buf(),
    };
    let main = loader.load_file(script_path, None);
    let extras = ScriptExtras {
        strings: loader
            .files
            .iter()
            .flat_map(|file| {
                file.facts
                    .strings
                    .iter()
                    .map(|(s, line)| (file.display.clone(), *line, s.clone()))
            })
            .collect(),
    };
    if main.is_none() {
        return ScriptOutcome {
            summary: None,
            diagnostics: loader.diags,
            extras,
        };
    }

    let files = loader.files;
    let diags = loader.diags;
    let (summary, model_diags) = build_summary(&files);
    let mut all_diags = diags;
    all_diags.extend(model_diags);
    ScriptOutcome {
        summary: Some(summary),
        diagnostics: all_diags,
        extras,
    }
}

fn build_summary(files: &[FileData]) -> (ScriptSummary, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let main = &files[0];
    let entrypoints = detect_entrypoints(&main.funcs);
    let mut functions: Vec<FunctionSummary> = main
        .funcs
        .iter()
        .map(|f| FunctionSummary {
            name: f.name.clone(),
            params: f.params.clone(),
            line: f.line,
            public: f.public,
        })
        .collect();
    functions.sort_by(|a, b| {
        (a.line.unwrap_or(usize::MAX), &a.name, a.params.len()).cmp(&(
            b.line.unwrap_or(usize::MAX),
            &b.name,
            b.params.len(),
        ))
    });
    let file_summaries: Vec<ScriptFileSummary> = files
        .iter()
        .map(|f| ScriptFileSummary {
            path: f.display.clone(),
            bytes: f.bytes,
            functions: f.funcs.len(),
        })
        .collect();
    let mut imports = Vec::new();
    for file in files {
        for link in &file.imports {
            let (resolved, func_count) = match link.target {
                Some(idx) => (Some(files[idx].display.clone()), files[idx].funcs.len()),
                None => (None, 0),
            };
            imports.push(ImportSummary {
                module: link.module.clone(),
                alias: link.alias.clone(),
                resolved,
                functions: func_count,
            });
        }
    }

    let mut calls = Vec::new();
    let mut stats = ScriptStats {
        files: files.len(),
        functions: main.funcs.len(),
        lines: files.iter().map(|f| f.lines).sum(),
        ..ScriptStats::default()
    };
    let mut nodes_ref = BTreeSet::new();
    let mut nodes_created = BTreeSet::new();
    let mut has_symbolic_create = false;
    // 体内调用 create_node_json 的脚本函数：其字面量首参视为「被创建的节点名」。
    let mut creator_keys: BTreeSet<String> = BTreeSet::new();
    for file in files {
        for fact in &file.facts.calls {
            if fact.target == "create_node_json" && fact.caller != "<top-level>" {
                creator_keys.insert(node_key(file.alias.as_deref(), &fact.caller));
            }
        }
    }
    let mut keys = BTreeSet::new();
    let mut combat_templates = BTreeSet::new();
    let mut motion_templates = BTreeSet::new();
    let mut non_reversible = BTreeSet::new();
    let mut edges: HashMap<String, Vec<String>> = HashMap::new();

    for file in files {
        for fact in &file.facts.calls {
            let caller_node = node_key(file.alias.as_deref(), &fact.caller);
            let classified = classify(file, files, fact);
            let literal_args: Vec<String> =
                fact.args.iter().flatten().map(ConstVal::render).collect();
            match &classified {
                Classified::Engine { spec, arity_ok } => {
                    stats.engine_calls += 1;
                    *stats
                        .by_domain
                        .entry(commands::domain_name(spec.domain).to_owned())
                        .or_insert(0) += 1;
                    if !spec.reversible {
                        non_reversible.insert(spec.name.to_owned());
                    }
                    if !arity_ok {
                        diags.push(
                            Diagnostic::warn(
                                "script.arity_mismatch",
                                &file.display,
                                format!(
                                    "引擎命令 `{}({})` 传入 {} 个实参，与签名 `{}` 不匹配",
                                    spec.name,
                                    literal_args.join(", "),
                                    fact.argc,
                                    commands::signature_text(spec)
                                ),
                            )
                            .at_line(fact.line),
                        );
                    }
                    extract_refs(
                        fact,
                        &mut nodes_ref,
                        &mut nodes_created,
                        &mut keys,
                        &mut combat_templates,
                        &mut motion_templates,
                        &mut has_symbolic_create,
                    );
                }
                Classified::ScriptFn(target_node) | Classified::ModuleFn(target_node) => {
                    edges
                        .entry(caller_node.clone())
                        .or_default()
                        .push(target_node.clone());
                    if creator_keys.contains(target_node) {
                        if let Some(Some(ConstVal::Str(name))) = fact.args.first() {
                            if is_node_ident(name) {
                                nodes_created.insert(name.clone());
                            }
                        }
                    }
                }
                Classified::Unknown if !fact.is_method => {
                    stats.unknown_calls += 1;
                    let shown = match &fact.namespace {
                        Some(ns) => format!("{ns}::{}", fact.target),
                        None => fact.target.clone(),
                    };
                    diags.push(
                        Diagnostic::warn(
                            "script.unknown_call",
                            &file.display,
                            format!("未知调用 `{shown}({})`：不是引擎命令 / 脚本函数 / 模块函数 / Rhai 内置", fact.argc),
                        )
                        .at_line(fact.line)
                        .with_hint("检查命令拼写，或确认对应函数/模块已定义"),
                    );
                }
                _ => {}
            }
            let (kind, domain, cost, reversible) = match &classified {
                Classified::Engine { spec, .. } => (
                    "engine".to_owned(),
                    Some(commands::domain_name(spec.domain).to_owned()),
                    Some(commands::cost_name(spec.cost).to_owned()),
                    Some(spec.reversible),
                ),
                Classified::ScriptFn(_) => ("script_fn".to_owned(), None, None, None),
                Classified::ModuleFn(_) => ("module_fn".to_owned(), None, None, None),
                Classified::Builtin => ("builtin".to_owned(), None, None, None),
                Classified::Method => ("method".to_owned(), None, None, None),
                Classified::Unknown => ("unknown".to_owned(), None, None, None),
            };
            calls.push(CallSummary {
                file: file.display.clone(),
                caller: caller_node,
                target: fact.target.clone(),
                namespace: fact.namespace.clone(),
                kind,
                domain,
                line: fact.line,
                args: fact.argc,
                cost,
                reversible,
                literal_args,
            });
        }
    }

    calls.sort_by(|a, b| {
        (&a.file, a.line, &a.caller, &a.target, &a.namespace, a.args).cmp(&(
            &b.file,
            b.line,
            &b.caller,
            &b.target,
            &b.namespace,
            b.args,
        ))
    });
    let mut created_prefixes: BTreeSet<String> = BTreeSet::new();
    if has_symbolic_create {
        for file in files {
            for (text, _) in &file.facts.strings {
                if is_node_prefix(text) {
                    created_prefixes.insert(text.clone());
                }
            }
        }
    }

    // 入口可达性：on_start / on_update 沿调用图可达的函数。
    let reachable_from = |entry: &str| -> HashSet<String> {
        let mut seen = HashSet::new();
        let mut queue = VecDeque::new();
        seen.insert(entry.to_owned());
        queue.push_back(entry.to_owned());
        while let Some(cur) = queue.pop_front() {
            if let Some(nexts) = edges.get(&cur) {
                for next in nexts {
                    if seen.insert(next.clone()) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }
        seen
    };
    let on_update_reachable = reachable_from("on_update");
    let mut on_update_calls = 0usize;
    let mut on_update_heavy = BTreeSet::new();
    for call in &calls {
        if call.kind != "engine" || !on_update_reachable.contains(&call.caller) {
            continue;
        }
        on_update_calls += 1;
        if call.cost.as_deref() == Some("Heavy") {
            on_update_heavy.insert(call.target.clone());
        }
    }
    stats.on_update_calls = on_update_calls;
    stats.non_reversible = non_reversible.into_iter().collect();
    stats.on_update_heavy = on_update_heavy.iter().cloned().collect();
    if !stats.on_update_heavy.is_empty() {
        diags.push(
            Diagnostic::info(
                "perf.on_update_heavy",
                "<main>",
                format!(
                    "on_update 可达路径调用了 Heavy 命令：{}",
                    stats.on_update_heavy.join(", ")
                ),
            )
            .with_hint("逐帧路径尽量改用 Cheap/Linear 命令，或移到状态切换时执行"),
        );
    }

    let summary = ScriptSummary {
        files: file_summaries,
        functions,
        entrypoints,
        imports,
        calls,
        summary: stats,
        nodes: NodesSummary {
            referenced: nodes_ref.into_iter().collect(),
            created: nodes_created.into_iter().collect(),
            created_prefixes: created_prefixes.into_iter().collect(),
        },
        keys: keys.into_iter().collect(),
        templates: TemplatesSummary {
            combat: combat_templates.into_iter().collect(),
            motion: motion_templates.into_iter().collect(),
        },
        events_mentioned: Vec::new(),
    };
    (summary, diags)
}

fn node_key(alias: Option<&str>, caller: &str) -> String {
    if caller == "<top-level>" {
        return caller.to_owned();
    }
    match alias {
        Some(a) => format!("{a}::{caller}"),
        None => caller.to_owned(),
    }
}

fn detect_entrypoints(funcs: &[FuncMeta]) -> Entrypoints {
    Entrypoints {
        on_start: funcs
            .iter()
            .any(|f| f.name == "on_start" && f.params.is_empty()),
        on_update: funcs
            .iter()
            .any(|f| f.name == "on_update" && f.params.len() == 1),
    }
}

enum Classified<'a> {
    Engine {
        spec: &'a r3e_core::cmd_spec::CommandSpec,
        arity_ok: bool,
    },
    ScriptFn(String),
    ModuleFn(String),
    Builtin,
    Method,
    Unknown,
}

fn has_local_fn(funcs: &[FuncMeta], name: &str, argc: usize) -> bool {
    funcs
        .iter()
        .any(|f| f.name == name && f.params.len() == argc)
}

fn classify<'a>(file: &'a FileData, files: &'a [FileData], fact: &CallFact) -> Classified<'a> {
    if fact.is_method {
        return Classified::Method;
    }
    if let Some(ns) = &fact.namespace {
        let target = file
            .imports
            .iter()
            .find(|link| link.alias == *ns)
            .and_then(|link| link.target);
        if let Some(idx) = target {
            if has_local_fn(&files[idx].funcs, &fact.target, fact.argc) {
                return Classified::ModuleFn(format!("{ns}::{}", fact.target));
            }
        }
        return Classified::Unknown;
    }
    if let Some(spec) = commands::engine_spec(&fact.target) {
        return Classified::Engine {
            spec,
            arity_ok: commands::arity_matches(spec, fact.argc),
        };
    }
    if has_local_fn(&file.funcs, &fact.target, fact.argc) {
        return Classified::ScriptFn(node_key(file.alias.as_deref(), &fact.target));
    }
    if commands::is_builtin(&fact.target) {
        return Classified::Builtin;
    }
    Classified::Unknown
}

fn is_node_ident(text: &str) -> bool {
    if text.is_empty() || text.len() > 48 {
        return false;
    }
    text.chars().enumerate().all(|(i, c)| {
        if i == 0 {
            c.is_ascii_alphabetic() || c == '_'
        } else {
            c.is_ascii_alphanumeric() || c == '_'
        }
    })
}

/// 动态节点名前缀：`trail_` / `aura_` 之类（只取标识符 + 下划线结尾的字面量）。
fn is_node_prefix(text: &str) -> bool {
    text.len() <= 32
        && text.ends_with('_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && text
            .chars()
            .next()
            .map(|c| c.is_ascii_alphabetic() || c == '_')
            .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn extract_refs(
    fact: &CallFact,
    nodes_ref: &mut BTreeSet<String>,
    nodes_created: &mut BTreeSet<String>,
    keys: &mut BTreeSet<String>,
    combat_templates: &mut BTreeSet<String>,
    motion_templates: &mut BTreeSet<String>,
    has_symbolic_create: &mut bool,
) {
    let arg_str = |idx: usize| -> Option<&str> {
        match fact.args.get(idx) {
            Some(Some(ConstVal::Str(s))) => Some(s.as_str()),
            _ => None,
        }
    };
    if commands::NODE_ARG_COMMANDS.contains(&fact.target.as_str()) {
        if let Some(node) = arg_str(0) {
            nodes_ref.insert(node.to_owned());
        }
    }
    if fact.target == "create_node_json" {
        match arg_str(0) {
            Some(json) => {
                if let Some(name) = node_name_from_json(json) {
                    nodes_created.insert(name);
                }
            }
            None => *has_symbolic_create = true,
        }
    }
    if fact.target == "combat_create" {
        if let Some(template) = arg_str(1) {
            combat_templates.insert(template.to_owned());
        }
    }
    if fact.target == "motion_create" {
        if let Some(template) = arg_str(1) {
            motion_templates.insert(template.to_owned());
        }
    }
    if commands::KEY_ARG_COMMANDS.contains(&fact.target.as_str()) {
        if let Some(key) = arg_str(0) {
            keys.insert(key.to_owned());
        }
    }
}

/// 从 `create_node_json` 的 JSON 字面量里取 `"name"`（解析失败时退回子串查找）。
pub fn node_name_from_json(json: &str) -> Option<String> {
    if let Ok(value) = serde_json::from_str::<Value>(json) {
        if let Some(name) = value.get("name").and_then(Value::as_str) {
            return Some(name.to_owned());
        }
        return None;
    }
    let marker = "\"name\"";
    let rest = &json[json.find(marker)? + marker.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}
