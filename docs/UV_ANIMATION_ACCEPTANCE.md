# UV 动画验收报告（Task #16）

> 验收对象：GPU Sprite 粒子的 **sub-UV 序列帧** 与 **UV 滚动**（`MaterialAsset.sub_uv_tiles` / `uv_scroll`）。
> 验收日期：2026-12-03（自动）/ 2026-12-04（手动）。引擎 HEAD：`752bffc`（自动测试所在提交）。
> 依据：[粒子渲染契约](./PARTICLE_RENDER_CONTRACT.md) §5（UV 动画字段）。
> 结论先行：**验收通过**——两层验收（自动化 GPU 测试 + 人工窗口观察）均确认序列帧与滚动「可见且可控」。

---

## 1. 被验收实现

| 项 | 内容 |
|---|---|
| 实现位置 | `r3e-render/src/gpu_particle.wgsl` `vs_main`（帧选择 + UV 位移）；`gpu_particle.rs`（`DrawParams.uv_anim` 上传） |
| sub-UV | `frame_idx = min(tiles-1, u32(norm_age × tiles_x × tiles_y))`；`tex_uv = (uv01 + tile 偏移) / tiles` |
| UV 滚动 | `tex_uv += uv_scroll × age`（Repeat 寻址回绕） |
| 参数来源 | `MaterialAsset.sub_uv_tiles`（1..16 × 1..16）、`uv_scroll`（-2..2，单位 UV/s） |
| 渲染路径 | **仅引擎 wgpu 后端**。CPU sprite 路径与编辑器预览不渲染（编辑器材质窗口黄字已注明） |

## 2. 第一层：自动化 GPU 验收（commit `752bffc`）

测试 `uv_animation_subuv_frames_and_scroll_are_visible_and_controllable`（`r3e-render` GPU 测试，`--ignored` 运行）：

- **单粒子精确控制**：`GpuEmitterSchedule{rate:0, burst_count:1}` 走 one-shot burst，age=(steps-1)×dt 可精确计算。
- **sub-UV**：8×8 测试纹理 4 个 tile（R=64/128/192/255）；age 0 → frame 0 采样 tile 0，age 0.30 → frame 1 采样 tile 1。
- **UV 滚动**：左黑右白纹理 + `uv_scroll.x=2`；age 0.05 → 偏移 0.1 采白半区，age 0.45 → 偏移 0.9 Repeat 回绕采黑半区。
- **断言技巧**：additive 混合 rgb 乘粒子 alpha（颜色渐变随 age 衰减），读回的 alpha 通道即粒子 alpha——断言用 **r/α 归一化**后比对贴图 sRGB 线性值（64→≈0.052、128→≈0.216）。

运行：`cargo test -p r3e-render --lib uv_animation -- --ignored`

## 3. 第二层：人工窗口验收（2026-12-04 确认）

### 3.1 归档资产（`assets/quality/stage2/uv-anim/`）

| 文件 | 内容 |
|---|---|
| `uv_subuv_tiles.png` | 128×128，2×2 序列帧：红/绿/蓝/黄四格 |
| `uv_scroll_gradient.png` | 128×128，横向渐变（红→绿过渡→蓝） |
| `uv_subuv_frames.ron` | sub-UV 效果：点源、静止粒子、life 4s、`rate 0.25`（单粒子循环）、`sub_uv_tiles: (2, 2)` |
| `uv_scroll_flow.ron` | 滚动效果：同发射、life 6s、`uv_scroll: (0.35, 0.0)` |
| `verify-uv-anim.ps1` | 验收运行脚本（人工开窗 / `-Capture` 截图两种模式） |
| `uv_subuv_verify.png` / `uv_subuv_particle_zoom.png` | 验证证据截图（第 180 帧 + 粒子区域放大） |

### 3.2 观察判定与结果

| 观察 | 判定标准 | 实测（人工确认） |
|---|---|---|
| sub-UV 帧序列 | 红→绿→蓝→黄按序换帧（每 1s 一帧） | ✅ 走完一遍 |
| 生命周期 | 黄帧后 alpha 衰减 → 淡出死亡 → 新粒子红帧重启 | ✅ 「黄色逐渐消失后循环」即此机制 |
| UV 滚动 | 渐变图案持续横向流动（≈3s 一个周期） | ✅ |
| 可控性 | 改 `sub_uv_tiles`/`uv_scroll` 参数 → 行为随之变化 | ✅（参数即资产字段，重载即生效） |

像素级佐证（自动截图）：第 180 帧画面中心 11155 个绿色像素命中（粒子 = tile 1 绿帧），红色目标 0 命中（排除纯色粒子）——见 `uv_subuv_verify.png`。

### 3.3 观感注意（验收时踩过的坑，留档）

`rate=1/s × life=4s` 会让 4 个粒子叠在同一位置：alpha 混合下最老的（黄、半透明）叠在最上层，遮住新粒子——观感只剩「黄→淡出」循环。**这不是帧序列缺陷**（第一遍走序即证明），是发射参数与混合的交互。单粒子观察用 `rate=0.25`（出生间隔=寿命）。

## 4. 排查记录（对未来验收有复用价值）

1. **旧 exe 陷阱**：`r3e.exe` 若构建于 `4778dd2`（Sprite 材质提交）之前，wgpu 粒子全部回退纯色软圆点（无贴图分支）。症状「粒子只有纯色」首先核对 exe 构建时间。
2. **包名陷阱**：`r3e.exe` 是 **`r3e-app`** 包的产物；`cargo build -p r3e-runtime` 只编译库、**不更新 exe**。构建引擎用 `cargo build -p r3e-app`。
3. **贴图路径**：按**工作目录**解析相对路径——从非资产目录启动会贴图 404（回退纯色 + 日志一次 texture 错误）。`verify-uv-anim.ps1` 已内置 `Push-Location` 处理。
4. **发射节奏**：`rate=1/s` 分数累计，**开局第 1 秒内没有粒子**是正常行为，勿误判为缺陷。
5. **截图像素判定参考**（Python/PIL）：在截图中按色相统计红/绿/蓝/黄簇；注意 postfx 曝光 + ACES 会压暗红色帧，用色相判定而非绝对亮度匹配。

## 5. 边界与未覆盖项

| 项 | 状态 |
|---|---|
| 编辑器（ash/CPU 预览）侧 UV 动画渲染 | 未实现（材质窗口黄字注明）；与引擎侧的差异按契约 §7-4 由编辑器对照任务覆盖 |
| 帧随 `norm_age` 而非绝对时间 | 设计如此（帧与粒子生命同步）；非「按秒循环」语义 |
| tiles > 贴图实际分格 | 表现未定义（采样越界走 Repeat）；资产侧约定 tiles 与贴图分格一致 |

## 6. 结论

**Task #16 验收通过**：sub-UV 序列帧与 UV 滚动在引擎 wgpu 路径可见、可控、生命周期行为正确；自动化测试 + 人工观察两层证据齐备。编辑器预览渲染不作为本任务验收口径（契约已登记缺口）。
