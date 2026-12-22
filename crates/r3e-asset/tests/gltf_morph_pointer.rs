//! `KHR_animation_pointer` → morph `weights` 判据（清单 C-6 / C-6b，P2）。
//!
//! 夹具由 `scripts/gen_morph_fixtures.py` 生成，落在 `tests/fixtures/morph/`；
//! 读不到**直接 panic**（清单 §1.3）。期望值在生成器与本文件各写一份（清单 §1.2）。
//!
//! 两条口径与清单原文的偏差（方案 §13 有记）：
//!
//! 1. pointer 通道的 target **不写 `node`** —— 写了会让 `gltf-json` 报
//!    `path: Invalid value`，而不是可回退的 `missing field 'node'`；
//! 2. 本仓「一个节点一份 `MeshAsset`」，所以两条节点引用同一 glTF mesh 时，
//!    `MorphChannel.mesh` 分别是 0 / 1；`MorphChannel` 又是「一节点一通道」，
//!    因此判据断言的是 **2 条聚合通道 + 逐 target 行**，不是清单写的「3 条」。

mod common;

use std::path::PathBuf;

use r3e_core::{MorphChannel, MorphClip};

/// 夹具绝对路径；缺失即 panic（不 `eprintln` 后返回）。
fn fixture(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/morph")
        .join(name);
    assert!(
        path.is_file(),
        "缺夹具 {path:?}：请先跑 `python scripts/gen_morph_fixtures.py`"
    );
    path
}

fn channel_of(clip: &MorphClip, node: u32) -> &MorphChannel {
    clip.channels
        .iter()
        .find(|c| c.node == node)
        .unwrap_or_else(|| panic!("缺少 node {node} 的权重通道：{:?}", clip.channels))
}

fn assert_values(actual: &[f32], expected: &[f32], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}：长度不符 {actual:?}");
    for (i, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
        assert!(
            (a - e).abs() < 1e-6,
            "{what}：第 {i} 个目标期望 {e} 实得 {a}（全部 {actual:?}）"
        );
    }
}

/// C-6：`/nodes/{n}/weights/{t}` 与 `/meshes/{m}/weights/{t}` 都产出权重轨，
/// 且与同动画的 TRS 通道同名同片段。
#[test]
fn pointer_weights_both_addressing() {
    common::start_capture();
    let entry = r3e_asset::import_gltf(&fixture("pointer_weights.gltf")).expect("导入失败");

    // 判据 1：一条片段，名字沿用 glTF 动画名。
    assert_eq!(entry.morph_animations.len(), 1);
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.name, "Ptr");

    // 判据 2：两个节点各一条聚合通道，每条覆盖 2 个目标。
    // （`/meshes/0/weights/1` 展开到 node0 与 node1 —— 漏掉任何一个这里就只剩 1 条。）
    assert_eq!(
        clip.channels.len(),
        2,
        "node0 / node1 各一条聚合通道：{:?}",
        clip.channels
    );
    let n0 = channel_of(clip, 0);
    let n1 = channel_of(clip, 1);
    assert_eq!((n0.mesh, n1.mesh), (0, 1), "一个节点一份 MeshAsset");
    assert_eq!(n0.target_count(), 2);
    assert_eq!(n1.target_count(), 2);

    // 判据 3：同名的 TRS 片段同时在 `entry.animations` 里（set_anim_clip 一次切全）。
    let anim = entry.animation("Ptr").expect("同名 TRS 片段缺失");
    assert!(
        anim.tracks.iter().any(|t| t.node_index == 2),
        "`Ptr` 里应含 node2 的 translation 轨：{:?}",
        anim.tracks.iter().map(|t| t.node_index).collect::<Vec<_>>()
    );

    // 判据 4：计数出口（pointer 按产出的 (node,target) 绑定数计）。
    let stats = &entry.morph_stats;
    assert_eq!(stats.pointer_channels, 3);
    assert_eq!(stats.channels_seen, 2);
    assert_eq!(stats.channels_kept, 2);
    assert_eq!(stats.channels_skipped, 0);
    assert_eq!(stats.dropped(), 0);

    // 判据 5：采样逐值。node1 的 target0 没有被任何通道驱动，保持默认 0。
    assert_values(&n0.sample(0.5).unwrap(), &[0.5, 0.5], "node0 t=0.5");
    assert_values(&n1.sample(0.5).unwrap(), &[0.0, 0.5], "node1 t=0.5");
    assert_values(&n0.sample(1.0).unwrap(), &[1.0, 0.0], "node0 t=1.0");
    assert_values(&n1.sample(1.0).unwrap(), &[0.0, 0.0], "node1 t=1.0");

    // 判据 6：严格修复器保留了 2 个 pointer 通道（两个 glTF channel，不是展开后的 3）。
    let infos = common::infos();
    assert!(
        infos
            .iter()
            .any(|line| line.contains("保留 2 个 KHR_animation_pointer 通道")),
        "修复日志里没有「保留 2 个 KHR_animation_pointer 通道」：{infos:?}"
    );
}

/// C-6b：同一 (node,target) 同时有 `path="weights"` 与 pointer → **pointer 胜**，
/// 完全重叠的 weights 通道整条丢弃并计数，告警恰好一条。
#[test]
fn pointer_wins_over_weights_and_warns_once() {
    common::start_capture();
    let entry = r3e_asset::import_gltf(&fixture("pointer_weights_dup.gltf")).expect("导入失败");
    assert_eq!(entry.morph_animations.len(), 1);
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.name, "Ptr");
    // 判据 1：通道总数仍是 2（node0 / node1 各一条），不因冗余写法而重复。
    assert_eq!(clip.channels.len(), 2, "{:?}", clip.channels);

    // 判据 2：丢弃的是那条完全被 pointer 覆盖的 weights 通道。
    let stats = &entry.morph_stats;
    assert_eq!(stats.pointer_channels, 3);
    assert_eq!(stats.channels_seen, 3);
    assert_eq!(stats.channels_kept, 2);
    assert_eq!(stats.channels_skipped, 1);
    assert_eq!(stats.dropped(), 1);

    // 判据 3：pointer 确实胜出 —— weights 通道全 0，若它胜出 t=1 时 node0 会是 [0,0]。
    let n0 = channel_of(clip, 0);
    assert_values(&n0.sample(0.5).unwrap(), &[0.5, 0.5], "node0 t=0.5");
    assert_values(&n0.sample(1.0).unwrap(), &[1.0, 0.0], "node0 t=1.0");

    // 判据 4：告警恰好一条（morph 丢弃那条），四个要素齐全。
    let morph_warns: Vec<String> = common::warnings()
        .into_iter()
        .filter(|line| line.contains("morph 有丢弃"))
        .collect();
    assert_eq!(
        morph_warns.len(),
        1,
        "优先规则应合并成恰好一条告警：{morph_warns:?}"
    );
    let line = &morph_warns[0];
    for needle in ["Ptr", "node=0", "KHR_animation_pointer", "dropped=1"] {
        assert!(line.contains(needle), "告警缺 `{needle}`：{line}");
    }
}
