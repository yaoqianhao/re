//! MDEX D1 契约：通道数据模型 / uniform 布局 / 零迁移 / 双端同源。
//!
//! D1 只做基础设施：通道结构 + 真源求值原语 + uniform 扩展。
//! 接线到渲染（D2+）之前，本文件锁定"通道不破坏现有系统"的全部不变量。

use r3e_core::{
    mdex_channel_cpu, mdex_wave_cpu, ChannelDecl, MaterialAnimations, SceneMaterialDecl, WaveKind,
};
use r3e_render::pbr::{pack_channels, MaterialUniform, SceneMaterialKey};

#[test]
fn uniform_layout_is_368_bytes_with_channels_at_offset_112() {
    // 7 vec4(112B) + 12 vec4(192B) + 3 vec4(48B) = 368B，16 字节对齐。
    // B4 起 1328（散射两个 vec4 + 两个 UV 槽）；2026-12-13 的 `surface_scale` 再加 16 → 1328。
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
    assert_eq!(std::mem::size_of::<MaterialUniform>() % 16, 0);
    let u = MaterialUniform::default();
    let base = &u as *const MaterialUniform as usize;
    let channels = &u.channels as *const [[f32; 4]; 12] as usize;
    assert_eq!(
        channels - base,
        112,
        "通道表必须紧跟 edge 之后（offset 112）"
    );
    let triggers = &u.triggers as *const [[f32; 4]; 3] as usize;
    assert_eq!(
        triggers - base,
        304,
        "触发时刻表必须紧跟通道表之后（offset 304）"
    );
}

#[test]
fn default_channels_are_all_zero_and_static() {
    let u = MaterialUniform::default();
    for ch in u.channels {
        assert_eq!(ch, [0.0; 4], "D1 缺省通道必须全零（零迁移）");
    }
    // 全零通道在 CPU 求值时恒等于 base=0。
    for t in [0.0, 1.0, 60.0] {
        assert_eq!(mdex_channel_cpu([0.0; 4], t), 0.0);
    }
}

#[test]
fn channels_do_not_enter_scene_material_key() {
    // 通道变化前后 key 必须相等 —— 这是不重建 bind group 的硬件保证。
    let plain = SceneMaterialDecl {
        name: "m".to_string(),
        ..Default::default()
    };
    let animated = SceneMaterialDecl {
        name: "m".to_string(),
        animations: MaterialAnimations {
            emissive: Some(ChannelDecl {
                amp: 0.5,
                speed: 2.0,
                wave: WaveKind::Sine.as_u32(),
                phase: 0.25,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let k1 = SceneMaterialKey::new(&plain, None);
    let k2 = SceneMaterialKey::new(&animated, None);
    assert_eq!(k1, k2, "通道变化不得改变 SceneMaterialKey");
}

#[test]
fn pack_channels_maps_slots_in_order() {
    let anim = MaterialAnimations {
        emissive: Some(ChannelDecl {
            amp: 0.3,
            speed: 1.0,
            wave: WaveKind::Saw.as_u32(),
            phase: 0.5,
        }),
        tint_hue: Some(ChannelDecl {
            amp: 0.7,
            speed: 2.0,
            wave: WaveKind::Noise.as_u32(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let packed = pack_channels(&anim);
    assert_eq!(packed.len(), 12);
    // 槽 0 = emissive：pack(base=0) → [0, amp, speed, wave+phase]
    assert!((packed[0][1] - 0.3).abs() < 1e-6);
    assert!((packed[0][2] - 1.0).abs() < 1e-6);
    assert!((packed[0][3] - (2.0 + 0.5)).abs() < 1e-6);
    // 槽 11 = tint_hue
    assert!((packed[11][1] - 0.7).abs() < 1e-6);
    assert!((packed[11][3] - 4.0).abs() < 1e-6, "noise 波形编号应为 4");
    // 中间槽全零
    for ch in &packed[1..11] {
        assert_eq!(*ch, [0.0; 4]);
    }
}

#[test]
fn cpu_wave_matches_shader_formula_at_anchors() {
    // 与 edge_common.wgsl::mdex_wave 同公式，逐波形锚点。
    let tau = std::f32::consts::TAU;
    assert!(mdex_wave_cpu(0, 0.0).abs() < 1e-6, "sine(0)=0");
    assert!(
        (mdex_wave_cpu(1, tau * 0.25) - 0.0).abs() < 0.01,
        "tri 1/4≈0"
    );
    assert!((mdex_wave_cpu(2, 0.0) + 1.0).abs() < 1e-6, "saw(0)=-1");
    assert_eq!(mdex_wave_cpu(3, 0.0), -1.0, "pulse 前半=-1");
    assert_eq!(mdex_wave_cpu(3, tau * 0.6), 1.0, "pulse 后半=+1");
    // envelope 一次性：t=0 爆发=1；一个周期后精确归零并保持（不再周期重复）。
    assert!((mdex_wave_cpu(5, 0.0) - 1.0).abs() < 1e-6);
    assert!(mdex_wave_cpu(5, tau * 0.99) < 0.02);
    assert_eq!(mdex_wave_cpu(5, tau * 1.5), 0.0, "一次性：周期后必须恒 0");
    assert_eq!(mdex_wave_cpu(5, tau * 5.0), 0.0, "一次性：不得重复爆发");
}

#[test]
fn d2_key_identity_ignores_channels_even_when_packed() {
    // D2：pack_channels_with_base 产生的通道随 key 携带，但相等性/散列必须忽略它。
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let hash_of = |k: &SceneMaterialKey| {
        let mut h = DefaultHasher::new();
        k.hash(&mut h);
        h.finish()
    };
    let plain = SceneMaterialDecl {
        name: "m".to_string(),
        ..Default::default()
    };
    let animated = SceneMaterialDecl {
        name: "m".to_string(),
        animations: MaterialAnimations {
            emissive: Some(ChannelDecl {
                amp: 0.5,
                speed: 2.0,
                wave: 0,
                phase: 0.0,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let k1 = SceneMaterialKey::new(&plain, None);
    let k2 = SceneMaterialKey::new(&animated, None);
    assert_eq!(k1, k2, "静态相同、通道不同的材质必须同键");
    assert_eq!(hash_of(&k1), hash_of(&k2), "散列也必须忽略通道");
    // 但通道数据确实不同（随键携带到 ensure）。
    assert_ne!(k1.channels(), k2.channels());
    assert_eq!(k2.channels()[0][1], 0.5, "emissive 槽振幅应为 0.5");
}

#[test]
fn d2_pack_with_base_is_neutral_when_no_animations() {
    // 零迁移：无动画声明时，每通道 (base,0,0,0)，mdex_channel 直接返回 base。
    let decl = SceneMaterialDecl {
        name: "m".to_string(),
        metallic: 0.3,
        roughness: 0.7,
        alpha_cutoff: 0.5,
        ..Default::default()
    };
    let packed = pack_channels(&decl.animations);
    for ch in packed {
        assert_eq!(ch[1], 0.0, "amp 必须为 0");
        assert_eq!(ch[2], 0.0, "speed 必须为 0");
    }
    let with_base = r3e_render::pbr::pack_channels_with_base(&decl.animations, &decl);
    assert_eq!(with_base[1], [decl.metallic, 0.0, 0.0, 0.0]);
    assert_eq!(with_base[2], [decl.roughness, 0.0, 0.0, 0.0]);
    assert_eq!(with_base[3], [decl.alpha_cutoff, 0.0, 0.0, 0.0]);
    assert_eq!(with_base[0], [1.0, 0.0, 0.0, 0.0], "emissive mul base=1");
    // 每个通道求值都等于 base。
    for ch in with_base {
        assert_eq!(mdex_channel_cpu(ch, 123.0), ch[0]);
    }
}

#[test]
fn d5_different_names_static_equal_get_distinct_keys() {
    // D5 补齐 B：静态参数完全相同、名字不同的两份材质必须分到不同 key，
    // 否则 runtime 通道覆盖会写进同一份 buffer 互相干扰。
    let a = SceneMaterialDecl {
        name: "left".to_string(),
        roughness: 0.6,
        ..Default::default()
    };
    let b = SceneMaterialDecl {
        name: "right".to_string(),
        roughness: 0.6,
        ..Default::default()
    };
    let ka = SceneMaterialKey::new(&a, None);
    let kb = SceneMaterialKey::new(&b, None);
    assert_ne!(ka, kb, "不同名字的材质必须不同 key（独立通道 buffer）");
    // 同名仍相等（含通道变化时不进身份）。
    let a2 = SceneMaterialDecl {
        name: "left".to_string(),
        roughness: 0.6,
        ..Default::default()
    };
    assert_eq!(ka, SceneMaterialKey::new(&a2, None));
}

#[test]
fn d5_all_twelve_channels_are_wired_in_shader() {
    // D5 补齐 A：12 槽必须在 shader 里全部求值，不留"写了 buffer 但 shader 不读"的槽。
    let shader = include_str!("../src/shader.wgsl");
    for i in 0..12 {
        assert!(
            shader.contains(&format!("u_material.channels[{i}]")),
            "shader 未接通道槽 {i}"
        );
    }
}

#[test]
fn d5_envelope_is_one_shot_in_cpu_reference() {
    // D5 补齐 C：envelope 一个周期后恒 0，不得重复爆发。
    let tau = std::f32::consts::TAU;
    assert_eq!(mdex_wave_cpu(5, tau * 1.2), 0.0);
    assert_eq!(mdex_wave_cpu(5, tau * 3.7), 0.0);
    assert!(mdex_wave_cpu(5, tau * 0.1) > 0.5, "爆发段仍应明亮");
}

/// 方案 §11 / §10 点名的零迁移契约。
///
/// 同一份场景材质，"完全不写 animations 段"（老场景口径）与
/// "显式写满 12 个 amp=0/speed=0 通道"必须生成**逐字节相同**的
/// MaterialUniform —— uniform 相同则片元着色结果必然相同。
///
/// D3 曾以外链截图 + PNG 解码验证过像素等价（6 张 PNG 落盘）；
/// 本测试把等价性下沉到 uniform 字节层并纳入 cargo test，防止回归。
#[test]
fn static_scene_is_bitwise_identical() {
    use r3e_core::ChannelDecl;

    // 老场景口径：animations 全缺省。
    let legacy = SceneMaterialDecl {
        name: "zero".to_string(),
        metallic: 0.25,
        roughness: 0.6,
        edge_softness: 0.05,
        ..Default::default()
    };
    // 显式全零：12 槽都写 amp=0 / speed=0。
    let zero = ChannelDecl {
        amp: 0.0,
        speed: 0.0,
        wave: 0,
        phase: 0.0,
    };
    let explicit = SceneMaterialDecl {
        name: "zero".to_string(),
        metallic: 0.25,
        roughness: 0.6,
        edge_softness: 0.05,
        animations: r3e_core::MaterialAnimations {
            emissive: Some(zero),
            metallic: Some(zero),
            roughness: Some(zero),
            alpha: Some(zero),
            rim: Some(zero),
            rim_power: Some(zero),
            dissolve: Some(zero),
            dissolve_softness: Some(zero),
            uv_u: Some(zero),
            uv_v: Some(zero),
            parallax: Some(zero),
            tint_hue: Some(zero),
        },
        ..Default::default()
    };

    // 静态身份必须相同（通道/animations 不进 key）。
    assert_eq!(
        SceneMaterialKey::new(&legacy, None),
        SceneMaterialKey::new(&explicit, None)
    );

    // 两份 decl 打包出的通道字节必须相同。
    let ch_legacy = SceneMaterialKey::new(&legacy, None).channels();
    let ch_explicit = SceneMaterialKey::new(&explicit, None).channels();
    assert_eq!(ch_legacy, ch_explicit, "显式全零与缺省的通道表必须逐位相同");

    // 用相同静态参数 + 各自通道构造 uniform，比对 304B 原始字节。
    let build = |decl: &SceneMaterialDecl, channels: [[f32; 4]; 12]| {
        MaterialUniform::build_full(
            [1.0; 4],
            decl.metallic,
            decl.roughness,
            decl.emissive,
            false,
            r3e_render::pbr::PbrMapFlags::default(),
            decl.uv_scale,
            decl.parallax_strength,
            decl.alpha_cutoff,
            decl.rim_intensity,
            decl.rim_power,
            decl.edge_mode,
            decl.edge_threshold,
            decl.edge_softness,
            decl.edge_speed,
            channels,
            [f32::MIN; 12],
            [0.0, 0.0],
            0.0,
        )
    };
    let u_legacy = build(&legacy, ch_legacy);
    let u_explicit = build(&explicit, ch_explicit);
    let bytes_legacy = bytemuck::bytes_of(&u_legacy);
    let bytes_explicit = bytemuck::bytes_of(&u_explicit);
    assert_eq!(
        bytes_legacy, bytes_explicit,
        "零迁移失败：显式全零通道与缺省animations 的 uniform 必须逐字节相同"
    );
    assert_eq!(bytes_legacy.len(), 1328);
}

#[test]
fn d5_shader_uses_triggered_time_for_all_twelve_channels() {
    // D5：12 槽必须用「自触发以来的时间」求值，未触发时退化为 now（零迁移）。
    let shader = include_str!("../src/shader.wgsl");
    for i in 0..12 {
        assert!(
            shader.contains(&format!(
                "mdex_triggered_time(mdex_now, mdex_trigger_at({i}u))"
            )),
            "槽 {i} 未接触发时刻换算"
        );
    }
    assert!(shader.contains("triggers: array<vec4<f32>, 3>"));
}

#[test]
fn d5_uniform_carries_trigger_times_at_offset_304() {
    // D5：触发时刻表 12 个 f32 打包成 3 个 vec4，位于通道表之后。
    let u = MaterialUniform::default();
    let base = &u as *const MaterialUniform as usize;
    let triggers = &u.triggers as *const [[f32; 4]; 3] as usize;
    assert_eq!(triggers - base, 304);
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
}

#[test]
fn g2_uv_transform_identity_is_noop_and_key_distinguishes_changes() {
    use r3e_core::SceneMaterialDecl;

    let base = SceneMaterialDecl {
        name: "uv".to_string(),
        uv_scale: [2.0, 3.0],
        ..Default::default()
    };
    let rotated = SceneMaterialDecl {
        uv_offset: [0.25, -0.1],
        uv_rotation: 0.5,
        ..base.clone()
    };
    let key_base = SceneMaterialKey::new(&base, None);
    let key_rot = SceneMaterialKey::new(&rotated, None);

    // 变换进身份：不同变换必须分到不同 bind group。
    assert_ne!(key_base, key_rot, "uv 变换不同必须分 bind group");
    assert_eq!(key_base, SceneMaterialKey::new(&base, None));

    // 缺省恒等：offset=0, rotation=0 的材质与"字段不存在"的旧场景 key 相同。
    let legacy = SceneMaterialDecl {
        name: "uv".to_string(),
        uv_scale: [2.0, 3.0],
        ..Default::default()
    };
    assert_eq!(key_base, SceneMaterialKey::new(&legacy, None));

    // uniform 确实写入变换值。
    let u = MaterialUniform::build_full(
        [1.0; 4],
        0.0,
        0.5,
        [0.0; 3],
        false,
        Default::default(),
        [2.0, 3.0],
        0.0,
        0.0,
        0.0,
        0.0,
        0,
        0.0,
        0.05,
        0.0,
        [[0.0; 4]; 12],
        [f32::MIN; 12],
        [0.25, -0.1],
        0.5,
    );
    assert_eq!(u.uv_transform[0], 0.25);
    assert_eq!(u.uv_transform[1], -0.1);
    assert_eq!(u.uv_transform[2], 0.5);
    // offset 352，总长 368。
    let b = &u as *const MaterialUniform as usize;
    let t = &u.uv_transform as *const [f32; 4] as usize;
    assert_eq!(t - b, 352);
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 1328);
}

#[test]
fn static_channels_preserves_asset_pbr_scalars() {
    // 回归锁定：资产/物件/默认材质没有 SceneMaterialKey，其 MDEX 通道表必须携带
    // 静态 metallic / roughness / alpha_cutoff / parallax，不能退回全零把 glTF 标量抹掉。
    let ch = r3e_render::pbr::static_channels(0.85, 0.35, 0.5, 0.04);
    assert_eq!(ch[0], [1.0, 0.0, 0.0, 0.0], "emissive 乘算基值必须为 1");
    assert_eq!(ch[1], [0.85, 0.0, 0.0, 0.0], "metallic 槽基值");
    assert_eq!(ch[2], [0.35, 0.0, 0.0, 0.0], "roughness 槽基值");
    assert_eq!(ch[3], [0.5, 0.0, 0.0, 0.0], "alphaCutoff 槽基值");
    assert_eq!(ch[5][0], 3.0, "rim_power 缺省基值");
    assert_eq!(ch[7][0], 0.05, "edge_softness 缺省基值");
    assert_eq!(ch[10], [0.04, 0.0, 0.0, 0.0], "parallax 槽基值");
    // 非法输入收敛与 build_full 同口径
    let bad = r3e_render::pbr::static_channels(f32::NAN, f32::NAN, -1.0, f32::INFINITY);
    assert_eq!(bad[1][0], 0.0);
    assert!((bad[2][0] - r3e_core::DEFAULT_ROUGHNESS).abs() < 1e-6);
    assert_eq!(bad[3][0], 0.0);
    assert_eq!(bad[10][0], 0.0);
    // material.rs 必须经 static_channels 构造非场景材质通道
    let mat_rs = include_str!("../src/renderer/material.rs");
    assert!(
        mat_rs.contains("crate::pbr_pack::static_channels("),
        "material.rs 必须用 static_channels 填充非场景材质通道"
    );
}

#[test]
fn mdex_all_twelve_slots_defensive_wiring_contract() {
    // 审计回归锁定：全部 12 槽求值与消费完整，且关键防御到位。
    let shader = include_str!("../src/shader.wgsl");
    // 1) 槽 0 emissive 夹紧非负，防止周期波 amp>1 时产生负自发光。
    assert!(
        shader.contains(
            "let dyn_emissive = max(mdex_channel(u_material.channels[0], mdex_time_0), 0.0);"
        ),
        "槽 0 dyn_emissive 必须做非负钳制"
    );
    // 2) 槽 7 dissolveSoftness 进 smoothstep 前夹下限 1e-4，防 WGSL smoothstep UB。
    assert!(
        shader.contains("edge_noise_threshold(uv_tiled, 0.5, max(dyn_dissolve_soft, 1e-4))"),
        "槽 7 dyn_dissolve_soft 传给 edge_noise_threshold 时必须有下限保护"
    );
    // 3) 槽 11 tintHue 必须在底色贴图采样之后旋转，保证挂 albedo 贴图的材质也能变色。
    let sample_pos = shader
        .find("let sampled = textureSample(t_base_color, s_uv, uv_bc);")
        .expect("应存在底色贴图采样");
    let hue_pos = shader
        .find("albedo = mdex_hue_rotate(albedo, dyn_tint_hue);")
        .expect("应存在槽 11 色相旋转调用");
    assert!(
        hue_pos > sample_pos,
        "槽 11 mdex_hue_rotate 必须在底色贴图采样之后，否则白底贴图材质色相旋转无效"
    );
    // 4) 12 槽的消费者全部接通。
    for consumer in [
        "* dyn_emissive",
        "clamp(dyn_metallic, 0.0, 1.0)",
        "var roughness_scalar = dyn_roughness;",
        "let alpha_cutoff = dyn_alpha;",
        "if dyn_rim > 0.0",
        "edge_apply_rim(ndv, dyn_rim_power)",
        "let threshold = dyn_dissolve + progress;",
        "edge_burn_band(mask, threshold, dyn_dissolve_soft)",
        "edge_toon_coverage(lum, dyn_dissolve_soft)",
        "+ vec2<f32>(mdex_uv_u, mdex_uv_v)",
        "let parallax_strength = dyn_parallax;",
        "albedo = mdex_hue_rotate(albedo, dyn_tint_hue);",
    ] {
        assert!(shader.contains(consumer), "MDEX 消费点缺失：{consumer}");
    }
}

#[test]
fn channel_bases_sanitizes_unsanitized_decl() {
    // 绕过 SceneMaterialDecl::sanitized() 直接构造非法值，pack_channels_with_base 不得把 NaN/越界传给 GPU。
    let bad = SceneMaterialDecl {
        name: "bad".to_string(),
        metallic: f32::NAN,
        roughness: f32::INFINITY,
        alpha_cutoff: -2.0,
        rim_intensity: 9.0,
        rim_power: f32::NAN,
        edge_threshold: 5.0,
        edge_softness: -1.0,
        parallax_strength: 99.0,
        ..Default::default()
    };
    let ch = r3e_render::pbr::pack_channels_with_base(&bad.animations, &bad);
    for (i, slot) in ch.iter().enumerate() {
        assert!(slot[0].is_finite(), "槽 {i} base 必须有限");
    }
    assert_eq!(ch[0][0], 1.0);
    assert_eq!(ch[1][0], 0.0);
    // SurfaceMaterial::sanitized() 将 +inf clamp 到 1.0，NaN 退回 DEFAULT_ROUGHNESS。
    assert_eq!(ch[2][0], 1.0);
    assert_eq!(ch[3][0], 0.0);
    assert_eq!(ch[4][0], r3e_core::RIM_INTENSITY_MAX);
    assert_eq!(ch[5][0], r3e_core::RIM_POWER_MIN);
    assert_eq!(ch[6][0], r3e_core::RIM_INTENSITY_MAX);
    assert_eq!(ch[7][0], 0.05);
    assert_eq!(ch[10][0], r3e_core::PARALLAX_STRENGTH_MAX);
    // 与 SceneMaterialDecl::sanitized() 口径严格一致；NaN roughness 退回 DEFAULT_ROUGHNESS。
    assert_eq!(
        r3e_core::channel_bases(&bad),
        r3e_core::channel_bases(&bad.clone().sanitized())
    );
    let nan_rough = SceneMaterialDecl {
        roughness: f32::NAN,
        ..Default::default()
    };
    assert!((r3e_core::channel_bases(&nan_rough)[2] - r3e_core::DEFAULT_ROUGHNESS).abs() < 1e-6);
}
