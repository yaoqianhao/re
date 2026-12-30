//! 绑定验收：把「看起来没报错」换成可量化的数字。
//!
//! 三条口径：
//!
//! - **骨-表贴合**：每根骨端点到网格表面的最近距离 / 身高。经验阈值
//!   中位 < 2%、单骨 > 15% 视为错绑（历史踩坑：面骨吸到后脑、骨架差 100 倍时校验依然全绿）。
//! - **权重合法性**：零权重顶点数、权重和偏差、单顶点影响数 ≤ 4。
//! - **覆盖**：每根面骨至少吃到 `min_verts` 个顶点，否则表情驱动形同虚设。
use glam::Vec3;
use nh_mesh::{MeshLod, SkinWeights};
use nh_skeleton::Skeleton;

/// 单条验收项。
#[derive(Clone, Debug)]
pub struct Check {
    pub name: String,
    pub pass: bool,
    pub detail: String,
}

impl Check {
    pub fn new(name: &str, pass: bool, detail: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            pass,
            detail: detail.into(),
        }
    }

    /// `名称: PASS/FAIL — 说明`
    pub fn line(&self) -> String {
        format!(
            "{}: {} — {}",
            self.name,
            if self.pass { "PASS" } else { "FAIL" },
            self.detail
        )
    }
}

/// 单根骨的贴合数据。
#[derive(Clone, Debug)]
pub struct BoneFit {
    pub name: String,
    /// 骨端点到表面距离（米）。
    pub gap: f32,
    /// 相对身高比例。
    pub ratio: f32,
}

/// 骨-表贴合报告。
#[derive(Clone, Debug)]
pub struct BoneFitReport {
    pub height: f32,
    pub median_ratio: f32,
    pub p90_ratio: f32,
    /// 超出 `off_body` 阈值的骨（多半是错绑或几何缺失）。
    pub off_body: Vec<String>,
    pub worst: Vec<BoneFit>,
    pub pass: bool,
}

impl BoneFitReport {
    pub fn summary(&self) -> String {
        format!(
            "身高 {:.3} m，骨-表中位 {:.2}% / p90 {:.2}%，离体骨 {} 根",
            self.height,
            self.median_ratio * 100.0,
            self.p90_ratio * 100.0,
            self.off_body.len()
        )
    }
}

/// 权重体检结果。
#[derive(Clone, Debug, Default)]
pub struct WeightAudit {
    pub vertex_count: usize,
    pub zero_weight: usize,
    pub bad_sum: usize,
    pub over_influences: usize,
    /// 面骨吃到顶点的数量（按骨名）。
    pub face_coverage: Vec<(String, usize)>,
    pub faces_without_vertices: Vec<String>,
    /// 面骨承载的总权重份额（面区顶点上非 head 部分），用于判断表情到底有没有权重。
    pub face_share: f32,
}

impl WeightAudit {
    pub fn pass(&self, min_verts: usize) -> bool {
        self.zero_weight == 0
            && self.bad_sum == 0
            && self.over_influences == 0
            && self.face_coverage.iter().all(|(_, n)| *n >= min_verts)
    }

    pub fn summary(&self) -> String {
        let empty = if self.faces_without_vertices.is_empty() {
            "无".to_string()
        } else {
            self.faces_without_vertices.join(",")
        };
        format!(
            "顶点 {}，零权重 {}，和偏差 {}，影响>4 {}，面骨份额 {:.1}%，无顶点面骨 {}",
            self.vertex_count,
            self.zero_weight,
            self.bad_sum,
            self.over_influences,
            self.face_share * 100.0,
            empty
        )
    }
}

/// 身高口径：骨骼顶点 Y 跨度（模型空间，Y-up）。
pub fn skeleton_height(skeleton: &Skeleton) -> f32 {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for (i, _bone) in skeleton.bones().iter().enumerate() {
        let p = skeleton.rest_global_of(i as nh_core::BoneIndex).translation;
        lo = lo.min(p.y);
        hi = hi.max(p.y);
    }
    if hi > lo {
        hi - lo
    } else {
        1.8257
    }
}

/// 量化「骨到底有没有落在几何上」。
///
/// `bones` 为要检查的骨名；`off_body_ratio` 单骨判废阈值（建议 0.15）。
pub fn measure_bone_fit(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    bones: &[&str],
    off_body_ratio: f32,
) -> BoneFitReport {
    let height = skeleton_height(skeleton).max(1e-3);
    let positions: Vec<Vec3> = mesh.vertices.iter().map(|v| v.position).collect();
    let mut indices = Vec::new();
    for s in mesh.sections.iter() {
        indices.extend_from_slice(&s.indices);
    }
    let surface = nh_mesh::SurfaceIndex::build(&positions, &indices).ok();

    let mut fits: Vec<BoneFit> = Vec::new();
    for name in bones {
        let Some(idx) = skeleton.find(name) else {
            continue;
        };
        let p = skeleton.rest_global_of(idx).translation;
        let gap = match surface.as_ref() {
            Some(s) => s.query(p).distance,
            None => f32::INFINITY,
        };
        fits.push(BoneFit {
            name: (*name).to_string(),
            gap,
            ratio: gap / height,
        });
    }

    let mut ratios: Vec<f32> = fits.iter().map(|f| f.ratio).collect();
    ratios.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_ratio = if ratios.is_empty() {
        f32::INFINITY
    } else {
        ratios[ratios.len() / 2]
    };
    let p90_ratio = if ratios.is_empty() {
        f32::INFINITY
    } else {
        ratios[((ratios.len() as f32 * 0.9) as usize).min(ratios.len() - 1)]
    };
    let off_body: Vec<String> = fits
        .iter()
        .filter(|f| f.ratio > off_body_ratio)
        .map(|f| format!("{}({:.1}%)", f.name, f.ratio * 100.0))
        .collect();

    let mut worst = fits.clone();
    worst.sort_by(|a, b| {
        b.ratio
            .partial_cmp(&a.ratio)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    worst.truncate(5);

    let pass = median_ratio < 0.02 && off_body.is_empty();
    BoneFitReport {
        height,
        median_ratio,
        p90_ratio,
        off_body,
        worst,
        pass,
    }
}

/// 权重体检。
pub fn audit_weights(
    mesh: &MeshLod,
    skeleton: &Skeleton,
    weights: &[SkinWeights],
    face_bones: &[String],
    min_verts: usize,
) -> WeightAudit {
    let mut audit = WeightAudit {
        vertex_count: weights.len(),
        ..Default::default()
    };
    let face_idx: Vec<u16> = face_bones.iter().filter_map(|n| skeleton.find(n)).collect();
    let mut counts = vec![0usize; face_bones.len()];
    let mut face_sum = 0f32;
    let _ = mesh;

    for w in weights {
        let sum: f32 = w.iter().map(|i| i.weight).sum();
        if sum <= 1e-6 {
            audit.zero_weight += 1;
        } else if (sum - 1.0).abs() > 1e-3 {
            audit.bad_sum += 1;
        }
        if w.count() > 4 {
            audit.over_influences += 1;
        }
        for inf in w.iter() {
            if let Some(pos) = face_idx.iter().position(|idx| *idx == inf.bone) {
                if inf.weight > 1e-4 {
                    counts[pos] += 1;
                    face_sum += inf.weight;
                }
            }
        }
    }

    audit.face_coverage = face_bones.iter().cloned().zip(counts).collect();
    audit.faces_without_vertices = audit
        .face_coverage
        .iter()
        .filter(|(_, n)| *n < min_verts)
        .map(|(name, n)| format!("{name}({n})"))
        .collect();
    audit.face_share = if weights.is_empty() {
        0.0
    } else {
        face_sum / weights.len() as f32
    };
    audit
}

/// 一次性汇总验收项（CLI/报告用）。
pub fn checks(
    fit: &BoneFitReport,
    audit: &WeightAudit,
    min_verts: usize,
    facing_source: &str,
    facing_confidence: f32,
) -> Vec<Check> {
    vec![
        Check::new("骨-表贴合", fit.pass, fit.summary()),
        Check::new(
            "朝向判据",
            facing_confidence >= 0.9,
            format!("来源 {facing_source}，置信 {facing_confidence:.2}（<0.9 需人工复核）"),
        ),
        Check::new(
            "权重合法性",
            audit.zero_weight == 0 && audit.bad_sum == 0 && audit.over_influences == 0,
            audit.summary(),
        ),
        Check::new(
            "面骨覆盖",
            audit.faces_without_vertices.is_empty(),
            format!(
                "每根面骨至少 {min_verts} 顶点；未达标 {} 根",
                audit.faces_without_vertices.len()
            ),
        ),
    ]
}
