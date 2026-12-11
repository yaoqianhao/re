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

- 材质 uniform 的扩展贴图槽**只有一个** `@group(1) @binding(14) t_ext_transmission`
  （`shader.wgsl:163`）。其余扩展贴图（clearcoat / thickness / anisotropy /
  specular / sheen / iridescence / diffuseTransmission）**连绑定槽都不存在**。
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

## A. 完全缺失（无任何代码痕迹）

| 扩展 | 模型数 | Required | 影响 | 证据 |
|---|---|---|---|---|
| `KHR_lights_punctual` | 30 | 14 | 场景灯全丢，只剩引擎自有环境光 | 全仓 0 命中 |
| ~~`KHR_draco_mesh_compression`~~ | 16 | 16 | **已完成（P0）**：16/16 导入通过，见 §P0 | `gltf_draco.rs` + `draco-oxide-decoder`（纯 Rust） |
| `KHR_materials_variants` | 13 | 0 | 材质变体切换不可用，只显示默认变体 | 全仓 0 命中（本仓 `variants` 指地形 patch，非此扩展） |
| ~~`KHR_materials_unlit`~~ | 12 | 6 | **已完成（P0）**：走 `pbr_extras6.w` 短路光照，见 §P0 | `gltf_material.rs` → `shader.wgsl` |
| `KHR_materials_diffuse_transmission` | 9 | 0 | 叶片/纸/布料透光全无，植物类资产看着像塑料 | 全仓 0 命中 |
| `KHR_materials_scatter` | 8 | 0 | 次表面散射（蜡、皮肤、大理石）无 | 全仓 0 命中 |
| `KHR_node_visibility` | 6 | 4 | 节点级显隐不生效 | 全仓 0 命中 |
| `KHR_materials_retroreflection` | 2 | 0 | 反光材料（路标、反光条）无 | 仅 `shader.wgsl:1052` 一句注释提到 Disney 漫反射的 retroreflection，与扩展无关 |
| `KHR_materials_pbrSpecularGlossiness` | 2 | 2 | **2 个模型材质错**（已废弃扩展，但仍是 required） | 全仓 0 命中 |
| `KHR_meshopt_compression` | 1 | 0 | 该模型加载失败 | 无 meshopt 依赖 |
| `KHR_xmp_json_ld` / `KHR_xmp` | 4 / 2 | 0 | 元数据，仅影响资产信息展示 | 全仓 0 命中 |
| `KHR_texture_basisu` | 样本外 | — | KTX2/basisu 压缩贴图无法解码 | `image` 依赖未开 ktx2 特性 |

依赖侧证据：`Cargo.toml` / 各 crate 里搜 `draco|meshopt|basisu|ktx2` 全部为空。

---

## B. 材质扩展：只接了标量，贴图未接（◐）

共性根因：扩展贴图槽只有 `t_ext_transmission` 一个。
`ext_map_flags`（`shader.wgsl:104`）声明了
`xyzw = transmission / thickness / anisotropy / clearcoat` 四个开关，
但**只有 `.x`（transmission）真的被采样**（`shader.wgsl:1652`），
其余三个标志位是死字段。

| 扩展 | 模型数 | 已接 | 未接 |
|---|---|---|---|
| `KHR_materials_transmission` | 73 | factor + `transmissionTexture` | — （唯一完整的一项） |
| `KHR_materials_volume` | 52 | `thicknessFactor` 标量、`attenuationColor/Distance`、`dispersion` | `thicknessTexture`（.g 通道世界厚度图） |
| `KHR_materials_clearcoat` | 25 | `clearcoatFactor` + `clearcoatRoughnessFactor` | `clearcoatTexture`、`clearcoatRoughnessTexture`、`clearcoatNormalTexture` |
| `KHR_materials_specular` | 20 | `specularFactor` + `specularColorFactor` | `specularTexture`、`specularColorTexture` |
| `KHR_materials_sheen` | 19 | `sheenColorFactor` + `sheenRoughnessFactor` | `sheenColorTexture`、`sheenRoughnessTexture` |
| `KHR_materials_iridescence` | 19 | `iridescenceFactor` + `IOR` + `thickness` 标量 | `iridescenceTexture`、`iridescenceThicknessTexture` |
| `KHR_materials_anisotropy` | 14 | `anisotropyStrength` + `anisotropyRotation` | `anisotropyTexture`；且切线由屏幕导数 `dpdx` 推（`shader.wgsl:1551`），非 mesh TANGENT → 方向随视角漂 |
| `KHR_materials_emissive_strength` | 12 | ✅ 完整（`gltf_material_extras.rs:18` → `pbr_extras4.z`） | — |
| `KHR_materials_ior` | 32 | ✅ 完整（`gltf_import.rs:97`） | — |
| `KHR_materials_dispersion` | 8 | ✅ 标量（`gltf_import.rs:152`） | — |

> 旧路线图把 `emissive_strength` / `iridescence` / `specular` 标成 ❌，已过时，此处更正。

---

## C. 纹理坐标与顶点属性

| 项 | 模型数 | 状态 | 说明 |
|---|---|---|---|
| `KHR_texture_transform` | 30（15 required） | ◐ | **只读 `rotation`**（`asset_types.rs:44` 仅 `uv_rotation`）；`offset` / `scale` 未读；且是**材质级单值**，不区分贴图槽，多贴图各自变换无法表达 |
| `TEXCOORD_1` | 127 | ❌ | `Vertex` 只有一套 `uv`；`gltf_import.rs:689` 只取 `TEXCOORD_0`，缺则填 0 |
| `COLOR_0` 顶点色 | 50 | ❌ | `Vertex` 无 color 字段；实测 `BoxVertexColors` 导入成功但材质数 0，顶点色被丢弃 |
| `TANGENT` | — | ❌ | 只在 morph 增量路径出现；基础网格切线不读，TBN 由屏幕导数构造 |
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
| morph targets | 4 个模型 | ✅ | `gltf_import.rs:448` `assemble_morph` |
| skinning | — | ✅ | `shader.wgsl` `u_joints` |
| `EXT_mesh_gpu_instancing` | 2 个模型 | ✅ | `gltf_instancing.rs`（阶段 C3），旧路线图标 ◐ 已过时 |
| `EXT_texture_webp` | 3 个模型 | ✅ | `gltf_strict_repair.rs:117` 提升 source + `image` 开 webp |

---

## E. 语义错位：本仓有自有实现，但不是该扩展的读取路径

这三项容易被误判为「已支持」，实际 glTF 数据根本进不来：

| 扩展 | 本仓现状 | 后果 |
|---|---|---|
| `KHR_lights_punctual` | 有自有方向光/点光系统（`u_camera.light_color`） | glTF 场景灯被忽略，只能吃默认光 |
| `KHR_texture_transform` | 场景材质侧有 `uv_scale` / `uv_offset` / `uv_rotation`（`scene_material.rs:239-242`） | 那是脚本 API，glTF 资产不经过它 |
| `KHR_materials_variants` | 本仓 `variants` 指地形 / patch 变体 | 材质变体扩展完全没接 |

---

## F. 按影响面排序（补哪个最值）

| 优先级 | 项 | 理由 |
|---|---|---|
| ~~P0~~ | `KHR_draco_mesh_compression` | **已完成** |
| ~~P0~~ | `KHR_materials_unlit` | **已完成** |
| ~~P0~~ | `alphaMode: BLEND` | **已完成** |
| P1 | 扩展贴图第二槽位（clearcoat / thickness / specular / sheen / iridescence / anisotropy） | 137 模型受影响；需要把 `binding(14)` 单槽扩成多槽 + 变体 key 扩位 |
| P1 | `KHR_texture_transform` 的 offset/scale + per-texture | 30 模型、15 required；`AnimationPointerUVs` 也依赖它 |
| P1 | `KHR_lights_punctual` | 30 模型、14 required，且影响所有场景布光 |
| P2 | `KHR_materials_diffuse_transmission` / `scatter` | 植物、蜡、皮肤观感，PotOfCoals/DiffuseTransmissionPlant 类资产直接受益 |
| P2 | `COLOR_0` 顶点色 + `TEXCOORD_1` | 50 / 127 模型；要改 `Vertex` 布局，属结构性改动 |
| P2 | `KHR_node_visibility` | 6 模型、4 required；`CubeVisibility` 同时需要 STEP 插值 |
| P3 | `KHR_materials_variants`、`pbrSpecularGlossiness`、`meshopt`、`basisu`、`cameras`、`CUBICSPLINE` | 用例少或已废弃 |

---

## G. `docs/未完成` 现有 18 份文档的处理建议

| 文档 | 建议 |
|---|---|
| `glTF-Sample-Renderer能力差距与路线图.md` | **已被本文取代**；其中 6 项状态过时（emissive_strength / iridescence / specular / mesh_quantization / webp / animation_pointer / EXT_mesh_gpu_instancing） |
| `PotOfCoals_官方截图与Viewer渲染对比分析.md`、`锅口遮挡渲染核心_问题诊断与方案.md` | 已闭环（煤炭不可见已修，提交 `0e62d3d`），可移入 `docs/已完成` |
| `扩展贴图接齐_实施设计.md`、`扩展贴图接齐_架构对照与方案.md` | 主体已实施；剩余缺口即本文 B 类「贴图未接」，建议合并进本文后归档 |
| `RiggedFigure_*`（3 份）、`asset3d与当前项目_glTF加载渲染核心区别.md` | 调查已完结，结论并入本文 D 类 |
| `AnimatedColorsCube_GIF差异调查.md`、`GIF动画修复_方案C备选归档.md` | 待确认是否已修；若已修则归档 |
| `M2_PLAN.md`、`M2_F_PLAN.md`、`M2_PROPOSAL_CAPABILITY_SLOTS.md` | 计划类，保留 |
| `R1全资产截图抓取方案.md`、`AIR文件导入与截图验证报告.md`、`引擎能力建设方案.md`、`阶段A_严格校验解锁样例详解.md` | 保留（工具链 / 方案基线） |
| `DiffuseTransmissionPlant` 被切开问题 | **本次调查中，尚未成文**，见下节 |

---

## H. 附：本轮 DiffuseTransmissionPlant「被切开」的归属

该现象**不是** `KHR_materials_diffuse_transmission` 缺失导致（那只影响透光），
而是两个独立缺陷叠加：

1. **花盆正面消失**：关掉背面剔除后花盆恢复完整 → 正面被当背面剔除。
   原始顶点绕序与法线 100% 一致（CCW），导入后绕序探针同样 100% 一致，
   说明翻转发生在**节点变换/矩阵分解**环节（该模型 `rotation = (0,0,0,-1)`，
   负 w 四元数），未完成定位。
2. **土壤与叶片飘出盆口**：`leaves` / `dirt` 的顶点**已烘焙**节点平移
   （+0.3053 / +0.3175，dump AABB 已含），却又被挂到带同样平移的父节点下
   —— 变换被施加两次。`R3E_NO_ATTACH=1` 关闭挂载后土壤回到盆内，已实证。

这两条不属于「glTF 扩展未接入」，但同为本轮未解决问题，单独立项。
