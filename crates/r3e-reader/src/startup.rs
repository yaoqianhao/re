//! 启动输入定位：与引擎 `r3e-runtime/src/cli.rs` 及启动器伴生脚本规则同口径。
//!
//! 这里刻意不依赖 `r3e-runtime`（会把 wgpu/winit 等拖进解析器），只复刻目录探测规则。

use std::path::{Path, PathBuf};

use crate::model::Options;

/// 解析后的输入路径。
#[derive(Debug, Clone)]
pub struct ResolvedInputs {
    pub root: PathBuf,
    pub scene: Option<PathBuf>,
    pub script: Option<PathBuf>,
    /// AIR 资产路径（`.air.bin` / `.air.json`）。
    pub air: Option<PathBuf>,
    /// 脚本是否由场景同名推导而来（`foo.r3e.json` → 同目录 `foo.rhai`）。
    pub companion: bool,
}

/// 找项目根：cwd 含 `assets/` → exe 上溯 → `CARGO_MANIFEST_DIR` 上溯。
///
/// 与 `r3e_runtime::cli::find_project_root` 同口径；都找不到时退到 cwd。
pub fn discover_root() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("assets").is_dir() {
            return cwd;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            let Some(current) = dir.clone() else { break };
            if current.join("assets").is_dir() {
                return current;
            }
            dir = current.parent().map(Path::to_path_buf);
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut dir = Some(manifest.clone());
    for _ in 0..4 {
        let Some(current) = dir.clone() else { break };
        if current.join("assets").is_dir() {
            return current;
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    manifest.parent().map(Path::to_path_buf).unwrap_or(manifest)
}

/// 按引擎口径定位场景与脚本。
///
/// * 无位置参数：`<root>/assets/scene.json` + `<root>/scripts/main.rhai`；
/// * 只给场景：脚本按启动器伴生规则找同目录 `<stem>.rhai`（`foo.r3e.json` 或 `foo.json` → `foo.rhai`）；
/// * 两参：按给定路径。
pub fn resolve_inputs(options: &Options) -> ResolvedInputs {
    let root = options.root.clone().unwrap_or_else(discover_root);
    let air = options
        .air
        .as_ref()
        .map(|path| resolve_user_path(&root, path));
    // 只给 AIR 时进入独立 AIR 模式，不回落默认场景/脚本。
    let air_only = air.is_some() && options.scene.is_none() && options.script.is_none();
    let scene = if options.script_only || air_only {
        None
    } else {
        Some(match &options.scene {
            Some(path) => resolve_user_path(&root, path),
            None => root.join("assets/scene.json"),
        })
    };
    let mut companion = false;
    let script = if options.scene_only || air_only {
        None
    } else if let Some(path) = &options.script {
        let resolved = resolve_user_path(&root, path);
        // 显式给了脚本，但它正好是当前场景同目录同名配套 .rhai 时，仍标记为伴生脚本。
        if let Some(scene_path) = scene.as_ref().filter(|_| options.scene.is_some()) {
            if companion_script_for(scene_path).is_some_and(|c| paths_equal(&c, &resolved)) {
                companion = true;
            }
        }
        Some(resolved)
    } else if let Some(scene_path) = scene.as_ref().filter(|_| options.scene.is_some()) {
        match companion_script_for(scene_path) {
            Some(path) => {
                companion = true;
                Some(path)
            }
            None => None,
        }
    } else {
        Some(root.join("scripts/main.rhai"))
    };
    ResolvedInputs {
        root,
        scene,
        script,
        air,
        companion,
    }
}

/// 用户给的相对路径：先按当前目录（引擎 CLI 口径），不存在再按项目根解析。
fn resolve_user_path(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() || path.exists() {
        path.to_path_buf()
    } else {
        let under_root = root.join(path);
        if under_root.exists() {
            under_root
        } else {
            path.to_path_buf()
        }
    }
}

/// 两个路径是否指向同一文件（存在时按规范化路径比较）。
fn paths_equal(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(pa), Ok(pb)) => pa == pb,
        _ => false,
    }
}

/// 场景同目录下的同名 `.rhai` 伴生脚本（与启动器 `jobs.rs` 同口径）。
pub fn companion_script_for(scene: &Path) -> Option<PathBuf> {
    let name = scene.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".r3e.json")
        .or_else(|| name.strip_suffix(".json"))?;
    let script = scene.with_file_name(format!("{stem}.rhai"));
    script.is_file().then_some(script)
}

/// 读取源文本并剥掉 UTF-8 BOM（与 `ScriptHost::load_str` 同口径）。
pub fn read_source(path: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text))
}

/// 显示用路径：尽量相对项目根，统一 `/` 分隔。
pub fn display_path(root: &Path, path: &Path) -> String {
    let shown = path.strip_prefix(root).unwrap_or(path);
    shown.to_string_lossy().replace('\\', "/")
}

/// 输入文件所在目录（相对路径时以当前目录为基准解析出可用的绝对/相对目录）。
pub fn input_dir(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("r3e_reader_startup_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn companion_script_matches_engine_and_launcher_rules() {
        let dir = temp_dir("companion");
        let scene = dir.join("foo.r3e.json");
        fs::write(&scene, "{}").unwrap();
        assert!(companion_script_for(&scene).is_none(), "脚本不存在时不返回");
        let script = dir.join("foo.rhai");
        fs::write(&script, "// demo").unwrap();
        assert_eq!(companion_script_for(&scene), Some(script.clone()));
        let plain = dir.join("bar.json");
        fs::write(&plain, "{}").unwrap();
        let plain_script = dir.join("bar.rhai");
        fs::write(&plain_script, "// demo").unwrap();
        assert_eq!(companion_script_for(&plain), Some(plain_script));
        assert_eq!(
            companion_script_for(&dir.join("baz.txt")),
            None,
            "非 json 不参与伴生推导"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_inputs_defaults_and_companion() {
        let dir = temp_dir("resolve");
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("scenes/ignored"), "").ok();
        let default = resolve_inputs(&Options {
            root: Some(dir.clone()),
            ..Options::default()
        });
        assert_eq!(default.scene, Some(dir.join("assets/scene.json")));
        assert_eq!(default.script, Some(dir.join("scripts/main.rhai")));
        assert!(!default.companion);

        fs::create_dir_all(dir.join("scenes")).unwrap();
        let scene = dir.join("scenes/demo.r3e.json");
        fs::write(&scene, "{}").unwrap();
        let no_companion = resolve_inputs(&Options {
            root: Some(dir.clone()),
            scene: Some(scene.clone()),
            ..Options::default()
        });
        assert_eq!(no_companion.script, None, "无同名脚本时不瞎配");

        let script = dir.join("scenes/demo.rhai");
        fs::write(&script, "// demo").unwrap();
        let with_companion = resolve_inputs(&Options {
            root: Some(dir.clone()),
            scene: Some(scene.clone()),
            ..Options::default()
        });
        assert_eq!(with_companion.script, Some(script));
        assert!(with_companion.companion);

        let scene_only = resolve_inputs(&Options {
            root: Some(dir.clone()),
            scene: Some(scene),
            scene_only: true,
            ..Options::default()
        });
        assert_eq!(scene_only.script, None);

        let script_only = resolve_inputs(&Options {
            root: Some(dir.clone()),
            script_only: true,
            ..Options::default()
        });
        assert_eq!(script_only.scene, None);
        assert_eq!(script_only.script, Some(dir.join("scripts/main.rhai")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_source_strips_bom() {
        let dir = temp_dir("bom");
        let path = dir.join("bom.rhai");
        fs::write(&path, "\u{feff}fn on_start() {}").unwrap();
        let text = read_source(&path).unwrap();
        assert!(!text.starts_with('\u{feff}'));
        assert!(text.starts_with("fn on_start"));
        let _ = fs::remove_dir_all(&dir);
    }
}
