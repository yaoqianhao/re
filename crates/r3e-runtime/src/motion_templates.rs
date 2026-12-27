//! 运动模板注册表（P2 契约 C14 / §4.1）：启动扫描 `assets/motion/*.json`。
//!
//! 规则：
//! * 按模板 `id` 注册；坏文件 skip 并报错，重复 id skip 并报错；
//! * 只扫描一次（启动时），热重载不影响已绑定 actor，只影响后续 `motion_create`；
//! * 解析模板时按场景频道注册表编译频道掩码，保证与物理/渲染同 bit 空间；
//!   运行期重建注册表时使用同一名单（写回 `channel_names`）。

use std::collections::BTreeMap;
use std::path::Path;

use r3e_action_motion::MotionSpec;
use r3e_core::ChannelRegistry;

/// 单个模板定义：保留 JSON 源文用于按场景频道表重新编译，`spec` 为默认解析结果。
#[derive(Clone)]
pub struct TemplateDef {
    /// 模板 JSON 源文（扫描目录读入；内存注入可为 `None`）。
    pub source: Option<String>,
    /// 按模板内频道名解析好的规格（无源文时直接使用）。
    pub spec: MotionSpec,
}

/// 模板注册表（按 id 字典序持有）。
#[derive(Clone, Default)]
pub struct TemplateRegistry {
    templates: BTreeMap<String, TemplateDef>,
    errors: Vec<String>,
}

impl TemplateRegistry {
    /// 空表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册一条已解析的模板（内存注入 / 测试）。重复 id 跳过并返回 `false`。
    pub fn insert_spec(&mut self, spec: MotionSpec) -> bool {
        let id = spec.id.clone();
        if id.trim().is_empty() || self.templates.contains_key(&id) {
            return false;
        }
        self.templates
            .insert(id, TemplateDef { source: None, spec });
        true
    }

    /// 解析并注册一段模板 JSON。失败 / 重复 id 记录错误并返回 `false`。
    pub fn insert_json(&mut self, src: &str) -> bool {
        match MotionSpec::from_json_str(src) {
            Ok(spec) => {
                let id = spec.id.clone();
                if id.trim().is_empty() || self.templates.contains_key(&id) {
                    let msg = format!("模板 id `{id}` 为空或重复，已跳过");
                    log::error!("[motion] {msg}");
                    self.errors.push(msg);
                    return false;
                }
                self.templates.insert(
                    id,
                    TemplateDef {
                        source: Some(src.to_string()),
                        spec,
                    },
                );
                true
            }
            Err(e) => {
                let msg = format!("模板 JSON 非法，已跳过: {e}");
                log::error!("[motion] {msg}");
                self.errors.push(msg);
                false
            }
        }
    }

    /// 扫描目录下全部 `*.json`（按文件名排序保证确定性）。返回成功注册数。
    pub fn load_dir(&mut self, dir: &Path) -> usize {
        let Ok(entries) = std::fs::read_dir(dir) else {
            log::info!("[motion] 模板目录 {} 不存在或无权限，跳过", dir.display());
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
            match std::fs::read_to_string(&path) {
                Ok(src) => {
                    if self.insert_json(&src) {
                        loaded += 1;
                    }
                }
                Err(e) => {
                    let msg = format!("读取模板 {} 失败: {e}", path.display());
                    log::error!("[motion] {msg}");
                    self.errors.push(msg);
                }
            }
        }
        log::info!("[motion] 模板扫描 {}: 注册 {loaded} 条", dir.display());
        loaded
    }

    /// 按 id 取模板定义。
    pub fn get(&self, id: &str) -> Option<&TemplateDef> {
        self.templates.get(id)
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

    /// 按场景频道注册表解析模板：频道掩码与场景同 bit 空间，并令
    /// `channel_names` 与注册表名单一致（运行期重建注册表时逐位相同）。
    pub fn resolve(&self, id: &str, registry: &ChannelRegistry) -> Option<MotionSpec> {
        let def = self.get(id)?;
        match &def.source {
            Some(src) => match MotionSpec::from_json_str_with_registry(src, registry) {
                Ok(mut spec) => {
                    spec.channel_names = registry.names().to_vec();
                    Some(spec)
                }
                Err(e) => {
                    log::warn!(
                        "[motion] 模板 `{id}` 按场景频道表重解析失败（{e}），改用默认频道表"
                    );
                    Some(def.spec.clone())
                }
            },
            None => Some(def.spec.clone()),
        }
    }
}

/// 默认模板目录：项目根下 `assets/motion`。
pub fn default_template_dir() -> std::path::PathBuf {
    crate::cli::find_project_root()
        .join("assets")
        .join("motion")
}

/// 启动装配：扫描默认模板目录。
pub fn load_default_templates() -> TemplateRegistry {
    let mut reg = TemplateRegistry::new();
    let dir = default_template_dir();
    if !dir.is_dir() {
        // 真窗口 / 测试目录下可能没有模板：报一条信息即可，不阻断启动。
        log::info!("[motion] 默认模板目录 {} 不存在，模板表为空", dir.display());
        return reg;
    }
    reg.load_dir(&dir);
    reg
}
