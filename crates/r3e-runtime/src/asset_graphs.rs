//! `KHR_interactivity`：为每个资产实例登记图运行态（B8-D2，方案 A）。
//!
//! 图本体在 `AssetExtensions::graphs` 里是**资产级**数据，但运行态必须**每实例一份**：
//! 图里写的 `/nodes/3/translation` 指的是这一个实例的那个节点，两个实例共用一个
//! `GraphVm` 会把 A 的位置写到 B 上。
//!
//! 节点映射只能在装配期建立：场景节点的名字带 `#N` 后缀、glTF 节点下标也没有存进
//! 节点，唯一能反推「glTF 节点 i 是场景里哪个 NodeId」的时刻，就是 `mesh_nodes`
//! 刚生成的那一刻。映射口径与可见性动画一致（`node.mesh → mesh_nodes[mesh]`）：
//!
//! * 有网格的节点 → 该网格装配出的第一个节点；
//! * 没有网格的节点（纯层级 / 灯 / 相机）→ `None`，图读写它们一律返回「解析不了」。
//!
//! 没有图的资产一条都不写（`graphs.is_empty()` → 直接返回），旧资产零迁移。

use r3e_core::{NodeId, Scene};

/// 为一份资产实例登记全部图运行态；返回登记条数。
pub(crate) fn register_asset_graphs(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    path_str: &str,
    mesh_nodes: &[NodeId],
) -> usize {
    if entry.extensions.graphs.is_empty() {
        return 0;
    }
    // glTF 节点表可能稀疏（AIR / FBX 的 `index` 不一定连续），按最大下标开表。
    let slots = entry
        .nodes
        .iter()
        .map(|n| n.index as usize + 1)
        .max()
        .unwrap_or(0);
    let mut nodes: Vec<Option<NodeId>> = vec![None; slots];
    let mut parents: Vec<Option<u32>> = vec![None; slots];
    for n in &entry.nodes {
        let i = n.index as usize;
        if i >= slots {
            continue;
        }
        parents[i] = n.parent;
        nodes[i] = n.mesh.and_then(|m| mesh_nodes.get(m as usize)).copied();
    }
    let addressable = nodes.iter().filter(|n| n.is_some()).count();
    let mut count = 0;
    for graph in &entry.extensions.graphs {
        scene.register_graph(graph, nodes.clone(), parents.clone(), path_str);
        count += 1;
    }
    log::info!(
        "资产 `{path_str}` 登记了 {count} 份行为图（{addressable}/{} 个 glTF 节点可寻址；\
         无网格的节点本实现不支持指针读写）",
        slots
    );
    count
}
