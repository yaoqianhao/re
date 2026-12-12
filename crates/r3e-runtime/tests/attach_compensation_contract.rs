//! 无蒙皮网格挂到骨架节点时的**变换补偿**契约。
//!
//! 背景（真实缺陷）：无蒙皮资产的顶点在导入期已烘焙了资产世界变换
//! （`gltf_import` 的 `bake_transform`），网格节点自己是独立根、TRS 为单位。
//! 为了让节点动画能驱动它，装配期会把它挂到对应骨架节点下 ——
//! 但骨架节点本身带着同一份 TRS，于是变换被施加两次：
//! `DiffuseTransmissionPlant` 的 `dirt`/`leaves` 整体飘到花盆左上方，
//! 位移量正好等于节点 `translation`（实测 +0.305 / +0.318）。
//!
//! 修法是算「关节世界⁻¹ × 挂载前网格世界」当局部 TRS：静止时两者相消、
//! 画面与不挂载逐位一致，动画推进时网格仍随关节走。

/// 挂载计划（`asset_attach`）：补偿矩阵在这里算。
const ATTACH: &str = include_str!("../src/asset_attach.rs");
/// 写回（`asset_scene`）：把计划里的局部 TRS 落到场景节点上。
const SCENE: &str = include_str!("../src/asset_scene.rs");

#[test]
fn attach_uses_compensation_matrix() {
    assert!(
        ATTACH.contains("joint_world.inverse() * mesh_world"),
        "挂载时必须用「关节世界⁻¹ × 网格世界」算补偿矩阵，否则顶点里已烘焙的\
         资产世界变换会被骨架节点再乘一遍（双变换）"
    );
    assert!(
        ATTACH.contains("to_scale_rotation_translation"),
        "补偿矩阵要分解成节点 TRS 才能写回 `Transform`"
    );
}

#[test]
fn attach_does_not_reset_trs_to_identity() {
    // 旧写法把 TRS 归单位，等价于「假设网格节点原本在世界原点」——正是双变换的来源。
    for bad in [
        "node.transform.position = glam::Vec3::ZERO",
        "node.transform.rotation = glam::Quat::IDENTITY",
        "node.transform.scale = glam::Vec3::ONE",
    ] {
        assert!(
            !SCENE.contains(bad),
            "挂载时把 TRS 归单位是错的（`{bad}`）：骨架节点的 TRS 会再叠一次"
        );
    }
    assert!(
        SCENE.contains("node.transform = plan.local"),
        "写回时必须整块套用计划里的补偿变换"
    );
}

#[test]
fn attach_refreshes_world_cache_first() {
    // `node.world` 是缓存矩阵，spawn 之后还没算过；不先刷一次会拿到陈旧值，
    // 补偿矩阵退化成单位、双变换照旧出现。
    let start = SCENE
        .find("plan_unskinned_attach")
        .expect("asset_scene 里应调用挂载计划");
    // 按**字符边界**往回取 400 字节窗口：源码里全是中文注释，直接 `start - 400`
    // 会切在一个多字节字符中间（`str` 索引会 panic），窗口内容也跟着不可预期。
    let head = &SCENE[..start];
    let from = head
        .char_indices()
        .rev()
        .find(|(i, _)| start - i >= 400)
        .map_or(0, |(i, _)| i);
    let window = &SCENE[from..start];
    assert!(
        window.contains("update_world_transforms"),
        "算补偿矩阵前必须先 `update_world_transforms()` 刷新世界矩阵缓存"
    );
}
