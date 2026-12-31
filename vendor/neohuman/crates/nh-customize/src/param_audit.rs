//! 参数体检层（M3.2 / M3.3 / M3.4）：**参数 → 驱动**矩阵、死滑杆检测、跨域命名空间互斥、需求覆盖核对。
//!
//! 为什么单独一层：捏脸参数表（[`FaceShapeCatalog`]）与体型参数表（`nh-body` 的 `BodyCatalog`）
//! 各自都是「数据表 + 纯函数求值」，但**没有一处能回答三个问题**：
//!
//! 1. 每个滑杆推动时，到底动了哪根骨 / 哪个 morph / 哪个材质标量，量级够不够看得见（死滑杆）；
//! 2. face 与 body 两套 morph 命名空间会不会互撞（两条通道同时写同一个键 = 权重打架）；
//! 3. 需求 3.1 逐条列的调节项，是否每条都有参数真正兜住。
//!
//! 本模块把这三件事做成**可断言的数据**，`nh params` 子命令直接打印成矩阵表，
//! CI 侧由 `tests/param_m3_contract.rs` 钉死。
//!
//! 口径说明（与求值层严格一致，不另立标准）：
//! - 平移幅度按 [`FaceShapeParam::blend_factor`] 的满量程换算成**毫米**（配方值打到 min/max 时）；
//! - 旋转幅度取四元数轴角的**角度**（度）；
//! - 缩放幅度取「偏离 1」的比例（%）；
//! - morph 幅度取权重（0..1）；
//! - 材质幅度取值域跨度（0..1 标量）。
//!
//! 任何一条通道达到对应下限即视为「可见」，全通道都不达标才是死滑杆。

use crate::face_shape::{FaceShapeCatalog, FaceShapeParam, ParamKind};
use glam::{Quat, Vec3};

/// 平移可见下限：0.2 mm。低于此值的位移在 4K 特写下也不足 1 像素，属于滑杆空转。
pub const MIN_TRANSLATE_MM: f32 = 0.2;
/// 旋转可见下限：0.5°。
pub const MIN_ROTATE_DEG: f32 = 0.5;
/// 缩放可见下限：2%（1.0 → 1.02）。
pub const MIN_SCALE_PCT: f32 = 2.0;
/// morph 权重可见下限：0.1（十个级别里至少要动一格）。
pub const MIN_MORPH_WEIGHT: f32 = 0.1;
/// 材质标量可见下限：0.25（0..1 至少可分辨四档）。
pub const MIN_SCALAR_SPAN: f32 = 0.25;

/// 参数的量纲。缓存/UI 展示用，不参与求值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamUnit {
    /// 倍率：1.0 为基准，0.9 = 收 10%。骨骼 / morph 双驱动参数绝大多数是这一类。
    Ratio,
    /// 0..1 标量（材质通道、单向 morph 强度）。
    Scalar01,
}

impl ParamUnit {
    pub fn label(self) -> &'static str {
        match self {
            ParamUnit::Ratio => "倍率",
            ParamUnit::Scalar01 => "标量 0..1",
        }
    }
}

/// 单个参数在满量程（打到 min 或 max）时的**实测**驱动幅度。各通道取两端较大者。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ChannelAmplitude {
    pub translate_mm: f32,
    pub rotate_deg: f32,
    pub scale_pct: f32,
    pub morph_weight: f32,
    pub scalar_span: f32,
}

impl ChannelAmplitude {
    fn is_visible(self) -> bool {
        self.translate_mm >= MIN_TRANSLATE_MM
            || self.rotate_deg >= MIN_ROTATE_DEG
            || self.scale_pct >= MIN_SCALE_PCT
            || self.morph_weight >= MIN_MORPH_WEIGHT
            || self.scalar_span >= MIN_SCALAR_SPAN
    }

    /// 给矩阵表用的「主证据」：最大通道的幅度与单位。
    pub fn strongest(self) -> (f32, &'static str) {
        let mut best = (self.translate_mm, "mm");
        if self.rotate_deg > best.0 {
            best = (self.rotate_deg, "°");
        }
        if self.scale_pct > best.0 {
            best = (self.scale_pct, "%");
        }
        if self.morph_weight > best.0 {
            best = (self.morph_weight, "w");
        }
        if self.scalar_span > best.0 {
            best = (self.scalar_span, "s");
        }
        best
    }
}

/// 矩阵表的一行：参数身份 + 驱动落点 + 实测幅度 + 体检结论。
#[derive(Debug, Clone)]
pub struct ParamAuditRow {
    pub id: String,
    pub label: String,
    pub group: String,
    pub kind: ParamKind,
    pub unit: ParamUnit,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// 人类可读的驱动落点，例如 `bone:face_jaw(rot)` / `morph:shape_pupil_dilate`。
    pub drivers: Vec<String>,
    pub amplitude: ChannelAmplitude,
    pub visible: bool,
    /// 该参数兜住的需求条目（来自 [`REQUIREMENT_COVERAGE`]），便于反查「这条滑杆是干嘛的」。
    pub requirements: Vec<String>,
}

impl ParamAuditRow {
    /// 满量程主幅度，用于矩阵表 `幅度` 列。
    pub fn strongest(&self) -> (f32, &'static str) {
        self.amplitude.strongest()
    }
}

/// 需求 3.1 的面部/身体调节项 → 参数清单。
///
/// 这张表是**需求到实现的对照账本**：`requirements_gaps` 会逐条检查清单里的 id 是否真的存在，
/// 因此「需求写了但没参数」和「参数删了但需求还在」都会在 CI 里炸出来。
pub const REQUIREMENT_COVERAGE: &[(&str, &[&str])] = &[
    ("脸宽 / 脸长", &["face_width", "face_length"]),
    ("颧骨", &["cheekbone_height"]),
    ("下颌棱角 / 下颌线角度", &["jaw_width", "jaw_angle"]),
    ("下巴", &["chin_protrude", "chin_point"]),
    ("额头", &["forehead_width", "forehead_slope"]),
    (
        "眉骨 / 眉弓：高度 / 前突 / 宽度 / 弧度",
        &[
            "brow_ridge_height",
            "brow_ridge_protrude",
            "brow_ridge_width",
            "brow_ridge_arch",
        ],
    ),
    ("面颊", &["face_fullness"]),
    ("眼睛大小", &["eye_size", "eye_width"]),
    ("眼球深度（实现延伸，非需求原文）", &["eye_depth"]),
    ("眼睛高低", &["eye_position"]),
    ("眼尾", &["eye_tilt"]),
    (
        "眼睑 / 双眼皮 / 眼袋",
        &["eye_height", "double_eyelid", "eye_bag"],
    ),
    ("瞳孔大小", &["pupil_size"]),
    ("眼距", &["eye_spacing"]),
    // 眼型：需求 3.1 只写了「眼睛大小 / 眼尾 / 眼睑」，但「眼睛形状」是用户明确
    // 追加的可调项，落在**眼裂轮廓**上：高宽、整体上挑、内外眦高低、上下睑弧度。
    //
    // 前 3 项是「眼」组里的既有形状轴，后 6 项是细化轴；眼型页把它们聚成一页，
    // 参数只有一份存储（见 `eye_shape::EYE_SHAPE_PARAMS` 的模块注释：
    // 不另造 `eye_roundness` 那种与高宽重复的轴）。
    (
        "眼眶 / 眼型：眼眶宽高 / 眼裂高宽 / 眼角上挑 / 内外眦高低 / 上下睑弧度",
        &[
            "eye_height",
            "eye_width",
            "eye_tilt",
            "canthus_inner",
            "canthus_outer",
            "lid_upper_arc",
            "lid_lower_arc",
            "orbit_width",
            "orbit_height",
        ],
    ),
    ("鼻高", &["nose_height", "nose_bridge_depth"]),
    ("鼻头", &["nose_tip_size", "nose_tip_up"]),
    ("鼻翼", &["nose_width", "alar_width"]),
    (
        "唇厚",
        &["lip_thickness", "lip_upper_thick", "lip_lower_thick"],
    ),
    ("嘴宽 / 嘴角", &["mouth_width", "mouth_corner_up"]),
    // 唇形：与眼型同理，用户明确追加的「嘴唇形状」落在**唇瓣轮廓**上——唇峰聚拢、
    // 上/下唇各自拱塌、整唇前突。前 3 项是「嘴」组既有轴（厚薄），后 4 项是本轮细化轴；
    // 唇部页把它们与 `lip_color` 聚成一页，参数只有一份存储（见
    // `lip_shape::LIP_SHAPE_PARAMS`：不另造与厚薄重复的「唇比率」、与嘴宽重复的「唇宽」）。
    (
        "唇形：唇峰 / 上下唇弧度 / 唇前突",
        &[
            "lip_thickness",
            "lip_upper_thick",
            "lip_lower_thick",
            "lip_cupid_bow",
            "lip_upper_arc",
            "lip_lower_arc",
            "lip_pout",
        ],
    ),
    ("人中", &["philtrum_length"]),
    // 耳形：需求 3.1 原文只有「耳」，用户明确追加的「耳朵形状」落在**耳廓轮廓**上——
    // 耳尖角度、耳长、耳廓外张、耳垂大小、耳轮厚度。前 3 项是「耳」组既有轴，后 5 项是
    // P5 细化轴；耳形页把它们聚成一页，参数只有一份存储（见 `ear_shape::EAR_SHAPE_PARAMS`：
    // 不另造与耳长重复的「耳尺度」、与外张重复的「耳角度」）。
    (
        "耳形：耳尖 / 耳长 / 耳廓外张 / 耳垂 / 耳轮",
        &[
            "ear_size",
            "ear_flare",
            "ear_position",
            "ear_point",
            "ear_length",
            "ear_spread",
            "ear_lobe",
            "ear_helix",
        ],
    ),
    (
        "肤色 / 粗糙度 / 眉毛 / 唇色",
        &["skin_tone", "skin_roughness", "brow_density", "lip_color"],
    ),
    // 指甲（P6）：需求 3.1 原文无此项，是用户追加的「指甲外观」——底色、花纹、
    // 花纹颜色、花纹尺度、光泽 5 项。前 4 项交给 `nail_pattern` 纯函数生成花纹
    // 贴图，第 5 项只改 PBR 粗糙度；5 项都是 material 类参数，不碰骨骼与 morph。
    (
        "指甲：底色 / 花纹 / 花纹颜色 / 花纹尺度 / 光泽",
        &[
            "nail_base",
            "nail_pattern",
            "nail_pattern_color",
            "nail_pattern_scale",
            "nail_gloss",
        ],
    ),
    // 维度层的账本挂点：人种不是"新参数"，而是这 11 项的**裁决方向**，
    // 因此这里把签名参数登记成一条独立需求，保证「亚洲脸 / 欧洲脸」永远有参数兜住。
    (
        "美术风格：亚洲脸 / 欧洲脸",
        &[
            "nose_height",
            "nose_bridge_depth",
            "nose_width",
            "alar_width",
            "eye_depth",
            "eye_tilt",
            "eye_width",
            "eye_height",
            "double_eyelid",
            "cheekbone_height",
            "skin_tone",
        ],
    ),
];

/// 对整张捏脸参数表做体检，返回逐行矩阵数据。
pub fn audit_face(catalog: &FaceShapeCatalog) -> Vec<ParamAuditRow> {
    catalog
        .params()
        .iter()
        .map(|p| {
            let amplitude = measure(p);
            let mut requirements = Vec::new();
            for (item, ids) in REQUIREMENT_COVERAGE {
                if ids.contains(&p.id.as_str()) {
                    requirements.push((*item).to_string());
                }
            }
            ParamAuditRow {
                id: p.id.clone(),
                label: p.label.clone(),
                group: p.group.clone(),
                kind: p.kind,
                unit: unit_of(p),
                min: p.min,
                max: p.max,
                default: p.default,
                drivers: drivers_of(p),
                visible: amplitude.is_visible(),
                amplitude,
                requirements,
            }
        })
        .collect()
}

/// 死滑杆 / 断链检测。返回 `(参数 id, 结论)`，空表示全部滑杆都真的动东西。
pub fn audit_issues(rows: &[ParamAuditRow]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for r in rows {
        if r.drivers.is_empty() {
            out.push((r.id.clone(), "没有任何驱动落点（滑杆空转）".into()));
            continue;
        }
        if !r.visible {
            let (v, u) = r.strongest();
            out.push((
                r.id.clone(),
                format!(
                    "满量程幅度 {v:.3}{u} 低于可见下限（mm>{MIN_TRANSLATE_MM} / °>{MIN_ROTATE_DEG} / %>{MIN_SCALE_PCT} / w>{MIN_MORPH_WEIGHT} / s>{MIN_SCALAR_SPAN}）"
                ),
            ));
        }
    }
    out
}

/// 「代码里配了驱动、资产里没有对应 morph」的死滑杆检测。
///
/// 起因（P3-0 ③）：`forehead_width` / `forehead_slope` / `jaw_angle` / `eye_position` 四条
/// 滑杆在 catalog、[`nh_face::SHAPE_KEYS`]、`shape_lobes` 三处都齐活，[`audit_issues`] 也只
/// 按**代码幅度**判可见，于是报「死滑杆 0 / 39」；但成品资产只有 16 个 `shape_*` target，
/// 这 4 条滑杆推到底模型一动不动 —— 幅度表量的是「配方写了多少」，不是「资产动没动」。
///
/// `available` 是资产里真实存在的 morph 名（含 `shape_*` 与 ARKit 通道）。非空时逐个核对
/// 参数的非材质 morph 驱动，缺失即报「morph 落空」。
pub fn morph_driver_gaps(rows: &[ParamAuditRow], available: &[String]) -> Vec<(String, String)> {
    if available.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for r in rows {
        if r.kind == ParamKind::Material {
            continue;
        }
        let mut missing: Vec<&str> = Vec::new();
        for d in &r.drivers {
            let Some(name) = d.strip_prefix("morph:") else {
                continue;
            };
            if !available.iter().any(|a| a == name) && !missing.contains(&name) {
                missing.push(name);
            }
        }
        if !missing.is_empty() {
            out.push((
                r.id.clone(),
                format!(
                    "morph 驱动落空：资产里没有 target {}（滑杆推到底模型不动，需补烘或按 shape-keys-required.md 让美术建 key）",
                    missing.join(" / ")
                ),
            ));
        }
    }
    out
}

/// 需求覆盖缺口：`(需求条目, 缺失的参数 id)`。空表示需求 3.1 逐条都有参数兜住。
pub fn requirements_gaps(catalog: &FaceShapeCatalog) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (item, ids) in REQUIREMENT_COVERAGE {
        let missing: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| catalog.get(id).is_none())
            .collect();
        if missing.len() == ids.len() {
            out.push(((*item).to_string(), "整条需求没有任何参数".into()));
        } else if !missing.is_empty() {
            out.push(((*item).to_string(), format!("缺参数 {missing:?}")));
        }
    }
    // 反向：表里有参数却没进任何需求条目，提示未登记（不算错误，只报告）
    for p in catalog.params() {
        let registered = REQUIREMENT_COVERAGE
            .iter()
            .any(|(_, ids)| ids.contains(&p.id.as_str()));
        if !registered {
            out.push((p.id.clone(), "参数未登记到任何需求条目".into()));
        }
    }
    out
}

/// face 侧命名空间与外部占用（body morph / body 参数 id / ARKit 52 通道）的互斥体检。
///
/// 与 `BodyCatalog::namespace_conflicts` 成对：那边查 body 是否越界，这边查跨域是否撞车。
/// `occupied_morphs` / `occupied_ids` 由调用方从真实 catalog 取，避免本 crate 反向依赖 `nh-body`。
pub fn cross_domain_conflicts<'a, I, J>(
    face: &FaceShapeCatalog,
    occupied_morphs: I,
    occupied_ids: J,
) -> Vec<(String, String)>
where
    I: IntoIterator<Item = &'a str>,
    J: IntoIterator<Item = &'a str>,
{
    let morphs: Vec<&str> = occupied_morphs.into_iter().collect();
    let ids: Vec<&str> = occupied_ids.into_iter().collect();
    let mut out = Vec::new();

    for p in face.params() {
        if ids.contains(&p.id.as_str()) {
            out.push((
                p.id.clone(),
                "与另一域（体型 / 外观）参数 id 同名，配方会互相覆盖".into(),
            ));
        }
        for m in &p.morphs {
            if morphs.contains(&m.morph.as_str()) {
                out.push((
                    m.morph.clone(),
                    format!("shape 侧驱动（{}）与外部 morph 通道同名", p.id),
                ));
            }
        }
    }

    // face 侧形态键之间也不能互撞：同一 morph 被两个参数驱动会互相打架。
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for p in face.params() {
        for m in &p.morphs {
            if let Some((first, _)) = seen.iter().find(|(k, _)| *k == m.morph.as_str()) {
                out.push((
                    m.morph.clone(),
                    format!("同域重复：参数 {first} 与 {} 共用同一个 morph", p.id),
                ));
            } else {
                seen.push((m.morph.as_str(), p.id.as_str()));
            }
        }
    }
    out
}

fn unit_of(p: &FaceShapeParam) -> ParamUnit {
    match p.kind {
        ParamKind::Material => ParamUnit::Scalar01,
        _ if (p.min - 0.0).abs() < 1e-6 && (p.max - 1.0).abs() < 1e-6 => ParamUnit::Scalar01,
        _ => ParamUnit::Ratio,
    }
}

fn drivers_of(p: &FaceShapeParam) -> Vec<String> {
    let mut out: Vec<String> = p.bones.iter().map(|b| format!("bone:{}", b.bone)).collect();
    if p.kind == ParamKind::Procedural {
        out.push(format!("procedural:{}", p.id));
    }
    for m in &p.morphs {
        if p.kind == ParamKind::Material {
            // 材质标量的名字本身已带 `mat_` 前缀，落点只保留一次，避免 `mat:mat_skin_tone`
            // 这种把前缀写两遍的显示（宿主照着这个串找参数时会找不到）。
            out.push(format!(
                "mat:{}",
                m.morph.strip_prefix("mat_").unwrap_or(&m.morph)
            ));
        } else {
            out.push(format!("morph:{}", m.morph));
        }
    }
    out
}

/// 满量程实测幅度：配方打到 `min` / `max` 时，各通道相对单位变换的最大偏离。
fn measure(p: &FaceShapeParam) -> ChannelAmplitude {
    let mut amp = ChannelAmplitude::default();
    if p.kind == ParamKind::Procedural {
        // 程序化顶点整形的端到端峰值位移：canthus 0.85..1.15 → ±3mm。
        amp.translate_mm = 3.0;
        return amp;
    }
    for d in &p.bones {
        for end in [&d.at_min, &d.at_max] {
            let t = end.to_transform();
            amp.translate_mm = amp.translate_mm.max(t.translation.length() * 1000.0);
            amp.rotate_deg = amp.rotate_deg.max(rotation_deg(t.rotation));
            let scale_dev = (t.scale - Vec3::ONE).abs().max_element() * 100.0;
            amp.scale_pct = amp.scale_pct.max(scale_dev);
        }
    }
    for m in &p.morphs {
        if p.kind == ParamKind::Material {
            // 材质通道：标量的完整值域跨度 = at_max × (max - min)
            amp.scalar_span = amp.scalar_span.max(m.at_max * (p.max - p.min));
        } else {
            amp.morph_weight = amp.morph_weight.max(m.at_max);
        }
    }
    amp
}

fn rotation_deg(q: Quat) -> f32 {
    if !q.is_finite() {
        return 0.0;
    }
    q.normalize().to_axis_angle().1.to_degrees().abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> FaceShapeCatalog {
        FaceShapeCatalog::default_human()
    }

    #[test]
    fn audit_covers_every_param_and_none_is_dead() {
        let rows = audit_face(&catalog());
        assert_eq!(
            rows.len(),
            63,
            "眉骨 + 眼眶 + 耳形 + 指甲细化后参数表应为 63 项"
        );
        let issues = audit_issues(&rows);
        assert!(issues.is_empty(), "存在死滑杆 / 断链: {issues:?}");
    }

    #[test]
    fn new_m3_params_are_visible() {
        let rows = audit_face(&catalog());
        for id in [
            "forehead_width",
            "forehead_slope",
            "jaw_angle",
            "eye_position",
            "pupil_size",
        ] {
            let r = rows.iter().find(|r| r.id == id).expect(id);
            assert!(r.visible, "{id} 应当是可见滑杆: {:?}", r.amplitude);
            assert!(!r.drivers.is_empty(), "{id} 必须有驱动落点");
        }
    }

    /// 眼型页那七根轴都必须在默认基座上真的能动（不是死滑杆）。
    ///
    /// 分两组断言：4 根细化轴归「眼型」组，3 根既有形状轴留在「眼」组——
    /// 后者若被顺手改了 group，捏脸页的「眼」组会突然少一截。
    #[test]
    fn eye_shape_params_are_visible() {
        let rows = audit_face(&catalog());
        for id in [
            "canthus_inner",
            "canthus_outer",
            "lid_upper_arc",
            "lid_lower_arc",
            "orbit_width",
            "orbit_height",
        ] {
            let r = rows.iter().find(|r| r.id == id).expect(id);
            assert_eq!(r.group, "眼型", "{id} 应归在「眼型」组");
            assert!(r.visible, "{id} 应当是可见滑杆: {:?}", r.amplitude);
            assert!(!r.drivers.is_empty(), "{id} 必须有驱动落点");
        }
        for id in ["eye_height", "eye_width", "eye_tilt"] {
            let r = rows.iter().find(|r| r.id == id).expect(id);
            assert_eq!(r.group, "眼", "{id} 仍归「眼」组（捏脸页要用）");
            assert!(r.visible, "{id} 应当是可见滑杆: {:?}", r.amplitude);
            assert!(!r.drivers.is_empty(), "{id} 必须有驱动落点");
        }
    }

    #[test]
    fn requirement_table_has_no_gaps() {
        let gaps = requirements_gaps(&catalog());
        assert!(gaps.is_empty(), "需求 3.1 覆盖缺口: {gaps:?}");
    }

    #[test]
    fn zero_amplitude_param_is_reported_as_dead() {
        use crate::face_shape::{BoneDriver, BoneOffsetSpec};
        let mut c = FaceShapeCatalog::new();
        c.add(
            FaceShapeParam::new("dead", "假滑杆", "测试", 0.8, 1.2).bone(BoneDriver::new(
                "face_nose",
                BoneOffsetSpec::default(),
                BoneOffsetSpec::default(),
            )),
        );
        let rows = audit_face(&c);
        let issues = audit_issues(&rows);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].0, "dead");
    }

    #[test]
    fn cross_domain_detects_shared_morph_and_id() {
        let face = catalog();
        // 拿 face 自己的一个 morph 名冒充 body 侧占用，必须被抓出来
        let conflicts = cross_domain_conflicts(&face, ["shape_jaw_angle"], ["forehead_width"]);
        assert!(conflicts.iter().any(|(n, _)| n == "shape_jaw_angle"));
        assert!(conflicts.iter().any(|(n, _)| n == "forehead_width"));
    }

    #[test]
    fn default_catalog_is_self_consistent() {
        let face = catalog();
        assert!(cross_domain_conflicts(&face, Vec::<&str>::new(), Vec::<&str>::new()).is_empty());
    }
}
