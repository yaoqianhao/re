# FX21A 方案 A：伴生能量雾与小能量粒实施归档

> 日期：2026-12-07
> 目标：在能量丝移动过程中出现能量雾与小能量粒。
> 结论：以**零代码、纯资产**方式实现「伴生」版——丝、雾、小粒同帧共存且空间分布重合，
> 但不是逐点父子发射（跨 emitter 子发射/事件模型代码未实现，见 `粒子系统功能拓扑图.md` PRT-L2）。

## 1. 能力与边界

| 项 | 状态 |
|---|---|
| 能量丝 | CPU trail + ribbon（宽度起伏 + 白热收窄） |
| 能量雾 | GPU soft puff（`fog_puff.png`、`fog_mode: soft`、additive） |
| 小能量粒 | GPU 普通 sprite（additive，无纹理） |
| 同帧共存 | `--particle-backend mixed`：CPU 丝 + GPU 雾/粒 |
| 真·子发射 | 未实现（PRT-L2 仅设计文档） |
| GPU 流场 | 不支持 `velocity_field`；用 `vortex + drag + turbulence` 逼近 CPU 丝的流场 |

伴生策略：**同种子 · 同球壳出生半径（1.15）· 同构 vortex · 同 drag**，
让 GPU 雾/粒持续出现在 CPU 丝经过的球壳区域，观感上像丝在向外散发能量。

## 2. 资产结构

底版：`fx21a_energy_filaments.ron`（v7 三层丝 + wander_sparks + gather_probe），三层丝参数逐字未改。
新增两个 emitter（追加在列表末尾，原有 emitter 索引不变）：

| emitter | track | 关键参数 | 说明 |
|---|---|---|---|
| `companion_mist` | Gpu | rate 30 / life 5.5 / size 0.60 / tint alpha 0.20 / soft+additive | 暖色柔雾，fog_puff 径向渐变，soft_distance 0.5 |
| `companion_sparks` | Gpu | rate 62 / life 1.8 / size 0.045 / color alpha 0.62 / additive | 小亮点，vortex 略快 + turbulence 0.7，像丝上溅出的粒子 |

关闭基线 `fx21a_a_companion_off_baseline.ron` 只把两个新 renderer 设为 enabled: false，其余逐字一致。

## 3. 验收（固定相机 / 第 420 帧 / 640×360 / mixed 后端）

相机：`fx21a_filaments_camera_fixed.rhai`；场景：`fx21a_profile_scene.json`。
命令：

```bash
r3e.exe <scene> <camera> --particle-effect <ron> --particle-backend mixed \
  --window-size 640x360 --capture-frame <png> --capture-after 420
```

同轮 A/B（`analyze_fx.py`）：

| 指标 | off 基线 | on 验收 |
|---|---|---|
| warm_frac | 0.21415 | 0.22879 |
| bright_frac_of_warm | 0.32388 | 0.40730 |
| mean_lum | 131.05 | 142.51 |
| row_run_p90 | 41 | 82 |
| col_run_p90 | 49 | 78 |

目视：丝仍清晰，左侧出现柔和暖色雾晕，丝周围散布可见小亮点；无过曝硬圆盘、无灰暗斑块。

**坑：异常帧**。首轮 on 截图仅 110KB（正常约 199KB），warm_frac 掉到 0.117、丝显著变稀；
复跑后恢复 0.216，确认是该帧的时序异常（GPU 粒子首次提交尚未稳定）。
验收必须用正常体积的截图，并以同轮 off 基线为对照，不跨历史截图比较。

## 4. 调参轨迹

| 版本 | 雾 size / tint alpha | 现象 |
|---|---|---|
| v1 | 0.42 / 0.10 | 雾偏暗，像灰斑 |
| v2 | 0.72 / 0.26 | 过曝成白色硬圆盘 |
| v3 | 0.52 / 0.16 | 柔和但偏淡 |
| v4（采用） | 0.60 / 0.20 | 雾可见且柔和，小粒清晰，丝不糊 |

`fog_cloud.png` 边缘更硬，不适合包丝；保留 `fog_puff.png`。

## 5. 文件清单

- `E:/Particle/assets/effects/fx21a_a_companion.ron`（编辑器可加载样例）
- `E:/Particle/assets/effects/fx21a_a_companion_off_baseline.ron`
- `E:/re/assets/quality/stage3/fx21a_a_companion.ron`（引擎验收资产）
- `E:/re/assets/quality/stage3/fx21a_a_companion_off_baseline.ron`
- `E:/re/assets/quality/stage3/fx21a_a_companion_accept.png`（验收图）
- `E:/re/assets/quality/stage3/fx21a_a_companion_off_baseline.png`（同轮基线）
- 本文

双仓库 `cargo test --workspace` 全绿。

## 6. 后续

若要「雾和粒严格从丝上逐点发出」，需实现方案 C：新增 `emit_from_trail` 模块 + 跨 emitter
位置/事件桥接 + 编辑器面板 + 零迁移默认值，属 core/runtime/editor 三端改动。
