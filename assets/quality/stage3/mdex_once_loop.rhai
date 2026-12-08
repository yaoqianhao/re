// D4/D5 envelope 真一次性 · 窗口循环版。
// D5 后 envelope 自身一次性衰减，无需 reset；每 90 帧重新触发一次便于实时观察。
let next_fire = 20;
fn on_update(dt) {
    let f = frame();
    if f >= next_fire {
        pulse_material("once", 0, 40.0, 4.0);
        next_fire = f + 90;
    }
}
