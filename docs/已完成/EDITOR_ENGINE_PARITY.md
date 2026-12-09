# 编辑器与引擎渲染对照记录（Task #18）

> 对照对象：**ash 编辑器预览**（particle-editor，Vulkan/egui 离屏）vs **wgpu 引擎**（r3e，HDR 主通道 + MSAA + postfx）。
> 记录日期：2026-12-04。代码基线：引擎 `392054a`、粒子库 `9fbf480`。
> 依据：[粒子渲染契约](./PARTICLE_RENDER_CONTRACT.md) §7-4（两侧差异登记）。
> 结论先行：两侧差异**逐项可解释**（两条独立渲染路径、目标不同：编辑器=设计预览，引擎=成品渲染）；**扭曲（distortion）当前引擎未接入**——粒子库备有 wgpu 合成器但引擎渲染管线无消费点，编辑器侧为测试背景/PNG 背景的离屏预览。

---

## 1. 两侧渲染架构事实

| | 编辑器（ash） | 引擎（wgpu） |
|---|---|---|
| 图形 API | Vulkan（ash 直调） | wgpu（Vulkan 后端） |
| 渲染目标 | egui 离屏预览视口（RGBA8 视口合成） | HDR `Rgba16Float` 主通道 → 曝光/ACES/Bloom/FXAA |
| 粒子模拟 | 同一套 GPU 计算管线（particle-runtime） | 同一套 GPU 计算管线（particle-runtime） |
| Sprite 绘制 | `particle_sprite.wgsl`（ash 管线）：粒子颜色 × tint × 软圆点边缘 | `gpu_particle.wgsl`（引擎管线）：完整材质路径 |

**关键事实：模拟层两侧共享（粒子位置/速度/生命完全一致），差异全部在绘制端。**

## 2. 能力对照矩阵（同一资产在两边的视觉差异来源）

| 能力 | 编辑器预览 | 引擎 | 视觉差异 | 差异原因 |
|---|---|---|---|---|
| 粒子颜色 / 尺寸 / 运动 | ✅ | ✅ | 基本一致（亮度口径不同） | 引擎 HDR + 曝光/tonemap，编辑器直显 sRGB |
| 发光（emissive） | 部分（tint 相乘，clamp） | ✅（HDR 值 + Bloom） | 引擎更亮且过阈值泛光 | 编辑器无 HDR/泛光链 |
| 贴图（texture） | ❌（有贴图的渲染器回退 CPU 预览：纯色圆） | ✅（sRGB、PNG/DDS） | 编辑器无图案 | `editor_requires_cpu_preview` 显式回退 |
| sub-UV 序列帧 | ❌ | ✅（#16 像素级验收） | 编辑器无换帧 | 编辑器 CPU 预览无贴图采样 |
| UV 滚动 | ❌ | ✅（#16） | 编辑器无滚动 | 同上 |
| 溶解 | ❌ | ✅（#17） | 编辑器无孔洞 | 同上 |
| 软粒子（场景深度淡出） | ❌ | ✅（#14） | 编辑器无深度交互 | 编辑器预览无场景深度 |
| 透明排序 | ❌（固定顺序） | ✅（#15 视深分桶） | 叠加粒子编辑器层序不同 | 编辑器预览单发射器场景为主，影响小 |
| 混合模式（alpha/additive/premultiplied） | ❌（固定合成） | ✅（三种管线） | 多粒子叠加观感不同 | 编辑器预览口径=CPU 预览色 |
| 扭曲（distortion） | ⚠️ 离屏预览（**测试背景或 PNG**，无深度） | ❌ **未接入**（见 §3） | 引擎不渲染扭曲 | 引擎渲染管线无消费点 |

## 3. 扭曲（distortion）接入状态（本次任务的明确标注）

### 3.1 现状

| 层 | 状态 | 位置 |
|---|---|---|
| 粒子库 wgpu 合成器 | **已实现**（离屏 compute：`DistortionCompositor::encode_layer`，RGBA8 背景 + 输出纹理） | `particle-runtime/src/gpu/wgpu_distortion.rs` |
| 粒子库 ash 合成器 | 已实现（编辑器在用） | `particle-runtime/src/gpu/ash_distortion.rs` |
| 引擎渲染管线 | **未消费**——`r3e-render`/`r3e-runtime` 无任何 `wgpu_distortion` 引用；带扭曲层的效果在引擎里**不渲染扭曲** | grep 零命中 |
| 编辑器预览背景 | 程序棋盘格 / 用户加载的 PNG（`distortion_background`）；**无深度输入**（平面背景处理） | `particle-editor/src/main.rs::distortion_background_pixels` |

### 3.2 引擎接入的工作量评估（供后续任务决策）

`DistortionCompositor::encode_layer` 接口面向「离屏 RGBA8 背景纹理 → 输出纹理」的合成模型。引擎主通道是 HDR + MSAA + 深度附件——接入需要：
1. 把主通道 HDR 场景色（tonemap 前 RGBA8 化或 HDR 直采）作为 source；
2. 深度：合成器当前**无深度输入**，视差/遮挡类扭曲需扩展接口；
3. 合成时机：扭曲应在粒子之后、postfx 复合之前，插帧管线需要新 pass 槽位。
属阶段 3 候选，不在本任务实现范围（契约 §7-2 缺口表已同步）。

### 3.3 「真实场景」的当前工作流（颜色维度）

编辑器扭曲背景支持加载 PNG。与引擎的组合工作流：

1. 引擎跑目标场景抓帧：`r3e.exe <scene> <script> --capture-frame scene.png --capture-after N`
2. 编辑器扭曲面板「Load background」加载该截图；
3. 扭曲预览即作用在**真实场景颜色**上（几何位移观感真实）。

**边界（如实标注）**：颜色是真实场景的静态帧；**深度维度未接**——扭曲按平面背景处理，无深度相关位移；引擎侧运行时仍不渲染扭曲（§3.1）。

## 4. 同一资产对照样例（可复现）

用 `assets/quality/stage2/uv-anim/uv_subuv_frames.ron`（同一份资产）：

| 观察点 | 编辑器（打开该 .ron） | 引擎（verify-uv-anim.ps1） |
|---|---|---|
| 粒子形状 | CPU 预览纯色圆（有贴图渲染器回退 CPU） | 贴图方块 + 序列帧换色 |
| 动画 | 只有粒子生命节奏（淡出） | 红→绿→蓝→黄换帧循环 |
| 解释 | `editor_requires_cpu_preview`：textured sprite 强制 CPU 预览 | 引擎 wgpu 完整材质路径 |

对照命令：
- 引擎：`E:\re\assets\quality\stage2\uv-anim\verify-uv-anim.ps1`
- 编辑器：打开 `uv_subuv_frames.ron`（贴图需在同目录或按编辑器加载路径）

## 5. 结论与登记

1. **差异可解释**：全部差异源于「编辑器=设计预览（CPU/ash 简化路径）vs 引擎=成品渲染（wgpu 完整材质+HDR 链）」，模拟行为一致，绘制端能力矩阵见 §2。
2. **扭曲状态已明确**：引擎未接入（粒子库已备 wgpu 合成器）；编辑器为离屏预览（测试/PNG 背景、无深度）；真实场景颜色可经「引擎截图→编辑器背景」工作流达成，深度维度为已知边界。
3. 契约 §7-4 已更新本对照记录的索引与扭曲状态。

| 相关文档 | 内容 |
|---|---|
| `SOFT_PARTICLE_ACCEPTANCE.md` / `UV_ANIMATION_ACCEPTANCE.md` / `DISSOLVE_ACCEPTANCE.md` | 引擎侧像素级验收（#14/#16/#17） |
| `assets/quality/stage2/` | 手动验收脚本与资产 |
