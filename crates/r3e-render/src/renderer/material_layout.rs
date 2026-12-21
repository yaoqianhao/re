//! material group1 的 layout entries 单一真源。
//! 主 layout 与变体 layout 共用；每变体只声明实际 binding，满足 16 采样器上限。

/// group1 的 binding 号上限（含）。扩展贴图槽从 14 连续排到这里。
///
/// 增加槽位时**必须同步** `shader_variants::EXT_SLOTS` —— 那边是 binding → WGSL
/// 变量名的映射，两边错位会让 bind group 建在 shader 没声明的号上。
pub(crate) const MAX_MATERIAL_BINDING: u32 = 30;

/// 主 layout 的 binding 集合 —— **必须与 `shader.wgsl` 实际声明的 `@group(1)` 一致**。
///
/// 不能用 `0..=N` 的连续区间：G4-P3 把 planar 4 张合成 1 张数组后，
/// binding 13 成了空洞（数组占 10，LUT 占 11、Lambertian 占 12，
/// transmission 仍是 14），连续区间会把不存在的 13 也声明进 layout，
/// 而 bind group 里没有对应条目 → 创建时校验失败。
///
/// 顺序无所谓（layout 不关心），但这里保持升序便于与 shader 对读。
pub(crate) fn main_material_bindings() -> Vec<u32> {
    let mut b: Vec<u32> = (0..=13).collect();
    // 13：环境 / IBL 专用采样器（ClampToEdge + LINEAR_MIPMAP_LINEAR，lod_max_clamp 不限）——
    // 与材质过滤类解耦，否则 glTF sampler 不带 mipmap 时 env mip 被钉在 LOD0。
    // 14：transmissionTexture（唯一在主文件里常驻声明的扩展贴图）。
    b.push(14);
    // 39：sheen 的 Charlie 预滤波环境立方体（binding 31..=38 已给环绕模式变体）。
    // 常驻且恒有兜底；主 layout 因此恰好用满 12 张 sampled texture 的基线预算。
    b.push(crate::shader_variants::SHEEN_ENV_BINDING);
    b
}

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
    use wgpu::TextureViewDimension::{Cube, CubeArray, D2Array, D2};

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
    // 10：平面反射 RTT —— **一张 4 层 `texture_2d_array`**（G4-P3 合并）。
    // 原来是 10-13 四个独立 `texture_2d`，吃掉 4 个常驻 sampled texture 名额，
    // 而实测所有 planar 场景只用到 1–2 张。合成数组后只占 1 个名额，
    // 腾出的名额给 IBL 的 BRDF LUT（12）与 Lambertian 立方体（13）。
    all.push(texture_entry(10, D2Array));
    // 11 / 12：IBL 的两张查找表（对齐 Khronos glTF-Sample-Renderer）。
    // 11 = Split-Sum BRDF LUT（`ibl_filtering.frag::LUT()` 的数值积分结果，
    //      u 轴 = NdotV、v 轴 = roughness，分量 = (A, B)）；
    // 12 = Lambertian 漫反射立方体（`cubeMapToLambertian()` 的余弦卷积结果，
    //      采样即得辐亮度，不再乘 π）。
    // 常驻但**恒有兜底**：无探针时是 1×1 中性图，`env_probe.x = 0` 保证不采样。
    all.push(texture_entry(11, D2));
    all.push(texture_entry(12, Cube));
    // 13：环境 / IBL 专用采样器（常驻，与 binding 2 的材质过滤类解耦）。
    all.push(sampler_entry(13));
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
    // 39：sheen 的 Charlie 预滤波环境立方体（mip 链，采样用 `s_env`）。
    // 放在扩展贴图槽与环绕模式槽之后，避免挤占 14..=30 的连续扩展位。
    all.push(texture_entry(
        crate::shader_variants::SHEEN_ENV_BINDING,
        Cube,
    ));

    all.retain(|e| bindings.contains(&e.binding));
    all
}
