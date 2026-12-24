//! `asset.import` 的宿主实现：把一个资产文件加进运行中的资产库。
//!
//! 这里是「协议 → 运行时」的薄适配：参数整形（非空路径）在 `dispatch` 侧已做一次，
//! 本模块再兜一次（宿主也可能被本地调用），真正的换库逻辑落在
//! [`r3e_runtime::import_asset`]——它要同时动资产库槽位与渲染器，两件事必须
//! 在同一处原子地完成，否则会出现「库换了、渲染器还指着旧库」的半截状态。

use r3e_editor::{ENGINE_ERROR, MESH_SOURCE_UNAVAILABLE};

use super::*;

pub(super) fn asset_import(api: &mut LocalEngineApi<'_>, path: &str) -> Result<Value, RpcFailure> {
    let path = path.trim();
    if path.is_empty() {
        return Err(RpcFailure::invalid_params("参数 `path` 不能为空"));
    }
    // `&Rc` 是 Copy，先取出来再借渲染器：两个字段的借用互不相干，
    // 这样 `api.renderer.as_deref_mut()` 不会撞上资产库槽位。
    let Some(slot) = api.assets else {
        return Err(RpcFailure::new(
            MESH_SOURCE_UNAVAILABLE,
            "宿主没有资产库槽位（`EngineAccess::assets` 为空）：本次没有导入任何东西，\
             请不要把「节点画不出来」记成渲染问题",
        ));
    };
    let renderer = api.renderer.as_deref_mut();
    let report = r3e_runtime::import_asset(slot, renderer, std::path::Path::new(path))
        .map_err(|message| RpcFailure::new(ENGINE_ERROR, message))?;
    Ok(json!({
        "path": report.source,
        "assetId": report.id.0,
        "meshes": report.meshes,
        "triangles": report.triangles,
        "assets": report.assets,
        "alreadyPresent": report.already_present,
    }))
}
