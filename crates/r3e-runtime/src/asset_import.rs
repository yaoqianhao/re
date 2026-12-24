//! 运行期资产导入（`asset.import` 的宿主侧落点）。
//!
//! # 为什么是「换库」而不是「就地追加」
//!
//! [`AssetLibrary`] 的读方法全都拿 `&self` 返回 `&AssetEntry`（`get` / `mesh` /
//! `material` …），这条口径是渲染、物理、探针三条路径共用的。要支持运行期追加，
//! 要么把条目表放进锁里——可那样就再也返回不了 `&AssetEntry`（引用活不过守卫），
//! 要么整库换新。这里选后者：
//!
//! * 新库用 [`AssetLibrary::extend_from`] 把旧条目按 `Arc` 搬过来，只复制指针；
//! * 再对目标文件跑一次导入，得到一个**内容完整、引用自洽**的新库；
//! * 最后 `Renderer::set_asset_library` 换库，GPU 网格 / 材质缓存整批作废，
//!   下一帧按新库惰性重建。
//!
//! 代价是换库瞬间的一次缓存重建（资产导入本来就是低频操作，编辑器一次点一次），
//! 换来的是「不存在半新半旧的库」——不需要任何跨帧的锁协议，也不会出现
//! 「这条网格的顶点来自旧库、材质来自新库」的错配。
//!
//! # `AssetId` 的稳定性
//!
//! `AssetId` 由路径散列得出（`AssetId::from_path`），与导入器实现在哪无关。
//! 因此「同一个文件导第二次」得到的 id 与第一次相同，场景里已经指向它的
//! `MeshRef::Asset` 在换库后仍然有效。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use r3e_asset::{AssetId, AssetLibrary};
use r3e_core::MeshProvider;
use r3e_render::Renderer;

/// 一次运行期导入的结果（直接序列化成 `asset.import` 的回包）。
#[derive(Debug, Clone)]
pub struct AssetImportReport {
    /// 导入后该文件的资产 id（与场景里 `MeshRef::Asset` 用的是同一个值）。
    pub id: AssetId,
    /// 导入的文件路径（原样回显，便于调用方核对相对路径解析到了哪里）。
    pub source: String,
    /// 该资产包含的网格数 / 三角形数。
    pub meshes: usize,
    pub triangles: usize,
    /// 是否在导入前就已经在库里（`true` = 这是一次重复导入，条目被重新解析覆盖）。
    pub already_present: bool,
    /// 换库后库内的资产总数。
    pub assets: usize,
}

/// 把一个资产文件导入运行中的资产库，并让渲染器立刻看到它。
///
/// `slot` 是 `EngineApp` 持有的资产库槽位；换库是**原地替换槽位内容**，
/// 因此主循环下一帧取到的 `Arc<dyn MeshProvider>` 自动是新库。
///
/// 失败时槽位保持原样（新库只在导入成功后才写回）：一次导错的路径不会把
/// 已经在跑的资产库弄丢。
pub fn import_asset(
    slot: &Rc<RefCell<Arc<AssetLibrary>>>,
    renderer: Option<&mut Renderer>,
    path: &Path,
) -> Result<AssetImportReport, String> {
    let source = path.display().to_string();
    let key = AssetId::from_path(&source);

    // 先造新库：旧条目按 Arc 共享搬过来，再导入目标文件。
    // 只在 `slot` 上取一次只读借用，然后在闭包里结束它——后面要写同一个槽位。
    let mut library = {
        let current = slot.borrow();
        let mut fresh = AssetLibrary::new();
        fresh.extend_from(&current);
        fresh
    };
    let already_present = library.get(key).is_some();

    // 常规 loader 按扩展名分派；`.air.json` / `.air.bin` 的扩展名分别是 json / bin，
    // 靠扩展名既不可靠也会与普通 JSON 撞车，所以失败后按内容嗅探再试一次
    // （与启动期 `load_assets` 完全同一口径）。
    let id = match library.load(path) {
        Ok(id) => id,
        Err(first) => library.load_air(path).map_err(|second| {
            format!("资产导入失败 `{source}`：{first}；按 AIR 内容嗅探也失败：{second}")
        })?,
    };

    let (meshes, triangles) = library
        .get(id)
        .map(|entry| (entry.meshes.len(), entry.triangle_total()))
        .unwrap_or((0, 0));
    let assets = library.len();

    let library = Arc::new(library);
    *slot.borrow_mut() = Arc::clone(&library);
    if let Some(renderer) = renderer {
        // `Arc<AssetLibrary>` → `Arc<dyn MeshProvider>` 是 unsize 强转，
        // 只能靠一次显式赋值完成（`Arc::clone` 会按目标类型推断参数，转不动）。
        let provider: Arc<dyn MeshProvider> = library.clone();
        renderer.set_asset_library(provider);
    }

    log::info!(
        "资产已运行期导入: {source} (id {id}) — {meshes} 个网格 / {triangles} 三角形，库内共 {assets} 个资产{}",
        if already_present { "（重复导入）" } else { "" }
    );

    Ok(AssetImportReport {
        id,
        source,
        meshes,
        triangles,
        already_present,
        assets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_slot() -> Rc<RefCell<Arc<AssetLibrary>>> {
        Rc::new(RefCell::new(Arc::new(AssetLibrary::new())))
    }

    /// 导入失败**不得换库**：一次拼错的路径不能把正在跑的资产库弄丢。
    #[test]
    fn 导入失败时槽位保持原样() {
        let slot = empty_slot();
        let before = Arc::as_ptr(&slot.borrow());
        let err = import_asset(&slot, None, Path::new("不存在/也没有.glb"))
            .expect_err("不存在的路径必须报错");
        assert!(err.contains("资产导入失败"), "{err}");
        assert_eq!(Arc::as_ptr(&slot.borrow()), before, "失败路径不得换库");
        assert_eq!(slot.borrow().len(), 0);
    }

    /// 导入成功：槽位换成新库，且**同路径重复导入不会让库变大**（条目按 id 覆盖）。
    #[test]
    fn 导入成功后槽位换成含该资产的新库() {
        // 自带单三角形 glTF，随 `r3e-asset` 的测试夹具入库（CI 上也在）。
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../r3e-asset/tests/fixtures/morph/prim_pad_1x2.gltf");
        let slot = empty_slot();

        let report = import_asset(&slot, None, &fixture).expect("测试用 glTF 应能导入");
        assert_eq!(report.assets, 1);
        assert!(report.meshes >= 1, "夹具里应至少有一个网格");
        assert!(!report.already_present, "首次导入不该报「已在库里」");
        assert!(slot.borrow().get(report.id).is_some(), "新库应能按 id 查到");

        let again = import_asset(&slot, None, &fixture).expect("重复导入也应成功");
        assert_eq!(again.id, report.id, "同路径必须得到同一个 AssetId");
        assert!(again.already_present, "第二次导入应报「已在库里」");
        assert_eq!(slot.borrow().len(), 1, "同路径重复导入不得让库变大");
    }
}
