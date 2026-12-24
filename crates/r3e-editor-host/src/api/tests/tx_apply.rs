//! `tx.apply` 白名单里的节点删除（`scene.remove`）宿主层。
//!
//! 这一条原先是一条**删了就撤不回来**的旁路：RPC 直写 `Scene::despawn_id`，既不进
//! 撤销栈也不进版本记账。现在宿主把它翻成 [`CommandKind::despawn_node`]（前像 = 整棵
//! 子树的删除前像），于是「事务里删一个物件」与「事务里改一个属性」变得同构：
//! 暂存期只动影子，提交才落主场景，撤销一次全退。
//!
//! 事务语义本身（冲突、回滚）由 `r3e-doc` 的 `tests/tx.rs` 看守；这里只守两件事：
//! 白名单收了这个 op、以及节点真的（且只）在提交后消失。

use super::*;
use r3e_editor::{INVALID_PARAMS, TX_APPLY_FAILED};

/// 事务期删节点：暂存不碰主场景，提交后落地，撤销把子树还回来。
#[test]
fn tx_apply_scene_remove_暂存不动主场景_提交后才删() {
    let (scene, physics, mut scripts) = fixture();
    let mut api = api(&scene, &physics, &mut scripts);
    let before = scene.borrow().state_hash();
    let tx = begin(&mut api);

    let staged = api
        .tx_apply(&tx, "scene.remove", &json!({ "node": "sphere" }))
        .expect("白名单内的 op 应当被接收");
    assert_eq!(staged["txId"], json!(tx));
    assert_eq!(staged["op"], json!("scene.remove"), "{staged}");
    assert_eq!(staged["staged"], json!(1), "一条 op 记一格暂存");

    assert!(
        scene.borrow().find("sphere").is_some(),
        "暂存期不许碰主场景"
    );
    assert_eq!(scene.borrow().state_hash(), before, "暂存不该推场景哈希");

    api.tx_commit(&tx).expect("提交不该失败");
    assert!(
        scene.borrow().find("sphere").is_none(),
        "提交后节点应被删掉"
    );
    assert_eq!(scene.borrow().undo_depth(), 1, "整笔事务只占一格撤销");

    scene.borrow_mut().undo().expect("撤销不该失败");
    assert!(
        scene.borrow().find("sphere").is_some(),
        "撤销应把节点原位还回来"
    );
    assert_eq!(scene.borrow().state_hash(), before, "撤销后哈希应逐位相同");
}

/// 参数整形：缺 `node` 归参数错误；节点不存在归 `NotFound`（不给「静默删了 0 个」的假成功）。
#[test]
fn tx_apply_scene_remove_参数与目标缺失分开报() {
    let (scene, physics, mut scripts) = fixture();
    let mut api = api(&scene, &physics, &mut scripts);
    let tx = begin(&mut api);

    let missing = api
        .tx_apply(&tx, "scene.remove", &json!({}))
        .expect_err("缺 node 必须报参数错误");
    assert_eq!(missing.code, INVALID_PARAMS, "{missing:?}");

    let unknown = api
        .tx_apply(&tx, "scene.remove", &json!({ "node": "ghost" }))
        .expect_err("不存在的节点必须报错");
    // `DocError::NotFound` 在事务里统一归 `TX_APPLY_FAILED`（与 `scene.settransform`
    // 打到不存在的节点同码）：事务态下「这条命令执行不了」比「哪个 id 找不到」更重要。
    assert_eq!(unknown.code, TX_APPLY_FAILED, "{unknown:?}");
}
