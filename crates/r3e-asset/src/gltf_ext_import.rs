//! 五个「gltf crate 表达不了」的扩展的导入桥。
//!
//! 这五项**必须**从原始 JSON 读，原因各不相同，但落点是同一个：
//!
//! | 扩展 | 为什么 gltf 1.4 读不到 |
//! |---|---|
//! | `KHR_interactivity` | 行为图没有对应的 Rust 类型，`extensions` 里是裸 `serde_json` |
//! | `KHR_physics_rigid_bodies` | 同上（`motion` / `collider` / 关节 / 材质） |
//! | `KHR_implicit_shapes` | 同上；且 2.1 草案把 `shapes[]` 提成了顶层，两处形态并存 |
//! | `KHR_node_hoverability` / `selectability` | 只有布尔字段，但取值要沿父链解析 |
//! | `KHR_accessor_float64` | `componentType = 5130` 落进 `Checked::Invalid`，`data_type()` 会 panic |
//!
//! 这一层的价值是**只有一份 glTF JSON 解析器**：`gltf_ext_json` 负责取字节，
//! 各扩展模块负责解释，这里只负责「一次读盘、一个入口、一份统计」。
//!
//! 摊到单独文件的第二个理由：`gltf_import.rs` 已经贴着单文件行数上限，
//! 而这段逻辑（读原始 JSON → 填 [`AssetExtensions`]）是**可整体删除的**
//! —— 去掉它其余导入流程不变，正是应该独立出去的那种代码。

use std::path::Path;

use serde_json::Value;

use crate::gltf_f64::Float64Accessors;
use crate::AssetExtensions;

/// 一次导入所需的原始扩展数据。
///
/// `doc` 与 `f64` 同源同生命周期：`doc_json` 是解析出来的整份文档，
/// `f64` 是从 bufferView 预解析的 float64 accessor 表（属性读取时按需查）。
pub(crate) struct ExtensionsSource {
    doc: Option<Value>,
    f64: Float64Accessors,
}

impl ExtensionsSource {
    /// 读盘并预解析。资产读不出来时返回空壳（导入主流程会自己报错）。
    pub(crate) fn load(path: &Path) -> Self {
        let doc = crate::gltf_ext_json::load(path);
        let f64 = doc
            .as_ref()
            .map(Float64Accessors::parse)
            .unwrap_or_default();
        if !f64.is_empty() {
            log::info!(
                "glTF: 发现 {} 个 float64 accessor（KHR_accessor_float64），导入时窄化为 f32",
                f64.len()
            );
        }
        Self { doc, f64 }
    }

    /// float64 accessor 表（`gltf_primitive` 的属性读取要用）。
    pub(crate) fn float64(&self) -> &Float64Accessors {
        &self.f64
    }

    /// 整份原始 JSON。`KHR_materials_variants` 这类「gltf-json 没有类型、只要读一遍」
    /// 的扩展直接从这里拿，不再各读一次盘。
    pub(crate) fn json(&self) -> Option<&Value> {
        self.doc.as_ref()
    }

    /// 把原始 JSON 翻成 [`AssetExtensions`]。
    ///
    /// 单个扩展解析失败**不会**让整份资产失败：坏数据留给各自的 warning，
    /// 其余照常给（与 `KHR_interactivity` 「图无效则该图被拒」粒度一致）。
    pub(crate) fn collect(&self) -> AssetExtensions {
        let mut ext = AssetExtensions::default();
        let Some(json) = &self.doc else {
            return ext;
        };
        ext.shapes = crate::gltf_shapes::parse(json);
        let physics = crate::gltf_physics::parse(json);
        ext.graph_warnings.extend(physics.warnings.iter().cloned());
        if !physics.is_empty() {
            ext.physics = Some(physics);
        }
        ext.interaction = crate::gltf_interaction::parse_flags(json);
        let (graphs, warnings) = crate::gltf_interaction::parse_graphs(json);
        ext.graphs = graphs;
        ext.graph_warnings.extend(warnings);
        let (xmp_packets, xmp_refs) = crate::gltf_xmp::parse(json);
        ext.xmp_packets = xmp_packets;
        ext.xmp_refs = xmp_refs;
        let stats = self.f64.stats();
        ext.float64_accessors = self.f64.len();
        ext.float64_lossy_components = stats.lossy_components;
        ext.float64_max_abs = stats.max_abs;
        ext
    }
}
