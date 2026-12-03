//! 运行时探针：蒙皮质心实测 + §18.7 一致性断言（M6）。
//!
//! 两件事放在一起，是因为它们的输入完全一样（场景 + 资产库），而且都属于「无人值守
//! 验收阶段才需要、但必须能随时复算」的诊断：只读场景，不写状态。
//!
//! 放在独立模块而不是塞进 `app.rs`：后者是 2800 行的白名单债务文件，`xtask lint-size`
//! 不允许它再长，探针又恰恰是最适合外迁的纯逻辑（输入两个引用 + 一个 `&mut` 快照）。

use glam::{Mat4, Vec3};
use r3e_asset::AssetLibrary;
use r3e_core::{
    world_aabb_center, AlignAnchor, AlignProbe, AlignVerdict, MeshRef, Scene, SkinInstance,
    ALIGN_SAMPLE_EVERY,
};

/// §18.7 对齐断言的 HUD 刷新节拍：每 10 个采样点（300 帧 / 约 5 s）刷一次。
///
/// 与采样节拍分离是有意的：采样要密（否则漏掉瞬时脱节），HUD 要稀（否则日志本身
/// 变成性能噪声）。
pub const ALIGN_HUD_EVERY: u64 = ALIGN_SAMPLE_EVERY * 10;

/// 蒙皮探针：用关节矩阵在 CPU 上重算一遍顶点质心。
///
/// 这是「网格真的在形变」的数值证据 —— 骨骼位移非零只说明节点在动，
/// 质心跟着动才说明 joints/weights 与 skinning 矩阵链路通了。
///
/// `snapshot` 是首次调用时的质心底账：之后每次都拿它算「这一刻挪了多少」，因此
/// 调用方要跨帧持有同一份 `Vec`，不能每次新建。
pub fn log_skin_probe(
    tag: &str,
    scene: &Scene,
    library: &AssetLibrary,
    snapshot: &mut Vec<(String, Vec3)>,
) {
    let mut centroids: Vec<(String, Vec3)> = Vec::new();
    if scene.skins.is_empty() {
        log::info!("[{tag}] 无蒙皮实例");
        return;
    }
    for skin in &scene.skins {
        let Some(node) = scene.get(skin.mesh_node) else {
            continue;
        };
        let model = node.world;
        let Some(data) = library.mesh_data(node.mesh) else {
            continue;
        };
        let mut sum = Vec3::ZERO;
        let mut count = 0usize;
        for v in &data.vertices {
            if !v.is_skinned() {
                continue;
            }
            let mut blended = glam::Mat4::ZERO;
            for k in 0..r3e_core::MAX_JOINTS_PER_VERTEX {
                let w = v.weights[k];
                let j = v.joints[k] as usize;
                if w <= 0.0 || j >= skin.joint_matrices.len() {
                    continue;
                }
                blended += skin.joint_matrices[j] * w;
            }
            sum += model.transform_point3(blended.transform_point3(v.position()));
            count += 1;
        }
        if count == 0 {
            continue;
        }
        let centroid = sum / count as f32;
        log::info!(
            "[{tag}] 蒙皮 `{}`：{} 关节 / {count} 顶点参与，质心 ({:.4}, {:.4}, {:.4})，最大偏差 {:.4}",
            skin.name,
            skin.joint_count(),
            centroid.x,
            centroid.y,
            centroid.z,
            skin.max_deviation()
        );
        centroids.push((skin.name.clone(), centroid));
    }

    if snapshot.is_empty() {
        *snapshot = centroids;
    } else {
        for (name, now) in &centroids {
            let Some((_, base)) = snapshot.iter().find(|(n, _)| n == name) else {
                continue;
            };
            log::info!(
                "[{tag}] 蒙皮质心位移 `{}`：{:.4}（对比基准帧）",
                name,
                (*now - *base).length()
            );
        }
    }
}

/// §18.7 / M6：周期性一致性断言 —— 「实体世界坐标」vs「蒙皮网格 AABB 中心世界坐标」。
///
/// 方案 v2.0 把位置权威收敛到实体，于是网格与实体的相对关系必须是**常量**：
/// 一旦某处还在按旧路径驱动网格（根位移残留、双模式过渡、漏绑实体），相对关系
/// 就会随帧漂移。本函数每 [`ALIGN_SAMPLE_EVERY`] 帧量一次这个漂移量：
///
/// * 超阈值打 `[WARN]`（地面 0.05 m / 飞行 0.15 m，见 [`r3e_core::LocomotionKind`]）；
/// * 违约计数与峰值留在探针里，HUD 读 [`AlignProbe::hud_line`]；
/// * 没绑实体的蒙皮（脚本手搓 / 旧资产）直接跳过——它们的网格本来就跟着节点走。
///
/// 调用点必须在 `update_world_transforms` 之后：那一刻的世界矩阵才是本帧最终值。
/// 返回本帧的违约数，供测试与上层判定使用（0 表示本帧无不一致）。
pub fn tick_align_probe(
    probe: &mut AlignProbe,
    hud_frame: &mut u64,
    frame: u64,
    scene: &Scene,
    library: &AssetLibrary,
) -> u32 {
    if !probe.due(frame) {
        return 0;
    }
    collect_and_observe(
        probe,
        hud_frame,
        frame,
        scene,
        |mesh| library.mesh_data(mesh).map(|d| d.aabb_box()),
        |skin, entity_world, mesh_world| skin.model_world(Some(entity_world), mesh_world),
    )
}

/// 从场景取读数并记账：`mesh_box` 负责「网格引用 → 局部包围盒」。
///
/// 拆出来是为了可测：单测不必造 `AssetLibrary`，传一个查表的闭包即可。
pub fn collect_and_observe(
    probe: &mut AlignProbe,
    hud_frame: &mut u64,
    frame: u64,
    scene: &Scene,
    mesh_box: impl Fn(MeshRef) -> Option<r3e_core::Aabb>,
    model_of: impl Fn(&SkinInstance, Mat4, Mat4) -> Mat4,
) -> u32 {
    let mut bad = 0u32;
    for skin in &scene.skins {
        let Some(node) = scene.get(skin.mesh_node) else {
            continue;
        };
        let Some(local) = mesh_box(node.mesh) else {
            continue;
        };
        let Some(anchor) = AlignAnchor::from_skin(skin.name.clone(), skin, &local) else {
            continue;
        };
        let Some(entity_node) = skin.entity.and_then(|id| scene.get(id)) else {
            continue;
        };
        // 生产路径与渲染层同一条算式（`instancing.rs`）：实体是位置的唯一权威。
        // `model_of` 之所以做成参数，是为了让「旧路径 / 坏实现」能在测试里被真复现。
        let model = model_of(skin, entity_node.world, node.world);
        let center_now = world_aabb_center(model, &local);
        if let AlignVerdict::Violation { drift, threshold } = probe.observe(
            frame,
            &anchor,
            entity_node.world.w_axis.truncate(),
            center_now,
        ) {
            bad += 1;
            log::warn!(
                "[对齐断言] 第 {frame} 帧 `{}` 漂移 {:.4}m > 阈值 {:.3}m",
                anchor.name,
                drift,
                threshold
            );
        }
    }

    // HUD 节流：每 10 个采样点（300 帧 / 约 5 s）刷一行，避免日志变热循环。
    if frame.saturating_sub(*hud_frame) >= ALIGN_HUD_EVERY {
        *hud_frame = frame;
        log::info!("[对齐 HUD] {}", probe.hud_line());
    }
    bad
}
