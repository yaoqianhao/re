//! `asset_lights::spawn_asset_lights` 的单测（P1-C）。
//!
//! 拆成独立文件的原因与 `asset_scene_tests.rs` 相同：`asset_lights.rs` 本身要留给实现，
//! 测试塞回去会顶到 800 行门禁；本文件只在 `cfg(test)` 下编译，不扩大公开 API。
//!
//! 覆盖四条契约：
//! 1. 点光 / 聚光进 `scene.lights`，方向光进 `scene.light`（引擎只有一盏主光）；
//! 2. 灯吃 `AssetSpec` 的旋转与平移——资产摆在哪、转多少，灯就跟着走；
//! 3. 局部光源表上限只拦新增、不拦覆盖，同 key 重复装配不累积；
//! 4. 强度原值透传（超过旧的 200 上限也必须原样落地）。

use std::path::PathBuf;

use r3e_asset::{AssetEntry, LightAsset, LightAssetKind};
use r3e_core::{LocalLightKind, Scene, MAX_LIGHT_RANGE, MAX_LOCAL_LIGHTS};

use crate::app::AssetSpec;
use crate::asset_lights::spawn_asset_lights;

const PATH: &str = "assets/lamp.glb";

fn spec() -> AssetSpec {
    AssetSpec {
        path: PathBuf::from(PATH),
        position: None,
        rotation: None,
        scale: None,
        spawn: true,
        anim: None,
    }
}

fn point(name: &str, pos: [f32; 3], intensity: f32) -> LightAsset {
    LightAsset {
        name: name.to_string(),
        kind: LightAssetKind::Point,
        color: [1.0, 0.9, 0.8],
        intensity,
        range: None,
        inner_deg: 0.0,
        outer_deg: 0.0,
        position: pos,
        direction: [0.0, -1.0, 0.0],
        node_index: 0,
        light_index: 0,
    }
}

fn spot(name: &str, pos: [f32; 3], dir: [f32; 3], inner: f32, outer: f32) -> LightAsset {
    LightAsset {
        kind: LightAssetKind::Spot,
        inner_deg: inner,
        outer_deg: outer,
        direction: dir,
        ..point(name, pos, 5.0)
    }
}

fn directional(name: &str, dir: [f32; 3], intensity: f32) -> LightAsset {
    LightAsset {
        kind: LightAssetKind::Directional,
        direction: dir,
        intensity,
        ..point(name, [0.0; 3], intensity)
    }
}

fn entry(lights: Vec<LightAsset>) -> AssetEntry {
    AssetEntry {
        id: r3e_core::AssetId::from_path(PATH),
        source_path: PATH.to_string(),
        meshes: Vec::new(),
        materials: Vec::new(),
        textures: Vec::new(),
        nodes: Vec::new(),
        lights,
        cameras: Vec::new(),
        material_variants: Vec::new(),
        animations: Vec::new(),
        skins: Vec::new(),
        morph_animations: Vec::new(),
        morph_stats: Default::default(),
        color_animations: Vec::new(),
        uv_animations: Vec::new(),
        visibility_animations: Vec::new(),
        intensity_animations: Vec::new(),
        camera_animations: Vec::new(),
        soft_chains: Vec::new(),
        colliders: Vec::new(),
        garment_groups: Vec::new(),
        meta: None,
        extensions: Default::default(),
    }
}

fn assert_vec3_close(actual: [f32; 3], expect: [f32; 3], what: &str) {
    for (a, e) in actual.iter().zip(expect) {
        assert!(
            (a - e).abs() < 1e-4,
            "{what} 应为 {expect:?}，实际 {actual:?}"
        );
    }
}

#[test]
fn local_lights_and_directional_split_correctly() {
    let mut scene = Scene::new();
    let asset = entry(vec![
        directional("sun", [0.0, -1.0, 0.0], 3.5),
        point("bulb", [1.0, 2.0, 3.0], 40.0),
        spot("cone", [0.0, 5.0, 0.0], [0.0, -1.0, 0.0], 20.0, 35.0),
    ]);
    let n = spawn_asset_lights(&mut scene, &asset, &spec(), PATH);
    assert_eq!(n, 3, "三盏灯都应落地");
    assert_eq!(scene.lights.len(), 2, "只有点光与聚光进局部光源表");

    // 方向光 → 主光
    assert_vec3_close(
        scene.light.direction.to_array(),
        [0.0, -1.0, 0.0],
        "主光方向",
    );
    assert!((scene.light.intensity - 3.5).abs() < 1e-6, "主光强度");

    let bulb = scene
        .lights
        .iter()
        .find(|l| l.key.ends_with("#bulb"))
        .expect("点光必须进表");
    assert_eq!(bulb.kind, LocalLightKind::Point);
    assert_vec3_close(bulb.pos, [1.0, 2.0, 3.0], "点光位置");
    // glTF 没写 range ⇒ 用引擎最大半径近似「无截断」
    assert!((bulb.range - MAX_LIGHT_RANGE).abs() < 1e-3);

    let cone = scene
        .lights
        .iter()
        .find(|l| l.key.ends_with("#cone"))
        .expect("聚光必须进表");
    assert_eq!(cone.kind, LocalLightKind::Spot);
    assert!((cone.inner_deg - 20.0).abs() < 1e-4);
    assert!((cone.outer_deg - 35.0).abs() < 1e-4);
    // 资产灯不替作者打开投影
    assert!(!cone.cast_shadow, "资产灯默认不投影");
}

#[test]
fn lights_follow_instance_rotation_and_offset() {
    let mut scene = Scene::new();
    let mut s = spec();
    // 绕 +Y 转 90°：把 +Z 转到 +X
    s.rotation = Some([0.0, std::f32::consts::FRAC_PI_2, 0.0]);
    s.position = Some([10.0, 0.0, 0.0]);
    let asset = entry(vec![
        directional("sun", [0.0, 0.0, 1.0], 1.0),
        point("bulb", [0.0, 0.0, 1.0], 1.0),
    ]);
    spawn_asset_lights(&mut scene, &asset, &s, PATH);

    // 方向随实例旋转
    assert_vec3_close(
        scene.light.direction.to_array(),
        [1.0, 0.0, 0.0],
        "旋转后的主光",
    );
    let bulb = &scene.lights[0];
    // 位置 = R · pos + offset：(0,0,1) 绕 +Y 转 90° 得 (1,0,0)，再平移 (10,0,0)
    assert_vec3_close(bulb.pos, [11.0, 0.0, 0.0], "旋转+平移后的点光");
}

#[test]
fn asset_without_lights_does_not_touch_scene() {
    let mut scene = Scene::new();
    let before_dir = scene.light.direction.to_array();
    let before_int = scene.light.intensity;
    let n = spawn_asset_lights(&mut scene, &entry(Vec::new()), &spec(), PATH);
    assert_eq!(n, 0);
    assert!(scene.lights.is_empty(), "没有灯就不该建表项");
    assert_eq!(scene.light.direction.to_array(), before_dir);
    assert_eq!(scene.light.intensity, before_int);
}

#[test]
fn overflow_is_rejected_but_existing_keys_still_update() {
    let mut scene = Scene::new();
    let many: Vec<LightAsset> = (0..(MAX_LOCAL_LIGHTS + 4))
        .map(|i| point(&format!("p{i}"), [i as f32, 0.0, 0.0], 1.0))
        .collect();
    let n = spawn_asset_lights(&mut scene, &entry(many), &spec(), PATH);
    assert_eq!(n, MAX_LOCAL_LIGHTS, "只装配得下上限那么多");
    assert_eq!(scene.lights.len(), MAX_LOCAL_LIGHTS);

    // 再装一次同样的资产：同 key 覆盖，数量不涨
    let again: Vec<LightAsset> = (0..3)
        .map(|i| point(&format!("p{i}"), [i as f32, 9.0, 0.0], 2.0))
        .collect();
    spawn_asset_lights(&mut scene, &entry(again), &spec(), PATH);
    assert_eq!(scene.lights.len(), MAX_LOCAL_LIGHTS, "覆盖不增加条数");
    assert_vec3_close(scene.lights[0].pos, [0.0, 9.0, 0.0], "同 key 应被更新");
    assert!((scene.lights[0].intensity - 2.0).abs() < 1e-6);
}

#[test]
fn different_instance_position_keeps_its_own_lights() {
    let mut scene = Scene::new();
    let asset = entry(vec![point("bulb", [0.0, 1.0, 0.0], 1.0)]);
    spawn_asset_lights(&mut scene, &asset, &spec(), PATH);
    let mut moved = spec();
    moved.position = Some([5.0, 0.0, 0.0]);
    spawn_asset_lights(&mut scene, &asset, &moved, PATH);
    assert_eq!(scene.lights.len(), 2, "两处摆放是两盏灯，key 必须区分实例");
    assert_vec3_close(scene.lights[0].pos, [0.0, 1.0, 0.0], "原位那盏");
    assert_vec3_close(scene.lights[1].pos, [5.0, 1.0, 0.0], "搬走那盏");
}

#[test]
fn candela_above_legacy_cap_survives() {
    let mut scene = Scene::new();
    // PlaysetLightTest 的 LED：1500 candela，旧的 200 上限会把它压掉 7/8。
    let asset = entry(vec![point("led", [0.0, 3.0, 0.0], 1500.0)]);
    spawn_asset_lights(&mut scene, &asset, &spec(), PATH);
    assert!(
        (scene.lights[0].intensity - 1500.0).abs() < 1e-2,
        "强度必须原值落地，实际 {}",
        scene.lights[0].intensity
    );
}

#[test]
fn lights_on_invisible_nodes_are_not_spawned() {
    // `KHR_node_visibility`：灯挂在节点上，节点不可见（含沿父链继承）⇒ 不装配。
    // `LightVisibility` 就是三个节点挂同一盏灯、其中一条链全藏着的形状。
    use r3e_asset::NodeAsset;

    let mut scene = Scene::new();
    let node = |index: u32, name: &str, visible: bool| NodeAsset {
        index,
        name: name.to_string(),
        path: name.to_string(),
        parent: None,
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        mesh: None,
        visible,
    };
    let mut asset = entry(vec![
        point("hidden_a", [1.0, 1.0, 1.0], 10.0),
        point("visible", [2.0, 2.0, 2.0], 20.0),
        point("hidden_b", [3.0, 3.0, 3.0], 30.0),
    ]);
    asset.nodes = vec![
        node(0, "hidden_a", false),
        node(1, "visible", true),
        node(2, "hidden_b", false),
    ];
    asset.lights[0].node_index = 0;
    asset.lights[1].node_index = 1;
    asset.lights[2].node_index = 2;

    let n = spawn_asset_lights(&mut scene, &asset, &spec(), PATH);
    assert_eq!(n, 1, "只有可见节点上的那盏灯该落地");
    assert_eq!(scene.lights.len(), 1);
    assert!(
        scene.lights[0].key.contains("visible"),
        "key = {}",
        scene.lights[0].key
    );
    // 强度也不能被隐藏灯污染（两盏隐藏灯分别是 10 / 30）。
    assert!((scene.lights[0].intensity - 20.0).abs() < 1e-4);
}

#[test]
fn lights_scale_with_instance_scale() {
    // R1 把资产归一化到单位盒（scale≈0.151）：网格、灯位置、range、光强都必须
    // 吃同一份 scale；漏缩 range 会让点光在缩小后的网格上整面过亮（PointLightIntensityTest）。
    let mut scene = Scene::new();
    let mut s = spec();
    s.scale = Some([0.15, 0.15, 0.15]);
    s.position = Some([0.0, 0.2, 0.0]);
    let mut bulb = point("bulb", [0.0, -2.5, 0.2], 1.0);
    bulb.range = Some(1.125);
    let asset = entry(vec![bulb]);
    spawn_asset_lights(&mut scene, &asset, &s, PATH);
    let l = &scene.lights[0];
    assert_vec3_close(
        l.pos,
        [0.0, 0.2 - 2.5 * 0.15, 0.2 * 0.15],
        "灯位置随缩放+平移",
    );
    assert!(
        (l.range - 1.125 * 0.15).abs() < 1e-4,
        "range 必须缩放，实际 {}",
        l.range
    );
    assert!(
        (l.intensity - 1.0 * 0.15 * 0.15).abs() < 1e-6,
        "光强按 s² 补偿保持相对亮度，实际 {}",
        l.intensity
    );
}
