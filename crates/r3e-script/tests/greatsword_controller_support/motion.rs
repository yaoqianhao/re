//! GreatSword 控制器夹具的运动模板宿主（P3）：真 `MotionHost` + 模板注册表 + 平地端口，
//! 外挂一层 `LoggedMotion` 只做观测记录（不改变宿主行为）。

use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec3;
use r3e_core::host::{
    ActionMotionHost, ActionMotionReq, ActionMotionRsp, MotionCommandDto, WritebackModeDto,
};
use r3e_doc::Document;
use r3e_physics::port::{
    Capsule, CapsulePort, CastRay, GroundPort, GroundSample, PhysicsQueryPort, PortCaps, PortHit,
    QueryFilter, RaycastPort,
};
use r3e_runtime::{MotionHost, TemplateRegistry};

/// 控制器模板（与运行期扫描的 `assets/motion/greatsword_hero.json` 同一份事实源）。
pub const GREATSWORD_JSON: &str = include_str!("../../../../assets/motion/greatsword_hero.json");

/// 平地端口：地面 y = 0（无限平面），无其他刚体。
struct FlatPort;

impl FlatPort {
    fn bottom(capsule: &Capsule) -> f32 {
        capsule.center.y - capsule.half_height.abs() - capsule.radius.abs()
    }

    fn ground_hit(capsule: &Capsule, distance: f32, started_inside: bool) -> PortHit {
        PortHit {
            body: 0,
            node: 0,
            distance,
            point: Vec3::new(capsule.center.x, 0.0, capsule.center.z),
            normal: Vec3::Y,
            started_inside,
        }
    }
}

impl RaycastPort for FlatPort {
    fn cast_ray(&self, _ray: &CastRay) -> Option<PortHit> {
        None
    }
}

impl CapsulePort for FlatPort {
    fn capsule_overlap(&self, capsule: &Capsule) -> Vec<PortHit> {
        if Self::bottom(capsule) < 0.0 {
            vec![Self::ground_hit(capsule, 0.0, true)]
        } else {
            Vec::new()
        }
    }

    fn capsule_overlap_filtered(&self, capsule: &Capsule, _filter: &QueryFilter) -> Vec<PortHit> {
        self.capsule_overlap(capsule)
    }

    fn capsule_sweep(&self, capsule: &Capsule, dir: Vec3, max_distance: f32) -> Option<PortHit> {
        if dir.y >= 0.0 || max_distance <= 0.0 {
            return None;
        }
        let bottom = Self::bottom(capsule);
        if bottom <= 0.0 {
            return Some(Self::ground_hit(capsule, 0.0, true));
        }
        let dist = bottom / -dir.y;
        if dist <= max_distance {
            Some(Self::ground_hit(capsule, dist, false))
        } else {
            None
        }
    }

    fn capsule_sweep_filtered(
        &self,
        capsule: &Capsule,
        dir: Vec3,
        max_distance: f32,
        _filter: &QueryFilter,
    ) -> Option<PortHit> {
        self.capsule_sweep(capsule, dir, max_distance)
    }
}

impl GroundPort for FlatPort {
    fn sample_ground(&self, _x: f32, _z: f32) -> Option<GroundSample> {
        Some(GroundSample::flat(0.0))
    }
}

impl PhysicsQueryPort for FlatPort {
    fn port_caps(&self) -> PortCaps {
        PortCaps::FULL
    }
}

/// 观测日志：脚本每帧下发的 `MotionCommandDto` 摘要（测试断言口径）。
#[derive(Default)]
pub struct MotionLog {
    pub steps: u64,
    pub teleports: Vec<[f64; 3]>,
    pub wish: Vec<[f64; 2]>,
    pub jump: Vec<bool>,
    pub tiers: Vec<String>,
    pub actions: Vec<Option<String>>,
    pub clip_base: Vec<Option<f64>>,
    pub face_deg: Vec<Option<f64>>,
    pub face_xy: Vec<[f64; 2]>,
    pub cancel: Vec<bool>,
}

impl MotionLog {
    pub fn last_wish(&self) -> [f64; 2] {
        self.wish.last().copied().unwrap_or([0.0, 0.0])
    }

    pub fn last_tier(&self) -> String {
        self.tiers.last().cloned().unwrap_or_default()
    }

    pub fn last_action(&self) -> Option<String> {
        self.actions.last().cloned().flatten()
    }

    pub fn last_clip_base(&self) -> Option<f64> {
        self.clip_base.last().copied().flatten()
    }

    pub fn jump_count(&self) -> usize {
        self.jump.iter().filter(|j| **j).count()
    }

    pub fn action_requests(&self) -> Vec<String> {
        self.actions.iter().filter_map(|a| a.clone()).collect()
    }
}

/// 透传宿主 + 观测记录。
pub struct LoggedMotion {
    pub inner: Rc<MotionHost>,
    pub log: Rc<RefCell<MotionLog>>,
}

impl ActionMotionHost for LoggedMotion {
    fn execute(&self, req: ActionMotionReq<'_>) -> ActionMotionRsp {
        match &req {
            ActionMotionReq::Teleport { feet, .. } => self.log.borrow_mut().teleports.push(*feet),
            ActionMotionReq::Step { cmd, .. } => {
                let mut l = self.log.borrow_mut();
                l.steps += 1;
                l.wish.push([cmd.wish_dir[0], cmd.wish_dir[2]]);
                l.jump.push(cmd.jump);
                l.tiers.push(cmd.tier.clone());
                l.actions.push(cmd.action.clone());
                l.clip_base.push(cmd.clip_base_speed);
                l.face_deg.push(cmd.face_target_deg);
                l.face_xy.push([
                    cmd.face_target_x.unwrap_or(0.0),
                    cmd.face_target_z.unwrap_or(0.0),
                ]);
                l.cancel.push(cmd.cancel_action);
            }
            _ => {}
        }
        self.inner.execute(req)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self.inner.as_any()
    }
}

/// 组装模板宿主（内存注入模板源文，绝不读磁盘，保证用例确定性）。
pub fn build_motion(
    doc: Rc<RefCell<Document>>,
    template_json: &str,
    writeback: WritebackModeDto,
) -> (Rc<MotionHost>, Rc<LoggedMotion>, Rc<RefCell<MotionLog>>) {
    let mut templates = TemplateRegistry::new();
    assert!(
        templates.insert_json(template_json),
        "greatsword_hero 模板 JSON 应能注册"
    );
    let inner = Rc::new(MotionHost::new(
        doc,
        Rc::new(FlatPort),
        templates,
        writeback,
        false,
    ));
    let log = Rc::new(RefCell::new(MotionLog::default()));
    let logged = Rc::new(LoggedMotion {
        inner: inner.clone(),
        log: log.clone(),
    });
    (inner, logged, log)
}

/// 把模板 JSON 中某段字面量替换成另一段（测试「改模板 → 行为随之变化」）。
pub fn template_with(template_json: &str, from: &str, to: &str) -> String {
    assert!(
        template_json.contains(from),
        "模板里应存在片段 `{from}`，替换失败"
    );
    template_json.replace(from, to)
}

/// 默认命令（测试需要手工驱动宿主时用；不受观测日志影响）。
pub fn default_cmd(dt: f64) -> MotionCommandDto {
    MotionCommandDto {
        dt,
        ..MotionCommandDto::default()
    }
}
