//! material group1 的 layout entries 单一真源。
//! 主 layout 与变体 layout 共用；每变体只声明实际 binding，满足 16 采样器上限。

/// group1 的 binding 号上限（含）。扩展贴图槽从 14 连续排到这里。
///
/// 增加槽位时**必须同步** `shader_variants::EXT_SLOTS` —— 那边是 binding → WGSL
/// 变量名的映射，两边错位会让 bind group 建在 shader 没声明的号上。
pub(crate) const MAX_MATERIAL_BINDING: u32 = 30;

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

/// D2 可过滤浮点纹理。材质侧所有 2D 贴图（底图 / 数据图 / 扩展贴图）都是这一类：
/// 探针立方体是 `Rgba16Float`，同样是 `Float { filterable: true }`。
fn texture_entry(
    binding: u32,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

/// material group1 的 layout entries 单一真源。
/// 主 layout 传全部 binding；变体 layout 传 `material_bindings(key)` 的子集。
/// 每个变体只声明实际用到的纹理，满足 wgpu 的 16 sampled texture 上限。
pub(crate) fn material_layout_entries(bindings: &[u32]) -> Vec<wgpu::BindGroupLayoutEntry> {
    use wgpu::TextureViewDimension::{Cube, CubeArray, D2};

    let mut all: Vec<wgpu::BindGroupLayoutEntry> =
        Vec::with_capacity(MAX_MATERIAL_BINDING as usize + 9);
    // 0：材质 uniform。
    all.push(uniform_entry(0));
    // 1：底色。2 / 8：ClampToEdge 与 Repeat 两个采样器（S4-A 起平铺用后者）。
    all.push(texture_entry(1, D2));
    all.push(sampler_entry(2));
    // 3 / 4 / 5：法线 / 粗糙度 / AO 三张数据贴图（扩展二十一）。
    for binding in [3, 4, 5] {
        all.push(texture_entry(binding, D2));
    }
    // 6：HDR 探针立方体（无探针时绑 1×1 全黑兜底，靠 env_probe.x 决定是否采样）。
    all.push(texture_entry(6, Cube));
    // 7：自发光贴图（sRGB 颜色图，复用 2 号采样器）。
    all.push(texture_entry(7, D2));
    all.push(sampler_entry(8));
    // 9：局部探针 cube array（G4-P1）。
    all.push(texture_entry(9, CubeArray));
    // 10-13：4 张平面反射 RTT（G4-P3）。
    for binding in [10, 11, 12, 13] {
        all.push(texture_entry(binding, D2));
    }
    // 14-30：扩展贴图槽（KHR_materials_*），只在变体 layout 里按需出现。
    // 顺序必须与 `shader_variants::EXT_SLOTS` 一致。
    for binding in 14..=MAX_MATERIAL_BINDING {
        all.push(texture_entry(binding, D2));
    }
    // 31：逐贴图环绕模式的模式号 uniform；32-38：它的七个补充采样器（B5）。
    // 只在 WRAP_TEX 变体的 layout 里出现（`material_bindings` 按位放行）。
    all.push(uniform_entry(
        crate::shader_variants::VariantKey::WRAP_UNIFORM_BINDING,
    ));
    for binding in crate::shader_variants::wrap_sampler_bindings() {
        all.push(sampler_entry(binding));
    }

    all.retain(|e| bindings.contains(&e.binding));
    all
}
