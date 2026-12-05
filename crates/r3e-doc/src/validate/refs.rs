//! 引用存在性：动画绑定 / 蒙皮关节 / 形变实例指向的节点必须真的在场景里，动画事件
//! 的帧号必须真的落在片段时长内（M2-F05）。
//!
//! 这类悬空引用是删除节点后最容易留下的残留：`despawn` 会剪 skins 引用（实测已做），
//! 但热重载、脚本手动写 Vec、以及外部反序列化都可能绕过那层保护，所以校验器要兜住。

use r3e_core::{
    anim::AnimInstance,
    anim_event::{event_fps, EventSpan},
    anim_ik::{DEFAULT_IK_GROUND_OFFSET, IK_SOLE_THICKNESS_MAX},
    Scene,
};

use super::Issue;

/// 悬空节点引用的统一 code。
pub const MISSING_NODE_ISSUE: &str = "ref.node_missing";

pub(crate) fn check(scene: &Scene, out: &mut Vec<Issue>) {
    check_animations(scene, out);
    check_skins(scene, out);
    check_morphs(scene, out);
    check_asset_refs(scene, out);
}

fn check_animations(scene: &Scene, out: &mut Vec<Issue>) {
    for (i, anim) in scene.animations.iter().enumerate() {
        if anim.name.trim().is_empty() {
            out.push(Issue::error(
                "anim.name.empty",
                format!("animations[{i}].name"),
                "动画实例名为空，脚本无法按名字定位",
            ));
        }
        check_anim_event_frames(anim, i, out);
        check_anim_ik_sole(anim, i, out);
        for (j, binding) in anim.bindings.iter().enumerate() {
            if scene.get(binding.node).is_none() {
                out.push(Issue::error(
                    MISSING_NODE_ISSUE,
                    format!("animations[{i}].bindings[{j}].node"),
                    format!(
                        "动画「{}」的绑定指向不存在的节点 {}",
                        anim.name, binding.node
                    ),
                ));
            }
        }
    }
}

/// 事件帧号越界（M2-F05）：帧号折算出的时刻必须落在片段时长内。
///
/// 帧号 `n` 的时间窗是 `[n/fps, (n+1)/fps)`（D21 FP2=B，`fps` 缺省 30）。一旦
/// `n/fps >= duration`，这条事件在**任何**播放进度下都不会被 `events_in_span` 命中：
/// 落盘能存、运行期永不触发，属于「写得出来但语义为假」的声明，静态层直接判 error，
/// 而不是等美术发现「爆炸声怎么没了」。
///
/// 三类刻意不判，避免假阳性：
/// - 声明带 `clip` 且不等于本实例片段名：时长在另一段片段上，静态层看不到；
/// - 片段时长为 0（空片段）：边界本身无意义，由片段自身的校验负责；
/// - `fps` 非法：反序列化已拦 `0`，这里按缺省 30 fps 折算。
fn check_anim_event_frames(anim: &AnimInstance, i: usize, out: &mut Vec<Issue>) {
    let duration = anim.clip.duration;
    if duration <= 0.0 {
        return;
    }
    let fps = event_fps(anim.event_fps);
    for (j, event) in anim.events.iter().enumerate() {
        if let Some(clip) = &event.clip {
            if !clip.eq_ignore_ascii_case(&anim.clip.name) {
                continue;
            }
        }
        // 用与运行期完全相同的折算函数，避免「校验一套、采样另一套」的两套口径。
        let start = EventSpan::new(event.frame, fps).start;
        if start >= duration {
            out.push(Issue::error(
                "anim.event_frame_out_of_range",
                format!("animations[{i}].events[{j}].frame"),
                format!(
                    "动画「{}」的事件帧号 {}（{fps} fps）折算为 {start:.3}s，超出片段时长 \
                     {duration:.3}s，运行期永不触发",
                    anim.name, event.frame
                ),
            ));
        }
    }
}

/// IK 地面目标必须按**脚底口径**解读（M2 F09）。code：`anim.ik.sole_anchor`。
///
/// F09 起脚踝高度 = 「地表 + 脚掌厚度 + `ground_offset`」，厚度由绑定姿态推导、推导不出时
/// 退回 [`DEFAULT_IK_GROUND_OFFSET`]。于是 `ground_offset` 的语义收窄成「厚度之外的微调」，
/// 两种写法会把它用回旧口径，静态层直接判可疑：
///
/// - **精确抵消兜底厚度**（`ground_offset ≈ -DEFAULT_IK_GROUND_OFFSET`）：等价于把目标按回
///   脚踝，脚会整只埋进地表，正是 F09 要消灭的那个 bug 的作者手写版；
/// - **量级越界**（`|ground_offset| > IK_SOLE_THICKNESS_MAX`）：把厚度这一档的数写进了微调
///   量，真实脚掌厚度是几何事实，不该由场景侧声明。
///
/// 判 Warn 而非 Error：两种写法都还能跑（脚埋一点 / 抬高一点），只是物理上不成立；也刻意
/// **不校验** `foot` 路径能否解析——IK 路径是资产导入期的原始视图，静态层只有场景节点名，
/// 校验它必然误杀，节点存在性由运行期按资产路径解析兜底。
fn check_anim_ik_sole(anim: &AnimInstance, i: usize, out: &mut Vec<Issue>) {
    let Some(decl) = anim.ik.decl() else {
        return;
    };
    for (j, chain) in decl.chains.iter().enumerate() {
        let offset = chain.ground_offset;
        if !offset.is_finite() {
            continue;
        }
        if (offset + DEFAULT_IK_GROUND_OFFSET).abs() < 1e-6 {
            out.push(Issue::warn(
                "anim.ik.sole_anchor",
                format!("animations[{i}].ik.chains[{j}].ground_offset"),
                format!(
                    "动画「{}」的第 {j} 条腿链把 ground_offset 写成 {offset}，正好抵消兜底脚掌厚度 \
                     {DEFAULT_IK_GROUND_OFFSET}：目标点退回脚踝高度，脚底会埋进地表",
                    anim.name
                ),
            ));
        } else if offset.abs() > IK_SOLE_THICKNESS_MAX {
            out.push(Issue::warn(
                "anim.ik.sole_anchor",
                format!("animations[{i}].ik.chains[{j}].ground_offset"),
                format!(
                    "动画「{}」的第 {j} 条腿链 ground_offset={offset} 超出脚掌厚度的合理上界 \
                     {IK_SOLE_THICKNESS_MAX} m：厚度是绑定姿态的几何事实，不该写成场景常量",
                    anim.name
                ),
            ));
        }
    }
}

fn check_skins(scene: &Scene, out: &mut Vec<Issue>) {
    for (i, skin) in scene.skins.iter().enumerate() {
        if skin.name.trim().is_empty() {
            out.push(Issue::error(
                "skin.name.empty",
                format!("skins[{i}].name"),
                "蒙皮实例名为空",
            ));
        }
        if scene.get(skin.mesh_node).is_none() {
            out.push(Issue::error(
                MISSING_NODE_ISSUE,
                format!("skins[{i}].mesh_node"),
                format!("蒙皮「{}」的网格节点 {} 不存在", skin.name, skin.mesh_node),
            ));
        }
        for (j, joint) in skin.bindings.iter().enumerate() {
            if scene.get(joint.node).is_none() {
                out.push(Issue::error(
                    MISSING_NODE_ISSUE,
                    format!("skins[{i}].bindings[{j}].node"),
                    format!(
                        "蒙皮「{}」的关节「{}」指向不存在的节点 {}",
                        skin.name, joint.path, joint.node
                    ),
                ));
            }
        }
        // 已求解过就必须一一对应：长度不等意味着关节矩阵与关节表错位，
        // 传给渲染层会让整具骨架错乱。全 0 长度是「还没求解」，只算可疑。
        if skin.joint_matrices.is_empty() {
            if !skin.bindings.is_empty() {
                out.push(Issue::warn(
                    "skin.joint_matrices.unsolved",
                    format!("skins[{i}].joint_matrices"),
                    format!("蒙皮「{}」尚未求解关节矩阵", skin.name),
                ));
            }
        } else if skin.joint_matrices.len() != skin.bindings.len() {
            out.push(Issue::error(
                "skin.joint_matrices.len",
                format!("skins[{i}].joint_matrices"),
                format!(
                    "蒙皮「{}」关节矩阵 {} 个与关节表 {} 个不匹配",
                    skin.name,
                    skin.joint_matrices.len(),
                    skin.bindings.len()
                ),
            ));
        }
    }
}

fn check_morphs(scene: &Scene, out: &mut Vec<Issue>) {
    for (i, morph) in scene.morphs.iter().enumerate() {
        if scene.get(morph.mesh_node).is_none() {
            out.push(Issue::error(
                MISSING_NODE_ISSUE,
                format!("morphs[{i}].mesh_node"),
                format!("形变实例的网格节点 {} 不存在", morph.mesh_node),
            ));
        }
    }
}

/// 物件 `asset:` 引用：`MeshRef::Asset` 带的是资产路径哈希，这里只能查「场景里是不是
/// 声明过对应资产」——用 `assets[].path` 反推哈希比对，未命中即悬空。
fn check_asset_refs(scene: &Scene, out: &mut Vec<Issue>) {
    if scene.assets.is_empty() {
        return;
    }
    let declared: Vec<r3e_core::AssetId> = scene
        .assets
        .iter()
        .map(|a| r3e_core::AssetId::from_path(&a.path))
        .collect();
    for node in scene.iter() {
        if let r3e_core::MeshRef::Asset { asset, .. } = node.mesh {
            if !declared.contains(&asset) {
                out.push(Issue::error(
                    "ref.asset_missing",
                    format!("nodes[{}].mesh", node.id),
                    format!("节点「{}」引用的资产未在 assets 段声明", node.name),
                ));
            }
        }
    }
}
