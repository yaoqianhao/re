//! 空后端（`NullBackend`）：只记账、不模拟。
//!
//! 这是本 crate 里**唯一**一个零 rapier 依赖的后端，因此 `--no-default-features`
//! 构建仍可编译、可跑测试，且行为退化是「不模拟」而不是「悄悄用近似模型顶替」。
//!
//! 语义边界（与 `rapier_backend.rs` 必须一致，否则换后端脚本行为会跳变）：
//! * `step` 是空操作，物件完全由脚本驱动
//! * 但仍**如实发出句柄**、如实回答 `has_body`——句柄表是装配复用判定的依据，
//!   空后端谎报会让每次装配都重建一遍
//! * 不申报任何能力位：`raycast` / `overlap` / `shape_cast` 全部回落成「查不到」，
//!   上层按 `BackendCaps` 分支时不会写出依赖不存在能力的代码

use glam::Vec3;
use r3e_core::{NodeId, Scene};

use crate::{BodyDesc, BodyHandle, PhysicsBackend};

#[derive(Debug, Default)]
pub struct NullBackend {
    next: u64,
    bodies: Vec<BodyHandle>,
}

impl NullBackend {
    pub fn new() -> Self {
        Self {
            next: 1,
            bodies: Vec::new(),
        }
    }
}

impl PhysicsBackend for NullBackend {
    fn name(&self) -> &'static str {
        "null"
    }

    fn create_body(&mut self, _node: NodeId, _desc: BodyDesc) -> BodyHandle {
        let handle = BodyHandle(self.next);
        self.next += 1;
        self.bodies.push(handle);
        handle
    }

    fn destroy_body(&mut self, handle: BodyHandle) {
        self.bodies.retain(|h| *h != handle);
    }

    /// 空后端不模拟，但它**确实**发出过句柄，句柄表是准的——
    /// 复用判定要如实回答，否则每次装配都重建一遍，报告里的数字就没意义了。
    fn has_body(&self, handle: BodyHandle) -> bool {
        self.bodies.contains(&handle)
    }

    fn apply_impulse(&mut self, _handle: BodyHandle, _impulse: Vec3) {}

    fn set_gravity(&mut self, _gravity: Vec3) {}

    fn step(&mut self, _dt: f32) {}

    fn sync_to_scene(&mut self, _scene: &mut Scene) {}

    fn body_count(&self) -> usize {
        self.bodies.len()
    }

    fn take_all_handles(&self) -> Option<Vec<BodyHandle>> {
        Some(self.bodies.clone())
    }
}
