//! neohuman 基础层：数学类型、坐标轴体系、错误类型。
//!
//! 设计原则：本层不放任何骨骼/网格/动画语义，只提供与 UE（`FTransform` /
//! `FVector` / `FQuat`）可逐字段对齐的基础类型，方便上层做「结构等价」映射。

pub mod axis;
pub mod error;
pub mod transform;

pub use axis::AxisSystem;
pub use error::{Error, Result};
pub use transform::Transform;

/// 骨骼索引类型。u16 足以覆盖单个人形骨架（UE 默认上限 65535 根）。
pub type BoneIndex = u16;

/// 每个顶点最大骨骼影响数。UE 默认 SkinWeightProfile 为 4，可选 8。
pub const MAX_INFLUENCES: usize = 4;

/// 用 `BoneIndex` 的空数组常量，避免上层反复写 `&[]` 的类型推断问题。
pub const NO_BONES: &[BoneIndex] = &[];
