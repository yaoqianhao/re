//! MDEX D1 契约：通道数据模型 / uniform 布局 / 零迁移 / 双端同源。
//!
//! D1 只做基础设施：通道结构 + 真源求值原语 + uniform 扩展。
//! 接线到渲染（D2+）之前，本文件锁定"通道不破坏现有系统"的全部不变量。

use r3e_core::{
    mdex_channel_cpu, mdex_wave_cpu, ChannelDecl, MaterialAnimations, SceneMaterialDecl, WaveKind,
};
use r3e_render::pbr::{pack_channels, MaterialUniform, SceneMaterialKey};

#[test]
fn uniform_layout_is_304_bytes_with_channels_at_offset_112() {
    // 7 vec4(112B) + 12 vec4(192B) = 304B，16 字节对齐。
    assert_eq!(std::mem::size_of::<MaterialUniform>(), 304);
    assert_eq!(std::mem::size_of::<MaterialUniform>() % 16, 0);
    let u = MaterialUniform::default();
    let base = &u as *const MaterialUniform as usize;
    let channels = &u.channels as *const [[f32; 4]; 12] as usize;
    assert_eq!(channels - base, 112, "通道表必须紧跟 edge 之后（offset 112）");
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
    assert!((mdex_wave_cpu(1, tau * 0.25) - 0.0).abs() < 0.01, "tri 1/4≈0");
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
