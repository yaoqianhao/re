# glTF-Sample-Renderer 能力差距与路线图

> 日期：2026-12-09
> 对照对象：`E:\re\glTF-Sample-Viewer\glTF-Sample-Renderer`（Khronos 官方 glTF Sample Renderer，WebGL，README Features + source 源码实证）
> 本仓：`E:\re`（r3e 自研引擎，wgpu/WebGPU）
> 结论先行：**三类扩展贴图任务已完成；但本仓渲染能力是 Sample-Renderer 的真子集，远未全方位覆盖。**

---

## 1. 两个问题的直接回答

### Q1：扩展贴图是否已完成？

**任务范围内完成，且有边界。**

本次"扩展贴图接齐"指的是三类**贴图**（thickness / anisotropy / clearcoat）接入渲染，已全部完成：
- 变体 shader 生成（9-bit VariantKey，512 变体 naga 全校验）
- 变体 layout/pipeline + draw 动态切换（真机 GPU 跑通）
- 端到端验证：AnisotropyBarnLamp 的 `anisotropyTexture` 真实生效
- 零迁移（L1 逐像素 bad_ratio=0）+ verify 十门 + 双仓验收

**边界（必须说清）**：
- anisotropy 只接了强度 `.z`，**方向 `.xy` 未接**（设计阶段为守零迁移主动放弃）
- clearcoat 只接了 `clearcoatTexture.r` 强度，clearcoatRoughnessTexture / clearcoatNormalTexture 未接
- thickness 只接了 `.g`，未做世界单位厚度图的完整体积积分

### Q2：是否全方位覆盖 Sample-Renderer 的渲染能力？

**否。差距是数量级的。**

Sample-Renderer 是 Khronos 官方**规范一致性参考实现**，支持 glTF 2.0/2.1 几乎全部扩展，并含动画、蒙皮、形变、交互行为图、物理刚体、高斯泼溅等运行时能力。本仓是自研引擎，能力为其在材质子集的近似实现，且多处只做到"字段解析 + shader 近似"，非逐像素等价。

量化（35 项 Sample-Renderer 能力）：
- **已覆盖（shader 真实生效）**：7 项材质扩展 + 动画/蒙皮/morph 等基础运行时 ≈ 11 项
- **部分覆盖**：glTF 2.1 基础、EXT 实例化的自有实现 ≈ 2 项
- **未覆盖**：≈ 22 项（详见 §2）

---

## 2. 完整能力矩阵

图例：
- ✅ **shader 生效** = gltf_import 解析 + pbr 字段 + shader.wgsl 真实使用（有 L3 A/B 或端到端证据）
- ◐ **部分** = 有自有实现但非该扩展语义 / 只覆盖子集
- ○ **仅解析** = 字段导入但 shader 未使用
- ❌ **缺失** = 代码无痕迹

### 2.1 材质扩展（KHR_materials_*）

| 扩展 | Sample-Renderer | 本仓状态 | 代码证据 / 说明 |
|---|---|---|---|
| KHR_materials_anisotropy | ✅ | ✅（强度） | `gltf_import.rs:192` → `PbrExtras.anisotropy` → `shader.wgsl:1515-1526`；L3 A/B bad_ratio=0.135；**方向 xy 未接** |
| KHR_materials_clearcoat | ✅ | ✅（强度） | `gltf_import.rs:169` → `shader.wgsl:1536-1539`；L3 bad_ratio=0.0034（max_delta=1，高光极弱）；**roughness/normal 贴图未接** |
| KHR_materials_transmission | ✅ | ✅ | `gltf_import.rs:137` → `shader.wgsl:1602`；L3 bad_ratio=0.051；有 transmission pass |
| KHR_materials_volume | ✅ | ✅（attenuation） | `gltf_import.rs:147` → `shader.wgsl:1606-1608`；thickness/attenuation 生效 |
| KHR_materials_sheen | ✅ | ✅（factor） | `gltf_import.rs:177` → `shader.wgsl:1529-1533`；L3 bad_ratio=0.00018（仅掠射角） |
| KHR_materials_ior | ✅ | ✅ | `gltf_import.rs:142` → `shader.wgsl:1603` |
| KHR_materials_dispersion | ✅ | ✅ | `gltf_import.rs:197` → `shader.wgsl:1609` |
| KHR_materials_emissive_strength | ✅ | ❌ | gltf_import 无解析；`PbrExtras` 无字段 |
| KHR_materials_iridescence | ✅ | ❌ | 全仓无痕迹 |
| KHR_materials_diffuse_transmission | ✅ | ✅ | 2026-12-12（B1）：IBL `mix(irr(n), irr(-n)·color, factor)` + 直接光背面 BtDF + 镜面透射互斥；两张图各占 binding 26/27（强度取 A 通道）。未做 volume 厚度耦合 |
| KHR_materials_scatter（含 thin-wall/volumetric） | ✅ | ❌ | 全仓无痕迹 |
| KHR_materials_retroreflection | ✅ | ❌ | 全仓无痕迹 |
| KHR_materials_specular | ✅ | ❌ | gltf_import 无；envprobe 里的 "specular" 是自有术语，非此扩展 |
| KHR_materials_pbrSpecularGlossiness | ✅ | ❌ | 全仓无痕迹 |
| KHR_materials_unlit | ✅ | ❌ | 仅 `r3e-core/src/material.rs` 测试里有局部变量，无渲染路径 |
| KHR_materials_variants | ✅ | ◐ | 本仓 `variants` 指地形/patch 变体，非材质变体扩展 |

**材质扩展小结**：Sample-Renderer 16 项，本仓 shader 生效 7 项（44%），缺失 8 项，部分 1 项。

### 2.2 几何 / 纹理 / 节点扩展

| 扩展 | Sample-Renderer | 本仓状态 | 说明 |
|---|---|---|---|
| KHR_draco_mesh_compression | ✅ | ❌ | 无 draco 依赖 |
| KHR_meshopt_compression | ✅ | ❌ | 无 meshopt 依赖 |
| EXT_meshopt_compression | ✅ | ❌ | 同上 |
| KHR_mesh_quantization | ✅ | ❌ | 无痕迹 |
| KHR_texture_basisu | ✅ | ❌ | 无 KTX2/basisu 解码 |
| EXT_texture_webp | ✅ | ❌ | 无 WebP 解码 |
| KHR_texture_transform | ✅ | ○/◐ | 有 uv_scale/uv_offset/uv_rotation 自有实现，但非 KHR_texture_transform 扩展语义 |
| KHR_node_visibility | ✅ | ❌ | 无痕迹 |
| KHR_node_selectability | ✅ | ◐ | 2026-12-12：导入层已解析（`gltf_interaction.rs`，含父链继承），拾取射线尚未过滤 |
| KHR_node_hoverability | ✅ | ◐ | 2026-12-12：同上游解析 + `first_hoverable`，未接进拾取 |
| EXT_mesh_gpu_instancing | ✅ | ✅（2026-12-22 销项） | 已按 glTF 扩展解析路径接入：`gltf_instancing.rs` 读 `attributes.TRANSLATION/ROTATION/SCALE`（阶段 C3），`asset_mesh_nodes.rs` 装配节点（实例 TRS 乘在资产摆放**外层**、`ObjectDesc.rotation` 角度制），`AssetEntry::instanced_aabb` 供 `--dump-asset` 与抓图取景。原判定「有实例化渲染（`InstanceRaw`/`instance_buffer`）但非扩展解析路径」指渲染器**逐物件实例缓冲**，与本扩展无关；本清单的实例化条目已由归档清单 §D 取代 |
| KHR_xmp_json_ld | ✅ | ❌ | 无痕迹 |

### 2.3 运行时能力

| 能力 | Sample-Renderer | 本仓状态 | 代码证据 |
|---|---|---|---|
| glTF 2.0 | ✅ | ✅ | gltf  crate 导入 |
| glTF 2.1 | ✅ | ◐ | 部分 2.1 概念（扩展子集），非完整 |
| Animations | ✅ | ✅ | `r3e-runtime/app*.rs` 多处 |
| KHR_animation_pointer | ✅ | ❌ | 无痕迹 |
| Skinning（蒙皮） | ✅ | ✅ | `shader.wgsl:162-165` `u_joints: array<mat4x4<f32>>` |
| Morph targets（形变） | ✅ | ✅ | `shader.wgsl:167-217` `morph_table/weights/slots` + `morph_accumulate`；有 parity 测试 |
| KHR_lights_punctual | ✅ | ◐ | 本仓有自己的点光/方向光系统，非该扩展解析路径 |
| KHR_gaussian_splatting | ✅ | ❌ | 无痕迹 |
| KHR_interactivity（行为图） | ✅ | ◐ | 2026-12-12：解析 + 运行时 VM（`r3e-core/src/interactivity/`，28 条测试）；`GraphHost` 未实现到 `r3e-doc` |
| KHR_implicit_shapes | ✅ | ◐ | 2026-12-12：形状表已解析（含体积/半尺寸，退化形状跳过），未生成物理形状 |
| KHR_physics_rigid_bodies | ✅ | ◐ | 2026-12-12：扩展语义已解析（`gltf_physics.rs`），尚未转成 `r3e-physics` 世界；`r3e-character` 的 Rapier 仍是独立路径 |
| KHR_accessor_float64 | 部分（Mesh/Skins 不支持） | ✅ | 2026-12-12：`componentType 5130` 从 bufferView 直读并窄化 f32（`gltf_f64.rs`），统计丢精度分量 |

### 2.4 本仓有、Sample-Renderer 未列的能力（加分项）

这些不在对比表但属于本仓自研优势，说明本仓并非全面落后，而是**定位不同**：
- 地形系统（terrain_pass）+ 大世界遮挡剔除（OcclusionCuller）
- SSAO / 体积雾（volfog）/ 后处理链（postfx）/ 泛光
- 局部环境探针（probe_capture / probe_conv）+ 平面反射（planar_reflection）
- GPU 粒子系统（gpu_particle）、MSAA
- 三层视觉回归体系（L1 逐像素 / L2 宽松特征 / L3 特性 A/B）

---

## 3. 差距分级

按"补起来的代价 vs 带来的覆盖提升"分三级：

**P0 — 高性价比（字段已有或解析现成，接 shader 即可）**
1. KHR_materials_emissive_strength — 只需导入字段 + 乘进 emissive
2. KHR_materials_specular — 新字段 + shader 分支（影响 F0）
3. KHR_materials_iridescence — 新字段 + 薄膜干涉近似
4. anisotropy 方向 `.xy` — 已有字段和 tangent 基，接方向向量

**P1 — 中等代价（需新 shader 路径 / 通道）**
5. KHR_materials_pbrSpecularGlossiness — 需独立的 spec-gloss BRDF 分支
6. KHR_materials_unlit — 简单渲染路径
7. ~~KHR_materials_diffuse_transmission~~ — 已于 2026-12-12 完成（见 `全套glTF渲染对齐路线图.md` §2 B1）
8. KHR_texture_transform 完整语义 — 需 URI 级纹理变换矩阵
9. ~~EXT_mesh_gpu_instancing 解析~~ — 已于 2026-12-22 完成（解析 + 节点装配 + 摆放语义，见归档清单 §D 该行；`e1b91af`）

**P2 — 大工程（需新子系统）**
10. 几何压缩（Draco / meshopt / quantization）— 需引入解码库
11. 纹理压缩（KTX2/basisu / WebP）— 需解码库 + GPU 格式支持
12. KHR_materials_scatter / retroreflection — 新 BRDF 模型
13. KHR_animation_pointer — 动画系统扩展
14. ~~KHR_interactivity~~ — 已于 2026-12-12 完成导入 + 运行时求值（宿主未接）
15. ~~KHR_physics_rigid_bodies / implicit_shapes~~ — 已于 2026-12-12 完成解析（未接物理世界）
16. KHR_gaussian_splatting — 全新渲染管线
17. node 三扩展（visibility/selectability/hoverability）— 三者里 selectability/hoverability 已于 2026-12-12 解析；**`visibility` 仍未接**

---

## 4. 优先级路线图建议

### 阶段 A：补齐材质"临门一脚"（P0，建议优先）
- 目标：材质扩展覆盖从 7/16 提到 11/16
- 做法：复用现有 `gltf_import.rs` 扩展解析 pattern + `PbrExtras` 字段 + shader 分支
- 验证：沿用 L3 A/B 场景（`assets/regression/l3/`）+ L2 宽松指标
- 风险：低（与刚完成的扩展贴图接齐同构）

### 阶段 B：渲染路径扩展（P1）
- 目标：补 unlit / spec-gloss / texture transform 解析（~~instancing 解析~~ 已于 2026-12-22
  完成，见 §2.2 与 P1 第 9 条）
- 做法：新增 shader 分支或渲染路径，扩展 L3 覆盖
- 验证：新增 A/B 场景
- 风险：中（需改管线选择逻辑）

### 阶段 C：子系统级（P2，按需求取舍）
- 不建议全做——Sample-Renderer 的 interactivity / physics / gaussian splatting 是独立产品能力，除非有明确业务需求
- 若追求"glTF 资产兼容性"：优先几何压缩（Draco/meshopt）和纹理压缩（KTX2），这两项直接决定能打开多少真实世界 glTF 资产
- 若追求"材质保真度"：优先 scatter / iridescence / specular

### 关于"全方位覆盖"的现实判断
- Sample-Renderer 有 Khronos 官方维护、多年积累、WebGL 生态所有解码库加持
- 本仓是 wgpu 自研引擎，架构不同（自己的地形/探针/粒子/后处理），**逐像素等价不现实**
- 合理的目标不是"复制 Sample-Renderer"，而是：
  - **资产可打开**（几何/纹理压缩）
  - **材质语义正确**（P0/P1 材质扩展）
  - **自有能力保留**（地形/探针/粒子等）

---

## 5. 验收口径（若后续逐项补）

沿用已建立的三层回归，不另起炉灶：
- **L1 逐像素**：本仓自回归，防任意画面改动（基线在 `crates/r3e-app/tests/baselines/`）
- **L2 宽松特征**：`visual_metrics` 的 mean_color/luma/edge，防大回归
- **L3 特性 A/B**：`assets/regression/l3/` + `l3_extension_ab.rs`，断言"扩展开启 vs base"的 bad_ratio > 阈值，证明 shader 真实生效
- **逐扩展验收**：L3 bad_ratio 是语义生效的最低门槛；要claim"对齐 Sample-Renderer"还需官方截图对照（L2 已建立构图参考框架）

---

## 6. 数据来源与可复现

- Sample-Renderer 能力：`glTF-Sample-Viewer/glTF-Sample-Renderer/README.md` 的 Features 段（35 项）+ `source/` 源码 KHR_ 扫描
- 本仓实现深度：
  - 扩展解析：`crates/r3e-asset/src/gltf_import.rs:137-197`（7 个 KHR_materials_*）
  - 字段定义：`crates/r3e-core/src/scene_material.rs:85-110`（PbrExtras）
  - shader 生效：`crates/r3e-render/src/shader.wgsl:1515-1609`（aniso/sheen/clearcoat/transmission/volume/ior/dispersion）
  - 蒙皮/形变：`shader.wgsl:162-217`
  - 实测证据：`docs/已完成/L3特性覆盖回归实施归档.md` §2 的 bad_ratio 表
- 复现命令见各归档文档

---

## 7. 一句话总结

**扩展贴图（三类）已完成并有真机验证；但"全方位覆盖 Sample-Renderer"远未达成——35 项能力里 shader 级覆盖约 11 项，缺失 22 项，主要是新兴材质扩展、几何/纹理压缩、交互/物理/高斯泼溅。建议按 P0→P1→P2 分阶段补，优先材质扩展（性价比最高），并明确"不追求逐像素等价、追求资产兼容 + 材质语义正确 + 自有能力保留"的现实目标。**
