//! 动作合并：把**同一个骨骼网格体**的多个动作包并进一份 AIR。
//!
//! 为什么单独成模块：合并有两套容易写错的规则，它们必须只写一遍——
//!
//! 1. **节点映射**：动作轨道里的 `node` 是数组下标，不同文件里同一个骨骼的下标
//!    很可能不一样（导出顺序、是否带辅助节点）。这里按「节点路径 → 节点名」两级
//!    映射，把源文件的轨道翻译到底模的下标空间；映射不到就丢弃并在报告里计数，
//!    绝不硬套到「下标相同的另一个节点」上——那会驱动错骨头，比不播还难查。
//! 2. **命名**：单动作动作包始终用文件名当动作名（`TwinSword_Idle.FBX` →
//!    `TwinSword_Idle`），不用 `Unreal Take` 这类通用 take；多动作文件保留有意义
//!    的 clip 名。两个文件重名时自动追加 ` (2)`、` (3)`，绝不覆盖已有名字。
//!
//! 合并只动 `animations`：几何、材质、贴图、蒙皮都以底模为准。动作包的来源可以是
//! FBX / GLB / VRM，也可以是本工具导出的 `.air.bin` / `.air.json`（读回后同样是
//! `AirDoc`，合并逻辑不需要知道它从哪来）。

use std::collections::HashMap;

use crate::air::{AirAnimation, AirDoc};

/// 一次合并的结果。`dropped_tracks` 是「源里有、但底模找不到对应节点」的轨道数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// 成功并入的动作包数。
    pub added_clips: usize,
    /// 因为重名被改名的动作包数。
    pub renamed_clips: usize,
    /// 因为底模没有对应节点而丢弃的轨道数。
    pub dropped_tracks: usize,
    /// 轨道全部被丢弃、因而没有并入的动作包数。
    pub empty_clips: usize,
}

impl MergeReport {
    /// 回包 / 状态条用的一句话。
    pub fn summary(&self) -> String {
        let mut text = format!("并入 {} 条动作", self.added_clips);
        if self.renamed_clips > 0 {
            text.push_str(&format!("，{} 条重名已改名", self.renamed_clips));
        }
        if self.dropped_tracks > 0 {
            text.push_str(&format!(
                "，{} 条轨道在底模里找不到对应骨骼已跳过",
                self.dropped_tracks
            ));
        }
        if self.empty_clips > 0 {
            text.push_str(&format!("，{} 条动作整条无法映射被丢弃", self.empty_clips));
        }
        text
    }
}

/// 把 `source` 的动作包并进 `base`。
///
/// 调用方负责两件事：`base` 是骨骼网格体（有网格），`source` 是同一套骨架的动作
/// 文件。这里只做映射、改名与追加，不碰几何/材质/贴图。
pub fn merge_into(base: &mut AirDoc, source: &AirDoc, label: &str) -> Result<MergeReport, String> {
    if base.meshes.is_empty() {
        return Err(format!(
            "底模 `{}` 没有网格：请把骨骼网格体作为底模，动作文件作为来源",
            if base.source.path.is_empty() {
                "<未知>"
            } else {
                &base.source.path
            }
        ));
    }
    if source.animations.is_empty() {
        return Err(format!("`{label}` 里没有任何动作包"));
    }

    let mapping = node_mapping(base, source);
    let matched = mapping.iter().filter(|slot| slot.is_some()).count();
    if matched == 0 {
        return Err(format!(
            "`{label}` 与底模没有同名节点：两边不是同一套骨架（底模 {} 个节点，来源 {} 个）",
            base.nodes.len(),
            source.nodes.len()
        ));
    }

    // 两边的绑定世界矩阵：位移增量要从源父空间搬到目标父空间（含根节点的轴向/单位缩放）。
    let source_world = rest_world(&source.nodes);
    let base_world = rest_world(&base.nodes);
    let src_rest_rot: Vec<glam::Mat3> = source_world.iter().map(|m| world_rot(*m)).collect();
    let base_rest_rot: Vec<glam::Mat3> = base_world.iter().map(|m| world_rot(*m)).collect();
    let src_rest_dir = rest_dirs(&source.nodes, &source_world);
    let base_rest_dir = rest_dirs(&base.nodes, &base_world);
    let mut source_of_base: HashMap<u32, u32> = HashMap::new();
    for (src_idx, base_idx) in mapping.iter().enumerate() {
        if let Some(base_idx) = *base_idx {
            source_of_base.insert(base_idx, src_idx as u32);
        }
    }
    // 手骨只做「静止指向对齐」：不同骨架的手腕轴向约定差别很大（Tifa 与 UE 人偶差 100°+），
    // 但手掌静止时的自然朝向（腕→中指根）是可比的方向。只对齐手腕方向、不做全轴对齐，
    // 不会把 Tifa 的手掌扭转 100°。
    let mut hand_align: HashMap<u32, glam::Mat3> = HashMap::new();
    for (&base_idx, &src_idx) in &source_of_base {
        let name = base.nodes[base_idx as usize].name.as_str();
        if name == "hand_r" || name == "hand_l" {
            let from = base_rest_dir[base_idx as usize];
            let to = src_rest_dir[src_idx as usize];
            let q = glam::Quat::from_rotation_arc(from, to);
            hand_align.insert(base_idx, glam::Mat3::from_quat(q));
        }
    }

    let mut report = MergeReport::default();
    let mut taken: Vec<String> = base
        .animations
        .iter()
        .map(|clip| clip.name.clone())
        .collect();

    for clip in &source.animations {
        let mut src_rot_tracks: HashMap<u32, &crate::air::AirTrack> = HashMap::new();
        for track in &clip.tracks {
            if track.property == "rotation" {
                src_rot_tracks.entry(track.node).or_insert(track);
            }
        }
        let has_weapon_ik = clip.tracks.iter().any(|track| {
            mapping
                .get(track.node as usize)
                .copied()
                .flatten()
                .is_some_and(|node| {
                    matches!(
                        base.nodes[node as usize].name.as_str(),
                        "ik_hand_gun" | "ik_hand_r" | "ik_hand_l"
                    )
                })
        });
        let mut tracks: Vec<crate::air::AirTrack> = Vec::with_capacity(clip.tracks.len());
        let mut base_rot_tracks: HashMap<u32, usize> = HashMap::new();
        for track in &clip.tracks {
            match mapping.get(track.node as usize).copied().flatten() {
                Some(node) => {
                    let mut moved = track.clone();
                    moved.node = node;
                    if let (Some(source_node), Some(base_node)) = (
                        source.nodes.get(track.node as usize),
                        base.nodes.get(node as usize),
                    ) {
                        // 源父空间 → 目标父空间的换算矩阵（含缩放与根轴向）。
                        let src_parent = parent_world(source_node, &source_world);
                        let dst_parent = parent_world(base_node, &base_world);
                        let to_target = dst_parent.inverse() * src_parent;
                        // 带武器 IK 链的动作：骨盆必须跟武器同一基准（源轨迹绝对值），
                        // 否则女基座骨盆 rest 比源高 11cm 时会走首帧锚定，身体与武器错开。
                        let force_absolute = has_weapon_ik && base_node.name == "pelvis";
                        retarget_track(
                            &mut moved,
                            source_node,
                            base_node,
                            to_target,
                            force_absolute,
                        );
                        if moved.property == "rotation" {
                            base_rot_tracks.insert(node, tracks.len());
                        }
                    }
                    tracks.push(moved);
                }
                None => report.dropped_tracks += 1,
            }
        }
        if tracks.is_empty() {
            report.empty_clips += 1;
            continue;
        }
        retarget_rotations_world(
            &mut tracks,
            &base.nodes,
            &base_rest_rot,
            &source.nodes,
            &src_rest_rot,
            &src_rot_tracks,
            &source_of_base,
            &base_rot_tracks,
            &hand_align,
        );
        let (name, renamed) = crate::util::unique_action_name(
            &crate::util::action_display_name(&clip.name, label, source.animations.len()),
            &taken,
        );
        if renamed {
            report.renamed_clips += 1;
        }
        taken.push(name.clone());
        base.animations.push(AirAnimation {
            name,
            duration: clip.duration,
            tracks,
            notifies: clip.notifies.clone(),
            root_motion: None,
        });
        report.added_clips += 1;
    }

    if report.added_clips == 0 {
        return Err(format!(
            "`{label}` 的动作包没有任何一条轨道能映射到底模骨骼（共 {} 条轨道被跳过）",
            report.dropped_tracks
        ));
    }
    base.stats.animation_count = base.animations.len() as u32;
    // 合并后的文档要经导出链路再校验一次（时间轴、节点下标……），这里只更新计数；
    // 调 `finalize` 会把底模已有的 issues 再追加一遍。
    Ok(report)
}

/// 源节点下标 → 底模节点下标。
///
/// 两级匹配：先按**路径**（`Root/Hips/Spine`，跨文件唯一）；路径对不上时再按**名字**
/// （尺寸相同的名字 → 直接命中）。重名时（glTF 常把骨架对象和根骨都叫 `root`，路径
/// 分别是 `root` 与 `root/root`，而 FBX 来源只写 `node0/root`）只认**蒙皮关节**里
/// 的那个：骨架对象没有权重、动它会把整个网格当刚体拖走，不能作为动作轨道的落点。
/// 同名的蒙皮关节也超过一个时不猜，直接留空（对应轨道计入 dropped）。
fn node_mapping(base: &AirDoc, source: &AirDoc) -> Vec<Option<u32>> {
    let mut by_path: HashMap<&str, u32> = HashMap::with_capacity(base.nodes.len());
    let mut by_name: HashMap<&str, Vec<u32>> = HashMap::with_capacity(base.nodes.len());
    let joint_nodes: std::collections::HashSet<u32> = base
        .skins
        .iter()
        .flat_map(|skin| skin.joints.iter().copied())
        .collect();
    // 轨道的 `node` 指向**数组下标**（AIR 的约定），所以映射值用 enumerate 的下标，
    // 不用节点自带的 `index` 字段——手改过的文件里两者可能不一致。
    for (position, node) in base.nodes.iter().enumerate() {
        if !node.path.is_empty() {
            by_path.insert(node.path.as_str(), position as u32);
        }
        if !node.name.is_empty() {
            by_name
                .entry(node.name.as_str())
                .or_default()
                .push(position as u32);
        }
    }
    source
        .nodes
        .iter()
        .map(|node| {
            if !node.path.is_empty() {
                if let Some(index) = by_path.get(node.path.as_str()) {
                    return Some(*index);
                }
            }
            let indices = by_name.get(node.name.as_str())?;
            if indices.len() == 1 {
                return Some(indices[0]);
            }
            let joints: Vec<u32> = indices
                .iter()
                .copied()
                .filter(|index| joint_nodes.contains(index))
                .collect();
            if joints.len() == 1 {
                Some(joints[0])
            } else {
                None
            }
        })
        .collect()
}

/// 把一条轨道从源骨架的局部空间换算到底模骨架的局部空间。
///
/// 直接拷贝局部变换只在「两边绑定姿态完全一致」时成立；实战里同一个 UE Mannequin
/// 骨架也可能有 T-pose / A-pose、不同骨长、不同绑定位移，甚至整套 rest 局部轴都不同
/// （女基座 Tifa 的骨盆/脊柱/手臂 rest 朝向与 UE 人偶差 50~150°）。规则：
///
/// - 旋转：交给 [`retarget_rotations_world`]，按世界空间增量重定向（本函数不处理）；
/// - 位移：绑定 rest 在父空间等价（只是厘米/米、轴向不同）时整条换算（保留蹲姿/挥剑的
///   非中性首帧）；带武器 IK 链时骨盆也强制走绝对值，跟武器同一基准（否则女基座骨盆
///   rest 比源高 11cm 会被首帧锚定到自身高度，身体与武器整体错开 ~26cm）；其它骨长/
///   绑定位置真的不同的骨骼仍首帧锚定 `t' = t_base + (t - t_first)`；
/// - 缩放：按 `base_scale / src_scale` 的比例缩放。
///
/// 两边绑定姿态相同时，上面三式分别退化为 `q`、`t`、`s`，与直接拷贝一致。
fn retarget_track(
    track: &mut crate::air::AirTrack,
    src: &crate::air::AirNode,
    base: &crate::air::AirNode,
    to_target: glam::Mat4,
    force_absolute_translation: bool,
) {
    match track.property.as_str() {
        // 旋转在世界空间统一重算（见 retarget_rotations_world）：只按局部 rest 做
        // `base_rest · (src_rest⁻¹ · q)` 要求两副骨架的局部轴同向；女基座的骨盆/脊柱/手臂
        // rest 朝向与 UE 人偶差 50~150°，局部增量会把手臂甩到离武器 1m 外。
        "rotation" => {}
        "translation" => {
            // 同基准的局部位移已经是目标空间的绝对值。首帧可能是蹲姿、挥剑等，
            // 分别归零会破坏躯干与独立 IK 链的相对位置。容忍 FBX 导出舍入误差。
            let rest = glam::Vec3::from_array(src.position);
            let base_rest = glam::Vec3::from_array(base.position);
            if rest.abs_diff_eq(base_rest, 1e-5 * rest.length().max(1.0))
                && glam::Mat3::from_mat4(to_target).abs_diff_eq(glam::Mat3::IDENTITY, 1e-4)
            {
                return;
            }
            // 绑定 rest 在父空间里等价、只是单位/轴向不同（FBX 厘米 ×0.01 → glTF 米）：
            // 整条位移按父空间换算即可。这里不能做首帧锚定——UE 挥剑/蹲姿首帧的
            // `ik_hand_gun`、`pelvis` 本身就偏离 rest 几十厘米，锚到 rest 会把武器轨迹
            // 和重心整体挪走（武器悬空、人浮在半空），而参考 FBX 底模走的是上面
            // 直接拷贝的分支。
            let mapped_rest = to_target.transform_point3(rest);
            if mapped_rest.distance(base_rest) <= 0.01 * mapped_rest.length().max(1.0) {
                for value in &mut track.values {
                    let moved =
                        to_target.transform_point3(glam::Vec3::new(value[0], value[1], value[2]));
                    *value = [moved.x, moved.y, moved.z, value[3]];
                }
                return;
            }
            if force_absolute_translation {
                for value in &mut track.values {
                    let moved =
                        to_target.transform_point3(glam::Vec3::new(value[0], value[1], value[2]));
                    *value = [moved.x, moved.y, moved.z, value[3]];
                }
                return;
            }
            // 骨长/绑定位置真的不同（T-pose vs A-pose、场景偏移）：沿用首帧锚定，
            // 只搬运动增量并换算父空间轴向和单位，骨骼长度取底模 rest。
            let anchor = track
                .values
                .first()
                .map(|value| glam::Vec3::new(value[0], value[1], value[2]))
                .unwrap_or(rest);
            for value in &mut track.values {
                let delta = glam::Vec3::new(value[0], value[1], value[2]) - anchor;
                let moved = base_rest + to_target.transform_vector3(delta);
                *value = [moved.x, moved.y, moved.z, value[3]];
            }
        }
        "scale" => {
            let ratio = [
                safe_ratio(base.scale[0], src.scale[0]),
                safe_ratio(base.scale[1], src.scale[1]),
                safe_ratio(base.scale[2], src.scale[2]),
            ];
            for value in &mut track.values {
                value[0] *= ratio[0];
                value[1] *= ratio[1];
                value[2] *= ratio[2];
            }
        }
        _ => {}
    }
}

/// 每个节点的**绑定姿态世界矩阵**（父链 TRS 累乘）。
fn rest_world(nodes: &[crate::air::AirNode]) -> Vec<glam::Mat4> {
    fn solve(
        index: usize,
        nodes: &[crate::air::AirNode],
        cache: &mut Vec<Option<glam::Mat4>>,
    ) -> glam::Mat4 {
        if let Some(matrix) = cache[index] {
            return matrix;
        }
        let node = &nodes[index];
        let local = glam::Mat4::from_scale_rotation_translation(
            glam::Vec3::from_array(node.scale),
            glam::Quat::from_xyzw(
                node.rotation[0],
                node.rotation[1],
                node.rotation[2],
                node.rotation[3],
            )
            .normalize(),
            glam::Vec3::from_array(node.position),
        );
        let world = match node.parent {
            Some(parent) if (parent as usize) < nodes.len() => {
                solve(parent as usize, nodes, cache) * local
            }
            _ => local,
        };
        cache[index] = Some(world);
        world
    }
    let mut cache = vec![None; nodes.len()];
    (0..nodes.len())
        .map(|index| solve(index, nodes, &mut cache))
        .collect()
}

fn parent_world(node: &crate::air::AirNode, worlds: &[glam::Mat4]) -> glam::Mat4 {
    node.parent
        .and_then(|parent| worlds.get(parent as usize).copied())
        .unwrap_or(glam::Mat4::IDENTITY)
}

/// 从世界矩阵里抽出归一化的旋转部分（去掉厘米/米缩放）。
fn world_rot(matrix: glam::Mat4) -> glam::Mat3 {
    let mut cols = [glam::Vec3::X; 3];
    for (axis, col) in cols.iter_mut().enumerate() {
        let v = matrix.col(axis).truncate();
        *col = v.normalize_or_zero();
    }
    glam::Mat3::from_cols(cols[0], cols[1], cols[2])
}

fn quat_mat3(q: [f32; 4]) -> glam::Mat3 {
    let q = normalize_quat(q);
    glam::Mat3::from_quat(glam::Quat::from_xyzw(q[0], q[1], q[2], q[3]))
}

fn mat3_quat(m: glam::Mat3) -> [f32; 4] {
    let q = glam::Quat::from_mat3(&m).normalize();
    [q.x, q.y, q.z, q.w]
}

/// 静止时骨骼的指向：取最长的子骨方向；没有子骨时退回父→本骨方向。
/// 只给手腕方向对齐用，避免不同骨架局部轴约定（UE 的 X 向手指 vs 其它骨架的 Y 向）干扰。
fn rest_dirs(nodes: &[crate::air::AirNode], worlds: &[glam::Mat4]) -> Vec<glam::Vec3> {
    let n = nodes.len();
    let mut best: Vec<Option<usize>> = vec![None; n];
    let mut best_len = vec![0.0f32; n];
    for child in 0..n {
        if let Some(parent) = nodes[child].parent {
            let parent = parent as usize;
            if parent < n {
                let len =
                    (worlds[child].w_axis.truncate() - worlds[parent].w_axis.truncate()).length();
                if len > best_len[parent] {
                    best_len[parent] = len;
                    best[parent] = Some(child);
                }
            }
        }
    }
    (0..n)
        .map(|i| {
            let here = worlds[i].w_axis.truncate();
            if let Some(child) = best[i] {
                if best_len[i] > 1e-5 {
                    return (worlds[child].w_axis.truncate() - here)
                        .try_normalize()
                        .unwrap_or(glam::Vec3::Y);
                }
            }
            if let Some(parent) = nodes[i].parent {
                let parent = parent as usize;
                if parent < n {
                    if let Some(dir) = (here - worlds[parent].w_axis.truncate()).try_normalize() {
                        return dir;
                    }
                }
            }
            glam::Vec3::Y
        })
        .collect()
}

fn source_anim_world_rot(
    index: usize,
    time: f32,
    nodes: &[crate::air::AirNode],
    rot_tracks: &HashMap<u32, &crate::air::AirTrack>,
) -> glam::Mat3 {
    let node = &nodes[index];
    let local_q = rot_tracks
        .get(&(index as u32))
        .and_then(|track| track.sample_at(time))
        .unwrap_or(node.rotation);
    let local = quat_mat3(local_q);
    match node.parent {
        Some(parent) if (parent as usize) < nodes.len() => {
            source_anim_world_rot(parent as usize, time, nodes, rot_tracks) * local
        }
        _ => local,
    }
}

fn base_parent_world_rot(
    parent: Option<u32>,
    time: f32,
    nodes: &[crate::air::AirNode],
    rot_tracks: &HashMap<u32, usize>,
    tracks: &[crate::air::AirTrack],
) -> glam::Mat3 {
    let Some(parent) = parent else {
        return glam::Mat3::IDENTITY;
    };
    let index = parent as usize;
    if index >= nodes.len() {
        return glam::Mat3::IDENTITY;
    }
    let local_q = rot_tracks
        .get(&parent)
        .and_then(|&track| tracks[track].sample_at(time))
        .unwrap_or(nodes[index].rotation);
    let local = quat_mat3(local_q);
    base_parent_world_rot(nodes[index].parent, time, nodes, rot_tracks, tracks) * local
}

fn node_depth(index: usize, nodes: &[crate::air::AirNode]) -> usize {
    let mut depth = 0;
    let mut cur = nodes[index].parent;
    while let Some(parent) = cur {
        let next = nodes.get(parent as usize).and_then(|n| n.parent);
        if next == Some(parent) {
            break;
        }
        depth += 1;
        cur = next;
        if depth > nodes.len() {
            break;
        }
    }
    depth
}

/// 世界空间旋转重定向：对每根映射后的骨骼，
/// `目标世界旋转 = (源动画世界旋转 · 源 rest 世界旋转⁻¹) · 手骨对齐 · 底模 rest 世界旋转`。
/// 等价于把源骨骼的**世界旋转增量**原样套到底模 rest 姿态上：不受两边局部轴约定影响
/// （女基座骨盆 49°、手臂 110~150° 的 rest 朝向差不再放大成 1m 的甩手）。
/// 手骨额外用静止指向做最短弧对齐，抵消 Tifa / 男性手与 UE 人偶掌向的差异。
#[allow(clippy::too_many_arguments)]
fn retarget_rotations_world(
    tracks: &mut [crate::air::AirTrack],
    base_nodes: &[crate::air::AirNode],
    base_rest_rot: &[glam::Mat3],
    source_nodes: &[crate::air::AirNode],
    src_rest_rot: &[glam::Mat3],
    src_rot_tracks: &HashMap<u32, &crate::air::AirTrack>,
    source_of_base: &HashMap<u32, u32>,
    base_rot_tracks: &HashMap<u32, usize>,
    hand_align: &HashMap<u32, glam::Mat3>,
) {
    let mut order: Vec<u32> = base_rot_tracks.keys().copied().collect();
    order.sort_by_key(|&node| node_depth(node as usize, base_nodes));
    for base_node in order {
        let Some(&src_node) = source_of_base.get(&base_node) else {
            continue;
        };
        let Some(&track_index) = base_rot_tracks.get(&base_node) else {
            continue;
        };
        let src_node = src_node as usize;
        if src_node >= source_nodes.len() || base_node as usize >= base_nodes.len() {
            continue;
        }
        let align = hand_align
            .get(&base_node)
            .copied()
            .unwrap_or(glam::Mat3::IDENTITY);
        let times = tracks[track_index].times.clone();
        let mut values = Vec::with_capacity(times.len());
        for &time in &times {
            let src_world = source_anim_world_rot(src_node, time, source_nodes, src_rot_tracks);
            let delta = src_world * src_rest_rot[src_node].transpose();
            let desired = delta * align * base_rest_rot[base_node as usize];
            let parent = base_parent_world_rot(
                base_nodes[base_node as usize].parent,
                time,
                base_nodes,
                base_rot_tracks,
                tracks,
            );
            let local = parent.transpose() * desired;
            values.push(mat3_quat(local));
        }
        tracks[track_index].values = values;
    }
}

fn safe_ratio(base: f32, src: f32) -> f32 {
    if src.is_finite() && src.abs() > 1e-6 && base.is_finite() && base.abs() > 1e-6 {
        base / src
    } else {
        1.0
    }
}

fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-8 && len.is_finite() {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::air::{AirMesh, AirNode, AirTrack, INTERPOLATION_LINEAR};

    fn node(index: u32, name: &str, path: &str) -> AirNode {
        AirNode {
            index,
            name: name.to_string(),
            path: path.to_string(),
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            ..Default::default()
        }
    }

    #[test]
    #[ignore = "requires local greatsword FBX assets"]
    fn greatsword_grip() {
        fn load(path: &std::path::Path) -> AirDoc {
            let hint = path.to_str().unwrap();
            let mut doc = AirDoc::new("fbx", hint);
            crate::fbx::import(
                &mut doc,
                &std::fs::read(path).unwrap(),
                hint,
                true,
                false,
                &mut |_| None,
            )
            .unwrap();
            doc
        }
        let dir = std::path::Path::new("assets/Animation/greatsword");
        fn grip(doc: &AirDoc, time: f32) -> glam::Mat4 {
            let mut nodes = doc.nodes.clone();
            for t in &doc.animations.last().unwrap().tracks {
                let v = t.sample_at(time).unwrap();
                let n = &mut nodes[t.node as usize];
                match t.property.as_str() {
                    "translation" => n.position = [v[0], v[1], v[2]],
                    "scale" => n.scale = [v[0], v[1], v[2]],
                    "rotation" => n.rotation = v,
                    _ => (),
                }
            }
            let worlds = rest_world(&nodes);
            let world = |name: &str| worlds[nodes.iter().position(|n| n.name == name).unwrap()];
            world("hand_r").inverse() * world("ik_hand_r")
        }
        let mut bases =
            ["", "01", "02"].map(|s| load(&dir.join(format!("WeaponMaster_GreatSword{s}.FBX"))));
        let mut dirs = vec![dir.to_owned()];
        let mut count = 0;
        let mut worst = 0f32;
        while let Some(folder) = dirs.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.parent() != Some(dir)
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("fbx"))
                {
                    let src = load(&path);
                    let clip = &src.animations[0];
                    for base in &mut bases {
                        let report = merge_into(base, &src, "action").unwrap();
                        assert_eq!(report.dropped_tracks, 0);
                        for &time in &clip
                            .tracks
                            .iter()
                            .max_by_key(|t| t.times.len())
                            .unwrap()
                            .times
                        {
                            let delta = grip(base, time) - grip(&src, time);
                            let err = delta.w_axis.truncate().length();
                            assert!(err.is_finite(), "{path:?} at {time}");
                            worst = worst.max(err);
                            count += 1;
                        }
                        base.animations.pop();
                    }
                }
            }
        }
        println!("{count} grip comparisons, max error {worst} cm");
        assert!(count > 0 && worst < 0.1);
    }

    fn base_doc() -> AirDoc {
        let mut doc = AirDoc::new("fbx", "char.fbx");
        doc.nodes = vec![
            node(0, "Root", "Root"),
            node(1, "Hips", "Root/Hips"),
            node(2, "Spine", "Root/Hips/Spine"),
        ];
        doc.meshes.push(AirMesh {
            name: "body".to_string(),
            ..Default::default()
        });
        doc
    }

    fn clip(name: &str, node: u32) -> AirAnimation {
        AirAnimation {
            name: name.to_string(),
            duration: 1.0,
            tracks: vec![AirTrack {
                node,
                property: "rotation".to_string(),
                interpolation: INTERPOLATION_LINEAR.to_string(),
                times: vec![0.0, 1.0],
                values: vec![[0.0, 0.0, 0.0, 1.0]; 2],
                ..Default::default()
            }],
            notifies: Vec::new(),
            root_motion: None,
        }
    }

    #[test]
    fn tracks_are_remapped_by_path_even_when_order_differs() {
        let mut base = base_doc();
        // 来源节点顺序不同：Spine 在下标 0。
        let mut source = AirDoc::new("fbx", "walk.fbx");
        source.nodes = vec![
            node(0, "Spine", "Root/Hips/Spine"),
            node(1, "Root", "Root"),
            node(2, "Hips", "Root/Hips"),
        ];
        source.animations = vec![clip("walk", 0)];

        let report = merge_into(&mut base, &source, "walk.fbx").expect("应能合并");
        assert_eq!(report.added_clips, 1);
        assert_eq!(report.dropped_tracks, 0);
        assert_eq!(base.animations.len(), 1);
        assert_eq!(
            base.animations[0].tracks[0].node, 2,
            "Spine 的下标应映射成底模的 2"
        );
        assert_eq!(base.stats.animation_count, 1);
    }

    #[test]
    fn generic_take_names_fall_back_to_file_names() {
        let mut base = base_doc();
        let mut source = AirDoc::new("fbx", "TwinSword_Idle.FBX");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("Unreal Take", 1)];
        merge_into(&mut base, &source, "TwinSword_Idle.FBX").expect("应能合并");
        assert_eq!(base.animations[0].name, "TwinSword_Idle");
    }

    #[test]
    fn single_action_pack_uses_file_name_even_if_clip_named() {
        let mut base = base_doc();
        let mut source = AirDoc::new("glb", "hero.glb");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("Run", 1)];
        merge_into(&mut base, &source, "hero.glb").expect("应能合并");
        assert_eq!(base.animations[0].name, "hero");
    }

    #[test]
    fn multi_clip_file_keeps_meaningful_names() {
        let mut base = base_doc();
        let mut source = AirDoc::new("glb", "hero.glb");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("Run", 1), clip("Walk", 1)];
        merge_into(&mut base, &source, "hero.glb").expect("应能合并");
        assert_eq!(base.animations[0].name, "Run");
        assert_eq!(base.animations[1].name, "Walk");
    }

    #[test]
    fn generic_names_in_multi_clip_file_use_file_name_with_suffix() {
        let mut base = base_doc();
        let mut source = AirDoc::new("fbx", "TwinSword.FBX");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("Unreal Take", 1), clip("Unreal Take", 1)];
        merge_into(&mut base, &source, "TwinSword.FBX").expect("应能合并");
        assert_eq!(base.animations[0].name, "TwinSword");
        assert_eq!(base.animations[1].name, "TwinSword (2)");
    }

    #[test]
    fn retarget_preserves_rest_when_animation_is_neutral() {
        // 源绑定姿态单位旋转、底模绑定姿态是绕 Y 的 90°：中性动画落到目标后应等于
        // 底模的绑定姿态，而不是把底模掰回单位旋转。
        let mut base = base_doc();
        let mut source = AirDoc::new("fbx", "a.fbx");
        source.nodes = vec![node(0, "Hips", "Root/Hips")];
        base.nodes[1].rotation = [
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        let mut clip = clip("walk", 0);
        // 源里的 Hips 是 base 的下标 1，轨道改指向源的下标 0
        clip.tracks[0].values = vec![[0.0, 0.0, 0.0, 1.0]; 2];
        source.animations = vec![clip];

        merge_into(&mut base, &source, "a.fbx").expect("应能合并");
        let value = base.animations[0].tracks[0].values[0];
        let expected = base.nodes[1].rotation;
        for axis in 0..4 {
            assert!(
                (value[axis] - expected[axis]).abs() < 1e-4,
                "分量 {axis}: {:?} vs {:?}",
                value,
                expected
            );
        }
    }

    #[test]
    fn matching_rest_preserves_non_neutral_first_translation() {
        let mut base = base_doc();
        base.nodes[1].position = [0.0, 96.75, 0.0];
        let mut source = AirDoc::new("fbx", "attack.fbx");
        source.nodes = base.nodes.clone();
        let mut attack = clip("attack", 1);
        attack.tracks[0].property = "translation".into();
        attack.tracks[0].values = vec![[0.0, 82.2, 0.0, 0.0], [0.0, 85.0, 0.0, 0.0]];
        source.animations.push(attack);
        merge_into(&mut base, &source, "attack.fbx").unwrap();
        assert_eq!(
            base.animations[0].tracks[0].values,
            source.animations[0].tracks[0].values
        );
    }

    #[test]
    fn rotation_is_retargeted_in_world_space_when_rest_frames_differ() {
        // 底模 Hips 的局部 rest 轴绕 Y 转了 90°，源是单位轴。源绕世界 Z 转 90° 后，
        // 底模 Hips 的世界旋转应是「同一世界增量 × 底模 rest」，而不是把源局部增量
        // 直接套到底模局部轴上（旧公式会让女基座手臂甩到离武器 1m 外）。
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let mut base = base_doc();
        base.nodes[1].parent = Some(0);
        base.nodes[1].position = [0.0, 1.2, 0.0];
        base.nodes[1].rotation = [0.0, s, 0.0, s]; // Ry(90°)
        let mut source = AirDoc::new("fbx", "a.fbx");
        source.nodes = vec![node(0, "Root", "Root"), node(1, "Hips", "Root/Hips")];
        source.nodes[1].parent = Some(0);
        source.nodes[1].position = [0.0, 0.2, 0.0];
        let mut walk = clip("walk", 1);
        // Rz(90°)，两帧相同
        walk.tracks[0].values = vec![[0.0, 0.0, s, s]; 2];
        source.animations = vec![walk];

        merge_into(&mut base, &source, "a.fbx").expect("应能合并");
        let value = base.animations[0].tracks[0].values[0];
        let expected = quat_mul([0.0, 0.0, s, s], [0.0, s, 0.0, s]); // Rz(90°) · Ry(90°)
        let dot = (value[0] * expected[0]
            + value[1] * expected[1]
            + value[2] * expected[2]
            + value[3] * expected[3])
            .abs();
        assert!(
            dot > 1.0 - 1e-4,
            "世界增量应叠在底模 rest 上：{:?} vs {:?}",
            value,
            expected
        );
    }

    #[test]
    fn weapon_clip_keeps_pelvis_on_source_baseline() {
        // 带武器 IK 链（ik_hand_r）的动作里，骨盆若按首帧锚定会把身体留在底模 rest
        // 高度，而武器 IK 链按源轨迹走，人物与武器会整体错开（女基座差 ~26cm）。
        let mut base = base_doc();
        base.nodes.push(node(3, "ik_hand_r", "Root/ik_hand_r"));
        base.nodes[3].parent = Some(0);
        base.nodes[1].parent = Some(0);
        base.nodes[1].name = "pelvis".to_string();
        base.nodes[1].path = "Root/pelvis".to_string();
        base.nodes[1].position = [0.0, 1.2, 0.0];
        let mut source = AirDoc::new("fbx", "attack.fbx");
        source.nodes = vec![
            node(0, "Root", "Root"),
            node(1, "pelvis", "Root/pelvis"),
            node(2, "ik_hand_r", "Root/ik_hand_r"),
        ];
        source.nodes[1].parent = Some(0);
        source.nodes[2].parent = Some(0);
        source.nodes[1].position = [0.0, 0.2, 0.0];
        let mut attack = clip("attack", 2);
        attack.tracks.push(AirTrack {
            node: 1,
            property: "translation".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: vec![0.0, 1.0],
            values: vec![[0.0, 0.3, 0.0, 1.0], [0.0, 0.5, 0.0, 1.0]],
            ..Default::default()
        });
        source.animations = vec![attack];

        merge_into(&mut base, &source, "attack.fbx").expect("应能合并");
        let pelvis = base.animations[0]
            .tracks
            .iter()
            .find(|track| track.property == "translation")
            .expect("应有骨盆位移轨道");
        assert!(
            (pelvis.values[0][1] - 0.3).abs() < 1e-4,
            "{:?}",
            pelvis.values
        );
        assert!(
            (pelvis.values[1][1] - 0.5).abs() < 1e-4,
            "{:?}",
            pelvis.values
        );

        // 不带武器 IK 链的普通动作仍走首帧锚定，保留「骨长/绑定位置不同」的旧语义。
        source.animations[0]
            .tracks
            .retain(|track| track.property == "translation");
        let mut plain_base = base_doc();
        plain_base.nodes[1].parent = Some(0);
        plain_base.nodes[1].name = "pelvis".to_string();
        plain_base.nodes[1].path = "Root/pelvis".to_string();
        plain_base.nodes[1].position = [0.0, 1.2, 0.0];
        merge_into(&mut plain_base, &source, "walk.fbx").expect("应能合并");
        let plain = &plain_base.animations[0].tracks[0].values;
        assert!((plain[0][1] - 1.2).abs() < 1e-4, "{:?}", plain);
        assert!((plain[1][1] - 1.4).abs() < 1e-4, "{:?}", plain);
    }

    #[test]
    fn retarget_offsets_translation_to_base_rest() {
        let mut base = base_doc();
        base.nodes[1].position = [0.0, 1.2, 0.0];
        let mut source = AirDoc::new("fbx", "a.fbx");
        source.nodes = vec![node(0, "Hips", "Root/Hips")];
        source.nodes[0].position = [0.0, 0.2, 0.0];
        let mut clip = clip("walk", 0);
        clip.tracks[0].property = "translation".to_string();
        clip.tracks[0].values = vec![[0.0, 0.3, 0.0, 0.0], [0.0, 0.5, 0.0, 0.0]];
        source.animations = vec![clip];

        merge_into(&mut base, &source, "a.fbx").expect("应能合并");
        let values = &base.animations[0].tracks[0].values;
        // 首帧锚到底模 rest(1.2)，第二帧保留 +0.2 的运动
        assert!((values[0][1] - 1.2).abs() < 1e-4, "{:?}", values[0]);
        assert!((values[1][1] - 1.4).abs() < 1e-4, "{:?}", values[1]);
    }

    #[test]
    fn translation_is_converted_from_source_parent_space() {
        // 源根节点是 UE 的 -90°X + 0.01（厘米）骨架；底模根是单位变换（米）。
        // 两边 pelvis 的绑定 rest 在父空间等价（厘米 ×0.01 = 米），所以首帧蹲姿（86.6cm）
        // 必须保留，而不是被锚到 rest（96.8cm）把人物抬高 10cm。
        let mut base = AirDoc::new("glb", "b.glb");
        base.nodes = vec![
            AirNode {
                index: 0,
                name: "root".to_string(),
                path: "root".to_string(),
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                ..Default::default()
            },
            AirNode {
                index: 1,
                name: "pelvis".to_string(),
                path: "root/pelvis".to_string(),
                parent: Some(0),
                position: [0.0, 0.968, -0.011],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                ..Default::default()
            },
        ];
        base.meshes.push(AirMesh {
            name: "body".to_string(),
            ..Default::default()
        });

        let mut source = AirDoc::new("fbx", "a.fbx");
        source.nodes = vec![
            AirNode {
                index: 0,
                name: "root".to_string(),
                path: "root".to_string(),
                rotation: [-0.7071068, 0.0, 0.0, 0.7071068],
                scale: [0.01, 0.01, 0.01],
                ..Default::default()
            },
            AirNode {
                index: 1,
                name: "pelvis".to_string(),
                path: "root/pelvis".to_string(),
                parent: Some(0),
                position: [0.0, 1.056, 96.751],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                ..Default::default()
            },
        ];
        let mut clip = clip("walk", 1);
        clip.tracks[0].property = "translation".to_string();
        // 源关键帧是厘米：首帧 86.6、末帧 95.0（差 8.4 cm = 0.084 m）
        clip.tracks[0].values = vec![[0.0, 0.0, 86.6, 0.0], [0.0, 0.0, 95.0, 0.0]];
        source.animations = vec![clip];

        merge_into(&mut base, &source, "a.fbx").expect("应能合并");
        let values = &base.animations[0].tracks[0].values;
        // 首帧 = 86.6cm → 0.866m（蹲姿保留，-90°X 把 +Z 转成 +Y）
        assert!((values[0][1] - 0.866).abs() < 1e-3, "{:?}", values[0]);
        // 末帧 = 95.0cm → 0.950m，增量仍是 +0.084m
        assert!((values[1][1] - 0.950).abs() < 1e-3, "{:?}", values[1]);
    }

    #[test]
    fn duplicate_name_resolves_to_the_skin_joint() {
        // glTF 底模：骨架对象和根骨都叫 root（root / root/root），只有后者是蒙皮关节。
        let mut base = base_doc();
        base.nodes[0].name = "root".to_string();
        base.nodes[0].path = "root".to_string(); // 骨架对象
        base.nodes[1].name = "root".to_string();
        base.nodes[1].path = "root/root".to_string(); // 根骨
        base.nodes[2].parent = Some(1);
        base.skins.push(crate::air::AirSkin {
            index: 0,
            name: "Armature".to_string(),
            joints: vec![1, 2],
            inverse_bind_matrices: Vec::new(),
        });

        // FBX 动作来源：根骨叫 root，路径前缀与 glTF 不同，只能靠名字回退。
        let mut source = AirDoc::new("fbx", "attack.fbx");
        source.nodes = vec![
            node(0, "", "node0"),
            node(1, "root", "node0/root"),
            node(2, "Hips", "node0/root/Hips"),
            node(3, "Spine", "node0/root/Hips/Spine"),
        ];
        source.nodes[1].parent = Some(0);
        source.nodes[2].parent = Some(1);
        source.nodes[3].parent = Some(2);
        let mut attack = clip("attack", 1);
        attack.tracks[0].property = "translation".to_string();
        attack.tracks[0].values = vec![[0.0, 0.0, 0.0, 0.0]; 2];
        source.animations = vec![attack];

        let report = merge_into(&mut base, &source, "attack.fbx").expect("应能合并");
        assert_eq!(report.dropped_tracks, 0, "根骨轨道不应因重名被丢弃");
        assert_eq!(
            base.animations[0].tracks[0].node, 1,
            "同名时只能落到蒙皮关节（根骨），不能落到骨架对象"
        );
    }

    #[test]
    fn duplicate_clip_names_are_renamed_not_overwritten() {
        let mut base = base_doc();
        base.animations.push(clip("walk", 1));
        let mut source = AirDoc::new("fbx", "walk2.fbx");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("walk", 1), clip("run", 1)];

        let report = merge_into(&mut base, &source, "walk2.fbx").expect("应能合并");
        assert_eq!(report.added_clips, 2);
        assert_eq!(report.renamed_clips, 1);
        let names: Vec<&str> = base.animations.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["walk", "walk (2)", "run"]);
    }

    #[test]
    fn unmapped_tracks_are_dropped_and_reported() {
        let mut base = base_doc();
        let mut source = AirDoc::new("fbx", "jump.fbx");
        source.nodes = vec![node(0, "Hips", "Root/Hips"), node(1, "Tail", "Root/Tail")];
        let mut jump = clip("jump", 0);
        jump.tracks.push(AirTrack {
            node: 1,
            property: "rotation".to_string(),
            interpolation: INTERPOLATION_LINEAR.to_string(),
            times: vec![0.0],
            values: vec![[0.0, 0.0, 0.0, 1.0]],
            ..Default::default()
        });
        source.animations = vec![jump];

        let report = merge_into(&mut base, &source, "jump.fbx").expect("部分轨道可映射");
        assert_eq!(report.added_clips, 1);
        assert_eq!(report.dropped_tracks, 1, "Tail 不在底模里，应丢弃并计数");
        assert_eq!(base.animations[0].tracks.len(), 1);
        assert_eq!(base.animations[0].tracks[0].node, 1);
    }

    #[test]
    fn nothing_maps_is_an_error_not_a_silent_noop() {
        let mut base = base_doc();
        let mut source = AirDoc::new("fbx", "other.fbx");
        source.nodes = vec![node(0, "BoneA", "Armature/BoneA")];
        source.animations = vec![clip("idle", 0)];
        let err = merge_into(&mut base, &source, "other.fbx").expect_err("骨架不同必须报错");
        assert!(err.contains("没有同名节点"), "{err}");
        assert!(base.animations.is_empty(), "失败时不能留下半截数据");
    }

    #[test]
    fn base_without_mesh_is_rejected() {
        let mut base = AirDoc::new("fbx", "anim.fbx");
        base.nodes = vec![node(0, "Root", "Root")];
        let mut source = AirDoc::new("fbx", "walk.fbx");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("walk", 0)];
        let err = merge_into(&mut base, &source, "walk.fbx").expect_err("纯动作文件不能当底模");
        assert!(err.contains("没有网格"), "{err}");
    }

    #[test]
    fn clip_with_all_tracks_dropped_is_counted_as_empty() {
        let mut base = base_doc();
        let mut source = AirDoc::new("fbx", "mix.fbx");
        source.nodes = vec![node(0, "Hips", "Root/Hips"), node(1, "Ghost", "Ghost")];
        // 两条动作：一条整条映射不上（应计入 empty_clips），一条能映射。
        source.animations = vec![clip("ghost", 1), clip("walk", 0)];
        let report = merge_into(&mut base, &source, "mix.fbx").expect("至少有一条能并入");
        assert_eq!(report.added_clips, 1);
        assert_eq!(report.empty_clips, 1, "整条映射不上的动作要单独计数");
        assert_eq!(report.dropped_tracks, 1);
        assert_eq!(base.animations.len(), 1);
        assert_eq!(base.animations[0].name, "walk");
    }

    #[test]
    fn name_collision_with_suffixed_name_still_unique() {
        let mut base = base_doc();
        base.animations.push(clip("walk", 1));
        base.animations.push(clip("walk (2)", 1));
        let mut source = AirDoc::new("fbx", "walk.fbx");
        source.nodes = base.nodes.clone();
        source.animations = vec![clip("walk", 1)];
        merge_into(&mut base, &source, "walk.fbx").expect("应能合并");
        assert_eq!(base.animations.last().unwrap().name, "walk (3)");
    }
}
