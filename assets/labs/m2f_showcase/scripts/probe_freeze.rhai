// Diagnostic probe: freeze animation + fixed camera, step entity x through 4 terrain phases.
// Purpose: separate "mesh draw transform does not follow entity" from "animation pose noise".
// Animation is frozen (speed=0, time=1.0) so the skinned pose is identical at every frame;
// any pixel movement of the silhouette is then caused by the mesh world transform only.
let ENT = "TwinSword_Walk";
let ANIM = "TwinSword_Walk/Unreal Take";

fn on_start() {
    camera(-8.8, 2.6, 5.0, -5.6, 1.0, 0.0);
    set_anim_speed(ANIM, 0.0);
    set_anim_time(ANIM, 1.0);
    log("FREEZE anim_time=" + anim_time(ANIM).to_string() + " speed=" + anim_speed(ANIM).to_string());
    let p = get_pos(ENT);
    log("FREEZE spawn read=" + p[0].to_string() + "," + p[1].to_string() + "," + p[2].to_string());
}

fn on_update(dt) {
    let f = frame();
    // phase table: f<40 -> S1 platform (x=-5.6, ground 0.0)
    //              f>=40 -> S3 high plateau (x=-2.0, ground 0.5)
    //              f>=80 -> S4 upslope (x=2.0, ground 1.665770)
    //              f>=120 -> S6 downslope (x=5.0, ground 1.032895)
    let x = -5.6;
    let g = 0.0;
    let seg = "S1";
    if f >= 40.0 { x = -2.0; g = 0.5; seg = "S3"; }
    if f >= 80.0 { x = 2.0; g = 1.665770; seg = "S4"; }
    if f >= 120.0 { x = 5.0; g = 1.032895; seg = "S6"; }
    set_pos(ENT, x, g, 0.0);
    let p = get_pos(ENT);
    let m = "POS f=" + f.to_string();
    m += " seg=" + seg;
    m += " set_x=" + x.to_string();
    m += " ground_y=" + g.to_string();
    m += " read_x=" + p[0].to_string();
    m += " read_y=" + p[1].to_string();
    log(m);
}
