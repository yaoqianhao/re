let fired = false;
fn on_update(dt) {
    let f = frame();
    if !fired && f >= 80 {
        fired = true;
        pulse_material("hit", 0, 40.0, 4.0);
    }
}
