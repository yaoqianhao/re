//! 运行期资产库切换（组件级贴图装载 / 卸载）。
//!
//! 与 `set_library` 的区别：几何没变，只是贴图数据被清空 / 恢复，
//! 因此保留已上传网格与包围盒缓存，只替换提供者；材质 / 贴图缓存由
//! `Renderer::refresh_asset_library` 一并清空重建。

use std::sync::Arc;

use r3e_core::mesh::MeshProvider;
use r3e_core::ProceduralProvider;

use super::mesh_cache::{LayeredProvider, MeshCache};

impl MeshCache {
    /// 释放资产库引用但保留已上传网格 / 包围盒（组件级贴图切换时用）。
    pub fn detach_library(&mut self) {
        self.assets = None;
        self.provider = Arc::new(ProceduralProvider::new());
    }

    /// 换回资产库提供者，不清空已上传网格（几何未变，只换材质 / 贴图来源）。
    #[allow(clippy::arc_with_non_send_sync)]
    pub fn switch_library(&mut self, library: Arc<dyn MeshProvider>) {
        self.assets = Some(library.clone());
        self.provider = Arc::new(LayeredProvider::new(
            library,
            Arc::new(ProceduralProvider::new()),
        ));
    }
}
