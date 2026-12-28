//! `greatsword_controller*.rs` 的用例夹具（独立文件以守住 lint-size 800 行上限）。

#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub mod clip_notifies;
pub mod motion;

use r3e_core::host::{
    ActionMotionHost, PhysReq, PhysRsp, PhysicsHost, SilentAudioHost, WritebackModeDto,
};
use r3e_core::{AnimClip, AnimEventDecl, AnimInstance, InputState, KeyCode};
use r3e_doc::Document;
use r3e_runtime::MotionHost;
use r3e_script::host::{NullCharacterHost, NullTerrainHost};
use r3e_script::ScriptHost;

#[allow(unused_imports)]
pub use motion::{build_motion, default_cmd, template_with, MotionLog, GREATSWORD_JSON};

pub const DT: f64 = 1.0 / 60.0;
pub const PREFIX: &str = "WeaponMaster_GreatSword";

/// 合成片段表：只登记名字（规范名），原始名按 AIR 插件约定加 `GreatSword_` 前缀。
pub const CORE_CLIPS: [&str; 34] = [
    "Common_Idle",
    "Common_Walk_Start",
    "Common_Walk_Loop",
    "Common_Walk_End",
    "Common_Run_Start",
    "Common_Run_Loop",
    "Common_Run_End",
    "Common_Sprint",
    "Equip",
    "Unarm",
    "Common_Jump_Start",
    "Common_Jump_Loop",
    "Common_Jump_End",
    "Dodge_F",
    "Dodge_B",
    "Dodge_L",
    "Dodge_R",
    "Slide_Start",
    "Slide_Loop",
    "Slide_End",
    "Combo_Attack01",
    "Combo_Attack02",
    "Combo_Attack03",
    "Defense_Start",
    "Defense_Loop",
    "Defense_Hit",
    "Defense_End",
    "Defense_Broken",
    "Hit_F",
    "Hit_B",
    "Hit_L",
    "Hit_R",
    "Large_Hit",
    "Die_1",
];

/// 全量 115 规范动作（与世界包 `GREATSWORD_CANONICAL_ACTIONS` 同集），供 P3 覆盖测试。
pub const ALL_115: [&str; 115] = [
    "Attack_Ambush",
    "Attack_Ambushed",
    "Attack_Executed1",
    "Attack_Executed2",
    "Attack_Executed3",
    "Attack_Execution1",
    "Attack_Execution2",
    "Attack_Execution3",
    "Combo_Attack01",
    "Combo_Attack02",
    "Combo_Attack03",
    "Combo_Attack03_1",
    "Combo_Attack03_2",
    "Combo_Attack04",
    "Combo_Attack05",
    "Combo_Attack05_1",
    "Combo_Attack06",
    "Combo_Attack06_1",
    "Combo_Attack07",
    "Combo_Attack08",
    "Combo_Attack12",
    "Common_Idle",
    "Common_Jump_End",
    "Common_Jump_Loop",
    "Common_Jump_Start",
    "Common_Run_End",
    "Common_Run_Loop",
    "Common_Run_Start",
    "Common_Sprint",
    "Common_Walk_End",
    "Common_Walk_Loop",
    "Common_Walk_Start",
    "Defense_Broken",
    "Defense_End",
    "Defense_Hit",
    "Defense_Loop",
    "Defense_Start",
    "Die_1",
    "Die_2",
    "Die_3",
    "Die_4",
    "Dodge_B",
    "Dodge_F",
    "Dodge_L",
    "Dodge_R",
    "Equip",
    "Falldown_B_End",
    "Falldown_B_Loop",
    "Falldown_B_Start",
    "Falldown_F_End",
    "Falldown_F_Loop",
    "Falldown_F_Start",
    "FocusEnergy_L_Attack01",
    "FocusEnergy_L_Enhance",
    "FocusEnergy_L_Loop",
    "FocusEnergy_R_Attack01",
    "FocusEnergy_R_Attack02",
    "FocusEnergy_R_Attack03",
    "FocusEnergy_R_Enhance",
    "FocusEnergy_R_Loop",
    "Hit_B",
    "Hit_F",
    "Hit_L",
    "Hit_R",
    "Jump_End",
    "Jump_Loop",
    "Jump_Start",
    "Large_Hit",
    "Run_Sprint",
    "SP2",
    "SP_Combo_1",
    "SP_Combo_1_1",
    "Slide_B",
    "Slide_End",
    "Slide_F",
    "Slide_L",
    "Slide_Loop",
    "Slide_R",
    "Slide_Start",
    "Strafe_Run_B",
    "Strafe_Run_BL",
    "Strafe_Run_BR",
    "Strafe_Run_F",
    "Strafe_Run_F_End",
    "Strafe_Run_F_Start",
    "Strafe_Run_FL",
    "Strafe_Run_FR",
    "Strafe_Run_L",
    "Strafe_Run_R",
    "Strafe_Walk_B",
    "Strafe_Walk_B_End",
    "Strafe_Walk_B_Start",
    "Strafe_Walk_BL",
    "Strafe_Walk_BR",
    "Strafe_Walk_F",
    "Strafe_Walk_F_End",
    "Strafe_Walk_F_Start",
    "Strafe_Walk_FL",
    "Strafe_Walk_FR",
    "Strafe_Walk_L",
    "Strafe_Walk_L_End",
    "Strafe_Walk_L_Start",
    "Strafe_Walk_R",
    "Strafe_Walk_R_End",
    "Strafe_Walk_R_Start",
    "Turn_L180",
    "Turn_L90",
    "Turn_R180",
    "Turn_R90",
    "Unarm",
    "Whirlwind_End",
    "Whirlwind_Loop",
    "Whirlwind_PowerEnd1",
    "Whirlwind_PowerEnd2",
    "Whirlwind_Start",
];

/// 事件夹具：攻击 01 在 30 fps 第 6 帧（0.200 s）取消、第 15 帧（0.500 s）命中；
/// 0.200 s 早于比例窗 `0.880 × 0.35 = 0.308 s`，可验证「事件优先于比例」。
pub const TEST_EVENTS: [(&str, u32, &str); 2] = [
    ("GreatSword_Combo_Attack01", 6, "cancel"),
    ("GreatSword_Combo_Attack01", 15, "hit"),
];

fn no_physics() -> Rc<dyn PhysicsHost> {
    Rc::new(|_: PhysReq<'_>| PhysRsp::Unit)
}

pub struct Fixture {
    pub host: ScriptHost,
    pub doc: Rc<RefCell<Document>>,
    pub input: Rc<RefCell<InputState>>,
    /// P3：真 `MotionHost`（模板运行时）与观测日志；legacy `character_*` 走 `NullCharacterHost`。
    pub motion: Rc<MotionHost>,
    pub mlog: Rc<RefCell<MotionLog>>,
    pub root: String,
    pub frame: u64,
    pub time: f64,
}

impl Fixture {
    pub fn tick(&mut self, frames: usize) {
        for _ in 0..frames {
            self.time += DT;
            self.frame += 1;
            self.host.tick(DT, self.time, self.frame, 60.0);
            // 与运行时同帧序：脚本之后推动画并触发事件（脚本下一帧读到上一帧快照）。
            self.doc.borrow_mut().write(|scene| {
                scene.update_animations(DT as f32);
            });
            self.input.borrow_mut().end_frame();
        }
    }

    pub fn key(&mut self, k: KeyCode, down: bool) {
        self.input.borrow_mut().keyboard.set(k, down);
    }

    /// 按住 keys 一帧（产生按下边沿）。
    pub fn press(&mut self, keys: &[KeyCode]) {
        for k in keys {
            self.key(*k, true);
        }
        self.tick(1);
    }

    pub fn release(&mut self, keys: &[KeyCode]) {
        for k in keys {
            self.key(*k, false);
        }
    }

    pub fn clip(&self) -> String {
        let d = self.doc.borrow();
        d.anim_instance("")
            .map(|a| a.clip.name.clone())
            .unwrap_or_default()
    }

    pub fn speed(&self) -> f32 {
        self.doc
            .borrow()
            .anim_instance("")
            .map(|a| a.speed)
            .unwrap_or(0.0)
    }

    pub fn looping(&self) -> bool {
        self.doc
            .borrow()
            .anim_instance("")
            .map(|a| a.looping)
            .unwrap_or(false)
    }

    pub fn state(&self) -> i64 {
        let d = self.doc.borrow();
        let n = d.find("hero_state").expect("hero_state 节点存在");
        n.transform.position.x as i64
    }

    pub fn root_pos(&self) -> [f32; 3] {
        let d = self.doc.borrow();
        let n = d.find(&self.root).expect("资产根节点存在");
        [
            n.transform.position.x,
            n.transform.position.y,
            n.transform.position.z,
        ]
    }

    pub fn face_conflicts(&self) -> f64 {
        let d = self.doc.borrow();
        let n = d.find("hero_face").expect("hero_face 节点存在");
        n.transform.position.z as f64
    }

    /// 视觉朝向（`hero_face[0]`，度）。
    pub fn facing(&self) -> f64 {
        let d = self.doc.borrow();
        let n = d.find("hero_face").expect("hero_face 节点存在");
        n.transform.position.x as f64
    }

    /// `hero_lock = [锁定模式, 蓄力侧, 取消事件 latch]`。
    pub fn lock(&self) -> [f64; 3] {
        let d = self.doc.borrow();
        let n = d.find("hero_lock").expect("hero_lock 节点存在");
        [
            n.transform.position.x as f64,
            n.transform.position.y as f64,
            n.transform.position.z as f64,
        ]
    }

    /// `hero_demo = [连招段号, 死亡序号, 处决序号]`。
    pub fn demo(&self) -> [f64; 3] {
        let d = self.doc.borrow();
        let n = d.find("hero_demo").expect("hero_demo 节点存在");
        [
            n.transform.position.x as f64,
            n.transform.position.y as f64,
            n.transform.position.z as f64,
        ]
    }

    pub fn ik_chains(&self) -> usize {
        self.doc
            .borrow()
            .anim_ik_chains("")
            .map(|c| c.len())
            .unwrap_or(0)
    }

    /// IK 总开关（脚本 `anim_ik_enabled("")` 同口径）。
    pub fn ik_enabled(&self) -> bool {
        self.doc.borrow().anim_ik_enabled("")
    }

    pub fn last_wish(&self) -> [f64; 2] {
        self.mlog.borrow().last_wish()
    }

    pub fn last_wish_mag(&self) -> f64 {
        let w = self.last_wish();
        (w[0] * w[0] + w[1] * w[1]).sqrt()
    }

    pub fn last_tier(&self) -> String {
        self.mlog.borrow().last_tier()
    }

    pub fn last_clip_base(&self) -> Option<f64> {
        self.mlog.borrow().last_clip_base()
    }

    pub fn action_requests(&self) -> Vec<String> {
        self.mlog.borrow().action_requests()
    }

    pub fn teleports(&self) -> usize {
        self.mlog.borrow().teleports.len()
    }

    pub fn jump_count(&self) -> usize {
        self.mlog.borrow().jump_count()
    }

    /// 模板运行态水平速度（m/s）。
    pub fn motion_speed(&self) -> f64 {
        self.motion
            .state(&self.root)
            .map(|s| s.output.speed)
            .unwrap_or(0.0)
    }

    /// 模板运行态水平速度向量 `[x, z]`。
    pub fn motion_velocity_xz(&self) -> [f64; 2] {
        self.motion
            .state(&self.root)
            .map(|s| [s.output.velocity_xz[0], s.output.velocity_xz[2]])
            .unwrap_or([0.0, 0.0])
    }

    /// 当前生效动作 id（空串 = 无动作）。
    pub fn motion_action(&self) -> String {
        self.motion
            .state(&self.root)
            .and_then(|s| s.output.action.map(|a| a.id))
            .unwrap_or_default()
    }

    /// 模板输出的动画速率建议（speed / base_speed 或 clip_base_speed）。
    pub fn anim_rate_hint(&self) -> f64 {
        self.motion
            .state(&self.root)
            .map(|s| s.output.anim_rate_hint)
            .unwrap_or(0.0)
    }

    /// 模板运行态脚底位置。
    pub fn motion_feet(&self) -> [f64; 3] {
        self.motion
            .state(&self.root)
            .map(|s| s.output.feet)
            .unwrap_or([0.0; 3])
    }

    /// 模板写回模式（`script` / `host`）。
    pub fn motion_state_mode(&self) -> String {
        self.motion
            .state(&self.root)
            .map(|s| s.output.writeback_mode.as_str().to_string())
            .unwrap_or_default()
    }

    /// 通过模板落位改朝向（替代旧用例直接写 `hero_face`；模板是朝向权威）。
    pub fn set_facing(&mut self, deg: f64) {
        let p = self.motion_feet();
        let host: &dyn ActionMotionHost = &*self.motion;
        assert!(host.teleport(&self.root, p, deg), "motion_teleport 应成功");
        // 落地判定在下一步给出（与 on_start 预热同口径）。
        let _ = host.step(&self.root, &default_cmd(DT));
    }

    /// 一直 tick 到状态变成 `want`（或超时），返回实际耗时帧数。
    pub fn tick_until_state(&mut self, want: i64, max_frames: usize) -> usize {
        for i in 0..max_frames {
            if self.state() == want {
                return i;
            }
            self.tick(1);
        }
        assert_eq!(
            self.state(),
            want,
            "等待状态 {want} 超时（{max_frames} 帧），当前 {} / {}",
            self.state(),
            self.clip()
        );
        max_frames
    }
}

pub fn fixture_with_clips(
    script: &str,
    prefix: &str,
    clips: &[&str],
    events: &[(&str, u32, &str)],
) -> Fixture {
    fixture_with_template_and_writeback(
        script,
        prefix,
        clips,
        events,
        GREATSWORD_JSON,
        WritebackModeDto::Script,
    )
}

/// 指定模板源文 / 写回模式的底层夹具（P3：模板驱动与 Host 写回用例）。
pub fn fixture_with_template_and_writeback(
    script: &str,
    prefix: &str,
    clips: &[&str],
    events: &[(&str, u32, &str)],
    template_json: &str,
    writeback: WritebackModeDto,
) -> Fixture {
    let root = prefix.to_string();
    let scene_src = format!(
        r#"{{
          "name":"gsc_fixture",
          "objects":[
            {{"name":"hero_ctrl","position":[-1.5,0.0,0.0],"visible":false}},
            {{"name":"hero_prev","position":[-1.5,0.0,0.0],"visible":false}},
            {{"name":"hero_ik","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"hero_state","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"hero_face","position":[0.0,1.0,0.0],"visible":false}},
            {{"name":"hero_lock","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"hero_demo","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"hero_evt","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"hero_evt2","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"hero_cam","position":[-90.0,18.0,5.2],"visible":false}},
            {{"name":"auto_pilot","position":[0.0,0.0,0.0],"visible":false}},
            {{"name":"{prefix}","position":[-1.5,0.0,0.0]}}
          ]
        }}"#
    );
    let doc = Rc::new(RefCell::new(
        Document::from_json_str(&scene_src).expect("夹具场景应解析成功"),
    ));
    {
        let mut d = doc.borrow_mut();
        d.write(|scene| {
            let mut decls: Vec<AnimEventDecl> = Vec::new();
            for canon in clips {
                let raw = format!("GreatSword_{canon}");
                let duration = clip_notifies::duration_of(canon).unwrap_or(1.0);
                let clip = Arc::new(AnimClip {
                    name: raw.clone(),
                    duration,
                    tracks: Vec::new(),
                });
                scene.register_anim_clip(format!("{prefix}/{raw}"), clip);
                let end_frame = (duration * 30.0 - 1e-4).max(0.0).floor() as u32;
                for (name, frame) in clip_notifies::default_notifies(canon, end_frame) {
                    push_event(&mut decls, &raw, frame, name);
                }
            }
            for (clip, frame, name) in events {
                push_event(&mut decls, clip, *frame, (*name).to_string());
            }
            let first = Arc::new(AnimClip {
                name: "GreatSword_Common_Idle".into(),
                duration: 1.0,
                tracks: Vec::new(),
            });
            let mut inst = AnimInstance::new(format!("{prefix}/GreatSword_Common_Idle"), first);
            inst.events = decls;
            scene.add_anim_instance(inst);
        });
    }
    let (motion, logged, mlog) = build_motion(doc.clone(), template_json, writeback);
    let input = Rc::new(RefCell::new(InputState::default()));
    let audio = Rc::new(SilentAudioHost::new("角色控制器用例不接声卡"));
    let mut host = ScriptHost::new_with_motion(
        doc.clone(),
        no_physics(),
        input.clone(),
        audio,
        Rc::new(NullCharacterHost::new()),
        Rc::new(NullTerrainHost),
        logged,
    );
    host.load_str(script, "greatsword_controller.rhai")
        .expect("参考脚本应能编译并跑完 on_start");
    Fixture {
        host,
        doc,
        input,
        motion,
        mlog,
        root,
        frame: 0,
        time: 0.0,
    }
}

fn push_event(decls: &mut Vec<AnimEventDecl>, clip: &str, frame: u32, name: String) {
    let exists = decls
        .iter()
        .any(|e| e.clip.as_deref() == Some(clip) && e.frame == frame && e.name == name);
    if !exists {
        decls.push(AnimEventDecl {
            clip: Some(clip.to_string()),
            frame,
            name,
            payload: None,
            mode: None,
        });
    }
}

pub fn fixture_with(script: &str, prefix: &str) -> Fixture {
    fixture_with_clips(script, prefix, &CORE_CLIPS, &[])
}

pub fn fixture(script: &str) -> Fixture {
    fixture_with(script, PREFIX)
}

/// 全量 115 片段夹具（P3 覆盖测试 / 调试浏览）。
pub fn fixture_full(script: &str) -> Fixture {
    fixture_with_clips(script, PREFIX, &ALL_115, &[])
}

/// 带事件（攻击 01 的 cancel/hit 帧）夹具（P3 事件驱动窗口测试）。
pub fn fixture_events(script: &str) -> Fixture {
    fixture_with_clips(script, PREFIX, &ALL_115, &TEST_EVENTS)
}

/// 指定模板源文夹具（P3：改模板 → 行为随之变化）。
pub fn fixture_template(script: &str, template_json: &str) -> Fixture {
    fixture_with_template_and_writeback(
        script,
        PREFIX,
        &CORE_CLIPS,
        &[],
        template_json,
        WritebackModeDto::Script,
    )
}

/// Host 写回模式夹具（P3：装配层代写视觉根，脚本跳过写根）。
pub fn fixture_host_writeback(script: &str) -> Fixture {
    fixture_with_template_and_writeback(
        script,
        PREFIX,
        &ALL_115,
        &[],
        GREATSWORD_JSON,
        WritebackModeDto::Host,
    )
}

pub fn assert_close(actual: f32, expected: f32, tol: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: 期望 {expected} ± {tol}，实际 {actual}"
    );
}
