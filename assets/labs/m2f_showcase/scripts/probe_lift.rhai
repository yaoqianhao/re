fn on_start() {
    camera(-1.0, 1.6, 5.5, -5.0, 1.2, 0.0);
    text_add("t", "LIFT TEST", 24.0, 24.0, 22.0, 1.0, 1.0, 1.0);
}

fn on_update(dt) {
    let f = frame();
    let y = 0.0;
    if f > 30 { y = 3.0; }
    set_pos("TwinSword_Walk", -5.0, y, 0.0);
    if f == 31 || f == 40 {
        log("LIFT f=" + f.to_string() + " set_y=" + y.to_string());
    }
}
