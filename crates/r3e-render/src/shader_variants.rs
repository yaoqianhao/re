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
//! 运行时按材质的 9-bit VariantKey 裁剪声明与采样片段，生成只声明实际
//! 用到的贴图的 WGSL 源码。主文件文本完全不动，契约测试零失配。
//!
//! # 掩码位
//!
//! `VariantKey` 的 15 bit = 扩展 10 + 基础贴图 4 + planar 1；
//! 扩展 10 位与 `MaterialUniform::ext_map_flags{,2,3}` 的 10 个分量一一对应。
//!
//! # 通道语义（与 Khronos 官方 `material_info.glsl` 逐字对齐）
//!
//! - transmission：`.r` 乘 transmission strength（既有实现）
//! - thickness：`.g` 乘 thickness factor
//! - clearcoat：`.r` 乘 clearcoat factor
//! - anisotropy：`.z` 乘 anisotropy strength（xy 方向暂不接，保持零迁移）
//! - specular：`.a` 乘 specularFactor；specularColor：`.rgb` 乘 specularColorFactor
//! - sheenColor：`.rgb`；sheenRoughness：`.a`
//! - iridescence：`.r` 乘 iridescenceFactor；iridescenceThickness：`.g` 乘厚度
//!
//! # 当前状态
//!
//! 扩展贴图的声明裁剪与采样注入已经覆盖 transmission / thickness / anisotropy /
//! clearcoat / specular / sheen / iridescence 共七类扩展的 10 个贴图槽。
//! 采样器预算：group1 的 texture binding 必须 ≤12（group3 固定占 4，总上限 16）。
//! 常驻 3（base_color / env_cube / cube_array）+ 基础贴图 ≤4 + planar ≤4 + 扩展 ≤10
//! 理论上会超，由 [`VariantKey::new`] 按优先级收敛。

// 分步实施中间态：见模块文档末尾说明，接入生产代码后移除。
use std::fmt;

/// 一个变体的完整 key：决定哪些纹理 binding 出现在该变体的 shader + layout 中。
///
/// 位布局（15 bit）：
/// - bit 0..9：扩展贴图，顺序与 `MaterialUniform::ext_map_flags{,2,3}` 一致
///   （transmission / thickness / anisotropy / clearcoat / specular /
///   specularColor / sheenColor / sheenRoughness / iridescence / iridescenceThickness）
/// - bit 10..13：基础贴图 normal / roughness / occlusion / emissive
/// - bit 14：planar 反射（4 张 RTT 作为一个整体开关）
///
/// 为什么基础贴图也进 key：wgpu 的 `max_sampled_textures_per_shader_stage=16`
/// 按 bind group layout 的 texture binding 数计（`wgpu-core binding_model.rs`），
/// 不是 shader 实际采样数。挂满扩展时若基础贴图常驻会超限，
/// 必须按材质实际挂载裁剪 layout。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct VariantKey(u16);

impl VariantKey {
    // 扩展贴图位（bit 0..9），与 `MaterialUniform::ext_map_flags{,2,3}` 逐位对应。
    pub(crate) const TRANSMISSION: u16 = 1 << 0;
    pub(crate) const THICKNESS: u16 = 1 << 1;
    pub(crate) const ANISOTROPY: u16 = 1 << 2;
    pub(crate) const CLEARCOAT: u16 = 1 << 3;
    pub(crate) const SPECULAR: u16 = 1 << 4;
    pub(crate) const SPECULAR_COLOR: u16 = 1 << 5;
    pub(crate) const SHEEN_COLOR: u16 = 1 << 6;
    pub(crate) const SHEEN_ROUGHNESS: u16 = 1 << 7;
    pub(crate) const IRIDESCENCE: u16 = 1 << 8;
    pub(crate) const IRIDESCENCE_THICKNESS: u16 = 1 << 9;

    /// 扩展贴图位的掩码（bit 0..9）。
    pub(crate) const EXT_MASK: u16 = 0x03ff;

    // 基础贴图位（bit 10..13）
    pub(crate) const NORMAL_MAP: u16 = 1 << 10;
    pub(crate) const ROUGHNESS_MAP: u16 = 1 << 11;
    pub(crate) const OCCLUSION_MAP: u16 = 1 << 12;
    pub(crate) const EMISSIVE_MAP: u16 = 1 << 13;

    // planar 反射（bit 14，4 张 RTT 整体）
    pub(crate) const PLANAR: u16 = 1 << 14;

    // 注：t_env_cube / t_env_cube_array 在 shader 里由 probe_meta.x 互斥选择，
    // 但两者都常驻声明。理论上可各裁一份腾 1 槽，但裁剪需同步改 probe_specular
    // 的分支条件（易引入微妙 bug），暂不纳入变体 key。

    /// 从材质的扩展 flags（10 分量）+ 基础贴图 flags + planar 开关构造。
    pub(crate) fn new(ext_flags: [f32; 10], base_maps: BaseMapFlags, planar: bool) -> Self {
        let mut bits = 0u16;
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
    const DEGRADE_ORDER: [u16; 11] = [
        Self::PLANAR,
        Self::IRIDESCENCE_THICKNESS,
        Self::SHEEN_ROUGHNESS,
        Self::SPECULAR_COLOR,
        Self::IRIDESCENCE,
        Self::SHEEN_COLOR,
        Self::SPECULAR,
        Self::ANISOTROPY,
        Self::CLEARCOAT,
        Self::OCCLUSION_MAP,
        Self::EMISSIVE_MAP,
    ];

    pub(crate) fn bits(self) -> u16 {
        self.0
    }
    pub(crate) fn has(self, bit: u16) -> bool {
        self.0 & bit != 0
    }

    /// 是否需要变体路径。
    ///
    /// transmission（bit 0）是既有功能，已在基线 16 配额内、走主 pipeline，
    /// 不触发变体——否则 depth-prepass/shadow 等通道的主 layout 会与变体
    /// bind group 的 binding 集合冲突（实测 L1 失败）。
    /// 其余扩展贴图（bit 1..9）才走变体。
    pub(crate) fn needs_variant(self) -> bool {
        self.0 & (Self::EXT_MASK & !Self::TRANSMISSION) != 0
    }
}

impl fmt::Debug for VariantKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VariantKey({:09b})", self.0)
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

    src
}

/// group1 可用的 sampled texture 上限。
///
/// 总计 16（`max_sampled_textures_per_shader_stage`），group3 固定占 4
/// （scene_color / backface_depth / shadow_map / local_shadow_map）。
pub(crate) const SAMPLED_TEXTURE_BUDGET: usize = 12;

/// 扩展贴图位 → material group1 binding 号 → WGSL 变量名 → 采样通道说明。
///
/// 这是 layout、bind group 过滤与声明注入的**单一真源**。
/// 顺序必须与 `MaterialUniform::ext_map_flags{,2,3}` 的 10 个分量一致。
const EXT_SLOTS: &[(u16, u32, &str)] = &[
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
];

/// 变体应保留的 material group1 binding 号（升序）。
///
/// 始终保留：0(uniform), 1(base_color), 2(sampler), 6(env_cube), 8(uv sampler), 9(cube_array)。
/// 按需保留：3(normal), 4(roughness), 5(occlusion), 7(emissive),
///           10-13(planar 整体), 14-23(扩展贴图，见 [`EXT_SLOTS`])。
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
const TEXTURE_DECLS: &[(&str, u16)] = &[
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
/// 主文件只声明了 `t_ext_transmission`（binding 14），其余九个槽位的声明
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
    // anisotropy：`.z` 乘 anisotropy strength。
    if key.has(VariantKey::ANISOTROPY) {
        s = s.replace(
            "let aniso = clamp(u_material.pbr_extras.z, 0.0, 1.0);",
            "let aniso_tex = textureSample(t_ext_anisotropy, s_base_color, \
             slot_uv(in.uv, UV_SLOT_ANISOTROPY)).z;\n        \
             let aniso = clamp(u_material.pbr_extras.z * aniso_tex, 0.0, 1.0);",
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
    // iridescence：`.r` 乘 iridescenceFactor；厚度图 `.g` 乘最大厚度。
    //
    // 规范里厚度是 `mix(min, max, tex.g)`，引擎只带一个标量厚度（`pbr_extras6.z`
    // 存 maximum），这里退化为 `max * tex.g`。真实样例里 min/max 是 100/400，
    // 偏差只体现在最薄的那一端，比「完全不读厚度图」更接近官方观感。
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
             let thick = clamp(u_material.pbr_extras6.z * thick_tex, 0.0, 1e4);",
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全开扩展的 flags（10 个槽都挂图）。
    const ALL_EXT: [f32; 10] = [1.0; 10];
    const ALL_BASE: BaseMapFlags = BaseMapFlags {
        normal: true,
        roughness: true,
        occlusion: true,
        emissive: true,
    };

    #[test]
    fn base_shader_text_untouched() {
        // 主 shader 仍含完整声明，保护 30 个契约测试。
        assert!(BASE_SHADER.contains("var t_ext_transmission:"));
    }

    // ---- VariantKey（15-bit 完整变体）----

    #[test]
    fn variant_key_bit_layout_is_fifteen_bits() {
        assert_eq!(VariantKey::NORMAL_MAP, 1 << 10);
        assert_eq!(VariantKey::PLANAR, 1 << 14);
        assert_eq!(VariantKey::EXT_MASK, 0x03ff, "扩展十位必须连续");
        // 十个扩展位与 EXT_SLOTS 一一对应，且 binding 号连续 14..23。
        for (i, (bit, binding, _)) in EXT_SLOTS.iter().enumerate() {
            assert_eq!(*bit, 1 << i, "第 {i} 个扩展位的 bit 号错了");
            assert_eq!(*binding, 14 + i as u32, "第 {i} 个扩展槽的 binding 号错了");
        }
    }

    #[test]
    fn variant_key_encodes_all_ext_bits() {
        // 十个扩展位全挂、无基础贴图：3 常驻 + 10 扩展 = 13 > 12，必须收敛。
        let key = VariantKey::new(ALL_EXT, BaseMapFlags::default(), false);
        assert!(
            sampled_texture_count(key) <= SAMPLED_TEXTURE_BUDGET,
            "收敛后仍超预算: {key:?}"
        );
        // 收敛按 DEGRADE_ORDER 从「最不重要」开始丢，厚度图最先走。
        assert!(!key.has(VariantKey::IRIDESCENCE_THICKNESS));
        assert!(key.has(VariantKey::TRANSMISSION), "transmission 不应被丢");

        // 全关 → 0。
        assert_eq!(
            VariantKey::new([0.0; 10], BaseMapFlags::default(), false).bits(),
            0
        );
        // 只开 transmission：key 有该位但不需要变体（主 layout 已含 binding 14）。
        let t = VariantKey::new(
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            BaseMapFlags::default(),
            false,
        );
        assert!(t.has(VariantKey::TRANSMISSION));
        assert!(!t.needs_variant(), "transmission 单独不应触发变体");
        // 只开 specular：要变体。
        let sp = VariantKey::new(
            [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            BaseMapFlags::default(),
            false,
        );
        assert!(sp.needs_variant());
        assert_eq!(material_bindings(sp), vec![0, 1, 2, 6, 8, 9, 18]);
    }

    /// 取一组有代表性的 key：单一位、两两组合、以及几组真实材质会出现的组合。
    /// 15 位共 32768 种，全量跑 naga 校验太慢；这里覆盖「所有生成器会分支的
    /// 组合模式」——注入是逐位的字符串替换，逐位独立，单点 + 两两已能锁死。
    fn representative_keys() -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        out.push(0);
        // 单一位全扫
        for i in 0..15 {
            out.push(1 << i);
        }
        // 扩展位两两组合（10*9/2 = 45）
        for a in 0..10 {
            for b in (a + 1)..10 {
                out.push((1 << a) | (1 << b));
            }
        }
        // 扩展位 + 基础贴图全开的组合（每类扩展单独来一次）
        for a in 0..10 {
            out.push((1 << a) | 0x3c00);
        }
        // 全开
        out.push(0x7fff);
        out.sort_unstable();
        out.dedup();
        out
    }

    #[test]
    fn variant_all_representative_keys_parse_and_validate() {
        for bits in representative_keys() {
            let key = VariantKey(bits);
            let src = generate_variant(key);
            let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| {
                panic!("变体 {bits:015b} 解析失败: {}", e.emit_to_string(&src))
            });
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            validator
                .validate(&module)
                .unwrap_or_else(|e| panic!("变体 {bits:015b} 校验失败: {:?}", e));
        }
    }

    #[test]
    fn variant_cropped_textures_have_no_declaration_or_sampling() {
        // 全关：所有可裁剪纹理的声明与采样都应消失。
        let src = generate_variant(VariantKey(0));
        for (_, _, name) in EXT_SLOTS {
            assert!(
                !src.contains(&format!("var {name}:")),
                "全关变体不应声明 {name}"
            );
        }
        for name in [
            "t_normal_map",
            "t_roughness_map",
            "t_occlusion_map",
            "t_emissive_map",
            "t_planar_0",
            "t_planar_1",
            "t_planar_2",
            "t_planar_3",
        ] {
            assert!(
                !src.contains(&format!("var {name}:")),
                "全关变体不应声明 {name}"
            );
        }
        // 基础贴图采样应中性化。
        assert!(
            !src.contains("textureSample(t_normal_map"),
            "不应残留 normal 采样"
        );
        assert!(
            !src.contains("textureSampleLevel(t_planar_"),
            "不应残留 planar 采样"
        );
        // 扩展贴图的采样也必须一处都不剩（否则会引用未声明的变量）。
        for (_, _, name) in EXT_SLOTS {
            assert!(
                !src.contains(&format!("textureSample({name}")),
                "全关变体不应残留 {name} 的采样"
            );
        }
    }

    #[test]
    fn variant_ext_sampling_channels_match_khronos() {
        // 通道语义逐条钉住（来源：glTF-Sample-Renderer 的 material_info.glsl）。
        let key = VariantKey(0x03ff); // 十个扩展位全开（这里绕过收敛，直接构 key）
        let src = generate_variant(key);
        let cases = [
            (VariantKey::TRANSMISSION, ".r"),
            (VariantKey::THICKNESS, ".g"),
            (VariantKey::CLEARCOAT, ".r"),
            (VariantKey::ANISOTROPY, ".z"),
            (VariantKey::SPECULAR, ".a"),
            (VariantKey::SPECULAR_COLOR, ".rgb"),
            (VariantKey::SHEEN_COLOR, ".rgb"),
            (VariantKey::SHEEN_ROUGHNESS, ".a"),
            (VariantKey::IRIDESCENCE, ".r"),
            (VariantKey::IRIDESCENCE_THICKNESS, ".g"),
        ];
        for (bit, channel) in cases {
            let (_, _, name) = EXT_SLOTS.iter().find(|(b, _, _)| *b == bit).unwrap();
            if bit == VariantKey::TRANSMISSION {
                // 主文件里的既有写法走 ext_tex_factor，不在注入段。
                assert!(
                    src.contains("t_ext_transmission"),
                    "transmission 声明应在主文件"
                );
                continue;
            }
            assert!(src.contains(&format!("var {name}:")), "{name} 应被声明");
            let needle = format!("t_ext_{0}, s_base_color", &name[6..]);
            let idx = src
                .find(&needle)
                .unwrap_or_else(|| panic!("{name} 没有采样"));
            let tail = &src[idx..(idx + 260).min(src.len())];
            assert!(
                tail.contains(channel),
                "{name} 应取 {channel} 通道，实际：{tail}"
            );
        }
    }

    #[test]
    fn variant_ext_sampling_uses_slot_uv() {
        // KHR_texture_transform 必须对扩展贴图生效（IridescenceMetallicSpheres
        // 的虹彩图带 scale=2），所以采样坐标不能写死 in.uv。
        let key = VariantKey(0x03ff);
        let src = generate_variant(key);
        for (bit, _, name) in EXT_SLOTS {
            if *bit == VariantKey::TRANSMISSION {
                continue;
            }
            let idx = src
                .find(&format!("textureSample({name}"))
                .unwrap_or_else(|| panic!("{name} 没有采样"));
            let tail = &src[idx..(idx + 200).min(src.len())];
            assert!(
                tail.contains("slot_uv(in.uv,"),
                "{name} 的采样坐标应走 slot_uv，实际：{tail}"
            );
        }
    }

    #[test]
    fn material_bindings_match_shader_declarations() {
        // 扩展全开 + 基础贴图全开（无 planar）：binding 集合必须与生成的声明一致。
        let key = VariantKey::new(ALL_EXT, ALL_BASE, false);
        let bindings = material_bindings(key);
        // 10 扩展 + 4 基础 + 常驻 6 个条目 = 20；收敛后只少掉被降级的扩展位。
        assert!(bindings.contains(&0) && bindings.contains(&2) && bindings.contains(&8));
        let src = generate_variant(key);
        for binding in &bindings {
            if *binding == 0 || *binding == 2 || *binding == 8 {
                continue; // uniform / sampler 不按纹理算
            }
            assert!(
                src.contains(&format!("@binding({binding})")),
                "layout 里有 binding {binding}，但 shader 没有声明"
            );
        }
        // 单独验证 planar 位映射 10-13。
        let pb = material_bindings(VariantKey(VariantKey::PLANAR));
        assert!(
            pb.contains(&10) && pb.contains(&13),
            "planar 位应映射 10-13"
        );
    }

    #[test]
    fn raw_keys_can_exceed_budget_but_construction_converges() {
        // 15 位原始 key 里确实存在超预算的组合（10 扩展 + 4 基础 + planar
        // 最多 21 张纹理），这正是 `VariantKey::new` 必须收敛的原因。
        // 这条测试存在的意义是：证明下面那条「构造出来的都合法」不是空断言。
        let raw_over = (0u16..0x8000)
            .filter(|b| sampled_texture_count(VariantKey(*b)) > SAMPLED_TEXTURE_BUDGET)
            .count();
        assert!(
            raw_over > 0,
            "原始 key 一个超预算的都没有，收敛逻辑成了死代码"
        );
        // 而任何经 `new()` 收敛的 key 都必须合法。
        for bits in 0u16..0x8000 {
            let flags: [f32; 10] =
                std::array::from_fn(|i| if bits & (1 << i) != 0 { 1.0 } else { 0.0 });
            let base = BaseMapFlags {
                normal: bits & VariantKey::NORMAL_MAP != 0,
                roughness: bits & VariantKey::ROUGHNESS_MAP != 0,
                occlusion: bits & VariantKey::OCCLUSION_MAP != 0,
                emissive: bits & VariantKey::EMISSIVE_MAP != 0,
            };
            let key = VariantKey::new(flags, base, bits & VariantKey::PLANAR != 0);
            assert!(
                sampled_texture_count(key) <= SAMPLED_TEXTURE_BUDGET,
                "{bits:015b} 收敛后仍超预算: {key:?}"
            );
        }
    }

    #[test]
    fn variant_constructed_keys_always_fit_budget() {
        // 真正会被构造的 key 都经 `VariantKey::new` 收敛，必须全部合法。
        for bits in 0u16..0x8000 {
            let flags: [f32; 10] =
                std::array::from_fn(|i| if bits & (1 << i) != 0 { 1.0 } else { 0.0 });
            let base = BaseMapFlags {
                normal: bits & VariantKey::NORMAL_MAP != 0,
                roughness: bits & VariantKey::ROUGHNESS_MAP != 0,
                occlusion: bits & VariantKey::OCCLUSION_MAP != 0,
                emissive: bits & VariantKey::EMISSIVE_MAP != 0,
            };
            let key = VariantKey::new(flags, base, bits & VariantKey::PLANAR != 0);
            assert!(
                sampled_texture_count(key) <= SAMPLED_TEXTURE_BUDGET,
                "{bits:015b} 收敛后仍超预算: {key:?}"
            );
        }
    }

    #[test]
    fn variant_shader_declaration_count_matches_layout() {
        // 生成的 shader 里 group1 的纹理声明数必须等于 layout 的纹理数：
        // 少一个 → bind group 有多余 entry（wgpu 报错）；多一个 → 采样未声明变量。
        for bits in representative_keys() {
            let key = VariantKey(bits);
            let src = generate_variant(key);
            let declared = src
                .lines()
                .filter(|l| l.starts_with("var t_") && l.contains("texture_"))
                .count();
            assert_eq!(
                declared,
                sampled_texture_count(key),
                "{bits:015b} 的声明数 {declared} 与 layout 纹理数不符"
            );
        }
    }
}
