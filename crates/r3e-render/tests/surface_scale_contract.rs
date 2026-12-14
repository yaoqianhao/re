//! glTF 两个**标量包装器属性**的 CPU-GPU 契约：`normalTexture.scale` 与
//! `occlusionTexture.strength`。
//!
//! 这两项此前被静默忽略——不是近似，是字段根本没读：
//! * `normalTexture.scale`：19 个样本模型写了 0.05…2.0 之间的值，我们一律按 1.0 用；
//! * `occlusionTexture.strength`：3 个模型写了它，其中 `CarConcept` 的 6 个材质是 **0**，
//!   规范语义「完全不遮蔽」，我们却按全强度压暗（锅体阴影明显偏脏）。
//!
//! 本文件锁三件事：
//! 1. uniform 载体 `surface_scale` 的布局与缺省（**1.0**，不是 0.0）；
//! 2. 装配规则（`with_surface_scale`）：没挂图写 1.0，`strength = 0` 原样保留；
//! 3. 着色器真的用上这两个分量，且 `scale = 1` / `strength = 1` 时**逐位不变**。

use r3e_render::pbr::{MaterialUniform, PbrMapFlags};

const SHADER: &str = include_str!("../src/shader.wgsl");

fn parsed() -> naga::Module {
    match naga::front::wgsl::parse_str(SHADER) {
        Ok(module) => module,
        Err(e) => panic!("shader.wgsl 解析失败：\n{}", e.emit_to_string(SHADER)),
    }
}

/// `surface_scale` 是新增的那个 vec4，缺省 `[1, 1, 0, 0]`。
///
/// 缺省必须是 1.0 而不是 0.0：0.0 会把法线抹平（乘 0）、把 AO 关掉，
/// 而规范对这两个字段的缺省都是 1.0。`f32` 的 `Default` 是 0.0，
/// 所以 `MaterialUniform::build_full` 里是**显式**写的 1.0。
#[test]
fn surface_scale_defaults_to_unit() {
    let uniform = MaterialUniform::default();
    assert_eq!(
        uniform.surface_scale,
        [1.0, 1.0, 1.0, 0.0],
        "缺省必须是规范值 1.0（0.0 会抹平法线 / 关掉遮蔽）"
    );
    // 用 `build` / `build_with_maps` 走一遍，确认没有哪条构造路径漏掉它。
    let built = MaterialUniform::build([1.0; 4], 0.0, 0.6, [0.0; 3], false);
    assert_eq!(built.surface_scale, [1.0, 1.0, 1.0, 0.0]);
    let mapped = MaterialUniform::build_with_maps(
        [1.0; 4],
        0.0,
        0.6,
        [0.0; 3],
        false,
        PbrMapFlags {
            normal: true,
            occlusion: true,
            ..PbrMapFlags::default()
        },
    );
    assert_eq!(mapped.surface_scale, [1.0, 1.0, 1.0, 0.0]);
}

/// 装配：挂了图就送达真实值，没挂图写 1.0（着色器不进分支，读数自解释）。
#[test]
fn assembly_carries_values_only_for_mounted_maps() {
    let both = PbrMapFlags {
        normal: true,
        occlusion: true,
        ..PbrMapFlags::default()
    };
    let u = MaterialUniform::default().with_surface_scale(both, 0.5, 0.35);
    assert_eq!(u.surface_scale, [0.5, 0.35, 1.0, 0.0]);

    // 只挂法线：AO 分量回 1.0，不能把 0.35 带出去（没挂图时写 0.35 会误导抓帧）
    let only_normal = PbrMapFlags {
        normal: true,
        ..PbrMapFlags::default()
    };
    let u = MaterialUniform::default().with_surface_scale(only_normal, 0.5, 0.35);
    assert_eq!(
        u.surface_scale,
        [0.5, 1.0, 1.0, 0.0],
        "没挂 AO 图时 AO 分量应回 1.0"
    );
    // clearcoatNormalTexture.scale 走 surface_scale.z：挂图送达，未挂图回 1.0，0.0 原样保留。
    let cc = MaterialUniform::default().with_clearcoat_normal_scale(true, 0.25);
    assert_eq!(cc.surface_scale[2], 0.25);
    let cc_zero = MaterialUniform::default().with_clearcoat_normal_scale(true, 0.0);
    assert_eq!(cc_zero.surface_scale[2], 0.0);
    let cc_unmounted = MaterialUniform::default().with_clearcoat_normal_scale(false, 0.25);
    assert_eq!(cc_unmounted.surface_scale[2], 1.0);
}

/// **`occlusion_strength = 0` 必须原样保留**：它是「完全不遮蔽」的合法值。
///
/// 这是本批修复中最容易做错的一条：把 0 当「未声明」会把它归一成 1.0，
/// 于是 `CarConcept` 的错误依旧存在，只是换了个地方发生。
#[test]
fn zero_occlusion_strength_is_not_normalized_away() {
    let flags = PbrMapFlags {
        occlusion: true,
        ..PbrMapFlags::default()
    };
    let u = MaterialUniform::default().with_surface_scale(flags, 1.0, 0.0);
    assert_eq!(
        u.surface_scale[1], 0.0,
        "strength=0 是合法值，不能被归一成 1.0"
    );

    // `normalTexture.scale = 0` 同理合法（法线全平），也不该被吞。
    let u = MaterialUniform::default().with_surface_scale(
        PbrMapFlags {
            normal: true,
            ..PbrMapFlags::default()
        },
        0.0,
        1.0,
    );
    assert_eq!(u.surface_scale[0], 0.0);
}

/// 非有限 / 负值回 1.0：GPU 侧不能收到 NaN（会污染整帧光照）。
#[test]
fn non_finite_and_negative_fall_back_to_unit() {
    let flags = PbrMapFlags {
        normal: true,
        occlusion: true,
        ..PbrMapFlags::default()
    };
    for bad in [f32::NAN, f32::INFINITY, -1.0, f32::NEG_INFINITY] {
        let u = MaterialUniform::default().with_surface_scale(flags, bad, bad);
        assert_eq!(
            u.surface_scale,
            [1.0, 1.0, 1.0, 0.0],
            "非法值 {bad} 必须回落到缺省 1.0"
        );
    }
}

/// `scale = 1.0` 时法线**逐位**不变——这是零迁移的数学依据。
///
/// 着色器的式子是 `normalize(vec3(n.xy * s, max(n.z, 0.05)))`。乘 1.0 在 IEEE-754
/// 上是精确恒等（不改尾数），所以 `s = 1` 与改造前逐位相同；这条判据把它钉住，
/// 防止有人为了「优化」改成 `n.xy * (s - 1.0) + n.xy` 之类的非恒等写法。
#[test]
fn unit_scale_is_bit_exact_for_normals() {
    let cases = [
        [0.0_f32, 0.0_f32, 1.0_f32],
        [0.3, -0.7, 0.648_074],
        [-0.999_999, 0.001, 0.000_001],
        [1.0, 1.0, 0.0],
    ];
    for n in cases {
        let before = normalize([n[0], n[1], n[2].max(0.05)]);
        let after = normalize([n[0] * 1.0, n[1] * 1.0, n[2].max(0.05)]);
        for k in 0..3 {
            assert_eq!(
                before[k].to_bits(),
                after[k].to_bits(),
                "scale=1 时法线分量 {k} 必须逐位相同（零迁移）"
            );
        }
    }
}

/// `strength = 1.0` 时 AO **逐位**不变；`strength = 0` 时恒为 1.0（完全不遮蔽）。
///
/// 着色器的式子是 `mix(1.0, ao, s)`。WGSL 的 `mix` 定义是 `x*(1-a) + y*a`，
/// `a = 1` 时 `1*(0) + ao*1 = ao`（精确），`a = 0` 时 `1*1 + ao*0 = 1`。
#[test]
fn ao_strength_blend_is_bit_exact_at_the_endpoints() {
    let mix = |ao: f32, s: f32| 1.0 * (1.0 - s) + ao * s;
    for ao in [0.0_f32, 0.25, 0.5, 0.9, 1.0] {
        assert_eq!(
            mix(ao, 1.0).to_bits(),
            ao.to_bits(),
            "strength=1 必须逐位还原贴图值"
        );
        assert_eq!(mix(ao, 0.0), 1.0, "strength=0 必须完全不遮蔽");
        assert_eq!(mix(1.0, 0.5), 1.0, "贴图无遮蔽时任何强度都是 1.0");
    }
    // 中间值确实插值（判据得有分辨力：0.9 在 strength=0.5 下应是 0.95 而不是 0.9）
    assert!((mix(0.9, 0.5) - 0.95).abs() < 1e-6);
}

/// 着色器必须：① 用 `surface_scale.x` 缩放切线 XY；② 用 `surface_scale.y` 做 mix；
/// ③ 两条 AO 路径（合并 ORM / 独立图）**都**乘强度。
#[test]
fn shader_uses_both_components() {
    let _ = parsed();
    assert!(
        SHADER.contains("sampled.xy * u_material.surface_scale.x"),
        "法线切线分量必须乘 normalTexture.scale"
    );
    // 合并路径
    assert!(
        SHADER.contains("ao = mix(1.0, clamp(packed.r, 0.0, 1.0), u_material.surface_scale.y)"),
        "合并 ORM 路径必须按 strength 混合"
    );
    // 独立路径
    assert!(
        SHADER.contains("ao = mix(1.0, occl, u_material.surface_scale.y)"),
        "独立 AO 图路径也必须按 strength 混合（strength 是材质属性，与图存哪无关）"
    );
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / len, v[1] / len, v[2] / len]
}
