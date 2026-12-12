//! glTF 扩展贴图 shader 变体生成。
//!
//! # 为什么不改 shader.wgsl 主文件
//!
//! `shader.wgsl` 被 30 个契约测试用 `include_str!` 读取并做字符串断言，
//! 直接往里塞 4 类扩展贴图的常驻声明会：
//!   1. 让 FRAGMENT stage 的 sampled texture 从 16（WebGPU 基线满额）涨到 20，
//!      wgpu 校验失败（`backend.rs` 的 `Limits::default()` 零迁移契约）；
//!   2. 让 30 个契约测试的字符串断言大面积失配。
//!
//! 因此这里按 Khronos `shader_cache.js` 的思路做**变体**：以主文件为模板，
//! 运行时按材质的 17-bit VariantKey 裁剪声明与采样片段，生成只声明实际
//! 用到的贴图的 WGSL 源码。主文件文本完全不动，契约测试零失配。
//!
//! # 掩码位
//!
//! `VariantKey` 的 17 bit = 扩展 12 + 基础贴图 4 + planar 1；
//! 扩展 12 位与 `MaterialUniform::ext_map_flags{,2,3}` 的 12 个分量一一对应。
//!
//! # 通道语义（与 Khronos 官方 `material_info.glsl` 逐字对齐）
//!
//! - transmission：`.r` 乘 transmission strength（既有实现）
//! - thickness：`.g` 乘 thickness factor
//! - clearcoat：`.r` 乘 clearcoat factor；clearcoatRoughness：`.g` 乘清漆粗糙度
//! - clearcoatNormal：切线空间法线，只扰动清漆层（不碰底材法线）
//! - anisotropy：`.xy` 给方向（×2−1 后经 anisotropyRotation 旋转），`.z` 乘强度
//! - specular：`.a` 乘 specularFactor；specularColor：`.rgb` 乘 specularColorFactor
//! - sheenColor：`.rgb`；sheenRoughness：`.a`
//! - iridescence：`.r` 乘 iridescenceFactor；iridescenceThickness：`.g` 作
//!   `mix(最小, 最大, g)` 的插值参数
//!
//! # 当前状态
//!
//! 扩展贴图的声明裁剪与采样注入已经覆盖 transmission / thickness / anisotropy /
//! clearcoat（三张图）/ specular / sheen / iridescence 共七类扩展的 12 个贴图槽。
//! 采样器预算：group1 的 texture binding 必须 ≤12（group3 固定占 4，总上限 16）。
//! 常驻 3（base_color / env_cube / cube_array）+ 基础贴图 ≤4 + planar ≤4 + 扩展 ≤12
//! 理论上会超，由 [`VariantKey::new`] 按优先级收敛。

// 分步实施中间态：见模块文档末尾说明，接入生产代码后移除。
use std::fmt;

/// 一个变体的完整 key：决定哪些纹理 binding 出现在该变体的 shader + layout 中。
///
/// 位布局（19 bit）：
/// - bit 0..13：扩展贴图，顺序与 `MaterialUniform::ext_map_flags{,2,3,4}` 一致
///   （transmission / thickness / anisotropy / clearcoat / specular /
///   specularColor / sheenColor / sheenRoughness / iridescence / iridescenceThickness /
///   clearcoatRoughness / clearcoatNormal / diffuseTransmission /
///   diffuseTransmissionColor）
/// - bit 14..17：基础贴图 normal / roughness / occlusion / emissive
/// - bit 18：planar 反射（4 张 RTT 作为一个整体开关）
///
/// 为什么基础贴图也进 key：wgpu 的 `max_sampled_textures_per_shader_stage=16`
/// 按 bind group layout 的 texture binding 数计（`wgpu-core binding_model.rs`），
/// 不是 shader 实际采样数。挂满扩展时若基础贴图常驻会超限，
/// 必须按材质实际挂载裁剪 layout。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct VariantKey(u32);

impl VariantKey {
    // 扩展贴图位（bit 0..11），与 `MaterialUniform::ext_map_flags{,2,3}` 逐位对应。
    pub(crate) const TRANSMISSION: u32 = 1 << 0;
    pub(crate) const THICKNESS: u32 = 1 << 1;
    pub(crate) const ANISOTROPY: u32 = 1 << 2;
    pub(crate) const CLEARCOAT: u32 = 1 << 3;
    pub(crate) const SPECULAR: u32 = 1 << 4;
    pub(crate) const SPECULAR_COLOR: u32 = 1 << 5;
    pub(crate) const SHEEN_COLOR: u32 = 1 << 6;
    pub(crate) const SHEEN_ROUGHNESS: u32 = 1 << 7;
    pub(crate) const IRIDESCENCE: u32 = 1 << 8;
    pub(crate) const IRIDESCENCE_THICKNESS: u32 = 1 << 9;
    pub(crate) const CLEARCOAT_ROUGHNESS: u32 = 1 << 10;
    pub(crate) const CLEARCOAT_NORMAL: u32 = 1 << 11;
    /// B1：`diffuseTransmissionTexture`（`.a` 乘因子）。
    pub(crate) const DIFFUSE_TRANSMISSION: u32 = 1 << 12;
    /// B1：`diffuseTransmissionColorTexture`（`.rgb` 乘颜色因子）。
    pub(crate) const DIFFUSE_TRANSMISSION_COLOR: u32 = 1 << 13;

    /// B2：`retroreflectionTexture`（`.r` 乘回反射强度）。
    pub(crate) const RETROREFLECTION: u32 = 1 << 14;

    /// B1：**漫透射的 fs 算法位**，与上面两位的「贴图槽」语义不同。
    ///
    /// 上两位回答「有没有挂这张图」，这一位回答「这个变体要不要漫透射算法」，
    /// 由材质的 `diffuseTransmissionFactor > 0` 决定 —— 因子可以不带任何贴图，
    /// 那时也必须注入三段算法，否则扩展形同未接入。
    ///
    /// 它**不占 sampler 预算**、不进 [`EXT_SLOTS`]、也不进 `DEGRADE_ORDER`：
    /// 没有可降级的槽位，降级它等于悄悄关掉功能。放在 `EXT_MASK` 之外
    /// （bit 19），因此 `material_bindings` / 声明裁剪都不受影响。
    pub(crate) const DIFFUSE_TRANSMISSION_FS: u32 = 1 << 20;

    /// B2：**回反射的 fs 算法位**，同样不占采样器预算、不进 `DEGRADE_ORDER`。
    /// 由材质的 `retroreflectionFactor > 0` 决定 —— 因子可以不带贴图。
    pub(crate) const RETROREFLECTION_FS: u32 = 1 << 21;

    /// 扩展贴图位的掩码（bit 0..14）。
    pub(crate) const EXT_MASK: u32 = 0x7fff;

    // 基础贴图位（bit 15..18）
    pub(crate) const NORMAL_MAP: u32 = 1 << 15;
    pub(crate) const ROUGHNESS_MAP: u32 = 1 << 16;
    pub(crate) const OCCLUSION_MAP: u32 = 1 << 17;
    pub(crate) const EMISSIVE_MAP: u32 = 1 << 18;

    // planar 反射（bit 19，4 张 RTT 整体）
    pub(crate) const PLANAR: u32 = 1 << 19;

    /// 全部位的掩码（22 bit）。只在测试里用来构造「全开」key，生产路径不需要。
    #[cfg(test)]
    pub(crate) const ALL_BITS: u32 = 0x3fffff;

    // 注：t_env_cube / t_env_cube_array 在 shader 里由 probe_meta.x 互斥选择，
    // 但两者都常驻声明。理论上可各裁一份腾 1 槽，但裁剪需同步改 probe_specular
    // 的分支条件（易引入微妙 bug），暂不纳入变体 key。

    /// 从材质的扩展 flags（15 分量）+ 基础贴图 flags + planar 开关构造。
    pub(crate) fn new(ext_flags: [f32; 15], base_maps: BaseMapFlags, planar: bool) -> Self {
        let mut bits = 0u32;
        for (i, flag) in ext_flags.iter().enumerate() {
            if *flag > 0.5 {
                bits |= 1 << i;
            }
        }
        if base_maps.normal {
            bits |= Self::NORMAL_MAP;
        }
        if base_maps.roughness {
            bits |= Self::ROUGHNESS_MAP;
        }
        if base_maps.occlusion {
            bits |= Self::OCCLUSION_MAP;
        }
        if base_maps.emissive {
            bits |= Self::EMISSIVE_MAP;
        }
        if planar {
            bits |= Self::PLANAR;
        }

        // 采样器预算收敛：group3 固定占 4，group1 必须 ≤12。
        //
        // 降级顺序：先关 planar（4 张 RTT 是一个整体、优先级最低的增强），
        // 再按「对观感影响从小到大」逐位关扩展贴图。真实资产里一个材质最多挂
        // 2 张扩展贴图（全量 126 个带扩展贴图的材质实测），所以这条路径实际上
        // 只会被手工构造的极端组合触发 —— 仍然要保证它能建出合法 layout。
        let mut key = Self(bits);
        for drop_bit in Self::DEGRADE_ORDER {
            if sampled_texture_count(key) <= SAMPLED_TEXTURE_BUDGET {
                break;
            }
            if key.has(drop_bit) {
                key = Self(key.0 & !drop_bit);
                if drop_bit != Self::PLANAR {
                    log::warn!(
                        "材质扩展贴图超出采样器预算，已忽略 {drop_bit:#06x} 对应的贴图槽 \
                         （group1 最多 {SAMPLED_TEXTURE_BUDGET} 张纹理）"
                    );
                }
            }
        }
        debug_assert!(
            sampled_texture_count(key) <= SAMPLED_TEXTURE_BUDGET,
            "收敛后仍超限: {key:?}"
        );
        key
    }

    /// 超预算时的降级顺序（越靠前越先被放弃）。
    const DEGRADE_ORDER: [u32; 16] = [
        Self::PLANAR,
        Self::IRIDESCENCE_THICKNESS,
        Self::CLEARCOAT_NORMAL,
        Self::SHEEN_ROUGHNESS,
        Self::SPECULAR_COLOR,
        Self::IRIDESCENCE,
        Self::SHEEN_COLOR,
        Self::CLEARCOAT_ROUGHNESS,
        Self::SPECULAR,
        Self::ANISOTROPY,
        Self::CLEARCOAT,
        // 回反射：整类材质只有 1 个模型用，且丢掉只是「少了逆光发亮」，
        // 不比 clearcoat 更致命。放在漫透射之前 —— 漫透射是「半透窗帘/灯罩」
        // 那种类别级的观感，丢了整块形状都不对。
        Self::RETROREFLECTION,
        // 漫透射的两张图：先丢颜色（退化为白色透射，形状还在），
        // 再丢强度图（因子退回标量）。两者都晚于 clearcoat 才丢 ——
        // 它们是「材质类别级」的观感（半透的窗帘/灯罩），不是锦上添花。
        Self::DIFFUSE_TRANSMISSION_COLOR,
        Self::DIFFUSE_TRANSMISSION,
        Self::OCCLUSION_MAP,
        Self::EMISSIVE_MAP,
    ];

    /// 追加「要漫透射算法」这一位。
    ///
    /// 放在 [`VariantKey::new`] **之后**加，而不是塞进它的参数表：这一位不参与
    /// 采样器预算收敛（没有 binding），先收敛再加与「先加再收敛」等价，
    /// 而后者会改动 `new` 的签名与全部既有调用点。
    pub(crate) fn with_diffuse_transmission_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::DIFFUSE_TRANSMISSION_FS)
        } else {
            self
        }
    }

    /// 追加「要回反射算法」这一位（与 [`Self::with_diffuse_transmission_fs`] 同理：
    /// 不占采样器预算，故在预算收敛之后加）。
    pub(crate) fn with_retroreflection_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::RETROREFLECTION_FS)
        } else {
            self
        }
    }

    pub(crate) fn bits(self) -> u32 {
        self.0
    }
    pub(crate) fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }

    /// 是否需要变体路径。
    ///
    /// transmission（bit 0）是既有功能，已在基线 16 配额内、走主 pipeline，
    /// 不触发变体——否则 depth-prepass/shadow 等通道的主 layout 会与变体
    /// bind group 的 binding 集合冲突（实测 L1 失败）。
    /// 其余扩展贴图（bit 1..11）才走变体。
    pub(crate) fn needs_variant(self) -> bool {
        self.0 & (Self::EXT_MASK & !Self::TRANSMISSION) != 0
            || self.has(Self::DIFFUSE_TRANSMISSION_FS)
            || self.has(Self::RETROREFLECTION_FS)
    }
}

impl fmt::Debug for VariantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VariantKey({:022b})", self.0)
    }
}

/// 基础贴图挂载标志（与 `PbrMapFlags` 的对应字段对齐）。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BaseMapFlags {
    pub(crate) normal: bool,
    pub(crate) roughness: bool,
    pub(crate) occlusion: bool,
    pub(crate) emissive: bool,
}

/// 主 shader 模板（保持 include_str! 不变，保护契约测试）。
const BASE_SHADER: &str = include_str!("shader.wgsl");

/// 按完整变体 key 生成 WGSL 源码。
///
/// 与 [`generate`] 的区别：这里同时裁剪**常驻贴图**（normal/roughness/occlusion/
/// emissive/planar）与扩展贴图，使最终 layout 的 sampled texture 数 ≤16。
/// binding 编号保持不变（wgpu 允许 layout 的 binding 号有空洞）。
pub(crate) fn generate_variant(key: VariantKey) -> String {
    let mut src = BASE_SHADER.to_string();

    // 1. 删除所有未启用的纹理声明（连带 @group/@binding 属性行）。
    src = remove_declarations_for_key(&src, key);

    // 2. 中性化所有被删纹理的采样调用（替换为同类型常量）。
    src = neutralize_sampling_for_key(&src, key);

    // 3. 为三类新扩展贴图注入采样（transmission 已存在于主文件）。
    src = inject_ext_sampling(&src, key);

    // 4. 漫透射的三段算法：整段只在「因子 > 0」的变体里出现，
    //    主文件一行都没有（零迁移的**唯一**可靠做法，见 §模块文档）。
    src = inject_diffuse_transmission(&src, key);

    // 5. 回反射：把镜面 IBL 的采样方向从 `reflect(-v,n)` 换成视线侧。
    //    与第 4 步同理，只在「因子 > 0」的变体里出现。
    src = inject_retroreflection(&src, key);

    src
}

/// 把 `KHR_materials_retroreflection` 的 IBL 替换注入变体源码。
///
/// 参考实现（`pbr.frag:423-443`）只动**镜面 IBL**，不动直接光：
///
/// ```glsl
/// vec3 v_retro = normalize(reflect(-v, n));            // = 本仓的 reflect_dir
/// vec3 f_specular_retro = getIBLRadianceGGX(n, v_retro, perceptualRoughness);
/// f_metal_brdf_ibl = mix(f_metal_brdf_ibl, f_metal_brdf_retro, factor);
/// f_dielectric_brdf_ibl = mix(f_dielectric_brdf_ibl, f_dielectric_brdf_retro, factor);
/// ```
///
/// `getIBLRadianceGGX(n, v_retro, ·)` 内部再取 `reflect(-v_retro, n)`，两次反射
/// 正好抵消回 `v` —— 也就是「沿视线方向采环境」，物理语义是光沿原路返回。
/// 本仓的等价写法：把插值方向换成 `mix(v, n, r²)`（粗糙度拉向法线的做法与
/// 正面一致），再用同一个 split-sum 系数 `ab`（`v → v_retro` 下 n·v 不变，
/// 这是参考实现注释里点明的前提）。
fn inject_retroreflection(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::RETROREFLECTION_FS) {
        return src.to_string();
    }
    let mut s = src.to_string();
    s = s.replace(
        "        var specular_ibl = env_specular * (f0 * ab.x + ab.y);",
        "        var specular_ibl = env_specular * (f0 * ab.x + ab.y);\n        \
         // KHR_materials_retroreflection：光沿原路返回，等效于「沿视线采环境」。\n        \
         // 只换采样方向、复用同一个 split-sum 系数 —— `v → v_retro` 下 n·v 不变。\n        \
         if rr_mix > 0.0 {\n            \
         let retro_dir = mix(v, n, roughness * roughness);\n            \
         let retro_spec = env_radiance(retro_dir, roughness) * (f0 * ab.x + ab.y);\n            \
         specular_ibl = mix(specular_ibl, retro_spec, rr_mix);\n        \
         }",
    );
    s
}

/// 把 `KHR_materials_diffuse_transmission` 的三段算法注入变体源码。
///
/// 三处落点与 `glTF-Sample-Renderer` 一一对应：
///
/// 1. `pbr.frag:522-535` 正面让位 —— `l_diffuse ×= (1 - factor)`；
/// 2. `pbr.frag:369-377` IBL —— `mix(irr(n)·albedo, irr(-n)·colorFactor, factor)`；
/// 3. `pbr.frag:522-535` 直接光的背面 BtDF，再按 `pbr.frag:637-644` 与
///    镜面透射互斥（同挂时镜面优先，漫透射乘 `1 - transmissionFactor`）。
///
/// 为什么不在主文件里写成 `if dt_factor > 0.0`：fs 里多出一段算术，驱动的
/// 指令重排会让**不含该扩展**的资产也出现 1 LSB 差（实测 2/921600 像素），
/// 破坏「默认像素零迁移」。变体路径下主文件逐字节不动，这个保证由构造成立。
fn inject_diffuse_transmission(src: &str, key: VariantKey) -> String {
    if !key.has(VariantKey::DIFFUSE_TRANSMISSION_FS) {
        return src.to_string();
    }
    let mut s = src.to_string();
    // 1) 正面漫反射让位。放在 sheen 累加之前 —— sheen 是独立的叶，不该被透射吃掉。
    s = s.replace(
        "    var diffuse = kd * albedo / PI;\n",
        "    var diffuse = kd * albedo / PI;\n    \
         // 正面漫反射按 (1 - factor) 让出一部分能量给背面（`pbr.frag:523`）。\n    \
         diffuse = diffuse * (1.0 - clamp(dt_factor, 0.0, 1.0));\n",
    );
    // 2) IBL：正面辐照换成背面辐照，再按 factor 混合。
    //    背面辐照是解析 SH（`env_irradiance`），没有额外采样。
    s = s.replace(
        "        let diffuse_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;\n",
        "        // 参考实现取 `getDiffuseLight(-n) * colorFactor`，本仓的漫反射项比它\n        \
         // 多乘 `(1 - metallic) / PI`（能量归一），透射项按同一形式写才同量纲。\n        \
         let front_ibl = albedo * (1.0 - metallic) * irradiance * diffuse_shape / PI;\n        \
         let dt_ibl = dt_color * (1.0 - metallic) * env_irradiance(-n) * diffuse_shape / PI;\n        \
         let diffuse_ibl = mix(front_ibl, dt_ibl, clamp(dt_factor, 0.0, 1.0));\n",
    );
    // 3) 直接光的背面 BtDF。`-n` 就是「光穿过表面」的方向，写成 `n` 会
    //    变成和正面漫反射同向，物理上等于什么都没做。
    s = s.replace(
        "    let lit = (diffuse + specular) * radiance * ndl * shadow\n",
        "    // 光从背面来时（`dot(n, l) < 0`）主漫反射已经是 0，只能靠 BtDF 透过来。\n    \
         var dt_btdf = vec3<f32>(0.0);\n    \
         if dt_factor > 0.0 {\n        \
         let back_ndl = clamp(dot(-n, l), 0.0, 1.0);\n        \
         // 参考实现：`lightIntensity * diffuseNdotL * BRDF_lambertian(colorFactor)`。\n        \
         // 阴影项参考实现没有（它没有阴影系统），本仓统一让直接光受影。\n        \
         let btdf = kd * dt_color / PI * radiance * back_ndl * shadow;\n        \
         // 镜面透射优先：两者同挂时漫透射乘 (1 - transmissionFactor)。\n        \
         let dt_scale = clamp(dt_factor, 0.0, 1.0) * (1.0 - transmission_strength);\n        \
         // 透射光从正面射出，受**正面透射率**约束而不是反射菲涅尔\n        \
         // （`pbr.frag:630-635`）：正对背光时反射菲涅尔趋近 1，会把透射抹成 0。\n        \
         let transmittance = vec3<f32>(1.0) - fresnel_schlick(ndv, dielectric_f0);\n        \
         dt_btdf = btdf * dt_scale * transmittance;\n    \
         }\n\n    \
         let lit = (diffuse + specular) * radiance * ndl * shadow + dt_btdf\n",
    );
    s
}

/// group1 可用的 sampled texture 上限。
///
/// 总计 16（`max_sampled_textures_per_shader_stage`），group3 固定占 4
/// （scene_color / backface_depth / shadow_map / local_shadow_map）。
pub(crate) const SAMPLED_TEXTURE_BUDGET: usize = 12;

/// 扩展贴图位 → material group1 binding 号 → WGSL 变量名 → 采样通道说明。
///
/// 这是 layout、bind group 过滤与声明注入的**单一真源**。
/// 顺序必须与 `MaterialUniform::ext_map_flags{,2,3}` 的 12 个分量一致。
const EXT_SLOTS: &[(u32, u32, &str)] = &[
    (VariantKey::TRANSMISSION, 14, "t_ext_transmission"),
    (VariantKey::THICKNESS, 15, "t_ext_thickness"),
    (VariantKey::ANISOTROPY, 16, "t_ext_anisotropy"),
    (VariantKey::CLEARCOAT, 17, "t_ext_clearcoat"),
    (VariantKey::SPECULAR, 18, "t_ext_specular"),
    (VariantKey::SPECULAR_COLOR, 19, "t_ext_specular_color"),
    (VariantKey::SHEEN_COLOR, 20, "t_ext_sheen_color"),
    (VariantKey::SHEEN_ROUGHNESS, 21, "t_ext_sheen_roughness"),
    (VariantKey::IRIDESCENCE, 22, "t_ext_iridescence"),
    (
        VariantKey::IRIDESCENCE_THICKNESS,
        23,
        "t_ext_iridescence_thickness",
    ),
    (
        VariantKey::CLEARCOAT_ROUGHNESS,
        24,
        "t_ext_clearcoat_roughness",
    ),
    (VariantKey::CLEARCOAT_NORMAL, 25, "t_ext_clearcoat_normal"),
    (
        VariantKey::DIFFUSE_TRANSMISSION,
        26,
        "t_ext_diffuse_transmission",
    ),
    (
        VariantKey::DIFFUSE_TRANSMISSION_COLOR,
        27,
        "t_ext_diffuse_transmission_color",
    ),
    (VariantKey::RETROREFLECTION, 28, "t_ext_retroreflection"),
];

/// 变体应保留的 material group1 binding 号（升序）。
///
/// 始终保留：0(uniform), 1(base_color), 2(sampler), 6(env_cube), 8(uv sampler), 9(cube_array)。
/// 按需保留：3(normal), 4(roughness), 5(occlusion), 7(emissive),
///           10-13(planar 整体), 14-28(扩展贴图，见 [`EXT_SLOTS`])。
///
/// 这是 layout 与 bind group 构造的**单一真源**：两者都按此列表过滤，保证一致。
pub(crate) fn material_bindings(key: VariantKey) -> Vec<u32> {
    let mut b = vec![0, 1, 2, 6, 8, 9]; // 常驻
    if key.has(VariantKey::NORMAL_MAP) {
        b.push(3);
    }
    if key.has(VariantKey::ROUGHNESS_MAP) {
        b.push(4);
    }
    if key.has(VariantKey::OCCLUSION_MAP) {
        b.push(5);
    }
    if key.has(VariantKey::EMISSIVE_MAP) {
        b.push(7);
    }
    if key.has(VariantKey::PLANAR) {
        b.extend([10, 11, 12, 13]);
    }
    for (bit, binding, _) in EXT_SLOTS {
        if key.has(*bit) {
            b.push(*binding);
        }
    }
    b.sort_unstable();
    b
}

/// 变体的 group1 sampled texture 数（= 保留 binding 中纹理类型的个数）。
/// 采样器(2,8)与 uniform(0)不算。用于校验 ≤12（group3 固定占 4，总上限 16）。
pub(crate) fn sampled_texture_count(key: VariantKey) -> usize {
    let b = material_bindings(key);
    // 采样器 binding 2、8；uniform 0；其余都是纹理。
    b.iter().filter(|&&x| x != 0 && x != 2 && x != 8).count()
}

/// 纹理声明 → 控制它的 VariantKey 位。
const TEXTURE_DECLS: &[(&str, u32)] = &[
    ("t_normal_map", VariantKey::NORMAL_MAP),
    ("t_roughness_map", VariantKey::ROUGHNESS_MAP),
    ("t_occlusion_map", VariantKey::OCCLUSION_MAP),
    ("t_emissive_map", VariantKey::EMISSIVE_MAP),
    ("t_ext_transmission", VariantKey::TRANSMISSION),
    ("t_ext_thickness", VariantKey::THICKNESS),
    ("t_ext_anisotropy", VariantKey::ANISOTROPY),
    ("t_ext_clearcoat", VariantKey::CLEARCOAT),
    ("t_ext_specular", VariantKey::SPECULAR),
    ("t_ext_specular_color", VariantKey::SPECULAR_COLOR),
    ("t_ext_sheen_color", VariantKey::SHEEN_COLOR),
    ("t_ext_sheen_roughness", VariantKey::SHEEN_ROUGHNESS),
    ("t_ext_iridescence", VariantKey::IRIDESCENCE),
    (
        "t_ext_iridescence_thickness",
        VariantKey::IRIDESCENCE_THICKNESS,
    ),
    ("t_ext_clearcoat_roughness", VariantKey::CLEARCOAT_ROUGHNESS),
    ("t_ext_clearcoat_normal", VariantKey::CLEARCOAT_NORMAL),
];

fn remove_declarations_for_key(src: &str, key: VariantKey) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    for line in lines {
        let should_remove = TEXTURE_DECLS
            .iter()
            .any(|(name, bit)| !key.has(*bit) && line.contains(&format!("var {name}:")))
            || (line.contains("var t_planar_") && !key.has(VariantKey::PLANAR));
        if should_remove {
            while out
                .last()
                .map(|l| {
                    let t = l.trim_start();
                    t.starts_with("@group") || t.starts_with("@binding")
                })
                .unwrap_or(false)
            {
                out.pop();
            }
        } else {
            out.push(line);
        }
    }
    out.join("\n")
}

/// 中性化被删纹理的采样调用。每个纹理的采样表达式形态不同，逐一匹配。
fn neutralize_sampling_for_key(src: &str, key: VariantKey) -> String {
    let mut s = src.to_string();
    // normal：视差高度采样（.a → 0.5）与法线采样（vec3 → 中性法线 0,0,1 经 *2-1）。
    if !key.has(VariantKey::NORMAL_MAP) {
        s = s.replace("textureSample(t_normal_map, s_uv, uv_tiled).a", "0.5");
        s = s.replace(
            "textureSample(t_normal_map, s_uv, uv_nm).xyz * 2.0 - 1.0",
            "vec3<f32>(0.0, 0.0, 1.0)",
        );
    }
    // roughness：packed 采样（vec4 → 中性 (1,1,1,1)，乘后不变）。
    if !key.has(VariantKey::ROUGHNESS_MAP) {
        s = s.replace(
            "textureSample(t_roughness_map, s_uv, uv_mr)",
            "vec4<f32>(1.0)",
        );
    }
    // occlusion：.r → 1.0（不衰减）。
    if !key.has(VariantKey::OCCLUSION_MAP) {
        s = s.replace("textureSample(t_occlusion_map, s_uv, uv_ao).r", "1.0");
    }
    // emissive：etex vec4 → 全 0（不发光）。
    if !key.has(VariantKey::EMISSIVE_MAP) {
        s = s.replace(
            "textureSample(t_emissive_map, s_uv, uv_em)",
            "vec4<f32>(0.0)",
        );
    }
    // planar：4 个 switch case 的采样 → vec3(0)。
    if !key.has(VariantKey::PLANAR) {
        for i in 0..4 {
            s = s.replace(
                &format!("textureSampleLevel(t_planar_{i}, s_base_color, uv, 0.0).rgb"),
                "vec3<f32>(0.0)",
            );
        }
    }
    // transmission：既有采样 → 1.0（不调制）。
    if !key.has(VariantKey::TRANSMISSION) {
        s = s.replace(
            "ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, uv_trans)",
            "1.0",
        );
    }
    s
}

/// 为扩展贴图注入声明与采样片段（在主文件对应 factor 计算处）。
///
/// 主文件只声明了 `t_ext_transmission`（binding 14），其余十一个槽位的声明
/// 全部在这里按 key 追加，片段也只在变体源码里插入，不污染契约测试。
///
/// 采样坐标一律走 `slot_uv(in.uv, UV_SLOT_*)`：`KHR_texture_transform` 对扩展贴图
/// 同样生效（例如 `IridescenceMetallicSpheres` 的虹彩图带 scale 2 的变换）。
/// 槽位恒等时 `slot_uv` 直通返回入参，与改造前逐位相同。
fn inject_ext_sampling(src: &str, key: VariantKey) -> String {
    let mut s = src.to_string();

    // 1) 声明注入。transmission 已由主文件声明，跳过。
    let mut new_decls = String::new();
    for (bit, binding, name) in EXT_SLOTS {
        if *bit == VariantKey::TRANSMISSION || !key.has(*bit) {
            continue;
        }
        new_decls.push_str(&format!(
            "@group(1) @binding({binding})\nvar {name}: texture_2d<f32>;\n"
        ));
    }
    if !new_decls.is_empty() {
        // 插到 group(1) 最后一条声明之后、group(2) 第一条声明之前。
        let anchor = "@group(2) @binding(0)";
        s = s.replacen(anchor, &format!("{new_decls}\n{anchor}"), 1);
    }

    // 2) 采样注入。每类扩展替换它自己那段 factor 计算。
    //
    // clearcoat：`.r` 乘 clearcoat factor。
    if key.has(VariantKey::CLEARCOAT) {
        s = s.replace(
            "specular = specular + vec3<f32>(cc * u_material.pbr_extras.x);",
            "let cc_tex = textureSample(t_ext_clearcoat, s_base_color, \
             slot_uv(in.uv, UV_SLOT_CLEARCOAT)).r;\n        \
             specular = specular + vec3<f32>(cc * u_material.pbr_extras.x * cc_tex);",
        );
    }
    // anisotropy：`.xy` 给方向、`.z` 给强度。
    //
    // 规范（KHR_materials_anisotropy）：贴图的 RG 是切线空间里的方向向量
    // （×2−1 还原到 [-1,1]），再被 `anisotropyRotation` 旋转；B 通道乘强度。
    // 方向退化为零向量时回退到「纯旋转」那一支，避免 normalize(0) 出 NaN。
    if key.has(VariantKey::ANISOTROPY) {
        let dir = concat!(
            "let aniso_tex = textureSample(t_ext_anisotropy, s_base_color, ",
            "slot_uv(in.uv, UV_SLOT_ANISOTROPY));\n        ",
            "let aniso_raw = aniso_tex.rg * 2.0 - vec2<f32>(1.0, 1.0);\n        ",
            "let aniso_d = select(aniso_raw, vec2<f32>(1.0, 0.0), ",
            "length(aniso_raw) < 1e-4);\n        ",
            "let aniso_dir = vec2<f32>(",
            "cos(ang) * aniso_d.x - sin(ang) * aniso_d.y, ",
            "sin(ang) * aniso_d.x + cos(ang) * aniso_d.y);"
        );
        s = s.replace("let aniso_dir = vec2<f32>(cos(ang), sin(ang));", dir);
        s = s.replace(
            "let aniso = clamp(u_material.pbr_extras.z, 0.0, 1.0);",
            "let aniso = clamp(u_material.pbr_extras.z * aniso_tex.b, 0.0, 1.0);",
        );
    }
    // thickness：`.g` 乘 thickness factor。
    if key.has(VariantKey::THICKNESS) {
        s = s.replace(
            "let material_thickness = clamp(u_material.pbr_extras3.x, 0.0, 1e4);",
            "let thickness_tex = textureSample(t_ext_thickness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_THICKNESS)).g;\n            \
             let material_thickness = clamp(u_material.pbr_extras3.x * thickness_tex, 0.0, 1e4);",
        );
    }
    // specular：`.a` 乘 specularFactor；specularColor：`.rgb` 乘 specularColorFactor。
    // 两张图各自独立，一个材质可能只挂其中一张。
    if key.has(VariantKey::SPECULAR) {
        s = s.replace(
            "let spec_factor = u_material.pbr_extras5.x;",
            "let spec_factor = u_material.pbr_extras5.x * \
             textureSample(t_ext_specular, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SPECULAR)).a;",
        );
    }
    if key.has(VariantKey::SPECULAR_COLOR) {
        s = s.replace(
            "let spec_color = clamp(u_material.pbr_extras5.yzw, vec3<f32>(0.0), vec3<f32>(1.0));",
            "let spec_color = clamp(u_material.pbr_extras5.yzw * \
             textureSample(t_ext_specular_color, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SPECULAR_COLOR)).rgb, \
             vec3<f32>(0.0), vec3<f32>(1.0));",
        );
    }
    // B2 回反射：`.r` 乘强度（`material_info.glsl:351` 写的是 `texture(...).r`，
    // 与漫透射强度图的 `.a` 不是同一个通道）。
    if key.has(VariantKey::RETROREFLECTION) {
        s = s.replace(
            "let rr_mix = u_material.pbr_extras7.y;",
            "let rr_tex = textureSample(t_ext_retroreflection, s_base_color, \
             slot_uv(in.uv, UV_SLOT_RETROREFLECTION)).r;\n    \
             let rr_mix = clamp(u_material.pbr_extras7.y * rr_tex, 0.0, 1.0);",
        );
    }
    // sheen：颜色 `.rgb` 调制 sheen 颜色，粗糙度 `.a` 调制 sheen roughness。
    if key.has(VariantKey::SHEEN_COLOR) {
        s = s.replace(
            "diffuse = diffuse + sheen_tint_c * sh * u_material.pbr_extras2.y;",
            "let sheen_col_tex = textureSample(t_ext_sheen_color, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SHEEN_COLOR)).rgb;\n        \
             diffuse = diffuse + sheen_tint_c * sh * u_material.pbr_extras2.y * sheen_col_tex;",
        );
    }
    if key.has(VariantKey::SHEEN_ROUGHNESS) {
        s = s.replace(
            "let sheen_r = clamp(u_material.pbr_extras2.z, 0.0, 1.0);",
            "let sheen_r_tex = textureSample(t_ext_sheen_roughness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SHEEN_ROUGHNESS)).a;\n        \
             let sheen_r = clamp(u_material.pbr_extras2.z * sheen_r_tex, 0.0, 1.0);",
        );
    }
    // iridescence：`.r` 乘 iridescenceFactor；厚度图 `.g` 作 mix 的插值参数。
    //
    // 规范式是 `mix(最小, 最大, tex.g)`。最小/最大分别走 `pbr_extras7.x` 与
    // `pbr_extras6.z`（缺省 100 / 400）。两端显式排序一次，防止场景材质把
    // 两者写反倒之后 mix 外插出负厚度。
    if key.has(VariantKey::IRIDESCENCE) {
        s = s.replace(
            "let irid = clamp(u_material.pbr_extras6.x, 0.0, 1.0);",
            "let irid_tex = textureSample(t_ext_iridescence, s_base_color, \
             slot_uv(in.uv, UV_SLOT_IRIDESCENCE)).r;\n        \
             let irid = clamp(u_material.pbr_extras6.x * irid_tex, 0.0, 1.0);",
        );
    }
    if key.has(VariantKey::IRIDESCENCE_THICKNESS) {
        s = s.replace(
            "let thick = clamp(u_material.pbr_extras6.z, 0.0, 1e4);",
            "let thick_tex = textureSample(t_ext_iridescence_thickness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_IRIDESCENCE_THICKNESS)).g;\n        \
             let thick_lo = min(u_material.pbr_extras7.x, u_material.pbr_extras6.z);\n        \
             let thick_hi = max(u_material.pbr_extras7.x, u_material.pbr_extras6.z);\n        \
             let thick = clamp(mix(thick_lo, thick_hi, thick_tex), 0.0, 1e4);",
        );
    }
    // clearcoat 的两张附加贴图。
    //
    // 粗糙度：`.g` 乘 clearcoatRoughnessFactor（规范 material_info.glsl 用 G 通道）。
    // 法线：切线空间法线，只扰动清漆层 —— 底材的 n 不动，单独算一份 cc_n
    // 供清漆高光叶使用。与底材法线一样，`clearcoatNormalTexture.scale` 暂不参与
    // （主法线贴图的 scale 也一直没接，两者保持同一口径）。
    if key.has(VariantKey::CLEARCOAT_ROUGHNESS) {
        s = s.replace(
            "let cc_r = clamp(u_material.pbr_extras.y, 0.07, 1.0);",
            "let cc_r_tex = textureSample(t_ext_clearcoat_roughness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_CLEARCOAT_ROUGHNESS)).g;\n        \
             let cc_r = clamp(u_material.pbr_extras.y * cc_r_tex, 0.07, 1.0);",
        );
    }
    // KHR_materials_diffuse_transmission：两张图各自独立，一个材质可能只挂其中一张。
    //
    // 强度图取 **A 通道**（`material_info.glsl:366` 是 `.a`，不是常见的 `.r`），
    // 颜色图取 RGB。两者都只在 factor 那两行上做乘，不动光照结构 ——
    // 这样 `dt_factor = 0` 时「挂了图但因子为 0」仍然是关闭状态。
    if key.has(VariantKey::DIFFUSE_TRANSMISSION) {
        s = s.replace(
            "let dt_factor = u_material.diffuse_transmission.x;",
            "let dt_tex = textureSample(t_ext_diffuse_transmission, s_base_color, \
             slot_uv(in.uv, UV_SLOT_DIFFUSE_TRANSMISSION)).a;\n    \
             let dt_factor = clamp(u_material.diffuse_transmission.x * dt_tex, 0.0, 1.0);",
        );
    }
    if key.has(VariantKey::DIFFUSE_TRANSMISSION_COLOR) {
        s = s.replace(
            "let dt_color = u_material.diffuse_transmission.yzw;",
            "let dt_col_tex = textureSample(t_ext_diffuse_transmission_color, s_base_color, \
             slot_uv(in.uv, UV_SLOT_DIFFUSE_TRANSMISSION_COLOR)).rgb;\n    \
             let dt_color = u_material.diffuse_transmission.yzw * dt_col_tex;",
        );
    }
    if key.has(VariantKey::CLEARCOAT_NORMAL) {
        s = s.replace(
            "let cc_n = n;",
            "let cc_s = textureSample(t_ext_clearcoat_normal, s_base_color, \
             slot_uv(in.uv, UV_SLOT_CLEARCOAT_NORMAL)).xyz * 2.0 - 1.0;\n        \
             let cc_tbn = tangent_basis(geometric_n, in.world_tangent, \
             in.tangent_handedness);\n        \
             let cc_n = normalize(cc_tbn * \
             vec3<f32>(cc_s.xy, max(cc_s.z, 0.05)));",
        );
    }
    s
}

#[cfg(test)]
#[path = "shader_variants_tests.rs"]
mod tests;
