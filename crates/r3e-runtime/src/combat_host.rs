//! 战斗判定能力面的引擎侧实现：模板扫描、快照收集、帧末自动结算与热重载清理。
//!
//! 职责：
//! * 启动扫描 `assets/combat/*.json`（[`CombatTemplateRegistry`]），`combat_create` 按 actor 绑定；
//! * 维护内存运行态 `CombatWorld`（不进场景、不进 `StateHash`）；
//! * 每帧末尾收集已绑定 actor 的快照（优先读 `ActionMotionHost` 的 `action`/`channels`/
//!   `attributes_eff.outgoing_scale`，未绑定 motion 则读场景节点 transform/channels；姿态走
//!   `ScenePosePort` 支持 `bone:`/`socket:` 附着），按 actor 名升序结算；
//! * 脚本同帧显式 `combat_resolve` 时，帧末跳过自动结算；同帧重复显式结算按帧号去重；
//! * 场景重载 `Clear` 丢弃全部运行态（保留已扫描模板）。

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glam::Vec3;
use r3e_combat::{ActionSnapshot, ActorSnapshot, CombatEvent, CombatWorld, FxProfileDef};
use r3e_core::host::{
    ActionMotionHost, CombatEventDto, CombatHost as CombatHostTrait, CombatReq, CombatRsp,
    FxCueDto, FxProfileDto, FxRumbleDto, FxSfxDto, FxShakeDto, FxVfxDto,
};
use r3e_core::SkeletonPosePort;
use r3e_doc::Document;

use crate::combat_convert::{
    counters_map_to_dto, debug_to_dto, event_to_dto, state_to_dto, stats_to_dto,
};
use crate::combat_templates::{load_default_combat_templates, CombatTemplateRegistry};
use crate::pose_host::ScenePosePort;

/// 战斗模板宿主（`Rc<CombatHost>` 注入脚本宿主）。
pub struct CombatHost {
    doc: Rc<RefCell<Document>>,
    motion: Rc<dyn ActionMotionHost>,
    pose: Rc<dyn SkeletonPosePort>,
    templates: CombatTemplateRegistry,
    world: RefCell<CombatWorld>,
    /// 显式结算发生时的 `world.frame()`；等于当前帧号说明同帧已显式结算。
    last_explicit_at_frame: Cell<Option<u64>>,
    /// 命中表现描述符队列（H4）：结算后按模板 `fx_profiles` 编译入队，由 `combat_fx` 消费。
    fx_queue: Rc<RefCell<Vec<FxCueDto>>>,
}

impl CombatHost {
    /// 用给定模板表构造（测试 / 自定义模板目录）。
    pub fn new(
        doc: Rc<RefCell<Document>>,
        motion: Rc<dyn ActionMotionHost>,
        templates: CombatTemplateRegistry,
    ) -> Self {
        Self::new_with_fx(doc, motion, templates, Rc::new(RefCell::new(Vec::new())))
    }

    /// 同上，但把命中表现描述符写进共享队列（H4 `combat_fx` 消费）。
    pub fn new_with_fx(
        doc: Rc<RefCell<Document>>,
        motion: Rc<dyn ActionMotionHost>,
        templates: CombatTemplateRegistry,
        fx_queue: Rc<RefCell<Vec<FxCueDto>>>,
    ) -> Self {
        let pose: Rc<dyn SkeletonPosePort> = Rc::new(ScenePosePort::new(doc.clone()));
        let mut world = CombatWorld::new();
        world.set_channel_registry(doc.borrow().channel_registry());
        Self {
            doc,
            motion,
            pose,
            templates,
            world: RefCell::new(world),
            last_explicit_at_frame: Cell::new(None),
            fx_queue,
        }
    }

    /// 启动装配：扫描项目根 `assets/combat/*.json`。
    pub fn with_default_templates(
        doc: Rc<RefCell<Document>>,
        motion: Rc<dyn ActionMotionHost>,
    ) -> Self {
        Self::new(doc, motion, load_default_combat_templates())
    }

    /// 启动装配（带 FX 描述符队列）。
    pub fn with_default_templates_and_fx(
        doc: Rc<RefCell<Document>>,
        motion: Rc<dyn ActionMotionHost>,
        fx_queue: Rc<RefCell<Vec<FxCueDto>>>,
    ) -> Self {
        Self::new_with_fx(doc, motion, load_default_combat_templates(), fx_queue)
    }

    /// 已入队未消费的命中表现描述符数量（测试 / 诊断）。
    #[allow(dead_code)]
    pub fn pending_fx_cues(&self) -> usize {
        self.fx_queue.borrow().len()
    }

    /// 已注册模板 id（诊断 / 测试）。
    pub fn template_ids(&self) -> Vec<String> {
        self.templates.ids()
    }

    /// 已绑定 actor 名列表（诊断 / 测试）。
    pub fn actor_names(&self) -> Vec<String> {
        self.world.borrow().bound_actors()
    }

    /// 收集已绑定 actor 的当帧快照（按 actor 名升序）。
    fn collect_snapshots(&self) -> Vec<ActorSnapshot> {
        let actors = self.world.borrow().bound_actors();
        let mut snapshots = Vec::with_capacity(actors.len());
        for actor in actors {
            let mut snap = if let Some(ms) = self.motion.state(&actor) {
                let o = &ms.output;
                let feet = Vec3::new(o.feet[0] as f32, o.feet[1] as f32, o.feet[2] as f32);
                let mut s = ActorSnapshot::new(actor.clone(), feet, o.facing_deg as f32);
                s.channels = o.channels.clone();
                s.outgoing_scale = o.attributes_eff.outgoing_scale as f32;
                if let Some(a) = &o.action {
                    s.action = Some(ActionSnapshot {
                        id: a.id.clone(),
                        elapsed: a.elapsed as f32,
                        duration: a.duration as f32,
                        cancelled: a.cancelled,
                        finished: a.finished,
                    });
                }
                s
            } else {
                let doc = self.doc.borrow();
                if let Some(node) = doc.find(&actor) {
                    // 无父节点时直接用本帧脚本写入的局部 transform（世界矩阵要到帧末才更新）；
                    // 有父节点则退回落盘前最近一次更新的世界矩阵。
                    let (trans, rot) = if node.parent.is_none() {
                        (node.transform.position, node.transform.rotation)
                    } else {
                        let (_, rot, trans) = node.world.to_scale_rotation_translation();
                        (trans, rot)
                    };
                    let fwd = rot * Vec3::Z;
                    let facing = fwd.x.atan2(fwd.z).to_degrees();
                    let mut s = ActorSnapshot::new(actor.clone(), trans, facing);
                    s.channels = node.channels.clone();
                    s
                } else {
                    ActorSnapshot::new(actor.clone(), Vec3::ZERO, 0.0)
                }
            };
            if let Some(pose) = self.pose.pose_snapshot(&actor) {
                snap = snap.with_pose(pose);
            }
            snapshots.push(snap);
        }
        snapshots
    }

    fn do_resolve(&self, dt: f64) -> Vec<CombatEventDto> {
        let snapshots = self.collect_snapshots();
        let events = self.world.borrow_mut().resolve_frame(dt as f32, &snapshots);
        self.publish_fx(&events);
        events.iter().map(event_to_dto).collect()
    }

    /// 把原生命中/格挡事件按模板 `fx_profiles` 编译成表现描述符入队。
    ///
    /// 触发优先级：命中 = `crit`（克制/弱点，multi > 1）优先于 `hit`；
    /// 格挡 = `guard_break`（破防）优先于 `block`。模板未配置 `fx` 时静默跳过。
    fn publish_fx(&self, events: &[CombatEvent]) {
        let mut cues = Vec::new();
        {
            let world = self.world.borrow();
            for ev in events {
                match ev {
                    CombatEvent::Hit(h) => {
                        let Some(spec) = world
                            .template_id(&h.attacker)
                            .and_then(|id| self.templates.get(id))
                        else {
                            continue;
                        };
                        let Some(hitbox) = spec.hitbox(&h.hitbox_id) else {
                            continue;
                        };
                        let crit =
                            h.affinity_multiplier > 1.0 + 1e-4 || h.hitzone_multiplier > 1.0 + 1e-4;
                        if spec.has_combo_fx() {
                            let trigger = if crit { "crit" } else { "hit" };
                            let hurt_element = world
                                .template_id(&h.target)
                                .and_then(|id| self.templates.get(id))
                                .and_then(|tspec| {
                                    tspec
                                        .hurtbox(&h.hurtbox_id)
                                        .and_then(|hb| hb.element.clone())
                                });
                            let plan =
                                spec.resolve_combo_fx_for(hitbox, hurt_element.as_deref(), trigger);
                            for item in plan {
                                let Some(def) = spec.fx_profiles.get(&item.profile_id) else {
                                    continue;
                                };
                                let scaled = scale_profile(
                                    compile_profile(&item.profile_id, def),
                                    item.scale,
                                );
                                cues.push(FxCueDto {
                                    trigger: trigger.to_string(),
                                    attacker: h.attacker.clone(),
                                    target: h.target.clone(),
                                    hitbox_id: h.hitbox_id.clone(),
                                    hurtbox_id: h.hurtbox_id.clone(),
                                    point: vec3_to_f64(h.point),
                                    normal: vec3_to_f64(h.normal),
                                    damage_type: h.damage_type.clone(),
                                    element: h.element.clone().unwrap_or_default(),
                                    hurt_element: hurt_element.clone().unwrap_or_default(),
                                    side: item.side.as_str().to_string(),
                                    relation: item.relation.clone(),
                                    fx_scale: f64::from(item.scale),
                                    amount: f64::from(h.damage),
                                    combo_hits: h.target_combo_hits,
                                    profile: scaled,
                                });
                            }
                            continue;
                        }
                        let picked = if crit {
                            hitbox
                                .fx
                                .get("crit")
                                .map(|p| ("crit", p))
                                .or_else(|| hitbox.fx.get("hit").map(|p| ("hit", p)))
                        } else {
                            hitbox.fx.get("hit").map(|p| ("hit", p))
                        };
                        let Some((trigger, profile_id)) = picked else {
                            continue;
                        };
                        let Some(def) = spec.fx_profiles.get(profile_id) else {
                            continue;
                        };
                        cues.push(FxCueDto {
                            trigger: trigger.to_string(),
                            attacker: h.attacker.clone(),
                            target: h.target.clone(),
                            hitbox_id: h.hitbox_id.clone(),
                            hurtbox_id: h.hurtbox_id.clone(),
                            point: vec3_to_f64(h.point),
                            normal: vec3_to_f64(h.normal),
                            damage_type: h.damage_type.clone(),
                            element: h.element.clone().unwrap_or_default(),
                            hurt_element: String::new(),
                            side: "hit".to_string(),
                            relation: String::new(),
                            fx_scale: 1.0,
                            amount: f64::from(h.damage),
                            combo_hits: h.target_combo_hits,
                            profile: compile_profile(profile_id, def),
                        });
                    }
                    CombatEvent::Block(b) => {
                        let Some(spec) = world
                            .template_id(&b.attacker)
                            .and_then(|id| self.templates.get(id))
                        else {
                            continue;
                        };
                        let Some(hitbox) = spec.hitbox(&b.hitbox_id) else {
                            continue;
                        };
                        let picked = if b.guard_broken {
                            hitbox
                                .fx
                                .get("guard_break")
                                .map(|p| ("guard_break", p))
                                .or_else(|| hitbox.fx.get("block").map(|p| ("block", p)))
                        } else {
                            hitbox.fx.get("block").map(|p| ("block", p))
                        };
                        let Some((trigger, profile_id)) = picked else {
                            continue;
                        };
                        let Some(def) = spec.fx_profiles.get(profile_id) else {
                            continue;
                        };
                        cues.push(FxCueDto {
                            trigger: trigger.to_string(),
                            attacker: b.attacker.clone(),
                            target: b.target.clone(),
                            hitbox_id: b.hitbox_id.clone(),
                            hurtbox_id: b.hurtbox_id.clone(),
                            point: vec3_to_f64(b.point),
                            normal: vec3_to_f64(b.normal),
                            damage_type: b.damage_type.clone(),
                            element: b.element.clone().unwrap_or_default(),
                            hurt_element: String::new(),
                            side: "hit".to_string(),
                            relation: String::new(),
                            fx_scale: 1.0,
                            amount: f64::from(if b.guard_broken {
                                b.guard_damage
                            } else {
                                b.chip_damage
                            }),
                            combo_hits: 0,
                            profile: compile_profile(profile_id, def),
                        });
                    }
                    CombatEvent::Resource(_) | CombatEvent::Notice(_) => {}
                }
            }
        }
        if !cues.is_empty() {
            self.fx_queue.borrow_mut().extend(cues);
        }
    }

    /// 脚本显式同帧结算：同帧（同一 `world.frame()`）重复调用按帧号去重。
    fn resolve_explicit(&self, dt: f64) -> Vec<CombatEventDto> {
        {
            let world = self.world.borrow();
            if self.last_explicit_at_frame.get() == Some(world.frame()) {
                return world.events().iter().map(event_to_dto).collect();
            }
        }
        let events = self.do_resolve(dt);
        let frame = self.world.borrow().frame();
        self.last_explicit_at_frame.set(Some(frame));
        events
    }

    fn current_events(&self) -> Vec<CombatEventDto> {
        self.world
            .borrow()
            .events()
            .iter()
            .map(event_to_dto)
            .collect()
    }
}

fn vec3_to_f64(v: Vec3) -> [f64; 3] {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

/// 按组合/反应倍率缩放表现档（各通道独立夹紧到各自合法范围）。
fn scale_profile(mut profile: FxProfileDto, scale: f32) -> FxProfileDto {
    let scale = f64::from(scale.max(0.0));
    if let Some(vfx) = &mut profile.vfx {
        vfx.scale = (vfx.scale * scale).clamp(0.05, 20.0);
    }
    if let Some(sfx) = &mut profile.sfx {
        sfx.volume = (sfx.volume * scale).clamp(0.0, 2.0);
    }
    if let Some(shake) = &mut profile.camera_shake {
        shake.trauma = (shake.trauma * scale).clamp(0.0, 1.0);
        shake.fov_punch = (shake.fov_punch * scale).clamp(-20.0, 20.0);
    }
    if let Some(rumble) = &mut profile.rumble {
        rumble.low = (rumble.low * scale).clamp(0.0, 1.0);
        rumble.high = (rumble.high * scale).clamp(0.0, 1.0);
    }
    profile
}

fn compile_profile(id: &str, def: &FxProfileDef) -> FxProfileDto {
    FxProfileDto {
        id: id.to_string(),
        vfx: def.vfx.as_ref().map(|v| FxVfxDto {
            effect: v.effect.clone(),
            backend: v.backend.clone(),
            ttl_sec: f64::from(v.ttl_sec),
            max_active: v.max_active,
            scale: f64::from(v.scale),
            tint: v.tint.map(|t| t.map(f64::from)),
        }),
        sfx: def.sfx.as_ref().map(|s| FxSfxDto {
            path: s.path.clone(),
            volume: f64::from(s.volume),
            min_dist: f64::from(s.min_dist),
            max_dist: f64::from(s.max_dist),
            max_concurrent: s.max_concurrent,
            cooldown_sec: f64::from(s.cooldown_sec),
        }),
        camera_shake: def.camera_shake.as_ref().map(|c| FxShakeDto {
            trauma: f64::from(c.trauma),
            duration: f64::from(c.duration),
            frequency: f64::from(c.frequency),
            directional: c.directional,
            fov_punch: f64::from(c.fov_punch),
        }),
        rumble: def.rumble.as_ref().map(|r| FxRumbleDto {
            low: f64::from(r.low),
            high: f64::from(r.high),
            duration_ms: r.duration_ms,
        }),
    }
}

impl CombatHostTrait for CombatHost {
    fn execute(&self, req: CombatReq<'_>) -> CombatRsp {
        match req {
            CombatReq::Bind { actor, template } => {
                let Some(spec) = self.templates.get(template) else {
                    log::warn!("[combat] combat_create `{actor}`: 模板 `{template}` 不存在");
                    return CombatRsp::Bool(false);
                };
                let registry = self.doc.borrow().channel_registry();
                let mut world = self.world.borrow_mut();
                world.set_channel_registry(registry);
                match world.bind(actor, spec) {
                    Ok(()) => CombatRsp::Bool(true),
                    Err(e) => {
                        log::warn!("[combat] combat_create `{actor}` 失败: {e}");
                        CombatRsp::Bool(false)
                    }
                }
            }
            CombatReq::Unbind { actor } => CombatRsp::Bool(self.world.borrow_mut().unbind(actor)),
            CombatReq::SetChannels { actor, channels } => {
                let list = channels.map(|c| c.to_vec());
                CombatRsp::Bool(self.world.borrow_mut().set_channels(actor, list.as_deref()))
            }
            CombatReq::SetHurtboxChannels {
                actor,
                hurtbox,
                channels,
            } => {
                let list = channels.map(|c| c.to_vec());
                CombatRsp::Bool(self.world.borrow_mut().set_hurtbox_channels(
                    actor,
                    hurtbox,
                    list.as_deref(),
                ))
            }
            CombatReq::SetHurtboxEnabled {
                actor,
                hurtbox,
                enabled,
            } => CombatRsp::Bool(
                self.world
                    .borrow_mut()
                    .set_hurtbox_enabled(actor, hurtbox, enabled),
            ),
            CombatReq::SetGuard { actor, enabled } => {
                CombatRsp::Bool(self.world.borrow_mut().set_guard(actor, enabled))
            }
            CombatReq::SetInvulnerable {
                actor,
                enabled,
                duration,
            } => CombatRsp::Bool(self.world.borrow_mut().set_invulnerable(
                actor,
                enabled,
                duration as f32,
            )),
            CombatReq::SetPhase { actor, phase } => {
                CombatRsp::Bool(self.world.borrow_mut().set_phase(actor, phase))
            }
            CombatReq::Activate {
                actor,
                hitbox,
                attack_id,
            } => CombatRsp::Bool(self.world.borrow_mut().activate(actor, hitbox, attack_id)),
            CombatReq::Deactivate { actor, hitbox } => {
                CombatRsp::Bool(self.world.borrow_mut().deactivate(actor, hitbox))
            }
            CombatReq::ResetHits { actor } => {
                CombatRsp::Bool(self.world.borrow_mut().reset_hits(actor))
            }
            CombatReq::ResetCounters { actor } => {
                CombatRsp::Bool(self.world.borrow_mut().reset_counters(actor))
            }
            CombatReq::SetResource {
                actor,
                resource,
                value,
            } => CombatRsp::Bool(self.world.borrow_mut().set_resource(
                actor,
                resource,
                value as f32,
            )),
            CombatReq::AddResource {
                actor,
                resource,
                delta,
            } => CombatRsp::Bool(self.world.borrow_mut().add_resource(
                actor,
                resource,
                delta as f32,
            )),
            CombatReq::ResetResource { actor, resource } => {
                CombatRsp::Bool(self.world.borrow_mut().reset_resource(actor, resource))
            }
            CombatReq::ResolveFrame { dt } => CombatRsp::Events(self.resolve_explicit(dt)),
            CombatReq::Events => CombatRsp::Events(self.current_events()),
            CombatReq::State { actor } => {
                let world = self.world.borrow();
                match world.state(actor) {
                    Some(st) => CombatRsp::State(Box::new(state_to_dto(actor, &st))),
                    None => CombatRsp::Unit,
                }
            }
            CombatReq::Counters { actor } => {
                let world = self.world.borrow();
                match world.counters(actor) {
                    Some(c) => CombatRsp::Counters(Box::new(counters_map_to_dto(c))),
                    None => CombatRsp::Unit,
                }
            }
            CombatReq::Stats => {
                let world = self.world.borrow();
                CombatRsp::Stats(stats_to_dto(world.stats()))
            }
            CombatReq::DebugBoxes { actor } => {
                let world = self.world.borrow();
                CombatRsp::DebugBoxes(world.debug_boxes(actor).iter().map(debug_to_dto).collect())
            }
            CombatReq::Clear => {
                self.world.borrow_mut().clear();
                self.last_explicit_at_frame.set(None);
                self.fx_queue.borrow_mut().clear();
                CombatRsp::Bool(true)
            }
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn frame_end(&self, dt: f64) {
        let already_explicit = {
            let world = self.world.borrow();
            self.last_explicit_at_frame.get() == Some(world.frame())
        };
        if already_explicit {
            self.last_explicit_at_frame.set(None);
            return;
        }
        self.do_resolve(dt);
    }
}
