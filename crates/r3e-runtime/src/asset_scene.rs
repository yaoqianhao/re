//! 场景侧的资产装配（从 `app.rs` 拆出）：
//! `spawn_asset_nodes` / 形变绑定 / 蒙皮绑定 / 动画实例登记。
//!
//! 这里的函数都接收 `&mut Scene`，是 S3 doc 改造后的**受控出口**之一——
//! 调用方必须处于 `Document::write` 闭包内，`cargo xtask doc-gate` 规则 2 白名单已登记。

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use r3e_asset::AssetLibrary;
use r3e_core::anim::{AnimBinding, AnimInstance};
use r3e_core::{MeshRef, NodeId, ObjectDesc, Scene, SkinInstance};

use crate::app::AssetSpec;
// 缺失资产登记簿（M2 F16）：为守住 800 行阈值拆到 `asset_missing.rs`。
use crate::asset_missing::{missing_asset_count, missing_assets, note_missing_asset};

/// 声明的等价键：路径 + 变换位模式。
///
/// `f32` 不能直接 `Hash`，用 `to_bits` 做按位等价即可——本函数只用于判断
/// 「是不是同一条声明」，不做数值容差比较。
type SpecKey = (String, Option<[u32; 3]>, Option<[u32; 3]>, Option<[u32; 3]>);

fn spec_key(spec: &AssetSpec, path_str: &str) -> SpecKey {
    fn bits(v: Option<[f32; 3]>) -> Option<[u32; 3]> {
        v.map(|a| [a[0].to_bits(), a[1].to_bits(), a[2].to_bits()])
    }
    (
        path_str.to_string(),
        bits(spec.position),
        bits(spec.rotation),
        bits(spec.scale),
    )
}

/// 按资产内节点路径把一个 FBX 的每个网格 spawn 成场景物件。
///
/// * 物件名默认取网格所属节点的路径（如 `RootNode/Arm/Hand`）；
/// * 与已有物件或同批重名时追加 `#1`、`#2` 后缀；
/// * `mesh` 字段写成 `asset:<路径>#<序号>`，渲染层据此从资产库取数据；
/// * 顶点已是 `geometry_to_world` 后的世界空间坐标，因此默认不加变换；
///   场景 `assets` 段给了 position/rotation/scale 时会作为整体变换施加。
pub(crate) fn spawn_asset_nodes(
    scene: &mut Scene,
    library: &AssetLibrary,
    specs: &[AssetSpec],
    out: &mut Vec<NodeId>,
    show_bones: bool,
) -> usize {
    let mut spawned = 0usize;
    scene.asset_ibl = None;
    // 单实例口径（§20.2 F16 判据③）：**同路径 + 同变换**被声明两次时只装配一次。
    // 同一 FBX 的**不同**变换仍是既有的多实例语义（`stem#N`），本处不动。
    let mut seen: HashSet<SpecKey> = HashSet::new();
    let mut skipped_dup = 0usize;
    let mut missing_now: Vec<String> = Vec::new();
    for spec in specs {
        if !spec.spawn {
            continue;
        }
        let path_str = spec.path.display().to_string();
        if !seen.insert(spec_key(spec, &path_str)) {
            skipped_dup += 1;
            continue;
        }
        let id = r3e_core::AssetId::from_path(&path_str);
        let Some(entry) = library.get(id) else {
            // D5=A：资产本体不入仓，缺资产是**预期状态**，但绝不能静默 continue ——
            // 那会让场景退化成缺节点的空壳，取证时被误读成「加载成功」。
            // 每资产只告警一次（热重载会反复走到这里）。
            if note_missing_asset(id, &path_str) {
                log::warn!(
                    "资产缺失：`{path_str}`（id={}）不在资产库里，其节点不装配；\
                     资产本体不入仓（D5=A），需要它请把文件放回该路径，\
                     或用 `--asset` 指向本地副本。缺失计数见 `missing_asset_count()`",
                    id.value()
                );
            }
            missing_now.push(path_str);
            continue;
        };
        // 网格节点按资产内 mesh 下标对齐（P4 蒙皮要拿它当被驱动对象）
        let mut mesh_nodes: Vec<NodeId> = Vec::new();
        // `KHR_node_hoverability` / `KHR_node_selectability`：每个网格的有效标志算一次，
        // 多个实例共用（同一声明不该随实例数重复解析父链）。
        let interaction = crate::asset_interaction::InteractionLookup::new(entry);
        // `KHR_physics_rigid_bodies`：刚体描述只在装配这一刻写进节点，之后不再回写
        // （脚本 / 编辑器改动因此不会被每帧踩掉）。没有物理扩展的资产一条都不写。
        let physics = crate::asset_physics::PhysicsLookup::new(entry);
        for (index, mesh) in entry.meshes.iter().enumerate() {
            let base = if mesh.node_path.trim().is_empty() {
                if mesh.name.trim().is_empty() {
                    format!("asset_{index}")
                } else {
                    mesh.name.clone()
                }
            } else {
                mesh.node_path.clone()
            };

            // P2 起颜色由材质 bind group 负责（贴图 + 材质因子），节点色保持白色。
            let color = [1.0, 1.0, 1.0, 1.0];

            // 阶段 C3：EXT_mesh_gpu_instancing —— 每个实例 TRS 生成一个节点。
            // 实例与资产摆放（`spec`）的复合、角度制换算的缘由见
            // `asset_mesh_nodes::instance_transforms`。
            for inst in crate::asset_mesh_nodes::instance_transforms(mesh, spec) {
                let name = crate::asset_mesh_nodes::unique_name(scene, &base);
                let desc = ObjectDesc {
                    name: name.clone(),
                    mesh: Some(format!("asset:{}#{}", path_str, index)),
                    position: Some(inst.position),
                    rotation: Some(inst.rotation_deg),
                    scale: Some(inst.scale),
                    color: Some(color),
                    parent: None,
                    // `KHR_node_visibility`：这个网格所属 glTF 节点的**有效**可见性
                    // （已沿父链算过，见 `NodeAsset::visible`）。缺省 true，旧资产不变。
                    visible: Some(
                        entry
                            .nodes
                            .iter()
                            .find(|n| n.mesh == Some(index as u32))
                            .is_none_or(|n| n.visible),
                    ),
                    // 交互标志同口径：资产侧已沿父链解析成有效值，这里原样落到节点上，
                    // 只在真的声明过时才可能为 false（缺省 true → 旧资产逐位不变）。
                    hoverable: Some(interaction.mesh_flags(index).0),
                    selectable: Some(interaction.mesh_flags(index).1),
                    // 物理：资产声明 → 节点 `physics` 段（数据层）。真正建刚体仍由
                    // `Physics::bind_scene` 统一完成，`half_extents` 已含本实例缩放。
                    physics: physics.mesh_desc(index, inst.scale),
                    material: None,
                    ..ObjectDesc::default()
                };
                match scene.spawn(desc) {
                    Ok(node_id) => {
                        out.push(node_id);
                        mesh_nodes.push(node_id);
                        spawned += 1;
                    }
                    Err(e) => log::warn!("资产节点 `{name}` spawn 失败: {e}"),
                }
            }
        }

        // 物理记账只打一行：跳过与近似都要看得见，否则「资产说有碰撞体、场景里没有」
        // 只能靠猜。没有物理扩展时 `log_line` 是 `None`，一个字不打。
        if let Some(line) = physics.log_line() {
            log::info!("资产 `{path_str}` {line}");
        }

        // B8-D2：`KHR_interactivity` 的图运行态。映射只能在上面 `mesh_nodes` 刚
        // 生成的那一刻建立，所以紧贴网格循环；没有图的资产一条都不写（零迁移）。
        let graph_count =
            crate::asset_graphs::register_asset_graphs(scene, entry, &path_str, &mesh_nodes);
        if graph_count > 0 {
            log::info!("资产 `{path_str}` 装配了 {graph_count} 份行为图");
        }
        // P1-C：资产的场景灯。没有灯的资产一行都不写，`scene.light` / `scene.lights`
        // 保持原样（零迁移）。
        if let Some(ibl) = &entry.extensions.ibl {
            if scene.asset_ibl.is_none() {
                scene.asset_ibl = Some(ibl.clone());
            } else {
                log::warn!("忽略 `{path_str}` 的环境光：已有资产占用全局探针");
            }
        }
        let lit = crate::asset_lights::spawn_asset_lights(scene, entry, spec, &path_str);
        if lit > 0 {
            log::info!("资产 `{path_str}` 装配了 {lit} 盏灯");
        }
        // 相机只登记、不接管渲染相机（零迁移）。放在灯之后无所谓，但保持「先网格、
        // 再灯、再相机」的读序，让人一眼看出三者都吃同一份 `spec` 摆放。
        let cams = crate::asset_cameras::spawn_asset_cameras(scene, entry, spec, &path_str);
        if cams > 0 {
            log::info!("资产 `{path_str}` 登记了 {cams} 台相机（未自动接管渲染相机）");
        }
        // 材质变体（KHR_materials_variants）：只登记名字表，**保持未选**。
        // 默认渲染读各分段的默认材质，换变体由 `Scene::select_material_variant` 显式发起。
        let variant_count =
            scene.register_material_variants(entry.id, entry.material_variants.clone());
        if variant_count > 0 {
            log::info!("资产 `{path_str}` 登记了 {variant_count} 个材质变体（默认不选）");
        }
        // pointer 轨道（可见性 + 灯强度）等灯落地才注册：基线取装配后的强度、灯按 key 确认。
        let decl = r3e_core::AnimDecl::default();
        crate::asset_pointer_anims::register_pointer_anims(
            scene,
            entry,
            spec,
            &path_str,
            &mesh_nodes,
            spec.anim.as_ref().unwrap_or(&decl),
        );

        // 有节点树时建骨架（动画片段顺带登记）；纯静态资产不额外造节点
        if !entry.nodes.is_empty() && (!entry.animations.is_empty() || !entry.skins.is_empty()) {
            let skel = spawn_asset_anim(scene, entry, spec, &path_str, show_bones, &mesh_nodes);

            // P4：骨架就位后立刻以「静止姿态」绑定蒙皮 —— 逆绑定矩阵必须取这一刻的
            // 世界矩阵，任何动画推进之后再绑都会把当前姿态误当绑定姿态。
            if let Some(skel) = skel {
                scene.update_world_transforms();
                bind_asset_skins(scene, entry, &path_str, &skel, &mesh_nodes);
            }
        }
        crate::asset_material_anims::register_material_anims(
            scene,
            entry,
            &mesh_nodes,
            &path_str,
            spec.anim.as_ref(),
        );
    }
    if skipped_dup > 0 {
        log::info!(
            "资产声明去重：{skipped_dup} 条「同路径 + 同变换」重复声明按单实例口径跳过\
             （不建 `#N` 副本、不重复加载资产）"
        );
    }
    if !missing_now.is_empty() {
        // 一次装配一条汇总：逐条已在上面的 `warn!` 里按资产各打过一次；
        // 计数走 `missing_asset_count()`（HUD / 远端日志取的是同一份登记簿）
        let all = missing_assets();
        let list: Vec<String> = all
            .iter()
            .map(|m| format!("{}（id={}）", m.path, m.id))
            .collect();
        log::warn!(
            "本次装配跳过 {} 条缺失资产声明（`{}`）；缺失资产累计 {} 个：{}",
            missing_now.len(),
            missing_now.join("`、`"),
            missing_asset_count(),
            list.join("、")
        );
    }
    spawned
}

/// 扩展三十六：给「网格自带形变形状」的资产物件补登记形变绑定。
///
/// 形状数是网格的属性（glTF `primitive.targets` 的个数），脚本无法可靠地自己数 ——
/// 让用户手写 `morph_bind(name, 2)` 早晚会写错并静默形变失败。所以场景就位后在这里
/// 按网格数据统一登记，脚本只剩「调权重」一件事。已绑定的节点不重绑（热重载补挂会
/// 重复进来），权重初值全 0，与没有形变能力时像素逐位相同。
///
/// 返回新登记的数量，供调用方决定要不要打日志。
pub(crate) fn attach_morph_bindings(scene: &mut Scene, library: &r3e_asset::AssetLibrary) -> usize {
    let lookup = |asset, index: u32| {
        library
            .get(asset)
            .and_then(|entry| entry.meshes.get(index as usize))
    };
    let bound = attach_morph_bindings_defaults(
        scene,
        |mesh| match mesh {
            MeshRef::Asset { asset, mesh: index } => lookup(asset, index)
                .map(|mesh| mesh.morph.len())
                .filter(|count| *count > 0),
            // 内置图元不带形变形状；用通配分支保持「只认资产网格」这一条路径
            _ => None,
        },
        // glTF 声明的默认权重（`node.weights ?? mesh.weights`）
        |mesh| match mesh {
            MeshRef::Asset { asset, mesh: index } => lookup(asset, index)
                .map(|mesh| mesh.morph_weights.clone())
                .filter(|w| !w.is_empty()),
            _ => None,
        },
    );
    if bound > 0 {
        for node in scene.iter() {
            if let Some(morph) = scene.morph_of(node.id) {
                if morph.weights.iter().all(|w| *w == 0.0) && morph.target_count > 0 {
                    log::info!(
                        "形变 `{}`：绑 {} 个形状，权重初值全 0（脚本用 morph_set 调）",
                        node.name,
                        morph.target_count
                    );
                }
            }
        }
    }
    bound
}

/// [`attach_morph_bindings`] 的可测内核：形状数由调用方按网格给。
///
/// 与具体资产库解耦后，纯 CPU 就能断言「哪些节点被绑、重复调用不重绑、内置网格
/// 不受影响」——这些是自动绑定最容易写错的地方，不该依赖显卡才能验证。
/// 生产路径只用 [`attach_morph_bindings_defaults`]（它还要带默认权重），
/// 这个只给测试用，故与测试同门。
#[cfg(test)]
pub(crate) fn attach_morph_bindings_with(
    scene: &mut Scene,
    morph_count_of: impl Fn(MeshRef) -> Option<usize>,
) -> usize {
    attach_morph_bindings_defaults(scene, morph_count_of, |_| None)
}

/// 形状数 + **默认权重** 一起取的可测内核。
///
/// 默认权重来自 glTF 的 `node.weights ?? mesh.weights`（见 `MeshAsset::morph_weights`）：
/// 规范说没写 `weights` 就按 0 渲染，写了就必须按声明值渲染。参考渲染器
/// （`renderer.js:3019` `node.getWeights(gltf)` → `u_morphWeights`）遵守这一点，
/// 少了它 `MorphPrimitivesTest`（`[0.5]`）会渲染成未形变的基形、几何整片消失。
pub(crate) fn attach_morph_bindings_defaults(
    scene: &mut Scene,
    morph_count_of: impl Fn(MeshRef) -> Option<usize>,
    default_weights_of: impl Fn(MeshRef) -> Option<Vec<f32>>,
) -> usize {
    // 先收集再改：`scene.iter()` 与 `scene.add_morph` 不能同时借同一个 `Scene`
    let candidates: Vec<(NodeId, MeshRef)> =
        scene.iter().map(|node| (node.id, node.mesh)).collect();
    let mut bound = 0usize;
    for (id, mesh) in candidates {
        if scene.morph_of(id).is_some() {
            continue;
        }
        let Some(raw) = morph_count_of(mesh) else {
            continue;
        };
        let count = raw.min(r3e_core::MAX_MORPH_TARGETS);
        if count == 0 {
            continue;
        }
        let instance = match default_weights_of(mesh) {
            Some(weights) if !weights.is_empty() => {
                r3e_core::MorphInstance::with_weights(id, count, &weights)
            }
            _ => r3e_core::MorphInstance::new(id, count),
        };
        scene.add_morph(instance);
        bound += 1;
    }
    bound
}

/// 一个资产实例建出来的骨架句柄：节点下标 → 场景节点，供蒙皮按 `node_index` 对齐。
pub(crate) struct SkeletonSpawn {
    prefix: String,
    /// M1：资产实例根（= 实体，位置唯一权威）。蒙皮绑定它，网格整体跟随它移动。
    root: NodeId,
    ids: Vec<Option<NodeId>>,
}

/// 把资产的蒙皮数据绑到网格节点上（P4）。
///
/// 关节按 `node_index` 对齐场景节点（与动画轨道同一套对齐方式），路径只作日志；
/// 绑定姿态取当前世界矩阵，交给 `SkinInstance` 求逆绑定矩阵。
pub(crate) fn bind_asset_skins(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    path_str: &str,
    skel: &SkeletonSpawn,
    mesh_nodes: &[NodeId],
) {
    for (mi, mesh) in entry.meshes.iter().enumerate() {
        let Some(skin_index) = mesh.skin else {
            continue;
        };
        let Some(data) = entry.skin(skin_index) else {
            log::warn!("资产 `{path_str}` 的网格 #{mi} 引用了不存在的蒙皮 #{skin_index}");
            continue;
        };
        let Some(&mesh_node) = mesh_nodes.get(mi) else {
            continue;
        };
        let Some(mesh_world) = scene.get(mesh_node).map(|n| n.world) else {
            continue;
        };
        let mut inst = SkinInstance::new(format!("{}/skin#{mi}", skel.prefix), mesh_node);
        // M1：把资产实例根登记成这层蒙皮的「实体」——之后位置唯一权威就是它。
        // 网格节点是独立根、自己已经带了实例变换，所以绑定时两者世界矩阵都算基准：
        // 实体不动时 `entity_now · entity_bind⁻¹ · mesh_bind` 退化成 `mesh_bind`
        // （与 M1 之前逐位相同），实体一动网格整体跟随（修复画面的那一环）。
        if let Some(entity_world) = scene.get(skel.root).map(|n| n.world) {
            inst.bind_entity(skel.root, entity_world, mesh_world);
        }
        for (slot, joint) in data.joints.iter().enumerate() {
            let Some(Some(node)) = skel.ids.get(joint.node_index as usize) else {
                continue;
            };
            let Some(n) = scene.get(*node) else {
                continue;
            };
            // F09：脚掌厚度只能在这里量 —— 网格顶点只在绑定期可见。口径与
            // `r3e-asset --example foot_probe` 完全一致：关节高度减「该关节权重
            // 占优的顶点」的最低高度。骨骼末端一般停在踝/跖骨，比鞋底高一截，
            // 只用骨高度会把脚掌按进地表。
            // 关节高度必须换算到网格空间再相减：`mesh.positions` 烘焙在资产空间里，
            // 而 `n.world` 含了实例摆放（例如夹具把角色抬到坡面），直接用世界 y 会把
            // 摆放偏移算进脚掌厚度（实测 0.135 + 0.175 = 0.31 就是这么来的）。
            let joint_mesh = mesh_world.inverse() * n.world;
            if let Some(t) = measured_sole(
                &mesh.positions,
                &mesh.joints,
                &mesh.weights,
                slot,
                joint_mesh.w_axis.y,
            ) {
                inst.set_sole(*node, t);
            }
            if let Some(ibm) = joint.inverse_bind {
                inst.add_joint_with_inverse_bind(
                    *node,
                    joint.node_index,
                    joint.path.clone(),
                    n.world,
                    mesh_world,
                    ibm,
                );
            } else {
                inst.add_joint(
                    *node,
                    joint.node_index,
                    joint.path.clone(),
                    n.world,
                    mesh_world,
                );
            }
        }
        if inst.is_empty() {
            log::warn!("蒙皮 `{}` 无有效关节，跳过", inst.name);
            continue;
        }
        log::info!(
            "蒙皮 `{}`：{} 个关节 / {} 顶点带权重，绑定到网格节点 `{}`",
            inst.name,
            inst.joint_count(),
            mesh.joints.len(),
            scene
                .get(mesh_node)
                .map(|n| n.name.clone())
                .unwrap_or_default()
        );
        let skin_index = scene.add_skin(inst);
        // 扩展三十三：以静止姿态固定「骨骼树顶点 → 网格节点」的常量基准，
        // 之后整体刚体运动不再让关节矩阵产生浮点伪脏。
        if !scene.align_skin_frame(skin_index) {
            log::warn!(
                "蒙皮 `{}` 未能固定相对基准（骨骼树顶点缺失），关节矩阵回退世界矩阵路径",
                scene
                    .skins
                    .get(skin_index)
                    .map(|s| s.name.clone())
                    .unwrap_or_default()
            );
        }
    }
}

/// 为一个资产实例建立「骨架节点树 + 播放器」（P3）。
///
/// 场景节点命名规则 `<资产名>/<FBX 节点路径>`，例如
/// `tirger/RootNode/bip01/Spine`。网格顶点在导入时已烘焙到世界空间（P2 约定），
/// 因此骨架节点只承载变换、不挂网格（`visible: false` 纯粹是让渲染层跳过），
/// 真正决定形状的蒙皮要等 P4；P3 验证的是「轨道采样 → 节点局部 TRS」这条链路。
///
/// 返回骨架句柄（根节点创建失败时为 `None`）；无可用片段时只建骨架不挂播放器。
pub(crate) fn spawn_asset_anim(
    scene: &mut Scene,
    entry: &r3e_asset::AssetEntry,
    spec: &AssetSpec,
    path_str: &str,
    show_bones: bool,
    mesh_nodes: &[NodeId],
) -> Option<SkeletonSpawn> {
    let stem = Path::new(path_str)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset")
        .to_string();
    // 同一 FBX 可能被声明多次（不同位移），骨架名字要能区分
    let prefix = {
        let mut p = stem.clone();
        let mut n = 0u32;
        // 阶段 B+A：裸名也要查——网格节点可能已占用 file_stem（单节点 glTF 的常见情形），
        // 只查 "{p}/" 会漏掉它，导致实例根 spawn 失败、动画实例全程未注册。
        while (!scene.find_all(&format!("{p}/")).is_empty() || scene.find_id(&p).is_some())
            && n < 100
        {
            n += 1;
            p = format!("{stem}#{n}");
        }
        p
    };

    // 资产实例根：承载 `assets[].position/rotation/scale`，骨架各根节点挂在它下面
    let root_name = prefix.clone();
    let root = match scene.spawn(ObjectDesc {
        name: root_name.clone(),
        mesh: None,
        position: spec.position,
        rotation: spec.rotation,
        scale: spec.scale,
        color: None,
        parent: None,
        visible: Some(false),
        physics: None,
        material: None,
        ..ObjectDesc::default()
    }) {
        Ok(id) => id,
        Err(e) => {
            log::warn!("资产实例根 `{root_name}` 创建失败: {e}");
            return None;
        }
    };

    // 建节点：父节点先建，父下标缺失时挂到实例根
    let mut ids: Vec<Option<NodeId>> = vec![None; entry.nodes.len()];
    let mut pending: Vec<usize> = (0..entry.nodes.len()).collect();
    while !pending.is_empty() {
        let before = pending.len();
        pending.retain(|&i| {
            let node = &entry.nodes[i];
            let parent_name = match node.parent {
                Some(pi) if (pi as usize) < ids.len() => match ids[pi as usize] {
                    Some(_) => {
                        let p = &entry.nodes[pi as usize];
                        format!(
                            "{prefix}/{}",
                            if p.path.is_empty() {
                                p.name.as_str()
                            } else {
                                p.path.as_str()
                            }
                        )
                    }
                    None => return true, // 父还没建，留到下一轮
                },
                _ => root_name.clone(),
            };
            let name = format!(
                "{prefix}/{}",
                if node.path.is_empty() {
                    node.name.as_str()
                } else {
                    node.path.as_str()
                }
            );
            let desc = ObjectDesc {
                name: name.clone(),
                mesh: None,
                position: Some(node.position),
                rotation: None,
                scale: Some(node.scale),
                color: None,
                parent: Some(parent_name),
                visible: Some(false),
                physics: None,
                material: None,
                ..ObjectDesc::default()
            };
            match scene.spawn(desc) {
                Ok(id) => {
                    // 四元数直接用绑定姿态，避免 euler 往返丢精度
                    if let Some(n) = scene.get_mut(id) {
                        n.transform.rotation = glam::Quat::from_array(node.rotation);
                    }
                    ids[i] = Some(id);
                    false
                }
                Err(e) => {
                    log::warn!("骨架节点 `{name}` 创建失败: {e}");
                    false
                }
            }
        });
        if pending.len() == before {
            // 父链有环或父下标越界：剩下的全挂实例根，避免死循环
            for i in std::mem::take(&mut pending) {
                let node = &entry.nodes[i];
                let name = format!("{prefix}/{}", node.path);
                if let Ok(id) = scene.spawn(ObjectDesc {
                    name,
                    mesh: None,
                    position: Some(node.position),
                    rotation: None,
                    scale: Some(node.scale),
                    color: None,
                    parent: Some(root_name.clone()),
                    visible: Some(false),
                    physics: None,
                    material: None,
                    ..ObjectDesc::default()
                }) {
                    if let Some(n) = scene.get_mut(id) {
                        n.transform.rotation = glam::Quat::from_array(node.rotation);
                    }
                    ids[i] = Some(id);
                }
            }
            break;
        }
    }
    debug_assert!(!ids.is_empty() || entry.nodes.is_empty());

    // B：无蒙皮资产把可见网格节点挂到对应骨架节点下，让节点动画真正驱动它。
    // 顶点已烘焙资产世界空间（网格 TRS 是单位），所以局部变换必须把骨架节点那一段
    // 除回去 —— 直接用单位 TRS 会把同一份变换施加两次（见 `asset_attach`）。
    scene.update_world_transforms();
    let plans = crate::asset_attach::plan_unskinned_attach(scene, entry, mesh_nodes, &ids);
    let attached = plans.len();
    for plan in plans {
        if let Some(node) = scene.get_mut(plan.mesh_node) {
            node.parent = Some(plan.joint);
            node.transform = plan.local;
        }
    }
    crate::asset_attach::log_attached(attached);

    // `--show-bones`：每个骨架节点挂一个小方块，动画推进时方块跟着动。
    // P4 蒙皮上线前，这是唯一能用肉眼确认「节点 TRS 采样生效」的手段。
    if show_bones {
        let root_scale = spec
            .scale
            .map(|s| s[0].abs())
            .filter(|v| *v > 1e-6)
            .unwrap_or(1.0);
        let local = 0.25 / root_scale;
        let mut markers = 0usize;
        for (i, slot) in ids.iter().enumerate() {
            if slot.is_none() {
                continue;
            }
            let node = &entry.nodes[i];
            let node_name = format!(
                "{prefix}/{}",
                if node.path.is_empty() {
                    node.name.as_str()
                } else {
                    node.path.as_str()
                }
            );
            match scene.spawn(ObjectDesc {
                name: format!("{prefix}/bone#{i}"),
                mesh: Some("cube".to_string()),
                position: Some([0.0, 0.0, 0.0]),
                rotation: None,
                scale: Some([local, local, local]),
                color: Some([1.0, 0.42, 0.12, 1.0]),
                parent: Some(node_name),
                visible: Some(true),
                physics: None,
                material: None,
                ..ObjectDesc::default()
            }) {
                Ok(_) => markers += 1,
                Err(e) => log::warn!("骨架标记 `{prefix}/bone#{i}` 创建失败: {e}"),
            }
        }
        log::info!("骨架可视化: `{prefix}` 共 {markers} 个标记方块");
    }

    // 动画声明（起始时间/速度/循环/播放）对节点、morph、颜色三类轨道统一生效。
    // 之前只用在节点实例上，morph/color 硬编码 0.0 —— 跳相位时会与节点动画错位。
    let decl = spec.anim.clone().unwrap_or_default();

    // glTF morph 权重动画：注册运行期实例，由 Scene::update_animations 逐帧采样写回。
    if !entry.morph_animations.is_empty() {
        let mesh_nodes_by_index: Vec<Option<r3e_core::NodeId>> = (0..entry.meshes.len())
            .map(|i| mesh_nodes.get(i).copied())
            .collect();
        // 片段选择口径（方案 §4.3.1 的前半段，P0 只做「选中哪一条」）：
        // 声明里的 `clip` 与某个权重片段同名（大小写不敏感）时**只登记那一条**；
        // 没有同名片段（例如 `clip` 指的是节点动画）时维持旧行为 —— 全部登记，
        // 多条同时写同一组权重由写回顺序决定。R1 的逐片段 GIF 靠这一条选片段。
        let wanted = decl
            .clip
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let picked: Vec<&r3e_core::MorphClip> = match wanted {
            Some(w)
                if entry
                    .morph_animations
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case(w)) =>
            {
                entry
                    .morph_animations
                    .iter()
                    .filter(|c| c.name.eq_ignore_ascii_case(w))
                    .collect()
            }
            _ => entry.morph_animations.iter().collect(),
        };
        for clip in picked {
            if clip.is_empty() {
                continue;
            }
            let name = format!("{prefix}/{}", clip.name);
            scene.morph_anims.push(r3e_core::anim::MorphAnimInstance {
                name: name.clone(),
                clip: std::sync::Arc::new(clip.clone()),
                mesh_nodes: mesh_nodes_by_index.clone(),
                time: decl.time.unwrap_or(0.0),
                speed: decl.speed.unwrap_or(1.0),
                looping: decl.looping.unwrap_or(true),
                playing: decl.play.unwrap_or(true),
            });
            log::info!(
                "morph 动画实例 `{name}`：{} 条权重轨 / {:.2}s",
                clip.tracks.len(),
                clip.duration
            );
        }
    }

    // 把该资产的全部片段登记到场景，供脚本 `set_anim_clip` 切换（idle → run → atk）
    for anim in &entry.animations {
        if !anim.is_empty() {
            scene.register_anim_clip(format!("{prefix}/{}", anim.name), Arc::new(anim.clone()));
        }
    }

    // 选片段：声明里的 clip（大小写不敏感）优先，否则第一个
    let clip = match decl
        .clip
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(want) => entry
            .animations
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(want))
            .or_else(|| entry.default_animation()),
        None => entry.default_animation(),
    };
    let Some(clip) = clip else {
        // 只有蒙皮没有动画的资产：骨架已建好，回去绑蒙皮即可
        log::info!(
            "资产 `{path_str}` 无动画片段，仅建立骨架（{} 个节点）",
            ids.len()
        );
        return Some(SkeletonSpawn {
            prefix: prefix.clone(),
            root,
            ids,
        });
    };

    // 轨道 → 场景节点（按资产内节点下标对齐，比路径匹配更稳；路径留作切片段时的兜底）
    let mut bindings = Vec::new();
    for (ti, track) in clip.tracks.iter().enumerate() {
        if let Some(Some(id)) = ids.get(track.node_index as usize) {
            bindings.push(AnimBinding {
                node: *id,
                node_index: track.node_index,
                path: track.node_path.clone(),
                track: ti as u32,
            });
        }
    }

    let mut inst_name = format!("{prefix}/{}", clip.name);
    if scene.anim_instance(&inst_name).is_some() {
        inst_name = format!("{prefix}#{}", clip.name);
    }
    let mut inst = AnimInstance::new(inst_name.clone(), Arc::new(clip.clone()));
    inst.bindings = bindings;
    inst.speed = decl.speed.unwrap_or(1.0);
    inst.looping = decl.looping.unwrap_or(true);
    inst.time = decl.time.unwrap_or(0.0);
    inst.playing = decl.play.unwrap_or(true);
    // M2 F02：事件声明与帧率随实例走（运行期缓存，不进场景文件——真源仍是 `assets[].anim`）
    inst.events = decl.events.clone();
    inst.event_fps = decl.fps;
    // M2：`assets[].anim.root_motion` **不再解析成运行期行为**（方案 v2.0 §0 / §4.2）。
    // 位置权威已收敛为实体，根平移在采样阶段恒置零；声明留着只为让旧场景能读进来。
    // 这里只留一条可检索的日志，避免「字段还在 → 以为开关还能打开」的复发。
    if r3e_core::is_ignored_at_runtime(&decl.root_motion) {
        log::warn!(
            "动画实例 `{inst_name}` 声明了 `root_motion`，M2 起已弃用并忽略：位移由实体承担，\
             需要动画自带位移请按方案 §4.5① 把曲线导出成 clip 元数据交给位移执行层"
        );
    }
    // M2 F04：脚部 IK 声明随实例走（真源仍是 `assets[].anim.ik`）。
    inst.ik.set_decl(decl.ik.clone());
    let tracks = inst.track_count();
    let duration = inst.clip.duration;
    scene.add_anim_instance(inst);
    log::info!(
        "动画实例 `{inst_name}`：{} 条轨道 / {:.2}s / {}",
        tracks,
        duration,
        if scene
            .anim_instance(&inst_name)
            .map(|a| a.playing)
            .unwrap_or(false)
        {
            "播放中"
        } else {
            "已暂停"
        }
    );
    let _ = inst_name;
    Some(SkeletonSpawn { prefix, root, ids })
}

/// F09：顶点归属某关节的权重下限（与 `foot_probe` 同一口径，权重不到一半不算脚底）。
const SOLE_WEIGHT_MIN: f32 = 0.5;

/// 绑定姿态下的脚掌厚度：`关节高度 - 该关节权重占优顶点的最低高度`（米，向下为正）。
///
/// 顶点位置在导入时已烘焙到资产世界空间，关节高度取绑定当刻的世界矩阵，两者同空间
/// 才可直接相减 —— 资产实例没有额外缩放时成立；有缩放时厚度按未缩放资产口径算，
/// 这是刻意的：脚掌厚度是资产属性，不该随实例缩放漂移。
pub(crate) fn measured_sole(
    positions: &[[f32; 3]],
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
    slot: usize,
    joint_y: f32,
) -> Option<f32> {
    let mut lowest = f32::INFINITY;
    for (vi, pos) in positions.iter().enumerate() {
        let (Some(joints), Some(weights)) = (joints.get(vi), weights.get(vi)) else {
            continue;
        };
        let owned = joints
            .iter()
            .zip(weights.iter())
            .any(|(j, w)| *j as usize == slot && *w > SOLE_WEIGHT_MIN);
        if owned {
            lowest = lowest.min(pos[1]);
        }
    }
    let thickness = joint_y - lowest;
    (thickness.is_finite() && thickness > 0.0)
        .then(|| thickness.min(r3e_core::anim_ik::IK_SOLE_THICKNESS_MAX))
}
