//! 绑定流水线：内存级 [`rig_asset`] 与文件级 [`rig_glb`]。
//!
//! 文件级的每一步都有明确顺序，不要随意调换：
//!
//! 1. 读 GLB 到内存；
//! 2. 补根骨；
//! 3. 导入 `Skeleton` + `SkeletalMesh`（不装旧面 rig）；
//! 4. 换骨 + 面骨重排 + 权重设计 + 验收（算法在 `nh-skin`）；
//! 5. rest 写回（重算 IBM + 顶点重蒙皮，几何世界位置不变）；
//! 6. 权重写回（骨顺序即 `skin.joints` 顺序）；
//! 7. 落盘；
//! 8. 回读校验。
//!
//! 第 5、6 步必须分开落地，且顺序不能反：rest 变了，IBM 与顶点位置要跟着重算；
//! 权重落的是「骨索引 + 权重值」，一旦 joints 顺序被改动就会错位。

use std::path::Path;

use glam::Vec3;
use nh_core::{Result, Transform};
use nh_io::{
    bake_rest_replacements_ex, graft_root, import_glb, import_path, patch_skin_weights_in_place,
    save_glb, FaceRestReport, GlbFile, ImportOptions, RestReplacement, RootGraftReport,
    TrsFieldMask,
};
use nh_mesh::SkeletalMesh;
use nh_skeleton::Skeleton;
use nh_skin::{
    rebind, rebone_to_preset, BindReport, FaceFitOptions, RetargetPlan, WeightDesignOptions,
    WeightMode,
};

/// 绑定参数。
#[derive(Clone, Debug)]
pub struct RigOptions {
    /// 是否把骨架换成预设口径（默认 `true`）。`false` 时只重绑面骨，骨架保持原样。
    pub rebone: bool,
    /// 换骨守门开关：输入骨架已覆盖预设全部骨名时，`rebone` 会被自动降级为 `false`
    /// （否则预设 rest 与资产 rest 的差值会把整网顶点整体搬走），置 `true` 可强制换骨。
    pub force_rebone: bool,
    /// 面骨权重设计路线。
    pub mode: WeightMode,
    /// 头部骨名。
    pub head: String,
    /// 强制世界前方向；`None` 时按几何凸性自动推断（外部资产常判错，建议显式给）。
    pub facing: Option<Vec3>,
    /// 缺预设根骨时是否补一根（默认 `true`）。
    pub graft_root: bool,
    /// 目标预设骨架；`None` 用默认的 `mannequin_91`。
    pub preset: Option<Skeleton>,
}

impl Default for RigOptions {
    fn default() -> Self {
        Self {
            rebone: true,
            force_rebone: false,
            mode: WeightMode::Partition,
            head: nh_skin::HEAD_BONE.to_string(),
            facing: None,
            graft_root: true,
            preset: None,
        }
    }
}

impl RigOptions {
    /// 实际使用的预设骨架。
    pub fn preset_or_default(&self) -> Skeleton {
        self.preset
            .clone()
            .unwrap_or_else(nh_skeleton::mannequin::mannequin_91)
    }

    /// 预设骨架的根骨名（唯一 `parent == None` 的那根）。
    pub fn root_name(&self) -> String {
        let preset = self.preset_or_default();
        preset
            .bones()
            .iter()
            .find(|b| b.parent.is_none())
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "root".to_string())
    }

    fn fit_options(&self) -> FaceFitOptions {
        FaceFitOptions {
            head_bone: self.head.clone(),
            facing: self.facing,
            ..Default::default()
        }
    }

    fn weight_options(&self) -> WeightDesignOptions {
        WeightDesignOptions {
            mode: self.mode,
            ..Default::default()
        }
    }
}

/// 输入规模统计。
#[derive(Clone, Copy, Debug, Default)]
pub struct InputStat {
    pub bones: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub weights: usize,
}

/// 权重写回统计。
#[derive(Clone, Copy, Debug, Default)]
pub struct PatchStat {
    pub vertices: usize,
    pub bones: usize,
}

/// 回读校验（从磁盘重解析后的实测值）。
#[derive(Clone, Copy, Debug, Default)]
pub struct VerifyOutcome {
    pub bones: usize,
    pub vertices: usize,
    /// 权重和偏离 1 超过 2e-3 的顶点数。
    pub bad_sum: usize,
    pub zero_weight: usize,
    /// 影响骨数 > 4 的顶点数。
    pub over4: usize,
}

impl VerifyOutcome {
    pub fn ok(&self) -> bool {
        self.bad_sum == 0 && self.zero_weight == 0 && self.over4 == 0
    }

    pub fn summary(&self) -> String {
        format!(
            "回读：骨 {} 根 / 顶点 {} / 权重和异常 {} / 零权重 {} / 超 4 影响 {}",
            self.bones, self.vertices, self.bad_sum, self.zero_weight, self.over4
        )
    }
}

/// 一次完整绑定的结果。所有验收数字都留着，方便宿主自己判定或上报。
#[derive(Clone, Debug)]
pub struct RigReport {
    /// 补根骨经过（`added == false` 时没有补，`reason` 说明原因）。
    pub graft: RootGraftReport,
    pub input: InputStat,
    /// 换骨计划；`rebone == false` 时为 `None`。
    pub retarget: Option<RetargetPlan>,
    /// 面骨适配 + 权重设计 + 验收（`nh-skin` 的完整报告）。
    pub bind: BindReport,
    /// rest 写回统计。
    pub rest: FaceRestReport,
    pub patch: PatchStat,
    pub verify: VerifyOutcome,
    /// 目标骨数（预设骨架骨数），用于判定骨数是否齐。
    pub expected_bones: usize,
    /// 换骨守门触发：输入骨架已覆盖预设骨名，`rebone` 被自动降级为 `false`
    /// （只重排面骨，几何零位移）。`true` 时摘要会显式回告。
    pub rebone_skipped: bool,
    /// 换骨真正执行时，输入缺失的预设骨名（降级时为空）。
    pub rebone_missing: Vec<String>,
    /// 过程日志，宿主自行决定打印与否。
    pub log: Vec<String>,
}

impl RigReport {
    /// 全部验收项通过：算法侧全绿 + 回读无异常 + 骨数齐 + rest 全部落到节点上。
    pub fn pass(&self) -> bool {
        self.bind.pass()
            && self.verify.ok()
            && self.verify.bones == self.expected_bones
            && self.rest.bones_missing.is_empty()
    }

    /// 人读摘要（CLI / GUI 状态栏共用）。
    pub fn summary(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("{}\n", self.graft.summary()));
        out.push_str(&format!(
            "输入：骨 {} 根 / 顶点 {} / 三角 {} / 权重 {} 条\n",
            self.input.bones, self.input.vertices, self.input.triangles, self.input.weights
        ));
        if self.rebone_skipped {
            out.push_str(&format!(
                "换骨守门：输入骨架已覆盖预设 {} 根骨名，跳过换骨（只重排面骨，几何零位移）；需要强制换骨加 --rebone-force\n",
                self.expected_bones
            ));
        }
        if let Some(plan) = &self.retarget {
            out.push_str(&format!("{}\n", plan.summary()));
            if !plan.root_merged.is_empty() {
                out.push_str(&format!(
                    "预设根骨变换并入模型顶层骨：{:?}\n",
                    plan.root_merged
                ));
            }
        }
        out.push_str(&self.bind.summary());
        out.push_str(&format!(
            "骨架落地：改写 {} 骨 / 节点缺失 {} / 跳过 matrix {} / 重算 IBM {} / 重蒙皮顶点 {}（未蒙皮 {}）/ 跳过 primitive {} / 最大绑定误差 {:.2e}\n",
            self.rest.bones_baked.len(),
            self.rest.bones_missing.len(),
            self.rest.bones_skipped_matrix.len(),
            self.rest.ibm_recomputed,
            self.rest.positions_baked,
            self.rest.positions_unskinned,
            self.rest.primitives_skipped.len(),
            self.rest.bind_error_max
        ));
        out.push_str(&format!(
            "权重写回：{} 顶点 / {} 骨名映射\n",
            self.patch.vertices, self.patch.bones
        ));
        out.push_str(&format!("{}\n", self.verify.summary()));
        out.push_str(&format!(
            "骨数：{} / 期望 {} → {}\n",
            self.verify.bones,
            self.expected_bones,
            if self.verify.bones == self.expected_bones {
                "齐"
            } else {
                "不齐"
            }
        ));
        out.push_str(if self.pass() {
            "结论：PASS\n"
        } else {
            "结论：FAIL\n"
        });
        out
    }

    /// 结构化导出（CI 落盘 / GUI 面板用）。
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "pass": self.pass(),
            "graft": {
                "added": self.graft.added,
                "bone": self.graft.bone,
                "created_node": self.graft.created_node,
                "children": self.graft.children,
                "joints_before": self.graft.joints_before,
                "joints_after": self.graft.joints_after,
                "reason": self.graft.reason,
            },
            "input": {
                "bones": self.input.bones,
                "vertices": self.input.vertices,
                "triangles": self.input.triangles,
                "weights": self.input.weights,
            },
            "retarget": self.retarget.as_ref().map(|p| serde_json::json!({
                "summary": p.summary(),
                "root_merged": p.root_merged,
            })),
            "bind": {
                "summary": self.bind.summary(),
                "pass": self.bind.pass(),
                "checks": self.bind.checks.iter().map(|c| serde_json::json!({
                    "name": c.name,
                    "pass": c.pass,
                    "detail": c.detail,
                })).collect::<Vec<_>>(),
            },
            "rest": {
                "bones_baked": self.rest.bones_baked.len(),
                "bones_missing": self.rest.bones_missing,
                "ibm_recomputed": self.rest.ibm_recomputed,
                "positions_baked": self.rest.positions_baked,
                "positions_unskinned": self.rest.positions_unskinned,
                "bind_error_max": self.rest.bind_error_max,
            },
            "patch": { "vertices": self.patch.vertices, "bones": self.patch.bones },
            "verify": {
                "bones": self.verify.bones,
                "vertices": self.verify.vertices,
                "bad_sum": self.verify.bad_sum,
                "zero_weight": self.verify.zero_weight,
                "over4": self.verify.over4,
            },
            "expected_bones": self.expected_bones,
        })
    }
}

/// **内存级入口**：换骨（可选）+ 面骨重排 + 权重设计 + 验收。
///
/// 只改内存里的 `mesh` / `skeleton`，不碰任何文件。宿主要自己负责把结果写回 GLB
/// （rest 写回用 [`nh_io::bake_rest_replacements`]，权重用
/// [`nh_io::patch_skin_weights_in_place`]）。
pub fn rig_asset(
    mesh: &mut SkeletalMesh,
    skeleton: &mut Skeleton,
    opts: &RigOptions,
) -> Result<(Option<RetargetPlan>, BindReport)> {
    let fit_opts = opts.fit_options();
    let weight_opts = opts.weight_options();
    if opts.rebone {
        let preset = opts.preset_or_default();
        let (plan, report) = rebone_to_preset(mesh, skeleton, &preset, &fit_opts, &weight_opts)?;
        Ok((Some(plan), report))
    } else {
        let report = rebind(mesh, skeleton, &fit_opts, &weight_opts)?;
        Ok((None, report))
    }
}

/// **文件级入口**：读 GLB → 绑定 → 写回 GLB → 回读校验。
///
/// `out` 的父目录不存在时自动创建。
pub fn rig_glb(input: &Path, out: &Path, opts: &RigOptions) -> Result<RigReport> {
    let mut log: Vec<String> = Vec::new();

    // ---- 1. 读 + 2. 补根骨（读成内存 GLB 后再补，保证「骨架骨数」与「skin.joints」一致）
    let file = GlbFile::from_path(input)?;
    let (file, graft): (GlbFile, RootGraftReport) = if opts.graft_root {
        graft_root(file, &opts.root_name(), Transform::IDENTITY)?
    } else {
        (file, RootGraftReport::default())
    };
    if opts.graft_root {
        log.push(graft.summary());
    }

    // ---- 3. 导入：不装旧 face rig，避免沿用输入里过期的面骨绑定表
    let mut asset = import_glb(
        &file,
        ImportOptions {
            install_face: false,
            install_sockets: false,
            head_bone: opts.head.clone(),
            face_scale: 1.0,
            ..Default::default()
        },
    )?;
    let input_stat = {
        let lod = asset.mesh.lod0();
        InputStat {
            bones: asset.skeleton.len(),
            vertices: lod.vertices.len(),
            triangles: lod
                .sections
                .iter()
                .map(|s| s.triangle_count())
                .sum::<usize>(),
            weights: lod.weights.len(),
        }
    };
    log.push(format!(
        "输入：骨 {} 根 / 顶点 {} / 三角 {} / 权重 {} 条",
        input_stat.bones, input_stat.vertices, input_stat.triangles, input_stat.weights
    ));

    // ---- 4. 算法（换骨守门：输入骨名已覆盖预设时自动降级，避免整网被预设 rest 搬走）
    let mut effective = opts.clone();
    let mut rebone_skipped = false;
    let mut rebone_missing: Vec<String> = Vec::new();
    if opts.rebone && !opts.force_rebone {
        let preset = opts.preset_or_default();
        let have: std::collections::BTreeSet<&str> = asset
            .skeleton
            .bones()
            .iter()
            .map(|b| b.name.as_str())
            .collect();
        let missing: Vec<&str> = preset
            .bones()
            .iter()
            .filter(|b| !have.contains(b.name.as_str()))
            .map(|b| b.name.as_str())
            .collect();
        if missing.is_empty() {
            effective.rebone = false;
            rebone_skipped = true;
            log.push(format!(
                "换骨守门：输入骨架已覆盖预设 {} 根骨名（缺 0），跳过换骨只重排面骨，保证几何零位移（需要强制换骨加 --rebone-force）",
                preset.len()
            ));
        } else {
            rebone_missing = missing.iter().map(|s| s.to_string()).collect();
            log.push(format!(
                "换骨：输入缺预设骨 {} 根 [{}]，按预设重建骨架",
                missing.len(),
                missing.join(", ")
            ));
        }
    }
    let (retarget, bind) = rig_asset(&mut asset.mesh, &mut asset.skeleton, &effective)?;

    // ---- 5. rest 写回（重算 IBM；面骨只定位不拖拽顶点，几何世界位置不变）
    let mut replacements = Vec::with_capacity(asset.skeleton.len());
    let mut no_drag: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for bone in asset.skeleton.bones() {
        if bone.name.starts_with("face_") {
            no_drag.insert(bone.name.clone());
        }
        replacements.push(RestReplacement {
            bone: bone.name.clone(),
            local: bone.rest_local,
            fields: TrsFieldMask {
                translation: true,
                rotation: true,
                scale: true,
            },
        });
    }
    let (mut patched, rest) = bake_rest_replacements_ex(&file, &replacements, &no_drag)?;
    drop(file);
    drop(replacements);

    // ---- 6. 权重写回（骨顺序即 skin.joints 顺序，与导入时一致）
    let weights = asset.mesh.lod0().weights.clone();
    let names: Vec<String> = asset
        .skeleton
        .bones()
        .iter()
        .map(|b| b.name.clone())
        .collect();
    let patch = PatchStat {
        vertices: weights.len(),
        bones: names.len(),
    };
    patch_skin_weights_in_place(&mut patched, &weights, &names)?;
    drop(weights);

    // ---- 7. 落盘
    if let Some(dir) = out.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    save_glb(&patched, out)?;
    drop(patched);
    log.push(format!(
        "写回 → {}（{} 顶点 / {} 骨名映射；骨架替换 + 权重重建）",
        out.display(),
        patch.vertices,
        patch.bones
    ));

    // ---- 8. 回读校验：确认骨架/权重真的落到了磁盘上
    let verify = verify_output(out, &opts.head)?;
    log.push(verify.summary());

    Ok(RigReport {
        graft,
        input: input_stat,
        retarget,
        bind,
        rest,
        patch,
        verify,
        expected_bones: opts.preset_or_default().len(),
        rebone_skipped,
        rebone_missing,
        log,
    })
}

/// 回读校验：从落盘文件重新解析，统计骨架与权重的实测值。
pub fn verify_output(out: &Path, head: &str) -> Result<VerifyOutcome> {
    let back = import_path(
        out,
        ImportOptions {
            install_face: false,
            install_sockets: false,
            head_bone: head.to_string(),
            ..Default::default()
        },
    )?;
    let lod = back.mesh.lod0();
    let bad_sum = lod
        .weights
        .iter()
        .filter(|w| (w.iter().map(|i| i.weight).sum::<f32>() - 1.0).abs() > 2e-3)
        .count();
    let zero_weight = lod.weights.iter().filter(|w| w.iter().count() == 0).count();
    let over4 = lod.weights.iter().filter(|w| w.iter().count() > 4).count();
    Ok(VerifyOutcome {
        bones: back.skeleton.len(),
        vertices: lod.vertices.len(),
        bad_sum,
        zero_weight,
        over4,
    })
}
