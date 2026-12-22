//! glTF weights 动画导入测试（方案 §8 P0 的判据：任意目标数 / STEP / CUBICSPLINE）。
//!
//! 夹具自己按规范拼 `.glb`（与 `gltf_morph_import.rs` 同一套路，不依赖外部样本）：
//! 一个四边形 + N 个形变目标 + 一条 `path="weights"` 通道。三个要点：
//!
//! 1. **目标数取网格事实**：8 目标资产的输出是 `2248 = 281 × 8`，写死 2 的实现在这里
//!    必然丢掉整条通道（旧实现就是这么丢的，`MorphStressTest` 三条片段全丢）；
//! 2. **STEP** 在区间内恒取前值、端点钳制；
//! 3. **CUBICSPLINE** 用逐段 Hermite 求值，关键帧**非均匀**（0 / 0.2 / 1.0）——
//!    均匀假设的实现会把第二段算成 0.992 而不是 0.8。
//!
//! 判据里的期望值全部按语义写死（方案 §7.4 C-1 的表），**不是**从实现反推。

use std::path::{Path, PathBuf};

use r3e_asset::import_glb;
use r3e_core::MorphInterp;

/// 按 4 字节对齐把一段字节追加进二进制块，返回 `(byteOffset, byteLength)`。
fn push_bytes(bin: &mut Vec<u8>, bytes: &[u8]) -> (usize, usize) {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    (offset, bytes.len())
}

fn push_f32(bin: &mut Vec<u8>, values: &[f32]) -> (usize, usize) {
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    push_bytes(bin, &bytes)
}

fn fixture_dir(case: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(case);
    std::fs::create_dir_all(&dir).expect("创建夹具目录失败");
    dir
}

/// 一条 weights 通道的描述。
struct Channel {
    /// 采样器插值（`LINEAR` / `STEP` / `CUBICSPLINE`）。
    interp: &'static str,
    times: Vec<f32>,
    /// 扁平输出，长度必须等于 `times × targets × (cubic ? 3 : 1)`。
    output: Vec<f32>,
    /// 挂到第几个节点（0 或 1）。
    node: usize,
}

struct Fixture<'a> {
    targets: usize,
    channels: Vec<Channel>,
    /// 第二个节点是否引用同一个网格（用来造「同一网格两条通道」）。
    second_node: bool,
    name: &'a str,
}

/// 拼一个「四边形 + N 目标 + weights 动画」的 `.glb`。
///
/// 目标 i 把顶点 `i % 4` 沿 +Y 抬高 `0.01 × (i + 1)`，因此「保留的是前几个、下标有没有
/// 前移」可以用单个数钉死（40 目标截断用例直接照这条判）。
fn write_glb(dir: &Path, f: &Fixture<'_>) -> PathBuf {
    let positions: [[f32; 3]; 4] = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];

    let mut bin: Vec<u8> = Vec::new();
    let (pos_off, pos_len) = push_f32(
        &mut bin,
        &positions.iter().flatten().copied().collect::<Vec<_>>(),
    );
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let (idx_off, idx_len) = push_bytes(&mut bin, &idx_bytes);

    // 每个目标一份 VEC3×4 的增量。
    let mut target_views = Vec::new();
    for t in 0..f.targets {
        let mut deltas = [[0.0f32; 3]; 4];
        deltas[t % 4][1] = 0.01 * (t as f32 + 1.0);
        let (off, len) = push_f32(
            &mut bin,
            &deltas.iter().flatten().copied().collect::<Vec<_>>(),
        );
        target_views.push((off, len));
    }

    // 每个通道的 input / output accessor。
    let mut anim_views = Vec::new();
    for ch in &f.channels {
        let (in_off, in_len) = push_f32(&mut bin, &ch.times);
        let (out_off, out_len) = push_f32(&mut bin, &ch.output);
        anim_views.push((in_off, in_len, out_off, out_len));
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let bin_len = bin.len();

    let mut accessors: Vec<String> = vec![
        r#"{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] }"#
            .to_string(),
        r#"{ "bufferView": 1, "componentType": 5123, "count": 6, "type": "SCALAR" }"#.to_string(),
    ];
    let mut views: Vec<String> = vec![
        format!(r#"{{ "buffer": 0, "byteOffset": {pos_off}, "byteLength": {pos_len} }}"#),
        format!(r#"{{ "buffer": 0, "byteOffset": {idx_off}, "byteLength": {idx_len} }}"#),
    ];
    for (i, (off, len)) in target_views.iter().enumerate() {
        accessors.push(format!(
            r#"{{ "bufferView": {}, "componentType": 5126, "count": 4, "type": "VEC3" }}"#,
            2 + i
        ));
        views.push(format!(
            r#"{{ "buffer": 0, "byteOffset": {off}, "byteLength": {len} }}"#
        ));
    }
    let anim_acc_base = accessors.len();
    for (i, (in_off, in_len, out_off, out_len)) in anim_views.iter().enumerate() {
        let in_view = views.len();
        views.push(format!(
            r#"{{ "buffer": 0, "byteOffset": {in_off}, "byteLength": {in_len} }}"#
        ));
        let out_view = views.len();
        views.push(format!(
            r#"{{ "buffer": 0, "byteOffset": {out_off}, "byteLength": {out_len} }}"#
        ));
        // 输入 accessor 必须带 min/max（gltf crate 会查）。
        let max = f.channels[i].times.last().copied().unwrap_or(0.0);
        accessors.push(format!(
            r#"{{ "bufferView": {in_view}, "componentType": 5126, "count": {}, "type": "SCALAR",
              "min": [0.0], "max": [{max}] }}"#,
            f.channels[i].times.len()
        ));
        accessors.push(format!(
            r#"{{ "bufferView": {out_view}, "componentType": 5126, "count": {}, "type": "SCALAR" }}"#,
            f.channels[i].output.len()
        ));
    }

    let targets_json: Vec<String> = (0..f.targets)
        .map(|t| format!(r#"{{ "POSITION": {} }}"#, 2 + t))
        .collect();
    let nodes_json = if f.second_node {
        r#"{ "name": "A", "mesh": 0 }, { "name": "B", "mesh": 0 }"#
    } else {
        r#"{ "name": "A", "mesh": 0 }"#
    };
    let scene_nodes = if f.second_node { "[0, 1]" } else { "[0]" };
    let channels_json: Vec<String> = f
        .channels
        .iter()
        .enumerate()
        .map(|(i, ch)| {
            format!(
                r#"{{ "sampler": {i}, "target": {{ "node": {}, "path": "weights" }} }}"#,
                ch.node
            )
        })
        .collect();
    let samplers_json: Vec<String> = f
        .channels
        .iter()
        .enumerate()
        .map(|(i, ch)| {
            format!(
                r#"{{ "input": {}, "output": {}, "interpolation": "{}" }}"#,
                anim_acc_base + i * 2,
                anim_acc_base + i * 2 + 1,
                ch.interp
            )
        })
        .collect();

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "r3e-test" }},
  "scene": 0,
  "scenes": [{{ "nodes": {scene_nodes} }}],
  "nodes": [ {nodes_json} ],
  "meshes": [
    {{
      "name": "Quad",
      "primitives": [
        {{
          "attributes": {{ "POSITION": 0 }},
          "indices": 1,
          "targets": [ {} ]
        }}
      ]
    }}
  ],
  "animations": [
    {{
      "name": "{name}",
      "channels": [ {} ],
      "samplers": [ {} ]
    }}
  ],
  "accessors": [ {} ],
  "bufferViews": [ {} ],
  "buffers": [{{ "byteLength": {bin_len} }}]
}}"#,
        targets_json.join(", "),
        channels_json.join(", "),
        samplers_json.join(", "),
        accessors.join(", "),
        views.join(", "),
        name = f.name
    );

    let mut json_bytes = json.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin_len;
    let mut glb: Vec<u8> = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin_len as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);

    let path = dir.join("morph_anim.glb");
    std::fs::write(&path, &glb).expect("写 glb 失败");
    path
}

/// weights-only 动画**不能**顺带产出一条节点 TRS 轨。
///
/// 旧实现把 `entry.times.extend(...)` 放在判 `target.property()` 之前，于是 weights
/// 通道的时间被并进该节点的 TRS 时间轴、再用绑定姿态填满整条 `AnimTrack`——
/// `MorphStressTest` 的三条片段因此在 9.33s 处凭空多出「全绑定姿态」的节点轨。
#[test]
fn weights_only_animation_creates_no_trs_track() {
    let dir = fixture_dir("morph_anim_weights_only");
    let path = write_glb(
        &dir,
        &Fixture {
            targets: 2,
            channels: vec![Channel {
                interp: "LINEAR",
                times: vec![0.0, 0.5, 1.0],
                output: vec![0.0, 0.0, 1.0, 0.5, 0.25, 0.75],
                node: 0,
            }],
            second_node: false,
            name: "WeightsOnly",
        },
    );
    let entry = import_glb(&path).expect("导入失败");

    assert!(
        entry.animations.is_empty(),
        "weights 通道不归 TRS 管：不应造出节点轨（实得 {} 条片段）",
        entry.animations.len()
    );
    assert_eq!(entry.morph_animations.len(), 1, "权重片段本身必须还在");
    assert_eq!(entry.morph_animations[0].channels.len(), 1);
    assert_eq!(entry.morph_stats.channels_kept, 1);
}

/// 8 目标 × LINEAR：一条通道必须拆成 8 条轨，且每条轨与自己那一列逐值相等。
#[test]
fn eight_targets_split_into_eight_tracks() {
    let dir = fixture_dir("morph_anim_eight_targets");
    // 2 个关键帧 × 40 个输出（20 目标 × 2）—— 取 8 目标就是 16 个输出。
    let targets = 8usize;
    let times = vec![0.0f32, 0.5];
    let mut output = vec![0.0f32; targets];
    for t in 0..targets {
        output.push(0.1 * (t as f32 + 1.0));
    }
    let path = write_glb(
        &dir,
        &Fixture {
            targets,
            channels: vec![Channel {
                interp: "LINEAR",
                times: times.clone(),
                output: output.clone(),
                node: 0,
            }],
            second_node: false,
            name: "All",
        },
    );
    let entry = import_glb(&path).expect("导入失败");

    assert_eq!(
        entry.morph_animations.len(),
        1,
        "一条 weights 通道 → 一个片段"
    );
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.name, "All");
    assert_eq!(clip.channels.len(), 1, "一条 weights 通道 → 一条 channel");
    assert_eq!(clip.track_count(), targets, "对外读数仍是每目标一条权重轨");
    assert!((clip.duration - 0.5).abs() < 1e-6, "时长取末关键帧");

    let channel = &clip.channels[0];
    assert_eq!(channel.node, 0, "通道记住被驱动节点（P3 按节点直连）");
    assert_eq!(channel.interp, MorphInterp::Linear);
    assert_eq!(channel.times, times);
    for t in 0..targets {
        assert_eq!(
            channel.values[t],
            vec![output[t], output[targets + t]],
            "目标 {t} 的权重必须按列拆出来"
        );
    }
    assert!(channel.in_tangents.is_empty(), "线性通道不带切线");

    // 计数出口：正资产必须 dropped == 0（方案 §4.6 约定三）。
    assert_eq!(entry.morph_stats.channels_seen, 1);
    assert_eq!(entry.morph_stats.channels_kept, 1);
    assert_eq!(entry.morph_stats.dropped(), 0);
    assert_eq!(entry.morph_stats.targets_kept, targets as u32);
}

/// STEP：区间内恒取前值、段边界归后一键、末键钳制（非均匀时间轴）。
#[test]
fn step_holds_previous_value() {
    let dir = fixture_dir("morph_anim_step");
    // 3 键 × 2 目标 = 6 个输出；末键故意取非 0/1，区分「末键钳制」与「末键归零」。
    let output = vec![0.0, 1.0, 1.0, 0.0, 0.25, 0.75];
    let path = write_glb(
        &dir,
        &Fixture {
            targets: 2,
            channels: vec![Channel {
                interp: "STEP",
                times: vec![0.0, 0.2, 1.0],
                output,
                node: 0,
            }],
            second_node: false,
            name: "StepClip",
        },
    );
    let entry = import_glb(&path).expect("导入失败");
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.channels.len(), 1);
    let channel = &clip.channels[0];
    assert_eq!(channel.interp, MorphInterp::Step, "STEP 必须被读进来");

    let samples: [(f32, f32, f32); 7] = [
        (0.0, 0.0, 1.0),
        (0.1, 0.0, 1.0),
        (0.1999, 0.0, 1.0),
        (0.2, 1.0, 0.0),
        (0.9999, 1.0, 0.0),
        (1.0, 0.25, 0.75),
        (5.0, 0.25, 0.75),
    ];
    for (time, want0, want1) in samples {
        let got = channel.sample(time).expect("通道可采样");
        assert!(
            (got[0] - want0).abs() < 1e-6 && (got[1] - want1).abs() < 1e-6,
            "t={time} 期望 ({want0}, {want1}) 实得 ({}, {})",
            got[0],
            got[1]
        );
    }
}

/// CUBICSPLINE：逐段精确 Hermite，关键帧非均匀（0 / 0.2 / 1.0）。
///
/// 期望值来自方案 §7.4 C-1 的表：`t=0.1 → (0.575, 0.5)`、`t=0.6 → (0.8, 0.5)`。
/// 线性实现给 (0.5, 0.5)；「均匀 Δt 假设」的实现给 0.992；「只顾 values 丢切线」给 0.5。
#[test]
fn cubic_matches_hermite_with_nonuniform_keys() {
    let dir = fixture_dir("morph_anim_cubic");
    // 每个关键帧一段 [in × 2, value × 2, out × 2]。
    let output = vec![
        0.0, 0.0, 0.0, 1.0, 2.0, 0.0, // key0 (t=0)
        -1.0, 0.0, 1.0, 0.0, 1.0, 0.0, // key1 (t=0.2)
        -2.0, 0.0, 0.0, 1.0, 0.0, 0.0, // key2 (t=1.0)
    ];
    let path = write_glb(
        &dir,
        &Fixture {
            targets: 2,
            channels: vec![Channel {
                interp: "CUBICSPLINE",
                times: vec![0.0, 0.2, 1.0],
                output: output.clone(),
                node: 0,
            }],
            second_node: false,
            name: "Cubic",
        },
    );
    let entry = import_glb(&path).expect("导入失败");
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.channels.len(), 1);
    let channel = &clip.channels[0];
    assert_eq!(
        channel.interp,
        MorphInterp::Cubic,
        "CUBICSPLINE 必须被读进来"
    );
    assert_eq!(channel.times, vec![0.0, 0.2, 1.0]);

    // 切线入位：in / out 各自对应自己的位置（用 to_bits 逐位比）。
    assert_eq!(
        channel.in_tangents[0],
        vec![0.0, -1.0, -2.0],
        "target0 的入切线"
    );
    assert_eq!(
        channel.out_tangents[0],
        vec![2.0, 1.0, 0.0],
        "target0 的出切线"
    );
    assert_eq!(channel.in_tangents[1], vec![0.0, 0.0, 0.0]);
    assert_eq!(channel.out_tangents[1], vec![0.0, 0.0, 0.0]);

    let samples: [(f32, f32, f32); 5] = [
        (0.0, 0.0, 1.0),
        (0.1, 0.575, 0.5),
        (0.2, 1.0, 0.0),
        (0.6, 0.8, 0.5),
        (1.0, 0.0, 1.0),
    ];
    for (time, want0, want1) in samples {
        let got = channel.sample(time).expect("通道可采样");
        assert!(
            (got[0] - want0).abs() < 1e-6 && (got[1] - want1).abs() < 1e-6,
            "t={time} 期望 ({want0}, {want1}) 实得 ({}, {})",
            got[0],
            got[1]
        );
    }
}

/// 长度不符的通道**只丢自己**：同动画的另一条通道照常导入，并计入 channels_skipped。
#[test]
fn bad_output_length_drops_only_that_channel() {
    let dir = fixture_dir("morph_anim_bad_length");
    // 两条通道都挂在同一个网格上：node0 正确（4 = 2 键 × 2 目标），node1 写坏（5）。
    let good = vec![0.0, 0.1, 0.2, 0.3];
    let bad = vec![0.0, 0.1, 0.2, 0.3, 0.4];
    let path = write_glb(
        &dir,
        &Fixture {
            targets: 2,
            channels: vec![
                Channel {
                    interp: "LINEAR",
                    times: vec![0.0, 1.0],
                    output: good,
                    node: 0,
                },
                Channel {
                    interp: "LINEAR",
                    times: vec![0.0, 1.0],
                    output: bad,
                    node: 1,
                },
            ],
            second_node: true,
            name: "Mix",
        },
    );
    let entry = import_glb(&path).expect("导入失败");

    assert_eq!(
        entry.morph_animations.len(),
        1,
        "整条动画不能因一条通道被丢"
    );
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.name, "Mix");
    assert_eq!(clip.channels.len(), 1, "只留 node0 的那条通道");
    assert_eq!(clip.channels[0].node, 0);
    assert_eq!(clip.channels[0].values[0], vec![0.0, 0.2]);
    assert_eq!(clip.channels[0].values[1], vec![0.1, 0.3]);

    assert_eq!(entry.morph_stats.channels_seen, 2);
    assert_eq!(entry.morph_stats.channels_kept, 1);
    assert_eq!(entry.morph_stats.channels_skipped, 1);
    assert_eq!(entry.morph_stats.dropped(), 1, "dropped 只算被丢的那一条");
}
