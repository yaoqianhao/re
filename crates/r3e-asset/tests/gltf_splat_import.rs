//! B8-a 契约：`KHR_gaussian_splatting` 的端到端导入。
//!
//! 这一批**没有 R1 基线可用** —— 153 个模型 `grep gaussian` 0 命中，官方
//! Sample-Assets 目录也没有任何 splat 资产。所以判据全部来自
//! `crates/r3e-asset/tests/fixtures/splat/` 里自建的夹具（由
//! `scripts/gen_splat_fixtures.py` 生成，期望值表在脚本的 `EXPECTED` 里，
//! 测试侧按同一张表比对 —— 夹具与实现不能一起错）。
//!
//! 五条契约：
//!
//! 1. **五档夹具读对**：条数 / 反量化数值 / SH 阶数 / 颜色空间逐项相等。
//!    反量化错一档就是整体变形，容差内比对看不出来，所以是「逐一相等」不是「近似」。
//! 2. **`extensionsRequired` 能过**（方案风险 R2）：`splat_single.gltf` 把扩展写进
//!    `extensionsRequired`，严格校验必然报 `Unsupported extension`，必须走
//!    `gltf_strict_repair` 的回退解析。
//! 3. **8 条违规逐个被拒**（方案 §4.3）：资产本身仍然导入成功（点云回退形态还在），
//!    但那一段的 `splats` 必须为空 —— 「静默当点云画出来」是最坏的结果。
//! 4. **零迁移**：没有任何 splat 扩展的资产，`extensions.splats` 必须是空表。
//! 5. **回退渲染成立**：splat primitive 的 `POSITION` 是标准语义，所以它同时也会被
//!    `import_mesh` 当成 `mode = 0` 的点云导入 —— 这正是规范要求的降级形态，
//!    B8-a 一行渲染代码都不写就白拿。

use std::path::PathBuf;

use r3e_asset::{import_gltf, AssetEntry, SplatCloud, SplatColorSpace};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/splat")
        .join(name)
}

fn load(name: &str) -> AssetEntry {
    import_gltf(&fixture(name)).unwrap_or_else(|e| panic!("{name} 导入失败: {e}"))
}

/// 取唯一那团 splat（夹具都是单个 primitive）。
fn single<'a>(entry: &'a AssetEntry, name: &str) -> &'a SplatCloud {
    assert_eq!(
        entry.extensions.splats.len(),
        1,
        "{name} 应有 1 团 splat，实际 {}",
        entry.extensions.splats.len()
    );
    &entry.extensions.splats[0]
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-5
}

#[test]
fn single_splat_reads_position_scale_opacity() {
    let entry = load("splat_single.gltf");
    let cloud = single(&entry, "splat_single");
    assert_eq!(cloud.count, 1);
    assert_eq!(cloud.sh_degree, 0);
    assert_eq!(cloud.color_space, SplatColorSpace::SrgbRec709Display);
    // (0,0,0) 过镜像仍是原点
    assert_eq!(cloud.positions[0], [0.0, 0.0, 0.0]);
    for (got, want) in cloud.scales[0].iter().zip([0.1f32; 3]) {
        assert!(close(*got, want), "scale {got} != {want}");
    }
    assert!(close(cloud.opacities[0], 1.0));
    // SH 0 阶：脚本写的是 (1,0,0)
    assert!(close(cloud.sh[0][0][0], 1.0));
    assert!(close(cloud.sh[0][0][1], 0.0));
}

/// 方案风险 R2：扩展写进 `extensionsRequired` 时，严格校验必报
/// `Unsupported extension`，必须落到 `gltf_strict_repair` 的回退解析上。
#[test]
fn required_extension_still_imports() {
    let entry = load("splat_single.gltf");
    // 回退解析成立的话，几何也一起进来了（同一个 primitive 的 POSITION）。
    assert!(!entry.meshes.is_empty(), "回退解析后必须还有点云几何");
    assert_eq!(entry.extensions.splats.len(), 1);
}

/// 排序判据的**数据前提**：两个 splat 到相机原点的距离必须不同，且引擎空间的 z
/// 与 glTF 相反（`+0.5 → -0.5`）。距离一样的话 B8-b 的「对调后颜色必须变」就失效。
#[test]
fn pair_keeps_both_splats_and_mirrors_z() {
    let entry = load("splat_pair.gltf");
    let cloud = single(&entry, "splat_pair");
    assert_eq!(cloud.count, 2);
    assert_eq!(cloud.positions[0], [0.0, 0.0, -0.5]);
    assert_eq!(cloud.positions[1], [0.0, 0.0, 0.5]);
    for opacity in &cloud.opacities {
        assert!(close(*opacity, 0.5));
    }
}

/// 各向异性夹具的核心：旋转必须真的读进来（各向同性 + 旋转会掩盖「旋转没生效」）。
/// 绕 z 45° 的四元数在 Z 镜像下只有 x/y 取反，而它们本来就是 0，所以 z/w 原样保留。
#[test]
fn aniso_rotation_survives_import() {
    let entry = load("splat_aniso.gltf");
    let cloud = single(&entry, "splat_aniso");
    let expected = std::f32::consts::FRAC_PI_8;
    assert!(
        close(cloud.rotations[0][2], expected.sin()),
        "四元数 z 分量"
    );
    assert!(
        close(cloud.rotations[0][3], expected.cos()),
        "四元数 w 分量"
    );
    // 长短轴 4:1
    assert!(close(cloud.scales[0][0], 0.2));
    assert!(close(cloud.scales[0][1], 0.05));
}

/// 量化夹具：unorm8 的 51/255 与 13/255、snorm16 的四元数。
/// 反量化口径错一档（比如把 unorm8 当 u8 用）这组数会整体差 255 倍。
#[test]
fn quantized_attributes_denormalize() {
    let entry = load("splat_quantized.gltf");
    let cloud = single(&entry, "splat_quantized");
    assert!(
        close(cloud.scales[0][0], 51.0 / 255.0),
        "scale.x = {}",
        cloud.scales[0][0]
    );
    assert!(
        close(cloud.scales[0][1], 13.0 / 255.0),
        "scale.y = {}",
        cloud.scales[0][1]
    );
    assert!(
        close(cloud.opacities[0], 153.0 / 255.0),
        "opacity = {}",
        cloud.opacities[0]
    );
    let angle = std::f32::consts::FRAC_PI_8;
    let z = (angle.sin() * 32767.0).round() / 32767.0;
    let w = (angle.cos() * 32767.0).round() / 32767.0;
    assert!(
        close(cloud.rotations[0][2], z),
        "四元数 z = {}",
        cloud.rotations[0][2]
    );
    assert!(
        close(cloud.rotations[0][3], w),
        "四元数 w = {}",
        cloud.rotations[0][3]
    );
    // 反量化之后仍必须是单位四元数（模长偏差 < 1e-3）
    let len = (cloud.rotations[0][2].powi(2) + cloud.rotations[0][3].powi(2)).sqrt();
    assert!((len - 1.0).abs() < 1e-3, "模长 {len}");
}

/// SH 2 阶：0→2 阶共 9 个系数槽必须都填上，3 阶槽保持 0。
#[test]
fn sh_two_degree_fills_nine_slots() {
    let entry = load("splat_sh.gltf");
    let cloud = single(&entry, "splat_sh");
    assert_eq!(cloud.sh_degree, 2);
    // 1 阶 COEF_0 = (0.8, 0, 0)，位置是 0 阶之后的第 1 槽
    assert!(
        close(cloud.sh[0][1][0], 0.8),
        "SH1C0.x = {}",
        cloud.sh[0][1][0]
    );
    // 2 阶 5 个槽（4..9）全是 0；3 阶槽（9..16）没有定义 → 也保持 0
    let slots = &cloud.sh[0];
    assert_eq!(slots.len(), r3e_asset::SPLAT_SH_TOTAL);
    for (slot, value) in slots.iter().enumerate().skip(4) {
        assert_eq!(*value, [0.0, 0.0, 0.0], "第 {slot} 槽应为 0");
    }
}

/// 两种 `colorSpace` 都必须读成各自的值（渲染侧忽略它时，两个夹具的出图会一样）。
#[test]
fn sh_three_degree_matches_an_independent_evaluation() {
    let entry = load("splat_sh3.gltf");
    let cloud = single(&entry, "splat_sh3");
    assert_eq!(cloud.sh_degree, 3, "这档夹具就是要考 3 阶");
    // 期望值由 `scripts/gen_splat_fixtures.py` 的 `sh_color` **独立实现**算出
    // （那份实现只抄规范附录 A 的基函数，与本仓 Rust 代码零共享）。
    // 表里是 glTF 轴的方向；引擎坐标 Z 镜像，所以传 `(x, y, −z)`。
    let cases: [([f32; 3], [f32; 3]); 5] = [
        ([0.0, 0.0, -1.0], [0.951761, 0.529533, 0.357389]),
        ([0.0, 1.0, 0.0], [0.665946, 0.409087, 0.193532]),
        ([0.6, 0.8, 0.0], [0.750254, 0.724612, 0.347072]),
        ([-0.4, 0.5, -0.8], [0.785305, 0.556578, 0.488545]),
        // 绿色在这里被钳到 1.0 —— 顺带钉住「高阶项可以把和推出 [0,1]」那条
        ([0.0, 0.0, 1.0], [0.612429, 1.0, 0.655930]),
    ];
    for (gltf_dir, expected) in cases {
        let direction = r3e_core::Vec3::new(gltf_dir[0], gltf_dir[1], -gltf_dir[2]);
        let color = cloud.color_at(0, direction);
        for (channel, want) in expected.iter().enumerate() {
            assert!(
                (color[channel] - want).abs() < 1e-4,
                "方向 {gltf_dir:?} 的第 {channel} 通道应为 {want}，实际 {}",
                color[channel]
            );
        }
    }
}

#[test]
fn color_space_is_read_verbatim() {
    assert_eq!(
        single(&load("splat_lin.gltf"), "splat_lin").color_space,
        SplatColorSpace::LinRec709Display
    );
    assert_eq!(
        single(&load("splat_single.gltf"), "splat_single").color_space,
        SplatColorSpace::SrgbRec709Display
    );
}

/// 8 条违规：资产仍能导入（点云回退形态在），但那一段的 splats 必须为空。
///
/// 「静默当点云画出来」是最坏的结果 —— 违规数据被当成正确的 splat 位姿去排序合成，
/// 画面错得莫名其妙。所以这一条判据看的是「有没有被拒」，不是「有没有报错」。
#[test]
fn violations_are_rejected_but_asset_still_imports() {
    for name in [
        "reject_kernel.gltf",
        "reject_projection.gltf",
        "reject_sorting.gltf",
        "reject_sh_partial.gltf",
        "reject_mode.gltf",
        "reject_negative_scale.gltf",
        "reject_opacity_range.gltf",
        "reject_rotation_non_unit.gltf",
    ] {
        let entry = load(name);
        assert!(
            entry.extensions.splats.is_empty(),
            "{name} 的 splat 不该被接受，实际收了 {} 团",
            entry.extensions.splats.len()
        );
    }
}

/// 回退渲染成立：splat primitive 的点云几何必须还在（`mode = 0` → `primitive_mode = 0`）。
///
/// 这是「不支持本扩展的实现按基础规范画点云」那条回退路径在本仓的落点，
/// 也是 B8-a 唯一交付的可见形态。
#[test]
fn splat_primitive_still_yields_a_point_cloud() {
    let entry = load("splat_single.gltf");
    let mesh = entry.meshes.first().expect("应有网格");
    assert_eq!(
        mesh.primitive_mode, 0,
        "splat primitive 的 mode 必须是 POINTS"
    );
    assert_eq!(mesh.positions.len(), 1, "一个 splat 一个顶点");
}

/// 零迁移的正面判据：没有任何 splat 扩展的资产，`splats` 必须是空表。
/// 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。
#[test]
fn assets_without_the_extension_report_no_splats() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../glTF-Sample-Assets/Models/Box/glTF/Box.gltf");
    if !path.is_file() {
        eprintln!("跳过：没有 glTF-Sample-Assets");
        return;
    }
    let entry = import_gltf(&path).expect("Box 应能导入");
    assert!(entry.extensions.splats.is_empty());
}
