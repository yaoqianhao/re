# 引擎 Shader 系统调查与三个问题修复

> 归档日期：2026-12-07
> 适用仓库：`E:/re`（引擎 r3e）
> 关联文档：`PBR材质系统缺口与修复方案.md`（PBR 链路）、`PBR材质导入到渲染全链路梳理.md`（材质通道）、`PARTICLE_RENDER_CONTRACT.md`（粒子渲染契约）

## 0. 调查范围与结论摘要

对引擎 `r3e-render` 的 **12 个 WGSL shader（3178 行 / 136 KB）**、对应的 Rust 装配代码、以及 **34 个契约测试文件（5239 行）** 做了全量调查。

三个核心结论：

1. **12 个 shader 按职责分五类**：主渲染、粒子/流体、雾/体积、后处理、独立管线。入口共 38 个（vertex/fragment/compute）。
2. **三条架构铁律**：CPU 是权威、WGSL 是搬运、测试锁死两者；编译期 `include_str!` 嵌入而非运行时加载；零迁移 + 保留位扩展。
3. **调查发现三个问题，均已修复并提交**（commit `043d987`）：粒子排序 shader 的跨仓库引用、雾公式三处重复的结构性风险、DrawParams 注释语义错位。

---

## 1. 全景：12 个 shader 的分类与职责

全部位于 `crates/r3e-render/src/`，按职责分五类：

| 类别 | shader | 行数 | 入口 | 核心职责 |
|---|---|---|---|---|
| 主渲染 | `shader.wgsl` | 1139 | `vs_main` / `fs_main` / `vs_shadow` | PBR + 阴影 + IBL + 局部光 + 雾 + 蒙皮形变 |
| 粒子/流体 | `gpu_particle.wgsl` | 465 | `vs_main` / `fs_main` | GPU 粒子精灵 + 全套雾功能 B1–B12 |
| | `particle.wgsl` | 72 | `vs_main` / `fs_main` | CPU 粒子 billboard + FX-21A 胶囊拉伸 |
| | `froxel.wgsl` | 71 | `clear` / `inject`（compute） | 粒子位置 → 3D 密度格（atomic splat） |
| | `fluid_smoke.wgsl` | 313 | 9 个 compute entry | Navier–Stokes 稳定流体求解 |
| 雾/体积 | `volfog.wgsl` | 337 | `fs_raymarch` / `fs_blend` | 半分辨率 raymarch + 散射混合 |
| | `god_rays.wgsl` | 109 | `fs_occlusion` / `fs_radial` | 屏幕空间光束 |
| 后处理 | `postfx.wgsl` | 202 | 4 个 fs entry | 泛光 + tonemap + FXAA |
| | `ssao.wgsl` | 157 | `fs_ssao` / `fs_blur` | 半球核 SSAO + 散焦 |
| 独立管线 | `terrain.wgsl` | 163 | `vs_terrain` / `fs_terrain` | 地形 4 层混合 + lambert |
| | `ui.wgsl` | 79 | `vs_main` / `fs_main` | 2D UI + SDF 圆角 |
| | `text.wgsl` | 71 | `vs_main` / `fs_main` | 字形图集文本 |

### 帧内执行顺序

```
[计算阶段]
  fluid_smoke.wgsl (9 passes)  ── 流体烟雾模拟
  froxel.wgsl (clear/inject)   ── 粒子密度注入 3D 格
        ↓
[主场景几何]
  shader.wgsl (vs_shadow)      ── 级联阴影图
  shader.wgsl (vs/fs_main)     ── PBR 主 pass（含场景雾/雾体积）
  terrain.wgsl                 ── 地形（自带同款雾公式）
        ↓
[粒子]
  particle.wgsl                ── CPU 粒子 billboard
  gpu_particle.wgsl            ── GPU 粒子 + 雾 B1–B12
        ↓
[后处理]
  ssao.wgsl                    ── AO + 散焦模糊
  volfog.wgsl                  ── 体积雾 raymarch + 混合（采样 froxel）
  god_rays.wgsl                ── 遮蔽图 + 径向模糊
  postfx.wgsl                  ── bloom + tonemap + FXAA
        ↓
[UI]
  ui.wgsl / text.wgsl          ── 2D 叠加
```

---

## 2. 三条贯穿全局的架构铁律

### 铁律 1：CPU 是权威，WGSL 是搬运，测试锁死两者

几乎所有复杂 shader 都在 `r3e-core` 有**纯函数参考实现**：

| shader | CPU 参考实现 |
|---|---|
| `postfx.wgsl` | `core::postfx` |
| `ssao.wgsl` | `core::ssao` |
| `god_rays.wgsl` | `core::god_rays` |
| `volfog.wgsl` | `core::volumetric_fog` |
| `fluid_smoke.wgsl` | `core::fluid_smoke` |

shader 文件头部注释明确写"逐字搬运"。34 个测试文件（5239 行）用**常量比对**和**函数体比对**锁住两边。改 CPU 实现必须同步改 shader，否则测试变红。

### 铁律 2：编译期嵌入，不运行时加载

每个 shader 由对应 `.rs` 用 `include_str!("xxx.wgsl")` 编译进二进制，运行期调用 `create_shader_module` 创建模块。**没有热重载 WGSL 的路径**——改 shader 必须重编译。

### 铁律 3：零迁移 + 保留位扩展

新功能靠 uniform 空闲分量做开关（如 G1 金属度的 `uv_scale.w`），缺省 0 时走旧路径、逐像素一致。这是 PBR 文档里"保留位快用完"的根源，也是本次问题 3（DrawParams 的 `fog4.w`）的背景。

---

## 3. 重头 shader 内部结构

### 3.1 `shader.wgsl` — 主渲染管线（1139 行）

独占 4 个 bind group：

| group | 内容 | 大小 |
|---|---|---|
| `group(0)` | 相机 / 光照 / 雾 | 624 B uniform |
| `group(1)` | 材质 9 槽（含 G1 复用的粗糙度贴图） | 80 B 材质 uniform |
| `group(2)` | 蒙皮 / 形变存储缓冲 | storage |
| `group(3)` | 阴影级联 + 局部灯 | storage |

片元里跑完整 Cook-Torrance BRDF、9 项球谐环境光、HDR 探针、4 级级联阴影、点/聚光灯、L3 场景雾 + 雾体积。顶点侧同时承担骨骼蒙皮和两套 morph 路径。

### 3.2 `gpu_particle.wgsl` — 雾系统集大成（465 行）

单 group 挂 11 个绑定。`DrawParams` 把 B1–B12 全塞进 vec4：

- `fog` / `fog4` — 8 种雾模式 + 噪声/脉动
- `light` / `gobo` — B4 受光 / B7b 投影
- `density.x` — B12 超叠抑制
- `fog_shadow` / `fog_volume_uniform` — 直接复用引擎的方向光阴影图和雾体积表

### 3.3 `fluid_smoke.wgsl` — 稳定流体求解（313 行）

单个 storage buffer 划 8 个区：速度 / 密度 / 压力各 ping-pong + 散度 + 旋度。9 个 compute pass 按 `ping` 索引切换读写区，规避同 buffer 读写别名。

---

## 4. 调查发现的三个问题与修复

> 全部修复已提交：commit `043d987` — `fix(render): correct particle shader refs and lock fog formula parity`
> 性质：**纯注释 + 测试改动，零 shader 行为变化、零像素回归**。

### 问题 1：粒子排序 shader 的"缺失"引用 ❌ → ✅

**现象**：`gpu_particle.rs:508` 和 `docs/PARTICLE_RENDER_CONTRACT.md §7` 都引用了 `particle_sort.wgsl`，但按"只在 `E:/re` 搜索"的调查方法判定该文件不存在。

**真相**：文件真实存在于**粒子库仓库** `E:/Particle/crates/particle-runtime/src/shaders/particle_sort.wgsl`，由 `encode_step_with_sort_view` 消费。是跨仓库引用，不是缺失。

**修复**：两处引用改为明确的跨仓库路径，注明"引擎侧只传视深行、消费 `sorted_indices`，本 crate 不含该文件"。

**教训**：调查引擎 shader 时必须同时考虑跨仓库依赖，`E:/re` 不是唯一代码来源。

### 问题 2：雾公式三处重复的结构性风险 ⚠️ → 🔒

**现象**：场景雾 / 雾体积公式同时出现在 `shader.wgsl`、`terrain.wgsl`、`gpu_particle.wgsl`，靠"逐字对应"约定同步——这是 `fog_lit` / `fog_noise` 类设定偏差容易反复的结构性原因。

**机器精确比对结论**：三处公式**当前完全一致**，差异仅为：

- 函数名前缀 `terrain_`（`terrain_fog_volume_one` / `terrain_fog_volume_at` / `terrain_scene_fog_factor`）
- uniform 名前缀 `camera.` / `u_camera.` / `fog_volume_uniform.`
- 注释

**没有现存 bug**，风险在于"未来改一处忘两处"。

**修复**：新增 `tests/fog_formula_parity.rs`（115 行），抽取三处函数体、归一化掉已知命名差异后逐字比对，3 个测试分别锁住 `fog_volume_one`、`scene_fog_factor`、`fog_volume_at`。

**负向验证**：临时把 terrain 的 `dist_term` 公式乘 0.5，对应测试立刻 FAILED；还原后恢复全绿——证明这道锁真实有效，不是永远返回 true。

### 问题 3：DrawParams 注释语义错位 📝 → ✅

**现象**：`fog4.w` 实际写入的是 `mat.fog_shadow_strength`（B6 L2 阴影强度），但 Rust 和 WGSL 两侧注释都误写为 `spare`；WGSL 里还有一行正确说明被错挂在 `emitter_index` 字段前。

**修复**：`gpu_particle.rs` 和 `gpu_particle.wgsl` 两侧的 `fog4` 注释都改为 `w = fog_shadow_strength`，删掉错挂的那行。未改任何 uniform 布局或 shader 逻辑。

---

## 5. 验证记录

| 验证项 | 命令 | 结果 |
|---|---|---|
| 引擎渲染层全量测试 | `cargo test -p r3e-render` | ✅ 全绿（含新增 3 个契约测试） |
| 新增契约测试单独运行 | `cargo test -p r3e-render --test fog_formula_parity` | ✅ 3/3 通过 |
| 契约测试负向验证 | 临时改坏 terrain 公式后重跑 | ✅ 对应测试 FAILED，还原后全绿 |
| 粒子库运行时回归 | `cargo test -p particle-runtime`（E:/Particle） | ✅ 全绿 |

## 6. 维护建议

1. **改 shader 时先查 CPU 参考实现**：`r3e-core` 的纯函数是权威，shader 是搬运，测试会锁死两边。
2. **跨仓库引用要写全路径**：粒子相关 shader 在 `E:/Particle`，引擎在 `E:/re`，搜索时别只搜一边。
3. **雾公式改动必须三处同步**：改完跑 `cargo test -p r3e-render --test fog_formula_parity`，这道自动锁会兜底。
4. **新增 uniform 位优先用保留位**：缺省 0 走旧路径；保留位不足时再考虑 bit-packing 或扩 96 B（见 PBR 缺口方案）。
