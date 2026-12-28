//! 解析器的公共数据模型：`--json` 输出契约与 GUI/文本报告共用的结构。
//!
//! 字段固定、顺序固定（serde 按结构体声明顺序输出），同输入两次序列化逐字节一致。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

/// `r3e-reader/1`：JSON 契约版本号。
pub const SCHEMA: &str = "r3e-reader/1";

/// 输入选项（CLI 与 GUI 共用）。
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// 项目根；`None` 时按引擎口径自动探测。
    pub root: Option<PathBuf>,
    /// 场景路径；`None` 时回落 `assets/scene.json`。
    pub scene: Option<PathBuf>,
    /// 脚本路径；`None` 时：给了场景按伴生规则找 `<stem>.rhai`，否则回落 `scripts/main.rhai`。
    pub script: Option<PathBuf>,
    /// 只解读场景，不读脚本。
    pub scene_only: bool,
    /// 只解读脚本，不读场景。
    pub script_only: bool,
    /// AIR 资产路径（`.air.bin` / `.air.json`）；给定时独立解读（未显式给场景/脚本时不再回落默认场景/脚本）。
    pub air: Option<PathBuf>,
    /// 不做外部模板/资源存在性解析。
    pub no_refs: bool,
    /// warn 也算失败退出。
    pub strict: bool,
}

/// 一次完整解读的结果。
#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    pub schema: String,
    pub inputs: InputsSummary,
    pub scene: Option<SceneSummary>,
    pub script: Option<ScriptSummary>,
    /// AIR 资产解读（`.air.bin` / `.air.json`）。
    pub air: Option<AirSummary>,
    pub refs: RefsSummary,
    /// 自动生成的「场景配置一览」：舞台/资产/脚本/绑定/模板角色速查。
    pub overview: OverviewSummary,
    pub diagnostics: Vec<Diagnostic>,
}

impl Analysis {
    /// 指定级别的诊断条数（`error` / `warn` / `info`）。
    pub fn count_severity(&self, severity: &str) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .count()
    }

    /// 是否存在阻断性问题（error；`strict` 时 warn 也算）。
    pub fn failed(&self, strict: bool) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == "error" || (strict && d.severity == "warn"))
    }
}

/// 启动输入摘要（路径均为显示用字符串）。
#[derive(Debug, Clone, Default, Serialize)]
pub struct InputsSummary {
    pub root: String,
    pub scene: Option<String>,
    pub script: Option<String>,
    pub air: Option<String>,
    pub modules: Vec<String>,
    /// 脚本是否由场景同名推导（伴生脚本）而来。
    pub companion: bool,
}

/// 单条诊断。
#[derive(Debug, Clone, Serialize)]
pub struct Diagnostic {
    pub severity: String,
    pub code: String,
    pub path: String,
    pub line: Option<usize>,
    pub message: String,
    pub hint: Option<String>,
}

impl Diagnostic {
    pub fn new(
        severity: &str,
        code: &str,
        path: impl Into<String>,
        line: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: severity.to_owned(),
            code: code.to_owned(),
            path: path.into(),
            line,
            message: message.into(),
            hint: None,
        }
    }

    pub fn error(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("error", code, path, None, message)
    }

    pub fn warn(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("warn", code, path, None, message)
    }

    pub fn info(code: &str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("info", code, path, None, message)
    }

    pub fn at_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

// ---------------------------------------------------------------- 场景摘要

#[derive(Debug, Clone, Default, Serialize)]
pub struct SceneSummary {
    pub name: String,
    pub comment: Option<String>,
    pub camera: Option<CameraSummary>,
    pub light: Option<LightSummary>,
    pub physics: Option<PhysicsSummary>,
    /// 场景 `input` 段原样（缺省为 JSON null）。
    pub input: serde_json::Value,
    pub objects: Vec<ObjectSummary>,
    pub assets: Vec<AssetItem>,
    pub sections: SectionsSummary,
    /// 场景 `assets[].anim.events` 与 AIR 资产 `animations[].notifies` 的事件名（去重排序）。
    pub notify_events: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CameraSummary {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub fov: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LightSummary {
    pub direction: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PhysicsSummary {
    pub enabled: bool,
    pub backend: String,
    pub gravity: [f32; 3],
    pub ground: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObjectSummary {
    pub name: String,
    pub parent: Option<String>,
    pub mesh: Option<String>,
    pub visible: bool,
    pub position: [f32; 3],
    pub world_position: [f32; 3],
    pub tags: Vec<String>,
    pub channels: Vec<String>,
    pub physics: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssetItem {
    pub path: String,
    pub exists: bool,
    pub spawn: bool,
    pub clip: Option<String>,
    pub speed: Option<f32>,
    pub looping: Option<bool>,
    pub fps: Option<f32>,
    pub events: usize,
    pub event_names: Vec<String>,
    pub ik_chains: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SectionsSummary {
    pub materials: usize,
    pub texts: usize,
    pub ui: usize,
    pub terrain: usize,
    pub spawns: usize,
    pub instances: usize,
    pub lights: usize,
    pub probes: usize,
    pub fog_volumes: usize,
    pub environment: bool,
    pub postfx: bool,
    pub fog: bool,
    pub volumetric_fog: bool,
    pub god_rays: bool,
    pub occlusion: bool,
    pub environment_map: bool,
}

// ---------------------------------------------------------------- AIR 摘要

/// AIR 资产（`.air.bin` / `.air.json`）的只读摘要。
#[derive(Debug, Clone, Default, Serialize)]
pub struct AirSummary {
    pub path: String,
    /// `AIRB` 或 `AIR JSON`。
    pub format: String,
    pub file_bytes: u64,
    /// AIRB 头版本；AIR JSON 为 None。
    pub version: Option<u32>,
    pub air_version: Option<u32>,
    pub generator: Option<String>,
    pub source: Option<AirSourceSummary>,
    pub units: Option<AirUnitsSummary>,
    pub blob_bytes: Option<u64>,
    pub stats: AirStatsSummary,
    pub nodes: Vec<AirNodeSummary>,
    pub meshes: Vec<AirMeshSummary>,
    pub materials: Vec<AirMaterialSummary>,
    pub textures: Vec<AirTextureSummary>,
    pub skins: Vec<AirSkinSummary>,
    pub animations: Vec<AirAnimationSummary>,
    pub motions: Vec<AirMotionSummary>,
    pub notify_total: usize,
    pub notify_names: Vec<String>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AirSourceSummary {
    pub path: String,
    pub container: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AirUnitsSummary {
    pub meters_per_unit: f32,
    pub up_axis: String,
    pub front_axis: String,
    pub right_axis: String,
    pub uv_origin: String,
    pub winding: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AirStatsSummary {
    pub nodes: usize,
    pub meshes: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub materials: usize,
    pub textures: usize,
    pub skins: usize,
    pub joints: usize,
    pub animations: usize,
    pub motions: usize,
    pub notifies: usize,
    pub morph_sets: usize,
    pub soft_chains: usize,
    pub colliders: usize,
    pub geometry_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirNodeSummary {
    pub index: u32,
    pub name: String,
    pub path: String,
    pub parent: Option<u32>,
    pub mesh: Option<u32>,
    pub skin: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirMeshSummary {
    pub name: String,
    pub node: String,
    pub vertices: usize,
    pub triangles: usize,
    pub material_parts: usize,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
}

#[derive(Debug, Clone, Serialize)]
pub struct AirMaterialSummary {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub base_color_texture: Option<u32>,
    pub double_sided: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirTextureSummary {
    pub name: String,
    pub slot: String,
    pub mime_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: u64,
    pub embedded: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirSkinSummary {
    pub name: String,
    pub joints: usize,
    pub inverse_bind_matrices: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirAnimationSummary {
    pub name: String,
    pub duration: f32,
    pub tracks: usize,
    pub notifies: Vec<AirNotifySummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirNotifySummary {
    pub time: f32,
    pub end_time: Option<f32>,
    pub name: String,
    pub category: String,
    pub payload: Option<String>,
    pub once_per_loop: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AirMotionSummary {
    pub clip: String,
    pub space: String,
    pub unit: String,
    pub duration: f32,
    pub samples: usize,
    pub total: Option<f32>,
    pub max_speed: Option<f32>,
}

// ---------------------------------------------------------------- 脚本摘要

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScriptSummary {
    pub files: Vec<ScriptFileSummary>,
    pub functions: Vec<FunctionSummary>,
    pub entrypoints: Entrypoints,
    pub imports: Vec<ImportSummary>,
    pub calls: Vec<CallSummary>,
    pub summary: ScriptStats,
    pub nodes: NodesSummary,
    pub keys: Vec<String>,
    pub templates: TemplatesSummary,
    pub events_mentioned: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScriptFileSummary {
    pub path: String,
    pub bytes: usize,
    pub functions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionSummary {
    pub name: String,
    pub params: Vec<String>,
    pub line: Option<usize>,
    pub public: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Entrypoints {
    pub on_start: bool,
    pub on_update: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportSummary {
    pub module: String,
    pub alias: String,
    pub resolved: Option<String>,
    pub functions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CallSummary {
    pub file: String,
    pub caller: String,
    pub target: String,
    pub namespace: Option<String>,
    pub kind: String,
    pub domain: Option<String>,
    pub line: usize,
    pub args: usize,
    pub cost: Option<String>,
    pub reversible: Option<bool>,
    pub literal_args: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScriptStats {
    pub files: usize,
    pub functions: usize,
    pub lines: usize,
    pub engine_calls: usize,
    pub by_domain: BTreeMap<String, usize>,
    pub non_reversible: Vec<String>,
    pub on_update_calls: usize,
    pub on_update_heavy: Vec<String>,
    pub unknown_calls: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NodesSummary {
    pub referenced: Vec<String>,
    pub created: Vec<String>,
    /// `create_node_json` 用动态拼接（如 `"trail_" + i`）创建节点时识别出的名前缀。
    pub created_prefixes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TemplatesSummary {
    pub combat: Vec<String>,
    pub motion: Vec<String>,
}

// ---------------------------------------------------------------- 交叉引用

#[derive(Debug, Clone, Default, Serialize)]
pub struct RefsSummary {
    pub templates: Vec<TemplateRef>,
    pub assets: Vec<AssetRef>,
    pub events_matched: Vec<String>,
    pub events_scene_only: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TemplateRef {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub hitboxes: Option<usize>,
    pub hurtboxes: Option<usize>,
    pub fx_profiles: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssetRef {
    pub path: String,
    pub exists: bool,
}

// ---------------------------------------------------------------- 场景配置一览

/// 自动摘要：把场景/资产/脚本/模板/Rhai 绑定收敛成一份可直接阅读的配置一览。
#[derive(Debug, Clone, Default, Serialize)]
pub struct OverviewSummary {
    pub headline: String,
    pub stage: StageOverview,
    pub assets: Vec<AssetOverview>,
    pub script: Option<ScriptOverview>,
    pub bindings: Vec<BindingOverview>,
    pub templates: Vec<TemplateOverview>,
    pub notify_events: Vec<String>,
    pub events_matched: Vec<String>,
    pub events_scene_only: Vec<String>,
    pub diagnostics: SeverityCounts,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StageOverview {
    pub scene_name: String,
    pub objects_total: usize,
    pub objects_visible: usize,
    pub objects_hidden: usize,
    pub channels_declared: Vec<String>,
    pub physics: Option<String>,
    pub camera_fov: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssetOverview {
    pub path: String,
    pub exists: bool,
    pub role: String,
    pub actor_root: Option<String>,
    pub clip: Option<String>,
    pub notify_events: usize,
    pub ik_chains: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScriptOverview {
    pub main: String,
    pub modules: Vec<String>,
    pub entrypoints: Vec<String>,
    pub functions: usize,
    pub engine_calls: usize,
    pub by_domain: BTreeMap<String, usize>,
    pub keys: Vec<String>,
    pub created_nodes: usize,
    pub created_prefixes: usize,
    pub referenced_nodes: usize,
}

/// Rhai 对动作/战斗模板的绑定调用（`motion_create` / `combat_create`）。
#[derive(Debug, Clone, Serialize)]
pub struct BindingOverview {
    pub call: String,
    pub actor: Option<String>,
    pub template: Option<String>,
    /// 模板参数是否在运行期动态决定（静态扫描无法确定具体模板名）。
    pub dynamic: bool,
    pub caller: String,
    pub line: Option<usize>,
}

/// 单个模板的实际角色说明（从模板 JSON 内容摘要，而非只报文件名）。
#[derive(Debug, Clone, Serialize)]
pub struct TemplateOverview {
    pub kind: String,
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub role: String,
    pub summary: String,
    pub actions: Vec<String>,
    pub hitboxes: Option<usize>,
    pub hurtboxes: Option<usize>,
    pub fx_profiles: Option<usize>,
    pub motion_actions: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct SeverityCounts {
    pub error: usize,
    pub warn: usize,
    pub info: usize,
}
