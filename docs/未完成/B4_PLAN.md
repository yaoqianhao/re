# B-4 方案：未声明采样器的扩展贴图按规范走 `REPEAT`（2026-12-14）

> 来源：`glTF剩余未接入项.md` §3 B-4（待拍板项，用户已拍板：作独立「按规范修正」迁移），
> §7 建议顺序第 4 条。归档出处：归档文档 §19.5。
> 纪律沿用：**先写判据（§3 那张表就是验收面），再改代码，再跑 R1**。
> 本批与 B-5（`.basis` / XUASTC）不同——它**是**欠账，且用户已选择修正。

## 0. 一句话

glTF 规范的采样器缺省是 `wrapS/wrapT = REPEAT`；本仓对**没写 `sampler`** 的扩展贴图
一直沿用历史的 `ClampToEdge`。本批把「未声明」的扩展槽 fallback 从 Clamp 改成 Repeat
（= 规范缺省），显式声明逐字不变；**实测影响面远小于归档写的「43 个模型」**——
只有 5 个 `Compare*` 模型的 16 个扩展槽（它们连 `samplers[]` 表都没有）。

## 1. 开工前的取证（含一条**影响面校正**）

### 1.1 代码现状（HEAD = `86fe1754`）

| 面 | 现状 | 位置 |
|---|---|---|
| 采样器解析 | 贴图无 `sampler` → `WRAP_UNDECLARED`（`0`）；显式声明逐字读 | `r3e-asset/src/gltf_material.rs::sampler_modes_of` |
| 逐槽存储 | `WrapSlots = [u8; 22]`，`0`=未声明、`1..=9`=`1+3·S+T` | `r3e-core/src/texture_wrap.rs` |
| fallback | 未声明槽位取 `LEGACY_WRAP_BASE = 1`（基础五图 Repeat）/ `LEGACY_WRAP_EXT = 5`（扩展图 Clamp） | `r3e-render/src/renderer/material_wrap.rs::resolve` |
| 变体触发 | `needs |= bound && id != legacy`；needs=False 时主路径采样器对象接管 | 同上 + `shader.wgsl:1253`（ext_tex_factor 用 s_base_color） |
| 主路径采样器 | binding 2 = ClampToEdge（扩展图 + 探针立方体 + 平面反射共用），binding 8 = Repeat（基础五图） | `material_wrap.rs::SamplerSet::create` |

### 1.2 影响面校正：不是 43 个模型，是 5 个模型 16 槽

归档 §19.5 写「43 个带扩展贴图的模型里，UV 越界的那些会变」。实测（脚本扫全部
345 个变体的 JSON，按「texture 条目没有 `sampler` 引用」统计）：

| 口径 | 归档 | 实测 |
|---|---|---|
| 带扩展贴图的模型 | 43 | 一致（探针复算通过） |
| 其中**扩展槽未声明 sampler** 的模型 | 未统计 | **5 个**：`CompareDispersion`（4 槽）/ `CompareIor`（4）/ `CompareIridescence`（2）/ `CompareSpecular`（4）/ `CompareVolume`（2），共 **16 槽**，全部连 `samplers[]` 表都没有 |
| 基础五图未声明 sampler | — | 219 槽 / 31 模型，**不受影响**：基础图历史 fallback 就是 Repeat（binding 8）= 规范缺省，改不改一个样 |

5 个模型未声明槽的明细（全部 `texCoord: 0`、全部无 `KHR_texture_transform`）：

| 模型 | 未声明槽 |
|---|---|
| `CompareDispersion` | mat1/mat2 的 `transmissionTexture`（各 2 变体） |
| `CompareIor` | mat0/mat1 的 `transmissionTexture`（各 2 变体） |
| `CompareIridescence` | mat1 的 `iridescenceTexture`（各 2 变体） |
| `CompareSpecular` | mat1 的 `specularTexture` + `specularColorTexture`（各 2 变体） |
| `CompareVolume` | mat3 的 `thicknessTexture`（各 2 变体） |

### 1.3 迁移面实测：UV 值域越界，像素会真变

从 accessor `min/max` 直接读 TEXCOORD_0 值域：

| 模型 | uv0 值域 | REPEAT vs CLAMP |
|---|---|---|
| `CompareDispersion` / `CompareIor` / `CompareVolume` | **[-3.0, 8.0]** | 平铺 3~8 圈 vs 边缘拉伸 —— 实差 |
| `CompareIridescence` / `CompareSpecular` | [-0.15, 1.0] | 负方向越出 0.15 圈 vs 边缘拉伸 —— 实差 |

R1 面：5 模型 × 2 变体 × 5 视图 = **50 张 PNG** 预期迁移；其余 293 变体的抓图
**逐字节一致**（构造保证：非扩展贴图路径一行没动，见 §2）。

## 2. 设计

### 2.1 fallback 常量（render）

`material_wrap.rs`：

```rust
/// 扩展贴图未声明时的模式号：规范缺省 `REPEAT`（B-4 之前是 ClampToEdge 的 5）。
const LEGACY_WRAP_EXT: u8 = 1;
/// 扩展贴图的历史采样器模式（ClampToEdge）。未声明 fallback 不再取它，
/// 但主路径（非变体）的采样器对象仍是它 —— needs 判定要与它对齐。
const LEGACY_EXT_SAMPLER: u8 = 5;
```

### 2.2 needs 判定（render，B-4 的核心一行）

`resolve` 的扩展槽分支从「`id != legacy`」改成「`id != LEGACY_EXT_SAMPLER`」：

- **未声明**（id=1=新 fallback）：1 ≠ 5 → needs=True → 进变体 → `sample_wrap`
  的 `case 1u` 走 `s_uv`（Repeat）✓
- **显式 Repeat**（id=1）：1 ≠ 5 → needs=True（与 B-5 现状一致，声明照常生效）✓
- **显式 Clamp**（id=5）：5 = 5 → needs=False → 主路径 `s_base_color`（Clamp）
  逐字节等于声明 ✓
- **显式 Mirror**（id=7/8/9）：≠ 5 → needs=True → 变体采样器 ✓

基础五图分支不动（fallback 本来就是 1=Repeat=主路径 binding 8）。

一致性证明（needs=False 的两种情形都还原成主路径语义）：
needs=False ⇒ 全部**已挂图**的扩展槽 id=5 且全部基础槽 id=1 ⇒ 主路径
（扩展图 `s_base_color`=Clamp、基础图 `s_uv`=Repeat）与逐槽语义逐槽相等。
反向（needs=True）时 `u_wrap` 全量携带 22 槽模式号，`sample_wrap` 按槽取 ——
两条路在「声明 = 历史」的槽位上逐字节重合。

### 2.3 不动的部分

- 主 shader、变体注入器（`shader_variants_wrap.rs`）、`SamplerSet` 采样器对象与
  label：一个字不改 —— `sample_wrap` 的 `case 1u/5u/default` 分支已覆盖新语义；
- `r3e-core::texture_wrap`：`WRAP_UNDECLARED=0` 的编码不变（「未声明」仍与
  「显式 Repeat」分占两值，判据面不变）；
- FBX / AIR / specGloss 的 `wrap_modes` 全表 `WRAP_UNDECLARED`：基础槽 fallback
  Repeat、扩展槽没挂图不参与 —— 行为不变；
- `u_wrap` 的打包（`pack_words`）与 binding 31..=38：不变。

## 3. 判据（验收面；每条一个测试名）

| # | 判据 | 落点 | 测试名 |
|---|---|---|---|
| 1 | 未声明扩展槽的 id 落 1（Repeat），needs=True（变体接管） | `r3e-render/src/renderer/material_wrap.rs` | `undeclared_ext_slots_default_to_spec_repeat` |
| 2 | 未声明基础槽的 id 落 1、needs=False（主路径 Repeat，逐字节不变） | 同上 | `undeclared_base_slots_stay_on_the_legacy_path` |
| 3 | 显式 Clamp 扩展槽 needs=False（主路径 Clamp 采样 = 声明，零迁移） | 同上 | `explicit_clamp_ext_stays_on_the_legacy_sampler` |
| 4 | 混合材质（A 显式 Clamp + B 未声明）needs=True，A 走 5、B 走 1（逐槽各走各的） | 同上 | `mixed_clamp_and_default_ext_slots_go_per_slot` |
| 5 | 显式 Repeat 扩展槽 needs=True（声明生效，与 B-5 行为一致） | 同上 | `explicit_repeat_ext_still_goes_through_the_variant` |
| 6 | needs=False ⇒ 主路径语义等价（判定函数自身的守卫：全部挂图槽的 id 等于主路径采样器模式） | 同上 | `no_variant_means_every_bound_slot_matches_the_main_sampler` |
| 7 | 常量对账：`LEGACY_WRAP_EXT == wrap_id(Repeat, Repeat)`、`LEGACY_EXT_SAMPLER == wrap_id(Clamp, Clamp)`、基础 fallback 同理 | 同上 | `fallback_constants_match_their_wrap_ids` |
| 8 | 变体源码语义：`sample_wrap` 的 `case 1u → s_uv`、`case 5u → s_base_color`（本批不改，但改动依赖这两条分支，钉住防漂移） | `r3e-render/src/shader_variants_tests.rs` | `wrap_variant_rewrites_every_sampling_point_and_declares_its_bindings`（既有） |

> 判据 1–7 全部是**纯函数单测**（`resolve` 不碰 GPU）；像素级结论由 R1 承担。

## 4. 迁移口径（哪批像素会变、为什么）

| 变化 | 触发条件 | 结果 |
|---|---|---|
| 5 个 `Compare*` 模型的扩展槽采样从 Clamp 变 Repeat | 资产扩展槽未声明 sampler（16 槽） | **迁移面**：平铺替代边缘拉伸，对照 §1.3 |
| 显式声明过 wrap 的 23 模型 | 资产写了 `samplers[]` | **零变化**：声明逐字生效，needs 判定输出与 B-5 相同 |
| 其余全部变体（含 FBX / AIR / 场景 / UI / splat） | 与 glTF 扩展贴图无关 | **零变化**（构造保证：非扩展路径一行没动） |

R1 两轮：
1. **对照轮**：改前 HEAD（`86fe1754`）与改后各抓一次全量，diff 必须**只**落在
   `CompareDispersion / CompareIor / CompareIridescence / CompareSpecular / CompareVolume`
   的 50 张 PNG 上；任何一张之外的差异都是回归；
2. **基线轮**：改后 vs 冻结基线 `snapshot`，超差集必须与对照轮一致（既有的
   20 项历史漂移不重复计入，对照轮已经隔离过）。

## 5. 明确不做（写下来防被当成遗漏）

1. **基础五图的 fallback**：历史 Repeat = 规范缺省，改不改一个样，不动。
2. **`WRAP_UNDECLARED` 与「显式 Repeat」的编码合并**：合并后「声明了缺省」与
   「没写」不可区分，将来若再把缺省改成别的（比如各向异性扩展要求 Clamp），就没有
   归因锚点。编码不变。
3. **FBX / AIR / 程序化 / UI / splat 的 wrap 缺省**：这些路径没有 glTF 采样器概念，
   全表 `WRAP_UNDECLARED` 是「非 glTF 资产」的记号而不是「未声明贴图」，语义不同，
   不在本批范围内。
4. **`s_transmission`（binding 10，group3）**：屏幕空间折射采样场景颜色的采样器，
   与贴图槽 wrap 无关，不动。
5. **探针立方体 / 平面反射的 `s_base_color` 消费**：它们不是贴图槽、没有 wrap 声明，
   主路径 Clamp 语义保持（变体源码里 `textureSampleLevel(t_env_cube, s_base_color, …)`
   不改写，判据 8 的既有断言钉住）。

## 6. 机械口径与门禁

- 命令表 / RPC / 脚本名 / 域数：**不变**。
- `MaterialData` / `MaterialInfo` / `MaterialUniform` 字段：**不变**（编码没变，只改
  fallback 常量与 needs 判定）。
- `tests_baseline.json`：`r3e-render` +7（判据 1–7）；其余不动。
- 门禁：`fmt` / `clippy -D warnings` / `lint-size` / `doc-gate` / `check-tests` /
  `dep-check` / `invariants` / `scene-verify` / `gen-capabilities --check` /
  `cargo test --workspace`。

## 7. 收口记录（2026-12-14）

### 7.1 落地清单

| 文件 | 改动 |
|---|---|
| `crates/r3e-render/src/renderer/material_wrap.rs` | `LEGACY_WRAP_EXT` 5→1（规范缺省 Repeat）；新增 `pub(crate) LEGACY_EXT_SAMPLER = 5`（主路径采样器模式，needs 判定锚点）；`resolve` 改签名 `put(slot, bound, legacy, fallback)`（基础槽 legacy=fallback=1，扩展槽 legacy=5 / fallback=1），提为 `pub(crate)`；`EXT_UV_SLOTS` 提为 `pub(crate)`；模块改 `pub(crate) mod`（挂 `material.rs`） |
| `crates/r3e-render/src/renderer/tests.rs` | 新子模块 `b4_spec_default_wrap`：判据 1–7 七条测试（本文件贴 800 行门禁，`material_wrap.rs` 内挤不下） |
| `xtask/tests_baseline.json` | `r3e-render` 342→349、total 2637→2644，`_comment` 追加 B-4 段 |

### 7.2 判据

8 条全绿（判据 1–7 新写、判据 8 复用既有 `wrap_variant_rewrites_every_sampling_point_and_declares_its_bindings`）。
`cargo test --workspace` = **3467 passed / 0 failed**（B-1 收口后 3460 → +7）；
`check-tests` 2653→3468 ok；`fmt` / `clippy -D warnings` / `lint-size` / `doc-gate` /
`dep-check` / `invariants` / `scene-verify` / `gen-capabilities --check` 全部 ok。

### 7.3 R1 数字（含对照轮隔离）

**基线轮**（B-4 改后全量 345 变体，`output/r1_b4/20261214-173622/`，2601 PNG + 73 GIF，
成功 345 / 失败 0）vs 冻结基线，带 `--unstable-list` 终版归类
（`diff_final/report.md`）：

| 总计 | 逐字节一致 | 容差内 | 超差 | 基线不可复现 | 新增 | 缺失 |
|---|---|---|---|---|---|---|
| 1799 | 1615 | 115 | 44 | 20 | 4 | 1 |

超差 44 张的完整归属（全部与 B-4 无关或即 B-4 预期迁移面）：

| 归属 | 数量 | 明细 |
|---|---|---|
| **B-4 真实迁移面** | **2** | `CompareSpecular__back` ×2（坏点比 0.35%，max 80）——Clamp→Repeat 的预期变化 |
| B-1 已知超差（收口轮原样复现） | 22 | ABeautifulGame 5 / ChronographWatch 5 / FlightHelmet 5 / StainedGlassLamp 5 / CarConcept 2 |
| 动画 GIF 历史漂移 | 20 | RecursiveSkeletons / ChronographWatch / ScatterAnemone / Fox / ScatterPlant / DiffuseTransmissionPlant / CubeVisibility / PotOfCoals / AnimationPointerUVs（`baseline-unstable` 口径） |

**对照轮**（B4_PLAN §4 要求的严格隔离，`output/r1_b4_ctrl/`）：HEAD（`86fe1754`，
B-4 改前）抓 7 个相关模型（5 个 Compare + 2 个动画模型）vs b4-on 同模型子集：

- **5 个 Compare 模型的全部差异均由 B-4 引起**：CompareSpecular 10 张全变（back×2
  fail + 其余 pass，max 64）、CompareVolume 8 张微差（max 16）、CompareIor 6 张
  （max 2）、CompareDispersion 2 张（max 1）、CompareIridescence 0 张（逐字节一致——
  `iridescenceTexture` 内容在贴图边缘处均匀，Clamp/Repeat 采样结果逐字节等价）。
- **18 张动画模型 PNG/GIF 的差异与代码无关**（`AnimationPointerUVs` / 
  `PotOfCoalsAnimationPointer`）：决定性证据是**同模型集合下 HEAD 与 B-4 的输出
  逐字节一致**（`head-small2` 24/24 == `b4on-small` 24/24），而 HEAD 自己在
  7 模型轮与 2 模型轮之间就不一致——**并行调度影响 KHR_animation_pointer 的
  动画采样相位**，同一代码跨 run 不可复现。该 2 模型已按清单纪律登记进
  `animated_models.txt`（2026-12-14 段），终版报告里 20 张 PNG 改判
  `baseline-unstable`。

**影响面再校正（§1.3 的预期偏差）**：§1.3 预期「5 模型 50 张 PNG 迁移」，实测
迁移集中在 CompareSpecular（10 张实差）+ Volume/Ior/Dispersion 微差（UV 越界
部分的贴图内容在边缘处近似均匀，Repeat 平铺与 Clamp 拉伸的采样结果差 ≤2 通道级），
CompareIridescence 完全不变。方向与构造一致，幅度小于预期——迁移面**只小不大**。

### 7.4 明确记录

1. **归档 §19.5「43 个模型」的影响面写法不成立**：实测只有 5 个 `Compare*` 模型的
   16 个扩展槽未声明 sampler（连 `samplers[]` 表都没有）；基础五图未声明的 219 槽 /
   31 模型不受影响（历史 fallback 本来就是 Repeat = 规范缺省）。
2. **`output/` 目录是 R1 产物的新默认落点**：`glTF-Sample-Assets/screenshot/` 的
   ACL 对新建文件仍报 `os error 5`（`icacls` 授权目录后文件创建仍拒），`output/`
   已 gitignore 且可写。
3. **r1_capture 的 `--model` 单模型模式每次覆盖 `_manifest.json`**：多模型循环
   抓图后 manifest 只剩最后一条，文件按模型目录仍然齐全；产物完整性以
   `find R1 -name '*.png'` 计数核对。
4. **动画模型跨 run 不可复现的根因是并行调度**（非墙钟、非代码）：抓图工具对
   静态图锁相位（STATIC_PHASE_FRACTION）但对「动画采样时刻与并行的 CPU 导入
   交错」不锁。相同模型集合 → 相同输出；不同模型集合 → 相位漂移。已登记
   `animated_models.txt`，未来全量轮自动归类。
5. **既有测试 `filter_alone_does_not_enable_the_wrap_variant` 修正**：B-4 后未声明
   扩展槽会触发变体，该测试材质改为只挂基础五图（`ext(0.0)`），并在注释说明。
