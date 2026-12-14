//! 「场景里声明了、资产库里却没有」的登记簿（M2 F16，D5=A 取证口径）。
//!
//! 从 `asset_scene.rs` 拆出：那一份已贴着 `lint-size` 的 800 行阈值，而本段
//! 与装配流程没有数据依赖（只被 `spawn_asset_nodes` 失败分支调用 + HUD 读数），
//! 是天然的独立单元。
//!
//! D5=A 决定四足资产**本体不入仓**，于是「缺资产」是预期状态而不是异常——但预期
//! 不等于可以静默：一旦 [`crate::asset_scene::spawn_asset_nodes`] 在 `AssetLibrary::get`
//! 失败时无声 `continue`，场景会退化成一堆缺节点的空壳，取证时会被误读成「加载成功」。
//! 这里按 **资产 id 每资产只登记一次**（热重载 / F5 会反复调装配函数，重复刷同一条
//! 告警只会把日志淹掉），计数由 [`missing_asset_count`] 暴露给日志与 HUD。

use std::sync::{Mutex, OnceLock};

/// 一个「场景里声明了、资产库里却没有」的资产。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MissingAsset {
    /// `AssetId::value()`，HUD / 日志按数值对齐。
    pub(crate) id: u32,
    /// 声明里的资产路径（原样，便于直接回去改场景）。
    pub(crate) path: String,
}

static MISSING_ASSETS: OnceLock<Mutex<Vec<MissingAsset>>> = OnceLock::new();

fn missing_assets_guard() -> std::sync::MutexGuard<'static, Vec<MissingAsset>> {
    let cell = MISSING_ASSETS.get_or_init(|| Mutex::new(Vec::new()));
    match cell.lock() {
        Ok(guard) => guard,
        // 登记簿只做取证计数：毒化了也照常读写，不把一条日志升级成 panic
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// 登记一次「声明了但库里没有」的资产；**首次**登记返回 `true`。
///
/// 返回 `false` 表示这个资产已经记过——调用方据此只打一条 `warn!`。
pub(crate) fn note_missing_asset(id: r3e_core::AssetId, path: &str) -> bool {
    let mut guard = missing_assets_guard();
    if guard.iter().any(|m| m.id == id.value()) {
        return false;
    }
    guard.push(MissingAsset {
        id: id.value(),
        path: path.to_string(),
    });
    true
}

/// 当前已登记的缺失资产（每资产一条，热重载不重复累加）。
pub(crate) fn missing_assets() -> Vec<MissingAsset> {
    missing_assets_guard().clone()
}

/// 缺失资产计数（**每资产一次**，不随热重载增长）。
pub(crate) fn missing_asset_count() -> usize {
    missing_assets_guard().len()
}
