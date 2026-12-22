//! `shader_variants` 的单元测试（拆出主文件以守住 800 行门禁）。
//!
//! 与主文件同模块树：`use super::*` 才能摸到 `pub(crate)` 的 `VariantKey`/`EXT_SLOTS`。

use super::*;
use crate::renderer::material_layout::main_material_bindings;

/// 全开扩展的 flags（14 个槽都挂图）。
const ALL_EXT: [f32; 17] = [1.0; 17];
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

// ---- VariantKey（22-bit 完整变体）----

#[test]
fn variant_key_bit_layout_is_twenty_eight_bits() {
    assert_eq!(VariantKey::NORMAL_MAP, 1 << 15);
    assert_eq!(VariantKey::PLANAR, 1 << 19);
    // B1 / B2 / B3：算法位（漫透射、回反射、顶点色、第二套 UV）不占贴图槽，
    // 全部在 EXT_MASK 之外。
    assert_eq!(VariantKey::DIFFUSE_TRANSMISSION_FS, 1 << 20);
    assert_eq!(VariantKey::RETROREFLECTION_FS, 1 << 21);
    assert_eq!(VariantKey::VERTEX_COLOR_FS, 1 << 22);
    assert_eq!(VariantKey::TEXCOORD_1_FS, 1 << 23);
    // B4：两张散射贴图只能排到 24/25（15..19 是基础贴图与 planar，20..23 是算法位），
    // 算法位再往上一位。
    assert_eq!(VariantKey::SCATTER_STRENGTH_TEX, 1 << 24);
    assert_eq!(VariantKey::MULTISCATTER_COLOR_TEX, 1 << 25);
    assert_eq!(VariantKey::SCATTER_FS, 1 << 26);
    // B5：逐贴图环绕模式是算法位，排在散射之后。
    assert_eq!(VariantKey::WRAP_TEX, 1 << 27);
    assert_eq!(
        VariantKey::EXT_MASK,
        0x7fff | (1 << 24) | (1 << 25),
        "扩展贴图掩码 = 连续十五位 + B4 的两张散射图"
    );
    for fs_bit in [
        VariantKey::DIFFUSE_TRANSMISSION_FS,
        VariantKey::RETROREFLECTION_FS,
        VariantKey::VERTEX_COLOR_FS,
        VariantKey::TEXCOORD_1_FS,
        VariantKey::SCATTER_FS,
        VariantKey::WRAP_TEX,
    ] {
        assert_eq!(
            VariantKey::EXT_MASK & fs_bit,
            0,
            "算法位不在扩展贴图掩码里（否则会被当成贴图槽）"
        );
    }
    assert_eq!(VariantKey::ALL_BITS, 0x1fffffff, "二十九位刚好占满");
    // 扩展位与 EXT_SLOTS 一一对应，binding 号从 14 连续排。
    for (i, (bit, binding, _)) in EXT_SLOTS.iter().enumerate() {
        // 前 15 个位与下标一致；B4 的两项跳到 24/25（见 `VariantKey::EXT_BITS`）。
        let expect = if i < 15 { 1 << i } else { 1 << (24 + (i - 15)) };
        assert_eq!(*bit, expect, "第 {i} 个扩展位的 bit 号错了");
        assert_eq!(*binding, 14 + i as u32, "第 {i} 个扩展槽的 binding 号错了");
    }
}

#[test]
fn variant_key_encodes_all_ext_bits() {
    // 十五个扩展位全挂、无基础贴图：3 常驻 + 15 扩展 = 18 > 12，必须收敛。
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
        VariantKey::new([0.0; 17], BaseMapFlags::default(), false).bits(),
        0
    );
    // 只开 transmission：key 有该位但不需要变体（主 layout 已含 binding 14）。
    let one = |i: usize| {
        let mut f = [0.0; 17];
        f[i] = 1.0;
        f
    };
    let t = VariantKey::new(one(0), BaseMapFlags::default(), false);
    assert!(t.has(VariantKey::TRANSMISSION));
    assert!(!t.needs_variant(), "transmission 单独不应触发变体");
    // 只开 specular：要变体。
    let sp = VariantKey::new(one(4), BaseMapFlags::default(), false);
    assert!(sp.needs_variant());
    assert_eq!(
        material_bindings(sp),
        vec![0, 1, 2, 6, 8, 9, 11, 12, 13, 18, 39]
    );
    // 只开 clearcoatNormal：binding 25，也是变体。
    let cn = VariantKey::new(one(11), BaseMapFlags::default(), false);
    assert!(cn.needs_variant());
    assert_eq!(
        material_bindings(cn),
        vec![0, 1, 2, 6, 8, 9, 11, 12, 13, 25, 39]
    );
}

/// 取一组有代表性的 key：单一位、两两组合、以及几组真实材质会出现的组合。
/// 20 位共 1048576 种，全量跑 naga 校验太慢；这里覆盖「所有生成器会分支的
/// 组合模式」——注入是逐位的字符串替换，逐位独立，单点 + 两两已能锁死。
fn representative_keys() -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    out.push(0);
    // 单一位全扫（含 B1 漫透射 / B2 回反射 / B3 顶点色与第二套 UV / B4 散射的算法位）
    for i in 0..28 {
        out.push(1 << i);
    }
    // 扩展位两两组合（14*13/2 = 91）
    for a in 0..14 {
        for b in (a + 1)..14 {
            out.push((1 << a) | (1 << b));
        }
    }
    // 扩展位 + 基础贴图全开（bit 14..17 = 0x3C000）的组合，每类扩展单独来一次
    for a in 0..14 {
        out.push((1 << a) | 0x3c000);
    }
    // B1：漫透射「有因子 + 有/无两张贴图」的四种真实组合
    let dt_fs = VariantKey::DIFFUSE_TRANSMISSION_FS;
    for tex in [
        0,
        VariantKey::DIFFUSE_TRANSMISSION,
        VariantKey::DIFFUSE_TRANSMISSION_COLOR,
    ] {
        out.push(dt_fs | tex);
        out.push(dt_fs | tex | 0x3c000);
    }
    // B3：顶点色 / 第二套 UV 与真实材质组合（这两位的材质侧形态）
    let vc = VariantKey::VERTEX_COLOR_FS;
    let uv1 = VariantKey::TEXCOORD_1_FS;
    for extra in [
        0,
        VariantKey::NORMAL_MAP,
        VariantKey::EMISSIVE_MAP,
        VariantKey::RETROREFLECTION,
        VariantKey::DIFFUSE_TRANSMISSION_FS,
    ] {
        out.push(vc | extra);
        out.push(uv1 | extra);
        out.push(vc | uv1 | extra);
        out.push(vc | uv1 | extra | 0x3c000);
    }
    // B4：散射的真实形态 —— 有因子没图、只有一张图、两张都有、外加基础贴图；体积模式那一支的厚度贴图采样由末尾 `ALL_BITS` 覆盖。
    let sc = VariantKey::SCATTER_FS;
    for tex in [
        0,
        VariantKey::SCATTER_STRENGTH_TEX,
        VariantKey::MULTISCATTER_COLOR_TEX,
        VariantKey::SCATTER_STRENGTH_TEX | VariantKey::MULTISCATTER_COLOR_TEX,
        VariantKey::TRANSMISSION,
    ] {
        out.push(sc | tex);
        out.push(sc | tex | 0x3c000);
    }
    // 散射 + 漫透射同挂（规范禁止，但坏资产可能同时写，不能崩）
    out.push(sc | VariantKey::DIFFUSE_TRANSMISSION_FS);
    // C-2：漫透射 + volume 厚度耦合 —— thickness 贴图在 / 不在两种形态，
    // 外加与透射同挂（此时透射分支的 material_thickness 也取同一张图）。
    out.push(dt_fs | VariantKey::THICKNESS);
    out.push(dt_fs | VariantKey::THICKNESS | VariantKey::TRANSMISSION);
    out.push(dt_fs | VariantKey::THICKNESS | 0x3c000);
    // B5：环绕模式与真实材质形态组合 —— 基础五图、每类扩展图、第二套 UV、散射图。
    let wr = VariantKey::WRAP_TEX;
    out.push(wr | 0x3c000);
    out.push(wr | VariantKey::TEXCOORD_1_FS | 0x3c000);
    out.push(wr | VariantKey::EXT_MASK | VariantKey::TRANSMISSION);
    out.push(wr | VariantKey::SCATTER_FS | VariantKey::SCATTER_STRENGTH_TEX);
    // 全开
    out.push(VariantKey::ALL_BITS);
    out.sort_unstable();
    out.dedup();
    out
}

#[test]
fn variant_all_representative_keys_parse_and_validate() {
    for bits in representative_keys() {
        let key = VariantKey(bits);
        let src = generate_variant(key);
        let module = naga::front::wgsl::parse_str(&src)
            .unwrap_or_else(|e| panic!("变体 {bits:027b} 解析失败: {}", e.emit_to_string(&src)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("变体 {bits:027b} 校验失败: {:?}", e));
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
        "t_planar",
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
        !src.contains("textureSampleLevel(t_planar,"),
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
    let key = VariantKey(VariantKey::EXT_MASK); // 十二个扩展位全开（绕过收敛直接构 key）
    let src = generate_variant(key);
    let cases = [
        (VariantKey::TRANSMISSION, ".r"),
        (VariantKey::THICKNESS, ".g"),
        (VariantKey::CLEARCOAT, ".r"),
        // 各向异性现在整张采样：RG 给方向、B 给强度。
        (VariantKey::ANISOTROPY, ".rg"),
        (VariantKey::SPECULAR, ".a"),
        (VariantKey::SPECULAR_COLOR, ".rgb"),
        (VariantKey::SHEEN_COLOR, ".rgb"),
        (VariantKey::SHEEN_ROUGHNESS, ".a"),
        (VariantKey::IRIDESCENCE, ".r"),
        (VariantKey::IRIDESCENCE_THICKNESS, ".g"),
        (VariantKey::CLEARCOAT_ROUGHNESS, ".g"),
        (VariantKey::CLEARCOAT_NORMAL, ".xyz"),
        // B1：强度图取 A（不是 .r），颜色图取 RGB。参考 material_info.glsl:366/370。
        (VariantKey::DIFFUSE_TRANSMISSION, ".a"),
        (VariantKey::DIFFUSE_TRANSMISSION_COLOR, ".rgb"),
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
        // 按字符切（源码里有中文注释，按字节切会落在多字节字符中间）。
        let tail: String = src[idx..].chars().take(260).collect();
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
    // 散射的两张图只在 `SCATTER_FS` 的变体里采样（它们与算法一起注入），
    // 所以这里把算法位也打开，才覆盖得到它们。
    let key = VariantKey(VariantKey::EXT_MASK | VariantKey::SCATTER_FS);
    let src = generate_variant(key);
    for (bit, _, name) in EXT_SLOTS {
        if *bit == VariantKey::TRANSMISSION {
            continue;
        }
        let idx = src
            .find(&format!("textureSample({name}"))
            .unwrap_or_else(|| panic!("{name} 没有采样"));
        // 按字符取窗口：源码含中文注释，按字节切会切在多字节字符中间。
        let tail: String = src[idx..].chars().take(200).collect();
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
    // 14 扩展 + 4 基础 + 常驻 6 个条目 = 24；收敛后只少掉被降级的扩展位。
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
    // 单独验证 planar 位映射到 binding 10（一张 4 层 D2Array，不再是 10-13 四张）。
    let pb = material_bindings(VariantKey(VariantKey::PLANAR));
    assert!(pb.contains(&10), "planar 位应映射 binding 10");
    assert!(
        pb.contains(&13),
        "binding 13 现在是常驻的 s_env 采样器（环境 mip 链专用）"
    );
    assert!(
        pb.contains(&39),
        "sheen 的 Charlie 环境立方体是常驻 binding 39"
    );
}

#[test]
fn raw_keys_can_exceed_budget_but_construction_converges() {
    // 19 位原始 key 里确实存在超预算的组合（14 扩展 + 4 基础 + planar
    // 最多 25 张纹理），这正是 `VariantKey::new` 必须收敛的原因。
    // 这条测试存在的意义是：证明下面那条「构造出来的都合法」不是空断言。
    let raw_over = (0u32..0x80000)
        .filter(|b| sampled_texture_count(VariantKey(*b)) > SAMPLED_TEXTURE_BUDGET)
        .count();
    assert!(
        raw_over > 0,
        "原始 key 一个超预算的都没有，收敛逻辑成了死代码"
    );
    // 而任何经 `new()` 收敛的 key 都必须合法。
    for bits in 0u32..0x80000 {
        let flags: [f32; 17] =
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
            "{bits:019b} 收敛后仍超预算: {key:?}"
        );
    }
}

#[test]
fn variant_constructed_keys_always_fit_budget() {
    // 真正会被构造的 key 都经 `VariantKey::new` 收敛，必须全部合法。
    for bits in 0u32..0x80000 {
        let flags: [f32; 17] =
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
            "{bits:019b} 收敛后仍超预算: {key:?}"
        );
    }
}

#[test]
fn diffuse_transmission_algorithms_live_only_in_the_variant() {
    // 零迁移由**构造**保证：主文件里没有这三段算法，只有两条变体注入锚点。
    for needle in [
        "dt_btdf",
        "env_irradiance(-n)",
        "mix(front_ibl, dt_ibl",
        "diffuse = diffuse * (1.0 - clamp(dt_factor",
    ] {
        assert!(
            !BASE_SHADER.contains(needle),
            "主 shader 里不该出现 {needle:?} —— 那会漂移无关资产"
        );
    }
    // 只有「因子 > 0」的变体才注入三处。
    let key = VariantKey::new([0.0; 17], BaseMapFlags::default(), false)
        .with_diffuse_transmission_fs(true);
    assert!(key.needs_variant(), "漫透射必须走变体路径");
    let src = generate_variant(key);
    // ① 正面让位
    assert!(src.contains("diffuse = diffuse * (1.0 - clamp(dt_factor, 0.0, 1.0));"));
    // ② IBL 取背面辐照再 mix（C-2 后背面项还乘体积吸收 dt_absorb）
    assert!(
        src.contains("let dt_ibl = dt_color * dt_absorb * (1.0 - metallic) * env_irradiance(-n)")
    );
    assert!(src.contains("let diffuse_ibl = mix(front_ibl, dt_ibl"));
    // ③ 直接光的背面 BtDF，并入 lit
    assert!(src.contains("let back_ndl = clamp(dot(-n, l), 0.0, 1.0);"));
    assert!(src.contains("let lit = (diffuse + specular) * radiance * ndl * shadow + dt_btdf"));

    // 位不置时一个字都不加。
    let off = generate_variant(VariantKey(0));
    assert!(!off.contains("dt_btdf"));
    assert!(!off.contains("env_irradiance(-n)"));
}

#[test]
fn retroreflection_appears_only_in_the_factor_variant() {
    // 主文件里只有一条锚点（`let rr_mix = ...pbr_extras7.y;`），naga 整段消掉。
    for needle in [
        "rr_tex",
        "retro_dir",
        "retro_spec",
        "t_ext_retroreflection",
        "env_radiance(retro",
    ] {
        assert!(
            !BASE_SHADER.contains(needle),
            "主 shader 里不该出现 {needle:?} —— 那会漂移无关资产"
        );
    }

    // 只置算法位、不挂图：强度就是因子本身，镜面 IBL 换采样方向再 mix。
    let key =
        VariantKey::new([0.0; 17], BaseMapFlags::default(), false).with_retroreflection_fs(true);
    assert!(key.needs_variant(), "回反射必须走变体路径");
    let src = generate_variant(key);
    assert!(src.contains("let retro_dir = mix(v, n, roughness * roughness);"));
    assert!(src.contains("let retro_spec = env_radiance(retro_dir, roughness) * f_ibl;"));
    assert!(src.contains("specular_ibl = mix(specular_ibl, retro_spec, rr_mix);"));
    // 门控留在片段里，因子 0 的路径仍是一分钱不算。
    assert!(src.contains("if rr_mix > 0.0 {"));
    // 不挂图时不该白采样一次。
    assert!(!src.contains("rr_tex"));

    // 挂了强度图：锚点被改写成「因子 × .r」。
    let with_map = VariantKey::new(
        {
            let mut f = [0.0; 17];
            f[14] = 1.0;
            f
        },
        BaseMapFlags::default(),
        false,
    )
    .with_retroreflection_fs(true);
    let mapped = generate_variant(with_map);
    assert!(
        mapped.contains("let rr_tex = textureSample(t_ext_retroreflection, s_base_color,"),
        "强度图必须真的被采样"
    );
    assert!(
        mapped.contains(").r;"),
        "通道必须是 .r —— 漫透射强度图用的是 .a，别串了"
    );
    assert!(
        mapped.contains("let rr_mix = clamp(u_material.pbr_extras7.y * rr_tex, 0.0, 1.0);"),
        "因子必须乘上图值"
    );
    assert!(mapped.contains("@group(1) @binding(28)\nvar t_ext_retroreflection: texture_2d<f32>;"));

    // 位不置时一个字都不加（零迁移：不含该扩展的资产拿到的源码与接入前相同）。
    let off = generate_variant(VariantKey(0));
    assert!(!off.contains("retro_"));
    assert!(!off.contains("rr_mix = clamp"));
}

#[test]
fn variant_shader_declarations_are_a_subset_of_the_layout() {
    // 危险方向只有一个：**shader 声明了 layout 里没有的 binding**（wgpu 直接报错）。
    // 反方向（layout 多几格）是允许的 —— 主 layout 就是「永远 0..=14」，
    // 只带算法位的变体（B3 的顶点色 / 第二套 UV）刻意沿用主 layout 的形状，
    // 否则它拿不到与材质 bind group 兼容的 layout（见 `material_bindings` 顶部）。
    for bits in representative_keys() {
        let key = VariantKey(bits);
        let src = generate_variant(key);
        let bindings = material_bindings(key);
        for line in src.lines() {
            if !(line.starts_with("var t_") && line.contains("texture_")) {
                continue;
            }
            let level = line.find("texture_").map(|_| 0).unwrap_or_default();
            let _ = level;
            // 声明前缀里的 `@group(1) @binding(N)` 已被 `remove_declarations_for_key`
            // 一并删掉了，只能按名字反查它在主文件里的 binding。
            let name = line
                .trim_start_matches("var ")
                .split(':')
                .next()
                .unwrap_or_default();
            let declared_binding = declared_binding_of(name)
                .unwrap_or_else(|| panic!("{bits:024b} 里出现了未登记绑定的纹理 `{name}`"));
            assert!(
                bindings.contains(&declared_binding),
                "{bits:024b} 的 `{name}`（binding {declared_binding}）不在 layout 里"
            );
        }
    }
}

/// 纹理变量名 → group1 的 binding 号（与 `shader.wgsl` 的声明同源）。
fn declared_binding_of(name: &str) -> Option<u32> {
    let table: [(&str, u32); 12] = [
        ("t_base_color", 1),
        ("t_normal_map", 3),
        ("t_roughness_map", 4),
        ("t_occlusion_map", 5),
        ("t_env_cube", 6),
        ("t_emissive_map", 7),
        ("t_env_cube_array", 9),
        ("t_planar", 10),
        ("t_brdf_lut", 11),
        ("t_lambertian_env", 12),
        ("t_ext_transmission", 14),
        ("t_sheen_env", 39),
    ];
    if let Some(hit) = table.iter().find(|(n, _)| *n == name) {
        return Some(hit.1);
    }
    // 扩展贴图：binding 15..28，名字见 `EXT_SLOTS`。
    if let Some(hit) = EXT_SLOTS.iter().find(|(_, _, n)| *n == name) {
        return Some(hit.1);
    }
    None
}

#[test]
fn vertex_color_and_texcoord1_appear_only_in_their_own_variants() {
    // 主文件里一个锚点都没有相关痕迹：naga 把布局里多出来的 12/13 整段丢掉。
    for needle in ["vcolor", "slot_uv_pick", "@location(12)", "@location(13)"] {
        assert!(
            !BASE_SHADER.contains(needle),
            "主 shader 不该出现 {needle:?}"
        );
    }

    // 顶点色：只加顶点输入、只改实例色那一行，片元着色器一行不动。
    let vc = VariantKey::new([0.0; 17], BaseMapFlags::default(), false).with_vertex_color_fs(true);
    assert!(vc.needs_variant(), "顶点色必须走变体路径");
    let src = generate_variant(vc);
    assert!(src.contains("@location(12) vcolor: vec4<f32>,"));
    assert!(src.contains("out.color = in.color * in.vcolor;"));
    assert!(!src.contains("out.color = in.color;\n"), "原行必须被换掉");
    assert!(!src.contains("slot_uv_pick"), "顶点色不碰 UV");

    // 第二套 UV：顶点输入 + 透传 + 采样点全换成按位图选。
    let tc = VariantKey::new([0.0; 17], BaseMapFlags::default(), false).with_texcoord1_fs(true);
    assert!(tc.needs_variant());
    let src = generate_variant(tc);
    assert!(src.contains("@location(13) uv1: vec2<f32>,"));
    assert!(src.contains("@location(7) uv1: vec2<f32>,"));
    assert!(src.contains("out.uv1 = in.uv1;"));
    assert!(src.contains(
        "fn slot_uv_pick(uv0: vec2<f32>, uv1: vec2<f32>, mask: u32, slot: u32) -> vec2<f32>"
    ));
    // 每一处采样都必须过 picker；主文件里的直连调用一个都不许剩。
    assert!(!src.contains("slot_uv(in.uv, "), "扩展贴图槽也必须选套");
    assert!(
        !src.contains("slot_uv(uv_parallax, "),
        "基础贴图五槽也必须选套"
    );
    assert!(!src.contains("vcolor"), "第二套 UV 不碰顶点色");

    // 两位同时置：互不干扰。
    let both = vc.with_texcoord1_fs(true);
    let src = generate_variant(both);
    assert!(src.contains("out.color = in.color * in.vcolor;"));
    assert!(src.contains("out.uv1 = in.uv1;"));

    // 不置位时源码退回主文件的形状。
    let off = generate_variant(VariantKey(0));
    assert!(!off.contains("vcolor") && !off.contains("uv1"));

    // 只带算法位 → 不裁贴图，沿用主 layout 形状（否则 bind group 不兼容）。
    let main = main_material_bindings();
    assert_eq!(material_bindings(vc), main);
    assert_eq!(material_bindings(tc), main);
    assert_eq!(material_bindings(both), main);
}

// ---- B5：逐贴图环绕模式 ----

#[test]
fn wrap_variant_rewrites_every_sampling_point_and_declares_its_bindings() {
    let wr = VariantKey::WRAP_TEX;
    // 基础五图 + 全部扩展图 + 散射图都挂上的最宽形态。
    // 基础贴图位是 bit 15..=18（normal / roughness / occlusion / emissive）= 0x78000。
    // 散射贴图只在带 SCATTER_FS 的变体里才有采样串（见 `inject::scatter`）。
    let key = VariantKey(
        wr | VariantKey::TEXCOORD_1_FS | VariantKey::EXT_MASK | VariantKey::SCATTER_FS | 0x78000,
    );
    let src = generate_variant(key);
    assert!(src.contains("var<uniform> u_wrap: vec4<u32>;"));
    for b in 32..=38 {
        assert!(
            src.contains(&format!("@binding({b})")),
            "环绕模式变体必须声明 binding {b}"
        );
    }
    // 每个采样点都改成了 sample_wrap，且模式号按各自的 UV 槽取。
    for (tex, slot) in [
        ("t_base_color", "UV_SLOT_BASE_COLOR"),
        ("t_normal_map", "UV_SLOT_NORMAL"),
        ("t_roughness_map", "UV_SLOT_METALLIC_ROUGHNESS"),
        ("t_occlusion_map", "UV_SLOT_OCCLUSION"),
        ("t_emissive_map", "UV_SLOT_EMISSIVE"),
        ("t_ext_transmission", "UV_SLOT_TRANSMISSION"),
        ("t_ext_clearcoat", "UV_SLOT_CLEARCOAT"),
        (
            "t_ext_iridescence_thickness",
            "UV_SLOT_IRIDESCENCE_THICKNESS",
        ),
        ("t_ext_scatter_strength", "UV_SLOT_SCATTER_STRENGTH"),
    ] {
        assert!(
            src.contains(&format!("wrap_id({slot}))")),
            "`{tex}` 的采样点没有按 `{slot}` 取模式号"
        );
    }
    assert!(
        src.contains("sample_wrap(t_normal_map, uv_tiled, wrap_id(UV_SLOT_NORMAL)).a"),
        "视差高度采样也要走逐槽采样"
    );
    // 第二套 UV 的改写仍然命中（它匹配的是内层 `slot_uv(in.uv, …)` 的形状）。
    assert!(src.contains("sample_wrap(t_ext_clearcoat, slot_uv_pick(in.uv, in.uv1,"));
    // 探针立方体与平面反射不是贴图槽，继续用固定采样器。
    assert!(src.contains("textureSampleLevel(t_env_cube, s_env,"));
    // 位不置时一个字都没有。
    let off = generate_variant(VariantKey(VariantKey::EXT_MASK));
    assert!(!off.contains("sample_wrap") && !off.contains("u_wrap"));
}

#[test]
fn wrap_variant_adds_bindings_without_touching_texture_budget() {
    let wr = VariantKey::WRAP_TEX;
    // 只带环绕模式位：沿用主 layout 的形状，再追加 31..=38。
    let mut expect: Vec<u32> = main_material_bindings();
    expect.extend(31..=38);
    assert_eq!(material_bindings(VariantKey(wr)), expect);
    assert!(VariantKey(wr).needs_variant(), "环绕模式必须走变体路径");
    // 新增的九个 binding 都不是 sampled texture，预算口径不变。
    for key in [VariantKey(wr), VariantKey(wr | VariantKey::PLANAR)] {
        assert_eq!(
            sampled_texture_count(key),
            sampled_texture_count(VariantKey(key.0 & !wr)),
            "环绕模式变体不应多占贴图预算"
        );
        assert!(sampled_texture_count(key) <= SAMPLED_TEXTURE_BUDGET);
    }
}

// ---- 采样预算：按设备能力推导 ----

#[test]
fn budget_follows_device_capacity_but_never_below_baseline() {
    // 1) WebGPU 基线（16）：group3 占 4，group1 得 12 —— 与历史常量一致。
    let base = wgpu::Limits::default();
    assert_eq!(budget_for_device(&base), SAMPLED_TEXTURE_BUDGET);

    // 2) 适配器很阔（实测 Vulkan 524288）：预算跟着放大。
    let big = wgpu::Limits {
        max_sampled_textures_per_shader_stage: 524288,
        ..base.clone()
    };
    assert_eq!(budget_for_device(&big), 524288 - 4);

    // 3) 适配器只给 12（比基线还小）：留住 12，不能算出 8 那种更小的值。
    //    这条是防 `saturating_sub` 把预算压到 0 的护栏。
    let small = wgpu::Limits {
        max_sampled_textures_per_shader_stage: 12,
        ..base.clone()
    };
    assert_eq!(budget_for_device(&small), SAMPLED_TEXTURE_BUDGET);
}

#[test]
fn budget_wide_enough_keeps_every_extension_slot() {
    // 预算放大到适配器真实值时，理论上最宽的材质组合不该再被裁。
    // 全 15 扩展 + 4 基础贴图 + planar + 常驻 → 用大预算构造，应一位不丢。
    let key = VariantKey::new_with_budget(
        ALL_EXT,
        BaseMapFlags {
            normal: true,
            roughness: true,
            occlusion: true,
            emissive: true,
        },
        true,
        64,
    );
    for (i, (bit, _, name)) in EXT_SLOTS.iter().enumerate() {
        assert!(key.has(*bit), "预算充裕时不该裁掉第 {i} 个扩展贴图 {name}");
    }
    assert!(key.has(VariantKey::NORMAL_MAP));
    assert!(key.has(VariantKey::ROUGHNESS_MAP));
    assert!(key.has(VariantKey::OCCLUSION_MAP));
    assert!(key.has(VariantKey::EMISSIVE_MAP));
    assert!(key.has(VariantKey::PLANAR));
}

/// C-5：非三角 + 无法线的变体必须**截掉整条光照链**，只留 emissive + baseColor。
///
/// 判据取自 Khronos 参考渲染器的 `pbr.frag`：
/// `#if defined(NOT_TRIANGLE) && !defined(HAS_NORMAL_VEC3)` 命中时输出
/// `color = f_emissive + baseColor.rgb`，并把 `material_info.glsl` 的背面
/// 翻转一起关掉（那段包在 `#ifndef NOT_TRIANGLE` 里）。
#[test]
fn no_normal_unlit_variant_truncates_the_lighting_chain() {
    let on =
        VariantKey::new([0.0; 17], BaseMapFlags::default(), false).with_no_normal_unlit_fs(true);
    let src = generate_variant(on);

    // ① 背面翻转退化：`facing_sign` 恒 1，不再读 front_facing。
    assert!(
        src.contains("let facing_sign = 1.0;"),
        "无光照变体的 facing_sign 必须恒 1"
    );
    assert!(
        !src.contains("let facing_sign = select(-1.0, 1.0"),
        "原来那行 select 必须被替换掉"
    );

    // ② 光照链整段消失。断言范围取 fs_main 的函数体：别的辅助函数（如
    //    `env_brdf`）仍留在文件里——它们不可达，WGSL 不要求删除，只要求
    //    **主入口**不再调到它们。
    let fs_start = src.find("fn fs_main(").expect("必须有 fs_main");
    let fs_body = &src[fs_start..];
    for gone in [
        "u_camera.fog_color",
        "edge_apply_rim",
        "direct_light",
        "env_brdf",
        "probe_specular",
    ] {
        assert!(
            !fs_body.contains(gone),
            "无光照变体的 fs_main 里不该还留着 `{gone}`"
        );
    }
    // ③ 只剩 emissive + albedo 的返回。
    assert!(
        src.contains("+ u_material.emissive.rgb * emissive_map_term * dyn_emissive"),
        "返回值必须含自发光项"
    );
    assert!(src.contains("albedo\n"), "返回值必须含 albedo");
    assert_eq!(
        src.matches("return vec4<f32>(final_rgb, surface_alpha);")
            .count(),
        0,
        "正常的 final_rgb 返回必须被截掉"
    );
    // ④ 唯一的 fs 返回只剩 unlit 早退 + 本变体那一条。
    assert_eq!(
        src.matches("return vec4<f32>(albedo + burn_glow, surface_alpha);")
            .count(),
        1,
        "KHR_materials_unlit 的早退不受影响"
    );
}

/// 位不参与 `TRIM_MASK`：它只加算法、不改贴图声明，layout 形状与材质 key 一致。
#[test]
fn no_normal_unlit_is_an_algorithm_bit_only() {
    let base = VariantKey::new([0.0; 17], BaseMapFlags::default(), false);
    let lit = base.with_no_normal_unlit_fs(true);
    assert!(lit.has(VariantKey::NO_NORMAL_UNLIT_FS));
    // 该位必须在 TRIM_MASK **之外**：TRIM_MASK 决定「裁不裁贴图」，
    // 算法位只加代码、不动声明，否则 bind group 形状会与主 layout 不一致。
    assert_eq!(
        lit.0 & VariantKey::TRIM_MASK,
        0,
        "不该进 TRIM_MASK（否则会连带裁剪贴图）"
    );
    assert_eq!(
        material_bindings(lit),
        material_bindings(base),
        "bind group 形状必须与不加该位时完全一致"
    );
    assert_eq!(
        sampled_texture_count(lit),
        sampled_texture_count(base),
        "采样器预算也不受影响"
    );
    assert!(lit.needs_variant(), "该位必须触发变体路径");
    // 所有 `with_*_fs(bool)` 的语义都是「要不要**追加**这一位」，不是「置/清」：
    // 传 false 保持原样，传 true 才 OR 上去。
    assert_eq!(base.with_no_normal_unlit_fs(false).bits(), base.bits());
}

/// 未命中该位的变体与本位接入前逐字节相同（零迁移由构造成立）。
#[test]
fn no_normal_unlit_absent_leaves_source_untouched() {
    let key = VariantKey::new([0.0; 17], BaseMapFlags::default(), false);
    let src = generate_variant(key);
    assert!(src.contains("let facing_sign = select(-1.0, 1.0"));
    assert!(src.contains("return vec4<f32>(final_rgb, surface_alpha);"));
    assert!(!src.contains("let facing_sign = 1.0;"));
}
