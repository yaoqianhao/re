//! B8 的 CPU 判据：`collect_splats` 的取数、排序与颜色（不需要 GPU）。
//!
//! 这里验的是「从场景与 provider 到屏幕实例」这一段，而像素级判据
//! （包围盒、3σ 截断、合成、解码）在 `splat_pass.rs` 里对着真实 device 验。

use r3e_core::splat::{SplatCloud, SplatColorSpace, SplatScreen, SPLAT_SH_TOTAL};
use r3e_core::{AssetId, Camera, MeshData, MeshProvider, MeshRef, ObjectDesc, Scene, Vec3};
use r3e_render::splat::{collect_splats, CrossSpaceOrder, SplatBatch, MAX_SPLAT_SEGMENTS};

/// 只提供 splat 的假 provider：splat 的取数通道与网格同构，
/// 所以这里只实现用得上的两个方法。
struct FakeProvider {
    clouds: Vec<SplatCloud>,
}

impl FakeProvider {
    fn one(cloud: SplatCloud) -> Self {
        Self {
            clouds: vec![cloud],
        }
    }
}

impl MeshProvider for FakeProvider {
    fn mesh_data(&self, _key: MeshRef) -> Option<MeshData> {
        None
    }

    fn mesh_splats(&self, _key: MeshRef) -> &[SplatCloud] {
        &self.clouds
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

/// 判据里的场景只有一种 `colorSpace`，所以只有一段，直接取它。
fn screens(batch: &SplatBatch) -> &[SplatScreen] {
    assert!(
        batch.segments.len() <= 1,
        "这个场景不该有 {} 段",
        batch.segments.len()
    );
    batch
        .segments
        .first()
        .map(|segment| segment.screens.as_slice())
        .unwrap_or(&[])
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
        sh_rotation: [0.0, 0.0, 0.0, 1.0],
        color_space: SplatColorSpace::LinRec709Display,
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
    let provider = FakeProvider::one(cloud(&[[0.0, 0.0, 0.0], [0.0, 0.0, -2.0]]));
    let batch = collect_splats(&scene, &provider, &camera(), (800, 800));
    let screens = screens(&batch);
    assert_eq!(screens.len(), 2, "两个 splat 都该投出来");
    assert_eq!(batch.clouds, 1);
    // 距离 7 的（z = -2）比距离 5 的先画：同缩放下 3σ 半边与距离成反比
    assert!(
        screens[0].half_extent < screens[1].half_extent,
        "远→近排序错了：{:?}",
        screens.iter().map(|s| s.half_extent).collect::<Vec<_>>()
    );
}

/// 把两个 splat 的位置对调，绘制顺序**必须**跟着变 —— 这是最便宜的顺序判据，
/// 「画出来了」本身判不出顺序对不对。
#[test]
fn swapping_the_positions_swaps_the_draw_order() {
    let (scene, _) = scene_with_splat();
    let near_first = collect_splats(
        &scene,
        &FakeProvider::one(cloud(&[[0.0, 0.0, 0.0], [0.0, 0.0, -2.0]])),
        &camera(),
        (800, 800),
    );
    let swapped = collect_splats(
        &scene,
        &FakeProvider::one(cloud(&[[0.0, 0.0, -2.0], [0.0, 0.0, 0.0]])),
        &camera(),
        (800, 800),
    );
    let a = screens(&near_first);
    let b = screens(&swapped);
    assert_eq!(a.len(), 2);
    assert_eq!(b.len(), 2);
    // 两种情况下「先画的那个」都是远的；各自的来源不同 → 半边尺寸比值互为倒数
    let ratio_a = a[0].half_extent / a[1].half_extent;
    let ratio_b = b[0].half_extent / b[1].half_extent;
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
        &FakeProvider::one(cloud(&[[0.0, 0.0, 0.0]])),
        &camera(),
        (800, 800),
    );
    assert!(batch.is_empty());
    assert_eq!(batch.clouds, 0);
}

#[test]
fn node_scale_doubles_the_extent_and_translation_moves_the_center() {
    // 基准：节点恒等、splat 在世界原点
    let (base, _) = scene_with_splat();
    let base_batch = collect_splats(
        &base,
        &FakeProvider::one(cloud(&[[0.0, 0.0, 0.0]])),
        &camera(),
        (800, 800),
    );
    let reference = screens(&base_batch)[0].half_extent;

    // 节点放大 2 倍：σ 翻倍 → 3σ 半边翻倍（协方差按 L·Σ·Lᵀ 传播）
    let (mut scaled, sid) = scene_with_splat();
    scaled.get_mut(sid).unwrap().transform.scale = Vec3::splat(2.0);
    scaled.update_world_transforms();
    let scaled_batch = collect_splats(
        &scaled,
        &FakeProvider::one(cloud(&[[0.0, 0.0, 0.0]])),
        &camera(),
        (800, 800),
    );
    let scaled_extent = screens(&scaled_batch)[0].half_extent;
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
        &FakeProvider::one(cloud(&[[0.0, 0.0, 0.0]])),
        &camera(),
        (800, 800),
    );
    let center_x = screens(&moved_batch)[0].center[0];
    assert!(
        (center_x - (400.0 + 138.56)).abs() < 3.0,
        "中心应移到约 538.6 px，实际 {center_x}"
    );
}

#[test]
fn a_scene_without_splat_needs_no_work() {
    let batch = collect_splats(
        &Scene::new(),
        &FakeProvider::one(cloud(&[[0.0, 0.0, 0.0]])),
        &camera(),
        (800, 800),
    );
    assert!(batch.is_empty());
    assert_eq!(batch.sort, r3e_core::splat::SplatSortMode::None);
}

/// 颜色随视线方向变：同一团 splat，从 +z 与 −z 两个相机看，亮度必须反号。
///
/// 这条判据的关键在于它走的是**整条链路**（`collect_splats` 自己算方向），
/// 所以「方向传错」「方向不归一化」都会红，而不只是 SH 求值本身。
///
/// # 哪一侧更亮
///
/// 规范把求值方向定成「相机 → splat 均值」；相机在 +z（`camera()` 的缺省位置）时
/// 方向是 (0, 0, −1)，所以 +z 侧的 1 阶 m=0 项取到 `−C1` ⇒ **更暗**。反直觉但这是
/// 规范口径：正的 z 系数描述的是「从 −z 侧看它更亮」。`7a66a14a` 去掉求值方向的
/// Z 取反后，这两条期望必须跟着互换——互换的是「哪一侧亮」，不是数值。
#[test]
fn color_follows_the_view_direction() {
    let (scene, _) = scene_with_splat();
    let mut directional = cloud(&[[0.0, 0.0, 0.0]]);
    // 1 阶 m=0（z 项）放一个正系数：从 −z 看更亮，从 +z 看更暗
    directional.sh_degree = 1;
    directional.sh[0][2] = [1.0, 1.0, 1.0];

    let from_front = collect_splats(
        &scene,
        &FakeProvider::one(directional.clone()),
        &camera(),
        (800, 800),
    );
    let mut behind = camera();
    behind.position = Vec3::new(0.0, 0.0, -5.0);
    behind.target = Vec3::ZERO;
    let from_back = collect_splats(&scene, &FakeProvider::one(directional), &behind, (800, 800));

    // 相机在 +z：方向 (0,0,−1) → z 项取负 ⇒ 暗
    let front = screens(&from_front)[0].color[0];
    let back = screens(&from_back)[0].color[0];
    assert!(
        (front - (0.5 - 0.488_6)).abs() < 1e-3,
        "+z 侧应接近 0.0114，实际 {front}"
    );
    assert!(
        (back - (0.5 + 0.488_6)).abs() < 1e-3,
        "−z 侧应接近 0.9886，实际 {back}"
    );
}

/// 两个不同 `colorSpace` 的云必须落到两组里：合成阶段要按空间分开处理
/// （解码时机不同），混在一组会让其中一半用错传递函数。
#[test]
fn mixed_color_spaces_split_into_groups() {
    let (scene, _) = scene_with_splat();
    let mut lin = cloud(&[[0.0, 0.0, 0.0]]);
    lin.color_space = SplatColorSpace::LinRec709Display;
    let mut srgb = cloud(&[[0.0, 0.0, -1.0]]);
    srgb.color_space = SplatColorSpace::SrgbRec709Display;
    let batch = collect_splats(
        &scene,
        &FakeProvider {
            clouds: vec![lin, srgb],
        },
        &camera(),
        (800, 800),
    );
    assert_eq!(batch.len(), 2);
    assert_eq!(batch.segments.len(), 2, "两种空间必须是两段");
    assert_eq!(batch.color_spaces(), 2);
    // 段的先后**就是**全局远→近顺序：srgb 在 z=-1（更远）先画
    assert_eq!(
        batch.segments[0].color_space,
        SplatColorSpace::SrgbRec709Display,
        "远的段必须先画"
    );
    assert_eq!(
        batch.segments[1].color_space,
        SplatColorSpace::LinRec709Display
    );
    assert_eq!(batch.cross_space, CrossSpaceOrder::Segmented);
}

/// 两种空间在深度上**交错**时必须切成三段（AB A），而不是并成两段。
///
/// 这正是「跨颜色空间顺序」的要害：并成两段后组间顺序与深度无关，中间那层
/// 会盖住最近那层；切成连续段后段的先后等于全局顺序，段间 over 因此正确
/// （over 满足结合律，见 `splat` 模块注释）。像素侧的对照在
/// `splat_pass.rs::nearer_splat_wins_across_color_spaces`。
#[test]
fn interleaved_color_spaces_become_three_segments() {
    let (scene, _) = scene_with_splat();
    // Lin 在 z=0（近）与 z=-4（远），Srgb 夹在中间 z=-2
    let mut lin = cloud(&[[0.0, 0.0, 0.0], [0.0, 0.0, -4.0]]);
    lin.color_space = SplatColorSpace::LinRec709Display;
    let mut srgb = cloud(&[[0.0, 0.0, -2.0]]);
    srgb.color_space = SplatColorSpace::SrgbRec709Display;
    let batch = collect_splats(
        &scene,
        &FakeProvider {
            clouds: vec![lin, srgb],
        },
        &camera(),
        (800, 800),
    );
    assert_eq!(batch.len(), 3);
    assert_eq!(batch.segments.len(), 3, "交错必须切成三段");
    let spaces: Vec<SplatColorSpace> = batch.segments.iter().map(|s| s.color_space).collect();
    assert_eq!(
        spaces,
        vec![
            SplatColorSpace::LinRec709Display,  // z=-4（最远）
            SplatColorSpace::SrgbRec709Display, // z=-2
            SplatColorSpace::LinRec709Display,  // z=0（最近）
        ],
        "段的先后必须等于全局远→近顺序"
    );
    // 段内仍是远→近：同缩放下 3σ 半边与距离成反比
    assert!(batch.segments[0].screens[0].half_extent < batch.segments[2].screens[0].half_extent);
    assert_eq!(batch.cross_space, CrossSpaceOrder::Segmented);
    assert_eq!(batch.color_spaces(), 2, "三段只对应两种空间");
}

/// 段数超限时退回「按空间归并」，并把状态标成 `Grouped`。
///
/// 段数无上限的后果是 pass 数跟着 splat 条数涨（每段两个 pass）：两团完全重叠的
/// splat 会让段数线性膨胀。超限时宁可退回「组内正确、组间不保证」，但**必须**
/// 在 stats 里说出来 —— 沉默的近似比明确的降级更难查。
#[test]
fn too_many_segments_falls_back_to_grouping() {
    let (scene, _) = scene_with_splat();
    // 深度交替：Lin 在奇数层、Srgb 在偶数层 → 全局排序后逐条交替
    let depth = |i: usize| -(i as f32) * 0.1;
    let mut lin = cloud(
        &(0..MAX_SPLAT_SEGMENTS)
            .map(|i| [0.0, 0.0, depth(i * 2)])
            .collect::<Vec<_>>(),
    );
    lin.color_space = SplatColorSpace::LinRec709Display;
    let mut srgb = cloud(
        &(0..MAX_SPLAT_SEGMENTS)
            .map(|i| [0.0, 0.0, depth(i * 2 + 1)])
            .collect::<Vec<_>>(),
    );
    srgb.color_space = SplatColorSpace::SrgbRec709Display;
    let batch = collect_splats(
        &scene,
        &FakeProvider {
            clouds: vec![lin, srgb],
        },
        &camera(),
        (800, 800),
    );
    assert_eq!(batch.len(), MAX_SPLAT_SEGMENTS * 2);
    assert_eq!(
        batch.segments.len(),
        2,
        "超限必须并回每空间一段（{} 段 > 上限）",
        MAX_SPLAT_SEGMENTS * 2
    );
    assert_eq!(batch.cross_space, CrossSpaceOrder::Grouped);
    // 合并不破坏段内单调：两段各自仍是从远到近（屏幕半边递增）
    for segment in &batch.segments {
        let extents: Vec<f32> = segment.screens.iter().map(|s| s.half_extent).collect();
        assert!(
            extents.windows(2).all(|w| w[0] <= w[1] + 1e-6),
            "归并后段内必须仍是远→近：{extents:?}"
        );
    }
}
