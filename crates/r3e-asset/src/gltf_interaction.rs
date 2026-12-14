//! 交互相关扩展：`KHR_node_hoverability` / `KHR_node_selectability` / `KHR_interactivity`。
//!
//! 三个扩展共享一个语义：**沿父链继承的布尔开关**（hoverability / selectability）
//! 与**挂在节点上的行为图**（interactivity）。放在同一个模块里是因为它们必须一起用：
//!
//! * 悬停 / 选中的拾取结果要按 `hoverable` / `selectable` 过滤 —— 规范明确
//!   「射线命中第一个 *可悬停* 的对象，前面的不可悬停对象被跳过，与不透明度、
//!   可见性无关」；
//! * 过滤后的命中要按**父链冒泡**喂给行为图里的 `event/onHoverIn` / `event/onSelect`
//!   （见 `r3e_core::interactivity::vm::GraphVm::select` / `hover`）；
//! * 两个扩展还规定了交互节点的默认配置：`nodeIndex` 缺失或越界时**永不激活**。
//!
//! 继承规则（两个扩展措辞完全一样）：节点可交互 ⟺ 它自己和所有祖先都没有写 `false`。
//! 所以「关掉一个父节点」就能一次关掉整棵子树，这正是扩展的设计意图。
//!
//! 图解析失败的粒度是**单张图**：`graphs[]` 里某张坏了只丢那张并记 warning，
//! 不让整份资产加载失败 —— 与规范「图无效则该图 MUST be rejected」一致。

use serde_json::Value;

use r3e_core::interactivity::{Graph, GraphError};

use super::gltf_ext_json::{array, root_extension};

/// 每个节点的可悬停 / 可选中标志（未写 = true）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InteractionFlags {
    /// 节点自身声明的 `hoverable`；`None` = 未声明。
    hoverable: Vec<Option<bool>>,
    /// 节点自身声明的 `selectable`；`None` = 未声明。
    selectable: Vec<Option<bool>>,
}

impl InteractionFlags {
    /// 从「每节点声明」直接构造（`None` = 该节点没写）。
    ///
    /// glTF 导入走 [`parse_flags`]；这个构造器是给**非 glTF 来源**（场景 / 预制体里
    /// 手写的交互声明）和夹具用的——两种来源语义完全一样，消费方（拾取）只看
    /// [`Self::hoverable`] / [`Self::selectable`] 的结果，不必知道它是从哪解析来的。
    pub fn from_declarations(hoverable: Vec<Option<bool>>, selectable: Vec<Option<bool>>) -> Self {
        Self {
            hoverable,
            selectable,
        }
    }

    /// 整份资产是否有节点声明过交互标志。
    ///
    /// 注意判断口径是「有没有人声明」而不是「向量空不空」：`parse_flags`
    /// 只在这两个扩展真的被用到时才分配对齐数组，所以这里直接看数组。
    pub fn is_empty(&self) -> bool {
        self.hoverable.is_empty() && self.selectable.is_empty()
    }

    /// 节点数。
    pub fn len(&self) -> usize {
        self.hoverable.len().max(self.selectable.len())
    }

    /// 显式声明过标志的节点数（两个扩展任一写了就算；未声明的不计）。
    ///
    /// 报告里用这个数而不是 [`Self::len`]：`len` 等于节点总数（因为数组是对齐的），
    /// 拿它写「N 个节点声明」会把「整棵树都没写」说成「全都声明了 true」。
    pub fn declared_count(&self) -> usize {
        (0..self.len())
            .filter(|&i| {
                self.hoverable.get(i).copied().flatten().is_some()
                    || self.selectable.get(i).copied().flatten().is_some()
            })
            .count()
    }

    /// 沿父链解析出「实际可悬停」。`parents[i]` 是节点 i 的父节点。
    pub fn hoverable(&self, node: usize, parents: &[Option<usize>]) -> bool {
        self.resolved(node, parents, &self.hoverable)
    }

    /// 沿父链解析出「实际可选中」。
    pub fn selectable(&self, node: usize, parents: &[Option<usize>]) -> bool {
        self.resolved(node, parents, &self.selectable)
    }

    fn resolved(&self, node: usize, parents: &[Option<usize>], flags: &[Option<bool>]) -> bool {
        let mut cursor = Some(node);
        let mut hops = 0;
        while let Some(n) = cursor {
            if hops > 64 {
                // 父链成环是资产错误；按「不可交互」处理，避免拾取死循环。
                return false;
            }
            hops += 1;
            if flags.get(n).copied().flatten() == Some(false) {
                return false;
            }
            cursor = parents.get(n).copied().flatten();
        }
        true
    }
}

/// 解析节点上的两个标志。
///
/// **两个扩展都没出现时返回空数组**（不是「全 `None` 的对齐数组」）：
/// 否则每个普通资产都会背上一个与节点数等长的 `Vec<None>`，
/// 既白占内存，又让 `AssetExtensions::is_empty()` 永远为假，
/// 「这份资产有没有需要交互的数据」就无从判断。
pub fn parse_flags(doc: &Value) -> InteractionFlags {
    let nodes = array(doc, "nodes");
    let declared = nodes.iter().any(|n| {
        root_extension(n, "KHR_node_hoverability").is_some()
            || root_extension(n, "KHR_node_selectability").is_some()
    });
    if !declared {
        return InteractionFlags::default();
    }
    let mut hoverable = vec![None; nodes.len()];
    let mut selectable = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        hoverable[i] = root_extension(n, "KHR_node_hoverability")
            .and_then(|e| e.get("hoverable"))
            .and_then(|v| v.as_bool());
        selectable[i] = root_extension(n, "KHR_node_selectability")
            .and_then(|e| e.get("selectable"))
            .and_then(|v| v.as_bool());
    }
    InteractionFlags {
        hoverable,
        selectable,
    }
}

/// 解析 `extensions.KHR_interactivity.graphs[]`。
///
/// 返回 `(图, 告警)`：坏图不进结果，但它的问题会以文本留在告警里，
/// 便于 `audit` 直接展示「这张图为什么没跑」。
pub fn parse_graphs(doc: &Value) -> (Vec<Graph>, Vec<String>) {
    let mut graphs = Vec::new();
    let mut warnings = Vec::new();
    let Some(list) = root_extension(doc, "KHR_interactivity")
        .and_then(|e| e.get("graphs"))
        .and_then(|v| v.as_array())
    else {
        return (graphs, warnings);
    };
    for (i, g) in list.iter().enumerate() {
        match Graph::from_json(g) {
            Ok(graph) => graphs.push(graph),
            Err(e) => warnings.push(format!("行为图 {i} 无效（{}），已跳过", describe(&e))),
        }
    }
    (graphs, warnings)
}

fn describe(e: &GraphError) -> String {
    e.to_string()
}

/// 拾取过滤：`pick_all` 的结果里第一处「可悬停」的命中才是 hover 目标。
///
/// 规范要求跳过不可悬停对象（而不是停在它们身上），所以这里**不是**「第一个命中
/// 是否可悬停」而是「第一个可悬停的命中」。
pub fn first_hoverable(
    flags: &InteractionFlags,
    parents: &[Option<usize>],
    hits: impl IntoIterator<Item = usize>,
) -> Option<usize> {
    hits.into_iter().find(|n| flags.hoverable(*n, parents))
}

/// 同 [`first_hoverable`]，按可选中过滤。
pub fn first_selectable(
    flags: &InteractionFlags,
    parents: &[Option<usize>],
    hits: impl IntoIterator<Item = usize>,
) -> Option<usize> {
    hits.into_iter().find(|n| flags.selectable(*n, parents))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_default_true() {
        let doc = serde_json::json!({ "nodes": [{}, {}] });
        let f = parse_flags(&doc);
        let parents = [None, None];
        assert!(f.hoverable(0, &parents));
        assert!(f.selectable(1, &parents));
    }

    #[test]
    fn parent_false_disables_subtree() {
        let doc = serde_json::json!({ "nodes": [
            { "children": [1], "extensions": { "KHR_node_hoverability": { "hoverable": false } } },
            { "extensions": { "KHR_node_hoverability": { "hoverable": true } } }
        ] });
        let f = parse_flags(&doc);
        let parents = [None, Some(0)];
        assert!(!f.hoverable(0, &parents));
        assert!(
            !f.hoverable(1, &parents),
            "祖先写了 false，子节点自己写 true 也没用"
        );
    }

    #[test]
    fn selectability_is_independent_from_hoverability() {
        let doc = serde_json::json!({ "nodes": [
            { "extensions": { "KHR_node_selectability": { "selectable": false } } }
        ] });
        let f = parse_flags(&doc);
        let parents = [None];
        assert!(f.hoverable(0, &parents));
        assert!(!f.selectable(0, &parents));
    }

    #[test]
    fn picking_skips_unhoverable_hits() {
        let doc = serde_json::json!({ "nodes": [
            { "extensions": { "KHR_node_hoverability": { "hoverable": false } } },
            {}
        ] });
        let f = parse_flags(&doc);
        let parents = [None, None];
        assert_eq!(first_hoverable(&f, &parents, [0, 1]), Some(1));
        assert_eq!(first_hoverable(&f, &parents, [0]), None);
    }

    #[test]
    fn cyclic_parent_chain_is_treated_as_unhoverable() {
        let doc = serde_json::json!({ "nodes": [{}] });
        let f = parse_flags(&doc);
        let parents = [Some(0)];
        assert!(!f.hoverable(0, &parents));
    }

    #[test]
    fn graphs_parse_and_bad_graph_is_skipped() {
        let doc = serde_json::json!({
            "extensions": { "KHR_interactivity": { "graphs": [
                { "declarations": [{ "op": "event/onStart" }], "nodes": [{ "declaration": 0 }] },
                { "declarations": [{ "op": "math/add" }], "nodes": [{ "declaration": 9 }] }
            ] } }
        });
        let (graphs, warnings) = parse_graphs(&doc);
        assert_eq!(graphs.len(), 1);
        assert_eq!(graphs[0].node_count(), 1);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("行为图 1"));
    }

    #[test]
    fn no_graphs_extension_is_empty_not_error() {
        let doc = serde_json::json!({ "asset": { "version": "2.0" } });
        let (graphs, warnings) = parse_graphs(&doc);
        assert!(graphs.is_empty());
        assert!(warnings.is_empty());
    }
}
