// FX-21B dissolve_amount runtime 通道验收脚本。
// ============================================================
// 同一份 RON、同一实例（序号 0）、同一批持续发射的粒子，靠每帧一条
// set_particle_dissolve 改写 sprite 材质阈值——不重 spawn、不改资产文件。
//
// 阶段（用 frame() 而非 time()，与 --capture-after 帧号同源）：
//   frame < 100        amount = 0.00  完整片
//   100 <= frame < 200 amount = 0.10  少量孔洞
//   200 <= frame < 300 amount = 0.20  孔洞扩大
//   300 <= frame < 400 amount = 0.30  连通亮带
//   frame >= 400       amount = 0.40  只剩零星亮斑
//
// 噪声贴图线性 luma 约 0.07–0.48，因此阈值超过 0.5 会全灭；四档之间
// 才有可用于逐像素单调性判定的中间形态。
// 建议截图：--capture-after 80 / 180 / 280 / 380 / 480，对应上述五档。
// 后端必须 wgpu（溶解只在 gpu_particle.wgsl 里实现，CPU sprite 不参与）。
// 命令槽是单槽：每帧只写一条 set_particle_dissolve，edge=None 保留 RON 的 0.25。
// ============================================================

fn on_start() {
    camera(0.0, 0.9, 3.2, 0.0, 0.0, 0.0);
    fov(45.0);
    spawn_particle_effect("E:/Particle/assets/effects/dissolve_runtime.ron", "", "wgpu");
}

fn on_update(dt) {
    let f = frame();
    let amount = if f < 100 {
        0.0
    } else if f < 200 {
        0.10
    } else if f < 300 {
        0.20
    } else if f < 400 {
        0.30
    } else {
        0.40
    };
    set_particle_dissolve(0, amount);
}
