//! 删除前像：把一棵子树原样抓下来，再把原位插回去。
//!
//! 为什么需要这一对 API：`r3e-doc` 的撤销靠**前像**，而 `Node` 无法由公开接口再造——
//! [`Scene::spawn`] 只会重新分配 `NodeId`、把节点排到 `order` 尾部，还要按 `ObjectDesc`
//! 重新收敛标签 / 材质；`despawn_id` 顺手剪掉的 skins / morphs / 实例记录更是彻底丢失。
//! 于是「删了能撤销」只剩一条路：删之前把整棵子树连同它的位置信息一起抓成值对象，
//! 撤销时按原 `NodeId`、原下标塞回去。
//!
//! 抓的东西分四类，缺一个撤销就不再精确：
//!
//! | 类别 | 为什么必须存 |
//! | --- | --- |
//! | `Node` 本体 | 变换 / 颜色 / 标签 / 角色配置……全部节点状态 |
//! | 位置（`order` 与父 `children` 下标） | `Scene::iter` 决定遍历序，也决定 `state_hash` |
//! | 实例记录 + 模板句柄 | `despawn_id` 会 `forget_instance`，不存回来就永久丢 |
//! | skins / morphs 绑定 | `despawn_id` 会 `prune_skins` / `prune_morphs`，同上 |
//!
//! 不存 `next_id`：`NodeId` 单调递增、永不复用，撤销不前推也不回退它（与 `StateHash`
//! 契约一致——「撤销不等于时空倒流」）。这也是本模块能精确还原子树的边界：
//! 只有当下一个节点还没被分配出去时，`state_hash` 才会与删除前逐位相同。

use std::collections::HashSet;
use std::sync::Arc;

use super::{Node, Scene};
use crate::morph::MorphInstance;
use crate::prefab::{PrefabInstance, PrefabTemplate};
use crate::skin::SkinInstance;
use crate::NodeId;

/// 子树里的一个节点，连同它在各张表里的位置。
#[derive(Debug, Clone)]
struct SubtreeNode {
    /// 节点本体（含 `parent` / `children`，父链信息已经在内）。
    node: Node,
    /// 在 `Scene::order` 里的下标。
    order_index: usize,
    /// 在父节点 `children` 里的下标；`parent = None` 时无意义。
    child_index: usize,
    /// prefab 实例记录（M2-E02）：这个节点是实例时才有。
    instance: Option<(usize, PrefabInstance)>,
    /// 实例握着的模板句柄（不进序列化，`forget_instance` 会一并摘掉）。
    handle: Option<(String, Arc<PrefabTemplate>)>,
}

/// 一棵被删子树的完整前像。
///
/// 由 [`Scene::capture_subtree`] 造出、交给 [`Scene::restore_subtree`] 还原；
/// 本身是纯数据（可 `Clone`），因此能安全地进撤销栈。
#[derive(Debug, Clone)]
pub struct NodeSubtreeSnapshot {
    root: NodeId,
    /// 按 `order` 下标升序——还原时就按这个顺序往 `order` 里插，位置才对得上。
    nodes: Vec<SubtreeNode>,
    /// `(原下标, 蒙皮实例)`，同样升序。
    skins: Vec<(usize, SkinInstance)>,
    /// `(原下标, 形变绑定)`，同样升序。
    morphs: Vec<(usize, MorphInstance)>,
}

impl NodeSubtreeSnapshot {
    /// 这次删除的根节点（`apply` 删的就是它）。
    pub fn root(&self) -> NodeId {
        self.root
    }

    /// 子树节点数（含根）。
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 快照是否为空——不会发生（抓不到根就返回 `None`），保留给调用方做防御式判断。
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// 子树的根名（日志与错误提示用）。
    pub fn root_name(&self) -> Option<&str> {
        self.nodes
            .iter()
            .find(|item| item.node.id == self.root)
            .map(|item| item.node.name.as_str())
    }
}

impl Scene {
    /// 抓取以 `id` 为根的整棵子树（含子物件、实例记录、skins / morphs 绑定）。
    ///
    /// 节点不存在返回 `None`。抓取之后场景**不被改动**——调用方负责在删除前调用它。
    pub fn capture_subtree(&self, id: NodeId) -> Option<NodeSubtreeSnapshot> {
        if !self.nodes.contains_key(&id) {
            return None;
        }
        let ids = self.subtree_ids(id);
        let inside: HashSet<NodeId> = ids.iter().copied().collect();

        let mut nodes: Vec<SubtreeNode> = ids
            .iter()
            .filter_map(|nid| {
                let node = self.nodes.get(nid)?;
                Some(SubtreeNode {
                    order_index: self
                        .order
                        .iter()
                        .position(|cur| cur == nid)
                        .unwrap_or(self.order.len()),
                    child_index: self.child_index_of(node),
                    instance: self
                        .instances
                        .iter()
                        .enumerate()
                        .find(|(_, item)| item.name == node.name)
                        .map(|(index, item)| (index, item.clone())),
                    handle: self
                        .prefab_handles
                        .get(&node.name)
                        .map(|handle| (node.name.clone(), Arc::clone(handle))),
                    node: node.clone(),
                })
            })
            .collect();
        nodes.sort_by_key(|item| item.order_index);

        // 判据与 `prune_skins` / `prune_morphs` 严格对齐：那两处认为「该剪掉」的，
        // 这里就认为「该抓回来」。条件写反会让撤销悄悄少一条绑定。
        let skins = self
            .skins
            .iter()
            .enumerate()
            .filter(|(_, skin)| {
                inside.contains(&skin.mesh_node)
                    || skin.bindings.iter().any(|b| inside.contains(&b.node))
            })
            .map(|(index, skin)| (index, skin.clone()))
            .collect();
        let morphs = self
            .morphs
            .iter()
            .enumerate()
            .filter(|(_, morph)| inside.contains(&morph.mesh_node))
            .map(|(index, morph)| (index, morph.clone()))
            .collect();

        Some(NodeSubtreeSnapshot {
            root: id,
            nodes,
            skins,
            morphs,
        })
    }

    /// 把快照里的子树按原 `NodeId`、原下标插回场景。
    ///
    /// 两种失败（重名 / 同 id 已在场景里）都**在动手之前**判完并整体返回 `Err`：
    /// 撤销失败最多是「这棵树没回来」，绝不能留下半棵树。
    ///
    /// 父节点本身也被删掉时（快照的根挂在快照之外的节点上这种前提被打破），
    /// 还原出来的节点 `parent` 置 `None` 而不是留一个悬空 `NodeId`。
    pub fn restore_subtree(&mut self, snapshot: &NodeSubtreeSnapshot) -> Result<(), String> {
        for item in &snapshot.nodes {
            if self.nodes.contains_key(&item.node.id) {
                return Err(format!("节点 #{} 仍在场景里，无法还原子树", item.node.id));
            }
            if self.name_index.contains_key(&item.node.name) {
                return Err(format!("物件 `{}` 已存在，无法还原子树", item.node.name));
            }
        }

        let inside: HashSet<NodeId> = snapshot.nodes.iter().map(|item| item.node.id).collect();
        for item in &snapshot.nodes {
            // `order`：抓取时已按下标升序，逐条按原下标插入即可复现原顺序；
            // 下标被后续新增挤到末尾之外时贴到末尾，宁可顺序偏后也不要 panic。
            let at = item.order_index.min(self.order.len());
            self.order.insert(at, item.node.id);
            self.name_index.insert(item.node.name.clone(), item.node.id);

            // 父链：子树内部的关系已经带在各自的 `children` 里，只有根（父在子树外）
            // 需要在父的 `children` 里补回自己，否则层级遍历会漏掉整棵子树。
            let mut node = item.node.clone();
            if let Some(pid) = node.parent {
                if inside.contains(&pid) {
                    // 内部父节点的 `children` 由它自己的快照原样恢复，无需再插。
                } else if let Some(parent) = self.nodes.get_mut(&pid) {
                    let at = item.child_index.min(parent.children.len());
                    parent.children.insert(at, item.node.id);
                } else {
                    node.parent = None;
                }
            }

            self.nodes.insert(item.node.id, node);
        }

        // 实例记录与模板句柄成对回来：只回记录不回句柄，`resolve_overrides` 会退化成
        // 「按模板 ID 现查表」，实例就不再是删除前那个模板了。
        for item in &snapshot.nodes {
            if let Some((index, instance)) = &item.instance {
                let at = (*index).min(self.instances.len());
                self.instances.insert(at, instance.clone());
            }
            if let Some((name, handle)) = &item.handle {
                self.prefab_handles.insert(name.clone(), Arc::clone(handle));
            }
        }

        for (index, skin) in &snapshot.skins {
            let at = (*index).min(self.skins.len());
            self.skins.insert(at, skin.clone());
        }
        for (index, morph) in &snapshot.morphs {
            let at = (*index).min(self.morphs.len());
            self.morphs.insert(at, morph.clone());
        }

        self.touch_layout();
        Ok(())
    }

    /// 子树节点 id（前序），用显式栈而不是递归：父子表是数据，环不该让引擎爆栈。
    fn subtree_ids(&self, root: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(node) = self.nodes.get(&id) else {
                continue;
            };
            out.push(id);
            for child in node.children.iter().rev() {
                stack.push(*child);
            }
        }
        out
    }

    /// 节点在父 `children` 里的下标；没有父就是 0。
    fn child_index_of(&self, node: &Node) -> usize {
        let Some(pid) = node.parent else {
            return 0;
        };
        self.nodes
            .get(&pid)
            .and_then(|parent| parent.children.iter().position(|c| *c == node.id))
            .unwrap_or(0)
    }
}
