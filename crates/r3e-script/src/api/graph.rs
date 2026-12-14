//! `KHR_interactivity` 行为图的事件触发面（B8-D2）。
//!
//! 图自己只能被帧循环推进（`onStart` / `onTick`）；`onSelect` / `onHoverIn` /
//! `onHoverOut` 是**外部事件**——规范里由控制器的射线交互发起。本仓还没有那套控制器
//! 系统，所以先把「告诉图用户点了/划过哪个物件」暴露成两条脚本命令：
//!
//! ```text
//! let hit = pick_select_at(mouse_x(), mouse_y());
//! if hit.hit { graph_select(hit.node); }
//! ```
//!
//! 两个入口都走 [`ScriptContext::write`]——图要写节点 TRS，必须有 `&mut Scene`。
//! 返回 false 表示「这次派发没有落到任何图实例上」（资产没声明图 / 该节点没有映射 /
//! 节点不存在），调用方不必区分，也不会因此报错。

use super::*;

/// 注册行为图的事件入口。
pub(super) fn register(engine: &mut Engine, ctx: &ScriptContext) {
    // 选中事件。载荷里的两个点：
    // * `selectionPoint` 取命中节点的世界位置（图一般只拿它做「选中点在哪里」的参考）；
    // * `selectionRayOrigin` 取相机位置（脚本没有屏幕射线时最接近的近似）。
    // 世界矩阵是上一帧提交值：脚本本来就在 `update_world_transforms` 之前跑，
    // 为两个载荷刷一遍全场矩阵不值得，差一帧对图里的逻辑没有影响。
    let c = ctx.clone();
    engine.register_fn("graph_select", move |node: i64| -> bool {
        let Some(id) = node_id_of(node) else {
            return false;
        };
        c.write(|scene| {
            let Some(p) = scene.get(id).map(|n| n.world_position()) else {
                return false;
            };
            let origin = scene.camera.position;
            scene.graph_select(
                id,
                [f64::from(p.x), f64::from(p.y), f64::from(p.z)],
                [
                    f64::from(origin.x),
                    f64::from(origin.y),
                    f64::from(origin.z),
                ],
            )
        })
    });

    // 悬停事件。`node <= 0`（`pick_*` 未命中给的就是 -1）= 离开上一个悬停目标，
    // 口径与拾取返回值的「没有目标」一致，脚本不用再记一个特殊常量。
    let c = ctx.clone();
    engine.register_fn("graph_hover", move |node: i64| -> bool {
        let entered = node_id_of(node);
        c.write(|scene| scene.graph_hover(entered))
    });
}

/// `i64` 脚本节点号 → `NodeId`；非正值（含 `pick_*` 的 -1）视为「没有目标」。
fn node_id_of(node: i64) -> Option<NodeId> {
    (node > 0).then_some(node as NodeId)
}
