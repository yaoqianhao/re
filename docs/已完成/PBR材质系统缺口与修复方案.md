# PBR 材质系统缺口与修复方案

> 调查日期：2026-12-07　｜　范围：`E:/re`（r3e 引擎）＋对照 `E:/Particle`（粒子编辑器）
> 状态（2026-12-08 复核）：**G1、通道复用三项、alphaTest** 已完成；**G2 运行时 UV transform、G3 mipmap + 各向异性、G6 脚本批量材质 API** 已于 2026-12-08 实施完成（详见 `docs/已完成/PBR系统查缺补漏归档.md`）。G2 的导入层（`KHR_texture_transform` / `TEXCOORD_1`）与 glTF `emissiveTexture` 导入按用户决策**不做**，导入后续以 AIR 格式为基准。G4（动态/区域探针）、G7（内联材质贴图槽）仍未做。文中路径均相对 `E:/re`；文内历史字节数（80B/96B）为当时快照，当前 `MaterialUniform` 已扩至 368B。
>
> **注意**：本文 §4 的 G2/G3/G6 段落描述的是"调查时的现状与方案"，实施结果见上述归档，不要按文内旧路径直接改代码。

## 1. 归属确认：这是引擎功能

PBR 表面材质系统**完全属于 r3e 引擎**，粒子编辑器没有对应实现，也不该有。

| 证据 | 位置 | 说明 |
|---|---|---|
| 数据模型 | `crates/r3e-core/src/material.rs`、`scene_material.rs` | `SurfaceMaterial` 三旋钮、`SceneMaterialDecl` 场景材质表 |
| BRDF 数学 | `crates/r3e-core/src/material.rs` | Cook-Torrance 纯函数参考实现，零 wgpu 依赖 |
| GPU 侧 | `crates/r3e-render/src/pbr.rs`、`shader.wgsl` | `MaterialUniform` 96B、9 个绑定槽、片元着色 |
| 资产导入 | `crates/r3e-asset/src/gltf_import.rs`、`texture_slot.rs` | glTF / FBX 贴图槽位归一 |
| 编辑器接口 | `crates/r3e-editor-host/src/api/material.rs` | `scene.material.list` / `upsert` RPC |
| 粒子侧现状 | `E:/Particle/crates` 全量搜索 `pbr|metallic|roughness` | **零命中**；粒子侧只有 sprite / trail / fog 的参数模型 |

结论：下文所有缺口都在 `E:/re` 内闭环，与粒子编辑器无关。编辑器若要提供材质面板，走的是 `r3e-editor` 的 RPC server，不是粒子编辑器的 GUI。

## 2. 现状快照（已完成部分）

- **三层材质模型**：资产 `MaterialData`（base color + 贴图句柄）→ 节点内联 `SurfaceMaterial`（覆盖 metallic/roughness/emissive）→ 场景材质表 `SceneMaterialDecl`（名字主键 + 同三旋钮 + 五贴图路径 + uvScale，上限 64，按 `materialRef` 引用）。
- **写入前收敛**：`sanitized()` 统一处理 NaN / 越界 / 空名 / 路径斜杠 / uv 缩放，场景 JSON、Rhai 脚本、RPC 三条路径共用，非法值进不了场景；校验器 6 项规则兜底（`material.dup_name` / `ref_missing` / `ref_conflict` / `texture_missing` / `params_out_of_range` / `unreferenced`）。
- **渲染全链路**：CPU 参考 BRDF 与 WGSL 逐函数同源；`MaterialUniform` 96 字节 6 个 vec4（第六个 `alpha.x` 承载 alphaTest 阈值）；`@group(1)` 9 个绑定（uniform、baseColor、sampler、normal、roughness、AO、envCube、emissiveMap、Repeat sampler）；直接光 + 局部光（16 盏，4 盏可投影）+ 解析 IBL / HDR 预滤波探针 + AO 只压环境 + 自发光只加不减。
- **工具链**：场景材质表进 `StateHash`；`scene.material.upsert` 走命令层、支持事务暂存与撤销；glTF / FBX 导入按 `TextureSlot` 分类并按线性/sRGB 选格式。

## 3. 开发交付表（可直接转派）

| 编号 | 缺口 / 现象 | 根因 | 修复要点 | 主要改动点 | 验收口径 | 优先级 / 批次 |
|---|---|---|---|---|---|---|
| G1 | glTF `MetallicRoughness` 合并图只取 G 当 roughness，B 通道 metallic 被丢弃；金属/非金属混合材质做不出来 | `MaterialData` 丢失贴图来源槽位；`PbrMapFlags` 没有 metallic 位；`MaterialUniform::uv_scale.w` 是保留位 | 由导入层写 `roughness_is_packed` / `metallic_texture`；`PbrMapFlags` 加 metallic 并把标志写进 `uv_scale.w`；shader 用 `metallicFactor × texture(.b)`；复用 roughness 绑定，不新增 bind 槽 | `r3e-core::mesh::MaterialData`、`gltf_import.rs`、`r3e-render/src/pbr.rs`、`shader.wgsl` | CPU 锁 `uv_scale.w` 偏移为 80 字节；导入测试区分合并图/独立粗糙度图；固定相机半金属半绝缘对照图 | 已完成 / 第一批 |
| G2 | 所有贴图共用一套 UV；只有全局 `uv_scale.xy`，无 offset / rotation / `KHR_texture_transform` / 第二套 UV | 顶点布局 72 字节，location 已接近 16 个上限；场景材质表 schema 没有 transform 字段 | 先做 2a：`MaterialUniform` 加 transform vec4 或复用 `uv_scale.zw` 放 offset，`SceneMaterialDecl` / 协议 DTO / 校验器同步；后做 2b：压缩 morph 权重腾 location，`Vertex` 加 `uv1`，stride 72→80，从 `TEXCOORD_1` 导入 | `pbr.rs`、`shader.wgsl`、`scene_material.rs`、`protocol/material.rs`、`validate/material.rs`、`gltf_import.rs` | offset/rotation 后法线与底色仍对齐；`gltf_conformance` 加 `TEXCOORD_1` 与 `KHR_texture_transform` 夹具 | 中高 / 第三批（2a）；第四批（2b） |
| G3 | 材质数据贴图固定 `mip_level_count: 1`，sampler 未开各向异性；远景闪烁、斜视角发糊 | wgpu 无内置 mip generator；上传路径为简化一直直传；数据图降采样域未定义 | CPU 生成 mip 链：颜色图先 sRGB→线性再平均，法线图平均后归一化，粗糙度/AO 线性平均；descriptor 改 mip 层数并逐层 `write_texture`；探测 `FILTER_ANISOTROPIC` 后设 4/8，不支持退回 1 | `r3e-render/src/renderer/buffers.rs`、`init.rs`、`texture_import.rs` | CPU 单测锁 4×2 图 mip 层数=3、尺寸正确、中性法线稳定；远景斜视角截图对比闪烁改善 | 中 / 第二批 |
| G4 | 反射只有静态 HDR 预滤波探针，整场景一张；无 SSR、平面反射、区域探针混合 | 当初选离线预滤波路线，避免六面 render pass 与卷积成本；`CameraUniform::env_probe` 只有一个 vec4 | ① 每 N 帧/dirty 做 cubemap 捕获并复用预滤波；② 水面/镜面加平面反射 RTT；③ `CameraUniform` 改探针数组，片元按世界位置混合最近 2~4 个；④ 可选 EXR/PFM | `envprobe.rs`、`init.rs`、`shader.wgsl`、CameraUniform、render pass | 同一金属球场景对比静态/动态探针；移动物体后金属面反射变化；两区域探针边界平滑过渡 | 中 / 第四批 |
| G5 | `r3e-editor` 只有 RPC server，没有 egui/Web 面板；材质只能改 JSON 或调 RPC | M4 阶段“协议先行、UI 后置”；`scene.material.upsert` 是整行声明语义，不能套通用属性补丁面板 | 基于 `scene.material.list` 做表格 UI：name / 三旋钮 / 五贴图槽 / uvScale / users；编辑时全量回显，提交时整行回传；补 `scene.material.remove` 与贴图列举/上传 | `r3e-editor`、`r3e-editor-host/src/api/material.rs`、`protocol/material.rs` | 面板改 metallic → `scene.validate` 无 issue → 固定相机截图变化 → `undo` 后逐像素还原 | 高 / 第一批 |
| G6 | 脚本侧只有 `set_material` / `set_emissive` / `material_of` / `clear_material` 四个节点内联 API；不能按材质名批量改 | 场景材质表是 M1-S4-A 后加功能，Rhai 绑定层没同步；命令层与 RPC 已完整 | 注册 `set_material_ref`、`material_ref_of`、`upsert_scene_material`、`material_decl`、`remove_scene_material`，复用 `sanitized()` 与 `CommandKind`，保持与 RPC 同语义 | `r3e-script/src/api/basic.rs`、`script/tests` | 往返测试、非法值收敛测试、与 RPC 写同一材质结果等价 | 中 / 第二批 |
| G7 | `SurfaceMaterial` 节点内联材质没有贴图槽，只有 metallic / roughness / emissive 三旋钮 | 刻意的模型分层：贴图归资产层或场景材质表，内联材质只是覆盖层；`SurfaceKey` 只含五个数值 | **暂不修**。单物件临时换图走场景材质表 + `materialRef`；若强行加入贴图槽，会破坏 `SurfaceKey` 简洁性和覆盖层语义 | `r3e-core/src/material.rs`、`scene_material.rs` | 不排期；如后续确需，先出 RFC 与视觉回归影响评估 | 低 / 暂缓 |

## 4. 逐项原因与修复方案

### G1　金属度贴图（合并图 B 通道）

**现状**：`TextureSlot` 已定义 `MetallicRoughness`（G=roughness、B=metallic），`gltf_import.rs:408` 也把合并图落到 `roughness_texture`，但 `shader.wgsl:1033` 只读 `.g`，`PbrMapFlags` 也没有 metallic 位。

**根因**：扩展二十一设计 `params2.xyz` 三个开关时只覆盖法线/粗糙度/AO；随后 S4-A 把 `params2.w` 给了自发光贴图开关，`uv_scale.zw` 仍保留但没人用。合并图的 B 通道没有 uniform 位可标记，CPU 侧也没有"这张粗糙度图其实是合并图"的信息——`MaterialData` 只存了贴图句柄，丢了来源槽位。

**修复方案**（分三步，保持旧场景逐像素一致）：
1. `r3e-core::mesh::MaterialData` 增加 `metallic_texture: Option<(AssetId, u32)>` 或 `roughness_is_packed: bool`，由 `gltf_import` 在落 `MetallicRoughness` 时置位；FBX 的独立 `Roughness` 槽不置位。
2. `PbrMapFlags` 加 `metallic` 字段，`pack()` 把它写进 `MaterialUniform::uv_scale.w`（当前保留位），`shader.wgsl` 的 `struct Material` 同步注释与字段语义。
3. 片元里：`metallic = clamp(u_material.params.x * textureSample(t_roughness_map, s_uv, uv_tiled).b, 0.0, 1.0)`（glTF 语义是 `metallicFactor × 贴图 B`），无标志时保持原标量。复用已有 roughness 贴图绑定，**不新增 bind group 槽位**。

**验收**：`pbr_maps_contract.rs` 加断言锁 `uv_scale` 偏移 64、`MaterialUniform` 总长 96 字节（alphaTest 后）；`pbr_map_import.rs` 加"合并图置位、独立粗糙度图不置位"；固定相机渲染一张金属度由贴图驱动的对照图（半边金属半边绝缘体）。

**实施结果（2026-12-07，已完成）**：
- `MaterialData` / `MaterialInfo` 新增 `roughness_is_packed`，glTF 与 FBX 的 `MetallicRoughness` 槽位置位，AIR 与独立粗糙度图保持 `false`；
- `SceneMaterialDecl::to_material_data` 与 `SceneMaterialKey::to_material_data` 由 `metallicRoughness` 槽位推导 packed，场景材质表无需新增字段；
- `PbrMapFlags::metallic_packed` 写入 `MaterialUniform::uv_scale.w`，`shader.wgsl` 一次采样 `packed`，G 给粗糙度、B 给金属度，不新增 bind group 槽位；
- 样例：`assets/quality/stage3/g1_metallic_roughness.png`（G=255，B 左 0 / 右 255）、`g1_metallic_packed_scene.json`（左 packed / 中 dielectric / 右 full metal）、`g1_noop.rhai`；
- 截图：`assets/quality/stage3/g1_metallic_packed.png`（1000×600，第 30 帧）。左立方体前表面呈亮/暗两半，分别匹配中介电与右全金属；画面无文字、UI 或额外演示方块。
- 命令：`target/debug/r3e.exe assets/quality/stage3/g1_metallic_packed_scene.json assets/quality/stage3/g1_noop.rhai --window-size 1000x600 --capture-frame assets/quality/stage3/g1_metallic_packed.png --capture-after 30`。

### G2　多 UV 与 `KHR_texture_transform`

**现状**：`uv_tiled = in.uv * u_material.uv_scale.xy`（`shader.wgsl:987`），所有贴图共用一套 UV 和一个全局倍率；没有 offset / rotation，没有第二套 UV。

**根因**：顶点布局已 72 字节（位置/法线/切线/UV/颜色/关节/权重等），且 `webgpu` 顶点属性 location 只有 16 个，按 `shader.wgsl` 注释"顶点侧 6 个 + 实例侧 model/色/元数据/三组 morph 权重 9 个 + 切线 1 个"已接近上限，塞 `uv1` 没有空位。

**修复方案**：拆成两级，先做不需要新顶点属性的部分。
- **2a　UV transform（先做）**：`MaterialUniform` 加一个 vec4（offset.xy + rotation + 保留），或复用 `uv_scale.zw` 放 offset，旋转另开一位；GLSL/WGSL 侧设 `uv' = rotate(uv - pivot) * scale + offset`。`SceneMaterialDecl` 增加对应字段（沿用 `sanitized` 夹取规则）、`scene.material.upsert` 与协议 DTO 同步、校验器加越界项。改 uv 时注意**所有贴图一起变换**，否则法线与底色错位（现有注释已强调这点）。
- **2b　第二套 UV（后做）**：先腾 location——把三组 morph 权重（`@location(13..15)`）压成两组或改走 storage buffer，再把 `uv1` 放进腾出的 location；`Vertex` 加字段、顶点 stride 72→80，内置网格给缺省 `uv1 = uv0`，导入层从 glTF `TEXCOORD_1` 读取。最后给 `SceneMaterialDecl` 每个贴图槽加 `uvSet` 选择。

**验收**：`uv_animation` 类截图已存在，可复用；新增"offset/rotation 后法线与底色仍对齐"的对照；`gltf_conformance` 加 `TEXCOORD_1` 与 `KHR_texture_transform` 夹具。

### G3　mipmap 与各向异性过滤

**现状**：`renderer/buffers.rs:209` 的 `upload_texture` 固定 `mip_level_count: 1`；材质采样器（binding 2/8）未设 `max_anisotropy`。

**根因**：wgpu 没有内置 mipmap generator，当初为避免额外 pass 与 GPU 断言不确定性，统一用单 mip + `write_texture` 直传；HDR 探针那条线是例外（`init.rs:722` 自己建了 mip 链）。数据图生成 mip 需要决定降采样域（sRGB 图须在线性空间平均，法线图须归一化后平均），这在无 GPU 断言的测试策略下需要 CPU 侧可验证的实现。

**修复方案**：
1. 在 `upload_texture` 里按 `floor(log2(max(w,h)))+1` 建 mip 链，CPU 做 2×2 box filter：颜色图先 sRGB→线性再平均再编码回去；法线图平均后重新归一化；粗糙度/AO 直接线性平均。
2. `TextureDescriptor::mip_level_count` 改为层数，逐层 `write_texture`。
3. sampler 加 `max_anisotropy: NonZeroU32::new(4/8)`，先探测 adapter feature `FILTER_ANISOTROPIC`，不支持则退回 1。

**验收**：CPU 单测锁"4×2 图的 mip 层数 = 3、每个 mip 尺寸正确、中性法线降采样后仍接近 (0,0,1)"；远景斜视角截图对比闪烁改善。

### G4　动态反射与区域探针

**现状**：`envprobe.rs` 离线预过滤 Radiance `.hdr` 成 mip 链立方体贴图（`Rgba16Float`），整场景一张、静态、只认 `.hdr`；无 SSR、平面反射、探针混合。

**根因**：扩展二十三刻意选"离线预滤波"路线——当时没有产 cubemap 的资产管线，运行时抓场景需要六面 render pass + 每帧 GPU 拷贝 + 卷积，成本远高于解析天空；单探针是 `CameraUniform::env_probe` 只有一个 vec4 的直接结果。

**修复方案**（按收益递增）：
1. **运行时 cubemap 捕获**：每隔 N 帧（或场景 `dirty` 时）做一次六面 render pass 到 `Rgba16Float` cube，复用 `prefilter_specular` 的 CPU 卷积逻辑改为 compute shader；`env_probe` 增加启用/刷新标志。
2. **平面反射**：对水面/镜面单独一个反射相机 + RTT，按平面法线裁剪几何，与主 pass 同一 BRDF。
3. **区域探针**：`CameraUniform` 改为探针数组（位置 + 半径 + cube 索引），片元按世界位置选最近 2~4 个混合；需要 bind group 增加 texture array 与 storage buffer。
4. 输入格式补 EXR / PFM（可选，收益小于前三项）。

**验收**：同一金属球场景对比"静态探针 / 动态捕获"截图，移动物体后金属面反射应随之变化；探针阵列至少两区域，边界处平滑过渡。

### G5　编辑器 GUI

**现状**：`crates/r3e-editor` 只有 `lib.rs` / `server.rs`，是 RPC server；`r3e-editor-host` 实现 `list`/`upsert`；协议 224 个方法已就位，但没有任何 egui / Web 前端。`AI_ROADMAP.md` 把它列为 M4 高优先级。

**根因**：M4 原则是"先做出一个能玩的东西"，协议先行、UI 后置是刻意的取舍；`scene.material.upsert` 是整行声明语义（不是补丁），前端必须能一次提交整行，所以不能直接套通用属性面板。

**修复方案**：
1. 材质面板基于 `scene.material.list` 渲染表格：name / 三旋钮 / 五贴图槽 / uvScale / `users`（反查引用者）。
2. 编辑某行时先把 `list` 返回值整体回显，再允许改字段，提交时原样回传未改字段——避免 `null` 被误解为"清掉贴图"。
3. 补两个 RPC：`scene.material.remove`（命令层已有 `RemoveMaterial`，协议层未暴露）与贴图文件列举/上传（目前只能填相对路径字符串）。
4. 前端技术选型按 `AI_ROADMAP` 的 egui 或 Web 前端，走现有协议，不改宿主语义。

**验收**：面板改 metallic → `scene.validate` 无 issue → 固定相机截图变化 → `undo` 后逐像素还原。

### G6　脚本侧场景材质表 API

**现状**：`r3e-script/src/api/basic.rs:226` 只注册 `set_material` / `set_emissive` / `material_of` / `clear_material` 四个**节点内联** API；没有 `materialRef` 与场景材质表的读写绑定。

**根因**：场景材质表是 M1-S4-A 后加的功能，脚本 API 没同步跟进；RPC 与命令层已完整，缺的只是 Rhai 绑定层。

**修复方案**：在 `basic.rs` 注册 `set_material_ref(name, material_name)` / `material_ref_of(name)` / `upsert_scene_material{...}` / `material_decl(name)` / `remove_scene_material(name)`，全部复用 `Scene` 已有的 `sanitized` 入口与 `CommandKind`，保持与 RPC 同语义。

**验收**：`script/tests` 加往返测试 + 非法值收敛测试 + 与 RPC 写同一材质的等价性测试。

### G7　节点内联材质无贴图槽

**现状**：`SurfaceMaterial` 只有三旋钮；贴图来自资产或场景材质表。

**根因**：设计上刻意分层——"材质只描述表面怎么反光，颜色与贴图归资产层"，这样一份材质能被不同颜色的物件复用，`SurfaceKey` 也只含五个数值。

**修复方案**：**暂不修**。若确实需要单物件临时换图，优先用场景材质表 + `materialRef`（已有完整链路）；把贴图塞进内联材质会破坏 `SurfaceKey` 的简洁性和"覆盖层"语义，收益不抵复杂度。

## 5. 过时笔记澄清（避免误判为缺口）

| 笔记位置 | 原文口径 | 当前实际 | 处理 |
|---|---|---|---|
| `ARCHITECTURE.md` 坑位 33 | "三张贴图没有对应脚本 API 与 RPC，只能由导入的模型自带" | **已过时**：S4-A 的 `scene.material.upsert` 已能配置 albedo / normal / metallicRoughness / occlusion / emissiveMap 五张路径，运行期 `load_scene_material_textures` 会导入 | 脚本侧仍无 API（G6 成立），RPC 侧缺口不成立 |
| `ARCHITECTURE.md` §5.14 | "切线在装配期一次算定，不随形变更新" | **部分过时**：扩展三十七已给 `MorphTarget` 加切线通道（每顶点 9 floats），morph 形变切线已修；蒙皮走关节矩阵近似变换，仍属边界 | 只在蒙皮极端形变场景成立 |
| `shader.wgsl` 头部注释 | "布局与 `MaterialUniform` 逐字段一致（64 字节）" | **已过时**：S4-A 加了 `uv_scale` 第五个 vec4、alphaTest 加了 `alpha` 第六个，实际 96 字节；`pbr.rs` 的测试已锁 96 字节 | 已随 alphaTest 同步更新注释 |

## 6. 排期建议

| 批次 | 内容 | 理由 |
|---|---|---|
| 第一批 | G1 金属度贴图（**已完成**）+ 过时注释修正 + G5 材质面板（含 `scene.material.remove`，待做） | 贴图与 GUI 是美术产能的实际瓶颈；G1 不新增 bind 槽位，已按该低风险路径落地 |
| 第二批 | G3 mipmap / 各向异性 + G6 脚本 API | 纯质量与易用性改进，不触及场景数据 schema |
| 第三批 | G2a UV transform（offset/rotation） | 触及场景 schema、RPC DTO、校验器，需一次完整回归 |
| 第四批 | G4 动态探针 / 区域混合 + G2b 第二套 UV | 成本高、需 GPU 侧验收，按项目需求再启动 |

## 7. 验收口径

- **CPU 可测项**：uniform 布局与偏移、贴图标志位、槽位分类、mip 层数与尺寸、参数收敛、场景材质表哈希与撤销。
- **GPU 截图项**（必须固定相机、固定帧）：
  - G1：合并图驱动的半金属半绝缘对照；
  - G2：UV offset/rotation 后法线与底色对齐；
  - G3：远景斜视角闪烁对比；
  - G4：移动物体后金属面反射变化；
  - G5：面板改值 → 截图变化 → `undo` 逐像素还原。
- **兼容性底线**：不挂对应贴图、uvScale=(1,1)、无探针时，与当前画面**逐像素一致**；`R3E_VISUAL_REGRESSION=1` 基线无需重建。本次方案全部以满足该底线为设计前提。

## 8. 实施归档

| 缺口 | 状态 | 实现要点 | 样例 / 截图 | 测试结果 |
|---|---|---|---|---|
| G1 金属度贴图 | **已完成（2026-12-07）** | `roughness_is_packed` 贯通资产导入与场景材质表；`uv_scale.w` 标志位；WGSL 一次采样 G/B 通道；无新增 bind 槽 | `g1_metallic_roughness.png`、`g1_metallic_packed_scene.json`、`g1_noop.rhai`、`g1_metallic_packed.png`（均在 `assets/quality/stage3/`） | `cargo test --workspace` 全绿；导入置位、uniform 标志位、shader 通道、场景材质推导测试均通过 |
| emissive A 遮罩（通道复用候选） | **已完成（2026-12-07）** | `MaterialData.emissive_alpha_mask` + `PbrMapFlags` 贯通到 `emissive.a` 原保留位；shader 挂贴图时按开关把采样 `.a` 乘进 RGB；场景材质表 / RPC 跟进 `emissiveAlphaMask`；导入层恒 false 零迁移 | `emissive_mask_checker.png`（RGB 暖金 + A 棋盘）、`emissive_alpha_mask_scene.json`（左遮罩开 / 中遮罩关 / 右无图基准）、`emissive_alpha_mask.png`（均在 `assets/quality/stage3/`） | `cargo test --workspace` 全绿；新增 `tests/emissive_alpha_mask.rs` 6 项全过；固定相机截图左镂空中均匀右暗基准 |
| AO 合并（通道复用候选） | **已完成（2026-12-07）** | `MaterialData.ao_is_packed` 由「AO 与 roughness 同图」推导；`PbrMapFlags` 写 `uv_scale.z`；shader 复用粗糙那次采样读 `.r`、跳过 b5；导入层按图身份（glTF image_index / FBX 下标）置位；场景表同路径推导；键无需新字段 | `ao_orm.png`（R=AO 渐变 / G=roughness / B=metallic）、`ao_separate.png`、`ao_packing_scene.json`（左合并 / 中独立 / 右无 AO）、`ao_packing.png`（均在 `assets/quality/stage3/`） | `cargo test --workspace` 全绿；新增 `tests/ao_packing_contract.rs` 6 项全过；像素扫描左/中渐变跨度均 118 且逐点差≤1，右恒定 255 |
| normal A 视差（通道复用候选） | **已完成（2026-12-07）** | `MaterialData.parallax_strength` / `SceneMaterialDecl.parallax_strength` 贯通；强度直接写 `params.w` 原保留位（值本身即开关，0=关闭，不另占位）；TBN 提取为共享 helper；shader 用 normal.a 作高度、切线空间视线偏移 uv，五类贴图采样全改用 `uv_parallax`；场景表 / RPC 跟进 `parallaxStrength`；导入侧恒 0 零迁移 | `parallax_normal_height.png`（RGB 中性法线 + A 棋盘高度）、`parallax_albedo.png`（棋盘底图）、`parallax_scene.json`（左 0.10 / 中关闭 / 右 0.04）、`parallax.png`（均在 `assets/quality/stage3/`） | `cargo test --workspace` 全绿；新增 `tests/parallax_contract.rs` 8 项全过；固定相机截图中立方体棋盘规整贴面、左/右按强度呈现递增的错位波纹 |
| alphaTest（glTF MASK） | **已完成（2026-12-07）** | `MaterialUniform` 首次扩到 96B，第六个 vec4 `alpha.x` 存连续阈值（0=关闭）；glTF 导入层按 `alphaMode=MASK` 取 `alphaCutoff`（缺省 0.5），OPAQUE/BLEND 恒 0；场景表/RPC 跟进 `alphaCutoff`；shader 只在阈值>0 时把底色贴图 A 乘进 alpha 并 `discard`，不改 blend/depth 管线；阈值进 `SceneMaterialKey` | `alpha_test_checker.png`（RGB 恒暖棕 + A 棋盘）、`alpha_test_scene.json`（左开 0.5 / 中关 / 右无图基准）、`alpha_test.png`（均在 `assets/quality/stage3/`） | 双仓库 `cargo test --workspace` 全绿；新增 `tests/alpha_test_contract.rs` 7 项与 `tests/gltf_alpha_test.rs` 3 项全过；固定相机截图左镂空露背景、中均匀暖棕、右灰色基准 |

**G1 前后对比（固定相机 A/B）**：为直观证明 B 通道真正参与金属度，另做改动前对照场景 `g1_metallic_before_scene.json` —— 三个立方体与验收场景完全同参数（同样的 `metallic=1.0 / roughness=0.4`、同样金色、同样相机灯光），唯一差别是左立方体**不挂** `metallicRoughness` 图。因为样例贴图 G 通道恒为 255（粗糙度乘数 = 1），去掉贴图后粗糙度不变，从而把差异严格限定在「B 通道是否驱动金属度」这一件事上。

| 图 | 路径 | 左立方体表现 | 中 / 右立方体 |
|---|---|---|---|
| 改动前 | `g1_metallic_before.png` | 整块均匀暗金属（标量 metallic=1.0），与右立方体一致 | 绝缘体亮 / 全金属暗，作为不变锚点 |
| 改动后 | `g1_metallic_packed.png` | 前表面被竖线分成亮左半（B=0 绝缘体）/ 暗右半（B=1 金属） | 与改动前逐像素一致 |
| 并排对比 | `g1_metallic_before_after.png` | 左右两半并排，仅有左立方体变化 | — |
| 局部放大 | `g1_metallic_left_cube_zoom.png` | 左立方体 2× 放大，分界更清晰 | — |

命令：`target/debug/r3e.exe assets/quality/stage3/g1_metallic_before_scene.json assets/quality/stage3/g1_noop.rhai --window-size 1000x600 --capture-frame assets/quality/stage3/g1_metallic_before.png --capture-after 30`。中、右立方体在两张图中完全一致，证明只有左立方体受 B 通道影响，排除了灯光/相机/曝光等干扰因素。

G1 保持兼容底线：不挂 `metallicRoughness` 图、或独立粗糙度图（`roughness_is_packed=false`）时，`uv_scale.w=0`，shader 仍只走原标量/G 通道路径。G2–G7 尚未实施，继续按 §6 排期推进。

### 通道复用候选：emissive A 遮罩（已完成 2026-12-07）

**目标**：自发光贴图的 A 通道当遮罩用——暗区不发光，做出镂空发光的字形 / 图案 / 边缘衰减，而不新增贴图槽或 bind group。此前 shader 只读 `emissive_map.rgb` 并把 `.a` 丢掉，A 数据其实一直在 RGBA8 里上传着。

**为什么这是最便宜的候选**：载体是 `MaterialUniform::emissive.a`——原本固定 0 的保留位。导入层和绑定层一行都不用改：像素早就上传了（sRGB 纹理的 A 通道线性存储，不受 gamma 扭曲），只需 uniform 一位 + shader 一行 + 上层声明。

**改动落点**：

| 层 | 改动 |
|---|---|
| 统一层 `r3e-core::MaterialData` | 加 `emissive_alpha_mask: bool`，默认 false |
| 场景材质表 `SceneMaterialDecl` | 加同名字段（serde camelCase），`sanitized` / `to_material_data` 贯通 |
| 渲染键 `SceneMaterialKey` | 字段进键：遮罩开/关必须分到两个 bind group |
| 打包层 `PbrMapFlags` | 加 `emissive_alpha_mask`，写 `MaterialUniform::emissive.a`；`from_material` 仅在贴图挂载时认它 |
| shader `shader.wgsl` | 挂贴图（`params2.w > 0.5`）时采样一次，`select(1.0, etex.a, emissive.a > 0.5)` 乘进 RGB；未挂时一次都不采样 |
| 上层 API | `MaterialUpsert` + RPC `emissiveAlphaMask` + editor-host `list` 回包同步 |
| 导入层 | glTF / FBX / AIR 恒 false（资产侧不解析此标志）→ 旧资产逐像素一致 |

**样例与验收**（`assets/quality/stage3/`，固定相机 A/B/C 三立方体同参数）：

| 图 | 文件 | 左 | 中 | 右 |
|---|---|---|---|---|
| 验收截图 | `emissive_alpha_mask.png` | 遮罩开：黄黑棋盘镂空（A=0 格不发光） | 遮罩关：均匀纯黄（旧行为） | 无自发光图：暗白基准 |

贴图 `emissive_mask_checker.png`：RGB 恒为暖金 `(255,200,90)`，A 通道 16×16 棋盘（0 / 255 交替）。唯一变量是材质声明的 `emissiveAlphaMask`：左 `true` / 中 `false` / 右不挂图。截图证实只有左立方体被遮罩，中立方体与改动前逐像素一致，右立方体为对照锚点。

命令：`target/x86_64-pc-windows-gnu/debug/r3e.exe assets/quality/stage3/emissive_alpha_mask_scene.json assets/quality/stage3/g1_noop.rhai --window-size 1000x600 --capture-frame assets/quality/stage3/emissive_alpha_mask.png --capture-after 30`。（注意仓库 `.cargo/config.toml` 设了交叉编译 target，实际二进制在 `target/x86_64-pc-windows-gnu/debug/`，不是 `target/debug/`。）

**测试**：新增 `crates/r3e-render/tests/emissive_alpha_mask.rs` 6 项——缺省标志为 0（零迁移）、标志写进 emissive.a、`from_material` 需贴图挂载、场景材质表贯通、渲染键区分、shader 采样与 naga 解析。`cargo test --workspace` 全绿。

**兼容底线**：不挂自发光贴图（`params2.w=0`）时 shader 完全不采样、贴图 A 被忽略；挂图但未开遮罩（`emissive.a=0`）时乘 1，与旧版逐像素一致。

### 通道复用候选：AO 合并（已完成 2026-12-07）

**目标**：glTF 的 ORM 合并图常把 AO 放在 R、roughness 放 G、metallic 放 B。此前导入层虽按 `image_index` 去重让 `roughness_texture` 与 `occlusion_texture` 指向同一张图，但渲染层仍绑定到 b4/b5 两槽、shader 采样两次。AO 合并让 shader 复用粗糙那次采样读 `.r`，**省掉一次纹理采样**。

**省的是什么（重要）**：bind group 布局固定 9 槽，**不省绑定槽**、不改布局——省的是片元里第二次 `textureSample`。这是纯 GPU 采样数优化，不是内存或绑定优化。

**图身份判定（导入层唯一的语义翻译点）**：

| 来源 | 判定方式 | 落点 |
|---|---|---|
| glTF | `register_texture` 按 `image_index` 去重，同图两槽得同下标 → `r == a && roughness_is_packed` | `gltf_import.rs` for 循环后 |
| FBX | `pick_pbr_textures` 按槽名分类后两下标相等 → `r == a && roughness_is_packed` | `lib.rs::pick_pbr_textures` |
| AIR | 无 ORM 合并语义，恒 `false` | `air_import.rs` |
| 场景材质表 | `metallicRoughness` 与 `occlusion` 声明**同路径** → `ids[2] == ids[3]` | `scene_material.rs::to_material_data` |

`SceneMaterialKey` **无需新增字段**：AO 合并是路径相等的纯函数，键里已有的 `textures[2]` / `textures[3]` 让「合并」与「独立」天然是不同键，`to_material_data` 按同一口径推导即可。

**改动落点**：`MaterialInfo` / `MaterialData` 加 `ao_is_packed`；`PbrMapFlags` 加 `ao_packed` 写 `uv_scale.z`（原保留位，与 metallic 的 `uv_scale.w` 相邻）；shader 在 packed 采样块里同时读 `.r` 给 ao，`params2.z > 0.5 && !ao_is_packed` 时才采样 b5。

**样例与验收**（`assets/quality/stage3/`，固定相机三立方体同色同参数，仅材质声明不同）：

- 贴图 `ao_orm.png`：R = AO 水平渐变（左 0.15 → 右 1.0）、G = roughness 恒 220、B = metallic 恒 0；`ao_separate.png`：只有 R 通道同款渐变。
- 左 = `metallicRoughness` 与 `occlusion` 同为 `ao_orm.png`（合并）；中 = `metallicRoughness=ao_orm.png` + `occlusion=ao_separate.png`（独立）；右 = 只挂 `ao_orm.png` 不声明 occlusion（无 AO 基准）。

沿正面水平中线的像素扫描（R 通道 0-255）：

| 立方体 | X 扫描值 | 跨度 |
|---|---|---|
| 左（合并，读 ORM.R） | 137 → 255 渐变 | 118 |
| 中（独立 AO 图） | 137 → 255 渐变 | 118 |
| 右（无 AO） | 255 恒定 | 0 |

左与中逐点最大差 ≤1，证明从合并图 R 通道读到的 AO 与独立 AO 图**逐像素等价**；右恒定满亮作为对照锚点。命令：`target/x86_64-pc-windows-gnu/debug/r3e.exe assets/quality/stage3/ao_packing_scene.json assets/quality/stage3/g1_noop.rhai --window-size 1000x600 --capture-frame assets/quality/stage3/ao_packing.png --capture-after 30`。

**测试**：新增 `crates/r3e-render/tests/ao_packing_contract.rs` 6 项——缺省标志为 0、写进 uv_scale.z、需两图都挂、场景表同路径推导、渲染键靠 textures 区分、shader 复用采样与 naga 解析。`cargo test --workspace` 全绿。

**兼容底线**：独立 AO 图（`uv_scale.z=0`）仍采样 b5，与旧版逐像素一致；合并图省掉 b5 采样但读到相同的 R 值。

### 通道复用候选：normal A 视差（已完成 2026-12-07）

**目标**：normal 贴图（RGBA8 线性数据）的 A 通道通常闲置。用它存高度、按视角偏移采样 uv，给平面几何增加"浮雕/凹凸"的视差立体感——无需位移顶点、无需额外贴图与绑定槽。这是本轮通道复用候选的最后一项。

**载体选择**：`MaterialUniform::params.w`（G1/AO/emissive 之后唯一剩余的保留位）。与前面三项用"0/1 标志位"不同，视差需要连续的**强度值**，所以直接把强度写进 `params.w`——**值本身即开关**：`0` = 关闭，`>0` = 强度。这样一个 float 同时承担开关与强度，不额外占用任何位，缺省 0 天然零迁移。

**全链路落点**：

| 层 | 改动 |
|---|---|
| 统一层 | `MaterialData` / `SceneMaterialDecl` 加 `parallax_strength: f32`，缺省 0；新增 `PARALLAX_STRENGTH_MAX = 0.25` 与 `sanitize_parallax_strength`（负值/NaN→0，超上限夹紧） |
| 打包层 | `build_full` 增第 8 参数 `parallax_strength`，第二道收敛后写入 `params.w`；绑定层只在挂了 normal 贴图时传值，否则传 0 |
| 渲染键 | `SceneMaterialKey` 加 `parallax_bits: u32`（按位存保 `Eq+Hash`）；强度不同的材质分成不同 bind group |
| shader | 提取 `tangent_basis` helper（法线贴图与视差共用，逐字等价替换原内联 TBN）；fs_main 开头按 `params.w > 0 && 挂法线图` 条件，用 `t_normal_map.a` 作高度、`dot(tbn列, v)` 得切线空间视线，`uv_parallax = uv_tiled - view.xy/max(|view.z|,0.5) × (h-0.5)×强度`；**五类贴图采样全部改用 `uv_parallax`**（视差高度自身仍读原始 `uv_tiled`，避免递归） |
| 上层 API | `scene.material.upsert` / editor-host 三处加 `parallaxStrength`；`scene.schema.json` 重生成（+6 行） |
| 导入层 | glTF / FBX / AIR 资产侧恒 0（视差只在场景材质表声明），旧资产逐像素一致 |

**一个数学细节**：高度中心化到 `[-0.5, 0.5]`（`(h-0.5)`），让 A=0.5 的中性面不位移、凸起向外凹陷向内；切线空间视线 z 取 `max(|z|, 0.5)` 防止掠射时偏移爆炸。副切线手性沿用 `in.tangent_handedness`，与法线贴图同一套 TBN——若两者手性不一致会出现"凹陷当凸起"的镜像错误。

**验收样例**：`parallax_normal_height.png`（RGB=中性法线 128/128/255 不改方向，A=8×8 棋盘高度 255/0）、`parallax_albedo.png`（同相位棋盘底图，便于观察 UV 位移）、`parallax_scene.json`（三立方体：左强度 0.10 / 中关闭 0 / 右强度 0.04，斜视角相机）。固定相机截图 `parallax.png`：中立方体棋盘规整贴面（零迁移基准），右轻微错位波纹，左明显的立体错位——强度分级清晰。命令：`target/x86_64-pc-windows-gnu/debug/r3e.exe assets/quality/stage3/parallax_scene.json assets/quality/stage3/g1_noop.rhai --window-size 1000x600 --capture-frame assets/quality/stage3/parallax.png --capture-after 30`。

**测试**：新增 `crates/r3e-render/tests/parallax_contract.rs` 8 项——缺省为 0、写入 params.w、两道收敛、场景表往返、键区分强度、shader naga 解析 + 五类采样全用 uv_parallax、视差 opt-in 锚点。同步更新 `pbr_maps_contract.rs` 的 TBN/采样锚点（helper 提取与 uv 改名）。双仓库 `cargo test --workspace` 全绿。

**兼容底线**：强度 0（缺省）时 `uv_parallax ≡ uv_tiled`，shader 一次都不做视差采样；TBN helper 与原内联逻辑逐字等价。下一项 **alphaTest 已完成**（见下节）；真正的剩余难点是 **alphaBlend**，它需要 blend/depth 管线变体与透明排序，不只是 uniform 位。

### 通道复用候选：alphaTest / glTF alphaMode=MASK（已完成 2026-12-07）

**目标**：支持 glTF 常见的镂空材质（树叶、栅栏、字形），按 `alphaCutoff` 丢弃透明片元。此前底色贴图 A 被完全丢弃，输出 alpha 只来自顶点色 × 染色因子。

**载体选择**：阈值是连续值，不能复用 0/1 标志位；按容量调查结论把 `MaterialUniform` 从 80B 扩到 **96B**，第六个 vec4 `alpha.x` 存阈值，`y/z/w` 保留。**值本身即开关**：0=关闭（缺省），>0=裁剪，上限 1。bind group 仍是 9 槽，不改管线布局；MASK 与 OPAQUE 共用同一套 blend/depth 状态，只在片元里 `discard`。

**改动落点**：

| 层 | 改动 |
|---|---|
| 统一层 | `MaterialData` / `SceneMaterialDecl` 加 `alpha_cutoff: f32` 与 `ALPHA_CUTOFF_MAX=1`；`sanitized()` / `build_full()` 两道收敛（NaN/负值→0，超上限→1） |
| 导入层 | `MaterialInfo` 加同名字段；glTF 按 `alphaMode=MASK` 取 `alphaCutoff`（未给时按规范缺省 0.5），OPAQUE/BLEND 恒 0；FBX / AIR 恒 0 零迁移 |
| 打包层 | `MaterialUniform::alpha.x` 写阈值，offset 80、总长 96；`SceneMaterialKey` 加 `alpha_cutoff_bits`，不同阈值分不同 bind group |
| shader | 阈值>0 且挂底色图时 `surface_alpha = 顶点色.a × 染色.a × 贴图.a`；`surface_alpha < 阈值` 即 `discard`；关闭时贴图 A 不参与、输出 alpha 公式不变 |
| 上层 API | `scene.material.upsert` / editor-host 三处加 `alphaCutoff`；`scene.schema.json` 重生成 |
| 场景往返 | `material_roundtrip.rs` 用例加入 `alpha_cutoff: 0.5` 并断言随 JSON 往返 |

**为什么不需要新管线**：alphaTest 只改变片元存活性，仍是完全不透明绘制，深度写入与混合状态都不变；只有 alphaBlend 才需要 blend 状态、深度写关闭与透明排序，那是下一项独立能力。

**样例与验收**（`assets/quality/stage3/`，固定相机三立方体）：

- 贴图 `alpha_test_checker.png`：RGB 恒暖棕 `(210,180,120)`，A 通道 4px 棋盘（0 / 255 交替）——RGB 不变保证“中立方体关闭裁剪后呈均匀色”，唯一变化来自 A 的参与与否。
- 左 = `alphaCutoff: 0.5`（开启），中 = 同贴图但不声明 `alphaCutoff`，右 = 不挂贴图基准。
- 截图 `alpha_test.png`：左立方体按棋盘镂空露出背景，中立方体均匀暖棕（旧行为），右立方体灰色基准。

命令：`target/x86_64-pc-windows-gnu/debug/r3e.exe assets/quality/stage3/alpha_test_scene.json assets/quality/stage3/g1_noop.rhai --window-size 1000x600 --capture-frame assets/quality/stage3/alpha_test.png --capture-after 30`。

**测试**：新增 `tests/alpha_test_contract.rs` 7 项——缺省为 0、阈值写 offset 80/总长 96、两道收敛、场景表贯通、键区分阈值、shader naga 解析 + discard/输出锚点；新增 r3e-asset `tests/gltf_alpha_test.rs` 3 项——MASK 取 0.25、MASK 缺省 0.5、OPAQUE/BLEND 恒 0。同步更新 `pbr_maps_contract.rs` 的 96B 断言。双仓库 `cargo test --workspace` 全绿。

**兼容底线**：阈值 0（缺省）时 shader 不读底色贴图 A，输出 alpha 仍为 `顶点色.a × 染色.a`，所有既有截图逐像素不变。

### 关联调查：契约容量与扩展必要性（2026-12-07）

`PBR材质契约容量与扩展必要性调查.md` 对“保留位耗尽后是否扩 uniform / 加 bind group 槽”做了专项评估：核心 glTF 2.0 PBR 仍被现有契约完整覆盖；原 80B/20 分量占满后 `roughness.A`、`occlusion.G/B/A` 等贴图通道仍有余量；alphaTest 作为首个需要连续阈值的扩展，已按评估结论把 uniform 扩到 96B，bind group 仍保持 9 槽。导入层的 `emissiveTexture` 仍是独立缺口；新增 bind group 槽仅在新资源类型或区域 IBL 时才必要。
