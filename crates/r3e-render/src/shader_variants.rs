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
//! 理论上会超，由 [`VariantKey::new_with_budget`] 按优先级收敛。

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

    /// B3：**顶点色的 vs 算法位**。由**网格**决定（`MeshData::has_vertex_color`），
    /// 不是材质 —— 同一个材质可能被带色与不带色的网格同时使用。
    ///
    /// 变体里做的事只有一件：把 `out.color = in.color` 换成
    /// `out.color = in.color * in.vcolor`。之所以必须走变体：主 vs 里多一条乘法
    /// 会让**所有**资产的指令排布变化（B1 实测 1 LSB 漂移），而顶点色对
    /// 没有 `COLOR_0` 的网格是纯恒等操作 —— 不值这个代价。
    pub(crate) const VERTEX_COLOR_FS: u32 = 1 << 22;

    /// B3：**第二套 UV 的 fs 算法位**。由材质的 `uv_set_mask != 0` 决定
    /// （任一贴图槽声明了 `texCoord: 1`）。
    ///
    /// 变体里做三件事：给 `VsIn` 加 `@location(13) uv1`、给 `VsOut` 加
    /// `@location(7) uv1` 并在 vs 里透传、把每个 `slot_uv(uv, slot)` 换成
    /// `slot_uv_pick(uv, uv1, mask, slot)`（按 uniform 的 20 位位图逐槽选）。
    /// 不含 `TEXCOORD_1` 的资产主文件里一个字都没有，故零迁移仍由构造成立。
    pub(crate) const TEXCOORD_1_FS: u32 = 1 << 23;

    /// B4：`scatterStrengthTexture`（`.a` 乘强度因子）。
    ///
    /// 与前面 15 个扩展槽的位不连续 —— 15..19 已经是基础贴图与 planar，
    /// 20..23 给了各扩展的算法位，只能往上排到 24。
    pub(crate) const SCATTER_STRENGTH_TEX: u32 = 1 << 24;
    /// B4：`multiscatterColorTexture`（`.rgb` 乘颜色因子，sRGB 颜色图）。
    pub(crate) const MULTISCATTER_COLOR_TEX: u32 = 1 << 25;
    /// B5：**逐贴图环绕模式的 fs 算法位**。由材质决定：任一已挂图的槽位
    /// **显式声明**了与历史采样器不同的 `wrapS/wrapT`（见 `material_wrap`）。
    /// 变体把每个采样点换成按槽选采样器的 `sample_wrap`，详见 `shader_variants_wrap.rs`。
    pub(crate) const WRAP_TEX: u32 = 1 << 27;

    /// C-5：**「非三角图元且无法线」的 fs 算法位**。由**网格**决定
    /// （`MeshData::primitive_mode < 4` 且该网格没有 `NORMAL` 属性）。
    ///
    /// Khronos 参考渲染器 `pbr.frag` 的判据是
    /// `#if defined(NOT_TRIANGLE) && !defined(HAS_NORMAL_VEC3)`，命中时
    /// **完全跳过光照**，输出 `emissive + baseColor`：
    ///
    /// ```glsl
    /// color = f_emissive + baseColor.rgb;   // 而不是 f_emissive * (...) + color
    /// ```
    ///
    /// 与此同源的还有 `material_info.glsl` 的 `#ifndef NOT_TRIANGLE` ——
    /// 非三角图元不做背面翻转（r3e 的 `facing_sign` 同理要关掉）。
    ///
    /// 为什么走变体而不是常驻分支：主 vs/fs 里多一条乘法或一次判等，
    /// 驱动的指令排布就会变，**无关资产**也会差 1 LSB（与
    /// [`Self::VERTEX_COLOR_FS`] 完全相同的理由）。不含这类网格的资产拿到的
    /// 源码与本位接入前逐字节相同，零迁移由构造成立。
    pub(crate) const NO_NORMAL_UNLIT_FS: u32 = 1 << 28;

    /// B5：环绕模式变体的固定 binding —— 31 是 `u_wrap`（每槽 4 位模式号），
    /// 32..=38 是七个补充采样器（`Repeat/Repeat` 与 `Clamp/Clamp` 复用既有的
    /// binding 8 / 2，所以只需 3×3−2 = 7 个）。
    pub(crate) const WRAP_UNIFORM_BINDING: u32 = 31;
    pub(crate) const WRAP_FIRST_SAMPLER_BINDING: u32 = 32;
    pub(crate) const WRAP_SAMPLER_COUNT: u32 = 7;

    /// B4：**散射的 fs 算法位**，判据是 `scatterStrengthFactor > 0`（与贴图无关）。
    ///
    /// 变体里做四件事：算散射参数、正面漫反射按透射率让位、把 IBL 里的镜面透射
    /// 换成散射 BSDF、给直接光补一条背面 BtDF。主文件里一行都不留。
    pub(crate) const SCATTER_FS: u32 = 1 << 26;

    /// 扩展贴图位的掩码（bit 0..14 + B4 的 24/25）。
    pub(crate) const EXT_MASK: u32 =
        0x7fff | Self::SCATTER_STRENGTH_TEX | Self::MULTISCATTER_COLOR_TEX;

    /// `ext_flags` 下标 → 变体位。
    ///
    /// 前 15 项与 bit 顺序一致；B4 的两项跳到 24/25，所以必须走表而不是
    /// 「下标即位号」—— 后者会把散射贴图写进 `NORMAL_MAP` 那几位。
    const EXT_BITS: [u32; 17] = [
        1 << 0,
        1 << 1,
        1 << 2,
        1 << 3,
        1 << 4,
        1 << 5,
        1 << 6,
        1 << 7,
        1 << 8,
        1 << 9,
        1 << 10,
        1 << 11,
        1 << 12,
        1 << 13,
        1 << 14,
        Self::SCATTER_STRENGTH_TEX,
        Self::MULTISCATTER_COLOR_TEX,
    ];

    /// 「会让变体裁剪贴图」的全部位：扩展贴图 + 四张基础贴图 + planar。
    ///
    /// 只带算法位（顶点色 / 第二套 UV / 漫透射 / 回反射）的变体不裁贴图，
    /// 见 [`material_bindings`] 顶部的说明。
    pub(crate) const TRIM_MASK: u32 = Self::EXT_MASK
        | Self::NORMAL_MAP
        | Self::ROUGHNESS_MAP
        | Self::OCCLUSION_MAP
        | Self::EMISSIVE_MAP
        | Self::PLANAR;

    // 基础贴图位（bit 15..18）
    pub(crate) const NORMAL_MAP: u32 = 1 << 15;
    pub(crate) const ROUGHNESS_MAP: u32 = 1 << 16;
    pub(crate) const OCCLUSION_MAP: u32 = 1 << 17;
    pub(crate) const EMISSIVE_MAP: u32 = 1 << 18;

    // planar 反射（bit 19，一张 4 层 RTT 数组）
    pub(crate) const PLANAR: u32 = 1 << 19;

    /// 全部位的掩码（29 bit，bit 0..=28）。只在测试里用来构造「全开」key，生产路径不需要。
    #[cfg(test)]
    pub(crate) const ALL_BITS: u32 = 0x1fffffff;

    // 注：t_env_cube / t_env_cube_array 在 shader 里由 probe_meta.x 互斥选择，
    // 但两者都常驻声明。理论上可各裁一份腾 1 槽，但裁剪需同步改 probe_specular
    // 的分支条件（易引入微妙 bug），暂不纳入变体 key。

    /// 从材质的扩展 flags（15 分量）+ 基础贴图 flags + planar 开关构造，用保守预算。
    ///
    /// 生产路径一律走 [`VariantKey::new_with_budget`]（预算来自 `budget_for_device`），
    /// 这个只给测试用的固定预算版本留着，保证纯函数断言不依赖设备能力。
    #[cfg(test)]
    pub(crate) fn new(ext_flags: [f32; 17], base_maps: BaseMapFlags, planar: bool) -> Self {
        Self::new_with_budget(ext_flags, base_maps, planar, SAMPLED_TEXTURE_BUDGET)
    }

    /// 同上，但显式给出 group1 的 sampled texture 预算。
    ///
    /// 生产路径传 [`budget_for_device`] 的结果；测试传固定值以保证纯函数可复现。
    /// 设备能提供远超基线的采样能力时，传入更大的预算就不会白白裁掉扩展贴图。
    pub(crate) fn new_with_budget(
        ext_flags: [f32; 17],
        base_maps: BaseMapFlags,
        planar: bool,
        budget: usize,
    ) -> Self {
        let mut bits = 0u32;
        for (i, flag) in ext_flags.iter().enumerate() {
            if *flag > 0.5 {
                bits |= Self::EXT_BITS[i];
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

        // 采样器预算收敛：group3 固定占 4，group1 预算由 `budget` 给出。
        //
        // 降级顺序：先关 planar（一张 4 层 RTT 数组、优先级最低的增强），
        // 再按「对观感影响从小到大」逐位关扩展贴图。真实资产里一个材质最多挂
        // 2 张扩展贴图（全量 126 个带扩展贴图的材质实测），所以这条路径实际上
        // 只会被手工构造的极端组合触发 —— 仍然要保证它能建出合法 layout。
        let mut key = Self(bits);
        for drop_bit in Self::DEGRADE_ORDER {
            if sampled_texture_count(key) <= budget {
                break;
            }
            if key.has(drop_bit) {
                key = Self(key.0 & !drop_bit);
                if drop_bit != Self::PLANAR {
                    log::warn!(
                        "材质扩展贴图超出采样器预算，已忽略 {drop_bit:#06x} 对应的贴图槽 \
                         （group1 最多 {budget} 张纹理）"
                    );
                }
            }
        }
        debug_assert!(
            sampled_texture_count(key) <= budget,
            "收敛后仍超限: {key:?}"
        );
        key
    }

    /// 超预算时的降级顺序（越靠前越先被放弃）。
    const DEGRADE_ORDER: [u32; 18] = [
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
        // B4：散射的两张图。先丢颜色（退化为白散射，形状还在）、再丢强度图
        // （因子退回标量）。与漫透射同档 —— 都是「材质类别级」的观感。
        Self::MULTISCATTER_COLOR_TEX,
        Self::SCATTER_STRENGTH_TEX,
        Self::OCCLUSION_MAP,
        Self::EMISSIVE_MAP,
    ];

    /// 追加「要漫透射算法」这一位。
    ///
    /// 放在 [`VariantKey::new_with_budget`] **之后**加，而不是塞进它的参数表：这一位不参与
    /// 采样器预算收敛（没有 binding），先收敛再加与「先加再收敛」等价，
    /// 而后者会改动构造函数的签名与全部既有调用点。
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

    /// B3：追加「网格带顶点色」这一位。同样在预算收敛之后加（没有 binding）。
    ///
    /// 这一位与材质无关，由**网格**决定：`pass.rs` 在 draw 前把它 OR 到材质的
    /// 变体 key 上，`prepare_materials` 按「材质 key × 网格位」预热 pipeline。
    pub(crate) fn with_vertex_color_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::VERTEX_COLOR_FS)
        } else {
            self
        }
    }

    /// C-5：追加「非三角图元且无法线」这一位（由网格决定，不是材质）。
    pub(crate) fn with_no_normal_unlit_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::NO_NORMAL_UNLIT_FS)
        } else {
            self
        }
    }

    /// B3：追加「材质里至少一个槽用 TEXCOORD_1」这一位。
    pub(crate) fn with_texcoord1_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::TEXCOORD_1_FS)
        } else {
            self
        }
    }

    /// B4：追加「要散射算法」这一位（同 [`Self::with_diffuse_transmission_fs`]：
    /// 不占采样器预算，故在预算收敛之后加）。
    pub(crate) fn with_scatter_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::SCATTER_FS)
        } else {
            self
        }
    }

    /// B5：追加「逐贴图环绕模式」这一位。与 [`Self::with_scatter_fs`] 同理：
    /// 它的 binding 不属于 sampled texture，不参与预算收敛，故在收敛之后加。
    pub(crate) fn with_wrap_fs(self, on: bool) -> Self {
        if on {
            Self(self.0 | Self::WRAP_TEX)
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
            || self.has(Self::VERTEX_COLOR_FS)
            || self.has(Self::TEXCOORD_1_FS)
            || self.has(Self::SCATTER_FS)
            || self.has(Self::WRAP_TEX)
            || self.has(Self::NO_NORMAL_UNLIT_FS)
    }
}

impl fmt::Debug for VariantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VariantKey({:028b})", self.0)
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
    src = inject::neutralize_sampling(&src, key);

    // 3. 为三类新扩展贴图注入采样（transmission 已存在于主文件）。
    src = inject_ext_sampling(&src, key);

    // 4. 漫透射的三段算法：整段只在「因子 > 0」的变体里出现，
    //    主文件一行都没有（零迁移的**唯一**可靠做法，见 §模块文档）。
    src = inject::diffuse_transmission(&src, key);

    // 5. 回反射：把镜面 IBL 的采样方向从 `reflect(-v,n)` 换成视线侧。
    //    与第 4 步同理，只在「因子 > 0」的变体里出现。
    src = inject::retroreflection(&src, key);

    // 6. B4 散射：薄壁散射 BSDF 取代镜面透射（因子 > 0 才出现）。
    src = inject::scatter(&src, key);

    // 7. B3 顶点色：把实例色那一行改成「实例色 × 顶点色」。
    src = inject::vertex_color(&src, key);

    // 7b. C-5 非三角 + 无法线：整条光照链截掉，只留 emissive + baseColor。
    //     必须排在顶点色之后 —— 它要用注入后的 `albedo`（含顶点色）。
    src = inject::no_normal_unlit(&src, key);

    // B5 逐贴图环绕模式：要在第 3 / 6 步之后（那两步注入的扩展贴图采样串也要
    //    一起改写），但早于下一步 —— 后者按 `slot_uv(in.uv, …)` 的形状匹配，
    //    改写后的 `sample_wrap(贴图, slot_uv(…), …)` 仍保留这个内层形状。
    src = wrap::inject(&src, key);

    // 8. B3 第二套 UV：必须排在最后 —— 第 3 步注入的扩展贴图采样串
    //    （`slot_uv(in.uv, …)`）也要一起改成「逐槽选 UV 集」的版本。
    src = inject::texcoord1(&src, key);

    src
}

#[path = "shader_variants_inject.rs"]
mod inject;

/// B5：逐贴图环绕模式的 binding 清单与源码注入（见该文件头）。
#[path = "shader_variants_wrap.rs"]
mod wrap;
use wrap::{is_non_texture_binding, wrap_bindings};
pub(crate) use wrap::{wrap_mode_ids, wrap_sampler_bindings};

/// group1 可用的 sampled texture 预算 —— **保守默认值**。
///
/// 历史上这是硬上限：`Limits::default()` 给每阶段 16 张，group3 固定占 4
/// （scene_color / backface_depth / shadow_map / local_shadow_map），剩下 12 给 group1。
///
/// 2026-12-16 起设备上限改成「基线 ∩ 适配器」（见 `gfx::backend::merge_limits`），
/// VK/DX12 上真实值是几十万 —— 但这里**故意不跟着放大**：
/// [`VariantKey::new_with_budget`] 是纯函数（全仓几百条测试在无 GPU 环境跑它），
/// 让它依赖设备能力会把单元测试变成必须有显卡才能跑。
///
/// 真正的运行时判定在 `MaterialCache` 建 layout 时按 `device.limits()` 复核
/// （见 [`budget_for_device`]）：设备能给更多时，变体不裁那么多贴图。
pub(crate) const SAMPLED_TEXTURE_BUDGET: usize = 12;

/// sheen 的 Charlie 预滤波环境立方体（`texture_cube<f32>`，mip 链）的 binding 号。
///
/// 14..=30 是扩展贴图槽、31..=38 是环绕模式变体的 uniform / 补充采样器，
/// 所以往后排到 39。它**常驻**（开关在材质 uniform 的 sheen 颜色上，不在变体位）：
/// 裁掉会让主 layout（含 39）与变体 bind group 不兼容。
/// 加上它之后主 layout 恰好用满 12 张 sampled texture 的基线预算。
pub(crate) const SHEEN_ENV_BINDING: u32 = 39;

/// 按设备实际能力推导 group1 的 sampled texture 预算。
///
/// group3 固定占 4（见 [`SAMPLED_TEXTURE_BUDGET`] 的注释），其余都归 group1，
/// 再夹到 [`SAMPLED_TEXTURE_BUDGET`] 作为**下界**：设备比基线还小（GL 实测 16）时
/// 仍按 12 收敛，不会因为 `saturating_sub` 得到 0 而把所有贴图裁光。
pub(crate) fn budget_for_device(limits: &wgpu::Limits) -> usize {
    const GROUP3_TEXTURES: u32 = 4;
    let capacity = limits
        .max_sampled_textures_per_shader_stage
        .saturating_sub(GROUP3_TEXTURES) as usize;
    capacity.max(SAMPLED_TEXTURE_BUDGET)
}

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
    (
        VariantKey::SCATTER_STRENGTH_TEX,
        29,
        "t_ext_scatter_strength",
    ),
    (
        VariantKey::MULTISCATTER_COLOR_TEX,
        30,
        "t_ext_multiscatter_color",
    ),
];

/// 变体应保留的 material group1 binding 号（升序）。
///
/// 始终保留：0(uniform), 1(base_color), 2(sampler), 6(env_cube), 8(uv sampler), 9(cube_array)。
/// 按需保留：3(normal), 4(roughness), 5(occlusion), 7(emissive),
///           10-13(planar 整体), 14-28(扩展贴图，见 [`EXT_SLOTS`])。
///
/// 这是 layout 与 bind group 构造的**单一真源**：两者都按此列表过滤，保证一致。
pub(crate) fn material_bindings(key: VariantKey) -> Vec<u32> {
    // B3：只带**算法位**（顶点色 / 第二套 UV / 漫透射 / 回反射）的变体不做贴图裁剪。
    //
    // 两个理由，第二个是硬约束：
    // 1. 这类变体的材质本来就没有扩展贴图可裁，裁掉基础贴图只会让
    //    `inject::neutralize_sampling` 把采样换成常量 —— 材质丢了贴图；
    // 2. 它的 bind group 是按**主 layout**（0..=14）建的，这里若返回缩减集，
    //    管线 layout 与 bind group 就不兼容，draw 时直接校验失败。
    //
    // 返回主 layout 的形状（0..=14）恰好等于「不裁」，源码与主 pipeline 一致，
    // 只多出一段算法。
    if key.0 & VariantKey::TRIM_MASK == 0 {
        let mut b: Vec<u32> = crate::renderer::material_layout::main_material_bindings();
        // B5：环绕模式变体在这份主 layout 形状上再追加 31..=38（见 `wrap_bindings`）。
        b.extend(wrap_bindings(key));
        return b;
    }
    // IBL 查找表（BRDF LUT / Lambertian 立方体）与 env_cube 一样是**常驻**的：
    // 它们的开关在 uniform（env_probe.x），不在变体位。裁掉会让主 layout 与
    // bind group 不兼容，且大多数材质都要用到。
    let mut b = vec![0, 1, 2, 6, 8, 9, 11, 12, 13, SHEEN_ENV_BINDING];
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
        b.push(10);
    }
    for (bit, binding, _) in EXT_SLOTS {
        if key.has(*bit) {
            b.push(*binding);
        }
    }
    b.extend(wrap_bindings(key));
    b.sort_unstable();
    b
}

/// 变体的 group1 sampled texture 数（= 保留 binding 中纹理类型的个数）。
/// 采样器与 uniform 不算。用于校验 ≤12（group3 固定占 4，总上限 16）。
pub(crate) fn sampled_texture_count(key: VariantKey) -> usize {
    material_bindings(key)
        .into_iter()
        .filter(|x| !is_non_texture_binding(*x))
        .count()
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
            || (line.contains("var t_planar:") && !key.has(VariantKey::PLANAR));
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
    // clearcoat：`.r` 乘 clearcoat factor（同时驱动直射、IBL 和 emissive 衰减）。
    if key.has(VariantKey::CLEARCOAT) {
        s = s.replace(
            "let cc_factor = clamp(u_material.pbr_extras.x, 0.0, 1.0);",
            "let cc_tex = textureSample(t_ext_clearcoat, s_base_color, \
             slot_uv(in.uv, UV_SLOT_CLEARCOAT)).r;\n        \
             let cc_factor = clamp(u_material.pbr_extras.x * cc_tex, 0.0, 1.0);",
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
            "let spec_color = max(u_material.pbr_extras5.yzw, vec3<f32>(0.0));",
            "let spec_color = max(u_material.pbr_extras5.yzw * \
             textureSample(t_ext_specular_color, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SPECULAR_COLOR)).rgb, \
             vec3<f32>(0.0));",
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
    // sheen：颜色贴图 `.rgb` 逐通道乘 `sheenColorFactor`（规范语义：tex × factor）。
    if key.has(VariantKey::SHEEN_COLOR) {
        s = s.replace(
            "diffuse = diffuse + sheen_color * sh;",
            "let sheen_col_tex = textureSample(t_ext_sheen_color, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SHEEN_COLOR)).rgb;\n        \
             diffuse = diffuse + sheen_color * sheen_col_tex * sh;",
        );
    }
    if key.has(VariantKey::SHEEN_ROUGHNESS) {
        s = s.replace(
            "let sheen_r = clamp(u_material.scatter_color.w, 0.0, 1.0);",
            "let sheen_r_tex = textureSample(t_ext_sheen_roughness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_SHEEN_ROUGHNESS)).a;\n        \
             let sheen_r = clamp(u_material.scatter_color.w * sheen_r_tex, 0.0, 1.0);",
        );
    }
    // iridescence：`.r` 乘 iridescenceFactor；厚度图 `.g` 作 mix 的插值参数。
    //
    // 规范式是 `mix(最小, 最大, tex.g)`。最小/最大分别走 `pbr_extras7.x` 与
    // `pbr_extras6.z`（缺省 100 / 400）。两端显式排序一次，防止场景材质把
    // 两者写反倒之后 mix 外插出负厚度。
    if key.has(VariantKey::IRIDESCENCE) {
        s = s.replace(
            "irid_factor = select(clamp(u_material.pbr_extras6.x, 0.0, 1.0), 0.0, thick <= 0.0);",
            "let irid_tex = textureSample(t_ext_iridescence, s_base_color, \
             slot_uv(in.uv, UV_SLOT_IRIDESCENCE)).r;\n        \
             irid_factor = select(clamp(u_material.pbr_extras6.x * irid_tex, 0.0, 1.0), 0.0, thick <= 0.0);",
        );
    }
    if key.has(VariantKey::IRIDESCENCE_THICKNESS) {
        s = s.replace(
            "let thick = clamp(u_material.pbr_extras6.z, 0.0, 1e4);\n        irid_thick = thick;",
            "let thick_tex = textureSample(t_ext_iridescence_thickness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_IRIDESCENCE_THICKNESS)).g;\n        \
             let thick_lo = min(u_material.pbr_extras7.x, u_material.pbr_extras6.z);\n        \
             let thick_hi = max(u_material.pbr_extras7.x, u_material.pbr_extras6.z);\n        \
             let thick = clamp(mix(thick_lo, thick_hi, thick_tex), 0.0, 1e4);\n        \
             irid_thick = thick;",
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
            "let cc_r_val = clamp(u_material.pbr_extras.y, 0.07, 1.0);",
            "let cc_r_tex = textureSample(t_ext_clearcoat_roughness, s_base_color, \
             slot_uv(in.uv, UV_SLOT_CLEARCOAT_ROUGHNESS)).g;\n        \
             let cc_r_val = clamp(u_material.pbr_extras.y * cc_r_tex, 0.07, 1.0);",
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
            "let cc_n_val = geometric_n;",
            "let cc_s = textureSample(t_ext_clearcoat_normal, s_base_color, \
             slot_uv(in.uv, UV_SLOT_CLEARCOAT_NORMAL)).xyz * 2.0 - 1.0;\n        \
             let cc_tbn = tangent_basis(geometric_n, in.world_tangent, \
             in.tangent_handedness);\n        \
             let cc_n_val = normalize(cc_tbn * normalize(\
             vec3<f32>(cc_s.xy * u_material.surface_scale.z, max(cc_s.z, 0.05))));",
        );
    }
    s
}

#[cfg(test)]
#[path = "shader_variants_tests.rs"]
mod tests;
