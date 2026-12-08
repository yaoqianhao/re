// D4 受击闪白 · 窗口循环版。
// 原版 mdex_runtime_hit.rhai 只在 f=20 触发一次、f=62 reset，
// 直接运行窗口时不到 1 秒就结束，肉眼几乎看不到。
// 本版每 90 帧重复一轮，方便实时观察；截图验收仍用原版保证帧序列可复现。
let next_fire = 20;
let next_reset = -1;
fn on_update(dt) {
    let f = frame();
    if f >= next_fire {
        pulse_material("hit", 0, 40.0, 4.0);
        next_fire = f + 90;
        next_reset = f + 42;
    }
    if next_reset > 0 && f >= next_reset {
        reset_material_channels("hit");
        next_reset = -1;
    }
}
