//! `KHR_animation_pointer` → `KHR_texture_transform` 的**逐贴图** UV 动画契约（B5）。
//!
//! 这条路径在 B5 之前只认 `rotation`，而且按**材质级**施加：同一材质的底色与金属
//! 粗糙度被一起转。`AnimationPointerUVs` 正是靠「各贴图各转各的」出效果，所以这里
//! 用官方样例钉四件事，再补一份合成夹具覆盖样例覆盖不到的分支：
//!
//! 1. **寻址**：一条 pointer 只作用于它指定的那**一个**贴图槽。样例里 103 条通道
//!    落在 19 个槽位上（`specularTexture` / `specularColorTexture` 名字互相包含，
//!    是最容易串槽的一对）；同一材质的两张图必须各自成轨，不能合成一条；
//! 2. **真实路径形态**：`KHR_texture_transform` 挂在该贴图节点自己的 `extensions`
//!    下，路径里 `KHR_texture_transform` 的**前一段永远是字面量 `extensions`**。
//!    按「前一段」读贴图名会 103 条全部落空——样例本身就是这条回归的守卫；
//! 3. **静态基线**：动画化的是属性本身（替换而非叠加）。样例里所有材质的静态
//!    `slot_uv` 都是恒等，看不出「缺值通道」有没有回落，必须用合成夹具补：
//!    只动 `offset` 的槽，`rotation` / `scale` 必须还是静态值，不能被抹成 0 / 1；
//! 4. **三通道时间轴合并**：`offset` / `scale` / `rotation` 是三条独立 accessor，
//!    时间轴可以不同。合并之后任一时刻都能求值，且缺值一路回落静态值。
//!
//! 样例缺失时跳过（`glTF-Sample-Assets` 是仓库资产，精简镜像里可能没有）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use r3e_asset::{import_gltf, AssetEntry};
use r3e_core::uv_transform::*;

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

/// 把轨道按槽位聚合：槽位 → 引用该槽的材质下标集合。
fn by_slot(entry: &AssetEntry) -> BTreeMap<u8, Vec<u32>> {
    let mut out: BTreeMap<u8, Vec<u32>> = BTreeMap::new();
    for t in &entry.uv_animations {
        out.entry(t.slot).or_default().push(t.material_index);
    }
    out
}

#[test]
fn pointer_channels_land_on_the_19_sampled_slots() {
    let Some(entry) = load("AnimationPointerUVs") else {
        eprintln!("跳过：缺少 AnimationPointerUVs 样例");
        return;
    };
    // 103 条通道 / 99 个 (材质, 槽) 组合：同一槽上有 2 条通道时（样例里 4 个
    // `metallicRoughnessTexture` 槽各带 offset+rotation）合成一条轨道。
    assert_eq!(
        entry.uv_animations.len(),
        99,
        "103 条通道应合成 99 条逐槽轨道（实际 {}）",
        entry.uv_animations.len()
    );

    let slots = by_slot(&entry);
    assert_eq!(
        slots.len(),
        19,
        "样例动画化 19 个贴图槽：{:?}",
        slots.keys()
    );

    // 每个槽的轨道条数与样例里该贴图名的通道数一致 —— 名字互相包含的
    // `specularTexture` / `specularColorTexture` 必须各 6 条，不能互相吃掉。
    let expect: [(usize, usize); 19] = [
        (UV_SLOT_BASE_COLOR, 3),
        (UV_SLOT_NORMAL, 3),
        (UV_SLOT_METALLIC_ROUGHNESS, 6),
        (UV_SLOT_OCCLUSION, 6),
        (UV_SLOT_EMISSIVE, 3),
        (UV_SLOT_TRANSMISSION, 6),
        (UV_SLOT_THICKNESS, 6),
        (UV_SLOT_CLEARCOAT, 6),
        (UV_SLOT_SPECULAR, 6),
        (UV_SLOT_SPECULAR_COLOR, 6),
        (UV_SLOT_SHEEN_COLOR, 6),
        (UV_SLOT_SHEEN_ROUGHNESS, 6),
        (UV_SLOT_IRIDESCENCE, 6),
        (UV_SLOT_IRIDESCENCE_THICKNESS, 6),
        (UV_SLOT_ANISOTROPY, 3),
        (UV_SLOT_CLEARCOAT_ROUGHNESS, 6),
        (UV_SLOT_CLEARCOAT_NORMAL, 3),
        (UV_SLOT_DIFFUSE_TRANSMISSION, 6),
        (UV_SLOT_DIFFUSE_TRANSMISSION_COLOR, 6),
    ];
    for (slot, want) in expect {
        let got = slots.get(&(slot as u8)).map_or(0, |v| v.len());
        assert_eq!(
            got,
            want,
            "槽 {slot} 的轨道条数不对（{:?}）",
            slots.get(&(slot as u8))
        );
    }
}

#[test]
fn every_sampled_track_has_the_sample_keyframes() {
    let Some(entry) = load("AnimationPointerUVs") else {
        eprintln!("跳过：缺少 AnimationPointerUVs 样例");
        return;
    };
    for t in &entry.uv_animations {
        // 样例里每条通道都是 2 帧、0 → 6 秒；轨道时间轴取自通道本身，
        // 不是全局动画时长（后者会让所有轨道无条件铺满，掩盖丢帧）。
        assert_eq!(
            t.keys.len(),
            2,
            "material#{} slot {} 应是 2 关键帧",
            t.material_index,
            t.slot
        );
        assert!((t.keys[0].time - 0.0).abs() < 1e-6);
        assert!(
            (t.keys[1].time - 6.0).abs() < 1e-6,
            "material#{} slot {} 末帧时间 {}",
            t.material_index,
            t.slot,
            t.keys[1].time
        );
        assert!(
            (t.duration() - 6.0).abs() < 1e-6,
            "duration 必须取末帧时间，播放循环才不回卷"
        );
    }
}

#[test]
fn rotation_track_only_touches_rotation() {
    let Some(entry) = load("AnimationPointerUVs") else {
        eprintln!("跳过：缺少 AnimationPointerUVs 样例");
        return;
    };
    // material#21 只动画化 `emissiveTexture` 的 rotation（0 → π/2）；offset / scale
    // 必须回落到**材质静态值**，而不是被抹成 0 / 1。这里的静态 offset 恰好不是
    // 恒等（[-0.219, 0.148]），才让「回落」与「清零」两种实现分得开。
    let t = entry
        .uv_animations
        .iter()
        .find(|t| t.material_index == 21 && t.slot == UV_SLOT_EMISSIVE as u8)
        .expect("material#21 的 emissiveTexture 应有 rotation 轨道");
    let base = entry.materials[21].slot_uv[UV_SLOT_EMISSIVE];
    assert_ne!(
        base.offset,
        [0.0, 0.0],
        "样例里这一槽的静态 offset 不是恒等"
    );
    assert_eq!(t.keys[0].rotation, 0.0);
    assert!((t.keys[1].rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    for k in &t.keys {
        assert_eq!(k.offset, base.offset, "rotation 轨道不能改 offset");
        assert_eq!(k.scale, base.scale, "rotation 轨道不能改 scale");
    }
    // 中点走线性插值：π/4。
    let mid = t.sample(3.0).unwrap();
    assert!((mid.rotation - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
}

#[test]
fn two_slots_of_one_material_do_not_share_a_track() {
    let Some(entry) = load("AnimationPointerUVs") else {
        eprintln!("跳过：缺少 AnimationPointerUVs 样例");
        return;
    };
    // material#1 同时动画化了 `diffuseTransmissionTexture` 与
    // `diffuseTransmissionColorTexture` 的 offset —— 旧实现会合成一条、
    // 把两张图一起转。这里必须是两条独立轨道，且各自指向自己的槽。
    let mine: Vec<&r3e_core::UvTrack> = entry
        .uv_animations
        .iter()
        .filter(|t| t.material_index == 1)
        .collect();
    assert_eq!(mine.len(), 2, "material#1 应有两条互不覆盖的轨道");
    let slots: Vec<u8> = mine.iter().map(|t| t.slot).collect();
    assert!(
        slots.contains(&(UV_SLOT_DIFFUSE_TRANSMISSION as u8)),
        "{slots:?}"
    );
    assert!(
        slots.contains(&(UV_SLOT_DIFFUSE_TRANSMISSION_COLOR as u8)),
        "{slots:?}"
    );
}

// ---------------------------------------------------------------------------
// 合成夹具：静态基线 + 三通道时间轴合并（官方样例全是恒等基线，覆盖不到）
// ---------------------------------------------------------------------------

const PNG_1X1: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 248, 255, 255, 127, 3, 0, 9,
    124, 3, 126, 145, 229, 9, 77, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// 把 f32 序列拼成小端字节。
fn bytes_of(vals: &[f32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// 造一份「底色带静态变换 + 只动 offset/scale，法线只动 rotation」的 glTF。
///
/// 四条曲线的时间轴**故意不同**：offset 到 2 秒、scale 到 1 秒、rotation 到 1.5 秒。
fn write_baseline_fixture(dir: &Path) -> PathBuf {
    std::fs::write(dir.join("t.png"), PNG_1X1).expect("写贴图失败");

    // 缓冲布局：timesA | offsetVals | timesB | scaleVals | timesC | rotVals
    let times_a = [0.0f32, 2.0];
    let offset_vals = [0.25f32, 0.5, 0.75, 0.5];
    let times_b = [0.0f32, 1.0];
    let scale_vals = [1.5f32, 1.5, 2.5, 2.5];
    let times_c = [0.0f32, 1.5];
    let rot_vals = [0.0f32, std::f32::consts::FRAC_PI_2];

    let mut bin: Vec<u8> = Vec::new();
    let mut offsets = [0usize; 6];
    for (i, chunk) in [
        times_a.as_slice(),
        offset_vals.as_slice(),
        times_b.as_slice(),
        scale_vals.as_slice(),
        times_c.as_slice(),
        rot_vals.as_slice(),
    ]
    .iter()
    .enumerate()
    {
        offsets[i] = bin.len();
        bin.extend(bytes_of(chunk));
    }
    std::fs::write(dir.join("data.bin"), &bin).expect("写 bin 失败");

    // 每段单独一个 bufferView：accessor 的 bufferView 下标 = 段下标，byteOffset 0。
    let views: Vec<String> = offsets
        .iter()
        .zip([
            times_a.len() * 4,
            offset_vals.len() * 4,
            times_b.len() * 4,
            scale_vals.len() * 4,
            times_c.len() * 4,
            rot_vals.len() * 4,
        ])
        .map(|(off, len)| {
            format!("{{ \"buffer\": 0, \"byteOffset\": {off}, \"byteLength\": {len} }}")
        })
        .collect();

    let accessor = |view: usize, count: usize, kind: &str| {
        format!(
            "{{ \"bufferView\": {view}, \"componentType\": 5126, \"count\": {count}, \"type\": \"{kind}\" }}"
        )
    };

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-uv-pointer-contract" }},
  "extensionsUsed": ["KHR_texture_transform", "KHR_animation_pointer"],
  "buffers": [ {{ "uri": "data.bin", "byteLength": {} }} ],
  "bufferViews": [ {} ],
  "accessors": [
    {},
    {},
    {},
    {},
    {},
    {}
  ],
  "materials": [
    {{
      "name": "baseline_mat",
      "pbrMetallicRoughness": {{
        "baseColorTexture": {{
          "index": 0,
          "extensions": {{
            "KHR_texture_transform": {{
              "offset": [0.25, 0.5],
              "rotation": 0.75,
              "scale": [1.5, 1.5]
            }}
          }}
        }}
      }},
      "normalTexture": {{ "index": 0 }}
    }}
  ],
  "textures": [ {{ "source": 0 }} ],
  "images": [ {{ "uri": "t.png" }} ],
  "animations": [
    {{
      "samplers": [
        {{ "input": 0, "output": 1, "interpolation": "LINEAR" }},
        {{ "input": 2, "output": 3, "interpolation": "LINEAR" }},
        {{ "input": 4, "output": 5, "interpolation": "LINEAR" }}
      ],
      "channels": [
        {{
          "sampler": 0,
          "target": {{
            "path": "pointer",
            "extensions": {{
              "KHR_animation_pointer": {{
                "pointer": "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform/offset"
              }}
            }}
          }}
        }},
        {{
          "sampler": 1,
          "target": {{
            "path": "pointer",
            "extensions": {{
              "KHR_animation_pointer": {{
                "pointer": "/materials/0/pbrMetallicRoughness/baseColorTexture/extensions/KHR_texture_transform/scale"
              }}
            }}
          }}
        }},
        {{
          "sampler": 2,
          "target": {{
            "path": "pointer",
            "extensions": {{
              "KHR_animation_pointer": {{
                "pointer": "/materials/0/normalTexture/extensions/KHR_texture_transform/rotation"
              }}
            }}
          }}
        }}
      ]
    }}
  ]
}}"#,
        bin.len(),
        views.join(", "),
        accessor(0, 2, "SCALAR"),
        accessor(1, 2, "VEC2"),
        accessor(2, 2, "SCALAR"),
        accessor(3, 2, "VEC2"),
        accessor(4, 2, "SCALAR"),
        accessor(5, 2, "SCALAR"),
    );
    let path = dir.join("uv_pointer_baseline.gltf");
    std::fs::write(&path, json).expect("写 gltf 失败");
    path
}

#[test]
fn static_transform_survives_channels_that_are_not_animated() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("uv_pointer_baseline");
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    let path = write_baseline_fixture(&dir);

    let entry = import_gltf(&path).expect("导入夹具失败");
    // 只有 baseColor 与 normal 两个槽有通道；emissive 没有，不该凭空造轨道。
    assert_eq!(
        entry.uv_animations.len(),
        2,
        "应只有两条轨道（{:?}）",
        entry
            .uv_animations
            .iter()
            .map(|t| (t.material_index, t.slot))
            .collect::<Vec<_>>()
    );

    let base = entry
        .uv_animations
        .iter()
        .find(|t| t.slot == UV_SLOT_BASE_COLOR as u8)
        .expect("底色槽应有轨道");
    assert_eq!(base.material_index, 0);

    // 1. 时间轴合并：offset(0..2) 与 scale(0..1) 的并集 = [0, 1, 2]。
    let times: Vec<f32> = base.keys.iter().map(|k| k.time).collect();
    assert_eq!(times, vec![0.0, 1.0, 2.0], "三通道时间轴应合并去重");

    // 2. 没被动画化的 `rotation` 一路回落到静态 0.75（抹成 0 会让整张贴图不转）。
    for k in &base.keys {
        assert!(
            (k.rotation - 0.75).abs() < 1e-6,
            "静态 rotation 0.75 丢了：{}",
            k.rotation
        );
    }

    // 3. `scale` 通道只到 1 秒，之后钳制在末值 2.5。
    assert!((base.keys[0].scale[0] - 1.5).abs() < 1e-6);
    assert!((base.keys[1].scale[0] - 2.5).abs() < 1e-6);
    assert!((base.keys[2].scale[0] - 2.5).abs() < 1e-6, "末帧应钳制");

    // 4. `offset` 在合并出来的中间时刻也要能求值（只动一条通道的槽不能跳）。
    assert!((base.keys[1].offset[0] - 0.5).abs() < 1e-6);
    assert!((base.sample(0.5).unwrap().offset[0] - 0.375).abs() < 1e-6);

    // 5. 法线槽没有静态变换：offset / scale 必须回落到恒等，rotation 走通道。
    let n = entry
        .uv_animations
        .iter()
        .find(|t| t.slot == UV_SLOT_NORMAL as u8)
        .expect("法线槽应有轨道");
    assert_eq!(n.keys.len(), 2);
    for k in &n.keys {
        assert_eq!(k.offset, [0.0, 0.0]);
        assert_eq!(k.scale, [1.0, 1.0]);
    }
    assert!((n.sample(0.75).unwrap().rotation - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
}

#[test]
fn assets_without_pointer_uv_channels_get_no_tracks() {
    // 零迁移守卫：没有任何 pointer UV 通道的资产，`uv_animations` 必须为空表
    // （空表是运行时不建实例、渲染侧不热写 `tex_uv` 的唯一开关）。
    let Some(entry) = load("Box") else {
        eprintln!("跳过：缺少 Box 样例");
        return;
    };
    assert!(
        entry.uv_animations.is_empty(),
        "Box 不该有 UV 动画轨道（{} 条）",
        entry.uv_animations.len()
    );
}
