//! `KHR_materials_retroreflection` 的**渲染侧**契约（B2）。
//!
//! 算法真源是 `glTF-Sample-Renderer` 的三段：
//!
//! * `material_info.glsl:345-353`：`factor = retroreflectionFactor`，有图时
//!   再乘 `texture(retroreflectionTexture, ·).r`（通道是 **.r**，与漫透射
//!   强度图的 `.a` 不同）；
//! * `pbr.frag:338`：`vec3 v_retro = normalize(reflect(-v, n));`
//! * `pbr.frag:423-443`：只改**镜面 IBL**，`mix(原值, retro 值, factor)`；
//!   直接光一项都不动。
//!
//! 两次反射抵消：`getIBLRadianceGGX(n, v_retro, ·)` 内部再取
//! `reflect(-v_retro, n)` → 回到 `v`，等价于「沿视线方向采环境」。
//!
//! 这个扩展的失效模式特别隐蔽：把 `v` 写成 `n`（退化成镜面直反射）、
//! 把 mix 权重写反（`(1-factor)`）、或去改直接光，**全都能编译、都出图**，
//! 只是物理意义完全不对。而 `TrafficCone` 单模型的对照图差异又很弱
//! （相机远、锥体只占几十像素），肉眼看不出来 —— 所以这里把每一处锚成字符串。

use r3e_core::scene_material::PbrExtras;
use r3e_render::MaterialUniform;

const SHADER: &str = include_str!("../src/shader.wgsl");
const VARIANTS: &str = include_str!("../src/shader_variants.rs");
/// B3 起注入函数搬到这里（`shader_variants` 的行数门禁）。
const INJECT: &str = include_str!("../src/shader_variants_inject.rs");
const MATERIAL: &str = include_str!("../src/renderer/material.rs");

fn find_in(src: &str, needle: &str) -> usize {
    src.find(needle)
        .unwrap_or_else(|| panic!("找不到 {needle:?}"))
}

#[test]
fn pack_puts_the_factor_in_the_spare_lane_of_the_seventh_group() {
    // `retroreflectionFactor` 不新开 uniform 字段：`PbrExtras::pack()` 的第 7 组
    // 原本只有 x（薄膜厚度下界）有含义，y/z/w 一直空着，正好借 y。
    // 借用而不是新增 vec4 的理由是 `MaterialUniform` 尺寸（1200 字节）已由
    // B2 的贴图槽位撑到位，少涨 16 字节是白拿的。
    let extras = PbrExtras {
        retroreflection: 0.7,
        ..PbrExtras::default()
    };
    let packed = extras.pack();
    assert_eq!(packed.6[1], 0.7, "第 7 组的 y 是回反射强度");
    assert_eq!(
        packed.6[0],
        PbrExtras::default().pack().6[0],
        "x 仍是薄膜厚度下界，不许被挪动"
    );
    assert_eq!([packed.6[2], packed.6[3]], [0.0, 0.0], "z / w 仍空");

    // 缺省必须中性：factor=0 → mix 权 0 → 与未实现该扩展逐像素一致。
    assert_eq!(PbrExtras::default().pack().6[1], 0.0);

    // 非有限值收敛成 0（不是 NaN）：否则 `if rr_mix > 0.0` 在 NaN 下为假、
    // `mix(·, ·, NaN)` 会污染整条 IBL 路径。
    assert_eq!(
        PbrExtras {
            retroreflection: f32::NAN,
            ..PbrExtras::default()
        }
        .pack()
        .6[1],
        0.0
    );
    // 上界 1：`retroreflectionFactor` 规范定义域是 [0, 1]。
    assert_eq!(
        PbrExtras {
            retroreflection: 4.0,
            ..PbrExtras::default()
        }
        .pack()
        .6[1],
        1.0
    );

    // `is_neutral` 必须认得这个字段：否则场景 JSON 会把「factor=0.5」的材质
    // 当成中性省掉整个 extras 段，渲染时退回无回反射。
    assert!(PbrExtras::default().is_neutral());
    assert!(!extras.is_neutral());
}

#[test]
fn default_uniform_closes_the_effect() {
    // 零迁移锚点：默认材质 `pbr_extras7.y = 0`（mix 权 0）且挂载标志全 0。
    // x 仍是薄膜默认 100nm —— 一并断言，防止「借 y 时把 x 也顺手清了」。
    let uniform = MaterialUniform::build([1.0; 4], 0.0, 0.5, [0.0; 3], false);
    assert_eq!(uniform.pbr_extras7, [100.0, 0.0, 0.0, 0.0]);
    assert_eq!(uniform.ext_map_flags4, [0.0; 4]);
}

#[test]
fn the_map_flag_rides_in_ext_map_flags4_z() {
    // 15 个扩展贴图标志的排布是「bit 序 = 槽位序」，最后三个进 flags4.xyz。
    // 回反射是第 15 个（下标 14）→ flags4.z。写错位会让着色器去采样
    // 我们垫的白图，或者干脆不采样。
    // B4 起逐槽解析搬进了 `material_ext_maps::resolve_ext_maps` 的表：
    // 标志位不再由 `ext_rr_flag` 这类具名变量组装，而是「表下标 = 标志下标」。
    const EXT_MAPS: &str = include_str!("../src/renderer/material_ext_maps.rs");
    let maps_compact: String = EXT_MAPS.split_whitespace().collect();
    assert!(
        maps_compact.contains("data.ext_retroreflection_texture,"),
        "必须取 MaterialData 上的回反射图"
    );
    assert!(
        maps_compact.contains("TextureColorSpace::Linear,"),
        "回反射强度图必须按线性解码"
    );
    // 表顺序 = 标志顺序：回反射是第 15 行（下标 14）。
    let table_start = EXT_MAPS.find("let table").expect("找不到槽位表");
    let rr_row = EXT_MAPS
        .find("data.ext_retroreflection_texture,")
        .expect("表里缺回反射行");
    let slot_index = EXT_MAPS[table_start..rr_row].matches("data.ext_").count();
    assert_eq!(slot_index, 14, "回反射必须是表里的第 15 行");
    // flags4 = [12, 13, 14, w]，第三格就是回反射。第四格从 B3 起被逐槽 UV 位图占用。
    let compact: String = MATERIAL.split_whitespace().collect();
    assert!(
        compact.contains("ext_flags[12],ext_flags[13],ext_flags[14],"),
        "回反射标志应落在 ext_map_flags4.z"
    );
}

#[test]
fn the_texture_occupies_binding_twenty_eight() {
    // 扩展贴图槽位 14..28 已排满，回反射接在最后（28）。
    // binding 号必须与 `material_layout::MAX_MATERIAL_BINDING` 和 bind group 一致，
    // 否则 wgpu 报「layout 与 bind group 不匹配」。
    let compact: String = VARIANTS.split_whitespace().collect();
    assert!(
        compact.contains("(VariantKey::RETROREFLECTION,28,\"t_ext_retroreflection\")"),
        "回反射强度图应占 binding 28"
    );
    assert!(
        compact.contains("constRETROREFLECTION:u32=1<<14;"),
        "第十五位扩展贴图位"
    );
    let layout = include_str!("../src/renderer/material_layout.rs");
    assert!(
        layout.contains("const MAX_MATERIAL_BINDING: u32 = 30;"),
        "B4 把上限推到 30（散射的两张图占 29/30）"
    );
    let compact_mat: String = MATERIAL.split_whitespace().collect();
    assert!(
        compact_mat.contains("tex_entry(14+iasu32,view)"),
        "bind group 按表循环填 14..=30，回反射在其中第 28 号"
    );
}

#[test]
fn the_algorithm_lives_only_in_the_variant() {
    // 零迁移由**构造**保证，不是由分支保证：B1 实测「主 shader 常驻一段
    // `if factor > 0` 的算术」会让无关资产差 1 LSB（驱动重排指令 / FMA 配对）。
    // 所以主文件只留一行没有读者的锚点，naga 整段消掉。
    for needle in [
        "rr_tex",
        "retro_spec",
        "retro_dir",
        "t_ext_retroreflection",
        "env_radiance(retro",
    ] {
        assert!(
            !SHADER.contains(needle),
            "主 shader 里不该出现 {needle:?} —— 那会漂移不含该扩展的资产"
        );
    }
    assert_eq!(
        SHADER
            .matches("let rr_mix = u_material.pbr_extras7.y;")
            .count(),
        1,
        "主 shader 只该有这一个锚点，多一处就是算法漏回主文件了"
    );

    // 注入必须锚在这两处原文上（一字不差，否则 replace 静默失效）：
    // ① 参数行（变体里改成「× 贴图 .r」）；
    assert!(VARIANTS.contains("\"let rr_mix = u_material.pbr_extras7.y;\""));
    assert!(
        VARIANTS.contains("let rr_mix = clamp(u_material.pbr_extras7.y * rr_tex, 0.0, 1.0);"),
        "变体必须把因子乘上图值并夹到 [0,1]"
    );
    // ② 镜面 IBL 的那一行（算法只能挂在它后面，换采样方向再 mix）。
    assert!(SHADER.contains("var specular_ibl = env_specular * (f0 * ab.x + ab.y);"));
}

#[test]
fn ibl_sample_direction_swaps_and_mixes_by_factor() {
    // 参考：`v_retro = reflect(-v, n)`，`getIBLRadianceGGX(n, v_retro, ·)`
    // 内部再反射一次回到 `v` —— 净效果是「沿视线采环境」，物理上光沿原路返回。
    // 本仓的等价写法：方向取 `mix(v, n, r²)`（粗糙度拉向法线，与正面同口径），
    // 系数复用同一个 split-sum `ab`（`v → v_retro` 下 n·v 不变）。
    let dir = find_in(INJECT, "let retro_dir = mix(v, n, roughness * roughness);");
    let spec = find_in(
        INJECT,
        "let retro_spec = env_radiance(retro_dir, roughness) * (f0 * ab.x + ab.y);",
    );
    let mix = find_in(
        INJECT,
        "specular_ibl = mix(specular_ibl, retro_spec, rr_mix);",
    );
    assert!(dir < spec, "先定方向，再采辐照");
    assert!(spec < mix, "先算 retro 值，再 mix 回原值");

    // 门控必须留在注入片段里（`if rr_mix > 0.0`），这样「挂了图但因子 0」
    // 的材质一分钱不算 —— 变体本身已经由因子决定要不要建，双保险。
    assert!(INJECT.contains("if rr_mix > 0.0 {"));

    // 直接光一段都不许改：参考实现的注释明确「只影响 IBL」。
    assert!(
        !VARIANTS.contains("retro")
            || !VARIANTS
                .contains("let lit = (diffuse + specular) * radiance * ndl * shadow + retro"),
        "回反射不得混进直接光那一项"
    );
    // 算法注入必须排在贴图注入之后：贴图注入会改写 `rr_mix`，
    // 算法读的是改好的（已乘 .r）值 —— 顺序反了等于丢掉强度图。
    let tex_call = find_in(VARIANTS, "src = inject_ext_sampling(&src, key);");
    let fs_call = find_in(VARIANTS, "src = inject::retroreflection(&src, key);");
    assert!(
        tex_call < fs_call,
        "`inject_retroreflection` 必须在 `inject_ext_sampling` 之后调用"
    );
}

#[test]
fn the_factor_enters_material_identity() {
    // `pbr_extras_bits` 是 8 组全量进身份的，回反射借的是第 7 组的 y ——
    // 也就是说「因子不同」的两份材质会自动分到两个 bind group，
    // 不需要额外改 `SceneMaterialKey`。这条断言是那个「自动」的依据。
    let src = include_str!("../src/pbr.rs");
    // B4 起 9 组（散射颜色新开第 9 组），回反射仍在第 7 组。
    assert!(
        src.contains("pbr_extras_bits: [[u32; 4]; 9],"),
        "身份必须覆盖 9 组 extras（回反射在第 7 组）"
    );
    assert!(
        src.contains("self.pbr_extras_bits == other.pbr_extras_bits"),
        "Extras 必须参与 Eq"
    );
}
