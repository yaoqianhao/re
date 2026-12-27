//! `Scene` 侧的脚部 IK **场景适配层**（`M2 F04` 起，D21 FP6 = A：挂在 `update_animations`
//! 尾部）。
//!
//! IK 本体（声明 / 运行期状态与开关 / 两骨骼解析解 / 脚掌对齐 / 地面支撑采样 / 腿帧求解）
//! 已整体迁到独立 crate [`r3e_anim_ik`]，这里只做「拆借用 + 取姿态 + 统一写回」：
//!
//! 1. **零变化**（判据④）：没有任何实例启用、也没有上一帧快照要还原时，
//!    [`Scene::apply_foot_ik`] 在一次扫描后就返回，不碰任何节点。
//! 2. **先根运动后 IK**（D9）：本阶段排在 `update_animations` 的写回循环**之后**，读到的是
//!    本帧已经摆好的姿态。
//! 3. **宁可不改、不做近似**（判据⑤⑥）：没有地表、父链非等比缩放、节点解析不到，一律
//!    跳过并计入对应计数，绝不把脚硬拉到「地面 0」或给一个带剪切的旋转。
//! 4. **总开关**：`IkState::set_enabled(false)`（脚本 `anim_ik_set_enabled`）或声明级
//!    `anim.ik.enabled = false` 时不解算、不计数；上一帧写回前的快照仍会还原一次，
//!    姿态回到纯动画。
//!
//! 世界矩阵在这里**就地重算**（带缓存）而不是读 `node.world`：`update_animations` 约定在
//! `update_world_transforms` 之前调用，此时 `node.world` 还是上一帧的，拿它解算会慢一帧。

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};

use super::*;
use crate::aabb::Aabb;
use crate::anim::AnimBinding;
use crate::anim_ik::{
    ground_hit, is_uniform_scale, quat_from_matrix, sole_thickness, solve_leg_frame, ChainRest,
    IkChainDecl, IkDecl, IkSkip, IkStats, LegFrame, LegFrameOutcome, LegPose,
    DEFAULT_IK_GROUND_OFFSET,
};

impl Scene {
    /// 逐实例按 `AnimDecl.ik` 声明求解脚部贴地。
    ///
    /// 只在 `update_animations` 尾部调用（私有）：IK 是运行期求值产物，不进哈希、不进落盘。
    pub(crate) fn apply_foot_ik(&mut self) {
        if self.animations.is_empty() {
            return;
        }
        // 判据④：既没有启用的实例、也没有上一帧姿态快照待还原时，本阶段直接结束。
        if !self.animations.iter().any(|a| a.ik.needs_stage()) {
            return;
        }
        // 拆字段借用：声明在 `animations`、姿态在 `nodes`、地表在 `terrain`，三者无别名
        let Scene {
            animations,
            nodes,
            name_index,
            terrain,
            skins,
            ..
        } = self;
        let mut cache: HashMap<NodeId, Mat4> = HashMap::new();
        // F11：本帧所有非动态场景节点的静态支撑盒（顶面可站），与地形在 `ground_hit`
        // 里取最高者；每帧重算一次，动静物件的支撑盒不会停留在上一帧。
        let supports = static_supports(nodes, &mut cache);
        // 脚掌厚度按脚踝节点缓存（同一条腿链每帧只量一次），绑定姿态高度表惰性建
        let mut sole_cache: HashMap<NodeId, f32> = HashMap::new();
        let mut rest_heights_cache: Option<HashMap<NodeId, f32>> = None;
        // (节点, 新局部旋转)：解算阶段只读 `nodes`，写回统一放在最后，避免边解边改
        let mut writes: Vec<(NodeId, Quat)> = Vec::new();

        for inst in animations.iter_mut() {
            // 本帧被轨道驱动的关节：这些节点的当前旋转来自动画采样，是权威值，
            // 不能拿上一帧的快照去覆盖（否则会把本帧动画抹掉）
            let driven: Vec<NodeId> = inst.bindings.iter().map(|b| b.node).collect();
            // IK 是后处理：写回会污染节点姿态。解算前先把上一帧写回前的快照还原并取走
            // （没有轨道驱动的关节尤其重要，否则输入 = 上一帧输出、腿被逐帧往外拽）；
            // 开关关闭或声明被清空时也会在这里还原一次，姿态回到纯动画。
            for rest in inst.ik.take_rests() {
                for (id, rotation) in rest.joints() {
                    if driven.contains(&id) {
                        continue;
                    }
                    if let Some(node) = nodes.get_mut(&id) {
                        node.transform.rotation = rotation;
                    }
                    cache.remove(&id);
                }
            }
            if !inst.ik.begin_frame() {
                continue;
            }
            // 声明克隆一份：下面既要读声明又要改计数，拆不开借用
            let Some(decl) = inst.ik.decl().cloned() else {
                continue;
            };
            for (index, chain) in decl.chains.iter().enumerate() {
                let weight = chain.effective_weight();
                let Some((hip_id, knee_id, foot_id)) =
                    resolve_chain(chain, &inst.bindings, name_index)
                else {
                    inst.ik.record_skip(IkSkip::MissingNode);
                    continue;
                };
                // 层级必须是「髋 → 膝 → 脚踝」：不是亲子关系时世界旋转的换算不成立
                if !is_parent(nodes, knee_id, hip_id) || !is_parent(nodes, foot_id, knee_id) {
                    inst.ik.record_skip(IkSkip::MissingNode);
                    continue;
                }
                let (hip_world, knee_world, foot_world) = (
                    world_now(nodes, &mut cache, hip_id),
                    world_now(nodes, &mut cache, knee_id),
                    world_now(nodes, &mut cache, foot_id),
                );
                let (Some(hip_world), Some(knee_world), Some(foot_world)) =
                    (hip_world, knee_world, foot_world)
                else {
                    inst.ik.record_skip(IkSkip::MissingNode);
                    continue;
                };
                // 判据⑥：非等比缩放下不做近似解
                if !is_uniform_scale(hip_world) || !is_uniform_scale(knee_world) {
                    inst.ik.record_skip(IkSkip::NonUniformScale);
                    continue;
                }
                let foot = foot_world.w_axis.truncate();
                // 判据⑤：地形与静态支撑盒都取不到（或点在两者覆盖范围外）→ 跳过并计数
                let Some((ground, normal)) = ground_hit(terrain, &supports, foot.x, foot.z, foot.y)
                else {
                    inst.ik.record_skip(IkSkip::NoTerrain);
                    continue;
                };
                // F09：目标点是脚底，不是脚踝。竖直高度 = 地表 + 脚掌厚度 + 声明方微调量
                let sole = match sole_cache.get(&foot_id) {
                    Some(v) => *v,
                    None => {
                        // 口径优先级：绑定期实测的蒙皮鞋底 > 末端骨高度启发式 > 缺省常量
                        let measured = skins.iter().find_map(|sk| sk.sole(foot_id));
                        let v = match measured {
                            Some(v) => v,
                            None => {
                                let rest =
                                    rest_heights_cache.get_or_insert_with(|| rest_heights(skins));
                                bind_sole_thickness(nodes, rest, foot_id)
                                    .unwrap_or(DEFAULT_IK_GROUND_OFFSET)
                            }
                        };
                        sole_cache.insert(foot_id, v);
                        v
                    }
                };
                let (Some(hip_node), Some(knee_node), Some(foot_node)) =
                    (nodes.get(&hip_id), nodes.get(&knee_id), nodes.get(&foot_id))
                else {
                    continue;
                };
                // 记下解算前的局部旋转：既是权重混合的起点，也是下一帧还原的依据
                let current = [
                    hip_node.transform.rotation,
                    knee_node.transform.rotation,
                    foot_node.transform.rotation,
                ];
                let pose = LegPose {
                    hip: hip_world.w_axis.truncate(),
                    knee: knee_world.w_axis.truncate(),
                    foot,
                    hip_rotation: quat_from_matrix(hip_world),
                    knee_rotation: quat_from_matrix(knee_world),
                    hip_parent_rotation: parent_rotation(nodes, &mut cache, hip_id),
                };
                let frame = LegFrame {
                    pose,
                    current,
                    ground,
                    normal,
                    sole,
                    ground_offset: chain.ground_offset,
                    weight,
                    bind_world: bind_rotation(skins, foot_id),
                };
                match solve_leg_frame(&frame) {
                    LegFrameOutcome::Degenerate => {
                        inst.ik.record_skip(IkSkip::Degenerate);
                    }
                    LegFrameOutcome::Rejected => {
                        inst.ik.record_rejected();
                    }
                    LegFrameOutcome::Solved(solved) => {
                        inst.ik
                            .record_solved(solved.clamped, solved.reach, solved.error);
                        inst.ik.set_sole(index, solved.sole);
                        writes.push((hip_id, solved.hip_local));
                        writes.push((knee_id, solved.knee_local));
                        writes.push((foot_id, solved.foot_local));
                        inst.ik.set_rest(
                            index,
                            Some(ChainRest {
                                hip: (hip_id, current[0]),
                                knee: (knee_id, current[1]),
                                foot: (foot_id, current[2]),
                            }),
                        );
                    }
                }
            }
        }

        for (id, rotation) in writes {
            if let Some(node) = nodes.get_mut(&id) {
                node.transform.rotation = rotation;
            }
        }
    }
}

/// 脚掌的绑定姿态世界旋转：从蒙皮绑定表里取 `foot` 关节的 `rest_world` 提旋转。
///
/// F10 要的是「鞋底与坡面平行」的**绝对**朝向。绑定姿态的鞋底是水平的，所以拿它当基准
/// 左乘坡面法线对齐量得到的就是目标世界朝向；反过来在动画姿态上叠加坡面增量，会把蹬地
/// 相动画本身的前倾一起带进去。
///
/// 缩放已由 [`quat_from_matrix`] 归一化三轴剥掉；同节点在多个蒙皮里重复绑定时取首个。
/// 找不到该节点的绑定返回 `None`，调用方退回纯动画姿态（判据⑤：不做近似）。
fn bind_rotation(skins: &[SkinInstance], foot: NodeId) -> Option<Quat> {
    skins
        .iter()
        .flat_map(|skin| skin.bindings.iter())
        .find(|bind| bind.node == foot)
        .map(|bind| quat_from_matrix(bind.rest_world))
}

/// 脚本面（M2 F05）：IK 声明、总开关与诊断计数的读写入口。
///
/// 这些方法只碰 `AnimInstance.ik` 这条运行期状态，**不解算、不改姿态**：声明与开关是
/// 「下一帧按什么解」的输入，计数是「上一帧解得怎样」的输出。实例名不存在时读返回
/// `None` / `false`、写返回 `false`。
impl Scene {
    /// 读某实例当前的腿链声明（按声明序克隆）；实例不存在返回 `None`。
    ///
    /// 未声明过 IK 的实例返回空 `Vec`（而不是 `None`）——「实例在、链没有」和「实例
    /// 都没有」是两种不同的脚本处境，前者可以接着 `anim_ik_set_chain` 加链。
    pub fn anim_ik_chains(&self, instance: &str) -> Option<Vec<IkChainDecl>> {
        let inst = self.anim_instance(instance)?;
        Some(inst.ik.decl().map(|d| d.chains.clone()).unwrap_or_default())
    }

    /// 追加（或替换）一条腿链；实例不存在、或三个关节路径有空串时返回 `false`。
    ///
    /// 「同一条链」的判定用髋 / 膝 / 脚三路径（大小写不敏感，与解算期 `resolve_node`
    /// 的匹配口径一致）：命中则原位替换，否则追加到声明末尾。写入后链表非空即启用
    /// （声明级开关回到缺省的 `true`），下一帧 `apply_foot_ik` 生效。
    pub fn anim_ik_set_chain(&mut self, instance: &str, chain: IkChainDecl) -> bool {
        if chain.hip.trim().is_empty()
            || chain.knee.trim().is_empty()
            || chain.foot.trim().is_empty()
        {
            return false;
        }
        let Some(inst) = self.anim_instance_mut(instance) else {
            return false;
        };
        let mut chains = inst.ik.decl().map(|d| d.chains.clone()).unwrap_or_default();
        match chains.iter_mut().find(|c| same_chain(c, &chain)) {
            Some(existing) => *existing = chain,
            None => chains.push(chain),
        }
        inst.ik.set_decl(Some(IkDecl::new(chains)));
        true
    }

    /// 清空某实例的全部腿链声明（`ik` 回到「未声明」，等价于没写该键）；实例不存在
    /// 返回 `false`。
    ///
    /// 只清声明、不动计数：清空后 `anim_ik_stats` 仍能读到清空前的累计值，便于脚本
    /// 在「关掉 IK」之后对账。上一帧写回前的姿态快照会在下一帧还原并清空。
    pub fn anim_ik_clear(&mut self, instance: &str) -> bool {
        let Some(inst) = self.anim_instance_mut(instance) else {
            return false;
        };
        inst.ik.set_decl(None);
        true
    }

    /// 读某实例的 IK 总开关；实例不存在返回 `false`。
    pub fn anim_ik_enabled(&self, instance: &str) -> bool {
        self.anim_instance(instance)
            .is_some_and(|i| i.ik.is_enabled())
    }

    /// 打开 / 关闭某实例的 IK 总开关；实例不存在返回 `false`。
    ///
    /// 关闭后下一帧起不再解算、不再计帧，并把上一帧写回前的姿态还原一次（动画回到
    /// 原样）；计数保留。重新打开即恢复解算（仍需有链声明）。
    pub fn anim_ik_set_enabled(&mut self, instance: &str, enabled: bool) -> bool {
        let Some(inst) = self.anim_instance_mut(instance) else {
            return false;
        };
        inst.ik.set_enabled(enabled);
        true
    }

    /// 读某实例的 IK 计数快照；实例不存在返回 `None`（未跑过 IK 的实例返回全零）。
    pub fn anim_ik_stats(&self, instance: &str) -> Option<IkStats> {
        Some(self.anim_instance(instance)?.ik.stats())
    }

    /// 读第 `index` 条腿链最近一次解算用的脚掌厚度（米）。
    pub fn anim_ik_sole(&self, instance: &str, index: usize) -> Option<f32> {
        self.anim_instance(instance)?.ik.sole(index)
    }
}

/// 两条声明是不是「同一条腿」：髋 / 膝 / 脚三路径大小写不敏感全等。
fn same_chain(a: &IkChainDecl, b: &IkChainDecl) -> bool {
    a.hip.eq_ignore_ascii_case(&b.hip)
        && a.knee.eq_ignore_ascii_case(&b.knee)
        && a.foot.eq_ignore_ascii_case(&b.foot)
}

/// 解析一条腿链的三个节点。
fn resolve_chain(
    chain: &IkChainDecl,
    bindings: &[AnimBinding],
    name_index: &HashMap<String, NodeId>,
) -> Option<(NodeId, NodeId, NodeId)> {
    Some((
        resolve_node(bindings, name_index, &chain.hip)?,
        resolve_node(bindings, name_index, &chain.knee)?,
        resolve_node(bindings, name_index, &chain.foot)?,
    ))
}

/// 先按绑定表的轨道路径（大小写不敏感，与 `AnimClip::track_index` 同口径）找，
/// 找不到再退回场景节点名。
fn resolve_node(
    bindings: &[AnimBinding],
    name_index: &HashMap<String, NodeId>,
    path: &str,
) -> Option<NodeId> {
    if path.is_empty() {
        return None;
    }
    if let Some(binding) = bindings.iter().find(|b| b.path.eq_ignore_ascii_case(path)) {
        return Some(binding.node);
    }
    name_index.get(path).copied()
}

/// `child` 的直接父节点是不是 `parent`。
fn is_parent(nodes: &HashMap<NodeId, Node>, child: NodeId, parent: NodeId) -> bool {
    nodes.get(&child).and_then(|n| n.parent) == Some(parent)
}

/// 髋节点父级的世界旋转（顶层取单位四元数）。
fn parent_rotation(
    nodes: &HashMap<NodeId, Node>,
    cache: &mut HashMap<NodeId, Mat4>,
    hip: NodeId,
) -> Quat {
    match nodes.get(&hip).and_then(|n| n.parent) {
        Some(parent) => world_now(nodes, cache, parent)
            .map(quat_from_matrix)
            .unwrap_or(Quat::IDENTITY),
        None => Quat::IDENTITY,
    }
}

/// 现算节点世界矩阵（含父链），带缓存。
///
/// 不读 `node.world`：`update_animations` 在 `update_world_transforms` 之前调用，
/// 那份矩阵还是上一帧的。
fn world_now(
    nodes: &HashMap<NodeId, Node>,
    cache: &mut HashMap<NodeId, Mat4>,
    id: NodeId,
) -> Option<Mat4> {
    if let Some(cached) = cache.get(&id) {
        return Some(*cached);
    }
    let node = nodes.get(&id)?;
    let local = node.transform.local_matrix();
    let world = match node.parent {
        Some(parent) if nodes.contains_key(&parent) => world_now(nodes, cache, parent)? * local,
        _ => local,
    };
    cache.insert(id, world);
    Some(world)
}

/// `descendant` 的父链上是否出现过 `ancestor`（不限层级；最多上溯 `MAX_ANCESTOR_DEPTH` 层防环）。
fn is_ancestor(nodes: &HashMap<NodeId, Node>, descendant: NodeId, ancestor: NodeId) -> bool {
    let mut cursor = nodes.get(&descendant).and_then(|n| n.parent);
    for _ in 0..MAX_ANCESTOR_DEPTH {
        match cursor {
            Some(id) if id == ancestor => return true,
            Some(id) => cursor = nodes.get(&id).and_then(|n| n.parent),
            None => return false,
        }
    }
    false
}

/// 父链上溯的层数上限：骨骼链正常不超过几十层，一百层足以判「环」。
const MAX_ANCESTOR_DEPTH: usize = 100;

/// 收集本帧可用于 IK 支撑采样的**非动态**场景碰撞体世界 AABB（F11）。
///
/// 口径与静态校验 `r3e-doc::validate::character::support_under` 的 `bodies` 一致：
/// * `physics.body == "dynamic"` 的物件每帧被物理驱动，不作为 IK 的静态地面；
/// * 半尺寸优先取声明的 `PhysicsDesc::half_extents`（世界半尺寸），否则按缩放
///   `0.5 × |scale|` 推导（与 `geom::node_aabb` 同口径）；
/// * 中心取本帧现算的世界矩阵平移（`nodes` 的 `world` 字段此时还是上一帧）。
fn static_supports(nodes: &HashMap<NodeId, Node>, cache: &mut HashMap<NodeId, Mat4>) -> Vec<Aabb> {
    let mut out = Vec::new();
    for node in nodes.values() {
        // 只认**声明了 physics 的碰撞体**：普通可视网格 / 骨骼节点没有碰撞语义，
        // 拿它们的默认单位包围盒当支撑面会在角色脚边造出「幽灵高台」。
        let Some(phys) = node.physics.as_ref() else {
            continue;
        };
        if phys.body.trim().eq_ignore_ascii_case("dynamic") {
            continue;
        }
        let Some(world) = world_now(nodes, cache, node.id) else {
            continue;
        };
        let s = node.transform.scale;
        let scale = Vec3::new(s.x.abs(), s.y.abs(), s.z.abs());
        if !scale.is_finite() || scale.min_element() <= 0.0 {
            continue;
        }
        let declared = phys
            .half_extents
            .filter(|h| h.iter().all(|v| v.is_finite() && *v > 0.0));
        let half = match declared {
            Some(h) => Vec3::from_array(h),
            None => scale * 0.5,
        };
        if !half.is_finite() || half.min_element() <= 0.0 {
            continue;
        }
        let center = world.w_axis.truncate();
        if !center.is_finite() {
            continue;
        }
        out.push(Aabb::from_center_half(center, half));
    }
    out
}

/// 绑定姿态下每个关节的世界高度（`SkinBinding::rest_world` 的 `y`）。
fn rest_heights(skins: &[SkinInstance]) -> HashMap<NodeId, f32> {
    let mut out = HashMap::new();
    for skin in skins {
        for bind in &skin.bindings {
            let y = bind.rest_world.w_axis.y;
            if y.is_finite() {
                out.insert(bind.node, y);
            }
        }
    }
    out
}

/// 从绑定姿态的**骨骼**推脚掌厚度：脚踝高度减它子孙里的最低关节。
///
/// 这是**回退口径**：蒙皮顶点实测（`SkinInstance::sole`）缺失时才用它。
/// 先找名字带脚底语义（`toe` / `ball` / `claw` / `sole`）的子孙，找不到就取**所有**子孙里的
/// 最低点。
fn bind_sole_thickness(
    nodes: &HashMap<NodeId, Node>,
    rest: &HashMap<NodeId, f32>,
    foot: NodeId,
) -> Option<f32> {
    let ankle_y = *rest.get(&foot)?;
    let (mut lowest, mut lowest_named): (Option<f32>, Option<f32>) = (None, None);
    for (id, y) in rest {
        if *id == foot || !is_ancestor(nodes, *id, foot) {
            continue;
        }
        if lowest.map_or(true, |b| *y < b) {
            lowest = Some(*y);
        }
        let named = nodes.get(id).is_some_and(|n| has_sole_keyword(&n.name));
        if named && lowest_named.map_or(true, |b| *y < b) {
            lowest_named = Some(*y);
        }
    }
    sole_thickness(ankle_y, lowest_named.or(lowest)?)
}

/// 节点名是否带脚底语义（大小写不敏感）。
fn has_sole_keyword(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["toe", "ball", "claw", "sole"]
        .iter()
        .any(|k| lower.contains(k))
}
