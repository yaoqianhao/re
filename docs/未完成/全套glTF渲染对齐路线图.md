# 全套 glTF 渲染对齐路线图

> 日期：2026-12-12
> 参考实现：`E:\re\glTF-Sample-Viewer`（Khronos 官方 Viewer，WebGL2）
> 与其内嵌库 `glTF-Sample-Viewer\glTF-Sample-Renderer`（`source/Renderer/shaders/` 共
> **3702 行 GLSL**，是本路线图的算法真源）。
> 本仓对应实现：`crates/r3e-render/src/shader.wgsl`（1879 行）+ `shader_variants.rs`
> + `crates/r3e-asset/src/gltf_*.rs`。
> 目的：把参考实现覆盖的渲染技术逐项对齐，**每一批都能用 R1 像素回归验收**，
> 不做「一次性大重写」。

---

## 0. 参考实现的技术清单（真源）

| 文件 | 行数 | 内容 |
|---|---|---|
| `pbr.frag` | 924 | 主 PBR：IBL + 直接光 + 透射/体积/清漆/虹彩/丝绒/散射全套合成 |
| `textures.glsl` | 466 | 逐槽位 UV（含 `KHR_texture_transform` / `texCoord`）+ 采样函数 |
| `material_info.glsl` | 457 | 各扩展的因子/贴图读取，统一成 `MaterialInfo` |
| `punctual.glsl` | 268 | 点/聚/方向光，含距离衰减窗函数、光锥 |
| `tonemapping.glsl` | 269 | 多套色调映射（Khronos PBR Neutral / ACES / Filmic / Reinhard / Uncharted2） |
| `specular_glossiness.frag` | 227 | `KHR_materials_pbrSpecularGlossiness` → 金属粗糙度转换 |
| `brdf.glsl` | 213 | Lambert / GGX / Smith / Schlick / Charlie(sheen) / 各向异性 |
| `ibl.glsl` | 165 | 漫反射辐照度 + 高光预滤波 + DFG LUT |
| `scatter.frag` | 152 | `KHR_materials_scatter` 体积模式的屏幕空间前表面累积 pass |
| `iridescence.glsl` | 100 | 薄膜干涉（Airy） |
| `splat.frag` / `splat_composite.frag` | — | `KHR_gaussian_splatting` 光栅化与合成 |
| `debug_shape/picking/wireframe` | — | 调试与拾取通道 |

`source/Renderer/` 另有：`environment_renderer.js`（HDR 全景 → 立方体 + 漫反射/高光预滤波链）、
`culling.js`（视锥剔除）、`shader_cache.js`（变体缓存）、`renderer.js`（通道编排：
深度预 pass → 不透明 → 透射背景快照 → 半透明 → 后处理）。

---

## 1. 差距矩阵

标记：✅ 已对齐 / ◐ 部分 / ❌ 缺。

### 1.1 材质扩展（渲染侧）

| 扩展 | 参考实现做法 | 本仓 | 缺口 |
|---|---|---|---|
| metallic-roughness | `getMetallicRoughnessInfo` | ✅ | — |
| `KHR_materials_ior` | `getIorInfo` | ✅ | — |
| `KHR_materials_specular` | `getSpecularInfo`（含 `specularWeight`） | ✅ | — |
| `KHR_materials_clearcoat` | `getClearCoatInfo`（独立法线 + 粗糙度，独立高光叶） | ✅ | — |
| `KHR_materials_sheen` | `getSheenInfo` + Charlie + `albedoSheenScaling` | ✅ | — |
| `KHR_materials_iridescence` | `iridescence.glsl`（Airy）+ thin-film 三通道 | ✅ | 缺 `MATERIAL_IRIDESCENCE` 与 transmission 的耦合项（薄壁虹彩透射） |
| `KHR_materials_anisotropy` | GGX 各向异性 (αt, αb) | ✅ | 切线基已统一；缺「各向异性 + 清漆」叠加时的 α 分离 |
| `KHR_materials_transmission` | 背景快照 + 厚度/衰减 + `KHR_materials_dispersion` 三色折射 | ✅ | 缺 dispersion 的多波长拆分（当前是单一 IOR 偏移） |
| `KHR_materials_volume` | `applyVolumeAttenuation` + 单次散射项 | ✅ | 缺「多散射近似」 |
| `KHR_materials_diffuse_transmission` | `getDiffuseTransmissionInfo` + `pbr.frag:326-377 / 523-644` | ✅ | **B1 已完成（2026-12-12）**：IBL `mix(irr(n)·albedo, irr(-n)·color, factor)`、直接光 `l_diffuse ×= (1-factor)` + 背面 BtDF、`(1 - transmissionFactor)` 镜面透射互斥、正面透射率 `1 - F(ndv)`、两张图各占 binding 26/27（强度取 **A 通道**）。未做：与 `KHR_materials_volume` 的厚度衰减耦合（本仓 fs 里没有模型缩放，样本也无此组合） |
| **`KHR_materials_scatter`** | 薄壁模式（`thickness=0`）+ 体积模式（`scatter.frag` 前表面累积 + 屏幕空间 SSS） | ✅（B4） | **B4 已完成（2026-12-12）**：薄壁按规范改写表面 BSDF（`mix(specular_btdf·baseColor, scatter_bsdf, scatterStrength)`，`forward=(1+g)/2` / `backward=(1-g)/2`）；体积模式用**薄壁近似 + 光学深度权重** `1-exp(-thickness/σ_t)`，**不新增 pass**（零迁移由构造保证）。未做：真正的屏幕空间 SSS / 随机游走 —— 原计划的那个 pass 没有建 |
| `KHR_materials_retroreflection` | `getRetroreflectionInfo` + `pbr.frag:338 / 423-443`（只换镜面 IBL 采样方向，**不改直接光**） | ✅ | **B2 已完成（2026-12-12）**：`v_retro = reflect(-v,n)` 两次反射抵消成「沿视线采环境」，本仓写作 `mix(v, n, r²)` + 复用同一个 split-sum `ab`；`retroreflectionTexture` 取 **`.r`**、binding 28、槽位 19。未做：开 HDR 探针 / 平面反射时 retro 这一份仍采解析天空 |
| `KHR_materials_pbrSpecularGlossiness` | `specular_glossiness.frag` 的转换公式 | ✅ | **B2 已完成（2026-12-12）**：导入期把 SG 转 MR（纯 CPU，`gltf_spec_gloss.rs`），含 `diffuse × (1-max3(specular))` + 金属项 + 两张贴图合成；渲染侧一行未改 |
| `KHR_materials_unlit` | 短路 | ✅ | — |

### 1.2 顶点 / 纹理属性

| 项 | 参考实现 | 本仓 | 缺口 |
|---|---|---|---|
| `TEXCOORD_1` + `texCoord` 覆盖 | `textures.glsl` 逐槽 `getXXXUV()` | ✅（B3） | — |
| `COLOR_0` 顶点色 | `v_Color` 乘进 baseColor | ✅（B3） | — |
| `KHR_texture_transform` | 逐槽 offset/scale/rotation | ✅ | — |
| `KHR_mesh_quantization` | 属性级反归一化 | ✅（B0） | — |
| `KHR_meshopt_compression` / `EXT_meshopt_compression` | meshopt 解码 | ✅（B7 前半） | — |
| `KHR_texture_basisu` | KTX2 解码 | ✅（B7 后半） | — |
| morph targets | `animation.glsl` | ✅ | — |

### 1.3 光照 / IBL / 后处理

| 技术 | 参考实现 | 本仓 | 缺口 |
|---|---|---|---|
| 点/聚/方向光 | `punctual.glsl` | ✅ | — |
| IBL（辐照度 + 预滤波 + DFG） | `ibl.glsl` + `environment_renderer.js` | ✅ | — |
| 多套色调映射 | `tonemapping.glsl`（5 套） | ◐ | 已有 Khronos Neutral / ACES 一类；缺 Filmic / Uncharted2 / Reinhard 的严格移植（可选） |
| 阴影 | 参考实现**没有**（只有 punctual 无阴影） | ✅ 超出 | 本仓有（点光立方 / 聚光锥） |
| SSAO / 体积雾 / 上帝光 / froxel | 参考实现**没有** | ✅ 超出 | — |
| Gaussian splatting | `splat.frag` | ✅（B8 / A-1） | **B8 已完成（2026-12-12 / 12-13）**：导入 + splat pass（CPU 投影 → 远到近排序 → 前向合成）+ SH 1–3 阶方向性 + 两种 `colorSpace`。样本内 **0 个 splat 资产**，故验收靠自建的 15 个夹具与 54 条判据，R1 只用来证明零迁移。**A-1（2026-12-13）**：`lin_rec709_display` 有了独立映射 —— splat 改为 composite **之后**叠加的显示域图层，曝光 / 色调映射不再乘到它头上（方案 §12.7）。**跨颜色空间的组间顺序已正确（2026-12-13）**：按全局远→近序列切成同 `colorSpace` 的连续段，段内声明空间合成、段间按顺序 over —— over 满足结合律，等价于一次算完（方案 §12.3）。 |

### 1.4 场景语义（会影响「渲出来对不对」）

| 项 | 参考实现 | 本仓 | 缺口 |
|---|---|---|---|
| `KHR_materials_variants` | 运行时切换 | ✅（B6 收尾） | **B6 已完成（2026-12-12）**：导入期读变体名表 + 每个 primitive 的 mappings → 逐分段一条与变体等长的槽位表；运行期 `Scene::material_variants` 按名字/序号选择，渲染侧每帧查表（**不重建网格 / 不重建材质缓存 / 不涨 uniform**）。**默认不选**（选中的话 32 个变体基线全变），作用域是整个资产。**脚本入口已接（2026-12-13）**：`material_variants` / `select_material_variant` / `select_material_variant_index` / `clear_material_variant` / `selected_material_variant`，按资产路径寻址（`AssetId::from_path` 归一化）。未接：协议 / RPC 层入口 |
| `KHR_node_visibility` | 节点可见性 + 动画 | ✅（B6 前半） | **B6 已完成（2026-12-12）**：静态部分把 `visible` 沿父链折成**有效值**；动画按 pointer 的 `/nodes/N/…/visible` 逐帧 STEP 写回；灯用「强度 0 / 基线」表达不亮，不改灯本身 |
| `cameras` | 场景相机可切换 | ◐（B6 后半） | **B6 已完成导入 + 登记（2026-12-12）**：`CameraAsset` 透视 / 正交双形态，登记进 `Scene::asset_cameras`，名字 `<资产 stem>/<相机名>`。**只登记不接管** —— 16 模型 / 32 变体的构图会全变，启用必须显式 `Scene::apply_asset_camera`。**正交相机已补齐（2026-12-13）**：`Camera::projection` 枚举化（`Perspective` 缺省 / `Orthographic{xmag,ymag}`），投影 / 阴影拟合角点 / 拾取射线 / splat 雅可比 / 平面反射全链路认两种投影；`apply_asset_camera` 不再拒绝正交（也不做 `xmag→yfov` 换算）。缺的只剩**相机动画**（pointer 打 `/cameras/N/…`，样本内无用例） |
| 动画 `STEP` / `CUBICSPLINE` | `animation.glsl` | ✅（B5 前半） | **B5 已完成（2026-12-12）**：`STEP` 加 `AnimTrack.step`，区间**左闭右开**（写成闭区间会让整条轨道晚一帧跳变）；`CUBICSPLINE` 在导入期按 `(in, 顶点, out)` 三段切分 + 附录 C Hermite，四元数求值后归一化，并在**原始区间内部加密**（每段 3 个内点，5 帧 → 17 帧）—— `AnimKey` 装不下切线 |
| `KHR_animation_pointer` 全路径 | 逐贴图 UV + 可见性 + 灯光 | ✅ 108/108（B5 后半 + B6 前半） | **样本内全覆盖**：`baseColorFactor` 1 条、`KHR_texture_transform` 105 条（B5 后半，`AnimationPointerUVs` 103 条收敛成 **99 条逐槽轨道 / 19 槽**，运行期按 `TEX_UV_OFFSET(592)+slot*32` 热写 32 字节、不涨 uniform）、`KHR_node_visibility/visible` 2 条（B6 前半）。**样本外的灯光强度通道也已接（2026-12-13）**：`lights/N/intensity` → `IntensityTrack`（STEP / LINEAR / CUBICSPLINE 加密），按**灯定义**展开到所有引用它的节点，与可见性正确组合；验收靠 4 条导入夹具 + 4 条运行期判据 + 3 条采样单元（样本内无此用法）。缺：灯颜色动画 |
| `EXT_mesh_gpu_instancing` | ✅ | ✅ | **已修（2026-12-22，`e1b91af`）**：实例 TRS 乘在资产摆放（`spec`）**外层**、`ObjectDesc.rotation` 按**角度制**换算，取景改用 `AssetEntry::instanced_aabb`（逐实例 `T·R·S` 顶点并集）。修复前 125 个实例只铺开成「一个巨方块」，见 §5.4 |
| `EXT_texture_webp` | ✅ | ✅ | — |

### 1.5 运行时 / 交互 / 物理扩展（原判「明确不做」，2026-12-12 已做）

这五项此前被排除在「渲染对齐」之外，理由是「与渲出来像不像无关」。这个判断对**像素**成立，
对**资产能不能被完整消费**不成立：资产里写了物理与行为图，加载器读不懂就等于丢掉一半信息。
本轮把它们接到导入层 + 内核运行时语义，**渲染侧一行未改**（所以像素零迁移是必然结果，不是运气）。

| 扩展 | 落点 | 钉住什么 |
|---|---|---|
| `KHR_interactivity` | `r3e-core/src/interactivity/`（8 个文件）+ `r3e-asset/src/gltf_interaction.rs` | 153 个操作表的求值、十种值签名、`values`/`flows` 插座形态、前向引用拒绝、未支持操作降级 no-op、事件冒泡 |
| `KHR_physics_rigid_bodies` | `crates/r3e-asset/src/gltf_physics.rs` | `motion` 与 `collider` 平级、`mass=0`/`inertiaDiagonal` 分量 0 = 无限、关节默认互不碰、`collisionFilters` 双向判定、缩放三轴全 0 形状禁用 |
| `KHR_implicit_shapes` | `crates/r3e-asset/src/gltf_shapes.rs` | 球/盒/圆柱/胶囊中心在原点、圆柱与胶囊沿 +Y、平面法线 +Y、退化形状禁止、2.1 顶层 `shapes[]` 优先 |
| `KHR_node_hoverability` / `selectability` | `crates/r3e-asset/src/gltf_interaction.rs` | 单布尔字段（默认 true）、**沿父链继承**、拾取跳过不可交互命中 |
| `KHR_accessor_float64` | `crates/r3e-asset/src/gltf_f64.rs` + `gltf_primitive.rs` | `componentType = 5130`、必须进 `extensionsRequired`、窄化到 f32 并统计丢精度分量 |

**一个必须先说的事实**：`glTF-Sample-Assets` 的 345 个变体里，这五个扩展**一个都没有**
（逐文件 grep 为 0）。所以本轮**没有样本可回归**，验收只能靠自建夹具 ——
`crates/r3e-asset/tests/gltf_ext_interactivity_physics.rs` 四条契约 + `r3e-core` 的 28 条库内测试。
任何「跑样本都过了」的说法在这五项上都不成立，只能看夹具钉了什么。

**本轮边界（没做的部分）**：三个宿主还没实现 ——
把 `PhysicsScene` 转成 `r3e-physics` 的世界、把 `GraphHost` 接到 `r3e-doc` 的写入口
（`pointer/set` 落成可撤销事务）、把 `hoverable` 过滤接进拾取射线。
接口都留好了（`GraphHost` trait、`first_hoverable` / `first_selectable`），但**没有接**，
所以现在这些数据「读得对、跑得动、还没驱动物件」。

---

## 2. 分批实施

**状态：B0–B8 九批全部完成（2026-12-12 ~ 12-13），本路线图的 B 系列到此收尾。**

每批独立可验收：**契约测试 + R1 像素回归**（基线 `snapshot/`，容差与 L1 同源）。
基线在 2026-12-13 重冻过两次：先是加了 `normalTexture.scale` / `occlusionTexture.strength`
之后的 **418 项**（345 PNG + 73 GIF），随后截图口径改成**五视图**（front/iso/top/side/back）
再冻成 **1662 项**（1597 PNG + 65 GIF），复跑 1662/1662 逐字节一致 ——
下表各批记录里出现的 397 / 410 / 418 是**当时**的基线与产物规模，不是笔误。
那两代数字**都已作废**：2026-12-22 按实测重冻为 **1798 项**（1725 PNG + 73 GIF，
覆盖 153 模型 / 345 变体），重冻后全量复跑 1778 项逐字节一致、超差 / 新增 / 缺失均 0
（另 20 项「基线不可复现」是两个 pointer 动画模型的静态图，最大差 0）。当前口径见 §5.5
与 `R1全资产截图抓取方案.md` §11.4，本段之前提到的 1662 / 1597 / 65 只作历史追溯。

| 批 | 内容 | 为什么这个顺序 | 验收 |
|---|---|---|---|
| **B0** | panic 兜底（basisu source 提升）+ 量化 POSITION/TEXCOORD/JOINTS/WEIGHTS/morph 自建解码 | 唯一会崩的路径，先止血。「加载失败」比「渲得不像」严重 | **已完成（2026-12-12）**：345 变体 **340 成功 / 5 失败（全是 meshopt）**，panic 0；R1 397 项逐字节一致（零迁移）+ 13 项新增 → `crates/r3e-asset/tests/gltf_compressed_import.rs`（3 条） |
| **B1** ✅ | `KHR_materials_diffuse_transmission`（含两张贴图） | 5 模型、33+31 处贴图，比 COLOR_0/TEXCOORD_1 总量还大；算法三段（正面让位 / 背面辐照 / 背面 BtDF）**全部走变体注入** —— 常驻 fs 实测会让无关资产差 2 像素 1 LSB | `DiffuseTransmissionTest` 四图对照；R1 `410 → 384 逐字节一致 / 0 容差内 / 13 超差（全是 5 个带该扩展的模型）/ 13 新增`；零迁移靠「主文件零算法 + 变体注入」由构造保证；顺带修掉「双面 × 变体」误剔（3 模型 5 项，基线已选择性重冻）；详见 `glTF接入能力清单_归档_20261214` §A-5 |
| **B2** ✅ | `KHR_materials_retroreflection` + `pbrSpecularGlossiness`（导入期转换） | 各 1 模型，改动极小，先清干净 | **已完成（2026-12-12）**。① `pbrSpecularGlossiness`：导入期转 metal-rough + 两张贴图 CPU 合成（`gltf_spec_gloss.rs`，**shader 零改动**），`SpecGlossVsMetalRough` 的 SG 与 MR 半边字段级相等；② `retroreflection`：镜面 IBL 换采样方向再 `mix`（`.r` 通道强度图，仍走变体注入），`TrafficCone` 锥面反光圈生效；因子借 `pbr_extras7.y` 不涨 uniform，位宽第三次扩张（槽 20 / `VariantKey` 22 位 / binding 28）。R1 `410 → 380 逐字节一致 / 0 容差内 / 17 超差（13 漫透射 + 2 specGloss + 2 TrafficCone）/ 0 基线不可复现 / 13 新增`，详见 `glTF接入能力清单_归档_20261214` §A-6 / §A-7 |
| **B3** ✅ | `COLOR_0` + `TEXCOORD_1`（`Vertex` 布局 + 逐槽 `texCoord`） | 结构性改动，牵连全管线；但一次改完 10+9 个模型 | **已完成（2026-12-12）**：`Vertex` 72 → 96 字节、8 个顶点属性，两项占 location **12 / 13**（原计划 16/17 撞上 `max_vertex_attributes = 16` 的硬上限，管线当场崩）。顶点色走 **vs 乘法**（`out.color = in.color * in.vcolor`），fs 一行不改；`texCoord` 是逐贴图属性，故用 **20 位位图**借 `ext_map_flags4.w`（不涨 uniform），采样点统一过 `slot_uv_pick`；只带算法位的变体**不裁贴图**（`TRIM_MASK` 判据），否则 bind group 不兼容。`MultiUVTest` 从「镜像的警告文字」变成「彩面压绿 logo」；`VertexColorTest` 只差 0.32%（底色是黑底 + 彩对勾，顶点色只对那几格可见，已用 `discard` 探针确认值真的送到）。R1 全量 `410 → 336 逐字节一致 / 0 容差内 / 61 超差（B2 的 17 + 新增 44，回退 0）/ 13 新增`，44 项全部落在带 `COLOR_0` 或 `texCoord:1` 的模型上。详见 `glTF接入能力清单_归档_20261214` §A-8 |
| **B4** ✅ | `KHR_materials_scatter` 薄壁模式；体积模式（原计划新增 SSS pass） | 薄壁只改材质项；体积要新 pass，拆两步 | **已完成（2026-12-12），但体积模式没做 pass**：薄壁严格按规范改写表面 BSDF（`mix(specular_btdf·baseColor, scatter_bsdf, scatterStrength)`，`forward=(1+g)/2` / `backward=(1-g)/2`）；体积模式改用**薄壁近似 + 光学深度权重** `1-exp(-thickness/σ_t)`（`σ_t = 1/attenuationDistance`，缺省 0 时必须关掉散射），**不做随机游走/扩散 pass** —— 换回来的是零迁移由构造保证（算法全部走 `inject::scatter` 变体注入，主 `shader.wgsl` 一行不留）。`VariantKey` 24 → **27 位**且位号不再等于下标（散射两张图排 24/25，故新增 `EXT_BITS` 表）、`MaterialUniform` 1200 → **1296** 字节、`UV_SLOT_COUNT` 20 → **22**、binding 上限 28 → **30**。四份样例：`ScatterTest`（薄壁）/ `ScatterPlant`（薄壁 + mask）/ `ScatterAnemone`（体积但 `atten=0`，散射按 σ_t=0 正确关闭）/ `ScatteringSkull`（体积，从全黑不透变成磨砂青玻璃）。坑记两个：**散射色只染透射光不染正面漫反射**、**`attenuationDistance = 0` 要关散射**。详见 `glTF接入能力清单_归档_20261214` §A-9 |
| **B5** ✅ | 动画语义：`STEP` / `CUBICSPLINE` / pointer 全路径 | 影响 GIF 回归与 `AnimationPointerUVs` | **已完成（2026-12-12）**。**前半**：`STEP` 加 `AnimTrack.step`（区间**左闭右开**，写成闭区间会让整条轨道晚一帧跳变）；`CUBICSPLINE` 在导入期按 `(in, 顶点, out)` 三段切分 + 附录 C Hermite，四元数求值后归一化，并在**原始区间内部加密**（每段 3 个内点，5 帧 → 17 帧）—— `AnimKey` 装不下切线。R1 `410 → 329 一致 / 68 超差 / 新增 2`。<br>**后半**：`RotationTrack` → `UvTrack`（`material_index` + **槽位** + `UvKey{offset,rotation,scale}`），`gltf_rotation_anim.rs` 换成 `gltf_uv_anim.rs`：按 pointer 路径里的贴图名映射到 `UV_SLOT_*`（`KHR_texture_transform` 的**前一段是字面量 `extensions`**，按「前一段」读会 103 条全落空），三通道时间轴合并、缺值回落静态 `slot_uv`；`AnimationPointerUVs` 103 条 → **99 条逐槽轨道 / 19 槽**。运行期 `Scene::uv_anims` → `material_uv_overrides`（每帧无条件清空），渲染侧按 `TEX_UV_OFFSET(592)+slot*32` **热写 32 字节**，**不涨 uniform、不重建 buffer**，并带退场还原（`GpuMaterial.uv_static`）。R1 全量 `410 → 326 一致 / 0 容差内 / 71 超差 / 0 基线不可复现 / 13 新增`，相对前半 **+4 项（`PotOfCoalsAnimationPointer` 2 变体 × {gif 6.07%, png 1.31%}，差异整块落在炭火上）/ 回退 1 项（`CommercialRefrigerator` 已知抓图抖动）**，`AnimationPointerUVs` 的 4 项比例略增（gif 1.72%→2.06%）但仍是同一批像素。详见 `glTF接入能力清单_归档_20261214` §A-10 |
| **B6** ✅ | `node_visibility` / `materials_variants` / `cameras` | 场景语义，改动集中在运行时 | 单模型像素 + 契约 | **`node_visibility` 已完成（2026-12-12）**：静态部分把 `visible` 沿父链折成**有效值**存进 `NodeAsset::visible`（节点 10「自己 true 但两层祖先隐藏」是分界），网格装配 / 灯装配 / 渲染各读一份；动画部分按 `/nodes/N/…/visible` 读布尔 accessor，`Scene::visibility_anims` 逐帧 STEP 写回节点，灯用「强度 0 / 基线」表达不亮（基线取装配后已 `sanitized()` 的值）。<br>**`cameras` 已完成（2026-12-12）**：`gltf_cameras.rs` 读 `cameras` + `nodes[].camera`，产出 `CameraAsset`（透视 / 正交双形态，位置朝向按节点世界矩阵，**glTF→引擎乘 `diag(1,1,-1)`**，故相机本地 -Z 在引擎空间是 **+Z**）；`spawn_asset_cameras` 登记进 `Scene::asset_cameras`（名字 `<资产 stem>/<相机名>`）。**只登记不接管** —— 16 模型 / 32 变体的构图会全变，启用必须显式 `Scene::apply_asset_camera`（正交相机被拒绝并告警）。零迁移由「装配前后 `scene.camera` 字段一个不变」的测试守住。<br>**`materials_variants` 已完成（2026-12-12，B6 收尾）**：`gltf_variants.rs` 从原始 JSON 读「变体名表（根部）+ 每个 primitive 的 mappings」（gltf-json 没有这个扩展的类型）→ `AssetEntry::material_variants` + `MaterialPart::variant_materials`（每个分段一条与变体等长的槽位表，全 `None` ≠ 空表）；运行期 `Scene::material_variants` 按名字/序号选择，渲染侧 `GpuPart::material_for(selection)` 每帧查一次表 —— **不重建网格、不重建材质缓存、不涨 uniform**。**默认不选**（选中的话 32 个变体基线全变），作用域是**整个资产**而不是单个实例（材质键在网格上，这是当前架构唯一自洽的作用域）。7 个带该扩展的资产单模型 R1 与改动前**逐字相等**（含 `SheenChair` 9.986% / `ChronographWatch` 9.484% / `CarConcept` 5.075% 这三个既有超差项，坏点数与最大差一模一样）。详见 `glTF接入能力清单_归档_20261214` §A-12 |
| **B7** ✅ | meshopt / KTX2 解码（纯 Rust） | 独立工程，需要引依赖或自写解码；B0 之后不再崩，可以最后做 | 5 + 7 个变体出图 | **B7 已完成（2026-12-12，前后半各一个提交）**。<br>**前半 meshopt**：`gltf_meshopt.rs` 在 `gltf::Gltf::open` **之前**把 `bufferViews[].extensions` 解压回 fallback 缓冲（补**虚拟 uri** `r3e-meshopt:<下标>`，不落盘不 base64，序列化回字节再解析），于是所有下游读取路径一行不改。三种 mode 是**三个解码器**：`ATTRIBUTES`（头 `0xA0`）、`TRIANGLES`（`0xE0`）、`INDICES`（`0xD0`，自己写 `decode_sequence`——把索引序列交给三角形解码器会 `InvalidHeader`）。顶点流自写 `meshopt_vertex.rs`（v0 + v1；`meshopt-rs` 0.1.2 只支持 v0，`meshopt-pure` 要 rustc 1.88 越过 MSRV 1.79），v1 多出的控制字与 `{0,1,2,4,8}` 位宽表按上游 `vertexcodec.cpp` 逐句对齐。反滤镜：OCTAHEDRAL / EXPONENTIAL 用 `meshopt-rs`，**QUATERNION 与 COLOR 自己写** —— `meshopt-rs` 的 QUATERNION 把分量读成 `u16`，负值变成 `65314`，`w` 恒为 0（`BrainStem` 的旋转轨整条塌成麻花），这是本轮最大的坑。零迁移由 `expand` 对**没有该扩展的资产返回 `None`** 保证；`MeshoptCubeTest` 自带未压缩 fallback，**60+ 个压缩视图逐字节相等**钉住位编码 + 反滤镜，`BrainStem` / `DragonAttenuation` 钉拓扑/包围盒/动画姿态。R1 `BrainStem` 8 一致 / 0 超差 + 4 新增（meshopt 两个变体的 png+gif 从「加载失败」变成出图），`DragonAttenuation` 2 一致 + 2 新增，`MeshoptCubeTest` 0 一致 / 2 超差（与 B5 全量的 28295/1.0234%/51、7745/0.8404%/51 **逐字相同**，既有偏差）+ 2 新增。详见 `glTF接入能力清单_归档_20261214` §A-13。<br>**后半 KTX2**：`KHR_texture_basisu` 的 KTX2 贴图按**魔数**在 `decode_image` 入口分流，`gltf_ktx2::decode` 用纯 Rust 的 `basisu` 转成 RGBA8（样本 60 个 `.ktx2` = 36 个 UASTC+Zstd + 24 个 ETC1S+BasisLZ，两条码流都支持）；只取 level 0、不做 gamma 变换、失败降级成空槽。依赖面只剩 `basisu` —— `basis-universal*` / `ktx2-rw` 都是 C++ 绑定，`ktx2` 只有容器没有转码。判据：两种码流各自出图且非纯黑 > 99%；与同模型 PNG 逐像素对账（UASTC 实测 max 20 / mean 0.48，ETC1S 实测 max 109 / mean 1.61，通道换序或块错位会让 mean 直接到几十）。R1 单模型：`AnisotropyBarnLamp` 2 一致 + 1 新增、`FlightHelmet` 1 一致 + 1 新增、`StainedGlassLamp` 2 一致 + 1 新增、`ChronographWatch` 6 超差（全是非 KTX2 变体的既有 9.4835%/181 与 7.5233%/187）+ 2 新增、`CarConcept` 4 超差（既有 5.0749%/160）+ 2 新增。详见 §A-14 |
| **B8** ✅ | `KHR_gaussian_splatting` | 新渲染范式（点云光栅化 + 合成），自成一块 | **B8-a（2026-12-12）/ B8-b / B8-c（2026-12-13）全部完成，B8 收尾**。方案文档：`docs/未完成/B8_gaussian_splatting_PLAN.md`。此批与前七批**验收口径不同**：样本内 0 个 splat 资产（153 模型逐 grep `gaussian` / `splat` 全为 0，官方 Sample-Assets 目录也没有），**R1 对「splat 画对了没有」无用**，验收换成「自建夹具 + 数值判据」；但**对「有没有碰坏老路径」R1 仍然可用** —— 收尾后核实基线一直在，补了全量实证，见本行末尾与方案 §13。已钉的口径：primitive `mode` MUST 为 `POINTS`(0)；`kernel` 仅 `"ellipse"`；`colorSpace` 必需（`srgb_rec709_display` / `lin_rec709_display`）；SH 阶数不可部分定义；3σ 截断；back-to-front 按到**相机原点**距离排序；合成 `C = Σ c_i·α_i·Π_{j<i}(1−α_j)`；splat MUST 忽略引用的 glTF 材质。<br>**B8-a 交付**：`scripts/gen_splat_fixtures.py` 生成 **14 个夹具**（single / pair / aniso / quantized / sh / lin + 8 个拒绝），`gltf_splat.rs`（628 行）从**原始 JSON** 读带前缀的属性下标（`gltf` crate 的 `Semantic` 枚举里没有这些名字，落进 `Checked::Invalid`）+ 8 条校验（kernel / projection / sorting / colorSpace / SH 阶数 / mode / 负 scale / opacity 越界 / 非单位四元数），落点是 `AssetExtensions::splats`（**默认空 → 零迁移由构造保证**）。**`import_mesh` 一行未改**：`POSITION` 是裸的标准语义，splat primitive 本来就被当成 `mode = 0` 的点云画出来 —— 这正是规范要求的回退形态，所以「回退渲染」是白拿的。判据 **16 条**（6 单元 + 10 集成），含「8 条违规各映射到自己的拒绝变体」与「违规后资产仍能导入但 splats 为空」。<br>**三坑**：① 带前缀属性名让严格校验报 `attributes["<invalid semantic name>"]: Invalid value`，`gltf_strict_repair` 必须加这一句（收得很窄；样本内 153 个模型 0 个带未知语义，零影响）；② `Primitive::attributes()` 会在 `Checked::Invalid` 上 panic（本仓 0 调用点，**不能新增**）；③ 夹具 scale 被 `unorm8` 卡在 1/255（`0.05 → 13/255`），期望值表必须按量化后的精确值写。<br>**B8-b 交付**：投影数学全部在 **CPU**（`r3e_core::splat`：`SplatCloud` 从 `r3e-asset` 搬家过来，因为 `r3e-render` 只许依赖 core；`project_covariance` 做 `Σ = L·R·diag(s²)·Rᵀ·Lᵀ` → 透视雅可比 → 像素 2×2 逆协方差 → 3σ 半边；`sort_far_to_near[_with]` 做全排序与 1024 桶降级），着色器（`splat.wgsl`）只做实例化 quad + `exp(-0.5·dᵀAd)` + `w < exp(-4.5)` 丢弃 + 预乘 `(c·α, α)`。**quad 尺寸与丢弃阈值同源**，所以两者能用同一条单元判据钉住。取数经 `MeshProvider::mesh_splats`（返回**切片**、默认 `&[]`，让「没有 splat 的资产」在热路径零分配）；`SplatCloud` 加 `mesh: u32`，资产侧在导入末尾按 `mesh` 稳定排序后用 `partition_point` 二分出连续一段。pass 用 `LoadOp::Load`（清屏会抹掉同帧三角形）、放在 3D 链路**最末端**（edge 之后、composite 之前）—— splat 是 display-referred，不该被雾 / 遮蔽 / 描边改写。判据 **22 条**（14 单元 + 5 收集 + 3 headless GPU 像素），含「3σ 外逐字节等于清屏值」「对调绘制顺序后颜色必须变」。<br>**B8-c 交付**：SH 1–3 阶方向性（`r3e_core::splat::sh_basis` 逐条抄规范附录 A 的基函数含 Condon–Shortley 相位，槽序与导入打包一致；方向取「相机 → splat 均值」，`0.5 + Σ Y·c` 后钳到 `[0,1]`）。**节点旋转绕开了 Wigner-D** —— 每一阶 SH 在旋转下封闭，「用 Wigner-D 转系数再求值」与「把求值方向反向旋转」是同一个函数，所以导入时存 `sh_rotation`（glTF 轴、不镜像），求值时方向先 Z 取反再乘逆旋转，零截断误差。<br>**`colorSpace` 的合成顺序被规范 MUST 打翻重做**：B8-b 的「逐 splat 先转线性再混合」违反 "all intermediate rendering steps (including but not limited to alpha blending) MUST be performed before any color gamut or transfer function conversions"。改成两段 —— splat 先画进自己的 `Rgba16Float` 目标（**声明空间**里预乘前向合成），再由 `splat_resolve.wgsl` 逐像素「反预乘 → 解码 → 重新预乘」over 到 HDR；两种空间用动态偏移的两槽 uniform 区分（`write_buffer` 是全帧一次性的，共用偏移会互相覆盖）。同一份数据下两种做法读数差 **0.16**。<br>判据新增 **10 条**（单元 6 + 收集 2 + 像素 1 + 跨实现对账 1），B8 合计 **51 条**，夹具 **15 个**（新增 3 阶 SH 一档，5 个方向的期望值由 Python 侧独立实现算出，两边零共享）。**A-1（2026-12-13）补掉两条边界之一**：`lin_rec709_display` 现在有独立映射（显示域图层在 composite 之后叠加，曝光 / 色调映射不参与，方案 §12.7，判据 `tests/splat_display_domain.rs` 3 条）。**另一条也已收口（同日）**：跨颜色空间的组间顺序改为「按全局远→近切连续段」，段内声明空间合成、段间按序 over（over 结合律 ⇒ 等价于一次算完，方案 §12.3），判据再 +3 条（收集 7 → 9、像素 4 → 5），B8 合计 **54 条**。<br>**收尾后基线已恢复（2026-12-13）**：此前「R1 不可用」是查错了层级（基线一直在 `glTF-Sample-Assets/screenshot/snapshot`）。全量 345 变体 **100% 出图**（此前失败的 16 个全好了）→ 418 项；对旧基线 315 逐字节一致 / 78 超差 / 21 新增，**78 项逐项归因到 B1–B7 与 P1-B、21 项新增全是压缩变体出图**；重冻为 418 项后复跑 **418/418 逐字节一致**。B8 零迁移因此有三重证据（构造 / 315 项对旧基线一致 / 两次全量 417 项相同），详见方案 §13 |

---

## 3. 与现有文档的关系

- `docs/未完成/glTF剩余未接入项.md`：**还剩什么没接**的真源（按组给出影响面、下手点、建议顺序）。
- `docs/已完成/glTF接入能力清单_归档_20261214.md`：**已接项的证据与统计口径**的真源（每个扩展读了哪个通道、哪批 R1 数字；本路线图不重复数字）。
- 本文：**实施顺序与算法对照**的真源。
- 三文冲突时以清单为准（它按实测扫描，逐项有代码证据）。

---

## 4. 实施纪律

1. **真源优先**：材质数学照抄参考实现的公式与通道语义（`.r/.g/.b/.a` 不能猜），
   WGSL 里保留一行注释指向 `material_info.glsl:行号`。
2. **零迁移**：不含该扩展的资产必须逐字节不变；每批都要跑 R1 全量。
3. **不单模型特判**：任何 `if model == "X"` 都算缺陷。
4. **强制预算**：`SAMPLED_TEXTURE_BUDGET = 12`；新增槽位先算占用，超了就按既有降级顺序处理。
5. **每批一个提交**，提交信息写清「对齐参考实现的哪一段」。
6. **基线唯一**：`snapshot/` 只有一份，重冻前先备份（`snapshot.bak-<日期>`）；冻结后必须
   立刻复跑一次全量并确认全绿，否则不算冻成功。

---

## 5. B 系列之后还剩什么（2026-12-13 汇总）

九批做完的净效果：**345 个变体 100% 出图**（此前 16 个失败），sample 内所有 glTF 扩展
要么已接、要么已登记为「样本外扩展」并用夹具钉住。剩下的都是**边界与长尾**，没有
「不做就不能继续」的阻塞项。按性质分四类：

### 5.1 能力边界（已实现，但仍有明确的没做）

| 项 | 现状 | 缺口 |
|---|---|---|
| splat 跨颜色空间的组间顺序 | **已正确（2026-12-13）**：按全局远→近序列切成同 `colorSpace` 的**连续段**，段内声明空间合成、段间按顺序 over（over 满足结合律，等价于一次算完）；段数超 `MAX_SPLAT_SEGMENTS`(64) 才退回按空间归并，并把 `SplatStats::cross_space` 标成 `Grouped` | 只剩「段数超限那一档」的顺序不保证 —— 可观测（`Grouped`），不是沉默的近似 |
| `KHR_animation_pointer` 的灯光强度 | **已接（2026-12-13）**：`lights/N/intensity` → `IntensityTrack`（STEP / LINEAR / CUBICSPLINE 加密），运行时按**灯定义**展开到所有引用它的节点；与可见性正确组合（可见 → 曲线值，不可见 → 0） | 灯**颜色**动画（`lights/N/color`）没接，样本内也无用例 |
| `KHR_materials_variants` | **脚本入口已接（2026-12-13）**：`material_variants` / `select_material_variant` / `select_material_variant_index` / `clear_material_variant` / `selected_material_variant`，按资产路径寻址 | 协议 / RPC 层仍没有对应方法（编辑器侧要改变体还得靠场景重载） |
| `normalTexture.scale` / `occlusionTexture.strength` | **已接（2026-12-13）**：两个**标量包装器属性**此前根本没读过（不在任何清单里，属于漏项）。法线按 `normalize(vec3(n.xy·s, n.z))` 缩放切线 XY；AO 按 `mix(1.0, tex.r, strength)` —— **`strength = 0` 是「完全不遮蔽」的合法值**，不能被当成「未声明」。载体是 uniform 新增的 `surface_scale`（x = scale、y = strength，缺省 **1.0**） | — （`clearcoatNormalTexture.scale` 同样没读，但样本内 0 用例） |
| 逐贴图采样器（`samplers[]` 的 `wrapS/wrapT/magFilter/minFilter`） | **wrap 已接（B5，2026-12-13）**：`MaterialData::wrap_modes` 逐槽存模式号，`WRAP_TEX` 变体把每个采样点换成 `sample_wrap(贴图, uv, wrap_id(槽))`（binding 31 模式号 uniform + 32–38 七个补充采样器）。**filter 仍未接**：全链路固定 `Linear/Linear/Linear` + 各向异性 4 | **filter 是独立的下一批**：18 个模型 / 49 个变体的 `magFilter/minFilter` 与缺省不同（其中 7 个模型把 mipmap 关掉了：`NEAREST` 或 `LINEAR`）。wrap 的落地方式见能力清单 §A-19；filter 不动 shader 文本，只换采样器对象与 mip 生成，迁移面比 wrap 小。当初估计「要动贴图缓存键」只对 filter 成立（关 mipmap 要改上传），wrap 不需要 |
| `KHR_texture_transform.texCoord` | 参考实现里 `transform.texCoord` **覆盖**贴图槽自己的 `texCoord` | **未读**：只读 `offset/rotation/scale`（`uv_transform_of` / `uv_transform_of_json`），逐槽 UV 选择仍只认 `textureInfo.texCoord` | 样本里 46 处带 `texCoord`（6 个文件），**值全是 0**、与缺省一致，所以当前**零像素影响** —— 属「漏项但无样本可验」，接的时候也没有迁移面 |

> 2026-12-13 消掉七条：`lin_rec709_display` 的独立映射（A-1，splat 改为 composite
> **之后**叠加的显示域图层，曝光 / 色调映射不再乘到它头上）、`cameras` 的正交相机
> （`Projection::Orthographic`，投影 / 阴影拟合 / 拾取 / splat 全链路）、上表三条
> （splat 段序 / 灯强度 / 变体脚本），以及**基础贴图的两个标量包装器属性**
> （`normalTexture.scale` / `occlusionTexture.strength` —— 它们此前根本没进过清单，
> 是查缺补漏时发现的漏项）—— 至此 B8 方案 §12.6 列的两条边界与 B6 留下的两条尾巴全部收口。
>
> 消掉这一条要付的代价写在 R1 里：**33 项产物有意迁移**（13 个模型，逐一对应到字段值，
> 零溢出），旧基线留了 `snapshot.bak-20261213-normal-ao`，新 418 项已重冻并复跑全绿。
> 这是本项目第一次为了「按规范读字段」而主动改像素 —— 前八批的零迁移是靠「不碰老路径」，
> 这一批碰不了：`strength = 0` 按全强度压暗就是错的，不改就是留着错。

### 5.2 样本外扩展的宿主（数据读得对，还没驱动物件）

§1.5 那五项（`KHR_interactivity` / 物理 / 隐式形状 / hoverable / float64）在样本里
**一个都没有**，验收全靠自建夹具。三个宿主接口留好了但没接：`PhysicsScene` → `r3e-physics`
的世界、`GraphHost` → `r3e-doc` 的可撤销写入口、`hoverable` 过滤 → 拾取射线。

### 5.3 P3 长尾（用例少或属另一整块工程）

| 项 | 为什么压后 |
|---|---|
| `EXT_lights_image_based` | 已废弃，用例少（现在用自有的 IBL 场景光照） |
| KTX2 的 GPU 直传 + mip 链 | 现在只取 level 0 并转 RGBA8；要改 `TextureImage` / 采样 / 回退，是与「压缩格式解码」并列的一整块 |
| GLB 内的 meshopt 分块 | 要改 chunk 布局，样本里没有这种资产 |

### 5.4 已知瑕疵（有记录，不阻塞）

- `cull=None` 让背面参与光栅化，斜率大的边缘有 1 LSB 抖动（`SheenCloth` 434 点、
  `ToyCar` 163 点，δ=1）。R1 判据 δ>2，不计入 —— 这是双面渲染的固有代价。
- `AnimationPointerUVs` 剩余差异来自**采样器环绕模式**（本仓 ClampToEdge、参考实现 REPEAT）。
- `PotOfCoals` 锅口仍黑、单面铜锅内壁暗边 —— 折射 snapshot 里该处本就没有煤炭几何，
  是绘制顺序问题，诊断文档尚未归档。
- `AnimatedMorphCube_glTF.gif` 第 5 帧在满载并发下偶发不同（4 次测量 3 次一致，
  其余 11 帧逐字节相同）。已排除 `--fixed-dt`，指向 `parallel = min(核数,4)` 的负载竞争；
  见 `B8_gaussian_splatting_PLAN.md` §13.4。
- **`SimpleInstancing` 五视图曾是「一个巨方块」（旧基线，2026-12-22 已修）**：三处缺陷叠加
  ——实例 TRS 顶替了资产摆放（缩放丢失，相机落进实例云内部）、实例四元数转出的**弧度**
  被当成**角度**（125 个方块全部立正）、取景只读网格 AABB（1×1×1，而实例铺在 0..10）。
  旧产物留在 `_ref/r1_runs/20261222-instancing-before`，修复后见同批 `-after`，
  对比图 `_ref/SimpleInstancing_before_after.png`。凡引用 2026-12-22 之前的该模型截图，
  都不代表实例化能力（口径见 `R1全资产截图抓取方案.md` §11.4 / §11.5）。

### 5.5 五视图口径的两处旧取舍（2026-12-22 重冻后均已消解）

2026-12-13 复核时按「宁缺不错」记过两笔，2026-12-22 全量重冻后**两笔都不再成立**。
下表把当时的判断与现在的实测并排，旧代次的规模（1597 PNG / 65 GIF / 128 处缺视图占位）
只作历史引用，不作为当前基线口径：

| 12-13 的现象 | 当时的处置 | 2026-12-22 重冻后 |
|---|---|---|
| GIF 73 → **65**：`AnimatedTriangle` / `LightVisibility` / `SimpleMorph` / `SimpleSkin` 这 4 个模型的 GIF 没了（单面/薄片资产，5 个固定视图里只有 `back` 出图，逐帧序列同样过不了「非空」判据） | 想补就得给 GIF 单开一条「不判非空、只判文件存在」的路径，当时没做 | **已补回**：非空判据在 12-16～12-21 改成四角背景色统计后，这 4 个模型的 GIF 全部出图（4 模型 × 2 变体共 8 张），基线 GIF 回到 **73** |
| 128 处「缺视图」占位（当时 1597 而非 1725 张，点名过 `AnisotropyDiscTest/side`、`Unicode❤♻Test` 的 front/iso/top/side 等） | 背面剔除后画面全空，抓图阶段就删掉，`r1_contact_sheet.py` 画成 `(缺 xxx)` | **已不存在**：基线 1725 PNG = 345 变体 × 5 视图，front / iso / top / side / back **各 345 张、一张不缺**，旧口径的 128 处占位无从复现；联系表首列 153/153 逐像素一致、黑格 0、缺视图 0 → PASS |

当前口径以 `R1全资产截图抓取方案.md` §11.4 为准：基线 **1798 文件 = 1725 PNG + 73 GIF**、
覆盖 **153** 个模型（345 条变体记录全部 `success`）；重冻后全量复跑 **1798 项 = 逐字节一致
1778 / 超差 0 / 新增 0 / 缺失 0 / 基线不可复现 20** —— 那 20 项是两个 pointer 动画模型的静态图
（被清单改判了状态，实测最大差仍为 **0**）。涨的是「同一批模型被拍到的东西变多了」，不是新增
模型：12-16～12-21 的抓图基建（蒙皮后 AABB 取景、punctual 灯口径、GIF 非空判据改四角统计）
把此前判「空」直接丢掉的 `side` / `back` 视图与 GIF 补了回来。联系表已移到
`glTF-Sample-Assets/screenshot/contact_sheet.png`（留在 `snapshot/` 下会被 `r1_compare`
当成基线项，每次全量多一条假红）；12-21 混进资产树的 9 个实验模型目录移到
`_ref/_probe_models_20261221/`。
