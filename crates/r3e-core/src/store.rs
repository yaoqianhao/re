//! 内购契约（与平台无关）。
//!
//! 引擎不做支付：平台侧（Google Play Billing / TapTap 支付）负责拉起收银台、验签与
//! 发货，本模块只定义**两边都要遵守的形状**——SKU 列表、购买请求、异步结果。
//!
//! 这样分层的原因：支付 SDK 全部是平台专属（Android 必须走 Java 层），而游戏逻辑
//! （解锁关卡、发道具）是平台无关的。把「买什么」和「买到了」钉在这层，脚本与 RPC
//! 才能只写一次。
//!
//! 当前只落地契约与 [`NoopStore`]：Android 侧的真实实现在 `android/` 工程的
//! `R3eStore`，通过 JNI 接进来（P1）。桌面与 headless 一律用 [`NoopStore`]，
//! 任何购买请求都回 [`StoreError::Unsupported`]，绝不假装成功。

/// 一次购买请求的失败原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// 当前平台没有商店（桌面 / headless / 未登录）。
    Unsupported,
    /// 平台商店未配置该 SKU（打包时写错或后台未上架）。
    UnknownSku(String),
    /// 上一笔还没结束，暂时不能再拉起收银台。
    Busy,
    /// 平台返回的其它错误（原文带出，便于对照商店后台日志）。
    Failed(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => write!(f, "当前平台不支持内购"),
            Self::UnknownSku(sku) => write!(f, "未知 SKU `{sku}`"),
            Self::Busy => write!(f, "上一笔购买尚未结束"),
            Self::Failed(msg) => write!(f, "商店返回错误: {msg}"),
        }
    }
}

/// 一笔购买的生命周期事件。
///
/// 只有 [`PurchaseUpdate::Purchased`] 可以发货；`Pending` 是「等待付款确认」
/// （如家长审批、慢支付），**不能**提前给道具。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurchaseUpdate {
    Purchased {
        sku: String,
        token: String,
    },
    Pending {
        sku: String,
    },
    Cancelled {
        sku: String,
    },
    Failed {
        sku: String,
        reason: String,
    },
    /// 之前未消费的购买被补发（重装 / 换机后 `restore` 的结果）。
    Restored {
        sku: String,
        token: String,
    },
}

impl PurchaseUpdate {
    /// 这笔事件是否应当发货。
    pub fn is_grantable(&self) -> bool {
        matches!(self, Self::Purchased { .. } | Self::Restored { .. })
    }

    /// 事件对应的 SKU。
    pub fn sku(&self) -> &str {
        match self {
            Self::Purchased { sku, .. }
            | Self::Pending { sku }
            | Self::Cancelled { sku }
            | Self::Failed { sku, .. }
            | Self::Restored { sku, .. } => sku,
        }
    }
}

/// 平台商店的最小接口。
///
/// 实现方负责线程安全：`poll` 由主循环每帧调用，实现内部用队列把平台回调
/// （Java / 系统回调）转成 [`PurchaseUpdate`]。
pub trait StoreApi {
    /// 本次打包配置的 SKU（用于先渲染商店 UI，再决定买哪个）。
    fn skus(&self) -> Vec<String>;

    /// 拉起收银台。同步返回「请求是否被受理」，真正的结果从 [`Self::poll`] 取。
    fn purchase(&mut self, sku: &str) -> Result<(), StoreError>;

    /// 恢复历史购买（重装 / 换机）。
    fn restore(&mut self) -> Result<(), StoreError>;

    /// 取走自上次调用以来的购买事件（主循环每帧调一次）。
    fn poll(&mut self) -> Vec<PurchaseUpdate>;
}

/// 没有商店的平台用的空实现：一切请求都明确拒绝。
#[derive(Debug, Default)]
pub struct NoopStore;

impl StoreApi for NoopStore {
    fn skus(&self) -> Vec<String> {
        Vec::new()
    }

    fn purchase(&mut self, _sku: &str) -> Result<(), StoreError> {
        Err(StoreError::Unsupported)
    }

    fn restore(&mut self) -> Result<(), StoreError> {
        Err(StoreError::Unsupported)
    }

    fn poll(&mut self) -> Vec<PurchaseUpdate> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_purchased_and_restored_are_grantable() {
        assert!(PurchaseUpdate::Purchased {
            sku: "a".into(),
            token: "t".into()
        }
        .is_grantable());
        assert!(PurchaseUpdate::Restored {
            sku: "a".into(),
            token: "t".into()
        }
        .is_grantable());
        assert!(!PurchaseUpdate::Pending { sku: "a".into() }.is_grantable());
        assert!(!PurchaseUpdate::Cancelled { sku: "a".into() }.is_grantable());
        assert!(!PurchaseUpdate::Failed {
            sku: "a".into(),
            reason: "x".into()
        }
        .is_grantable());
    }

    #[test]
    fn noop_store_rejects_explicitly() {
        let mut store = NoopStore;
        assert!(store.skus().is_empty());
        assert_eq!(store.purchase("coins"), Err(StoreError::Unsupported));
        assert_eq!(store.restore(), Err(StoreError::Unsupported));
        assert!(store.poll().is_empty());
    }

    #[test]
    fn update_reports_sku() {
        let update = PurchaseUpdate::Pending {
            sku: "remove_ads".into(),
        };
        assert_eq!(update.sku(), "remove_ads");
    }
}
