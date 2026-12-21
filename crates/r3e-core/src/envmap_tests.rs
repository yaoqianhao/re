use super::*;
use crate::material::MIN_ROUGHNESS;

fn gray(v: f32, size: usize) -> Cubemap {
    let faces = (0..CUBE_FACES)
        .map(|_| HdrImage::constant(size, size, [v, v, v]).unwrap())
        .collect();
    Cubemap::new(size, faces).unwrap()
}

/// 由行文本拼一个最小 Radiance 文件。
fn radiance_file(resolution: &str, scanlines: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n");
    out.extend_from_slice(resolution.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(scanlines);
    out
}

#[test]
fn rgbe_roundtrip_preserves_radiance() {
    for value in [0.0_f32, 0.001, 0.18, 0.5, 1.0, 4.0, 64.0, 1200.0] {
        let rgbe = linear_to_rgbe([value, value * 0.5, value * 0.25]);
        let back = rgbe_to_linear(rgbe);
        assert!(
            (back[0] - value).abs() <= value * 0.01 + 1e-6,
            "{value} → {back:?}"
        );
        assert!(back[1] <= back[0] + 1e-6 && back[2] <= back[1] + 1e-6);
    }
    // 全黑必须编码成 e = 0，解码回 0
    assert_eq!(linear_to_rgbe([0.0; 3]), [0, 0, 0, 0]);
    assert_eq!(rgbe_to_linear([0, 0, 0, 0]), [0.0; 3]);
}

#[test]
fn decode_radiance_flat_scanlines() {
    // 宽 2（< 8）走老式平面编码，逐像素 RGBE
    let mut scan = Vec::new();
    for _ in 0..4 {
        scan.extend_from_slice(&[128, 128, 128, 128]);
    }
    let bytes = radiance_file("-Y 2 +X 2", &scan);
    let img = decode_radiance(&bytes).expect("应能解码老式扫描行");
    assert_eq!((img.width(), img.height()), (2, 2));
    for px in img.pixels() {
        for c in px {
            assert!((*c - 0.5).abs() < 1e-6, "像素 {px:?} 应为 0.5");
        }
    }
}

#[test]
fn decode_radiance_rle_scanlines() {
    let width = 8_usize;
    let mut scan = vec![2u8, 2, 0, width as u8];
    // 4 个通道各一条 literal run：code = 8 后跟 8 个值
    for _ in 0..4 {
        scan.push(width as u8);
        scan.extend(vec![128u8; width].iter());
    }
    let bytes = radiance_file("-Y 1 +X 8", &scan);
    let img = decode_radiance(&bytes).expect("应能解码 RLE 扫描行");
    assert_eq!((img.width(), img.height()), (8, 1));
    for px in img.pixels() {
        assert!((px[0] - 0.5).abs() < 1e-6);
    }
    // 重复计数分支：128 + count 表示一个值重复 count 次
    let mut rle = vec![2u8, 2, 0, width as u8];
    for _ in 0..4 {
        rle.push(128 + width as u8);
        rle.push(128);
    }
    let img2 = decode_radiance(&radiance_file("-Y 1 +X 8", &rle)).expect("RLE 重复分支");
    assert!((img2.pixel(7, 0)[2] - 0.5).abs() < 1e-6);
}

#[test]
fn decode_radiance_rejects_unsupported_headers() {
    // XYZE 色彩空间不做色域转换，直接拒绝
    let mut xyze = Vec::new();
    xyze.extend_from_slice(b"#?RADIANCE\nFORMAT=32-bit_rle_xyze\n\n-Y 1 +X 8\n");
    xyze.extend([0u8; 64].iter());
    assert!(decode_radiance(&xyze).is_none());
    // 非 Radiance 文件
    assert!(decode_radiance(b"not a hdr").is_none());
    // 头正常但数据被截断
    assert!(decode_radiance(&radiance_file("-Y 2 +X 2", &[1, 2, 3, 4])).is_none());
    // 分辨率行缺项
    assert!(decode_radiance(&radiance_file("-Y 2", &[0; 32])).is_none());
}

#[test]
fn decode_radiance_honours_flip_axes() {
    // "-Y 1 -X 2"：x 方向翻转，第一列数据落到最右列
    let mut scan = Vec::new();
    scan.extend_from_slice(&[255, 0, 0, 129]); // 亮红
    scan.extend_from_slice(&[0, 0, 0, 0]); // 黑
    let img = decode_radiance(&radiance_file("-Y 1 -X 2", &scan)).unwrap();
    assert!(
        img.pixel(1, 0)[0] > img.pixel(0, 0)[0],
        "翻转后亮点应在右侧"
    );
}

#[test]
fn hdr_image_rejects_inconsistent_sizes() {
    assert!(HdrImage::new(0, 4, Vec::new()).is_none());
    assert!(HdrImage::new(2, 2, vec![[0.0; 3]; 3]).is_none());
    // 非有限 / 负分量在入口即被收敛
    let img = HdrImage::new(1, 1, vec![[f32::NAN, -3.0, 2.0]]).unwrap();
    assert_eq!(img.pixel(0, 0), [0.0, 0.0, 2.0]);
}

#[test]
fn cube_face_uv_roundtrip_is_stable() {
    for face in 0..CUBE_FACES {
        for i in 0..5 {
            for j in 0..5 {
                let u = (i as f32 + 0.5) / 5.0;
                let v = (j as f32 + 0.5) / 5.0;
                let dir = cube_face_dir(face, u, v);
                assert!((dir.length() - 1.0).abs() < 1e-5);
                let (back_face, bu, bv) = cube_dir_face(dir);
                assert_eq!(back_face, face, "面 {face} 往返变成 {back_face}");
                assert!((bu - u).abs() < 1e-4 && (bv - v).abs() < 1e-4);
            }
        }
    }
}

#[test]
fn cube_axis_centres_map_to_principal_axes() {
    let cases = [
        (0, Vec3::X),
        (1, Vec3::NEG_X),
        (2, Vec3::Y),
        (3, Vec3::NEG_Y),
        (4, Vec3::Z),
        (5, Vec3::NEG_Z),
    ];
    for (face, axis) in cases {
        let dir = cube_face_dir(face, 0.5, 0.5);
        assert!((dir - axis).length() < 1e-5, "面 {face} 中心应为 {axis:?}");
        let (f, u, v) = cube_dir_face(axis);
        assert_eq!((f, u), (face, 0.5));
        assert!((v - 0.5).abs() < 1e-5);
    }
    // 退化输入不 panic，回退 +Y 面中心
    let (f, _, _) = cube_dir_face(Vec3::ZERO);
    assert_eq!(f, 2);
}

#[test]
fn equirect_uv_places_poles_and_front() {
    let (u, v) = equirect_uv(Vec3::Y);
    assert!((v - 0.0).abs() < 1e-5);
    // 极点是经度奇异点，u 落在那条经线上都合法（此处是环绕后的 1.0 ≡ 0.0）
    assert!(u.is_finite() && (0.0..=1.0).contains(&u));
    let (_, v_bottom) = equirect_uv(Vec3::NEG_Y);
    assert!((v_bottom - 1.0).abs() < 1e-5);
    let (u_front, v_front) = equirect_uv(Vec3::X);
    assert!((u_front - 0.5).abs() < 1e-5 && (v_front - 0.5).abs() < 1e-5);
    // 经度约定对齐参考的 dirToUV：atan2(z, x)，`+Z` 落在 u = 0.75
    let (u_z, _) = equirect_uv(Vec3::Z);
    assert!(
        (u_z - 0.75).abs() < 1e-5,
        "参考 dirToUV 下 +Z 应为 0.75，实得 {u_z}"
    );
    let (u_neg_x, _) = equirect_uv(Vec3::NEG_X);
    // atan2(0, -1) = π 给出 u = 1.0，与 u = 0.0 在同一经线上（u 做水平环绕）
    assert!(
        (u_neg_x - 1.0).abs() < 1e-5 || u_neg_x.abs() < 1e-5,
        "-X 应落在 u = 1.0 ≡ 0.0，实得 {u_neg_x}"
    );
    // 水平环绕：采样 u = 0 与 u = 1 应当一致
    let img = HdrImage::new(4, 2, vec![[1.0, 0.0, 0.0]; 8]).unwrap();
    assert!((img.sample_uv(0.0, 0.5) - img.sample_uv(1.0, 0.5)).length() < 1e-5);
    // 常量图按方向采样恒为常量
    assert!((img.sample_dir(Vec3::new(0.3, -0.2, 0.9)).x - 1.0).abs() < 1e-6);
}

#[test]
fn equirect_to_cubemap_preserves_constant_and_gradient() {
    let flat = HdrImage::constant(16, 8, [0.25, 0.25, 0.25]).unwrap();
    let cube = equirect_to_cubemap(&flat, 16);
    assert_eq!(cube.face_size(), 16);
    for face in 0..CUBE_FACES {
        for px in cube.face(face).pixels() {
            assert!((px[0] - 0.25).abs() < 1e-5);
        }
    }
    // 上下渐变：+Y 面亮、-Y 面暗，中间面居中
    let mut pixels = Vec::new();
    for y in 0..32 {
        let t = 1.0 - y as f32 / 31.0;
        for _ in 0..16 {
            pixels.push([t, t, t]);
        }
    }
    let grad = HdrImage::new(16, 32, pixels).unwrap();
    let cube = equirect_to_cubemap(&grad, 16);
    let up = cube.sample_dir(Vec3::Y).x;
    let down = cube.sample_dir(Vec3::NEG_Y).x;
    let side = cube.sample_dir(Vec3::Z).x;
    assert!(up > 0.95, "天顶应接近 1，实际 {up}");
    assert!(down < 0.05, "地面应接近 0，实际 {down}");
    assert!(side > 0.4 && side < 0.6, "地平线应居中，实际 {side}");
}

#[test]
fn face_size_is_sanitized_to_power_of_two() {
    let img = HdrImage::constant(8, 4, [1.0; 3]).unwrap();
    assert_eq!(equirect_to_cubemap(&img, 100).face_size(), 128);
    assert_eq!(equirect_to_cubemap(&img, 1).face_size(), 4);
    assert_eq!(
        equirect_to_cubemap(&img, MAX_CUBE_FACE_SIZE * 4).face_size(),
        MAX_CUBE_FACE_SIZE
    );
}

#[test]
fn cubemap_rejects_invalid_layout() {
    let face = HdrImage::constant(8, 8, [1.0; 3]).unwrap();
    assert!(Cubemap::new(8, vec![face.clone(); 5]).is_none());
    assert!(Cubemap::new(7, vec![face.clone(); 6]).is_none());
    assert!(Cubemap::new(16, vec![face; 6]).is_none());
    assert!(Cubemap::new(
        MAX_CUBE_FACE_SIZE * 2,
        vec![HdrImage::constant(1, 1, [0.0; 3]).unwrap(); 6]
    )
    .is_none());
}

#[test]
fn project_irradiance_of_constant_is_pi_times_constant() {
    let level = 0.4_f32;
    let cube = gray(level, 16);
    let probe = cube.project_irradiance();
    for normal in [Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::new(0.3, 0.5, -0.8)] {
        let e = probe.irradiance(normal);
        let expected = std::f32::consts::PI * level;
        assert!(
            (e.x - expected).abs() < expected * 0.02,
            "常量图辐照度应为 πL = {expected}，实际 {e:?}"
        );
        assert!((e.y - e.x).abs() < 1e-4 && (e.z - e.x).abs() < 1e-4);
    }
    // 与程序化天空的常量解一致（同一套 Sh9::irradiance 契约）
    let projected = Sh9::project(&crate::env::EnvironmentSettings {
        sky_zenith: [level; 3],
        sky_horizon: [level; 3],
        ground: [level; 3],
        sun_intensity: 0.0,
        ..crate::env::EnvironmentSettings::default()
    });
    let a = probe.irradiance(Vec3::Y);
    let b = projected.irradiance(Vec3::Y);
    assert!(
        (a.x - b.x).abs() < b.x * 0.05,
        "立方体投影与解析投影应同量级"
    );
}

#[test]
fn cubemap_solid_angle_sums_to_four_pi() {
    let size = 32_usize;
    let inv = 2.0 / size as f32;
    let mut total = 0.0_f32;
    for _ in 0..CUBE_FACES {
        for y in 0..size {
            for x in 0..size {
                let u = (x as f32 + 0.5) * inv - 1.0;
                let v = (y as f32 + 0.5) * inv - 1.0;
                total += inv * inv / (1.0 + u * u + v * v).powf(1.5);
            }
        }
    }
    let four_pi = 4.0 * std::f32::consts::PI;
    assert!(
        (total - four_pi).abs() < four_pi * 0.01,
        "立体角和应约等于 4π，实际 {total}"
    );
}

#[test]
fn prefilter_chain_shrinks_and_converges_to_average() {
    // 左右两半不同亮度，预滤波后高层应趋近立体角平均值
    let size = 32_usize;
    let mut pixels = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            let c = if x < size / 2 { 1.0 } else { 0.0 };
            pixels.push([c, c, c]);
            let _ = y;
        }
    }
    let faces = (0..CUBE_FACES)
        .map(|_| HdrImage::new(size, size, pixels.clone()).unwrap())
        .collect();
    let cube = Cubemap::new(size, faces).unwrap();
    let chain = prefilter_specular(&cube, 6);
    assert_eq!(chain.mip_levels(), 6);
    assert_eq!(chain.base().face_size(), 32);
    for level in 1..6 {
        assert_eq!(chain.mip(level).face_size(), 32 >> level);
        assert_eq!(
            chain.mip(level).face(0).width(),
            (32 >> level).max(1) as usize
        );
    }
    // 对比度单调下降：mip5 的邻域差应远小于原图
    let spread = |c: &Cubemap| -> f32 {
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for px in c.face(4).pixels() {
            lo = lo.min(px[0]);
            hi = hi.max(px[0]);
        }
        hi - lo
    };
    assert!(spread(chain.mip(5)) < spread(chain.base()) * 0.8);
    // 层数受面长限制：32 面最多 6 层（32→16→8→4→2→1）
    assert_eq!(prefilter_specular(&cube, MAX_SPECULAR_MIPS).mip_levels(), 6);
    assert_eq!(prefilter_specular(&cube, 0).mip_levels(), 1);
}

#[test]
fn mip_for_roughness_matches_layer_roughness() {
    let levels = 6_u32;
    assert_eq!(PrefilteredEnv::mip_for_roughness(0.0, levels), 0.0);
    assert_eq!(
        PrefilteredEnv::mip_for_roughness(1.0, levels),
        (levels - 1) as f32
    );
    for level in 0..levels {
        let r = PrefilteredEnv::roughness_of(level, levels);
        let mip = PrefilteredEnv::mip_for_roughness(r, levels);
        assert!((mip - level as f32).abs() < 1e-4);
    }
    // 单层链永远采样第 0 层；越界粗糙度被夹住；NaN 用缺省粗糙度
    assert_eq!(PrefilteredEnv::mip_for_roughness(0.7, 1), 0.0);
    assert_eq!(PrefilteredEnv::mip_for_roughness(-3.0, levels), 0.0);
    assert_eq!(
        PrefilteredEnv::mip_for_roughness(9.0, levels),
        (levels - 1) as f32
    );
    let nan = PrefilteredEnv::mip_for_roughness(f32::NAN, levels);
    assert!((nan - DEFAULT_ROUGHNESS * (levels - 1) as f32).abs() < 1e-6);
    assert_eq!(PrefilteredEnv::roughness_of(0, 1), 0.0);
}

#[test]
fn build_probe_composes_stages() {
    let img = HdrImage::constant(16, 8, [0.5, 0.4, 0.3]).unwrap();
    let probe = build_probe(&img, 16, 4);
    assert_eq!(probe.mip_levels(), 4);
    assert_eq!(probe.base().face_size(), 16);
    // 每一层都保留常量特性（卷积不改变常量图）
    for level in 0..4 {
        let c = probe.mip(level).sample_dir(Vec3::new(0.5, 0.5, 0.5));
        assert!((c.x - 0.5).abs() < 0.02, "第 {level} 层 {c:?}");
    }
    // 低粗糙度几乎不模糊：镜面方向附近与原图同值
    assert!(MIN_ROUGHNESS < PrefilteredEnv::roughness_of(1, 4));
}

#[test]
fn face_rgba_layout_is_flat_rgba() {
    let cube = gray(0.5, 4);
    let data = cube.face_rgba(2);
    assert_eq!(data.len(), 4 * 4 * 4);
    assert_eq!(&data[0..4], &[0.5, 0.5, 0.5, 1.0]);
    assert_eq!(data[3], 1.0);
    assert!(data.chunks(4).all(|px| px[3] == 1.0));
}

#[test]
fn settings_default_is_inactive() {
    let s = EnvironmentMapSettings::default();
    // 缺省即「没写路径」：开关是开的，但没有来源 → 不激活，画面保持解析 IBL
    assert!(s.enabled);
    assert!(!s.is_active());
    assert!(s.is_default());
    assert_eq!(s.source_label(), "none");
    assert_eq!(s.face_size, DEFAULT_CUBE_FACE_SIZE);
    assert_eq!(s.mip_levels, DEFAULT_SPECULAR_MIPS);
}

#[test]
fn settings_sanitize_paths_and_ranges() {
    let s = EnvironmentMapSettings {
        enabled: true,
        equirect: Some("  assets/sky.hdr  ".to_string()),
        faces: Some(vec![" a.hdr".to_string(), "  ".to_string()]),
        face_size: 3,
        mip_levels: 99,
        intensity: f32::NAN,
        ..Default::default()
    }
    .sanitized();
    // 路径去空白；只有两条面的 faces 整段作废（半套面拼不出 cubemap）
    assert_eq!(s.equirect.as_deref(), Some("assets/sky.hdr"));
    assert!(s.faces.is_none());
    // 3 → 收敛到合法区间的 2 的幂；层数夹到上限；NaN 强度回落 1.0
    assert_eq!(s.face_size, 4);
    assert_eq!(s.mip_levels, MAX_SPECULAR_MIPS);
    assert_eq!(s.intensity, 1.0);
    assert!(s.is_active());
    assert_eq!(s.source_label(), "equirect");

    // 全空白的路径等于没写
    let empty = EnvironmentMapSettings {
        equirect: Some("   ".to_string()),
        ..EnvironmentMapSettings::default()
    }
    .sanitized();
    assert!(empty.equirect.is_none());
    assert!(!empty.is_active());
    assert!(empty.is_default());

    // 强度夹到 IBL 上限，负值归零
    assert_eq!(
        EnvironmentMapSettings {
            intensity: -5.0,
            ..EnvironmentMapSettings::default()
        }
        .sanitized()
        .intensity,
        0.0
    );
    assert_eq!(
        EnvironmentMapSettings {
            intensity: 1e9,
            ..EnvironmentMapSettings::default()
        }
        .sanitized()
        .intensity,
        crate::env::MAX_IBL_INTENSITY
    );
}

#[test]
fn settings_faces_take_priority_and_need_six() {
    let faces = (0..CUBE_FACES)
        .map(|i| format!("face{i}.hdr"))
        .collect::<Vec<_>>();
    let s = EnvironmentMapSettings {
        equirect: Some("sky.hdr".to_string()),
        ..EnvironmentMapSettings::with_faces(faces.clone())
    }
    .sanitized();
    assert_eq!(s.faces.as_ref().unwrap(), &faces);
    assert_eq!(s.source_label(), "faces");
    assert!(s.is_active());

    // 关掉开关后即使有路径也不激活，但配置原样保留
    let off = EnvironmentMapSettings {
        enabled: false,
        ..s.clone()
    };
    assert!(!off.is_active());
    assert_eq!(off.source_label(), "disabled");
    assert_eq!(off.faces.as_ref().unwrap(), &faces);
}

#[test]
fn settings_json_roundtrip_omits_empty_sources() {
    let text = serde_json::to_string(&EnvironmentMapSettings::with_equirect("sky.hdr")).unwrap();
    assert!(text.contains("\"equirect\":\"sky.hdr\""));
    assert!(!text.contains("faces"));
    let back: EnvironmentMapSettings = serde_json::from_str(&text).unwrap();
    assert_eq!(back.equirect.as_deref(), Some("sky.hdr"));
    assert_eq!(back.face_size, DEFAULT_CUBE_FACE_SIZE);

    // 只写一个 path 字段，其余旋钮全部走缺省
    let sparse: EnvironmentMapSettings = serde_json::from_str("{\"faces\":[\"a\",\"b\"]}").unwrap();
    assert!(sparse.enabled);
    assert_eq!(sparse.faces.unwrap().len(), 2);
}
