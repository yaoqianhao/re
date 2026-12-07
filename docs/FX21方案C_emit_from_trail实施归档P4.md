# 方案 C `emit_from_trail` 实施归档（P4：FX-21A 样例 + 同轮 A/B 截图）

> 对应设计：`E:/Particle/docs/FX21方案C_emit_from_trail桥接设计.md`；前文 P0–P2 / P3 归档在 Particle 仓。
> 本轮只新增资产、截图与文档，**未改 core / runtime / editor / 引擎代码，未改 shader / 渲染管线**。
> P5（GPU 子 emitter）仍未做。

---

## 1. 样例资产

底版：`assets/quality/stage3/fx21a_a_companion.ron`（三层 CPU 丝 + GPU 伴生雾/粒），三层丝参数逐字未改。

| 文件 | 用途 |
|---|---|
| `assets/quality/stage3/fx21a_c_emit_trail.ron` | on：两个子 emitter 改为 CPU Trail source |
| `assets/quality/stage3/fx21a_c_emit_trail_off_baseline.ron` | off：沿用方案 A GPU 球壳伴生配置 |
| `assets/quality/stage3/fx21a_c_emit_trail_disabled.ron` | 隔离：on 资产但只关两个子 renderer，用于 diff 净贡献 |

双仓 `assets/effects/` 下有同构编辑器样例（Particle 仓文档详列）。

两个子 emitter 由 `Gpu + Sphere` 改为 `Cpu + Trail`：

| emitter | 父丝 | mode | 关键参数 |
|---|---|---|---|
| `companion_mist` | `filaments_outer` | `ArcStride` | stride 0.28 / max 3 / jitter 0.05 / Additive / inherit 0.35 |
| `companion_sparks` | `filaments_outer` | `Newest` | max 4 / jitter 0.03 / Additive / inherit 0.5 |

父丝选外层长丝而非中/内层密丝：固定相机下密丝会把子粒子淹没，外层长丝更稀疏，
逐点出生更容易辨认。`spawn_rate` 仍决定数量（30 / 62），Trail 配置只决定「在哪生、朝哪飞」。

**CPU 渲染口径**：CPU sprite 不读 `sprite_material` 贴图，走 `particle.wgsl` 内置
`exp(-3.5r²)` 径向衰减；因此雾 alpha/size 由方案 A 的 `0.12 / 0.60` 调到
`0.28 / 0.85`，小粒由 `0.62 / 0.045` 调到 `1.0 / 0.075` 补偿无贴图增益。
`sprite_material` 字段保留，供 P5 GPU 子 emitter 复用。

---

## 2. 验收命令

```bash
cd E:/re
./target/debug/r3e.exe assets/quality/stage3/fx21a_profile_scene.json \
  assets/quality/stage3/fx21a_filaments_camera_fixed.rhai \
  --particle-effect assets/quality/stage3/<ron> --particle-backend mixed \
  --window-size 640x360 --capture-frame assets/quality/stage3/<png> --capture-after 420
python scripts/analyze_fx.py <off.png> <on.png>
python scripts/analyze_fx.py --diff <on.png> <disabled.png>
```

**必须在 `E:/re` 作为工作目录运行**：`fog_puff.png` 等贴图按 CWD 解析；从别处调用会报
`无法解码 UI 图片 fog_puff.png` 并产出约 5KB 黑图。

---

## 3. 截图与指标

| 文件 | 体积 | 说明 |
|---|---|---|
| `fx21a_c_emit_trail_off_baseline.png` | 199355 B | 方案 A GPU 伴生基线（正常帧） |
| `fx21a_c_emit_trail_disabled.png` | 193312 B | 同资产、两个子 renderer 关闭 |
| `fx21a_c_emit_trail_accept.png` | 193258 B | 方案 C Trail source on 验收 |

同轮 A/B：

| 指标 | off（方案 A） | on（方案 C） |
|---|---|---|
| warm_frac | 0.21741 | 0.21144 |
| bright_frac_of_warm | 0.36611 | 0.34228 |
| mean_lum | 136.271 | 132.859 |
| row_run_p90 | 62 | 41 |
| col_run_p90 | 61 | 44 |

on 的 warm_frac 略低于 off：方案 A 的 GPU 贴图雾形成大块暖斑，方案 C 的 CPU 径向雾
更贴丝、更柔和；该指标衡量「雾量」而非「是否从丝上出生」。

隔离 diff（on vs disabled，同资产只关子 renderer）：

| 指标 | 值 |
|---|---|
| fx_warm_frac | 0.06051 |
| fx_warm_count | 13942 |
| fx_bright_frac | 0.05659 |
| fx_mean_lum | 88.796 |
| row_run_p90 / col_run_p90 | 8 / 7 |

约 6% 暖色像素来自 Trail 子 emitter，且呈沿丝短段分布（run_p90 8/7），证明子粒子确实
从父丝采样点长出；丝仍清晰，无过曝硬圆盘或灰暗斑块。

**异常帧坑复现**：off 基线首轮仅 86467 B（GPU 粒子首次提交未稳定），重拍后 199355 B 正常；
只采用正常体积截图做同轮对照。

---

## 4. 接线验证与代码状态

调试期间临时打印过引擎侧注入帧与存活计数：`inject frames=2 points≈4 万`，子 emitter 存活
约 `98 / 111`（mist / sparks），确认 `inject_trail_sources` 供数并在 CPU world 出生。
这些打印**已全部移除**，`git diff -- crates/r3e-runtime/src/particle.rs` 为空。

本轮工作区只剩新增资产与文档；此前 11 个 morph 遗留改动已按用户要求精确恢复并备份到
`E:/Particle/.workbuddy/local-backups/re-morph-2026-12-07/`（被 Particle .gitignore 忽略）。

---

## 5. 剩余工作

- **P5（可选）**：GPU 子 emitter（spawn-position storage buffer + shader 注入），
  可恢复 GPU 贴图软雾，并让 C 方案在 GPU 轨道原生支持。
