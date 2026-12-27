//! P0.5b / C21：光学可见性频道的收集级判据（不开窗口、纯 CPU）。
//!
//! 口径（契约 §6.6）：
//! - 可见 ⇔ `node.visible && node.channels ∩ view_channels ≠ ∅`；
//! - 灯光同样按 `channels ∩ view_channels ≠ ∅` 裁剪，`"*"` 跨频道共享；
//! - 非交集物体不进 draw / 光源 / 阴影列表，切频道后可见集合完全替换；
//! - 全局环境光不随频道过滤（由 `effective_directional_light` 保留 `ambient` 体现）。

use r3e_core::splat::{SplatCloud, SplatColorSpace, SPLAT_SH_TOTAL};
use r3e_core::{
    AssetId, Camera, ChannelMask, LocalLight, MeshData, MeshProvider, MeshRef, ObjectDesc, Scene,
};
use r3e_render::splat::collect_splats_in_view;
use r3e_render::{LightsUniform, LocalShadowUniform, ViewFilter};

struct FakeProvider {
    clouds: Vec<SplatCloud>,
}

impl MeshProvider for FakeProvider {
    fn mesh_data(&self, _key: MeshRef) -> Option<MeshData> {
        None
    }

    fn mesh_splats(&self, _key: MeshRef) -> &[SplatCloud] {
        &self.clouds
    }
}

fn cloud(positions: &[[f32; 3]]) -> SplatCloud {
    SplatCloud {
        name: "splat".to_string(),
        node_path: "root/splat".to_string(),
        mesh: 0,
        count: positions.len(),
        positions: positions.to_vec(),
        rotations: vec![[0.0, 0.0, 0.0, 1.0]; positions.len()],
        scales: vec![[0.2, 0.2, 0.2]; positions.len()],
        opacities: vec![1.0; positions.len()],
        sh: vec![[[0.0; 3]; SPLAT_SH_TOTAL]; positions.len()],
        sh_degree: 0,
        sh_rotation: [0.0, 0.0, 0.0, 1.0],
        color_space: SplatColorSpace::LinRec709Display,
    }
}

fn camera() -> Camera {
    Camera {
        position: r3e_core::Vec3::new(0.0, 0.0, 5.0),
        target: r3e_core::Vec3::ZERO,
        aspect: 1.0,
        ..Default::default()
    }
}

/// 红/蓝两个互斥频道 + 共享星号 + 隐藏节点 + 三盏局部光 + 一盏方向光。
fn scene_two_worlds() -> Scene {
    let mut scene = Scene::new();
    let mut spawn = |name: &str, channels: &[&str], visible: bool, mesh: u32| {
        let id = scene
            .spawn(ObjectDesc {
                name: name.to_string(),
                channels: Some(channels.iter().map(|s| s.to_string()).collect()),
                visible: Some(visible),
                ..Default::default()
            })
            .expect("spawn");
        scene.get_mut(id).expect("node").mesh = MeshRef::asset(AssetId(mesh), 0);
        id
    };
    spawn("red_a", &["red"], true, 1);
    spawn("red_b", &["red"], true, 2);
    spawn("blue_a", &["blue"], true, 3);
    spawn("shared", &["*"], true, 4);
    spawn("hidden_red", &["red"], false, 5);

    scene.light.channels = vec!["red".to_string()];
    let mut red = LocalLight::point("red_light", [10.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1.0);
    red.channels = vec!["red".to_string()];
    red.cast_shadow = true;
    let mut blue = LocalLight::point("blue_light", [0.0, 10.0, 0.0], [0.0, 1.0, 0.0], 1.0);
    blue.channels = vec!["blue".to_string()];
    blue.cast_shadow = true;
    let mut shared = LocalLight::point("shared_light", [0.0, 0.0, 10.0], [1.0, 1.0, 1.0], 1.0);
    shared.channels = vec!["*".to_string()];
    shared.cast_shadow = true;
    scene.lights = vec![red, blue, shared];
    scene.update_world_transforms();
    scene
}

fn names(nodes: Vec<&r3e_core::Node>) -> Vec<&str> {
    nodes.into_iter().map(|n| n.name.as_str()).collect()
}

fn filter(scene: &Scene, mask: ChannelMask) -> ViewFilter {
    ViewFilter::for_scene(scene, mask)
}

#[test]
fn draw_and_shadow_lists_replace_per_channel() {
    let scene = scene_two_worlds();
    let reg = scene.channel_registry();
    let red = filter(&scene, reg.mask_of("red"));
    let blue = filter(&scene, reg.mask_of("blue"));
    let all = filter(&scene, ChannelMask::ALL);
    let default = filter(&scene, ChannelMask::DEFAULT);

    assert_eq!(
        names(red.visible_nodes(&scene)),
        vec!["red_a", "red_b", "shared"],
        "红频道只能看到红 + 共享，隐藏节点不入列表"
    );
    assert_eq!(names(blue.visible_nodes(&scene)), vec!["blue_a", "shared"]);
    assert_eq!(
        names(all.visible_nodes(&scene)),
        vec!["red_a", "red_b", "blue_a", "shared"],
        "星号视图看到所有已注册频道，但隐藏节点仍不可见"
    );
    assert_eq!(
        names(default.visible_nodes(&scene)),
        vec!["shared"],
        "缺省频道看不到 red/blue 物体，只剩星号共享物体"
    );

    // 阴影投射列表与 draw 列表同源裁剪：B 频道物体不会在 A 频道留下影子。
    assert_eq!(
        names(red.shadow_casters(&scene)),
        names(red.visible_nodes(&scene))
    );
    assert!(!names(blue.shadow_casters(&scene)).contains(&"red_a"));
    assert!(!names(red.shadow_casters(&scene)).contains(&"blue_a"));

    // 切频道：可见集合完全替换，仅星号物体保留。
    let red_names = names(red.visible_nodes(&scene));
    let blue_names = names(blue.visible_nodes(&scene));
    assert!(red_names
        .iter()
        .all(|n| !blue_names.contains(n) || *n == "shared"));
    assert_eq!(red_names.iter().filter(|n| **n == "shared").count(), 1);
}

#[test]
fn local_lights_and_shadow_layers_filter_by_channel() {
    let scene = scene_two_worlds();
    let reg = scene.channel_registry();
    let red = filter(&scene, reg.mask_of("red"));
    let blue = filter(&scene, reg.mask_of("blue"));

    let red_lights = LightsUniform::from_lights_filtered(&scene.lights, true, &red);
    assert_eq!(red_lights.count[0], 2.0, "红灯 + 共享灯，蓝灯不可见");
    assert_eq!(red_lights.items[0].pos_range[..3], [10.0, 0.0, 0.0]);
    assert_eq!(red_lights.items[1].pos_range[..3], [0.0, 0.0, 10.0]);

    let blue_lights = LightsUniform::from_lights_filtered(&scene.lights, true, &blue);
    assert_eq!(blue_lights.count[0], 2.0, "蓝灯 + 共享灯");
    assert_eq!(blue_lights.items[0].pos_range[..3], [0.0, 10.0, 0.0]);
    assert_eq!(blue_lights.items[1].pos_range[..3], [0.0, 0.0, 10.0]);

    let red_shadow = LocalShadowUniform::from_lights_filtered(&scene.lights, true, &red);
    assert_eq!(red_shadow.params[0], 2.0, "投影列表与灯光列表同序裁剪");
    assert!(red_shadow.slots[0][0] >= 0.0 && red_shadow.slots[1][0] >= 0.0);
    assert_eq!(red_shadow.slots[2][0], -1.0, "被裁掉的蓝灯不得占槽");
    assert!(!red_shadow.layers().is_empty());
}

#[test]
fn directional_light_is_shared_only_within_channel_and_ambient_stays_global() {
    let scene = scene_two_worlds();
    let reg = scene.channel_registry();
    let red = filter(&scene, reg.mask_of("red"));
    let blue = filter(&scene, reg.mask_of("blue"));
    let all = filter(&scene, ChannelMask::ALL);

    assert!(red.directional_light_visible(&scene.light));
    assert!(!blue.directional_light_visible(&scene.light));
    assert!(all.directional_light_visible(&scene.light));

    let red_light = red.effective_directional_light(&scene.light);
    assert_eq!(red_light.intensity, scene.light.intensity);
    assert!(red_light.shadow.enabled);

    let blue_light = blue.effective_directional_light(&scene.light);
    assert_eq!(blue_light.intensity, 0.0, "非交集频道主光关闭");
    assert!(!blue_light.shadow.enabled, "非交集频道不投影");
    assert_eq!(
        blue_light.ambient, scene.light.ambient,
        "环境光全局共享，不随频道过滤"
    );
}

#[test]
fn splat_draw_list_filters_by_channel_and_star_is_shared() {
    let scene = scene_two_worlds();
    let provider = FakeProvider {
        clouds: vec![cloud(&[[0.0, 0.0, 0.0]])],
    };
    let reg = scene.channel_registry();
    let red = filter(&scene, reg.mask_of("red"));
    let blue = filter(&scene, reg.mask_of("blue"));
    let all = filter(&scene, ChannelMask::ALL);
    let default = filter(&scene, ChannelMask::DEFAULT);

    let red_batch = collect_splats_in_view(&scene, &provider, &camera(), (256, 256), &red);
    let blue_batch = collect_splats_in_view(&scene, &provider, &camera(), (256, 256), &blue);
    let all_batch = collect_splats_in_view(&scene, &provider, &camera(), (256, 256), &all);
    let default_batch = collect_splats_in_view(&scene, &provider, &camera(), (256, 256), &default);

    assert_eq!(red_batch.clouds, 3, "red_a + red_b + shared");
    assert_eq!(blue_batch.clouds, 2, "blue_a + shared");
    assert_eq!(all_batch.clouds, 4, "四频道物体全可见，隐藏节点除外");
    assert_eq!(default_batch.clouds, 1, "缺省频道只剩星号共享 splat");
}

#[test]
fn renderer_collection_points_wire_channel_filter() {
    let instancing = include_str!("../src/renderer/instancing.rs");
    assert!(instancing.contains("view.node_visible(node)"));
    assert!(instancing.contains("visible_objects: prepared.len() as u32"));

    let splat = include_str!("../src/splat.rs");
    assert!(splat.contains("view_filter.node_visible(node)"));

    let pass = include_str!("../src/renderer/pass.rs");
    assert!(pass.contains("LightsUniform::from_lights_filtered"));

    let shadow = include_str!("../src/renderer/shadow.rs");
    assert!(shadow.contains("LocalShadowUniform::from_lights_filtered"));

    let particle = include_str!("../src/gpu_particle.rs");
    assert!(particle.contains("view.channels_visible(&instance.frame.channels)"));

    let frame = include_str!("../src/renderer/frame.rs");
    assert!(frame.contains("ViewFilter::for_scene(scene, self.view_channels)"));
    assert!(frame.contains("prepare_instances(scene, &filter, &light)"));
    assert!(frame.contains("prepare_splats(scene, &filter)"));
    assert!(frame.contains("prepare_local_lights(scene, &filter)"));
    assert!(frame.contains("prepare_local_shadow(scene, &filter)"));

    let no_legacy_loop = instancing.matches("if !node.visible {").count()
        + splat.matches("if !node.visible {").count();
    assert_eq!(no_legacy_loop, 0, "收集循环不得保留只看 visible 的旧判据");
}
