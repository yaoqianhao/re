//! 战斗模板注册表：启动扫描 `assets/combat/*.json`。
//!
//! 规则：
//! * 按模板 `id` 注册；坏文件 skip 并报错，重复 id skip 并报错；
//! * 文件名的 stem 必须与模板 `id` 一致；
//! * 模板是只读资产，运行态在 `CombatHost` 的 `CombatWorld` 内，不进场景 / `StateHash`。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use r3e_combat::CombatSpec;

/// 战斗模板注册表（按 id 字典序持有）。
#[derive(Clone, Default)]
pub struct CombatTemplateRegistry {
    templates: BTreeMap<String, Arc<CombatSpec>>,
    errors: Vec<String>,
}

impl CombatTemplateRegistry {
    /// 空表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一条已解析模板（内存注入 / 测试）。id 为空或重复返回 `false`。
    pub fn insert_spec(&mut self, spec: CombatSpec) -> bool {
        let id = spec.id.clone();
        if id.trim().is_empty() {
            self.errors.push("模板 id 为空，已跳过".to_string());
            return false;
        }
        if self.templates.contains_key(&id) {
            let msg = format!("模板 id `{id}` 重复，已跳过");
            log::error!("[combat] {msg}");
            self.errors.push(msg);
            return false;
        }
        self.templates.insert(id, Arc::new(spec));
        true
    }

    /// 解析并注册一段模板 JSON。失败 / 重复 id 记录错误并返回 `false`。
    pub fn insert_json(&mut self, src: &str) -> bool {
        match CombatSpec::from_json(src) {
            Ok(spec) => self.insert_spec(spec),
            Err(e) => {
                let msg = format!("战斗模板 JSON 非法，已跳过: {e}");
                log::error!("[combat] {msg}");
                self.errors.push(msg);
                false
            }
        }
    }

    /// 扫描目录下全部 `*.json`（按文件名排序保证确定性），要求 id 与文件名 stem 一致。
    pub fn load_dir(&mut self, dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            log::info!("[combat] 模板目录 {} 不存在或无权限，跳过", dir.display());
            return 0;
        };
        let mut files: Vec<_> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        files.sort();
        let mut loaded = 0;
        for path in files {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            match std::fs::read_to_string(&path) {
                Ok(src) => match CombatSpec::from_json(&src) {
                    Ok(spec) => {
                        if spec.id != stem {
                            let msg = format!(
                                "战斗模板 {} 的 id `{}` 与文件名 `{stem}` 不一致，已跳过",
                                path.display(),
                                spec.id
                            );
                            log::error!("[combat] {msg}");
                            self.errors.push(msg);
                        } else if self.insert_spec(spec) {
                            loaded += 1;
                        }
                    }
                    Err(e) => {
                        let msg = format!("战斗模板 {} 非法，已跳过: {e}", path.display());
                        log::error!("[combat] {msg}");
                        self.errors.push(msg);
                    }
                },
                Err(e) => {
                    let msg = format!("读取战斗模板 {} 失败: {e}", path.display());
                    log::error!("[combat] {msg}");
                    self.errors.push(msg);
                }
            }
        }
        log::info!("[combat] 模板扫描 {}: 注册 {loaded} 条", dir.display());
        loaded
    }

    /// 按 id 取模板。
    pub fn get(&self, id: &str) -> Option<Arc<CombatSpec>> {
        self.templates.get(id).cloned()
    }

    /// 全部模板 id（升序）。
    pub fn ids(&self) -> Vec<String> {
        self.templates.keys().cloned().collect()
    }

    /// 模板数量。
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// 扫描期错误列表（诊断 / 测试）。
    pub fn errors(&self) -> &[String] {
        &self.errors
    }
}

/// 默认战斗模板目录：项目根下 `assets/combat`。
pub fn default_combat_template_dir() -> std::path::PathBuf {
    crate::cli::find_project_root()
        .join("assets")
        .join("combat")
}

/// 启动装配：扫描默认战斗模板目录。
pub fn load_default_combat_templates() -> CombatTemplateRegistry {
    let mut reg = CombatTemplateRegistry::new();
    let dir = default_combat_template_dir();
    if !dir.is_dir() {
        log::info!("[combat] 默认模板目录 {} 不存在，模板表为空", dir.display());
        return reg;
    }
    reg.load_dir(&dir);
    reg
}
