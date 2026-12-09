# FX-21A 改进 C 实施归档：连续 ribbon mesh

> 日期：2026-12-07　｜　范围：`E:/Particle`（core / editor）+ `E:/re`（render / runtime / 资产 / 测试 / 截图）
> 前置：`FX21A效果差距分析与改进方案.md` §5 方案 C；`FX21A改进B实施归档.md`
> 目标：把 trail 从「拉伸胶囊 sprite 串」升级为「连续三角带」，消除串珠感、提升长丝连续性。

## 1. 为什么需要 C（B 的剩余差距）

方案 B 已让丝更柔顺、出现底部白热趋势，但胶囊 sprite 路径有结构性上限：
- 每个采样点画一个拉伸胶囊，端部衰减 `exp(-1.6·rx)` 让段端仅剩 ~20% 亮度，相邻段搭接处形成明暗节点（串珠感）；
- 段长固定 `6×size`，采样密度变化会让丝忽粗忽细；
- 长丝指标 `row_run_p90=36`（参考折算 ≈84）仍有明显差距。

## 2. 实施内容

### 2.1 数据层（`particle-core`）

- 新增 `RibbonPoint { position, half_width, color }` 导出类型。
- `TrailWorld::collect_ribbons()`：每条轨迹输出一个按**时间顺序**（最老→最新）排列的点序列；环形缓冲起点 = `(head + len - filled) % len`，避免覆盖后按槽位序错连。单点轨迹跳过。
- 提取私有 `modulate()`，`collect_sprites` 与 `collect_ribbons` 共用同一份 age/pulse/height_glow 调制——两条路径逐点颜色完全一致，杜绝漂移。
- `RendererAsset.trail_ribbon: bool`（缺省 `false`，零迁移）。

### 2.2 渲染层（`r3e-render`）

新增 `trail_ribbon.rs` + `trail_ribbon.wgsl`：

| 组成 | 说明 |
|---|---|
| `RibbonVertex` | `position_size`(xyz=世界位置,w=半宽) + `color`(RGBA) + `tangent_side`(xyz=切向,w=±1)，48B/顶点 |
| `build_ribbon_mesh()` | 每点两片（side=-1/+1），中心差分算切向；相邻两点 6 索引（2 三角形） |
| `TrailRibbonPass` | 顶点/索引缓冲按需扩容；加法混合、无 cull、深度只测不写；与粒子 additive 同管线语义 |
| `trail_ribbon.wgsl` | 顶点着色器把切向经 Gram-Schmidt 投影到相机平面，横向 = 切向×视线；尺度不随视角塌缩。片元横向柔化 `exp(-2.2·side²) × 0.62`——**0.62 是全局增益**：连续带无端部衰减、相邻段不重叠，同等资产参数下比胶囊累计更多能量，统一压回避免过曝 |

接入 `Renderer`：`trail_ribbon_pass` / `trail_ribbon_vertices` / `trail_ribbon_indices` 三字段 + `set_trail_ribbons()`；`frame.rs` 在有数据时按需建 pass、上传、draw（在 sprite pass 与 GPU pass 之间）。**无 ribbon 数据时完全不建 pass、不 draw，零开销。**

### 2.3 运行时层（`r3e-runtime`）

- `ParticleSystem::ribbon_meshes()`：收集所有 `trail_ribbon=true` 的 trail，世界位置经实例 transform，半宽乘 `size_multiplier × scale`（与 sprite 同口径）；返回全局索引偏移后的 `(顶点, 索引)`。
- `sprites()`：启用 ribbon 的 trail 跳过胶囊 sprite，**避免同一轨迹双重绘制**。
- `app.rs`：每帧调用 `ribbon_meshes()` → `renderer.set_trail_ribbons()`。

### 2.4 编辑器（`particle-editor`）

- 面板新增 "Continuous ribbon mesh (C)" 复选框。
- 预览走 `ribbon_preview::build_mesh`（复用已有武器 ribbon 的 mesh 构建），与引擎三角带同口径；关闭时仍走原胶囊预览。

### 2.5 资产

FX-21A 三个丝 emitter 的 trail renderer 加 `trail_ribbon: true`；六档资产用修复后的 `tools/generate_quality_profiles.py` 重建，字段同步。基线副本 `fx21a_energy_filaments_baseline.ron`（B 阶段冻结点，无 ribbon）保留，供前后对照。

## 3. 截图验收

固定相机同 B 阶段（640×360，第 420 帧）。命令：

```
r3e.exe assets/quality/stage3/fx21a_profile_scene.json \
  assets/quality/stage3/fx21a_filaments_camera_fixed.rhai \
  --particle-effect assets/quality/stage3/fx21a_energy_filaments.ron \
  --window-size 640x360 --capture-frame assets/quality/stage3/fx21a_c_accept.png \
  --capture-after 420
```

| 指标（640×360） | B 胶囊 `fx21a_b_accept.png` | C ribbon `fx21a_c_accept.png` | 参考折算 |
|---|---|---|---|
| row_run_med | 5 | **6** | ≈10 |
| row_run_p90 | 36 | **51** | ≈84 |
| col_run_med | 6 | 5 | ≈10 |
| col_run_p90 | 32 | **56** | ≈50 |
| warm_frac | 0.157 | 0.140 | 0.122 |
| bright_frac_of_warm | 0.219 | 0.416 | 0.163 |
| mean_lum | 120.0 | 142.3 | 99.7 |

**观感**：丝由「带明暗节点的胶囊串」变为「连续顺滑的光带」，串珠感消失；row/col p90 分别提升 42%/75%，长丝连续性达到 B 阶段的两档提升。覆盖率与亮度因连续带的能量累计偏高，已经用 shader 全局增益 0.62 压回（未加增益时 warm_frac 0.224、mean_lum 159）。

## 4. 测试

- `particle-core`：新增 3 项（ribbon 与 sprite 颜色/半宽同源、环形缓冲时间序、单点跳过），trail 模块共 14 项通过。
- `r3e-render`：新增 `trail_ribbon.rs` 内联 4 项（WGSL 校验、两点带 6 索引、顶点基址偏移、单点空）。
- `r3e-runtime`：新增 2 项（缺省零迁移、启用后产出 ribbon 且不再产出胶囊 trail sprite）。
- 双仓库 `cargo test --workspace` 全绿。

## 5. 已知边界与后续

- ribbon 全部走 additive 混合；alpha 混合的 ribbon 未单独验证（FX-21A 只用 additive）。
- 底部白热弧在 ribbon 下不如胶囊明显：底部切向近水平时带宽竖起，白热带被摊薄——这是「连续带取代胶囊」的固有取舍，长丝连续性的收益更大。
- 参考帧的「宽窄起伏飘带」尚未完全复现：当前 ribbon 半宽只随 age 收细、不随空间起伏。后续可让 `width_curve` 按弧长（而非 age）调制，或引入噪声带宽，属于参数/采样扩展。
- GPU 粒子路径仍不支持 trail（既有决策，见 `wgpu_backend.rs` 显式报错），ribbon 只在 CPU 路径生效。

## 6. 文件清单

`E:/Particle`：`particle-core/src/particle_trail.rs`（RibbonPoint/collect_ribbons/modulate/3 测试）、`particle-core/src/lib.rs`（导出 + trail_ribbon 字段）、`particle-editor/src/main.rs`（面板 + 预览路径）。

`E:/re`：`r3e-render/src/trail_ribbon.rs`（新）、`trail_ribbon.wgsl`（新）、`lib.rs`、`renderer/{state,init,frame}.rs`、`r3e-runtime/src/{particle,app}.rs`、6 个档位 RON、`fx21a_energy_filaments.ron`、`fx21a_c_accept.png`、`docs/已完成/FX21A改进C实施归档.md`。
