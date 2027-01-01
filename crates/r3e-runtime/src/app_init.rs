//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;

impl EngineApp {
    /// 是否挂了编辑器宿主（headless 启动时据此提醒「桥不会被消费」）。
    pub(crate) fn has_editor(&self) -> bool {
        self.editor.is_some()
    }

    /// 当前固定步长；`None` 表示按墙钟计时（有窗口的常规运行）。
    #[allow(dead_code)] // 对外诊断口径预留，当前无调用点；拆分到独立模块后 clippy 开始检查
    pub(crate) fn fixed_step(&self) -> Option<f32> {
        self.fixed_dt
    }

    /// 无窗口运行：不建窗口、不建 GPU 资源，按固定步长推进 `frames` 帧。
    ///
    /// 这是 M0 的「可验证地基」——CI 机器（包括完全没有显卡的机器）也能证明
    /// 「脚本 tick → 场景命令 → 世界矩阵」这条链路真的在推进，而不是只证明
    /// 「能编译」。不画帧，所以不依赖 `renderer`；物理与脚本照常跑。
    ///
    /// 返回的 [`HeadlessReport`] 里带世界指纹：解耦类改动只要「600 帧后指纹不变」
    /// 就能证明自己只改了结构、没改行为。
    pub(crate) fn run_headless(&mut self, frames: u64, dt: f32) -> HeadlessReport {
        self.fixed_dt = Some(dt.max(0.0));
        log::info!("headless 启动: {frames} 帧 × {:.4}s", dt);
        for _ in 0..frames {
            // 截图 / 退出等「跑到某一帧就收摊」的请求，在无头模式下同样生效。
            if self.exit_pending {
                log::info!("headless 提前结束于第 {} 帧", self.frame_index);
                break;
            }
            self.step_and_render();
        }
        let (scene_nodes, camera) = {
            let scene = self.scene.borrow();
            (
                scene.len(),
                [
                    scene.camera.position.x,
                    scene.camera.position.y,
                    scene.camera.position.z,
                ],
            )
        };
        let mut fingerprint = FNV_OFFSET;
        mix_u64(&mut fingerprint, self.frame_index);
        mix_u64(&mut fingerprint, self.time.to_bits());
        mix_u64(&mut fingerprint, scene_nodes as u64);
        for axis in camera {
            mix_u64(&mut fingerprint, u64::from(axis.to_bits()));
        }
        HeadlessReport {
            frames: self.frame_index,
            sim_seconds: self.time,
            scene_nodes,
            camera,
            fingerprint,
        }
    }

    /// 装配一个运行时。
    ///
    /// `editor` 由调用方（`r3e` 薄壳 / `r3e-editor-host` 的使用方）注入：
    /// 运行时只把 `--rpc-port` 当作一个数值透传，不解释协议、不开端口，
    /// 每帧按上限把 [`EngineAccess`] 喂给实现了 [`EditorService`] 的对象。
    pub(crate) fn new(
        scene_path: PathBuf,
        script_path: PathBuf,
        cli: CliOptions,
        editor: Option<Box<dyn EditorService>>,
    ) -> Self {
        let scene_src = std::fs::read_to_string(&scene_path).unwrap_or_else(|e| {
            log::warn!(
                "读取场景 {} 失败（{e}），使用内置兜底场景",
                scene_path.display()
            );
            FALLBACK_SCENE.to_string()
        });

        let mut scene = match r3e_doc::parse_scene(&scene_src) {
            Ok(s) => s,
            Err(e) => {
                log::error!("场景解析失败: {e}，使用内置兜底场景");
                r3e_doc::parse_scene(FALLBACK_SCENE).expect("兜底场景必须合法")
            }
        };
        // S4-A：材质贴图的相对路径统一按「场景根目录」（`--assets-root` 优先）解析。
        // 渲染层拿 `Scene` 里的这个目录把路径算成 AssetId，导入贴图也用同一份。
        let texture_base_dir =
            scene_material_import::texture_base_dir(&scene_path, cli.assets_root.as_deref());
        scene.set_texture_base_dir(Some(texture_base_dir.clone()));
        log::info!("场景 `{}` 载入完成：{} 个物件", scene.name, scene.len());

        // 资产导入：命令行 `--asset` 与场景文件 `assets` 段合并（命令行排在前面）。
        // 场景里的相对路径按 `--assets-root` 解析，未指定时退回场景文件所在目录；
        // 导入失败不阻断启动。
        let asset_specs =
            collect_asset_specs(&scene, &scene_path, cli.assets_root.as_deref(), &cli.assets);
        let asset_specs = Rc::new(RefCell::new(asset_specs));
        let mut library = scene_material_import::load_assets(&asset_specs.borrow());
        // S4-A：场景材质表里的贴图是**独立图片**，网格资产导入不会带上它们，
        // 必须在这里单独进库。缺文件只报警不阻断（文档层校验会报 texture_missing）。
        scene_material_import::load_scene_material_textures(
            &mut library,
            &scene,
            &texture_base_dir,
        );
        let assets: Rc<RefCell<Arc<AssetLibrary>>> = Rc::new(RefCell::new(Arc::new(library)));

        // 物理：默认关闭；场景文件 physics 段 -> 命令行覆盖（后者优先且会粘住热重载）
        let mut physics = Physics::new();
        if let Err(e) = physics.apply_config(PhysicsConfig::from_scene(&scene.physics)) {
            log::warn!("场景物理配置未应用: {e}");
        }
        if !cli.is_empty() {
            if let Err(e) = physics.apply_override(cli.to_config()) {
                log::warn!("命令行物理选项未应用: {e}");
            }
        }
        log::info!(
            "物理: {} / 后端 {} / 能力 [{}] / CCD 默认 {} / 重力 {:?} / 地面 {}",
            if physics.enabled() {
                "启用"
            } else {
                "关闭"
            },
            physics.kind().name(),
            physics.capabilities().summary(),
            if physics.capabilities().ccd {
                if physics.ccd_default() {
                    "on"
                } else {
                    "off"
                }
            } else {
                "不支持"
            },
            physics.gravity.to_array(),
            physics.ground()
        );

        let scene = Rc::new(RefCell::new(Document::new(scene)));
        let physics = Rc::new(RefCell::new(physics));
        let input = Rc::new(RefCell::new(InputState::default()));

        // 音频：只有 app 层碰设备。拿不到设备就静默降级（Audio 内部已兜底），
        // 引擎不会因为没声卡 / 驱动异常起不来。
        let audio = Rc::new(RefCell::new(Audio::open_default()));
        log::info!("音频: {}", audio.borrow_mut().status_line());

        // P2：动作运动模板运行期开关（启动器经 CLI / 环境变量透传；默认 script / 关）。
        let motion_writeback = cli
            .motion_writeback
            .clone()
            .or_else(|| std::env::var("R3E_MOTION_WRITEBACK").ok())
            .as_deref()
            .and_then(r3e_core::host::WritebackModeDto::parse)
            .unwrap_or_default();
        let motion_contact_rotation = cli.motion_contact_rotation.unwrap_or_else(|| {
            std::env::var("R3E_MOTION_CONTACT_ROTATION")
                .ok()
                .and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "on" | "yes" => Some(true),
                    "0" | "false" | "off" | "no" => Some(false),
                    _ => None,
                })
                .unwrap_or(false)
        });
        log::info!(
            "[motion] 写回模式 {} / 接触旋转 {}",
            motion_writeback.as_str(),
            if motion_contact_rotation { "on" } else { "off" }
        );

        // 能力面注入（M2-A03b / M2-C06）：脚本只认 trait，真门面由装配层包成 host。
        let (mut scripts, combat_fx) = crate::terrain_host::script_host(
            scene.clone(),
            physics.clone(),
            input.clone(),
            audio.clone(),
            motion_writeback,
            motion_contact_rotation,
        );
        let motion = scripts.action_motion_handle();
        let combat = scripts.combat_handle();

        // UI 指针交互与脚本宿主共用同一份状态：app 推进、脚本读。
        let ui_interaction = scripts.ui_interaction();
        scripts.set_base_scene(scene_src.clone());

        // 场景栈与脚本宿主共用同一份状态：脚本只读层名，写只发生在宿主侧。
        let scene_stack = scripts.scene_stack_handle();

        // 包围盒表（扩展三十四）：宿主每帧填充，脚本 `pick_at` 读同一个 `Rc`。
        let pick_bounds = scripts.pick_bounds_handle();
        // 网格水体求解场快照（Phase 3）：物理推进后填充，脚本 / 渲染读同一个 `Rc`。
        let fluid_fields = scripts.fluid_fields_handle();
        // Phase 5：耦合场统计（脚本 `fluid_smoke_info` 只读）。
        let fluid_coupling_stats = scripts.fluid_coupling_handle();

        {
            // 起始场景就是第 0 层：这样 `scene_back()` 在"还没切过"时有确定的语义
            // （没有更早的层 → 拒绝），而不是"栈为空"这种要和 0 层区分开的特例。
            let mut stack = scene_stack.borrow_mut();
            let entry = StackEntry::capture(
                scene.borrow().name.clone(),
                scene_path.display().to_string(),
                &scene.borrow(),
            );
            stack.push(entry);
        }

        // 资产节点：按资产内节点路径 spawn，重名自动加 `#N` 后缀
        let asset_nodes: Rc<RefCell<Vec<NodeId>>> = Rc::new(RefCell::new(Vec::new()));
        if !assets.borrow().is_empty() {
            scene.borrow_mut().write(|scene| {
                let spawned = spawn_asset_nodes(
                    scene,
                    &assets.borrow(),
                    &asset_specs.borrow(),
                    &mut asset_nodes.borrow_mut(),
                    cli.show_bones,
                );
                log::info!("资产节点已 spawn: {spawned} 个");
                scene.update_world_transforms();
            });
        }

        // 扩展三十六：带形变形状的资产网格统一登记绑定（含场景 `objects` 里
        // `asset:...#n` 显式引用、不走 spawn 的那批）。形状数是网格的属性，
        // 脚本数不出来，所以在这里一次定好；权重初值全 0，像素与无形变能力时逐位相同。
        {
            let library = assets.borrow().clone();
            let bound = scene
                .borrow_mut()
                .write(|s| attach_morph_bindings(s, &library));
            if bound > 0 {
                log::info!("形变绑定已登记: {bound} 个网格");
            }
        }

        let particle_scene_rebuilt = Rc::new(Cell::new(false));
        // 场景热重载 / F5 会把场景重放成纯净 JSON，资产节点与动画实例需要补挂回去
        {
            let hook_nodes = asset_nodes.clone();
            let hook_assets = assets.clone();
            let hook_specs = asset_specs.clone();
            let show_bones = cli.show_bones;
            let particle_scene_rebuilt = particle_scene_rebuilt.clone();
            scripts.set_rebuild_hook(move |scene| {
                particle_scene_rebuilt.set(true);
                // 每次都取当前生效的库与声明：热重载换过库之后，这里必须看到新的那份
                let library = hook_assets.borrow().clone();
                let specs = hook_specs.borrow().clone();
                let mut sink = hook_nodes.borrow_mut();
                sink.clear();
                let spawned = spawn_asset_nodes(scene, &library, &specs, &mut sink, show_bones);
                if spawned > 0 {
                    log::info!("资产节点已随场景重建补挂: {spawned} 个");
                }
                // 重建出来的场景是纯净 JSON，形变绑定同样要补回（扩展三十六）
                attach_morph_bindings(scene, &library);
            });
        }

        let physics_sync = crate::physics_sync::prebound(&physics, &scene, &assets);

        // 脚本必须在资产（含动画实例）就绪之后再跑：`on_start` 里常要枚举 `anims()`
        let script_load_error = if script_path.exists() {
            match scripts.load_file(&script_path) {
                Ok(()) => None,
                Err(e) => {
                    log::error!("脚本载入失败: {e}");
                    Some(e)
                }
            }
        } else {
            log::warn!(
                "脚本 {} 不存在 (script not found)，跳过",
                script_path.display()
            );
            Some(format!("script not found: {}", script_path.display()))
        };

        let scene_mtime = std::fs::metadata(&scene_path)
            .ok()
            .and_then(|m| m.modified().ok());
        // 手柄来源由平台层决定：Android 走 JNI 原生事件桥（gilrs 没有该平台后端，
        // `Gilrs::new()` 必然返回 "does not support current platform"），那边不再尝试
        // gilrs，也不产出「手柄输入不可用」这句会误导人的 warn。
        let gilrs = if r3e_platform::has_native_gamepad() {
            None
        } else {
            match gilrs::Gilrs::new() {
                Ok(g) => {
                    log::info!("手柄子系统就绪 (gamepad ready)");
                    Some(g)
                }
                Err(e) => {
                    log::warn!("手柄子系统初始化失败（{e}），手柄输入不可用");
                    None
                }
            }
        };
        let now = Instant::now();
        particle_scene_rebuilt.set(false);

        Self {
            scene_path,
            script_path,
            window: None,
            renderer: None,
            particles: crate::particle::ParticleSystem::default(),
            particle_scene_rebuilt,
            scene,
            physics,
            scripts,
            motion,
            combat,
            combat_fx,
            fx_particles: crate::combat_fx_pool::FxParticlePool::new(),
            rumble_effect: None,
            script_load_error,
            audio,
            input,
            gilrs,
            cursor_valid: false,
            ui_interaction,
            scene_stack,
            pick_bounds,
            fluid_fields,
            fluid_coupling_stats,
            fluid_spray: crate::fluid_spray::FluidSpray::new(),
            fluid_particles: crate::fluid_particles::FluidParticles::new(),
            pending_fluid_coupling: None,
            last_frame: now,
            last_watch: now,
            time: 0.0,
            frame_index: 0,
            paused: false,
            world_paused: false,
            touch: app_touch::TouchRouter::default(),
            touch_overlay_cache: Vec::new(),
            last_dt_ms: 0.0,
            frame_times: FrameTimeWindow::new(FRAME_TIME_WINDOW),
            console: spawn_console(),
            scene_mtime,
            physics_sync,
            assets,
            asset_specs,
            cli_assets: cli.assets.clone(),
            cli_fonts: cli.fonts.clone(),
            assets_root: cli.assets_root.clone(),
            // 桌面用 cwd/exe 推导；Android 由 run() 用 parsed.root 覆盖（那边 cwd 是 `/`）。
            project_root: crate::cli::find_project_root(),
            asset_nodes,
            run_seconds: cli.run_seconds,
            run_elapsed: 0.0,
            probe_logged: false,
            probe_snapshot: Vec::new(),
            probe_skin_snapshot: Vec::new(),
            align_probe: AlignProbe::new(LocomotionKind::Ground),
            align_hud_frame: 0,
            exit_pending: false,
            editor,
            fixed_dt: cli.fixed_dt,
            quality_capture: None,
            quality_error: None,
            quality_complete: false,
            rpc_max_per_frame: cli.rpc_max_per_frame.unwrap_or(8).max(1),
            window_size: cli.window_size,
            capture_frame: cli.capture_frame.clone(),
            capture_after: u64::from(cli.capture_after.unwrap_or(2).max(1)),
            time_scale: cli.time_scale.unwrap_or(1.0).max(0.0),
            preview: cli.preview_stream.then(|| {
                let port = cli.preview_port.expect("lib::run 已校验预览流端口");
                match preview_stream::PreviewStream::connect(port, cli.preview_fps) {
                    Ok(stream) => stream,
                    Err(error) => {
                        log::error!("预览流连接 127.0.0.1:{port} 失败: {error}");
                        std::process::exit(2);
                    }
                }
            }),
            step_frame_pending: false,
            capture_done: false,
            applied_env_map: None,
            applied_ibl: None,
            env_map_error: None,
            applied_probes: Vec::new(),
            terrain_draw: TerrainDrawer::default(),
            acoustic_state: std::collections::HashMap::new(),
            acoustic_cursor: 0,
            acoustic_frame: 0,
            acoustic_viz_sprites: Vec::new(),
            acoustic_viz_frame: 0,
        }
    }
}
