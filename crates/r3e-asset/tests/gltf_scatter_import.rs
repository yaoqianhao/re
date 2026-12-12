//! `KHR_materials_scatter` 的**导入侧**契约（B4）。
//!
//! 这个扩展比 B1 的漫透射更刁：它有**两张不同用途的贴图**、一个**符号敏感**的标量，
//! 而且「有因子没图」「有图没因子」两种合法写法都出现在 Khronos 官方样例里。四个
//! 容易读错的点，全部用官方样例钉住：
//!
//! 1. `scatterAnisotropy` 的合法区间是 **(-1, 1)** —— 负值是后向散射。照抄别处的
//!    0..1 钳制会把「背面亮」的材质悄悄变成各向同性，样例里 `0.999` 恰好贴着上界，
//!    钳制与否看不出差别，只能靠一条负值用例；
//! 2. `multiscatterColorFactor` 是**线性 RGB、缺省白**。写黑会让「因子 > 0 但没写
//!    颜色」的资产散射归零，比不接还难查；
//! 3. 两张贴图是**独立槽位**，而且官方样例里**没有一份材质用 `scatterStrengthTexture`**
//!    —— 那条路径一个样例都覆盖不到，必须自己造夹具（见文件末尾的合成 GLB）；
//! 4. 与 `KHR_materials_transmission` 同挂才生效（规范依赖），导入侧不做门控、
//!    如实记录，门控留给 shader —— 但测试要确认 transmission 字段确实读到了，
//!    否则「散射开着却没透射」的资产会被静默忽略。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::path::{Path, PathBuf};

use r3e_asset::{import_glb, import_gltf, AssetEntry, MaterialInfo};

fn sample(model: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("glTF-Sample-Assets/Models")
        .join(model)
        .join("glTF")
        .join(format!("{model}.gltf"));
    path.is_file().then_some(path)
}

fn load(model: &str) -> Option<AssetEntry> {
    let path = sample(model)?;
    Some(import_gltf(&path).unwrap_or_else(|e| panic!("{model} 导入失败: {e}")))
}

fn material<'a>(entry: &'a AssetEntry, name: &str) -> &'a MaterialInfo {
    entry
        .materials
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("找不到材质 `{name}`"))
}

/// 散射的两张图之外，其余扩展贴图槽必须保持 None —— 防止解析串槽。
fn assert_no_cross_talk(mat: &MaterialInfo) {
    let n = &mat.name;
    assert_eq!(mat.ext_diffuse_transmission_texture, None, "{n}");
    assert_eq!(mat.ext_diffuse_transmission_color_texture, None, "{n}");
    assert_eq!(mat.ext_retroreflection_texture, None, "{n}");
    assert_eq!(mat.ext_clearcoat_texture, None, "{n}");
    assert_eq!(mat.ext_sheen_color_texture, None, "{n}");
    assert_eq!(mat.ext_iridescence_texture, None, "{n}");
}

/// 一份材质的散射三件套（强度 / 各向异性 / 颜色）按声明原样进来。
fn assert_scatter_neutral(mat: &MaterialInfo) {
    let n = &mat.name;
    assert_eq!(
        mat.pbr_extras.scatter_strength, 0.0,
        "{n} 的散射强度应停在 0"
    );
    assert_eq!(mat.pbr_extras.scatter_anisotropy, 0.0, "{n}");
    assert_eq!(
        mat.pbr_extras.multiscatter_color,
        [1.0, 1.0, 1.0],
        "{n} 的颜色因子缺省必须是白（写黑会把散射抹成零）"
    );
    assert_eq!(mat.ext_scatter_strength_texture, None, "{n}");
    assert_eq!(mat.ext_multiscatter_color_texture, None, "{n}");
}

#[test]
fn matrix_rows_carry_scatter_under_a_transmission_factor() {
    // `ScatterTest` 是 20 份散射材质的对照矩阵：
    //   行 = transmissionFactor (0 / .25 / .5 / .75 / 1)
    //   列 = 白颜色 / 红颜色 / transmissionTexture / multiscatterColorTexture
    // 每份材质的 scatter 三件套完全相同（1.0 / 0.999 / 白），差异只在 transmission
    // 与挂哪张图 —— 正是「散射必须与透射同挂」的最小复现。
    let Some(entry) = load("ScatterTest") else {
        eprintln!("跳过：样例 ScatterTest 不存在");
        return;
    };
    assert_eq!(
        entry.materials.len(),
        29,
        "这份样例有 29 份材质（20 份散射 + 8 份 unlit 对照 + 1 份地板）"
    );

    let scatter_rows: Vec<&MaterialInfo> = entry
        .materials
        .iter()
        .filter(|m| m.pbr_extras.scatter_strength > 0.0)
        .collect();
    assert_eq!(scatter_rows.len(), 20, "应有 20 份材质声明了散射");

    for m in &scatter_rows {
        assert!(
            (m.pbr_extras.scatter_strength - 1.0).abs() < 1e-6,
            "{} 的强度",
            m.name
        );
        assert!(
            (m.pbr_extras.scatter_anisotropy - 0.999).abs() < 1e-6,
            "{} 的各向异性应为 0.999（贴着上界，被钳到 1 就看不出差别）",
            m.name
        );
        // 颜色因子分两族：`ColorFactor *` 是纯红 [1,0,0]，其余全是缺省白。
        // 这一列是「颜色因子必须按声明读入」的唯一证据 —— 若被缺省白覆盖，
        // 红列会与白列渲染成同一张图。
        let want_color = if m.name.starts_with("ColorFactor") {
            [1.0, 0.0, 0.0]
        } else {
            [1.0, 1.0, 1.0]
        };
        assert_eq!(m.pbr_extras.multiscatter_color, want_color, "{}", m.name);
        // 散射的 shader 门控依赖 transmission > 0，导入侧要如实读到因子。
        assert!(
            m.pbr_extras.transmission >= 0.0 && m.pbr_extras.transmission <= 1.0,
            "{} 的 transmission 越界",
            m.name
        );
        assert_no_cross_talk(m);
    }

    // 每列只挂一张图：没声明的那一槽必须留空。
    let white = material(&entry, "Factor 1.0");
    assert_eq!(white.ext_scatter_strength_texture, None);
    assert_eq!(white.ext_multiscatter_color_texture, None);
    assert!((white.pbr_extras.transmission - 1.0).abs() < 1e-6);

    let with_tt = material(&entry, "Texture 1.0");
    assert!(
        with_tt.ext_transmission_texture.is_some(),
        "这一列挂的是 transmissionTexture"
    );
    assert_eq!(with_tt.ext_multiscatter_color_texture, None);
    assert_eq!(with_tt.ext_scatter_strength_texture, None);

    let with_color = material(&entry, "ColorTexture 1.0");
    let color_tex = with_color
        .ext_multiscatter_color_texture
        .expect("multiscatterColorTexture 必须进颜色槽");
    assert!(
        (color_tex as usize) < entry.textures.len(),
        "颜色槽下标 {color_tex} 越界（共 {} 张）",
        entry.textures.len()
    );
    assert_eq!(
        with_color.ext_scatter_strength_texture, None,
        "这一列没声明 scatterStrengthTexture，强度槽必须留空"
    );
    // 颜色图在样例里对整列复用（index 2），两种不同的图不能落到同一槽位。
    let tt_tex = with_tt.ext_transmission_texture.unwrap();
    assert_ne!(color_tex, tt_tex, "颜色图与透射图是两张不同的图");

    // 20 份散射材质之外：unlit 对照 / 地板 / 背面，全部停在缺省（零迁移锚点）。
    for m in &entry.materials {
        if m.pbr_extras.scatter_strength == 0.0 {
            assert_scatter_neutral(m);
        }
    }
}

#[test]
fn plant_leaves_use_the_color_texture_only() {
    // `ScatterPlant` 的 leaves：唯一一份散射材质，只挂 multiscatterColorTexture
    // （index 7），强度靠因子，各向异性同样是 0.999。
    let Some(entry) = load("ScatterPlant") else {
        eprintln!("跳过：样例 ScatterPlant 不存在");
        return;
    };
    let leaves = material(&entry, "leaves");
    assert!((leaves.pbr_extras.scatter_strength - 1.0).abs() < 1e-6);
    assert!((leaves.pbr_extras.scatter_anisotropy - 0.999).abs() < 1e-6);
    assert_eq!(leaves.pbr_extras.multiscatter_color, [1.0, 1.0, 1.0]);
    assert!(
        leaves.ext_multiscatter_color_texture.is_some(),
        "leaves 的 multiscatterColorTexture 丢了"
    );
    assert_eq!(
        leaves.ext_scatter_strength_texture, None,
        "leaves 没有强度图，这一槽必须留空"
    );
    // 薄壁模式的判据：没有 volume（厚度 0），走「表面 BSDF 改写」那条路。
    assert_eq!(leaves.pbr_extras.thickness, 0.0, "leaves 是薄壁材质");
    assert_eq!(leaves.ext_thickness_texture, None);
    assert_no_cross_talk(leaves);

    // 同资产里其余四份材质没有散射 —— 包括翅膀（只开了 transmission）。
    for name in ["pot", "firefly_body", "firefly_wings", "dirt"] {
        let m = material(&entry, name);
        assert_scatter_neutral(m);
        assert_no_cross_talk(m);
    }
    assert!(
        material(&entry, "firefly_wings").pbr_extras.transmission > 0.0,
        "翅膀只开透射、不开散射 —— 这份资产正是「同挂才生效」的反例"
    );
}

#[test]
fn skull_reads_a_dark_multiscatter_color_with_zero_anisotropy() {
    // `ScatteringSkull`：唯一一份材质是**体积模式**（thicknessFactor 0.2 +
    // attenuationDistance 0.0169），颜色因子不是白而是青绿 —— 缺省值若写成
    // [1,1,1] 覆盖，骷髅会变成发白的磨砂玻璃；各向异性显式为 0，与矩阵里
    // 那些 0.999 的薄壁材质正好相反。
    let Some(entry) = load("ScatteringSkull") else {
        eprintln!("跳过：样例 ScatteringSkull 不存在");
        return;
    };
    let m = material(&entry, "subsurface_material");
    assert!((m.pbr_extras.scatter_strength - 1.0).abs() < 1e-6);
    assert_eq!(
        m.pbr_extras.scatter_anisotropy, 0.0,
        "骷髅的各向异性是显式 0（前向/后向对称）"
    );
    let c = m.pbr_extras.multiscatter_color;
    for (i, want) in [0.1683, 0.5271, 0.5906].iter().enumerate() {
        assert!(
            (c[i] - want).abs() < 5e-4,
            "颜色分量 {i} 应为 {want} 左右，实际 {}",
            c[i]
        );
    }
    // 两份贴图槽都不该被填（这份材质根本不挂散射图）。
    assert_eq!(m.ext_scatter_strength_texture, None);
    assert_eq!(m.ext_multiscatter_color_texture, None);
    // 体积模式的判据：厚度 > 0 且有厚度图 —— 渲染侧据此走「不动表面 BSDF」的分支。
    assert!(
        (m.pbr_extras.thickness - 0.2).abs() < 1e-6,
        "thicknessFactor 应为 0.2，实际 {}",
        m.pbr_extras.thickness
    );
    assert!(m.ext_thickness_texture.is_some(), "厚度图丢了");
    assert!(
        (m.pbr_extras.attenuation_distance - 0.016891_848).abs() < 1e-6,
        "衰减距离应为 0.0169 左右，实际 {}",
        m.pbr_extras.attenuation_distance
    );
    assert_no_cross_talk(m);
}

#[test]
fn anemone_scatters_without_any_scatter_texture() {
    // `ScatterAnemone` 的 Anemone：体积模式（thicknessFactor 0.01 + 厚度图），
    // 但**没有 attenuationDistance**（规范缺省 = 无限/无吸收）。这正是渲染侧
    // 「σ_t = 0 时散射权重必须是 0 而不是 1」那个坑的原始资产。
    let Some(entry) = load("ScatterAnemone") else {
        eprintln!("跳过：样例 ScatterAnemone 不存在");
        return;
    };
    let m = material(&entry, "Anemone");
    assert!((m.pbr_extras.scatter_strength - 1.0).abs() < 1e-6);
    assert!((m.pbr_extras.scatter_anisotropy - 0.999).abs() < 1e-6);
    assert_eq!(m.pbr_extras.multiscatter_color, [1.0, 1.0, 1.0]);
    assert_eq!(m.ext_scatter_strength_texture, None);
    assert_eq!(m.ext_multiscatter_color_texture, None);
    assert!(
        (m.pbr_extras.thickness - 0.01).abs() < 1e-6,
        "thicknessFactor 应为 0.01"
    );
    assert!(m.ext_thickness_texture.is_some());
    assert_eq!(
        m.pbr_extras.attenuation_distance,
        f32::INFINITY,
        "这份资产没声明 attenuationDistance —— glTF 的缺省是**无限**（= 无吸收），\
         导入侧原样保留 inf，不在这一步收敛"
    );
    // 关键的一跳：`pack()` 把非有限值收敛成 0，而 uniform 里的 0 在渲染侧的含义
    // 是「σ_t = 0 → 不散射」。两处语义（规范 inf / uniform 0）必须在这一步对齐 ——
    // 若有人把 inf 直接塞进 uniform，`1 - exp(-thick/inf)` 会算出 0 之外的脏值，
    // 或者更糟：把「无吸收」当成「无限吸收」把触手染黑（实测差 2.6%）。
    let packed = m.pbr_extras.pack();
    assert_eq!(
        packed.3[0], 0.0,
        "衰减距离进 uniform 时必须收敛成 0（= 无吸收），实际 {}",
        packed.3[0]
    );
    assert_no_cross_talk(m);

    for name in ["Little_Fish", "Rock"] {
        assert_scatter_neutral(material(&entry, name));
    }
}

#[test]
fn assets_without_the_extension_keep_neutral_defaults() {
    // 零迁移的硬锚点：整份资产没有任何散射材质时，三个字段与两个槽全部停在缺省。
    let Some(entry) = load("Box") else {
        eprintln!("跳过：样例 Box 不存在");
        return;
    };
    for m in &entry.materials {
        assert_scatter_neutral(m);
    }
}

// ---------------------------------------------------------------------------
// 合成夹具：`scatterStrengthTexture`
//
// 上面四份官方样例**没有一份**用到强度贴图 —— 那条路径（含 `texCoord` /
// `KHR_texture_transform` 登记）完全没有样例覆盖。这里用一个最小 glTF 补上：
// 打乱的槽位顺序 + 只在强度图上挂变换，任何「两张图认成一张」或「变换写到
// 颜色槽」的实现都会立刻露馅。
// ---------------------------------------------------------------------------

/// 1×1 RGBA PNG（像素 `fff` / A=128）。`image` 只按魔数嗅探，不需要真实内容。
const PNG_1X1: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 248, 255, 255, 127, 3, 0, 9,
    124, 3, 126, 145, 229, 9, 77, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// 造一份只有材质、没有网格的 glTF：贴图是两张不同的 1×1 PNG，
/// 强度图上带 `KHR_texture_transform`，颜色图**没有**。
fn write_strength_fixture(dir: &Path) -> PathBuf {
    std::fs::write(dir.join("strength.png"), PNG_1X1).expect("写强度图失败");
    std::fs::write(dir.join("color.png"), PNG_1X1).expect("写颜色图失败");

    let json = r#"{
  "asset": { "version": "2.0", "generator": "r3e-scatter-contract" },
  "extensionsUsed": [
    "KHR_materials_transmission",
    "KHR_materials_scatter",
    "KHR_texture_transform"
  ],
  "materials": [
    {
      "name": "thin_wall_with_strength_map",
      "extensions": {
        "KHR_materials_transmission": { "transmissionFactor": 0.75 },
        "KHR_materials_scatter": {
          "scatterStrengthFactor": 0.6,
          "scatterAnisotropy": -0.5,
          "multiscatterColorFactor": [0.2, 0.4, 0.6],
          "scatterStrengthTexture": {
            "index": 0,
            "extensions": {
              "KHR_texture_transform": {
                "offset": [0.25, 0.5],
                "scale": [2.0, 2.0],
                "rotation": 0.0
              }
            }
          },
          "multiscatterColorTexture": { "index": 1 }
        }
      }
    },
    {
      "name": "neutral",
      "pbrMetallicRoughness": { "baseColorFactor": [1.0, 1.0, 1.0, 1.0] }
    }
  ],
  "textures": [ { "source": 0 }, { "source": 1 } ],
  "images": [ { "uri": "strength.png" }, { "uri": "color.png" } ]
}"#;

    let path = dir.join("scatter_strength.gltf");
    std::fs::write(&path, json).expect("写 gltf 失败");
    path
}

#[test]
fn scatter_strength_texture_lands_in_its_own_slot_with_its_own_transform() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("scatter_strength_slot");
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    let path = write_strength_fixture(&dir);

    let entry = import_gltf(&path).expect("导入夹具失败");
    assert_eq!(entry.materials.len(), 2);
    let m = material(&entry, "thin_wall_with_strength_map");

    // 1. 三个标量：因子原样（不被 transmission 的 0.75 串了），各向异性 **负值保留**。
    assert!((m.pbr_extras.scatter_strength - 0.6).abs() < 1e-6);
    assert!(
        (m.pbr_extras.scatter_anisotropy + 0.5).abs() < 1e-6,
        "各向异性 -0.5 被钳成了 {}：区间必须是 (-1, 1)，负值是后向散射",
        m.pbr_extras.scatter_anisotropy
    );
    assert_eq!(m.pbr_extras.multiscatter_color, [0.2, 0.4, 0.6]);

    // 2. 两张图各进各的槽，且不是同一张（同一 image 只解码一次会把它们认成一张）。
    let s = m
        .ext_scatter_strength_texture
        .expect("scatterStrengthTexture 必须进强度槽");
    let c = m
        .ext_multiscatter_color_texture
        .expect("multiscatterColorTexture 必须进颜色槽");
    assert_ne!(s, c, "两张不同的图不能落到同一槽位");
    assert!((s as usize) < entry.textures.len());
    assert!((c as usize) < entry.textures.len());
    assert_eq!(entry.textures[s as usize].filename, "strength.png");
    assert_eq!(entry.textures[c as usize].filename, "color.png");

    // 3. 逐贴图变换只写在强度槽上：颜色槽必须还是恒等，
    //    否则「一张图的变换污染另一张」这种错误在片元里表现为整体偏移。
    use r3e_core::{UV_SLOT_MULTISCATTER_COLOR, UV_SLOT_SCATTER_STRENGTH};
    let st = m.slot_uv[UV_SLOT_SCATTER_STRENGTH];
    assert_eq!(
        st.offset,
        [0.25, 0.5],
        "强度槽的 KHR_texture_transform 丢了"
    );
    assert_eq!(st.scale, [2.0, 2.0]);
    assert!(
        m.slot_uv[UV_SLOT_MULTISCATTER_COLOR].is_identity(),
        "颜色槽没有 KHR_texture_transform，必须停在恒等"
    );

    // 4. 相邻槽位不被顺手写脏（散射排在塔图末尾，最容易被下标算错）。
    for (i, uv) in m.slot_uv.iter().enumerate() {
        if i == UV_SLOT_SCATTER_STRENGTH {
            continue;
        }
        assert!(uv.is_identity(), "槽位 {i} 的变换被串了");
    }

    // 5. 没有扩展的材质完全中性。
    assert_scatter_neutral(material(&entry, "neutral"));
}

#[test]
fn scatter_extension_is_recognized_by_renderer_facing_glb_import() {
    // `import_glb` 与 `import_gltf` 走同一套材质解析，只是容器不同：
    // 抽样一份官方 glb 确认散射字段也能从二进制容器里读出来。
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../glTF-Sample-Assets/Models/ScatterTest/glTF-Binary/ScatterTest.glb");
    if !p.exists() {
        eprintln!("跳过：ScatterTest.glb 不存在");
        return;
    }
    let entry = import_glb(&p).expect("导入 glb 失败");
    let n = entry
        .materials
        .iter()
        .filter(|m| m.pbr_extras.scatter_strength > 0.0)
        .count();
    assert_eq!(n, 20, "glb 路径同样应读到 20 份散射材质");
}
