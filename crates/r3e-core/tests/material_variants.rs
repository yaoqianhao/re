//! 材质变体（`KHR_materials_variants`）的场景侧契约。
//!
//! 这一层只做「名字 ↔ 序号」的一次解析，渲染层要的是一条 `u16`。三条不变量：
//!
//! 1. **默认不选**：登记后 `selected` 必须仍是 `None` —— 否则 R1 的 32 个变体基线全变；
//! 2. **找不到名字不清空**：`select_material_variant` 失败时保持原选择，不静默回到默认；
//! 3. **作用域是整个资产**：同一资产的所有实例一起换（分段表挂在共享网格上，
//!    这是当前架构下唯一自洽的作用域），所以表按 `AssetId` 存，不按物件。

use r3e_core::{AssetId, Scene};

const A: AssetId = AssetId(7);
const B: AssetId = AssetId(9);

fn scene_with_variants() -> Scene {
    let mut scene = Scene::new();
    assert_eq!(
        scene.register_material_variants(A, vec!["night".into(), "day".into()]),
        2
    );
    scene
}

#[test]
fn registering_does_not_select_anything() {
    let scene = scene_with_variants();
    assert!(scene.selected_material_variant(A).is_none());
    assert!(scene.selected_material_variant_name(A).is_none());
    assert!(
        scene.material_variant_selections().is_empty(),
        "没选的资产不该进渲染侧的查表"
    );
    assert_eq!(scene.material_variant_names(A), ["night", "day"]);
}

#[test]
fn selecting_by_name_maps_to_the_declared_order() {
    let mut scene = scene_with_variants();
    assert!(scene.select_material_variant(A, "day"));
    assert_eq!(scene.selected_material_variant(A), Some(1));
    assert_eq!(scene.selected_material_variant_name(A), Some("day"));
    assert_eq!(scene.material_variant_selections().get(&A), Some(&1));

    // 换回去也是一次普通选择，没有「只能选一次」的状态。
    assert!(scene.select_material_variant(A, "night"));
    assert_eq!(scene.selected_material_variant(A), Some(0));
}

#[test]
fn unknown_name_keeps_the_previous_selection() {
    let mut scene = scene_with_variants();
    assert!(scene.select_material_variant(A, "day"));
    assert!(!scene.select_material_variant(A, "dusk"), "没有这个变体");
    assert_eq!(
        scene.selected_material_variant(A),
        Some(1),
        "选失败不能把已有选择清掉 —— 调用方没法察觉「现在是默认材质了」"
    );
}

#[test]
fn selecting_on_an_asset_without_variants_is_refused() {
    let mut scene = scene_with_variants();
    assert!(!scene.select_material_variant(B, "day"));
    assert!(scene.material_variant_names(B).is_empty());
    assert!(scene.selected_material_variant(B).is_none());
    // 越界下标同样拒绝，且不影响别的资产。
    assert!(!scene.select_material_variant_index(A, 2));
    assert!(scene.selected_material_variant(A).is_none());
    assert!(scene.select_material_variant_index(A, 1));
}

#[test]
fn clearing_returns_to_the_default_material() {
    let mut scene = scene_with_variants();
    assert!(!scene.clear_material_variant(A), "本来就没选");
    assert!(scene.select_material_variant(A, "day"));
    assert!(scene.clear_material_variant(A));
    assert!(scene.selected_material_variant(A).is_none());
    assert!(scene.material_variant_selections().is_empty());
}

#[test]
fn re_registering_keeps_the_first_table_and_selection() {
    // 同一资产被装配两次（两个实例 / 两个 spec）：名字表与选择都不该被第二次覆盖，
    // 否则「摆了第二个实例」会把用户刚选的变体悄悄重置回默认。
    let mut scene = scene_with_variants();
    assert!(scene.select_material_variant(A, "day"));
    scene.register_material_variants(A, vec!["only".into()]);
    assert_eq!(scene.material_variant_names(A), ["night", "day"]);
    assert_eq!(scene.selected_material_variant(A), Some(1));
    // 空表直接忽略：不该把一个有变体的资产登记成「没有变体」。
    assert_eq!(scene.register_material_variants(A, Vec::new()), 0);
    assert_eq!(scene.material_variant_names(A).len(), 2);
}
