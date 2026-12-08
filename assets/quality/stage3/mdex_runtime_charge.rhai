// MDEX D4：蓄力光晕 —— 第 15 帧开始线性增强 emissive（saw 波），第 75 帧重置。
let started = false;
let cleared = false;
fn on_update(dt) {
    let f = frame();
    if !started && f >= 15 {
        started = true;
        // 槽 0 emissive，wave=2（saw 线性推进），speed=2.0 慢速渐强
        set_material_channel("charge", 0, 30.0, 6.0, 2, 0.0);
    }
    if !cleared && f >= 75 {
        cleared = true;
        reset_material_channels("charge");
    }
}
