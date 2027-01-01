//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;

impl EngineApp {
    /// 场景文件热重载时同步 `assets` 段：声明变了就重新导入并换库。
    ///
    /// 只比较「声明」而不是文件内容：声明不变时连磁盘都不碰，避免热重载把
    /// 已经在播放的资产实例整体重建（会丢动画进度、打断物理体）。
    /// 换库后渲染层的 `set_asset_library` 会丢弃旧的 GPU 网格与材质缓存，
    /// 下一帧按新句柄重建，不会引用失效数据。
    pub(crate) fn refresh_assets_from_json(&mut self, json: &str) {
        let scenes = match r3e_doc::parse_scene(json) {
            Ok(s) => s,
            // 解析失败时重放会另有报错，这里不重复刷日志
            Err(_) => return,
        };
        let fresh = collect_asset_specs(
            &scenes,
            &self.scene_path,
            self.assets_root.as_deref(),
            &self.cli_assets,
        );
        let unchanged = {
            let current = self.asset_specs.borrow();
            current.len() == fresh.len()
                && current
                    .iter()
                    .zip(fresh.iter())
                    .all(|(a, b)| asset_spec_eq(a, b))
        };
        if unchanged {
            return;
        }

        let library = Arc::new(scene_material_import::load_assets(&fresh));
        log::info!(
            "场景 assets 段已变更，重新导入资产库: {} 个资产",
            library.len()
        );
        *self.asset_specs.borrow_mut() = fresh;
        *self.assets.borrow_mut() = library.clone();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_asset_library(library);
        }
    }

    /// 把内存里的场景写回磁盘（`None` = 写回本场景文件，即编辑器里「保存」的语义）。
    /// 保存的同时把 `scene_mtime` 刷新成新值：否则 `watch_files` 会把这次写回当成外部
    /// 改动做一次热重载（场景回放、脚本重跑、动画重置），内容等价但副作用没必要。
    /// 返回值：实际写入的绝对路径（规范化失败时退回原路径）。
    pub fn save_scene(&mut self, path: Option<&Path>) -> Result<PathBuf, String> {
        let target = path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.scene_path.clone());
        {
            let scene = self.scene.borrow();
            scene.save_to_path(&target)?;
        }
        self.scene_mtime = std::fs::metadata(&self.scene_path)
            .ok()
            .and_then(|m| m.modified().ok());
        Ok(std::fs::canonicalize(&target).unwrap_or(target))
    }

    /// 帧首执行本帧排队的场景命令（每帧至多一条）。
    ///
    /// 命令一律在这里落地，而不是在脚本 / RPC 触发的那一刻落地：脚本可能在
    /// `on_start` 中途申请切场景，边重建边被自己打断会把世界撕成两半。
    pub(crate) fn apply_pending_scene_command(&mut self) {
        let Some(cmd) = self.scripts.take_scene_command() else {
            return;
        };
        match self.apply_scene_command(&cmd) {
            Ok(note) => log::info!("场景命令 `{}` 完成：{note}", cmd.label()),
            Err(e) => log::error!("场景命令 `{}` 失败：{e}", cmd.label()),
        }
    }

    /// 执行一条场景命令；返回给日志看的简述。
    pub(crate) fn apply_scene_command(&mut self, cmd: &SceneCommand) -> Result<String, String> {
        match cmd {
            SceneCommand::Switch { path } => {
                self.world_paused = false;
                let target = self.resolve_scene_path(path);
                let src = std::fs::read_to_string(&target)
                    .map_err(|e| format!("读取场景 `{}` 失败: {e}", target.display()))?;
                self.push_current_layer();
                let restored = self.enter_scene_source(&src, Some(target.clone()))?;
                self.push_live_layer(&target);
                Ok(format!(
                    "已切到 `{}`（{} 个物件，恢复动画实例 {restored} 个）",
                    target.display(),
                    self.scene.borrow().len()
                ))
            }
            SceneCommand::Back => {
                self.world_paused = false;
                let entry = {
                    let mut stack = self.scene_stack.borrow_mut();
                    stack.capture_current(&self.scene.borrow());
                    stack.back().cloned()
                };
                let Some(entry) = entry else {
                    return Err("已在最早一层，无法回退".to_string());
                };
                self.enter_stack_entry(&entry)?;
                Ok(format!("已回到 `{}`", entry.name))
            }
            SceneCommand::SaveArchive { path } => {
                let written = self.save_scene_archive(path.as_deref())?;
                Ok(format!("存档已写入 `{}`", written.display()))
            }
            SceneCommand::LoadArchive { path } => {
                self.world_paused = false;
                let target = self.resolve_scene_path(path);
                let src = std::fs::read_to_string(&target)
                    .map_err(|e| format!("读取存档 `{}` 失败: {e}", target.display()))?;
                self.push_current_layer();
                // 读档不接管 `scene_path`：热重载仍盯着原来那个场景文件，
                // 存档只是一次性输入，不是新的"当前场景来源"。
                let restored = self.enter_scene_source(&src, None)?;
                Ok(format!(
                    "已读档 `{}`（恢复动画实例 {restored} 个）",
                    target.display()
                ))
            }
            // 阶段 3 T2b：粒子类命令分派到 particle_api；StepFrame 只做登记，
            // 真正的单帧推进在主循环的暂停分支里消费（见 step_frame_pending）。
            SceneCommand::ParticleSpawn { .. }
            | SceneCommand::ParticleStop { .. }
            | SceneCommand::ParticleDestroy { .. }
            | SceneCommand::ParticleSetIntensity { .. }
            | SceneCommand::ParticleSetDissolve { .. }
            | SceneCommand::ParticleSetPaused { .. } => self.apply_particle_command(cmd),
            // MDEX D4：材质通道 runtime 改写。只改 CPU 侧覆盖表，GPU 通道区由
            // 下一帧 prepare_instances → ensure() 命中时原地 write_buffer。
            SceneCommand::MaterialSetChannel {
                material,
                slot,
                amp,
                speed,
                wave,
                phase,
                trigger_now,
            } => {
                // 先只读取出基线，再一次性写回，避免在 Document 的只读 guard 上取可变引用。
                let base = self.scene.borrow().effective_material_animations(material);
                let mut anim = base.unwrap_or_default();
                let mut decl = anim.slot(*slot).unwrap_or_default();
                if let Some(v) = amp {
                    if !v.is_finite() {
                        return Err(format!("amp 必须是有限数，收到 {v}"));
                    }
                    decl.amp = *v;
                }
                if let Some(v) = speed {
                    if !v.is_finite() {
                        return Err(format!("speed 必须是有限数，收到 {v}"));
                    }
                    decl.speed = *v;
                }
                if let Some(v) = wave {
                    if *v > 5 {
                        return Err(format!("wave 必须在 0..=5，收到 {v}"));
                    }
                    decl.wave = *v;
                }
                if let Some(v) = phase {
                    if !v.is_finite() {
                        return Err(format!("phase 必须是有限数，收到 {v}"));
                    }
                    decl.phase = *v;
                }
                // D5：一次性触发的绝对时刻由 runtime 单独记录到触发时间表
                // （见 trigger_times），phase 仍按用户传值走常规语义。
                let trigger_time = if *trigger_now && decl.wave == 5 {
                    Some(self.scene.borrow().time)
                } else {
                    None
                };
                if !anim.set_slot(*slot, Some(decl.sanitized())) {
                    return Err(format!("通道槽 {slot} 越界（应为 0..=11）"));
                }
                let note = format!(
                    "材质 `{material}` 槽 {slot}: amp={} speed={} wave={} phase={}",
                    decl.amp, decl.speed, decl.wave, decl.phase
                );
                let applied = self.scene.borrow_mut().write(|scene| {
                    let ok = scene.set_material_channel_override(material, anim);
                    if ok {
                        if let Some(t) = trigger_time {
                            scene.set_material_trigger_time(material, *slot, t);
                        } else if !*trigger_now && decl.wave != 5 {
                            // 切回非 envelope 波形时清除该槽旧触发时刻，防止周期波残留时间偏移。
                            scene.clear_material_trigger_time(material, *slot);
                        }
                    }
                    ok
                });
                if !applied {
                    return Err(format!("材质 `{material}` 不存在"));
                }
                Ok(note)
            }
            SceneCommand::MaterialResetChannels { material } => {
                let removed = self.scene.borrow_mut().write(|scene| {
                    let ok = scene.reset_material_channel_override(material);
                    scene.reset_material_trigger_times(material);
                    ok
                });
                if !removed {
                    return Ok(format!("材质 `{material}` 没有 runtime 覆盖（无需重置）"));
                }
                Ok(format!("材质 `{material}` 已恢复静态声明"))
            }
            SceneCommand::SimulationSetPaused { paused } => {
                self.paused = *paused;
                Ok(format!(
                    "全局仿真 {}",
                    if *paused { "已暂停" } else { "已恢复" }
                ))
            }
            SceneCommand::WorldSetPaused { paused } => {
                self.world_paused = *paused;
                Ok(format!(
                    "场景世界 {}",
                    if *paused { "已暂停" } else { "已恢复" }
                ))
            }
            SceneCommand::StepFrame => {
                self.step_frame_pending = true;
                Ok("已请求单帧步进（下一帧推进一步仿真）".to_string())
            }
        }
    }

    /// 相对路径按进程工作目录解析；非绝对路径且不存在时，退回场景文件所在目录。
    pub(crate) fn resolve_scene_path(&self, path: &str) -> PathBuf {
        let candidate = PathBuf::from(path);
        if candidate.is_absolute() || candidate.exists() {
            return candidate;
        }
        let beside_scene = self
            .scene_path
            .parent()
            .map(|dir| dir.join(path))
            .unwrap_or_else(|| candidate.clone());
        if beside_scene.exists() {
            beside_scene
        } else {
            candidate
        }
    }

    /// 把内存里的场景现状写回当前层（离开这一层之前必须做一次）。
    pub(crate) fn push_current_layer(&mut self) {
        let scene = self.scene.borrow();
        self.scene_stack.borrow_mut().capture_current(&scene);
    }

    /// 以内存现状压入一层新层（切完场景后调用，让新层成为当前层）。
    pub(crate) fn push_live_layer(&mut self, path: &Path) {
        let entry = {
            let scene = self.scene.borrow();
            let base = if scene.name.trim().is_empty() {
                path.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "scene".to_string())
            } else {
                scene.name.clone()
            };
            let name = self.scene_stack.borrow().unique_name(&base);
            StackEntry::capture(name, path.display().to_string(), &scene)
        };
        let idx = self.scene_stack.borrow_mut().push(entry);
        log::info!(
            "场景栈：压入第 {idx} 层（共 {} 层）",
            self.scene_stack.borrow().depth()
        );
    }

    /// 装载一份场景源文本（裸场景或存档都可），返回恢复的动画实例数。
    ///
    /// 顺序是硬要求：**先换资产库**（重建回调要按新库补挂节点）→ 再就地换场景
    /// （同一个 `Rc`，渲染层与脚本手里那份不会变成野指针）→ 最后叠运行时快照
    /// （时间 / 帧号 / 通道开关 / 动画播放进度）。
    pub(crate) fn enter_scene_source(
        &mut self,
        src: &str,
        follow: Option<PathBuf>,
    ) -> Result<usize, String> {
        let archive = SceneArchive::from_json_str(src)?;
        archive.validate()?;
        let (scene_decl, _) = archive.build_scene()?;
        let json = scene_decl
            .to_json_pretty()
            .map_err(|e| format!("场景声明序列化失败: {e}"))?;

        self.refresh_assets_from_json(&json);
        self.scripts.rebuild_scene(&json)?;

        let restored = match &archive.runtime {
            Some(runtime) if runtime.is_compatible() => {
                self.scene.borrow_mut().write(|s| runtime.apply(s))
            }
            _ => 0,
        };

        // 场景文件跟随：`watch_files` 要去盯新文件，否则在切过去的场景上改文件不会热重载。
        if let Some(path) = follow {
            self.scene_mtime = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok());
            self.scene_path = path;
        }
        Ok(restored)
    }

    /// 从栈层恢复：层里存的是源文本 + 运行时快照，不重跑整局。
    pub(crate) fn enter_stack_entry(&mut self, entry: &StackEntry) -> Result<(), String> {
        let mut scene = r3e_doc::parse_scene(&entry.source)
            .map_err(|e| format!("层 `{}` 的场景解析失败: {e}", entry.name))?;
        if entry.runtime.is_compatible() {
            entry.runtime.apply(&mut scene);
        }
        let json = scene
            .to_json_pretty()
            .map_err(|e| format!("层 `{}` 场景序列化失败: {e}", entry.name))?;

        self.refresh_assets_from_json(&json);
        self.scripts.rebuild_scene(&json)?;
        if !entry.path.is_empty() {
            let path = PathBuf::from(&entry.path);
            if path.exists() {
                self.scene_mtime = std::fs::metadata(&path)
                    .ok()
                    .and_then(|m| m.modified().ok());
                self.scene_path = path;
            }
        }
        Ok(())
    }

    /// 存一份带运行时快照的存档（`None` = 与场景同目录、同名 `.archive.json`）。
    pub fn save_scene_archive(&mut self, path: Option<&str>) -> Result<PathBuf, String> {
        let target = match path {
            Some(p) => PathBuf::from(p),
            None => default_archive_path(&self.scene_path),
        };
        if let Some(dir) = target.parent() {
            if !dir.as_os_str().is_empty() && !dir.exists() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("创建存档目录 `{}` 失败: {e}", dir.display()))?;
            }
        }
        let archive = SceneArchive::from_scene(&self.scene.borrow());
        archive.save_to_path(&target)?;
        Ok(std::fs::canonicalize(&target).unwrap_or(target))
    }

    pub(crate) fn watch_files(&mut self) {
        if self.last_watch.elapsed().as_millis() < 400 {
            return;
        }
        self.last_watch = Instant::now();

        if let Some(capture) = &self.quality_capture {
            if let Err(error) = capture.check_inputs() {
                self.fail_quality(error);
            }
            return;
        }

        // 1) 场景文件变化 -> 重放场景并重跑脚本
        let scene_mtime = std::fs::metadata(&self.scene_path)
            .ok()
            .and_then(|m| m.modified().ok());
        if scene_mtime.is_some() && scene_mtime != self.scene_mtime {
            self.scene_mtime = scene_mtime;
            match std::fs::read_to_string(&self.scene_path) {
                Ok(json) => {
                    // 先看 `assets` 段有没有变：变了就换库，再重建场景（回调会用新库补挂节点）
                    self.refresh_assets_from_json(&json);
                    match self.scripts.rebuild_scene(&json) {
                        Ok(()) => {
                            self.world_paused = false;
                            log::info!(
                                "场景文件已热重载 (scene hot-reloaded): {}",
                                self.scene_path.display()
                            );
                        }
                        Err(e) => log::error!("场景重载失败: {e}"),
                    }
                }
                Err(e) => log::error!("读取场景失败: {e}"),
            }
            return;
        }

        // 2) 脚本文件变化 -> 重放场景并重跑脚本
        if self.scripts.reload_if_changed() {
            // 热重载后新脚本的暂停菜单默认关闭，宿主同步解除场景世界暂停，避免卡在冻结态。
            self.world_paused = false;
            log::info!("脚本已热重载 (script hot-reloaded)，场景已重新生成");
        }
    }
}
