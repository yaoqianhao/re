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

use std::fmt;

/// 4 类 glTF 扩展贴图的组合掩码。bit 0..3 = transmission / thickness / anisotropy / clearcoat。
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

    // 步骤 1：删除未挂载的贴图声明（连带属性行）。
    src = remove_unused_declarations(&src, mask);

    // 步骤 2：替换采样表达式。已挂载的保留/规范化，未挂载的中性化。
    src = rewrite_sampling(&src, mask);

    src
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
        let is_ext_decl = declarations.iter().any(|(name, bit)| {
            !mask.has(*bit) && line.contains(&format!("var {name}:"))
        });
        if is_ext_decl {
            // 连带删除紧邻上方的 @group/@binding 属性行。
            while out
                .last()
                .map(|l| l.trim_start().starts_with("@group") || l.trim_start().starts_with("@binding"))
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
        assert_eq!(ExtTextureMask::from_flags([1.0, 0.0, 0.0, 0.0]).bits(), 0b0001);
        assert_eq!(ExtTextureMask::from_flags([0.0, 1.0, 0.0, 1.0]).bits(), 0b1010);
        assert_eq!(ExtTextureMask::from_flags([1.0, 1.0, 1.0, 1.0]).bits(), 0b1111);
    }

    #[test]
    fn baseline_mask_keeps_shader_unchanged_semantics() {
        // 全挂载（0b1111）时transmission 采样表达式保持原样。
        let src = generate(ExtTextureMask(0b1111));
        assert!(src.contains("var t_ext_transmission:") || !src.contains("t_ext_transmission:"));
        assert!(src.contains("ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission, in.uv)"));
    }

    #[test]
    fn no_ext_variant_removes_transmission_declaration() {
        let src = generate(ExtTextureMask::NONE);
        assert!(!src.contains("var t_ext_transmission:"), "无扩展变体不应声明 transmission");
        assert!(!src.contains("ext_tex_factor(u_material.ext_map_flags.x, t_ext_transmission"), "不应残留采样调用");
        assert!(src.contains("let strength = clamp(u_material.pbr_extras.w\n"), "采样应中性化为 1.0");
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
}
