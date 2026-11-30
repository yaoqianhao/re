//! `Scene` 侧的两骨骼 IK 阶段（`M2 F04`，D21 FP6 = A：挂在 `update_animations` 尾部）。
//!
//! 本模块只做「拆借用 + 取姿态 + 统一写回」，几何解算全在 [`crate::anim_ik`]。三条硬口径：
//!
//! 1. **零变化**（判据④）：没有任何实例声明 `ik` 时，[`Scene::apply_foot_ik`] 在读一次
//!    声明表之后就返回，不碰任何节点。`weight = 0` 的链在写回处同样原样保留旧旋转。
//! 2. **先根运动后 IK**（D9）：本阶段排在 `update_animations` 的写回循环**之后**，读到的是
//!    本帧已经摆好的姿态；脚踝 `x` / `z` 取世界位置，根运动推着实体走时目标自然跟着平移
//!    （判据②）。
//! 3. **宁可不改、不做近似**（判据⑤⑥）：没有地表、父链非等比缩放、节点解析不到，一律跳过
//!    并计入对应计数，绝不把脚硬拉到「地面 0」或给一个带剪切的旋转。
//!
//! 世界矩阵在这里**就地重算**（带缓存）而不是读 `node.world`：`update_animations` 约定在
//! `update_world_transforms` 之前调用，此时 `node.world` 还是上一帧的，拿它解算会慢一帧。

use std::collections::HashMap;

use glam::{Mat4, Quat};

use super::*;
use crate::anim::AnimBinding;
use crate::anim_ik::{
    ground_height, is_uniform_scale, quat_from_matrix, solve_two_bone, IkChainDecl, IkDecl, IkSkip,
    IkStats, LegPose,
};

impl Scene {
    /// 逐实例按 `AnimDecl.ik` 声明求解脚部贴地。
    ///
    /// 只在 `update_animations` 尾部调用（私有）：IK 是运行期求值产物，不进哈希、不进落盘。
    pub(crate) fn apply_foot_ik(&mut self) {
        if self.animations.is_empty() {
            return;
        }
        // 判据④：一个声明的实例都没有时，本阶段在这一次扫描后就结束。
        if !self.animations.iter().any(|a| a.ik.enabled()) {
            return;
        }
        // 拆字段借用：声明在 `animations`、姿态在 `nodes`、地表在 `terrain`，三者无别名
        let Scene {
            animations,
            nodes,
            name_index,
            terrain,
            ..
        } = self;
        let mut cache: HashMap<NodeId, Mat4> = HashMap::new();
        // (节点, 新局部旋转)：解算阶段只读 `nodes`，写回统一放在最后，避免边解边改
        let mut writes: Vec<(NodeId, Quat)> = Vec::new();

        for inst in animations.iter_mut() {
            if !inst.ik.begin_frame() {
                continue;
            }
            // 声明克隆一份：下面既要读声明又要改计数，拆不开借用
            let Some(decl) = inst.ik.decl().cloned() else {
                continue;
            };
            // 本帧被轨道驱动的关节：这些节点的当前旋转来自动画采样，是权威值，
            // 不能拿上一帧的快照去覆盖（否则会把本帧动画抹掉）
            let driven: Vec<NodeId> = inst.bindings.iter().map(|b| b.node).collect();
            for (index, chain) in decl.chains.iter().enumerate() {
                let weight = chain.effective_weight();
                // IK 是后处理：写回会污染节点姿态。没有轨道驱动的关节，当前旋转就是
                // 上一帧 IK 的输出，解算前必须先还原成「IK 之前」的姿态，否则输入 =
                // 输出、腿会被逐帧往外拽（实测 600 帧漂 0.15m）。
                if let Some((r_hip, r_hip_rot, r_knee, r_knee_rot)) = inst.ik.rest(index) {
                    if !driven.contains(&r_hip) {
                        if let Some(node) = nodes.get_mut(&r_hip) {
                            node.transform.rotation = r_hip_rot;
                        }
                        cache.remove(&r_hip);
                    }
                    if !driven.contains(&r_knee) {
                        if let Some(node) = nodes.get_mut(&r_knee) {
                            node.transform.rotation = r_knee_rot;
                        }
                        cache.remove(&r_knee);
                    }
                }
                inst.ik.set_rest(index, None);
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
                // 判据⑤：没有地形 / 点不落在任何地表块内 → 跳过并计数
                let Some(ground) = ground_height(terrain, foot.x, foot.z) else {
                    inst.ik.record_skip(IkSkip::NoTerrain);
                    continue;
                };
                let target = glam::Vec3::new(foot.x, ground + chain.ground_offset, foot.z);
                let pose = LegPose {
                    hip: hip_world.w_axis.truncate(),
                    knee: knee_world.w_axis.truncate(),
                    foot,
                    hip_rotation: quat_from_matrix(hip_world),
                    knee_rotation: quat_from_matrix(knee_world),
                    hip_parent_rotation: parent_rotation(nodes, &mut cache, hip_id),
                };
                let Some(solution) = solve_two_bone(&pose, target) else {
                    inst.ik.record_skip(IkSkip::Degenerate);
                    continue;
                };
                inst.ik
                    .record_solved(solution.clamped, solution.reach, solution.error);

                let (Some(hip_node), Some(knee_node)) = (nodes.get(&hip_id), nodes.get(&knee_id))
                else {
                    continue;
                };
                // 记下解算前的局部旋转，供下一帧还原（判据②要的是「脚跟着实体走」，
                // 不还原就会自己往一侧飘）
                let (hip_rest, knee_rest) =
                    (hip_node.transform.rotation, knee_node.transform.rotation);
                let hip_local = blend_rotation(
                    hip_node.transform.rotation,
                    solution.hip_local_rotation,
                    weight,
                );
                let knee_local = blend_rotation(
                    knee_node.transform.rotation,
                    solution.knee_local_rotation,
                    weight,
                );
                // 判据③：非有限值绝不写回（混合权重与上层数据都可能带进 NaN）
                if !hip_local.is_finite() || !knee_local.is_finite() {
                    inst.ik.record_rejected();
                    continue;
                }
                writes.push((hip_id, hip_local));
                writes.push((knee_id, knee_local));
                inst.ik
                    .set_rest(index, Some((hip_id, hip_rest, knee_id, knee_rest)));
            }
        }

        for (id, rotation) in writes {
            if let Some(node) = nodes.get_mut(&id) {
                node.transform.rotation = rotation;
            }
        }
    }
}

/// 按权重在旧局部旋转上混合目标旋转：`0` 原样返回（逐位不变），`1` 直接取目标。
fn blend_rotation(current: Quat, want: Quat, weight: f32) -> Quat {
    // 显式判 NaN：`weight` 来自资产，脏数据时宁可保留原姿态也不写进 NaN（判据③）
    if weight.is_nan() || weight <= 0.0 {
        return current;
    }
    if weight >= 1.0 {
        want.normalize()
    } else {
        current.slerp(want, weight).normalize()
    }
}

/// 脚本面（M2 F05）：IK 声明与诊断计数的读写入口。
///
/// 四条方法只碰 `AnimInstance.ik` 这条运行期状态，**不解算、不改姿态**：声明是「下
/// 一帧按什么解」的输入，计数是「上一帧解得怎样」的输出，几何仍全在
/// [`Scene::apply_foot_ik`] 里做。实例名不存在时读返回 `None`、写返回 `false`，
/// 脚本据此就能判断该不该先建模。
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
    /// 「同一条链」的判定用髋 / 膝 / 脚三路径（大小写不敏感，与解算期
    /// [`resolve_node`] 的匹配口径一致）：命中则原位替换，否则追加到声明末尾——保声明
    /// 序即保解算序，重复调用不会让同一条腿越堆越多。写入后链表非空即视为启用，
    /// 下一帧 `apply_foot_ik` 生效。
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
    /// 在「关掉 IK」之后对账。
    pub fn anim_ik_clear(&mut self, instance: &str) -> bool {
        let Some(inst) = self.anim_instance_mut(instance) else {
            return false;
        };
        inst.ik.set_decl(None);
        true
    }

    /// 读某实例的 IK 计数快照；实例不存在返回 `None`（未跑过 IK 的实例返回全零）。
    pub fn anim_ik_stats(&self, instance: &str) -> Option<IkStats> {
        Some(self.anim_instance(instance)?.ik.stats())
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
