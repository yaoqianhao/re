// D4 蓄力光晕 · 窗口循环版。每 90 帧重复一轮。
let next_start = 15;
let next_reset = -1;
fn on_update(dt) {
    let f = frame();
    if f >= next_start {
        set_material_channel("charge", 0, 30.0, 6.0, 2, 0.0);
        next_start = f + 90;
        next_reset = f + 60;
    }
    if next_reset > 0 && f >= next_reset {
        reset_material_channels("charge");
        next_reset = -1;
    }
}
