//! 资产材质 transmission 的透明段归属契约。
//!
//! 玻璃/热浪这类 `KHR_materials_transmission` 材质必须走半透明段：
//! 它一旦被当成不透明件，就会以 `alpha = baseColor.a = 1` 写深度并进入
//! `scene_snapshot`，把罩内的几何（例如锅里的煤）整片盖掉，折射采样也只能
//! 看到罩子自己。这条能力此前只看物件级场景材质键，导致资产材质上的
//! transmission 完全失效（PotOfCoalsAnimationPointer 的 HeatDome 即为实例）。

const INSTANCING: &str = include_str!("../src/renderer/instancing.rs");
const MESH_CACHE: &str = include_str!("../src/renderer/mesh_cache.rs");

#[test]
fn mesh_cache_exposes_per_mesh_transmission() {
    assert!(
        MESH_CACHE.contains("pub(crate) fn mesh_transmission(&self, mesh: MeshRef) -> bool"),
        "MeshCache 必须能按网格查资产材质的 transmission"
    );
    // 判据必须落在材质数据的 pbr_extras 上（KHR_materials_transmission 的落点）
    assert!(
        MESH_CACHE.contains("m.pbr_extras.transmission > 0.0"),
        "transmission 判据必须读 pbr_extras.transmission"
    );
}

#[test]
fn transmissive_decision_covers_asset_and_scene_material() {
    assert!(
        MESH_CACHE.contains("pub(crate) fn mesh_is_transmissive("),
        "必须有一个把资产材质与场景覆盖合并起来的判定入口"
    );
    // 两条来源缺一不可：场景键（物件级覆盖）与资产材质（glTF 常驻写法）
    assert!(
        MESH_CACHE.contains("scene.is_some_and(|m| m.has_transmission())"),
        "场景材质键的 transmission 不能丢"
    );
    assert!(
        MESH_CACHE.contains("|| self.mesh_transmission(mesh)"),
        "资产材质的 transmission 必须参与判定"
    );
}

#[test]
fn transmission_meshes_enter_transparent_bucket() {
    // 三段化后 BLEND 与透射拆开：透射段归属只看 `mesh_is_transmissive`
    // （`mesh_needs_transparent_segment` 会把 BLEND 也并进来，不能再当透射判据）。
    assert!(
        INSTANCING.contains("mesh_is_transmissive(key.0, item.key.2)"),
        "透射段归属必须走 mesh_is_transmissive"
    );
    assert!(
        !INSTANCING.contains("mesh_needs_transparent_segment"),
        "instancing 不能再用合并判定，否则 BLEND 会被归进透射段"
    );
    let seg = INSTANCING
        .find("let is_blend =")
        .map(|i| &INSTANCING[i..(i + 500).min(INSTANCING.len())])
        .expect("找不到分段判定");
    assert!(
        seg.contains("material_transmission"),
        "透射判定必须参与分段"
    );
}
