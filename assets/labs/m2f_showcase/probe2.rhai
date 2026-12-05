fn on_start() { log("p2 start"); }
fn on_update(dt) {
    let f = frame();
    if f > 2000 { return; }
    if f % 30 != 0 { return; }
    let inst = "TwinSword_Walk/Unreal Take";
    let p = get_pos("TwinSword_Walk");
    let st = anim_ik_stats(inst);
    let s = "P2 f=" + f;
    s = s + " t=" + time();
    s = s + " pos=" + p[0] + "," + p[1] + "," + p[2];
    s = s + " ik=" + st;
    log(s);
}