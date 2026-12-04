# 溶解验收报告（Task #17）

> 验收对象：GPU Sprite 粒子的**溶解**（`MaterialAsset.dissolve_amount` / `dissolve_edge`）。
> 验收日期：2026-12-04。引擎 HEAD：`02d7332`（自动测试所在提交）。
> 依据：[粒子渲染契约](./PARTICLE_RENDER_CONTRACT.md) §6（溶解字段）。
> 结论先行：**验收通过**——自动化 GPU 测试与人工窗口观察两层证据确认溶解「可见且可控」。

---

## 1. 被验收实现

| 项 | 内容 |
|---|---|
| 实现位置 | `r3e-render/src/gpu_particle.wgsl` `fs_main`（dissolve 分支） |
| 算法 | `mask = texel.a × luma`；`dissolve_alpha = smoothstep(threshold, threshold + edge, mask)`；低于 0.001 直接 `discard` |
| 参数 | `dissolve_amount`（0..1 阈值，`material.z`）、`dissolve_edge`（过渡带宽度，`material.w`） |
| 渲染路径 | **仅引擎 wgpu 后端**。CPU sprite 与编辑器预览不渲染（编辑器材质窗口黄字已注明） |

## 2. 第一层：自动化 GPU 验收（commit `02d7332`）

测试 `dissolve_thresholds_shrink_and_dim_particles_progressively`（`r3e-render` GPU 测试）：

- 渐变贴图（左亮右暗）+ 单粒子 one-shot burst，三个阈值的**等高线切割**对照：
  - `0.08` → 中心（线性 luma≈0.157）过阈不溶（alpha > 0.8）
  - `0.5` → 中心 discard，只保留亮带（覆盖收缩 < 70%）
  - `0.9` → 只剩最亮条带（覆盖再砍半、中心 discard）
- 关键校准知识：**shader 的 luma 在线性空间**（sRGB 贴图采样时已解码），阈值必须按线性域设定。

运行：`cargo test -p r3e-render --lib dissolve_thresholds -- --ignored`

## 3. 第二层：人工窗口验收（2026-12-04，像素佐证）

### 3.1 归档资产（`assets/quality/stage2/dissolve/`）

| 文件 | 内容 |
|---|---|
| `dissolve_noise.png` | 128×128 平滑噪声灰度图（线性 luma ≈ 0.07–0.48）——奶酪孔洞形态的关键 |
| `dissolve_manual.ron` | 溶解效果：点源、静止单粒子（rate 0.25）、life 4s、`dissolve_amount: 0.25`、`dissolve_edge: 0.25`（宽过渡带） |
| `verify-dissolve.ps1` | 验收运行脚本（人工开窗 / `-CaptureMode` 截图） |
| `dissolve_manual_capture.png` / `dissolve_particle_zoom.png` | 证据截图（330 帧 + 粒子中心放大） |

### 3.2 观察判定（`dissolve_amount` 三档）

| 数值 | 预期 | 像素佐证（330 帧，与无粒子基线差分）|
|---|---|---|
| 0.1 | 少量小孔洞 | — |
| 0.25 | 明显奶酪孔 + 柔边 | **1299 px** 存活（孔洞形态） |
| 0.4 | 只剩零星亮斑 | **40 px** 存活 |

存活像素随阈值单调锐减 = 「可见且可控」的直接证据。

### 3.3 生命周期联动

溶解阈值是材质静态字段（不随 age 变化）；粒子默认 alpha 随生命衰减与溶解相乘——末期整体变淡、孔洞形态不变。

## 4. 像素判定参考（自动截图用）

相机 orbit 背景在两帧间有位移，直接全图差分会混入背景噪声。判定流程：

1. 抓无粒子基线：同场景同帧数、不带 `--particle-effect`。
2. 在**粒子中心局部窗口**（相机 5.5s 时刻约在 (842,527)±140，随分辨率/帧率略偏移）做差分（阈值 Σ|rgb 差| > 45）。
3. 断言：0 < 差分像素 < 完整粒子面积，且不同 `dissolve_amount` 档位差分像素数单调下降。

## 5. 边界与未覆盖项

| 项 | 状态 |
|---|---|
| 编辑器预览侧溶解渲染 | 未实现（黄字注明）；差异记录归编辑器对照任务 |
| 溶解边缘发光（edge 发色） | 当前 `dissolve_edge` 只是 alpha 过渡带，不额外着色；如需「烧蚀边」效果需后续扩展 |
| 阈值随 age 动画 | 材质字段静态；「烧蚀随生命推进」需曲线驱动，属后续增强 |

## 6. 结论

**Task #17 验收通过**：溶解在引擎 wgpu 路径可见、随阈值单调可控、discard 与过渡带行为正确。与 #14（软粒子）、#15（排序）、#16（UV 动画）共同构成阶段 2 材质能力的完整像素级验收集。
