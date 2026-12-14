# B-1 方案：KTX2 的 BC7 块直传（2026-12-14）

> 来源：`glTF剩余未接入项.md` §3 B-1，§7 建议顺序第 3 条。
> 纪律沿用：**先写判据（§3 那张表就是验收面），再改代码，再跑 R1**。
> 零迁移由**构造**保证（默认分支不新增、`texture_blocks` 默认 `None`），不靠「跑一遍看看没变」。

## 0. 一句话

KTX2 贴图不再只有「解成 RGBA8 再上传」一条路：设备支持 BC7 时，把 `basisu`
直接转出的 BC7 块交 `write_texture`，显存与上传带宽各降到 **1/4**；不支持 / 关掉开关 /
非 KTX2 资产仍走原 RGBA8 路径，逐字节不变。

## 1. 开工前的取证（含一条**前提校正**）

### 1.1 代码现状（HEAD = `69dd1587`）

| 面 | 现状 | 位置 |
|---|---|---|
| KTX2 解码 | `basisu` 转 `Rgba32`，level 0 + 自带 mip 链（B-2） | `r3e-asset/src/gltf_ktx2.rs:33` |
| 贴图上载 | 只有 RGBA8：`Rgba8UnormSrgb` / `Rgba8Unorm`，逐级 `write_texture` | `r3e-render/src/renderer/buffers.rs:182` |
| 设备特性 | 只申请时间戳 + 线框/点模式四项，**没有 `TEXTURE_COMPRESSION_BC`** | `r3e-render/src/gpu_caps.rs::wanted_features` |
| 资产侧 | `TextureInfo.image: Option<Arc<TextureImage>>`，解码后的字节不再保留 | `r3e-asset/src/asset_types.rs:28` |
| 通道 | `MeshProvider` 只有 `texture()`（返回 RGBA8） | `r3e-core/src/mesh.rs::MeshProvider` |

### 1.2 前提校正：**「省一次解码」是错的，BC7 转码比 RGBA32 更贵**

归档 §3 B-1 写「CPU 每张一次全解码，UASTC 本身是 BC7 兼容块，直传可以省掉整段转码」。
实测（本机，60 个 `.ktx2` = 4 个 `glTF-KTX-BasisU` 变体的全部贴图，debug 构建）：

| 指标 | RGBA32 全链 | BC7 全链 | 结论 |
|---|---|---|---|
| 转码输出字节 | 540.60 MB | **135.15 MB** | **−75.0%**（显存与上传带宽的真实收益） |
| 转码耗时（整条 mip 链） | 1.10 s | 1.48 s | **+35%**，BC7 更贵 |

原因：`basisu` 的 UASTC→BC7 不是「128 bit 块搬运」，而是
`unpack_to_block` → `build_bc7_results` → `encode_bc7_block` 的**逐块重编码**
（`uastc/bc7.rs::transcode_uastc_to_bc7`）；ETC1S→BC7 要额外做模式 5 端点重建。
所以 B-1 的收益口径必须改写：

- ✅ **省显存 / 省上传带宽 / 省 PCIe 与 `write_texture` 时间**（1/4）；
- ❌ **不省 CPU**，反而贵约 35%（一次性，发生在首帧首次绑定）；
- ❌ **也不省 RAM**：本批仍在导入时解一份 RGBA8（回退路径要用），
  省 RAM 需要把 `image` 改成惰性解码 —— 记 B-1b（§5）。

`60/60` 文件全部 `supports(Bc7Rgba) = true`，逐层字节严格等于
`ceil(w/4) × ceil(h/4) × 16`（探针见 §7.1），没有一个源格式掉队。

### 1.3 迁移面实测

`glTF-Sample-Assets` 里带 KTX2 的**变体**共 6 个：

| 模型 | 变体 | KTX2 形态 |
|---|---|---|
| `AnisotropyBarnLamp` | `glTF-KTX-BasisU` | 外部 `.ktx2` |
| `ChronographWatch` | `glTF-KTX-BasisU` | 外部 `.ktx2` |
| `FlightHelmet` | `glTF-KTX-BasisU` | 外部 `.ktx2` |
| `StainedGlassLamp` | `glTF-KTX-BasisU` | 外部 `.ktx2` |
| `ABeautifulGame` | `glTF-Binary-KTX-ETC1S-Draco` | 内嵌 GLB bufferView |
| `CarConcept` | `glTF-KTX-BasisU-Draco` | 内嵌 bufferView |

其余 339 个变体一张 KTX2 都没有 → **R1 只有这 6 个变体会变**，且只在开开关时变。

## 2. 设计

### 2.1 数据形状（core）

镜像 `texture_filter` / `texture_wrap` 的做法：新开一个纯逻辑模块，不往 `mesh.rs` 里塞。

```
crates/r3e-core/src/texture_blocks.rs
  BLOCK_EDGE = 4        BLOCK_BYTES = 16
  enum BlockFormat { Bc7Rgba }            // 只有一个变体：ASTC/ETC2 见 §5
  BlockFormat::{ block_edge, block_bytes, blocks_across(size), row_bytes(width), level_bytes(w,h) }
  struct BlockLevel { width, height, blocks: Vec<u8> }
  struct BlockImage { width, height, format, blocks: Vec<u8>, mips: Vec<BlockLevel> }
  BlockImage::{ new, with_mips, is_valid, mips_are_valid, level_count }
```

`TextureImage` / `MipLevel` 顺手从 `mesh.rs`（791 行，逼近 800 上限）搬到
`texture_image.rs`，`mesh.rs` 里 `pub use` 保持所有现有路径不变 —— 否则加一个
trait 方法就会顶破 `lint-size`。

### 2.2 通道（core trait）

```rust
fn texture_blocks(&self, _asset: AssetId, _index: u32, _format: BlockFormat) -> Option<BlockImage> {
    None          // 默认实现 = 不支持直传
}
```

默认 `None` → FBX / AIR / 程序化 / UI / splat / 测试替身**一行不用改**（构造性零迁移）。

### 2.3 资产侧（asset）

- `TextureInfo` 加 `ktx2: Option<Arc<[u8]>>`：glTF 贴图分流到 KTX2 时**保留容器字节**
  （外部文件读到的 `Vec<u8>` / 内嵌 bufferView 的切片拷贝），其余路径恒 `None`。
  代价是 60 张合计 45 MB 的常驻（源字节比 RGBA8 小一个量级）。
- `gltf_ktx2::block_image(bytes, format) -> Result<BlockImage, String>`：
  逐层 `transcode(level, Bc7Rgba)`；**任一层失败整条放弃**（与 B-2 同口径，半截链更糟）。
  层尺寸从 `image_level_info` 取，字节数按 `level_bytes` 硬校验。
- `impl MeshProvider for AssetLibrary::texture_blocks` → 有 `ktx2` 就转码，否则 `None`。

### 2.4 渲染侧（render）

新模块 `renderer/compressed.rs`（`material.rs` 已 769 行，不再增长）：

| 函数 | 职责 |
|---|---|
| `supports_with(features, format)` | **纯函数**：`TEXTURE_COMPRESSION_BC` 是否在设备特性里 |
| `override_enabled(Option<&str>)` | **纯函数**：`R3E_KTX2_BC7=0/rgba8` 关，缺省/其它开 |
| `choose_transport(features, override, has_blocks)` | **纯函数**：三者同时成立才走块路径 |
| `gpu_format(format, space)` | Srgb → `Bc7RgbaUnormSrgb`，Linear/Normal → `Bc7RgbaUnorm` |
| `upload_blocks(device, queue, image, max_dim, space)` | 建纹理 + 逐级 `write_texture` |
| `texture_view(...)` | 块路径优先，任何一环不满足就退回 `upload_texture`（RGBA8） |

- `bytes_per_row = blocks_across(width) × 16`（**稠密行**，无需 256 对齐：
  `wgpu-core` 的 `validate_linear_texture_data` 只在 buffer→texture 的 `copy_buffer_to_texture`
  路径上要求 256，`Queue::write_texture` 只要求 ≥ 稠密行字节）；
- `mip_level_count = 1 + mips.len()`（块链由 B-2 那套「自带链优先」逻辑提供，
  KTX2 没有自带链时退回 CPU 生成 —— 但**块图不能 CPU 生成**，
  所以自带链缺失时整条块路径放弃，交回 RGBA8 路径，不硬造）；
- 尺寸闸与 RGBA8 同一口径（`max_texture_dim`），超限记 `warn` 并回退。

### 2.5 能力协商（gpu_caps）

`wanted_features()` 增加 `TEXTURE_COMPRESSION_BC`，`PROBED_FEATURES` 加一行
`("texture-compression-bc", …)`（日志里能直接看到拿没拿到）。
协商仍是「先取交集再申请」，缺了只记 `missing`，**绝不因此起不来**。

### 2.6 开关

`R3E_KTX2_BC7`（缺省开）：`0` / `rgba8` 关。存在理由有两个，都不是「留后门」：

1. **可回滚**：块路径是 lossy（BC7 有损），一旦某台机器/某个资产出现块解码异常，
   一行环境变量就能回到逐字节一致的旧路径，不用回退整批提交；
2. **R1 判据要用它做对照**：关掉时 6 个 KTX2 变体必须与冻结基线**逐字节一致**，
   这条证明「改的是新路，旧路没被动过」。

## 3. 判据（验收面；每条一个测试名）

| # | 判据 | 落点 | 测试名 |
|---|---|---|---|
| 1 | 块网格向上取整：1/3/4/5/127/128/1024/2048 → `blocks_across`、`row_bytes`、`level_bytes` 三者自洽 | `r3e-core/src/texture_blocks.rs` | `block_grid_rounds_up_and_rows_follow_it` |
| 2 | 块数据自洽闸：字节不足 / 层尺寸反弹都判 false | 同上 | `block_image_rejects_short_or_rebound_data` |
| 3 | 层数含 level 0：`level_count = 1 + mips.len()` | 同上 | `block_level_count_includes_the_base` |
| 4 | 60 个样例：逐层字节 = `ceil(w/4)·ceil(h/4)·16`、层尺寸逐层不涨、level 0 = `base_dimensions` | `r3e-asset/src/gltf_ktx2.rs` | `ktx2_bc7_blocks_cover_every_level` |
| 5 | 同一文件两条路径（BC7 / RGBA8）的层数与逐层尺寸**逐项一致**（否则 mip 链会错位） | 同上 | `ktx2_bc7_levels_match_the_rgba8_path` |
| 6 | 非 KTX2 字节 → `Err`（不做猜测解码） | 同上 | `block_image_rejects_non_ktx2_bytes` |
| 7 | 导入后 KTX2 贴图保留容器字节，PNG 贴图恒 `None` | `r3e-asset/tests/gltf_ktx2_blocks_import.rs` | `ktx2_textures_keep_their_container` |
| 8 | `texture_blocks` 走默认实现时返回 `None`（FBX / AIR / 无块资产零影响） | 同上 | `providers_without_ktx2_return_no_blocks` |
| 9 | `choose_transport`：特性 × 开关 × 有无块 四组组合，只有三者同时成立才走块路径 | `r3e-render/src/renderer/compressed.rs` | `transport_needs_feature_switch_and_blocks` |
| 10 | `supports_with`：空特性集 → false，含 `TEXTURE_COMPRESSION_BC` → true | 同上 | `bc7_needs_the_compression_feature` |
| 11 | 颜色域映射：Srgb → `Bc7RgbaUnormSrgb`，Linear/Normal → `Bc7RgbaUnorm` | 同上 | `block_format_follows_color_space` |
| 12 | 上传参数：`mip_level_count = 1 + mips`、`bytes_per_row = blocks_across·16`（逐层） | 同上 | `upload_layout_follows_the_block_chain` |
| 13 | 超设备上限 / 非块边整数倍（且 ≥ 一块）→ 不建纹理（与 RGBA8 同一道闸，纯函数判定） | 同上 | `oversized_or_unaligned_block_image_is_rejected` |
| 14 | 开关语义：`None`/`"1"`/`"bc7"` 开，`"0"`/`"rgba8"`/`"off"` 关，大小写与空白无关 | 同上 | `switch_parsing_defaults_to_on` |
| 15 | 能力协商：`wanted_features` 含该位、`PROBED_FEATURES` 有它、`describe_features` 输出 `texture-compression-bc` | `r3e-render/src/gpu_caps.rs` | `wanted_features_ask_for_texture_compression_bc` |
| 16 | **`LayeredProvider` 必须把 `texture_blocks` 转发给 primary**（默认实现恒 `None`，忘了转发编译不报、运行静默失效——这是 R1 期实测踩到的真缺陷，补判据钉住） | `r3e-render/src/renderer/mesh_cache.rs` | `layered_provider_forwards_texture_blocks` |
| 17 | 块链止于「≥4×4 的最后一层」：`write_texture` 不接受比一个块还窄的层，2×2/1×1 层必须被截掉，被截层一律 `<4`（判据 5 同一条断言的正向面） | `r3e-asset/src/gltf_ktx2.rs` | `ktx2_bc7_blocks_cover_every_level` / `ktx2_bc7_levels_match_the_rgba8_path` |

> 判据 4/5 需要样例在机（`glTF-Sample-Assets/**`），缺样例时按既有约定 `eprintln!` 跳过。
> **没有 CPU 侧 BC7 解码器可用**（`basisu` 只公开编码器，`unpack_bc7` 是私有 `fn`），
> 所以「块内容解对了」这条不可能在单测里证，落在 R1 端到端对账（§4）；
> 不自己写 BC7 解码器来「造」这条判据。

## 4. 迁移口径（哪批像素会变、为什么）

| 变化 | 触发条件 | 结果 |
|---|---|---|
| KTX2 贴图颜色轻微量化 | 开关开 + 设备支持 BC7（6 个变体） | BC7 有损：块内端点/索引量化，逐通道差通常在个位数 |
| 其余 339 个变体 | 与 KTX2 无关 | **零变化** |
| 6 个 KTX2 变体（开关关） | `R3E_KTX2_BC7=0` | **逐字节一致**（旧路径没被动过） |

R1 用两轮：
1. `R3E_KTX2_BC7=0 bash scripts/r1_regression.sh -m <模型>` × 6 → 必须 0 超差（对照）；
2. 缺省开关再跑同样 6 个 → 记录逐视图坏点比例与最大通道差，作为「BC7 直传的画面代价」；
   容差仍是 `max ≤ 2 / 坏点 ≤ 0.1%`，**不因为「有损是应该的」就放宽口径**，
   超差项逐条写进 §7 收口记录，由用户决定是否冻结基线。

## 5. 明确不做（写下来防被当成遗漏）

1. **ASTC / ETC2 直传**：本机没有 ASTC 设备（`TEXTURE_COMPRESSION_ASTC` 拿不到），
   接上去就是**无法验收**的分支 —— 编进来的代码不等于能跑的代码。
   形状已经通用（4×4 / 16 字节 / `BlockFormat` 一个变体），接的时候只加一条
   `TargetFormat` 映射 + 一次能力协商，不动上传逻辑。
2. **`copy_buffer_to_texture` 逐级 + 256 对齐打包**：`Queue::write_texture` 已经能直接吃
   稠密块行，多一次 staging 拷贝只有反作用（这条是归档方案里的过度设计）。
3. **惰性 RGBA8（省 RAM）**：把 `TextureInfo.image` 改成「按需解码」能再省 540 MB RAM，
   但会动 `--dump-asset`、spec-gloss 合并、若干断言 `image.is_some()` 的测试 —— 独立一批，记 B-1b。
4. **BC7 编码器 / 回写**：只做「KTX2 → BC7」的转码出口，不做任意图片 → BC7 的离线编码
   （那是资产管线的事，与运行时无关）。
5. **`--dump-asset` 增加块格式字段**：与 B-3 同口径，摘要等 B-3b 的逐槽口径一起加，
   避免出现「只能表达材质级近似」的字段被误读。

## 6. 机械口径与门禁

- 命令表 / RPC / 脚本名 / 域数：**不变**（本批不新增命令面）。
- `TextureInfo` 字段 +1（`ktx2`）；`MaterialData` / `ObjectDesc` / `PrefabOverride` 不变；AIR 不变。
- `tests_baseline.json`：`r3e-core` +3、`r3e-asset` +5、`r3e-render` +7（按实际收口数字填）。
- 门禁：`fmt` / `clippy -D warnings` / `lint-size`（≤800，`size_debt` 只降不涨）/
  `doc-gate` / `check-tests` / `dep-check` / `invariants` / `scene-verify` /
  `gen-capabilities --check` / `cargo test --workspace`。

## 7. 收口记录（2026-12-14）

### 7.1 探针（开工前，60 个 `.ktx2`）

`supports(Bc7Rgba)=true` 60/60；逐层字节 = `ceil(w/4)·ceil(h/4)·16` 60/60；
BC7 合计 135.15 MB / RGBA8 合计 540.60 MB（−75.0%）；整链转码 1.48 s / 1.10 s（+35%）。

### 7.2 落地清单

**core（3 个文件）**

| 文件 | 内容 |
|---|---|
| `texture_image.rs`（新，113 行） | `TextureImage` / `MipLevel` 从 `mesh.rs` 搬出（791→740），`pub use` 保持路径不变；3 条守卫测试 |
| `texture_blocks.rs`（新，258 行） | `BlockFormat::Bc7Rgba` / `BlockLevel` / `BlockImage`；`blocks_across = size.div_ceil(edge)`、`row_bytes`、`level_bytes`；3 条判据 |
| `mesh.rs` | `MeshProvider::texture_blocks` 默认 `None`（构造性零迁移：FBX / AIR / 程序化 / 测试替身一行不改） |

**asset（6 改 3 新）**

| 文件 | 内容 |
|---|---|
| `gltf_ktx2.rs` | `block_image(bytes, format)`：level 0 < 一块 → `Err`；逐层字节硬校验 = `level_bytes`；`block_levels` 链到 ≥4×4 的最后一层为止（比一块小的层**截掉**，块链是 RGBA8 链的前缀）；任一层失败整条放弃交回 RGBA8。+ `block_chain_tests` 3 条 |
| `asset_types.rs` | `TextureInfo.ktx2: Option<Arc<[u8]>>`（仅 glTF-KTX2 分流保留容器字节） |
| `gltf_material.rs` | `DecodedImage { image, ktx2 }`；`register_texture` 写入容器 |
| `fbx_extract / gltf_spec_gloss / texture_import / air_import` | 其余 `TextureInfo` 构造点补 `ktx2: None` |
| `mesh_provider.rs`（新，106 行） | `impl MeshProvider for AssetLibrary` 从 `lib.rs` 整块搬出（800→721）；`texture_blocks`：有容器就转码，失败 `debug` 日志 + 回 `None` |
| `air_textures.rs`（新，84 行） | `convert_textures` / `resolve_relative` 从 `air_import.rs` 拆出（1234→1166，`size_debt` 同步下调） |
| `tests/gltf_ktx2_blocks_import.rs`（新，169 行） | 容器保留 / PNG 无容器 / 无块回退，3 条 |

**render（3 改 1 新）**

| 文件 | 内容 |
|---|---|
| `renderer/compressed.rs`（新，341 行） | `choose_transport`（特性 × 开关 × 有无块，三条件）`gpu_format`（Srgb→`Bc7RgbaUnormSrgb`）`uploadable`（`size%edge==0 \|\| size<edge`）`upload_blocks`（稠密块行逐级 `write_texture`，无需 256 对齐）`material_texture_view`（块路径失败逐级回退 RGBA8）；6 条单测 |
| `renderer/material.rs` | `texture_view`：缓存 → 块路径 → `self.textures`（RGBA8） |
| `renderer/mesh_cache.rs` | `LayeredProvider::texture_blocks` 转发（primary 优先、空才 fallback）+ 判据 1 条 |
| `gpu_caps.rs` | `PROBED_FEATURES` + `wanted_features()` 申请 `TEXTURE_COMPRESSION_BC`；判据 1 条 |

**台账**：`tests_baseline.json` core 776→782 / asset 73→79 / render 335→342 / 合计 2618→2637；`size_debt.json` `air_import.rs` 1234→1166。

### 7.3 判据

§3 的 15 条全部落地并通过；施工中补钉 2 条（判据 16 / 17 已回填 §3 表）：
**17 条判据全绿**。另外全量 `cargo test --workspace` = **3460 passed / 0 failed**，
`check-tests`（合计 2653→3460）、`fmt`、`clippy -D warnings`、`lint-size`（777 个
`.rs`，14 项白名单全部未上涨）、`doc-gate`、`dep-check`（违规 0）、`invariants`
（48/48/48 三源一致）、`scene-verify`（7 夹具）、`gen-capabilities --check` 全部 ok。

### 7.4 R1 数字

抓图面：6 个 KTX2 变体 × 3 视图 × 多帧 = 105 张 PNG（`target/r1_b1_on` / `target/r1_b1_off`）。

| 对照 | 逐字节 | 容差内 | 超差 | 说明 |
|---|---|---|---|---|
| **on vs off**（隔离本批） | 75 | 15 | **15** | 最大坏点 1.5039%（`ABeautifulGame …-Draco__top`，max 25）；`CarConcept` 仅 0.14% |
| off vs 冻结基线 | 85 | 0 | 20 | 与开工前 HEAD（`69dd1587`）数字逐项一致 → **关开关 = 逐字节回滚** |
| on vs 冻结基线 | 75 | 8 | 22 | |

- 确定性对照：`R3E_KTX2_BC7=0` 连跑两次 `CarConcept` → **30/30 逐字节一致**（差异非噪声）；
- 差异图（品红）集中在棋盘边缘、灯泡 / 玻璃等压缩敏感区，`StainedGlassLamp` front 两图肉眼几乎无差别；
- GPU 端到端：`贴图已上传 GPU（BC7 直传）: asset bd383d8b tex 0 — 1024x1024，9 层，1.0 MB`（同图 RGBA8 约 4 MB）；
- 单图细对照（`target/bc7_cmp/{on,off}`，640×360）：坏点 1.54% / max 155 / 平均 0.998。

**注意**：off vs 冻结基线的 20 项超差是**既有漂移**（B-1 开工前就超差、数字与 HEAD 一致），
不是本批引入；15 张 on-vs-off 超差（最大 1.5%）才是 BC7 直传的真实画面代价。
是否冻结新基线由用户拍板。

### 7.5 明确记录

1. **两次施工踩坑（都已钉进判据）**：
   - `LayeredProvider` 忘转发 `texture_blocks` —— 默认实现恒 `None`，编译无警告、
     运行静默失效，R1 首轮因此跑出无效数据（已作废重跑）→ 判据 16；
   - `Queue::write_texture` 拒绝比一个块还窄的层（`UnalignedCopyWidth`）——
     块链必须是 RGBA8 链的**前缀**，2×2 / 1×1 层截掉，不做伪造补边 → 判据 17。
2. **前提校正**（§1.2）：BC7 直传不省 CPU（+35%）、不省 RAM（仍解一份 RGBA8 供回退），
   只省显存与上传带宽（−75%）。归档 §3 的「省一次解码」口径已改写。
3. **开关**：`R3E_KTX2_BC7` 缺省开；`=0/rgba8` 关 → 逐字节回到旧路径（R1 已证）。
   不是留后门：既是回滚开关，也是 R1 的对照手段。
4. **未动项**（§5）：ASTC / ETC2 直传、`copy_buffer_to_texture`、惰性 RGBA8（记 B-1b）、
   BC7 编码器、`--dump-asset` 块字段（等 B-3b 逐槽口径）。
5. **待用户拍板**：是否冻结新基线（15 张 on-vs-off 超差，最大 1.5%）；是否提交本批。
