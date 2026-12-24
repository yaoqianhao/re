use std::collections::HashMap;
use std::sync::Arc;

use r3e_core::{Sh9, MAX_CASCADES};
use winit::window::Window;

use crate::envprobe::{self, EnvProbeSource, EnvProbeStats};
use crate::gfx;
use crate::mesh::{vertex_layout, InstanceRaw};
use crate::occlusion::OcclusionCuller;
use crate::postfx::PostFxPass;
use crate::ssao::SsaoPass;
use crate::text::TextPass;
use crate::ui::UiPass;
use crate::volfog::VolFogPass;

use super::*;

// impl 方法组外移，避免单文件超 800 行。
#[path = "probe_state.rs"]
mod probe_state;

#[path = "init_new.rs"]
mod init_new;

#[path = "init_entry.rs"]
mod init_entry;

#[path = "resize.rs"]
mod resize;
