//! 动作运动模板能力面的引擎侧实现（P2 契约 §4 / §8）。
//!
//! 职责：
//! * 启动扫描模板（[`TemplateRegistry`]），按 actor 名绑定场景节点；
//! * 维护内存运行态（`MotionRuntime`），不进场景、不进 `StateHash`；
//! * `Script` / `Host` 写回模式：`Host` 模式下每帧 `step` 后直接把脚底位置与
//!   **仅 yaw** 写回绑定节点 `Transform`，`teleport` 立即同步；`Script` 模式不写；
//! * 场景重载时丢弃全部绑定（[`ActionMotionReq::Clear`]）；
//! * `motion_contact_rotation` 开启时强制模板 `rotation.enabled = true`；
//! * 向 runtime 暴露主视角 actor 的生效视野频道（单视图同步）。

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use glam::Vec3;
use r3e_action_motion::{ActionRequest, MotionRuntime, WritebackMode};
use r3e_core::host::{
    ActionMotionHost, ActionMotionReq, ActionMotionRsp, CharacterAttributesDto, MotionCommandDto,
    MotionOutputDto, MotionRuleDto, MotionStateDto, MotionStatsDto, WritebackModeDto,
};
use r3e_core::{ChannelMask, ChannelRegistry, CharacterSpec, NodeId, SkeletonPosePort};
use r3e_doc::Document;
use r3e_physics::port::PhysicsQueryPort;

use crate::motion_convert::{
    attrs_dto_to_internal, command_to_internal, compile_channels, node_yaw_deg, output_to_dto,
    rule_dto_to_internal, state_to_dto, writeback_from_dto, writeback_to_dto, yaw_quat_deg,
};
use crate::motion_templates::{load_default_templates, TemplateRegistry};
use crate::pose_host::ScenePosePort;

struct Actor {
    runtime: MotionRuntime,
    registry: ChannelRegistry,
    node_id: NodeId,
}

/// 运动模板宿主（`Rc<MotionHost>` 注入脚本宿主）。
pub struct MotionHost {
    doc: Rc<RefCell<Document>>,
    physics: Rc<dyn PhysicsQueryPort>,
    /// 骨骼姿态端口（C15）：当前由场景节点世界矩阵导出，未来可替换为约束/物理实现。
    pose: Rc<dyn SkeletonPosePort>,
    templates: TemplateRegistry,
    actors: RefCell<BTreeMap<String, Actor>>,
    writeback: WritebackMode,
    contact_rotation: bool,
    warned_geometry: RefCell<BTreeSet<String>>,
    /// 主视角 actor（首个绑定的；解绑后按字典序顺延）。
    primary: RefCell<Option<String>>,
}

impl MotionHost {
    /// 用给定模板表构造（测试 / 自定义模板目录）。
    pub fn new(
        doc: Rc<RefCell<Document>>,
        physics: Rc<dyn PhysicsQueryPort>,
        templates: TemplateRegistry,
        writeback: WritebackModeDto,
        contact_rotation: bool,
    ) -> Self {
        let pose: Rc<dyn SkeletonPosePort> = Rc::new(ScenePosePort::new(doc.clone()));
        Self {
            doc,
            physics,
            pose,
            templates,
            actors: RefCell::new(BTreeMap::new()),
            writeback: writeback_from_dto(writeback),
            contact_rotation,
            warned_geometry: RefCell::new(BTreeSet::new()),
            primary: RefCell::new(None),
        }
    }

    /// 启动装配：扫描项目根 `assets/motion/*.json`。
    pub fn with_default_templates(
        doc: Rc<RefCell<Document>>,
        physics: Rc<dyn PhysicsQueryPort>,
        writeback: WritebackModeDto,
        contact_rotation: bool,
    ) -> Self {
        Self::new(
            doc,
            physics,
            load_default_templates(),
            writeback,
            contact_rotation,
        )
    }

    /// 已注册模板 id（诊断 / 测试）。
    pub fn template_ids(&self) -> Vec<String> {
        self.templates.ids()
    }

    /// 已绑定 actor 名列表（诊断 / 测试）。
    pub fn actor_names(&self) -> Vec<String> {
        self.actors.borrow().keys().cloned().collect()
    }

    /// 写入节点 `Transform`：脚底位置 + 仅 yaw 旋转。
    fn write_node_yaw(&self, node_id: NodeId, feet: Vec3, facing_deg: f32) {
        let q = yaw_quat_deg(facing_deg);
        self.doc.borrow_mut().write(|scene| {
            if let Some(node) = scene.get_mut(node_id) {
                node.transform.position = feet;
                node.transform.rotation = q;
            }
            scene.update_world_transforms();
        });
    }

    fn bind_actor(&self, name: &str, template_id: &str) -> bool {
        let prepared = {
            let doc = self.doc.borrow();
            let Some(node) = doc.find(name) else {
                log::warn!("[motion] motion_create `{name}`: 场景节点不存在");
                return false;
            };
            if self.templates.get(template_id).is_none() {
                log::warn!("[motion] motion_create `{name}`: 模板 `{template_id}` 不存在");
                return false;
            }
            let registry = doc.channel_registry();
            let Some(spec) = self.templates.resolve(template_id, &registry) else {
                log::warn!("[motion] motion_create `{name}`: 模板 `{template_id}` 解析失败");
                return false;
            };
            (
                node.id,
                node.transform.position,
                node_yaw_deg(node.transform.rotation),
                node.tags.clone(),
                node.character.clone(),
                spec,
                registry,
            )
        };
        let (node_id, feet, facing, tags, node_char, mut spec, registry) = prepared;
        if self.contact_rotation {
            spec.rotation.enabled = true;
        }
        if let Some(nc) = &node_char {
            if geometry_differs(&spec.character, nc) {
                let key = format!("{name}|{template_id}");
                if self.warned_geometry.borrow_mut().insert(key) {
                    log::warn!(
                        "[motion] actor `{name}` 的节点 CharacterSpec 几何与模板 `{template_id}` 不同，按模板几何为准（C3=B）"
                    );
                }
            }
        }
        let template_attrs = if spec.attributes != r3e_core::CharacterAttributes::default() {
            spec.attributes.clone()
        } else {
            spec.character.base_attributes.clone()
        };
        let mut runtime = match MotionRuntime::new(spec, feet, facing as f32) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("[motion] motion_create `{name}`: 模板 `{template_id}` 校验失败: {e}");
                return false;
            }
        };
        let attrs = node_char
            .as_ref()
            .map(|c| c.base_attributes.clone())
            .unwrap_or(template_attrs);
        runtime.set_attributes(attrs);
        runtime.set_character_identity(name, tags);
        runtime.set_writeback_mode(self.writeback);
        let actor = Actor {
            runtime,
            registry,
            node_id,
        };
        self.actors.borrow_mut().insert(name.to_string(), actor);
        let mut primary = self.primary.borrow_mut();
        if primary.is_none() {
            *primary = Some(name.to_string());
        }
        true
    }

    fn unbind_actor(&self, name: &str) -> bool {
        let removed = self.actors.borrow_mut().remove(name).is_some();
        if removed && self.primary.borrow().as_deref() == Some(name) {
            let next = self.actors.borrow().keys().next().cloned();
            *self.primary.borrow_mut() = next;
        }
        removed
    }

    fn teleport_actor(&self, name: &str, feet: [f64; 3], facing_deg: f64) -> bool {
        let feet_v = Vec3::new(feet[0] as f32, feet[1] as f32, feet[2] as f32);
        if !feet[0].is_finite()
            || !feet[1].is_finite()
            || !feet[2].is_finite()
            || !feet_v.is_finite()
            || !facing_deg.is_finite()
        {
            log::warn!("[motion] motion_teleport `{name}`: 位置或朝向非法");
            return false;
        }
        let facing = facing_deg as f32;
        let node_id = {
            let mut actors = self.actors.borrow_mut();
            let Some(actor) = actors.get_mut(name) else {
                return false;
            };
            actor.runtime.teleport(feet_v, facing);
            actor.node_id
        };
        if self.writeback == WritebackMode::Host {
            self.write_node_yaw(node_id, feet_v, facing);
        }
        true
    }

    fn step_actor(&self, name: &str, cmd: &MotionCommandDto) -> MotionOutputDto {
        let (dto, write_info) = {
            let mut actors = self.actors.borrow_mut();
            let Some(actor) = actors.get_mut(name) else {
                return MotionOutputDto {
                    writeback_mode: writeback_to_dto(self.writeback),
                    ..MotionOutputDto::default()
                };
            };
            let (internal, warnings) = command_to_internal(cmd, &actor.registry);
            for w in warnings {
                log::warn!("[motion] motion_step `{name}`: {w}");
            }
            let out = actor
                .runtime
                .step_with_pose(&internal, &*self.physics, Some(&*self.pose));
            let dto = output_to_dto(&out, true, &actor.registry);
            let write_info = if self.writeback == WritebackMode::Host {
                Some((actor.node_id, out.feet, out.facing_deg))
            } else {
                None
            };
            (dto, write_info)
        };
        if let Some((node_id, feet, facing)) = write_info {
            self.write_node_yaw(node_id, feet, facing);
        }
        dto
    }

    fn request_action(&self, name: &str, action: &str, dir: [f64; 2], speed_scale: f64) -> bool {
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        let dir_hint = Vec3::new(dir[0] as f32, 0.0, dir[1] as f32);
        actor.runtime.request_action(ActionRequest {
            id: action.to_string(),
            dir_hint: if dir_hint.is_finite() {
                dir_hint
            } else {
                Vec3::ZERO
            },
            speed_scale: speed_scale as f32,
        })
    }

    fn cancel_action(&self, name: &str) -> bool {
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        actor.runtime.cancel_action()
    }

    fn push_external(&self, name: &str, delta: [f64; 3]) -> bool {
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        let v = Vec3::new(delta[0] as f32, delta[1] as f32, delta[2] as f32);
        if !v.is_finite() {
            return false;
        }
        actor.runtime.push_external(v)
    }

    fn set_attributes(&self, name: &str, attrs: &CharacterAttributesDto) -> bool {
        let parsed = match attrs_dto_to_internal(attrs) {
            Ok(a) => a,
            Err(e) => {
                log::warn!("[motion] motion_set_attributes `{name}`: {e}");
                return false;
            }
        };
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        actor.runtime.set_attributes(parsed);
        true
    }

    fn set_rule_override(&self, name: &str, rule: Option<&MotionRuleDto>) -> bool {
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        let parsed = match rule_dto_to_internal(rule, &actor.registry) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("[motion] motion_set_rule `{name}`: {e}");
                return false;
            }
        };
        actor.runtime.set_rule_override(parsed);
        true
    }

    fn set_channels(&self, name: &str, channels: &[String]) -> bool {
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        match compile_channels(channels, &actor.registry) {
            Ok(mask) => {
                actor.runtime.set_base_channels(mask);
                true
            }
            Err(e) => {
                log::warn!("[motion] motion_set_channels `{name}`: {e}");
                false
            }
        }
    }

    fn set_view_channels(&self, name: &str, channels: Option<&[String]>) -> bool {
        let mut actors = self.actors.borrow_mut();
        let Some(actor) = actors.get_mut(name) else {
            return false;
        };
        let mask = match channels {
            None => None,
            Some(list) if list.iter().all(|s| s.trim().is_empty()) => None,
            Some(list) => match compile_channels(list, &actor.registry) {
                Ok(m) => Some(m),
                Err(e) => {
                    log::warn!("[motion] motion_set_view_channels `{name}`: {e}");
                    return false;
                }
            },
        };
        actor.runtime.set_view_channels(mask);
        true
    }

    fn state_of(&self, name: &str) -> Option<MotionStateDto> {
        let actors = self.actors.borrow();
        let actor = actors.get(name)?;
        Some(state_to_dto(&actor.runtime, &actor.registry))
    }

    fn stats_all(&self) -> MotionStatsDto {
        let mut out = MotionStatsDto {
            writeback_mode: writeback_to_dto(self.writeback),
            ..MotionStatsDto::default()
        };
        let actors = self.actors.borrow();
        for actor in actors.values() {
            let s = actor.runtime.stats();
            out.steps += s.steps;
            out.blocked += s.blocked;
            out.step_ups += s.step_ups;
            out.jumps += s.jumps;
            out.action_cancels += s.action_cancels;
            out.cues_applied += s.cues_applied;
            out.cues_rejected += s.cues_rejected;
            out.spin_events += s.spin_events;
            out.depenetrations += s.depenetrations;
            out.overlap_stuck_frames += s.overlap_stuck_frames;
            out.filter_fallbacks += s.filter_fallbacks;
            out.channel_switches += s.channel_switches;
            out.skeletal_contacts += s.skeletal_contacts;
            out.skeletal_corrections += s.skeletal_corrections;
            out.skeletal_missing_bones += s.skeletal_missing_bones;
            out.skeletal_physics_skips += s.skeletal_physics_skips;
        }
        out
    }

    fn clear_all(&self) -> bool {
        self.actors.borrow_mut().clear();
        *self.primary.borrow_mut() = None;
        true
    }
}

/// 单视图光学频道同步（P2 §6.6）：主视角 actor 的生效视野频道；无 actor 回落缺省。
pub fn render_view_mask(host: &dyn ActionMotionHost) -> ChannelMask {
    host.primary_view_channels().unwrap_or(ChannelMask::DEFAULT)
}

/// 多视图/分屏的逐视图频道掩码（按 actor 名字典序）；无绑定 actor 回落单视图缺省。
///
/// 调用方为每个分屏视图配相机/视口后填入 `RenderView.channels`，交给
/// `Renderer::set_views`；单视图仍直接用 [`render_view_mask`]。
pub fn render_view_masks(host: &dyn ActionMotionHost) -> Vec<ChannelMask> {
    let actors = host.actor_view_channels();
    if actors.is_empty() {
        vec![ChannelMask::DEFAULT]
    } else {
        actors.into_iter().map(|(_, mask)| mask).collect()
    }
}

fn geometry_differs(a: &CharacterSpec, b: &CharacterSpec) -> bool {
    let eps = 1e-6;
    (a.radius - b.radius).abs() > eps
        || (a.height - b.height).abs() > eps
        || (a.slope_limit_deg - b.slope_limit_deg).abs() > eps
        || (a.step_height - b.step_height).abs() > eps
        || (a.snap_distance - b.snap_distance).abs() > eps
        || (a.max_penetration - b.max_penetration).abs() > eps
}

impl ActionMotionHost for MotionHost {
    fn execute(&self, req: ActionMotionReq<'_>) -> ActionMotionRsp {
        match req {
            ActionMotionReq::Bind { name, template } => {
                ActionMotionRsp::Bool(self.bind_actor(name, template))
            }
            ActionMotionReq::Unbind { name } => ActionMotionRsp::Bool(self.unbind_actor(name)),
            ActionMotionReq::Teleport {
                name,
                feet,
                facing_deg,
            } => ActionMotionRsp::Bool(self.teleport_actor(name, feet, facing_deg)),
            ActionMotionReq::Step { name, cmd } => {
                ActionMotionRsp::Output(Box::new(self.step_actor(name, cmd)))
            }
            ActionMotionReq::RequestAction {
                name,
                action,
                dir,
                speed_scale,
            } => ActionMotionRsp::Bool(self.request_action(name, action, dir, speed_scale)),
            ActionMotionReq::CancelAction { name } => {
                ActionMotionRsp::Bool(self.cancel_action(name))
            }
            ActionMotionReq::PushExternal { name, delta } => {
                ActionMotionRsp::Bool(self.push_external(name, delta))
            }
            ActionMotionReq::SetAttributes { name, attrs } => {
                ActionMotionRsp::Bool(self.set_attributes(name, attrs))
            }
            ActionMotionReq::SetRuleOverride { name, rule } => {
                ActionMotionRsp::Bool(self.set_rule_override(name, rule))
            }
            ActionMotionReq::SetChannels { name, channels } => {
                ActionMotionRsp::Bool(self.set_channels(name, channels))
            }
            ActionMotionReq::SetViewChannels { name, channels } => {
                ActionMotionRsp::Bool(self.set_view_channels(name, channels))
            }
            ActionMotionReq::State { name } => match self.state_of(name) {
                Some(s) => ActionMotionRsp::State(Box::new(s)),
                None => ActionMotionRsp::Unit,
            },
            ActionMotionReq::Stats => ActionMotionRsp::Stats(self.stats_all()),
            ActionMotionReq::WritebackMode => {
                ActionMotionRsp::WritebackMode(writeback_to_dto(self.writeback))
            }
            ActionMotionReq::Clear => ActionMotionRsp::Bool(self.clear_all()),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn has_actor(&self, name: &str) -> bool {
        self.actors.borrow().contains_key(name)
    }

    fn primary_view_channels(&self) -> Option<ChannelMask> {
        let name = {
            let p = self.primary.borrow();
            match p.clone() {
                Some(n) => Some(n),
                None => self.actors.borrow().keys().next().cloned(),
            }
        }?;
        let actors = self.actors.borrow();
        actors.get(&name).map(|a| a.runtime.state().view_channels)
    }

    fn actor_view_channels(&self) -> Vec<(String, ChannelMask)> {
        self.actors
            .borrow()
            .iter()
            .map(|(name, actor)| (name.clone(), actor.runtime.state().view_channels))
            .collect()
    }
}
