# FX-22 单粒子拖尾：人眼验证指南

> 配套资产：`assets/quality/stage3/fx22_trail_manual.ron`（效果）+ `fx22_trail_camera.rhai`（相机）。
> 决策契约：`docs/FX22_TRAIL_DECISIONS.md`。本文教你把效果开起来、看什么、按什么顺序验证。

---

## 一、启动方式（复制即用）

在 `E:\re\assets\quality\stage3` 目录下执行：

```bash
# 常规实时窗口（推荐：直接看动态）
E:/re/target/x86_64-pc-windows-gnu/debug/r3e.exe fx21_baseline_scene.json fx22_trail_camera.rhai --particle-effect ./fx22_trail_manual.ron --particle-node energy_anchor

# 慢放四分之一速（看清采样细节）
E:/re/target/x86_64-pc-windows-gnu/debug/r3e.exe fx21_baseline_scene.json fx22_trail_camera.rhai --particle-effect ./fx22_trail_manual.ron --particle-node energy_anchor --time-scale 0.25

# 逐帧单步（配合 T2b 命令槽）
# 窗口内按 `（反引号）打开控制台，输入：
#   pause_simulation(); step_frame(); step_frame(); resume_simulation();
```

手柄 START 键可暂停/恢复；空格恢复控制台暂停。窗口分辨率用 `--window-size 1280x720` 可调。

## 二、画面里应该看到什么（三个 emitter 同场）

| ① 彗尾（主展示，暖金） | ② 直线（对照，冷蓝） | ③ 雾点（对照，绿） |
|---|---|---|
| 多个彗星沿**弧线**环绕中央锚点转圈，头部亮白金、尾巴向橙红渐细渐隐 | 从中央向左飞的冷蓝粒子，拖着**笔直**短尾 | 后方零散绿色小圆点（**无拖尾**——对照"拖尾是可选能力"） |

自动验证参考截图：`E:/re/target/fx22_eye_check.png`（彗尾弧线已确认）。

## 三、人眼验证清单（对照决策 §6，每条 10 秒内可判）

### ① 轨迹连续性与渐隐（主展示）
- **看**：彗尾是否一条连续光带（不是断开的点串）？尾巴是否比头暗、细、渐透明？
- **合格**：连续弧形光带，亮白金 → 橙 → 暗红渐变，尾端消失前已极淡。

### ② 转向跟随（世界空间）
- **看**：彗星转圈时，轨迹是否留在弧线走过的位置（跟着拐弯），而不是跟着粒子头"平移"？
- **合格**：轨迹呈现完整弧线残影；粒子走到哪，轨迹留在哪。

### ③ 暂停冻结
- **操作**：手柄 START（或控制台 `pause_simulation()`）
- **合格**：粒子与轨迹**同时静止**（不是粒子停轨迹继续散）；恢复后同步继续。

### ④ 逐帧单步
- **操作**：暂停后控制台连输 `step_frame()` 数次
- **合格**：每按一次画面只推进一步（轨迹增长一两个样本宽度），确定性推进。

### ⑤ 粒子死亡后尾迹独立淡出（决策 B 核心）
- **看**：盯住一颗彗星（寿命 6s）。它消失的瞬间，**轨迹不消失**，尾巴继续变暗变短，约 1.4s（trail lifetime）后整段淡没。
- **合格**：死亡 → 停止生长但尾巴独立余晖渐隐。

### ⑥ 实例销毁 → 轨迹立即消失
- **操作**：控制台 `destroy_particle(0)`（彗尾是 CLI 注入的 0 号实例）
- **合格**：彗尾连同轨迹**瞬间**全部消失（与 ⑤ 的渐隐形成对比）。重验用 `spawn_particle_effect("./fx22_trail_manual.ron", "energy_anchor", "cpu")`。

### ⑦ 多粒子轨迹互不连接
- **看**：多个彗星同圈转，相邻轨迹之间是否有"桥"（一条轨迹的错误端点连到另一条）？
- **合格**：每颗彗星一条独立轨迹，绝无跨粒子连线。

## 四、已知边界（不是缺陷）

- 拖尾是 **sprite 串近似**（密集采样下视觉连续）；放大到极端近距离看会看出圆点重叠，不是三角带 ribbon——决策 §5 明确留作后续。
- 仅 CPU 路径：`--particle-backend wgpu` 加载本资产会**显式报错**（设计如此，不是崩溃）。
- ③ 绿雾点的对照作用是"同场景无拖尾渲染正常"，本身设计为低调。

## 五、快查表（参数都在 ron 顶部/渲染器里）

| 想调整的观感 | 改哪里 |
|---|---|
| 尾巴更长 | comet `lifetime: 1.4` → 2.5 |
| 轨迹更粗 | `width_curve` 首点 value 0.9 → 1.4；或 `initial_size` |
| 转圈更快 | vortex `strength: 1.6` → 2.5 |
| 颜色 | `color_gradient` 各点 color；本体 `initial_color` |
| 采样密度 | `sample_interval` / `min_distance`（越小越密，消耗越高） |
