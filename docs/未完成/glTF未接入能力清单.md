# glTF 未接入能力清单

> 日期：2026-12-11
> 口径：以 `glTF-Sample-Assets/Models`（325 个模型，按首格式变体计）为样本，
> 逐项在 `crates/` 里做代码实证；「模型数」= 声明该扩展的模型数量，
> 「Required」= 写进 `extensionsRequired`（不实现就无法正确加载）的数量。
> 本文是对 `glTF-Sample-Renderer能力差距与路线图.md`（2026-12-09）的**重新实测与更正**。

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
| `KHR_draco_mesh_compression` | 新增 `crates/r3e-asset/src/gltf_draco.rs`，依赖 `draco-oxide-decoder` + `draco-oxide-core`（decoder-only，不链 encoder）；`import_mesh` 里命中扩展就整段绕过 `gltf` reader | 16/16 Draco 样例导入通过；三角数与未压缩版逐一相等；CesiumMan 的 Draco 与 glTF-Binary 截图差异 0.77%（蒙皮+贴图）；`gltf_draco_test.rs` 2 条 |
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

**仍未接**：`texCoord` 覆盖（要用 UV1，见 `TEXCOORD_1`）；`KHR_animation_pointer` 的
逐贴图 offset/scale/rotation 动画（静态值已生效，动画仍只到材质级 rotation）。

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
实测全 `glTF-Sample-Assets`：带扩展贴图的材质 126 个，
**单个材质同时用到的扩展贴图最多 2 张** —— 采样器预算从未真正告急。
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
（`EXT_MASK = 0x0fff`、planar `1<<16`）。实测单材质最多 2 张扩展贴图，
加满 12 槽仍在 12 的预算内，降级顺序只是兜底。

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

**仍未接**：`texCoord` 覆盖（UV1）；`KHR_animation_pointer` 的逐贴图 UV 动画；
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

## A. 完全缺失（无任何代码痕迹）

| 扩展 | 模型数 | Required | 影响 | 证据 |
|---|---|---|---|---|
| ~~`KHR_lights_punctual`~~ | 30 | 14 | **已完成（P1-C）**：点光/聚光进场景局部光源表、方向光进主光，见 §P1-C | `gltf_lights.rs` + `asset_lights.rs` |
| ~~`KHR_draco_mesh_compression`~~ | 16 | 16 | **已完成（P0）**：16/16 导入通过，见 §P0 | `gltf_draco.rs` + `draco-oxide-decoder`（纯 Rust） |
| `KHR_materials_variants` | 13 | 0 | 材质变体切换不可用，只显示默认变体 | 全仓 0 命中（本仓 `variants` 指地形 patch，非此扩展） |
| ~~`KHR_materials_unlit`~~ | 12 | 6 | **已完成（P0）**：走 `pbr_extras6.w` 短路光照，见 §P0 | `gltf_material.rs` → `shader.wgsl` |
| `KHR_materials_diffuse_transmission` | 9 | 0 | 叶片/纸/布料透光全无，植物类资产看着像塑料 | 全仓 0 命中 |
| `KHR_materials_scatter` | 8 | 0 | 次表面散射（蜡、皮肤、大理石）无 | 全仓 0 命中 |
| `KHR_node_visibility` | 6 | 4 | 节点级显隐不生效 | 全仓 0 命中 |
| `KHR_materials_retroreflection` | 2 | 0 | 反光材料（路标、反光条）无 | 仅 `shader.wgsl:1106` 一句注释提到 Disney/Burley 漫反射的 retroreflection（`grep retroreflection` 可定位），与扩展无关 |
| `KHR_materials_pbrSpecularGlossiness` | 2 | 2 | **2 个模型材质错**（已废弃扩展，但仍是 required） | 全仓 0 命中 |
| `KHR_meshopt_compression` | 1 | 0 | 该模型加载失败 | 无 meshopt 依赖 |
| `KHR_xmp_json_ld` / `KHR_xmp` | 4 / 2 | 0 | 元数据，仅影响资产信息展示 | 全仓 0 命中 |
| `KHR_texture_basisu` | 样本外 | — | KTX2/basisu 压缩贴图无法解码 | `image` 依赖未开 ktx2 特性 |

依赖侧证据：`Cargo.toml` / 各 crate 里搜 `draco|meshopt|basisu|ktx2` 全部为空。

---

## B. 材质扩展：贴图接入情况（P1-B / P1-B-2 后）

原共性根因是「扩展贴图槽只有 `t_ext_transmission` 一个」，`ext_map_flags` 里
`xyzw = transmission / thickness / anisotropy / clearcoat` 四个开关只有 `.x` 真被采样。
**现已扩到 12 个独立 binding（14..25），12 个标志全部生效**，见 §P1-B / §P1-B-2。

| 扩展 | 模型数 | 已接 | 未接 |
|---|---|---|---|
| `KHR_materials_transmission` | 73 | factor + `transmissionTexture` | — |
| `KHR_materials_volume` | 52 | `thicknessFactor` 标量、`attenuationColor/Distance`、`dispersion`、**`thicknessTexture`（.g）** | — |
| `KHR_materials_clearcoat` | 25 | `clearcoatFactor` + `clearcoatRoughnessFactor`、**`clearcoatTexture`（.r）、`clearcoatRoughnessTexture`（.g）、`clearcoatNormalTexture`（切线空间法线，只扰动清漆叶）** | — |
| `KHR_materials_specular` | 20 | `specularFactor` + `specularColorFactor`、**`specularTexture`（.a）、`specularColorTexture`（.rgb）** | — |
| `KHR_materials_sheen` | 19 | `sheenColorFactor` + `sheenRoughnessFactor`、**`sheenColorTexture`（.rgb）、`sheenRoughnessTexture`（.a）** | — |
| `KHR_materials_iridescence` | 19 | `iridescenceFactor` + `iridescenceIor` + 厚度上下界、**`iridescenceTexture`（.r）、`iridescenceThicknessTexture`（.g 作 `mix(min,max,.g)` 的插值参数）** | — |
| `KHR_materials_anisotropy` | 14 | `anisotropyStrength` + `anisotropyRotation`、**`anisotropyTexture` 的 `.rg` 方向 + `.b` 强度**、切线基取自导入期补算的 mesh `TANGENT` | — |
| `KHR_materials_emissive_strength` | 12 | ✅ 完整（`gltf_material_extras.rs:18` → `pbr_extras4.z`） | — |
| `KHR_materials_ior` | 32 | ✅ 完整（`gltf_import.rs:97`） | — |
| `KHR_materials_dispersion` | 8 | ✅ 标量（`gltf_import.rs:152`） | — |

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

| 项 | 模型数 | 状态 | 说明 |
|---|---|---|---|
| `KHR_texture_transform` | 30（15 required） | ✅ 静态 / ◐ 动画 | **P1-A 完成静态部分，P1-B / P1-B-2 扩到 17 个槽位**：逐槽位 offset / scale / rotation 进 `MaterialUniform.tex_uv`（`array<vec4<f32>, 34>`，偏移 528，总长 **1072** 字节），着色器按 `slot_uv(uv, UV_SLOT_*)` 算 UV；`texCoord` 覆盖（UV1）仍不支持（见 `TEXCOORD_1`）；`KHR_animation_pointer` 的动态 offset/scale 仍只支持材质级 rotation |
| `TEXCOORD_1` | 127 | ❌ | `Vertex` 只有一套 `uv`；`gltf_import.rs:559` 只 `read_tex_coords(0)`，缺则填 0 |
| `COLOR_0` 顶点色 | 50 | ❌ | `Vertex` 无 color 字段；实测 `BoxVertexColors` 导入成功但材质数 0，顶点色被丢弃 |
| `TANGENT` | — | ✅ | `Vertex.tangent[4]`（`mesh.rs:37`）；导入出口 `to_mesh_data` 统一 `recompute_tangents()` 按 UV 补算（`asset_types.rs:204`），法线贴图 / 视差 / 清漆法线 / 各向异性共用同一套 `tangent_basis`。glTF 的 `TANGENT` 属性本身不读 —— 按 UV 重算结果等价且不依赖源文件是否带该属性；morph 形状的切线增量另走一条路径（`gltf_import.rs:611`） |
| `KHR_mesh_quantization` | 1 | ◐ | 只解 `NORMAL`（`gltf_quantization.rs:14`）；POSITION / TEXCOORD / TANGENT 量化未处理 |

---

## D. 核心规范 / 运行时

| 项 | 影响 | 状态 | 证据 |
|---|---|---|---|
| `alphaMode: BLEND` | 水面、玻璃、半透片 | ✅（P0） | `MaterialData.alpha_blend` → `MeshCache::mesh_declares_blend` → 半透明段；贴图 alpha 已由 `surface_alpha` 覆盖 |
| `cameras` | 16 个模型 | ❌ | 实测 `Cameras.gltf` 只导入 1 个 mesh，相机完全被忽略 |
| `KHR_animation_pointer` 覆盖度 | 10 个模型 | ◐ | 只支持 `/materials/N/pbrMetallicRoughness/baseColorFactor`（`gltf_color_anim.rs:85`）与 `/…/KHR_texture_transform/rotation`（`gltf_rotation_anim.rs:37`）；`AnimationPointerUVs` 需要的 **per-texture offset/scale/rotation**、`/nodes/N/extensions/KHR_node_visibility/visible` 均不支持（108 条 pointer 通道里绝大多数落在未覆盖区间） |
| 动画 `CUBICSPLINE` | 1 个模型（InterpolationTest） | ❌ | 全仓无 `CUBICSPLINE` 字样；按线性读取会让 3 倍长度输出错位 |
| 动画 `STEP` | 3 个模型（含 CubeVisibility） | ❌ | glTF 路径不读 `sampler.interpolation`；`step` 仅在 AIR 导入路径存在（`air_import.rs:696`） |
| `sparse` accessor | 1 个模型 | ⚠ | 实测 `SimpleSparseAccessor` 可导入（走 gltf crate reader）；但量化/JSON 回退等**自建 raw 读取路径不覆盖 sparse**，未做等价性验证 |
| morph targets | 4 个模型 | ✅ | `gltf_import.rs:435` `assemble_morph`（调用点 683） |
| skinning | — | ✅ | `shader.wgsl` `u_joints` |
| `EXT_mesh_gpu_instancing` | 2 个模型 | ✅ | `gltf_instancing.rs`（阶段 C3），旧路线图标 ◐ 已过时 |
| `EXT_texture_webp` | 3 个模型 | ✅ | `gltf_strict_repair.rs:117` 提升 source + `image` 开 webp |

---

## E. 语义错位：本仓有自有实现，但不是该扩展的读取路径

这三项容易被误判为「已支持」，实际 glTF 数据根本进不来：

| 扩展 | 本仓现状 | 后果 |
|---|---|---|
| ~~`KHR_lights_punctual`~~ | **已接（P1-C）**：导入层读扩展、运行时装配进自有方向光/点光系统 | 不再是错位项 |
| ~~`KHR_texture_transform`~~ | **已接（P1-A）**：glTF 导入层逐贴图槽位读扩展，场景材质侧的 `uv_scale` / `uv_offset` / `uv_rotation`（`scene_material.rs:252-259`）仍只服务脚本 API | 不再是错位项 |
| `KHR_materials_variants` | 本仓 `variants` 指地形 / patch 变体 | 材质变体扩展完全没接 |

---

## F. 按影响面排序（补哪个最值）

| 优先级 | 项 | 理由 |
|---|---|---|
| ~~P0~~ | `KHR_draco_mesh_compression` | **已完成** |
| ~~P0~~ | `KHR_materials_unlit` | **已完成** |
| ~~P0~~ | `alphaMode: BLEND` | **已完成** |
| ~~P1~~ | 扩展贴图第二槽位（clearcoat / thickness / specular / sheen / iridescence / anisotropy） | **已完成（P1-B + P1-B-2）**：12 个独立 binding（14..25）、17 位变体 key、预算超限按序降级；实测单材质最多只用到 2 张扩展贴图。clearcoat 的三张图、anisotropy 的 `.rg/.b`、iridescence 的 `mix(min,max,.g)` 均已落地，各向异性切线基也统一到 mesh `TANGENT` |
| ~~P1~~ | `KHR_texture_transform` 的 offset/scale + per-texture | **已完成静态部分（P1-A）** |
| ~~P1~~ | `KHR_lights_punctual` | **已完成（P1-C）** |
| P2 | `KHR_materials_diffuse_transmission` / `scatter` | 植物、蜡、皮肤观感，PotOfCoals/DiffuseTransmissionPlant 类资产直接受益 |
| P2 | `COLOR_0` 顶点色 + `TEXCOORD_1` | 50 / 127 模型；要改 `Vertex` 布局，属结构性改动 |
| P2 | `KHR_node_visibility` | 6 模型、4 required；`CubeVisibility` 同时需要 STEP 插值 |
| P3 | `KHR_materials_variants`、`pbrSpecularGlossiness`、`meshopt`、`basisu`、`cameras`、`CUBICSPLINE` | 用例少或已废弃 |

---

## G. `docs/未完成` 现有 18 份文档的处理建议

| 文档 | 建议 |
|---|---|
| `glTF-Sample-Renderer能力差距与路线图.md` | **已被本文取代**；其中 6 项状态过时（emissive_strength / iridescence / specular / mesh_quantization / webp / animation_pointer / EXT_mesh_gpu_instancing） |
| `PotOfCoals_官方截图与Viewer渲染对比分析.md`、`锅口遮挡渲染核心_问题诊断与方案.md` | **部分闭环，暂不归档**：煤炭不可见已修（`0e62d3d`，资产材质的 transmission 也进半透明段）；但锅口仍黑 —— 折射采样的 snapshot 里该处本就没有煤炭几何，是绘制顺序问题；单面铜锅内壁的暗边也还在。两文记录的「后续待对齐项」仍然有效 |
| `扩展贴图接齐_实施设计.md`、`扩展贴图接齐_架构对照与方案.md` | **已全部实施**（B 类「贴图未接」缺口在 P1-B-2 后清零），结论已并入本文，可归档 |
| `RiggedFigure_*`（3 份）、`asset3d与当前项目_glTF加载渲染核心区别.md` | 调查已完结，结论并入本文 D 类 |
| `AnimatedColorsCube_GIF差异调查.md`、`GIF动画修复_方案C备选归档.md` | 待确认是否已修；若已修则归档 |
| `M2_PLAN.md`、`M2_F_PLAN.md`、`M2_PROPOSAL_CAPABILITY_SLOTS.md` | 计划类，保留 |
| `R1全资产截图抓取方案.md`、`AIR文件导入与截图验证报告.md`、`引擎能力建设方案.md`、`阶段A_严格校验解锁样例详解.md` | 保留（工具链 / 方案基线） |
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
