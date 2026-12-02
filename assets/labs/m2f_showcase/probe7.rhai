fn on_update(dt) {
    let f = frame();
    if f % 120 != 0 { return; }
    log("ik " + anim_ik_stats("TwinSword_Walk/Unreal Take"));
}