//! `KHR_node_hoverability` / `KHR_node_selectability` → 场景节点上的交互标志。
//!
//! 为什么在装配期搬一次而不在拾取时现查：拾取在 `r3e-core`，它不知道资产库，
//! 也不该知道 glTF 的节点下标；而两个扩展的继承语义要求**先沿资产父链解析**，
//! 那一份父链只存在于 `AssetEntry::nodes`。资产层已经把它解析成有效值
//! （`InteractionFlags::hoverable` / `selectable`），这里只按「网格 → 所属节点」
//! 搬一次，之后场景自己那份父子关系负责再继承一遍（见 `r3e_core::pick`）。
//!
//! 零迁移：没有这两个扩展的资产 `interaction.is_empty()` 为真，本模块一行不写，
//! 所有节点保持缺省 `true`，与 B8 之前的拾取结果逐位相同。

use r3e_asset::AssetEntry;

/// 资产「每个网格」的有效（可悬停, 可选中），装配期建一次、逐网格读。
///
/// 按网格而不是按节点索引：装配循环的粒度就是 `entry.meshes`（一个网格可能因
/// `EXT_mesh_gpu_instancing` 生成多个场景节点，它们共享同一份声明）。
pub(crate) struct InteractionLookup {
    /// `None` = 没有 glTF 节点引用这个网格（`meshes[]` 里有、`nodes[]` 里没挂）。
    per_mesh: Vec<Option<(bool, bool)>>,
}

impl InteractionLookup {
    /// 沿资产父链解析每个网格的有效标志。
    pub(crate) fn new(entry: &AssetEntry) -> Self {
        let mut per_mesh: Vec<Option<(bool, bool)>> = vec![None; entry.meshes.len()];
        let flags = &entry.extensions.interaction;
        if !flags.is_empty() {
            let parents: Vec<Option<usize>> = entry
                .nodes
                .iter()
                .map(|n| n.parent.map(|p| p as usize))
                .collect();
            for node in &entry.nodes {
                let Some(mesh) = node.mesh else {
                    continue;
                };
                let Some(slot) = per_mesh.get_mut(mesh as usize) else {
                    continue;
                };
                // 同一网格被多个节点引用时取**第一个**声明的那个：与
                // `KHR_node_visibility` 的装配口径一致（那里也是 `find` 首个）。
                if slot.is_some() {
                    continue;
                }
                let index = node.index as usize;
                *slot = Some((
                    flags.hoverable(index, &parents),
                    flags.selectable(index, &parents),
                ));
            }
        }
        Self { per_mesh }
    }

    /// 第 `mesh` 个网格的标志；没有节点引用它时按扩展缺省（都可交互）。
    pub(crate) fn mesh_flags(&self, mesh: usize) -> (bool, bool) {
        self.per_mesh
            .get(mesh)
            .copied()
            .flatten()
            .unwrap_or((true, true))
    }
}
