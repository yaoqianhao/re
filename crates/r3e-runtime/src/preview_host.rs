//! 无窗口场景宿主：启动器「内嵌实时预览」的最小场景容器。
//!
//! 与 `EngineApp` 的分工：`EngineApp` 管窗口 / 输入 / 脚本 / 物理 / 音频整条
//! 运行循环；这里只做**把场景 JSON 装配成可渲染的 `Scene`**——资产导入、
//! 节点 spawn、形变绑定，与 `EngineApp::new` 走同一批函数，画质同源。
//! 画面由调用方（启动器）用 `r3e_render::Renderer::render_to_texture` 画走。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use r3e_asset::AssetLibrary;
use r3e_core::{MeshRef, Scene};
use r3e_doc::Document;

/// 场景里所有节点所用网格的 AABB 并集（局部坐标，未乘节点变换）。
///
/// 只服务 [`PreviewHost::load_model`] 的归一化：资产节点通常是「根 + 子网格」两层，
/// 网格挂在子节点上（`spawn_asset_nodes` 返回的只是根），所以这里遍历全场景取盒。
pub(crate) fn mesh_bounds(scene: &Scene, library: &AssetLibrary) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut include = |lo: [f32; 3], hi: [f32; 3]| {
        for axis in 0..3 {
            min[axis] = min[axis].min(lo[axis]);
            max[axis] = max[axis].max(hi[axis]);
        }
    };
    let mut any = false;
    for node in scene.iter() {
        let MeshRef::Asset { asset, mesh } = &node.mesh else {
            continue;
        };
        let Some(entry) = library.get(*asset) else {
            continue;
        };
        let Some(mesh) = entry.meshes.get(*mesh as usize) else {
            continue;
        };
        include(mesh.aabb_min, mesh.aabb_max);
        // 取景盒要含默认权重形变后的范围（见 MeshAsset::morph_frame_aabb）。
        if let Some((lo, hi)) = mesh.morph_frame_aabb {
            include(lo, hi);
        }
        // 蒙皮网格局部 AABB 不含骨骼/IBM，取景要用静止姿态蒙皮后的世界空间并集。
        if mesh.is_skinned() {
            if let Some((lo, hi)) = entry.static_skinned_aabb() {
                include(lo, hi);
            }
        }
        any = true;
    }
    any.then_some((min, max))
}

/// 把归一化缩放/位移作用到所有顶层根（蒙皮实体根与网格节点都是顶层根）。
fn normalize_roots(scene: &mut Scene, scale: f32, center: [f32; 3]) {
    let shift = glam::Vec3::new(-center[0] * scale, -center[1] * scale, -center[2] * scale);
    let nodes = scene.iter();
    let roots: Vec<_> = nodes.filter(|n| n.parent.is_none()).map(|n| n.id).collect();
    for id in roots {
        if let Some(node) = scene.get_mut(id) {
            node.transform.scale = glam::Vec3::splat(scale);
            node.transform.position = shift;
        }
    }
    scene.update_world_transforms();
}

/// 实例名前缀：`<资产名>/<片段名>` 去掉最后一段。
///
/// 与 `Scene::anim_clip_names` 的前缀口径一致——实例名里没有 `/` 时整串就是前缀。
fn anim_prefix(instance: &str) -> &str {
    instance
        .rsplit_once('/')
        .map_or(instance, |(prefix, _)| prefix)
}

/// 场景后处理参数及其子结构（转发 `r3e_core::postfx`）。
///
/// 启动器按 `xtask/dep_rules.json` 只许依赖 `r3e-runtime` / `r3e-render`，而「面板参数
/// 实时作用到预览」需要它自己构造这个结构再交给 [`PreviewHost::set_postfx`] —— 于是在
/// 装配层做一次类型转发，下游不必直接依赖 core。
pub use r3e_core::postfx::{BloomSettings, PostFxSettings as ScenePostFx, TonemapMode};
/// SSAO 参数在 `r3e_core` 里定义于独立的 `ssao` 模块（`postfx` 只是使用它）。
pub use r3e_core::ssao::SsaoSettings;

/// 已装配、可直接渲染的场景。
pub struct PreviewHost {
    pub(crate) document: Rc<RefCell<Document>>,
    /// 渲染器按 `AssetId` 取网格 / 贴图，所以资产库要随场景一起活着。
    pub(crate) library: Arc<AssetLibrary>,
    pub(crate) scene_path: PathBuf,
    /// 本次装配出的节点数（界面显示与自检用）。
    pub(crate) spawned: usize,
    /// 装配时的光源 / 环境快照：勾掉「套用面板光源」时原样写回。
    ///
    /// 为什么不从 `PreviewLights` 反推：`PreviewLights` 只是六个旋钮，装不下
    /// 三色天空的具体色值，反推会悄悄改掉场景原貌。
    pub(crate) base_light: r3e_core::Light,
    pub(crate) base_environment: Option<r3e_core::EnvironmentSettings>,
    /// 特效预览的粒子实例（模型 / 场景预览时为 `None`，两者互斥）。
    pub(crate) particles: Option<crate::preview_particles::PreviewParticles>,
    /// 组件管理表（实现见 `preview_components.rs`）。
    pub(crate) components: Vec<crate::preview_components::PreviewComponent>,
    pub(crate) component_nodes: Vec<Vec<r3e_core::NodeId>>,
    pub(crate) component_asset: Option<r3e_core::AssetId>,
    pub(crate) texture_backup: Vec<crate::preview_components::TextureBackup>,
}

/// 光源旋钮类型搬到了 [`crate::preview_lights`]，这里原样再导出：
/// 启动器按 `r3e_runtime::preview_host::PreviewLights` 引用的写法不必改。
pub use crate::preview_lights::PreviewLights;

/// 动画快照 / 控制命令的公开路径保持 `preview_host::*`（定义在 `preview_anim.rs`）。
pub use crate::preview_anim::{PreviewAnimCommand, PreviewAnimation};

impl PreviewHost {
    /// 读场景 JSON → 导入资产 → spawn 节点。失败带原因返回，
    /// 不像 `EngineApp::new` 那样退进程——启动器要把错误显示在面板上。
    pub fn load(scene_path: &Path, assets_root: Option<PathBuf>) -> Result<Self, String> {
        let scene_src = std::fs::read_to_string(scene_path)
            .map_err(|error| format!("读取场景 {} 失败：{error}", scene_path.display()))?;
        let mut scene = r3e_doc::parse_scene(&scene_src)
            .map_err(|error| format!("解析场景 {} 失败：{error}", scene_path.display()))?;
        // 与 `EngineApp::new` 同口径：材质贴图相对路径按场景根目录解析。
        let texture_base_dir =
            crate::scene_material_import::texture_base_dir(scene_path, assets_root.as_deref());
        scene.set_texture_base_dir(Some(texture_base_dir.clone()));

        let specs =
            crate::app::collect_asset_specs(&scene, scene_path, assets_root.as_deref(), &[]);
        let mut library = crate::scene_material_import::load_assets(&specs);
        crate::scene_material_import::load_scene_material_textures(
            &mut library,
            &scene,
            &texture_base_dir,
        );

        let mut document = Document::new(scene);
        let mut nodes = Vec::new();
        let spawned = document.write(|scene| {
            crate::asset_scene::spawn_asset_nodes(scene, &library, &specs, &mut nodes, false);
            crate::asset_scene::attach_morph_bindings(scene, &library);
            nodes.len()
        });
        log::info!(
            "内嵌预览场景装配完成：{spawned} 个节点（{}）",
            scene_path.display()
        );
        // 光源快照要在装配完之后取：场景 JSON 里的 `light` / `environment` 到这里
        // 才全部就位（资产导入不会改它们，但顺序上以「装配完」为准更好读）。
        let base_light = document.as_scene().light.clone();
        let base_environment = document.as_scene().environment;
        Ok(Self {
            document: Rc::new(RefCell::new(document)),
            library: Arc::new(library),
            scene_path: scene_path.to_path_buf(),
            spawned,
            base_light,
            base_environment,
            particles: None,
            components: Vec::new(),
            component_nodes: Vec::new(),
            component_asset: None,
            texture_backup: Vec::new(),
        })
    }

    /// 以只读方式访问场景（渲染 / 读相机）。
    pub fn with_scene<R>(&self, reader: impl FnOnce(&Scene) -> R) -> R {
        reader(&self.document.borrow())
    }

    /// 以**单个 RON 粒子特效**起预览：场景由 `effect_scene` 现造（深色背景 + 固定机位），
    /// 特效实例挂世界原点——特效没有包围盒，取景只能写死（`load_model` 是按 AABB 归一化）。
    pub fn load_effect(effect: &Path) -> Result<Self, String> {
        let mut scene = crate::preview_particles::effect_scene();
        // 贴图相对特效文件写（`fog_cloud.png` 就在旁边），基准目录交给贴图加载器。
        let base_dir = effect
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        scene.set_texture_base_dir(Some(base_dir));
        let document = Document::new(scene);
        let particles =
            crate::preview_particles::PreviewParticles::open(effect, document.as_scene())?;
        log::info!(
            "内嵌预览特效装配完成：{}（{} 个 emitter）",
            effect.display(),
            particles.emitters()
        );
        Ok(Self {
            base_light: document.as_scene().light.clone(),
            base_environment: document.as_scene().environment,
            document: Rc::new(RefCell::new(document)),
            // 特效预览不需要网格，但渲染器仍会拿它取贴图 → 给一个空库而不是 `None`。
            library: Arc::new(AssetLibrary::default()),
            scene_path: effect.to_path_buf(),
            spawned: 0,
            particles: Some(particles),
            components: Vec::new(),
            component_nodes: Vec::new(),
            component_asset: None,
            texture_backup: Vec::new(),
        })
    }

    /// 特效贴图加载器：模型 / 场景预览时为 `None`（那条路走资产库自带的贴图）。
    pub fn image_provider(&self) -> Option<Arc<dyn r3e_render::UiImageProvider>> {
        self.particles.as_ref()?;
        let base = self
            .scene_path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let provider: Arc<dyn r3e_render::UiImageProvider> =
            Arc::new(crate::preview_particles::EffectImageProvider::new(base));
        Some(provider)
    }

    /// 可变特效实例：只用于播放控制（暂停 / 单步 / 重播），不含属性编辑。
    pub fn particles_mut(&mut self) -> Option<&mut crate::preview_particles::PreviewParticles> {
        self.particles.as_mut()
    }

    /// 推进粒子一帧，返回系统报出的问题（帧序与 `EngineApp` 一致：先推进再渲染）。
    pub fn advance_particles(&mut self, dt: f32) -> Vec<String> {
        let Some(particles) = self.particles.as_mut() else {
            return Vec::new();
        };
        let document = self.document.borrow();
        particles.advance(&document, dt)
    }

    /// 本帧要推给渲染器的粒子几何；没有特效实例时返回 `None`。
    pub fn particle_draw_data(&self) -> Option<crate::preview_particles::ParticleDrawData> {
        let particles = self.particles.as_ref()?;
        let document = self.document.borrow();
        Some(particles.draw_data(&document))
    }

    /// 直接用**单个** glb/gltf/fbx 起预览：不需要场景 JSON。
    ///
    /// 启动器「打开单个模型…」与「加载选中模型」走这条——用户随手挑一个文件就能看，
    /// 不再要求 `<模型>/<变体>/` 目录结构（那条是 r1 抓图管线的口径）。
    ///
    /// 场景在内存里现造，取景与 r1 的 front 视图同口径：
    ///
    /// 1. 资产当「命令行资产」喂进 [`crate::app::collect_asset_specs`]，导入后
    ///    `spawn_asset_nodes` 落一个节点；
    /// 2. 读该节点网格的 AABB，把节点**归一化到最大边 1、几何中心归零**
    ///    （极小/极大模型都不会被裁剪，相机距离可以写成常数）；
    /// 3. 相机放 `+z` 侧 2.4 倍处，带一点俯角。
    ///
    /// 灯光 / 环境沿用场景默认值；`postfx` 留空（面板参数由启动器每帧下发）。
    pub fn load_model(model: &Path) -> Result<Self, String> {
        crate::scene_material_import::validate_model_format(model)?;
        let name = model
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model".to_owned());
        let base_dir = model
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        let mut scene = Scene::new();
        scene.set_texture_base_dir(Some(base_dir.clone()));
        // 灯光 / 环境沿用 r1 front 场景「资产不带灯」那一支：平行光 + 三色天空 + IBL。
        // 缺 IBL 时金属材质（Box.glb 一类）会暗成一块平板，看不出形体。
        scene.light.color = glam::Vec3::new(1.0, 0.97, 0.94);
        scene.light.intensity = 1.5;
        scene.light.ambient = glam::Vec3::new(0.3, 0.3, 0.34);
        scene.environment = Some(r3e_core::EnvironmentSettings {
            sky_zenith: [0.35, 0.45, 0.65],
            sky_horizon: [0.6, 0.62, 0.68],
            ground: [0.2, 0.18, 0.16],
            ..Default::default()
        });
        scene.background = r3e_core::Vec4::new(0.08, 0.1, 0.15, 1.0);
        // 命令行资产（绝对路径）不经过 `assets` 段的相对路径解析，少一层坑。
        let specs =
            crate::app::collect_asset_specs(&scene, model, Some(&base_dir), &[model.into()]);
        let library = crate::scene_material_import::load_assets(&specs);

        let mut document = Document::new(scene);
        let mut nodes = Vec::new();
        let spawned = document.write(|scene| {
            crate::asset_scene::spawn_asset_nodes(scene, &library, &specs, &mut nodes, false);
            crate::asset_scene::attach_morph_bindings(scene, &library);
            nodes.len()
        });
        if spawned == 0 {
            return Err(format!("{} 里没有可加载的网格", model.display()));
        }

        // 归一化：网格 AABB → 缩放 / 位移。读不到 AABB（图元资产等）就保持原样。
        if let Some(bounds) = document.write(|scene| mesh_bounds(scene, &library)) {
            let (min, max) = bounds;
            let extent = (0..3)
                .map(|axis| max[axis] - min[axis])
                .fold(0.0f32, f32::max);
            if extent > 1e-6 {
                let scale = 1.0 / extent;
                let center = [
                    (min[0] + max[0]) * 0.5,
                    (min[1] + max[1]) * 0.5,
                    (min[2] + max[2]) * 0.5,
                ];
                // 归一化所有顶层根（含蒙皮实体根），原因见 normalize_roots。
                document.write(|scene| normalize_roots(scene, scale, center));
            }
        }

        // 相机：归一化后最大边 1、中心在原点，1.5 倍距离能占到画面约七成高度。
        document.write(|scene| {
            scene.camera.position = glam::Vec3::new(0.0, 0.32, 1.5);
            scene.camera.target = glam::Vec3::ZERO;
            scene.name = name.clone();
            scene.update_world_transforms();
        });

        log::info!(
            "内嵌预览（单模型）装配完成：{spawned} 个节点（{}）",
            model.display()
        );
        let base_light = document.as_scene().light.clone();
        let base_environment = document.as_scene().environment;
        let library = Arc::new(library);
        let asset = library.ids().first().copied();
        let mut host = Self {
            document: Rc::new(RefCell::new(document)),
            library,
            scene_path: model.to_path_buf(),
            spawned,
            base_light,
            base_environment,
            particles: None,
            components: Vec::new(),
            component_nodes: Vec::new(),
            component_asset: None,
            texture_backup: Vec::new(),
        };
        if let Some(asset) = asset {
            host.init_components(asset, None);
        }
        Ok(host)
    }

    /// 轨道相机 → 场景相机。这是预览唯一的场景写点：相机是**运行期视图状态**，
    /// 与 `EngineApp` 每帧相机同性质——不进落盘、不进撤销栈。
    pub fn set_camera(&mut self, position: [f32; 3], target: [f32; 3]) {
        self.document.borrow_mut().write(|scene| {
            scene.camera.position = glam::Vec3::from_array(position);
            scene.camera.target = glam::Vec3::from_array(target);
        });
    }

    /// 资产库：交给 `Renderer::set_asset_library`，网格 / 贴图才有数据来源。
    pub fn asset_library(&self) -> Arc<AssetLibrary> {
        Arc::clone(&self.library)
    }

    /// 后处理参数 → 场景 `postfx` 段。启动器面板的实时反馈走这里，不落盘。
    ///
    /// 与 [`PreviewHost::set_camera`] 同为运行期写点：`None` 表示回到场景 JSON 原值。
    /// 调用方负责只在值变化时调（写一次会碰一次 `Document` 的脏标记）。
    pub fn set_postfx(&mut self, postfx: Option<ScenePostFx>) {
        self.document
            .borrow_mut()
            .write(|scene| scene.postfx = postfx);
    }

    /// 光源旋钮 → 场景 `light` + `environment` 段（内嵌预览实时生效）。
    ///
    /// 为什么两处都写：直接光的颜色 / 强度 / 方向走 `light`（`CameraUniform.light_*`），
    /// 而天空太阳盘与 IBL 走 `environment`（`env_sun` / `env_sun_dir` / `env_zenith`）。
    /// 只改一处会出现「模型亮了但天空没变」这种半截效果。
    ///
    /// 与 [`PreviewHost::set_camera`] 同为运行期视图状态：不进落盘、不进撤销栈。
    /// 调用方负责只在值变化时调（写一次会碰一次 `Document` 的脏标记）。
    pub fn set_lights(&mut self, lights: PreviewLights) {
        let dir = lights.sun_dir();
        let color = lights.sun_color();
        self.document.borrow_mut().write(|scene| {
            // `light.direction` 是「光射出方向」，所以是指向太阳的向量取反。
            scene.light.direction = -glam::Vec3::from_array(dir);
            scene.light.color = glam::Vec3::from_array(color);
            scene.light.intensity = lights.sun_intensity;
            scene.light.ambient = glam::Vec3::splat(lights.ambient);
            // 场景没写 `environment` 段时造一份默认的：否则「环境强度」这个旋钮
            // 无处可写，用户会以为滑块坏了（`env_horizon.w` 这个开关也靠它打开）。
            let mut env = scene.environment.unwrap_or_default();
            env.sun_dir = dir;
            env.sun_color = color;
            env.sun_intensity = lights.sun_intensity;
            env.intensity = lights.env_intensity;
            scene.environment = Some(env);
        });
    }

    /// 回到装配时的光源 / 环境（勾掉「套用面板光源」时用）。
    pub fn restore_lights(&mut self) {
        let light = self.base_light.clone();
        let environment = self.base_environment;
        self.document.borrow_mut().write(|scene| {
            scene.light = light;
            scene.environment = environment;
        });
    }

    /// 场景里全部动画实例的快照：节点动画在前、权重（morph）实例在后。
    ///
    /// 与 [`PreviewHost::set_lights`] 一样是只读查询，不碰 `Document` 的脏标记——
    /// 启动器每帧都读它画面板，写脏了会让渲染层每帧重建缓存。
    pub fn animations(&self) -> Vec<PreviewAnimation> {
        self.with_scene(|scene| {
            let mut out = Vec::with_capacity(scene.animations.len() + scene.morph_anims.len());
            for inst in &scene.animations {
                out.push(PreviewAnimation {
                    instance: inst.name.clone(),
                    clip: inst.clip.name.clone(),
                    duration: inst.clip.duration,
                    time: inst.sample_time(),
                    playing: inst.playing,
                    speed: inst.speed,
                    looping: inst.looping,
                    clips: scene.anim_clip_names(anim_prefix(&inst.name)),
                    morph: false,
                });
            }
            for inst in &scene.morph_anims {
                out.push(PreviewAnimation {
                    instance: inst.name.clone(),
                    clip: inst.clip_name().to_string(),
                    duration: inst.clip.duration,
                    time: inst.time,
                    playing: inst.playing,
                    speed: inst.speed,
                    looping: inst.looping,
                    clips: scene.morph_clip_names(anim_prefix(&inst.name)),
                    morph: true,
                });
            }
            out
        })
    }

    /// 推进动画一帧，返回是否写了一次场景。
    ///
    /// 帧序照抄 `EngineApp`：`update_animations`（写局部 TRS / 骨骼 / 权重）→
    /// `update_world_transforms`（顺带解蒙皮矩阵），必须在渲染之前。没有动画实例的
    /// 场景**一次不写**——静态模型的内嵌预览开销与加这个功能之前完全相同。
    ///
    /// `dt = 0` 是「只重采样」：面板换了片段 / 拖了播放头之后，暂停状态下也得把这一帧
    /// 的姿势算出来，否则画面停在上一次采样的姿态上（看着像「换了片段没反应」）。
    pub fn advance_animation(&mut self, dt: f32) -> bool {
        let any =
            self.with_scene(|scene| !scene.animations.is_empty() || !scene.morph_anims.is_empty());
        if !any {
            return false;
        }
        self.document.borrow_mut().write(|scene| {
            scene.update_animations(dt.max(0.0));
            scene.update_world_transforms();
        });
        true
    }

    /// 执行一次动画控制，返回是否命中实例（名字写错时面板能看到 false）。
    ///
    /// 同为运行期视图状态：不进落盘、不进 `state_hash`、无撤销语义——播放头本来就
    /// 不是场景内容（`EngineApp` 每帧改它，落在场景文件里等于每帧都要写盘）。
    pub fn control_animation(&mut self, command: &PreviewAnimCommand) -> bool {
        self.document.borrow_mut().write(|scene| match command {
            PreviewAnimCommand::Play { instance, playing } => {
                if *playing {
                    scene.play_anim(instance)
                } else {
                    scene.stop_anim(instance)
                }
            }
            PreviewAnimCommand::Speed { instance, speed } => scene.set_anim_speed(instance, *speed),
            PreviewAnimCommand::Looping { instance, looping } => {
                scene.set_anim_looping(instance, *looping)
            }
            PreviewAnimCommand::Time { instance, time } => scene.set_anim_time(instance, *time),
            PreviewAnimCommand::Clip { instance, clip } => {
                // 节点动画与权重动画是两套片段表：先按节点口径切，不命中再按权重口径切。
                scene.set_anim_clip(instance, clip) || scene.set_morph_clip(instance, clip)
            }
        })
    }

    /// 命令行验收：把所有含该片段的实例切过去、跳到 `time` 并暂停。
    ///
    /// 暂停是刻意的——同一条命令跑两次要出同一张图，播放头不能自己往前走
    /// （`--live-capture` 是渲固定帧数后抓帧）。
    pub fn freeze_animation_at(&mut self, clip: &str, time: f32) -> bool {
        let targets: Vec<String> = self
            .animations()
            .into_iter()
            .filter(|anim| {
                anim.clips
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(clip))
            })
            .map(|anim| anim.instance)
            .collect();
        if targets.is_empty() {
            return false;
        }
        for instance in targets {
            let clip = clip.to_owned();
            self.control_animation(&PreviewAnimCommand::Clip {
                instance: instance.clone(),
                clip,
            });
            self.control_animation(&PreviewAnimCommand::Time {
                instance: instance.clone(),
                time,
            });
            self.control_animation(&PreviewAnimCommand::Play {
                instance,
                playing: false,
            });
        }
        // 换片段 / 跳播放头只改状态、不产出姿势：补一次零步长采样，让这一帧就是目标姿态。
        self.advance_animation(0.0);
        true
    }

    pub fn spawned_nodes(&self) -> usize {
        self.spawned
    }

    /// 场景文件的 mtime（秒，UNIX epoch）；取不到返回 0。
    pub fn scene_mtime(&self) -> u64 {
        std::fs::metadata(&self.scene_path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 样例资产（`glTF-Sample-Assets` 不在时跳过——抓图管线也有同样的前提）。
    fn sample_glb() -> Option<PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../glTF-Sample-Assets/Models/Box/glTF-Binary/Box.glb");
        path.is_file().then_some(path)
    }

    /// 单个 glb 能装配成预览：节点数 > 0、网格仍是资产、并按 AABB 归一化过。
    #[test]
    fn load_model_spawns_and_normalizes() {
        let Some(model) = sample_glb() else {
            eprintln!("跳过：样例资产不存在");
            return;
        };
        let host = PreviewHost::load_model(&model).expect("单个 glb 应能装配");
        assert!(host.spawned_nodes() >= 1, "至少要 spawn 一个节点");
        host.with_scene(|scene| {
            let node = scene.iter().next().expect("场景里应当有节点");
            assert!(
                node.mesh.is_asset() || !node.children.is_empty(),
                "应当装配出资产节点"
            );
            assert!(
                node.transform.scale.x.is_finite() && node.transform.scale.x > 0.0,
                "缩放必须是有限正数，实际 {:?}",
                node.transform.scale
            );
            // 取景相机：归一化后中心在原点，距离 2.4 倍（Box.glb 本身是单位盒，
            // 归一化是恒等变换，所以这里只看「相机没贴到模型里」）。
            assert_eq!(scene.camera.target.to_array(), [0.0, 0.0, 0.0]);
            let distance = (scene.camera.position - scene.camera.target).length();
            assert!(distance > 0.1, "相机不该贴在模型上，实际距离 {distance}");
        });
        // 资产库要真的装进去：渲染器按 `AssetId` 取网格，库空就等于黑屏。
        assert!(!host.asset_library().is_empty(), "资产库不该是空的");
    }

    /// 本机 FBX 样本存在时才跑；资产本体不入库，CI 没有它就跳过。
    fn sample_fbx() -> Option<PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/Rodents/fbx.fbx");
        path.is_file().then_some(path)
    }

    /// FBX 与 GLB 共用装配、动画查询和推进入口，不存在预览专用的格式分支。
    #[test]
    fn load_model_accepts_fbx_through_same_pipeline() {
        let Some(model) = sample_fbx() else {
            eprintln!("跳过：FBX 样例资产不存在");
            return;
        };
        let mut host = PreviewHost::load_model(&model).expect("单个 FBX 应能装配");
        assert!(host.spawned_nodes() > 0);
        assert!(!host.asset_library().is_empty());
        if host.animations().iter().any(|anim| anim.playing) {
            assert!(host.advance_animation(0.1));
        }
    }

    /// 光源旋钮要同时写 `light` 与 `environment`，且能原样退回装配值。
    ///
    /// 只写一处是这个功能最容易踩的坑：直接光走 `light`，天空太阳盘 / IBL 走
    /// `environment`，漏一处就是「模型亮了但天空没变」。
    #[test]
    fn set_lights_writes_light_and_environment_then_restores() {
        let Some(model) = sample_glb() else {
            eprintln!("跳过：样例资产不存在");
            return;
        };
        let mut host = PreviewHost::load_model(&model).expect("单个 glb 应能装配");
        let (base_light, base_env) =
            host.with_scene(|scene| (scene.light.clone(), scene.environment));

        let lights = PreviewLights {
            yaw_deg: 180.0,
            pitch_deg: 10.0,
            sun_intensity: 3.5,
            warmth: 1.0,
            env_intensity: 0.4,
            ambient: 0.9,
        };
        host.set_lights(lights);
        host.with_scene(|scene| {
            // 太阳在 -Z 侧偏上（方位 180°、高度 10°），所以光朝 +Z 偏下打。
            assert!(
                scene.light.direction.z > 0.5 && scene.light.direction.y < 0.0,
                "平行光方向应当指向 +Z 偏下，实际 {:?}",
                scene.light.direction
            );
            assert!((scene.light.intensity - 3.5).abs() < 1e-6);
            assert!((scene.light.ambient.x - 0.9).abs() < 1e-6);
            let env = scene.environment.expect("环境段应当被补上");
            assert!(
                (env.sun_intensity - 3.5).abs() < 1e-6,
                "天空太阳盘也要跟着变"
            );
            assert!((env.intensity - 0.4).abs() < 1e-6);
            // 暖色：红 > 绿 > 蓝。
            assert!(env.sun_color[0] > env.sun_color[1] && env.sun_color[1] > env.sun_color[2]);
        });

        host.restore_lights();
        host.with_scene(|scene| {
            // `r3e_core::Light` 没实现 `PartialEq`，逐字段比（都是 `Copy` 标量/向量）。
            assert_eq!(
                scene.light.direction, base_light.direction,
                "平行光方向应当回到装配值"
            );
            assert_eq!(
                scene.light.color, base_light.color,
                "平行光颜色应当回到装配值"
            );
            assert_eq!(scene.light.intensity, base_light.intensity);
            assert_eq!(scene.light.ambient, base_light.ambient);
            assert_eq!(scene.environment, base_env, "环境段应当回到装配值");
        });
    }

    /// 色温三点插值：冷 / 中性 / 暖各就各位，且越暖蓝越少。
    #[test]
    fn preview_lights_warmth_maps_between_three_tones() {
        let cool = PreviewLights {
            warmth: 0.0,
            ..PreviewLights::default()
        };
        let neutral = PreviewLights {
            warmth: 0.5,
            ..PreviewLights::default()
        };
        let warm = PreviewLights {
            warmth: 1.0,
            ..PreviewLights::default()
        };
        assert!(cool.sun_color()[2] > cool.sun_color()[0], "冷色偏蓝");
        assert!(warm.sun_color()[0] > warm.sun_color()[2], "暖色偏红");
        let (neutral, warm_c) = (neutral.sun_color(), warm.sun_color());
        assert!(neutral[2] > warm_c[2] && neutral[0] <= warm_c[0]);
    }

    /// 带多条片段的样例（Fox 有 Survey / Walk / Run 三条），用于复数切换。
    fn animated_glb() -> Option<PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../glTF-Sample-Assets/Models/Fox/glTF-Binary/Fox.glb");
        path.is_file().then_some(path)
    }

    /// 静态模型不该凭空多出动画实例，也不该因为「推进一帧」而写场景。
    #[test]
    fn static_model_has_no_animation_to_advance() {
        let Some(model) = sample_glb() else {
            eprintln!("跳过：样例资产不存在");
            return;
        };
        let mut host = PreviewHost::load_model(&model).expect("单个 glb 应能装配");
        assert!(host.animations().is_empty(), "Box.glb 没有动画片段");
        assert!(!host.advance_animation(0.1), "没有播放中的实例时不该写场景");
    }

    /// 模型自带的动画要能被列出来（复数实例 + 可切换片段表），并且真的走时间。
    #[test]
    fn animations_list_instances_and_advance_time() {
        let Some(model) = animated_glb() else {
            eprintln!("跳过：样例资产不存在");
            return;
        };
        let mut host = PreviewHost::load_model(&model).expect("Fox.glb 应能装配");
        let listed = host.animations();
        let node = listed
            .iter()
            .find(|anim| !anim.morph)
            .expect("Fox 应当有节点动画实例");
        assert!(
            node.clips.len() >= 2,
            "Fox 有三条片段，可切换表不该只有 {:?}",
            node.clips
        );
        assert!(node.duration > 0.0, "片段时长应当为正");
        assert!(node.playing, "装配后默认就在播放");
        assert!(host.advance_animation(0.1), "有播放中的实例时应当推进时间");
        let after = host
            .animations()
            .into_iter()
            .find(|anim| anim.instance == node.instance)
            .expect("实例还在");
        assert!(
            after.time > 0.0,
            "播放头应当离开 0，实际 {}（片段 {}s）",
            after.time,
            after.duration
        );
    }

    /// 换片段 / 暂停 / 跳时间都要落到场景上；`freeze_animation_at` 停在此刻。
    #[test]
    fn control_animation_switches_clip_and_freezes() {
        let Some(model) = animated_glb() else {
            eprintln!("跳过：样例资产不存在");
            return;
        };
        let mut host = PreviewHost::load_model(&model).expect("Fox.glb 应能装配");
        let node = host
            .animations()
            .into_iter()
            .find(|anim| !anim.morph)
            .expect("Fox 应当有节点动画实例");
        let other = node
            .clips
            .iter()
            .find(|clip| !clip.eq_ignore_ascii_case(&node.clip))
            .cloned()
            .expect("至少要有一条别的片段");

        assert!(host.freeze_animation_at(&other, 0.2), "命中片段时应当成功");
        let frozen = host
            .animations()
            .into_iter()
            .find(|anim| anim.instance == node.instance)
            .expect("实例还在");
        assert!(
            frozen.clip.eq_ignore_ascii_case(&other),
            "片段应当换成 {other}，实际 {}",
            frozen.clip
        );
        assert!(!frozen.playing, "验收模式要停在那一刻");
        assert!((frozen.time - 0.2).abs() < 1e-5, "播放头停在 0.2s");
        // 全暂停后推进只重采样、不走时间（`update_animations` 对暂停实例照旧采样，
        // 否则暂停时会停在上一次采样的姿态上）。
        host.advance_animation(0.1);
        let paused = host
            .animations()
            .into_iter()
            .find(|anim| anim.instance == node.instance)
            .expect("实例还在");
        assert!(
            (paused.time - 0.2).abs() < 1e-5,
            "暂停时播放头不该动，实际 {}",
            paused.time
        );

        // 恢复播放：`play` 从当前播放头继续。
        assert!(host.control_animation(&PreviewAnimCommand::Play {
            instance: node.instance.clone(),
            playing: true,
        }));
        assert!(host.advance_animation(0.1));
        // 片段名写错时返回 false，面板据此提示而不是静默。
        assert!(!host.freeze_animation_at("不存在的片段", 0.0));
    }
}
