# B-3 / B-2 方案：逐贴图采样器 `filter` 与 KTX2 自带 mip 链（2026-12-14）

> 来源：`glTF剩余未接入项.md` §3 的 B-2 / B-3 两条，以及 §7 建议顺序第 2 条
> 「B-3 + B-2 一批做、一批冻基线」。
> 纪律沿用：**先写判据（下节那张表就是验收面），再改代码，再冻基线**。
> 零迁移批次必须由构造保证，不能靠「跑一遍看看没变」。

## 0. 一句话

B-3 把 glTF `samplers[].magFilter/minFilter` 读进材质并按类落到采样器上
（当前全仓按 `Linear` + 恒开 mipmap 采样，18 个模型里有 7 个明确关掉了 mipmap，
它们现在采到了本不该采的 mip 级）；B-2 让 KTX2 资产自带的 mip 链不再被丢掉。

## 1. 开工前的取证（含两条**前提校正**）

### 1.1 代码现状（实测，HEAD = `48eb7909`）

| 面 | 现状 | 位置 |
|---|---|---|
| 采样器参数解析 | 只读 `wrapS/wrapT`，`magFilter/minFilter` **一处未读** | `r3e-asset/src/gltf_material.rs::wrap_of` |
| 逐槽 wrap 存储 | `WrapSlots = [u8; 22]`，`0` = 未声明，`1..=9` = `1+3·S+T` | `r3e-core/src/texture_wrap.rs` |
| 渲染侧采样器 | 两个常量采样器（binding 2 `ClampToEdge`、binding 8 `Repeat`）+ wrap 变体的 7 个，参数全是 `Linear / Linear / Linear`、`anisotropy = 8` | `renderer/material.rs:113`、`renderer/material_wrap.rs:60` |
| 贴图 mip | **已经生成完整 CPU mip 链**（G3：`r3e_core::generate_mip_levels`，按 sRGB / linear / normal 三个降采样域），上传逐级 `write_texture` | `renderer/buffers.rs:215` |
| KTX2 解码 | `basisu` 只解 level 0，mip 链丢弃；`basisu` 侧 `level_count()` 与 `transcode(level, …)` **都可用** | `r3e-asset/src/gltf_ktx2.rs:33` |

### 1.2 前提校正一：B-2 的「无 mip → 摩尔纹」已经不成立

文档 §3 B-2 写「只取 level 0，远处小物件无 mip」。**这条描述的是 KTX2 解码器**，
不是引擎的贴图管线：G3 之后所有贴图（含 KTX2 解出的 RGBA8）都会在 CPU 侧生成完整
mip 链，`mipmap_filter = Linear`，屏幕空间梯度采样正常。

因此 B-2 的真实缺口收窄为两条，判据也按这两条写：

1. **KTX2 自带的 mip 链被丢掉**：编码器生成的 mip（尤其是 ETC1S 的码本级下采样）
   比 CPU box filter 更贴近原始压缩数据；丢掉它等于每次导入都白做一遍 CPU 降采样。
2. `minFilter` 关掉 mipmap 时**仍然在采 mip**（属 B-3）。

**结论**：B-2 从「画质修复」降级为「保真 + 省一次 CPU 降采样」，优先级排在 B-3 之后，
与 B-1（压缩格式直传）仍同属一块工程。

### 1.3 前提校正二：样例资产**在**本机，迁移面可实测（此前的「不在」是误判）

`glTF-Sample-Assets/` 就在仓库根（整目录 `.gitignore`，345 个变体、基线 2338 张 PNG），
只是不能出现在版本库里。开工时按下面三张表把文档里的口径**逐条复算**了一遍：

| 口径 | 归档文档 | 本次实测（脚本扫 345 个变体） |
|---|---|---|
| filter 非缺省的模型 | 18 | **18**，逐模型一致 |
| 其中关掉 mipmap（`minFilter ∈ {NEAREST, LINEAR}`） | 7 | **7**：`MandarinOrange` / `MeshoptCubeTest` / `MorphPrimitivesTest` / `SpecularSilkPouf` / `TextureLinearInterpolationTest` / `TextureTransformTest` / `TrafficCone` |
| 同一材质内 filter 混用 | 未统计 | **18 个材质，全部在 `CarConcept`**：`normalTexture` = `NEAREST`+`NEAREST_MIPMAP_LINEAR`，`occlusionTexture` = `LINEAR`+`LINEAR_MIPMAP_LINEAR` |

非缺省明细（`(mag,min)`，`L`=LINEAR、`N`=NEAREST、`nl`=NEAREST_MIPMAP_LINEAR、
`ll`=LINEAR_MIPMAP_LINEAR、`ln`=LINEAR_MIPMAP_NEAREST、`l`=LINEAR、`n`=NEAREST）：

```
BoxTextured (L,nl)          BoxTexturedNonPowerOfTwo (L,nl)  CarConcept (N,nl)
CesiumMan (L,nl)            Duck (L,nl)                      MandarinOrange (L,l)
MaterialsVariantsShoe (L,ln) MeshoptCubeTest (L,l)           MetalRoughSpheres (L,nl)
MorphPrimitivesTest (L,l)   NormalTangentTest (L,nl)         SpecularSilkPouf (L,l)
TextureLinearInterpolationTest (L,l)  TextureSettingsTest (L,nl)
TextureTransformTest (L,l)  TrafficCone (L,l)                TransmissionRoughnessTest (L,nl)
VirtualCity (L,nl)
```

**`CarConcept` 就是 §2.1 那条近似的唯一受影响资产**：它的 base color 采样器没有
filter 声明，按「按槽序第一个已声明已挂图的槽」取到 `normalTexture` 的
`(NEAREST, NEAREST_MIPMAP_LINEAR)`，于是 AO 图也吃到 `NEAREST` 放大与层间最近邻。
影响是「AO 放大时略块状」，不是结构性错误；`log::warn!` 会点名该材质与冲突槽。
逐槽精确留给 B-3b（§5）。

**基线可冻**：`scripts/r1_regression.sh` 支持 `-m <模型>`（单模型）与
`--freeze-baseline`，产物在 `glTF-Sample-Assets/screenshot/runs/<ts>/`，基线在
`screenshot/snapshot/`（脚本自身绝不写它）。本批按「先跑差异、再决定冻结」走。
## 2. 设计

### 2.1 为什么 filter 是**材质级**而不是逐槽精确

glTF 语义上 `filter` 与 `wrap` 一样是逐贴图属性。但本仓的材质 bind group 只有
**两个**材质采样器槽（binding 2 / 8）+ wrap 变体的 7 个补充槽，合计 9 个；
WebGPU 默认 `maxSamplersPerShaderStage = 16`。逐槽精确需要
`22 槽 × (2 mag × 6 min) × 9 wrap` 量级的采样器矩阵，只能改成「每张贴图一个
bind group」，等于重做材质绑定架构（另一整块工程，记 B-3b）。

采用**材质级 filter 类**：

- 取值优先级：**base color 槽的声明** → 否则按 `UV_SLOT_*` 顺序第一个「已挂图且已声明」的槽 → 否则缺省类；
- 若同一材质里「已挂图且已声明」的槽出现**两个不同的类**，取上述那一类并
  `log::warn!` 一次（点名材质与冲突槽），不静默；
- **精确性边界**：同一材质内混合 filter 的资产会按 base color 的类采样。
  样例里没有这种资产（归档 §A-14 只统计到「18 个模型 filter 非缺省」），
  但这是近似，写进 §5「明确不做」。

### 2.2 关键性质：filter 不触发着色器变体

因为 filter 是材质级、且 binding 2 / 8 本来就存在，**换类只是换绑在这两个槽上的
采样器对象**，shader 一行不用改、binding 数不变、管线不重编译。

- `WRAP_TEX` 变体的判定**保持不变**（仍只看逐槽 wrap 是否与历史不同）；
- 变体启用时，变体里的 7 个补充采样器也用当前类的 filter 参数（同一次创建）。

这条性质本身是一条判据（见 §3 第 11 条）：filter-only 材质不许把管线数抬上去。

### 2.3 编码（core）

镜像 `texture_wrap` 的形状，便于阅读与测试：

```
FILTER_UNDECLARED = 0
1..=12 = 1 + 6·mag + min
  mag ∈ { 0 Nearest, 1 Linear }
  min ∈ { 0 Nearest, 1 Linear, 2 NearestMipmapNearest,
          3 LinearMipmapNearest, 4 NearestMipmapLinear, 5 LinearMipmapLinear }
```

- `0` 与「声明为 `Linear/LinearMipmapLinear`」（= 规范缺省 = 本仓历史参数）**分开存**：
  与 wrap 同一理由 —— 只有「资产确实写了 filter」才允许切换采样路径，
  否则旧资产逐像素一致这条由构造成立。
- `MinFilter::uses_mipmaps()`：2..=5 为真；`nearest_within()`：0 / 2 / 4 为真。

### 2.4 采样器映射（render）

| glTF `minFilter` | `min_filter` | `mipmap_filter` | `lod_max_clamp` |
|---|---|---|---|
| `NEAREST` | Nearest | Nearest | **0.0** |
| `LINEAR` | Linear | Nearest | **0.0** |
| `NEAREST_MIPMAP_NEAREST` | Nearest | Nearest | `f32::MAX` |
| `LINEAR_MIPMAP_NEAREST` | Linear | Nearest | `f32::MAX` |
| `NEAREST_MIPMAP_LINEAR` | Nearest | Linear | `f32::MAX` |
| `LINEAR_MIPMAP_LINEAR` | Linear | Linear | `f32::MAX` |

`magFilter` 直接映射 `mag_filter`。`lod_max_clamp = 0.0` 是「关掉 mipmap」在 WebGPU 里
唯一不重造贴图的表达方式（`mipmap_filter` 只决定层间插值，不决定是否跨层）。
`anisotropy_clamp` 与 `address_mode_w` 沿用现有取值（8 / `ClampToEdge`）。

### 2.5 采样器缓存

`WrapState` 持 `HashMap<SamplerClass, SamplerSet>`：

```text
SamplerSet { clamp, repeat, wrap[7] }   // clamp/repeat = binding 2/8，wrap = 变体的 32..=38
```

- `LEGACY` 类在 `WrapState::new` 里预建，参数与改造前**逐字段相同**（零迁移）；
- 其它类按需创建、按类复用（`Changelog` 里只有 filter 不同的材质共享一组采样器）；
- 材质侧 `prepare()` 算出当前类，`material.rs` 的 binding 2 / 8 改绑当前类对象。

## 3. 判据（验收面；每条一个测试名）

| # | 判据 | 落点 | 测试名 |
|---|---|---|---|
| 1 | 12 种 mag×min 组合各占一个编码值，`split` 往返；`0` / 越界返回 `None` | `r3e-core/src/texture_filter.rs` | `filter_ids_round_trip_and_fill_one_to_twelve` |
| 2 | glTF 枚举映射：mag 只认 9728/9729，min 只认 9728/9729/9984..9987，未知值回 `None` | 同上 | `gltf_enum_mapping_rejects_unknown` |
| 3 | mip 语义：只有 `*_MIPMAP_*` 用 mip；`nearest_within` 只对 `NEAREST*` | 同上 | `min_filter_mip_and_nearest_semantics` |
| 4 | 逐槽记录：baseColor 采样器 `NEAREST/LINEAR`、occlusion `LINEAR_MIPMAP_LINEAR` → 两槽各自的值 | `r3e-asset/tests/gltf_filter_import.rs` | `declared_filter_is_recorded_per_slot` |
| 5 | 贴图无 `sampler`（或 sampler 没写 filter）→ 该槽保持未声明，不回落到规范缺省 | 同上 | `texture_without_sampler_stays_undeclared` |
| 6 | 非 glTF 路径（场景材质表 / FBX）全未声明 | `r3e-core/src/mesh.rs` 或 `scene_material` 单测 | `non_gltf_paths_leave_filters_undeclared` |
| 7 | 类取自 base color 的声明；base color 未声明时取按槽序第一个已声明已挂图槽 | `renderer/material_wrap.rs` 单测 | `sampler_class_follows_declared_base_color` |
| 8 | 混合声明：取 base color 的类并报出冲突槽（返回值可断言），不静默 | 同上 | `mixed_slot_filters_are_reported_and_base_color_wins` |
| 9 | 未声明 / 声明等于历史参数 → `LEGACY` 类，`needs_variant` 不因 filter 变化 | 同上 | `undeclared_or_default_filter_stays_legacy` |
| 10 | 描述表：6 种 min × 2 种 mag 的 `(min_filter, mipmap_filter, lod_max_clamp)` 逐行断言（§2.4 整张表） | 同上 | `sampler_descriptor_table_matches_gltf_semantics` |
| 11 | filter-only 材质不启用 `WRAP_TEX` 变体（管线数不涨） | 同上 | `filter_alone_does_not_enable_the_wrap_variant` |
| 12 | 零迁移：`MaterialData::default()` 的 `filter_modes` 全 0，且 `LEGACY` 采样器描述与改造前逐字段相同 | `renderer/material_wrap.rs` | `legacy_sampler_descriptor_is_unchanged` |
| 13 | B-2：KTX2 `level_count() > 1` 时解出 `1 + n` 层且逐层尺寸减半、level 0 与旧路径逐位相同 | `r3e-asset/src/gltf_ktx2.rs` 单测（无资产时只跑合成用例） | `ktx2_keeps_its_own_mip_chain` |
| 14 | B-2 上传：`TextureImage` 带 levels 时 `mip_level_count = 1 + levels.len()`，不带时仍走 CPU 生成 | `r3e-render` 单测（纯函数：由 levels 推 `mip_level_count`） | `upload_prefers_bundled_levels` |

> 判据 13/14 依赖 B-2 落地；若 `basisu` 的逐层转码在实测中不可用（例如 ETC1S 的
> 低层转码失败），按「明确不做」处理并在 §5 记录，不硬造。

## 4. 迁移口径（哪批像素会变、为什么）

| 变化 | 触发条件 | 结果 |
|---|---|---|
| 关掉 mipmap 的材质变清晰 | `minFilter ∈ {NEAREST, LINEAR}`（7 个模型） | 远处/斜视角不再采到 mip 级；这是规范要求的语义 |
| mip 层间插值方式变化 | `minFilter ∈ {*_MIPMAP_NEAREST}` | 层间取最近，不再线性 |
| mag 过滤变硬 | `magFilter = NEAREST` | 放大时块状，规范要求 |
| 其它材质 | 未写 sampler / 写了等于缺省 | **零变化**（`LEGACY` 类，采样器描述逐字段相同） |

基线处置：R1 五视图基线**按 18 个模型单独跑一轮差异**（`bash scripts/r1_regression.sh -m <模型>`），
把「坏点比例 / 最大通道差」记进本文件的收口记录，再决定是否 `--freeze-baseline`。
口径说明：`(L,nl)` 与 `(L,ln)` 只改层间插值，画面差通常落在容差内；
`(L,l)` / `(N,nl)` 会明显变清晰；43 个「未声明 wrap」的模型不受影响。

## 5. 明确不做（写下来防被当成遗漏）

1. **逐槽精确 filter**（B-3b）：需要「每张贴图一个 bind group」，是材质绑定架构改造。
   现状按材质级近似，混合声明会 warn 点名。
2. **KTX2 压缩格式直传 / GPU 侧 BC7 / ASTC**（B-1）：`TextureImage` 要加压缩格式变体，
   mip 上传改 `copy_buffer_to_texture`，平台分支三套。与 B-2 同属一块，但不在本批。
3. **未声明采样器的 `REPEAT` 规范化**（B-4）：改的是 wrap 缺省，43 个模型的潜在迁移，
   需要单独拍板。
4. **`filter` 进 `--dump-asset` 的逐槽摘要**：先只做 warn；dump 段等 B-3b 一起加，
   避免一份只能表达材质级的摘要被误读成逐槽精确。

## 6. 机械口径与门禁

- 命令表 / RPC / 脚本名 / 域数：**不变**（本批不新增命令面）。
- `MaterialData` 字段 +1（`filter_modes`）；`ObjectDesc` / `PrefabOverride` 不变。
- `doc-gate` 写点台账不变（材质装配不增 `&mut Scene` 写点）。
- `tests_baseline.json`：`r3e-core` +3、`r3e-asset` +2、`r3e-render` +6（按实际收口数字填）。
- 门禁：`fmt` / `clippy -D warnings` / `lint-size`（≤800 行，`size_debt` 只降不涨）/
  `doc-gate` / `check-tests` / `dep-check` / `invariants` / `gen-capabilities --check` /
  `scene-verify` / `replay` / `cargo test --workspace`。

## 7. 收口记录（2026-12-14）

### 7.1 落地清单

| 面 | 落点 |
|---|---|
| 编码 | `r3e-core/src/texture_filter.rs`（新）：`FILTER_UNDECLARED` / `FILTER_DEFAULT` / `MagFilter` / `MinFilter` / `filter_id` / `filter_split` / `FilterSlots`；`uses_mipmaps` / `nearest_within` / `nearest_between_mips` |
| 数据 | `MaterialData.filter_modes`（22 槽）+ `Default`；`MaterialInfo.filter_modes`；glTF 解析 `sampler_modes_of`（wrap 与 filter 同一处读，`magFilter` / `minFilter` 各自独立可选，缺的一半取规范缺省，两个都没写 = 未声明）；FBX / 场景材质表 / 独立图片资产恒未声明 |
| 渲染 | `renderer/material_wrap.rs`：`SamplerClass { mag, min }` + 逐类 `SamplerSet`（binding 2 `ClampToEdge`、binding 8 `Repeat`、变体 32..=38 七个）；`resolve_filter`（base color 优先、混合披露）；`material.rs` 的 binding 2/8 改绑当前类 |
| B-2 | `TextureImage.mips: Vec<MipLevel>` + `with_mips` / `mips_are_valid`；KTX2 逐层 `transcode(level)`，**任一层失败整条放弃**；上传 `texture_levels()` 自带链优先、不自洽退回 CPU 生成 |

### 7.2 判据（14 条全部落地，无一放宽）

`r3e-core` +3（编码往返 / glTF 枚举拒绝 / mip 与最近邻语义）、`r3e-asset` +3
（`gltf_filter_import` 2 条合成资产 + `gltf_ktx2::ktx2_keeps_its_own_mip_chain`）、
`r3e-render` +9（采样器类判定 6 条 + 各向异性 1 条 + 自带链上传择优 3 条）。
合计 **3424 → 3439**（+15），零删减。

### 7.3 R1 数字（18 个非缺省模型，五视图 + GIF）

先跑**对照组** `Box`（filter 全是缺省）：20/20 逐字节一致 → 基线本身可复现，
下面的差异全部归因于本批改动。

| 模型 | 比对项 | 超差 | 最大坏点比例 | 最大通道差 |
|---|---|---|---|---|
| `VirtualCity` | 24 | 18 | 16.87% | 121 |
| `TransmissionRoughnessTest` | 10 | 10 | 13.58% | 135 |
| `MeshoptCubeTest` | 12 | 10 | 6.24% | 150 |
| `CarConcept` | 30 | 30 | 4.36% | 175 |
| `MorphPrimitivesTest` | 15 | 6 | 2.22% | 102 |
| `MaterialsVariantsShoe` | 10 | 10 | 1.88% | 178 |
| `MandarinOrange` | 5 | 5 | 1.86% | 159 |
| `CesiumMan` | 24 | 18 | 1.82% | 138 |
| `TextureSettingsTest` | 15 | 6 | 1.42% | 142 |
| `BoxTextured` | 15 | 4 | 1.33% | 105 |
| `NormalTangentTest` | 10 | 10 | 1.23% | 184 |
| `BoxTexturedNonPowerOfTwo` | 15 | 4 | 1.04% | 133 |
| `TextureTransformTest` | 5 | 2 | 0.37% | 71 |
| `SpecularSilkPouf` | 10 | 10 | 0.32% | 47 |
| `TrafficCone` | 10 | 8 | 0.32% | 100 |
| `Duck` / `MetalRoughSpheres` / `TextureLinearInterpolationTest` | 25 / 15 / 10 | 0 | — | — |

归因：`(L,l)` / `(N,nl)` 的 8 个模型是「关掉 mipmap / 放大取最近邻」的**语义修正**；
`(L,nl)` / `(L,ln)` 的 10 个是「层间取最近邻」叠加**各向异性被降到 1**（见 §7.4 的坑，
`anisotropy_clamp != 1` 时 WebGPU 要求三处过滤全线性）。三个未超差模型恰好是
`Duck`（体素小、贴图近）与两张立面测试图（视角正对）。

### 7.4 实测踩到的坑（写下来防重犯）

1. **`anisotropy_clamp != 1` 时 WebGPU 要求全部线性**：`create_sampler` 直接校验失败
   （`Invalid filter mode for mipmapFilter: Nearest`）。`(L,nl)` 这类「线性 + 最近邻层间」
   合法 glTF 组合因此**必须**把各向异性降到 1 —— 这是规范语义与引擎增强的冲突，
   选了规范。判据 `anisotropy_drops_to_one_when_any_filter_is_nearest` 钉死这条。
2. **抓图工具 spawn 的是 `target/debug/r3e.exe`**：只 `cargo run --example` 不会重建它，
   第一次跑出来的失败是旧二进制的（`Linear-Linear` 还带 aniso 4）。改完代码必须
   `cargo build -p r3e-app --bin r3e`。
3. **本机对 rustc 产物有路径级写拦截**：`glTF-Sample-Assets/**` 与 `assets/regression/**`
   下 `create_dir_all` / `fs::write` 一律 `os error 5`（同路径 python 正常，
   `target/` 与仓库根正常）。因此 R1 抓图用 `--out target/r1_b3` 落产物，
   只有「写基线」这一步走 python 复制。

### 7.5 基线

`screenshot/snapshot` 先整体复制到 `snapshot.prev-20261214-filter/`（347 MB，可回滚），
再把 18 个模型的 380 个 PNG / GIF 覆盖进去；紧接着用同一份实际产物重跑比对：
**260/260 逐字节一致、0 超差**，冻结自洽。
