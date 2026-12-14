//! `KHR_animation_pointer` → `cameras/N/<prop>` 的导入契约（C-8）。
//!
//! 与灯强度动画同构的自建夹具路线（样本 0 命中）。锁四件事：
//!
//! 1. **寻址是 `cameras[]` 定义下标**：`camera_index` 必须对位；
//! 2. **同族不串**：`znear` 通道不落 YFov 轨道，多属性各归各；
//! 3. **插值方式保住**：STEP 原样保留、CUBICSPLINE 加密保端点；
//! 4. **零迁移**：无 pointer 相机通道的资产 `camera_animations` 为空。

use std::path::{Path, PathBuf};

use r3e_asset::import_gltf;
use r3e_core::camera_anim::CameraProp;

/// 把 f32 序列拼成小端字节。
fn bytes_of(vals: &[f32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// 写一份「一台透视相机 + pointer 投影通道」的 glTF。
///
/// `pointers` 列出全部通道的 pointer 路径（复用同一条时间轴与数值）。
fn write_fixture(
    dir: &Path,
    file: &str,
    interpolation: &str,
    pointers: &[&str],
    cubic: bool,
) -> PathBuf {
    let times = [0.0f32, 0.5, 1.0];
    let values: Vec<f32> = if cubic {
        let mut v = Vec::new();
        for value in [40.0f32, 60.0, 90.0] {
            v.extend([0.0, value, 0.0]);
        }
        v
    } else {
        vec![40.0, 60.0, 90.0]
    };

    let times_at = 0usize;
    let values_at = times.len() * 4;
    let mut bin = bytes_of(&times);
    bin.extend(bytes_of(&values));
    std::fs::write(dir.join(format!("{file}.bin")), &bin).expect("写 bin 失败");

    let count = if cubic { times.len() * 3 } else { times.len() };
    let channels: Vec<String> = pointers
        .iter()
        .enumerate()
        .map(|(i, pointer)| {
            format!(
                r#"{{
          "sampler": {i},
          "target": {{
            "path": "pointer",
            "extensions": {{
              "KHR_animation_pointer": {{ "pointer": "{pointer}" }}
            }}
          }}
        }}"#
            )
        })
        .collect();
    let samplers: Vec<String> = pointers
        .iter()
        .map(|_| format!(r#"{{ "input": 0, "output": 1, "interpolation": "{interpolation}" }}"#))
        .collect();

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-camera-anim-contract" }},
  "extensionsUsed": ["KHR_animation_pointer"],
  "cameras": [
    {{ "type": "perspective", "perspective": {{ "yfov": 1.0, "znear": 0.1, "zfar": 100.0 }} }}
  ],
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
    {{ "name": "cam", "camera": 0 }}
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
fn linear_camera_track_lands_on_definition() {
    let dir = fixture_dir("camera_anim_linear");
    let path = write_fixture(&dir, "linear", "LINEAR", &["/cameras/0/yfov"], false);
    let entry = import_gltf(&path).expect("导入夹具失败");

    // 相机本身照常导入
    assert_eq!(entry.cameras.len(), 1);

    // 轨道：一条、指向 cameras#0 的 yfov、三个关键帧、线性
    assert_eq!(entry.camera_animations.len(), 1);
    let track = &entry.camera_animations[0];
    assert_eq!(track.camera_index, 0);
    assert_eq!(track.prop, CameraProp::YFov);
    assert!(!track.step, "LINEAR 不该被标成 STEP");
    let values: Vec<f32> = track.keys.iter().map(|k| k.value).collect();
    assert_eq!(values, vec![40.0, 60.0, 90.0], "关键帧值必须原样带出");
    assert!((track.sample(0.25).unwrap() - 50.0).abs() < 1e-5);
    assert!((track.duration() - 1.0).abs() < 1e-5);
}

#[test]
fn sibling_props_do_not_cross() {
    let dir = fixture_dir("camera_anim_sibling");
    let path = write_fixture(
        &dir,
        "sibling",
        "LINEAR",
        &["/cameras/0/znear", "/cameras/0/zfar"],
        false,
    );
    let entry = import_gltf(&path).expect("导入夹具失败");
    assert_eq!(
        entry.camera_animations.len(),
        2,
        "znear / zfar 各一条，不串不并"
    );
    let props: Vec<CameraProp> = entry.camera_animations.iter().map(|t| t.prop).collect();
    assert!(props.contains(&CameraProp::ZNear));
    assert!(props.contains(&CameraProp::ZFar));
    assert!(
        !props.contains(&CameraProp::YFov),
        "znear/zfar 通道不得落进 YFov 轨道"
    );
}

#[test]
fn step_interpolation_is_preserved() {
    let dir = fixture_dir("camera_anim_step");
    let path = write_fixture(&dir, "step", "STEP", &["/cameras/0/yfov"], false);
    let entry = import_gltf(&path).expect("导入夹具失败");
    let track = &entry.camera_animations[0];
    assert!(track.step, "STEP 必须原样保留");
    assert_eq!(track.sample(0.49), Some(40.0));
    assert_eq!(track.sample(0.5), Some(60.0));
}

#[test]
fn cubic_is_densified_keeping_vertices() {
    let dir = fixture_dir("camera_anim_cubic");
    let path = write_fixture(&dir, "cubic", "CUBICSPLINE", &["/cameras/0/yfov"], true);
    let entry = import_gltf(&path).expect("导入夹具失败");
    let track = &entry.camera_animations[0];
    // 2 个区间 × 4 段 + 末帧补齐 = 9 个关键帧
    assert_eq!(track.keys.len(), 9);
    assert!(
        (track.keys[0].value - 40.0).abs() < 1e-5,
        "首帧必须仍是顶点值"
    );
    assert!(
        (track.keys[8].value - 90.0).abs() < 1e-5,
        "末帧必须仍是顶点值"
    );
    assert!(track
        .keys
        .windows(2)
        .all(|w| w[1].value >= w[0].value - 1e-5));
}

/// 无 pointer 相机通道的资产：字段为空、不建轨道（零迁移）。
#[test]
fn plain_cameras_have_no_tracks() {
    let dir = fixture_dir("camera_anim_plain");
    let path = write_fixture(&dir, "plain", "LINEAR", &[], false);
    let entry = import_gltf(&path).expect("导入夹具失败");
    assert_eq!(entry.cameras.len(), 1, "相机照常导入");
    assert!(entry.camera_animations.is_empty(), "没有通道就不该有轨道");
}
