//! r3e 资产工具库：asset3d 检查器报告投影 + 重定向引擎。
//!
//! 检查器报告在 `report`；重定向算法在 `retarget`，由 `asset3d-gui` 的“重定向”页签
//! 与无窗口调用共用同一套实现。

pub mod hair;
pub mod report;
pub mod retarget;
