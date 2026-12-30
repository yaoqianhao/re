//! 重定向执行入口：把「源动作 + 目标角色 → 新 GLB + 报告」封装成库函数。
//!
//! `asset3d-gui` 的“重定向”页签与库调用共用同一条管线：
//! 读源动作 → 读目标骨架 → 建映射 → 逐帧求解 → 写出 → 读回自检 → 渲染报告。

use std::path::{Path, PathBuf};

use super::glb::Glb;
use super::mapping::{load_map_file, BoneMap, MapOverride};
use super::plan::{build_plan, pose_clip, MotionConfig, Plan, Rig};
use super::report::{render, ReportInput};
use super::source::{load_clip, skeleton_from_glb};
use super::verify::{verify, VerifyInput};
use super::writer::write_animation;

/// 一次重定向请求。字段与 GUI“重定向”页签的输入项对应。
#[derive(Clone, Debug)]
pub struct RetargetRequest {
    /// 源动作文件（UE5 骨骼的 .glb / .fbx / .vrm）。
    pub source: PathBuf,
    /// 目标角色（带 mesh + skin 的 .glb / .vrm）。
    pub target: PathBuf,
    /// 输出 GLB 路径（新文件，不得与输入相同）。
    pub out: PathBuf,
    /// 追加/覆盖骨骼映射的 JSON 文件。
    pub map: Option<PathBuf>,
    /// 源文件有多条动作时选用的动作名；`None` 取第 0 条。
    pub anim: Option<String>,
    /// 根位移是否按腿长比例缩放。
    pub scale_motion: bool,
    /// 是否排除 `*Twist01/02` 扭转骨。
    pub no_twist: bool,
    /// 自检代表骨骼；`None` 自动挑选。
    pub picks: Option<Vec<String>>,
}

impl RetargetRequest {
    /// 校验路径存在性、输出扩展名与自覆盖风险。
    pub fn validate(&self) -> Result<(), String> {
        if !self.source.is_file() {
            return Err(format!("源文件不存在：{}", self.source.display()));
        }
        if !self.target.is_file() {
            return Err(format!("目标角色不存在：{}", self.target.display()));
        }
        if self
            .out
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| !e.eq_ignore_ascii_case("glb"))
            .unwrap_or(true)
        {
            return Err("输出路径必须以 .glb 结尾（本工具只写 GLB 容器）".to_string());
        }
        let out_norm = normalize(&self.out);
        if out_norm == normalize(&self.source) || out_norm == normalize(&self.target) {
            return Err("输出不能和源动作 / 目标角色指向同一个文件（会毁掉原始资产）".to_string());
        }
        if let Some(m) = &self.map {
            if !m.is_file() {
                return Err(format!("映射文件不存在：{}", m.display()));
            }
        }
        Ok(())
    }
}

/// 一次重定向的结果：自检结论、统计日志与完整文本报告。
#[derive(Clone, Debug)]
pub struct RetargetOutcome {
    /// 读回自检是否通过。
    pub ok: bool,
    /// 两条结论行（映射命中、输出统计）。
    pub log: String,
    /// 完整人话报告。
    pub report: String,
}

fn normalize(p: &Path) -> String {
    std::fs::canonicalize(p)
        .map(|c| c.to_string_lossy().to_lowercase())
        .unwrap_or_else(|_| p.to_string_lossy().to_lowercase())
}

/// 自检的代表骨骼：优先挑 upperarm / thigh / spine，挑不到就取前三个已映射骨。
fn pick_bones(rig: &Rig, plan: &Plan, want: Option<&Vec<String>>) -> Vec<String> {
    if let Some(list) = want {
        return list.clone();
    }
    let mut out: Vec<String> = Vec::new();
    for keyword in ["Upperarm", "Thigh", "Spine"] {
        let found = plan
            .pairs
            .iter()
            .map(|p| &rig.names[p.dst])
            .find(|name| name.contains(keyword))
            .cloned();
        if let Some(name) = found {
            out.push(name);
        }
    }
    if out.is_empty() {
        for pair in plan.pairs.iter().take(3) {
            out.push(rig.names[pair.dst].clone());
        }
    }
    out
}

/// 执行一次重定向：读写文件、求值、自检并返回结果。
pub fn run(request: &RetargetRequest) -> Result<RetargetOutcome, String> {
    request.validate()?;

    // —— 读源动作
    let src_bytes = std::fs::read(&request.source)
        .map_err(|e| format!("读不到源文件 {}：{e}", request.source.display()))?;
    let src = load_clip(&request.source, &src_bytes, request.anim.as_deref())
        .map_err(|e| format!("解析源动作失败：{e}"))?;
    if src.frame_count() == 0 {
        return Err("源动作里一帧都没有，无法重定向".to_string());
    }

    // —— 读目标角色骨架
    let tgt_bytes = std::fs::read(&request.target)
        .map_err(|e| format!("读不到目标角色 {}：{e}", request.target.display()))?;
    let tgt_glb = Glb::parse(&tgt_bytes).map_err(|e| format!("解析目标角色失败：{e}"))?;
    let tgt_skel = skeleton_from_glb(&tgt_glb).map_err(|e| format!("目标角色骨架读不出来：{e}"))?;
    let target_counts = tgt_glb.asset_counts();
    if tgt_skel.is_empty() {
        return Err("目标角色没有节点/骨架，这不是一个绑定好的角色".to_string());
    }

    // —— 映射与规划
    let overrides: Vec<MapOverride> = match &request.map {
        Some(path) => load_map_file(path)?,
        None => Vec::new(),
    };
    let map = BoneMap::new(&overrides, request.no_twist);
    let plan = build_plan(&src, &tgt_skel, &map);
    if plan.pairs.is_empty() {
        return Err(
            "映射表一条都没命中目标骨架：目标骨骼命名既不是 Tripo 风格也没有映射文件覆盖，\
             无法继续。可以在“映射文件”里指定对应关系。"
                .to_string(),
        );
    }
    let rig = Rig::new(&tgt_skel);

    // —— 逐帧求解
    let cfg = MotionConfig {
        scale_motion: request.scale_motion,
    };
    let posed = pose_clip(&src, &plan, &rig, cfg);

    // —— 写出
    let anim_name = format!("{}_retarget", src.name);
    let written = write_animation(&tgt_bytes, &src, &plan, &rig, &posed, &anim_name)?;
    if written.bytes.len() % 4 != 0 {
        return Err(format!(
            "写出字节数 {} 不是 4 的倍数，GLB 容器对齐有问题",
            written.bytes.len()
        ));
    }
    if let Some(parent) = request.out.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("建不出输出目录 {}：{e}", parent.display()))?;
        }
    }
    std::fs::write(&request.out, &written.bytes)
        .map_err(|e| format!("写不出 {}：{e}", request.out.display()))?;

    // —— 读回自检
    let picks = pick_bones(&rig, &plan, request.picks.as_ref());
    let pick_refs: Vec<&str> = picks.iter().map(String::as_str).collect();
    let report = verify(
        &written.bytes,
        VerifyInput {
            target_counts: &target_counts,
            target_glb: &tgt_glb,
            src: &src,
            plan: &plan,
            rig: &rig,
            cfg,
            animation_index: written.animation_index,
            picks: &pick_refs,
        },
    )?;

    let out_abs = std::fs::canonicalize(&request.out)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| request.out.to_string_lossy().to_string());
    let text = render(ReportInput {
        source_path: &request.source.to_string_lossy(),
        target_path: &request.target.to_string_lossy(),
        out_path: &out_abs,
        src: &src,
        plan: &plan,
        rig: &rig,
        written: &written,
        verify: &report,
        scale_motion: request.scale_motion,
        no_twist: request.no_twist,
        map_file: request.map.as_ref().map(|p| p.to_string_lossy()).as_deref(),
    });
    // 写入口径与读回口径必须一致：不一致说明 JSON 里的 channel 数和实际写出的
    // 轨道数对不上，属于拿来就能骗过「看数量」的假成功。
    if written.channels != report.animation_channels {
        return Err(format!(
            "写入口径不一致：writer 写了 {} 条 channel，读回 JSON 只有 {} 条",
            written.channels, report.animation_channels
        ));
    }
    if (written.duration - report.animation_duration).abs() > 1e-6 {
        return Err(format!(
            "时长对不上：writer 算出 {:.6}s，读回 JSON 是 {:.6}s",
            written.duration, report.animation_duration
        ));
    }
    let log = format!(
        "映射表 {} 条（内置 + 映射覆盖）→ 命中 {} 对，写出 {} 条轨道\n\
         输出 {} | {} 字节 | animations={} channels={} 关键帧={} 时长={:.4}s 采样={} | 覆盖率={:.1}% | 自检={}",
        map.len(),
        plan.pairs.len(),
        written.tracks.len(),
        out_abs,
        written.bytes.len(),
        report.after.animations,
        report.animation_channels,
        written.keyframes,
        report.animation_duration,
        report.animation_samples,
        plan.coverage * 100.0,
        if report.ok() { "通过" } else { "失败" }
    );
    Ok(RetargetOutcome {
        ok: report.ok(),
        log,
        report: text,
    })
}
