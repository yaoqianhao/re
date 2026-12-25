//! 从 app.rs 拆出的 `EngineApp` 方法组。

use super::*;

impl EngineApp {
    /// 地形上 GPU（M2-C03b）：相机 XZ 决定 LOD，判重与装配全在 `terrain_draw`。
    pub(crate) fn sync_terrain_draw(&mut self) {
        let (Some(renderer), scene) = (self.renderer.as_mut(), self.scene.borrow()) else {
            return;
        };
        let eye = scene.camera.position;
        sync_terrain(
            renderer,
            &mut self.terrain_draw,
            [eye.x, eye.z],
            &scene.terrain,
        );
    }

    /// G4-P1：把场景的局部探针表同步到渲染器的 cube array。
    ///
    /// 约束（P1）：必须有全局 `environment_map` 作为 layer 0 兜底，且所有局部探针
    /// 的 face_size / mip_levels 与全局一致（cube array 每层同尺寸）。配置没变
    /// 就什么都不做——预滤波是几百毫秒的重活。
    pub(crate) fn sync_local_probes(&mut self) {
        let (global, locals) = {
            let scene = self.scene.borrow();
            (
                scene
                    .environment_map
                    .as_ref()
                    .map(|m| m.clone().sanitized()),
                scene.probes.clone(),
            )
        };
        let Some(global) = global else {
            if !self.applied_probes.is_empty()
                || self.renderer.as_ref().is_some_and(|r| r.has_probe_array())
            {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.clear_probe_array();
                }
                self.applied_probes.clear();
                log::info!("局部探针已卸载：没有全局探针作为兜底");
            }
            return;
        };
        if self.applied_probes == locals {
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if locals.is_empty() {
            renderer.clear_probe_array();
            self.applied_probes.clear();
            return;
        }

        let base_dir = self
            .assets_root
            .clone()
            .or_else(|| self.scene_path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));

        // layer 0 = 全局探针；用已加载的全局配置重新构造 source（复用缓存）。
        let mut sources = Vec::with_capacity(1 + locals.len());
        let mut data = Vec::with_capacity(1 + locals.len());
        if let Ok(pf) = load_env_probe(&global, &base_dir) {
            sources.push(r3e_render::EnvProbeSource::from_settings(pf, &global));
            data.push([0.0_f32; 8]);
        } else {
            log::warn!("G4-P1：全局探针加载失败，跳过局部探针数组");
            renderer.clear_probe_array();
            self.applied_probes.clear();
            return;
        }

        let mut ok = true;
        for probe in &locals {
            let source = probe.source.clone().sanitized();
            let is_capture = source.is_capture();
            let dims = source.dimensions();
            let refresh = match &source {
                r3e_core::envmap::ProbeSource::Capture { refresh_every, .. } => {
                    *refresh_every as f32
                }
                _ => 0.0,
            };
            // cube array 每层同尺寸：capture 源的尺寸在捕获时按全局对齐，
            // file 源则强制用全局的 face_size / mip_levels（与 P1 同口径）。
            let pf = if source.is_capture() {
                Ok(envmap::PrefilteredEnv::black(dims.0, dims.1))
            } else {
                let mut settings = match source {
                    r3e_core::envmap::ProbeSource::File(f) => f,
                    _ => unreachable!(),
                };
                settings.face_size = global.face_size;
                settings.mip_levels = global.mip_levels;
                load_env_probe(&settings, &base_dir)
            };
            match pf {
                Ok(pf) => {
                    // 占位强度取探针自身 intensity；捕获刷新时走专用路径。
                    let placeholder_settings = r3e_core::EnvironmentMapSettings {
                        intensity: probe.intensity,
                        ..Default::default()
                    };
                    sources.push(r3e_render::EnvProbeSource::from_settings(
                        pf,
                        &placeholder_settings,
                    ));
                    data.push([
                        probe.position[0],
                        probe.position[1],
                        probe.position[2],
                        probe.radius,
                        probe.intensity,
                        probe.lod_bias,
                        if is_capture { 1.0 } else { 0.0 },
                        refresh,
                    ]);
                }
                Err(e) => {
                    log::warn!("G4：局部探针 `{}` 加载失败（{e}）：整组跳过", probe.name);
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            renderer.set_probe_array(&sources, &data);
            self.applied_probes = locals;
            log::info!("G4-P1：局部探针数组已装载 {} 个", self.applied_probes.len());
        } else {
            renderer.clear_probe_array();
            self.applied_probes.clear();
        }
    }

    /// 反射探针（扩展二十三）：把场景的 `environment_map` 段同步到渲染器。
    ///
    /// 三条判定按优先级：段缺失 / 未启用 → `clear_env_probe()`（镜面退回解析 IBL）；
    /// 与已上传配置相等 → 返回；与上次失败配置相等 → 返回。解码 + 六面预滤波是
    /// 几百毫秒的一次性重活，所以唯一的性能红线就是「没变化时绝不重算」。
    pub(crate) fn sync_env_probe(&mut self) {
        // 显式配置（含禁用）优先；未配置时才启用资产自带环境光。
        let ibl = {
            let scene = self.scene.borrow();
            scene
                .asset_ibl
                .clone()
                .filter(|_| scene.environment_map.is_none())
        };
        if let Some(ibl) = ibl {
            if self
                .applied_ibl
                .as_ref()
                .is_some_and(|last| std::sync::Arc::ptr_eq(last, &ibl))
            {
                return;
            }
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            let source = r3e_render::EnvProbeSource::from_asset(&ibl);
            renderer.set_env_probe(Some(&source));
            self.applied_ibl = Some(ibl);
            self.applied_env_map = None;
            self.env_map_error = None;
            return;
        }
        if self.applied_ibl.take().is_some() {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.clear_env_probe();
            }
        }
        let settings = self
            .scene
            .borrow()
            .environment_map
            .as_ref()
            .map(|m| m.clone().sanitized())
            .filter(|m| m.is_active());
        let Some(settings) = settings else {
            if self.applied_env_map.take().is_some() {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.clear_env_probe();
                }
                log::info!("反射探针已卸载：镜面反射退回解析 IBL");
            }
            return;
        };
        if self.applied_env_map.as_ref() == Some(&settings)
            || self.env_map_error.as_ref() == Some(&settings)
        {
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let base_dir = self
            .assets_root
            .clone()
            .or_else(|| self.scene_path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        match load_env_probe(&settings, &base_dir) {
            Ok(prefiltered) => {
                let source = r3e_render::EnvProbeSource::from_settings(prefiltered, &settings);
                let stats = source.stats();
                renderer.set_env_probe(Some(&source));
                log::info!(
                    "反射探针已加载：来源 {} / 面边长 {}² / mip {} 层 / 强度 {:.2}",
                    stats.source,
                    stats.face_size,
                    stats.mip_levels,
                    stats.intensity
                );
                self.applied_env_map = Some(settings);
                self.env_map_error = None;
            }
            Err(e) => {
                // 加载失败不装死：明确退回解析 IBL，并记下这份配置别再来一遍
                log::warn!("反射探针加载失败（{e}）：镜面反射退回解析 IBL");
                renderer.clear_env_probe();
                self.applied_env_map = None;
                self.env_map_error = Some(settings);
            }
        }
    }

    /// 剔除探针：一帧里有多少物件参与渲染、多少被视锥剔掉。
    ///
    /// `缺包围盒` 持续非零说明资产层没喂 AABB（剔除会 fail-open 全画），是排查剔除失效的第一入口。
    pub(crate) fn log_cull_probe(&self, tag: &str) {
        let Some(renderer) = self.renderer.as_ref() else {
            return;
        };
        let stats = renderer.stats();
        let visible = self.scene.borrow().iter().filter(|n| n.visible).count();
        log::info!(
            "[{tag}] 视锥剔除：可见物件 {visible} / 绘制实例 {} / 剔除 {} / 缺包围盒 {}",
            stats.instances,
            stats.culled,
            stats.cull_unknown
        );
        // 环境探针：enabled 为 false 表示退回 light.ambient 常数项；
        // builds 是球谐重投影次数（缓存命中时应远小于帧数），用于确认没有每帧重算。
        let (env_enabled, env_intensity, env_sun) = match self.scene.borrow().environment {
            Some(env) => (true, env.intensity, env.sun_intensity),
            None => (false, 0.0, 0.0),
        };
        log::info!(
            "[{tag}] 环境探针：启用 {env_enabled} / 总强度 {env_intensity:.2} / 太阳强度 {env_sun:.2} / 球谐重投影 {} 次",
            renderer.environment_builds()
        );
        // HDR 立方体探针（扩展二十三）：与上面那条是**两条独立的线**。
        // `在生效 false` 且段内已配置 → 加载失败（控制台会有 warn 说明原因）；
        // `面边长` / `mip` 为 0 表示渲染器里根本没有探针，镜面走解析 IBL。
        {
            let probe = stats.env_probe;
            let (want_map, want_enabled, want_source) =
                match self.scene.borrow().environment_map.as_ref() {
                    Some(map) => {
                        let map = map.clone().sanitized();
                        (true, map.enabled, map.source_label())
                    }
                    None => (false, false, "none"),
                };
            log::info!(
                "[{tag}] HDR 反射探针：段内 {} / 开关 {} / 来源 {want_source} / 生效 {} / 面边长 {}² / mip {} / 强度 {:.2}",
                want_map,
                want_enabled,
                probe.active,
                probe.face_size,
                probe.mip_levels,
                probe.intensity
            );
        }
        // 后处理探针（扩展十三）：泛光 pass 数 > 0 说明整条链真的提交了；
        // 层级分辨率应随窗口尺寸变化；重建次数只该在 resize 时增长——
        // 若它逐帧增长，说明尺寸判定失效、每帧都在重建离屏目标。
        let (postfx_present, exposure, tonemap, bloom_on, fxaa_on) =
            match self.scene.borrow().postfx {
                Some(fx) => (
                    true,
                    fx.exposure,
                    fx.tonemap.name(),
                    fx.bloom.enabled,
                    fx.fxaa,
                ),
                None => (false, 0.0, "none(缺省)", false, false),
            };
        {
            let pf = renderer.postfx();
            let pf_stats = pf.stats();
            log::info!(
                "[{tag}] 后处理：postfx 段 {postfx_present} / 曝光 {exposure:+.2}EV / 色调映射 {tonemap} / 泛光 {bloom_on} / FXAA {fxaa_on} / HDR 目标 {:?}×{:?} / 泛光层级 {:?} / pass 泛光 {} + composite {} / 重建 {} 次",
                pf.size().0,
                pf.size().1,
                pf.bloom_sizes(),
                pf_stats.bloom_passes,
                pf_stats.composite_passes,
                pf.rebuilds()
            );
        }
        // 阴影探针：draw call 为 0 = 本帧没跑阴影通道（场景未开启 / 无可见物件），
        // 否则是深度通道里的 draw call 数（按网格合批 × 级数）。
        // `shadow_cascades` 是实际生效的级联数：1 = 单级（等价阶段 D），0 = 关闭。
        // 扩展二十四：`遮挡体判定` 是判过的 (级, 遮挡体) 对数，`裁掉` 是其中被剔除的量。
        // 两者都为 0 = 按级裁剪没开（或阴影关闭）；判定数远大于实例数 = 级数在放大开销。
        log::info!(
            "[{tag}] 阴影通道：级联 {} / draw call {} / 主通道实例 {} / 遮挡体判定 {} 裁掉 {}",
            stats.shadow_cascades,
            stats.shadow_draws,
            stats.instances,
            stats.shadow_casters,
            stats.shadow_culled
        );
        // 扩展二十五：层级剔除探针。`盒判定` 是被下探的树节点数（× 级数）；
        // `未判即裁` = 没做实例判定就定成不可见的实例数（判定 + 未判即裁 = 级数 × 实例数）；
        // 其中只有 `整枝`（来自多实例子树）是层级相对逐实例判定的**净收益**，
        // 叶子被裁在旧路径里也是一次 AABB，省不下来。
        // `建树次数` 稳态下应保持不变；逐帧增长说明每帧都在增删节点、缓存没生效。
        log::info!(
            "[{tag}] 遮挡体层级剔除：盒判定 {} / 未判即裁 {} / 其中整枝 {} / 建树次数 {}",
            stats.shadow_box_tests,
            stats.shadow_pruned,
            stats.shadow_branch_pruned,
            stats.caster_tree_builds
        );
        // 扩展二十九：主通道视锥的层级剔除探针。`盒判定` 是被下探的树节点数；
        // `实例判定 + 未判即裁` = 过层级筛的实例数（可见 + 被视锥剔掉），它应等于
        // 「可见节点数」—— 与 `主通道实例 + culled` 对得上的话说明没有漏判。
        // 其中只有 `整枝` 是相对逐实例判定的净收益，`建树次数` 稳态应不变。
        log::info!(
            "[{tag}] 视锥层级剔除：盒判定 {} / 实例判定 {} / 未判即裁 {} / 其中整枝 {} / 建树次数 {}",
            stats.cull.box_tests,
            stats.cull.instance_tests,
            stats.cull.pruned,
            stats.cull.branch_pruned,
            stats.cull.tree_builds
        );
        // 半透明 / MSAA 探针（扩展十九）：`透明 draw` 为 0 表示本帧没有半透明批次
        // （场景里没有 alpha < 0.999 的物件，或被视锥剔除干净）。
        // `深度预通道 draw` 恒等于不透明批次的 draw call 数——它是遮蔽通道的单采样
        // 深度来源，掉成 0 就说明主通道与遮蔽通道的深度输入断了。
        log::info!(
            "[{tag}] 半透明与 MSAA：采样数 {}× / 透明 draw {} / 透明实例 {} / 深度预通道 draw {}",
            r3e_render::MSAA_SAMPLE_COUNT,
            stats.transparent_draws,
            stats.transparent_instances,
            stats.depth_prepass_draws
        );
        // 实例上传探针（扩展三十一）：`跳过` 是与上一帧逐字节相同、没传的实例数。
        // 静态场景里它应接近实例总数、`写` 趋近 0 KiB；`全量 true` 只出现在首帧、
        // 扩容换代、实例数变化或脏段碎到超过上限的那一帧。`换代` 逐帧增长说明
        // 容量估算失效（每帧都在重建缓冲）。
        let upload = stats.instance_upload;
        let saved_ratio = if upload.full_bytes == 0 {
            0.0
        } else {
            100.0 - upload.bytes as f64 / upload.full_bytes as f64 * 100.0
        };
        log::info!(
            "[{tag}] 实例上传：脏段 {} / 写 {} 条 / 跳过 {} 条 / {:.1} KiB（全量 {:.1} KiB，省 {:.1}%）/ 全量 {} / 换代 {}",
            upload.ranges,
            upload.recorded,
            upload.skipped,
            upload.bytes as f64 / 1024.0,
            upload.full_bytes as f64 / 1024.0,
            saved_ratio,
            upload.full,
            upload.resets
        );
        // 关节矩阵上传探针（扩展三十二）：静止姿势下 `跳过` 应接近矩阵总数、
        // `写` 趋近 0 KiB；`全量 true` 出现在首帧与蒙皮实例数变化的那一帧。
        // 关节缓冲容量固定不换代，所以这里没有「换代」字段。
        let joints = stats.joint_upload;
        let joint_saved = if joints.full_bytes == 0 {
            0.0
        } else {
            100.0 - joints.bytes as f64 / joints.full_bytes as f64 * 100.0
        };
        log::info!(
            "[{tag}] 关节矩阵上传：脏段 {} / 写 {} 个 / 跳过 {} 个 / {:.1} KiB（全量 {:.1} KiB，省 {:.1}%）/ 全量 {}",
            joints.ranges,
            joints.recorded,
            joints.skipped,
            joints.bytes as f64 / 1024.0,
            joints.full_bytes as f64 / 1024.0,
            joint_saved,
            joints.full
        );
        // 暂存环探针（扩展三十五）：`写` 是队列级 write_buffer 次数，`拷贝` 是块拷贝条数。
        // 零碎脏段被收成一次写时 `省 >= 0`；`退化` 增长说明本帧字节超过 8 MiB 或打包装不下，
        // 已回落到逐段直传（此时 `写` 会等于脏段数之和）。
        let staging = stats.upload_staging;
        log::info!(
            "[{tag}] 暂存环：{} / 槽 {} / 容量 {:.1} KiB / 帧 {} / 写 {} 次 / 拷贝 {} 条 / {:.1} KiB / 省写 {} 次 / 重建 {} / 退化 {}",
            if staging.enabled { "启用" } else { "关闭" },
            staging.slots,
            staging.capacity as f64 / 1024.0,
            staging.frames,
            staging.writes,
            staging.copies,
            staging.bytes as f64 / 1024.0,
            staging.saves,
            staging.rebuilds,
            staging.fallbacks
        );
        // 遮挡剔除探针（扩展二十二）：`启用` 是「真的在判」（场景开关 + 金字塔就绪），
        // 刚开的第一帧金字塔还在读回路上，所以会先有一段 `启用 false` 的过渡期。
        // `读回` 只在取到新深度的那一帧为 true（默认每 4 帧一次）。
        let occlusion_setting = self.scene.borrow().occlusion.sanitized();
        log::info!(
            "[{tag}] 遮挡剔除：段内开关 {} / 生效 {} / 金字塔 {} 层 / 本帧读回 {} / 判定 {} / 遮挡剔除 {}（视锥剔除 {}）",
            occlusion_setting.enabled,
            stats.occlusion.enabled,
            stats.occlusion.levels,
            stats.occlusion.readback,
            stats.occlusion.tested,
            stats.occlusion.occluded,
            stats.culled
        );
        // 扩展三十：遮挡剔除的层级预筛探针。`层级 true` 才走子树预筛（金字塔就绪 +
        // 开关打开），false = 退回逐实例，此时 `判定` 就是全部不透明实例数。
        // `判定 + 未判即裁` 恒等于过视锥的不透明实例数；其中只有 `整枝` 是层级相对
        // 逐实例判定的**净收益**，叶子被裁在旧路径里也是一次 AABB，省不下来。
        log::info!(
            "[{tag}] 遮挡层级剔除：层级 {} / 盒判定 {} / 判定 {} / 未判即裁 {} / 其中整枝 {}",
            stats.occlusion.hierarchy,
            stats.occlusion.box_tests,
            stats.occlusion.tested,
            stats.occlusion.pruned,
            stats.occlusion.branch_pruned
        );
        // 遮蔽探针（扩展十七）：passes 恒为 2（生成 + 散焦），为 0 说明本帧没提交——
        // 段未开、强度为 0，或设置收敛成了中性值。`samples` 打印「场景要的 / 实际生效的」，
        // 两者不等就说明被夹进了 [4, 16]（或场景压根没写这一段）。
        // 世代号只在遮蔽图句柄变化时增长：逐帧增长说明 AO 图在每帧重建，设置判定失效。
        let ssao_setting = match self.scene.borrow().postfx {
            Some(fx) => fx.ssao.sanitized(),
            None => r3e_core::ssao::SsaoSettings::default(),
        };
        log::info!(
            "[{tag}] 遮蔽探针：段内启用 {} / GPU 启用 {} / 样本 {}/{} / pass {} / AO 图 {}×{} / 世代 {} / 半径 {:.2} / 偏置 {:.3} / 强度 {:.2}",
            ssao_setting.enabled,
            stats.ssao.enabled,
            ssao_setting.samples,
            stats.ssao.samples,
            stats.ssao.passes,
            stats.ssao.size.0,
            stats.ssao.size.1,
            renderer.ssao().generation(),
            ssao_setting.radius,
            ssao_setting.bias,
            ssao_setting.intensity
        );
        // 文本探针：glyphs > 0 说明字形真的排版并提交了；missing > 0 说明有字符
        // 当前字体集合里找不到（中文变方框的主因），据此可判断字体是否加载成功。
        let text_nodes = self.scene.borrow().texts.len();
        // 「节点有、字形 0」的三种成因要靠这两项分开：没有字体（has_font=false）/
        // 文本通道被关（enabled=false）/ 节点全空或全隐藏（非空可见 = 0）。
        let (text_filled, text_visible) = {
            let scene = self.scene.borrow();
            (
                scene.texts.iter().filter(|t| !t.content.is_empty()).count(),
                scene.texts.iter().filter(|t| t.visible).count(),
            )
        };
        log::info!(
            "[{tag}] 文本通道：节点 {text_nodes}（非空 {text_filled} / 可见 {text_visible}）/ 字形 {} / draw call {} / 缺字 {} / 图集 {} 页 占用 {:.1}% / 开关 {}",
            stats.text_glyphs,
            stats.text_draws,
            stats.text_missing,
            renderer.text().atlas_pages(),
            renderer.text().atlas_occupancy() * 100.0,
            self.scene.borrow().text_enabled
        );
        // UI 探针：quads 是真正提交的四边形数（矩形 1 / 边框 4 / 图片 1），
        // draws 是纹理分组后的 draw call 数；ui 非空但 quads 为 0 说明元素全被判为退化（尺寸 <= 0）。
        let (ui_nodes, ui_enabled, ui_above_text) = {
            let scene = self.scene.borrow();
            (scene.ui.len(), scene.ui_enabled, scene.ui_above_text)
        };
        let ui = renderer.ui_stats();
        // 交互探针：hover / active 是本帧指针压住 / 按住的 key，事件数是本帧产出的事件条数。
        // 无鼠标输入的无人值守运行里这三项应为空 / 空 / 0，但 `update_ui_interaction` 确实跑过。
        let (ui_hover, ui_active, ui_events, ui_pointer) = {
            let it = self.ui_interaction.borrow();
            (
                it.hover().unwrap_or("").to_string(),
                it.active().unwrap_or("").to_string(),
                it.events().len(),
                it.pointer_over_ui(),
            )
        };
        log::info!(
            "[{tag}] UI 通道：节点 {ui_nodes} / 绘制元素 {} / 四边形 {} / draw call {} / 贴图 {} / 缺图回退 {} / 超限跳过 {} / 开关 {ui_enabled} / UI 在文本之上 {ui_above_text} / 交互 hover [{ui_hover}] active [{ui_active}] 事件 {ui_events} 指针压 UI {ui_pointer}",
            ui.elements,
            ui.quads,
            ui.draw_calls,
            ui.textures,
            ui.missing_images,
            ui.skipped
        );
        // 局部光源探针（扩展十五）：场景盏数 / 真正上传到 UBO 的盏数 / 总开关。
        // 三项关系能一眼定位问题：场景有灯但上传 0 → 总开关关了；上传数小于场景数
        // → 超过 MAX_LOCAL_LIGHTS 的尾巴被截（core 写入时已拒绝，正常不会发生）。
        let (light_nodes, lights_enabled) = {
            let scene = self.scene.borrow();
            (scene.lights.len(), scene.lights_enabled)
        };
        log::info!(
            "[{tag}] 局部光源：场景 {light_nodes} 盏 / 上传 {} 盏 / 开关 {lights_enabled}",
            stats.local_lights
        );
        // 局部阴影探针（扩展十八 C）：「意愿」= 场景里 `cast_shadow` 为真的盏数，
        // 「本帧投影」= `plan_local_shadows` 按亮度选中的盏数（上限 MAX_LOCAL_SHADOW_CASTERS）。
        // 意愿 > 本帧投影 → 被上限截断或被总开关清零；本帧投影 = 0 时占用层数必须也是 0，
        // 否则说明 uniform 与深度 pass 的层号脱节（阴影图里会留着上一帧的旧矩阵）。
        let (caster_wish, shadow_size, shadow_layer_capacity) = {
            let scene = self.scene.borrow();
            (
                scene.lights.iter().filter(|l| l.cast_shadow).count(),
                renderer.local_shadow_size(),
                renderer.local_shadow_layer_count(),
            )
        };
        log::info!(
            "[{tag}] 局部阴影：意愿 {caster_wish} 盏 / 本帧投影 {} 盏（上限 {}）/ 占用 {} 层 / 图 {}² × {shadow_layer_capacity} 层",
            stats.local_shadow_casters,
            r3e_core::MAX_LOCAL_SHADOW_CASTERS,
            stats.local_shadow_layers,
            shadow_size
        );
        // 音频探针：设备不可用 = 静默降级（引擎照常跑，只是不出声）；「在播」数来自门面账本。
        log::info!("[{tag}] 音频：{}", self.audio.borrow_mut().status_line());
    }

    /// 打印动画实例状态与骨架节点的世界位置。
    ///
    /// 这是「窗口内动画真的在推进」的数值证据：`--run-seconds` 会在起止各打一次，
    /// 起始帧记录所有骨骼节点的世界位置作为基准，收尾帧给出与基准偏差最大的节点与位移量，
    /// 位移明显非零即说明关键帧确实驱动了参与渲染的节点。
    pub(crate) fn log_anim_probe(&mut self, tag: &str) {
        let mut bones: Vec<(String, Vec3)> = Vec::new();
        {
            let scene = self.scene.borrow();
            if scene.animations.is_empty() {
                log::info!("[{tag}] 无动画实例");
            } else {
                for inst in &scene.animations {
                    log::info!(
                        "[{tag}] 动画 `{}` clip={} t={:.3}/{:.3}s speed={:.2} playing={} 绑定={} fade={}",
                        inst.name,
                        inst.clip.name,
                        inst.sample_time(),
                        inst.clip.duration,
                        inst.speed,
                        inst.playing,
                        inst.bindings.len(),
                        match inst.fade.as_ref() {
                            Some(f) => format!("{}→{} {:.0}%", f.clip.name, inst.clip.name, f.weight() * 100.0),
                            None => "无".to_string(),
                        }
                    );
                }
            }
            for node in scene.iter() {
                if node.name.contains('/') {
                    bones.push((node.name.clone(), node.world_position()));
                }
            }
        }

        for (name, p) in bones.iter().take(4) {
            log::info!(
                "[{tag}] 骨骼节点 `{}` 世界位置 ({:.4}, {:.4}, {:.4})",
                name,
                p.x,
                p.y,
                p.z
            );
        }

        if self.probe_snapshot.is_empty() {
            self.probe_snapshot = bones;
            log::info!(
                "[{tag}] 已记录 {} 个骨骼节点位置作为基准",
                self.probe_snapshot.len()
            );
        } else {
            let mut max_delta = 0.0f32;
            let mut max_name = String::new();
            for (name, p) in &bones {
                let Some((_, base)) = self.probe_snapshot.iter().find(|(n, _)| n == name) else {
                    continue;
                };
                let d = (*p - *base).length();
                if d > max_delta {
                    max_delta = d;
                    max_name = name.clone();
                }
            }
            log::info!(
                "[{tag}] 骨骼位移最大：`{}` 移动 {:.4}（对比基准帧）",
                max_name,
                max_delta
            );
        }

        self.log_skin_probe(tag);
    }

    /// §18.7 / M6 一致性断言：把「实体 × 网格」的漂移量交给探针记账（实现见 [`crate::probe`]）。
    pub(crate) fn sample_skin_align(&mut self) {
        let scene = self.scene.borrow();
        let library = self.assets.borrow();
        crate::probe::tick_align_probe(
            &mut self.align_probe,
            &mut self.align_hud_frame,
            self.frame_index,
            &scene,
            &library,
        );
    }

    /// 蒙皮探针：用关节矩阵重算顶点质心（实现见 [`crate::probe`]）。
    pub(crate) fn log_skin_probe(&mut self, tag: &str) {
        let scene = self.scene.borrow();
        let library = self.assets.borrow();
        crate::probe::log_skin_probe(tag, &scene, &library, &mut self.probe_skin_snapshot);
    }

    /// 把场景里声明了 `physics` 段的物件绑成刚体（世代或结构变化时才真绑）。
    /// 判重规则与装配都在 [`crate::physics_sync`]，这里只把三个句柄递过去。
    pub(crate) fn sync_physics_bindings(&mut self) {
        self.physics_sync
            .sync(&self.physics, &self.scene, &self.assets);
    }

    /// 把「场景里引用到的网格 → 局部盒」登记进脚本拾取表（扩展三十四）。
    ///
    /// 幂等：已登记过的网格直接跳过，所以每帧成本是「节点数 × 一次 HashMap 查询」，
    /// 不是「每帧重算包围盒」。盒子本身来自渲染层 `MeshCache`（视锥剔除早已算过并缓存）。
    ///
    /// 取不到盒子的网格既不算错、也不登记：它在拾取里就是"透明"的。这里刻意不退回
    /// 原点盒或单位盒——假盒会让用户点中空处，比点不到更难排查。
    pub(crate) fn sync_pick_bounds(&mut self) {
        // 先收集键，避免持有 `scene` 借用时再去可变借用 `renderer`。
        let keys: Vec<MeshRef> = {
            let scene = self.scene.borrow();
            let mut keys = Vec::new();
            for node in scene.iter() {
                // 隐藏节点这一帧不登记也行：它本来就不该被点到，等它可见了自然补上。
                if !node.visible {
                    continue;
                }
                keys.push(node.mesh);
            }
            keys
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let mut table = self.pick_bounds.borrow_mut();
        for key in keys {
            if table.contains(key) {
                continue;
            }
            if let Some(aabb) = renderer.mesh_aabb(key) {
                table.insert(key, aabb);
            }
        }
    }
}
