//! `KHR_animation_pointer` → `KHR_lights_punctual/lights/N/intensity` 的导入契约。
//!
//! 这条路径在官方样例里**一个都没有**（`LightVisibility` 只动画化 `visible`），
//! 所以整套断言都跑在自建夹具上。夹具同时覆盖三件容易错的事：
//!
//! 1. **寻址是灯定义下标**（`lights/N`，不是 `nodes/N`）：`LightAsset::light_index`
//!    必须填对，否则运行时拼不出灯 key，轨道永远驱动不到任何东西；
//! 2. **同族属性不能串**：`lights/0/color` 与 `lights/0/range` 也是 pointer 可达的
//!    属性，但它们不是强度 —— 只认以 `/intensity` 结尾的路径；
//! 3. **插值方式保住**：`STEP` 要能原样带到运行时（否则闪烁会变成渐变）；
//!    `CUBICSPLINE` 在导入期加密成密集关键帧（切线装不进 `IntensityKey`），
//!    加密后必须仍然落在两端顶点值上。

use std::path::{Path, PathBuf};

use r3e_asset::import_gltf;

/// 把 f32 序列拼成小端字节。
fn bytes_of(vals: &[f32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// 写一份「一盏点光 + 一条 intensity pointer 通道」的 glTF。
///
/// `extra_pointer` 用来追加一条同族的其它属性通道（判据用它验「不串槽」）。
fn write_fixture(
    dir: &Path,
    file: &str,
    interpolation: &str,
    extra_pointer: Option<&str>,
    cubic: bool,
) -> PathBuf {
    let times = [0.0f32, 0.5, 1.0];
    // CUBICSPLINE 每个时刻占 3 个输出（入切线、顶点、出切线）
    let values: Vec<f32> = if cubic {
        let mut v = Vec::new();
        for value in [0.5f32, 2.0, 8.0] {
            v.extend([0.0, value, 0.0]);
        }
        v
    } else {
        vec![0.5, 2.0, 8.0]
    };

    let times_at = 0usize;
    let values_at = times.len() * 4;
    let mut bin = bytes_of(&times);
    bin.extend(bytes_of(&values));
    std::fs::write(dir.join(format!("{file}.bin")), &bin).expect("写 bin 失败");

    let count = if cubic { times.len() * 3 } else { times.len() };
    // 这条字符串里没有插值（`{{` 是给外层 `format!` 转义用的），不能套 `format!`
    let mut channels = vec![String::from(
        r#"{
          "sampler": 0,
          "target": {
            "path": "pointer",
            "extensions": {
              "KHR_animation_pointer": {
                "pointer": "/extensions/KHR_lights_punctual/lights/0/intensity"
              }
            }
          }
        }"#,
    )];
    let mut samplers = vec![format!(
        r#"{{ "input": 0, "output": 1, "interpolation": "{interpolation}" }}"#
    )];
    if let Some(pointer) = extra_pointer {
        // 第二条通道复用同一条时间轴，值也复用（内容无所谓，只要不被认成强度）
        samplers.push(format!(
            r#"{{ "input": 0, "output": 1, "interpolation": "{interpolation}" }}"#
        ));
        channels.push(format!(
            r#"{{
              "sampler": 1,
              "target": {{
                "path": "pointer",
                "extensions": {{
                  "KHR_animation_pointer": {{ "pointer": "{pointer}" }}
                }}
              }}
            }}"#
        ));
    }

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-light-intensity-contract" }},
  "extensionsUsed": ["KHR_lights_punctual", "KHR_animation_pointer"],
  "extensions": {{
    "KHR_lights_punctual": {{
      "lights": [ {{ "type": "point", "intensity": 1.0, "range": 10.0, "color": [1.0, 1.0, 1.0] }} ]
    }}
  }},
  "buffers": [ {{ "uri": "{file}.bin", "byteLength": {} }} ],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": {times_at}, "byteLength": {} }},
    {{ "buffer": 0, "byteOffset": {values_at}, "byteLength": {} }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "SCALAR" }},
    {{ "bufferView": 1, "componentType": 5126, "count": {count}, "type": "SCALAR" }}
  ],
  "nodes": [
    {{
      "name": "lamp",
      "extensions": {{ "KHR_lights_punctual": {{ "light": 0 }} }}
    }}
  ],
  "scenes": [ {{ "nodes": [0] }} ],
  "scene": 0,
  "animations": [
    {{
      "samplers": [ {} ],
      "channels": [ {} ]
    }}
  ]
}}"#,
        bin.len(),
        times.len() * 4,
        values.len() * 4,
        samplers.join(", "),
        channels.join(", ")
    );
    let path = dir.join(format!("{file}.gltf"));
    std::fs::write(&path, json).expect("写 gltf 失败");
    path
}

fn fixture_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    dir
}

#[test]
fn linear_intensity_track_lands_on_the_light_definition() {
    let dir = fixture_dir("light_intensity_linear");
    let path = write_fixture(&dir, "linear", "LINEAR", None, false);
    let entry = import_gltf(&path).expect("导入夹具失败");

    // 灯本身：静态强度照原样带出，并且记下了它来自哪个**定义**
    assert_eq!(entry.lights.len(), 1);
    let light = &entry.lights[0];
    assert_eq!(light.intensity, 1.0);
    assert_eq!(light.light_index, 0, "light_index 必须是 lights[] 的下标");
    assert_eq!(light.node_index, 0);

    // 轨道：一条、指向 lights#0、三个关键帧、线性
    assert_eq!(entry.intensity_animations.len(), 1);
    let track = &entry.intensity_animations[0];
    assert_eq!(track.light_index, 0);
    assert!(!track.step, "LINEAR 不该被标成 STEP");
    let values: Vec<f32> = track.keys.iter().map(|k| k.intensity).collect();
    assert_eq!(values, vec![0.5, 2.0, 8.0], "关键帧值必须原样带出");
    // 采样语义：中点插值，首末钳制
    assert!((track.sample(0.25).unwrap() - 1.25).abs() < 1e-5);
    assert!((track.duration() - 1.0).abs() < 1e-5);
}

#[test]
fn step_interpolation_is_preserved() {
    let dir = fixture_dir("light_intensity_step");
    let path = write_fixture(&dir, "step", "STEP", None, false);
    let entry = import_gltf(&path).expect("导入夹具失败");
    let track = &entry.intensity_animations[0];
    assert!(track.step, "STEP 必须原样保留");
    // 左闭右开：0.5 这一刻已经是 2.0
    assert_eq!(track.sample(0.49), Some(0.5));
    assert_eq!(track.sample(0.5), Some(2.0));
}

#[test]
fn cubic_spline_is_densified_but_keeps_the_vertices() {
    let dir = fixture_dir("light_intensity_cubic");
    let path = write_fixture(&dir, "cubic", "CUBICSPLINE", None, true);
    let entry = import_gltf(&path).expect("导入夹具失败");
    let track = &entry.intensity_animations[0];
    // 2 个区间 × 4 段 + 末帧补齐 = 9 个关键帧（切线的三段输出已被摊平）
    assert_eq!(
        track.keys.len(),
        9,
        "CUBICSPLINE 应加密成 9 帧，实际 {:?}",
        track.keys.iter().map(|k| k.intensity).collect::<Vec<_>>()
    );
    assert!(
        (track.keys[0].intensity - 0.5).abs() < 1e-5,
        "首帧必须仍是顶点值"
    );
    assert!(
        (track.keys[8].intensity - 8.0).abs() < 1e-5,
        "末帧必须仍是顶点值"
    );
    // 切线全 0 的单调曲线：加密后不该出现回落
    assert!(track
        .keys
        .windows(2)
        .all(|w| w[1].intensity >= w[0].intensity - 1e-5));
}

/// 同族属性（颜色 / 距离）不能被当成强度：那会把颜色通道塞进标量轨道。
#[test]
fn other_light_properties_do_not_become_intensity_tracks() {
    let dir = fixture_dir("light_intensity_sibling");
    let path = write_fixture(
        &dir,
        "sibling",
        "LINEAR",
        Some("/extensions/KHR_lights_punctual/lights/0/color"),
        false,
    );
    let entry = import_gltf(&path).expect("导入夹具失败");
    assert_eq!(
        entry.intensity_animations.len(),
        1,
        "只有 `/intensity` 该成轨道，`/color` 必须是 0 条（{:?}）",
        entry
            .intensity_animations
            .iter()
            .map(|t| t.light_index)
            .collect::<Vec<_>>()
    );
}
