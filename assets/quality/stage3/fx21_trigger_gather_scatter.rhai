// B9 触发器散开/聚拢样例 —— 脚本按帧触发双实例交叉切换。
// ============================================================
// 展示能力：现有命令槽（T2b）已支持 spawn_particle_effect /
// set_particle_intensity，无需新引擎代码即可做「触发器演出」。
//
// 两个 RON 同源（同 seed、同色、同球面出生），唯一差异是
// attractor.strength 符号：
//   - trigger_gather.ron  (+9 向心聚拢)  → 实例序号 0
//   - trigger_scatter.ron (-3 向外散开)  → 实例序号 1
// 每 150 帧切换一次相位（frame 计数与 --capture-after 对齐，
// 避开墙钟 dt 抖动），用 Intensity（发射率）交叉淡入淡出：
//   聚拢相：gather=1 / scatter=0
//   散开相：gather=0 / scatter=1
// 存量粒子按各自力场继续运动至 life 结束，切换有自然过渡。
//
// 命令槽是「单槽申请制」（每帧最多一条 SceneCommand）：
//   - on_start 只申请 spawn 聚拢(0)；
//   - on_update 第一帧补申请 spawn 散开(1)（不能同帧）；
//   - 之后每帧交替写两条 set_intensity（单帧单条），持续维持
//     当前相位，避免漏写导致两实例同时发射。
// 后端 wgpu（截图路径需 wgpu；CPU 粒子不进 capture-frame 画面）。
// ============================================================

let spawned_scatter = false;
let period = 300;

fn on_start() {
    camera(2.6, 2.0, 3.8, 0.0, 1.4, 0.0);
    fov(50.0);
    spawn_particle_effect("E:/Particle/assets/effects/trigger_gather.ron", "", "wgpu");
}

fn on_update(dt) {
    let f = frame();

    // 第一帧补 spawn 散开实例（命令槽单帧单条，不能与 on_start 的 spawn 同帧）。
    if !spawned_scatter {
        spawn_particle_effect("E:/Particle/assets/effects/trigger_scatter.ron", "", "wgpu");
        spawned_scatter = true;
        return;
    }

    // 相位 = 每 period 帧翻转；用 frame 计数保证截图可复现。
    let phase = (f / period) % 2;
    // 每帧交替写一条 intensity（单帧单槽），持续维持当前相位。
    if phase == 0 {
        if f % 2 == 0 {
            set_particle_intensity(0, 1.0);
        } else {
            set_particle_intensity(1, 0.0);
        }
    } else {
        if f % 2 == 0 {
            set_particle_intensity(1, 1.0);
        } else {
            set_particle_intensity(0, 0.0);
        }
    }
}
