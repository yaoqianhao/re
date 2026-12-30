//! FBX 导入：借外部 Blender(bpy) 把 FBX 桥接成 GLB，再并入 nh 管线。
//!
//! neohuman 本体只吃 GLB（`GlbFile::from_path` 校验 magic `glTF`），FBX 属于外部格式，
//! 必须在导入前转换。转换交给 Blender 而不是自己解析：FBX 的轴向约定（Max Z-up vs
//! Maya Y-up）、单位缩放、蒙皮簇语义各家导出器差异极大，手写解析器成本远高于收益。
//!
//! 分工：
//! - `tools/fbx_bridge.py`：实际转换 —— 导入、轴向矫正、缩放归一、落地居中、导出 GLB；
//! - 本模块：定位带 bpy 的解释器 → 拉起脚本 → 解析摘要 → 用 `import_path` 回读体检。
//!
//! 库里刻意不打印任何东西：CLI（`nh import-fbx`）与 GUI（`neohuman-studio` 的「载入资产」）
//! 共用同一份转换实现，各自决定怎么呈现。所有结论都落在 [`BridgeReport`] 里。

use crate::{import_path, ImportOptions, ImportedAsset};
use nh_core::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// 桥接脚本打印摘要用的行前缀。
pub const SUMMARY_PREFIX: &str = "## BRIDGE_JSON ";

/// 一次 FBX 导入的参数。默认值等于"常规角色资产该做的最小矫正"。
#[derive(Debug, Clone)]
pub struct BridgeOptions {
    /// 输出 GLB 路径；缺省与源文件同目录同名（仅扩展名换成 `.glb`）。
    pub output: Option<PathBuf>,
    /// 显式指定 bpy 解释器；缺省按 `NH_BPY_PYTHON` → 仓库 `.venv-bpy` → `python` 探测。
    pub python: Option<String>,
    /// 是否做轴向矫正（两种姿态比竖立度择优）。
    pub fix_axis: bool,
    /// 是否把脚底压到 y=0 并水平居中。
    pub ground: bool,
    /// 是否把根缩放 apply 归一（消掉资产内 root_scale）。
    pub scale_normalize: bool,
    pub animations: bool,
    pub morphs: bool,
}

impl Default for BridgeOptions {
    fn default() -> Self {
        Self {
            output: None,
            python: None,
            fix_axis: true,
            ground: true,
            scale_normalize: true,
            animations: true,
            morphs: true,
        }
    }
}

impl BridgeOptions {
    /// GUI 场景：输出落到指定目录里的 `<stem>.glb`。
    pub fn into_dir(mut self, dir: &Path, stem: &str) -> Self {
        self.output = Some(dir.join(format!("{stem}.glb")));
        self
    }
}

/// 桥接后回读 GLB 得到的体检指标：确认转换产物真的能被 nh 管线吃下。
#[derive(Debug, Clone)]
pub struct AssetHealth {
    pub bones: usize,
    pub vertices: usize,
    pub morph_targets: usize,
    pub animations: usize,
    pub materials: usize,
    /// 头顶到脚底的竖直跨度（米）。
    pub height: f32,
    /// 脚底高度（glTF +Y up 下的最小 y）。
    pub floor_y: f32,
    pub warnings: Vec<String>,
}

impl AssetHealth {
    pub fn measure(asset: &ImportedAsset) -> Self {
        let lod = asset.mesh.lods.first();
        let vertices = lod.map_or(0, |l| l.vertex_count());
        let morph_targets = lod.map_or(0, |l| l.morph_targets.len());
        // nh 内部沿用 glTF 坐标系（+Y up，见 nh_core::axis），竖直轴是 Y 不是 Z
        let mut floor_y = f32::INFINITY;
        let mut top_y = f32::NEG_INFINITY;
        if let Some(lod) = lod {
            for vertex in &lod.vertices {
                floor_y = floor_y.min(vertex.position.y);
                top_y = top_y.max(vertex.position.y);
            }
        }
        if !floor_y.is_finite() {
            floor_y = 0.0;
        }
        let height = if top_y.is_finite() {
            (top_y - floor_y).max(0.0)
        } else {
            0.0
        };
        let mut health = Self {
            bones: asset.skeleton.len(),
            vertices,
            morph_targets,
            animations: asset.animations.len(),
            materials: asset.mesh.materials.len(),
            height,
            floor_y,
            warnings: Vec::new(),
        };
        if health.bones == 0 {
            health
                .warnings
                .push("资产无骨骼：neohuman 需要带蒙皮的角色资产".into());
        }
        if health.vertices == 0 {
            health.warnings.push("资产无顶点".into());
        }
        // 落地容差 1cm：桥接会把脚底压到 y=0，超出说明资产有异常偏移
        if health.floor_y.abs() > 0.01 {
            health.warnings.push(format!(
                "脚底未贴地（y={:.4} m），碰撞胶囊可能浮空/陷地",
                health.floor_y
            ));
        }
        if health.height > 0.0 && !(0.1..=5.0).contains(&health.height) {
            health.warnings.push(format!(
                "身高 {:.3} m 超出常规角色范围，疑似单位缩放残留",
                health.height
            ));
        }
        health
    }

    pub fn ok(&self) -> bool {
        self.warnings.is_empty()
    }

    /// 一句话回执：CLI 与 GUI 都用它做终态提示。
    pub fn headline(&self) -> String {
        format!(
            "骨骼 {} / 顶点 {} / morph {} / 动画 {} / 材质 {} → {}",
            self.bones,
            self.vertices,
            self.morph_targets,
            self.animations,
            self.materials,
            if self.ok() { "通过" } else { "有告警" }
        )
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "bones": self.bones,
            "vertices": self.vertices,
            "morph_targets": self.morph_targets,
            "animations": self.animations,
            "materials": self.materials,
            "height_m": (self.height * 1000.0).round() / 1000.0,
            "floor_y": (self.floor_y * 1000.0).round() / 1000.0,
            "ok": self.ok(),
            "warnings": self.warnings,
        })
    }
}

/// 一次桥接的完整回执。
#[derive(Debug, Clone)]
pub struct BridgeReport {
    pub source: PathBuf,
    /// 实际产出的 GLB（可能由 `--out` 指定，也可能是源文件旁的 `<stem>.glb`）。
    pub output: PathBuf,
    pub output_bytes: u64,
    pub python: PathBuf,
    pub bpy: String,
    pub elapsed: Duration,
    /// 脚本回传的结构化摘要（`## BRIDGE_JSON {...}`）；脚本没打印时为 `None`。
    pub summary: Option<serde_json::Value>,
    pub health: AssetHealth,
}

impl BridgeReport {
    /// 摘要里的一个字段（脚本没回传就是 `None`）。
    pub fn summary_field(&self, key: &str) -> Option<&serde_json::Value> {
        self.summary.as_ref().and_then(|value| value.get(key))
    }

    /// 轴向结论：「根旋转归零」/「保留导入器旋转」。
    pub fn axis_mode_text(&self) -> Option<String> {
        let mode = self.summary_field("axis_mode")?.as_str()?;
        Some(
            match mode {
                "zeroed" => "根旋转归零",
                _ => "保留导入器旋转",
            }
            .to_string(),
        )
    }

    /// 脚本做的事（缩放归一 / 落地 / 转身）逐条列出。
    pub fn adjustments(&self) -> Vec<String> {
        self.summary_field("notes")
            .and_then(|notes| notes.as_array())
            .map(|notes| {
                notes
                    .iter()
                    .filter_map(|note| note.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn height_m(&self) -> Option<f64> {
        self.summary_field("height_m").and_then(|v| v.as_f64())
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "source": self.source.display().to_string(),
            "output": self.output.display().to_string(),
            "output_bytes": self.output_bytes,
            "python": self.python.display().to_string(),
            "bpy": self.bpy,
            "elapsed_ms": self.elapsed.as_millis() as u64,
            "bridge": self.summary,
            "asset": self.health.to_json(),
        })
    }
}

/// 后缀是不是 FBX（大小写不敏感，`.` 前后的空格在 Windows 上很常见）。
pub fn is_fbx(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.trim().eq_ignore_ascii_case("fbx"))
        .unwrap_or(false)
}

/// 缺省输出路径：与源同目录同名，扩展名换成 `.glb`。
pub fn default_output(src: &Path) -> PathBuf {
    src.with_extension("glb")
}

/// 桥接一次：FBX → GLB，并回读体检。
///
/// 不做任何打印，失败原因一律走 `Err`（脚本 stderr 的末 15 行会带出来）。
pub fn bridge(src: &Path, opts: &BridgeOptions) -> Result<BridgeReport> {
    if !src.is_file() {
        return Err(Error::msg(format!("FBX 不存在：{}", src.display())));
    }
    let dst = opts.output.clone().unwrap_or_else(|| default_output(src));
    let script = bridge_script()?;
    let (python, bpy) = resolve_python(opts.python.as_deref())?;

    let started = Instant::now();
    // 摘要只用于展示：脚本改版后即使这一行没了，体检数字仍然是最硬的结论。
    let summary = run_bridge(&python, &script, src, &dst, opts)?;
    let elapsed = started.elapsed();
    let asset = import_path(&dst, ImportOptions::default())?;
    let health = AssetHealth::measure(&asset);

    Ok(BridgeReport {
        source: src.to_path_buf(),
        output_bytes: std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0),
        output: dst,
        python,
        bpy,
        elapsed,
        summary,
        health,
    })
}

fn run_bridge(
    python: &Path,
    script: &Path,
    src: &Path,
    dst: &Path,
    opts: &BridgeOptions,
) -> Result<Option<serde_json::Value>> {
    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut cmd = Command::new(python);
    cmd.arg(script).arg("--in").arg(src).arg("--out").arg(dst);
    if !opts.fix_axis {
        cmd.arg("--no-fix-axis");
    }
    if !opts.ground {
        cmd.arg("--no-ground");
    }
    if !opts.scale_normalize {
        cmd.arg("--no-scale-normalize");
    }
    if !opts.animations {
        cmd.arg("--no-anim");
    }
    if !opts.morphs {
        cmd.arg("--no-morph");
    }
    let output = cmd.output().map_err(|err| {
        Error::msg(format!(
            "无法启动 bpy 解释器 {}：{err}\n可用 --python 指定解释器路径，或用 `python -m pip install bpy` 安装",
            python.display()
        ))
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
        let keep = tail.len().saturating_sub(15);
        tail.drain(..keep);
        return Err(Error::msg(format!(
            "FBX 桥接失败（退出码 {:?}）\n{}",
            output.status.code(),
            tail.join("\n")
        )));
    }
    if !dst.is_file() {
        return Err(Error::msg(format!(
            "桥接脚本报告成功但未产出文件：{}",
            dst.display()
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let summary = stdout
        .lines()
        .find_map(|line| line.strip_prefix(SUMMARY_PREFIX))
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok());
    Ok(summary)
}

/// 定位带 bpy 的解释器，返回 (路径, bpy 版本)。
pub fn resolve_python(explicit: Option<&str>) -> Result<(PathBuf, String)> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = explicit {
        candidates.push(PathBuf::from(p));
    }
    if let Ok(p) = std::env::var("NH_BPY_PYTHON") {
        candidates.push(PathBuf::from(p));
    }
    if let Some(root) = repo_root() {
        candidates.push(venv_python(&root));
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            candidates.push(venv_python(ancestor));
        }
    }
    candidates.push(PathBuf::from("python"));

    let mut probed: Vec<String> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if seen.contains(&candidate) {
            continue;
        }
        seen.push(candidate.clone());
        if candidate.is_absolute() && !candidate.is_file() {
            continue;
        }
        match probe_bpy(&candidate) {
            Some(version) => return Ok((candidate, version)),
            None => probed.push(candidate.display().to_string()),
        }
    }
    Err(Error::msg(format!(
        "未找到可用的 bpy 解释器（已尝试：{}）\n\
         解决方式：用 --python 指定，或在仓库根创建可导入 bpy 的虚拟环境 .venv-bpy\n\
         安装命令：python -m venv .venv-bpy && .venv-bpy\\Scripts\\python -m pip install bpy",
        if probed.is_empty() {
            "无".to_string()
        } else {
            probed.join("、")
        }
    )))
}

fn probe_bpy(python: &Path) -> Option<String> {
    let output = Command::new(python)
        .args(["-c", "import bpy; print(bpy.app.version_string)"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}

fn venv_python(root: &Path) -> PathBuf {
    let venv = root.join(".venv-bpy");
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// 仓库根：编译期路径 `<repo>/crates/nh-io` 上溯两级，保证开发态可用。
fn repo_root() -> Option<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.ancestors().nth(2).map(Path::to_path_buf)
}

/// 桥接脚本路径：`NH_FBX_BRIDGE` → 仓库 `tools/fbx_bridge.py` → exe 上溯。
pub fn bridge_script() -> Result<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(path) = std::env::var("NH_FBX_BRIDGE") {
        candidates.push(PathBuf::from(path));
    }
    if let Some(root) = repo_root() {
        candidates.push(root.join("tools").join("fbx_bridge.py"));
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            candidates.push(ancestor.join("tools").join("fbx_bridge.py"));
        }
    }
    candidates.push(PathBuf::from("tools").join("fbx_bridge.py"));
    candidates.into_iter().find(|p| p.is_file()).ok_or_else(|| {
        Error::msg(
            "找不到桥接脚本 tools/fbx_bridge.py；可用环境变量 NH_FBX_BRIDGE 指定其路径".to_string(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_fbx_extension() {
        assert!(is_fbx(Path::new(r"E:\share\vrmpackage\04\mote3.fbx")));
        assert!(is_fbx(Path::new("MOTE3.FBX")));
        assert!(is_fbx(Path::new("a .Fbx ")));
        assert!(!is_fbx(Path::new("a.glb")));
        assert!(!is_fbx(Path::new("fbx")));
        assert!(!is_fbx(Path::new("")));
    }

    #[test]
    fn default_output_keeps_stem_next_to_source() {
        let out = default_output(Path::new(r"E:\share\vrmpackage\04\mote3.fbx"));
        assert_eq!(out, PathBuf::from(r"E:\share\vrmpackage\04\mote3.glb"));
    }

    #[test]
    fn into_dir_places_named_glb() {
        let opts = BridgeOptions::default().into_dir(Path::new(r"C:\temp\fbx"), "mote3");
        assert_eq!(
            opts.output,
            Some(PathBuf::from(r"C:\temp\fbx").join("mote3.glb"))
        );
    }

    #[test]
    fn default_options_keep_corrections_on() {
        let opts = BridgeOptions::default();
        assert!(opts.fix_axis && opts.ground && opts.scale_normalize);
        assert!(opts.output.is_none());
        assert!(opts.python.is_none());
    }

    #[test]
    fn bridge_script_is_located_in_repo() {
        let script = bridge_script().expect("仓库内应能定位 tools/fbx_bridge.py");
        assert!(script.is_file(), "{} 不存在", script.display());
    }

    #[test]
    fn summary_prefix_is_stable() {
        // 脚本和本模块靠这个前缀握手，改动任一侧都必须同步。
        let script = bridge_script().expect("仓库内应能定位 tools/fbx_bridge.py");
        let text = std::fs::read_to_string(script).expect("读桥接脚本");
        assert!(
            text.contains(SUMMARY_PREFIX.trim_end()),
            "fbx_bridge.py 必须打印以 `{}` 开头的摘要行",
            SUMMARY_PREFIX
        );
    }

    #[test]
    fn missing_source_reports_path() {
        let err = bridge(
            Path::new(r"E:\__not_here__\nope.fbx"),
            &BridgeOptions::default(),
        )
        .expect_err("不存在的 FBX 必须报错");
        let text = err.to_string();
        assert!(text.contains("nope.fbx"), "{text}");
    }
}
