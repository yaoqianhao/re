fn on_start() {
    log("probe start");
}

fn on_update(dt) {
    let f = frame();
    if f > 200 { return; }
    let e = anim_events();
    let n = e.len();
    if n == 0 { return; }
    let s = "EV f=" + f;
    s = s + " n=" + n;
    for x in e {
        let t = x.name;
        t = t + "@" + x.frame;
        s = s + " " + t;
    }
    log(s);
}