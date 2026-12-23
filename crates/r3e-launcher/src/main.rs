mod jobs;
mod profile;
mod ui;

use std::path::PathBuf;

use eframe::egui;
use profile::discover_repo_root;
use ui::LauncherApp;

fn main() -> eframe::Result<()> {
    let root = discover_repo_root().unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(1);
    });
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([1100.0, 700.0]),
        ..Default::default()
    };
    let app_root: PathBuf = root;
    eframe::run_native(
        "r3e 启动器",
        options,
        Box::new(move |context| Ok(Box::new(LauncherApp::new(context, app_root.clone())))),
    )
}
