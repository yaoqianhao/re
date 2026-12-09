# FX-21A 改进 B 实施归档

> 日期：2026-12-07　｜　范围：`E:/Particle`（particle-core / particle-editor）+ `E:/re`（资产 / 测试 / 截图）
> 前置：`FX21A效果差距分析与改进方案.md` §5 方案 B（参数 + 小核心扩展）
> 后续：方案 C（连续 ribbon mesh）另行归档

## 1. 实施内容

### 1.1 两个新能力（零迁移）

`ParticleTrailAsset` / `RendererAsset` 各新增 4 个字段，缺省值保证旧资产逐像素不变：

| 字段 | 缺省 | 含义 |
|---|---|---|
| `height_glow_gain` | `0` | 世界 Y 白热增益；`0` = 关闭 |
| `height_glow_center` | `0` | 白热带中心 Y |
| `height_glow_half` | `0.5` | 白热带半高（高斯 1/e 半径） |
| `direction_smoothing` | `0` | 切向指数低通 `[0,0.95)`；`0` = 关闭 |

**纯函数**（`particle_trail.rs`，独立单测）：
- `height_glow_multiplier(y, center, half, gain)` → `1 + gain × exp(-d²)`，`d=(y-center)/half`；只调制 RGB，不改 alpha/尺寸；非有限输入安全关闭。
- `smooth_direction(prev, raw, smoothing)` → 归一化 lerp；首样本（prev=ZERO）与关闭时原样返回；相消退化时退回原始方向。

**注入点**：`TrailTrack::sample()` 记录低通后的方向；`TrailWorld::collect_sprites()` 把 `pulse × height` 合成亮度乘子。与既有 pulse 正交叠加——游走亮节 + 空间锚定白热弧。

编辑器 `trail_renderer_params_ui` 增加 "Height glow & direction smoothing" 折叠面板；serialize 用 `skip_serializing_if` 抑制缺省字段。

### 1.2 参数调整（FX-21A 三层丝 emitter）

| 维度 | 基线 | 改进 B | 目的 |
|---|---|---|---|
| `velocity_field.base_scale` | 0.35/0.5/0.75 | 0.22/0.3/0.38 | 噪声波长变长，少锯齿 |
| `velocity_field.strength` | 1.6 ×3 | 0.9/0.85/0.8 | 降湍流强度 |
| `velocity_field.follow_strength` | 2.0 ×3 | 2.2/2.0/1.8 | 轨迹沿同一流场成束 |
| `vortex`，`time_scale` | 0.8 ×3 | 0.45/0.4/0.35 | 流场演化放缓 |
| `vortex.axis` | 纯 Y | 倾斜 0.35/0.5/0.25 X 分量 | 摆脱水平盘绕，立体缠绕 |
| `vortex.axial_strength` | 0 | 0.06/0.07/0.08 | 微量纬度补偿（**不可用大值**：该参数是恒定加速度，不是回正力，>0.2 会把粒子推出画面） |
| `trail_width_curve` 尾值 | 0.16/0.14/0.12 | 0.32/0.30/0.28 | 尾部不骤细 |
| `trail_lifetime` | 4.0/3.5/3.0 | 5.0/4.5/4.0 | 长丝预算 |
| 渐变起始 alpha | 0.55/0.60/0.65 | 0.26/0.28/0.30 | 压回过曝，恢复层次 |
| `height_glow` | — | gain 5.0/5.5/6.0，center Y=0.18，half 0.18/0.17/0.16 | 底部局部白热弧 |

基线副本保留为 `assets/quality/stage3/fx21a_energy_filaments_baseline.ron`。

### 1.3 生成器 bug 修复（顺带）

`tools/generate_quality_profiles.py` 的 `scale_number()` 对整数做 `rstrip("0")`，把 300→3、240→24、180→18——这正是上一轮发现的 capacity 截断根因。修复为 `digits==0` 时 `str(round(value))`。生成器已入库到 `E:/re/tools/`，六档资产用它从新基准重新派生，`fx21_quality_profiles.rs` 7 项全过。

## 2. 截图验收

固定相机：`fx21a_profile_scene.json` + `fx21a_filaments_camera_fixed.rhai`，640×360，第 420 帧，同一命令：

```
r3e.exe assets/quality/stage3/fx21a_profile_scene.json \
  assets/quality/stage3/fx21a_filaments_camera_fixed.rhai \
  --particle-effect assets/quality/stage3/fx21a_energy_filaments.ron \
  --window-size 640x360 --capture-frame <png> --capture-after 420
```

| 指标（640×360 同口径） | 基线 `fx21a_b_baseline.png` | B `fx21a_b_accept.png` | 参考折算 |
|---|---|---|---|
| warm_frac | 0.1522 | 0.1570 | 0.1215 |
| 白热核占比 | 0.2458 | 0.2189 | 0.1627 |
| mean_lum | 124.3 | 120.0 | 99.7 |
| row_run_med | 6 | 5 | ≈10 |
| row_run_p90 | 26 | **36** | ≈84 |
| col_run_p90 | 23 | **32** | ≈50 |

**观感**：从"水平盘状乱线团"变为"立体缠绕丝团"，丝更柔顺、出现斜向长弧，底部有白热趋势。长丝指标 p90 提升 38%，但距离参考仍有明显差距——**丝的连续性上限受胶囊 sprite 段长/端部衰减限制，须由方案 C（连续 ribbon mesh）解决**。

## 3. 测试

- `particle-core` 内联单测新增 5 项：`height_glow_multiplier` 零迁移/峰值、`smooth_direction` 零迁移/归一化、`collect_sprites` 高度加权只改 RGB、采样方向低通、非法参数校验。连同原 6 项共 11 项通过。
- `fx21_quality_profiles.rs` 新增第 7 项：RON → `trail_asset()` 字段透传校验（三个丝 emitter 增益/半高/低通均为正且合法）。
- 双仓库 `cargo test --workspace` 全绿。

## 4. 文件清单

`E:/Particle`：
- `crates/particle-core/src/particle_trail.rs`（4 字段 + 2 纯函数 + 5 测试 + 校验）
- `crates/particle-core/src/lib.rs`（RendererAsset 4 字段 + 默认值 + 透传）
- `crates/particle-editor/src/main.rs`（面板）
- `tools/generate_quality_profiles.py`（整数截断修复）

`E:/re`：
- `assets/quality/stage3/fx21a_energy_filaments.ron`（新参数）
- `assets/quality/stage3/fx21a_energy_filaments_baseline.ron`（基线副本）
- `assets/quality/stage3/quality/*.ron` ×6（生成器重建）
- `assets/quality/stage3/fx21a_b_baseline.png`、`fx21a_b_accept.png`
- `crates/r3e-runtime/tests/fx21_quality_profiles.rs`（第 7 项 + 注释更新）
- `tools/generate_quality_profiles.py`（入库，路径指向 E:/re）
- `docs/已完成/FX21A效果差距分析与改进方案.md`（状态索引）、本文档
