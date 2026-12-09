# FX-21A 改进 D 实施归档：按弧长/噪声调制的 ribbon 宽度起伏

> 日期：2026-12-07　｜　范围：`E:/Particle`（core / editor）+ `E:/re`（资产 / 测试 / 固定相机截图 / 文档）
> 前置：`FX21A改进C实施归档.md` §5「已知边界与后续」第 2、3 条
> 目标：让连续 ribbon 的半宽沿丝出现宽窄起伏（参考帧「飘带」观感），并在白热带收窄以集中底部亮弧。

## 1. 要解决的问题

方案 C 消除了胶囊串珠感，但留下两处结构性差距：

- ribbon 半宽只随 `width_curve(age_norm)` 单调收细，同一时刻整条丝粗细均匀，缺少参考帧「宽窄交替的飘带」；
- 连续带在底部近水平切向处横向竖起，白热带被摊薄——单纯抬高 `height_glow_gain` 只会整体过曝。

本方案用**累计弧长**（而非样本序号）驱动确定性双频噪声调制半宽，并复用已有 `height_glow_center/half` 的高斯权重在白热带收窄：宽处形成飘带、窄处形成细亮节、底部白热集中成弧。

## 2. 数据层（`particle-core`）

### 2.1 新增资产字段（`ParticleTrailAsset` / `RendererAsset.trail_*`）

| 字段 | 范围 / 缺省 | 作用 |
|---|---|---|
| `ribbon_width_variance` | `0..=0.8`，0（关） | 起伏幅度；乘子在 `[1-amp, 1+amp]` 间波动 |
| `ribbon_width_wavelength` | `>0`，1.0 | 主波长（世界单位弧长）；高频分量 = 0.37×主波长 |
| `ribbon_width_speed` | `±8`，0（静止） | 相位传播速度（相位/秒），>0 向丝尾流动 |
| `ribbon_width_seed` | `0..=1`，0 | 每层额外相位偏移；与每粒子相位种子叠加 |
| `ribbon_width_height_focus` | `0..=0.8`，0（关） | 白热带收窄系数，利用已有 height glow 高斯权重 |

五个字段全部零迁移缺省：`serde(default, skip_serializing_if=…)` 让旧 RON 反序列化后与方案 C 完全等价；`validate()` 对范围与非有限值做装载期校验。

### 2.2 纯函数 `ribbon_width_multiplier(...)`

```
乘子 = clamp( (1 + variance × [0.62·sin(2π(arc/λ + φ)) + 0.38·sin(2π(arc/0.37λ + 1.7φ + 0.31))])
              × (1 - focus × exp(-((y - glow_center)/glow_half)²)), 0.12, 4.0 )
φ = phase_seed + speed × time
```

- 两个**非谐波**频率叠加成确定性伪噪声，避免单频正弦的弹簧感；
- `arc` 是样本沿丝累计弧长（单调递增、环形覆盖不改），采样密度变化不改波形；
- 任一输入非有限、或 `variance<=0` 且 `focus<=0` 时恒返回 1.0；
- **只作用于 `collect_ribbons`**：`collect_sprites` 与 `modulate` 完全不读新字段，胶囊 sprite 逐像素不变。

`collect_ribbons` 中宽度起伏与亮度波共用每粒子相位种子（`per_track_seed`）+ 资产层偏移；两者全关时相位偏移仍为 0，旧路径不变。

### 2.3 编辑器

`trail_renderer_params_ui` 新增折叠组「Ribbon width variance (arc-length noise)」：幅度 / 波长 / 流动速度 / 相位种子 / 白热带收窄，全部带范围约束。

## 3. 资产参数

`assets/quality/stage3/fx21a_energy_filaments.ron` 三层丝：

| 层 | variance | wavelength | speed | seed | height_focus |
|---|---|---|---|---|---|
| outer（松散长丝） | 0.24 | 0.75 | 0.35 | 0.13 | 0.42 |
| mid（丝束主体） | 0.28 | 0.55 | 0.45 | 0.37 | 0.50 |
| inner（最亮短丝） | 0.22 | 0.45 | 0.55 | 0.61 | 0.60 |

三层用不同波长/种子避免同步起伏；`speed` 与亮度波 `pulse_speed` 错开，宽窄与明暗不锁相。游走亮点 / gather 验证组保持缺省关闭。

FX-21B 资产未改；`tools/generate_quality_profiles.py` 重生成六档 RON，其中 FX-21A 三档同步新增字段（纯新增 18 行/档），FX-21B 三档内容不变。

## 4. 验证

### 4.1 双仓库测试

- `E:/Particle` `cargo test --workspace`：85 + 1 + 89 + 110 + 1 全部通过（4 GPU 相关 ignored 为既有）。`particle_trail` 模块新增 4 项：
  1. 零迁移 / 非有限安全 / 乘子有界且有明显起伏；
  2. 速度项时间传播 + 白热中心收窄到 `1-focus`、远处不变；
  3. `collect_ribbons` 半宽随弧长变化、`collect_sprites` 尺寸不受影响；
  4. `validate` 拒绝越界 variance / 非正波长 / NaN focus。
- `E:/re` `cargo test --workspace`：全部通过（Vulkan 相关 ignored 为既有）。

### 4.2 固定相机截图（640×360，第 420 帧）

```
cd E:/re
r3e.exe assets/quality/stage3/fx21a_profile_scene.json \
  assets/quality/stage3/fx21a_filaments_camera_fixed.rhai \
  --particle-effect assets/quality/stage3/fx21a_energy_filaments.ron \
  --window-size 640x360 --capture-frame assets/quality/stage3/fx21a_d_width_accept.png \
  --capture-after 420
```

同轮 A/B 用 `fx21a_d_width_off_baseline.ron`（仅把五个新参数置零，其余逐字相同）生成 `fx21a_d_width_off_baseline.png`。两图均由同一次代码构建、同一相机/场景/帧号产出：

| 指标（640×360） | 同轮 off 基线 | 同轮 on 验收 | 说明 |
|---|---|---|---|
| warm_frac | 0.2086 | 0.2125 | 覆盖率仅 +0.4pp，没有糊成亮雾 |
| bright_frac_of_warm | 0.4135 | 0.3276 | 白热核占比下降：宽处摊开、窄处收束，未过曝 |
| mean_lum | 142.59 | 131.87 | 平均亮度略降，层次保留 |
| row_run_med / p90 | 6 / 40 | 6 / 38 | 基本持平 |
| col_run_med / p90 | 6 / 49 | 6 / 49 | 持平 |

**视觉**：off 版本丝宽均匀、像细线缠绕；on 版本出现清晰宽窄交替的飘带段，底部白热带收成更细的亮弧，整体亮度更柔和。

> 说明：历史 `fx21a_c_accept.png` 与本轮 off 基线在 run 长度/覆盖率上有差异（粒子随机种子在两次运行间不完全一致），因此本轮验收以**同轮 A/B** 为准，不做与历史截图的逐像素比较。

## 5. 已知边界

- 宽度起伏改变半宽、不改中心线；需要「边缘波浪」需另做切向法向位移。
- 只作用于 CPU 路径的连续 ribbon（与方案 C 同边界）；GPU 粒子路径仍不支持 trail。
- `height_focus` 依赖已有 `height_glow_center/half`；未设白热参数时该项自然关闭。
- alpha 混合 ribbon 未单独验证（FX-21A 只用 additive）。

## 6. 文件清单

`E:/Particle`：`crates/particle-core/src/particle_trail.rs`（5 字段 + 纯函数 + validate + 4 测试）、`crates/particle-core/src/lib.rs`（RendererAsset 5 字段 + serde + trail_asset 转发）、`crates/particle-editor/src/main.rs`（面板）。

`E:/re`：`assets/quality/stage3/fx21a_energy_filaments.ron`、三份 `quality/fx21a_*.ron`、`fx21a_d_width_accept.png`、`fx21a_d_width_off_baseline.{ron,png}`、`docs/已完成/FX21A改进D实施归档.md`。
