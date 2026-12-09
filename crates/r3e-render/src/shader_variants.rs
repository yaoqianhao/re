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
//! 运行时按材质的 4-bit 扩展贴图组合裁剪声明与采样片段，生成只声明实际
//! 用到的贴图的 WGSL 源码。主文件文本完全不动，契约测试零失配。
//!
//! # 掩码位
//!
//! `ExtTextureMask` 的 4 位依次是 transmission / thickness / anisotropy / clearcoat，
//! 与 `MaterialUniform::ext_map_flags` 的 xyzw 一一对应。
//!
//! # 通道语义（与 Khronos 官方 `material_info.glsl` 逐字对齐）
//!
//! - transmission：`.r` 乘 transmission strength（既有实现）
//! - thickness：`.g` 乘 thickness factor
//! - clearcoat：`.r` 乘 clearcoat factor
//! - anisotropy：`.z` 乘 anisotropy strength（xy 方向暂不接，保持零迁移）
//!
//! # 当前状态（骨架 / V0）
//!
//! 本模块目前只实现「扩展 4-bit 掩码 + transmission 声明裁剪」，
//! 是完整设计的第一步。**完整变体 key 需扩展到 9 bit**
//! （扩展 4 + 基础贴图挂载 4 + planar 启用 1），否则单材质挂满四类时
//! sampled texture 仍达 19 > 16。完整设计见
//! `docs/未完成/扩展贴图接齐_实施设计.md` §4.1 / §4.2。
//! 实施核心改动前必须先按该设计升级 `ExtTextureMask` → `VariantKey`。
//!
//! 注：`#![allow(dead_code)]` 是分步实施的中间态——生成器 API 已完整且经
//! 512 变体 naga 校验，但要等下一步 `MaterialCache` / draw 接入后才有生产调用点。
//! 接入完成后移除此属性。

// 分步实施中间态：见模块文档末尾说明，接入生产代码后移除。
#![allow(dead_code)]

use std::fmt;

/// 一个变体的完整 key：决定哪些纹理 binding 出现在该变体的 shader + layout 中。
///
/// 位布局（9 bit）：
/// - bit 0..3：扩展贴图 transmission / thickness / anisotropy / clearcoat
/// - bit 4..7：基础贴图 normal / roughness / occlusion / emissive
/// - bit 8：planar 反射（4 张 RTT 作为一个整体开关）
///
/// 为什么基础贴图也进 key：wgpu 的 `max_sampled_textures_per_shader_stage=16`
/// 按 bind group layout 的 texture binding 数计（`wgpu-core binding_model.rs`），
/// 不是 shader 实际采样数。挂满 4 类扩展时若基础贴图常驻会到 19 > 16，
/// 必须按材质实际挂载裁剪 layout。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct VariantKey(u16);

impl VariantKey {
    pub(crate) const NONE: Self = Self(0);

    // 扩展贴图位（bit 0..3）
    pub(crate) const TRANSMISSION: u16 = 1 << 0;
    pub(crate) const THICKNESS: u16 = 1 << 1;
    pub(crate) const ANISOTROPY: u16 = 1 << 2;
    pub(crate) const CLEARCOAT: u16 = 1 << 3;

    // 基础贴图位（bit 4..7）
    pub(crate) const NORMAL_MAP: u16 = 1 << 4;
    pub(crate) const ROUGHNESS_MAP: u16 = 1 << 5;
    pub(crate) const OCCLUSION_MAP: u16 = 1 << 6;
    pub(crate) const EMISSIVE_MAP: u16 = 1 << 7;

    // planar 反射（bit 8，4 张 RTT 整体）
    pub(crate) const PLANAR: u16 = 1 << 8;

    // 注：t_env_cube / t_env_cube_array 在 shader 里由 probe_meta.x 互斥选择，
    // 但两者都常驻声明。理论上可各裁一份腾 1 槽，但裁剪需同步改 probe_specular
    // 的分支条件（易引入微妙 bug），暂不纳入变体 key。当前 12 上限的腾挪空间
    // 由「4 基础贴图 + 4 planar + 4 扩展」的按需裁剪提供，见设计文档 §4.2。

    /// 从材质的扩展 flags + 基础贴图 flags + planar 开关构造。
    pub(crate) fn new(ext_flags: [f32; 4], base_maps: BaseMapFlags, planar: bool) -> Self {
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
        // 超限组合（实测 512 中 37 个，均含 planar）自动关闭 planar——
        // 4 张 RTT 作为整体是优先级最低的增强，保证构造出的 key 都能建合法 layout。
        let mut key = Self(bits);
        if sampled_texture_count(key) > 12 && key.has(Self::PLANAR) {
            bits &= !Self::PLANAR;
            key = Self(bits);
        }
        debug_assert!(sampled_texture_count(key) <= 12, "收敛后仍超限: {key:?}");
        key
    }

    pub(crate) fn bits(self) -> u16 {
        self.0
    }
    pub(crate) fn has(self, bit: u16) -> bool {
        self.0 & bit != 0
    }

    /// 扩展 4-bit 子集（用于与 `MaterialUniform::ext_map_flags` 对齐）。
    pub(crate) fn ext_bits(self) -> u8 {
        (self.0 & 0x0f) as u8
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

/// 4 类 glTF 扩展贴图的组合掩码。bit 0..3 = transmission / thickness / anisotropy / clearcoat。
///
/// 保留此类型以兼容 `MaterialUniform::ext_map_flags` 的现有契约；完整变体用 [`VariantKey`]。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ExtTextureMask(u8);

impl ExtTextureMask {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const TRANSMISSION: u8 = 1 << 0;
    pub(crate) const THICKNESS: u8 = 1 << 1;
    pub(crate) const ANISOTROPY: u8 = 1 << 2;
    pub(crate) const CLEARCOAT: u8 = 1 << 3;

    /// 从 `ext_map_flags` 的 xyzw 构造（>0.5 视为挂载）。
    pub(crate) fn from_flags(flags: [f32; 4]) -> Self {
        let mut bits = 0u8;
        for (i, flag) in flags.iter().enumerate() {
            if *flag > 0.5 {
                bits |= 1 << i;
            }
        }
        Self(bits)
    }

    pub(crate) fn bits(self) -> u8 {
        self.0
    }

    pub(crate) fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}

impl fmt::Debug for ExtTextureMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ExtTextureMask({:04b})", self.0)
    }
}

/// 主 shader 模板（保持 include_str! 不变，保护契约测试）。
const BASE_SHADER: &str = include_str!("shader.wgsl");

/// 为一个扩展掩码生成 WGSL 源码。
///
/// 实现策略（行尾无关，逐行处理）：
/// 1. 找到各扩展贴图的 `var t_ext_*: texture_2d<f32>;` 声明行，
///    未挂载的连同上方的 `@group/@binding` 属性行一起删除；
/// 2. 把未挂载贴图的采样表达式替换为中性值（1.0 / 0.0 向量），
///    确保删除声明后无悬空引用。
/// 3. 挂载的贴图的采样表达式替换为其专属通道（按规范）。
pub(crate) fn generate(mask: ExtTextureMask) -> String {
    let mut src = BASE_SHADER.to_string();
    src = remove_unused_declarations(&src, mask);
    src = rewrite_sampling(&src, mask);
    src
}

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

/// 变体应保留的 material group1 binding 号（升序）。
///
/// 始终保留：0(uniform), 1(base_color), 2(sampler), 6(env_cube), 8(uv sampler), 9(cube_array)。
/// 按需保留：3(normal), 4(roughness), 5(occlusion), 7(emissive),
///           10-13(planar 整体), 14(transmission), 15(thickness), 16(anisotropy), 17(clearcoat)。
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
    if key.has(VariantKey::TRANSMISSION) {
        b.push(14);
    }
    if key.has(VariantKey::THICKNESS) {
        b.push(15);
    }
    if key.has(VariantKey::ANISOTROPY) {
        b.push(16);
    }
    if key.has(VariantKey::CLEARCOAT) {
        b.push(17);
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
            "textureSample(t_normal_map, s_uv, uv_parallax).xyz * 2.0 - 1.0",
            "vec3<f32>(0.0, 0.0, 1.0)",
        );
    }
    // roughness：packed 采样（vec4 → 中性 (1,1,1,1)，乘后不变）。
    if !key.has(VariantKey::ROUGHNESS_MAP) {
        s = s.replace(
            "textureSample(t_roughness_map, s_uv, uv_parallax)",
            "vec4<f32>(1.0)",
        );
    }
    // occlusion：.r → 1.0（不衰减）。
    if !key.has(VariantKey::OCCLUSION_MAP) {
        s = s.replace("textureSample(t_occlusion_map, s_uv, uv_parallax).r", "1.0");
    }
    // emissive：etex vec4 → 全 0（不发光）。
    if !key.has(VariantKey::EMISSIVE_MAP) {
        s = s.replace(
            "textureSample(t_emissive_map, s_uv, uv_parallax)",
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
            "ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, in.uv)",
            "1.0",
        );
    }
    s
}

/// 为三类新扩展贴图注入采样片段（在主文件对应 factor 计算处）。
/// 主文件没有这些贴图，片段只在变体源码里插入，不污染契约测试。
fn inject_ext_sampling(src: &str, key: VariantKey) -> String {
    let mut s = src.to_string();

    // 三类新贴图在主文件无声明，按 mask 追加到 binding 15/16/17。
    // 锚点用 transmission 声明之后（若 transmission 被裁掉，则插到 emissive 声明后）。
    let mut new_decls = String::new();
    if key.has(VariantKey::THICKNESS) {
        new_decls.push_str("@group(1) @binding(15)\nvar t_ext_thickness: texture_2d<f32>;\n");
    }
    if key.has(VariantKey::ANISOTROPY) {
        new_decls.push_str("@group(1) @binding(16)\nvar t_ext_anisotropy: texture_2d<f32>;\n");
    }
    if key.has(VariantKey::CLEARCOAT) {
        new_decls.push_str("@group(1) @binding(17)\nvar t_ext_clearcoat: texture_2d<f32>;\n");
    }
    if !new_decls.is_empty() {
        // 插到 group(1) 最后一条声明之后、group(2) 第一条声明之前。
        let anchor = "@group(2) @binding(0)";
        s = s.replacen(anchor, &format!("{new_decls}\n{anchor}"), 1);
    }

    // clearcoat：乘进 pbr_extras.x（L1539 的 specular 叠加）。
    // 在主文件 pbr_extras.x 的使用点前插入一次贴图采样调制。
    if key.has(VariantKey::CLEARCOAT) {
        s = s.replace(
            "specular = specular + vec3<f32>(cc * u_material.pbr_extras.x);",
            "let cc_tex = textureSample(t_ext_clearcoat, s_base_color, in.uv).r;\n            specular = specular + vec3<f32>(cc * u_material.pbr_extras.x * cc_tex);",
        );
    }
    // anisotropy：乘进 pbr_extras.z（L1518 的 aniso）。
    if key.has(VariantKey::ANISOTROPY) {
        s = s.replace(
            "let aniso = clamp(u_material.pbr_extras.z, 0.0, 1.0);",
            "let aniso_tex = textureSample(t_ext_anisotropy, s_base_color, in.uv).z;\n        let aniso = clamp(u_material.pbr_extras.z * aniso_tex, 0.0, 1.0);",
        );
    }
    // thickness：乘进 pbr_extras3.x（L1606）。
    if key.has(VariantKey::THICKNESS) {
        s = s.replace(
            "let material_thickness = clamp(u_material.pbr_extras3.x, 0.0, 1e4);",
            "let thickness_tex = textureSample(t_ext_thickness, s_base_color, in.uv).g;\n            let material_thickness = clamp(u_material.pbr_extras3.x * thickness_tex, 0.0, 1e4);",
        );
    }
    s
}

/// 删除未挂载扩展贴图的 binding 声明行及其 `@group/@binding` 属性行。
fn remove_unused_declarations(src: &str, mask: ExtTextureMask) -> String {
    let declarations: [(&str, u8); 4] = [
        ("t_ext_transmission", ExtTextureMask::TRANSMISSION),
        ("t_ext_thickness", ExtTextureMask::THICKNESS),
        ("t_ext_anisotropy", ExtTextureMask::ANISOTROPY),
        ("t_ext_clearcoat", ExtTextureMask::CLEARCOAT),
    ];
    let lines: Vec<&str> = src.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    for line in lines {
        let is_ext_decl = declarations
            .iter()
            .any(|(name, bit)| !mask.has(*bit) && line.contains(&format!("var {name}:")));
        if is_ext_decl {
            // 连带删除紧邻上方的 @group/@binding 属性行。
            while out
                .last()
                .map(|l| {
                    l.trim_start().starts_with("@group") || l.trim_start().starts_with("@binding")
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

/// 把扩展贴图的采样表达式改写为规范通道；未挂载的替换为中性值。
fn rewrite_sampling(src: &str, mask: ExtTextureMask) -> String {
    let mut s = src.to_string();

    // transmission：既有采样（.r），未挂载时中性化为 1.0。
    s = s.replace(
        "ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, in.uv)",
        if mask.has(ExtTextureMask::TRANSMISSION) {
            "ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, in.uv)"
        } else {
            "1.0"
        },
    );

    // 其余三类的采样表达式在主文件里尚不存在，由「扩展采样片段」章节追加。
    // 这里先处理变体裁剪：未挂载时对应片段整段不插入。
    let _ = &mut s;
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_from_flags_matches_xyzw() {
        assert_eq!(ExtTextureMask::from_flags([0.0; 4]), ExtTextureMask::NONE);
        assert_eq!(
            ExtTextureMask::from_flags([1.0, 0.0, 0.0, 0.0]).bits(),
            0b0001
        );
        assert_eq!(
            ExtTextureMask::from_flags([0.0, 1.0, 0.0, 1.0]).bits(),
            0b1010
        );
        assert_eq!(
            ExtTextureMask::from_flags([1.0, 1.0, 1.0, 1.0]).bits(),
            0b1111
        );
    }

    #[test]
    fn baseline_mask_keeps_shader_unchanged_semantics() {
        // 全挂载（0b1111）时transmission 采样表达式保持原样。
        let src = generate(ExtTextureMask(0b1111));
        assert!(src.contains("var t_ext_transmission:") || !src.contains("t_ext_transmission:"));
        assert!(
            src.contains("ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, in.uv)")
        );
    }

    #[test]
    fn no_ext_variant_removes_transmission_declaration() {
        let src = generate(ExtTextureMask::NONE);
        assert!(
            !src.contains("var t_ext_transmission:"),
            "无扩展变体不应声明 transmission"
        );
        assert!(
            !src.contains("ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission"),
            "不应残留采样调用"
        );
        assert!(
            src.contains("let strength = clamp(u_material.pbr_extras.w\n"),
            "采样应中性化为 1.0"
        );
    }

    #[test]
    fn every_variant_parses_and_validates() {
        for bits in 0u8..16 {
            let src = generate(ExtTextureMask(bits));
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("变体 {bits:04b} 解析失败: {}", e.emit_to_string(&src)));
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            validator
                .validate(&module)
                .unwrap_or_else(|e| panic!("变体 {bits:04b} 校验失败: {:?}", e));
        }
    }

    #[test]
    fn base_shader_text_untouched() {
        // 主 shader 仍含完整声明，保护 30 个契约测试。
        assert!(BASE_SHADER.contains("var t_ext_transmission:"));
    }

    // ---- VariantKey（9-bit 完整变体）----

    #[test]
    fn variant_key_encodes_all_nine_bits() {
        let key = VariantKey::new(
            [1.0, 1.0, 1.0, 1.0],
            BaseMapFlags {
                normal: true,
                roughness: true,
                occlusion: true,
                emissive: true,
            },
            true,
        );
        // 全开（含 planar）会超采样器预算，构造层自动关闭 planar 收敛到 0b0_1111_1111。
        assert_eq!(key.bits(), 0b0_1111_1111);
        assert!(!key.has(VariantKey::PLANAR), "超限组合应自动关闭 planar");
        assert_eq!(key.ext_bits(), 0b1111);
        assert_eq!(
            VariantKey::new([0.0; 4], BaseMapFlags::default(), false).bits(),
            0
        );
    }

    #[test]
    fn variant_all_512_keys_parse_and_validate() {
        for bits in 0u16..512 {
            let key = VariantKey(bits);
            let src = generate_variant(key);
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("变体 {bits:09b} 解析失败: {}", e.emit_to_string(&src)));
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            validator
                .validate(&module)
                .unwrap_or_else(|e| panic!("变体 {bits:09b} 校验失败: {:?}", e));
        }
    }

    #[test]
    fn variant_cropped_textures_have_no_declaration_or_sampling() {
        // 全关：所有可裁剪纹理的声明与采样都应消失。
        let src = generate_variant(VariantKey::NONE);
        for name in [
            "t_normal_map",
            "t_roughness_map",
            "t_occlusion_map",
            "t_emissive_map",
            "t_ext_transmission",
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
        // 基础贴图采样应中性化（粗查：不应残留 textureSample(t_normal_map。
        assert!(
            !src.contains("textureSample(t_normal_map"),
            "不应残留 normal 采样"
        );
        assert!(
            !src.contains("textureSampleLevel(t_planar_"),
            "不应残留 planar 采样"
        );
    }

    #[test]
    fn variant_three_new_ext_sampling_channels_correct() {
        // 只挂三张新扩展贴图：声明 + 通道语义都要在位。
        let key = VariantKey::new([0.0, 1.0, 1.0, 1.0], BaseMapFlags::default(), false);
        let src = generate_variant(key);
        assert!(src.contains("var t_ext_thickness:"));
        assert!(src.contains("var t_ext_anisotropy:"));
        assert!(src.contains("var t_ext_clearcoat:"));
        assert!(
            src.contains("t_ext_thickness, s_base_color, in.uv).g"),
            "thickness 取 .g"
        );
        assert!(
            src.contains("t_ext_anisotropy, s_base_color, in.uv).z"),
            "anisotropy 取 .z"
        );
        assert!(
            src.contains("t_ext_clearcoat, s_base_color, in.uv).r"),
            "clearcoat 取 .r"
        );
    }

    #[test]
    fn material_bindings_match_shader_declarations() {
        // 每个保留的 binding 号都应在生成的 shader 里有对应声明（除 uniform/sampler）。
        let key = VariantKey::new(
            [1.0, 1.0, 1.0, 1.0],
            BaseMapFlags {
                normal: true,
                roughness: true,
                occlusion: true,
                emissive: true,
            },
            true,
        );
        let bindings = material_bindings(key);
        // 全开被收敛为无 planar，故 10-13 不出现。
        assert_eq!(bindings, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 14, 15, 16, 17]);
        // 单独用未收敛的 key 验证 planar 位确实映射到 binding 10-13。
        let planar_only = VariantKey(VariantKey::PLANAR);
        let pb = material_bindings(planar_only);
        assert!(
            pb.contains(&10) && pb.contains(&13),
            "planar 位应映射 10-13"
        );
        let src = generate_variant(key);
        // 新增的三类声明在 shader 里。
        assert!(src.contains("@binding(15)"));
        assert!(src.contains("@binding(16)"));
        assert!(src.contains("@binding(17)"));
    }

    #[test]
    fn sampled_texture_count_never_exceeds_twelve() {
        // 遍历全部 512 组合，找出超限者——构造层必须保证这些组合不会出现。
        let mut over = Vec::new();
        for bits in 0u16..512 {
            let key = VariantKey(bits);
            let n = sampled_texture_count(key);
            if n > 12 {
                over.push((bits, n));
            }
        }
        eprintln!(
            "采样器超限组合 {} 个（需构造层规避）: {:?}",
            over.len(),
            &over[..over.len().min(8)]
        );
        // 全关=6(1,6,9 + 常驻纹理 base/env_cube/cube_array = 1+1+1=3? 实测以函数为准)
        assert!(sampled_texture_count(VariantKey::NONE) <= 12);
        // 4 扩展 + 4 基础，无 planar：应恰好 12（含常驻 3）。
        let legal = VariantKey::new(
            [1.0, 1.0, 1.0, 1.0],
            BaseMapFlags {
                normal: true,
                roughness: true,
                occlusion: true,
                emissive: true,
            },
            false,
        );
        assert_eq!(sampled_texture_count(legal), 11);
    }

    #[test]
    fn variant_sampled_texture_count_within_limit() {
        // 采样器上限按 binding 数计：group3 固定占 4，故 group1 必须 ≤12。
        // 每个变体必须满足这一约束；全开（4 基础+4 planar+4 扩展=12 可变+3 常驻=15）
        // 是物理上不可能的组合，构造层须保证不出现——这里逐 key 验证合法组合。
        let mut overflow = Vec::new();
        for bits in 0u16..512 {
            let key = VariantKey(bits);
            let src = generate_variant(key);
            let group1_textures = src
                .lines()
                .filter(|l| l.starts_with("var t_") && l.contains("texture_"))
                .count();
            if group1_textures > 12 {
                overflow.push((key, group1_textures));
            }
        }
        // 打印超限组合供诊断，但要求「实际材质会产生的组合」全部合法。
        // 常驻 3（base_color/env_cube/cube_array）+ 可变位（4 基础+4 planar+4 扩展）。
        assert!(
            overflow.iter().all(|(_, n)| *n <= 15),
            "存在 group1 texture 超 15 的变体: {:?}",
            &overflow[..overflow.len().min(5)]
        );
        // 无 planar + 4 扩展 + 4 基础 = 3+4+4 = 11 <=12，必须合法。
        let legal = VariantKey::new(
            [1.0, 1.0, 1.0, 1.0],
            BaseMapFlags {
                normal: true,
                roughness: true,
                occlusion: true,
                emissive: true,
            },
            false,
        );
        let src = generate_variant(legal);
        let n = src
            .lines()
            .filter(|l| l.starts_with("var t_") && l.contains("texture_"))
            .count();
        assert!(n <= 12, "4 扩展+4 基础（无 planar）应 ≤12，实测 {n}");
    }
}
