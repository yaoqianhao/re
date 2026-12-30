//! 可撤销命令与命令栈。
//!
//! 规则：UI 只发命令；一次拖拽合并成一条；失败的 `apply` 不得改变文档。

use crate::doc::AnimDocument;

/// 命令被拒绝的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("{0}")]
    Rejected(String),
}

/// 一次可撤销的编辑。
pub trait EditCommand {
    /// 命令名，用于 UI 显示与日志。
    fn label(&self) -> &'static str;
    /// 应用；失败时不允许留下半截修改。
    fn apply(&mut self, doc: &mut AnimDocument) -> Result<(), EditError>;
    /// 撤销到应用前的状态。
    fn undo(&mut self, doc: &mut AnimDocument);
}

/// 撤销/重做栈；默认上限 1000，超出丢最旧。
pub struct UndoStack {
    done: Vec<Box<dyn EditCommand>>,
    undone: Vec<Box<dyn EditCommand>>,
    limit: usize,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new(1000)
    }
}

impl UndoStack {
    /// 新建命令栈，`limit` 至少为 1。
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            done: Vec::new(),
            undone: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// 应用并入栈；成功后清空重做栈。
    pub fn push(
        &mut self,
        mut command: Box<dyn EditCommand>,
        doc: &mut AnimDocument,
    ) -> Result<(), EditError> {
        command.apply(doc)?;
        self.done.push(command);
        self.undone.clear();
        while self.done.len() > self.limit {
            self.done.remove(0);
        }
        Ok(())
    }

    /// 撤销一步，返回命令名。
    pub fn undo(&mut self, doc: &mut AnimDocument) -> Option<&'static str> {
        let mut command = self.done.pop()?;
        command.undo(doc);
        let label = command.label();
        self.undone.push(command);
        Some(label)
    }

    /// 重做一步，返回命令名。
    pub fn redo(&mut self, doc: &mut AnimDocument) -> Result<Option<&'static str>, EditError> {
        let Some(mut command) = self.undone.pop() else {
            return Ok(None);
        };
        let label = command.label();
        if let Err(err) = command.apply(doc) {
            self.undone.push(command);
            return Err(err);
        }
        self.done.push(command);
        Ok(Some(label))
    }

    /// 还能撤销几步。
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.done.len()
    }

    /// 还能重做几步。
    #[must_use]
    pub fn redo_len(&self) -> usize {
        self.undone.len()
    }

    /// 清空两端（打开新工程时用）。
    pub fn clear(&mut self) {
        self.done.clear();
        self.undone.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{EditCommand, EditError, UndoStack};
    use crate::doc::{AnimDocument, SourceRef};

    struct SetFps(u32, u32);

    impl EditCommand for SetFps {
        fn label(&self) -> &'static str {
            "set-fps"
        }

        fn apply(&mut self, doc: &mut AnimDocument) -> Result<(), EditError> {
            self.1 = doc.fps;
            doc.fps = self.0;
            Ok(())
        }

        fn undo(&mut self, doc: &mut AnimDocument) {
            doc.fps = self.1;
        }
    }

    fn doc() -> AnimDocument {
        AnimDocument::new(SourceRef {
            path: "a.glb".to_string(),
            sha256: String::new(),
            container: "glb".to_string(),
        })
    }

    #[test]
    fn apply_undo_redo_roundtrip() {
        let mut doc = doc();
        let mut stack = UndoStack::new(16);
        stack.push(Box::new(SetFps(60, 0)), &mut doc).expect("push");
        assert_eq!(doc.fps, 60);
        assert_eq!(stack.undo(&mut doc), Some("set-fps"));
        assert_eq!(doc.fps, 30);
        assert_eq!(stack.redo(&mut doc).expect("redo"), Some("set-fps"));
        assert_eq!(doc.fps, 60);
    }

    #[test]
    fn push_clears_redo_and_respects_limit() {
        let mut doc = doc();
        let mut stack = UndoStack::new(2);
        for fps in [40, 50, 60] {
            stack
                .push(Box::new(SetFps(fps, 0)), &mut doc)
                .expect("push");
        }
        assert_eq!(stack.undo_len(), 2);
        assert_eq!(stack.redo_len(), 0);
    }
}
