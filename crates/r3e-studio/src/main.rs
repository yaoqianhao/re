//! `neohuman-studio` 入口：角色工作台独立 GUI/exe
//! （r3e 渲染器 + 配方面板 + 动作/光照/后期 + neohuman 捏脸/体型参数表与烘焙导出）。
//!
//! 用法：
//!   neohuman-studio [模型.glb | 配方.json]
//!   neohuman-studio --asset <基座.glb> [--preset <id|下标>] [--recipe <配方.json>] [--capture <输出.png>]
//!   neohuman-studio --smoke <配方.json>
//!   neohuman-studio --bake [--asset <基座.glb>] [--preset <id|下标>] [--recipe <配方.json>] --out <输出目录>
//!   neohuman-studio --bake <配方.json> --base <基座.glb> --out <输出.glb>

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use r3e_tool_kit::eframe;

mod app;
mod bake;
mod bake_looks;
mod color_editor;
mod detail_draw;
mod detail_fx;
mod detail_layers;
mod detail_map;
mod detail_paint;
#[cfg(test)]
mod detail_paint_tests;
mod eye_detect;
mod face_audit;
mod face_live;
mod face_looks;
mod focus;
mod lip_bake;
mod lip_shape_live;
mod look_live;
mod model_prep;
mod panels;
mod panels_face;
mod panels_looks;
mod recipe;
mod skin_palette;

use std::path::PathBuf;

use app::StudioApp;

const USAGE: &str = "\
neohuman-studio — r3e 角色工作台（独立 GUI/exe，兼容 nh-recipe/1）

用法:
  neohuman-studio [模型.glb | 配方.json]
  neohuman-studio --asset <基座.glb> [--preset <id|下标>] [--recipe <配方.json>] [--set <id=值>]... [--view full|head|eyes|lips|ears|hands|...] [--capture <输出.png>]
  neohuman-studio --smoke <配方.json>
  neohuman-studio --bake [--asset <基座.glb>] [--preset <id|下标>] [--recipe <配方.json>] [--set <id=值>]... --out <输出目录>
  neohuman-studio --bake <配方.json> --base <基座.glb> --out <输出.glb>

--bake 输出到目录时对齐 neohuman 当前打包输出：
  <stem>_shape.glb / <stem>_baked.glb / <stem>.face-shape.recipe.json

面板：角色配方 / 基座素材 / 捏脸（全量参数 + 8 预设） / 体型（36 参数） /
      表情 morph / 光照 / 后期 / 动作包（引擎视口实时生效）+ 烘焙 GLB 导出。
";

fn looks_like_recipe(value: &str) -> bool {
    value
        .rsplit(['.', '/', '\\'])
        .next()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

fn take_arg(argv: &[String], i: &mut usize, name: &str) -> String {
    *i += 1;
    match argv.get(*i) {
        Some(value) => value.clone(),
        None => {
            eprintln!("{name} 缺少参数值");
            std::process::exit(2);
        }
    }
}

fn parse_set(raw: &str) -> (String, f32) {
    let Some((id, value)) = raw.split_once('=') else {
        eprintln!("--set 要写成 id=值（收到 `{raw}`）");
        std::process::exit(2);
    };
    let id = id.trim();
    if id.is_empty() {
        eprintln!("--set 缺少参数 id：`{raw}`");
        std::process::exit(2);
    }
    let Some(value) = value.trim().parse::<f32>().ok().filter(|v| v.is_finite()) else {
        eprintln!("--set 的值 `{raw}` 不是有限数字");
        std::process::exit(2);
    };
    (id.to_owned(), value)
}

fn main() -> eframe::Result<()> {
    let mut model: Option<PathBuf> = None;
    let mut recipe: Option<PathBuf> = None;
    let mut preset: Option<String> = None;
    let mut sets: Vec<(String, f32)> = Vec::new();
    let mut capture: Option<PathBuf> = None;
    let mut bake_mode = false;
    let mut bake_base: Option<PathBuf> = None;
    let mut bake_out: Option<PathBuf> = None;
    let mut view: Option<String> = None;
    let mut smoke = false;
    let mut positional: Vec<PathBuf> = Vec::new();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0usize;
    while i < argv.len() {
        let arg = argv[i].as_str();
        match arg {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--model" | "--asset" => {
                model = Some(PathBuf::from(take_arg(&argv, &mut i, arg)));
            }
            "--recipe" => recipe = Some(PathBuf::from(take_arg(&argv, &mut i, arg))),
            "--preset" => preset = Some(take_arg(&argv, &mut i, arg)),
            "--view" => view = Some(take_arg(&argv, &mut i, arg)),
            "--set" => sets.push(parse_set(&take_arg(&argv, &mut i, arg))),
            "--capture" | "--screenshot" | "--shot" => {
                capture = Some(PathBuf::from(take_arg(&argv, &mut i, arg)));
            }
            "--bake" => {
                bake_mode = true;
                // 兼容旧式 `--bake <配方.json>` 写法。
                if let Some(next) = argv.get(i + 1) {
                    if !next.starts_with('-') && looks_like_recipe(next) {
                        i += 1;
                        recipe = Some(PathBuf::from(next));
                    }
                }
            }
            "--base" => bake_base = Some(PathBuf::from(take_arg(&argv, &mut i, arg))),
            "--out" => bake_out = Some(PathBuf::from(take_arg(&argv, &mut i, arg))),
            "--smoke" => smoke = true,
            other if other.starts_with("--model=") || other.starts_with("--asset=") => {
                model = Some(PathBuf::from(&other["--model=".len()..]));
            }
            other if other.starts_with("--recipe=") => {
                recipe = Some(PathBuf::from(&other["--recipe=".len()..]));
            }
            other if other.starts_with("--preset=") => {
                preset = Some(other["--preset=".len()..].to_owned());
            }
            other if other.starts_with("--view=") => {
                view = Some(other["--view=".len()..].to_owned());
            }
            other if other.starts_with("--set=") => {
                sets.push(parse_set(&other["--set=".len()..]));
            }
            other if other.starts_with("--out=") => {
                bake_out = Some(PathBuf::from(&other["--out=".len()..]));
            }
            other if other.starts_with("--base=") => {
                bake_base = Some(PathBuf::from(&other["--base=".len()..]));
            }
            other => positional.push(PathBuf::from(other)),
        }
        i += 1;
    }

    if bake_mode {
        let base = bake_base
            .or(model)
            .or_else(|| bake::default_base_asset(&app::locate_assets_dir()));
        let Some(base) = base else {
            eprintln!(
                "--bake 找不到基座：请用 --asset/--base 指定，或确认 assets/humanbase（开发）/ assets（打包）下存在基座 GLB"
            );
            std::process::exit(2);
        };
        let Some(out) = bake_out else {
            eprintln!("--bake 需要 --out <输出目录或 .glb>");
            std::process::exit(2);
        };
        let (mut studio_recipe, notes) = match recipe {
            Some(path) => match recipe::StudioRecipe::load(&path) {
                Ok(loaded) => loaded,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            },
            None => (recipe::StudioRecipe::default(), Vec::new()),
        };
        if let Some(spec) = preset {
            let catalog = nh_customize::face_shape::FaceShapeCatalog::default_human();
            match studio_recipe.apply_face_preset_spec(&spec, &catalog) {
                Ok(message) => println!("预设：{message}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            }
        }
        let face_catalog = nh_customize::face_shape::FaceShapeCatalog::default_human();
        let body_catalog = nh_body::BodyCatalog::default_human();
        for (id, value) in &sets {
            match studio_recipe.set_param(id, *value, &face_catalog, &body_catalog) {
                Ok(applied) => println!("参数：{id} = {applied}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            }
        }
        println!("配方对齐说明 {} 条", notes.len());
        let is_glb_file = out
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
        if is_glb_file {
            match bake::bake_character(&studio_recipe, &base, &out) {
                Ok(summary) => {
                    println!("{}", summary.describe());
                    println!("已写出：{}", out.display());
                    std::process::exit(0);
                }
                Err(error) => {
                    eprintln!("烘焙失败：{error}");
                    std::process::exit(3);
                }
            }
        }
        let stem = base
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("character");
        match bake::bake_bundle(&studio_recipe, &base, &out, stem) {
            Ok(bundle) => {
                println!("{}", bundle.summary.describe());
                println!("已写出：{}", bundle.shape_path.display());
                println!("已写出：{}", bundle.baked_path.display());
                println!("已写出：{}", bundle.recipe_path.display());
                println!("已写出：{}", bundle.verify_path.display());
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("烘焙失败：{error}");
                std::process::exit(3);
            }
        }
    }

    for path in positional {
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            recipe = Some(path);
        } else if model.is_none() {
            model = Some(path);
        }
    }

    if smoke {
        let Some(path) = recipe else {
            eprintln!("--smoke 需要配方 JSON 路径");
            std::process::exit(2);
        };
        match recipe::StudioRecipe::load(&path) {
            Ok((recipe, notes)) => {
                println!(
                    "配方 {}：{} · v{} · 捏脸 {} 项 · 体型 {} 项 · 对齐说明 {} 条",
                    path.display(),
                    recipe.name,
                    recipe.version,
                    recipe.face_shape.len(),
                    recipe.body_shape.len(),
                    notes.len()
                );
                for note in &notes {
                    println!("  - {note}");
                }
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        }
    }

    let startup = app::Startup {
        model,
        recipe,
        preset,
        sets,
        export_dir: bake_out,
        capture,
        view,
    };
    r3e_tool_kit::run_window(
        "r3e 角色工作台",
        [1480.0, 920.0],
        [1000.0, 640.0],
        move |cc| StudioApp::new(cc, startup.clone()),
    )
}
