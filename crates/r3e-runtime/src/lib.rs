//! r3e 运行时：窗口、主循环、时间步、headless 模式。
//!
//! 这个 crate 是「引擎自己怎么活」的唯一答案：怎么开窗、怎么计时、一帧里按什么
//! 顺序推进物理/脚本/渲染、没有窗口时怎么把同样的逻辑跑完。
//!
//! 它**不认识任何编辑器协议**。编辑器宿主（`r3e-editor-host`）反过来依赖它，
//! 通过 [`port::EditorService`] 把协议请求接进主循环。这样「跑一次像素回归」
//! 与「开一个编辑器会话」共用同一条帧路径，谁也不用为了对方多链接一堆东西。

pub mod acoustic_viz;
pub mod acoustics;
pub mod app;
mod asset_air_events;
#[cfg(test)]
mod asset_air_scene_tests;
mod asset_attach;
mod asset_color_anim;
pub mod asset_import;
mod asset_interaction;
mod asset_lights;
#[cfg(test)]
mod asset_lights_tests;
mod asset_material_anims;
mod asset_mesh_nodes;
#[cfg(test)]
mod asset_mesh_nodes_tests;
mod asset_missing;
mod asset_physics;
#[cfg(test)]
mod asset_physics_tests;
mod asset_scene;
mod asset_scene_morph;
#[cfg(test)]
mod asset_scene_morph_tests;
mod asset_stem;
pub mod fluid_particles;
pub mod fluid_spray;
pub mod medium;
// 装配单测单独成文件：`asset_scene.rs` 已逼近 size_debt 阈值，测试不宜再塞回去。
mod asset_camera_anim;
#[cfg(test)]
mod asset_camera_anim_tests;
mod asset_cameras;
mod asset_graphs;
mod asset_intensity_anim;
mod asset_pointer_anims;
#[cfg(test)]
mod asset_scene_tests;
mod asset_uv_anim;
mod asset_visibility_anim;
pub mod capture;
pub mod cli;
mod combat_convert;
pub mod combat_fx;
pub mod combat_fx_pool;
pub mod combat_host;
pub mod combat_templates;
pub mod mobile;
pub mod motion_air;
mod motion_convert;
pub mod motion_host;
pub mod motion_templates;
pub mod nav_ops;
pub mod particle;
mod physics_bind;
mod physics_sync;
pub mod port;
pub mod pose_host;
pub mod prefab_ops;
mod preview_anim;
pub mod preview_assembled;
mod preview_components;
pub mod preview_deform;
mod preview_frames;
pub mod preview_geometry;
pub mod preview_host;
mod preview_lights;
pub mod preview_particles;
pub mod probe;
mod quality_capture;
mod quality_probe;
mod scene_material_import;
pub mod terrain_draw;
pub mod terrain_field;
pub mod terrain_host;
pub mod terrain_ops;
pub mod terrain_scene;
pub mod time;

pub use app::{CliOptions, EngineApp, HeadlessReport, HEADLESS_FIXED_DT};
pub use asset_import::{import_asset, AssetImportReport};
pub use capture::{absolute_path, capture_to_file, default_capture_name, CaptureInfo};
pub use cli::{find_project_root, parse, print_usage, run_offscreen_tools, Parsed};
pub use combat_host::CombatHost;
pub use combat_templates::{
    default_combat_template_dir, load_default_combat_templates, CombatTemplateRegistry,
};
pub use motion_host::MotionHost;
pub use motion_templates::{default_template_dir, load_default_templates, TemplateRegistry};
pub use port::{EditorService, EngineAccess};
pub use pose_host::ScenePosePort;
pub use preview_components::PreviewComponent;
pub use preview_host::PreviewHost;
pub use terrain_host::TerrainFacade;
// 脚本宿主与它的装配入口（M2-A03b）：`r3e-script` 已不认识 physics/audio，
// 需要「拿真实门面构造宿主」的调用方从这里拿，不要直接写 `ScriptHost::new`。
pub use r3e_script::ScriptHost;
pub use time::{FrameTimeStats, FrameTimeWindow, FRAME_TIME_WINDOW};

/// 启动引擎：headless 或窗口，二选一。
///
/// `editor` 是可选挂件：给了就每帧从中取编辑器请求，没给就是纯引擎进程。
/// headless 分支**不会**进事件循环——「无窗口」的意义就是没有事件循环，
/// 若在 headless 路径里仍创建 `EventLoop`，那在没有显示设备的 CI 容器里会直接失败。
pub fn run(parsed: cli::Parsed, editor: Option<Box<dyn EditorService>>) -> anyhow::Result<()> {
    log::info!("项目根目录: {}", parsed.root.display());
    log::info!("场景: {}", parsed.scene_path.display());
    log::info!("脚本: {}", parsed.script_path.display());

    let headless_frames = parsed.cli.headless_frames;
    let particle_effect = parsed.cli.particle_effect.clone();
    let particle_node = parsed.cli.particle_node.clone();
    let particle_backend = match parsed.cli.particle_backend.as_deref() {
        None | Some("cpu") => particle::ParticleBackend::Cpu,
        Some("wgpu") => particle::ParticleBackend::Wgpu,
        Some("mixed") => particle::ParticleBackend::Mixed,
        Some(value) => {
            anyhow::bail!("unknown particle backend '{value}'; expected cpu, wgpu or mixed")
        }
    };
    if matches!(
        particle_backend,
        particle::ParticleBackend::Wgpu | particle::ParticleBackend::Mixed
    ) && headless_frames.is_some()
    {
        anyhow::bail!("GPU particle simulation is not available in headless mode");
    }
    if particle_backend != particle::ParticleBackend::Cpu && particle_effect.is_none() {
        anyhow::bail!("--particle-backend wgpu|mixed requires --particle-effect");
    }
    if let Some(count) = parsed.cli.quality_instances {
        if count == 0 || parsed.cli.quality_capture.is_none() || particle_effect.is_none() {
            anyhow::bail!("--quality-instances requires a positive count, --quality-capture and --particle-effect");
        }
    }
    // 预览流：通道是「引擎连启动器」，所以端口必须由启动器给定；
    // 它和 headless（不建窗口 / 不建 GPU）互斥，同时给出只会静默忽略其中一边。
    if parsed.cli.preview_stream {
        if parsed.cli.preview_port.is_none() {
            anyhow::bail!("--preview-stream requires --preview-port");
        }
        if headless_frames.is_some() {
            anyhow::bail!("--preview-stream cannot be combined with --headless-frames");
        }
    }
    let instance_count = if particle_effect.is_some() {
        parsed.cli.quality_instances.unwrap_or(1)
    } else {
        0
    };
    let quality = if let Some(path) = parsed.cli.quality_capture.clone() {
        if path.as_os_str().is_empty() || path.to_string_lossy().starts_with("--") {
            anyhow::bail!("--quality-capture requires a nonempty output path");
        }
        if headless_frames.is_some()
            || parsed.cli.run_seconds.is_some()
            || parsed.cli.capture_frame.is_some()
            || parsed.cli.window_size.is_none()
            || editor.is_some()
            || parsed.cli.rpc_port.is_some()
        {
            anyhow::bail!("--quality-capture requires --window-size and cannot be combined with headless, run-seconds, capture-frame, or RPC");
        }
        let scene = std::fs::read_to_string(&parsed.scene_path)?;
        r3e_doc::parse_scene(&scene).map_err(|e| anyhow::anyhow!("invalid scene: {e}"))?;
        let mut inputs = vec![parsed.scene_path.clone(), parsed.script_path.clone()];
        if let Some(effect) = &particle_effect {
            inputs.push(effect.clone());
        }
        let mut capture =
            quality_capture::QualityCapture::new(path, &inputs).map_err(anyhow::Error::msg)?;
        capture.add_metadata("scene", parsed.scene_path.display().to_string());
        capture.add_metadata("script", parsed.script_path.display().to_string());
        capture.add_metadata(
            "particle_effect",
            particle_effect
                .as_ref()
                .map_or_else(|| "none".into(), |p| p.display().to_string()),
        );
        capture.add_metadata(
            "particle_node",
            particle_node.clone().unwrap_or_else(|| "none".into()),
        );
        capture.add_metadata("particle_instances", instance_count.to_string());
        if let Some(path) = &particle_effect {
            let effect = particle_core::load_effect(path).map_err(|e| {
                anyhow::anyhow!("cannot load particle effect {}: {e}", path.display())
            })?;
            capture.add_metadata("seed", effect.seed.to_string());
        }
        capture.add_metadata("particle_backend", format!("{particle_backend:?}"));
        capture.add_metadata("fixed_dt_s", HEADLESS_FIXED_DT.to_string());
        Some(capture)
    } else {
        None
    };
    let mut app = EngineApp::new(parsed.scene_path, parsed.script_path, parsed.cli, editor);
    // 项目根以解析结果为准（Android 的 cwd 是 `/`，find_project_root 在那里推不出来）。
    app.project_root = parsed.root.clone();
    if let Some(path) = particle_effect {
        for _ in 0..instance_count {
            app.spawn_particle_with_backend(&path, particle_node.as_deref(), particle_backend)
                .map_err(anyhow::Error::msg)?;
        }
        log::info!(
            "粒子特效已载入: {} ({} instances)",
            path.display(),
            instance_count
        );
    } else if particle_node.is_some() {
        anyhow::bail!("--particle-node requires --particle-effect");
    }
    if let Some(capture) = quality {
        capture.check_inputs().map_err(anyhow::Error::msg)?;
        app.enable_quality_capture(capture)
            .map_err(anyhow::Error::msg)?;
    }

    if let Some(frames) = headless_frames {
        // 无头模式不接编辑器：桥的存在意义是「有人在看」，无头进程没有。
        if app.has_editor() {
            log::warn!("--headless-frames 与编辑器桥同时给出，headless 路径将忽略桥");
        }
        let report = app.run_headless(frames, HEADLESS_FIXED_DT);
        println!("{report}");
        return Ok(());
    }

    // 事件循环的构建是平台差异最大的一处（Android 必须把 `android_main` 收到的句柄
    // 交给 winit 的 builder，否则直接 abort），统一收在 `r3e-platform` 里。
    let event_loop = r3e_platform::eventloop::create().map_err(anyhow::Error::msg)?;
    // Poll 而不是 Wait：引擎按帧推进，等事件会让「没有输入就没有帧」，
    // 脚本与物理就停在那儿了。
    event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
    event_loop.run_app(&mut app)?;
    app.quality_result().map_err(anyhow::Error::msg)?;
    Ok(())
}
