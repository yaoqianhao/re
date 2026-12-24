//! 删除前像（`Scene::capture_subtree` / `Scene::restore_subtree`）的场景侧测试。
//!
//! 命令层的端到端还原由 `r3e-doc/tests/command.rs` 看守；这里只钉 core 的两条底线：
//! 抓取要连**绑定**一起抓（`despawn_id` 会剪 skins / morphs / 实例记录），
//! 还原要么整棵插回、要么一条都不动。

use super::*;

/// 建一个「父 + 子」的小场景，返回 `(parent_id, child_id)`。
fn two_level() -> (Scene, NodeId, NodeId) {
    let mut scene = Scene::new();
    let parent = scene
        .spawn(ObjectDesc {
            name: "parent".to_string(),
            ..Default::default()
        })
        .expect("parent 应建成功");
    let child = scene
        .spawn(ObjectDesc {
            name: "child".to_string(),
            parent: Some("parent".to_string()),
            ..Default::default()
        })
        .expect("child 应建成功");
    (scene, parent, child)
}

/// `despawn_id` 会 `prune_morphs`：抓取时漏了绑定，撤销就只能把节点插回一个「没有
/// 形变」的空壳，权重也一起丢。
#[test]
fn capture_restore_keeps_morph_binding() {
    let (mut scene, parent, _) = two_level();
    assert!(scene.bind_morph_by_name("parent", 2));
    assert!(scene.set_morph_weight_by_name("parent", 0, 0.75));

    let snapshot = scene.capture_subtree(parent).expect("抓取应成功");
    scene.despawn_id(parent);
    assert!(scene.morph_of(parent).is_none(), "删节点应一并剪掉形变绑定");

    scene.restore_subtree(&snapshot).expect("还原应成功");
    assert_eq!(
        scene.morph_weight_by_name("parent", 0),
        Some(0.75),
        "权重应原样回来"
    );
}

/// 还原要按原 `NodeId` 插回，并且不再动 `next_id`（撤销不等于时空倒流）。
#[test]
fn restore_keeps_node_id_and_does_not_rewind_next_id() {
    let (mut scene, parent, child) = two_level();
    let next_before = scene.next_id();
    let snapshot = scene.capture_subtree(parent).expect("抓取应成功");
    scene.despawn_id(parent);
    assert_eq!(scene.len(), 0, "父删了子也一起走");

    scene.restore_subtree(&snapshot).expect("还原应成功");
    assert_eq!(scene.len(), 2);
    assert!(scene.get(parent).is_some(), "父应回到原 NodeId");
    assert!(scene.get(child).is_some(), "子应回到原 NodeId");
    assert_eq!(scene.next_id(), next_before, "next_id 不回退");
    assert_eq!(
        scene.get(parent).map(|node| node.children.clone()).unwrap(),
        vec![child],
        "父的 children 下标应原样还原"
    );
}

/// 重名是**整体拒绝**：宁可整棵树回不来，也不能插回半棵留下一个「删了一半」的场景。
#[test]
fn restore_rejects_when_name_is_taken_again() {
    let (mut scene, parent, child) = two_level();
    let snapshot = scene.capture_subtree(parent).expect("抓取应成功");
    scene.despawn_id(parent);
    scene
        .spawn(ObjectDesc {
            name: "child".to_string(),
            ..Default::default()
        })
        .expect("同名节点此时应能建出来");

    let err = scene
        .restore_subtree(&snapshot)
        .expect_err("重名必须整体拒绝");
    assert!(err.contains("child"), "错误里要说清是哪个名字冲突：{err}");
    assert_eq!(scene.len(), 1, "失败的还原不得插进任何节点");
    assert!(scene.get(parent).is_none(), "父不该先进去");
    assert!(scene.get(child).is_none(), "子也不该先进去");
}
