# PBR 材质系统：导入到渲染全链路梳理

> 整理日期：2026-12-07　｜　范围：`E:/re`（r3e 引擎）
> 配套文档：`PBR材质系统缺口与修复方案.md`（缺口 G1–G7、开发交付表、排期与验收）
> 本文视角：**自底向上**——以 shader 的 GPU 契约为基准，反查每一层如何填值、哪些通道真正影响画面。
> 文中路径均相对 `E:/re`，行号对应整理当日代码；改动后以代码为准。

---

## 1. 分层总览

材质的完整生命周期分六层。上游负责"把源格式翻译成统一结构"，下游负责"把统一结构落到固定 GPU 契约"：

| 层 | 模块 | 核心产物 | 职责 |
|---|---|---|---|
| ① 源 | 资产 / 场景 / 脚本 | `*.glb`、`*.fbx`、`*.air.bin`、`*.json`、`*.rhai` | 三种文件语义不同：RON 是粒子侧资产，JSON 是场景，Rhai 是运行时脚本 |
| ② 导入 | `r3e-asset` | `AssetEntry` / `MaterialInfo` | `TextureSlot` 槽位分类，写贴图下标与 `roughness_is_packed` |
| ③ 统一 | `r3e-core` | `MaterialData` / `SurfaceMaterial` / `SceneMaterialDecl` | 渲染层唯一认识的结构，格式差异在此消失 |
| ④ 选择 | `r3e-render` | `MaterialKey` | 决定本次绘制用哪份材质（资产 / 内联 / 场景表），处理覆盖优先级 |
| ⑤ 打包 | `r3e-render` | `MaterialUniform` 96B + bind group 9 槽 | 贴图按色彩空间上传，开关位与标志位写进 uniform |
| ⑥ 着色 | `shader.wgsl` | 最终像素 | 逐通道采样 → Cook-Torrance → IBL/自发光/雾 → 输出 |

关键设计：**格式差异止于第③层**。glTF / FBX / AIR / 场景 JSON 全部收敛到同一份 `MaterialData`，渲染层没有任何格式分支（`air_import.rs:24-27` 注释明确此约束）。

---

## 2. 底层 API 基准

### 2.1 `@group(1)` 绑定槽（9 个，全 FRAGMENT 可见）

定义位置：`shader.wgsl:59-95`，布局实现：`renderer/material.rs:43-136`。

| 槽 | 名称 | 格式 / 色彩空间 | 用途 |
|---|---|---|---|
| b0 | `u_material` | uniform 96B | 材质标量与开关 |
| b1 | `t_base_color` | sRGB 颜色图 | 底色贴图 |
| b2 | `s_base_color` | ClampToEdge 采样器 | 存量画面的 UV 采样 |
| b3 | `t_normal_map` | `Rgba8Unorm` 线性 | 切线空间法线 |
| b4 | `t_roughness_map` | `Rgba8Unorm` 线性 | 粗糙度 **兼金属度**（合并图） |
| b5 | `t_occlusion_map` | `Rgba8Unorm` 线性 | AO |
| b6 | `t_env_cube` | `Rgba16Float` HDR cube | IBL 镜面探针 |
| b7 | `t_emissive_map` | sRGB 颜色图 | 自发光颜色（乘性） |
| b8 | `s_uv` | Repeat 采样器 | uv 平铺专用 |

**metallic 没有独立绑定槽**——它复用 b4 的 B 通道，这是 G1 修复的硬约束（不新增 bind group 槽位）。

兜底策略（`material.rs:161-164, 254-286`）：未挂图时分别绑白图 / 中性法线 `(0.5,0.5,1)` / 1×1 黑 cube，保证 bind group 永远填满；开关为 0 时 shader 根本不采样，画面与纯标量路径逐像素一致。`resolve_pbr_map()` 的关键口径：**开关只认"真的绑上了图"的贴图**——贴图超限或像素不全导致上传失败时开关必须置 0，否则会悄悄采到中性图而改变材质行为。

### 2.2 `Material uniform`（96 字节 = 6 × vec4）

CPU 定义：`pbr.rs:33-50`；WGSL 镜像：`shader.wgsl:43-60`。`pbr_maps_contract.rs` 与 `pbr.rs` 的测试锁定 `uv_scale` 偏移 64、`alpha` 偏移 80、总长 96。

| 偏移 | vec4 | 分量语义 |
|---|---|---|
| 0 | `base_color` | r/g/b = 线性染色因子；a = **输出 alpha** |
| 16 | `params` | x = metallic；y = roughness；z = 有底色图(0/1)；**w = normal A 视差强度（0=关闭，值本身即开关）** |
| 32 | `emissive` | r/g/b = 线性 HDR 自发光；**a = emissive A 遮罩开关（0/1，缺省 0）** |
| 48 | `params2` | x = 有法线图；y = 有粗糙图；z = 有 AO 图；w = 有自发光图 |
| 64 | `uv_scale` | x/y = uv 平铺倍率；**z = AO 合并标志**；w = 合并图 metallic 标志（G1） |
| 80 | `alpha` | **x = alphaTest 阈值（0=关闭，值本身即开关，上限 1）**；y/z/w 保留 |

有效位合计 21 个分量（原 80B/20 分量占满后，alphaTest 扩展出第六个 vec4）。`emissive.a` = emissive A 遮罩、`uv_scale.z` = AO 合并、`uv_scale.w` = 合并图 metallic、`params.w` = 视差强度、`alpha.x` = alpha 裁剪阈值。另有 `group(0)` 相机 uniform 提供光照 / IBL 参数 / 雾，不属于材质字段。

---

## 3. 哪些通道的哪些数值真正影响画面

采样代码：`shader.wgsl:995-1114`。

| 贴图 | shader 读取 | **有效通道** | 无效部分 | 数值去向 |
|---|---|---|---|---|
| base color (b1) | `.rgb` + 条件性 `.a` | **RGB；alphaTest 开启时 A 有效** | 阈值 0 时贴图 A 被丢弃 | `albedo = 顶点色 × uniform.base_color.rgb × 贴图.rgb`；`alphaCutoff>0` 时 `surface_alpha = 顶点色.a × 染色.a × 贴图.a`，低于阈值 discard |
| normal (b3) | `.xyz * 2 - 1` | **RGB**（法线编码） | A | 重建 TBN 切线空间法线 |
| roughness/metallic (b4) | `.g` / `.b` | **G=粗糙度、B=金属度**（B 仅 packed=1 时有效） | R、A | `roughness = factor.y × .g`；`metallic = factor.x × .b` |
| AO (b5) | `.r` | **R** | G、B、A | 只乘环境光：`ambient_term *= ao` |
| emissive map (b7) | `.rgb` | **RGB** | A | `emissive.rgb × 贴图.rgb`，乘性、只加不减 |
| env cube (b6) | 预滤波 RGB | RGB（按 roughness 选 mip 层） | — | 镜面 IBL |

### 三个必须知道的细节

1. **贴图 alpha 仅在 alphaTest 开启时有效**。缺省 `alphaCutoff=0` 时输出 alpha 仍是 `顶点色.a × 染色.a`，贴图 A 不参与；`alphaCutoff>0` 时才乘入底色贴图 A 并做 discard。alphaBlend 尚未实现，所以贴图 A 不会改变最终混合输出。
2. **独立粗糙度图也读 G，不读 R**。`texture_slot.rs:21` 注释写"独立粗糙度图取 R 通道"，但 shader 无分支地读 `.g`（`:1041`）——该处注释与实现矛盾，`mesh.rs:315` 的注释（取 G）才与 shader 一致。FBX 的 `Roughness` 槽落进来后同样按 G 解释。
3. **AO 只压环境光**，不压直接光（直接光由阴影负责），也不压自发光——避免接触处重复压暗出现脏黑边（`shader.wgsl:1100-1101`）。

### 数值语义与收敛

- `metallic` / `roughness` ∈ [0,1]，且是**乘数**而非替换值；roughness 最终夹到 `[MIN_ROUGHNESS=0.045, 1]`（`material.rs:23`）。
- `emissive` 线性 HDR、上限 16、NaN→0、负值→0（`material.rs:29,101-144`）；只加不减，不参与光照、不受阴影影响。
- `uv_scale` 必须为正且夹到 `[UV_SCALE_MIN, UV_SCALE_MAX]`；`(1,1)` 时 `uv_tiled == in.uv`，与旧画面逐像素一致。
- `alpha_cutoff` 夹到 `[0, ALPHA_CUTOFF_MAX=1]`；NaN / 负值 → 0（关闭）。glTF MASK 未给 cutoff 时按规范取 0.5；OPAQUE / BLEND 恒 0。
- 所有收敛在写入前完成（`SurfaceMaterial::sanitized()`），场景 JSON / RPC / 脚本三条路径共用， shader 侧夹取只是第二道防线。
- IBL 强度来自相机 uniform `env_zenith.w`，与材质无关。

---

## 4. 六层数据结构逐层拆解

### 4.1 源层

三种文件语义不可混：`*.glb`/`*.fbx`/`*.air.bin` 是模型资产；`*.json` 是场景（含 `materials[]` 材质表）；`*.rhai` 是运行时脚本。粒子侧的 `*.ron` 不属于引擎材质系统。

### 4.2 导入层 `r3e-asset`

统一出口 `AssetEntry`（`lib.rs:352`），材质部分 `MaterialInfo`（`lib.rs:143-163`）：

| 字段 | 类型 | 含义 |
|---|---|---|
| `index` / `name` | `u32` / `String` | 资产内材质序号 / 名称 |
| `base_color` | `[f32;4]` | 线性 base color |
| `metallic` / `roughness` | `f32` | 标量参数 |
| `textures` | `Vec<TextureInfo>` | 该材质的贴图元数据 |
| `base_color_texture` | `Option<u32>` | 底色图在扁平表中的下标 |
| `normal_texture` | `Option<u32>` | 法线图下标（线性） |
| `roughness_texture` | `Option<u32>` | 粗糙度图下标；合并图也落这里 |
| `roughness_is_packed` | `bool` | 粗糙度图是否合并图（G=粗糙、B=金属） |
| `occlusion_texture` | `Option<u32>` | AO 图下标（线性，取 R） |
| `ao_is_packed: bool` | AO 是否与粗糙度图同图（透传到 `uv_scale.z`） |
| `alpha_cutoff: f32` | glTF `alphaMode=MASK` 的裁剪阈值；`0`=关闭（OPAQUE/BLEND/FBX/AIR 恒 0） |

三种导入器的差异只在**槽位判定方式**：

| 导入器 | 判定方式 | packed 位处理 |
|---|---|---|
| glTF（`gltf_import.rs:366-419`） | 显式槽位字段：`BaseColor`/`Normal`/`MetallicRoughness`/`Occlusion` | `MetallicRoughness` → `roughness_texture` + **`true`** |
| FBX（`lib.rs:1266-1286`） | 槽名字符串 → `classify_slot()`，按名分类 | 命中 `MetallicRoughness` 才置 `true`；`Roughness` 保持 `false` |
| AIR（`air_import.rs:1170-1175`） | 格式固定四个 `Option<u32>` 字段 | **硬编码 `false`**（AIR 规范里 roughness 是独立图） |

alphaTest 的 `alpha_cutoff` 判定与上表正交：glTF 读 `alphaMode=MASK` 与 `alphaCutoff`（缺省 0.5），FBX / AIR 恒 0。

`PbrTextureSlots`（`lib.rs:1253-1259`）是 FBX 路径的中间结构，`pick_pbr_textures()` 每个用途只取第一个命中的贴图；`bump`（高度图）刻意不当法线。`TextureInfo` 里的 `slot`/`uv_set`/`embedded`/`filename` 只用于导入统计与去重，渲染层不读。

### 4.3 统一层 `r3e-core`

渲染层唯一认识的材质结构 `MaterialData`（`mesh.rs:305-330`），与 `MaterialInfo` 近似同构，但句柄换成 `(AssetId, u32)`，并**多了 `emissive_texture`**：

| 字段 | 说明 |
|---|---|
| `name` / `base_color` / `metallic` / `roughness` | 名称与三标量 |
| `base_color_texture` / `normal_texture` | `(AssetId, u32)` 句柄 |
| `roughness_texture` + `roughness_is_packed` | 粗糙度图句柄 + 合并图标志（缺省 `false` 保证旧资产逐像素一致） |
| `occlusion_texture` / `emissive_texture` | AO / 自发光句柄 |
| `ao_is_packed: bool` | AO 是否与 roughness 同图（同图时读 ORM.R 省 b5 采样，透传到 `uv_scale.z`） |
| `emissive_alpha_mask: bool` | 自发光图 A 通道是否当遮罩（缺省 `false`，透传到 `emissive.a`） |
| `uv_scale: [f32;2]` | 平铺倍率 |
| `parallax_strength: f32` | normal 贴图 A 通道视差强度（缺省 `0`，透传到 `params.w`，值本身即开关） |
| `alpha_cutoff: f32` | alphaTest 阈值（缺省 `0`，透传到 `alpha.x`，值本身即开关；glTF MASK 由导入层置位） |

本层另定义三个模型：

- **`TextureSlot`**（`texture_slot.rs:16-31`）：6 类槽位；`is_linear_data()` 决定上传格式（法线/粗糙/合并/AO 线性，底色/自发光 sRGB）——**这是色彩空间判据的唯一来源**，导入层与渲染层共用。
- **`SurfaceMaterial`**（`material.rs:39-52`）：物件内联材质，仅 metallic / roughness / emissive 三旋钮，**无贴图槽**（G7 缺口，刻意分层）。覆盖时只改 metallic / roughness（`pbr.rs:253-263`）。
- **`SceneMaterialDecl`**（`scene_material.rs:63-83`）：场景材质表一行，name 主键 + 三旋钮 + 五贴图路径（`albedo`/`normal`/`metallicRoughness`/`occlusion`/`emissiveMap`）+ uvScale + 两个开关（`emissiveAlphaMask`/`parallaxStrength`），上限 64。`to_material_data()` 里 `roughness_is_packed = ids[2].is_some()`——**场景表第三槽恒按合并图解释**，无需新增 schema 字段；`ao_is_packed` 由 `ids[2] == ids[3]` 推导。新增声明字段（emissiveAlphaMask/parallaxStrength）需重生成 `scene.schema.json`。

### 4.4 选择层 `MaterialKey`（`uniforms.rs:28-89`）

| Key | 数据来源 | 特性 |
|---|---|---|
| `Default` | 全缺省 | 纯标量参数 |
| `Asset` | 网格资产材质 | 颜色 + 贴图 |
| `Surface` | 物件内联三旋钮 | 无贴图 |
| `AssetSurface` | 资产 + 内联覆盖 | **只覆盖 metallic/roughness**，贴图与颜色不变 |
| `Scene` | 场景材质表（由 `node.material_ref` 引用） | **完整替代**，不吃内联覆盖，自成批次 |

`Scene` 单列一类而非折进 `Surface`：场景材质能带五张贴图与 uv，折进去会让"同名不同贴图"的材质撞成同一键。`with_surface()` 对 Scene 原样返回（`uniforms.rs:54-67`），避免"键说有 A、数据却是 B"的不一致。

### 4.5 打包层 `r3e-render`

`renderer/material.rs:211-316` 把选中的 `MaterialData` 变成 GPU 资源，四步：

1. **解析来源**：Scene 用 `to_material_data()` 整份替代；否则按"资产材质 → 物件级覆盖"链合成。
2. **贴图上传**：按 `TextureColorSpace` 上传（`buffers.rs:205-208`）——颜色图 `Rgba8UnormSrgb`（采样自动线性化），数据图 `Rgba8Unorm`（原值直读）。缓存键含色彩空间，同一张图当颜色/数据各用一次不会串。
3. **生成 uniform**：`PbrMapFlags::from_material()` 生成 5 个 bool（`pbr.rs:68-75`），`metallic_packed = roughness.is_some() && roughness_is_packed`；`MaterialUniform::build_full()` 写入 96B，packed 标志塞进 `uv_scale.w`，alphaTest 阈值写进 `alpha.x`。
4. **绑定与缓存**：组装 9 槽 bind group，以 `MaterialKey` 为键缓存复用；换 HDR 探针时清空全部材质缓存重建。

### 4.6 shader 层

`fs_main` 的完整合成顺序：

1. `uv_tiled = in.uv × uv_scale.xy`（所有贴图一起变换，否则法线与底色错位）；
2. 底色 = 顶点色 × 染色 × 贴图 RGB；`alphaCutoff>0` 时同一次采样取贴图 A，算出 `surface_alpha` 并低于阈值即 discard；
3. 法线贴图经 Gram-Schmidt 正交化后重建 TBN；
4. `metallic = params.x × packed.b`（packed 时）、`roughness = params.y × packed.g`，再夹到 `[0.045,1]`；
5. AO = `occlusion_map.r`，只乘环境光；
6. Cook-Torrance 直接光：`D·G·F/(4·n·v·n·l)` + 漫反射 `(1-metallic)(1-F)·albedo/π`；
7. IBL：漫反射辐照度 + 镜面（解析天空或 `probe_specular` 按 roughness 选 mip）；
8. 自发光 `emissive.rgb × emissive_map.rgb`，只加不减；
9. L3 场景雾 / B6 雾体积按视深或位置混合；
10. 输出 `vec4(final_rgb, surface_alpha)`；阈值 0 时 `surface_alpha ≡ in.color.a × base_color.a`，逐像素回到旧路径。

CPU 侧 `r3e-core/material.rs` 有逐函数对应的参考实现（GGX / Smith / Schlick / 白炉能量测试），不依赖 wgpu，可单测。

---

## 5. 上层写入 API 与底层能力对照

### 5.1 三条入口

| 入口 | 可写字段 | 贴图 | uv | 语义 |
|---|---|---|---|---|
| 场景 JSON `materials[]` | `SceneMaterialDecl` 全字段：name + metallic/roughness/emissive + 五贴图路径 + uvScale | ✅ 五张全支持 | ✅ | 文档层声明 |
| RPC `scene.material.upsert` | `MaterialUpsert` 10 字段（`protocol/material.rs:22-43`） | ✅ 五张 | ✅ | **整行声明**，非补丁；未给字段取缺省，保住现有贴图须把 `list` 值原样回传 |
| Rhai 脚本 | 仅 `set_material(m,r)` / `set_emissive(r,g,b)` / `clear_material` / `material_of`（`basic.rs:225-267`） | ❌ | ❌ | 节点内联三旋钮 |

RPC 的键名口径在协议层与宿主层各解析一遍但必须一致：`metallicRoughness`/`emissiveMap`/`uvScale`（`editor-host/api/material.rs:81-99`），否则直写与事务两条路会解析成两行不同材质。

### 5.2 能力落差（缺口 G6）

能写满全部 uniform 分量的只有场景 JSON 和 RPC 两路。脚本侧缺少 `set_material_ref` / `material_ref_of` / `upsert_scene_material` / `material_decl` / `remove_scene_material`——即脚本能碰到的通道与底层支持的通道差了一截。详见配套缺口方案 G6。

---

## 6. 字段贯穿速查表

| 能力 | 源格式 | `MaterialData` | uniform 位 | 绑定槽 | shader 取值 |
|---|---|---|---|---|---|
| 底色图 | glTF `BaseColor` / FBX `DiffuseColor` | `base_color_texture` | `params.z` | b1 | `.rgb` |
| 染色因子 | `baseColorFactor` | `base_color` | `base_color.rgb` | b0 | × albedo |
| 输出 alpha | — | `base_color.a` | `base_color.a` | b0 | `surface_alpha`（阈值 0 时 ≡ `顶点色.a × base_color.a`） |
| alphaTest | glTF `alphaMode=MASK` / 场景 `alphaCutoff` | `alpha_cutoff` | `alpha.x` | b1（复用 A） | 阈值>0 时乘贴图 A 并 discard |
| 法线图 | `Normal` | `normal_texture` | `params2.x` | b3 | `.xyz*2-1` |
| 粗糙度 | `MR.G` / `Roughness` | `roughness_texture` | `params2.y` | b4 | `.g` |
| 金属度标量 | `metallicFactor` | `metallic` | `params.x` | b0 | × packed.b |
| 金属度贴图 | `MR.B` | `roughness_is_packed` | `uv_scale.w` | b4 | `.b` |
| AO（独立） | `Occlusion` | `occlusion_texture` | `params2.z` | b5 | `.r` |
| AO（合并） | 同 `MetallicRoughness` 图 | `ao_is_packed` | `uv_scale.z` | b4（复用） | `.r` |
| 自发光标量 | `emissiveFactor` | `SurfaceMaterial.emissive` | `emissive.rgb` | b0 | 加性 |
| 自发光图 | `emissiveMap` | `emissive_texture` | `params2.w` | b7 | `.rgb` 乘性 |
| 自发光 A 遮罩 | 场景材质 `emissiveAlphaMask` | `emissive_alpha_mask` | `emissive.a` | b7 | `.a` 乘进 emissive（开时） |
| normal A 视差 | 场景材质 `parallaxStrength` | `parallax_strength` | `params.w` | b3 | `normal.a` 作高度偏移全部采样 uv |
| uv 平铺 | — | `uv_scale` | `uv_scale.xy` | — | `uv_tiled`（视差时为 `uv_parallax`） |
| IBL 探针 | HDR 资产 | 相机侧设置 | `env_probe.x`（group0） | b6 | 按 roughness 选 mip |

---

## 7. 与缺口方案的关联

| 缺口 | 本文对应位置 | 现状 |
|---|---|---|
| G1 金属度贴图 | §2.1 绑定槽复用、§3 B 通道、§4.2 packed 位 | **已完成**（2026-12-07，截图验收） |
| G2 多 UV / transform | §3 uv 平铺、§5 上层 API | 仅全局 `uv_scale`，无 offset/rotation |
| G3 mipmap / 各向异性 | §4.5 贴图上传 | `mip_level_count: 1`，sampler 未开各向异性 |
| G4 动态反射 | §2.1 b6、§4.6 IBL | 单张静态 HDR 预滤波探针 |
| G5 编辑器 GUI | §5 RPC 入口 | 只有 RPC server，无面板 |
| G6 脚本 API | §5.2 能力落差 | 四个节点内联 API，无场景表绑定 |
| G7 内联材质贴图槽 | §4.3 `SurfaceMaterial` | 暂不修，刻意分层 |
| alphaTest（MASK） | §2.2 `alpha.x`、§4.2 导入、§6 字段表 | **已完成**（96B uniform + shader discard，无新增 bind 槽） |

---

## 8. 结论

底层 API 支持 **5 张贴图槽（底色 / 法线 / 粗糙合并 / AO / 自发光）+ 环境探针 + 21 个 uniform 分量（96B = 6 × vec4）**；实际显示中真正取值的通道是 **底色 RGB、法线 RGB、粗糙度 G、金属度 B（合并图专属）、AO 的 R、自发光 RGB**，加上按需启用的 **自发光图 A（遮罩，开时）**、**法线图 A（视差高度，开时）** 与 **底色图 A（alphaTest 阈值>0 时）**；粗糙度图的 R 通道始终无效。数据从各格式导入后收敛到 `MaterialData`，经 `MaterialKey` 选源、经 `PbrMapFlags` 打包，最终落到固定的 9 槽 + 96B uniform 契约上，上游差异在这一层全部消失。通道打包（ORM）的语义只在导入层判定一次，结果以 `roughness_is_packed` 这一位贯穿到 shader；AO 语义唯一故止步于导入，metallic 来源二义故必须带标志位到着色器。

96B 的 21 个分量当前分配：`base_color`(4) + `params`(4，w=视差) + `emissive`(4，a=遮罩) + `params2`(4，四贴图开关) + `uv_scale`(4，z=AO 合并/w=metallic 合并) + `alpha`(4，x=alpha 裁剪阈值，y/z/w 保留)。96B 来自 alphaTest 对连续阈值的需要；**bind group 仍是 9 槽**，MASK 与 OPAQUE 共用管线，只在 shader 里 `discard`。剩余 `alpha.y/z/w` 与贴图内部空闲通道（`roughness.A`、`occlusion.G/B/A`）可承载后续单标量扩展；真正的全量扩展仍需要 96B 之后的进一步方案（位打包或纹理数组/变体）。

更完整的容量与必要性评估见 `PBR材质契约容量与扩展必要性调查.md`：纹理内部通道尚未用尽，多数单标量扩展可先走通道打包；导入层缺口（glTF `emissiveTexture` 未解析）属于贯通问题，而非 GPU 契约容量问题；`alphaMode` 已随 alphaTest 补齐 MASK 分支，BLEND 仍属独立能力。
