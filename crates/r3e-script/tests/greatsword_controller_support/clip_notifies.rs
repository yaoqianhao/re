// 由真实 AIR 片段时长生成的测试夹具数据（与 assets/anim/GreatSword/WeaponMaster_GreatSword.air.bin 同步）。
// 仅测试合成片段用：真实运行时这些 notifies 来自 AIR 的 animations[].notifies。

pub const CLIP_DURATIONS: &[(&str, f32)] = &[
    ("Attack_Ambush", 2.925),
    ("Attack_Ambushed", 2.925),
    ("Attack_Executed1", 4.175),
    ("Attack_Executed2", 4.2583),
    ("Attack_Executed3", 3.7583),
    ("Attack_Execution1", 4.175),
    ("Attack_Execution2", 4.2583),
    ("Attack_Execution3", 3.7583),
    ("Dodge_B", 1.35),
    ("Dodge_F", 1.35),
    ("Dodge_L", 1.35),
    ("Dodge_R", 1.35),
    ("Slide_B", 0.9167),
    ("Slide_F", 0.6833),
    ("Slide_L", 0.6833),
    ("Slide_R", 0.6833),
    ("Jump_End", 0.85),
    ("Jump_Loop", 0.8167),
    ("Jump_Start", 0.85),
    ("Slide_End", 0.65),
    ("Slide_Loop", 1.2167),
    ("Slide_Start", 0.45),
    ("Strafe_Run_B", 0.8167),
    ("Strafe_Run_BL", 0.8167),
    ("Strafe_Run_BR", 0.8167),
    ("Strafe_Run_F", 0.8167),
    ("Strafe_Run_FL", 0.8167),
    ("Strafe_Run_FR", 0.8167),
    ("Strafe_Run_F_End", 0.95),
    ("Strafe_Run_F_Start", 0.6833),
    ("Strafe_Run_L", 0.8167),
    ("Strafe_Run_R", 0.8167),
    ("Strafe_Walk_B", 1.15),
    ("Strafe_Walk_BL", 1.15),
    ("Strafe_Walk_BR", 1.15),
    ("Strafe_Walk_B_End", 0.85),
    ("Strafe_Walk_B_Start", 0.2833),
    ("Strafe_Walk_F", 1.15),
    ("Strafe_Walk_FL", 1.15),
    ("Strafe_Walk_FR", 1.15),
    ("Strafe_Walk_F_End", 0.8167),
    ("Strafe_Walk_F_Start", 0.9833),
    ("Strafe_Walk_L", 1.15),
    ("Strafe_Walk_L_End", 0.7167),
    ("Strafe_Walk_L_Start", 0.85),
    ("Strafe_Walk_R", 1.15),
    ("Strafe_Walk_R_End", 0.8833),
    ("Strafe_Walk_R_Start", 0.5167),
    ("Turn_L180", 1.0167),
    ("Turn_L90", 1.0167),
    ("Turn_R180", 1.0167),
    ("Turn_R90", 1.0167),
    ("Combo_Attack01", 0.8802),
    ("Combo_Attack02", 0.9218),
    ("Combo_Attack03", 2.7083),
    ("Combo_Attack03_1", 3.0083),
    ("Combo_Attack03_2", 1.2462),
    ("Combo_Attack04", 1.0131),
    ("Combo_Attack05", 3.275),
    ("Combo_Attack05_1", 1.7788),
    ("Combo_Attack06", 2.7083),
    ("Combo_Attack06_1", 1.2213),
    ("Combo_Attack07", 2.275),
    ("Combo_Attack08", 2.375),
    ("Combo_Attack12", 2.8355),
    ("FocusEnergy_L_Attack01", 2.675),
    ("FocusEnergy_L_Enhance", 1.0083),
    ("FocusEnergy_L_Loop", 1.0083),
    ("FocusEnergy_R_Attack01", 2.075),
    ("FocusEnergy_R_Attack02", 2.675),
    ("FocusEnergy_R_Attack03", 3.6417),
    ("FocusEnergy_R_Enhance", 1.0083),
    ("FocusEnergy_R_Loop", 1.0083),
    ("SP2", 3.175),
    ("SP_Combo_1", 0.9474),
    ("SP_Combo_1_1", 2.975),
    ("Whirlwind_End", 1.7417),
    ("Whirlwind_Loop", 0.3417),
    ("Whirlwind_PowerEnd1", 2.0083),
    ("Whirlwind_PowerEnd2", 2.4417),
    ("Whirlwind_Start", 0.5417),
    ("Run_Sprint", 0.6167),
    ("Defense_Broken", 1.5167),
    ("Defense_End", 0.5083),
    ("Defense_Hit", 0.85),
    ("Defense_Loop", 2.0167),
    ("Defense_Start", 0.2083),
    ("Die_1", 1.5833),
    ("Die_2", 3.75),
    ("Die_3", 1.35),
    ("Die_4", 1.25),
    ("Falldown_B_End", 1.5167),
    ("Falldown_B_Loop", 1.6833),
    ("Falldown_B_Start", 0.75),
    ("Falldown_F_End", 1.45),
    ("Falldown_F_Loop", 2.0167),
    ("Falldown_F_Start", 0.9167),
    ("Hit_B", 1.1833),
    ("Hit_F", 1.1833),
    ("Hit_L", 1.1833),
    ("Hit_R", 1.1833),
    ("Large_Hit", 2.2833),
    ("Common_Idle", 2.0167),
    ("Common_Jump_End", 0.4833),
    ("Common_Jump_Loop", 2.4167),
    ("Common_Jump_Start", 0.8833),
    ("Common_Run_End", 1.3833),
    ("Common_Run_Loop", 0.8167),
    ("Common_Run_Start", 0.4833),
    ("Common_Sprint", 0.55),
    ("Common_Walk_End", 0.6833),
    ("Common_Walk_Loop", 1.0167),
    ("Common_Walk_Start", 0.8167),
    ("Equip", 1.5167),
    ("Unarm", 1.6167),
];

pub fn duration_of(canon: &str) -> Option<f32> {
    CLIP_DURATIONS
        .iter()
        .find(|(name, _)| *name == canon)
        .map(|(_, d)| *d)
}

/// 片段默认通知（与 AIR notifies 一致）：名称 + 30fps 帧号。
pub fn default_notifies(canon: &str, end_frame: u32) -> Vec<(String, u32)> {
    let mut out = vec![("end".to_string(), end_frame)];
    let cancel = cancel_frame(canon);
    if let Some(f) = cancel {
        out.push(("cancel".to_string(), f));
    }
    let hit = hit_frame(canon);
    if let Some(f) = hit {
        out.push(("hit".to_string(), f));
    }
    for &(name, frame) in extra_frames(canon) {
        out.push((name.to_string(), frame));
    }
    out
}

fn cancel_frame(canon: &str) -> Option<u32> {
    match canon {
        "Combo_Attack01" => Some(6),
        "Combo_Attack02" => Some(6),
        "Combo_Attack03" => Some(20),
        "Combo_Attack03_1" => Some(21),
        "Combo_Attack03_2" => Some(9),
        "Combo_Attack04" => Some(7),
        "Combo_Attack05" => Some(23),
        "Combo_Attack05_1" => Some(12),
        "Combo_Attack06" => Some(20),
        "Combo_Attack06_1" => Some(8),
        "Combo_Attack07" => Some(16),
        "Combo_Attack08" => Some(16),
        "Combo_Attack12" => Some(20),
        "SP_Combo_1" => Some(9),
        "SP_Combo_1_1" => Some(30),
        _ => None,
    }
}

fn hit_frame(canon: &str) -> Option<u32> {
    match canon {
        "Combo_Attack01" => Some(15),
        "Combo_Attack02" => Some(15),
        "Combo_Attack03" => Some(40),
        "Combo_Attack03_1" => Some(45),
        "Combo_Attack03_2" => Some(19),
        "Combo_Attack04" => Some(15),
        "Combo_Attack05" => Some(49),
        "Combo_Attack05_1" => Some(27),
        "Combo_Attack06" => Some(40),
        "Combo_Attack06_1" => Some(18),
        "Combo_Attack07" => Some(34),
        "Combo_Attack08" => Some(36),
        "Combo_Attack12" => Some(42),
        _ => None,
    }
}

fn extra_frames(canon: &str) -> &'static [(&'static str, u32)] {
    match canon {
        "Combo_Attack03" => &[("aura_pulse", 38)],
        "Whirlwind_Start" => &[("aura_pulse", 6), ("sword_qi_end", 12), ("qi_release", 5)],
        "Whirlwind_Loop" => &[("whirl_tick", 7)],
        "Dodge_F" => &[("move_end", 10)],
        "Dodge_B" => &[("move_end", 10)],
        "Dodge_L" => &[("move_end", 10)],
        "Dodge_R" => &[("move_end", 10)],
        "Slide_F" => &[("move_end", 20)],
        "Slide_B" => &[("move_end", 20)],
        "Slide_L" => &[("move_end", 20)],
        "Slide_R" => &[("move_end", 20)],
        "Slide_Loop" => &[("slide_timeout", 12)],
        "Defense_End" => &[("defense_resume", 7)],
        _ => &[],
    }
}
