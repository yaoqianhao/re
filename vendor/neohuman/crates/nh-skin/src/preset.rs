//! 骨架替换：把一个**已有骨骼**的模型改造成 91 骨预设骨架的形态。
//!
//! 这一步只回答一个问题：**每根骨的新 rest 局部姿态是什么**。
//! 落地（写 node TRS / 重算 IBM / 重蒙皮顶点）由 IO 层负责，因为那需要 GLB。
//!
//! 为什么不直接用 `fit_preset` 输出的整份骨架：外部模型往往只缺 `root`
//! （90 骨 vs 91 骨），直接换骨架会丢掉原文件的节点结构；所以这里做「按骨名逐一
//! 认领」——同名骨采纳预设高度对齐后的 rest，模型独有的骨原样保留并在报告里点名。
use nh_core::Transform;
use nh_mesh::auto_rig::{fit_preset, Bounds, FitOptions, FitReport};
use nh_mesh::MeshLod;
use nh_skeleton::Skeleton;

/// 骨架替换方案。
#[derive(Clone, Debug)]
pub struct RetargetPlan {
    /// 与 `original.bones()` 一一对应的新 rest 局部姿态。
    pub locals: Vec<Transform>,
    /// 预设里认领到的骨数。
    pub matched: usize,
    /// 预设有、原骨架没有的骨（多数情况只有 `root`）。
    pub preset_only: Vec<String>,
    /// 原骨架有、预设没有的骨（保留原 rest，需人工确认是否多余）。
    pub model_only: Vec<String>,
    /// 预设根骨不在原骨架时，其变换被合并进去的顶层骨。
    pub root_merged: Vec<String>,
}

impl RetargetPlan {
    pub fn summary(&self) -> String {
        format!(
            "骨架认领 {}/{} 骨；预设有而模型无 {:?}；模型有而预设无 {:?}",
            self.matched,
            self.locals.len(),
            self.preset_only,
            self.model_only
        )
    }
}

/// 把预设骨架按网格包围盒等比对齐（只缩放/落地，不判别朝向）。
///
/// 外部资产必须先转成 Y-up / 面朝 +Z / 米单位（历史踩坑：这一步错了后面全错）。
pub fn fit_to_mesh(lod: &MeshLod, preset: &Skeleton) -> (Skeleton, FitReport) {
    let bounds = Bounds::of_vertices(&lod.vertices);
    fit_preset(preset, bounds, FitOptions::default())
}

/// 按骨名把目标骨架的 rest 局部姿态认领到原骨架上。
///
/// 预设的根骨（`root`）若原骨架没有，其变换会合并进原骨架的顶层骨，
/// 保证「落地居中」这类只施加在根上的位移不会丢失。
pub fn retarget_rest(original: &Skeleton, target: &Skeleton) -> RetargetPlan {
    let mut preset_only: Vec<String> = Vec::new();
    let mut matched = 0usize;
    let mut root_merged: Vec<String> = Vec::new();

    // 预设根骨若不在原骨架里，其世界变换要并入原骨架顶层骨
    let mut root_world = Transform::IDENTITY;
    let mut root_children: Vec<String> = Vec::new();
    if let Some(root) = target.bones().iter().find(|b| b.parent.is_none()) {
        if original.find(&root.name).is_none() {
            root_world = root.rest_local;
            let ri = target.find(&root.name);
            root_children = target
                .bones()
                .iter()
                .filter(|b| b.parent.is_some() && b.parent == ri)
                .map(|b| b.name.clone())
                .collect();
        }
    }

    let mut locals = Vec::with_capacity(original.bones().len());
    for bone in original.bones() {
        let local = match target.find(&bone.name) {
            Some(idx) => {
                matched += 1;
                let t = target.bones()[idx as usize].rest_local;
                if bone.parent.is_none() && root_children.contains(&bone.name) {
                    root_merged.push(bone.name.clone());
                    root_world.composed(&t)
                } else {
                    t
                }
            }
            None => bone.rest_local,
        };
        locals.push(local);
    }

    let model_only: Vec<String> = original
        .bones()
        .iter()
        .filter(|b| target.find(&b.name).is_none())
        .map(|b| b.name.clone())
        .collect();
    for b in target.bones() {
        if original.find(&b.name).is_none() {
            preset_only.push(b.name.clone());
        }
    }

    RetargetPlan {
        locals,
        matched,
        preset_only,
        model_only,
        root_merged,
    }
}

/// 把 `RetargetPlan` 写回骨架（骨名/父子/顺序不动，只换 rest 数值）。
pub fn apply_retarget(skeleton: &mut Skeleton, plan: &RetargetPlan) -> nh_core::Result<()> {
    skeleton.replace_rest_locals(&plan.locals)
}
