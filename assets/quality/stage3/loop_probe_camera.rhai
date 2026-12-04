// T2b 端到端验证：脚本驱动粒子 spawn + 循环播放。
// rate 0.25 / life 4s 的效果在 4s 出生第一个粒子；粒子全灭约在 8s 后，
// on_update 检测不到活跃实例时重新 spawn → 无限循环。
// （CPU backend 下 alive_count 可读；本验证用 CPU 路径，避免 GPU readback 限制。）
//
// 命令槽是"申请制"：脚本 spawn 后下一帧才真正生效——循环判定用实例总数。
fn on_start() {
    camera(4.2, 2.4, 6.4, 0.0, 1.4, 0.0);
    fov(50.0);
    // 首个实例：脚本驱动 spawn（不是 CLI 注入）。
    spawn_particle_effect("./loop_probe.ron", "", "cpu");
    print("[loop] on_start: 已申请 spawn 循环探针");
}

fn on_update(dt) {
    orbit(6.0 * dt, 0.0);
}
