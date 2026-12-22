//! morph 负向夹具判据（清单 C-5，P1）。
//!
//! 要点：坏掉的整个通道只丢自己，同动画的其它通道照常导入，且告警**恰好一条**
//! 并带齐 `animation / node / 期望 / 实际` 四个字段（方案 §4.6 约定二）。

mod common;

use std::path::PathBuf;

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

/// C-5：node0 的输出 count=5（应为 2 键 × 2 目标 = 4），node1 正确。
#[test]
fn bad_output_length_drops_only_that_channel() {
    common::start_capture();
    let entry = r3e_asset::import_gltf(&fixture("mismatch_len.gltf")).expect("导入失败");

    // 判据 1：整条动画不能因一条通道被丢。
    assert_eq!(
        entry.morph_animations.len(),
        1,
        "整条动画不能因一条坏通道消失"
    );
    let clip = &entry.morph_animations[0];
    assert_eq!(clip.name, "Mix");

    // 判据 2：只留 node1（mesh 1）的通道，两个目标都在。
    assert_eq!(clip.channels.len(), 1, "只留写对的那条通道");
    let channel = &clip.channels[0];
    assert_eq!(channel.node, 1, "留下的是 node1 的通道");
    assert_eq!(channel.mesh, 1, "node1 指向 mesh 1（B）");
    assert_eq!(channel.target_count(), 2);

    // 判据 3：按 target 拆分正确（key0 `[0,0.1]`、key1 `[0.2,0.3]`）。
    assert_eq!(channel.values[0], vec![0.0, 0.2]);
    assert_eq!(channel.values[1], vec![0.1, 0.3]);

    // 判据 4：计数出口逐字段。
    let stats = &entry.morph_stats;
    assert_eq!(stats.channels_seen, 2);
    assert_eq!(stats.channels_kept, 1);
    assert_eq!(stats.channels_skipped, 1);
    assert_eq!(stats.dropped(), 1);

    // 判据 5：告警恰好一条，四个字段齐全（禁止只断言「有 warn」）。
    let warns = common::warnings();
    assert_eq!(warns.len(), 1, "通道丢弃必须合并成恰好一条告警：{warns:?}");
    let line = &warns[0];
    for needle in ["Mix", "node=0", "期望 4", "实际 5"] {
        assert!(line.contains(needle), "告警缺 `{needle}`：{line}");
    }
}
