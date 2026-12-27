//! 动作运动模板错误类型。

use std::fmt;

/// 模板解析 / 校验错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MotionSpecError {
    /// JSON 语法或结构错误（含未知键拒绝）。
    Json(String),
    /// `CharacterSpec` 几何非法。
    Character(String),
    /// 语义校验失败（字段名 + 原因列表）。
    Validation(Vec<String>),
}

impl fmt::Display for MotionSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MotionSpecError::Json(msg) => write!(f, "motion spec json: {msg}"),
            MotionSpecError::Character(msg) => write!(f, "motion spec character: {msg}"),
            MotionSpecError::Validation(list) => {
                write!(f, "motion spec validation: {}", list.join("; "))
            }
        }
    }
}

impl std::error::Error for MotionSpecError {}
