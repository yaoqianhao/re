//! P3-4：`extras.neohuman.p3_expression` 私有协议段（表情自托管，schema `nh-expr/1`）。
//!
//! 为什么要有独立一段：表情链路（面骨权重分区 → 形态键场 → 曲线语义 → 幅度包络）跨了
//! 三个 crate、十几个可调口径，下游（UE 侧 / 美术 / 回归脚本）拿到一个 GLB 后必须能回答
//! 三个问题——**这套形变是谁生成的、用什么口径生成的、它的量级落在哪**。把答案塞进
//! 既有的 `face_shape` / `morph_schema` 里会污染它们的语义（那些是"参数"不是"血缘"），
//! 所以协议单开一段，平级并列在 `extras.neohuman` 下。
//!
//! 三条硬约束（对应方案稿 §8.3 契约）：
//!
//! 1. **幂等**：同一份配方重复 apply，除 `stats`（实测统计，随网格走）外逐字节一致；
//! 2. **不越界**：只动 `p3_expression` 一个子键，`face_shape` / `body_shape` / `wardrobe` /
//!    `morph_schema` / `vendor_tag` 等兄弟键原样保留。因此**全部**写入走
//!    [`crate::extras`] 的子键级读改写，禁止 `json["extras"]["neohuman"] = ...` 整体赋值
//!    （那会清空全部兄弟键，见方案稿 §0.3 D0 记录的缺陷）；
//! 3. **来源可溯**：`weights.rev` + `morph_src` 能唯一还原这套形变的来源，缺任一项视为
//!    不可溯（[`P3Expression::is_traceable`]）。
//!
//! 前向兼容与降级各有一条口子：
//!
//! - 段内出现**本版本不认识的子键**时原样保留（读时忽略、写时不动），高版本写的段被低版本
//!   工具重写不会丢字段；
//! - 段**缺失**或不是对象时 [`read`] 返回 `None`，调用方走 [`read_or_legacy`] 拿到
//!   旧行为默认值（`morph_src = procedural`、统计全 0），**不 panic**——老资产照旧能跑。

use glam::Vec3;
use nh_face::{
    summarize_shape_keys, BakeOptions, CurveLayer, RebuildOptions, RebuildStats, LOBE_KERNEL,
};
use nh_mesh::{MeshLod, MorphTarget};
use serde_json::{json, Value};

use crate::extras;

/// `extras.neohuman` 下的段名。
pub const P3_EXPRESSION_KEY: &str = "p3_expression";

/// 本段 schema 版本。结构变更必须同时升版本并保留旧版本读取路径。
pub const P3_EXPRESSION_SCHEMA: &str = "nh-expr/1";

/// `semantic` 子段版本（曲线语义层缓存格式）。
pub const P3_SEMANTIC_SCHEMA: &str = "nh-expr-semantic/1";

/// 权重分区遮罩版本号：`nh-face/partition@8` = 8 个面区。
pub const P3_PARTITION_MASK: &str = "nh-face/partition@8";

/// 自动权重（P2 单核最近邻）实现的版本标签。
pub const WEIGHTS_REV_AUTO: &str = "auto-v1";

/// 分区重建权重（P3-1）实现的版本标签。
pub const WEIGHTS_REV_PARTITION: &str = "partition-v1";

/// 每顶点面骨影响数上限（UE 4 影响预算，分区重建合并时使用）。
pub const DEFAULT_MAX_INFLUENCES: usize = 4;

/// 参与半径实测的最少受影响顶点数。
///
/// 只动 1~2 个顶点的键没有「半径」可言（质心就是那几个顶点本身，距离恒为 0），
/// 放进来会把 `r_min_mm` 拉到 0，让下游误以为存在一个退化成点的影响域。
pub const MIN_RADIUS_VERTS: usize = 3;

/// 本段必须齐全的 6 个子键（契约测试逐个点名）。
pub const P3_SUBKEYS: [&str; 6] = [
    "schema",
    "weights",
    "bands",
    "semantic",
    "morph_src",
    "stats",
];

// ===========================================================================
// weights：谁刷的权重、刷在多大范围、覆盖多少顶点
// ===========================================================================

/// 面骨权重来源与口径。
///
/// 两条实现路线字段不完全重合，因此「某路线没有的概念」用 `Option` 而非补 0——补 0 会在
/// 下游被读成"真的把上限设成了 0"。
#[derive(Clone, Debug, PartialEq)]
pub struct WeightsSection {
    /// 实现版本（唯一还原用）。
    pub rev: String,
    /// 实现名：`auto_weight_face` / `partition_rebuild`。
    pub impl_name: String,
    /// 单顶点头部权重上限（分区重建才有）。
    pub head_max: Option<f32>,
    /// 单骨权重上限（分区重建才有）。
    pub bone_cap: Option<f32>,
    /// 过渡带区间（分区重建才有）。
    pub band: Option<[f32; 2]>,
    /// 每顶点保留影响数。
    pub max_influences: usize,
    /// 权重截断阈值。
    pub cutoff: f32,
    /// 半径下限（毫米）。
    pub min_radius_mm: Option<f32>,
    /// 半径倍率。
    pub falloff: Option<f32>,
    /// 分区遮罩版本（分区重建才有）。
    pub region_mask: Option<String>,
    /// ROI 顶点数（分区重建才有）。
    pub roi_vertices: Option<usize>,
    /// ROI 内实际受面骨影响的顶点数（分区重建才有；验收线：占 ROI ≥98%）。
    pub roi_covered: Option<usize>,
    /// 落在头部闸门内的顶点数（分区重建才有；重建的作用域，不是 ROI）。
    pub gate_inside: Option<usize>,
    /// 实际被权重覆盖的顶点数。
    pub covered_vertices: usize,
    /// 网格总顶点数。
    pub total_vertices: usize,
}

impl WeightsSection {
    /// emit 主链路用的自动权重（[`nh_face::auto_weight_face`]）口径。
    pub fn from_bake(opts: &BakeOptions, covered: usize, total: usize) -> Self {
        Self {
            rev: WEIGHTS_REV_AUTO.to_string(),
            impl_name: "auto_weight_face".to_string(),
            head_max: None,
            bone_cap: None,
            band: None,
            max_influences: opts.max_influences,
            cutoff: opts.cutoff,
            min_radius_mm: Some(opts.min_radius * 1000.0),
            falloff: Some(opts.falloff),
            region_mask: None,
            roi_vertices: None,
            roi_covered: None,
            gate_inside: None,
            covered_vertices: covered,
            total_vertices: total,
        }
    }

    /// P3-1 分区重建（[`nh_face::rebuild_face_weights`]）口径。
    pub fn from_rebuild(opts: &RebuildOptions, stats: &RebuildStats, total: usize) -> Self {
        Self {
            rev: WEIGHTS_REV_PARTITION.to_string(),
            impl_name: "partition_rebuild".to_string(),
            head_max: Some(opts.head_max),
            bone_cap: Some(opts.single_cap),
            band: Some([opts.band.0, opts.band.1]),
            // 分区重建按「每顶点 ≤ 4 影响」的 UE 预算合并（见 `RebuildOptions::keep_body` 注释），
            // 结构体本身不存这个数，故取契约常量而非另造一个可调字段。
            max_influences: DEFAULT_MAX_INFLUENCES,
            cutoff: opts.band.0,
            min_radius_mm: Some(opts.radius_min * 1000.0),
            falloff: Some(opts.radius_scale),
            region_mask: Some(P3_PARTITION_MASK.to_string()),
            roi_vertices: Some(stats.roi_vertices),
            roi_covered: Some(stats.roi_covered),
            gate_inside: Some(stats.gate_inside),
            covered_vertices: stats.covered,
            total_vertices: total.max(stats.vertices),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = json!({
            "rev": self.rev,
            "impl": self.impl_name,
            "max_influences": self.max_influences,
            "cutoff": round4(self.cutoff),
            "covered_vertices": self.covered_vertices,
            "total_vertices": self.total_vertices,
        });
        let o = m.as_object_mut().expect("weights 必为对象");
        if let Some(v) = self.head_max {
            o.insert("head_max".into(), json!(round4(v)));
        }
        if let Some(v) = self.bone_cap {
            o.insert("bone_cap".into(), json!(round4(v)));
        }
        if let Some(b) = self.band {
            o.insert("band".into(), json!([round4(b[0]), round4(b[1])]));
        }
        if let Some(v) = self.min_radius_mm {
            o.insert("r_min_mm".into(), json!(round4(v)));
        }
        if let Some(v) = self.falloff {
            o.insert("falloff".into(), json!(round4(v)));
        }
        if let Some(v) = &self.region_mask {
            o.insert("region_mask".into(), json!(v));
        }
        if let Some(v) = self.roi_vertices {
            o.insert("roi_vertices".into(), json!(v));
        }
        if let Some(v) = self.roi_covered {
            o.insert("roi_covered".into(), json!(v));
        }
        if let Some(v) = self.gate_inside {
            o.insert("gate_inside".into(), json!(v));
        }
        m
    }

    fn from_json(v: &Value) -> Self {
        let band = v["band"]
            .as_array()
            .and_then(|a| Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32]));
        Self {
            rev: str_of(&v["rev"]).unwrap_or_else(|| "unknown".to_string()),
            impl_name: str_of(&v["impl"]).unwrap_or_else(|| "unknown".to_string()),
            head_max: f32_of(&v["head_max"]),
            bone_cap: f32_of(&v["bone_cap"]),
            band,
            max_influences: v["max_influences"].as_u64().unwrap_or(0) as usize,
            cutoff: f32_of(&v["cutoff"]).unwrap_or(0.0),
            min_radius_mm: f32_of(&v["r_min_mm"]),
            falloff: f32_of(&v["falloff"]),
            region_mask: str_of(&v["region_mask"]),
            roi_vertices: v["roi_vertices"].as_u64().map(|x| x as usize),
            roi_covered: v["roi_covered"].as_u64().map(|x| x as usize),
            gate_inside: v["gate_inside"].as_u64().map(|x| x as usize),
            covered_vertices: v["covered_vertices"].as_u64().unwrap_or(0) as usize,
            total_vertices: v["total_vertices"].as_u64().unwrap_or(0) as usize,
        }
    }
}

// ===========================================================================
// bands：形变场的影响半径带（实测，不是配置声明）
// ===========================================================================

/// 形态键形变场的影响半径带。
///
/// 数值来自**实测**而非配置声明：每个 `shape_*` 的影响顶点集到其位移加权质心的距离分布
/// 取 P90 作为该键的半径，跨键取 min/max。之所以实测，是因为 `Lobe` 的半径由
/// `SurfaceProbe` 按面部尺寸派生，没有一份写在代码里的"12mm~35mm"常量可抄——照抄方案稿
/// 的示例值会让"来源可溯"变成伪造。
#[derive(Clone, Debug, PartialEq)]
pub struct BandsSection {
    /// 内核标签，与 [`nh_face::shape_field::Lobe::weight`] 严格对应。
    pub kernel: String,
    /// 跨键最小影响半径（毫米）。
    pub r_min_mm: f32,
    /// 跨键最大影响半径（毫米）。
    pub r_max_mm: f32,
    /// 权重截断线：紧凑支撑下半径外权重恒 0，故为 0.0。
    pub cutoff: f32,
    /// delta 场邻接平滑轮数（当前实现不做平滑，为 0）。
    pub smooth_passes: usize,
    /// 实测口径说明，写给下游看「这俩数怎么来的」。
    pub metric: String,
    /// P3-2 A 稿衰减带的落账：`None` = 历史 `poly4` 核（关态），JSON 里**不出现**该键。
    pub band: Option<BandLedger>,
}

/// P3-2 A 稿衰减带的落账内容（只在 `--p3-band` 开态出现）。
///
/// 与 [`BandsSection`] 的分工：外层 `kernel` / `cutoff` / `smooth_passes` 是「这批形态键
/// 用的什么核」，本结构补的是「这套核过没过 F2、差在哪」——逐键行原样落盘，下游回归脚本
/// 不必重跑 `nh emit` 就能判断某个键是「顶点数不够」还是「峰值超限」。
#[derive(Clone, Debug, PartialEq)]
pub struct BandLedger {
    /// 衰减带实现版本，与 `nh_face::band::BAND_REV` 一致。
    pub rev: String,
    /// 内核标签，与 `nh_face::band::BAND_KERNEL` 一致。
    pub kernel: String,
    /// 实测边中位边长（毫米），`R1` 的取值来源。
    pub edge_median_mm: f32,
    /// delta 场邻接平滑轮数。
    pub smooth_passes: usize,
    /// F2 要求达标的键数下限。
    pub need_keys: usize,
    /// ≥60 顶点的键数。
    pub keys_moved_ok: usize,
    /// 峰值落 1.5–4.0mm 的键数。
    pub keys_peak_ok: usize,
    /// 边缘梯度 ≤1.2mm/15mm 的键数。
    pub keys_gradient_ok: usize,
    /// 三项齐过的键数。
    pub keys_all_ok: usize,
    /// F2 总判（三条各 ≥18 键且无反向违约）。
    pub passed: bool,
    /// 逐键体检行。
    pub rows: Vec<BandRow>,
}

/// 单键体检行（落账用，字段与 `nh_face::band::BandKeyStat` 一一对应）。
#[derive(Clone, Debug, PartialEq)]
pub struct BandRow {
    /// 键名。
    pub name: String,
    /// 非零位移顶点数。
    pub moved: usize,
    /// 峰值位移（毫米）。
    pub peak_mm: f32,
    /// 边缘梯度（毫米 / 15mm）。
    pub gradient_mm: f32,
    /// 本次 `A0_eff`（毫米）。
    pub amplitude_mm: f32,
    /// `R0` 区间（毫米）。
    pub r0_mm: (f32, f32),
    /// `R1` 区间（毫米）。
    pub r1_mm: (f32, f32),
    /// 三项是否齐过。
    pub ok: bool,
    /// 未达标原因（空串 = 全过）。
    pub why: String,
}

impl BandLedger {
    /// 由实测报告 + 本次实参构造。
    pub fn from_report(
        report: &nh_face::band::BandReport,
        opts: &nh_face::band::BandOptions,
    ) -> Self {
        let _ = opts; // 实参已由外层 `bands.metric` 记录，这里保持签名对称留作扩展。
        Self {
            rev: report.rev.clone(),
            kernel: report.kernel.clone(),
            edge_median_mm: report.edge_median_mm,
            smooth_passes: report.smooth_passes,
            need_keys: report.need_keys,
            keys_moved_ok: report.keys_moved_ok,
            keys_peak_ok: report.keys_peak_ok,
            keys_gradient_ok: report.keys_gradient_ok,
            keys_all_ok: report.keys_all_ok,
            passed: report.passed(),
            rows: report
                .rows
                .iter()
                .map(|r| BandRow {
                    name: r.name.clone(),
                    moved: r.moved,
                    peak_mm: r.peak_mm,
                    gradient_mm: r.gradient_mm,
                    amplitude_mm: r.amplitude_mm,
                    r0_mm: r.r0_mm,
                    r1_mm: r.r1_mm,
                    ok: r.all_ok(),
                    why: r.failure_reason(),
                })
                .collect(),
        }
    }

    /// 落盘 JSON。
    pub fn to_json(&self) -> Value {
        json!({
            "rev": self.rev,
            "kernel": self.kernel,
            "edge_median_mm": round4(self.edge_median_mm),
            "smooth_passes": self.smooth_passes,
            "need_keys": self.need_keys,
            "keys_moved_ok": self.keys_moved_ok,
            "keys_peak_ok": self.keys_peak_ok,
            "keys_gradient_ok": self.keys_gradient_ok,
            "keys_all_ok": self.keys_all_ok,
            "passed": self.passed,
            "rows": self
                .rows
                .iter()
                .map(|r| {
                    json!({
                        "name": r.name,
                        "moved": r.moved,
                        "peak_mm": round4(r.peak_mm),
                        "gradient_mm": round4(r.gradient_mm),
                        "amplitude_mm": round4(r.amplitude_mm),
                        "r0_mm": [round4(r.r0_mm.0), round4(r.r0_mm.1)],
                        "r1_mm": [round4(r.r1_mm.0), round4(r.r1_mm.1)],
                        "ok": r.ok,
                        "why": r.why,
                    })
                })
                .collect::<Vec<_>>(),
        })
    }
}

/// 实测口径字符串。
pub const BAND_METRIC: &str = "moved_vertices_p90_radius_to_displacement_centroid@shape_keys";

impl BandsSection {
    /// 无形态键时的空带。
    pub fn empty() -> Self {
        Self {
            kernel: LOBE_KERNEL.to_string(),
            r_min_mm: 0.0,
            r_max_mm: 0.0,
            cutoff: 0.0,
            smooth_passes: 0,
            metric: BAND_METRIC.to_string(),
            band: None,
        }
    }

    /// 由真实烘焙产物实测半径带。
    pub fn measured(targets: &[MorphTarget], mesh: &MeshLod) -> Self {
        let mut lo = f32::INFINITY;
        let mut hi: f32 = 0.0;
        let mut any = false;
        for t in targets {
            if let Some(r) = target_radius_mm(t, mesh) {
                lo = lo.min(r);
                hi = hi.max(r);
                any = true;
            }
        }
        if !any {
            return Self::empty();
        }
        Self {
            kernel: LOBE_KERNEL.to_string(),
            r_min_mm: round4f(lo),
            r_max_mm: round4f(hi),
            cutoff: 0.0,
            smooth_passes: 0,
            metric: BAND_METRIC.to_string(),
            band: None,
        }
    }

    /// 叠加 P3-2 A 稿衰减带的落账（开态专用）。
    ///
    /// 三件事：① 把 `kernel` / `cutoff` / `smooth_passes` 从「历史 poly4 无平滑」改写成本次
    /// 实参，避免出现「用 exp 核生成了几何，落账却写 poly4」的口径错位；② `metric` 保留实测
    /// 口径并追加逐键体检摘要，回答「这套核过没过 F2」；③ 逐键行进 [`BandLedger`]。
    pub fn with_band(
        mut self,
        report: &nh_face::band::BandReport,
        opts: &nh_face::band::BandOptions,
    ) -> Self {
        self.kernel = report.kernel.clone();
        self.cutoff = opts.kernel_cutoff;
        self.smooth_passes = report.smooth_passes;
        self.metric = format!("{BAND_METRIC}；{} 实参：{}", report.rev, opts.summary());
        self.band = Some(BandLedger::from_report(report, opts));
        self
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "kernel": self.kernel,
            "r_min_mm": round4(self.r_min_mm),
            "r_max_mm": round4(self.r_max_mm),
            "cutoff": round4(self.cutoff),
            "smooth_passes": self.smooth_passes,
            "metric": self.metric,
        });
        // 关态不写该键：`p3_expression` 的关态产物必须与 18b901c 逐字节一致。
        if let Some(band) = &self.band {
            v["band"] = band.to_json();
        }
        v
    }

    fn from_json(v: &Value) -> Self {
        Self {
            kernel: str_of(&v["kernel"]).unwrap_or_else(|| "unknown".to_string()),
            r_min_mm: f32_of(&v["r_min_mm"]).unwrap_or(0.0),
            r_max_mm: f32_of(&v["r_max_mm"]).unwrap_or(0.0),
            cutoff: f32_of(&v["cutoff"]).unwrap_or(0.0),
            smooth_passes: v["smooth_passes"].as_u64().unwrap_or(0) as usize,
            metric: str_of(&v["metric"]).unwrap_or_else(|| BAND_METRIC.to_string()),
            // 本版本不认识的 `band` 子键也照读（前向兼容）；缺省 `None`（关态 / 旧资产）。
            band: v["band"].is_object().then(|| BandLedger {
                rev: str_of(&v["band"]["rev"]).unwrap_or_else(|| "unknown".to_string()),
                kernel: str_of(&v["band"]["kernel"]).unwrap_or_else(|| "unknown".to_string()),
                edge_median_mm: f32_of(&v["band"]["edge_median_mm"]).unwrap_or(0.0),
                smooth_passes: v["band"]["smooth_passes"].as_u64().unwrap_or(0) as usize,
                need_keys: v["band"]["need_keys"].as_u64().unwrap_or(0) as usize,
                keys_moved_ok: v["band"]["keys_moved_ok"].as_u64().unwrap_or(0) as usize,
                keys_peak_ok: v["band"]["keys_peak_ok"].as_u64().unwrap_or(0) as usize,
                keys_gradient_ok: v["band"]["keys_gradient_ok"].as_u64().unwrap_or(0) as usize,
                keys_all_ok: v["band"]["keys_all_ok"].as_u64().unwrap_or(0) as usize,
                passed: v["band"]["passed"].as_bool().unwrap_or(false),
                rows: v["band"]["rows"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|r| BandRow {
                                name: str_of(&r["name"]).unwrap_or_default(),
                                moved: r["moved"].as_u64().unwrap_or(0) as usize,
                                peak_mm: f32_of(&r["peak_mm"]).unwrap_or(0.0),
                                gradient_mm: f32_of(&r["gradient_mm"]).unwrap_or(0.0),
                                amplitude_mm: f32_of(&r["amplitude_mm"]).unwrap_or(0.0),
                                r0_mm: (
                                    r["r0_mm"][0].as_f64().unwrap_or(0.0) as f32,
                                    r["r0_mm"][1].as_f64().unwrap_or(0.0) as f32,
                                ),
                                r1_mm: (
                                    r["r1_mm"][0].as_f64().unwrap_or(0.0) as f32,
                                    r["r1_mm"][1].as_f64().unwrap_or(0.0) as f32,
                                ),
                                ok: r["ok"].as_bool().unwrap_or(false),
                                why: str_of(&r["why"]).unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
        }
    }
}

/// 单个 target 的影响半径（毫米）：受影响顶点到位移加权质心的 P90 距离。
///
/// 无受影响顶点时返回 `None`（该键在本网格上为空，不该进统计）。
pub fn target_radius_mm(target: &MorphTarget, mesh: &MeshLod) -> Option<f32> {
    let mut sum = Vec3::ZERO;
    let mut wsum = 0.0f32;
    for (d, v) in target.deltas.iter().zip(mesh.vertices.iter()) {
        let w = d.position.length();
        if w * w > 1e-12 {
            sum += v.position * w;
            wsum += w;
        }
    }
    if wsum <= 0.0 {
        return None;
    }
    let center = sum / wsum;
    let mut dists: Vec<f32> = target
        .deltas
        .iter()
        .zip(mesh.vertices.iter())
        .filter(|(d, _)| d.position.length_squared() > 1e-12)
        .map(|(_, v)| (v.position - center).length())
        .collect();
    if dists.len() < MIN_RADIUS_VERTS {
        return None;
    }
    dists.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((dists.len() - 1) as f32 * 0.9).round() as usize;
    Some(dists[idx.min(dists.len() - 1)] * 1000.0)
}

// ===========================================================================
// semantic：曲线语义层缓存（P3-3 产物落账）
// ===========================================================================

/// 曲线语义层摘要。
#[derive(Clone, Debug, PartialEq)]
pub struct SemanticSection {
    pub schema: String,
    /// 语义旋钮数。
    pub knobs: usize,
    /// 曲线类型标签，多种混合时以 `+` 连接（如 `smoothstep+bezier`）。
    pub curve: String,
    /// 包络合成方式。
    pub env: String,
    /// 叠加幅度上限（毫米）。
    pub max_stacked_mm: f32,
    /// 语义合并后的通道组（每组一个合成通道）。
    pub merged_channels: Vec<Vec<String>>,
}

impl SemanticSection {
    /// 从 P3-3 的曲线层摘要。
    pub fn from_curve_layer(layer: &CurveLayer) -> Self {
        let mut tags: Vec<&'static str> = layer.knobs().iter().map(|k| k.curve.tag()).collect();
        tags.sort_unstable();
        tags.dedup();
        let curve = if tags.is_empty() {
            "none".to_string()
        } else {
            tags.join("+")
        };
        let merged_channels: Vec<Vec<String>> = layer
            .composites()
            .iter()
            .map(|c| c.members.iter().map(|m| m.to_string()).collect())
            .collect();
        Self {
            schema: P3_SEMANTIC_SCHEMA.to_string(),
            knobs: layer.knobs().len(),
            curve,
            env: "sum_abs".to_string(),
            max_stacked_mm: nh_face::DEFAULT_MAX_STACKED * 1000.0,
            merged_channels,
        }
    }

    /// 无曲线语义层时的旧行为占位（版本字段留全，计数为 0）。
    pub fn legacy() -> Self {
        Self {
            schema: P3_SEMANTIC_SCHEMA.to_string(),
            knobs: 0,
            curve: "none".to_string(),
            env: "sum_abs".to_string(),
            max_stacked_mm: nh_face::DEFAULT_MAX_STACKED * 1000.0,
            merged_channels: Vec::new(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": self.schema,
            "knobs": self.knobs,
            "curve": self.curve,
            "env": self.env,
            "max_stacked_mm": round4(self.max_stacked_mm),
            "merged_channels": self.merged_channels,
        })
    }

    fn from_json(v: &Value) -> Self {
        let merged_channels = v["merged_channels"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| {
                        g.as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|x| x.as_str().map(str::to_string))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Self {
            schema: str_of(&v["schema"]).unwrap_or_else(|| P3_SEMANTIC_SCHEMA.to_string()),
            knobs: v["knobs"].as_u64().unwrap_or(0) as usize,
            curve: str_of(&v["curve"]).unwrap_or_else(|| "none".to_string()),
            env: str_of(&v["env"]).unwrap_or_else(|| "sum_abs".to_string()),
            max_stacked_mm: f32_of(&v["max_stacked_mm"]).unwrap_or(0.0),
            merged_channels,
        }
    }
}

// ===========================================================================
// stats：本次烘焙的实测统计（唯一允许随配方重复执行而变化的段）
// ===========================================================================

/// 形态键影响规模统计。
#[derive(Clone, Debug, PartialEq)]
pub struct StatsSection {
    /// 受影响顶点数的中位数。
    pub moved_p50: usize,
    /// 峰值位移中位数（毫米）。
    pub peak_mm_p50: f32,
    /// 身体顶点最大泄漏（毫米），应为 0。
    pub body_leak_mm: f32,
    /// 因叠加预算被压缩的顶点数。
    pub clamped_vertices: usize,
}

impl StatsSection {
    pub fn zero() -> Self {
        Self {
            moved_p50: 0,
            peak_mm_p50: 0.0,
            body_leak_mm: 0.0,
            clamped_vertices: 0,
        }
    }

    /// 由真实形态键产物统计（[`nh_face::summarize_shape_keys`] 是同一份口径）。
    pub fn from_shape_keys(
        targets: &[MorphTarget],
        body_leak_mm: f32,
        clamped_vertices: usize,
    ) -> Self {
        let rows = summarize_shape_keys(targets);
        if rows.is_empty() {
            return Self {
                moved_p50: 0,
                peak_mm_p50: 0.0,
                body_leak_mm: round4f(body_leak_mm),
                clamped_vertices,
            };
        }
        let mut moved: Vec<usize> = rows.iter().map(|r| r.2).collect();
        let mut peaks: Vec<f32> = rows.iter().map(|r| r.1).collect();
        moved.sort_unstable();
        peaks.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        Self {
            moved_p50: moved[moved.len() / 2],
            peak_mm_p50: round4f(peaks[peaks.len() / 2]),
            body_leak_mm: round4f(body_leak_mm),
            clamped_vertices,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "moved_p50": self.moved_p50,
            "peak_mm_p50": round4(self.peak_mm_p50),
            "body_leak_mm": round4(self.body_leak_mm),
            "clamped_vertices": self.clamped_vertices,
        })
    }

    fn from_json(v: &Value) -> Self {
        Self {
            moved_p50: v["moved_p50"].as_u64().unwrap_or(0) as usize,
            peak_mm_p50: f32_of(&v["peak_mm_p50"]).unwrap_or(0.0),
            body_leak_mm: f32_of(&v["body_leak_mm"]).unwrap_or(0.0),
            clamped_vertices: v["clamped_vertices"].as_u64().unwrap_or(0) as usize,
        }
    }
}

// ===========================================================================
// 段整体
// ===========================================================================

/// `extras.neohuman.p3_expression` 的完整内容。
#[derive(Clone, Debug, PartialEq)]
pub struct P3Expression {
    pub schema: String,
    pub weights: WeightsSection,
    pub bands: BandsSection,
    pub semantic: SemanticSection,
    /// 形变来源 id（`procedural` / `sculpt`），与 [`nh_face::MorphSource`] 的 `id()` 同源。
    pub morph_src: String,
    pub stats: StatsSection,
}

impl P3Expression {
    pub fn build(
        weights: WeightsSection,
        bands: BandsSection,
        semantic: SemanticSection,
        morph_src: impl Into<String>,
        stats: StatsSection,
    ) -> Self {
        Self {
            schema: P3_EXPRESSION_SCHEMA.to_string(),
            weights,
            bands,
            semantic,
            morph_src: morph_src.into(),
            stats,
        }
    }

    /// 缺键降级用的旧行为默认值：`morph_src = procedural`，统计全 0，**不 panic**。
    pub fn legacy() -> Self {
        Self {
            schema: P3_EXPRESSION_SCHEMA.to_string(),
            weights: WeightsSection {
                rev: "legacy".to_string(),
                impl_name: "unknown".to_string(),
                head_max: None,
                bone_cap: None,
                band: None,
                max_influences: 0,
                cutoff: 0.0,
                min_radius_mm: None,
                falloff: None,
                region_mask: None,
                roi_vertices: None,
                roi_covered: None,
                gate_inside: None,
                covered_vertices: 0,
                total_vertices: 0,
            },
            bands: BandsSection::empty(),
            semantic: SemanticSection::legacy(),
            morph_src: nh_face::SOURCE_ID_PROCEDURAL.to_string(),
            stats: StatsSection::zero(),
        }
    }

    /// 来源是否可溯：`weights.rev` 与 `morph_src` 都必须是有内容的具体实现标签。
    pub fn is_traceable(&self) -> bool {
        let rev_ok = !self.weights.rev.is_empty()
            && self.weights.rev != "unknown"
            && self.weights.rev != "legacy";
        let src_ok = !self.morph_src.is_empty() && self.morph_src != "unknown";
        rev_ok && src_ok
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": self.schema,
            "weights": self.weights.to_json(),
            "bands": self.bands.to_json(),
            "semantic": self.semantic.to_json(),
            "morph_src": self.morph_src,
            "stats": self.stats.to_json(),
        })
    }

    fn from_json(v: &Value) -> Self {
        Self {
            schema: str_of(&v["schema"]).unwrap_or_else(|| P3_EXPRESSION_SCHEMA.to_string()),
            weights: WeightsSection::from_json(&v["weights"]),
            bands: BandsSection::from_json(&v["bands"]),
            semantic: SemanticSection::from_json(&v["semantic"]),
            morph_src: str_of(&v["morph_src"]).unwrap_or_else(|| "unknown".to_string()),
            stats: StatsSection::from_json(&v["stats"]),
        }
    }
}

/// 读段：缺失 / 非对象时返回 `None`（调用方决定降级，本函数绝不 panic）。
pub fn read(json: &Value) -> Option<P3Expression> {
    let v = extras::get(json, P3_EXPRESSION_KEY)?;
    if !v.is_object() {
        return None;
    }
    Some(P3Expression::from_json(v))
}

/// 读段 + 降级：缺失时给旧行为默认值。下游一律用这个入口，保证老资产照旧能跑。
pub fn read_or_legacy(json: &Value) -> P3Expression {
    read(json).unwrap_or_else(P3Expression::legacy)
}

/// 写段：子键级读改写，**保留段内未知子键**（前向兼容）与全部兄弟键。
///
/// 同配方重复调用逐字节幂等——除 `stats` 由调用方按实测填充外，本函数不做任何时间戳 /
/// 随机数注入。
pub fn write(json: &mut Value, expr: &P3Expression) {
    let mut section = extras::get(json, P3_EXPRESSION_KEY)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(incoming) = expr.to_json().as_object() {
        for (k, v) in incoming {
            section.insert(k.clone(), v.clone());
        }
    }
    extras::set(json, P3_EXPRESSION_KEY, Value::Object(section));
}

/// 删段：只摘自己这一键，兄弟键原样保留。
pub fn remove(json: &mut Value) -> nh_core::Result<Option<Value>> {
    extras::remove(json, P3_EXPRESSION_KEY)
}

/// 段内 6 个契约子键是否齐全（自检用）。
pub fn has_all_subkeys(json: &Value) -> bool {
    match extras::get(json, P3_EXPRESSION_KEY).and_then(Value::as_object) {
        Some(m) => P3_SUBKEYS.iter().all(|k| m.contains_key(*k)),
        None => false,
    }
}

// ===========================================================================
// 小工具
// ===========================================================================

/// 统一保留 4 位小数：避免 f32 → f64 的尾数噪音把"幂等"变成"每次差一点"。
fn round4(v: f32) -> f64 {
    (v as f64 * 10000.0).round() / 10000.0
}

/// 同 [`round4`]，但返回 f32：结构体内部也先对齐到 4 位，保证读写往返 `PartialEq` 成立。
fn round4f(v: f32) -> f32 {
    round4(v) as f32
}

fn str_of(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn f32_of(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with_siblings() -> Value {
        json!({
            "extras": {
                "neohuman": {
                    "schema": "nh-asset/3",
                    "face_shape": { "schema": "nh-face/1", "bones": { "jaw": 0.4 } },
                    "body_shape": { "schema": "nh-body", "height": 1.83 },
                    "wardrobe": { "schema": "nh-recipe/1", "items": [] },
                    "morph_schema": "nh-morph/1",
                    "vendor_tag": "keep-me",
                }
            }
        })
    }

    fn sample() -> P3Expression {
        let opts = BakeOptions::default();
        P3Expression::build(
            WeightsSection::from_bake(&opts, 198, 23309),
            BandsSection {
                kernel: LOBE_KERNEL.to_string(),
                r_min_mm: 12.0,
                r_max_mm: 35.0,
                cutoff: 0.0,
                smooth_passes: 0,
                metric: BAND_METRIC.to_string(),
                band: None,
            },
            SemanticSection::legacy(),
            nh_face::SOURCE_ID_PROCEDURAL,
            StatsSection {
                moved_p50: 512,
                peak_mm_p50: 3.0,
                body_leak_mm: 0.0,
                clamped_vertices: 0,
            },
        )
    }

    #[test]
    fn write_keeps_sibling_keys_intact() {
        let mut doc = doc_with_siblings();
        write(&mut doc, &sample());
        let nh = &doc["extras"]["neohuman"];
        assert_eq!(
            nh["face_shape"]["bones"]["jaw"],
            json!(0.4),
            "face_shape 被污染"
        );
        assert_eq!(nh["body_shape"]["height"], json!(1.83), "body_shape 被污染");
        assert_eq!(nh["wardrobe"]["schema"], json!("nh-recipe/1"));
        assert_eq!(nh["morph_schema"], json!("nh-morph/1"));
        assert_eq!(nh["vendor_tag"], json!("keep-me"), "未知兄弟键被清空");
        assert_eq!(
            nh["schema"],
            json!("nh-asset/3"),
            "extras 顶层 schema 被覆盖"
        );
        assert!(has_all_subkeys(&doc), "6 个子键必须齐全");
    }

    #[test]
    fn write_is_idempotent_bytewise() {
        let mut a = doc_with_siblings();
        let mut b = doc_with_siblings();
        write(&mut a, &sample());
        write(&mut a, &sample());
        write(&mut b, &sample());
        assert_eq!(
            serde_json::to_string(&a["extras"]["neohuman"][P3_EXPRESSION_KEY]).unwrap(),
            serde_json::to_string(&b["extras"]["neohuman"][P3_EXPRESSION_KEY]).unwrap(),
            "同配方重复写入必须逐字节一致"
        );
    }

    #[test]
    fn returns_none_when_key_missing_or_wrong_type() {
        let doc = doc_with_siblings();
        assert!(read(&doc).is_none(), "缺键应返回 None");
        let legacy = read_or_legacy(&doc);
        assert_eq!(legacy.morph_src, nh_face::SOURCE_ID_PROCEDURAL);
        assert_eq!(legacy.stats.moved_p50, 0);
        assert!(!legacy.is_traceable(), "降级默认值不应被当成可溯来源");

        let mut bad = doc_with_siblings();
        bad["extras"]["neohuman"][P3_EXPRESSION_KEY] = json!("not-an-object");
        assert!(read(&bad).is_none(), "非法类型不应 panic，应降级");
    }

    #[test]
    fn unknown_subkeys_survive_rewrite() {
        let mut doc = doc_with_siblings();
        doc["extras"]["neohuman"][P3_EXPRESSION_KEY] = json!({
            "schema": "nh-expr/2",
            "future_field": { "a": 1 },
            "weights": { "rev": "auto-v1" }
        });
        write(&mut doc, &sample());
        let sec = &doc["extras"]["neohuman"][P3_EXPRESSION_KEY];
        assert_eq!(sec["future_field"]["a"], json!(1), "高版本子键被丢弃");
        assert_eq!(sec["schema"], json!("nh-expr/1"), "schema 应升到本版本");
    }

    #[test]
    fn round_trip_preserves_provenance() {
        let mut doc = doc_with_siblings();
        let expr = sample();
        write(&mut doc, &expr);
        let back = read(&doc).expect("应能读回");
        assert_eq!(back, expr, "读写应无损");
        assert!(back.is_traceable(), "rev + morph_src 必须可溯");
        assert_eq!(back.schema, "nh-expr/1");
    }

    #[test]
    fn remove_touches_only_own_key() {
        let mut doc = doc_with_siblings();
        write(&mut doc, &sample());
        let removed = remove(&mut doc).expect("移除应成功");
        assert!(removed.is_some());
        assert!(read(&doc).is_none());
        let nh = &doc["extras"]["neohuman"];
        assert_eq!(nh["face_shape"]["bones"]["jaw"], json!(0.4));
        assert_eq!(nh["vendor_tag"], json!("keep-me"));
    }
}
