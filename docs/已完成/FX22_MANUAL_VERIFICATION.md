# FX-22 单粒子拖尾：人眼验证指南

> 配套资产：`assets/quality/stage3/fx22_trail_manual.ron`（效果）+ `fx22_trail_camera.rhai`（主相机，仰角 38°）+ `fx22_trail_camera_top.rhai`（俯视相机，弧线判定专用）。
> 决策契约：`docs/已完成/FX22_TRAIL_DECISIONS.md`。本文教你把效果开起来、看什么、按什么顺序验证。

---

## 一、启动方式（复制即用）

在 `E:\re\assets\quality\stage3` 目录下执行（**必须在 stage3 目录运行**——脚本按相对路径加载）：

```bash
# 常规实时窗口（推荐：直接看动态；仰角 38°，弧线+立体感兼得）
E:/re/target/x86_64-pc-windows-gnu/debug/r3e.exe fx21_baseline_scene.json fx22_trail_camera.rhai --particle-effect ./fx22_trail_manual.ron --particle-node energy_anchor

# 俯视视角（弧线判定专用：水平圆环在低仰角下侧视成直线，俯视才见完整弧）
E:/re/target/x86_64-pc-windows-gnu/debug/r3e.exe fx21_baseline_scene.json fx22_trail_camera_top.rhai --particle-effect ./fx22_trail_manual.ron --particle-node energy_anchor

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
| 亮白金彗星串沿**弧线**环绕中央锚点（源圆周运动 r=1.4, ≈5.2s 一圈），尾巴向橙红渐细渐隐 | 从左侧飞出的冷蓝粒子，拖着**笔直**短尾，**全程保持青蓝**（末期不染橙红） | 后方零散绿色小圆点（**无拖尾**——对照"拖尾是可选能力"） |

自动验证参考截图：`E:/re/target/fx22_eye_v7_final.png`（38° 弧线+保色）、`fx22_eye_v6_top.png`（俯视全弧）。

## 二·五、实现机制注记（v5 修订，重要）

**彗尾圆弧由"源运动"驱动，不由 vortex 力学驱动。**

- 早期版本让粒子自己绕 vortex 转圈——实测失败：粒子出生在涡心处（切向力 ∝ 距轴距离，born-at-center → 力≈0），且纯切向力无向心分量，物理上无法稳定圆轨道（固化见 `particle.rs` 的 `vortex_bends_velocity_tangentially` 测试）。
- 现方案：rhai 脚本每帧 `set_pos("energy_anchor", …)` 让**发射源**沿 r=1.4 圆周平移；粒子以 0.25 低速 + 8s 长寿命出生后几乎静止，"源走到哪粒子在哪出生"→ 静止粒子链自然构成圆弧。
- vortex 模块保留（strength 0.5）仅作轻微扰动，让弧带不死板。
- **颜色保真**：CPU 路径内置老化色会把绿/蓝分量随寿命衰减（蓝粒子末期变橙红）。两枚 emitter 均已挂显式 `color_over_life` 模块引用 effect 级渐变（`gold_stay` / `blue_stay`，白色 + alpha 衰减，与 `initial_color` 相乘 → 底色不漂移）。
- **v6 结构修订（2026-12-05）**：拖尾已从 sprite 渲染器的 `particle_trail` 附属字段升级为独立 `kind: "trail"` 渲染器。资产里每个拖尾 emitter 都是双渲染器结构（`comet-body` sprite 本体 + `comet-trail` trail 拖尾；蓝粒同理）。拖尾参数全部落在 trail 渲染器上：`trail_lifetime` / `trail_sample_interval` / `trail_min_distance` / `trail_max_samples` / `trail_width_curve` / `trail_color_gradient`。编辑器 renderer kind 下拉同样可选 trail 并提供采样参数 + 宽度/颜色曲线面板；旧格式资产加载时自动拆分迁移（见决策文档 §4/§7）。

## 三、人眼验证清单（对照决策 §6，每条 10 秒内可判）

### ① 轨迹连续性与渐隐（主展示）
- **看**：彗尾是否一条连续光带（不是断开的点串）？尾巴是否比头暗、细、渐透明？
- **合格**：连续弧形光带，亮白金 → 橙 → 暗红渐变，尾端消失前已极淡。

### ② 转向跟随（世界空间）
- **看**：源转圈时，轨迹是否留在弧线走过的位置（跟着拐弯），而不是跟着粒子头"平移"？
- **合格**：轨迹呈现完整弧线残影；源走到哪，轨迹留在哪。

### ③ 暂停冻结
- **操作**：手柄 START（或控制台 `pause_simulation()`）
- **合格**：粒子与轨迹**同时静止**（不是粒子停轨迹继续散）；恢复后同步继续。

### ④ 逐帧单步
- **操作**：暂停后控制台连输 `step_frame()` 数次
- **合格**：每按一次画面只推进一步（轨迹增长一两个样本宽度），确定性推进。

### ⑤ 粒子死亡后尾迹独立淡出（决策 B 核心）
- **看**：盯住一颗彗星（寿命 8s）。它消失的瞬间，**轨迹不消失**，尾巴继续变暗变短，约 1.4s（trail lifetime）后整段淡没。
- **合格**：死亡 → 停止生长但尾巴独立余晖渐隐。

### ⑥ 实例销毁 → 轨迹立即消失
- **操作**：控制台 `destroy_particle(0)`（彗尾是 CLI 注入的 0 号实例）
- **合格**：彗尾连同轨迹**瞬间**全部消失（与 ⑤ 的渐隐形成对比）。重验用 `spawn_particle_effect("./fx22_trail_manual.ron", "energy_anchor", "cpu")`。

### ⑦ 多粒子轨迹互不连接
- **看**：弧带上相邻粒子轨迹之间是否有"桥"（一条轨迹的错误端点连到另一条）？
- **合格**：每颗彗星一条独立轨迹，绝无跨粒子连线。

### ⑧ 颜色保真（v5 新增，用户反馈回归项）
- **看**：② 冷蓝直线粒子从出生到消散，颜色是否**始终青蓝**？
- **不合格特征**：末期变橙红（CPU 内置老化色泄漏 → 检查 `color_over_life` 模块是否还在引用 `blue_stay`）。

## 四、已知边界（不是缺陷）

- 拖尾是 **sprite 串近似**（密集采样下视觉连续）；放大到极端近距离看会看出圆点重叠，不是三角带 ribbon——决策 §5 明确留作后续。
- 仅 CPU 路径：`--particle-backend wgpu` 加载本资产会**显式报错**（设计如此，不是崩溃）。
- ③ 绿雾点的对照作用是"同场景无拖尾渲染正常"，本身设计为低调。
- 相机仰角低于 ~15° 时水平圆环**侧视投影成直线**——这是几何投影不是粒子缺陷；弧线判定请用俯视相机或 38° 主相机。

## 五、快查表（参数都在 ron 的 trail 渲染器/模块/相机脚本里）

| 想调整的观感 | 改哪里 |
|---|---|
| 尾巴更长 | `comet-trail` 渲染器 `trail_lifetime: 1.4` → 2.5 |
| 轨迹更粗 | `comet-trail` 的 `trail_width_curve` 首点 value 0.9 → 1.4；或本体 `initial_size` |
| 圆圈更大/更快 | 相机脚本 `r`（半径）/ `w`（角速度 rad/s） |
| 弧带扰动更强 | vortex `strength: 0.5` → 1.0（纯切向力，只添乱不主导） |
| 粒子更贴源 | `speed: 0.25` → 0.1（越低越静止，弧越干净） |
| 颜色 | trail 渲染器 `trail_color_gradient` 各点 color；本体 `initial_color` 与 `color_over_life` 渐变（注意相乘语义） |
| 采样密度 | `trail_sample_interval` / `trail_min_distance`（越小越密，消耗越高） |
| 轨迹点数上限 | `trail_max_samples`（环形覆盖最老样本；蓝尾 80 / 金尾 128） |
