//! 权重设计：面骨权重怎么来、身体权重怎么保住。
//!
//! 两条路线（同一套 `nh-face` 内核，只是「分区」与「核覆盖」的口径不同）：
//!
//! - [`WeightMode::Partition`]：**分区重建**。头部闸门内按解剖面壳收敛顶点集合，
//!   面骨权重按骨段核半径铺、做 Laplacian 平滑、单骨 ≤ `single_cap`，闸门外顶点
//!   逐字节保留原值。适合**导入的、本该有表情的面部网格**（本仓库主线口径）。
//! - [`WeightMode::Kernel`]：**核覆盖**。只按骨段核铺权重，不做面壳收敛，
//!   覆盖更宽但更容易吃到脖子/后脑。适合面骨少、脸型特殊、且已确认闸门口径不适用的模型。
//!
//! 两种模式都遵守三条硬约束：全身 4 影响、权重和归一、身体权重原样保留（闸门外不动）。
use nh_core::BoneIndex;
use nh_face::bake::{
    auto_weight_face, merge_weights_touched, rebuild_face_weights, BakeOptions, RebuildOptions,
};
use nh_face::FaceRig;
use nh_mesh::{MeshLod, SkinWeights};
use nh_skeleton::Skeleton;

/// 权重设计路线。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightMode {
    Partition,
    Kernel,
}

impl WeightMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "partition" | "p" => Some(Self::Partition),
            "kernel" | "k" | "auto" => Some(Self::Kernel),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Partition => "partition",
            Self::Kernel => "kernel",
        }
    }
}

/// 权重设计参数。
#[derive(Clone, Debug)]
pub struct WeightDesignOptions {
    pub mode: WeightMode,
    /// 分区重建参数（`Partition` 模式）。
    pub rebuild: RebuildOptions,
    /// 核覆盖参数（`Kernel` 模式）。
    pub kernel: BakeOptions,
    /// 每顶点保留的身体骨数量（UE 4 影响预算）。
    pub keep_body: usize,
    /// 面骨最少顶点数，低于该值视为覆盖不足。
    pub min_bone_verts: usize,
}

impl Default for WeightDesignOptions {
    fn default() -> Self {
        Self {
            mode: WeightMode::Partition,
            rebuild: RebuildOptions::default(),
            kernel: BakeOptions::default(),
            keep_body: 2,
            min_bone_verts: 8,
        }
    }
}

/// 权重设计的结果统计。
#[derive(Clone, Debug)]
pub struct WeightDesignReport {
    pub mode: String,
    /// 有顶点被改写的数量。
    pub touched_vertices: usize,
    /// 闸门内顶点数（`Partition` 模式），`Kernel` 模式为覆盖顶点数。
    pub region_vertices: usize,
    /// 面骨总数与吃到顶点的面骨数。
    pub face_bones: usize,
    pub covered_face_bones: usize,
    /// 新建权重的落盘前自查：权重和偏差、零权重、影响数超限。
    pub bad_sum: usize,
    pub zero_weight: usize,
    pub over_influences: usize,
    pub notes: Vec<String>,
}

impl WeightDesignReport {
    pub fn summary(&self) -> String {
        format!(
            "模式 {}，改写顶点 {}，参与区 {} 顶点，面骨覆盖 {}/{}，和偏差 {}，零权重 {}，影响>4 {}",
            self.mode,
            self.touched_vertices,
            self.region_vertices,
            self.covered_face_bones,
            self.face_bones,
            self.bad_sum,
            self.zero_weight,
            self.over_influences
        )
    }
}

/// 按选定路线重算面骨权重，返回新权重与统计。
///
/// `skeleton` 必须是**已经完成面骨几何适配**的骨架（见
/// [`crate::face_fit::apply_plan`]），否则算出来的核半径会落在错位的位置上。
pub fn design_face_weights(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    rig: &FaceRig,
    original: &[SkinWeights],
    opts: &WeightDesignOptions,
) -> (Vec<SkinWeights>, WeightDesignReport) {
    let mut notes = Vec::new();
    let mut rebuild = opts.rebuild;
    rebuild.keep_body = opts.keep_body;
    let face_bones: Vec<String> = rig.bindings.iter().map(|b| b.name.clone()).collect();

    let face_idx: Vec<BoneIndex> = rig.bindings.iter().map(|b| b.bone).collect();
    let merged: Vec<SkinWeights> = match opts.mode {
        WeightMode::Partition => {
            let pw = rebuild_face_weights(mesh, skeleton, rig, original, &rebuild);
            notes.push(format!(
                "分区重建：核 {} 个，闸门内 {} 顶点，权重覆盖 {} 顶点，骨架 {} 骨",
                pw.kernels.len(),
                pw.stats.gate_inside,
                pw.stats.covered,
                skeleton.bones().len()
            ));
            pw.merge_capped(original, rebuild.keep_body, rebuild.single_cap)
        }
        WeightMode::Kernel => {
            let fw = auto_weight_face(mesh, skeleton, rig, &opts.kernel);
            notes.push(format!(
                "核覆盖：面骨 {} 根生效，覆盖 {} 顶点",
                fw.bones_used, fw.covered
            ));
            merge_weights_touched(original, &fw, &face_idx, opts.keep_body)
        }
    };

    // 落盘前自查
    let mut touched = 0usize;
    let mut bad_sum = 0usize;
    let mut zero_weight = 0usize;
    let mut over_influences = 0usize;
    for (i, w) in merged.iter().enumerate() {
        let sum: f32 = w.iter().map(|x| x.weight).sum();
        if sum <= 1e-6 {
            zero_weight += 1;
        } else if (sum - 1.0).abs() > 1e-3 {
            bad_sum += 1;
        }
        if w.count() > 4 {
            over_influences += 1;
        }
        let changed = match original.get(i) {
            Some(o) => {
                o.count() != w.count()
                    || o.iter()
                        .zip(w.iter())
                        .any(|(a, b)| a.bone != b.bone || (a.weight - b.weight).abs() > 1e-6)
            }
            None => true,
        };
        if changed {
            touched += 1;
        }
    }

    let mut covered = 0usize;
    for b in face_bones.iter() {
        let Some(idx) = skeleton.find(b) else {
            continue;
        };
        let n = merged
            .iter()
            .filter(|w| w.iter().any(|inf| inf.bone == idx && inf.weight > 1e-4))
            .count();
        if n >= opts.min_bone_verts {
            covered += 1;
        } else {
            notes.push(format!(
                "面骨 `{b}` 仅 {n} 个顶点（< {}）",
                opts.min_bone_verts
            ));
        }
    }

    let report = WeightDesignReport {
        mode: opts.mode.as_str().to_string(),
        touched_vertices: touched,
        region_vertices: mesh.vertices.len(),
        face_bones: face_bones.len(),
        covered_face_bones: covered,
        bad_sum,
        zero_weight,
        over_influences,
        notes,
    };
    (merged, report)
}
