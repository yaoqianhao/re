# 软粒子深度淡出验收报告（Task #14）

> 验收对象：引擎 GPU Sprite 粒子的**真实场景深度驱动的软粒子**（soft particles）。
> 验收日期：2026-12-03。引擎 HEAD：`9345de5`（测试所在提交），粒子库 HEAD：`6fba22f`。
> 依据：[粒子渲染契约](./PARTICLE_RENDER_CONTRACT.md) §3.1（深度行为）、§8（验收口径）。
> 结论先行：**验收通过**——深度淡出在像素级可复现、方向正确、梯度量化达标。本报告覆盖离屏 GPU 验收；编辑器/引擎窗口实机观感归 Task #19 统一记录。

---

## 1. 被验收的实现

| 项 | 内容 |
|---|---|
| 实现位置 | `r3e-render/src/gpu_particle.wgsl` `fs_main`（L112-129）、`gpu_particle.rs`（`DrawParams.material.y` / `depth_flags` 上传） |
| 触发条件 | 材质 `soft_particle = true`（`depth_flags.z = 1.0`） |
| 算法 | 片元着色器采样场景深度 → 视线线性化（DirectX 式 0..1 NDC，`n·f/(f − z·(f−n))`）→ `soft_fade = clamp((scene_lin − part_lin) / soft_distance, 0, 1)` |
| 混合语义 | `soft_fade` 乘入 alpha：`alpha = color.a × tint.a × texel.a × dissolve_alpha × soft_fade` |
| 深度测试 | 粒子管线 `LessEqual`、不写深度；淡出只作用于「粒子略近于场景」的过渡带；粒子整体在场景后方时被深度测试硬剔除（既定行为，见 §6） |

## 2. 验收方法

像素级对照实验：同一份带 `soft_particle` 材质的粒子效果渲染两遍，唯一变量是**场景深度**，读回 HDR 像素量化比较。

### 2.1 测试环境（测试内构造，非引擎实机窗口）

| 项 | 值 |
|---|---|
| 渲染目标 | 64×64，`HDR_FORMAT`（`Rgba16Float` 线性） |
| MSAA | 颜色 4× + 深度 4× 附件，resolve 到单采样读回（复刻真实帧管线结构） |
| `scene_depth` 绑定 | 单采样 `Depth32Float`（真实帧管线中由场景预通道写入；测试中显式清值） |
| 相机 | position (0,0,4)，看向原点；粒子视深 4m |
| 粒子 | 点源原点、零初速、无重力；`initial_size = 4.0`（半宽 4m，覆盖大半屏幕保证采样可靠） |
| 材质 | `soft_particle=true`、`soft_distance=0.75`、`blend_mode="additive"`、`emissive_intensity=1.0` |
| 模拟 | GPU 轨道常驻模拟，`rate=60`，先 warmup 8 步再绘制（`draw_args` 实测 instanceCount 8–9） |

### 2.2 两个场景（唯一变量 = 场景深度）

| 场景 | scene depth clear（NDC） | 线性深度 | 与粒子关系 | 预期 `soft_fade` |
|---|---|---|---|---|
| A 远景 | 0.999 | ~33 m | 远于粒子 | **1**（全可见） |
| B 近景 | 0.001 | ~0.05 m | 近于粒子 | **0**（全淡出） |

读回方式：`copy_texture_to_buffer` → `MAP_READ` → 中心 2×2 像素平均（f16→f32 手工转换）。

## 3. 验收结果

| 断言 | 阈值 | 实测 | 结论 |
|---|---|---|---|
| 远景粒子可见 | `visible.r > 0.5` 且 `visible.g > 0.1` | r≈发光色 HDR 值，3752 非零像素（64×64 全屏中粒子覆盖区） | ✅ |
| 近景粒子淡出 | `occluded.r < 0.05` 且 `occluded.g < 0.05` | r≈3×10⁻⁵（clear 残留底噪） | ✅ |
| 淡出梯度 | `visible.r > occluded.r × 10` | 比值 ~10⁴ 量级 | ✅ |

**结论：深度淡出方向正确、两端行为精确、梯度显著。验收通过。**

## 4. 测试用例

- 位置：`crates/r3e-render/src/gpu_particle.rs` → `tests::soft_particle_fades_out_against_nearer_scene_depth`（提交 `9345de5`，`#[ignore = "requires a wgpu-capable GPU"]`）
- 运行方式：

```powershell
# 在 E:\re 根目录（需可用 wgpu 设备）
cargo test -p r3e-render --lib soft_particle_fades -- --ignored
```

### 4.1 用例结构（要点摘录）

```rust
// 被测效果：点源原点、零初速、soft 材质
let effect = {
    let mut effect = EffectAsset::default();
    effect.emitters[0].capacity = 16;
    effect.emitters[0].initial_size = 4.0;
    effect.emitters[0].modules = vec![
        ModuleAsset { id: "spawn_rate", parameters: {"rate": 60.0}, .. },   // EmitterUpdate
        ModuleAsset { id: "initialize_particle",
                      parameters: {"speed": 0.0, "life": 10.0, ...}, .. },  // ParticleSpawn
    ];
    effect.emitters[0].renderers[0].sprite_material = Some(MaterialAsset {
        soft_particle: true,
        soft_distance: 0.75,
        blend_mode: "additive",
        emissive_intensity: 1.0,
        ..Default::default()
    });
    Arc::new(effect)
};
// 相机在 +Z 看向原点：粒子视深 4m
let camera = Camera { position: (0,0,4), target: ZERO, ..Default::default() };

// 渲染并读回中心 2x2 HDR 像素；scene_depth_clear 是唯一变量
let visible  = render_and_read(&mut pass, &device, &queue, 0.999); // 远景 → fade=1
let occluded = render_and_read(&mut pass, &device, &queue, 0.001); // 近景 → fade=0

// 断言（additive + 黑底：rgb = particle.rgb × fade）
assert!(visible[0] > 0.5 && visible[1] > 0.1,  "远场景时粒子必须完全可见（fade=1）");
assert!(occluded[0] < 0.05 && occluded[1] < 0.05, "近场景时粒子必须完全淡出（fade=0）");
assert!(visible[0] > occluded[0] * 10.0, "软粒子淡出必须有明显梯度");
```

### 4.2 测试内部结构（复刻帧管线的关键点）

1. **附件结构**：MSAA 4× 颜色（HDR_FORMAT）+ MSAA 4× 深度（DEPTH_FORMAT）+ 单采样 resolve 目标（COPY_SRC），与真实帧管线一致。
2. **`scene_depth` 绑定**：独立的单采样 `Depth32Float` 纹理。测试先跑一个只含深度附件的 render pass 把它清成目标值——真实帧管线里这一步由场景预通道完成。
3. **模拟与绘制顺序**：`encode()`（compute 模拟一步）→ 深度 clear pass → 粒子 render pass（`draw_indirect`）→ `copy_texture_to_buffer`，同一 encoder 提交。
4. **读回**：`bytes_per_row` 256 对齐、f16→f32 手工转换、中心 2×2 平均。

### 4.3 同族测试（相邻能力，非本轮新增）

| 测试 | 验证内容 | 状态 |
|---|---|---|
| `sprite_material_soft_particle_and_missing_texture_errors` | soft 材质参数可上传、缺贴图/不支持混合模式报错 | ✅（既有，本轮复跑通过） |
| `sprite_shader_validates` | WGSL（含 soft fade 路径）Naga 校验 | ✅（既有） |

## 5. 排查过程中发现的问题（对后续测试的启示）

1. **GPU 粒子此前从未被真正 draw 过**：排查确认旧测试只 encode（模拟）不 draw。`draw_indirect`、plan/count 索引的粒子抓取、scene_depth 淡出路径在本测试之前均无单测覆盖——本测试补上了整条渲染链。
2. **未初始化的 `scene_depth` 会让一切粒子消失**：深度纹理没有 clear 时内容未定义，`soft_fade` 对所有片元解析为 0，表现为「draw_args 提交正常但画面全黑」。真实帧管线不受影响（预通道写深度），但任何离屏测试都必须先清绑定的深度纹理。
3. **调试路径记录**：黑屏 → 红色 clear 验证读回路径 → draw_args 探针确认 indirect 提交 → 粒子 buffer 探针确认模拟数据正确 → 锁定 fade 输入（未清深度）。这条链对后续 GPU 渲染测试调试可复用。

## 6. 边界与未覆盖项（如实记录）

| 项 | 状态 |
|---|---|
| 「粒子在场景后方」行为 | 被深度测试**硬剔除**（不淡出）——`LessEqual` 测试的既定行为；软粒子只处理「粒子略近于场景」的过渡带。半透明场景物不写深度，无冲突。 |
| 真实场景几何深度 | 本测试用常量深度清值；未经过场景预通道真实几何。等价性由管线结构复刻保证，最终以 Task #19 实机窗口验收为准。 |
| 编辑器（ash）侧 soft 预览 | 不在本次范围；两侧差异按契约 §7-4 由 Task #18 对照。 |
| 跨设备 | 仅本机 RTX GPU 验证，不推断其他设备。 |
| soft_distance 连续梯度 | 两端点（fade=1/0）已验证；0–1 之间的中间灰度未逐级采样（由 `clamp(diff/soft_distance)` 线性公式保证，风险极低）。 |

## 7. 结论

**Task #14 验收通过**：真实场景深度驱动的软粒子在引擎 GPU 路径中实现正确、行为可量化复现。与契约 §3.1 的约定一致：深度测试 `LessEqual` 不写深度、`soft_distance` 控制淡出带宽度、`depth_flags.z` 开关生效。

遗留对接：
- 实机窗口观感（含真实场景几何、Bloom、曝光联动）→ Task #19 阶段 2 统一验收。
- 透明排序（粒子层内部无排序的已知限制）→ Task #15。
