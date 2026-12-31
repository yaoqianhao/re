//! 预览前的基座模型预处理（缓存到临时目录，不修改用户资产）。
//!
//! 打包基座里有两类需要现场修正的历史遗留：
//!
//! 1. **男基座唇骨权重错位**：旧包在嘴裂环上限 96 点时导出，六根 `face_lip_*` 骨的权重
//!    整块落在下巴上，唇形轴拖的是下巴而不是嘴唇。`nh_io::apply_lip_weights` 会重跑
//!    `nh_face::reshape_lip_weights` 并把新权重写回 JOINTS_0/WEIGHTS_0。
//! 2. **女基座眼裂过小 + 残留旧眼球贴图**：打包时烘过 `nh_eye_painted`（深色虹膜）并
//!    收过一轮眼眶；预览前把眼贴图回指原图，并把眼裂开口放大到 `EYE_TARGET_*`。
//!
//! 处理结果写到系统临时目录并按「源文件路径 + 字节数 + 修改时间 + 版本」缓存；同时
//! 写出侧车文件：唇色源图、瞳色源图 + 虹膜几何、皮肤材质清单，供实时外观预览复用
//! （避免每次开模型都解析整份 GLB 或重新识别皮肤材质）。

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use nh_io::glb::GlbFile;

use crate::lip_bake::LipTextureSource;
use crate::look_live::EyeLiveSource;

/// 预处理算法版本：修改调整系数/步骤后加一，旧缓存自然失效。
const PREP_VERSION: u32 = 6;

/// 女基座眼裂目标开口（米）：约 27.5 × 12.5 mm，落在原始 Tifa（23.5×9.9）与常见
/// 比例之间，使 37 mm 眼球的虹膜（约 18.5 mm）两侧能露出足够眼白。
pub(crate) const EYE_TARGET_WIDTH: f32 = 0.0275;
pub(crate) const EYE_TARGET_HEIGHT: f32 = 0.0125;

/// 预览预处理结果。
pub struct PreparedPreview {
    /// 视口实际载入的路径（缓存副本或原文件）。
    pub path: PathBuf,
    /// 面向用户的处理说明（有修正时才非空）。
    pub notes: Vec<String>,
    /// 脸皮贴图源图（实时唇色用）。
    pub lip_source: Option<LipTextureSource>,
    /// 眼球贴图源图 + 虹膜几何（实时瞳色用）。
    pub eye_source: Option<EyeLiveSource>,
    /// 皮肤材质清单（实时肤色用）。
    pub skin_materials: Vec<String>,
}

impl PreparedPreview {
    fn empty(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            notes: Vec::new(),
            lip_source: None,
            eye_source: None,
            skin_materials: Vec::new(),
        }
    }
}

/// 是否是本工作台烘焙产物（`*_shape.glb` / `*_baked.glb`）：产物里已经落了修正，
/// 不能再回滚眼贴图或重新预处理。
pub fn is_baked_output(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    name.ends_with("_baked.glb") || name.ends_with("_shape.glb")
}

fn material_names(file: &GlbFile) -> Vec<String> {
    file.array("materials")
        .iter()
        .filter_map(|m| m.get("name").and_then(|v| v.as_str()).map(str::to_owned))
        .collect()
}

fn is_tifa_style(file: &GlbFile) -> bool {
    material_names(file)
        .iter()
        .any(|name| name.to_ascii_lowercase().contains("tifa"))
}

fn has_face_lip_bones(file: &GlbFile) -> bool {
    let nodes = file.array("nodes");
    file.array("skins")
        .first()
        .and_then(|skin| skin.get("joints"))
        .and_then(|v| v.as_array())
        .is_some_and(|joints| {
            joints.iter().any(|joint| {
                joint
                    .as_u64()
                    .and_then(|index| nodes.get(index as usize))
                    .and_then(|node| node.get("name"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|name| name.starts_with("face_lip"))
            })
        })
}

/// 该资产是否属于「非 Tifa 系且带 face_lip 骨」——旧打包男基座需要重塑唇骨权重。
pub(crate) fn file_needs_lip_weight_fix(file: &GlbFile) -> bool {
    !is_tifa_style(file) && has_face_lip_bones(file)
}

fn cache_key(path: &Path) -> String {
    let meta = std::fs::metadata(path).ok();
    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    PREP_VERSION.hash(&mut hasher);
    path.to_string_lossy().hash(&mut hasher);
    len.hash(&mut hasher);
    mtime.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// 预览缓存根目录：按可写性依次尝试 `%LOCALAPPDATA%`、系统临时目录、exe 同目录。
///
/// 受限沙箱 / 只读临时目录里 `temp_dir()` 可能不可写，所以不能只认临时目录。
fn cache_root() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("r3e")
                .join("neohuman-studio-preview"),
        );
    }
    candidates.push(std::env::temp_dir().join("neohuman-studio-preview"));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("neohuman-studio-preview"));
        }
    }
    candidates.into_iter().find(|dir| {
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
        let probe = dir.join(format!(".probe-{}", std::process::id()));
        let ok = std::fs::write(&probe, b"ok").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    })
}

fn cache_paths(source: &Path, root: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let stem = source
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or("model");
    let base = root.join(format!("{stem}-{}.glb", cache_key(source)));
    let meta = PathBuf::from(format!("{}.meta.json", base.display()));
    let lip = PathBuf::from(format!("{}.liprgb", base.display()));
    let eye = PathBuf::from(format!("{}.eyergb", base.display()));
    (base, meta, lip, eye)
}

fn save_sidecar(
    meta_path: &Path,
    lip_path: &Path,
    eye_path: &Path,
    notes: &[String],
    lip: Option<&LipTextureSource>,
    eye: Option<&EyeLiveSource>,
    skin_materials: &[String],
) -> Result<(), String> {
    let lip_meta = lip.map(|source| {
        serde_json::json!({
            "materials": source.material_names,
            "width": source.width,
            "height": source.height,
            "image_index": source.image_index,
        })
    });
    let eye_meta = eye.map(EyeLiveSource::to_json);
    let meta = serde_json::json!({
        "notes": notes,
        "lip": lip_meta,
        "eye": eye_meta,
        "skin_materials": skin_materials,
    });
    std::fs::write(meta_path, meta.to_string())
        .map_err(|error| format!("写预览缓存元数据失败：{error}"))?;
    if let Some(source) = lip {
        std::fs::write(lip_path, &source.rgb)
            .map_err(|error| format!("写唇色源图侧车失败：{error}"))?;
    }
    if let Some(source) = eye {
        std::fs::write(eye_path, &source.rgb)
            .map_err(|error| format!("写瞳色源图侧车失败：{error}"))?;
    }
    Ok(())
}

struct SidecarData {
    notes: Vec<String>,
    lip: Option<LipTextureSource>,
    eye: Option<EyeLiveSource>,
    skin_materials: Vec<String>,
}

fn load_sidecar(meta_path: &Path, lip_path: &Path, eye_path: &Path) -> Option<SidecarData> {
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(meta_path).ok()?).ok()?;
    let notes: Vec<String> = meta
        .get("notes")
        .and_then(|v| v.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let lip = match meta.get("lip").filter(|v| !v.is_null()) {
        Some(lip) => {
            let material_names: Vec<String> = lip
                .get("materials")?
                .as_array()?
                .iter()
                .filter_map(|row| row.as_str().map(str::to_owned))
                .collect();
            let width = lip.get("width")?.as_u64()? as u32;
            let height = lip.get("height")?.as_u64()? as u32;
            let image_index = lip.get("image_index")?.as_u64()? as usize;
            let rgb = std::fs::read(lip_path).ok()?;
            if rgb.len() != width as usize * height as usize * 3 {
                return None;
            }
            Some(LipTextureSource {
                image_index,
                material_names,
                width,
                height,
                rgb,
            })
        }
        None => None,
    };
    let eye = match meta.get("eye").filter(|v| !v.is_null()) {
        Some(eye) => {
            let rgb = std::fs::read(eye_path).ok()?;
            Some(EyeLiveSource::from_json(eye, rgb)?)
        }
        None => None,
    };
    let skin_materials: Vec<String> = meta
        .get("skin_materials")
        .and_then(|v| v.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Some(SidecarData {
        notes,
        lip,
        eye,
        skin_materials,
    })
}

/// 为预览准备模型：必要时生成修正后的缓存副本，并抽取实时外观（唇/瞳/肤色）源数据。
pub fn prepare_preview(path: &Path) -> PreparedPreview {
    let unchanged = || PreparedPreview::empty(path);
    if !path.is_file()
        || path
            .extension()
            .and_then(|v| v.to_str())
            .map_or(true, |ext| !ext.eq_ignore_ascii_case("glb"))
        || is_baked_output(path)
    {
        return unchanged();
    }
    let Some(root) = cache_root() else {
        return unchanged();
    };

    let (cache_path, meta_path, lip_path, eye_path) = cache_paths(path, &root);
    if cache_path.is_file() {
        if let Some(data) = load_sidecar(&meta_path, &lip_path, &eye_path) {
            return PreparedPreview {
                path: cache_path,
                notes: data.notes,
                lip_source: data.lip,
                eye_source: data.eye,
                skin_materials: data.skin_materials,
            };
        }
    }

    let Ok(mut file) = GlbFile::from_path(path) else {
        return unchanged();
    };
    let mut notes: Vec<String> = Vec::new();
    let mut changed = false;

    // 1) 眼球贴图回指原图（只对带 `nh_eye_painted` + 可恢复源图的基座生效）。
    let restored = crate::eye_detect::restore_eye_source(&mut file);
    if restored > 0 {
        changed = true;
        notes.push(format!("眼球贴图已回指原图（{restored} 槽）"));
    }

    // 2) 眼裂开度补到目标尺寸（只放大不缩小；男基座本来就更大 → 无动作）。
    match nh_io::expand_eye_opening(&mut file, EYE_TARGET_WIDTH, EYE_TARGET_HEIGHT) {
        Ok(report) if report.changed > 0 => {
            changed = true;
            notes.push(format!(
                "眼裂 {:.1}×{:.1} → {:.1}×{:.1} mm",
                report.width_before * 1000.0,
                report.height_before * 1000.0,
                report.width_after * 1000.0,
                report.height_after * 1000.0
            ));
        }
        Ok(_) => {}
        Err(error) => notes.push(format!("眼裂调整失败：{error}")),
    }

    // 3) 非 Tifa 系基座（男基座等）重塑唇骨权重。
    if file_needs_lip_weight_fix(&file) {
        match nh_io::apply_lip_weights(&mut file) {
            Ok(report) if report.adjusted > 0 => {
                changed = true;
                notes.push(format!("唇骨权重重塑（{} 顶点）", report.adjusted));
            }
            Ok(_) => {}
            Err(error) => notes.push(format!("唇骨权重重塑失败：{error}")),
        }
    }

    let lip_source = crate::lip_bake::extract_lip_source(&file);
    let live = crate::look_live::extract_sources(&file);

    if !changed {
        return PreparedPreview {
            path: path.to_path_buf(),
            notes,
            lip_source,
            eye_source: live.eye,
            skin_materials: live.skin_materials,
        };
    }

    if let Err(error) = nh_io::save_glb(&file, &cache_path) {
        notes.push(format!("预览缓存写入失败（几何修正未生效）：{error}"));
        return PreparedPreview {
            path: path.to_path_buf(),
            notes,
            lip_source,
            eye_source: live.eye,
            skin_materials: live.skin_materials,
        };
    }
    let _ = save_sidecar(
        &meta_path,
        &lip_path,
        &eye_path,
        &notes,
        lip_source.as_ref(),
        live.eye.as_ref(),
        &live.skin_materials,
    );
    PreparedPreview {
        path: cache_path,
        notes,
        lip_source,
        eye_source: live.eye,
        skin_materials: live.skin_materials,
    }
}
