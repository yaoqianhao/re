//! 多视角/分屏逐视图频道过滤（契约 §6.6 后续阶段，纯 CPU 收集级 + 接线断言）。
//!
//! 覆盖：
//! - 归一化视口布局与像素换算（左右/上下等分无缝隙、越界夹紧、空视口跳过）；
//! - 每个视图自带相机 + 频道掩码 + 视口的独立描述与宽高比换算；
//! - 逐视图独立收集：物件 / 阴影投射 / 局部光源 / 方向光与环境光；
//! - 渲染器接线：逐视图重设 `view_channels`/`view_camera`/`view_aspect` 并独立
//!   走完整单视图链路，最后按视口合成且全局文本/UI 只画一次。

use r3e_core::{AssetId, Camera, ChannelMask, LocalLight, MeshRef, ObjectDesc, Scene, Vec3};
use r3e_render::{collect_view, collect_views, PixelRect, RenderView, ViewCollection, Viewport};

fn camera(pos: [f32; 3], target: [f32; 3]) -> Camera {
    Camera {
        position: Vec3::new(pos[0], pos[1], pos[2]),
        target: Vec3::new(target[0], target[1], target[2]),
        aspect: 1.0,
        ..Default::default()
    }
}

/// 红/蓝两个互斥频道 + 共享星号 + 隐藏节点 + 三盏局部光 + 一盏红灯方向光。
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

#[test]
fn viewport_half_splits_cover_target_without_gap_or_overlap() {
    let [left, right] = Viewport::split_horizontal();
    assert_eq!(left, Viewport::left_half());
    assert_eq!(right, Viewport::right_half());
    let size = (101, 37);
    let (lr, rr): (PixelRect, PixelRect) = (left.pixel_rect(size), right.pixel_rect(size));
    assert_eq!(lr.x, 0);
    assert_eq!(rr.x, lr.width, "左右视口首尾相接，无缝隙无重叠");
    assert_eq!(rr.x + rr.width, 101);
    assert_eq!(lr.height, 37);
    assert_eq!(rr.height, 37);

    let [top, bottom] = Viewport::split_vertical();
    let (tr, br) = (top.pixel_rect((64, 41)), bottom.pixel_rect((64, 41)));
    assert_eq!(tr.y, 0);
    assert_eq!(br.y, tr.height);
    assert_eq!(br.y + br.height, 41);
    assert_eq!(tr.width, 64);
    assert_eq!(br.width, 64);
}

#[test]
fn viewport_clamps_invalid_values_and_empty_viewports_are_skipped() {
    let v = Viewport::new(-0.5, 0.75, 2.0, 0.5);
    assert_eq!(v.x, 0.0);
    assert_eq!(v.y, 0.75);
    assert_eq!(v.width, 1.0);
    assert_eq!(v.height, 0.25, "高度夹到 y+height ≤ 1");
    let rect = v.pixel_rect((100, 100));
    assert_eq!(rect.y, 75);
    assert_eq!(rect.height, 25);

    let bad = Viewport::new(f32::NAN, 0.0, 0.5, 0.5);
    assert_eq!(bad.x, 0.0);
    let empty = Viewport::new(0.2, 0.2, 0.0, 0.5);
    assert!(empty.is_empty());
    assert!(empty.pixel_rect((128, 128)).is_empty(), "空视口不参与合成");
}

#[test]
fn render_view_keeps_independent_camera_channels_and_viewport() {
    let reg = scene_two_worlds().channel_registry();
    let red = RenderView::new(camera([0.0, 1.0, 5.0], [0.0, 0.0, 0.0]), reg.mask_of("red"))
        .with_viewport(Viewport::left_half());
    let blue = RenderView::new(
        camera([4.0, 2.0, 3.0], [0.0, 0.0, 0.0]),
        reg.mask_of("blue"),
    )
    .with_viewport(Viewport::right_half());
    assert_ne!(red.channels, blue.channels);
    assert_ne!(red.camera.position, blue.camera.position);
    assert_ne!(red.viewport, blue.viewport);
    // 半屏（400×600）宽高比 2/3；全屏（800×600）4/3。
    let rcam = red.camera_for_viewport((800, 600));
    assert!((rcam.aspect - 400.0 / 600.0).abs() < 1e-5);
    let full = RenderView::new(camera([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]), reg.mask_of("red"));
    assert!((full.camera_for_viewport((800, 600)).aspect - 800.0 / 600.0).abs() < 1e-5);
}

#[test]
fn per_view_collection_isolates_objects_shadows_and_lights() {
    let scene = scene_two_worlds();
    let reg = scene.channel_registry();
    let red = RenderView::new(camera([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]), reg.mask_of("red"))
        .with_viewport(Viewport::left_half());
    let blue = RenderView::new(
        camera([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]),
        reg.mask_of("blue"),
    )
    .with_viewport(Viewport::right_half());

    let red_col = collect_view(&scene, red);
    let blue_col = collect_view(&scene, blue);

    assert_eq!(red_col.visible_nodes, vec!["red_a", "red_b", "shared"]);
    assert_eq!(blue_col.visible_nodes, vec!["blue_a", "shared"]);
    assert_eq!(
        red_col.shadow_casters, red_col.visible_nodes,
        "红色视图阴影投射与自身可见集合同源"
    );
    assert_eq!(
        blue_col.shadow_casters, blue_col.visible_nodes,
        "蓝色视图阴影投射不含红物体"
    );
    assert!(!blue_col.shadow_casters.iter().any(|n| n == "red_a"));

    assert_eq!(red_col.local_lights, vec!["red_light", "shared_light"]);
    assert_eq!(blue_col.local_lights, vec!["blue_light", "shared_light"]);
    assert_eq!(red_col.local_light_count(), 2);
    assert_eq!(blue_col.local_light_count(), 2);

    assert!(red_col.directional_visible);
    assert_eq!(red_col.effective_light.intensity, scene.light.intensity);
    assert!(red_col.effective_light.shadow.enabled);
    assert!(!blue_col.directional_visible, "蓝色视图方向光频道不匹配");
    assert_eq!(blue_col.effective_light.intensity, 0.0);
    assert!(!blue_col.effective_light.shadow.enabled);
    assert_eq!(
        blue_col.effective_light.ambient, scene.light.ambient,
        "环境光全局共享，不随视图频道过滤"
    );

    assert_eq!(red_col.viewport, Viewport::left_half());
    assert_eq!(blue_col.viewport, Viewport::right_half());
    assert_eq!(red_col.channels, reg.mask_of("red"));
    assert_eq!(blue_col.channels, reg.mask_of("blue"));
}

#[test]
fn multi_view_collections_are_independent_and_deterministic() {
    let scene = scene_two_worlds();
    let reg = scene.channel_registry();
    let views = vec![
        RenderView::new(camera([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]), reg.mask_of("red"))
            .with_viewport(Viewport::left_half()),
        RenderView::new(
            camera([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]),
            reg.mask_of("blue"),
        )
        .with_viewport(Viewport::right_half()),
        RenderView::new(camera([0.0, 0.0, 5.0], [0.0, 0.0, 0.0]), ChannelMask::ALL),
    ];
    let a: Vec<ViewCollection> = collect_views(&scene, &views);
    let b = collect_views(&scene, &views);
    assert_eq!(a.len(), 3);
    let sig = |cols: &[ViewCollection]| -> Vec<(Vec<String>, Vec<String>, Vec<String>)> {
        cols.iter()
            .map(|c| {
                (
                    c.visible_nodes.clone(),
                    c.shadow_casters.clone(),
                    c.local_lights.clone(),
                )
            })
            .collect()
    };
    assert_eq!(sig(&a), sig(&b), "相同场景与视图列表的收集结果逐位确定");
    assert_eq!(a[0].visible_nodes, vec!["red_a", "red_b", "shared"]);
    assert_eq!(a[1].visible_nodes, vec!["blue_a", "shared"]);
    assert_eq!(
        a[2].visible_nodes,
        vec!["red_a", "red_b", "blue_a", "shared"],
        "ALL 视图看到全部非隐藏物体，但隐藏节点仍不可见"
    );
    assert_eq!(a[2].local_lights.len(), 3);
    assert_eq!(a[0].viewport, Viewport::left_half());
    assert_eq!(a[1].viewport, Viewport::right_half());
    assert_eq!(a[2].viewport, Viewport::FULL);
}

#[test]
fn renderer_wires_per_view_filter_camera_shadow_and_composite() {
    let multi = include_str!("../src/renderer/multi_view.rs");
    assert!(multi.contains("render_explicit_views"));
    assert!(multi.contains("self.view_channels = view.channels"));
    assert!(multi.contains("self.multi_view.camera = Some(view.camera)"));
    assert!(multi.contains("self.multi_view.aspect = Some("));
    assert!(multi.contains("self.render_single_to_view(scene, &targets[i].view, false)"));
    assert!(multi.contains("composite.encode("));
    assert!(multi.contains("self.encode_screen_overlays(scene, &mut encoder, output)"));

    let frame = include_str!("../src/renderer/frame.rs");
    assert!(frame.contains("self.render_explicit_views(scene, view)"));
    assert!(frame.contains("self.multi_view.stats.clear()"));
    assert!(frame
        .contains("let filter = crate::view::ViewFilter::for_scene(scene, self.view_channels)"));
    assert!(frame.contains("self.active_camera(scene)"));

    let composite = include_str!("../src/renderer/view_composite.rs");
    assert!(composite.contains("set_viewport("));
    assert!(composite.contains("set_scissor_rect("));
    assert!(composite.contains("view.viewport.pixel_rect(target_size)"));

    let overlays = include_str!("../src/renderer/post_overlays.rs");
    assert!(overlays.contains("if draw_overlays"));
    assert!(overlays.contains("encode_screen_overlays"));

    let instancing = include_str!("../src/renderer/instancing.rs");
    assert!(instancing.contains("self.active_camera(scene)"));
    let shadow = include_str!("../src/renderer/frame.rs");
    assert!(shadow.contains("let view_camera = self.active_camera(scene);"));
    assert!(shadow.contains("&view_camera,"));
}
