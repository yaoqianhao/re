fn on_start() {
    let r = set_emissive("TwinSword_Walk/SK_Mannequin", 0.55, 0.75, 1.0);
    log("emis " + r);
}
fn on_update(dt) {
    let f = frame();
    if f % 60 != 0 { return; }
    let th = get_pos("TwinSword_Walk/root/pelvis/thigh_l");
    log("f " + f);
    log("thigh " + th);
    let ft = get_pos("TwinSword_Walk/root/pelvis/thigh_l/calf_l/foot_l");
    log("foot " + ft);
}