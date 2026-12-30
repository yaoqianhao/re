//! # nh-skin —— 人形资产绑定骨骼的独立能力模块
//!
//! 目标：把「给一个没有/已有骨骼的人形网格绑上 91 骨预设骨架、并设计权重」这件事
//! 从建模主链路里**单独抽出来**。任何宿主（CLI、GUI、批处理、第三方项目）只要拿到
//! `Skeleton` + `SkeletalMesh` 就能用，不依赖 emit / studio / 编辑器状态。
//!
//! ## 两个使用场景
//!
//! | 场景 | 入口 | 说明 |
//! |------|------|------|
//! | **新建绑定**：裸网格 → 91 骨 | [`bind_from_scratch`] | 复用 `nh-mesh::auto_rig` 的 fit + 身体自动权重，再走面骨几何适配 |
//! | **换骨重绑**：已有骨架/权重 → 91 骨口径 | [`rebind`] | 保留身体权重，只重排面骨几何并重刷面骨权重 |
//!
//! ## 四步流水线（[`rebind`] 的实现口径，也可逐步调用）
//!
//! 1. [`face_fit::plan_face`]：按几何推断头部「左-上-前」局部基，把 23 根面骨模板布局
//!    各向异性地映射到本模型头部，并吸附到皮下。产出 [`FaceFitPlan`]。
//! 2. [`face_fit::apply_plan`]：把 plan 写回骨架（世界位置 → rest_local 重算）。
//! 3. [`weights::design_face_weights`]：面骨权重设计（分区重建 / 核覆盖两条路线），
//!    身体权重原样保留。
//! 4. [`verify`]：骨-表贴合 + 权重合法性 + 面骨覆盖三项量化验收。
//!
//! ## 为什么不让模板 scale 一言堂
//!
//! 历史踩坑：`fit_preset` 只按包围盒高度等比缩放，任意朝向/尺度的外部网格都能「校验通过」，
//! 而骨骼实际与几何错位（面骨吸到后脑、骨架差 100 倍）。本 crate 的应对是把对齐
//! **拆成可验证的量**：朝向来源与置信度、每根骨的离体距离、每根面骨吃到的顶点数。
//! 任一项不达标就 FAIL，而不是静默通过。
pub mod face_fit;
pub mod preset;
pub mod verify;
pub mod weights;

pub use face_fit::{apply_plan, plan_face, FaceBoneTarget, FaceFitOptions, FaceFitPlan};
pub use preset::{apply_retarget, fit_to_mesh, retarget_rest, RetargetPlan};
pub use verify::{
    audit_weights, checks, measure_bone_fit, BoneFit, BoneFitReport, Check, WeightAudit,
};
pub use weights::{design_face_weights, WeightDesignOptions, WeightDesignReport, WeightMode};

use nh_core::{Error, Result};
use nh_face::FaceRig;
use nh_mesh::{SkeletalMesh, SkinWeights};
use nh_skeleton::Skeleton;

/// 头部骨名（UE 口径，本仓库全部预设一致）。
pub const HEAD_BONE: &str = "head";
/// 标准身高（面骨模板的声明基准，米）。
pub const TEMPLATE_HEIGHT: f32 = 1.75;

/// 绑定结果。
#[derive(Clone, Debug)]
pub struct BindReport {
    pub plan: FaceFitPlan,
    pub design: WeightDesignReport,
    pub audit: WeightAudit,
    pub fit: BoneFitReport,
    pub checks: Vec<Check>,
}

impl BindReport {
    /// 全部验收项通过。
    pub fn pass(&self) -> bool {
        self.checks.iter().all(|c| c.pass)
    }

    /// 人读摘要（CLI / GUI 状态栏共用）。
    pub fn summary(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "面骨适配：前方向 {}（置信 {:.2}），头尺寸 {:.3}x{:.3}x{:.3} m，轴缩放 {:.2}/{:.2}/{:.2}，模板映射离体中位 {:.1} mm\n",
            self.plan.facing_source,
            self.plan.facing_confidence,
            self.plan.head_size.x,
            self.plan.head_size.y,
            self.plan.head_size.z,
            self.plan.scale.x,
            self.plan.scale.y,
            self.plan.scale.z,
            self.plan.median_gap() * 1000.0
        ));
        out.push_str(&format!("权重设计：{}\n", self.design.summary()));
        out.push_str(&format!("骨-表贴合：{}\n", self.fit.summary()));
        out.push_str(&format!("权重体检：{}\n", self.audit.summary()));
        for c in self.checks.iter() {
            out.push_str(&format!("  {}\n", c.line()));
        }
        out.push_str(if self.pass() {
            "结论：PASS\n"
        } else {
            "结论：FAIL（见上方不通过项）\n"
        });
        out
    }
}

/// **换骨重绑**：已有骨架/权重的模型 → 91 骨规范口径（面骨重排 + 面骨权重重算）。
///
/// 身体权重逐字节保留（面区闸门外不动）；`skeleton` 的面骨位置被就地改写，
/// `mesh` 的 LOD0 权重被替换为设计结果。
pub fn rebind(
    mesh: &mut SkeletalMesh,
    skeleton: &mut Skeleton,
    fit_opts: &FaceFitOptions,
    weight_opts: &WeightDesignOptions,
) -> Result<BindReport> {
    let (plan, design, audit, fit, checks, new_weights) = {
        let lod = mesh
            .lods
            .first()
            .ok_or_else(|| Error::Mesh("rebind: 网格没有 LOD0".into()))?;
        if lod.weights.len() != lod.vertices.len() {
            return Err(Error::Mesh(format!(
                "rebind: 权重条数 {} 与顶点数 {} 不一致",
                lod.weights.len(),
                lod.vertices.len()
            )));
        }
        // 1. 面骨几何规划
        let plan = plan_face(lod, &mesh.materials, skeleton, fit_opts)?;
        // 2. 写回骨架
        apply_plan(skeleton, &plan)?;
        // 3. 面骨 rig + 权重设计
        let scale = verify::skeleton_height(skeleton) / TEMPLATE_HEIGHT;
        let rig = FaceRig::install(skeleton, HEAD_BONE, scale)?;
        let (new_weights, design) =
            design_face_weights(lod, skeleton, &rig, &lod.weights, weight_opts);
        // 4. 验收（改过的骨架 + 新权重）
        let audit = audit_weights(
            lod,
            skeleton,
            &new_weights,
            &face_bone_names(&rig),
            weight_opts.min_bone_verts,
        );
        let fit = measure_bone_fit(lod, skeleton, &all_check_bones(&rig), 0.15);
        let checks = checks(
            &fit,
            &audit,
            weight_opts.min_bone_verts,
            &plan.facing_source,
            plan.facing_confidence,
        );
        (plan, design, audit, fit, checks, new_weights)
    };

    if let Some(lod) = mesh.lods.first_mut() {
        lod.weights = new_weights;
    }

    Ok(BindReport {
        plan,
        design,
        audit,
        fit,
        checks,
    })
}

/// **新建绑定**：裸网格 → 91 骨。复用 `nh-mesh::auto_rig` 的 fit + 身体自动权重，
/// 面骨仍走本 crate 的几何适配与权重设计，因此与 [`rebind`] 同一套验收口径。
///
/// 返回对齐后的骨架（导出带蒙皮 GLB 需要它算 `inverse_bind`）与绑定报告。
pub fn bind_from_scratch(
    mesh: &mut SkeletalMesh,
    fit_opts: &FaceFitOptions,
    weight_opts: &WeightDesignOptions,
) -> Result<(Skeleton, BindReport)> {
    let preset = nh_skeleton::mannequin::mannequin_91();
    let (mut skeleton, _) = nh_mesh::auto_rig::bind_preset_with_skeleton(
        mesh,
        &preset,
        nh_mesh::auto_rig::FitOptions::default(),
        nh_mesh::auto_rig::WeightOptions::default(),
    );
    let report = rebind(mesh, &mut skeleton, fit_opts, weight_opts)?;
    Ok((skeleton, report))
}

/// **换骨到预设口径**：已有骨骼的模型 → 预设 91 骨形态 + 面骨重排 + 权重设计。
///
/// 与 [`rebind`] 的差别只在起点：本入口先把 `preset` 按网格包围盒对齐，再把每根同名骨的
/// rest 认领到 `skeleton` 上（骨名/父子/顺序/数量一概不动），因此模型独有的骨会保留、
/// 预设独有而模型没有的骨（通常是 `root`）会并入顶层骨。之后与 [`rebind`] 同一条流水线。
pub fn rebone_to_preset(
    mesh: &mut SkeletalMesh,
    skeleton: &mut Skeleton,
    preset: &Skeleton,
    fit_opts: &FaceFitOptions,
    weight_opts: &WeightDesignOptions,
) -> Result<(RetargetPlan, BindReport)> {
    let plan = {
        let lod = mesh
            .lods
            .first()
            .ok_or_else(|| Error::Mesh("rebone_to_preset: 网格没有 LOD0".into()))?;
        let (target, _fit) = fit_to_mesh(lod, preset);
        let plan = retarget_rest(skeleton, &target);
        apply_retarget(skeleton, &plan)?;
        plan
    };
    let report = rebind(mesh, skeleton, fit_opts, weight_opts)?;
    Ok((plan, report))
}

fn face_bone_names(rig: &FaceRig) -> Vec<String> {
    rig.bindings.iter().map(|b| b.name.clone()).collect()
}

/// 需要体检贴合度的骨：23 根面骨 + head。
///
/// 身体骨贴在躯干内部，离体距离口径与面骨不同（体积大、骨在体内），不纳入这一项。
fn all_check_bones(_rig: &FaceRig) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = nh_face::FACE_BONES.iter().map(|d| d.name).collect();
    out.push(HEAD_BONE);
    out
}

/// 仅替换 LOD0 权重（导出/写盘由宿主负责）。
pub fn apply_weights(mesh: &mut SkeletalMesh, weights: Vec<SkinWeights>) {
    if let Some(lod) = mesh.lods.first_mut() {
        lod.weights = weights;
    }
}
