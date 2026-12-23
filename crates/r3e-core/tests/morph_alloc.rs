//! B2：morph 写回稳态**零分配**（方案 §15.6 P3-2c / §15.8-A）。
//!
//! 判据的期望值来源不是「实现说 0」，而是 `MorphClip::sample_into` 注释里早就写下的
//! 口径「逐帧调用不应反复分配」。B2 之前每帧至少 3 次分配（`sample_all` 的
//! `Vec::with_capacity` + 内部 `scratch` + `scene/anim.rs` 的 `writes`），这条用例在
//! 那时是红的。
//!
//! 只在本测试二进制里装计数分配器：场景固定为「1 个节点 × 8 目标 × 3 通道」，
//! **热身后**再计 300 帧。热身是必需的 —— 反查表与两块复用缓冲的首次扩容落在
//! 窗口之外，这才是「稳态」的意思。
//!
//! 坑（方案 §15.8-A）：同函数内 `material_uv_overrides.entry()` 也会分配，所以场景
//! 不能带 UV 动画；这里一个 UV / 颜色 / 节点动画实例都不放。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use r3e_core::anim::MorphAnimInstance;
use r3e_core::{MorphChannel, MorphClip, MorphInstance, MorphInterp, ObjectDesc, Scene};

struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// 一条 8 目标的线性通道（时间轴 0 / 1 / 2 秒）。
fn channel(node: u32, mesh: u32, phase: f32) -> MorphChannel {
    let values = (0..8)
        .map(|t| {
            let base = phase + t as f32 * 0.1;
            vec![base, base + 0.5, base + 1.0]
        })
        .collect();
    MorphChannel {
        node,
        mesh,
        times: vec![0.0, 1.0, 2.0],
        values,
        in_tangents: Vec::new(),
        out_tangents: Vec::new(),
        interp: MorphInterp::Linear,
    }
}

#[test]
fn steady_state_writeback_never_allocates() {
    let mut scene = Scene::new();
    let node = scene
        .spawn(ObjectDesc {
            name: "morph_mesh".to_string(),
            ..Default::default()
        })
        .expect("spawn 应成功");
    scene.add_morph(MorphInstance::new(node, 8));

    let clip = Arc::new(MorphClip {
        name: "Alloc".to_string(),
        duration: 2.0,
        channels: vec![channel(0, 0, 0.0), channel(0, 1, 0.2), channel(0, 2, 0.4)],
    });
    scene.morph_anims.push(MorphAnimInstance {
        name: "alloc/Alloc".to_string(),
        clip: clip.clone(),
        clips: vec![clip],
        node_instances: vec![vec![node]],
        mesh_instances: vec![vec![node]],
        time: 0.0,
        speed: 1.0,
        looping: true,
        playing: true,
    });

    // 热身：反查表 / 权重缓冲 / 写回缓冲的首次扩容都在这里发生。
    for _ in 0..8 {
        scene.update_animations(1.0 / 60.0);
    }

    let before = ALLOCS.load(Ordering::Relaxed);
    for _ in 0..300 {
        scene.update_animations(1.0 / 60.0);
    }
    let after = ALLOCS.load(Ordering::Relaxed);

    assert_eq!(
        after - before,
        0,
        "稳态 300 帧不该分配（实测 {} 次）",
        after - before
    );
    // 顺带确认真的写到东西了（避免「一个实例都没跑」的假绿）
    assert!(
        scene.morph_of(node).map(|m| m.is_active()).unwrap_or(false),
        "权重应被写回（否则零分配是空转）"
    );
}
