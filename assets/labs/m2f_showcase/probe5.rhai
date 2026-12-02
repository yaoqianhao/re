fn on_start() { log("p5"); }
fn on_update(dt) {
    let f = frame(); if f % 60 != 0 { return; }
    let c = anim_ik_chains("TwinSword_Walk/Unreal Take");
    log("CH f=" + f + " " + c);
}