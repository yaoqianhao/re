// FX-21B 端到端时序驱动（SYS-09 intensity 外部参数）。
// ============================================================
// 参考 2.mp4（5.35s / 30fps）四阶段：
//   0–0.6s  淡入：intensity 0 → 1
//   0.6–2s  展开：intensity 1 → 1.15
//   2–4s    峰值：intensity 1.25
//   4–5.35s 消散：intensity 1.25 → 0（粒子自然老去，丝断裂）
// 用 time() 驱动发射包络；CLI 注入的粒子实例序号为 0。
// 注意：Rhai 脚本有表达式复杂度上限，因此用顺序 if 分段赋值，
//       不用嵌套三元链。
// ============================================================

fn on_start() {
    camera(0.0, 1.0, 6.0, 0.0, 0.2, 0.0);
    fov(50.0);
}

fn on_update(dt) {
    let t = time();
    let intensity = 1.25;
    if t < 0.6 {
        intensity = t / 0.6;
    } else if t < 2.0 {
        let k = (t - 0.6) / 1.4;
        intensity = 1.0 + k * 0.15;
    } else if t >= 4.0 {
        let k = (t - 4.0) / 1.35;
        intensity = 1.25 * (1.0 - k);
    }
    if intensity < 0.0 {
        intensity = 0.0;
    }
    set_particle_intensity(0, intensity);
}
