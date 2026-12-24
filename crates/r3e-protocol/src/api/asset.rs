//! [`AssetApi`]：`asset.*` 的协议面（资产预览：运行期把 glb / fbx / AIR 加进资产库）。
//!
//! # 为什么单独成文件
//!
//! 契约注释（`AssetId` 的来历、换库语义、回包结构、失败口径）加起来二十多行，
//! 挤进 [`crate::api::EngineApi`] 会先把 `api.rs` 撞破 `lint-size` 的 800 行上限
//! （拆分时它正好停在 800）。拆法与 [`crate::api::NavApi`] 同源：`api.rs` 只管
//! 「有哪些命令」，本文件只管「资产导入这句话怎么说」，`EngineApi` 用 `: AssetApi`
//! 继承，调用方一个字都不用改。
//!
//! 拆的是文件，不是语义：方法名、参数、回包、缺省口径（`unsupported`）逐字未动。

use serde_json::Value;

use crate::msg::RpcFailure;

/// `asset.*` 的协议面。
///
/// 目前只有一条 `asset.import`：把**不在场景 `assets` 段里**的资产文件加进运行中的
/// 资产库，让「单独预览一个资产」不必先改场景文件再重启引擎。
pub trait AssetApi {
    /// 把一个资产文件（`.glb` / `.gltf` / `.fbx` / AIR 落盘文件）导入运行中的资产库。
    ///
    /// 场景里的 `MeshRef::Asset` 是「`AssetId`（路径散列） + 网格下标」，所以这条
    /// 方法只解决「库里没有这个文件」这一件事：导入成功后，用同一个路径字符串
    /// 引出的 `AssetId` 就能取到几何与材质。
    ///
    /// 回包契约：`{ "path": String, "assetId": u32, "meshes": usize,
    /// "triangles": usize, "assets": usize, "alreadyPresent": bool }`。
    /// `assets` 是换库后库内资产总数；`alreadyPresent` 表示导入前库里已有同 id 条目
    /// （重复导入会把条目重新解析覆盖，不是 no-op）。
    ///
    /// 失败口径：路径为空 / 宿主没有资产库 / 文件读不出或格式不支持，都显式报错，
    /// **绝不回一个空成功**——那会让调用方以为「节点画不出来是渲染的问题」。
    fn asset_import(&mut self, _path: &str) -> Result<Value, RpcFailure> {
        Err(RpcFailure::unsupported("asset.import"))
    }
}
