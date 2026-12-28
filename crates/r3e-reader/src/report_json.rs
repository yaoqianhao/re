//! 稳定 JSON 输出（`schema = "r3e-reader/1"`）：键顺序由结构体字段声明固定。

use crate::model::Analysis;

/// 渲染缩进 JSON；同输入两次输出逐字节一致。
pub fn render_json(analysis: &Analysis) -> String {
    serde_json::to_string_pretty(analysis).unwrap_or_else(|err| {
        format!("{{\"schema\":\"r3e-reader/1\",\"error\":\"序列化失败: {err}\"}}")
    })
}
