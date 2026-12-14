# glTF 未接入能力清单

> 日期：2026-12-13（B8 收尾 + 基线重冻；扫描数据仍是 2026-12-12 那次全量重扫）
>
> **2026-12-13 状态**：B 系列 B0–B8 九批全部完成 —— `glTF-Sample-Assets` 的 **345 个
> 变体 100% 出图**（此前 16 个失败）。R1 基线当天重冻两次：`normalTexture.scale` /
> `occlusionTexture.strength` 之后 418 项（345 PNG + 73 GIF），截图改五视图之后
> **1662 项**（1597 PNG + 65 GIF），两次都复跑逐字节一致。
> 因此本文下面很多「未接入 / 缺多少变体 / 有多少模型受影响」的表述是**当时的实测快照**，
> 真正反映现状的是带 §A-5 … §A-16 标号的交付小节；两者冲突时**以标号小节为准**。
> 口径：`glTF-Sample-Assets/Models` 共 **153 个模型目录 / 345 个变体文件**
> （220 个 `.gltf` + 125 个 `.glb`；一个模型多格式，如 `glTF/` `glTF-Binary/`
> `glTF-Embedded/` `glTF-Draco/` `glTF-KTX-BasisU/` 等）。
> 所有表格统一给**双口径**：「变体」= 声明该扩展的文件数，「模型」= 去重后的模型目录数。
> 此前版本把两种口径混着写（同一列里既有变体数也有模型数），是本文最大的一类错。
> 「Required(模型)」= 把该扩展写进 `extensionsRequired` 的模型数。
> 逐项在 `crates/` 里做代码实证；本文是对 `glTF-Sample-Renderer能力差距与路线图.md`
> （2026-12-09）的**重新实测与更正**。

---

## 0. 判定口径

| 标记 | 含义 |
|---|---|
| ✅ | 解析 + uniform 打包 + shader 真实采样/计算（有端到端证据） |
| ◐ | 只接了标量/因子，贴图或子通道未接 |
| ○ | 仅解析进数据结构，渲染侧未使用 |
| ❌ | 全仓无代码痕迹 |

关键结构事实（决定了 B 类缺口为何成片）：

- **P1-B 之前**，材质 uniform 的扩展贴图槽只有一个 `@group(1) @binding(14) t_ext_transmission`；
  其余扩展贴图（clearcoat / thickness / anisotropy / specular / sheen / iridescence /
  diffuseTransmission）连绑定槽都不存在 —— 这正是 B 类缺口成片的结构原因。
  **P1-B 起已扩到 12 个独立槽位 `binding 14..25`**（见 §P1-B、§P1-B-2）。
- `Vertex` 结构只有 position / normal / uv / joints / weights / tangent
  （`r3e-core/src/mesh.rs:28-38`）——**没有 color 字段**，也没有第二套 UV。

---

## P0 完成记录（2026-12-11）

三项 P0 已全部落地，仓库内无 C++ 依赖（Draco 用纯 Rust 实现）。

| 项 | 实现 | 验证 |
|---|---|---|
| `KHR_draco_mesh_compression` | 新增 `crates/r3e-asset/src/gltf_draco.rs`，依赖 `draco-oxide-decoder` + `draco-oxide-core`（decoder-only，不链 encoder）；`import_mesh` 里命中扩展就整段绕过 `gltf` reader | 16/16 个 `glTF-Draco/` 变体导入通过（全样本声明该扩展的变体是 18 个，另 2 个是 KTX+Draco 混压，见 §A-2）；三角数与未压缩版逐一相等；CesiumMan 的 Draco 与 glTF-Binary 截图差异 0.77%（蒙皮+贴图）；`gltf_draco_test.rs` 2 条 |
| `KHR_materials_unlit` | `MaterialInfo.unlit` → `MaterialData.unlit` → uniform `pbr_extras6.w`（原保留位）→ `fs_main` 在法线贴图之前短路返回 albedo | UnlitTest 开关 A/B：开启后橙 `(254,128,1)` / 蓝 `(2,128,253)` 纯色均匀，关闭后降到 `(159,79,1)` / `(2,83,174)`；`gltf_alpha_test.rs` + `p0_material_capability_contract.rs` |
| `alphaMode: BLEND` | `MaterialInfo.alpha_blend` → `MaterialData.alpha_blend` → `MeshCache::mesh_declares_blend` → 与 transmission 合并进 `mesh_needs_transparent_segment` | AlphaBlendModeTest 的 `MatBlend` 批次 `transparent=true`；PotOfCoals 改动前后逐像素差异 0.000%（零迁移） |

**顶点数口径**：Draco 会为「每角独立属性」拆点，解出的点数不必等于未压缩 accessor 的 `count`
（16 个样例里 7 个不一致，三角数则全部一致）。实现以 Draco 点数为准重建顶点数组，
与 three.js / Babylon 的 draco 加载器同口径。

---

## P1 进度

### P1-A：`KHR_texture_transform` 静态部分（2026-12-11 完成）

原来只读**材质级** `uv_rotation`（且 glTF 路径其实恒为 0，等于完全没读）。现在：

| 层 | 改动 |
|---|---|
| `r3e-core` | 新增 `uv_transform` 模块：`UvTransform { offset, scale, rotation }` + 8 个 `UV_SLOT_*` 常量 + `apply()` CPU 参考实现；`MaterialData.slot_uv` 携带逐槽位变换 |
| `r3e-asset` | `MaterialInfo.slot_uv`；glTF 逐槽位读 `KHR_texture_transform`（baseColor / metallicRoughness / emissive / transmission / thickness 走 typed API，normal / occlusion / clearcoat 走槽位级 JSON——gltf crate 的 `NormalTexture`/`OcclusionTexture` 包装器没有 typed 方法） |
| `r3e-render` | `MaterialUniform.tex_uv: [[f32;4]; 16]`（480 → **736** 字节，**追加在末尾**）；`with_slot_uv()` 写入；shader 新增 `slot_uv(uv, slot)` |
| `shader.wgsl` | 五个槽位 uv（`uv_bc` / `uv_nm` / `uv_mr` / `uv_ao` / `uv_em`）+ 透射槽 `uv_trans`，各自采样 |

**语义按规范逐字**：`uv' = offset + R(rotation)·(scale·uv)`，旋转绕 **UV 原点**而不是
0.5 中心（与材质级 `mdex_uv_transform` 的中心化旋转不是一回事，不能互相替代）。

**零迁移**：恒等槽位写入挂载标志 0，`slot_uv` 直通返回入参。
DiffuseTransmissionPlant / DamagedHelmet / AlphaBlendModeTest 改动前后逐像素对比：
前两个 0.0%，第三个 0.0027%（26 个像素、最大差 18/255，且同一位置连跑两次也有 2 像素抖动，
属该处细几何的浮点噪声）。

**验证**：
- `TextureTransformTest`（官方 9 材质逐轴样例）：改动前三个平面全是同一块黄色（变换全被忽略），
  改动后分别落到 atlas 的绿(U)／蓝(V)／青(UV) 区，与官方截图一致；
- 端到端旋转方向用自建探针锁定：双面四边形 + 右指箭头贴图 + `rotation=π/2`，
  渲染后箭头由「向右」变为「向上」、蓝角由左上转到左下 —— 与 `uv'=R(θ)·uv` 的预期逐项吻合；
- 契约测试 `texture_transform_contract.rs`（5 条，含字节偏移与 WGSL 公式断言）、
  `gltf_texture_transform.rs`（2 条，含六个槽位互不污染）。

**仍未接**：`texCoord` 覆盖（要用 UV1，见 `TEXCOORD_1`）。
（`KHR_animation_pointer` 的逐贴图 offset/scale/rotation 动画当时只到材质级
rotation，已由 B5 后半补齐，见 §A-10。）

> 槽位数此后随 P1-B 从 8 扩到 **15**、再随 P1-B-2 扩到 **17**；
> `MaterialUniform` 从 736 依次扩到 992 / **1072** 字节。见下两节。

### P1-B：扩展材质贴图的独立槽位（2026-12-11 完成）

| 扩展贴图 | 模型数 |
|---|---|
| clearcoat | 9 |
| thickness（`KHR_materials_volume`） | 12 |
| iridescence（含厚度图） | 7 |
| anisotropy | 6 |
| specular | 3 |
| sheen | 2 |
| transmission | 7（早已接） |

**先量后改，把这项工作从「结构改造」降级为「加槽位」。** 设计文档按 137 个受影响模型
推断要把 `binding(14)` 单槽拆成多槽、采样器推到 16 上限、变体 key 扩到 9 位以上。
实测全 `glTF-Sample-Assets`（按变体计，含同模型多格式重复）：出现扩展贴图的材质 **305 处**，
分布为 **1 张 174 / 2 张 123 / 3 张 8** —— **单个材质最多 3 张**，采样器预算仍未告急。
（此处原写「最多 2 张」，漏掉了 8 个三图材质：`AnimationPointerUVs` 的 3 个清漆材质 ×
`gltf`/`glb` 两变体，三张清漆图齐全；`IridescentDishWithOlives` × 两变体，
`iridescenceTexture` + `iridescenceThicknessTexture` + `volume.thicknessTexture`。）
3 张扩展 + 最多 6 张基础图（baseColor / normal / metalRough / occlusion / emissive /
transmission）= 9，仍在 `SAMPLED_TEXTURE_BUDGET = 12` 以内，所以降级顺序只是兜底、从未触发。
真正卡住的是「一张扩展贴图都没有自己的 binding」，所以只需按需加槽位。

**成对贴图不能塞进同一张图的通道**：`specularTexture` 与 `specularColorTexture`
在 9 个材质里是两张不同图片（仅 1 个相同），sheen 同样 9:1，iridescence 是 6:6。
故每张图必须独占一个 binding，不能按通道打包。

下表是**第一轮**（10 个槽位 / 15 位 key）的状态，第二轮追加 clearcoat 两图与各向异性方向，
见 §P1-B-2；两轮合并后的最终数字以 §P1-B-2 的「最终状态」为准。

| 层 | 改动（第一轮） |
|---|---|
| `r3e-core` | `uv_transform` 槽位表 8 → **15**（新增 specular / specularColor / sheenColor / sheenRoughness / iridescence / iridescenceThickness / **anisotropy**）；`MaterialData` 增 6 个 `Option<(AssetId, u32)>` 贴图槽 |
| `r3e-asset` | `MaterialInfo` 增同名 6 槽（`AssetEntry::textures` 下标）；glTF 逐扩展读取，`specular` 走 typed API、其余走 `extension_value` 的 JSON 路径；逐槽位读 `KHR_texture_transform` |
| `r3e-render` | `MaterialUniform` 736 → **992** 字节：`ext_map_flags` / `ext_map_flags2` / `ext_map_flags3` 三组共 **10 个挂载标志**（偏移 464 / 480 / 496），`tex_uv` 移到 512 并涨到 `array<vec4<f32>, 30>`；bind group 条目扩到 **18..23**；`MAX_MATERIAL_BINDING = 23` |
| `shader_variants` | 变体 key 9 → **15 位**（扩展位 0..9 = `1<<0`..`1<<9`，`EXT_MASK = 0x03ff`，基础图 10..13，planar `1<<14`）；`EXT_SLOTS` 表成为 layout／bind group／WGSL 声明注入的单一真源；`inject_ext_sampling` 按规范通道逐项注入 |

**通道语义照 Khronos `material_info.glsl`**（最终态）：specular `.a`×`specularFactor`、
specularColor `.rgb`×`specularColorFactor`、sheenColor `.rgb`、sheenRoughness `.a`、
iridescence `.r`×`iridescenceFactor`、
iridescenceThickness `.g` 作 `mix(min, max, .g)` 的插值参数、
clearcoat `.r`、clearcoatRoughness `.g`、**clearcoatNormal 为切线空间法线**、
thickness `.g`、anisotropy **`.rg` 方向（×2−1）+ `.b` 强度**。

**预算超限有确定的降级顺序**，不是静默丢：`new()` 里按
planar → iridescenceThickness → clearcoatNormal → sheenRoughness → specularColor →
iridescence → sheenColor → clearcoatRoughness → specular → anisotropy → clearcoat →
occlusion → emissive 依次摘掉并 `warn!`，
收敛到 `SAMPLED_TEXTURE_BUDGET = 12`（group3 固定占 4 张，group1 上限 12）。
清漆的两张附加图排在**靠前**的降级位：它们只影响清漆层高光叶，丢掉比丢底材高光/法线更划算。
`transmission` 单独一张时**仍走主管线**（`needs_variant()` 排除该位），存量行为不变。

**零迁移靠结构而非巧合**：`mask == 0` 仍用主管线主 layout；12 个标志默认 0；
`slot_uv` 恒等时直通返回入参。实证：把 P1-B 改动 `git stash` 掉、
在 HEAD(`a83a0bd`) 上重编重渲，L1 三个场景对新基线全部 `bad_ratio=0`（详见
`assets/regression/l1/README.md`）。

**顺手修掉两个上游 bug**（写测试时反查出来的）：

1. 属性名读错：代码找的是 `iridescenceIOR`，规范是 **`iridescenceIor`** ——
   `IridescenceLamp` 声明 2.0 / 1.8，引擎此前一律报 1.3（默认值）。
2. 无厚度图时厚度取错：规范规定此时薄膜厚度就是 **`iridescenceThicknessMaximum`**，
   代码取的是 `Minimum` —— 同一模型报 405，应为 515。

**端到端 A/B（不靠肉眼）**：改前/改后各渲一帧，逐像素比对，并造「只摘掉贴图引用、
保留标量因子」的对照，证明差异确实来自贴图而非因子：

| 模型 | 差异 | 最大差 | 观察 |
|---|---|---|---|
| `SpecularTest` | 16.32% | 49 | 只有带贴图的那几排球体变化，纯因子行逐像素相同 |
| `SheenCloth` | 1.07% | 237 | 掠射角绒边 |
| `IridescenceLamp` | 1.19% | 238 | 灯罩彩虹色随厚度图变化 |

**验证（两轮累计）**：`ext_material_slots_contract.rs`（9 条：字节偏移链、默认标志全 0、
shader 三组标志 + 34 槽、bind group 14..25、layout 覆盖、`EXT_SLOTS` 连续、
标志位序与 uniform 分组一致、17 位 key）、`gltf_ext_material_textures.rs`（8 条：
`SpecularTest` 两槽互不污染、成对贴图同图同槽、`SheenChair` 只有标量时两槽皆空、
`IridescenceLamp` 厚度槽有而强度槽无且标量 min/max 双读、
`ClearCoatTest` 三个子材质各落一个 clearcoat 槽且 `CoatNorm_Coated` 与
`SharedNorm_Coated` 的法线图不同、`Box` 十二槽全空）、
`shader_variants` 11 条（含 naga 逐个代表 key 解析 + 校验、通道断言、`slot_uv` 断言、
声明数与 layout 数一致）、`gltf_texture_transform.rs` 8 个槽位互不污染。

---

### P1-B-2：补齐上一轮留下的三个近似（2026-12-11 完成）

上一轮结尾列的三个「仍未接」已全部落地，**没有新增 binding 之外的结构改动**：

**1. clearcoat 的两张附加贴图**（`clearcoatRoughnessTexture` 3 个模型 /
`clearcoatNormalTexture` 5 个模型）。规范里清漆是**独立的一层**：它有自己的粗糙度和
自己的法线，只调制清漆高光叶，不该碰底材法线。所以 `shader.wgsl` 的清漆块被拆成
「几何法线 `n` → 清漆法线 `cc_n`」，变体注入只替换 `let cc_n = n;` 这一行，
`tangent_basis(geometric_n, …)` 重新构造切线基，`cc_s.z` 夹到 `0.05` 以上防退化。
粗糙度走 `.g` 直接乘 `clearcoatRoughnessFactor`（`cc_r` 仍夹 `[0.07, 1.0]`）。

**2. anisotropy 的 `.xy` 方向**。规范：`.rg × 2 − 1` 给出切线空间方向，
按 `anisotropyRotation` 旋转后与 `bitangent` 组合；`.b` 是强度乘子。
原来的实现只把 `.z` 当强度、方向恒为「旋转角指向的切向」，等于放弃了贴图里
逐像素的方向信息（拉丝金属的纹路方向全被抹平）。现在：

```wgsl
let aniso_raw = aniso_tex.rg * 2.0 - vec2<f32>(1.0, 1.0);
let aniso_d = select(aniso_raw, vec2<f32>(1.0, 0.0), length(aniso_raw) < 1e-4);
let aniso_dir = vec2<f32>(cos(ang) * aniso_d.x - sin(ang) * aniso_d.y,
                          sin(ang) * aniso_d.x + cos(ang) * aniso_d.y);
```

`select` 那行是必需的：贴图里 `(0.5, 0.5)` 解出来是零向量，`normalize` 会出 NaN
（NaN 会顺着高光项污染整个像素）。无贴图路径**逐字符不变**，仍是 `(cos ang, sin ang)`。

> 同一轮之后又补了一处**基来源**的修正：`t0` / `bitan0` 原本由屏幕导数
> `dpdx(in.world_position)` 构造，现改为 `tangent_basis(geometric_n, in.world_tangent,
> in.tangent_handedness)` —— 与法线贴图、视差、清漆法线共用同一套按 UV 补算的切线基。
> 方向语义不变（仍是切线空间内的二维旋转），但不再随视角/像素位置漂移。
> `CarbonFibre` 单帧 A/B：8~11 px（0.004%）变化、最大 106，差异集中在同一个高光斑
> —— 位置不变、亮度分布改变，正是轴向换了的表征；幅度小是因为该资产的高光斑本身就小。

**3. iridescence 厚度的 `mix`**。规范是 `mix(min, max, tex.g)`，原来只带 `max`、
写成 `max · tex.g`，等于把最薄一端锁死在 0 而不是 `min`。新增
`PbrExtras::iridescence_thickness_min`（缺省 100nm）→ uniform 第 7 组
`pbr_extras7.x`，注入时先排序再插值，防止场景/资产把 min/max 写反：

```wgsl
let thick_lo = min(u_material.pbr_extras7.x, u_material.pbr_extras6.z);
let thick_hi = max(u_material.pbr_extras7.x, u_material.pbr_extras6.z);
let thick = clamp(mix(thick_lo, thick_hi, thick_tex.g), 0.0, 1e4);
```

导入侧新增 `iridescenceThicknessMinimum` 解析，并在 `min > max` 时按 `max` 收口。

**两处槽位增加的连锁成本**：`uv_transform` 17 槽（`clearcoatRoughness`=15、
`clearcoatNormal`=16）、`MaterialUniform` 992 → **1072** 字节
（`pbr_extras7` 插在 `pbr_extras6` 之后，`tex_uv` 512 → **528**、
`array<vec4<f32>, 30>` → **34**）、`ext_map_flags3` 由「4 选 3」变满 4 位、
bind group 18..25、`MAX_MATERIAL_BINDING = 25`、变体 key 15 → **17 位**
（`EXT_MASK = 0x0fff`、planar `1<<16`）。实测单材质最多 3 张扩展贴图（8 例），
加 6 张基础图仍在 12 的预算内，降级顺序只是兜底。

**端到端 A/B（探针球 + 真实资产，双路取证）**：

| 对象 | 做法 | 差异 | 最大差 |
|---|---|---|---|
| clearcoat normal 探针 | UV 球，挂/摘 `clearcoatNormalTexture` | **3.396%**（7824 px） | 233 |
| clearcoat roughness 探针 | UV 球，挂/摘 `clearcoatRoughnessTexture` | **18.371%**（42327 px） | 169 |
| anisotropy 方向 | 同几何，方向图 `(0,1)` vs `(1,0)` | **3.037%**（6997 px） | 150 |
| `IridescenceLamp` | 保留/摘掉厚度图（真实资产） | **0.6962%**（1604 px） | 229 |
| `IridescenceLamp` 对照 | `min := max`（退化为旧行为）vs 新实现 | 0.0434%（100 px） | 160 |

各向异性这一行花了些功夫：8 位输出里高光早已饱和到 255，4 倍强度差也压成 0 差异，
所以改用「临时把高光项替换成纯品红」的染色探针确认分支真的执行（9506 个品红像素），
再用两个方向图互比才量出 3.037%。探针代码事后全部删除（`grep -c "DBG\|TEMP"` = 0）。

**零迁移再证一次**：L1 三个模型（ClearCoatCarPaint / TransmissionTest / Avocado）
对新基线全部 `bad_ratio=0`；`cargo xtask verify` 全绿。

**仍未接**：`texCoord` 覆盖（UV1）；
清漆法线仍只在 `clearcoatNormalTexture` 存在时扰动清漆层，几何法线不做二次细节 —— 与规范一致，
但本仓没有「清漆层自带独立 UV 集」的路径（与 `TEXCOORD_1` 同源缺口）。

### P1-C：`KHR_lights_punctual`（2026-12-11 完成）

引擎本来就有完整的方向光 + 16 盏局部光源（含点光立方体阴影、聚光锥），缺的只是
「glTF 的灯进不来」这一段。所以这次不动渲染，只补导入与装配：

| 层 | 改动 |
|---|---|
| `r3e-asset` | 打开 gltf crate 的 `KHR_lights_punctual` 特性；新增 `gltf_lights.rs`：按**节点**展开灯（一个灯定义可被多个节点引用），位置/朝向走 `mirror_matrix() * 节点世界矩阵`，强度/颜色/range/内外角原值带出；`AssetEntry.lights: Vec<LightAsset>` |
| `r3e-runtime` | 新增 `asset_lights.rs`：点光/聚光 → `scene.upsert_local_light`（共用 16 盏上限与 `sanitized()`），方向光 → `scene.light`；随 `AssetSpec` 的平移/旋转走，key 带实例平移以免多实例互相覆盖 |
| `r3e-core` | `MAX_LIGHT_INTENSITY` 200 → **1e5** |

**单位是 1:1，不乘标定系数**。glTF 规定方向光 intensity 是 lux、点光/聚光是 candela；
引擎的方向光是「辐照度乘数」、局部光是「沿 1/d² 衰减的发光强度」，两者在同一个渲染式下
与 lux / candela 同值（漫反射都带 `/π`，局部衰减都是 `1/d²`）。所以映射就是「照抄」，
多乘任何系数都会破坏物理关系。随之必须把强度上限从 200 抬到 1e5：`PlaysetLightTest`
的 LED 是 1500 candela、方向光是 512.25 lux，夹到 200 等于把灯偷偷调暗两个数量级。
（存量场景里最大的 intensity 是 26，远低于旧上限，所以这次抬高对老场景零影响。）

**`range` 缺省不编假距离**：glTF 的「无截断」在引擎里用 `MAX_LIGHT_RANGE = 500` 兜底，
窗函数 `(1-(d/r)^4)²` 在 10m 内几乎是 1，退化为纯 `1/d²`。

**方向光只保留第一盏**：引擎只有一盏主方向光。多个方向光时第一盏生效，其余显式
`warn!` 报出来——静默丢弃会让人以为「灯导进来了但没亮」。资产灯**默认不投影**：
glTF 里没有「这盏灯要不要投影」的信息，替作者打开只会凭空多出 6 次深度 pass。

**验证**：
- 契约测试 `gltf_lights.rs`（6 条，跑五个官方样例）：`DirectionalLight` 钉住朝向约定与
  lux 原值；`PointLightIntensityTest` 钉住 candela / range / **父链位置**（8 盏灯的平移全在
  父节点上，只取节点局部变换会全落到同一点）；`LightVisibility` 钉住「一盏灯 = 一个节点」
  （3 个定义、5 个节点 ⇒ 5 盏）与弧度→度；`LightsPunctualLamp` 钉住「不乘系数」；
  `PlaysetLightTest` 钉住「真实 candela 必须超过旧上限」。
- 装配测试 `asset_lights_tests.rs`（6 条）：点光/聚光/方向光分流、实例旋转平移、
  16 盏上限只拦新增不拦覆盖、无灯资产不碰场景、1500 candela 原值落地。
- 端到端取图（场景主光强度设为 0、环境光 0.02，排除干扰）：
  - `PlaysetLightTest`：默认曝光下整块地板过曝纯白（512 lux + 1500 cd 的物理结果），
    加 `postfx.exposure = -8` + `tonemap = neutral` 后正常显示地图地板与灯下亮斑；
  - `LightsPunctualLamp`：5 盏点光（15/1.5/80/80/180 cd）分别照出台座的暖橙与灯罩的青绿，
    底部最亮、灯杆渐暗，`1/d²` 衰减可见。

**仍未接**：`KHR_node_visibility`（`LightVisibility` 样例里被隐藏的灯节点仍会被导入，
属 P2）；灯的 `KHR_animation_pointer` 动画；`extras` 里的自定义强度标定。

---

## 已排除：glTF 单面网格的正面被剔除（原判为绕序 bug，实为误诊）

**结论：不存在这个 bug。** 这一段原本记录「引擎把 CW 当正面，`doubleSided: false`
的网格都从背面被看见」，据此还准备了「导入期翻索引 / 管线改 `FrontFace::Cw`」两条修法。
复核后确认是误诊，两条修法都不该做，特此留档以免再被重新提出。

**误在哪里**：原判定拿一张「只有索引顺序不同的两个四边形」做实验，表格里的
「绕序」列按**资产里写的索引**填，而导入时索引已经被翻过一次 ——
作者写 CW 的四边形进引擎后实际是 CCW，所以它可见。两行结果本身是对的，
只是标签贴反了：把「作者空间的绕序」当成了「引擎空间的绕序」。

**导入期本来就翻**（三处证据）：

1. `air::normalize::bake_transform` 里 `if m.determinant() < 0.0 { flip_winding(..) }`；
   `Axes::GLTF` 的 `front = -Z` ⇒ 转换矩阵 `diag(1,1,-1)` 行列式为 −1 ⇒ 必然触发。
   连 `Axes::is_mirrored` 的文档注释都写着「导入后必须 `flip_winding`」。
2. 既有测试 `gltf_conformance::import_mirrors_z_and_flips_winding` 断言
   夹具索引 `[0,1,2]` 导入后变成 `[2,1,0]`，一直是通过的。
3. 反射同时翻几何与法线，`flip_winding` 把几何翻回来，两者重新同侧。

**实测**（本轮重跑，HEAD 代码）：

| 资产 | 观察 |
|---|---|
| `TextureTransformTest`（三个单面平面） | 正常出图，绿 U / 蓝 V / 青 UV 与对勾方向全部正确，无镜像、无缺面 |
| `AnisotropyDiscTest`（11 个单面薄盒） | 全部出图（画面确实偏灰，但那是各向异性高光在 LDR 下饱和的问题，与剔除无关）|

**新增不变量测试** `gltf_conformance::imported_winding_agrees_with_normals`：
不比较 CCW/CW 的叫法（那取决于光栅化器约定），只钉住与约定无关的关系
**三角形叉积方向 · 顶点法线 > 0**。只翻法线或只翻索引都会让它立刻红 ——
这正是原来缺的那条测试：既有用例只断言数组值 `[2,1,0]`，
证明「翻了」，没证明「翻对了」。

**代价留档**：这个误诊让我在后续一次「补绕序」的尝试里给 `indices_for_mode`
加了第二层翻转，结果索引变成 `[0,2,1]`，被上面那条既有用例当场拦下。
结论是 `indices_for_mode` **只做 strip/fan 展开，不再碰绕序**。

**顺带澄清两个被错挂到此事上的现象**：

- `PotOfCoals` 锅身文字像镜像 —— 真因是 glTF UV 的 `1.0-u`（已由 `0d5d15d` 修掉），
  与绕序无关；
- `DiffuseTransmissionPlant` 花盆正面消失 —— **已定位并修复**：真因同样是导入期 UV 水平镜像
  （`0c819ad` 的 `1.0 - uv[0]`），图集材质被搬到图集的另一块（黑环区）。`0d5d15d` 删掉该翻转后
  花盆完整均匀。绕序这一支排除得对，但「dump 三角形叉积」那一步不必再做了 —— 几何、绕序、
  法线从始至终都是对的，详见 §H。

---

## A. 曾「完全缺失」的扩展（2026-12-13：除两项外已清零）

本表最初是「全仓无代码痕迹」清单。B0–B8 走完之后，表内**除 `EXT_lights_image_based`
与 `KHR_xmp_json_ld` 外全部接入**，逐行保留是为了留下「当时缺什么、后来哪一批补的」的
对应关系；带删除线的行表示已不再是缺口。

| 扩展 | 变体 | 模型 | Required(模型) | 影响 | 证据 |
|---|---|---|---|---|---|
| ~~`KHR_lights_punctual`~~ | 30 | 15 | 7 | **已完成（P1-C）**：点光/聚光进场景局部光源表、方向光进主光，见 §P1-C | `gltf_lights.rs` + `asset_lights.rs` |
| ~~`KHR_draco_mesh_compression`~~ | 18 | 18 | 18 | **已完成（P0）**：16/16 个 `glTF-Draco/` 变体导入通过，见 §P0（另 2 个是 `KTX-*-Draco` 混压变体，见 §A-2） | `gltf_draco.rs` + `draco-oxide-decoder`（纯 Rust） |
| ~~`KHR_materials_variants`~~ | 22 | 7 | 0 | **已完成（B6 收尾，2026-12-12）**：导入期把变体名表 + 每个分段的「变体 → 材质下标」摊平带出，运行期 `Scene::select_material_variant(name)` 显式切换。**默认不选**，7 个资产的 R1 记录与改动前逐字相等，详见 §A-12；脚本层 5 个函数于 2026-12-13 补齐（§A-17.2） | `gltf_variants.rs` + `scene/material_variants.rs` + `api/variants.rs` + `GpuPart::material_for` |
| ~~`KHR_materials_unlit`~~ | 12 | 6 | 3 | **已完成（P0）**：走 `pbr_extras6.w` 短路光照，见 §P0 | `gltf_material.rs` → `shader.wgsl` |
| ~~`KHR_materials_diffuse_transmission`~~ | 9 | 5 | 0 | **已完成（B1，2026-12-12）**：漫反射按 factor 换成背光侧辐照 + 背面 BtDF，两张图各占独立槽位。5 个模型（`DiffuseTransmissionPlant` / `Teacup` / `Test` / `MandarinOrange` / `AnimationPointerUVs`）的透光观感随之生效，详见 §A-5 | `pbr_extras.rs` + `gltf_material*.rs` + `shader.wgsl` + `shader_variants.rs` |
| ~~`KHR_materials_scatter`~~ | 8 | 4 | 0 | **已完成（B4，2026-12-12）**：薄壁模式按规范改写表面 BSDF（`mix(specular_btdf, scatter_bsdf, scatterStrength)`，前/后向按 `g` 分能量）；体积模式**不新增 pass**，用薄壁近似 + 光学深度权重 `1-exp(-thickness/σ_t)`。4 个模型（`ScatterTest` / `ScatterPlant` / `ScatteringSkull` / `ScatterAnemone`）的透光观感随之生效，详见 §A-9 | `pbr_extras.rs` + `gltf_material_ext_tex.rs` + `shader_variants_inject.rs` |
| ~~`KHR_node_visibility`~~ | 6 | 3 | 2 | **已完成（B6 前半，2026-12-12）**：`NodeAsset::visible` 存沿父链算过的**有效**值，网格装配 / 灯装配 / 渲染三处各读一份；`KHR_animation_pointer` 的 `/nodes/N/…/visible` 通道按布尔 accessor 读入，逐帧 STEP 写回节点或灯的强度基线，详见 §A-3 | `gltf_node_visible.rs` + `gltf_visibility_anim.rs` + `asset_visibility_anim.rs` |
| ~~`KHR_materials_retroreflection`~~ | 2 | 1 | 0 | **已完成（B2，2026-12-12）**：镜面 IBL 换采样方向再 mix（`.r` 通道强度图），`TrafficCone` 的锥面反光圈生效，详见 §A-7 | `shader_variants.rs` |
| ~~`KHR_materials_pbrSpecularGlossiness`~~ | 2 | 1 | 1 | **已完成（B2，2026-12-12）**：导入期转成 metal-rough（含两张贴图 CPU 合成），`SpecGlossVsMetalRough` 的 SG 半边不再渲染成白瓶，详见 §A-6 | `gltf_spec_gloss.rs` |
| ~~`KHR_meshopt_compression`~~ | 4 | 3 | 3 | **已完成（B7 前半，2026-12-12）**：`gltf::Gltf::open` 之前把压缩 bufferView 解压回 fallback（虚拟 uri，不落盘），三种 mode + 四种滤镜全通；5 个原本加载失败的变体全部出图，详见 §A-13。**注意规范名就只有 `KHR_` 与 `EXT_` 两种前缀、语义相同** | `gltf_meshopt.rs` + `meshopt_vertex.rs` + `meshopt_index.rs` |
| ~~`EXT_meshopt_compression`~~ | 2 | 2 | 2 | **已完成（同 §A-13，两种前缀共用一条代码路径）**（`BrainStem` / `DragonAttenuation` 各有一个 `glTF-Meshopt-EXT/` 变体） | 同上 |
| ~~`KHR_texture_basisu`~~ | 7 | 6 | 6 | **已完成（B7 后半，2026-12-12）**：`gltf_ktx2` 按**魔数**分流（内嵌 bufferView 与外部 `.ktx2` 同一分支），纯 Rust 的 `basisu` 把 KTX2 转成 RGBA8（UASTC 与 ETC1S 都能解），5 个变体从「贴图全缺」变成贴图正确，详见 §A-14 | `gltf_ktx2.rs` + `basisu`（纯 Rust，MSRV 1.73） |
| ~~`KHR_gaussian_splatting`~~ | **0** | **0** | 0 | **导入（B8-a）、渲染（B8-b）、SH 1–3 阶与颜色空间（B8-c）全部完成（2026-12-12 / 12-13）**：样本内 153 个模型 `grep gaussian` **0 命中**，官方 Sample-Assets 目录也没有任何 splat 资产 —— 这是**唯一一个零样本**的扩展，R1 对「splat 画对了没有」完全不可用，验收换成「自建夹具 + 数值判据」（**15 个夹具 + 54 条判据**，其中 5 个 SH 方向的期望值由 Python 侧独立实现给出）；对「零迁移」R1 仍可用，收尾后已补全量实证（**418/418 逐字节一致**，见 `B8_gaussian_splatting_PLAN.md` §13）。`gltf_splat.rs` 从原始 JSON 读带前缀的属性下标（`gltf` crate 的 `Semantic` 枚举没有这些名字）+ 8 条校验；落点 `AssetExtensions::splats`，**默认空 → 零迁移由构造保证**。渲染侧 `r3e_core::splat` 做全部投影数学（`Σ = L·R·diag(s²)·Rᵀ·Lᵀ` → 透视雅可比 → 像素 2×2 逆协方差 → 3σ 半边），`splat.wgsl` 只做 quad + 高斯 + `w < exp(-4.5)` 丢弃 + 预乘合成，**quad 尺寸与丢弃阈值同源**；`splat_resolve.wgsl` 负责「先混合、后解码」。取数经 `MeshProvider::mesh_splats`（返回切片、默认 `&[]`，热路径零分配）。**B8 已无剩余边界**（§12.6 清空：跨组顺序见 12.3、独立色调映射见 12.7），方案可归档。详见 §A-15 / §A-16 | `gltf_splat.rs` + `scripts/gen_splat_fixtures.py` + `tests/gltf_splat_import.rs` + `splat.rs` / `splat.wgsl` + `tests/splat_pass.rs` |
| `EXT_lights_image_based` | 1 | 1 | 0 | 环境探针（`EnvironmentTest/glTF-IBL`）自带的 IBL 立方体贴图不读，只用引擎自己的环境贴图 | 全仓 0 命中（旧版本完全漏列此扩展） |
| `KHR_xmp_json_ld` / `KHR_xmp` | 4 / 2 | 2 / 1 | 0 | 元数据，仅影响资产信息展示 | 全仓 0 命中 |
| ~~`KHR_mesh_quantization`~~ | 10 | 7 | 7 | **已完成（批 0）**：POSITION/TEXCOORD/JOINTS/WEIGHTS/morph 全部 raw 解码，见 §C | `gltf_quantization.rs` |

依赖侧证据：`Cargo.toml` / 各 crate 里搜 `draco|meshopt|basisu|ktx2`，现在有四个：
`draco-oxide-decoder` + `draco-oxide-core`（P0）、`meshopt-rs` 0.1.2（B7 前半，**只用于
`TRIANGLES` 索引流与 OCTAHEDRAL/EXPONENTIAL 两个反滤镜**；顶点流、`INDICES` 序列、
QUATERNION 反滤镜都是自写的，见 §A-13）、`basisu` 0.1（B7 后半，KTX2 → RGBA8，
纯 Rust + `ruzstd`，见 §A-14）。**全是纯 Rust，仓内没有任何 C/C++ 绑定**，
`ktx2` / `meshopt`(C) / `basis-universal` 一律未引 —— 这是硬约束，不是偏好。

### A-2. 加载失败清单（2026-12-12 B7 前半之后：**0 个变体**）

R1 全量跑 `runs/20261212-092123`（**批 0 当时**）实测：**345 个变体 → 340 成功 / 5 失败**，
成功率 98.6%；410 个产物里 397 项与基线逐字节一致（零迁移）、13 项新增（就是下面「已修好」
那批）。**当前状态（2026-12-13）已是 345/345 全部成功**，见本节末。

**批 0 修掉的（11 个变体，12 个 panic 全部消除）**：

| 类 | 变体 | 修法 |
|---|---|---|
| `KHR_texture_basisu` 的 `texture.source` 缺失（5） | `AnisotropyBarnLamp` `ChronographWatch` `FlightHelmet` `StainedGlassLamp` `CarConcept/GLB` | `gltf_strict_repair::repair_texture_sources` 把 `extensions.{EXT_texture_webp,KHR_texture_basisu}.source` 提升为标准 `texture.source`；KTX2 解不了 → **贴图缺失、几何完整** |
| `KHR_mesh_quantization` 量化 POSITION（4） | `AnimatedMorphCube` `Avocado` `Duck` `Lantern` | `gltf_quantization` 新增 POSITION/TEXCOORD/JOINTS/WEIGHTS 与 morph target 的 raw 解码，经 `gltf_primitive::read_attributes` 分流；**只有 `normalized` 才归一化** |
| `KTX`+Draco 混压（2） | `ABeautifulGame/…KTX-ETC1S-Draco` `CarConcept/…KTX-BasisU-Draco` | 同第一条 —— 之前的「Draco 解码失败」实际是贴图侧 unwrap 先炸 |

**B7 前半修掉的（5 个变体，最后一类）**：`BrainStem`（`glTF-Meshopt` / `glTF-Meshopt-EXT`）、
`DragonAttenuation`（同两变体）、`MeshoptCubeTest` 的 `glTF-Meshopt`。
它们的 bufferView 整个是 meshopt 码流、没有 fallback 数据，批 0 之后只能干净报错
「没有可用的顶点或索引」。B7 前半在 `gltf::Gltf::open` **之前**把码流解压回 fallback
（虚拟 uri `r3e-meshopt:<下标>`，不落盘不 base64），下游读取路径一行不改 —— 5 个变体现在
全部出图，**345 个变体 0 加载失败**。`KHR_texture_basisu` 的「贴图全缺」由 B7 后半解决
（§A-14），本节的「失败清单」到此为空。

> 基线口径（**2026-12-13 已落实**）：本节这 13 项新增已经随全量重冻收进 `snapshot/`。
> 新基线 **418 项**（345 PNG + 73 GIF），旧基线备份为 `snapshot.bak-20261213`，复跑
> **418/418 逐字节一致** —— 也就是说本文多处出现的「397 / 410 / 13 新增」都是历史快照，
> 现在不再有「新增」这回事，任何新增都是真回归。详见 `B8_gaussian_splatting_PLAN.md` §13。

### A-3. `KHR_node_visibility`（B6 前半，2026-12-12 已接）

**旧账**：旧版本的说法（「`strict_repair` 剥掉必需项」）不准确。实际链路是
`gltf` crate 严格校验报 `Unsupported extension: KHR_node_visibility` →
`load_after_strict_failure` 命中 `Unsupported extension` 分支 → **不修 JSON，直接
`from_slice_without_validation`** → 解析成功，但 `visible: false` 的数据没有消费方，
隐藏节点照旧进场景。

**静态部分**（`gltf_node_visible.rs`）：`NodeAsset::visible` 存的是**沿父链算过**的
**有效**可见性，而不是本节点自己的那一行 —— 规范原文「节点不可见 ⇒ 其后代不可见」。
`NodeVisibilityTest` 的节点 10 就是这条的分界：自己声明 `visible: true`，但 8 → 9 两代
祖先都不可见，有效值必须是 `false`；「只看自己那一行」的实现会把它当成可见的。
反过来节点 4 的扩展是**空对象**（`visible` 未定义），缺省 `true`，不能把「有扩展但没
字段」读成 false。三个消费方直接读这份有效值：

| 消费方 | 落点 | 行为 |
|---|---|---|
| 网格 | `asset_scene::spawn_asset_nodes` | 装配成 `visible: Some(有效值)`，渲染（`instancing.rs` 首行 `if !node.visible`）、拾取（`pick.rs`）、统计（`query.rs`）三处本来就读它 |
| 灯 | `asset_lights::spawn_asset_lights` | 节点不可见 ⇒ **不装配**这盏灯（`LightVisibility` 的 `InvisibleLight` 连同两层后代共 3 盏） |
| 资产数据 | `NodeAsset::visible` | AIR / FBX 路径一律 `true`（它们没有该扩展，零迁移） |

**动画部分**（`visibility_anim.rs` + `gltf_visibility_anim.rs` + `asset_visibility_anim.rs`）：
`CubeVisibility` / `LightVisibility` 各一条 `/nodes/5/extensions/KHR_node_visibility/visible`
通道（11 帧、0.5s 一翻、`STEP`）。拆开看有三个坑：

1. **寻址**是 `/nodes/N`，不能像贴图那样反查槽位；要求路径**以该属性结尾**
   （`…/KHR_node_visibility/visible`），否则将来同扩展加 `castShadow` 会被误认成可见性；
2. **取值**是布尔 accessor（`UNSIGNED_BYTE`），复用 UV 那条只认 `F32` 的读取器会
   整条读成空表；判据按 `!= 0`，容忍导出器写成 `0/255`；
3. **灯没有独立可见性字段**：场景灯用**强度 0 / 基线**表达「不亮」，基线取**装配后**
   那盏灯的强度（已过 `sanitized()`），否则隐藏再恢复会跳回资产原值。

运行期 `Scene::visibility_anims` 逐帧 STEP 采样（取不晚于 `t` 的最后一帧，边界即翻转），
写回 `Node::visible` 或灯的强度。实例的相位跟着 `AnimDecl` 走 —— 抓图工具的
`anim: { time, play: false }` 靠这一条钉住相位，写死「从 0 一直播」的话 GIF 里根本看不到翻转。


---

## A-4. 样本外扩展：五个运行时扩展已接入（2026-12-12）

### 口径先钉死：它们**在样本里一个都没有**

| 扩展 | 样本变体数 | 样本模型数 |
|---|---|---|
| `KHR_interactivity` | **0** | **0** |
| `KHR_physics_rigid_bodies` | **0** | **0** |
| `KHR_implicit_shapes` | **0** | **0** |
| `KHR_node_hoverability` | **0** | **0** |
| `KHR_node_selectability` | **0** | **0** |
| `KHR_accessor_float64` | **0** | **0** |

逐文件扫 `glTF-Sample-Assets/Models` 的 345 个变体、全部 `extensionsUsed` /
`extensionsRequired` / 节点级 `extensions` 字段：命中数为 0。所以**这五项没有任何
R1 像素结论可依托**，验收只能是自建夹具 —— 任何「样本全过」的说法在这里都不成立。
这也是此前版本把它们归到「不做」的真实原因（不是判断错，是没有可验收的证据）。

### 已接入的部分

| 扩展 | 状态 | 落点 | 证据 |
|---|---|---|---|
| `KHR_interactivity` | ✅ 解析 + 运行时求值 | `crates/r3e-core/src/interactivity/`（`value` / `graph` / `host` / `vm` / `vm_flow` / `vm_ease` / `ops_math` / `ops_geom`）+ `crates/r3e-asset/src/gltf_interaction.rs` | 规范 153 个操作表的求值实现；十种值签名与 type-default；`values` / `flows` 插座形态；值引用只能向前（否则整图拒绝）；未支持操作按 §Unsupported Operations 降级 no-op；`event/onSelect` / `onHover*` 沿节点树冒泡。`cargo test -p r3e-core --lib interactivity` 28 条 |
| `KHR_physics_rigid_bodies` | ✅ 解析 | `crates/r3e-asset/src/gltf_physics.rs` | `motion` 与 `collider` 在 node 上平级；`mass=0` / `inertiaDiagonal` 任一分量 0 = 无限；关节默认互不碰撞（需 `enableCollision`）；`collisionFilters` 双向判定；节点缩放三轴全 0 → 形状禁用、负缩放取绝对值。7 条测试 |
| `KHR_implicit_shapes` | ✅ 解析 | `crates/r3e-asset/src/gltf_shapes.rs` | 球/盒/圆柱/胶囊以原点为中心，圆柱与胶囊沿 +Y，平面法线 +Y（可选 `sizeX`/`sizeZ`）；半径 ≤ 0、盒轴 ≤ 0、圆柱双半径为 0 一律跳过并告警；glTF 2.1 草案的顶层 `shapes[]` 与扩展内两份都读，**顶层优先**。6 条测试 |
| `KHR_node_hoverability` / `KHR_node_selectability` | ✅ 解析（拾取未接） | `crates/r3e-asset/src/gltf_interaction.rs` | 单布尔字段（默认 `true`）、**沿父链继承**（祖先写 `false` 则整棵子树禁，最多 64 跳防环）；`first_hoverable` / `first_selectable` 按「跳过不可交互命中，取第一个可交互」实现。7 条测试 |
| `KHR_accessor_float64` | ✅ 解析 + 窄化 | `crates/r3e-asset/src/gltf_f64.rs` + `gltf_primitive.rs` | `componentType = 5130` 在 `gltf` 1.4 里落成 `Checked::Invalid`（`data_type()` 会 panic），故从 bufferView 原字节读 f64；POSITION / NORMAL / TEXCOORD / WEIGHTS / morph 优先走 f64 分支；记录 `float64_lossy_components` 与 `float64_max_abs`。4 条测试 |

导入结果统一挂在 `AssetEntry::extensions`（`AssetExtensions`），
`--dump-asset` 报告里多一段「扩展:」，只在真读到扩展时出现（否则普通资产报告一字不变）。

### 明确没做的（写在这里，避免下次被当成「已完成」）

1. **物理世界未生成**：`PhysicsScene` 还没转成 `r3e-physics` 的刚体/关节；
   `r3e-asset` 不能依赖 `r3e-physics`（见 `xtask/dep_rules.json`），转换必须发生在引擎侧。
2. **行为图宿主未接**：`GraphHost` trait 只有 `NullHost` 与 `RecordingHost` 两个测试实现；
   没接到 `r3e-doc` 的写入口，所以图里的 `pointer/set` 目前改不到真场景。
3. **拾取未过滤**：`hoverable` / `selectable` 没接进射线拾取与选中，
   `first_hoverable` 只是把语义做成了可调用的函数。
4. `KHR_node_visibility` **已接**（B6 前半，见 §A-3）—— 它不属于这五项，别混算。

---

## A-5. B1：`KHR_materials_diffuse_transmission`（2026-12-12）

### 算法（逐句对齐 `glTF-Sample-Renderer`）

| 出处 | 参考实现 | 本仓 |
|---|---|---|
| `material_info.glsl:358-374` | `factor *= texture(...).a`；`color *= texture(...).rgb` | 同（贴图变体把 `dt_factor` / `dt_color` 两行换成乘贴图通道的版本）。**强度取 A 通道**，不是常见的 `.r` |
| `pbr.frag:369-377` | `diffuseIBL = getDiffuseLight(-n) * color`；`f_diffuse = mix(f_diffuse, 它, factor)` | `diffuse_ibl = mix(albedo·irr(n), dt_color·irr(-n), factor)`，同样乘 `(1-metallic)·shape/PI` 保持本仓能量口径 |
| `pbr.frag:523-535` | `l_diffuse *= (1-factor)`；`dot(n,l)<0` 时补 `l_diffuse_btdf = L·clampedDot(-n,l)·lambert(color)` | `diffuse *= (1-factor)`（在 sheen 累加**之前**）；`btdf = kd·dt_color/PI·L·clampedDot(-n,l)·shadow` |
| `pbr.frag:630-644` | `transmittance = 1 - F(f0·specularWeight, ndv)`；`dtScale = factor * (1 - transmissionFactor)` | 同。`transmission_strength` 从 IBL 块内提到块外（采样点未动），只用于这条互斥 |
| 参考实现**没有** | 阴影项 | BtDF 也乘 `shadow`：本仓有阴影系统，背光透射穿过挡光物比不做更假 |

### 与上一轮五项扩展的口径差别

这一项**有样本**（5 个模型、9 个变体），所以能跑 R1 像素回归 —— 与
`KHR_interactivity` / `physics` 那五项（样本 0 命中、只能靠夹具）不同。
样本里 `DiffuseTransmissionTest` 是一张 5×4 对照矩阵（因子 0/.25/.5/.75/1 × 白/红/强度图/颜色图），
正好把「因子中档」「颜色因子」「两张图各自独立」三件事分开验。

### 落点

- `r3e-core`：`pbr_extras.rs`（本轮新文件，`PbrExtras` 从 `scene_material.rs` 拆出）、
  `uv_transform.rs`（槽位 17 → 19）、`mesh.rs`（两张贴图槽）
- `r3e-asset`：`gltf_material_extras.rs`（两个标量）、`gltf_material.rs`（两张图 + 逐槽 UV）
- `r3e-render`：`pbr.rs`（uniform 1072 → 1168 B）、`shader_variants.rs`（20 位 key、
  **`inject_diffuse_transmission` 三段注入**、binding 26/27）、
  `renderer/material.rs`（两张图 resolve + 绑定 + `dt_fs` 位）、
  `shader.wgsl`（**只有两条注入锚点，一行算法都没有** —— 见下节）

### 为什么是「变体注入」而不是 fs 里的 `if dt_factor > 0.0`

最初按最省事的路子写：算法常驻 `shader.wgsl`，用 `if dt_factor > 0.0` 门控，
factor=0 时整段不执行。**R1 实测这条路走不通**：

| 形态 | `Box With Spaces`（无该扩展） | 结论 |
|---|---|---|
| 无该扩展的代码（基线） | 与基线**逐字节一致** | — |
| `if dt_factor > 0.0` 门控 | 2 个像素差 1 LSB（921600 里 2 个） | 破零迁移 |
| 改成「factor=0 精确恒等」的无分支形式（`x*(1-0)`、`mix(a,b,0)`） | 同样 2 个像素差 1 LSB | 破零迁移 |
| 把条件 store 挪到 `diffuse_ibl` / `ambient_term` / `final_rgb` 任一处 | 都一样 | 破零迁移 |
| **整段搬进变体（现状）** | **逐字节一致** | ✅ |

根因不在算法对不对，而在「fs 里多出一段算术」本身：驱动的指令重排会让 FMA 配对
变化，边缘像素落到另一个舍入侧。所以**零迁移只能由构造保证** —— 主文件里一个字
都不能加。具体做法：

- `shader.wgsl` 只留两行**没有读者**的锚点（`let dt_factor = …` / `let dt_color = …`），
  naga 会把它们整段消掉，主文件对不含该扩展的资产等价于未接入；
- `VariantKey` 新增第 20 位 `DIFFUSE_TRANSMISSION_FS`（**只要因子 > 0 就置位**，
  与贴图无关 —— 因子可以一张图都不挂），它不占采样器预算、不进 `EXT_SLOTS`、
  不进 `DEGRADE_ORDER`（没有槽位可降级，降级等于悄悄关功能）；
- `inject_diffuse_transmission` 在变体源码里注入三段：正面让位 / 背面辐照 mix /
  背面 BtDF。三段都以主文件的原文为锚点，替换不到就是**静默失效**，
  故每条锚点都在契约测试里按字面锁死。

R1 全量复验（`runs/20261212-131217`，双面修复 + 基线重冻后）：
**410 项 → 384 逐字节一致 / 0 容差内 / 13 超差 / 13 新增 / 0 错误**。
13 项超差**全部**落在 5 个带该扩展的模型（`DiffuseTransmissionTest` 35.4k 坏点、
`Teacup` 92.5k、`Plant` 38.6k、`MandarinOrange` 80.4k、`AnimationPointerUVs` 4.0k）
—— 那是新效果本身；13 项「新增」是批 0 之后一直没进基线的 KTX/Quantized/GLB
产物，与本轮无关。除这 5 个模型外，**其余 384 项与基线逐字节一致**。

此前一轮（`runs/20261212-130400`，双面已放开、基线未重冻）是
`379 一致 / 5 容差内 / 13 超差 / 13 新增`，那 5 项容差内正是本批修掉双面 bug
的三个模型（见下节）。重冻这 5 张基线后回到 `384 一致 / 0 容差内`。

### 附带修掉的一个交互 bug：双面 × 变体

`renderer/pass.rs` 旧的双面判定末尾挂着 `want.is_none()`，即「走变体就一律关双面」。
「双面」是**材质属性**，「要不要变体」是**着色路径**，两者正交 —— 旧写法把它们
耦合在一起，凡是「`doubleSided: true` + 挂了走变体的扩展」的材质都被背面剔除。

`DiffuseTransmissionTest` 的 20 块薄板正是这种组合（且**背面朝相机**，它靠双面
才能看见），于是修好算法之后因子 > 0 的四列**整列消失**。同一 bug 还命中另外
三个模型，只是此前没人发现：

| 模型 | 材质 | 触发变体的扩展 | 被误剔的背面 |
|---|---|---|---|
| `AnisotropyRotationTest` | 5 / 6 `doubleSided` | `KHR_materials_anisotropy` | 圆柱缝里的背面，197 点（δ 最大 68） |
| `SheenCloth` | 1 / 1 | `KHR_materials_sheen` | 布料内侧背光面，403 点（δ 最大 94，集中在一个 80×31 区域） |
| `ToyCar` | 2 / 3 | `clearcoat` / `sheen` | x=723 单列 2 点（δ 21 / 28） |

修法两步：

1. 变体缓存补第三种 pipeline（`Cull::NoneAndWriteDepth` = 不剔除 + 写深度），
   与「单面不透明」、「半透明（不剔除 + 不写深度）」并列 —— 三者不能用一个
   `bool` 表达，故 `make_pipeline` 的入参从 `transparent: bool` 改成三态 `Cull`；
2. `double_sided` 判定里把 `want` 整个摘掉，只剩
   `!transparent && !keep_default_material && material.double_sided`。

**代价（不可消除）**：`cull=None` 让背面也参与光栅化，与正面做深度竞争，
斜率大的边缘有 1 LSB 抖动 —— R1 实测 `SheenCloth` 434 点、`ToyCar` 163 点
δ=1。这是双面渲染的固有代价，不是回归；R1 的 `bad_pixels` 判据（δ>2）不计入。

**基线处理**：`--freeze-baseline` 是**全量**重冻（`rm -rf snapshot` + `cp -r`），
会把 13 项漫透射超差与未入基线的 KTX/Quantized 产物一并冻进去，等于放弃
「其余资产逐字节不变」的证明。故这 5 张图**手工**从 run 目录覆盖进 `snapshot/`，
再跑一次全量确认「除这 5 项外仍逐字节一致」。

> **2026-12-13 口径更新（B1–B8 全部收尾后）**：上面「等于放弃证明」的顾虑在那一轮成立，
> 但累积到 B8 时已经反过来 —— 未冻之前的那次全量已把 **315 项与旧基线钉成逐字节一致**
> （旧基线是 B1 之前冻的），冻结之后的复跑又是 **418/418 逐字节一致**，两层证据同时在。
> 因此做了全量重冻：基线 397 → **418 项**（345 PNG + 73 GIF），旧基线备份为
> `snapshot.bak-20261213`。78 项超差逐项归因到 B1/B2/B3/B4/B5/B6/B7/P1-B，21 项新增
> 全是压缩变体出图，详见 `B8_gaussian_splatting_PLAN.md` §13。
>
> 顺带修了一个坑：`r1_capture` 曾硬编码 `target/debug/r3e.exe`，默认 `target` 损坏后
> 构建改道 `CARGO_TARGET_DIR=E:/r3e-tgt`，抓图会 345 个变体全部「启动 r3e 失败」，
> 而日志只留一句失败摘要，看着像资产问题。现按 `R3E_BIN` → `CARGO_TARGET_DIR` →
> 默认 `target` 三级优先定位，不设环境变量时行为不变。

### 验收

- `crates/r3e-asset/tests/gltf_diffuse_transmission_import.rs`：5 条（因子矩阵 / 两槽独立 /
  Teacup 的双材质 / Plant 只挂颜色图 / `Box` 全中性）
- `crates/r3e-render/tests/diffuse_transmission_contract.rs`：7 条（打包分组 / 缺省关闭 /
  `-n` 辐照只在变体里 / BtDF 顺序与守恒 / 互斥 / 强度提升 / binding 与通道），
  其中 3 条同时断言「主 shader 里不许出现这段算法」
- `shader_variants_tests`：新增 `diffuse_transmission_algorithms_live_only_in_the_variant`
  （主文件无算法 + 变体有三段），代表 key 扩到 20 位全量走 naga 校验

### 明确没做

`KHR_materials_volume` 的厚度衰减耦合。参考实现按「模型缩放在三轴的模长平均」算等效厚度，
本仓 fs 里没有模型缩放这个量；样本里也没有 volume + diffuseTransmission 的组合，
先不猜这条公式，写在这里避免下次被当成已完成。

## A-6. B2：`KHR_materials_pbrSpecularGlossiness` 导入期转换（2026-12-12）

### 为什么是「导入期转换」而不是「shader 里跑两套 BRDF」

`glTF-Sample-Renderer` 是**原生**支持：它在 `pbr.frag` 里留了
`MATERIAL_SPECULARGLOSSINESS` 分支，自己算一套 specular-glossiness 光照。
本仓不这么做 —— 全样本只有 `SpecGlossVsMetalRough` 用这个（已归档的）扩展，
为它养第二套 BRDF 要新增槽位、变体、分支，收益不成比例。

转换式（Khronos 规范线性空间，`0.04` 是介电 F0 基准）：

| 量 | 公式 | 说明 |
|---|---|---|
| `cdiff` | `diffuse.rgb * (1 - max3(specular))` | 漫反射让位给镜面 |
| `metallic` | `clamp((max3(specular) - 0.04) / 0.96, 0, 1)` | **不能省**：`specular = 1` 的纯金属 diffuse 本来就是 0，只扣不让会把光全丢掉 → 转成纯黑 |
| `baseColor` | `cdiff + specular * metallic` | 金属那部分靠 baseColor 承载 F0 |
| `roughness` | `clamp(1 - glossiness, 0.04, 1.0)` | `α = (1-glossiness)²` 与 `α = roughness²` 同构；0.04 下限与 Khronos 示例的 `clamp` 一致 |

**踩过的坑**：第一版只写了 `cdiff`，漏了 `metallic`/`baseColor` 那一半。
R1 里瓶子从「白色」变成「纯黑」—— 因为 specular 图里瓶身接近白、
`1 - 1 = 0`，而真实语义是「金属，baseColor 取 specular」。补上金属项后
SG 半边与 MR 对照组观感一致。

### 贴图合成

`diffuseTexture` 与 `specularGlossinessTexture` 是两张独立的图，而 metal-rough
要的是「RGB=baseColor / A=alpha」与「G=roughness / B=metallic」两张合成图。
逐像素在 CPU 上算，结果塞进 `TextureInfo::image` —— 渲染侧照旧走
`MeshProvider::texture` 取图，**取图路径一行不改**。

- 合成图 `has_file = false`、`filename = "<synthesized …>"`，便于 dump 时一眼认出；
- `element_id` 用 `u32::MAX` 哨兵（真贴图是 image 下标）；
- `baseColor` 图走 sRGB 编解码，`metallicRoughness` 图是线性数据（不编码）；
- 合成后标量 factor 必须回到 `1.0`（glTF 规定 `metallic = factor * tex.b`），
  否则会乘两次。

### 落点

- 新增 `crates/r3e-asset/src/gltf_spec_gloss.rs`（约 280 行）
- `gltf_material.rs`：`import_materials` 末尾调用 `apply()`（放在最后 —— 它会覆盖
  `base_color` / `metallic` / `roughness` / `base_color_texture` / `roughness_texture`，
  双写时规范要求以 SG 为准）；新增 `register_texture_for_spec_gloss`
- `gltf_import.rs`：`#[path] mod gltf_spec_gloss`
- **`r3e-render` / `shader.wgsl` 一行未改** —— 这正是选导入期转换的收益

### 验收

- `crates/r3e-asset/tests/gltf_spec_gloss_import.rs`：4 条
  - `spec_gloss_label_matches_its_metal_rough_twin`：SG 标签与美术手工配的 MR
    标签**逐字段相等**（这是模型自带的对照组，比肉眼看像素硬得多）
  - `bottle_textures_are_synthesized_into_two_new_images`：两张合成图、
    尺寸随 diffuse、`has_file=false`、factor 回中性
  - `roughness_comes_from_the_alpha_channel_of_the_spec_gloss_texture`：
    粗糙度来自 SG 图 **A 通道**，金属度来自 `max3(RGB)` 的映射（逐像素核算）
  - `assets_without_the_extension_keep_their_metal_rough_values`：零迁移锚点
- R1（`runs/20261212-134616`）：`410 → 382 逐字节一致 / 0 容差内 / 15 超差 /
  13 新增`。15 项超差 = 13 项 B1 漫透射 + **2 项 `SpecGlossVsMetalRough`**
  （glTF / glTF-Binary，各 39.3k 坏点）。除这 7 个模型外**全部逐字节一致** ——
  纯 asset 层改动，零 shader 迁移由构造成立。

### 未做（样本无此组合）

- 把 `specular` 偏离 0.04 的色相（RGB 三通道 vs 单个 metallic 标量）转成
  `KHR_materials_specular` 补偿 —— 转换必然有损，这是它的上界；
- `diffuseTexture` 缺 A 通道时的 alphaMode 推断（样本两张图都带 A=255）。

## A-7. B2：`KHR_materials_retroreflection`（2026-12-12）

### 算法真源与等价写法

参考实现（`glTF-Sample-Renderer`）只动**镜面 IBL**，直接光一行不改：

| 位置 | 代码 | 含义 |
|---|---|---|
| `material_info.glsl:351` | `factor *= texture(retroreflectionTexture, ...).r` | 通道是 **`.r`**（漫透射强度图用的是 `.a`，别串） |
| `pbr.frag:338` | `vec3 v_retro = normalize(reflect(-v, n));` | 出射光沿入射方向折回 |
| `pbr.frag:423-443` | `f_specular_retro = getIBLRadianceGGX(n, v_retro, perceptualRoughness)`，再 `mix(原值, retro, factor)` | 金属与介电两条 IBL 叶都换 |

**两次反射抵消**：`getIBLRadianceGGX(n, v_retro, ·)` 内部还要再取一次
`reflect(-v_retro, n)`，正好回到 `v` —— 净效果是「沿视线方向采环境」。
参考实现注释点明前提：`v → v_retro` 下 `n·v` 不变，所以 Fresnel / split-sum
权重可以原样复用。

本仓的等价写法（`shader_variants::inject_retroreflection`）：

```wgsl
let retro_dir = mix(v, n, roughness * roughness);                        // 粗糙度拉向法线，与正面同口径
let retro_spec = env_radiance(retro_dir, roughness) * (f0 * ab.x + ab.y); // 复用同一个 ab
specular_ibl = mix(specular_ibl, retro_spec, rr_mix);
```

**为什么只改 IBL、不改直接光**：回反射把光送回**光源**方向，定向光的「光源方向」
正是相机看不到的那一侧 —— 能进相机的只有间接光沿视线原路折回的那一份。
参考实现也是这么切的；样本（`TrafficCone`）也没有任何「直接光被回反射改亮」的预期。
另：本仓 clearcoat 只有直接光叶（`shader.wgsl:1692-1702` 叠在 `specular` 上）、
没有独立的 clearcoat IBL 叶，所以「只改 `specular_ibl`」就是全部环境贡献，不存在漏项。

### uniform 借位，不涨尺寸

`retroreflectionFactor` 没有新开 vec4：`PbrExtras::pack()` 的第 7 组
（`pbr_extras7`）原本只有 `x`（薄膜厚度下界）有含义，`y/z/w` 一直空着，正好借 `y`。
`MaterialUniform` 尺寸仍是 **1200 字节** —— 它已经被 B2 的 `tex_uv`（38 → 40 个 vec4，
+32 字节）撑到位，这一项是白拿的。

材质身份（`SceneMaterialKey`）不用改：`pbr_extras_bits` 是 8 组**全量**进 `Eq`/`Hash`，
因子不同的两份材质自动分到两个 bind group，不需要新增身份字段。

### 位宽第三次扩张

| 项 | 前 | 后 | 理由 |
|---|---|---|---|
| `UV_SLOT_COUNT` | 19 | **20** | 强度图要自己的 `KHR_texture_transform` 槽位 |
| 扩展贴图位 / binding | 14 位（14..27） | **15 位（14..28）** | `EXT_MASK` `0x3fff → 0x7fff` |
| `VariantKey` | 20 位 | **22 位** | +`RETROREFLECTION`(1<<14)、+`RETROREFLECTION_FS`(1<<21) |
| `ALL_BITS` | `0xfffff` | `0x3fffff` | 22 位刚好占满 |
| `DEGRADE_ORDER` | 15 项 | **16 项** | `RETROREFLECTION` 插在 `CLEARCOAT` 之后、漫透射之前 |
| `MAX_MATERIAL_BINDING` | 27 | **28** | 与 `EXT_SLOTS` 同源，差一个就 layout 不匹配 |

算法位（`_FS` 后缀）不占贴图槽、不进 `EXT_MASK`、不进退化顺序 —— 它由「因子 > 0」
决定，与「要不要挂图」正交（因子可以一张图都不带，照样要换采样方向）。

### 零迁移：算法只活在变体里

B1 已实测过「主文件常驻一段 `if factor > 0` 的算术」也会让无关资产差 1 LSB
（驱动重排指令 / FMA 配对变化）。所以主文件只留一行**没有读者**的锚点：

```wgsl
let rr_mix = u_material.pbr_extras7.y;   // naga 整段消掉
```

变体里再把它替换成「× 贴图 `.r`」的版本，算法片段另起一次注入
（顺序：贴图注入 → 漫透射算法 → 回反射算法，后者读的是前者的结果）。

### 落点

- `r3e-core`：`PbrExtras::retroreflection` + `pack()` 第 7 组 `y` + `is_neutral`；
  `UV_SLOT_RETROREFLECTION = 19`；`MaterialData.ext_retroreflection_texture`
- `r3e-asset`：`MaterialInfo.ext_retroreflection_texture`；`gltf_material.rs` 注册
  `retroreflectionTexture` + 槽位变换；`gltf_material_extras.rs` 读因子；
  `texture_import.rs` / `air_import.rs` / `fbx_extract.rs` 三处构造点补字段
- `r3e-render`：`ext_map_flags4.z` 挂载标志、`tex_entry(28, …)`、变体位与注入、
  `material_layout` 上限 28

### 验收

- `crates/r3e-render/tests/retroreflection_contract.rs`：7 条 —— 打包借位 /
  缺省关闭 / `flags4.z` / binding 28 / 主 shader 无算法 / 采样方向与 mix 顺序 /
  因子进身份
- `shader_variants_tests::retroreflection_appears_only_in_the_factor_variant`：
  真的生成变体比对（不挂图不采样、挂图乘 `.r`、位不置一个字不加）
- `crates/r3e-asset/tests/gltf_retroreflection_import.rs`：3 条 —— `TrafficCone`
  的 `ConeMatRetro` 因子 1.0 + 图指向 `Cone_Retro` + 槽位恒等；另外三份材质
  （specular / 全裸 / unlit）必须全中性；`Box` 资产级 `is_neutral`
- R1（`runs/20261212-141948`）：`410 → 380 逐字节一致 / 0 容差内 / 17 超差 /
  0 基线不可复现 / 13 新增`。17 项超差 = 13 项 B1 漫透射 + **2 项
  `SpecGlossVsMetalRough`** + **2 项 `TrafficCone`**（各 1131 坏点、max δ 68、
  mean 0.014）；`TrafficCone` 从「一致」移到「超差」正是这次唯一的行为变化 ——
  除这 8 个模型外全部逐字节一致，零迁移由构造成立。

### 未做 / 已知限制

- 变体里的 `env_radiance` 直接采**解析天空**。开了 HDR 探针（`u_camera.env_probe.x`）
  或平面反射（`planar_meta.x`）的场景，正面镜面走 `probe_specular` / `planar_specular`，
  回反射这一份仍走解析天空 —— 两者不完全同源。样本用解析天空，先不为此加分支；
- 规范没有给「回反射 + 漫透射」的组合语义（光既原路折回又穿过表面），样本无此组合，
  不做推断。

---

## A-8. B3：`COLOR_0` + `TEXCOORD_1`（2026-12-12）

这一批和前面几批性质不同：**B0~B2 都是「材质项 + 变体注入」，B3 动的是顶点布局本身**
（`Vertex` 72 → 96 字节、8 个顶点属性），牵连上传、管线、导入、量化、Draco 五条路径。

### 为什么 location 用 12 / 13，以及 16 格的硬上限

原计划把两项放在 location 16 / 17，实测直接崩：

```
Vertex attribute location 16 must be less than limit 16
```

`max_vertex_attributes` 是 **16 格（location 0..15）**，不是「够大就行」。
`VertexColorTest` 单模型的三个变体因此全部 `failed: screenshot`、产物 0 张。

改用 **12 / 13**：这两格是**历史遗留的空位**。扩展三十六 / 三十九 / 四十一曾把形变权重
按 `vec4` 分组走实例属性（第 `g` 组 = `12 + g`）、形状序号走 15；后来权重整体搬进
`morph_weights` storage（按实例槽位索引），`InstanceRaw::ATTRIBUTES` 只剩 5..=10，
`MORPH_WEIGHT_BASE_LOCATION` 这个常量也随之作废（本轮删除）。

| location | 用途 | 来源 |
|---|---|---|
| 0 / 1 / 2 | position / normal / uv | `Vertex` 前 32 字节 |
| 3 / 4 | joints / weights | P4 蒙皮 |
| 5..=10 | 实例：model 四列 + 色 + 元数据 | `InstanceRaw`（另一个 buffer） |
| 11 | tangent | 扩展二十一 |
| **12 / 13** | **color / uv1** | **B3** |

### 零迁移由「构造」保证，不是由「分支」

主 `shader.wgsl` 的 `VsIn` **不声明** 12 / 13 —— 布局里有、管线用不到，naga 整段丢掉。
于是不含这两项的资产拿到的顶点着色器与本改动前逐字节相同，差异为 0 是**结构性的**，
不依赖「分支恰好没走到」。

### 顶点色为什么不动片元着色器

参考实现在 `pbr.frag` 做 `baseColor *= vColor`。本仓的 `albedo` 与 `surface_alpha`
**都已经过实例色**：

```wgsl
var albedo = mdex_hue_rotate(in.color.rgb * u_material.base_color.rgb, dyn_tint_hue);
var surface_alpha = in.color.a * u_material.base_color.a;
```

所以最省的等价写法是在顶点着色器把两者乘在一起：

```wgsl
out.color = in.color * in.vcolor;
```

逐顶点乘再插值 与 先插值再乘 数学等价（实例色在一次 draw 内是常量）。
好处是**顶点色只影响 alpha 时也照样生效**（`surface_alpha` 走同一个通道），
而 fs 一行不用改 —— 少一处可能与参考实现走偏的落点。

### `texCoord` 是逐贴图属性，只能用位图

glTF 里 `baseColorTexture.texCoord` 与 `emissiveTexture.texCoord` **可以不同**：
同一份材质底色用 uv0、自发光用 uv1 是常见写法（`MultiUVTest` 正是如此）。
所以「整材质切 uv1」是错的，选择必须落到**每个采样点**上。

落法：`MaterialData.uv_set_mask` 是 20 位位图（bit i = `UV_SLOT_i` 用 uv1），
复用 `ext_map_flags4.w` —— **20 位整数在 f32 里可精确表示**，不涨 uniform
（`MaterialUniform` 已 1168 字节，B1 那轮就撑到位了）。着色器侧：

```wgsl
fn slot_uv_pick(uv0: vec2<f32>, uv1: vec2<f32>, mask: u32, slot: u32) -> vec2<f32> {
    return slot_uv(select(uv0, uv1, ((mask >> slot) & 1u) == 1u), slot);
}
```

内部仍然是原 `slot_uv`，所以 `KHR_texture_transform` 的逐槽 offset/scale/rotation 语义不受影响。
**注入顺序有要求**：`texcoord1` 必须排在 `inject_ext_sampling` 之后，否则第 3 步注入的
扩展贴图采样串（`slot_uv(in.uv, …)`）不会被一起改写。

### 只带算法位的变体不裁贴图

`material_bindings` 开头新增一条：

```rust
if key.0 & VariantKey::TRIM_MASK == 0 {
    return (0..=14).collect(); // 只带算法位：不裁贴图
}
```

`TRIM_MASK = EXT_MASK | 四张基础贴图 | PLANAR`。顶点色与第二套 UV **不挂任何贴图**，
若按「没挂图就裁掉」处理，管线 layout 的形状会与按主 layout 建的 bind group 不兼容
（wgpu 判为不同 layout 实例，直接报 binding 不匹配）。因此这两个位**刻意不参与裁剪**。

### `COLOR_0` 归一化：整数一律除以满量程

glTF 规范要求 u8/u16 的 `COLOR_0` 带 `normalized: true`，但导出器常漏写（`BoxVertexColors`
就是一例）。照 `accessor.normalized` 走会拿到 0..255 的过曝色，整块反白。所以
`gltf_quantization::read_colors` **对整数类型强制除以满量程**，与 POSITION 的
「只有在 `normalized` 时才归一化」是**两条不同的规则**（位置靠节点缩放还原尺寸，
擅自除 65535 会把模型缩成一粒沙）。

`VEC3` 补 `A=1`（`VEC4` 原样）。三条分流（float64 / 量化 / reader）与 Draco 路径都读。

### 解码入口收敛

`DecodedPrim` 扩到 8 元组 `(positions, normals, uvs, uvs1, colors, joints, weights, indices)`，
四条解码分流（Draco → float64 → 量化 → reader）整体搬进
`gltf_primitive::decode_primitive`，`gltf_import.rs` 的解码块从 54 行压到 17 行。
顺序有讲究：Draco 压缩流里没有 `COLOR_0` 之外的量化变体，但 float64 与量化的
判断必须先于 reader —— reader 会把 5130 分量直接报错。

### 验收

**R1 全量**（`runs/20261212-152251`）：

```
总计 410 | 逐字节一致 336 | 容差内 0 | 超差 61 | 基线不可复现 0 | 新增 13 | 错误 0
```

与 B2（`runs/20261212-141948`，17 超差）相比：**新增 44 项超差，回退 0 项**。
逐项核对，44 项**全部**落在带该能力的模型上，没有一个「不含 `COLOR_0` / `texCoord:1`
却变了的」资产 —— 零迁移由构造成立（不是「恰好没走到分支」）：

| 新增超差来源 | 模型 | 量级 |
|---|---|---|
| `COLOR_0` 顶点色 | `BoxVertexColors`(3) / `CompareBaseColor`(2) / `IridescentDishWithOlives`(4) / `ScatterPlant`(4) / `ScatterAnemone`(4) / `MeshoptCubeTest`(2) / `SheenWoodLeatherSofa`(2) / `VertexColorTest`(3) | 最大 `BoxVertexColors` **35.6%**（原本是灰色单色盒子，现在是彩色顶点色渐变） |
| `TEXCOORD_1` 第二套 UV | `ChronographWatch`(6) / `SheenChair`(2) / `ChairDamaskPurplegold`(2) / `CarConcept`(4) / `MorphStressTest`(4) / `MultiUVTest`(2) | 最大 `SheenChair` **10.0%**（原本靠垫上有大片黑色斑块，现在干净） |

三个抽样肉眼确认「变对了」：`BoxVertexColors` 灰→彩、`ChronographWatch` 表带从破碎错乱
→ 干净编织纹、`SheenChair` 靠垫黑斑消失。

| 项 | 结果 |
|---|---|
| `VertexColorTest`（3 变体） | 3 项超差，**0.32% / 最大差 50**；不是没生效，见下 |
| `MultiUVTest`（3 变体） | 2 项超差 **5.77% / 最大差 172** + 1 项逐字节一致（`glTF-Embedded`）；画面从「镜像的警告文字」变成「彩面压绿色 glTF logo」，与官方参考一致 |
| 契约测试 | `tests/gltf_vertex_color_uv1_import.rs`（4 条）+ `tests/vertex_color_texcoord1_contract.rs`（7 条）+ `shader_variants_tests` 真生成变体 1 条 |
| 门禁 | `cargo test --workspace` 264 个测试二进制全绿、`clippy -D warnings` 干净、`lint-size` 通过（顺带把 `pbr.rs` / `material.rs` 压回 800）、`cargo xtask verify` 全绿 |

**`VertexColorTest` 为什么只差 0.32%**：该模型底色纹理是**黑底 + 彩色对勾**
（256×256 里 92% 像素为 `(0,0,0)`），`albedo` 乘上去之后顶点色只剩对勾那几格可见。
用一次性探针把 `in.vcolor.r` 经 `VsOut` 传进片元做 `discard`（`> 0.7` 即丢弃），
画面 13% 的像素消失 —— 顶点色确实进到了片元着色器，值是**真实数据**而不是常量。
这条结论不能用「改常量颜色看画面变不变」验证（一开始就是这么试的，改了 `out.color`
毫无变化，误判成没生效，绕了一圈）。

### 未做 / 已知限制

- 顶点色按 glTF 规范是**线性**值，直接乘进线性 albedo，不做 sRGB 解码（规范如此）；
- `COLOR_0` 只有 4 分量（VEC3 补 1），没有「逐顶点 alpha 参与混合模式判定」的路径 ——
  混合/不混合仍由材质 `alphaMode` 决定；
- `texCoord > 1`（第三套及以上）warn 后按 uv1 处理：样本里没有，规范也只定义了 0/1 的语义。

---

## A-9. B4：`KHR_materials_scatter`（2026-12-12）

Draft 扩展，主张统一取代 `KHR_materials_volume_scatter` 与 `KHR_materials_diffuse_transmission`
（后者本仓已按旧草案在 B1 单独实现，两者规范上**互斥**）。三个有效属性、四份样例：

| 属性 | 缺省 | 含义 |
|---|---|---|
| `scatterStrengthFactor` | **0**（关闭） | 散射占透射能量的比例，乘 `scatterStrengthTexture` 的 **A 通道** |
| `multiscatterColorFactor` | **[1, 1, 1]** | 多重散射颜色，乘 `multiscatterColorTexture` 的 **RGB**（sRGB 颜色图） |
| `scatterAnisotropy` | 0 | 区间 **(-1, 1)**，负值是后向散射 |

**必须与 `KHR_materials_transmission` 同挂才有作用** —— 着色器把强度乘进 `transmission`
因子之后再使用，所以「写了这个扩展但没有透射」的资产逐字节不变。

### 两种模式：薄壁改表面，体积改介质

```text
薄壁（无 volume，或 thicknessFactor = 0）
  base = mix(diffuse_brdf(baseColor),
             mix(specular_btdf * baseColor, scatter_bsdf(color, g), scatterStrength),
             transmission)
  scatter_bsdf = (1/π)·color·forward    （v、l 分居两半球，forward  = (1+g)/2）
               = (1/π)·color·backward   （同半球，      backward = (1-g)/2）

体积（thicknessFactor > 0）
  表面 BSDF 不变，只往介质里加 σ_s = σ_t · ρ
```

`forward + backward = 1` 是规范的设计：`g` 只决定能量怎么在两个半球之间分。
`g = 0` 时两半球各一半，正是蜡那种「正反都透一点、正面还是自己的颜色」的观感；
`g = 0.999`（树叶、海报）几乎全走前向，只有背光时才亮。

### 体积模式：薄壁近似 + 光学深度，**没有随机游走 pass**

路线图原本写「体积要新 pass，拆两步」。实际做的是一步：**不新增 pass**，
把薄壁 BSDF 当作介质内部的散射源，用**光学深度**决定它有多强：

```wgsl
sc_vol    = 1 - exp(-thicknessFactor / σ_t)     // σ_t = 1 / attenuationDistance
sc_weight = scatterStrength · sc_vol
```

这是近似，不是路径追踪：没有物体内部的多跳扩散，`ScatteringSkull` 的眼窝、鼻腔
这种**异质结构**不会自己显出「光绕过遮挡物」的效果。换回来的是零迁移 —— 新 pass 会改
所有资产的帧结构，注入式近似只影响带该扩展的变体。

两个必须记住的坑：

1. **`attenuationDistance` 缺省 0 表示「无限 = 无吸收」**，此时 σ_t = 0、介质不散射，
   权重必须是 **0**。第一版写成 `select(1.0, 1.0 - exp(…), σ_t > 0)`，把 `ScatterAnemone`
   （`atten = 0`，原本只是纯透射）从 0.89% 顶到 6.2% —— 海葵的触手变成黑块。
   正确写法要把 `thickness <= 0` 也挡在外面：
   ```wgsl
   var sc_vol = 1.0;
   if sc_thick > 0.0 {
       sc_vol = select(0.0, 1.0 - exp(-sc_thick / max(sc_sigma, 1e-4)), sc_sigma > 0.0);
   }
   ```
2. **散射色只染透射光，不染正面漫反射**。第一版把后向项（按 `irr(n)` 采环境）加进
   `ambient_term`，等于给正面又加了一份散射色，`ScatteringSkull` 变成一块平整的青块。
   对照官方路径追踪参考图才看明白：正面仍是 `baseColor` 的青绿 + 白色漫反射，
   只有**穿过**物体的光被 `multiscatterColor` 染色。修法是按模式让位 ——
   `if sc_thick <= 0.0 { diffuse *= 1 - sc_gate; }`，体积模式不动表面 BSDF。

### 零迁移：主 `shader.wgsl` 一行散射算法都不留

与 B1 / B2 同一口径，全部走 `inject::scatter`。五处落点：

| # | 落点 | 做什么 |
|---|---|---|
| ① | `dielectric_f0` 之后 | 参数块：`sc_strength`（因子 × 贴图.a）、`sc_color`（因子 × 贴图.rgb）、`sc_g / sc_fwd / sc_bwd`、`sc_gate`（乘 transmission 与 `1 - metallic`）、`sc_vol`、`sc_weight` |
| ② | `var diffuse = kd * albedo / PI;` 之后 | 薄壁模式让出正面漫反射（体积模式不动） |
| ③ | `let radiance = …` 之后 | 直接光 BtDF：`sc_btdf = color·(fwd·dot(-n,l) + bwd·ndl)/π`；乘**正面透射率**而不是反射菲涅尔（正对背光时 `fresnel_schlick(ndv)` 趋近 1，会把透射抹成 0） |
| ④ | `ambient_term = mix(…, transmitted·through·atten, trans_mix)` | 改成 `mix(specular_btdf, scatter, scatterStrength)`：前向项乘 `through`（穿表面）与 `absorb`（Beer-Lambert），后向项两样都不乘 |
| ⑤ | `let lit = …` | 追加 `+ sc_direct`；**兼容漫透射已把该行改写成 `… * shadow + dt_btdf` 的形状**（规范互斥，但坏资产可能同挂，不能静默丢掉散射项） |

注入顺序排在 `inject::vertex_color` / `inject::texcoord1` **之前**：它插入的
`slot_uv(in.uv, UV_SLOT_SCATTER_*)` 必须被后面的 `texcoord1` 一起改写成 `slot_uv_pick`。

### 位宽第二次扩张：24 → 27 位，且位号不再等于下标

低 15 位（扩展贴图）、15..18（基础贴图）、19（planar）、20..23（各扩展算法位）已经排满，
两张散射贴图**只能排 24 / 25**，散射算法位 26。于是「下标即位号」的写法失效：

```rust
const EXT_BITS: [u32; 17] = [1 << 0 … 1 << 14, SCATTER_STRENGTH_TEX, MULTISCATTER_COLOR_TEX];
bits |= Self::EXT_BITS[i];   // 不能用 1 << i
```

`VariantKey::new` 的 `ext_flags` 因此从 `[f32; 15]` 变成 **`[f32; 17]`**；
「15 位连续」的检查断言改成「前 15 位连续 + 后 2 位跳到 24/25」。

### uniform 1296 与 `scatter_color` 缺省白

`MaterialUniform` 1200 → **1296** 字节：

| 偏移 | 字段 | 说明 |
|---|---|---|
| 576 | `scatter_color: vec4` | `multiscatterColorFactor`（线性，缺省 **白**） |
| 592 | `ext_map_flags5: vec4` | x = 强度图、y = 颜色图挂载标志 |
| 592 | `tex_uv: array<vec4, 44>` | 20 → **22** 槽（`UV_SLOT_SCATTER_STRENGTH = 20` / `UV_SLOT_MULTISCATTER_COLOR = 21`） |

`scatter_color` 缺省**必须是白不是黑**：着色器算 `sc_color = uniform.rgb × 贴图.rgb`，
黑会让「因子 > 0 但没写 `multiscatterColorFactor`」的资产把散射抹成零 —— 比不接还难查。

`MAX_MATERIAL_BINDING` 28 → **30**（两张图占 binding 29 / 30），`EXT_SLOTS` 17 项。
逐槽解析那 17 行重复形状从 `material.rs` 拆进 `material_ext_maps::resolve_ext_maps`
（一张 `[(Option<(AssetId, u32)>, ColorSpace, bool); 17]` 表 + 一个循环）；
导入侧 250 行贴图登记从 `gltf_material.rs` 拆进 `gltf_material_ext_tex.rs` ——
两个原文件都会顶穿 800 行门禁。

### 验收

**R1 全量**（`runs/20261212-164744`）：

```text
总计 410 | 逐字节一致 332 | 容差内 0 | 超差 65 | 基线不可复现 0 | 新增 13 | 错误 0
```

与 B3（`runs/20261212-152251`，336 一致 / 61 超差）对比：**新增超差 4 项、回退 0 项**，
4 项全部落在带 `KHR_materials_scatter` 的模型上。

| 变化 | 项 | 模型 | 量级 |
|---|---|---|---|
| 新增超差 | 2 | `ScatterTest` | **4.72% / 最大差 193** —— 四行面板按 `transmission` 门控透出，与官方路径追踪参考图的趋势一致 |
| 新增超差 | 2 | `ScatteringSkull` | **13.29% / 最大差 114** —— 从全黑不透变成「青绿 + 白色漫反射」的磨砂玻璃，与 README 的 frosted glass 一致 |
| 数值微增（原已超差） | 4 | `ScatterPlant` | png 6.02% → **6.14%**、gif 6.40% → **6.58%** —— 薄壁散射让叶子多透一点光 |
| **一分不变**（原已超差） | 4 | `ScatterAnemone` | png 0.8949% / gif 2.9040%，与 B3 **逐值相同** —— `atten = 0` → σ_t = 0 → 散射权重 0，仍是纯透射 |

余下 **57 项既有超差的数值全部未动**（`BoxVertexColors` 35.61%、`SheenChair` 9.99% 等逐值相同），
再加 332 项逐字节一致 —— 零迁移由「主 `shader.wgsl` 一行算法不留 + 变体注入」由构造成立，
不是「恰好没走到分支」。

| 项 | 结果 |
|---|---|
| `ScatterTest`（2 变体） | 2 项新增超差 **4.72% / 最大差 193** |
| `ScatterPlant`（4 变体） | 2 png + 2 gif 全超差 **6.14% / 6.58%**（B3 是 6.02% / 6.40%，本就因顶点色超差） |
| `ScatteringSkull`（2 变体） | 2 项新增超差 **13.29% / 最大差 114**，画面从全黑变磨砂青玻璃 |
| `ScatterAnemone`（4 变体） | 4 项与 B3 逐值相同（0.89% / 2.90%）—— 体积模式 `atten = 0` 时散射必须关掉 |
| 契约测试 | `tests/gltf_scatter_import.rs`（导入侧）+ `tests/scatter_contract.rs`（渲染侧）+ `shader_variants_tests` 真生成变体（薄壁 / 体积 / 两张贴图全开 / 与漫透射同挂） |
| 门禁 | `cargo test --workspace` 全绿、`clippy -D warnings` 干净、`lint-size` 通过（`pbr.rs` 795 行）、`cargo xtask verify` 全绿 |

### 未做 / 已知限制

- **体积模式没有扩散 pass**：不做随机游走、不做 Kulla-Conty 的 `ρ_ss` 映射（只按单次散射近似取
  `σ_s`），骨骼内部、瞳孔这类异质结构不会显出光绕射；
- 散射权重用**材质级** `thicknessFactor` 标量；屏幕空间背面深度（B-2 的 `backface_depth_tex`）
  只用于折射位移，没有进散射项；
- 与 `unlit` / `pbrSpecularGlossiness` / `diffuse_transmission` 规范互斥：`unlit` 走短路光照
  （散射自然不生效）、SG 在导入期转 metal-rough，`diffuse_transmission` 同挂时只做**形状兼容**
  （见落点 ⑤），语义未做规范级验证 —— 样本里没有这种组合；
- `scatterAnisotropy` 区间是 `(-1, 1)`，钳成 `0..1` 会把「背面亮」的材质全变成各向同性，
  故 `pbr_extras7.w` 允许负值。

---

## A-10. B5：动画采样语义 `STEP` / `CUBICSPLINE` / pointer 全路径（2026-12-12）

两件事卡在同一个结构问题上：**关键帧表装不下插值语义** —— `AnimKey` 是
`(time, TRS)`，既没有「保持到下一帧」的标志，也没有切线。

### STEP：加一个 bool，而不是把关键帧加密成台阶

`AnimTrack.step`（与 `MorphTrack.step` 同名同义）。`sample` 在二分之后直接返回左侧
关键帧，不做任何插值。

**区间判定必须左闭右开**：`t` 正好落在某个关键帧时刻时归**下一段**。写成闭区间时
`sample(0.5)` 会命中 `[0.0, 0.5]` 并返回第 0 帧 —— 整条轨道晚一帧跳变。这个 bug
肉眼几乎看不出来：动作看起来「还是对的」，只是永远跟不上节拍。

为什么不做「台阶化」（把每个 key 复制成 `t_i` 与 `t_{i+1} − ε`）：运行时仍在台阶
内部 lerp，只是把跳变提前一个 ε，等于用一个确定语义换一个数值近似，还要多付一倍
关键帧。加一个 bool 的代价是所有构造点显式声明 —— 39 处，全在测试夹具里。

### CUBICSPLINE：切线只活在导入层

规范每个采样点输出 **3 个**值（入切线、顶点、出切线），gltf crate 按 accessor 的
`count` 原样吐出 3N 个 —— 直接当线性通道读，旋转会每 3 帧跳一次。

`Channel` 按 3 分组后走附录 C 的 Hermite：

```text
h00 = 2s³ − 3s² + 1     h10 = s³ − 2s² + s
h01 = −2s³ + 3s²        h11 = s³ − s²
v   = h00·p0 + h10·td·m0 + h01·p1 + h11·td·m1
```

`m` 的单位是「值 / 秒」，所以乘区间长度 `td`。四元数逐分量求值后**必须归一化**
（不归一化会让缩放慢慢漂移）；曲线退化到零向量时退回左端点，别把 NaN 传下去。

切线进不了 `AnimKey`，所以曲线得先在**原始区间内部**加密：每段再插 3 个点
（`CUBIC_SUBDIV = 4`），5 帧 → 17 帧。加密点同时进合并时间轴，同节点的其它通道
也在这些时刻求值，否则两个通道会在同一帧里各走各的时间。

样例的切线全 0，曲线因此退化成 smoothstep：`s = 0.25` 处给 **0.15625**（不是
0.84375 —— 曲线从 p0 起步很慢），而线性给 0.25。这个数值是唯一能区分「真的走了
Hermite」与「被当线性」的判据，契约测试钉的就是它。

### 零迁移

`step = false` 且非 cubic 的轨道走的是原路径（同一份时间轴、同一份 slerp / lerp）。
实测 `CommercialRefrigerator` 的 17 帧导入结果与改动前**逐位相同**（9 位小数逐行对比）。

### 后半：pointer 的 `offset` / `scale` / 逐贴图 `rotation`

前半把 `STEP` / `CUBICSPLINE` 做进了「一条轨道 = 一个节点」的通道语义里；pointer 那半
的问题不在插值，而在**寻址**：一条 `/materials/3/normalTexture/…/rotation` 只该转
**那一张**法线图，旧实现（`gltf_rotation_anim`）连「是哪张图」都没解析，把角度当
**材质级**旋转施加到该材质的**全部**槽位 —— `AnimationPointerUVs` 里底色与金属粗糙度
于是被一起转，看起来「动了」，但动错了对象。

**导入**（`gltf_uv_anim.rs`，取代 `gltf_rotation_anim.rs`）：`UvTrack { material_index,
slot, keys: Vec<UvKey> }`，`UvKey` 是一次采样拿到的**完整**变换 `(offset, rotation,
scale)`。三条通道是三条独立 accessor、时间轴可以不同，所以在导入期就把时间轴**合并**
（并集去重），每个时刻逐个分量求值；没有对应通道的分量回落到 `MaterialInfo.slot_uv`
的静态值 —— 动画化的是属性本身（**替换**而非叠加），不回落的槽会被抹成 0 / 1。

pointer 路径有个必须踩到的坑：`KHR_texture_transform` 挂在该贴图节点**自己的**
`extensions` 对象里，路径是 `/materials/N/…/normalTexture/extensions/
KHR_texture_transform/rotation`，取「`KHR_texture_transform` 的前一段」拿到的是字面量
`extensions` —— 官方样例 103 条通道会**全部落空**。改为逐段找认识的贴图名，并先要求
路径里真的出现 `/KHR_texture_transform/`（否则 `baseColorFactor` 这类非贴图 pointer 也
会被认成槽 0）。`AnimationPointerUVs` 的 103 条通道因此收敛成 **99 条逐槽轨道 / 19 个
槽位**（4 个 `metallicRoughnessTexture` 槽各带 offset + rotation 两条通道，合成一条）。

**运行期**：`Scene::uv_anims` 逐帧采样，聚成 `material_uv_overrides`：
`(资产, 材质) → Vec<(槽, UvKey)>`。一个材质可以有多槽同时动，所以值是**列表**；
这层覆盖**每帧无条件清空**且必须在提前返回之前 —— 实例删光后还留着上一帧的值，
渲染侧就会永远读到「最后一条实例的最后一帧」。

**渲染**：完全不动布局。`MaterialUniform.tex_uv` 每槽 2 个 `vec4`（`(offset.xy,
rotation, 启用)` + `(scale.xy, _, _)`），按 `TEX_UV_OFFSET(592) + slot*32` **热写这 32
字节**即可，不重建 buffer、不重建 bind group、uniform 仍是 1296。第 4 个分量强制写
1：静态恒等槽的挂载位是 0，动画若照抄 0 就等于什么都没写。

外加一条「退场还原」：材质建缓存时把**会被动画的那些槽**的静态 `tex_uv` 抓一份
（`GpuMaterial.uv_static`），轨道消失时写回静态值。缺了这一步，动画停掉之后槽会冻在
最后一帧的偏移上 —— 比不接还难查（画面「停住了」而不是「不转了」）。

### 验收

**R1 全量（前半，`runs/20261212-173002`）**：

```text
总计 410 | 逐字节一致 329 | 容差内 0 | 超差 68 | 基线不可复现 0 | 新增 13 | 错误 0
```

相对 B4（332 / 65）**新增 2 项**，都是 `InterpolationTest` 的 GIF 变体：
**0.34% / 最大差 75**，12 帧里 8 帧有差。逐帧差异图显示品红**整块覆盖**其中一块
方块 —— 那一列正是 `Step Scale`（STEP 保持原尺寸，线性已缩掉一半）。

> 同一轮里 `CommercialRefrigerator` 的 `frame004` 也报了一次超差（0.60% / max 171）。
> 单模型复跑（`runs/20261212-174622`）**4/4 逐字节一致**，且该资产 17 帧导入结果与
> 改动前逐位相同 —— 是抓图的一次单帧抖动，不是回归。记在这里是因为「新增超差
> 全落在带该能力的模型上」这条判据容易被它误伤。

| 项 | 结果 |
|---|---|
| 契约测试 | `tests/gltf_anim_interpolation_import.rs`（9 片段齐全、STEP 保持左值、Cubic 17 帧、s=0.25 处 0.15625、四元数归一化、无关资产无 step）+ `tests/anim_interpolation.rs`（区间内部 / 关键帧时刻 / 左闭右开 / 端点钳制 / `Default` 是线性） |

**R1 全量（后半，`runs/20261212-184732`）**：

```text
总计 410 | 逐字节一致 326 | 容差内 0 | 超差 71 | 基线不可复现 0 | 新增 13 | 缺失 0 | 错误 0
```

与前半（`329 / 68`）相比 **+4 项超差、-1 项（回退）**：

| 变化 | 项 | 数据 |
|---|---|---|
| 新增超差 4 | `PotOfCoalsAnimationPointer` 的 2 变体 × {gif, png} | gif **6.07% / max 117**、png **1.31% / max 88**，差异整块落在**炭火**上（锅身与 `KHR` 字样逐像素不变） |
| 回退 1 | `CommercialRefrigerator_glTF.gif` | 已知抓图抖动项（前半文档里记过一次），本轮反而回到一致 |

`PotOfCoalsAnimationPointer` 那两条通道正是 `material#2` 的 `normalTexture` 与
`thicknessTexture` 的 `rotation`。旧行为是「材质级」：角度同时施加到该材质**所有**槽位
（连底色一起转），新行为只转这两张图 —— 差异出现在炭火上、锅身不动，正好是这条修正的
签名。`AnimationPointerUVs` 的 4 项本来就在超差清单里，逐槽施加后比例从 gif 1.72% →
**2.06%**、png 0.43% → **0.72%**（最大差仍是 207 / 209，同一批像素，只是偏移量变大）。

> 该模型上「比例变大」符合预期而不是回归：它的方块是 `baseColorTexture` 的
> offset / scale / rotation 演示（`Box001`–`Box003` = `material#10`–`#12`），旧实现
> 只接了 rotation，offset / scale 通道被整条丢弃；现在按规范把三条都施加，方块上
> 采样到的区域自然离旧基线更远。参考实现与这里还剩的差异主要来自**采样器环绕模式**
> （我们 `ClampToEdge`、参考 `REPEAT`），`offset` 跑到 [-1, 1] 时前者把边缘拉成色块
> —— 这属于贴图采样策略，不在 B5 范围内。

| 项 | 结果 |
|---|---|
| 契约测试 | `tests/gltf_pointer_uv_import.rs`（103 条 → 99 条 / 19 槽、`specularTexture` 与 `specularColorTexture` 不串槽、同材质两槽各成一条、静态基线回落、三时间轴合并、`Box` 为零轨道）+ `tests/uv_anim_contract.rs`（覆盖表按槽聚两条、实例删光后清空、循环回卷、`TEX_UV_OFFSET` 与 `offset_of!` 一致、热写与 `with_slot_uv` 同一套字段顺序、退场还原）+ `gltf_uv_anim.rs` / `uv_anim.rs` 单测 |
| 零迁移 | 无 pointer UV 通道的资产 `uv_animations` 为空表 → 不建实例、不热写、`tex_uv` 逐字节不变（R1 里除两个 pointer 模型外全部保持原状态） |
| 门禁 | `cargo test --workspace` 全绿、`clippy -D warnings` 干净、`lint-size` 通过（`material.rs` 753 行） |

### 未做

- `KHR_animation_pointer` 的**节点侧**通道（`/nodes/N/extensions/
  KHR_node_visibility/visible`，`CubeVisibility` / `LightVisibility` 各 1 条）随 B6 处理；
  材质侧的 `offset` / `scale` / 逐贴图 `rotation` 已在后半接完；
- `MorphTrack` 只有 `step`、没有 cubic：weights 的 CUBICSPLINE 样本里没有；
- 同节点三通道插值方式**不同**（translation STEP + rotation LINEAR）时，
  `AnimTrack.step` 一个 bool 表达不了，按线性处理并 warn —— 规范允许，样本里没有。

---

## A-11. B6 后半：`cameras` 核心规范（2026-12-12）

`Cameras.gltf` 之前只导入 1 个 mesh、相机整份被丢掉。现在导入层把相机读出来，**但默认
不接管渲染相机** —— 这是本批最核心的一条设计取舍。

### 为什么「只登记不接管」

glTF 的相机节点没有几何、不参与着色，它就是「作者摆出来的一个取景建议」。
16 个模型 / 32 个变体的 R1 基线全部是引擎自己的默认相机拍的；一旦导入即接管，
这 32 项的像素**全部**要重冻，而收益只是「打开 `Cameras.gltf` 时视角正好对上」。
所以链路拆成两段：导入 → 登记（零迁移），启用 → 显式一次调用。

| 段 | 代码 | 行为 |
|---|---|---|
| 导入 | `gltf_cameras.rs`（94 行） | `cameras[]` 是定义表，真正的相机是「挂了 `camera` 的节点」，**按节点展开**（同一份定义被两个节点引用就是两台）；顺序 = 节点下标升序 |
| 数据类型 | `asset_types.rs` `CameraKind` / `CameraAsset` | `Perspective{yfov_deg, aspect, znear, zfar}` / `Orthographic{xmag, ymag, znear, zfar}`；位置 + `direction`/`up`/`right` 三轴 |
| 引擎侧 | `camera.rs` `SceneCamera` | `position` / `target`（由 `direction` 反算）/ `up` / `fov_deg` / `znear` / `zfar` / `aspect: Option<f32>` / `orthographic: Option<(f32,f32)>` |
| 登记 | `scene/camera_assets.rs` | `register_asset_camera`（重名追加 `#N`：同一资产摆两次是两套取景）/ `asset_camera(name)` / `asset_camera_names()` |
| 启用 | `Scene::apply_asset_camera(name)` | 换掉 `self.camera`，其余字段不动；透视落 `Projection::Perspective`，正交落 `Projection::Orthographic{xmag,ymag}`（2026-12-13 补齐，见下） |

### 三个坑

1. **镜像方向反了会看不到东西**：glTF→引擎世界乘 `diag(1,1,-1)`，相机本地 -Z（glTF 约定，
   与灯同一个固定朝向）在引擎空间变成 **+Z**。测试断言写的是 `direction[2] > 0.9` ——
   第一版按直觉写成 `< -0.9`，相机直接朝背面。
2. **`yfov` 是弧度**：引擎相机吃角度制，导入期就 `.to_degrees()` 换算掉，别让下游猜单位。
   `aspect_ratio` 为 `None` 时**不锁死**成当前值，`apply_asset_camera` 里 `unwrap_or(self.camera.aspect)`
   保留「跟随视口」语义。
3. **正交相机不做近似**（B6 当时的决定）：`xmag/ymag` 与 `yfov` 之间没有任何换算关系，
   硬套出来「看起来像但比例全错」，比直接不生效更难查 —— 所以数据照导、启用时拒绝。
   **2026-12-13 已改为真做正交**（不再换算，而是给 `Camera` 加投影类型）：

### 验收

| 项 | 结果 |
|---|---|
| 契约测试 | `tests/gltf_cameras_import.rs`（`Cameras` 样例：透视 + 正交各一台、镜像后 `direction[2] > 0.9`、无名字退回节点路径 `node1`） |
| 零迁移 | `asset_scene_tests::asset_cameras_are_registered_but_not_applied`：装配前后 `scene.camera` 的每个字段逐一相等，`asset_camera_names()` 里有名字，`apply_asset_camera` 之后才变 |
| 门禁 | `cargo test --workspace` / `clippy -D warnings` / `lint-size`（`gltf_import.rs` 799 行）/ `doc-gate` / `cargo xtask verify` 全绿 |
| 顺带清理 | `renderer/pass.rs` 两处遗留的 `target/b3debug.log` 调试写文件块（B3 排查顶点色时留下，会每帧往磁盘写一行） |

### 未做

- 相机动画（pointer 打 `/cameras/N/…`）：样本里没有，`KHR_animation_pointer` 的相机侧通道未接。

### 正交相机的引擎侧支持（2026-12-13 补齐）

`Camera` 加 `Projection` 枚举（`Perspective` 缺省 / `Orthographic{xmag, ymag}`）。**缺省值
选透视是为了零迁移**：所有既有 `Camera` 字面量不写这个字段就还是原来的投影，不新增分支
就不会改像素。改动面是「凡是靠 `fov_deg` 反推视锥宽度的地方都要认两种投影」：

| 落点 | 透视 | 正交 |
|---|---|---|
| `Camera::projection` | `directx::perspective`（原式不动） | `directx::orthographic(-xmag..xmag, -ymag..ymag, near, far)`；`near/far` 退化先兜底（glam 在 `glam-assert` 下会 panic） |
| `frustum_slice_corners`（方向光阴影拟合） | `h = tan(yfov/2)·aspect·d` | `h = xmag`（与深度无关，矩形切片） |
| `ndc_ray`（拾取） | 原点取相机位置 | **原点必须取近平面点**：正交下所有像素方向相同，用相机位置当起点等于把屏幕位置丢掉 |
| `splat::project_covariance` | `∂(ndc)/∂z ≠ 0` 的完整雅可比 | 常数对角雅可比（无 1/z、无 z 项）→ 同尺寸 splat 不随距离缩小 |
| 场景文件 / 哈希 | 不写 `ortho` 段、不混哈希 | `ortho: [xmag, ymag]` + 哈希混入 3 个值 |
| 平面反射 / 环境探针 | 继承主相机投影 | 平面反射继承；**立方体探针永远是 90° 透视**（环境图是「从一点往四面八方看」） |

判据：`crates/r3e-core/tests/orthographic_camera.rs` 6 条（NDC 与深度无关 + 透视对照 /
阴影切片矩形 + 透视梯形对照 / 射线平行且原点逐像素偏移 + 透视对照 / splat 半宽解析值
12 px + 透视对照 / 场景 roundtrip）＋ `state_hash` / `validate` 各一条。
**R1 零迁移**：样本里没有任何场景用正交相机（`Cameras` 模型只渲 mesh）。实测全量 `20261213-123000`：418 项产物**逐字节一致 418**、零超差、零新增。

---

## A-12. B6 收尾：`KHR_materials_variants`（2026-12-12）

7 个模型 / 22 个变体带这个扩展，形态很规整：**变体名表在根部，映射挂在每个 primitive 上**。
一条 `mappings[]` 是「一个材质 + 它适用于哪些变体下标」，所以一个材质可以服务多个变体，
一个变体也可以不覆盖某个 primitive（此时用 `primitive.material` 的默认材质）。

### 数据流（三段，每段都不改默认渲染）

| 段 | 落点 | 内容 |
|---|---|---|
| 解析 | `gltf_variants.rs` | gltf-json 1.4 没有这个扩展的类型，走 `gltf_ext_json` 的原始 JSON（与 `KHR_interactivity` 同一入口）。产出**名字表** + `per_mesh[m][p][v] = Option<材质下标>` |
| 资产 | `AssetEntry::material_variants: Vec<String>` + `MaterialPart::variant_materials: Vec<Option<u32>>` | 名字在资产级只有一份，分段只存下标；分段表的长度**恒等于**变体数（全 `None` ≠ 空数组：前者是「这个变体没覆盖我」，后者是「没有变体」） |
| 运行期 | `Scene::material_variants` + `MeshPartData::variants` | `register_material_variants` / `select_material_variant(name)` / `select_material_variant_index` / `clear_material_variant`；`GpuPart::material_for(selection)` 每帧一次查表 |

### 三个坑

1. **默认绝不能选**。选中的话 32 个变体的像素基线全变，而「打开模型」这个动作本身没有
   任何「请换变体」的语义。`register_material_variants` 只登记，`selected` 恒 `None`。
2. **作用域是整个资产，不是单个物件**。分段表挂在网格上，而网格按 `MeshRef`（= 资产 + 网格下标）共享；
   两个实例各选一个变体在当前架构下表达不了（材质键在 `GpuPart` 上，是每网格一份）。
   把作用域诚实地写成「资产」比假装支持「每实例」要安全。
3. **找不到名字不能清空**。选失败时保持原选择：否则调用方无法区分「换成功了」与
   「静默回到默认材质」——后者在画面上表现为「模型突然变色」，比报错难查得多。

### 零迁移：七个资产逐个对过数

单模型 R1（`runs/20261212-205822` / `205845` / `205853` / `205859` / `205926` / `205930` / `210001`），
与 B5 全量 `20261212-184732` 的**同一行数字逐个相等**：

| 资产 | 结果 |
|---|---|
| `MaterialsVariantsShoe` | 2 变体逐字节一致 |
| `GlamVelvetSofa` | 2 变体逐字节一致 |
| `StainedGlassLamp` | 2 变体一致 + 1 新增（KTX 变体） |
| `DragonAttenuation` | 2 变体逐字节一致；另 2 个 meshopt 变体当时加载失败，**B7 前半之后已出图**（§A-13） |
| `SheenChair` | 9.986% / max 197 —— **改动前就是这两个数**（丝绒半球高光偏差，B2 起既有） |
| `ChronographWatch` | gif 9.484% / png 7.523% —— 同上，改动前逐字相同 |
| `CarConcept` | 5.075% / max 160 —— 同上，改动前逐字相同 |

> `SheenChair` / `ChronographWatch` / `CarConcept` 三项本来就在超差清单里（不是本批引入），
> 判据是「同一条记录、同一个坏点数、同一个最大差」。逐字相等才叫零迁移，容差内的近似不算。

### 验收

| 项 | 结果 |
|---|---|
| 导入契约 | `tests/gltf_material_variants_import.rs`（3 条：鞋三变体各指一材质、未覆盖分段拿到全 `None` 而非空表、无扩展资产两张表都为空） |
| 场景契约 | `tests/material_variants.rs`（6 条：登记不选、名字→序号、找不到不清空、无变体资产拒绝、清空回默认、重复登记保留首次） |
| 绘制键解析 | `mesh_cache::variant_tests`（3 条：未选保默认、选中取该槽、越界回落不 panic） |
| 装配 | `asset_scene_tests::asset_material_variants_are_registered_but_not_selected` |
| 门禁 | `cargo test --workspace` / `clippy -D warnings` / `lint-size` / `doc-gate` / `cargo xtask verify` 全绿 |

### 未做

- ~~**脚本 / UI 入口**~~：**脚本层已接（2026-12-13，§A-17.2）** —— 5 个 rhai 函数，
  名字 / 序号两种选择方式都保留「失败不改选择」的语义。**UI 面板仍未做**；
- **每实例变体**：如上，材质键在网格上，要支持得把材质键下移到实例缓冲（`InstanceRaw` 已有
  材质索引位？没有——那是一次真正的结构改动）；
- **变体 + 材质动画的组合**：`KHR_animation_pointer` 的材质侧轨道按 `(资产, 材质下标)` 绑定，
  换变体后目标材质是另一个下标，轨道不会跟着换。样本里没有这种组合。

---

## B. 材质扩展：贴图接入情况（P1-B / P1-B-2 后）

原共性根因是「扩展贴图槽只有 `t_ext_transmission` 一个」，`ext_map_flags` 里
`xyzw = transmission / thickness / anisotropy / clearcoat` 四个开关只有 `.x` 真被采样。
**现已扩到 17 个独立 binding（14..30），17 个标志全部生效**，见 §P1-B / §P1-B-2 / §A-9。

| 扩展 | 变体 | 模型 | 已接 | 未接 |
|---|---|---|---|---|
| `KHR_materials_transmission` | 85 | 37 | factor + `transmissionTexture` | — |
| `KHR_materials_scatter`（B4） | 8 | 4 | `scatterStrengthFactor` + `scatterAnisotropy` + `multiscatterColorFactor`、**`scatterStrengthTexture`（.a）、`multiscatterColorTexture`（.rgb，sRGB）** | 体积模式的**真实扩散**（现用光学深度近似，见 §A-9） |
| `KHR_materials_volume` | 57 | 26 | `thicknessFactor` 标量、`attenuationColor/Distance`、`dispersion`、**`thicknessTexture`（.g）** | — |
| `KHR_materials_clearcoat` | 31 | 13 | `clearcoatFactor` + `clearcoatRoughnessFactor`、**`clearcoatTexture`（.r）、`clearcoatRoughnessTexture`（.g）、`clearcoatNormalTexture`（切线空间法线，只扰动清漆叶）** | — |
| `KHR_materials_specular` | 20 | 10 | `specularFactor` + `specularColorFactor`、**`specularTexture`（.a）、`specularColorTexture`（.rgb）** | — |
| `KHR_materials_sheen` | 19 | 10 | `sheenColorFactor` + `sheenRoughnessFactor`、**`sheenColorTexture`（.rgb）、`sheenRoughnessTexture`（.a）** | — |
| `KHR_materials_iridescence` | 23 | 10 | `iridescenceFactor` + `iridescenceIor` + 厚度上下界、**`iridescenceTexture`（.r）、`iridescenceThicknessTexture`（.g 作 `mix(min,max,.g)` 的插值参数）** | — |
| `KHR_materials_anisotropy` | 15 | 7 | `anisotropyStrength` + `anisotropyRotation`、**`anisotropyTexture` 的 `.rg` 方向 + `.b` 强度**、切线基取自导入期补算的 mesh `TANGENT` | — |
| `KHR_materials_emissive_strength` | 17 | 6 | ✅ 完整（`gltf_material_extras.rs:18` → `pbr_extras4.z`） | — |
| `KHR_materials_ior` | 33 | 17 | ✅ 完整（`gltf_import.rs:97`） | — |
| `KHR_materials_dispersion` | 8 | 4 | ✅ 标量（`gltf_import.rs:152`） | — |

> 旧路线图把 `emissive_strength` / `iridescence` / `specular` 标成 ❌，已过时，此处更正。
> 加粗项为 P1-B / P1-B-2 新增。**B 类「贴图未接」缺口已清零**：七类扩展、12 个贴图槽
> 全部落位，清漆的三张图、各向异性的 `.rg`/`.b`、虹彩的 `mix(min,max,.g)` 均按规范通道读取。
>
> 两条**曾经误记为缺口**、实际不是的事：
> - `anisotropy` 贴图 `.rg` 给的是**切线空间内的二维旋转**，不是绝对世界方向 —— 这是规范的
>   正式定义（方向随 UV 参数化走）。此前引擎用屏幕导数 `dpdx` 造切线，导致轴向随视角漂移；
>   现已改为与法线贴图同源的 `tangent_basis(mesh TANGENT)`，两者不再各用一套基。
> - 顶点 `TANGENT` 不是「没接」：`Vertex.tangent[4]` 一直在，导入出口统一 `recompute_tangents()`
>   按 UV 补算（glTF 的 `TANGENT` 属性是可选输入，引擎不读它、自己算，见 §C）。

---

## C. 纹理坐标与顶点属性

| 项 | 变体 | 模型 | 状态 | 说明 |
|---|---|---|---|---|
| `KHR_texture_transform` | 41（17 required） | 20（9 required） | ✅ 静态 + 动画 | **P1-A 完成静态部分，P1-B / P1-B-2 扩到 17 个槽位，B1 再扩到 19 个，B4 再扩到 22 个**：逐槽位 offset / scale / rotation 进 `MaterialUniform.tex_uv`（B4 起 `array<vec4<f32>, 44>`，偏移 592，总长 **1296** 字节），着色器按 `slot_uv(uv, UV_SLOT_*)` 算 UV；B5 后半补齐 `KHR_animation_pointer` 的逐贴图 offset / scale / rotation（按槽热写这 32 字节，不涨 uniform）；`texCoord` 覆盖（UV1）仍不支持（见 `TEXCOORD_1`） |
| `TEXCOORD_1` | — | **9** | ✅（B3） | `Vertex.uv1`（`[f32;2]`，stride 88）+ 逐贴图 `texCoord` 位图。`gltf_quantization::read_tex_coords(primitive, buffers, set)` 参数化，`Attributes.uvs1` 三条分流（f64 / 量化 / reader）都读；**选谁由材质决定**：`MaterialData.uv_set_mask` 是 22 位位图（bit i = `UV_SLOT_i` 用第二套），借 `ext_map_flags4.w` 传给着色器（20 位整数在 f32 里精确可表示，不涨 uniform），`gltf_material::note_uv_sets` 把 5 张基础贴图与 17 个扩展槽的 `texCoord` 全读进来（`> 1` 时 warn 并按 uv1 处理）。着色器侧所有采样点统一过 `slot_uv_pick(uv0, uv1, mask, slot)`，内部仍是原 `slot_uv`，所以 `KHR_texture_transform` 逐槽语义不变。<br>**可见后果（`MultiUVTest`）**：官方基线是「不认 UV1 的查看器自己显出的警告文字」（资产作者故意把 `uv1.png` 除一格 logo 外全写成「Multiple UVs not supported in this viewer」）；现在采到 uv1 的正确格子，立方体每个面是**彩面压绿色 glTF logo** —— R1 该模型 2 项超差 5.77%、1 项逐字节一致（`glTF-Embedded`），与官方参考图一致 |

| `COLOR_0` 顶点色 | — | **10** | ✅（B3） | `Vertex.color`（`[f32;4]`，stride 72，缺省白 = 乘法恒等）；实测 **90 个 primitive 带 `COLOR_0`**。`gltf_quantization::read_colors` 对**整数类型强制除以满量程**（glTF 要求 `normalized: true` 但导出器常漏写，照 `accessor.normalized` 走会得到 0..255 的过曝色），VEC3 补 `A=1`。乘进管道的路径是**顶点着色器**：`out.color = in.color * in.vcolor`，`shader.wgsl` 一行没改（`albedo = in.color.rgb * base_color.rgb`、`surface_alpha = in.color.a * base_color.a` 本来就走实例色，逐顶点乘再插值与先插值再乘等价）。<br>**判据是「数据里存在非白顶点色」**（`MeshData::has_vertex_color`），不是「资产声明了 `COLOR_0`」—— 全白的顶点色乘上去逐位恒等，走主 pipeline 与走变体出图完全一样。<br>**`VertexColorTest` 的超差只有 0.32%** 不是没生效：该模型底色纹理是**黑底 + 彩色对勾**（92% 像素为黑），顶点色只影响对勾那几格；用探针把 `in.vcolor.r` 接进片元做 `discard` 可让 13% 的像素消失，已实测确认值真的送到 |

| `TANGENT` | — | — | ✅ | `Vertex.tangent[4]`（`mesh.rs:37`）；导入出口 `to_mesh_data` 统一 `recompute_tangents()` 按 UV 补算（`asset_types.rs:226`），法线贴图 / 视差 / 清漆法线 / 各向异性共用同一套 `tangent_basis`。glTF 的 `TANGENT` 属性本身不读 —— 按 UV 重算结果等价且不依赖源文件是否带该属性；morph 形状的切线增量另走一条路径（`gltf_import.rs:610`） |
| `KHR_mesh_quantization` | 10 | 7 | ✅（渲染所需属性全覆盖） | `gltf_quantization.rs`：POSITION / TEXCOORD / JOINTS / WEIGHTS / NORMAL / morph target 全部 raw 解码，经 `gltf_primitive::read_attributes` 分流。**只有 `accessor.normalized` 才归一化**（与参考实现 `accessor.js::dequantize` 同口径）：POSITION 靠节点缩放还原尺寸，擅自除 65535 会把模型缩成一粒沙。`TANGENT` 不需要——引擎按 UV 自算（见上一行）。`COLOR_0` 的整数归一化在 B3 单独走 `read_colors`（见上上行） |

---

## A-13. B7 前半：`EXT/KHR_meshopt_compression`（2026-12-12）

5 个变体（`BrainStem` 两种前缀、`DragonAttenuation` 两种前缀、`MeshoptCubeTest` 的
`glTF-Meshopt`）的**整个 bufferView 都是 meshopt 码流**，没有 fallback 数据。
批 0 之后它们是「干净报错」，本批把它们做成能出图。

### 为什么是「展开 JSON 再解析」而不是加读取分支

meshopt 的压缩单位是 `bufferView`，而 `accessor` 的 `byteOffset` 是**相对 fallback 视图**的。
如果改成在 `gltf_primitive` / `gltf_anim` / 索引读取处各自判断「这个视图压缩了」，
要改 **7 处以上**读取点，且每一处都得重复「虚拟视图 + 偏移」的逻辑，漏一处就是静默错位。

所以做在**解析之前**：`gltf_meshopt::expand` 读原始 JSON，把每个带扩展的 bufferView 解压后
按它声明的 `byteOffset` 填回 fallback 缓冲，再序列化回字节交给 `gltf::Gltf::from_slice`。
fallback 缓冲补一条**虚拟 uri** `r3e-meshopt:<下标>`，由导入器的缓冲加载段取走 ——
**不落盘、不 base64、不进 GLB**。下游（primitive / 动画 / 索引 / 蒙皮）一行不改。

> 判据：没有该扩展的资产 `expand` 返回 `None`，走原 `gltf::Gltf::open` 路径。
> 零迁移由「返回 `None`」这个构造性事实保证，不是靠像素比对赌出来的。

### 三种 mode = 三个解码器，混用一定报 `InvalidHeader`

| mode | 头 | 上游函数 | 我们的落点 |
|---|---|---|---|
| `ATTRIBUTES` | `0xA0` | `meshopt_decodeVertexBuffer` | `meshopt_vertex.rs`（自写，v0 + v1） |
| `TRIANGLES` | `0xE0` | `meshopt_decodeIndexBuffer` | `meshopt-rs::index::buffer` |
| `INDICES` | `0xD0` | `meshopt_decodeIndexSequence` | `meshopt_index.rs`（自写） |

`INDICES` 是**索引序列**（不保证三角形闭合），把它的流喂给 `decodeIndexBuffer` 会因为
头部字节不符直接 `InvalidHeader`；反过来也不行。

### 为什么顶点解码要自己写

| 候选 | 问题 |
|---|---|
| `meshopt-rs` 0.1.2 | **只支持 v0 顶点流**，样本里全是 v1（头 `0xA1`），返回 `UnsupportedVersion` |
| `meshopt-pure` 1.3.0 | 支持 v1，但 `rust-version = 1.88`，越过本仓 MSRV 1.79 |
| 自写 | 按上游 `vertexcodec.cpp` 逐句搬，v0/v1 都能覆盖；`meshopt-rs` 仍留着做 `TRIANGLES` 与三个滤镜 |

v1 相对 v0 的差异：每块多 `vertex_size/4` 字节控制字（2 位/通道：`3` = 原样、
`2` = 全零、其余选位宽表），位宽表从 `{0,2,4,8}` 扩成 `{0,1,2,4,8}`
（`ctrl==1` 用 `{1,2,4,8}`，`ctrl==0` 用 `{0,1,2,4}`），流尾部还多 `vertex_size/4` 字节
**通道表**（0 = 8 位差值、1 = 16 位差值、2 = 32 位异或 + 旋转）。

### 四个坑（每个都真实拦过一次）

1. **位编码的头部位与转义位是两个独立游标**。上游是 `byte = *data++`（每组固定 2/4/8 字节头）
   与 `data_var`（转义字节顺序取）**两个**指针；写成「一个游标逐位推流」会让第一组多吃掉
   几个字节，后面整块错位。这条错误的表现是「每个顶点第 9 字节开始歪」。
2. **`bits == 1` 的两字节各自位反转、且从高位起取**。这是 v1 唯一新增的窗口，等价于上游的
   `enc = byte >> (8-bits)` 再 `byte <<= bits`，照「逐位读 MSB」写会差一位。
3. **`deltas` 里第 `j` 个字节要取 lane `k + j`**，不是 lane `0`。四条 lane 是
   `transposed + count * j`，k 循环里线性递进；全读 lane 0 会让 u16/u32 通道只有最低字节是对的。
4. **`meshopt-rs` 的 `QUATERNION` 反滤镜把分量当 `u16` 读**。`BrainStem` 的旋转轨是
   归一化 i16 + `QUATERNION` 滤镜，负分量（如 `-222`）变成 `65314`，
   `w = sqrt(2·sf² − x² − y² − z²)` 随即恒为 0 —— **几何全对、包围盒全对、三角形数全对，
   只有骨骼塌成一团**。这条是本批最贵的坑：包围盒判据完全看不见它，靠「四元数模长必须为 1」
   才抓到。现在 `decode_quat` 按上游 `decodeFilterQuat` 自己写（`OCTAHEDRAL` 用的是 i8/i16，没问题）。

### 验收

| 层 | 判据 | 结果 |
|---|---|---|
| 逐字节 | `MeshoptCubeTest/glTF` 自带**未压缩 fallback 文件**，`cube_test_matches_fallback_file_per_view` 校验 60+ 个压缩视图，**每个字节相等**（覆盖 ATTRIBUTES × {NONE, OCTAHEDRAL 8/16, QUATERNION, EXPONENTIAL, COLOR 8/16}、TRIANGLES/INDICES × 步长 2/4、v0 与 v1） | ✅ |
| v0 交叉 | `v0_vertex_streams_match_meshopt_rs`：同一批 v0 顶点流与 `meshopt-rs` 逐字节相等（自写解码器的独立对照） | ✅ |
| 模长 | `quaternion_filtered_streams_stay_unit_length`：全部四元数模长偏差 < 2e-3（符号错的判据） | ✅ |
| 拓扑 | `brain_stem_matches_its_uncompressed_variant` / `dragon_attenuation_matches_its_uncompressed_variant`：三角形数一致、包围盒误差 < 1e-3（顶点数不同是 gltfpack 去重/重排的**合法**结果） | ✅ |
| 动画语义 | `brain_stem_animation_survives_meshopt`：同一 wall-clock 时刻采样，两侧共有的节点四元数 `|dot| > 0.98`（两变体帧率不同，1309 vs 1048，只比插值结果） | ✅ |
| 零迁移 | `assets_without_meshopt_are_untouched`：不带扩展的资产 `expand` 返回 `None` | ✅ |
| 像素 | R1 单模型：`BrainStem` 8 一致 / **0 超差** / 4 新增；`DragonAttenuation` 2 一致 / 0 超差 / 2 新增；`MeshoptCubeTest` 0 一致 / 2 超差（`28295 / 1.0234% / max 51` 与 `7745 / 0.8404% / max 51`，与 B5 全量**逐字相同**，既有偏差）/ 2 新增 | ✅ |

> 「新增」= 基线里本来没有这些产物（它们此前加载失败），不是回归。
> `BrainStem` 的 meshopt 变体渲染后与 glTF 变体几乎一致，差别只在 gltfpack 合并了 10 个
> primitive（draw 59 → 49）与 30fps 重采样。

### 明确没做

- **KTX2**：由 B7 后半（§A-14）补齐，本节的 meshopt 工作到此收口。
- **`EXT_meshopt_compression` 的 GLB 形态**：目前 GLB 里的 meshopt 显式拒绝
  （需要先改写 GLB 的 chunk 布局，样本里没有这种组合）。
- **流式 / 零拷贝**：展开后在内存里多一份完整 fallback 缓冲（`BrainStem` ~1.3 MB），
  换取「下游一行不改」，对当前资产规模不是问题。

---

## D. 核心规范 / 运行时

| 项 | 影响 | 状态 | 证据 |
|---|---|---|---|
| `alphaMode: BLEND` | 水面、玻璃、半透片 | ✅（P0） | `MaterialData.alpha_blend` → `MeshCache::mesh_declares_blend` → 半透明段；贴图 alpha 已由 `surface_alpha` 覆盖 |
| `cameras` | 16 个模型（32 个变体） | ✅ 导入 + 登记 + 两种投影都能启用（B6 后半 / 2026-12-13 补正交） | `gltf_cameras.rs` 按 `nodes[].camera` 展开定义表 → `CameraAsset`（透视 / 正交双形态）；`asset_cameras.rs` 登记进 `Scene::asset_cameras`，**默认不改渲染相机**，启用要显式 `Scene::apply_asset_camera(name)`。正交按 `Projection::Orthographic{xmag,ymag}` 原样落地，不做 `yfov` 换算。详见 §A-11 |
| `KHR_materials_variants` | 22 变体 / **7 模型** | ✅ 导入 + 登记 + 显式切换 + **脚本入口（2026-12-13）** | 名字表 `AssetEntry::material_variants`，分段表 `MaterialPart::variant_materials`（长度恒等于变体数）；运行期 `Scene::material_variants` → 渲染侧 `GpuPart::material_for(selection)` 每帧查表，**不重建网格 / 不重建材质缓存**。脚本层 5 个函数（`material_variants` / `select_material_variant{,_index}` / `clear_material_variant` / `selected_material_variant`），路径走 `AssetId::from_path` 归一化。默认不选，7 个资产的 R1 记录与改动前逐字相等。详见 §A-12 / §A-17.2 |
| `EXT/KHR_meshopt_compression` | 5 个变体 / **3 模型** | ✅（B7 前半，2026-12-12） | 解压在 `gltf::Gltf::open` **之前**完成：压缩 bufferView 按声明偏移填回 fallback 缓冲、补虚拟 uri `r3e-meshopt:<下标>`，下游读取点一行不改。三种 mode 三个解码器（`ATTRIBUTES` 自写 v0+v1、`TRIANGLES` 用 `meshopt-rs`、`INDICES` 自写序列解码），四种滤镜（`QUATERNION` 与 `COLOR` 自写——`meshopt-rs` 的 QUATERNION 按无符号读分量，`w` 会恒为 0）。`MeshoptCubeTest` 的 60+ 个视图与官方 fallback **逐字节相等**。详见 §A-13 |
| `KHR_texture_basisu` | 7 变体 / **6 模型** | ✅（B7 后半，2026-12-12） | `gltf_ktx2::is_ktx2` 按魔数分流，`basisu` 纯 Rust 转码到 RGBA8（UASTC + Zstd 与 ETC1S + BasisLZ 都能解）。只取 level 0、不做 gamma 变换、失败降级成空槽；`basis-universal*` / `ktx2-rw` 都是 C++ 绑定，`ktx2` 只有容器没有转码，所以依赖面只剩 `basisu` 一个。详见 §A-14 |
| `KHR_animation_pointer` 覆盖度 | 10 变体 / **5 模型** | ✅ **108 / 108 全覆盖**（B5 后半 + B6 前半） | 每个变体 **108 条 pointer 通道**，构成与实测（`AnimationPointerUVs` 103 + `AnimatedColorsCube` 1 + `PotOfCoalsAnimationPointer` 2 + `CubeVisibility` 1 + `LightVisibility` 1）：<br>· `baseColorFactor` **1 条 ✅**（`gltf_color_anim.rs:85`）<br>· `/…/KHR_texture_transform/{offset,rotation,scale}` **105 条 ✅**（B5 后半）：`gltf_uv_anim.rs` 按路径里的贴图名映射到 `UV_SLOT_*`，`AnimationPointerUVs` 103 条收敛成 **99 条逐槽轨道 / 19 个槽位**，`PotOfCoalsAnimationPointer` 2 条各转各的（法线 / 厚度）<br>· `/nodes/N/extensions/KHR_node_visibility/visible` **2 条 ✅**（B6 前半）：`gltf_visibility_anim.rs` 按 `/nodes/N` 寻址，布尔 accessor（`UNSIGNED_BYTE`）按 `!= 0` 判定，`Scene::visibility_anims` 逐帧 STEP 写回节点 / 灯的强度基线<br>· `/extensions/KHR_lights_punctual/lights/N/intensity` **样本内 0 条**，**已接（2026-12-13，样本外）**：见下方「灯强度动画」 |
| 动画 `CUBICSPLINE` | 1 个模型（`InterpolationTest`） | ✅（B5，2026-12-12） | 切线只活在导入层：每个采样点 3 个值按 `(in, 顶点, out)` 切分，Hermite 求值（`m` 单位是「值/秒」，乘区间长度），四元数逐分量求值后归一化。`AnimKey` 装不下切线，所以**在原始区间内部加密**（每段 3 个内点，5 帧 → 17 帧），加密点同时进合并时间轴。详见 §A-10 |
| 动画 `STEP` | 3 个模型（`CubeVisibility` / `InterpolationTest` / `LightVisibility`） | ✅（B5 + B6 前半） | `AnimTrack.step` + `sample` 分支，区间**左闭右开**（写成闭区间会让整条轨道晚一帧跳变）；`InterpolationTest` 的 Step 片段已按参考语义出图。`CubeVisibility` / `LightVisibility` 的 STEP 走 `KHR_node_visibility` 的 pointer 通道，B6 前半接完（见 §A-3） |
| `sparse` accessor | 1 个模型 | ⚠ | 实测 `SimpleSparseAccessor` 可导入（走 gltf crate reader）；但量化/JSON 回退等**自建 raw 读取路径不覆盖 sparse**，未做等价性验证 |
| morph targets | 4 个模型（`AnimatedMorphCube` / `MorphPrimitivesTest` / `MorphStressTest` / `SimpleMorph`） | ✅ | `gltf_import.rs:435` `assemble_morph`（调用点 683） |
| skinning | 8 个模型 | ✅ | `shader.wgsl` `u_joints` |
| `EXT_mesh_gpu_instancing` | 2 变体 / **1 模型**（`SimpleInstancing`） | ✅ | `gltf_instancing.rs`（阶段 C3），旧路线图标 ◐ 已过时 |
| `EXT_texture_webp` | 5 变体 / **4 模型** | ✅ | `gltf_strict_repair.rs:117` 提升 source + `image` 开 webp |
| `KHR_gaussian_splatting` | **0 资产**（样本内一个都没有） | ✅ **B8-a / B8-b / B8-c 全部完成（2026-12-12 / 12-13）** | 唯一零样本项：153 个模型 `grep gaussian` 0 命中，官方 Sample-Assets 目录也没有 splat。`gltf_splat.rs`（628 行）从原始 JSON 读带前缀属性 + 8 条校验（kernel / projection / sorting / colorSpace / SH 阶数 / mode / 负 scale / opacity 越界 / 非单位四元数），产出 `AssetExtensions::splats`（默认空）。渲染侧是**独立 splat pass**（实例化 quad + 片元高斯 + 3σ 截断 + 预乘前向合成，`LoadOp::Load` 写 HDR、无深度附件），投影与 SH 求值全在 `r3e_core::splat` 的 CPU 侧，合成顺序按规范「先混合、后解码」（独立目标 + resolve）。判据 **54 条**（导入 11 + 核心 19 + 收集 9 + headless GPU 5 + 着色器/布局 10），夹具 15 个，见 §A-15 / §A-16 与 `B8_gaussian_splatting_PLAN.md` |

---

## E. 语义错位：本仓有自有实现，但不是该扩展的读取路径

这三项容易被误判为「已支持」，实际 glTF 数据根本进不来：

| 扩展 | 本仓现状 | 后果 |
|---|---|---|
| ~~`KHR_lights_punctual`~~ | **已接（P1-C）**：导入层读扩展、运行时装配进自有方向光/点光系统 | 不再是错位项 |
| ~~`KHR_texture_transform`~~ | **已接（P1-A）**：glTF 导入层逐贴图槽位读扩展，场景材质侧的 `uv_scale` / `uv_offset` / `uv_rotation`（`scene_material.rs:252-259`）仍只服务脚本 API | 不再是错位项 |
| ~~`KHR_materials_variants`~~ | 本仓 `variants` 指地形 / patch 变体（**已接：B6 收尾 + 2026-12-13 脚本入口**，见 §A-12 / §A-17.2） | 不再是错位项 |

---

## F. 按影响面排序（补哪个最值）

> **2026-12-13**：B 系列（B0–B8）全部完成后，本表**除 `P3` 一行外全部已完成**。划掉的行
> 保留下来，是为了留下「当初为什么按这个顺序排」的依据；只剩 P3 那三项是真没做的。
>
> 本表还有一个**盲区**值得记下来：它只统计「扩展」，于是**基础贴图的标量包装器属性**
> （`normalTexture.scale` / `occlusionTexture.strength`）从来没进过任何一行 ——
> 不是「排后面」，是**根本没被看见**。2026-12-13 查缺补漏时才发现（19 个模型在用），
> 已补齐，见 §A-18。同理，逐贴图采样器（`samplers[]` 的 wrap / filter）也一直在表外，
> 它是目前剩下最大的一块，见 §A-18.6 与路线图 §5.1。

| 优先级 | 项 | 理由 |
|---|---|---|
| ~~P0~~ | `KHR_draco_mesh_compression` | **已完成** |
| ~~P0~~ | `KHR_materials_unlit` | **已完成** |
| ~~P0~~ | `alphaMode: BLEND` | **已完成** |
| ~~P1~~ | 扩展贴图第二槽位（clearcoat / thickness / specular / sheen / iridescence / anisotropy） | **已完成（P1-B + P1-B-2）**：12 个独立 binding（14..25）、17 位变体 key、预算超限按序降级；实测单材质最多 3 张扩展贴图（8 例），3 + 6 基础图 = 9 仍在 12 以内，降级路径未触发。clearcoat 的三张图、anisotropy 的 `.rg/.b`、iridescence 的 `mix(min,max,.g)` 均已落地，各向异性切线基也统一到 mesh `TANGENT` |
| ~~P1~~ | `KHR_texture_transform` 的 offset/scale + per-texture | **已完成静态部分（P1-A）** |
| ~~P1~~ | `KHR_lights_punctual` | **已完成（P1-C）** |
| ~~P1~~ | **压缩变体的 panic 兜底**（basisu / quantization） | **已完成（批 0，2026-12-12）**：`repair_texture_sources` 提升 basisu 的贴图 source；量化属性走 raw 解码。16 个失败变体里 11 个能加载，剩下 5 个 meshopt 变体是**干净报错**（不再 panic），要出图得真解压（P3） |
| ~~P2~~ | `KHR_materials_diffuse_transmission` | **已完成（B1，2026-12-12）**：5 模型、33 + 31 处贴图全部接上，见 §A-5 |
| ~~P2~~ | `COLOR_0` 顶点色 + `TEXCOORD_1` | **已完成（B3，2026-12-12）**：`Vertex` 72 → 96 字节、location 12/13、逐贴图 20 位位图，见 §A-8。`MultiUVTest` 从「每面都是镜像的警告文字」变成「彩面压绿色 glTF logo」 |
| ~~P2~~ | `KHR_materials_scatter` | **已完成（B4，2026-12-12）**：薄壁模式按规范改表面 BSDF；体积模式用薄壁近似 + 光学深度权重，**不新增 pass**（零迁移由构造保证）。4 个模型，`ScatteringSkull` 从全黑变磨砂青玻璃，见 §A-9 |
| ~~P2~~ | `KHR_node_visibility` | **已完成（B6 前半，2026-12-12）**：3 模型、2 required；静态部分沿父链折成有效值，动画部分按 pointer 的 `/nodes/N/…/visible` 逐帧 STEP 写回，灯用「强度 0 / 基线」表达不亮。与 `STEP` 插值一起做的，见 §A-3 |
| ~~P2~~ | `KHR_materials_variants` | **已完成（B6 收尾，2026-12-12）**：导入期读变体名表 + 每个分段的映射，运行期按名字/序号显式切换，**不重建网格 / 不重建材质**；默认不选，7 个资产 R1 与改动前逐字相等。**脚本入口 2026-12-13 补齐**（5 个 rhai 函数，见 §A-17.2），见 §A-12 |
| ~~P4~~ | `KHR_gaussian_splatting` | **已完成 a/b/c（2026-12-12 / 12-13）**：样本内 **0 个资产**，所以它**对非 splat 产物一个像素都不影响** —— 收尾后的全量重冻得到 418 项、复跑 **418/418 逐字节一致**（方案 §13）。做它的理由是**换渲染范式**（点云光栅化 + 顺序相关合成），与补一个材质扩展不是一个量级。导入 + 渲染 + SH 1–3 阶 + 两种 `colorSpace` 全部落地（§A-15 / §A-16），验收靠自建夹具与跨实现对账而非 R1 |
| P3 | `EXT_lights_image_based`、KTX2 的 GPU 直传与 mip 链 | 用例少、已废弃，或属「压缩格式解码」这一整块工程（要引 Rust 的 ktx2 解码器）；注意 panic 兜底（P1）与「真正解压」是两件事，前者只是不崩。**已落地从本行移出**：`pbrSpecularGlossiness`（B2）、`CUBICSPLINE`（B5）、`cameras`（B6 后半导入 + 登记；**正交相机的引擎侧 2026-12-13 已补**）、`KHR_materials_variants`（B6 收尾，导入 + 登记 + 显式切换；**脚本层 2026-12-13 已接**）、**`meshopt` 解压（B7 前半，三种 mode + 四种滤镜，5 个变体全部出图）**、**`basisu`/KTX2 解压（B7 后半，UASTC 与 ETC1S 都解，贴图不再缺失）**、**灯强度动画（2026-12-13，样本外，§A-17.1）** |

---

## G. `docs/未完成` 现有 20 份文档的处理建议（2026-12-13 复核）

| 文档 | 建议 |
|---|---|
| `B8_gaussian_splatting_PLAN.md` | **可归档（2026-12-13）**：B8 的方案与实施记录（§1–§13）。§12.6 的两条边界（跨组顺序 → 切连续段、`lin_rec709_display` → 独立显示域）都已落地，结论已并入 §A-15 / §A-16 / §A-17 |
| `全套glTF渲染对齐路线图.md` | **活跃**：B 系列的顺序与算法对照真源。B0–B8 已全部收尾，§5 收拢了「之后还剩什么」 |
| `glTF-Sample-Renderer能力差距与路线图.md` | **已被本文取代**；其中 6 项状态过时（emissive_strength / iridescence / specular / mesh_quantization / webp / animation_pointer / EXT_mesh_gpu_instancing） |
| `PotOfCoals_官方截图与Viewer渲染对比分析.md`、`锅口遮挡渲染核心_问题诊断与方案.md` | **部分闭环，暂不归档**：煤炭不可见已修（`0e62d3d`，资产材质的 transmission 也进半透明段）；但锅口仍黑 —— 折射采样的 snapshot 里该处本就没有煤炭几何，是绘制顺序问题；单面铜锅内壁的暗边也还在。两文记录的「后续待对齐项」仍然有效 |
| `扩展贴图接齐_实施设计.md`、`扩展贴图接齐_架构对照与方案.md` | **已全部实施**（B 类「贴图未接」缺口在 P1-B-2 后清零），结论已并入本文，可归档 |
| `RiggedFigure_*`（3 份）、`asset3d与当前项目_glTF加载渲染核心区别.md` | 调查已完结，结论并入本文 D 类 |
| `AnimatedColorsCube_GIF差异调查.md`、`GIF动画修复_方案C备选归档.md` | **部分闭环**：emissive 被乘 0 已修（`cf6f0a8`），GIF 从「仅 5/12 帧不同」到 12/12 帧各不相同；但文中「修复 1：UV 水平镜像」的结论**已被撤销**（`0d5d15d` 删掉了 `1.0 - uv[0]`，真因判错），归档前须在文首加这条批注，否则会误导后人。剩余「emissive 偏暗 / 锅口黑」属调色与透射 snapshot 限制，不阻塞归档 |
| `M2_PLAN.md`、`M2_F_PLAN.md`、`M2_PROPOSAL_CAPABILITY_SLOTS.md` | 计划类，保留 |
| `R1全资产截图抓取方案.md`、`AIR文件导入与截图验证报告.md`、`引擎能力建设方案.md`、`阶段A_严格校验解锁样例详解.md` | 保留（工具链 / 方案基线）。R1 那篇已在文首加「2026-12-12 现状批注」：产物改为 `runs/<ts>/`、新增 pixel diff 与基线锁相位 |
| `DiffuseTransmissionPlant` 被切开问题 | **已闭环并成文**：`docs/已完成/DiffuseTransmissionPlant_双缺陷归因.md`，结论摘要见 §H |

---

## H. 附：DiffuseTransmissionPlant「被切开」——已闭环

原记录的两个缺陷**都已修复并归档**，详见 `docs/已完成/DiffuseTransmissionPlant_双缺陷归因.md`。
这里只留结论与指针，避免两处说法漂移：

| 现象 | 真实根因 | 修复 |
|---|---|---|
| 花盆正面一片黑斑，看着像缺口 | **不是**剔除、不是法线、不是 AO、不是阴影：是 glTF UV 在导入时被水平镜像（`0c819ad` 引入的 `1.0 - uv[0]`），图集材质因此采样到图集另一块（黑环区） | `0d5d15d` 删掉该翻转；契约 `tests/gltf_uv_import.rs` 钉住不对称 UV 原样保留、源码级禁止再出现 `1.0 - uv[0]` |
| 土壤与叶片飘在盆口左上方 | 顶点在导入期已烘焙节点平移，`attach_unskinned_meshes` 又把同一份 TRS 乘了一次（双变换） | 局部 TRS 取「关节世界⁻¹ × 挂载前网格世界」，静止时相消、动画时随关节走；落点 `r3e-runtime/src/asset_attach.rs`，契约 `tests/attach_compensation_contract.rs` |

两点方法论教训（归档文档里有完整归因链，这里留摘要）：

1. **「正面被剔除」这个判断从一开始就是错的**：关掉剔除 + 着色器染 `front_facing` 后，
   盆身**没有**背面像素、全是正面。绕序/剔除这一支根本不成立 —— 见上文「已排除」一节。
   真正的变量只剩「导入器改过 UV」。
2. **判据要用官方参考图，不能用「看起来顺眼」**：当初那次 UV 翻转是为了让 `KHRONOS`
   字样「看起来正向」，代价是图集材质整体错区。

该现象与 `KHR_materials_diffuse_transmission` 缺失**无关**（那只影响透光观感，
仍列在 §A 未接清单里）。

---

## A-14. B7 后半：`KHR_texture_basisu`（KTX2）（2026-12-12）

批 0 起，这 5 个变体（`AnisotropyBarnLamp` / `ChronographWatch` / `FlightHelmet` /
`StainedGlassLamp` / `CarConcept` 的 `glTF-KTX-BasisU*`）一直是「几何完整、贴图全缺」：
`image` crate 没有 KTX2 解码器，而 KTX2 里的 ETC1S / UASTC 码流也不是任何标准 GPU 格式。
本批把它们解到 RGBA8。60 个 `.ktx2` 文件实测是 **36 个 UASTC+Zstd、24 个 ETC1S+BasisLZ**，
两条码流都要支持。

### 依赖选择：只有一条满足「纯 Rust + MSRV 1.79」

| 候选 | 结论 |
|---|---|
| `basis-universal` / `basis-universal-sys` / `basisu_c_sys` | 都是 C/C++ 绑定（`cc` / `bindgen`），违反仓内硬约束 |
| `bevy_basisu_loader` / `ktx2-rw` | 内部同样包 `basis-universal-sys` |
| `ktx2` crate | **只有容器解析**，没有转码；transcode 特性要靠 `basis-universal-sys` |
| **`basisu` 0.1** | **纯 Rust**（UASTC / ETC1S / BasisLZ 全自写，Zstd 走 `ruzstd`），`rust-version = 1.73` ✓ |

只用到它的一个出口：`transcode(0, TargetFormat::Rgba32, DecodeFlags::NONE)`。
不走 GPU 目标格式（BC7/ETC/ASTC）是**有意的边界**：管线里的贴图最终都是 `TextureImage`
（RGBA8），直接用压缩纹理要连带改 `TextureImage`、mip 生成、`image` 回退路径与渲染侧采样，
是另一件事（见「明确没做」）。

### 接入点：按魔数分流，一个分支覆盖两种来源

`gltf_material::decode_image` 与 `fbx_extract::decode_image_bytes` 各加一个前置分支：

```
if bytes.starts_with(b"\xABKTX 20\xBB\r\n\x1A\n") { gltf_ktx2::decode(bytes) } else { image::load_from_memory(bytes) }
```

为什么判魔数而不是扩展名：`KHR_texture_basisu` 允许把 KTX2 **内嵌在 bufferView** 里
（`CarConcept/GLB` 就是这样），此时根本没有文件名；外部 `.ktx2` 也可能被改名。
魔数是唯一可靠信号，且「不是 KTX2」时零成本（12 字节比较）。

### 三个取舍

1. **只取 level 0**。KTX2 可以带完整 mip 链，但样本里 UASTC 那 36 个文件都只有 1 层，
   而引擎的贴图接口不收 mip（`TextureImage` 只有一层）。要 mip 得先扩 `TextureImage`
   与渲染侧采样，属独立工程。
2. **不做 gamma 变换**。Basis 码流存的是**编码后**的值：sRGB 贴图转出来就是 sRGB 值，
   与 `image` crate 解 PNG 得到的值域一致。在这里「顺手线性化」会让所有 KTX2 变体
   比 PNG 变体暗一大截 —— 这是最容易犯而又最难归因的错。
3. **失败降级成 `warn` + 空槽**，不 panic、不中断导入：贴图解不出来时模型照常出图
   （走纯标量材质），与批 0 的口径一致 —— 宁可少一张贴图，不要整条资产失败。

### 验收

| 层 | 判据 | 结果 |
|---|---|---|
| 两种码流 | `gltf_ktx2::tests::两种码流都能解出非空像素`：ETC1S+BasisLZ（`band_occlusion`）与 UASTC+Zstd（`AnisotropyBarnLamp_basecolor`）都要出图，且**非纯黑像素 > 99%**（帧头错、码本没读对都会退化成全黑） | ✅ |
| 与原图对账 | `gltf_ktx2::png_tests::ktx2_matches_sibling_png`：与**同模型的 PNG** 逐像素比。UASTC 容差 `max ≤ 24 / mean ≤ 1.0`（实测 20 / 0.48）；ETC1S 容差 `max ≤ 128 / mean ≤ 3.0`（实测 109 / 1.61）。两者容差不同不是拍脑袋：ETC1S 是低码率有损，细节纹理上单点差本就上百；而**通道互换或块错位会让平均值直接到几十**，所以平均值才是「整张图有没有解对」的判据 | ✅ |
| 导入契约 | `gltf_compressed_import::basisu_variants_import_with_textures`：4 个变体（含 `CarConcept/GLB` 的内嵌 KTX2）几何完整 + **过半贴图真的解出** + 每张图 `is_valid()`。<br>这条**判据翻转过**：批 0 时它断言 `textures.is_empty()`（那时解不了，留空才对），现在反过来了 —— 留着旧断言等于把正确行为判成回归 | ✅ |
| 像素 | R1 单模型：`AnisotropyBarnLamp` 2 一致 / 0 超差 / 1 新增；`FlightHelmet` 1 一致 / 0 超差 / 1 新增；`StainedGlassLamp` 2 一致 / 0 超差 / 1 新增；`ChronographWatch` 0 一致 / **6 超差（全是非 KTX2 变体的既有偏差 9.4835%/181 与 7.5233%/187，B6 时就是这两个数）** / 2 新增；`CarConcept` 0 一致 / **4 超差（既有 5.0749%/160）** / 2 新增（`GLB` 与 `glTF-KTX-BasisU-Draco`） | ✅ |

> 「新增」= 这些变体此前抓不出图（贴图 `.source` 缺失），基线里没有它们。
> `CarConcept` 的 `glTF-JPG` 首次跑出 12.3733%/254，**复跑回到 46782/5.0762%/160**
> （与 B5 全量逐字相同）—— 抓图抖动，不是本批引入。

### 明确没做

- **GPU 压缩格式直传**：不转 RGBA8，直接把 BC7/ASTC 块上传给 GPU。省显存省 CPU，
  但要改 `TextureImage`、mip 生成、渲染侧采样与回退路径，属独立工程。
- **mip 链**：见上，只取 level 0。
- **`.basis` 容器**：`KHR_texture_basisu` 规定用 KTX2；`basisu` 也支持 `.basis`，但样本里没有，
  接入面就按 KTX2 魔数收口。
- **UASTC HDR / XUASTC**：`basisu` 支持，但 glTF 贴图管线是 LDR RGBA8，样本也没有。

---

## A-15. B8-b：`KHR_gaussian_splatting` 的渲染（2026-12-13）

§A 表里这一项是**唯一零样本**的扩展（153 个模型 `grep gaussian` 0 命中），
所以这一节写的不是「样本里哪几个变体出图了」，而是「在没有样本的前提下怎么证明画对了」。

### 分工：数学在 CPU，着色器只剩三次运算

`crates/r3e-core/src/splat.rs` 承担全部投影数学，`splat.wgsl` 只做
「quad 展开 / `exp(-0.5·dᵀAd)` / `w < exp(-4.5)` 丢弃 / 输出预乘 `(c·α, α)`」。

这不是偷懒，是判据决定的：**quad 尺寸（3σ）与丢弃阈值必须同源**。
两者分居 CPU 与 GPU 时，任何一个跑偏都会在椭圆边缘留下硬切口或空边，
而且只能靠肉眼看图发现。放在 CPU 上，一条单元判据就能把它们钉在一起
（`the_three_sigma_boundary_carries_exactly_the_cutoff_weight`）。

投影链路：`Σ = R·diag(s²)·Rᵀ` → 节点变换传播 `L·Σ·Lᵀ` → 视图旋转 → 透视雅可比
（`ndc = (p00·x/(-z), p11·y/(-z))`，`J` 的 `∂/∂z` 项是 `p00·x/z²`）→ 像素缩放
（乘 `w/2`、`h/2`）→ 2×2 的逆协方差 + 特征值定半边。

### 数据流：三个 crate 的边界

`splat` 的数据类型原来在 `r3e-asset::asset_types`，**搬到了 `r3e_core::splat`** ——
`r3e-render` 的 allow 表只有 `r3e-core`（`xtask/dep_rules.json`），而 splat 要经
`MeshProvider` 传给渲染层。`r3e_asset` 侧只留一行 `pub use`，既有路径与判据零改动。

`MeshProvider::mesh_splats` 返回**切片**而不是 `Vec`：渲染层每个可见节点每帧问一次，
`Vec` 会让「没有 splat 的资产」（即全部 153 个模型）在热路径上白分配。默认实现 `&[]`，
四个既有实现（FBX / 程序化 / 物理 / 拾取）一行都不用改。

`SplatCloud` 加 `mesh: u32`：一个资产里可能只有某个 mesh 的某个 primitive 带这个扩展，
只按资产取会让同资产的其他 mesh 跟着画一遍。资产侧在导入末尾按 `mesh` **稳定排序**，
渲染侧 `partition_point` 二分出连续一段。

### 排序：分桶是真的

超过 50k 条时切 1024 个等距桶，桶间远→近、桶内保持原序（计数排序两遍，仍 O(n)），
打一条 warn 注明「分桶，桶内未排序」。判据用可注入的 `full_limit` 强制走这条路径，
断言「远桶先出、同桶内保持原序」+「桶序号单调不增」。

**不退回「不排序」**：splat 的合成是顺序相关的，不排序会让整片重叠区出现错误遮挡，
而且看不出是故意的降级。

### 合成式读反会导致什么（实测踩到）

`C = Σ c_i·α_i·Π_{j<i}(1−α_j)` 里的 `j<i` 指的是「比 `i` **更近**（更晚画）的那些」，
所以手算时必须**从最后画的往回走**累加透射积。第一次写判据时顺着画序累加，
像素结果只有期望的一半（`0.25` vs `0.5`），而 GPU 侧一直是对的 ——
`src = One, dst = OneMinusSrcAlpha` 按远→近画，本来就给出正确的 over 合成。

### 验收（22 条）

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-core::splat_tests` | 14 | 3σ 半边解析值（`3·138.564` px，±0.5%）、长短轴 1:0.25 → 逆方差比 **16**、旋转 90° 主轴换向、3σ 边界权重恰为 `exp(-4.5)`、等距稳定排序、分桶保序、sRGB 分段传递 |
| `r3e-render/tests/splat_collect.rs` | 5 | 远→近、节点放大 2 倍 → 半边翻倍（协方差传播）、节点右移 → 中心 538.6 px、隐藏节点零贡献、无 splat 场景零工作 |
| `r3e-render/tests/splat_pass.rs`（headless GPU） | 3 | 包围盒中心 ≤1.5 px、边长 ±6%、3σ 外**逐字节等于清屏值**、重叠区等于手算 over 合成（±0.02）、对调绘制顺序后颜色必须变 |

### 已知限制（都是本批的边界）

- **不与三角形几何交织**：splat 顺序相关、三角形乱序，要在同一 pass 共存得把整个通道
  改成按深度分箱。本批只保证「场景里只有 splat」时正确。
- **不吃雾 / 遮蔽 / 描边**：pass 放在 3D 链路最末端（edge 之后、composite 之前），
  因为 splat 是 display-referred、不走 PBR 光照也不进深度缓冲。
- **同一 splat 资产在场景里放两份只画一份**：世界变换已在导入时烘进位置，
  渲染侧按 `MeshRef` 去重。要支持「摆放两次」得把烘进去的节点变换拆出来。
- ~~**跨颜色空间的组间顺序**~~：**已收口（2026-12-13）**。改成「按全局远→近切连续段」，
  段内同 `colorSpace`、段间按段序 over，靠 over 的结合律与「一次算完」等价（见 §A-16.6）。

### A-15.1 B8-c 补上的两件事（2026-12-13）

1. **SH 1–3 阶方向性求值。** 规范给的基函数（含 Condon–Shortley 相位）逐条抄进
   `r3e_core::splat::sh_basis`，槽序与导入端的打包顺序一致；`degree` 之外的槽恒 0，
   所以「阶数门控」不用调用方再做一次。方向是「相机 → splat 的均值」（规范原文），
   取 `0.5 + Σ Y·c` 后钳到 `[0,1]`。
   **节点旋转不合规地绕开了 Wigner-D**：每一阶 SH 在旋转下封闭，所以
   「用 Wigner-D 转系数再求值」与「把求值方向反向旋转」是同一个函数。导入时存
   `SplatCloud::sh_rotation`（**glTF 轴、不镜像**），求值时方向先 Z 取反再乘逆旋转 ——
   零截断误差，成本只有一次四元数乘。

2. **`colorSpace` 的合成顺序。** B8-b 是「逐 splat 先转线性、再在 HDR 里混合」，
   这**违反规范 MUST**（"all intermediate rendering steps (including but not limited to
   alpha blending) MUST be performed before any color gamut or transfer function
   conversions"）。改成两段：splat 先画进自己的 `Rgba16Float` 目标（**声明空间**里做预乘
   前向合成），再由 `splat_resolve.wgsl` 逐像素「反预乘 → 解码 → 重新预乘」over 到 HDR。
   两种 `colorSpace` 用动态偏移的两槽 uniform 区分（`write_buffer` 是全帧一次性的，
   共用偏移会互相覆盖）。同一份数据下「先混合后解码」与「先解码后混合」的读数差到 **0.16**。

---

## A-16. B8-c：SH 1–3 阶方向性与两种 `colorSpace`（2026-12-13）

§A-15 收在「SH 高阶与颜色空间出图还没做」。这一节收这两件，其中一件**把 B8-b 的实现
推翻了**。

### 16.1 规范 MUST 让「逐 splat 转线性」变成错的

`colorSpace` 一节原文：

> all intermediate rendering steps (including but not limited to alpha blending)
> MUST be performed before any color gamut or transfer function conversions.

B8-b 是「每条 splat 先 `srgb_to_linear`，再在线性 HDR 里混合」。按规范这条不能做：
`srgb_rec709_display` 的 splat 必须在 **sRGB 域**里做 alpha 混合，混完再解码。
差别不是理论上的 —— `0.05` 与 `0.95` 两条合并，两种做法读数差 **0.16**。

现在的链路：

```
splat 目标（Rgba16Float，与视口同尺寸）
   每组：LoadOp::Clear → 画实例（预乘 over，颜色留在声明空间）
   resolve（splat_resolve.wgsl）：反预乘 → 解码 → 重新预乘 → over 到线性 HDR
```

反预乘的除法用 `max(alpha, 1e-5)` 兜底：输出还要乘回 alpha，误差在 `alpha≈0` 处被乘掉。
数学上也站得住：前向合成累加出的 alpha 恰好是 `1 − Π(1−α_i)`（望远镜求和），
所以 `rgb / alpha` 正是规范意义上「合成后的颜色」。

### 16.2 两种空间用动态偏移，不用两次 `write_buffer`

`queue.write_buffer` 是全帧一次性提交的：两组若共用同一个 uniform 偏移，后写的那份
在执行时覆盖先写的。所以 resolve 开**两个槽**（步长 256 = `min_uniform_buffer_offset_alignment`
的下限，编译期 `const _: () = assert!(..)` 钉住），按空间选槽位。

### 16.3 SH：用「反向旋转方向」绕开 Wigner-D

规范说系数 SHOULD 按节点全局旋转转（通常用 Wigner-D）。但每一阶 SH 在旋转下封闭，
所以 `f(R·x)` 与「Wigner-D 转系数后求值」是**同一个函数**。于是：

- 导入时存 `SplatCloud::sh_rotation`（primitive 节点的世界旋转，**glTF 轴、不镜像**）；
- 求值时把「相机 → splat」的方向先从引擎轴转回 glTF（Z 取反），再乘逆旋转进局部系。

零截断误差（不是近似），成本一次四元数乘。槽序与导入打包顺序严格一致
（0 阶 1 槽、1 阶 3 槽、2 阶 5 槽、3 阶 7 槽），`degree` 之外的槽恒 0。

### 16.4 判据（B8-c 新增 10 条，B8 合计 51 条）

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-core::splat_tests` | 6 | 轴向上解析取值（`+z` → `2z²−x²−y² = 2`、`+x` 时 m=0 项反号）、`degree` 之外全 0、`0.5 ± 0.4886` 的两侧、**Z 镜像漏了会「从背面看亮」**、绕 y 转 90° 后 m=0 项失效、零四元数回退单位旋转、`[0,1]` 钳制 |
| `r3e-render/tests/splat_collect.rs` | 2 | 相机换到 −z 侧颜色从 0.9886 翻到 0.0114；两种 `colorSpace` 必须分成两组 |
| `r3e-render/tests/splat_pass.rs` | 1 | `srgb_blends_before_decoding`：同一份数据两种空间读数差 > 0.1，且 sRGB 读数离「先解码后混合」的值 > 0.1 |
| `r3e-asset/tests/gltf_splat_import.rs` | 1 | `splat_sh3.gltf` 的 5 个方向颜色 vs **Python 独立实现**（两边零共享，错法不会一样） |

> 特意不用纯黑 / 纯白做 `srgb_blends_before_decoding` 的输入：`0` 与 `1` 是 sRGB 曲线的
> **不动点**，用端点会让「先解码」与「后解码」算出同一个数，判据就没有分辨力。

### 16.5 剩余边界

B8-c 当时留了两条，现在**都收口了**：

- ~~**`lin_rec709_display` 没有独立的色调映射**~~：**已做（同日 A-1）** —— 显示域做成独立
  图层，`composite` 画完之后再由 `splat_overlay.wgsl` over 到最终视图，曝光 / ACES /
  泛光都不再影响 splat。代价（不参与泛光、在 FXAA 之后）与判据见方案 §12.7。
- ~~**跨颜色空间的组间顺序不保证**~~：**已收口（同日）**，见 §A-16.6。

仍在的三条口径边界（不与三角形交织、不吃雾 / 遮蔽 / 描边、同资产摆两份只画一份）见
§A-15「已知限制」—— 它们是「换了渲染范式」的必然结果，不是欠账。

### 16.6 跨 `colorSpace` 的组间顺序：切连续段（2026-12-13）

§16.5 那条「组内严格远→近、组间不保证」是本批最后一条边界。它的来源是「一张渲染目标
只能有一个空间语义」，所以只能按 `colorSpace` 归并成两组建模 —— 组内顺序对，**组间
顺序是与深度无关的固定次序**。两个空间的 splat 深度交错时（Lin z=−4 / Srgb z=−2 / Lin z=0），
第 0 段（Lin）里的远 splat 会盖住第 1 段（Srgb）里的近 splat。

**解法不是「必须一次画完」，而是「段序必须等于全局深度序」**：把已经排好的全局
远→近序列在**空间变化处**切开，得到 `Lin, Srgb, Lin` 这样的连续段；段内在声明空间里
做预乘前向合成，段间按段序 over。预乘 Porter–Duff over 满足结合律

```
A over (B over C) = (A over B) over C
```

所以「切三段各画各的、段间 over」与「一次算完」是**同一个函数**，段内与段间两头都正确，
且不增加任何 GPU 数学（还是那条 `src = One, dst = OneMinusSrcAlpha`）。AB A 这种
高频交替只是多两段，不是多一套逻辑。

| 项 | 做法 |
|---|---|
| 分组 | `collect_splats` 只在**空间变化处**开新段（`segments.last_mut()` 的空间比对），段内单调性由全局排序保住 |
| 段序 | `encode` 里第一段 `Clear`、其余 `Load`，段序即全局远→近序 |
| 上限 | `MAX_SPLAT_SEGMENTS = 64`（每段 2 个 render pass，交替越频繁线性膨胀） |
| 降级 | 超限并回「每空间一段」，并进去的是全局序的后继子序列，段内仍单调 |
| 可观测 | `SplatStats::cross_space: CrossSpaceOrder` 三态 `Single / Segmented / Grouped`；`segments` 字段给出真实段数 |
| 语义修正 | `SplatStats::passes` 从「有 splat 就是 1」改成真实 pass 数 `segments * 2 + 1`（空表 0） |

**判据 3 条**（B8 合计 51 → **54** 条）：

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-render/tests/splat_collect.rs` | +2（5 → 7，另含 B8-c 的 2 条共 9） | `interleaved_color_spaces_become_three_segments`：Lin z=0 / Srgb z=−2 / Lin z=−4 切出三段、空间序列 `[Lin, Srgb, Lin]`、`cross_space == Segmented`；`too_many_segments_falls_back_to_grouping`：两团各 64 条交替深度 → 128 条归并成 2 段、`cross_space == Grouped`、各段内半边单调不减 |
| `r3e-render/tests/splat_pass.rs` | +1（4 → 5） | `nearer_splat_wins_across_color_spaces`：三层 `Lin/Srgb/Lin` 各 α≈1 三段绘制，中心读数必须 ≈ `0.25`（最近的 Lin），并与「按空间归并」会得到的 `srgb_to_linear(0.2) ≈ 0.0331` 差 > 0.15；角上仍是清屏值 |

> 判据特意选在**颜色差会被空间语义放大**的位置：`0.25` 与 `0.0331` 差了一个数量级，
> 一旦有人把切段退回成归并，读数会立刻塌到后者。两个值都不是端点（1.0 / 0.0），
> 不会像 sRGB 不动点那样两边算出同一个数。

---

## A-17. 样本外的两条收尾：灯强度动画 + 变体脚本入口（2026-12-13）

这一节的两项都**不在样本里**（`grep` 结果为 0），所以 R1 的 418 项产物一个字节都不该动。
它们的价值在于「表达力」而不是「出图对齐」：一条补齐 `KHR_animation_pointer` 的标量通道，
另一条把已经能用的运行期能力推到脚本层。

### 17.1 灯强度：`/extensions/KHR_lights_punctual/lights/N/intensity`

此前灯只有「亮 / 灭」两态（`KHR_node_visibility/visible` 写回强度 0 或基线），
「逐渐变亮 / 闪烁 / 脉冲」这类**标量曲线**表达不了。

| 段 | 落点 | 内容 |
|---|---|---|
| 核心 | `r3e-core/src/intensity_anim.rs` | `IntensityKey{time, intensity}` + `IntensityTrack{light_index, step, keys}`；`sample(t)` 只认 STEP / 线性两种模式，首末钳制，**负值 `.max(0.0)`** |
| 导入 | `r3e-asset/src/gltf_intensity_anim.rs` | `strip_prefix("/extensions/KHR_lights_punctual/lights/")` + `strip_suffix("/intensity")` 取 `N`；`BTreeMap<u32, IntensityTrack>` 汇总，单关键帧跳过 |
| 资产 | `LightAsset::light_index` | 灯在 `lights[]` 里的**定义下标**，与 `node_index` 是两个坐标系（一盏定义可被多个节点引用） |
| 运行期 | `asset_intensity_anim.rs` | 按 `light_index` 找出引用该定义的所有灯，拼 key `{路径}@{tag}#{name}`，**只在 `scene.lights` 里真有这个 key 时才登记**；`keys.is_empty()` 计入 `dangling` 并 warn |
| 每帧 | `Scene::intensity_anims` | `IntensityAnimInstance{name, track, light_keys, time, speed, looping, playing}`，相位 / 播放走 `AnimDecl`（与颜色 / UV / 可见性同口径） |

**四个决定**：

1. **按「灯定义」寻址，不按节点**。pointer 的 `N` 是扩展根部 `lights[]` 的下标；一个定义
   被多个节点引用是合法的（`LightVisibility` 就把一盏灯挂到三个节点上）。所以资产侧存
   `light_index`，运行时再展开成「所有引用它的场景灯 key」—— 反过来按节点寻址会漏掉两个。
2. **强度先算，可见性再乘**。两条 pointer 通道作用于同一盏灯时，可见的那一帧必须取
   **本帧曲线值**而不是装配时的静态基线，否则每闪一次强度就跳回原值，曲线被打断：

   ```rust
   let base = intensity_writes.get(&key).copied().unwrap_or(inst.light_base);
   light_writes.push((key, if visible { base } else { 0.0 }));
   ```

   顺序反了不是「差一点」，而是只能读到上一帧的曲线值（一帧延迟 + 回卷不连续）。
3. **`CUBICSPLINE` 加密后走线性**。切线装不进 `IntensityKey`（一时刻一值），导入期按区间
   Hermite 加密成密集关键帧（`CUBIC_SUBDIV = 4`，与 B5 节点动画同值），末帧补齐；
   运行时不必认识 Hermite。判据钉住「首末仍严格等于顶点值、整条单调」，加密不许改轮廓。
4. **负强度钳到 0**。负值在渲染里等于**反向着色**，比「暗」错误得多；钳在采样里而不是
   导入里，是因为脚本也可能直接构造轨道。

**判据 11 条**：

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-core::intensity_anim`（单元） | 3 | STEP 取左侧、线性插值、负值钳 0 |
| `r3e-core/tests/light_intensity_anim.rs` | 4 | 一条轨道驱动共享定义的两盏灯（0.5 s 处都是 3.0）、STEP 保持到下一关键帧（判据里 `looping = false`：循环是 `advance` 的语义不是采样的语义）、**可见性乘的是曲线值而不是静态基线**（静态 25.0 vs 曲线 0.8 / 3.6，顺序反了读数会跳到 25）、无轨道时灯不动 |
| `r3e-asset/tests/gltf_light_intensity_anim.rs` | 4 | 线性轨道落对定义（`light_index == 0`、`sample(0.25) ≈ 1.25`）、STEP 保留、CUBICSPLINE 加密后仍是 9 帧且首末为顶点值、`/color` 不进强度轨道 |

### 17.2 变体脚本入口：五个 rhai 函数

§A-12 的「未做」第一条是「没有对应的 rhai 命令」。本轮补上，`Scene` 侧一行不改：

| 函数 | 返回 | 说明 |
|---|---|---|
| `material_variants(path)` | `Array` | 名字表，顺序即导入顺序 |
| `select_material_variant(path, name)` | `bool` | 名字找不到 → `false` 且**保持原选择** |
| `select_material_variant_index(path, index)` | `bool` | 越界 → `false` 且不改选择 |
| `clear_material_variant(path)` | `bool` | 已经是「未选」时返回 `false`（不是幂等成功） |
| `selected_material_variant(path)` | `String` | 未选时为空串 |

全部走 `AssetId::from_path` 归一化（小写、正斜杠、去 `./` 前缀），所以脚本写
`Models/Shoe.gltf` 与 `models/shoe.gltf` 命中同一份表；空参数一律 `false` / 空串。

**判据 4 条**（`variants_script_tests.rs`）：名字表顺序 + `./MODELS/...` 归一化命中 +
未选读回空串 → 选中后 `selected_material_variant == Some(1)` 且名字回读 `"beach"`；
未知名字不清空选择；越界不改选择、清除后回 `None`、再清返回 `false`；无变体资产读空表。

**仍没做的**：

- **编辑器 UI 面板**：只到脚本层，面板没做；
- **每实例变体**：材质键在 `GpuPart` 上，作用域仍是整个资产（§A-12 坑 2）；
- **变体 + 材质动画的组合**：换变体后 pointer 轨道不会跟着换材质下标（§A-12 未做第 3 条）。

### 17.3 门禁与零迁移

| 项 | 结果 |
|---|---|
| `doc-gate` 规则 2 | `register_intensity_anims` / `register_pointer_anims` 是 `pub(crate) fn` 且吃 `&mut Scene`，登记进 `xtask/doc_gate.json` 的 `rule2_exceptions`（后者注明「只转发，自身不写场景字段」） |
| `doc-gate` 规则 7 | `r3e-script` 实测写点 152 → **156**（+3 真写点 +1 测试夹具），`M1_PLAN.md` 台账同步，合计 265 → **269** |
| `lint-size` | `r3e-asset/src/lib.rs` / `asset_scene.rs` 都压到 **800** 行；`air_import.rs` 1237 → **1236**，`size_debt.json` 同步收紧 |
| 零迁移 | 样本内既没有 splat 资产、也没有 `/intensity` 通道、也没有脚本切变体，418 项产物逐字节不变 |

---

## A-18. 两个基础贴图的标量包装器属性（2026-12-13）

这一节修的是**漏项**，不是已知缺口：§B 那张表只统计「扩展贴图」，
基础五张图（baseColor / normal / metalRough / occlusion / emissive）被当成「已接」，
但它们的**包装器标量字段**从来没进过任何清单，代码里也确实没读。

### 18.1 两个字段

| 字段 | 样本用量 | 此前 | 现在 |
|---|---|---|---|
| `normalTexture.scale` | **19 模型**：`0.0` / `0.05` / `0.2` / `0.3` / `0.4` / `0.5` / `0.6` / `0.75` / `1.5` / `2.0` | `shader.wgsl` 直接 `sampled.xy`；`MaterialInfo` 里根本没有这个字段 | `normalize(vec3(n.xy·s, max(n.z, 0.05)))` —— 只缩放切线 XY，Z 不动（规范式） |
| `occlusionTexture.strength` | **3 模型**：`CarConcept` 的 `0` 与 `0.85`、`MaterialsVariantsShoe` 的 `1.0`、`USDShaderBallForGltf` 的 `0.5` | `ao = clamp(tex.r, 0, 1)`；**`strength = 0` 被按全强度压暗** | `ao = mix(1.0, clamp(tex.r,0,1), s)`，**合并 ORM 与独立 AO 图两条路径都乘** |

`CarConcept` 的 6 个材质写 `strength = 0`，规范语义是「完全不遮蔽」，
此前等于把不该压暗的地方按最暗压 —— 这是看得见的错，不是精度问题。

### 18.2 四个决定

1. **资产层用 `Option<f32>`，渲染层用 `f32`**。`occlusionTexture.strength = 0` 是
   **合法且有意义的取值**，不能用 0 当「未声明」的哨兵 —— 那会把 CarConcept 的错误
   原封不动地换个地方重演。`NormalTexture` / `OcclusionTexture` 在 gltf crate 里
   已有 typed 访问器（`scale()` / `strength()`，返回已填好缺省的 `f32`），
   所以 `Option` 表达的是「该包装器属性是否存在」，装配点把 `None` 归一成 1.0。

2. **缺省 1.0 由手写的 `MaterialData::default()` 给**。`MaterialData` 是手写 `Default`
   （不是 derive），新增的两项显式写 1.0 —— 若走 derive，`f32` 的 0.0 会把法线**抹平**、
   把 AO 关掉，而规范缺省是 1.0。判据 `surface_scale_defaults_to_unit` 钉住这一点。

3. **载体是 uniform 新增的 `surface_scale`**：`x` = scale、`y` = strength、`zw` 保留。
   插在 `ext_map_flags5` 与 `tex_uv` 之间 —— `channels`(112) / `triggers`(304) /
   `uv_transform`(352) 三处固定偏移热写点都在它**之前**，一个都没动。

4. **装配收敛**（`MaterialUniform::with_surface_scale`）：没挂对应贴图时写 1.0
   （着色器不进分支，抓帧读数自解释）；非法值（NaN / 负）回 1.0，
   但 **`0.0` 必须原样留下**。

### 18.3 顺带修掉一个隐性 bug：`TEX_UV_OFFSET` 硬编码

`renderer/material.rs` 原来写 `const TEX_UV_OFFSET: u64 = 592;`，逐槽 UV 动画
按它热写 32 字节。本轮插入 `surface_scale` 后 `tex_uv` 落到 **608**，
若不同步，UV 动画会整体后错 16 字节写进别的字段 —— 而画面只会「莫名不动」，
没有任何报错线索。

改成 `std::mem::offset_of!(MaterialUniform, tex_uv) as u64` 派生，
`tests/uv_anim_contract.rs` 的源码锚点同步改为**检查「不许写死数字」**
（原来那句 `contains("const TEX_UV_OFFSET: u64 = 592;")` 反而在保护一个错误常量）。

### 18.4 判据 18 条

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-asset/tests/gltf_normal_ao_scalars.rs`（新） | 4 | 两个标量一路传到 `MaterialData`（`0.5` / `0.35`）；不写时是规范缺省 **1.0**（不是 0）；**`strength = 0` 原样保留**；没有 `normalTexture` 时资产层是 `None`（装配成 1.0） |
| `r3e-render/tests/surface_scale_contract.rs`（新） | 7 | 缺省 `[1,1,0,0]`；只挂法线时 AO 分量回 1.0；**`strength = 0` 不被归一**；NaN / 负值回 1.0；**`scale = 1` 时法线逐位不变**（零迁移的数学依据）；`strength = 1` 时 AO 逐位还原、`= 0` 时恒 1；着色器两处 AO 路径都乘强度 |
| 既有契约同步 | 7 处 | `pbr_maps_contract` / `alpha_test_contract` / `ext_material_slots_contract` / `mdex_d1_contract` / `scatter_contract` / `texture_transform_contract` / `uv_anim_contract`：uniform 长 1296 → **1312**、`tex_uv` 592 → **608**、`ao_packing_contract` 的源码锚点改成 `mix` 形式 |

### 18.5 迁移：有意的、按规范修正的 33 项

R1 `20261213-110346`（418 项）：**379 逐字节一致 / 6 容差内 / 33 超差**。

33 项落在 **13 个模型**上，**逐一对应**到表里那两类字段，**没有任何溢出**：

| 模型 | `normal.scale` | `occl.strength` | 坏点比例 |
|---|---|---|---|
| `ClearCoatCarPaint` | 0.2 | — | 11.11% |
| `CarbonFibre` | 2.0 | — | 10.05% |
| `PotOfCoalsAnimationPointer` | 1.5（仅 HeatDome） | — | 6.97% |
| `SpecularSilkPouf` | 0.2 | — | 6.17% |
| `ScatterAnemone` | 0.2 / 1.0 | — | 4.69% |
| `CompareSheen` | 0.5 | — | 2.76% |
| `SheenChair` | 0.6 | — | 2.44% |
| `MandarinOrange` | 0.5 | — | 1.69% |
| `GlamVelvetSofa` | 0.2–0.75 | — | 0.96% |
| `CarConcept` | 0.0 / 0.05 / 0.3 | 0.0 / 0.85 | 0.89–0.93% |
| `CompareAnisotropy` | 0.5 | — | 0.91% |
| `IridescentDishWithOlives` | 1.0 / 2.0 | — | 0.81% |
| `USDShaderBallForGltf` | — | 0.5 | 0.58% |

**方向性验证**（不看参考图，看物理量）：对每个模型比新旧产物的**高频能量**
（相邻像素差的平方和）—— `scale < 1` 让法线变平、纹理锐度应降，
`scale > 1` 应升：

- 11/13 符合（`ClearCoatCarPaint` −87.8%、`SpecularSilkPouf` −49.4%、
  `CompareSheen` −47.0%、`ScatterAnemone` −43.1%、`MandarinOrange` −28.9%、
  `CompareAnisotropy` −27.2%、`CarbonFibre` **+72.9%** …）；
- 2/13 不符但可解释：`PotOfCoals` 的 `1.5` 只作用于 `HeatDome`（**透明玻璃罩**，
  `KHR_materials_transmission`），法线变化体现在**低频折射扭曲**而不是高频锐度；
  `GlamVelvetSofa` 的 `0.2–0.75` 与 **sheen** 耦合，绒面高光分布重排。
- **纯 AO 的对照最有说服力**：`USDShaderBallForGltf` 只有 `strength = 0.5`
  （没有 scale），亮度 **76.30 → 76.37**（变亮）—— 方向与「少压暗」一致。

旧基线已备份为 `snapshot.bak-20261213-normal-ao`，新 418 项已重冻，复跑全绿。

### 18.6 仍未做

- **`clearcoatNormalTexture.scale`**：同一个字段在清漆层也有一份，样本内 **0 用例**，
  按「不为没有用例的字段扩张 uniform」的既有口径压后；
- **逐贴图采样器的 filter**（`samplers[]` 的 `magFilter/minFilter`）：wrap 部分已在
  §A-19 接完；filter 仍是独立批次 —— 18 个模型 filter 非缺省（其中 7 个把 mipmap 关掉了），
  改它要换采样器对象与 mip 生成（贴图缓存键要带上 filter），不动 shader 文本。

## A-19. 逐贴图采样器的环绕模式（2026-12-13）

glTF 的 `wrapS` / `wrapT` 挂在 `textureInfo.sampler → samplers[i]` 上，是**逐贴图**属性。
此前全链路只有两个采样器：基础五图走 `Repeat`（binding 8）、扩展图走 `ClampToEdge`
（binding 2），声明了什么一概不读。本节只接 wrap；`magFilter/minFilter` 留给下一批。

### 19.1 数据层：`WRAP_UNDECLARED` 必须与「声明的 REPEAT」分开

| 项 | 做法 |
|---|---|
| 编码 | `r3e_core::texture_wrap`：每槽一个 `u8`，`0` = 未声明，`1..=9` = `1 + 3·S + T`（`S`/`T` ∈ Repeat / ClampToEdge / MirroredRepeat） |
| 落点 | `MaterialInfo::wrap_modes` → `MaterialData::wrap_modes`，下标与 `slot_uv` 同为 `UV_SLOT_*`（22 槽） |
| 读取 | 基础五图走 gltf crate 的 typed API，17 个扩展槽与 `texCoord` 共用同一张 `EXT_TEXTURE_SLOTS` 清单走 JSON；`Box` 这类没有 `samplers[]` 的资产整表保持 `0` |

「未声明」单占一个值的理由：渲染层对未声明的槽位沿用各自的历史采样器
（基础图 `Repeat`、扩展图 `Clamp`），这是「默认像素零迁移」的来源；
而**显式写了 `REPEAT` 的扩展贴图**必须按声明走 `Repeat`。两者若都记成 `REPEAT`，
就没法只在「资产确实写了 wrap」时才切换渲染路径。

### 19.2 渲染层：一条 `WRAP_TEX` 变体，而不是按材质换采样器对象

按材质换掉 binding 2 / 8 的采样器对象装不下 `ChronographWatch` 的表带 ——
它的法线图是 `REPEAT`、AO 图是 `CLAMP_TO_EDGE`，两种模式在同一个材质里并存。
WGSL 又不允许采样器数组或运行期下标，所以走变体：

- `VariantKey::WRAP_TEX`（bit 27，全掩码 27 → **28 位**）：任一**已挂图**的槽位
  显式声明了与历史采样器不同的模式才置位；没挂图的槽位声明了什么都不触发。
- 变体源码（`shader_variants_wrap.rs`）把每个 `textureSample(贴图, 采样器, uv)` 改写成
  `sample_wrap(贴图, uv, wrap_id(槽))`，在函数里对模式号做 `switch`。`{uv}` 用括号配对
  截取，所以标识符、`slot_uv(…)`、注入时夹进来的换行都能命中；transmission 经
  `ext_tex_factor` 的形参采样，模式号跟着唯一调用点写死。
- 新 binding：**31** = `u_wrap`（每槽 4 位，三个 `u32` 装 22 槽，补齐 `vec4<u32>`），
  **32–38** = 七个补充采样器。`Repeat/Repeat` 与 `Clamp/Clamp` 复用既有的 binding 8 / 2，
  所以是 3×3 − 2 = 7 个。九个 binding 都不是 sampled texture，贴图预算口径不变；
  采样器总数 12（group1 9 + group3 3），在每阶段 16 的上限内。
- 模式号 uniform 单独占一个 buffer，**不动 `MaterialUniform`**（1312 字节不变），
  UV 动画的热写路径也不受影响。
- 主 shader 文本一个字都没改；位不置时源码逐字节不变，零迁移仍由构造成立。

### 19.3 判据：新增 10 条 + 4 处既有契约同步

| 层 | 条数 | 关键几条 |
|---|---|---|
| `r3e-core` `texture_wrap`（单测） | 2 | 九种组合各占一个值且可逆；`CLAMP_TO_BORDER` 这类非法值被拒 |
| `r3e-asset/tests/gltf_wrap_import.rs`（新） | 3 | `TextureSettingsTest` 四块板逐轴读对（R/M、R/C、M/R、C/R）；`ChronographWatch` 表带同材质内法线 `REPEAT`、AO `CLAMP`；`Box` 整表保持未声明 |
| `r3e-render` `shader_variants_tests`（单测） | 2 | 最宽形态下每个采样点都带自己槽位的 `wrap_id`，且与第二套 UV 的改写叠加后仍成立；binding 恰为 0..=14 + 31..=38，贴图预算不变 |
| `r3e-render` `material_wrap`（单测） | 3 | 未声明落历史采样器且不触发；只有「已挂图 + 声明得不同」才触发；打包与着色器取法同构 |
| 既有契约同步 | 4 处 | `ext_material_slots_contract` / `scatter_contract` / `vertex_color_texcoord1_contract`：27 位 → 28 位、`ALL_BITS = 0xfffffff`、`{:028b}`；纯算法位仍返回 0..=14 再叠加 |

### 19.4 迁移：全部落在声明了 wrap 的模型上

R1 `20261213-wrap-full`（1663 项，五视图）：**1491 逐字节一致 / 125 容差内 / 46 超差 / 1 新增**。
变化的 171 个文件分布在 **23 个模型**上，**逐一对应**到「已挂图的槽位声明了与历史不同的
wrap」，没有任何溢出：

| 模型 | 声明 | 超差 | 容差内 | 最大坏点比例 |
|---|---|---|---|---|
| `TextureTransformTest` | 基础图 `CLAMP` | 1 | 0 | 15.33% |
| `AnimationPointerUVs` | 扩展图 `REPEAT` | 10 | 2 | 4.66% |
| `ChronographWatch` | 基础图 `CLAMP` | 20 | 4 | 3.00% |
| `DiffuseTransmissionPlant` | 基础图 `CLAMP` | 2 | 10 | 1.97% |
| `SheenCloth` | 扩展图 `REPEAT` | 3 | 2 | 1.66% |
| `TextureSettingsTest` | 基础图 R/C/M 组合 | 2 | 0 | 1.13% |
| 其余 17 个模型 | — | 8 | 107 | ≤ 0.60% |

- `TextureSettingsTest` 自带的 pass/fail 标牌是最好的验收：此前 `texture clamp s/t` 与
  `texture mirror s/t` 四行是红叉，现在全部变绿。
- 另有 **24 个模型**声明了 wrap 但逐字节一致：它们的 UV 始终落在 `[0, 1]` 内，
  环绕模式不参与采样，结果不变是预期行为。
- 唯一的「新增」是 `CubeVisibility/glTF-Binary__back.png`：与基线里已有的
  `glTF__back.png` 逐字节相同（md5 `2f5f4e89…`），是旧基线抓取时该视图被判「无内容」
  丢掉所致，与本次改动无关。

### 19.5 未声明的扩展贴图仍走 `Clamp`（待拍板）

规范缺省是 `REPEAT`，而本仓对**没写采样器**的扩展贴图仍沿用历史的 `ClampToEdge`。
按「默认像素零迁移」的口径，这一批没有顺手改掉它 —— 改了会让 43 个带扩展贴图的模型里
UV 越界的那些发生迁移，且无法归因到任何声明。要改成规范缺省时，应当作一批独立的
「按规范修正」迁移，单独冻结基线。

---

### 20. glTF → 引擎坐标同向修正（2026-12-14）

**用户验收反馈**：`TextureCoordinateTest`、`SpecularTest`、`PrimitiveModeNormalsTest`
三个官方样例不符合要求。逐一抓帧确认症状：

| 样例 | 旧画面 | 根因 |
|---|---|---|
| `TextureCoordinateTest` | 四块彩色方片的文字全部消失，只剩外缘棋盘格，中央灰背板盖住方片内 80% | glTF 背板 z=-0.0526，旧 Z 镜像后变成 +0.0526（跑到方片前面） |
| `SpecularTest` | 七行标签整体左右镜像（"specular factor" 反过来写） | 单面标签平面被镜像成背面朝 R1 的 +Z 相机 |
| `PrimitiveModeNormalsTest` | 只有标题/行标签，4×6 个球与点线全被灰底盖住 | 标签底板 z=-2 镜像后变成 +2，挡在球体前面 |

**根因不是贴图/材质，而是轴约定判错**：引擎和 glTF 都是 +X 右、+Y 上、模型正面朝 +Z、
相机沿 -Z 看；原实现把「相机沿 -Z 看」误读成「模型 -Z 为前」，引入
`diag(1,1,-1)` 全局镜像。它同时翻转绕序并让层叠平面的前后关系颠倒。

**修复**（全局、同源）：
- `r3e-core::air::normalize::Axes::GLTF.front` 改为 `+Z`，不再镜像。
- `gltf_axes.rs` 的 `mirror_translation/rotation/matrix` 更名 `to_engine_*` 并保持恒等；
  顶点、法线、相机、灯、splat 仍走同一个入口，将来真要改轴只需改一处。
- `SplatCloud::color_at` 不再把求值方向 Z 取反；SH 系数按同向轴直接进局部系。
- 同步更新 9 处契约测试（绕序、相机朝向、灯朝向/位置、morph 增量、splat 位置/SH 方向）。

**验收**：三个样例在移除镜像后均已恢复（文字正常、四块方片全显、点线球全部可见）；
`cargo test` 除已知沙箱写盘失败外全绿；`lint-size` / `fmt` / `clippy` 全绿。
R1 五视图基线全量重抓，旧基线留在 `snapshot.prev-20261214-axis/` 供对照。

