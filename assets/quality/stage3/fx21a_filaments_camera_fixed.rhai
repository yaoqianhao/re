// FX-21A 人眼验证相机（固定视角，不再 orbit）。
// 用途：截图对比参数时相机恒定，消除墙钟 dt 抖动导致的视角漂移
// （旧脚本 orbit(6*dt) 在 capture-after 420 帧时相位随机，可能穿进场景方块）。
// 38° 仰角与 fx21a_filaments_camera.rhai 起始视角一致。
fn on_start() {
    camera(2.6, 2.0, 3.8, 0.0, 1.4, 0.0);
    fov(50.0);
}
