// envelope 真一次性：只触发一次，之后不 reset，验证是否自动归零。
let fired = false;
fn on_update(dt) {
    let f = frame();
    if !fired && f >= 20 {
        fired = true;
        pulse_material("once", 0, 40.0, 4.0);
    }
    // 故意不 reset —— 一次性必须由波形自身保证
}
