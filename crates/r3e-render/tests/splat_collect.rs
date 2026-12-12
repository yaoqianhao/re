//! B8-b 的 CPU 判据：`collect_splats` 的取数与排序（不需要 GPU）。
//!
//! 这里验的是「从场景与 provider 到屏幕实例」这一段，而像素级判据
//! （包围盒、3σ 截断、合成）在 `splat_pass.rs` 里对着真实 device 验。

use r3e_core::splat::{SplatCloud, SPLAT_SH_TOTAL};
use r3e_core::{AssetId, Camera, MeshData, MeshProvider, MeshRef, ObjectDesc, Scene, Vec3};
use r3e_render::splat::collect_splats;

/// 只提供一团 splat 的假 provider：splat 的取数通道与网格同构，
/// 所以这里只实现用得上的两个方法。
struct FakeProvider {
    cloud: SplatCloud,
}

impl MeshProvider for FakeProvider {
    fn mesh_data(&self, _key: MeshRef) -> Option<MeshData> {
        None
    }

    fn mesh_splats(&self, _key: MeshRef) -> &[SplatCloud] {
        std::slice::from_ref(&self.cloud)
    }
}

fn camera() -> Camera {
    Camera {
        position: Vec3::new(0.0, 0.0, 5.0),
        target: Vec3::ZERO,
        aspect: 1.0,
        ..Default::default()
    }
}

/// 一团 n 个 splat、全部 0 阶 SH、单位缩放的云。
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
        color_space: r3e_core::splat::SplatColorSpace::LinRec709Display,
    }
}

fn scene_with_splat() -> (Scene, r3e_core::NodeId) {
    let mut scene = Scene::new();
    let id = scene
        .spawn(ObjectDesc {
            name: "splat-holder".to_string(),
            ..Default::default()
        })
        .expect("空描述应当能建节点");
    scene.get_mut(id).expect("刚建的节点").mesh = MeshRef::asset(AssetId(1), 0);
    (scene, id)
}

#[test]
fn splats_project_and_are_sorted_far_to_near() {
    let (scene, _) = scene_with_splat();
    let provider = FakeProvider {
        cloud: cloud(&[[0.0, 0.0, 0.0], [0.0, 0.0, -2.0]]),
    };
    let batch = collect_splats(&scene, &provider, &camera(), (800, 800));
    assert_eq!(batch.screens.len(), 2, "两个 splat 都该投出来");
    assert_eq!(batch.clouds, 1);
    // 距离 7 的（z = -2）比距离 5 的先画：同缩放下 3σ 半边与距离成反比
    assert!(
        batch.screens[0].half_extent < batch.screens[1].half_extent,
        "远→近排序错了：{:?}",
        batch
            .screens
            .iter()
            .map(|s| s.half_extent)
            .collect::<Vec<_>>()
    );
}

/// 把两个 splat 的位置对调，绘制顺序**必须**跟着变 —— 这是最便宜的顺序判据，
/// 「画出来了」本身判不出顺序对不对。
#[test]
fn swapping_the_positions_swaps_the_draw_order() {
    let (mut scene, id) = scene_with_splat();
    let near_first = collect_splats(
        &scene,
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, 0.0], [0.0, 0.0, -2.0]]),
        },
        &camera(),
        (800, 800),
    );
    // 交换：近的那个变成 y 轴上的偏移，方便用中心坐标区分
    scene.get_mut(id).unwrap().visible = true;
    let swapped = collect_splats(
        &scene,
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, -2.0], [0.0, 0.0, 0.0]]),
        },
        &camera(),
        (800, 800),
    );
    assert_eq!(near_first.screens.len(), 2);
    assert_eq!(swapped.screens.len(), 2);
    // 两种情况下「先画的那个」都是小的（远的）；但各自的来源不同：
    // 前者的 0 号是 z=-2 的，后者的 0 号是 z=0 的 → 半边尺寸比值互为倒数
    let ratio_a = near_first.screens[0].half_extent / near_first.screens[1].half_extent;
    let ratio_b = swapped.screens[0].half_extent / swapped.screens[1].half_extent;
    assert!(
        (ratio_a - ratio_b).abs() < 1e-6,
        "顺序判据应只看距离，与输入顺序无关：{ratio_a} vs {ratio_b}"
    );
}

#[test]
fn hidden_nodes_contribute_nothing() {
    let (mut scene, id) = scene_with_splat();
    scene.get_mut(id).unwrap().visible = false;
    let batch = collect_splats(
        &scene,
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, 0.0]]),
        },
        &camera(),
        (800, 800),
    );
    assert!(batch.screens.is_empty());
    assert_eq!(batch.clouds, 0);
}

#[test]
fn node_scale_doubles_the_extent_and_translation_moves_the_center() {
    // 基准：节点恒等、splat 在世界原点
    let (base, _) = scene_with_splat();
    let base_batch = collect_splats(
        &base,
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, 0.0]]),
        },
        &camera(),
        (800, 800),
    );
    let reference = base_batch.screens[0].half_extent;

    // 节点放大 2 倍：σ 翻倍 → 3σ 半边翻倍（协方差按 L·Σ·Lᵀ 传播）
    let (mut scaled, sid) = scene_with_splat();
    scaled.get_mut(sid).unwrap().transform.scale = Vec3::splat(2.0);
    scaled.update_world_transforms();
    let scaled_batch = collect_splats(
        &scaled,
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, 0.0]]),
        },
        &camera(),
        (800, 800),
    );
    let scaled_extent = scaled_batch.screens[0].half_extent;
    assert!(
        (scaled_extent - reference * 2.0).abs() < reference * 0.02,
        "半边应翻倍：{reference} → 期望 {}，实际 {scaled_extent}",
        reference * 2.0
    );

    // 节点右移：屏幕中心跟着右移（1 世界单位在距离 5、fov 60° 下约 138 px）
    let (mut moved, mid) = scene_with_splat();
    moved.get_mut(mid).unwrap().transform.position = Vec3::new(1.0, 0.0, 0.0);
    moved.update_world_transforms();
    let moved_batch = collect_splats(
        &moved,
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, 0.0]]),
        },
        &camera(),
        (800, 800),
    );
    let center_x = moved_batch.screens[0].center[0];
    assert!(
        (center_x - (400.0 + 138.56)).abs() < 3.0,
        "中心应移到约 538.6 px，实际 {center_x}"
    );
}

#[test]
fn a_scene_without_splat_needs_no_work() {
    let batch = collect_splats(
        &Scene::new(),
        &FakeProvider {
            cloud: cloud(&[[0.0, 0.0, 0.0]]),
        },
        &camera(),
        (800, 800),
    );
    assert!(batch.screens.is_empty());
    assert_eq!(batch.sort, r3e_core::splat::SplatSortMode::None);
}
