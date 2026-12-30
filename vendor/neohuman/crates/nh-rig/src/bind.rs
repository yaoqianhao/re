//! 场景二：「从零绑定」——资产没有可用骨架（或自带骨架但要按预设重算）时，
//! 新建 91 骨预设骨架并把权重算出来。
//!
//! 与 [`crate::pipeline`] 的分工必须分清，两者算法完全不同、报告也不可比：
//!
//! | 场景 | 入口 | 算法 | 面骨权重 |
//! |------|------|------|----------|
//! | 资产已带骨架（UE 90 骨等），要换成 91 骨预设 | [`crate::rig_glb`] | `nh-skin::rebone_to_preset` + 权重设计（保留原权重语义，只重排面骨） | 有（`WeightMode::Partition` 等） |
//! | 资产没有骨架（纯静态网格） | [`bind_glb`] | `nh-mesh::auto_rig`（fit → 姿态对齐 → 反距离权重 → 拉普拉斯平滑） | 无（`auto_rig` 把 `face_*` / `ik_*` / `root` 全部排除，面部靠 morph） |
//!
//! ## 权重是怎么设计出来的（`nh-mesh::auto_rig`）
//!
//! 1. **拟合**：按网格包围盒把预设骨架等比缩放 + 落地居中（[`nh_mesh::fit_preset`]）；
//! 2. **姿态**：按手臂几何估计下垂角，把上臂链摆到与模型一致（T-pose / A-pose 自适应，
//!    只采纳确实更贴合的方案，见 [`FitOptions::align_arms`]）；
//! 3. **赋权**：每个顶点取最近 8 根骨段，按距离反比（幂次 4）加权；
//! 4. **平滑**：沿拓扑邻域做 2 遍拉普拉斯平滑（λ = 0.5），消掉骨段交界处的锯齿；
//! 5. **归一化 + 截断**：权重和归一到 1，每顶点最多保留 4 根影响骨（glTF 上限）。
//!
//! 调这几项就是「权重设计」的全部旋钮：候选骨数、幂次、平滑遍数、平滑强度见 [`WeightOptions`]。

use std::path::{Path, PathBuf};

use nh_core::{Error, Result};
use nh_io::GlbFile;
use nh_mesh::{
    align_external_mesh, bind_preset_with_skeleton, AlignOptions, AlignReport,
    BindReport as MeshBindReport, FitOptions, SkeletalMesh, WeightOptions,
};
use nh_skeleton::mannequin::MANNEQUIN_HEIGHT;
use nh_skeleton::{mannequin_91, Skeleton};

use crate::gltf_io::{export_rigged, load_static_mesh, StaticStats};

/// 从零绑定参数。
#[derive(Clone, Debug)]
pub struct BindOptions {
    /// 目标骨架；`None` 用默认的 `mannequin_91`。
    pub preset: Option<Skeleton>,
    /// 目标身高（米）；**网格与骨架同口径缩放**。`None` 时见 [`BindOptions::align_height`]。
    pub target_height: Option<f32>,
    /// 绑定前自动判别身高主导轴与朝向并纠正（Z-up / 背向 / 厘米单位都能救）。
    pub auto_orient: bool,
    /// 强制把模型朝向翻转 180°（自动判别的兜底）。
    pub flip_facing: bool,
    /// 按手臂几何做 T/A-pose 姿态对齐。
    pub align_arms: bool,
    /// 权重算法旋钮。
    pub weights: WeightOptions,
    /// 输出文件名前缀；`None` 用输入文件名。
    pub out_stem: Option<String>,
}

impl Default for BindOptions {
    fn default() -> Self {
        Self {
            preset: None,
            target_height: None,
            auto_orient: true,
            flip_facing: false,
            align_arms: true,
            weights: WeightOptions::default(),
            out_stem: None,
        }
    }
}

impl BindOptions {
    /// 目标骨架（默认 91 骨预设）。
    pub fn preset_or_default(&self) -> Skeleton {
        self.preset.clone().unwrap_or_else(mannequin_91)
    }

    /// 网格与骨架共用的目标身高口径。
    ///
    /// 显式给值优先；否则 `auto_orient` 开启时归一化到预设身高 `MANNEQUIN_HEIGHT`，
    /// 关闭时不缩放（外部资产的厘米/英寸口径需调用方自己处理）。
    pub fn align_height(&self) -> Option<f32> {
        match self.target_height {
            Some(height) => Some(height),
            None if self.auto_orient => Some(MANNEQUIN_HEIGHT),
            None => None,
        }
    }

    fn fit_options(&self) -> FitOptions {
        FitOptions {
            // 朝向在对齐阶段处理，这里必须关掉，否则会二次翻转。
            flip_facing: false,
            align_arms: self.align_arms,
            height_override: self.align_height(),
        }
    }
}

/// 一次「从零绑定」的完整结果。
#[derive(Clone, Debug)]
pub struct BindOutcome {
    /// 落盘的 GLB。
    pub out: PathBuf,
    /// 输入网格的读取统计。
    pub stats: StaticStats,
    pub vertices: usize,
    pub triangles: usize,
    /// 对齐报告（轴向 / 朝向 / 身高归一化）。
    pub align: AlignReport,
    /// 拟合 + 权重报告（验收数字都在这里）。
    pub bind: MeshBindReport,
    pub glb_bytes: usize,
    /// 回读体检的 error / warn 数量（`nh-io` 的 `verify_glb`）。
    pub verify_errors: usize,
    pub verify_warns: usize,
}

impl BindOutcome {
    /// 验收：零权重顶点 0、权重和偏差 < 1e-3、回读体检无 error。
    pub fn pass(&self) -> bool {
        self.bind.weights.zero_weight_vertices == 0
            && self.bind.weights.max_sum_error < 1e-3
            && self.verify_errors == 0
    }

    /// 人读摘要（CLI / GUI 状态栏共用）。
    pub fn summary(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "输入：primitive {} 个 / 顶点 {} / 三角 {} / 跳过 morph {}\n",
            self.stats.primitives, self.vertices, self.triangles, self.stats.morphs
        ));
        out.push_str(&format!(
            "对齐：身体轴 {}{} / 原前向 {} / 缩放 {:.4} / 身高 {:.3}→{:.3} m / 前向可信 {}\n",
            self.align.head_side,
            self.align.up_axis,
            self.align.facing_before,
            self.align.scale,
            self.align.height_before,
            self.align.height_after,
            if self.align.facing_confident {
                "是"
            } else {
                "否"
            }
        ));
        out.push_str(&format!("{}\n", self.bind.summary()));
        out.push_str(&format!(
            "落盘：{}（{} 字节）/ 回读体检 error {} warn {}\n",
            self.out.display(),
            self.glb_bytes,
            self.verify_errors,
            self.verify_warns
        ));
        out.push_str(&format!(
            "结论：{}\n",
            if self.pass() { "PASS" } else { "FAIL" }
        ));
        out
    }
}

/// 内存级：把静态网格对齐并绑定到预设骨架，返回骨架与报告。
///
/// 不做文件 IO，宿主自己决定怎么落盘（GUI 用它做「实时预览 + 另存」）。
pub fn bind_mesh(
    mesh: &mut SkeletalMesh,
    opts: &BindOptions,
) -> (Skeleton, AlignReport, MeshBindReport) {
    let align = match mesh.lods.first_mut() {
        Some(lod) => align_external_mesh(
            lod,
            AlignOptions {
                auto_orient: opts.auto_orient,
                target_height: opts.align_height(),
                flip_facing: opts.flip_facing,
            },
        ),
        None => AlignReport::default(),
    };
    let (skeleton, report) = bind_preset_with_skeleton(
        mesh,
        &opts.preset_or_default(),
        opts.fit_options(),
        opts.weights,
    );
    (skeleton, align, report)
}

/// 文件级：读 GLB（静态网格）→ 对齐 → 绑定 → 写出带 skin 的 GLB → 回读体检。
pub fn bind_glb(input: &Path, out: &Path, opts: &BindOptions) -> Result<BindOutcome> {
    if !input.is_file() {
        return Err(Error::msg(format!("输入资产不存在：{}", input.display())));
    }
    let glb = GlbFile::from_path(input)
        .map_err(|err| Error::msg(format!("解析 GLB 失败（{}）：{err}", input.display())))?;
    let stem = opts
        .out_stem
        .clone()
        .or_else(|| {
            input
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .filter(|stem| !stem.is_empty())
        })
        .unwrap_or_else(|| "asset".to_string());
    let (mut mesh, stats) = load_static_mesh(&glb, &stem).map_err(Error::msg)?;
    let vertices = mesh.vertex_count();
    let triangles = mesh.triangle_count();

    let (skeleton, align, report) = bind_mesh(&mut mesh, opts);
    let bytes = export_rigged(&mesh, &skeleton).map_err(Error::msg)?;
    let exported = GlbFile::from_bytes(&bytes)
        .map_err(|err| Error::msg(format!("导出的 GLB 无法重新解析（自检失败）：{err}")))?;
    let verify = nh_io::verify_glb(&exported)
        .map_err(|err| Error::msg(format!("校验导出的 GLB 失败（自检未通过）：{err}")))?;

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(out, &bytes)?;

    Ok(BindOutcome {
        out: out.to_path_buf(),
        stats,
        vertices,
        triangles,
        align,
        bind: report,
        glb_bytes: bytes.len(),
        verify_errors: verify.errors(),
        verify_warns: verify.warns(),
    })
}
