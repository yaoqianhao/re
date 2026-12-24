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
/// 只服务 [`PreviewHost::load_glb`] 的归一化：资产节点通常是「根 + 子网格」两层，
/// 网格挂在子节点上（`spawn_asset_nodes` 返回的只是根），所以这里遍历全场景取盒。
fn mesh_bounds(scene: &Scene, library: &AssetLibrary) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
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
        for axis in 0..3 {
            min[axis] = min[axis].min(mesh.aabb_min[axis]);
            max[axis] = max[axis].max(mesh.aabb_max[axis]);
        }
        any = true;
    }
    any.then_some((min, max))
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
    document: Rc<RefCell<Document>>,
    /// 渲染器按 `AssetId` 取网格 / 贴图，所以资产库要随场景一起活着。
    library: Arc<AssetLibrary>,
    scene_path: PathBuf,
    /// 本次装配出的节点数（界面显示与自检用）。
    spawned: usize,
    /// 装配时的光源 / 环境快照：勾掉「套用面板光源」时原样写回。
    ///
    /// 为什么不从 `PreviewLights` 反推：`PreviewLights` 只是六个旋钮，装不下
    /// 三色天空的具体色值，反推会悄悄改掉场景原貌。
    base_light: r3e_core::Light,
    base_environment: Option<r3e_core::EnvironmentSettings>,
}

/// 内嵌预览的可调光源（启动器「光源」面板 → 每帧下发）。
///
/// 只管**平行光 + 环境项**：内嵌预览是「看模型」用的，局部点光 / 聚光属于场景内容
/// （走 `scene.light.upsert`），不该被一个视图旋钮盖掉。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewLights {
    /// 太阳方位角（度，绕 +Y）：0 = 太阳在 +Z 侧，正值往 +X 转。
    pub yaw_deg: f32,
    /// 太阳高度角（度）：90 = 正上方，0 = 贴地平线。
    pub pitch_deg: f32,
    /// 太阳强度：直接光与天空太阳盘共用，0 = 阴天。
    pub sun_intensity: f32,
    /// 色温：0 = 冷（偏蓝），0.5 = 中性，1 = 暖（偏橙）。
    pub warmth: f32,
    /// 环境（IBL）总强度。
    pub env_intensity: f32,
    /// 常数环境光（`light.ambient`），与环境段叠加。
    pub ambient: f32,
}

impl Default for PreviewLights {
    fn default() -> Self {
        // 与 `load_glb` 的默认打光对齐：中性色温、1.5 太阳、0.3 环境光。
        Self {
            yaw_deg: 35.0,
            pitch_deg: 45.0,
            sun_intensity: 1.5,
            warmth: 0.5,
            env_intensity: 1.0,
            ambient: 0.3,
        }
    }
}

impl PreviewLights {
    /// 指向太阳的单位向量（世界空间）。高度角夹在 ±89°，避免与「正上/正下」退化。
    pub fn sun_dir(&self) -> [f32; 3] {
        let yaw = self.yaw_deg.to_radians();
        let pitch = self.pitch_deg.clamp(-89.0, 89.0).to_radians();
        let level = pitch.cos();
        [level * yaw.sin(), pitch.sin(), level * yaw.cos()]
    }

    /// 色温 → 线性 RGB：在「冷 / 中性 / 暖」三点之间线性插值。
    pub fn sun_color(&self) -> [f32; 3] {
        const COOL: [f32; 3] = [0.72, 0.84, 1.0];
        const NEUTRAL: [f32; 3] = [1.0, 0.97, 0.94];
        const WARM: [f32; 3] = [1.0, 0.70, 0.42];
        let t = self.warmth.clamp(0.0, 1.0);
        let (from, to, k) = if t <= 0.5 {
            (COOL, NEUTRAL, t / 0.5)
        } else {
            (NEUTRAL, WARM, (t - 0.5) / 0.5)
        };
        [0, 1, 2].map(|axis| from[axis] + (to[axis] - from[axis]) * k)
    }
}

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
        let base_light = document.as_scene().light;
        let base_environment = document.as_scene().environment;
        Ok(Self {
            document: Rc::new(RefCell::new(document)),
            library: Arc::new(library),
            scene_path: scene_path.to_path_buf(),
            spawned,
            base_light,
            base_environment,
        })
    }

    /// 以只读方式访问场景（渲染 / 读相机）。
    pub fn with_scene<R>(&self, reader: impl FnOnce(&Scene) -> R) -> R {
        reader(&self.document.borrow())
    }

    /// 直接用**单个** glb/gltf 起预览：不需要场景 JSON。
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
    pub fn load_glb(model: &Path) -> Result<Self, String> {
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
                document.write(|scene| {
                    for id in &nodes {
                        if let Some(node) = scene.get_mut(*id) {
                            node.transform.scale = glam::Vec3::splat(scale);
                            node.transform.position = glam::Vec3::new(
                                -center[0] * scale,
                                -center[1] * scale,
                                -center[2] * scale,
                            );
                        }
                    }
                    scene.update_world_transforms();
                });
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
        let base_light = document.as_scene().light;
        let base_environment = document.as_scene().environment;
        Ok(Self {
            document: Rc::new(RefCell::new(document)),
            library: Arc::new(library),
            scene_path: model.to_path_buf(),
            spawned,
            base_light,
            base_environment,
        })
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
        let light = self.base_light;
        let environment = self.base_environment;
        self.document.borrow_mut().write(|scene| {
            scene.light = light;
            scene.environment = environment;
        });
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
    fn load_glb_spawns_and_normalizes() {
        let Some(model) = sample_glb() else {
            eprintln!("跳过：样例资产不存在");
            return;
        };
        let host = PreviewHost::load_glb(&model).expect("单个 glb 应能装配");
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
        let mut host = PreviewHost::load_glb(&model).expect("单个 glb 应能装配");
        let (base_light, base_env) = host.with_scene(|scene| (scene.light, scene.environment));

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
}
