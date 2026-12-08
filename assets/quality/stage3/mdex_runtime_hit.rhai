// MDEX D4：受击闪白 —— 第 20 帧触发 envelope 爆发，第 60 帧清除覆盖。
// envelope 波是周期性的，必须在第一个衰减周期内清除，否则会周期性重复爆发。
let fired = false;
let cleared = false;
fn on_update(dt) {
    let f = frame();
    if !fired && f >= 20 {
        fired = true;
        pulse_material("hit", 0, 40.0, 4.0);
    }
    if !cleared && f >= 60 {
        cleared = true;
        reset_material_channels("hit");
    }
}
