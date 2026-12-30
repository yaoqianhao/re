//! morph 来源抽象：把「表情 / 捏脸 morph 从哪来」从调用方剥离。
//!
//! 背景（方案稿第 9 章）：自研路线（A）与美术素材路线（B）共用 P3-0 / P3-1 / P3-3 / P3-4，
//! 唯一差异在 P3-2 的 morph 来源。因此把生成动作收口成一个 trait：
//!
//! - [`ProceduralSource`]：本稿的骨投影衰减带实现，直接委托 [`bake_arkit_morphs`] 与
//!   [`bake_shape_keys`]，**调用参数与历史 `nh bake` / `nh export --morphs` 完全一致**，
//!   保证切到抽象层后输出逐字节不变；
//! - [`SculptSource`]：读取美术交付 GLB 里已有的 blendshape 并做拓扑校验，校验失败返回
//!   明确错误而不是静默降级（P3-2 分叉点之后的方案 B 才会真正接上）。
//!
//! 两点边界必须说清：
//!
//! 1. **幅度口径标定不在这里做**。P3-0 ② 的「先按资产同名 target 对齐、再补可见性下限」
//!    是出口口径，与 morph 来源无关，仍由 `nh bake` / `nh export` 在拿到
//!    [`MorphSourceReport::channel_count`] 之后对通道切片统一执行。
//! 2. **`bake` 返回 `Vec<MorphTarget>` 而不是 `Result`**（与方案稿签名一致）。错误走
//!    [`MorphSource::failure`]：`SculptSource` 校验失败时返回空集合 + 记录错误，调用方
//!    必须在 `bake` 之后检查 `failure()` 并向上抛，禁止把空 morph 当成「该资产没表情」。
//!
//! 分层契约：通道在前的顺序是硬约定 —— `[0, channel_count)` 是 ARKit 52 表情通道，
//! `[channel_count, len)` 是 `shape_*` 捏脸形态键。

use std::cell::RefCell;
use std::fmt;

use nh_mesh::{MeshLod, MorphTarget};
use nh_skeleton::Skeleton;

use crate::bake::{auto_weight_face, bake_arkit_morphs, BakeOptions, FaceWeights};
use crate::band::BandReport;
use crate::channel::ARKIT_52;
use crate::rig::FaceRig;
use crate::shape_field::{bake_shape_keys, ShapeFieldOptions, SHAPE_KEYS};

/// 程序化来源 id（对应 `nh bake --morph-src procedural`）。
pub const SOURCE_ID_PROCEDURAL: &str = "procedural";
/// 美术雕刻来源 id（对应 `nh bake --morph-src sculpt`）。
pub const SOURCE_ID_SCULPT: &str = "sculpt";

/// morph 来源种类（CLI 参数解析用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MorphSourceKind {
    /// 骨投影程序化烘焙（默认，历史行为）。
    #[default]
    Procedural,
    /// 美术交付 blendshape。
    Sculpt,
}

impl MorphSourceKind {
    /// 解析 `--morph-src` 取值；大小写不敏感，未识别返回 `None`（调用方应报参数错误）。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            SOURCE_ID_PROCEDURAL => Some(Self::Procedural),
            SOURCE_ID_SCULPT => Some(Self::Sculpt),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Procedural => SOURCE_ID_PROCEDURAL,
            Self::Sculpt => SOURCE_ID_SCULPT,
        }
    }
}

/// 烘焙上下文：把「原料 + 参数」打成一包交给来源实现，来源不得从外部再取状态。
///
/// 所有字段都是引用，构造零拷贝；[`face`](Self::face) 为 `None` 时来源自行调用
/// [`auto_weight_face`]（与直接调烘焙函数的语义一致）。
pub struct MorphCtx<'a> {
    pub mesh: &'a MeshLod,
    pub skeleton: &'a Skeleton,
    pub rig: &'a FaceRig,
    /// 面骨权重烘焙参数（`nh bake` 的 `--falloff` / `--min-radius` 落在这里）。
    pub bake: &'a BakeOptions,
    /// 捏脸形态键参数。
    pub shape: &'a ShapeFieldOptions,
    /// 已算好的面骨权重；`None` 表示由来源内部按 `bake` 现算。
    pub face: Option<&'a FaceWeights>,
}

impl<'a> MorphCtx<'a> {
    pub fn new(
        mesh: &'a MeshLod,
        skeleton: &'a Skeleton,
        rig: &'a FaceRig,
        bake: &'a BakeOptions,
        shape: &'a ShapeFieldOptions,
    ) -> Self {
        Self {
            mesh,
            skeleton,
            rig,
            bake,
            shape,
            face: None,
        }
    }

    /// 复用外部已算好的面骨权重（避免同一资产算两遍，且保证与调用方打印的覆盖率一致）。
    #[must_use]
    pub fn with_face(mut self, face: &'a FaceWeights) -> Self {
        self.face = Some(face);
        self
    }
}

/// 一次烘焙的落账信息，供 `extras.stats` / 报告与 `stamp_morph_calibration` 使用。
#[derive(Clone, Debug, Default)]
pub struct MorphSourceReport {
    /// 来源 id：`procedural` / `sculpt`。
    pub id: &'static str,
    /// 产出的 morph target 总数（通道 + 形态键）。
    pub target_count: usize,
    /// 其中 ARKit 表情通道数；也是调用方切片的边界 `[0, channel_count)`。
    pub channel_count: usize,
    /// 其中 `shape_*` 捏脸形态键数。
    pub shape_key_count: usize,
    /// 全部 target 里的最大位移（毫米）。
    pub max_displacement_mm: f32,
    /// 被内部整形钳制的总计数 = 叠加预算压缩顶点数 + 可见性下限抬升通道数。
    pub clamped: usize,
    /// 走可见性下限整形的形态键通道数。
    pub visibility_floor_count: usize,
    /// 叠加预算压缩的顶点数。
    pub stacked_clamped: usize,
    /// 捏脸形态键叠加峰值（毫米）。
    pub stacked_max_mm: f32,
    /// 捏脸形态键在身体顶点上的最大泄漏（毫米，应恒为 0）。
    pub body_leak_mm: f32,
    /// 可见性整形明细：`(键名, 整形前峰值, 整形后峰值)`，单位米。
    pub visibility: Vec<(String, f32, f32)>,
    /// 该来源的产物是否需要在出口做 P3-0 ② 幅度口径标定。
    pub calibrate_at_exit: bool,
    /// P3-2 A 稿衰减带的 F2 实测（`None` = 走历史 `poly4` 紧凑支撑核，即默认关态）。
    pub band: Option<BandReport>,
    /// 人读备注（「待美术交付」之类的状态说明落在这里）。
    pub notes: Vec<String>,
}

impl MorphSourceReport {
    /// 空报告（尚未 bake 或来源未记录）。
    pub fn empty(id: &'static str) -> Self {
        Self {
            id,
            calibrate_at_exit: true,
            ..Default::default()
        }
    }
}

/// morph 来源。
///
/// 与方案稿第 9.2 节一致：`id` / `bake` / `report` 三个方法，另加一个 `failure` 用于
/// 在不改 `bake` 签名的前提下把校验错误显式传出去。
pub trait MorphSource {
    /// 来源标识，落进 `extras.stats.morph_src`。
    fn id(&self) -> &'static str;

    /// 生成 morph 集合：`[0, report().channel_count)` 为表情通道，其后为 `shape_*`。
    fn bake(&self, ctx: &MorphCtx<'_>) -> Vec<MorphTarget>;

    /// 最近一次 `bake` 的落账信息；未 bake 时返回空报告。
    fn report(&self) -> MorphSourceReport;

    /// 最近一次 `bake` 的错误。`Some` 时调用方**必须**据其报错，不得使用返回值。
    fn failure(&self) -> Option<MorphSourceError> {
        None
    }
}

/// 校验失败原因分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphSourceErrorKind {
    /// 资产里根本没有 morph（美术未交付）。
    MissingMorphs,
    /// target 数量与拓扑契约不符。
    TargetCountMismatch,
    /// 顶点数与基准网格不符（换了拓扑）。
    VertexCountMismatch,
    /// 顶点顺序指纹与基准网格不符（顶点数相同但顺序不同，是最阴的一种）。
    OrderFingerprintMismatch,
    /// 单个 target 的 delta 数与顶点数不符。
    DeltaLengthMismatch,
    /// target 名重复（下游按名称索引会取到错的那条）。
    DuplicateTarget,
}

impl MorphSourceErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingMorphs => "missing_morphs",
            Self::TargetCountMismatch => "target_count_mismatch",
            Self::VertexCountMismatch => "vertex_count_mismatch",
            Self::OrderFingerprintMismatch => "order_fingerprint_mismatch",
            Self::DeltaLengthMismatch => "delta_length_mismatch",
            Self::DuplicateTarget => "duplicate_target",
        }
    }
}

/// morph 源校验错误（可转成 [`nh_core::Error`]）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MorphSourceError {
    /// 出错的来源 id。
    pub source: &'static str,
    /// 分类。
    pub kind: MorphSourceErrorKind,
    /// 具体细节（含期望值 / 实测值）。
    pub detail: String,
}

impl MorphSourceError {
    pub fn new(
        source: &'static str,
        kind: MorphSourceErrorKind,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            source,
            kind,
            detail: detail.into(),
        }
    }

    /// 转成管线统一错误类型，便于 `nh` 各子命令直接 `?`。
    pub fn into_pipeline_error(self) -> nh_core::Error {
        nh_core::Error::Mesh(self.to_string())
    }
}

impl fmt::Display for MorphSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "morph 源 `{}` 校验失败（{}）：{}",
            self.source,
            self.kind.as_str(),
            self.detail
        )
    }
}

impl std::error::Error for MorphSourceError {}

/// 拓扑基准：来源产物必须与之对齐，否则视为「换了网格」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SculptTopology {
    /// 基准网格顶点数。
    pub vertex_count: usize,
    /// 基准网格顶点位置顺序指纹（FNV-1a，逐顶点逐分量按位）。
    pub position_fingerprint: u64,
    /// 期望的 target 总数（52 通道 + 20 形态键 = 72）。
    pub target_count: usize,
}

impl SculptTopology {
    /// 取当前网格作为基准（同文件自校验；跨文件比对请显式构造）。
    pub fn of(mesh: &MeshLod, target_count: usize) -> Self {
        Self {
            vertex_count: mesh.vertex_count(),
            position_fingerprint: position_fingerprint(mesh),
            target_count,
        }
    }

    /// 管线条约默认值：`ARKIT_52 + SHAPE_KEYS`。
    pub fn pipeline_target_count() -> usize {
        ARKIT_52.len() + SHAPE_KEYS.len()
    }
}

/// 顶点位置顺序指纹：顶点数相同但顺序不同（重排 / 重导出）也能被抓出来。
pub fn position_fingerprint(mesh: &MeshLod) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for v in &mesh.vertices {
        for c in [v.position.x, v.position.y, v.position.z] {
            for b in c.to_bits().to_le_bytes() {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

/// 程序化来源：骨投影衰减带（P3-2 之前两条路线共用的基线实现）。
///
/// 内部只做两件事：调 [`bake_arkit_morphs`] 出 52 通道，调 [`bake_shape_keys`] 出 `shape_*`，
/// 参数全部取自 [`MorphCtx`]。因此只要调用方传入与历史调用一致的 `BakeOptions` /
/// `ShapeFieldOptions` / `FaceWeights`，产物与不走抽象层时逐字节相同。
///
/// **P3-2 A 稿的接入点就在这里**：`shape_*` 的形变场由
/// [`ShapeFieldOptions::band`](crate::shape_field::ShapeFieldOptions::band) 决定——
/// - `None`（默认）：[`bake_shape_keys`] 走历史「单点吸附 + 紧凑支撑四次核」；
/// - `Some(BandOptions)`：改走 [`crate::band::band_field`] 的程序化衰减带，
///   逐键体检结果（F2 判据）回填到 [`MorphSourceReport::band`]。
///
/// 之所以不在本文件里再分一次叉：衰减带只替换**单个键的场**，通道烘焙、叠加预算、
/// 身体泄漏这些都不变，在两处判同一个分支只会让两边口径漂移。
#[derive(Debug, Default)]
pub struct ProceduralSource {
    state: RefCell<Option<MorphSourceReport>>,
}

impl ProceduralSource {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MorphSource for ProceduralSource {
    fn id(&self) -> &'static str {
        SOURCE_ID_PROCEDURAL
    }

    fn bake(&self, ctx: &MorphCtx<'_>) -> Vec<MorphTarget> {
        let computed;
        let face = match ctx.face {
            Some(f) => f,
            None => {
                computed = auto_weight_face(ctx.mesh, ctx.skeleton, ctx.rig, ctx.bake);
                &computed
            }
        };

        // 与历史 `nh bake` 逐句对应：先通道，再形态键，顺序不得调换（通道切片靠它）。
        let mut targets = bake_arkit_morphs(ctx.mesh, ctx.skeleton, ctx.rig, face, ctx.bake);
        let channel_count = targets.len();
        let channel_peak = peak_mm(&targets);

        let shape_bake = bake_shape_keys(ctx.mesh, ctx.skeleton, ctx.rig, face, ctx.shape);
        let shape_key_count = shape_bake.targets.len();
        let shape_peak = peak_mm(&shape_bake.targets);

        // ---- P3-2 A 稿：衰减带是否接管 `shape_*` 的形变场 ----
        // `ctx.shape.band` 为 `Some` 时，`bake_shape_keys` 已改走 `band_field`（见其分支），
        // 这里只负责把逐键 F2 体检挂到落账上；为 `None` 时不进本段，产物与 18b901c 一致。
        let mut notes = vec![
            "程序化衰减带：委托 bake_arkit_morphs + bake_shape_keys，参数取自 MorphCtx".to_string(),
            "幅度口径由 nh bake / nh export 出口统一标定（P3-0 ②），源内不做".to_string(),
        ];
        let band = ctx.shape.band.map(|opts| {
            notes.push(format!("§5 衰减带参数：{}", opts.summary()));
            notes.push(format!(
                "§5 衰减带实测（{}）：{}",
                shape_bake.band.rev,
                shape_bake.band.summary()
            ));
            shape_bake.band.clone()
        });

        let report = MorphSourceReport {
            id: SOURCE_ID_PROCEDURAL,
            target_count: channel_count + shape_key_count,
            channel_count,
            shape_key_count,
            max_displacement_mm: channel_peak.max(shape_peak),
            clamped: shape_bake.budget.clamped + shape_bake.visibility.len(),
            visibility_floor_count: shape_bake.visibility.len(),
            stacked_clamped: shape_bake.budget.clamped,
            stacked_max_mm: shape_bake.stacked_max * 1000.0,
            body_leak_mm: shape_bake.body_leak * 1000.0,
            visibility: shape_bake.visibility,
            calibrate_at_exit: true,
            band,
            notes,
        };
        targets.extend(shape_bake.targets);
        *self.state.borrow_mut() = Some(report);
        targets
    }

    fn report(&self) -> MorphSourceReport {
        self.state
            .borrow()
            .clone()
            .unwrap_or_else(|| MorphSourceReport::empty(SOURCE_ID_PROCEDURAL))
    }
}

/// 美术雕刻来源（桩）：读资产已有的 morph_targets，做拓扑校验后原样交回。
///
/// P3-2 分叉点之后方案 B 才真正接上；在共同部分里它是**可切换但未喂料**的状态，
/// 因此 `notes` 恒带「待美术交付」。三条硬校验：
///
/// 1. target 数量 == 拓扑契约（默认 72 = 52 + 20）；
/// 2. 顶点数 + **顺序指纹** == 基准网格（防重排 / 重导出后悄悄错位）；
/// 3. 每个 target 的 delta 数 == 顶点数、target 名不重复。
///
/// 校验失败时 `bake` 返回空集合并在 [`MorphSource::failure`] 留下明确错误。
#[derive(Debug)]
pub struct SculptSource {
    expected: SculptTopology,
    state: RefCell<SculptState>,
}

#[derive(Debug, Default)]
struct SculptState {
    report: Option<MorphSourceReport>,
    failure: Option<MorphSourceError>,
}

impl SculptSource {
    pub fn new(expected: SculptTopology) -> Self {
        Self {
            expected,
            state: RefCell::new(SculptState::default()),
        }
    }

    /// 以当前网格为基准构造（同文件自校验）。
    pub fn from_mesh(mesh: &MeshLod) -> Self {
        Self::new(SculptTopology::of(
            mesh,
            SculptTopology::pipeline_target_count(),
        ))
    }

    pub fn expected(&self) -> SculptTopology {
        self.expected
    }

    /// 显式校验入口（单测可直接调，不必走 trait）：
    /// 通过则返回按「通道在前」重排后的 target 副本。
    pub fn validate(&self, ctx: &MorphCtx<'_>) -> Result<Vec<MorphTarget>, MorphSourceError> {
        let mesh = ctx.mesh;
        let morphs = &mesh.morph_targets;

        if morphs.is_empty() {
            return Err(MorphSourceError::new(
                SOURCE_ID_SCULPT,
                MorphSourceErrorKind::MissingMorphs,
                "资产未携带任何 morph_targets：美术 blendshape 尚未交付（待美术交付）",
            ));
        }
        if morphs.len() != self.expected.target_count {
            return Err(MorphSourceError::new(
                SOURCE_ID_SCULPT,
                MorphSourceErrorKind::TargetCountMismatch,
                format!(
                    "target 数量 {} ≠ 拓扑契约 {}",
                    morphs.len(),
                    self.expected.target_count
                ),
            ));
        }
        if mesh.vertex_count() != self.expected.vertex_count {
            return Err(MorphSourceError::new(
                SOURCE_ID_SCULPT,
                MorphSourceErrorKind::VertexCountMismatch,
                format!(
                    "网格顶点数 {} ≠ 基准 {}",
                    mesh.vertex_count(),
                    self.expected.vertex_count
                ),
            ));
        }
        let actual = position_fingerprint(mesh);
        if actual != self.expected.position_fingerprint {
            return Err(MorphSourceError::new(
                SOURCE_ID_SCULPT,
                MorphSourceErrorKind::OrderFingerprintMismatch,
                format!(
                    "顶点顺序指纹 {actual:#018x} ≠ 基准 {:#018x}（顶点被重排或换了拓扑）",
                    self.expected.position_fingerprint
                ),
            ));
        }

        let vertex_count = mesh.vertex_count();
        for t in morphs {
            if t.deltas.len() != vertex_count {
                return Err(MorphSourceError::new(
                    SOURCE_ID_SCULPT,
                    MorphSourceErrorKind::DeltaLengthMismatch,
                    format!(
                        "target `{}` 的 delta 数 {} ≠ 顶点数 {}",
                        t.name,
                        t.deltas.len(),
                        vertex_count
                    ),
                ));
            }
        }

        let mut seen: Vec<&str> = Vec::with_capacity(morphs.len());
        for t in morphs {
            if seen.iter().any(|n| n.eq_ignore_ascii_case(&t.name)) {
                return Err(MorphSourceError::new(
                    SOURCE_ID_SCULPT,
                    MorphSourceErrorKind::DuplicateTarget,
                    format!("target 名 `{}` 重复", t.name),
                ));
            }
            seen.push(t.name.as_str());
        }

        // 通道在前：保证 `[0, channel_count)` 切片契约对任何来源都成立。
        let mut ordered: Vec<MorphTarget> = Vec::with_capacity(morphs.len());
        for name in ARKIT_52 {
            if let Some(t) = morphs.iter().find(|t| t.name.eq_ignore_ascii_case(name)) {
                ordered.push(t.clone());
            }
        }
        for t in morphs {
            if !ARKIT_52.iter().any(|n| t.name.eq_ignore_ascii_case(n)) {
                ordered.push(t.clone());
            }
        }
        Ok(ordered)
    }
}

impl MorphSource for SculptSource {
    fn id(&self) -> &'static str {
        SOURCE_ID_SCULPT
    }

    fn bake(&self, ctx: &MorphCtx<'_>) -> Vec<MorphTarget> {
        match self.validate(ctx) {
            Ok(targets) => {
                let channel_count = targets
                    .iter()
                    .filter(|t| ARKIT_52.iter().any(|n| t.name.eq_ignore_ascii_case(n)))
                    .count();
                let report = MorphSourceReport {
                    id: SOURCE_ID_SCULPT,
                    target_count: targets.len(),
                    channel_count,
                    shape_key_count: targets.len() - channel_count,
                    max_displacement_mm: peak_mm(&targets),
                    clamped: 0,
                    visibility_floor_count: 0,
                    stacked_clamped: 0,
                    stacked_max_mm: 0.0,
                    body_leak_mm: 0.0,
                    visibility: Vec::new(),
                    // 美术 morph 已是雕刻量纲，不再按自身做口径标定（否则是自证循环）。
                    calibrate_at_exit: false,
                    // 美术交付路线不经过 §5 衰减带，故无 F2 体检。
                    band: None,
                    notes: vec![
                        "美术交付采集：拓扑校验通过，按 ARKIT_52 顺序重排为通道在前".to_string(),
                        "待美术交付：P3-2 分叉点之后的方案 B 才正式喂料，当前为可切换桩"
                            .to_string(),
                        "幅度口径不做出口标定（美术量纲即交付量纲）".to_string(),
                    ],
                };
                *self.state.borrow_mut() = SculptState {
                    report: Some(report),
                    failure: None,
                };
                targets
            }
            Err(e) => {
                *self.state.borrow_mut() = SculptState {
                    report: Some(MorphSourceReport {
                        id: SOURCE_ID_SCULPT,
                        calibrate_at_exit: false,
                        notes: vec![e.to_string()],
                        ..Default::default()
                    }),
                    failure: Some(e),
                };
                Vec::new()
            }
        }
    }

    fn report(&self) -> MorphSourceReport {
        self.state
            .borrow()
            .report
            .clone()
            .unwrap_or_else(|| MorphSourceReport::empty(SOURCE_ID_SCULPT))
    }

    fn failure(&self) -> Option<MorphSourceError> {
        self.state.borrow().failure.clone()
    }
}

/// 集合内最大位移（毫米），空集合返回 0。
fn peak_mm(targets: &[MorphTarget]) -> f32 {
    targets
        .iter()
        .flat_map(|t| t.deltas.iter())
        .map(|d| d.position.length())
        .fold(0.0f32, f32::max)
        * 1000.0
}
