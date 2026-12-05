// FX-21A 人眼验证相机（阶段 3 T3）。
// 口径：基准场景 fx21_baseline_scene.json（energy_anchor 在 y=1.4 处）。
// 仰角 38°（FX-22 v7 同款）：螺旋丝环绕走向 + 多层球壳结构同屏可判；
// 缓慢 orbit 提供视角变化。蓄力期效果为持续态（spec §1.1 收尾无释放段），
// 相机不做源移动——丝由 vortex 双分量（切向+向心）自主驱动。
fn on_start() {
    camera(2.6, 2.0, 3.8, 0.0, 1.4, 0.0);
    fov(50.0);
}

fn on_update(dt) {
    orbit(6.0 * dt, 0.0);
}
