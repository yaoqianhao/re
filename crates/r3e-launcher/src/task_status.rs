//! 启动器任务状态（从 `ui.rs` 拆出，便于 `ui.rs` 保持在 800 行门禁内）。

pub(crate) enum TaskStatus {
    Idle,
    Running(String),
    Success(String),
    Failed(String),
}

impl TaskStatus {
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Idle => "状态：空闲".to_owned(),
            Self::Running(message) => format!("状态：运行中 — {message}"),
            Self::Success(message) => format!("状态：成功 — {message}"),
            Self::Failed(message) => format!("状态：失败 — {message}"),
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self, Self::Running(_))
    }
}
