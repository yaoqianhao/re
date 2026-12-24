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
use r3e_core::Scene;
use r3e_doc::Document;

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
        Ok(Self {
            document: Rc::new(RefCell::new(document)),
            library: Arc::new(library),
            scene_path: scene_path.to_path_buf(),
            spawned,
        })
    }

    /// 以只读方式访问场景（渲染 / 读相机）。
    pub fn with_scene<R>(&self, reader: impl FnOnce(&Scene) -> R) -> R {
        reader(&self.document.borrow())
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
