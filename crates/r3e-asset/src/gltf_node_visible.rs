//! `KHR_node_visibility` 的静态部分：读本节点声明 + 沿父链求**有效**可见性。
//!
//! 规范原文：若某节点不可见，其所有后代都不可见。所以 `NodeAsset::visible` 存的是
//! 算过父链的结果，而不是本节点自己的那一行 —— 三个消费方（网格装配、灯装配、渲染）
//! 都直接读它，不必各自再爬一遍父链，也就不会出现「某个出口忘了继承」的半实现。
//!
//! 这条扩展在 `NodeVisibilityTest` / `CubeVisibility` / `LightVisibility` 里都写进了
//! `extensionsRequired`，而 `gltf` crate 不认识它：这三个资产是靠
//! `load_after_strict_failure` 的「跳过校验」通道进来的，数据一直在、只是此前没人读。

use crate::NodeAsset;

/// 本节点自己声明的可见性（缺省 `true`）。
pub(super) fn node_visible_self(node: &gltf::Node<'_>) -> bool {
    node.extension_value("KHR_node_visibility")
        .and_then(|ext| ext.get("visible").and_then(|v| v.as_bool()))
        .unwrap_or(true)
}

/// 把「自己不可见」沿父链传给后代。
///
/// `parents[i]` 一定指向**更早**的节点（从根向下建表），所以单趟遍历即可：处理到 `i`
/// 时它的祖先都已经定好了。`hops` 上限只是防御坏文件里的环 —— 树深超过 512 层的
/// 资产本来也不该走这条路径。
pub(super) fn inherit_visibility(nodes: &mut [NodeAsset], parents: &[Option<usize>]) {
    for i in 0..nodes.len() {
        let mut cur = parents.get(i).copied().flatten();
        let mut hops = 0;
        while let Some(p) = cur {
            let Some(parent) = nodes.get(p) else { break };
            if !parent.visible {
                nodes[i].visible = false;
                break;
            }
            cur = parents.get(p).copied().flatten();
            hops += 1;
            if hops > 512 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(index: u32, parent: Option<u32>, visible: bool) -> NodeAsset {
        NodeAsset {
            index,
            name: format!("n{index}"),
            path: format!("n{index}"),
            parent,
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            mesh: None,
            visible,
        }
    }

    #[test]
    fn hidden_parent_hides_all_descendants() {
        // 0(hidden) -> 1 -> 2, 3(visible)，其中 1 自己声明 true、2 什么都没声明。
        let mut nodes = vec![
            node(0, None, false),
            node(1, Some(0), true),
            node(2, Some(1), true),
            node(3, None, true),
        ];
        let parents = [None, Some(0), Some(1), None];
        inherit_visibility(&mut nodes, &parents);
        assert_eq!(
            nodes.iter().map(|n| n.visible).collect::<Vec<_>>(),
            vec![false, false, false, true],
            "只有 0 自己声明，但 1 / 2 是它的后代，必须一起藏"
        );
    }

    #[test]
    fn visible_chain_stays_visible() {
        let mut nodes = vec![node(0, None, true), node(1, Some(0), true)];
        inherit_visibility(&mut nodes, &[None, Some(0)]);
        assert!(nodes.iter().all(|n| n.visible), "全可见的链不该被动过");
    }
}
