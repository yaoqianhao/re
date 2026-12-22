# glTF-Sample-Renderer 能力差距与路线图

> 初版日期：2026-12-09；**复核日期：2026-12-22**
> 对照对象：`E:\re\glTF-Sample-Viewer\glTF-Sample-Renderer`（Khronos 官方 glTF Sample Renderer，WebGL，README Features + source 源码实证）
> 本仓：`E:\re`（r3e 自研引擎，wgpu/WebGPU）
> 结论先行（2026-12-22 复核后）：**三类扩展贴图任务、阶段 B 的材质语义、几何/纹理压缩、动画指针、交互/物理/高斯泼溅均已落地。原文「材质 7/16」「缺 22 项」「emissive_strength / specular / iridescence / scatter / retroreflection / pbrSpecularGlossiness / unlit 全 ❌」三处已失效——35 项扩展里没有「全仓无痕迹」的项；剩余差距从「缺功能」转为「近似深度与子集」**（逐项见 §3）。

---

## 0. 本次复核订正（原口径 → 现口径 → 依据）

| # | 原口径（2026-12-09） | 现口径（2026-12-22） | 依据 |
|---|---|---|---|
| 1 | 材质扩展 shader 生效 **7/16** | **16/16**（差异收敛为 §3 的近似/子集清单） | `crates/r3e-core/src/pbr_extras.rs` 的 `PbrExtras` 字段 + `crates/r3e-render/src/shader.wgsl` 的实际消费点 + `crates/r3e-app/tests/l3_extension_ab.rs` 的 A/B |
| 2 | 35 项里**缺失 22 项** | **0 项「全仓无痕迹」**；35 项均为 ✅，差距收敛为 §3 的近似/子集清单 | 逐行代码证据见 §2.1 / §2.2 / §2.3 |
| 3 | emissive_strength / specular / iridescence / scatter / retroreflection / specGloss / unlit **全 ❌** | 全部 ✅：前四项走阶段 B（`gltf_material_extras.rs::apply_phase_b_extras` + `PbrExtras`），scatter 另有 C-4 的屏幕空间扩散 pass；retro / specGloss 为 B2；unlit 有独立色调映射路径 | `pbr_extras.rs` 字段、`shader.wgsl` 的 `pbr_extras4.z` / `pbr_extras5` / `eval_iridescence` / `scatter_bsdf` / `pbr_extras7.y` / `fs_unlit_mask`；`gltf_spec_gloss.rs`；测试 `l3_emissive_strength_ab` / `l3_specular_ab` / `l3_iridescence_ab` / `l3_anisotropy_rotation_ab` / `gltf_retroreflection_import.rs` / `gltf_spec_gloss_import.rs` / `unlit_tonemap_contract.rs` |
| 4 | anisotropy 只接强度，**方向 `.xy` 未接** | 方向已接：`anisotropyRotation` → `PbrExtras.anisotropy_rotation` → `pbr_extras4.w` → 切线基按角度旋转 | `gltf_material_extras.rs` 读 `anisotropyRotation`；`shader.wgsl` 用 `aniso_dir = (cos ang, sin ang)` 旋转 `t0/bitan0`；`l3_anisotropy_rotation_ab` |
| 5 | clearcoat 只接 `clearcoatTexture.r`，**roughness / normal 贴图未接** | 两张图都已注册并消费（`ext_map_flags3.z/.w`） | `gltf_material.rs` 的 `clearcoatRoughnessTexture` / `clearcoatNormalTexture` 注册；`gltf_material_ext_tex.rs` 同两键；`shader.wgsl` 的 clearcoat 分支 |
| 6 | 几何/纹理压缩「全缺」，交互/物理/高斯泼溅「全缺」 | Draco / meshopt / 量化 / KTX2 / WebP 全接；动画指针全通道；交互图有运行态宿主；物理有装配层；高斯泼溅有独立 pass | §2.2 与 §2.3 逐行依据 |

> 计数口径说明：原文「35 项」= §2 三张表共 40 行**减去 5 项基础能力**（glTF 2.0 / 2.1 / Animations / Skinning / Morph）。本次复核沿用这个分母，材质 16 + 几何/纹理/节点 12 + 运行时 7 = 35。

---

## 1. 两个问题的直接回答

### Q1：扩展贴图是否已完成？

**任务范围内完成，边界已比初版收窄。**

本次"扩展贴图接齐"指的是三类**贴图**（thickness / anisotropy / clearcoat）接入渲染，已全部完成：
- 变体 shader 生成（9-bit VariantKey，512 变体 naga 全校验）
- 变体 layout/pipeline + draw 动态切换（真机 GPU 跑通）
- 端到端验证：AnisotropyBarnLamp 的 `anisotropyTexture` 真实生效
- 零迁移（L1 逐像素 bad_ratio=0）+ verify 十门 + 双仓验收

**边界（2026-12-22 订正）**：
- ~~anisotropy 只接了强度 `.z`，方向 `.xy` 未接~~ → **方向已接**（`anisotropyRotation`，见 §0 第 4 条）。仍缺的是「各向异性 + 清漆」叠加时的 α 分离。
- ~~clearcoatRoughnessTexture / clearcoatNormalTexture 未接~~ → **两张图都已接**（见 §0 第 5 条）。
- thickness 仍只取 `.g` 作为世界单位厚度参与 Beer-Lambert 衰减，**未做沿视线方向的完整体积积分**（§3 第 2 条）。

### Q2：是否全方位覆盖 Sample-Renderer 的渲染能力？

**功能面已覆盖；保真面仍是近似，不是逐像素等价。**

Sample-Renderer 是 Khronos 官方**规范一致性参考实现**，本仓已在 B0–B8 与 C 阶段把它的 35 项扩展逐项接上（原判定「能力为其在材质子集的近似实现」已不成立）。但多处仍是"近似实现"而非逐像素等价，主要集中在散射/虹彩耦合、色散波长拆分、色调映射套数、以及 splat / 变体的范式边界。

量化（35 项，2026-12-22）：
- **已覆盖（shader 真实生效）**：材质 16/16、几何/纹理/节点 12/12、运行时 7/7 ≈ **35 项**
- **全仓无痕迹**：**0 项**（原文「≈ 22 项」作废）
- **带近似/子集注记**：12 条，逐条见 §3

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
| KHR_materials_anisotropy | ✅ | ✅（强度 + 方向） | 原判定「✅（强度），方向 xy 未接」→ **现为方向已接**：`gltf_material_extras.rs` 读 `anisotropyRotation` → `PbrExtras.anisotropy_rotation` → `pbr_extras4.w`；`shader.wgsl` 按 `(cos, sin)` 旋转切线基。A/B：`l3_anisotropy_ab` / `l3_anisotropy_rotation_ab`。仍缺 α 分离（§3） |
| KHR_materials_clearcoat | ✅ | ✅（独立法线 + 粗糙度） | 原判定「✅（强度），roughness/normal 贴图未接」→ **现为两张图已接**：`gltf_material.rs` + `gltf_material_ext_tex.rs` 注册 `clearcoatRoughnessTexture` / `clearcoatNormalTexture`，消费位 `ext_map_flags3.z/.w`；`clearcoatNormalTexture.scale` 走 `PbrExtras.clearcoat_normal_scale` |
| KHR_materials_transmission | ✅ | ✅ | `PbrExtras.transmission` → `pbr_extras.w`；有 transmission pass 与厚度/衰减耦合；`KHR_materials_volume.modelScale` 已接 |
| KHR_materials_volume | ✅ | ✅（attenuation + 单次散射） | `thickness` / `attenuation_color` / `attenuation_distance` → `pbr_extras3` / `pbr_extras4.x`；缺多散射近似（§3） |
| KHR_materials_sheen | ✅ | ✅（颜色 + 粗糙度 + 贴图） | `sheenColor` 三通道连续存 `pbr_extras2.yzw`，粗糙度在 `scatter_color.w`；Charlie 瓣 + sheen BRDF LUT；原「只看 factor」已不成立 |
| KHR_materials_ior | ✅ | ✅ | `PbrExtras.ior` → `pbr_extras2.x`；缺省 1.5，钳 1..3 |
| KHR_materials_dispersion | ✅ | ✅ | `PbrExtras.dispersion` → `pbr_extras4.y`；RGB 三通道 IOR 偏移；仍是单 IOR 偏移而非多波长拆分（§3） |
| KHR_materials_emissive_strength | ✅ | ✅ | 原「gltf_import 无解析；`PbrExtras` 无字段」→ **现已有**：`gltf_material_extras.rs` 读 `emissiveStrength` → `PbrExtras.emissive_strength` → `pbr_extras4.z`；`shader.wgsl` 三处乘进自发光；A/B：`l3_emissive_strength_ab` |
| KHR_materials_iridescence | ✅ | ✅ | 原「全仓无痕迹」→ **现有字段 + Airy 薄膜干涉**：`PbrExtras.iridescence / _ior / _thickness / _thickness_min` → `pbr_extras6/7`；`shader.wgsl::eval_iridescence` 同时替换直接光与 IBL 的菲涅尔；厚度图取 `max` 语义，见 `gltf_ext_material_textures.rs`；A/B：`l3_iridescence_ab` |
| KHR_materials_diffuse_transmission | ✅ | ✅ | 2026-12-12（B1）：IBL `mix(irr(n), irr(-n)·color, factor)` + 直接光背面 BtDF + 镜面透射互斥；两张图各占 binding 26/27（强度取 A 通道）。C-2 已补 volume 厚度耦合（Beer-Lambert） |
| KHR_materials_scatter（含 thin-wall/volumetric） | ✅ | ✅（薄壁 + 体积两模式） | 原「全仓无痕迹」→ **现有**：`PbrExtras.scatter_strength / _anisotropy / multiscatter_color`；薄壁按规范重写表面 BSDF，体积模式由 2026-12-15（C-4）的屏幕空间 Burley 扩散 pass 承担；导入契约 `gltf_scatter_import.rs`。仍是屏幕空间近似，非逐材质 Kulla-Conty（§3） |
| KHR_materials_retroreflection | ✅ | ✅ | 原「全仓无痕迹」→ **现有**：`PbrExtras.retroreflection` → `pbr_extras7.y`；`shader.wgsl` 用 `mix(v, n, r²)` 让镜面沿视线采环境；`retroreflectionTexture` 取 `.r`；导入契约 `gltf_retroreflection_import.rs`。HDR 探针 / 平面反射场景仍采解析天空（C-3，§3） |
| KHR_materials_specular | ✅ | ✅ | 原「gltf_import 无；envprobe 的 specular 是自有术语」→ **现有**：typed `material.specular()`（JSON 直读兜底）→ `PbrExtras.specular_factor / specular_color` → `pbr_extras5`；shader 按参考实现 `min(iorF0·color,1)`；A/B：`l3_specular_ab` |
| KHR_materials_pbrSpecularGlossiness | ✅ | ✅（导入期转 MR） | 原「全仓无痕迹」→ **现有**：`gltf_spec_gloss.rs` 在导入期把 SG 转金属粗糙度（含 `diffuse × (1-max3(specular))` + 金属项 + 两张贴图合成），渲染侧零改动；契约 `gltf_spec_gloss_import.rs`。转换本身有损（C-5，§3） |
| KHR_materials_unlit | ✅ | ✅ | 原「仅 material.rs 测试里有局部变量」→ **现有完整路径**：`MaterialInfo.unlit`（`gltf_alpha_test.rs::unlit_extension_sets_flag`）+ shader 短路（跳过光照/AO/法线/自发光）+ `fs_unlit_mask` 掩码 pass 让 composite 只做 sRGB 编码；契约 `unlit_tonemap_contract.rs` |
| KHR_materials_variants | ✅ | ✅（运行时 + 脚本；无 RPC） | 原「本仓 variants 指地形/patch 变体」→ **现为材质变体**：`gltf_variants.rs` 读变体名表与逐 primitive mappings；`Scene::material_variants` 运行期按名/序号切换；脚本 5 个函数已接。未接协议/RPC、逐实例变体（C-9，§3） |

**材质扩展小结（订正）**：原「Sample-Renderer 16 项，本仓 shader 生效 7 项（44%），缺失 8 项，部分 1 项」→ **现为 16/16 全部 shader 生效**；其中 iridescence 耦合、scatter 保真度、retro 环境源、specGloss 有损、aniso×clearcoat α 五项带注记。

### 2.2 几何 / 纹理 / 节点扩展

| 扩展 | Sample-Renderer | 本仓状态 | 说明 |
|---|---|---|---|
| KHR_draco_mesh_compression | ✅ | ✅ | 原「无 draco 依赖」→ 现有 `gltf_draco.rs`（`draco-oxide` 纯 Rust 解码，decode-only）+ `gltf_draco_test.rs`；编码不属本项目（E-4） |
| KHR_meshopt_compression | ✅ | ✅（B7） | 原「无 meshopt 依赖」→ 现有 `gltf_meshopt.rs` 在导入期展开 bufferView；`.glb` + meshopt 组合不支持（样本 0） |
| EXT_meshopt_compression | ✅ | ✅（B7） | 同上，`PREFIXES` 同时认 EXT / KHR 两个前缀 |
| KHR_mesh_quantization | ✅ | ✅（B0） | 原「无痕迹」→ 现有 `gltf_quantization.rs` 做元素级反归一化 |
| KHR_texture_basisu | ✅ | ✅（B7） | 原「无 KTX2/basisu 解码」→ 现有 `gltf_ktx2.rs`：CPU 转码 + 可选 BC7 直传；ASTC/ETC2 直传与 `.basis` / XUASTC 未做（B-1 / B-5） |
| EXT_texture_webp | ✅ | ✅ | 原「无 WebP 解码」→ 现有 `gltf_strict_repair.rs` 把扩展内 `image` 改写成标准 `texture.source`，`image` crate 开 `webp` feature 解码 |
| KHR_texture_transform | ✅ | ✅ | 原「有 uv_scale/offset/rotation 自有实现，但非扩展语义」→ 现按逐贴图槽位接（含 `texCoord`），旋转方向已按 `R(-rotation)` 对齐规范/官方查看器 |
| KHR_node_visibility | ✅ | ✅（B6） | 原「无痕迹」→ 现有 `gltf_node_visible.rs`（静态父链折有效值）+ `gltf_visibility_anim.rs`（pointer 逐帧写回） |
| KHR_node_selectability | ✅ | ✅（D-3） | 原「导入层已解析，拾取射线未过滤」→ 现有 `gltf_interaction.rs` + `pick::PickFilter`，拾取按 SELECT 过滤 |
| KHR_node_hoverability | ✅ | ✅（D-3） | 同上，按 HOVER 过滤；`pick_hover_at` / `pick_select_at` 脚本入口 |
| EXT_mesh_gpu_instancing | ✅ | ✅（2026-12-22 销项） | 已按 glTF 扩展解析路径接入：`gltf_instancing.rs` 读 `attributes.TRANSLATION/ROTATION/SCALE`（阶段 C3），`asset_mesh_nodes.rs` 装配节点（实例 TRS 乘在资产摆放**外层**、`ObjectDesc.rotation` 角度制），`AssetEntry::instanced_aabb` 供 `--dump-asset` 与抓图取景。原判定「有实例化渲染（`InstanceRaw`/`instance_buffer`）但非扩展解析路径」指渲染器**逐物件实例缓冲**，与本扩展无关；本清单的实例化条目已由归档清单 §D 取代 |
| KHR_xmp_json_ld | ✅ | ✅（A-2） | 原「无痕迹」→ 现有 `gltf_xmp.rs`（包表摊平 + 引用按树扫），元数据零渲染影响 |

### 2.3 运行时能力

| 能力 | Sample-Renderer | 本仓状态 | 代码证据 |
|---|---|---|---|
| glTF 2.0 | ✅ | ✅ | gltf crate 导入 |
| glTF 2.1 | ✅ | ◐ | 仍只覆盖 2.1 里被扩展子集表达的部分，非完整 2.1（本行不变） |
| Animations | ✅ | ✅ | `r3e-runtime/app*.rs` 多处 + 片段/事件/根运动（F 阶段） |
| KHR_animation_pointer | ✅ | ✅ | 原「无痕迹」→ 现有五条通道：材质数值/颜色（`gltf_color_anim.rs` / `asset_material_anims.rs`）、逐贴图 UV（`gltf_uv_anim.rs`）、节点可见性（`gltf_visibility_anim.rs`）、灯强度（`gltf_intensity_anim.rs`）、相机投影六标量（`gltf_camera_anim.rs`，C-8） |
| Skinning（蒙皮） | ✅ | ✅ | `shader.wgsl` 的 `u_joints` + IBM 已接 |
| Morph targets（形变） | ✅ | ✅ | `shader.wgsl` 的 `morph_table/weights/slots`；按资产默认权重建实例；有 parity 测试 |
| KHR_lights_punctual | ✅ | ✅ | 原「本仓有自己的点光/方向光系统，非该扩展解析路径」→ 现有 `gltf_lights.rs`（P1-C：三种灯型 + 节点挂载语义）+ `asset_lights.rs` 装配 + 强度动画 |
| KHR_gaussian_splatting | ✅ | ✅（B8 / A-1） | 原「无痕迹」→ 现有 `gltf_splat.rs` 导入 + 独立 splat pass（CPU 投影 → 远到近排序 → 前向合成），SH 1–3 阶 + 两种 colorSpace；A-1 把它改为 composite 之后的显示域图层。范式边界见 E-1~E-3 |
| KHR_interactivity（行为图） | ✅ | ✅（D-2） | 原「解析 + VM，`GraphHost` 未实现到 `r3e-doc`」→ 现有 `Scene::graphs` 运行态 + `SceneGraphHost` + `Scene::tick_graphs` + 脚本 `graph_select/graph_hover`；`animation_start/stop` 仍返 false（子集） |
| KHR_implicit_shapes | ✅ | ✅（D-1） | 原「形状表已解析，未生成物理形状」→ 现有 `gltf_shapes.rs` + `gltf_physics_scene.rs` 映射到 7 类引擎形状，装配进 `r3e-physics` |
| KHR_physics_rigid_bodies | ✅ | ✅（D-1） | 原「扩展语义已解析，尚未转成 `r3e-physics` 世界」→ 现有 `gltf_physics.rs` 解析 + `asset_physics.rs` 逐实例装配 + 关节门面（D-1b）；D-1c（碰撞过滤 / 触发器事件 / 复合碰撞体）未接 |
| KHR_accessor_float64 | 部分（Mesh/Skins 不支持） | ✅ | 2026-12-12：`componentType 5130` 从 bufferView 直读并窄化 f32（`gltf_f64.rs`），统计丢精度分量 |

### 2.4 本仓有、Sample-Renderer 未列的能力（加分项）

这些不在对比表但属于本仓自研优势，说明本仓并非全面落后，而是**定位不同**：
- 地形系统（terrain_pass）+ 大世界遮挡剔除（OcclusionCuller）
- SSAO / 体积雾（volfog）/ 后处理链（postfx）/ 泛光
- 局部环境探针（probe_capture / probe_conv）+ 平面反射（planar_reflection）
- GPU 粒子系统（gpu_particle）、MSAA
- 三层视觉回归体系（L1 逐像素 / L2 宽松特征 / L3 特性 A/B）

---

## 3. 剩余差距（原「差距分级」的现口径）

原文按 P0/P1/P2 列了 17 条「待补项」，其中 P0 四条（emissive_strength / specular / iridescence / anisotropy 方向）、P1 五条（specGloss / unlit / diffuse_transmission / texture_transform / instancing）、P2 八条（几何压缩 / 纹理压缩 / scatter+retro / animation_pointer / interactivity / physics+implicit / splat / node 三扩展）**均已落地**，不再作为待办。当前真正剩下的是「近似深度与子集」，按影响面排序：

| # | 剩余项 | 现状（不是缺口，是近似） | 依据 |
|---|---|---|---|
| 1 | iridescence × transmission 耦合 | 薄膜虹彩未参与薄壁透射，只作用于反射菲涅尔 | `全套glTF渲染对齐路线图.md` §1.1 iridescence 行；`shader.wgsl` 的 iridescence 分支 |
| 2 | volume / scatter 的多次散射 | volume 只有单次散射；scatter 体积模式是屏幕空间 Burley 扩散（C-4），非逐材质 Kulla-Conty | `gltf剩余未接入项.md` C-2 / C-4 |
| 3 | dispersion 多波长拆分 | 当前是单一 IOR 偏移，未按波长拆三色折射 | `shader.wgsl` 的 dispersion 分支 |
| 4 | anisotropy × clearcoat 的 α 分离 | 两瓣各自算，未做叠加时的 α 重分配 | `全套glTF渲染对齐路线图.md` §1.1 anisotropy 行 |
| 5 | retroreflection 的环境源 | 开 HDR 探针 / 平面反射的场景，回反射仍采解析天空（C-3） | `gltf剩余未接入项.md` C-3 |
| 6 | specGloss 转换上界 | `specular` 色相无法用单标量 `KHR_materials_specular` 完全补偿（C-5） | `gltf_spec_gloss.rs` 注释 + `gltf剩余未接入项.md` C-5 |
| 7 | KTX2 直传格式 | 只做了 BC7；ASTC / ETC2 未做（无 ASTC 设备可验收），`.basis` / XUASTC 明确不做 | `gltf剩余未接入项.md` B-1 / B-5 |
| 8 | 变体三件套 | 协议/RPC 入口、逐实例变体、换变体后 pointer 材质轨道跟随（C-9） | `gltf剩余未接入项.md` C-9 |
| 9 | splat 范式边界 | 不与三角形交织、不吃雾/遮蔽/描边、同一资产摆两份只画一份（E-1~E-3） | `gltf剩余未接入项.md` §6 |
| 10 | Draco 只解不编 | decoder-only，导出不走本仓（E-4，依赖选择） | `gltf剩余未接入项.md` §6 |
| 11 | 物理 D-1c | 碰撞过滤 / 触发器事件 / 复合碰撞体未接 | `gltf剩余未接入项.md` D-1c |
| 12 | 色调映射套数 | 有 Khronos Neutral / ACES 一类，缺 Filmic / Uncharted2 / Reinhard 的严格移植（可选） | `全套glTF渲染对齐路线图.md` §1.3 |

---

## 4. 优先级路线图建议（按 2026-12-22 复核改写）

### 阶段 A：导入健壮性 —— ✅ 已完成
- 原目标「R1 成功率 92.2% → 95%+」：**已被实际结果超过**——自 2026-12-13 五视图重冻起已 100% 出图；2026-12-22 复跑为 345/345 变体、失败 0，重冻基线 1798 文件（1725 PNG + 73 GIF），见 `R1全资产截图抓取方案.md` §11.4。
- 落点：严格校验 fallback 放宽（`gltf_strict_repair.rs`）+ 错误结构化 + 截图工具修正。

### 阶段 B：材质语义补全 —— ✅ 已完成
- 原目标「7/16 → 11/16」：**实际到 16/16**（emissive_strength / specular / iridescence / anisotropy 方向四项 P0 + specGloss / unlit / texture transform）。
- 验证：L3 A/B 场景（`assets/regression/l3/`）+ `l3_extension_ab.rs`。

### 阶段 C：几何渲染能力 —— ✅ 已完成
- POINTS / LINES / LINE_STRIP / LINE_LOOP / TRIANGLE_STRIP / FAN 全部按 `gltf_primitive.rs` 展开；
- EXT_mesh_gpu_instancing 解析 + 节点装配 + 取景（`e1b91af`）。

### 阶段 D：压缩解码 —— ✅ 已完成（原「按需求取舍」）
- D1 量化 → B0（`gltf_quantization.rs`）；D2 WebP → 严格执行修复 + `image` webp；D3 Draco → `gltf_draco.rs`；D4 KTX2/basisu → B7（`gltf_ktx2.rs`）+ 可选 BC7 直传（B-1）。

### 阶段 E：运行时高级能力 —— ✅ 已完成（原「不建议纳入」）
- KHR_interactivity（D-2，含运行态宿主）、KHR_physics_rigid_bodies / implicit_shapes（D-1）、KHR_gaussian_splatting（B8 / A-1）、node 三扩展（B6 / D-3）。
- 保留的范式边界见 §3 第 9 条，不当作缺口。

### 关于"全方位覆盖"的现实判断（2026-12-22 订正）
- 原判断「逐像素等价不现实」仍成立；但原判断「能力为其在材质子集的近似实现」已不成立——功能面已覆盖，差异集中在近似模型。
- 合理目标仍是：**资产可打开**（已完成：量化 / meshopt / Draco / KTX2 / WebP）、**材质语义正确**（已完成 16/16）、**自有能力保留**（地形/探针/粒子等）。

---

## 5. 验收口径（若后续逐项补）

沿用已建立的三层回归，不另起炉灶：
- **L1 逐像素**：本仓自回归，防任意画面改动（基线在 `crates/r3e-app/tests/baselines/`）
- **L2 宽松特征**：`visual_metrics` 的 mean_color/luma/edge，防大回归
- **L3 特性 A/B**：`assets/regression/l3/` + `l3_extension_ab.rs`，断言"扩展开启 vs base"的 bad_ratio > 阈值，证明 shader 真实生效
- **逐扩展验收**：L3 bad_ratio 是语义生效的最低门槛；要 claim"对齐 Sample-Renderer"还需官方截图对照（L2 已建立构图参考框架）

---

## 6. 数据来源与可复现

- Sample-Renderer 能力：`glTF-Sample-Viewer/glTF-Sample-Renderer/README.md` 的 Features 段（35 项 + 5 项基础）+ `source/` 源码 KHR_ 扫描
- 本仓实现深度（2026-12-22 复核后的真源）：
  - 材质扩展解析：`crates/r3e-asset/src/gltf_material_extras.rs`（数值）+ `gltf_material.rs` / `gltf_material_ext_tex.rs`（贴图槽）+ `gltf_spec_gloss.rs`（SG→MR）
  - 字段定义与 uniform 打包：`crates/r3e-core/src/pbr_extras.rs`（`PbrExtras` / `pack()`）
  - shader 生效：`crates/r3e-render/src/shader.wgsl`（unlit 短路、iridescence、scatter、retro、specular、emissive_strength、clearcoat、aniso 方向）
  - 几何/纹理/动画指针：`gltf_draco.rs` / `gltf_meshopt.rs` / `gltf_quantization.rs` / `gltf_ktx2.rs` / `gltf_uv_anim.rs` / `gltf_camera_anim.rs`
  - 运行时装配：`crates/r3e-runtime/src/asset_physics.rs` / `asset_graphs.rs` / `asset_camera_anim.rs`
  - 实测证据：`docs/已完成/L3特性覆盖回归实施归档.md` §2 的 bad_ratio 表；逐项剩余差距见 `docs/未完成/glTF剩余未接入项.md`
- 复现命令见各归档文档

---

## 7. 一句话总结

**三类扩展贴图已完成并有真机验证；至 2026-12-22，35 项扩展已全部接上（材质 16/16、几何/纹理/节点 12/12、运行时 7/7），原文「材质 7/16、缺 22 项、七项材质扩展全 ❌」三处作废；剩余差距从「缺功能」收敛为 12 条近似/子集（散射多次项、色散波长、虹彩透射耦合、变体 RPC、splat 范式边界等）。**
