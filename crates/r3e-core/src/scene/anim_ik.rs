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
    foot_align_rotation, foot_flat_local, ground_height, ground_normal, is_uniform_scale,
    quat_from_matrix, sole_thickness, solve_two_bone, ChainRest, IkChainDecl, IkDecl, IkSkip,
    IkStats, LegPose, DEFAULT_IK_GROUND_OFFSET, IK_FOOT_AIRBORNE_EPS,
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
            skins,
            ..
        } = self;
        let mut cache: HashMap<NodeId, Mat4> = HashMap::new();
        // 脚掌厚度按脚踝节点缓存（同一条腿链每帧只量一次），绑定姿态高度表惰性建
        let mut sole_cache: HashMap<NodeId, f32> = HashMap::new();
        let mut rest_heights_cache: Option<HashMap<NodeId, f32>> = None;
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
                if let Some(rest) = inst.ik.rest(index) {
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
                // F10：踝目标高度不能只按 `h·n.y` 折减。F09 的脚掌厚度是在**绑定姿态**
                // 量到的竖直距离，而坡上最低的鞋底顶点并不在踝正下方：它沿坡向上偏几厘米，
                // 脚下地表比踝处更高；折减厚度会让这点扎进坡里。TwinSword 四段坡实测
                // （`sole_slope.r3e.json` + `probe.rhai`）：折减档埋深 0.001/0.009/0.051/0.100 m，
                // 按 `h/n.y` 抬高后 0.000/0.000/0.000/0.047 m。平地 `n.y = 1`，与 F09 逐位一致；
                // `n.y` 封底 0.5（最大 2×）防止陡坡/脏法线把踝抬到离谱高度。
                let normal = ground_normal(terrain, foot.x, foot.z);
                let lift = normal.map_or(1.0, |n| 1.0 / n.y.max(0.5));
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
                let target =
                    glam::Vec3::new(foot.x, ground + sole * lift + chain.ground_offset, foot.z);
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
                inst.ik.set_sole(index, sole);

                let (Some(hip_node), Some(knee_node), Some(foot_node)) =
                    (nodes.get(&hip_id), nodes.get(&knee_id), nodes.get(&foot_id))
                else {
                    continue;
                };
                // 记下解算前的局部旋转，供下一帧还原（判据②要的是「脚跟着实体走」，
                // 不还原就会自己往一侧飘）
                let (hip_rest, knee_rest, foot_rest) = (
                    hip_node.transform.rotation,
                    knee_node.transform.rotation,
                    foot_node.transform.rotation,
                );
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
                // F10：脚掌朝向。位置由上面两骨骼解负责，朝向原本全归动画——坡上脚掌
                // 保持水平就必然把脚跟/脚尖插进坡里，蹬地相动画本身的前倾还会再叠一层。
                // 接地时把鞋底摆成与地表平行（覆盖动画 pitch，不是叠加），脚踝高出目标
                // 超过余量就是在抬脚，这时扭平会更假，所以按 `contact` 在余量内软切换，
                // 避免支撑相→摆动相瞬间瞬跳。
                let contact = (1.0 - (foot.y - target.y) / IK_FOOT_AIRBORNE_EPS).clamp(0.0, 1.0);
                let foot_local = match (normal, bind_rotation(skins, foot_id)) {
                    (Some(n), Some(bind)) if weight * contact > 0.0 => {
                        let knee_world = pose.hip_parent_rotation * hip_local * knee_local;
                        foot_flat_local(bind, foot_align_rotation(n), knee_world)
                            .map(|want| blend_rotation(foot_rest, want, weight * contact))
                            .unwrap_or(foot_rest)
                    }
                    _ => foot_rest,
                };
                // 判据③：非有限值绝不写回（混合权重与上层数据都可能带进 NaN）
                if !hip_local.is_finite() || !knee_local.is_finite() || !foot_local.is_finite() {
                    inst.ik.record_rejected();
                    continue;
                }
                writes.push((hip_id, hip_local));
                writes.push((knee_id, knee_local));
                writes.push((foot_id, foot_local));
                inst.ik.set_rest(
                    index,
                    Some(ChainRest {
                        hip: (hip_id, hip_rest),
                        knee: (knee_id, knee_rest),
                        foot: (foot_id, foot_rest),
                    }),
                );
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
/// F10 要的是「鞋底与坡面平行」的**绝对**朝向。绑定姿态的鞋底是水平的（资产按绑定位
/// 摆脚，F09 也正是按这个位姿量竖直厚度），所以拿它当基准左乘坡面法线对齐量，得到的
/// 就是目标世界朝向；反过来在动画姿态上叠加坡面增量，会把蹬地相动画本身的前倾一起
/// 带进去，实测仍在埋。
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

    /// 读第 `index` 条腿链最近一次解算用的脚掌厚度（米）。
    ///
    /// 用于验收与 HUD：F09 起脚踝高度 = 地表 + 厚度 + 声明微调，`foot_y - ground` 不再
    /// 接近 0；想判断「脚底踩实没有」就必须拿到这条链真正用的厚度，不能假设常量。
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

/// 绑定姿态下每个关节的世界高度（`SkinBinding::rest_world` 的 `y`）。
///
/// 取 `rest_world` 而不是当前 `node.world`：后者随动画每帧变化，拿它量厚度会让目标点
/// 自己跟着抖（一帧高、一帧低），脚底反而贴不住。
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
/// 这是**回退口径**：骨骼末端停在踝/跖骨，量不到鞋底，实测（蒙皮顶点，见
/// `SkinInstance::sole_thickness`）缺失时才用它，否则脚本直接建的蒙皮也能求解。
///
/// 先找名字带脚底语义（`toe` / `ball` / `claw` / `sole`）的子孙，找不到就取**所有**子孙里的
/// 最低点——四足资产的爪底未必叫 toe，但爪子终究长在脚踝下面。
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
