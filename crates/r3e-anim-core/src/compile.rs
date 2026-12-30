//! 导出选项（编译实现在 `anim-asset::compile`，因为 `AirDoc` 类型来自
//! `asset3d-core`，`anim-core` 保持不依赖资产格式）。

/// 导出选项。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompileOptions {
    /// 烘焙采样率；0 表示只导出可直通曲线，遇到不可直通就报错。
    pub bake_fps: f32,
    /// 抽帧容差；0 表示不简化。
    pub simplify_tolerance: f32,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            bake_fps: 30.0,
            simplify_tolerance: 0.0,
        }
    }
}
