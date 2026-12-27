//! 运行时探针：蒙皮质心实测 + §18.7 一致性断言（M6）。
//!
//! 两件事放在一起，是因为它们的输入完全一样（场景 + 资产库），而且都属于「无人值守
//! 验收阶段才需要、但必须能随时复算」的诊断：只读场景，不写状态。
//!
//! 放在独立模块而不是塞进 `app.rs`：后者是 2800 行的白名单债务文件，`xtask lint-size`
//! 不允许它再长，探针又恰恰是最适合外迁的纯逻辑（输入两个引用 + 一个 `&mut` 快照）。

use std::cell::Cell;
use std::collections::HashSet;

use glam::{Mat4, Vec3};
use r3e_asset::AssetLibrary;
use r3e_core::{
    anim_ik::ground_height, world_aabb_center, AlignAnchor, AlignProbe, AlignVerdict, MeshRef,
    NodeId, Scene, SkinInstance, TerrainPatch, Vertex, ALIGN_SAMPLE_EVERY, MAX_JOINTS_PER_VERTEX,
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
    // §19 F09/B 脚底判据搭同一趟采样车：节拍独立（[`FOOT_SOLE_SAMPLE_EVERY`]），
    // 但触发点必须与本探针一致地逐帧调用 —— `app.rs` 是 lint-size 白名单文件，不再增长。
    tick_foot_sole_probe(frame, scene, library);
    // M2 F13/F15 穿透探针：只读诊断、不影响位移管线；自节流（30 帧一次）。
    crate::quality_probe::tick_penetration_probe(frame, scene, library);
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

// ===========================================================================
// §19 F09 / B：脚底贴地判据（脚底最低点 vs 地表，可证伪）
// ===========================================================================

/// 脚底贴地阈值（米）：脚底最低点低于脚下地表超过该值即判「埋入」。
///
/// 5 mm 是「肉眼不可辨」的量级：比它小的偏差在 1080p 近景里也读不出来，
/// 比它大就会被看成脚陷进地里。
pub const FOOT_SOLE_TOLERANCE: f32 = 0.005;

/// 脚底判据的采样间隔（帧）：80 帧 ≈ 1.3 s，比验收脚本的 90 帧一段略密。
pub const FOOT_SOLE_SAMPLE_EVERY: u64 = 80;

/// 顶点归属某脚关节的权重下限（与 `foot_probe` / `measured_sole` 同口径）。
pub const SOLE_WEIGHT_MIN: f32 = 0.5;

/// 一只脚的实测贴地读数。
///
/// 与 F09 的**旧判据**（`anim_ik_stats.last_error`）根本不同：后者是「脚踝是否到达
/// IK 目标点」的可达性残差，目标点算对了它必然近零，与脚底是否入地无关；本结构量的是
/// 「蒙皮变形后的脚底最低顶点」相对「该点脚下地表」的差值，是可以在好/坏姿态之间
/// 分出真假的量。
#[derive(Debug, Clone, PartialEq)]
pub struct FootSoleReading {
    /// 蒙皮实例名。
    pub skin: String,
    /// 脚踝节点名（该读数的归属脚）。
    pub foot: String,
    /// 参与统计的脚部顶点数。
    pub vertices: usize,
    /// 脚底最低顶点的世界 `y`。
    pub sole_min_y: f32,
    /// 脚底最低顶点正下方的地表高度（无地形覆盖时为 `None`）。
    pub ground_at_sole: Option<f32>,
    /// 逐顶点的最大埋深：正 = 埋入地表的米数，负 = 全部顶点都悬空的余量。
    pub penetration: f32,
    /// 最严重的那个顶点世界坐标（排查定位用）。
    pub worst: Vec3,
    /// 脚踝关节的世界 `y`：与 `sole_min_y` 相减就是这只脚当下的「踝→脚底」厚度，
    /// 拿它和 F09 实测的绑定厚度对账，就能分辨「IK 没把踝抬上去」和「踝到了但脚掌被转歪」。
    pub ankle_y: f32,
    /// 脚踝 `(x, z)` 正下方的地表高度。IK 的目标高度就是「踝处地表 + 脚掌厚度」，
    /// 拿 `ankle_y - 该项` 与 F09 实测厚度对账，能直接判定踝是否被抬到了它该在的高度。
    pub ground_at_ankle: Option<f32>,
}

impl FootSoleReading {
    /// 是否判违约（埋入超过 [`FOOT_SOLE_TOLERANCE`]）。
    pub fn is_violation(&self) -> bool {
        self.penetration > FOOT_SOLE_TOLERANCE
    }

    /// 一行可读结论，日志与断言共用同一份措辞。
    pub fn line(&self, tag: &str) -> String {
        let verdict = if self.is_violation() {
            format!(
                "[WARN] 埋入 {:.4}m > 阈值 {:.4}m",
                self.penetration, FOOT_SOLE_TOLERANCE
            )
        } else if self.penetration > 0.0 {
            format!("合格（埋入 {:.4}m 在阈值内）", self.penetration)
        } else {
            format!("合格（脚底悬空 {:.4}m）", -self.penetration)
        };
        format!(
            "[{tag}] 脚底判据 `{}` 脚 `{}`：{} 顶点，脚踝 y={:.4}（踝处地表 {}，踝高出地表 {}），脚底最低 y={:.4}（踝−底 {:.4}），脚下地表 {}，{verdict}",
            self.skin,
            self.foot,
            self.vertices,
            self.ankle_y,
            match self.ground_at_ankle {
                Some(g) => format!("{g:.4}"),
                None => "无（地形未覆盖）".to_string(),
            },
            match self.ground_at_ankle {
                Some(g) => format!("{:.4}", self.ankle_y - g),
                None => "n/a".to_string(),
            },
            self.sole_min_y,
            self.ankle_y - self.sole_min_y,
            match self.ground_at_sole {
                Some(g) => format!("{g:.4}"),
                None => "无（地形未覆盖）".to_string(),
            }
        )
    }
}

/// 脚底贴地判据的纯计算核：给定「网格→世界」矩阵、关节矩阵、地形与脚部顶点，
/// 返回该脚的读数。`points` 是**网格局部空间**的顶点（含关节槽位与权重）。
///
/// 拆成纯函数是为了让判据本身可测：不必造 `AssetLibrary` 造资产，直接喂一组
/// 「好姿态 / 坏姿态」的顶点即可验证判据能不能分出真假。
#[allow(clippy::too_many_arguments)] // 八个输入各自是一次判据的独立维度，打包成结构体反而掩盖口径
pub fn sole_reading_of(
    skin: &str,
    foot: &str,
    model: Mat4,
    ankle_y: f32,
    ground_at_ankle: Option<f32>,
    joint_matrices: &[Mat4],
    terrain: &[TerrainPatch],
    points: &[Vertex],
) -> Option<FootSoleReading> {
    let mut count = 0usize;
    let mut min_y = f32::INFINITY;
    let mut ground_at_sole = None;
    let mut penetration = f32::NEG_INFINITY;
    let mut worst = Vec3::ZERO;
    for v in points {
        let mut blended = Mat4::ZERO;
        let mut used = false;
        for k in 0..MAX_JOINTS_PER_VERTEX {
            let w = v.weights[k];
            let j = v.joints[k] as usize;
            if w <= 0.0 || j >= joint_matrices.len() {
                continue;
            }
            blended += joint_matrices[j] * w;
            used = true;
        }
        if !used {
            // 非蒙皮顶点没有关节可用：它的世界位置与姿态无关，量它没有意义。
            continue;
        }
        let world = model.transform_point3(blended.transform_point3(Vec3::from(v.position)));
        count += 1;
        if world.y < min_y {
            min_y = world.y;
            ground_at_sole = ground_height(terrain, world.x, world.z);
        }
        // 埋深按「每个顶点各自脚下地表」算：坡面上两端地表高度不同，
        // 只拿最低点采样会漏掉「一端翘起、另一端扎进坡里」的情况。
        if let Some(ground) = ground_height(terrain, world.x, world.z) {
            let depth = ground - world.y;
            if depth > penetration {
                penetration = depth;
                worst = world;
            }
        }
    }
    if count == 0 {
        return None;
    }
    Some(FootSoleReading {
        skin: skin.to_string(),
        foot: foot.to_string(),
        vertices: count,
        sole_min_y: min_y,
        ground_at_sole,
        penetration: if penetration.is_finite() {
            penetration
        } else {
            0.0
        },
        worst,
        ankle_y,
        ground_at_ankle,
    })
}

/// 取 `anchor` 与其全部子孙节点（脚部顶点可能挂在 `toe` / `ball` / `claw` 子关节上）。
fn subtree(scene: &Scene, anchor: NodeId) -> HashSet<NodeId> {
    let mut out = HashSet::new();
    let mut stack = vec![anchor];
    while let Some(id) = stack.pop() {
        if !out.insert(id) {
            continue;
        }
        if let Some(node) = scene.get(id) {
            stack.extend(node.children.iter().copied());
        }
    }
    out
}

/// 该蒙皮的脚锚点：按关节路径**末段**名判 `foot` / `ankle`（与 IK 链的脚节点同口径），
/// 找不到才退回 F09 登记的脚掌厚度表。
///
/// 不能直接拿 `sole_thickness` 当名单：F09 在绑定期对**每个**关节都试算过厚度，
/// 只要该关节名下有一片顶点比它低就会登记（骨盆、脊柱均如此），那份表不是「脚」的定义。
fn foot_anchors(skin: &SkinInstance) -> Vec<NodeId> {
    let named: Vec<NodeId> = skin
        .bindings
        .iter()
        .filter(|b| {
            let leaf = b
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&b.path)
                .to_ascii_lowercase();
            leaf.contains("foot") || leaf.contains("ankle")
        })
        .map(|b| b.node)
        .collect();
    if !named.is_empty() {
        return named;
    }
    skin.sole_thickness.iter().map(|(n, _)| *n).collect()
}

/// 实测每一只脚的贴地读数（只读场景，不写状态）。
///
/// `mesh_points` 负责「网格引用 → 顶点表」，传闭包是为了单测能免掉 `AssetLibrary`。
pub fn foot_sole_readings(
    scene: &Scene,
    mesh_points: impl Fn(MeshRef) -> Option<Vec<Vertex>>,
) -> Vec<FootSoleReading> {
    let mut out = Vec::new();
    for skin in &scene.skins {
        let Some(node) = scene.get(skin.mesh_node) else {
            continue;
        };
        // 口径与渲染端完全一致（`r3e-render/src/renderer/instancing.rs`）：
        // 蒙皮实例的模型矩阵是「实体现在 · 实体绑定时⁻¹ · 网格绑定时」。
        // 网格节点不在实体那条链上，直接用 `node.world` 会得到绑定时的静止位姿 ——
        // 数字看着「一直在段 1」，其实是被绑死在了绑定位。
        let model = skin.model_world(
            skin.entity.and_then(|e| scene.get(e)).map(|n| n.world),
            node.world,
        );
        let Some(points) = mesh_points(node.mesh) else {
            continue;
        };
        for anchor in foot_anchors(skin) {
            let Some(foot_node) = scene.get(anchor) else {
                continue;
            };
            let members = subtree(scene, anchor);
            // 网格顶点只在绑定期可见，这里把「属于这只脚」的顶点挑出来交给纯核。
            let slots: HashSet<usize> = skin
                .bindings
                .iter()
                .enumerate()
                .filter(|(_, b)| members.contains(&b.node))
                .map(|(i, _)| i)
                .collect();
            if slots.is_empty() {
                continue;
            }
            let owned: Vec<Vertex> = points
                .iter()
                .filter(|v| {
                    (0..MAX_JOINTS_PER_VERTEX).any(|k| {
                        v.weights[k] > SOLE_WEIGHT_MIN && slots.contains(&(v.joints[k] as usize))
                    })
                })
                .copied()
                .collect();
            let ankle = foot_node.world.w_axis.truncate();
            if let Some(reading) = sole_reading_of(
                &skin.name,
                &foot_node.name,
                model,
                foot_node.world.w_axis.y,
                ground_height(&scene.terrain, ankle.x, ankle.z),
                &skin.joint_matrices,
                &scene.terrain,
                &owned,
            ) {
                // TEMPDIAG F10：把最严重顶点换算到脚踝局部坐标系，用来看清「脚掌哪个方向
                // 才是鞋底法线」——骨骼 +Y 往往是脚尖方向而不是鞋底法线。
                let inv = foot_node.world.inverse();
                let local = inv.transform_point3(reading.worst).to_array();
                let x = foot_node.world.x_axis.truncate().normalize_or_zero();
                let y = foot_node.world.y_axis.truncate().normalize_or_zero();
                let z = foot_node.world.z_axis.truncate().normalize_or_zero();
                log::warn!(
                    "[F10DIAG] {} worst_local=({:.3},{:.3},{:.3}) hipX=({:.2},{:.2},{:.2}) hipY=({:.2},{:.2},{:.2}) hipZ=({:.2},{:.2},{:.2}) pen={:.4}",
                    foot_node.name, local[0], local[1], local[2],
                    x.x, x.y, x.z, y.x, y.y, y.z, z.x, z.y, z.z, reading.penetration
                );
                out.push(reading);
            }
        }
    }
    out
}

thread_local! {
    /// 上一次脚底判据采样的帧号。放在探针模块里而不是 `RuntimeApp`：这是纯诊断节流，
    /// 不参与任何状态推进，`app.rs` 又是不许再长的白名单文件（`xtask lint-size`）。
    static FOOT_SOLE_FRAME: Cell<u64> = const { Cell::new(0) };
}

/// 按 [`FOOT_SOLE_SAMPLE_EVERY`] 节流打印脚底判据；由 [`tick_align_probe`] 逐帧驱动。
///
/// 节流状态是线程局部量的——运行时只有主线程调探针，单测里多线程各自独立也符合预期
/// （每个测试自带场景，不需要跨线程共享采样进度）。
pub fn tick_foot_sole_probe(frame: u64, scene: &Scene, library: &AssetLibrary) {
    let due = FOOT_SOLE_FRAME.with(|last| last.get() == 0)
        || FOOT_SOLE_FRAME.with(|last| frame.saturating_sub(last.get()) >= FOOT_SOLE_SAMPLE_EVERY);
    if !due {
        return;
    }
    FOOT_SOLE_FRAME.with(|last| last.set(frame));
    log_foot_sole_probe("脚底", scene, library);
}

/// 打印本轮所有脚的实测贴地读数，返回最严重的埋深（负值表示全部悬空）。
///
/// 调用点必须与 [`log_skin_probe`] 相同（`update_world_transforms` 之后），
/// 那一刻关节矩阵与本帧最终姿态一致。
pub fn log_foot_sole_probe(tag: &str, scene: &Scene, library: &AssetLibrary) -> f32 {
    let readings = foot_sole_readings(scene, |mesh| {
        library.mesh_data(mesh).map(|d| d.vertices.clone())
    });
    if readings.is_empty() {
        log::info!("[{tag}] 脚底判据：无可测脚部（无蒙皮 / 无脚锚点）");
        return 0.0;
    }
    let mut worst = f32::NEG_INFINITY;
    for reading in &readings {
        let line = reading.line(tag);
        if reading.is_violation() {
            log::warn!("{line}");
        } else {
            log::info!("{line}");
        }
        worst = worst.max(reading.penetration);
    }
    let violations = readings.iter().filter(|r| r.is_violation()).count();
    if violations > 0 {
        log::warn!(
            "[{tag}] 脚底判据：{violations}/{} 只脚埋入超过 {:.4}m，最大埋深 {:.4}m",
            readings.len(),
            FOOT_SOLE_TOLERANCE,
            worst
        );
    } else {
        log::info!(
            "[{tag}] 脚底判据：{}/{} 只脚合格，最大埋深 {:.4}m（阈值 {:.4}m）",
            readings.len(),
            readings.len(),
            worst,
            FOOT_SOLE_TOLERANCE
        );
    }
    worst
}

// F13/F15 穿透探针与动画质量 HUD 已拆到独立模块（守 lint-size），对外路径保持不变。
pub use crate::quality_probe::{
    anim_quality_hud, penetration_stats, reset_penetration_probe, AnimQualityHud,
    PENETRATION_SAMPLE_EVERY,
};
