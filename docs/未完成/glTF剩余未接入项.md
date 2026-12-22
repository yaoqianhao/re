# glTF 剩余未接入与未收口项（2026-12-15 订正）

> 本文替代 `docs/已完成/glTF接入能力清单_归档_20261214.md` 的**待办职能**。
> 归档文档仍是「已接项的证据与判据真源」（每个扩展读了哪个通道、用了哪条公式、
> 哪批 R1 数字）；本文只回答一个问题：**还剩什么没接、值不值得接、接的时候从哪下手。**
>
> 判定口径：✅ **解析 + 消费 + 装配语义**（三样齐才算接完，有端到端证据）、
> ◐ 只到其中两样或只接标量/部分通道、○ 只解析未使用、❌ 全仓无痕迹。
> 2026-12-22 起比归档文档 §0 多一项「装配语义」：原口径「解析 + uniform + shader 真实消费」
> 只管数据能不能被 shader 读到，管不了它被摆到哪、朝向对不对（反例见 §1.1）。

---

## 1. 一页结论

B0–B8 走完后，样本 345 个变体里 **A 组已清零**（`EXT_lights_image_based` 于 2026-12-15
A-1 接入，见 §2）；`KHR_xmp_json_ld` / `KHR_xmp` 已于 2026-12-14 接入（元数据，渲染零影响）。
真正的欠账不在「扩展清单」上，而在三处**表外盲区**：
逐贴图采样器的 `filter`、KTX2 的 GPU 直传与 mip 链、以及「样本内 0 命中、解析已通但运行时没接」
的一组扩展（物理 / 行为图 / 拾取）。其中 `filter`、KTX2 自带 mip 链与 KTX2 压缩直传已于 2026-12-14 接入
（B-3 / B-2 / B-1，见 §3），B-4 也已于同日按规范修正接入，B 组只剩 B-5 一个明确不做项。
C 组的 C-4（scatter 体积扩散 pass）已于 2026-12-15 接入；D 组的关节门面 D-1b 也已于
2026-12-14 接入（`7951cc9c`），D 组剩余只有碰撞过滤 / 触发器事件 / 复合碰撞体（D-1c）。

| 组 | 条目数 | 性质 | 影响面 |
|---|---|---|---|
| A. 完全未接的扩展 | 0（**A 组清零**，A-1 已接） | — | — |
| B. 贴图 / 压缩管线 | 5（B-1 / B-2 / B-3 / B-4 已于 2026-12-14 接，剩 1 个明确不做项） | 表外盲区，改的是采样与上传 | 6 模型 KTX2、18 模型 filter、B-4 迁移面实测 5 模型 |
| C. 材质 / 动画 / 资产细节 | 7（C-2 / C-4 已于 2026-12-15 接，C-8 已于 2026-12-14 接，C-1 为笔误订正） | 单点欠账，各有明确「为什么没做」 | 多数样本 0 用例 |
| D. 运行时未接（样本外五项） | 0（D-1/D-2/D-3 已接，D-1b 关节门面也已接） | 剩余只有 D-1c 三项（见 §5） | 样本 0，只能夹具验收 |
| E. 范式边界 / 设计决定 | 4 | **不是欠账**，写下来防被当成 bug | splat 三条 + Draco 只解不编 |

### 1.1 为什么口径要加「装配语义」（2026-12-22，`e1b91af`）

`EXT_mesh_gpu_instancing` 在归档清单里一直是 ✅：`attributes.TRANSLATION/ROTATION/SCALE`
读得对、节点也真的 spawn 出来了、shader 也在画。但 SimpleInstancing 抓出来是
**一个立正的巨方块**——三处缺陷全落在「解析 + 消费」之外：

| # | 缺陷 | 落在哪一层 | 为什么旧口径看不见 |
|---|---|---|---|
| 1 | 实例 TRS **顶替**了节点变换，资产的 `spec.position/rotation/scale` 整条丢失 | 装配（节点 TRS 复合） | 每个实例都真的 spawn 成了场景节点、也真的在画；丢的是「外层变换」，数据层与 draw call 层都看不见（注意：渲染器逐物件的 `InstanceRaw` 是另一套东西，与本扩展无关） |
| 2 | 实例四元数 `to_euler` 给的是**弧度**，写进了**角度制**的 `ObjectDesc.rotation` | 装配（单位口径） | 125 个随机朝向被当成「零点几度」的微倾，全部立正；单看旋转通道「有值、非零」 |
| 3 | `--dump-asset` 只报**网格 AABB**（1×1×1），抓图工具据此定相机 | 工具（取景） | 渲染没错、资产没错，错的是「模型范围」本身——实例铺在 0..10 的域里 |

结论写进判定：一个扩展的 ✅ 必须同时回答三个问题——**读到了吗**（解析）、
**谁在用**（消费）、**摆对了吗**（装配语义：父链 / 外层变换 / 单位 / 包围盒）。
第三问没有代码证据时按 ◐ 记，不按 ✅。

本轮补的判据：`instance_trs_lands_on_nodes_with_degrees`（角度制 + 实例 AABB 数值）、
`spec_placement_composes_outside_instances`（摆放乘在实例外层）、
`spec_rotation_is_degrees`（摆放旋转 90° 真的转 90°），共 3 条，见
`crates/r3e-runtime/src/asset_mesh_nodes_tests.rs`。

---

## 2. A 组：完全未接的扩展（0 项，A 组清零）

### A-1 `EXT_lights_image_based`（1 模型 / 1 变体）—— ✅ 已接（2026-12-15）

| 项 | 内容 |
|---|---|
| 落点 | `crates/r3e-asset/src/gltf_ibl.rs`（解析 `lights[].specularImages` 6 面 × mip 链 + `irradianceCoefficients` SH9）；`r3e-core::envmap_ibl`（EnvironmentConfig 承载）；`r3e-render::envprobe`（预滤波 cubemap 上传 + SH9 接 `probe_specular` / `probe_diffuse` 路径）；`r3e-runtime::app_probes` 装配 |
| 口径 | 资产 IBL 只在场景**没有显式环境配置**时生效（显式配置优先级保留，不覆盖用户手动设置）；18 文件 +346/−12 |
| 判据 | `crates/r3e-asset/tests/gltf_ibl.rs` + envprobe 端到端；R1 全量回归 `EnvironmentTest_glTF-IBL` 五视图按设计全变（唯一受影响样本） |
| 未做 | 该扩展长期停在 draft 且 Khronos 不再推进；样本仅 1 个，无横向验证面 |

### A-2 `KHR_xmp_json_ld` / `KHR_xmp`（4 / 2 变体，2 / 1 模型）—— ✅ 已接（2026-12-14）

| 项 | 内容 |
|---|---|
| 落点 | `crates/r3e-asset/src/gltf_xmp.rs`（新文件，`parse`）；`AssetExtensions::xmp_packets` / `xmp_refs`；`extensions.rs` 转发类型 + `--dump-asset` 报告段 |
| 口径 | 包表读根部 `packets[]`，属性摊平成「键 → 文本」（`@set`/`@list` 用 `; ` 连接，`rdf:Alt` 取第一项，`@context`/`@id` 跳过）；引用按树扫（`asset` / `nodes/N` / `meshes/N/primitives/M` …）；越界 `packet` 只 `warn` 不失败 |
| 判据 | `crates/r3e-asset/tests/gltf_xmp_import.rs` 7 条：摊平、引用、旧名等价、越界、dump 段只在有 XMP 时出现、官方样例两包两引用、属性序稳定 |
| 迁移 | **零**：无 XMP 的资产 `extensions.is_empty()` 仍为真，`--dump-asset` 一个字不多 |

---

## 3. B 组：贴图 / 压缩管线（5 项）

这一组是归档文档 §F 自己点出的盲区：`F. 按影响面排序` 只统计「扩展」，
于是 `samplers[].magFilter/minFilter`、KTX2 的 GPU 直传与 mip 链从来没进过任何一行。

### B-1 KTX2 的 GPU 压缩格式直传（BC7 / ASTC）—— ✅ 已接（2026-12-14，BC7）

- **前提校正**：归档原说「UASTC 是 BC7 兼容块，直传省掉整段转码」**不成立**——
  `basisu` 的 UASTC→BC7 是逐块重编码（`unpack_to_block → build_bc7_results → encode_bc7_block`），
  实测比 RGBA32 转码**贵约 35%**，也不省 RAM（仍解一份 RGBA8 供回退）。
  真实收益是**显存与上传带宽 −75%**（60 个 `.ktx2`：BC7 135.15 MB vs RGBA8 540.60 MB）。
- **落点**：`r3e_core::texture_blocks`（`BlockFormat::Bc7Rgba` / `BlockImage`，块网格 =
  `div_ceil`，与 `texture_filter` 同风格的新模块）+ `MeshProvider::texture_blocks`（默认
  `None`，FBX / AIR / 程序化零迁移）+ `TextureInfo.ktx2: Option<Arc<[u8]>>`（保留容器字节）
  + `gltf_ktx2::block_image`（逐层转码、字节硬校验、块链到 ≥4×4 为止）+
  `renderer/compressed.rs`（`choose_transport` 三条件：设备支持 BC × `R3E_KTX2_BC7`
  未关 × 资产能给块；`upload_blocks` 稠密块行逐级 `write_texture`）+
  `gpu_caps` 申请 `TEXTURE_COMPRESSION_BC`。
- **判据**：17 条（core 6 / asset 6 / render 5），`cargo test --workspace` 3460 全绿。
  两条施工踩坑都钉成了判据：`LayeredProvider` 必须转发 `texture_blocks`（默认实现恒
  `None`，忘转发编译不报、运行静默失效）；块链是 RGBA8 链的**前缀**（`write_texture`
  拒绝比一个块还窄的层，2×2 / 1×1 截掉，不做伪造补边）。
- **R1**：`on` vs `off`（隔离本批）105 张：75 逐字节 / 15 容差内 / 15 超差（最大坏点
  1.50%，`ABeautifulGame` 棋盘边缘，视觉上 `StainedGlassLamp` 几乎无差别）；`off` vs
  冻结基线与 HEAD 数字逐项一致 → 关开关 = 逐字节回滚。详细数字见 `B1_PLAN.md` §7。
- **未做**：ASTC / ETC2 直传（本机无 ASTC 设备，接了无法验收；形状已通用，加一条
  `TargetFormat` 映射即可）；惰性 RGBA8 省 RAM（动 `--dump-asset` 与断言面，记 B-1b）。

### B-2 KTX2 自带 mip 链 —— ✅ 已接（2026-12-14）

- **前提校正**：归档说的「只取 level 0」描述的是 **KTX2 解码器**；G3 之后所有贴图都会在
  CPU 侧生成完整 mip 链（`r3e_core::generate_mip_levels`），所以「远处无 mip → 摩尔纹」
  这条后果**已经不成立**。真实缺口只剩：KTX2 自带的 mip 被丢掉、每次导入白做一遍降采样。
- **落点**：`TextureImage.mips: Vec<MipLevel>`（level 1 起）+ `with_mips` / `mips_are_valid`；
  `gltf_ktx2::mip_levels` 逐层 `transcode(level)`，**任一层失败整条放弃**（半截链比没链更糟）；
  上传 `renderer::buffers::texture_levels()` 自带链优先，链不自洽退回 CPU 生成。
- **判据**：`ktx2_keeps_its_own_mip_chain`（样例在时逐层尺寸/字节数、level 0 逐位不变）、
  `upload_prefers_bundled_levels` / `upload_generates_mips_when_no_chain_is_bundled` /
  `invalid_bundled_chain_falls_back_to_generated`。
- **零迁移**：PNG / FBX / 独立图片路径 `mips` 恒空 → 仍走 CPU 生成，逐像素不变。
- **未做**：压缩格式直传（B-1）。

### B-3 逐贴图采样器的 `filter`（`magFilter` / `minFilter`）—— ✅ 已接（2026-12-14）

- **实测复核**：18 个模型 filter 非缺省、其中 7 个关掉 mipmap
  （`MandarinOrange` / `MeshoptCubeTest` / `MorphPrimitivesTest` / `SpecularSilkPouf` /
  `TextureLinearInterpolationTest` / `TextureTransformTest` / `TrafficCone`），与归档一致。
- **落点**：`r3e_core::texture_filter`（22 槽编码）+ `MaterialData/MaterialInfo.filter_modes`；
  渲染侧按**材质级过滤类**建采样器（`SamplerClass` + 逐类 `SamplerSet`），binding 2/8 换绑。
  详细设计、判据与迁移数字见 `docs/未完成/B3_B2_PLAN.md`。
- **为什么是材质级**：材质 bind group 只有两个材质采样器槽 + 变体七个，WebGPU 上限 16；
  逐槽精确要「每张贴图一个 bind group」，记 B-3b。样例里唯一混合声明的是
  `CarConcept`（normal `NEAREST` + AO `LINEAR`），按 normal 的类采样并 warn 点名。
- **实测踩坑**：`anisotropy_clamp != 1` 时 WebGPU 要求三处过滤全线性，`(L,nl)` 必须把
  各向异性降到 1，否则 `create_sampler` 直接校验失败（R1 抓到）。
- **判据**：14 条（core 3 / asset 3 / render 9），`3424 → 3439`，零删减。
- **迁移**：18 个模型单独跑 R1 五视图，超差项与逐模型数字见 B3_B2_PLAN §7.3；
  基线已重冻（`snapshot.prev-20261214-filter` 可回滚），自检 260/260 逐字节一致。

### B-4 未声明采样器的扩展贴图仍走 `ClampToEdge` —— ✅ 已接（2026-12-14，按规范修正）

- **原现状**：规范缺省是 `REPEAT`；本仓对**没写采样器**的扩展贴图沿用历史的 `ClampToEdge`（§19.5）。
- **影响面校正**：归档写「43 个模型」不成立——实测只有 5 个 `Compare*` 模型的 16 个
  扩展槽未声明 sampler（连 `samplers[]` 表都没有）；基础五图未声明的 219 槽 / 31 模型
  **不受影响**（基础图历史 fallback 本来就是 Repeat = 规范缺省）。
- **落点**：`material_wrap.rs`——`LEGACY_WRAP_EXT` 5→1（fallback 改规范缺省），
  新增 `LEGACY_EXT_SAMPLER = 5` 作 needs 判定锚点（needs=False 蕴含主路径语义 =
  逐槽语义）；判据 7 条放 `renderer/tests.rs::b4_spec_default_wrap`。
- **判据 / 测试**：8 条全绿，`cargo test --workspace` 3467 passed / 0 failed。
- **R1**：全量 345 变体，PNG 超差仅 `CompareSpecular__back` ×2（B-4 预期迁移面），
  其余 24 张 PNG 超差 = B-1 已知 22 张原样复现，20 项动画模型归 `baseline-unstable`
  （跨 run 相位漂移根因 = 并行调度，已登记 `animated_models.txt`）。数字见 `B4_PLAN.md` §7.3。

### B-5 `.basis` 容器 / UASTC HDR（XUASTC）

- **现状**：明确不做（§A-14「明确没做」）。`basisu` 依赖本身支持，但 glTF 贴图管线是 LDR RGBA8，
  样本里也没有 `.basis` 文件。
- **写在这里的理由**：防止下次「`basisu` 依赖在，所以 `.basis` 应该也能读」的误判 ——
  接入面按 KTX2 魔数收口，没有 `.basis` 分支。

---

## 4. C 组：材质 / 动画 / 资产细节（9 项）

全部是「单点欠账」：要么样本 0 用例、要么参考实现也没有、要么需要新 pass。逐条都带来源章节。

> 原文此处的 C-1（`clearcoatNormalTexture.scale`）已在 2026-12-14 核实为**已实现**：
> `PbrExtras::clearcoat_normal_scale` → `MaterialUniform::with_clearcoat_normal_scale`
> （`pbr_pack.rs`）+ 契约测试 `r3e-render/tests/surface_scale_contract.rs`（含未挂图 / 0.25 / 0.0 三态）。
> 归档清单 §18.6 那条「仍未做」是笔误，已同批订正。

| # | 项 | 现状 / 缺口 | 影响面 | 来源 |
|---|---|---|---|---|
| C-2 | `KHR_materials_volume` × `diffuse_transmission` 厚度耦合 —— ✅ **已接（2026-12-15，`62bdb35`）**：DT 两处出光（IBL 背面辐照 / 直接光背面 BtDF）乘 Beer-Lambert `pow(attenColor, thickness/attenDist)`；thickness 按「挂贴图 `.g` / uniform」两态取值；薄壁（thickness=0）与不吸收（attenDist=0）恒等退回，纯 DT 材质逐像素不变。参考实现按模型缩放算等效厚度，本仓 thickness 本就是世界单位口径，直接用 | 样本 0 用例（345 变体无同材质组合），契约测试验收 | §A-5「明确没做」 |
| C-3 | retroreflection 与探针 / 平面反射不同源 | 回反射镜面直接采解析天空；开了 HDR 探针或平面反射的场景，正面镜面走另一条路 | 样本用解析天空，暂不影响 | §A-7 |
| C-4 | `KHR_materials_scatter` 体积模式无扩散 pass —— ✅ **已接（2026-12-15，屏幕空间 Burley 扩散 pass）**：LUT pre-pass（SCATTER_FS 位过滤，4× MSAA 三件套，不透明+半透明段都画）+ 卷积 pass（视深换算半径、Burley 剖面加权均值−中心、alpha 门+遮挡门双防渗漏）；判据 ScatteringSkull/ScatterAnemone 双变体采样点变化 + 6 非散射模型零迁移，见 `C4_PLAN.md` | 4 模型观感提升（仍是屏幕空间近似，非逐材质 Kulla-Conty） | §A-9 |
| C-5 | specGloss 转换上界 | `specular` 偏离 0.04 的**色相**无法用 `KHR_materials_specular` 补偿（RGB vs 单标量，转换本身有损）；`diffuseTexture` 缺 A 通道时不推断 `alphaMode` | 1 模型，两组样本图都带 A=255 | §A-6「未做」 |
| C-6 | `COLOR_0` 的逐顶点 alpha | 顶点色只乘 albedo/alpha 数值，**不参与混合模式判定**（混合仍由材质 `alphaMode` 决定）；`texCoord > 1` warn 后按 uv1 | 10 模型，样本无第三套 UV | §A-8 |
| C-7 | morph target 的 `CUBICSPLINE` | `MorphTrack` 只有 `step`，没有切线；同节点三通道插值方式不同时统一按线性并 warn。**morph 全量方案见 `docs/未完成/morph能力完整化方案.md` §3 G-01~G-03** | 样本 weights 无 cubic | §A-10「未做」 |
| C-8 | 相机动画（pointer `/cameras/N/…`） | ✅ **已接（`4cd33ce0`，2026-12-14）**：`gltf_camera_anim.rs` 读 `cameras[]` 的六个投影标量（`yfov` / `znear` / `zfar` / `aspectRatio` / `xmag` / `ymag`）→ `r3e-core::camera_anim` 的 `CameraProp` / `CameraKey` / `CameraTrack` → `asset_camera_anim.rs` 登记 `Scene::camera_anims`，运行期按已接管相机名展开；STEP 保语义、CUBICSPLINE 加密（与灯强度通道同构）。判据：`crates/r3e-asset/tests/gltf_camera_anim.rs`（导入）+ `crates/r3e-core/tests/camera_projection_anim.rs`（运行期）。**原口径「相机侧通道未接」作废** | 样本 0，自建夹具验收 | §A-11（原「未做」已销项） |
| C-9 | 变体三件套 | ① UI 面板未做（脚本 5 个函数已接）；② **每实例变体**不支持（材质键在网格上，要下移到实例缓冲）；③ 换变体后 pointer 材质轨道不跟着换（按 `(资产, 材质下标)` 绑定） | 7 模型，组合样本 0 | §A-12「未做」 |
| C-10 | `sparse` accessor 在自建 raw 路径 | 走 `gltf` crate reader 的正常路径可导入（`SimpleSparseAccessor` 实测通过）；但**量化 / JSON 回退等自写 raw 读取不覆盖 sparse**，未做等价性验证 | 1 模型 | §D 行 |

> C-2 / C-5 / C-7 的共同点：**官方样例里没有这种组合**，写了也无从验证。
> 按「不为没有用例的字段扩张 uniform」的既有口径压后是对的，不是漏做。
> C-8 已不在此列：它同样样本 0，但已有自建夹具（导入 + 运行期各一组）验收，见上表。

---

## 5. D 组：样本外五项 —— 解析已通，运行时没接（0 组，D-1 / D-2 / D-3 均已接）

这五项在 345 个变体里 `grep` **全部 0 命中**（§A-4），所以没有 R1 像素结论可依托，
验收只能是自建夹具。**数据层与装配层均已完成**：

| # | 扩展 | 已完成 | 缺什么 | 为什么卡住 |
|---|---|---|---|---|
| ~~D-1~~ | `KHR_physics_rigid_bodies` / `KHR_implicit_shapes` | ✅ **2026-12-14 已接入**，见下方「D-1 落地记录」 | — | — |
| ~~D-2~~ | `KHR_interactivity` | ✅ **2026-12-14 已接入**，见下方「D-2 落地记录」 | — | — |
| ~~D-3~~ | `KHR_node_hoverability` / `KHR_node_selectability` | ✅ **2026-12-14 已接入**，见下方「D-3 落地记录」 | — | — |

**建议**：D 组清零。~~`PhysicsDesc` 承载不了的那半套语义~~ 其中**关节门面（D-1b）已于
2026-12-14 接入**（`7951cc9c`）：`PhysicsBackend` 契约补 `create_joint` / `joint_count` /
`destroy_joints_of` 三方法（rapier 走 `impulse_joints` 真实现），场景 JSON `physics.joint`
装配成真关节，脚本侧 `create_joint` / `destroy_joint` / `joint_count` 三件套，
能力位 `joints` 如实申报 `true`（rapier 构建）。**剩余未接（D-1c 范畴）**：
碰撞过滤 / 触发器事件 / 复合碰撞体（子节点 collider 属父刚体）。

### D-1 前置核实（2026-12-14，开工前先对规范）

规范正文、其 JSON schema、本仓解析三方**互不一致**，其中一条会让装配建在错前提上：

| 字段 | README 正文 | schema | 本仓（订正后） |
|---|---|---|---|
| `mass` 省略 | 「由引擎按碰撞几何体积计算」 | 无数值缺省 | `Motion::mass = None`（不再填 0） |
| `mass = 0` | 无限（JSON 不能表示 infinity） | `exclusiveMinimum: 0`（反过来禁止 0） | `Some(0.0)` + `infinite_mass()` |
| `mass > 0` | 直接用 | 同上 | `declared_mass()` |
| `inertiaDiagonal` 分量为 0 | 该轴惯量无限 | 同样禁止 0 | 原样保留，装配侧按无限读 |
| `isKinematic` | 无限质量、速度恒定 | `default: false` | 一致 |
| `gravityFactor` | 未规定缺省 | `default: 1.0` | 1.0 |
| `linearVelocity` / `angularVelocity` | 未规定缺省 | `default: [0,0,0]` | 一致 |

**订正**：`gltf_physics.rs` 原来是 `f32_or(m, "mass", 0.0)`，把「省略」压成 0 = 无限，
等于让每个没写质量的 `motion` 节点变成不可推动的刚体。改成 `Option<f32>` + 两个判据
函数（`infinite_mass` / `declared_mass`），5 条单测钉住三态（省略 / 0 / 有值）与
「运动学叠加声明质量仍按无限」。测试同批拆到 `gltf_physics_tests.rs`（706 → 620 行）。

另有三条正文口径会改装配设计，写在这里防被当成 bug：

- **动画优先于物理**：被文件内动画驱动的刚体节点，规范要求动画赢、物理跟随（teleport
  或设速度）。本仓帧序是「动画 2.5 → 图 2.6 → 物理 3 → 世界矩阵」，物理 `sync_to_scene`
  会覆盖动画写下的变换 —— 方向相反。D-1 装配必须自己让开（这类节点不按资产声明
  建动态体），否则带 `motion` 又被动画驱动的资产会抖 / 漂。
- **刚体不沿节点树合并**：带 `motion` 的节点独立成体；子节点没有自己的 `motion` 时，
  它的 `collider` 属于父刚体（复合碰撞体）。本仓按网格装配、一格一节点，复合碰撞体
  会被拆成多个独立刚体。
- **`motion` 无 `collider`**：质量没有体积来源（规范的推导依赖碰撞几何），装配按
  1.0 + 披露，**不能按无限**。

三条都只有夹具能验收（样本 0），不能引用「样本全过」。

### D-1 落地记录（2026-12-14，方案 A：资产写节点 `physics` 段，装配不另开入口）

| 层 | 落点 | 判据 |
|---|---|---|
| 映射 | `r3e-asset/src/gltf_physics_scene.rs::scene_body`：静态 / 动态 / 运动学、7 类隐式形状、质量三态、材质**只在声明时**落值；近似与丢弃都返回 `Note` / `DropReason` 而不是静默 | `box_and_sphere_map_to_engine_shapes`、`cylinder_capsule_and_plane_map_with_notes`、`mesh_shapes_leave_sizing_to_the_runtime`、`motion_mass_tri_state_decides_body_kind`、`material_is_written_only_when_declared`、`dropped_shapes_report_a_reason` |
| 视图 | `MeshRoles`：`mesh → 首个声明节点`、`节点 → 是否被资产内动画驱动`，`BodyRole` 三态（代表 / 共享 / 无网格） | `mesh_roles_pick_first_declaring_node`、`mesh_roles_read_animation_tracks` |
| 记账 | `coverage() → Coverage`（刚体 / 跳过按原因 / 无网格 / 近似）；运行时日志与 `--dump-asset` 引用**同一句话**，不会各说各话 | `coverage_separates_shared_unmatched_and_dropped`、`empty_physics_reports_nothing` |
| 装配 | `r3e-runtime/src/asset_physics.rs::PhysicsLookup::mesh_desc(mesh, 实例缩放)`，每实例现算（`half_extents` 是世界尺寸、体积质量随缩放三次方变）；`asset_scene.rs` 只多 11 行 | `three_kinds_land_on_spawned_nodes`、`instance_scale_is_baked_into_half_extents`、`bind_scene_turns_asset_bodies_into_registered_bodies` |
| 让位 | 触发器只报事件 → **不建刚体**（建成就是隐形墙）；被动画驱动的刚体 → 运动学（帧序是动画→物理→回写，动态体会覆盖动画）；`mass: 0` 无限 → 静态 | `trigger_only_node_gets_no_physics`、`animated_motion_body_is_kinematic` |

**为什么复用 `bind_scene`**：`BodyDesc::from_node_with` 已经从节点 `physics` 段推全部参数
（kind / 形状 / 半尺寸 / 质量 / 摩擦 / 恢复 / CCD），资产只需在 spawn 时把描述写上，
门面、后端 trait、脚本 24 条、RPC 5 条、编辑器、内容验证器**零改动**全部自动生效。
另开一条「资产物理 → 刚体」的并行通道会多出句柄回收与两套候选表，编辑器和验证器也看不见。

**覆盖优先级**：资产声明（最低，只在 spawn 写一次）→ 场景手写 / 预制体覆盖 → 脚本
`attach_body`（最高，`bind_scene` 见句柄活着就 `reused`）。资产热重载会把节点物理恢复成
资产声明，与 `visible` / `hoverable` 同口径。

**明确不做（~~`PhysicsDesc` 承载不了~~ 现状：关节已由 D-1b 承载（`PhysicsDesc::joint` +
`JointDesc`）；**D-1c 仍未接**：碰撞过滤、触发器事件（无分组门面）；初速度 / 角速度 /
质心 / 惯性张量（`BodyDesc` 无字段，`KHR_physics` 解析侧 `Motion` 已读 `linearVelocity` /
`angularVelocity` / `inertiaDiagonal` 但装配层不落）；复合碰撞体（子节点 `collider` 属父刚体，
本仓按网格装配会拆成多个独立刚体）。

零迁移由构造保证：`extensions.physics.is_none()` → `MeshRoles` 两张表全空 →
`mesh_desc` 恒 `None` → 节点字段缺省不落盘；`log_line()` 返回 `None`，一个字不打。

机械口径：无新命令（440 不变）、无新脚本名（391）、`ObjectDesc` 字段 15、可覆盖字段 14、
域 18、RPC 92 全部不变；`doc-gate` 白名单 24 / 274 写点不变（装配只填 `ObjectDesc`，
不新增 `&mut Scene` 写点）。文件：新增 4 个（映射 469 + 映射测试 471 + 运行时装配 74 +
装配测试 316），`asset_scene.rs` 764 → 775，`gltf_physics.rs` 620。判据合计 20 条
（资产 12 + 运行时 8），另加前置核实的 5 条 mass 三态。

### D-2 落地记录（2026-12-14，方案 A：运行态直写场景）

| 层 | 落点 | 判据 |
|---|---|---|
| 数据 | `Scene::graphs: Vec<GraphInstance>`（`name` / `nodes` / `parents` / `vm` / `started`）；**不进场景文件、不进 `state_hash`**，`Scene: Clone` 连带克隆运行态（快照 / 事务影子副本各自独立推进） | `register_graph_names_and_maps_nodes` |
| 宿主 | `r3e_core::scene::graph::SceneGraphHost`：`/nodes/{i}/translation|rotation|scale` + 三个节点扩展开关；无映射节点读 `None`、写 false；NaN / 零四元数拒写；`node_parent` 走 glTF 父链 | `host_reads_and_writes_trs_of_mapped_node`、`host_rejects_unmapped_and_non_finite_writes` |
| 推进 | `Scene::tick_graphs(dt)`：第一次 tick 补发 `onStart`；表整体搬出再放回（宿主需要 `&mut Scene`）；帧序在**动画之后、物理之前** | `tick_fires_on_start_once_and_writes_trs` |
| 装配 | `r3e-runtime::asset_graphs::register_asset_graphs`：按 `node.mesh → mesh_nodes` 建映射并**每实例一份**运行态；无图资产一条不写 | `asset_scene_tests::asset_graph_maps_mesh_nodes_and_writes_them` |
| 事件 | `Scene::graph_select` / `graph_hover` + 脚本 `graph_select(node)` / `graph_hover(node)`（`-1` = 离开，与 `pick_*` 未命中共口径） | `select_bubbles_along_asset_parents`、`hover_in_runs_handler_and_leave_reaches_every_instance`、`graph_api::*` 三条 |

**方案 A 的口径**：图写的是运行态（与动画采样、物理回写同性质）——不走 `r3e-doc` 事务、
不进 undo、不进 `state_hash`。代价明码：编辑器里「图改了物件」不可撤销，需在面板单独披露；
好处是每帧写不会灌满 undo 栈，回放确定性不受影响。

**明确不支持**（规范允许的子集）：无网格 glTF 节点不可寻址（场景里没有对应物件）；
`animation_start/stop` 宿主返 false，图里的失败分支自己处理——留给 D-2b（接 `Scene::animations`）。

零迁移由构造保证：`graphs` 为空 → `tick_graphs` 首行返回、两条事件命令返回 false；
`Scene::new` 里 `graphs: Vec::new()`，旧场景逐字节不变。
机械口径：命令表 438 → 440、脚本唯一名 389 → 391、注册次数 401 → 403、域数 18 不变
（两条挂 `Domain::Scene`，没有新开 Interactivity 域）；写点台账 `r3e-script` 156 → 158。

### D-3 落地记录（2026-12-14）

| 层 | 落点 | 判据 |
|---|---|---|
| 查询参数 | `r3e_core::pick::PickFilter`（`ANY` / `HOVER` / `SELECT`）+ `pick_*_filtered` 四个入口；过滤发生在**单节点判定**里，所以「跳过不可交互的近处物件」与「取后面第一个可交互的」是同一件事 | `pick::tests::hover_filter_skips_unhoverable_hit`、`hover_and_select_filters_are_independent` |
| 父链继承 | `parent_chain_all`：可见性与两个交互开关共用一条走链（64 跳上限，超限 fail-open）；场景父子关系再继承一遍 | `interaction_flags_inherit_along_scene_parent_chain` |
| 数据落地 | `Node.hoverable` / `Node.selectable`（缺省 true）+ `ObjectDesc.hoverable` / `selectable`（`skip_serializing_if`，旧场景 byte 不变）+ 预制体 `ObjectOverride` 两个可覆盖字段（12 → 14 项，宏清单与 schema 同步） | `spawn_carries_interaction_flags_from_desc`、`field_names_cover_object_desc_minus_name` |
| 资产搬运 | `r3e-runtime::asset_interaction::InteractionLookup`：按「网格 → 所属 glTF 节点」把**已沿资产父链解析**的有效值搬到场景节点；无扩展资产一行不写 | `asset_scene_tests::interaction_flags_land_on_spawned_mesh_nodes`、`interaction_flags_default_true_without_extension` |
| 脚本面 | `pick_hover_at(x, y)` / `pick_select_at(x, y)`（`Domain::Pick`，纯脚本无 RPC）；`create_node_json` 重建描述时补回两个字段（否则脚本写 `"hoverable": false` 会被静默丢弃） | `pick_api::pick_hover_and_select_skip_disabled_nodes` |

零迁移由构造保证：`InteractionFlags` 为空 → `InteractionLookup` 不写；`ObjectDesc` 两个字段缺省 → 序列化不出现
（`scene.schema.json` / `prefab.schema.json` 已重生成，旧场景与模板逐字节不变）。
机械口径变动：命令表 436 → 438、脚本唯一名 387 → 389、注册次数 399 → 401、`ObjectDesc` 字段 13 → 15、
可覆盖字段 12 → 14。

---

## 6. E 组：范式边界与设计决定（4 项，不是欠账）

| # | 项 | 口径 |
|---|---|---|
| E-1 | splat 不与三角形几何交织 | 独立 pass、顺序相关；三角形渲染是乱序。要在同一 pass 共存得把整条通道改成按深度分箱 |
| E-2 | splat 不吃雾 / 遮蔽 / 描边 | pass 在 3D 链路最末端（edge 之后、composite 之前），splat 是 display-referred、不进深度缓冲 |
| E-3 | 同一 splat 资产摆两份只画一份 | 世界变换在导入时烘进位置，渲染侧按 `MeshRef` 去重；支持摆放两次要把烘进去的节点变换拆出来 |
| E-4 | Draco 只解不编 | `draco-oxide-decoder` 是 decoder-only，导出走别的路径。**这是依赖选择，不是缺口** |

另有一条**验收口径提醒**（不是待办）：零样本项（`KHR_gaussian_splatting` 与 D 组）
的可信度来自自建夹具 + 跨实现数值对账，**不能引用「样本全过」**——样本里根本没有它们。

---

## 7. 若继续推进，建议顺序

1. ~~**D-1 物理装配**~~ ✅ 2026-12-14 已接（D 组清零）。
2. ~~**B-3 sampler filter** + **B-2 mip 链**~~ ✅ 2026-12-14 已接（见 §3 与 `B3_B2_PLAN.md`）。
3. ~~**B-1 KTX2 直传**~~ ✅ 2026-12-14 已接 BC7（收益是载入/显存，不是画质；见 §3 与 `B1_PLAN.md`）。
4. ~~**B-4 拍板**：未声明采样器要不要按规范走 `REPEAT`~~ ✅ 2026-12-14 已按规范修正接入
   （一次性迁移，实测影响面 5 模型 16 槽；见 §3 与 `B4_PLAN.md`）。
5. **C-7** 这类「样本 0 用例」的小口，等有真实资产需求再做（**C-8 已于 `4cd33ce0` 接完**，见 §4）。
6. ~~**A-1 IBL**~~ ✅ 2026-12-15 已接（`ea469fa0`，显式环境配置优先级保留）。
7. **D-1c**（碰撞过滤 / 触发器事件 / 复合碰撞体）：样本 0，只有自建夹具能验收，优先级最低。

> 每一批的动作规程不变：先写判据（契约测试 + 哪批 R1 数字会变、为什么变），
> 再改代码，再冻基线。零迁移批次必须由**构造**保证（默认空 / 缺省分支不新增），
> 不能靠「跑一遍看看没变」。
