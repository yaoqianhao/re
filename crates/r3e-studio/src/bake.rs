//! 角色烘焙：把配方落成 GLB（捏脸 + 体型），直接复用迁移内化的 neohuman 领域库。
//!
//! 流程与 nh-cli / nh-studio 一致：
//! `FaceShapeCatalog::evaluate` → `nh_io::apply_face_shape`（骨骼 rest 烘焙 + morph 权重 + 材质）
//! → `nh_body::solve_body` → `nh_io::apply_body_shape`（只写形态键 + 根外部缩放）→ `nh_io::save`。

use std::path::Path;

use nh_body::{solve_body, BodyCatalog, BodyRecipe};
use nh_customize::face_shape::FaceShapeCatalog;
use nh_io::glb::GlbFile;

use crate::bake_looks::{apply_look_pipeline, LookBakeSummary};
use crate::recipe::StudioRecipe;

/// 一次烘焙的结果摘要（面板与 `--bake` 共用）。
#[derive(Debug, Clone, Default)]
pub struct BakeSummary {
    pub bones_applied: usize,
    pub bones_missing: usize,
    pub face_morphs: usize,
    pub face_morphs_pending: usize,
    pub body_morphs: usize,
    pub body_morphs_pending: usize,
    pub root_scale: f32,
    /// 骨骼轴向对齐是否发生了改动。
    pub bone_space_aligned: bool,
    pub look: LookBakeSummary,
    pub bytes: u64,
}

impl BakeSummary {
    pub fn describe(&self) -> String {
        let mut text = format!(
            "骨骼 {}（缺失 {}）· 捏脸 morph {}（未命中 {}）· 体型 morph {}（未命中 {}）· 根缩放 {:.3}",
            self.bones_applied,
            self.bones_missing,
            self.face_morphs,
            self.face_morphs_pending,
            self.body_morphs,
            self.body_morphs_pending,
            self.root_scale
        );
        let look = &self.look;
        let mut extras: Vec<String> = Vec::new();
        if self.bone_space_aligned {
            extras.push("骨骼轴向已对齐".to_owned());
        }
        if look.canthus_changed > 0 {
            extras.push(format!("内外眦 {} 顶点", look.canthus_changed));
        }
        if look.eyelid_changed > 0 {
            extras.push(format!("眼皮 {} 顶点", look.eyelid_changed));
        }
        if look.lip_weights_reshaped > 0 {
            extras.push(format!("唇骨权重 {} 顶点", look.lip_weights_reshaped));
        }
        if look.lip_changed > 0 {
            extras.push(format!("唇形 {} 顶点", look.lip_changed));
        }
        if look.lip_textures_baked > 0 {
            extras.push("唇色贴图已回写".to_owned());
        }
        if look.detail_layers > 0 {
            extras.push(format!("细节 {} 层已回写", look.detail_layers));
        }
        if look.morph_overrides > 0 {
            extras.push(format!(
                "morph 覆盖 {}（未命中 {}）",
                look.morph_overrides, look.morph_overrides_pending
            ));
        }
        if look.eye_slots > 0 {
            extras.push(format!(
                "眼球槽 {}{}",
                look.eye_slots,
                if look.eye_baked {
                    "（贴图已回写）"
                } else if look.eye_tinted {
                    "（因子）"
                } else {
                    ""
                }
            ));
        }
        if look.skin_materials > 0 {
            extras.push(format!(
                "肤色 {} 槽{}",
                look.skin_materials,
                if look.skin_baked > 0 {
                    "（贴图已回写）"
                } else {
                    ""
                }
            ));
        }
        if look.nail_patches > 0 {
            extras.push(format!("指甲 {} 片", look.nail_patches));
        }
        if !extras.is_empty() {
            text.push_str(&format!(" · {}", extras.join(" · ")));
        }
        for note in &look.notes {
            text.push_str(&format!(" · {note}"));
        }
        text.push_str(&format!(" · {} B", self.bytes));
        text
    }
}

fn shape_bake(recipe: &StudioRecipe, base_path: &Path) -> Result<(GlbFile, BakeSummary), String> {
    recipe.validate()?;
    if !base_path.is_file() {
        return Err(format!("基座模型不存在：{}", base_path.display()));
    }
    let mut file =
        GlbFile::from_path(base_path).map_err(|error| format!("读取基座失败：{error}"))?;
    let (skeleton, _) =
        nh_io::skeleton_from_glb(&file).map_err(|error| format!("解析骨架失败：{error}"))?;

    // 女性基座（Tifa）：清掉底肤贴图里的旧衣物痕迹（失败只告警，不中断导出）。
    let female_base = base_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("female");
    if female_base {
        if let Err(error) = nh_io::tifa_clean::apply_clean_tifa_skin(&mut file) {
            eprintln!("女性基座素肤贴图未写入产物：{error}");
        }
    }

    // 体型落地必须在捏脸 rest 烘焙之前：它只写形态键权重与根缩放，要求网格仍是
    // 资产原 rest；`apply_face_shape` 会改 POSITION 并重算 IBM。
    let body_catalog = BodyCatalog::default_human();
    let body_recipe = BodyRecipe {
        values: recipe.body_shape.clone(),
    };
    let body_out = solve_body(&skeleton, &body_catalog, &body_recipe);
    let (file, body_report) = nh_io::apply_body_shape(&file, &body_out)
        .map_err(|error| format!("体型落地失败：{error}"))?;

    // 骨骼轴向统一：必须发生在捏脸骨骼偏移之前，否则偏移会按原生轴转到错误方向。
    let (file, bone_space) =
        nh_io::align_bone_frames(file).map_err(|error| format!("统一骨骼轴向失败：{error}"))?;

    let face_catalog = FaceShapeCatalog::default_human();
    let face_recipe = recipe.face_recipe(&face_catalog);
    let mut face_out = face_catalog.evaluate(&face_recipe);
    // 眼部只烘焙骨骼偏移（与 neohuman 导出口径一致）：`shape_eye_*` 由骨骼驱动，
    // 保留会把「眼皮动了、眼球不动」写进产物。
    face_out
        .morphs
        .retain(|(name, _)| !name.starts_with("shape_eye"));
    let (file, face_report) = nh_io::apply_face_shape(&file, &face_out)
        .map_err(|error| format!("捏脸落地失败：{error}"))?;

    let (file, look) = apply_look_pipeline(file, recipe, &face_recipe.values)?;

    Ok((
        file,
        BakeSummary {
            bones_applied: face_report.bones_applied.len(),
            bones_missing: face_report.bones_missing.len(),
            face_morphs: face_report.morphs_applied.len(),
            face_morphs_pending: face_report.morphs_pending.len(),
            body_morphs: body_report.morphs_applied.len(),
            body_morphs_pending: body_report.morphs_pending.len(),
            root_scale: body_report.root_scale,
            bone_space_aligned: bone_space.changed,
            look,
            bytes: 0,
        },
    ))
}

/// 把配方烘焙到 GLB 输出路径（单文件，GUI / 旧式 CLI 使用）。
pub fn bake_character(
    recipe: &StudioRecipe,
    base_path: &Path,
    out_path: &Path,
) -> Result<BakeSummary, String> {
    let (file, mut summary) = shape_bake(recipe, base_path)?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("创建输出目录失败：{error}"))?;
        }
    }
    nh_io::save_glb(&file, out_path).map_err(|error| format!("写出 GLB 失败：{error}"))?;
    summary.bytes = std::fs::metadata(out_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    Ok(summary)
}

/// 一次目录导出的产物（对齐 neohuman 当前打包输出命名）。
#[derive(Debug, Clone)]
pub struct BakeBundle {
    pub shape_path: std::path::PathBuf,
    pub baked_path: std::path::PathBuf,
    pub recipe_path: std::path::PathBuf,
    pub verify_path: std::path::PathBuf,
    pub summary: BakeSummary,
}

/// 目录导出：`<stem>_shape.glb`（形态键权重 + rest 烘焙）、`<stem>_baked.glb`
/// （`nh_io::bake_morphs` 把权重烘进顶点）、`<stem>.face-shape.recipe.json`
/// 与 `<stem>_shape.verify.md`。
pub fn bake_bundle(
    recipe: &StudioRecipe,
    base_path: &Path,
    out_dir: &Path,
    stem: &str,
) -> Result<BakeBundle, String> {
    let stem = stem.trim();
    let stem = if stem.is_empty() { "character" } else { stem };
    let (file, mut summary) = shape_bake(recipe, base_path)?;
    std::fs::create_dir_all(out_dir).map_err(|error| format!("创建输出目录失败：{error}"))?;
    let shape_path = out_dir.join(format!("{stem}_shape.glb"));
    nh_io::save_glb(&file, &shape_path).map_err(|error| format!("写出 shape GLB 失败：{error}"))?;
    let (baked, _) = nh_io::bake_morphs(&file, &nh_io::MorphBakeOptions::default())
        .map_err(|error| format!("形态键烘焙失败：{error}"))?;
    let baked_path = out_dir.join(format!("{stem}_baked.glb"));
    nh_io::save_glb(&baked, &baked_path)
        .map_err(|error| format!("写出 baked GLB 失败：{error}"))?;
    let recipe_path = out_dir.join(format!("{stem}.face-shape.recipe.json"));
    recipe.save(&recipe_path)?;
    let verify_path = out_dir.join(format!("{stem}_shape.verify.md"));
    let verify = nh_io::verify_glb(&file).map_err(|error| format!("校验导出 GLB 失败：{error}"))?;
    std::fs::write(
        &verify_path,
        verify.to_markdown(&base_path.to_string_lossy()),
    )
    .map_err(|error| format!("写出 verify.md 失败：{error}"))?;
    summary.bytes = std::fs::metadata(&baked_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    Ok(BakeBundle {
        shape_path,
        baked_path,
        recipe_path,
        verify_path,
        summary,
    })
}

/// neohuman-studio 使用的基座模型（相对 `assets/humanbase` 或打包后的 `assets` 根）。
pub const DEFAULT_BASE_ASSET: &str = "female/humanbase_female.glb";
/// 第二个基座页条目：男性基座。
pub const MALE_WARDROBE_BASE_ASSET: &str = "male/humanbase_male.glb";
/// 当前使用的两套基座模型。
pub const PRIMARY_BASE_ASSETS: [(&str, &str); 2] = [
    (DEFAULT_BASE_ASSET, "女性基座"),
    (MALE_WARDROBE_BASE_ASSET, "男性基座"),
];

/// 在资产根下定位基座：优先保留 `female/...` 层级，兼容打包后平铺同名文件。
pub(crate) fn base_asset_path(assets_dir: &Path, rel: &str) -> Option<std::path::PathBuf> {
    let nested = assets_dir.join(rel);
    if nested.is_file() {
        return Some(nested);
    }
    let flat = assets_dir.join(Path::new(rel).file_name()?);
    flat.is_file().then_some(flat)
}

/// 基座资产列表（仅两套：女性基座 / 男性基座）。
pub fn list_base_assets(assets_dir: &Path) -> Vec<(std::path::PathBuf, &'static str)> {
    PRIMARY_BASE_ASSETS
        .iter()
        .filter_map(|(rel, label)| base_asset_path(assets_dir, rel).map(|path| (path, *label)))
        .collect()
}

/// 默认基座：优先女性基座 `female/humanbase_female.glb`。
pub fn default_base_asset(assets_dir: &Path) -> Option<std::path::PathBuf> {
    list_base_assets(assets_dir)
        .into_iter()
        .next()
        .map(|(path, _)| path)
}

/// 与 neohuman 当前代码一致的默认导出目录：`<exe 所在目录>/studio-export`。
pub fn default_export_dir() -> std::path::PathBuf {
    let base = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("studio-export")
}

/// 既有配方列表：`<assets_dir>/recipes/*.json`。
pub fn list_recipe_assets(assets_dir: &Path) -> Vec<std::path::PathBuf> {
    let dir = assets_dir.join("recipes");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map(|read| {
            read.flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}
