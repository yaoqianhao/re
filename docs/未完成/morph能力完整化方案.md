# morph（形变目标）能力完整化方案

> 日期：2026-12-22　｜　性质：**方案（P0 / P1 已实施，P2~P5 未实施）**
> 修订：2026-12-22 第二轮审查 —— 新增 §4.6 计数出口约定、§6.5 判据缺口与建议用例、§7 外部验证资源调研；勘误 §2.1（`SimpleMorph` 有 weights 动画）与 §3 G-05（0 目标返回空集而非 `None`）
> 修订：2026-12-22 第三轮 —— **P0 落地**，实施数字与偏差见 §11（含 3 处方案前提与代码不符的勘误）
> 修订：2026-12-22 第四轮 —— **P1 落地**（core 数据模型 + P1 夹具 + G-11 及其连带），见 §12
> 修订：2026-12-23 第五轮 —— 新增 **§15「P3~P5 推荐方案与验收设计」**（判据优先：逐项改动面 / 风险 / 像素影响、分批顺序、无 GPU 与无官方资产下的验收路径、容量与 `state_hash` 量化口径）
> 取证环境：`HEAD = fef9d38b`（2026-12-22），工作树除 `.trae/` 等未跟踪文件外干净
> 门禁基线：`xtask/tests_baseline.json` total = **2644**，`capabilities.json` commands = 443 / rpc = 92 / invariants = 48，`size_debt` 上限 800 行
> 关联文档：`docs/未完成/glTF剩余未接入项.md`（C-7 / C-10）、`docs/已完成/glTF接入能力清单_归档_20261214.md`（§A-10、§3.2 morph 行）、`docs/ARCHITECTURE.md` §4.20 / §4.21 / §5.28、`docs/未完成/R1全资产截图抓取方案.md`
> 目标：把 morph 从「够用的最小闭环」补成「能容纳所有 morph 相关功能」的完整能力面，并把判据固化成可回归的数字。

---

## 0. 一句话

当前 morph 的**数据面**（形状增量、默认权重、多 primitive 合并、每实例槽位、GPU 表）已经是可用状态，真正断的是**动画面**（导入写死 `target=2`、STEP 被硬编码成线性、CUBICSPLINE 无表示、pointer→weights 未接）和**控制面**（多个 weights 片段同时播放、实例化网格只驱动一个实例、容量超限静默降级）；本方案按「数据模型 → 导入 → 运行时 → GPU 容量 → 对拍」五段补齐，每段带可断言的验收数字。

---

## 1. 需求清单与规范依据

规范口径：glTF 2.0 §3.7.2.2（Morph Targets）、§3.11（Animation / `weights` 通道与插值）、§3.6.2.3（sparse accessor）、`KHR_mesh_quantization`、`KHR_animation_pointer`（`/meshes/{m}/weights/{t}`、`/nodes/{n}/weights/{t}`）、`EXT_mesh_gpu_instancing`、`KHR_materials_variants`。

| ID | 需求 | 规范依据 | 验收口径（可断言） |
|---|---|---|---|
| M-01 | `mesh.weights` 作为默认权重；`node.weights` 覆盖之（同一 mesh 多节点可不同） | §3.7.2.2「node.weights overrides mesh.weights」 | 导入后 `MorphInstance` 初值 == `node.weights ?? mesh.weights`；长度不足补 0、超出按形状数截断 |
| M-02 | 任意目标数：0 / 1 / 2 / 8 / >32 | §3.7.2.2 未限上限；同 mesh 所有 primitive 的 `targets` 数量与顺序 MUST 一致 | 0 目标不建形状集；1..N 全量导入；超引擎上限时**按形状截断并计数**，不得整网格丢弃 |
| M-03 | 多 primitive 各自的 morph 集合按 target 下标合并 | §3.7.2.2（顺序一致） | 每个 primitive 只填自己的顶点区间；某 primitive 缺某 target / 缺某通道按 0 补齐；数量不一致必须告警并计数 |
| M-04 | 动画 `weights` 的 LINEAR / STEP / CUBICSPLINE | §3.11（sampler.interpolation） | 三种插值采样值与解析解逐点相等；CUBICSPLINE 的 in/out 切线参与求值 |
| M-05 | 动画输出语义：输出 accessor 是 SCALAR，长度 = 关键帧数 × 目标数，按关键帧排列 | §3.11 | 按 target 拆出的每轨采样值与扁平数组逐项对齐；长度不匹配只丢**该通道**并告警 |
| M-06 | morph 的 POSITION / NORMAL / TANGENT，含「只给部分 target 某通道」 | §3.7.2.2（target 可只含部分属性；TANGENT 为 VEC3） | 缺 NORMAL/TANGENT 的 target 对该通道贡献 0；不得因某 target 有法线就为其它 target 造非零法线 |
| M-07 | sparse accessor、量化、meshopt、Draco 与 morph 的交互 | §3.6.2.3、`KHR_mesh_quantization`、`EXT/KHR_meshopt_compression`、`KHR_draco_mesh_compression` | 四类路径下形状增量与纯 f32 路径逐值相等（容差 0）；不可用路径必须显式 `Err`/告警，不得静默空数据 |
| M-08 | `KHR_animation_pointer` 指向 weights | 扩展「Animatable node/mesh weights」 | `/nodes/{n}/weights/{t}`、`/meshes/{m}/weights/{t}` 均产出可用权重轨，且与 TRS 片段同名同步 |
| M-09 | morph 与蒙皮：先 morph 后蒙皮；AABB 与取景 | §3.7.2.2 实现注记 + 官方 viewer 口径 | 顶点路径顺序固定；AABB = 静止盒 ⊕ 蒙皮余量 ⊕ 逐形状位移；取景盒必须含默认权重形变后的范围 |
| M-10 | 运行时容量：每实例目标数 / 权重缓冲 / uniform 与顶点属性预算 / 超限降级 | 引擎自定（WebGPU 限制） | 每个上限都有常量、有读数字段、有降级路径、有日志与计数；不得静默 |
| M-11 | 与变体、`EXT_mesh_gpu_instancing`、GPU 实例化的交叉 | `KHR_materials_variants`、`EXT_mesh_gpu_instancing` | 变体切换不改形变；实例化网格的**每个**实例都能被 morph 动画驱动 |
| M-12 | 验证：单测 + 官方样例对拍 + GIF 帧差判据 | 仓库惯例（R1 / `morph_deform` / `morph_shader_parity`） | 四个样例的对拍数字入库；GIF「12 帧里至少 8 帧互不相同」成为硬判据 |

---

## 2. 现状核查（实测，非估计）

### 2.1 四个官方 morph 样例的真实结构

`E:\re\glTF-Sample-Assets\Models\` 下逐 JSON 解析所得（`glTF/<name>.gltf`）：

| 资产 | mesh 数 / primitive 数 | 每个 primitive 的 targets | `mesh.weights` | `node.weights` | 动画 |
|---|---|---|---|---|---|
| `MorphStressTest` | 1 / **2** | **8 / 8** | `[0,0,0,0,0,0,0,0]` | 无 | 3 条：`Individuals` 281 键、`TheWave` 59 键、`Pulse` 191 键（各 1 条 `weights` 通道） |
| `MorphPrimitivesTest` | 1 / **2** | 1 / 1 | `[0.5]` | 无 | 无 |
| `AnimatedMorphCube` | 1 / 1 | 2 | `[0.0,0.0]` | 无 | 1 条：`Square`（LINEAR，127 键 × 2 目标） |
| `SimpleMorph` | 1 / 1 | 2 | `[0.5,0.5]` | 无 | 1 条：`weights`（**LINEAR，5 键 × 2 目标，输出 accessor 计数 10**）—— 旧版本写「无」，已勘误 |

逐资产补充事实（本轮实测，均是判据要用到的字段）：

* **morph 通道**：`AnimatedMorphCube` 的每个 target 同时含 `POSITION` / `NORMAL` / `TANGENT`（2 目标 × 3 通道，是本机 4 个样例里唯一能验 TANGENT 增量的；本机没有的 `AnimatedMorphSphere` 也带 TANGENT，见 §7.3）；`MorphStressTest` 每 target 含 `POSITION` + `NORMAL`（18 个顶点属性，官方 README 明确说「可能超限」）；`MorphPrimitivesTest` 与 `SimpleMorph` 只有 `POSITION`。
* **变体**：`AnimatedMorphCube` 有 `glTF-Quantized`（`extensionsUsed = KHR_mesh_quantization`；基形 POSITION 是 `5123`（ushort）、target POSITION 是 `5122`（short），bin 仅 1,700 B）；`MorphPrimitivesTest` 有 `glTF-Draco`（targets 指向普通 bufferView，`KHR_draco_mesh_compression` 只压 `POSITION/NORMAL/TEXCOORD_0`，即 Draco 不压 morph 增量）；`SimpleMorph` 有 `glTF-Embedded`。
* **规模**：`MorphStressTest` 顶点 24 / **1504**；`MorphPrimitivesTest` 21 / 9；`AnimatedMorphCube` 24；`SimpleMorph` 9。

`MorphStressTest` 顶点规模：primitive 0 = 24 顶点、primitive 1 = **1504** 顶点，合计 1528。动画输出 accessor 计数分别是 2248 / 472 / 1528 = 关键帧数 × 8，与规范「关键帧 × 目标数」一致。

官方截图（用于对拍）：

| 文件 | 尺寸 | 帧数 | 帧延迟 |
|---|---|---|---|
| `MorphStressTest/screenshot/Anim_Individuals.gif` | 320×180 | 66 | 140 ms |
| `MorphStressTest/screenshot/Anim_TheWave.gif` | 320×180 | 14 | 140 ms |
| `MorphStressTest/screenshot/Anim_Pulse.gif` | 320×180 | 45 | 140 ms |
| `AnimatedMorphCube/screenshot/screenshot.gif` | 324×342 | 82 | 50 ms |

> 这三条官方 GIF 是「每个片段一条」——直接证明参考实现是**按片段选择播放**，不是三条同时叠。本仓当前行为恰好相反（见 G-09）。

### 2.2 关键结论

1. **形状数据面是好的**：`MorphStressTest` 的 8 个形状全量导入（`gltf_morph::assemble` 按实际数量组装），运行时 `MorphInstance.target_count = 8`，GPU 表容量也够（1528 × 8 × 9 = 110,016 floats，占 `MAX_MORPH_TABLE_FLOATS = 262,144` 的 42%）。
2. **动画面断在写死的 2**：`gltf_anim.rs:470` 用 `flat.len() != times.len() * 2` 判定，`gltf_anim.rs:480` 把 `target_count` 写成 `2`。8 目标资产的三条通道全部被跳过（`log::warn!` 只在导入期打一次，R1 抓图看不出），于是 mesh 默认权重全 0 → 12 帧逐帧差 0.00。反过来看，`SimpleMorph`（5 键 × 2 目标）与 `AnimatedMorphCube`（127 键 × 2 目标）恰好穿过写死的 2，所以这两个资产「动画正常、GIF 能对拍」**不能**证明任意目标数成立——只有 8 目标的 `MorphStressTest` 能把 G-01 判红。
3. **STEP 也没真的接**：`gltf_anim.rs:489` 硬编码 `step: false`，从未读 `channel.sampler().interpolation()`。
4. **多片段同时播放**：`asset_scene.rs:663-688` 为**每个** `MorphClip` 各建一个 `MorphAnimInstance`，且 `play_anim` / `stop_anim` 只作用于节点动画实例（`scene/anim.rs:490-508`），morph 实例没有任何选择/暂停入口。修好 G-01 后，`MorphStressTest` 会变成「三条片段同时写同一组权重、后写者胜」，画面不可对拍。
5. **实例化网格只驱动一个实例**：`asset_scene.rs:108-145` 每个实例都 `mesh_nodes.push(node_id)`，但 `mesh_nodes` 同时被当作「mesh 下标 → 节点」表使用（`bind_asset_skins` 与 `asset_scene.rs:663-688`）；`EXT_mesh_gpu_instancing` 的资产一旦出现在多 mesh 资产里，morph 动画会写到错误节点，其余实例完全不动。

---

## 3. 现状差距表（逐条：已支持 / 部分 / 未支持 + 代码位置）

| # | 能力 | 状态 | 代码位置与事实 |
|---|---|---|---|
| G-01 | `weights` 动画的任意目标数 | **未支持** | `gltf_anim.rs:470`（长度按 `×2` 校验）、`gltf_anim.rs:480-491`（`target_count = 2usize` 写死，循环只拆 2 条轨） |
| G-02 | `weights` 的 STEP 插值 | **未支持** | `gltf_anim.rs:489` `step: false`；未读 `sampler().interpolation()` |
| G-03 | `weights` 的 CUBICSPLINE 插值 | **未支持** | `core/anim.rs:162-197` `MorphTrack` 只有 `step: bool`，无切线字段；导入侧连插值枚举都没读；cubic 输出是 3× 长度，会被 G-01 的长度校验顺带挡掉 |
| G-04 | `mesh.weights` / `node.weights` 优先级与默认值 | **已支持** | `gltf_import.rs:304` `node.weights().or_else(|| mesh.weights())`；`gltf_import.rs:732-749` 补 0 / 截断；`core/morph.rs:686-693` `with_weights`；`asset_scene.rs:309-339` 绑定初值 |
| G-05 | 0 目标 / 1..32 目标 / 多 primitive 合并 | **已支持**（含告警） | `gltf_morph.rs:28-85` 按 target 下标合并、缺通道补 0；`gltf_import.rs:719-730`。**判据勘误**：0 目标时 `assemble` 返回的是 **`Some(MorphSet)` 且 `MorphSet` 为空集**，不是 `None`——`gltf_morph.rs:33-36` 的 `.max()?` 仅在 `prim_morphs` 为空（该网格连 primitive 都没有）时给 `None`；有 primitive 但 `targets` 全缺时 `target_count == 0`，仍组装出空集。所以断言必须写 `MorphSet::is_empty()`（`core/morph.rs:458`），写 `is_none()` 会恒真，把「无形状」与「无网格」混为一谈 |
| G-06 | >32 目标的处理 | **部分** | 导入侧 `gltf_morph.rs:37-42` 只取前 32 并 warn；渲染侧 `mesh_cache.rs:490` 再截一次；**没有**「按形状部分保留」的路径，也**没有**读数字段 |
| G-07 | 同 mesh 各 primitive 目标数一致性校验 | **未支持** | `gltf_morph.rs:33-36` 取 `max` 后补 0，规范要求「数量与顺序 MUST 一致」，不一致时当前静默补齐 |
| G-08 | morph 的 POSITION / NORMAL / TANGENT，部分 target 缺通道 | **已支持** | `gltf_primitive.rs:274-333`；`gltf_import.rs:626-649`；`gltf_morph.rs:44-83`（`has_normals` / `has_tangents` 逐 target 判定，缺的保持 0）；`air.rs:406-424` 换轴时增量只走线性部分 |
| G-09 | 多个 weights 片段的**选择**（同一时刻只播一条） | **未支持** | `asset_scene.rs:663-688` 全部登记为独立实例；`scene/anim.rs:198-218` 全部 `advance` 并写回；`set_anim_clip` / `play_anim` / `stop_anim` 不触及 `morph_anims` |
| G-10 | 动画写入的确定性 / 复杂度 | **部分** | `scene/anim.rs:210-217` 每条写入都线性扫 `self.morphs`，多条片段同时写时「谁最后写谁生效」；`set_weight` 越界静默 `false`（`core/morph.rs:907-913`），无计数 |
| G-11 | morph × 蒙皮（顺序、AABB、取景） | **部分** | 顺序正确：`shader.wgsl:596-623` 先 morph 再 skin；AABB：`instancing.rs:377-406` 蒙皮余量 + 逐形状位移外扩；**取景未含形变**：`r1_capture.rs:364` 的 `aabb` 来自 dump 的静止几何，`SimpleMorph`（默认权重 0.5）的取景盒不含抬起后的顶点 |
| G-12 | `KHR_animation_pointer` → weights | **未支持** | pointer 已接四类：颜色（`gltf_color_anim`）、UV（`gltf_uv_anim.rs:87` `pointer_from_extras`）、可见性（`gltf_visibility_anim.rs:84`）、相机（C-8）；weights 指针仍在 `gltf_anim.rs:327-329` 落进「不支持，跳过」 |
| G-13 | sparse accessor × morph | **部分** | f32 常规路径经 `gltf` crate 1.4 reader 可读（C-10 已实测 `SimpleSparseAccessor`）；**自写 raw 路径不读 sparse**：`gltf_quantization.rs:172-226` 只按 `accessor.view()` 迭代，sparse-only accessor 直接返回空；`gltf_f64.rs:169-171` 显式 warn 后按空处理 |
| G-14 | 量化 × morph | **部分** | `gltf_quantization.rs:149-154` + `read_components` 支持整数增量（仅 `normalized` 才归一）；`gltf_primitive.rs:306-310` **只看 POSITION 的类型**决定是否走量化分支 → POSITION 是 F32 而 NORMAL/TANGENT 是量化时，落回 `gltf` crate reader，可能断言失败或读错 |
| G-15 | meshopt / Draco × morph | **部分 / 未验证** | meshopt：`gltf_import.rs:159-199` 先把 bufferView 展开成虚拟缓冲，morph accessor 自然走同一条路，但**无任何 morph × meshopt 测试**；Draco：`gltf_primitive::decode_primitive` 解基础属性，morph targets 按扩展定义不经 Draco 压缩，`gltf_import.rs:634-640` 仍走 accessor → 代码路径成立但**无测试** |
| G-16 | 运行时容量与降级 | **部分** | 每实例 32 槽（`core/morph.rs:52`）、实例表 4096（`render/mesh.rs:31`）、形变表 262,144 floats（`mesh_cache.rs:136`）；表满 → **整网格**按无形变处理（`mesh_cache.rs:495-502`，warn）；实例表满 → `morph_count = 0` 且**无日志无计数**（`instancing.rs:590-599`） |
| G-17 | 变体 × morph | **已支持（无冲突）** | 变体只换 primitive 的材质（`gltf_import.rs:281-282`、`699-704`），几何与形状不动；每实例变体仍未支持（C-9），与 morph 无交叉 |
| G-18 | `EXT_mesh_gpu_instancing` × morph | **未支持** | `asset_mesh_nodes.rs:42-79` 每实例生成一个节点；`asset_scene.rs:250-287` 的 morph 绑定按 `MeshRef` 覆盖**所有**节点（这点是对的）；但动画绑定用的 `mesh_nodes`（`asset_scene.rs:663-688`）在实例化时被 push 成「每个实例一条」，`mesh_nodes[mesh]` 只指向第一个实例 → 其余实例不参与动画 |
| G-19 | 诊断与统计 | **部分** | `stats.rs:199-223` 有 7 个 morph 计数（`morph_floats` / `morph_instances` / `morph_masked` 等）；**没有**「被丢弃的通道 / 被截断的形状 / 表满 / 实例表满」四类计数 |
| G-20 | 测试覆盖 | **薄弱** | `crates/r3e-asset/tests/gltf_morph_import.rs` 只测 2 形状静态导入；`morph_shader_parity.rs` 测常量与 binding；`morph_deform.rs` 测像素差异；**weights 动画导入 0 条测试**（全仓 grep `morph_animations` 只命中 AIR 转换） |

> 补充的文档漂移（顺手记下，不在本方案改实现）：`render/mesh.rs:95-98` 注释仍写「实例记录 160 字节」，实际 `InstanceRaw` 已是 96 字节（`instance_upload_contract.rs` 有 `size_of` 断言）；`shader.wgsl:345` 注释写「一致（12）」但常量是 32；`docs/README.md` 与根 `README.md` 的 morph 描述仍是 12 权重版本。

---

## 4. 设计

### 4.1 数据模型（core）

**问题**：`MorphTrack` 是「每 (mesh, target) 一条轨」，`times` 被复制 N 份（`MorphStressTest` 是 8 份），插值只有 `step: bool`，没有切线表；采样语义绑死在线性上。

**目标模型**（按网格聚合，时间轴共享）：

```rust
pub enum MorphInterp { Linear, Step, Cubic }

pub struct MorphChannel {
    pub node: u32,              // 资产内被驱动节点下标（glTF channel.target.node，权威口径）
    pub mesh: u32,              // 解析出的 mesh 下标（校验 + 表登记用）
    pub times: Vec<f32>,
    pub values: Vec<Vec<f32>>,  // [target][key]
    pub in_tangents: Vec<Vec<f32>>,   // 仅 Cubic，[target][key]
    pub out_tangents: Vec<Vec<f32>>,  // 仅 Cubic，[target][key]
    pub interp: MorphInterp,
}

pub struct MorphClip { pub name: String, pub duration: f32, pub channels: Vec<MorphChannel> }
```

> **为什么权威口径是 node 而不是 mesh**：glTF 的 `path="weights"` 通道挂在**节点**上（`channel.target.node`），`node.weights` 可以逐节点不同；本仓现在的 `MorphTrack.mesh` + 「mesh 下标 → 第一个节点」把这两件事合并了，正是 G-18 的根因。新模型保留 `node` 作为驱动目标、`mesh` 只做形状数校验，`EXT_mesh_gpu_instancing` 下的同一节点派生出的多个场景节点一起跟随。

要点：

* **采样**：Linear / Step 沿用 `MorphTrack::sample` 的口径（端点钳制、`span.max(1e-6)`）；Cubic 用 §3.11 的 Hermite：
  `p(t) = h00·v0 + h10·Δt·m0 + h01·v1 + h11·Δt·m1`，其中 `m0 = out_tangent[i]`、`m1 = in_tangent[i+1]`、`h00 = 2t³-3t²+1` 等。**不要**沿用节点 TRS 的「加密成线性关键帧」做法（`gltf_anim.rs:338-349`）：权重是标量、逐段 Hermite 更便宜也更准，且不会把关键帧数量放大 2~4 倍。
* **兼容面**：保留 `MorphClip::sample_all(time) -> Vec<(u32, u32, f32)>` 为薄包装（遍历 channel × target），`scene/anim.rs:198-218` 的写回逻辑与 AIR 转换只需改构造处，调用点不变。
* **`MorphTrack` 的处置**：删除该类型（`r3e-core/src/lib.rs:83` 的导出同步去掉），改到的位置只有 `gltf_anim.rs`、`air_import.rs:685-704`、`core/anim.rs` 自身与少数测试。**不做**保留别名——两套表示会让「插值语义」再次分叉。
* **内存**：`MorphStressTest` 三条片段的关键帧数分别是 281 / 59 / 191（合计 531），聚合后 `times` 从 8 份降为 1 份，8 目标下时间轴开销降到原来的 1/8。
* **不变量**：`values.len() == in_tangents.len() == out_tangents.len()`（Cubic 时），且每个内层长度 == `times.len()`；`Cubic` 缺切线视为非法（导入期拒绝，不做静默降级）。

### 4.2 导入（asset）

1. **目标数来源改为网格事实**
   `import_morph_animations` 增参 `mesh_target_counts: &[usize]`（导入网格时顺手收集），不再出现字面量 `2`。校验：
   * 期望长度 = `times.len() × targets × (cubic ? 3 : 1)`；
   * 不等 → **只丢这一条通道**，warn 带 `animation / node / 期望 / 实际` 四个字段，并计入 `morph_channels_skipped`；
   * `targets == 0`（节点网格没有形状）→ debug 后跳过，不告警。
2. **插值**
   读 `channel.sampler().interpolation()` 映射到 `MorphInterp`；Cubic 时按 glTF 布局 `[in, value, out]` 每 3 个取一组（`stride = 3`），分别填 `values / in_tangents / out_tangents`。
3. **输出通道类型覆盖**
   现有 `MorphTargetWeights::{F32,I8,U8,I16,U16}` 的除法口径保留（`gltf_anim.rs:463-469`），但按 `accessor.normalized()` 决定是否归一，与 `gltf_quantization` 的口径对齐（当前是无条件除满量程）。
4. **多 primitive 一致性**
   在 `gltf_morph::assemble` 前加一次校验：各 primitive `positions.len()` 若不同 → warn 一次（带 mesh 名与逐 primitive 数量），并用「最大数 + 0 补齐」保持旧行为；同时记 `morph_targets_padded`。
5. **`KHR_animation_pointer` → weights**
   新增 `gltf_morph_pointer.rs`（与 `gltf_uv_anim` / `gltf_visibility_anim` 同构，复用 `pointer_from_extras`）：
   * `/nodes/{n}/weights/{t}`：`channel.node = n`，`channel.mesh = node.mesh()`，只驱动该节点（及其实例化派生节点）；
   * `/meshes/{m}/weights/{t}`：为**每个**引用 `m` 的节点各产出一条 `channel`（`node` 逐条不同），语义与 `path="weights"` 完全一致；
   * 输出 SCALAR；与同动画的 TRS 通道**同名同片段**，保证 `set_anim_clip` 一次切全；
   * 优先级：同一 (mesh,target) 同时出现 `path="weights"` 与 pointer 两种写法时，以 pointer 为准并在导入期告警一次（两种写法同时出现属于资产侧冗余，规范未定义合并语义）。
6. **sparse / 量化 / 压缩**
   * 统一 accessor 解码：给 `gltf_quantization::read_components` 增加 sparse 叠加（`sparse.indices` 覆盖到 `sparse.values`，其余取 base；`view == None` 且带 sparse 时以 0 为基），`gltf_f64` 的 sparse 支持同批补（去掉 `gltf_f64.rs:169-171` 的「按空处理」）；
   * 逐通道类型判定：`read_morph_targets` 分别检查 POSITION / NORMAL / TANGENT 的 `data_type()`，任一非 F32 即整形状走自写解码（避免 G-14 的混合类型落回 reader）；
   * Draco / meshopt：不改代码路径，补测试（Draco 侧至少断言「带 draco 的 primitive 若声明 targets，形状仍被导入」；仓内无 draco+morph 夹具时，用自拼 glb 的 fallback accessor 验证）。
7. **默认权重与取景**
   `MeshAsset` 新增 `morph_frame_aabb: Option<([f32; 3], [f32; 3])>`：导入后按 `node.weights ?? mesh.weights` 对顶点做一次 CPU 形变（复用 `MorphSet::apply` 口径）求 AABB；`--dump-asset` 的 `aabb` 优先取它。渲染侧剔除**不改**（继续用静止盒 + 动态逐形状外扩，避免与静态盒双重放大）。

### 4.3 运行时（runtime / core）

1. **片段选择**
   * `Scene` 增加 `morph_clips: HashMap<String, Arc<MorphClip>>` 与「每个资产前缀只保留一个 `MorphAnimInstance`」的约定；
   * `spawn` 时按 `decl.clip`（大小写不敏感）否则第一个片段创建实例，其余登记为可切换；
   * `set_anim_clip` / `set_anim_clip_fade` / `play_anim` / `stop_anim` / `set_anim_speed` / `set_anim_looping` **同步作用于同前缀的 morph 实例**；`set_anim_time` 已按前缀同步（`scene/anim.rs:526-548`），保持；
   * 淡入淡出：morph 侧只做「切换时时间归零 + 可选权重斜坡」，不复用节点动画的双片段混合（避免两套权重叠加语义）；文档明说这一口径。
2. **写回路径**
   * 采样一次得到 `Vec<(node, target, weight)>`，按 `node` 聚合后对每个资产节点的**全部场景实例**写整组 target（而不是逐条线性扫 `morphs`）；
   * 建立 `NodeId → morph 下标` 的反查表（每帧重建或场景变更时失效），把 `scene/anim.rs:210-217` 的 O(片段×目标×实例) 降为 O(节点×目标)；
   * 越界 target（轨目标数 > 实例 `target_count`）计 `morph_track_dropped` 并在导入期已经告警，运行期只计数不上日志。
3. **实例化网格**
   `spawn` 收敛出 `node_instances: Vec<Vec<NodeId>>`（资产节点下标 → 它的全部场景实例，`EXT_mesh_gpu_instancing` 时一条多个），morph 动画实例持有它；skin 绑定继续用「首个」口径不动（那是蒙皮侧的既有约束，不在本方案扩面），但 morph 写回覆盖**全部**实例。
4. **容量与降级**（详见 §5）
   * 实例表满：目前静默 → 改为「优先保留权重非零的实例 + warn 一次 + `morph_instance_overflow` 计数」；
   * 形变表满：目前整网格丢 → 改为「按形状逐个尝试登记，装入多少算多少」，并把 `morph_table_dropped_shapes` 计数写进 `RenderStats`；
   * 表容量：`MAX_MORPH_TABLE_FLOATS` 从 `1 << 18`（1 MB）提到 `1 << 22`（16 MB）。依据：1504 顶点 × 8 形状已占 42%，一个 5k 顶点 × 40 形状的脸需要 1.8M floats，1 MB 完全不够；16 MB 仍在 `maxStorageBufferBindingSize` 默认 128 MB 之内。

### 4.4 GPU / 着色器

* **现状是好的**：`morph_weights` / `morph_slots` 走 storage（`shader.wgsl:266-270`），顶点属性只占 0..4、11..13 与实例 5..=10，合计 14 格（上限 16）；B4 起 per-instance 64 槽 + 16 序号字，权重与序号都在 storage，实例属性仍是 96 B。
* **清理**：`shader.wgsl:410-470` 的 `morph_offset`（按属性静态展开权重的旧版）**无任何调用点**（只有 `morph_offset_p5` 在 602 / 932 被调用），属于死代码，P0 删除；同批修正 345 行「12 槽」的过时注释。
* **槽容量若上调（可选）**（**B4 已按此落地**，见 §15.12）：`MORPH_SLOTS` 32 → 64 只改常量、`morph_weights` 缓冲（4096×64×4 = 1 MB）、`morph_slots` 字数（16 字/实例 = 256 KB）与 `MORPH_SLOT_CAPACITY`；着色器循环本来就是动态 `for slot < count`，`sbase = offset * (MORPH_SLOTS / 4)` 自动成立。**前置条件**：`state_hash` 的 `mix_morph`（`state_hash.rs:576-585`）会遍历整个 `weights` / `exclusive` 数组，改容量等于**换掉所有 morph 场景的哈希**——所以这件事必须在 P4 单独拍板，不能顺手做（见 §9 R-3）。
* **可选的降本**：当前每帧把 `morph_weights` + `morph_slots` 全量 `write_buffer`（`frame.rs:84-96`），实例少时是浪费；P4 可改成「只写前 `morph_instance_weights.len()` 的一段」，`write_buffer` 本来支持长度。

### 4.5 工具链

* **dump**：`--dump-asset` 增加 `morph: {shapes, truncated, clips:[{name, keys}], frame_aabb}`；`r1_capture` 的相机取景改用 `frame_aabb`。
* **统计**：`RenderStats` 增加三个字段：`morph_targets_truncated`、`morph_instance_overflow`、`morph_table_dropped_shapes`；`morph_channels_skipped` 属于导入期读数，随 `--dump-asset` 的 morph 段输出，不放进每帧统计。
* **GIF 帧差**：新增 `scripts/gif_diff.py`（与 `r1_contact_sheet.py` 同目录）：
  * 输入两组 GIF（本仓产物 / 官方），输出：帧数、`distinct_frames`（相邻帧最大通道差 > 8 的像素占比 > 0.05% 记为不同）、逐帧平均绝对差、不匹配帧数；
  * 支持 `--phase-align`：按 `round(i/N × n_official)` 采样官方帧，解决 12 帧 vs 66 帧的节奏差。

### 4.6 计数出口约定（导入期 `MorphImportStats` + 探针行 `dropped=`）

**问题**：现在导入期只有 `log::warn!`，没有任何机读数字；`--dump-asset` 的 morph 段只报「结果」不报「丢弃」；`app_capture.rs:172-186` 的探针行（`draws=… morph={}/{}f norm=… inflate=… mask={}/{}`）报的全是**已经生效**的量，看不出「本该有、被丢了」的量。于是「静默降级」在自动化里永远不可见。

**约定一：导入期统计结构**（新文件 `crates/r3e-asset/src/gltf_morph_stats.rs`，避免 `gltf_import.rs` 续债）：

```rust
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MorphImportStats {
    pub meshes: u32,            // 带 targets 的 mesh 数
    pub targets_seen: u32,      // 各 mesh 的 target 数之和（截断前）
    pub targets_kept: u32,      // 实际登记的形状数（每网格 ≤ MAX_MORPH_TARGETS）
    pub targets_truncated: u32, // 超 32 被丢掉的形状数
    pub primitives_padded: u32, // 同 mesh 各 primitive 目标数不一致、被补 0 的 primitive 数
    pub channels_seen: u32,     // weights / pointer 通道总数
    pub channels_kept: u32,
    pub channels_skipped: u32,  // 长度不符 / cubic 缺切线 / 目标数取不到
    pub pointer_channels: u32,  // 由 KHR_animation_pointer 产出的通道数
    pub frame_aabb: Option<([f32; 3], [f32; 3])>,
}

impl MorphImportStats {
    /// 唯一出口数字：任何「本应生效却被丢」的形状 / 通道 / 补齐之和。
    pub fn dropped(&self) -> u32 {
        self.targets_truncated + self.primitives_padded + self.channels_skipped
    }
}
```

**约定二：出口只此三处**

| 出口 | 位置 | 形态 |
|---|---|---|
| 资产 dump | `--dump-asset` 的 `morph` 段 | `{shapes, truncated, padded, clips:[{name, keys}], frame_aabb, dropped}` |
| 运行期探针行 | `crates/r3e-runtime/src/app_capture.rs:172-186` | 在 `mask={}/{}` 之后**追加** ` dropped={}`，取 `RenderStats::morph_dropped` |
| 告警 | 导入期 | `dropped > 0` 时**恰好一条** `log::warn!`，带资产名与三类计数；禁止只计数不告警，也禁止每帧刷屏 |

**约定三：口径**（免得三个数字各说各话）

* `dropped` 是**导入期**概念（形状被截 / 通道被丢 / primitive 被补）；运行期的表满与实例表满另有 `morph_table_dropped_shapes` / `morph_instance_overflow`（§5），**不得相加**；
* `targets_truncated` 只在真超过 `MAX_MORPH_TARGETS`（32）时递增；`targets_seen == targets_kept` 时必须为 0；
* `primitives_padded` 记「primitive 数」而不是「补出来的顶点数」——缺通道补 0 是常态，不计数；
* 断言写法：正资产统一 `assert_eq!(stats.dropped(), 0)`；截断用例必须逐分量断言（`targets_truncated == 20` 之类），禁止只断言总和；
* 命名对齐：导入期 `MorphImportStats::targets_truncated` 与运行期 `RenderStats::morph_targets_truncated` 是**同一个量的两个视角**（导入期决定、运行期复核），数值必须相等；`dropped` 只在导入期定义，运行期不重复报。

> `dropped=` 是**追加**字段，不改现有 `morph={}/{}f … mask={}/{}` 的顺序与语义，按 `morph=` 前缀取 token 的既有解析不受影响。

---

## 5. 兼容与降级策略

| 超限点 | 现值 | 超限时的行为（目标） | 读数字段 | 迁移风险 |
|---|---|---|---|---|
| 每 mesh 形状数（`u8` 序号） | 256 硬上限（序号 0..=255） | 超 256 需要换 `u16` 序号；当前在导入期拒绝后半段并告警 | `morph_targets_truncated` | 无（无资产接近） |
| 每实例可同时启用形状 | 32（`MAX_MORPH_TARGETS`） | 导入截断到 32；实例侧只上传前 32 个启用槽 | 同上 | 0（样本最大 8） |
| 形变表容量 | 262,144 floats（1 MB） | **按形状部分登记**（新），装不下的形状丢并计数；不允许整网格丢 | `morph_table_dropped_shapes` | 提容量到 16 MB 后一般不再触发 |
| 每帧 morph 实例数 | 4096 | 权重非零者优先；超出的实例 `morph_count = 0` 并 warn 一次 | `morph_instance_overflow` | 需在文档写明「超出部分不形变」 |
| 顶点属性 / 实例属性 | 14 / 16 格 | 不再新增属性；新需求一律走 storage | — | 无 |
| storage binding | 4 个（joints / table / weights / slots） | 默认上限 8 个/阶段，余量 4 | — | 无 |
| 权重片段冲突 | 全部播放 | 修复后同一前缀只播一条；脚本若刻意叠表情请直接写 `morph_set` | — | 行为变化，需在 CHANGELOG 式段落写明 |

降级总原则：**任何丢弃都必须是「可数的 + 有一次日志 + 有文档」**，禁止静默（G-06 / G-10 / G-16 的共同病根）。

---

## 6. 验证策略

### 6.1 单测矩阵（新增，按 crate 归属）

| 层 | 用例 | 断言要点 | 预估 |
|---|---|---|---|
| `r3e-asset` | 8 目标 weights 动画导入 | 1 条通道 → 8 个 target；每条 `values` 与扁平输出逐项相等；`duration` = 末关键帧 | 3 |
| `r3e-asset` | STEP / CUBICSPLINE | STEP 采样保持前帧；Cubic 的 in/out 切线各自入位，采样与 Hermite 解析值差 < 1e-6 | 4 |
| `r3e-asset` | 长度不匹配 | 只丢该通道，其它通道仍导入；`morph_channels_skipped` 计数 | 2 |
| `r3e-asset` | 默认权重 / 覆盖 | `node.weights` 覆盖 `mesh.weights`；仅 `mesh.weights` 生效；长度不足补 0 | 3 |
| `r3e-asset` | 多 primitive 目标数不一致 | 告警 + 补 0；形状下标顺序不乱 | 2 |
| `r3e-asset` | sparse / 量化 / 混合类型 | sparse 覆盖值生效（含 quantized + sparse）；POSITION F32 + NORMAL I16 不 panic 且值正确 | 4 |
| `r3e-asset` | pointer → weights | `/nodes/0/weights/1` 与 `/meshes/0/weights/1` 两种寻址 | 3 |
| `r3e-core` | `MorphChannel` 采样 | Linear / Step / Cubic 边界（t=0、t=末、区间内）与解析解 | 5 |
| `r3e-core` | 片段选择与写回 | 同前缀只播一条；切片段后权重来自新片段；`set_anim_time` / `speed` / `looping` / `play` 同步 | 6 |
| `r3e-runtime` | 实例化网格 | 一个 mesh × 3 实例，三个节点的权重都随时间变 | 2 |
| `r3e-render` | 容量降级 | 表满按形状部分登记；实例表满计数 + 优先非零权重 | 4 |
| `r3e-render` | 着色器契约 | `MORPH_SLOTS` / `MORPH_VERTEX_FLOATS` 与 core 一致；`morph_offset` 死代码不再存在 | 2 |

合计约 **+40 tests**（另加 §6.5 的 5 组 ≈ +14），`tests_baseline.json` 需按 crate 分别回写。

### 6.2 官方样例对拍（R1）

| 资产 | 判据 | 当前 |
|---|---|---|
| `MorphStressTest` | 三个片段可按名切换（`Individuals` / `TheWave` / `Pulse`）；每片段 12 帧 GIF 的 `distinct_frames ≥ 8`；与官方 GIF（66 / 14 / 45 帧）按相位对齐后，逐帧平均绝对差 ≤ 4%，且「最大差帧」出现在形变最剧烈处而不是位移最大处 | 三条动画全部丢失，`distinct_frames = 1` |
| `AnimatedMorphCube` | `distinct_frames ≥ 8`；与官方 82 帧 GIF 相位对齐后差 ≤ 4%；第 5 帧的并发抖动按已知偶发登记（见 `R1全资产截图抓取方案.md` §6） | 2 目标 LINEAR 已可用，GIF 正常 |
| `SimpleMorph` | 静态帧与官方 `screenshot.png` 差 ≤ 3%；取景盒必须包含权重 0.5 的形变（否则会被裁切） | 形状可用，取景风险未验 |
| `MorphPrimitivesTest` | 两个 primitive 同步形变：与官方 `screenshot.jpg` 差 ≤ 3%；权重 0.5 时两部分都抬起 | 已可用，无数字 |

> `SimpleMorph` 实测**含一条 5 键 LINEAR weights 动画**（§2.1），因此 R1 对它会产 GIF 而不是单帧：静态判据改成「GIF 第 0 帧与官方 `screenshot.png` 比」，动画面另加 `distinct_frames ≥ 6`（5 个关键帧插值到 12 帧，取 6 而不是全局门槛 8——这是资产特性，不是缺陷）。

判据写法：每条都落到 `crates/r3e-asset/tests/*`（导入面）或 `scripts/gif_diff.py` 的输出（画面对拍），**不接受**「肉眼看是对的」。

### 6.3 GIF / 像素判据的归属（固化）

前两节定了阈值，这里定「谁跑、跑不到怎么算」，否则判据会在 CI 里静默失效：

| 判据 | 归属 | 硬性要求 |
|---|---|---|
| GIF 帧差（`distinct_frames`、相位对齐差） | 新增 **`cargo xtask r1-gif`** 子命令，内部调 `scripts/gif_diff.py` 并读 `_ref/r1_runs/**` 产物 | 子命令**必须**非 0 退出码表示「没跑成」，不得以「没图」当通过 |
| 若本轮不新增 xtask 子命令 | 明写为**人工门禁** | 在本文档 §8 P5 与 `docs/未完成/R1全资产截图抓取方案.md` 各登记一行，并由执行人在归档里贴 `gif_diff` 原始输出；无输出视为未验收 |
| 画面像素对拍 | `scripts/gif_diff.py`（单帧）与 `_ref/parity/compare.py`（参考图 vs 本仓） | **口径复用 `_ref/parity/compare.py` 的 body mask**：背景取参考图左上角 4×4 中位色、`--bg-tol 6`，只在 `body` 像素集上取均值/超阈比；GIF 对拍沿用同一函数，逐帧对「参考帧」建掩码而不是对整幅帧比 |

**已知的「假绿」通道（必须登记，否则判据形同虚设）**：

1. **4 个 env 门控用例文件**：`crates/r3e-app/tests/` 下 `morph_deform.rs`(2 test)、`morph_eight_shapes.rs`(2)、`morph_mask.rs`(3)、`morph_twelve_shapes.rs`(2)，共 **9 个 `#[test]`，其中 8 个以 `R3E_VISUAL_REGRESSION=1` 为闸门**；未设时 `eprintln!("跳过：需要 R3E_VISUAL_REGRESSION=1")` 后直接返回（测试算通过），进程退出码 2 时按「没有 GPU」跳过，`R3E_VISUAL_STRICT=1` 才禁止跳过。`tests_baseline.json` 的 `r3e-app: 11` 把这 9 个都算进去了 → **CI 全绿但一个形变像素都没验**。
2. **样例缺失即跳过**：`gltf_compressed_import.rs:73` 一类写法（`glTF-Sample-Assets` 不在仓库里就 `eprintln` 后返回）在精简镜像里会让所有基于官方资产的对拍静默变绿。
3. **处置**：P0 起在 CI 里固定 `R3E_VISUAL_STRICT=1` 且挂上 `glTF-Sample-Assets`（本机已有、`.gitignore` 排除），并在 `docs/CI_GPU_RUNNER.md` 登记；无 GPU 的作业显式标注「morph 判据不在此作业覆盖」，不允许默认通过。

### 6.4 门禁

`cargo xtask verify` 全绿；`lint-size` 800 行不得突破（`gltf_import.rs` 已 865 债务，新增逻辑一律另起文件：`gltf_morph_anim.rs`、`gltf_morph_pointer.rs`、`gltf_morph_stats.rs`、`morph_channel.rs`）；`doc-gate` 若新增写点按规则登记（本次纯文档改动，`doc-gate` 仍须通过）；`tests_baseline.json` 逐 crate 回写。

### 6.5 判据缺口与建议用例（逐 ID）

§1 的验收口径是「能力面」，落到能红的用例还差以下 5 处。**缺口列写的是「现在写不出断言的点」，不是「还没实现的功能」**（实现缺口见 §3）。

| ID | 现有判据 | 缺口 | 建议用例（资产 → 断言） |
|---|---|---|---|
| M-02（>32） | 「超引擎上限时按形状截断并计数，不得整网格丢弃」 | 公开资产最大只有 8 目标（`MorphStressTest`），32/33/40 的边界从未被测；`morph_targets_truncated` 也没有确定分母（截断前还是后） | ① 合成 40 目标夹具（`tests/fixtures` 自拼 GLB，每个 target 1 个顶点位移，KB 级）→ `targets_seen=40`、`targets_kept=32`、`targets_truncated=8`、`dropped=8`、恰好一条 warn；② 边界 32 → `truncated=0`、`dropped=0`；③ 交叉验证 `three.js/facecap.glb`（52 目标，需先确认许可，见 §7.3）→ 前 32 块动、后 20 块不动，且 `morph_targets_truncated=20` |
| M-07（负向） | 「四类路径下形状增量与纯 f32 路径逐值相等；不可用路径必须显式 `Err`/告警」 | 只有正向「相等」，没有失败面：sparse-only、量化、Draco、坏 accessor 四种「读不到」的错误方式没有一条被钉住；自写 raw 路径把 sparse-only 当空集返回，正好绕开「必须显式失败」 | ① `SuzanneMorphSparse`（accessor 无 `bufferView`、`sparse.count=208`/`count=1968`）→ 形状必须非空且被稀疏覆盖的 208 个顶点位移正确；② `AnimatedMorphCube/glTF-Quantized`（基形 POSITION `5123` + 增量 `5122`）→ 与 f32 版逐值差 0；③ `MorphPrimitivesTest/glTF-Draco` → targets 仍被导入（Draco 不压增量，target accessor 指向普通 bufferView）；④ 坏 accessor（componentType 与 type 不匹配）→ 必须 `Err` 或 `channels_skipped+1`，**禁止静默空集** |
| M-09（AABB / 顺序） | 「顶点路径顺序固定；AABB = 静止盒 ⊕ 蒙皮余量 ⊕ 逐形状位移；取景盒必须含默认权重形变」 | 顺序只有「读着色器确认」这一种证据（`shader.wgsl:596-623`），没有 CPU 参考；AABB 判据只写到导入侧 `frame_aabb`，取景是否真用上未验；全仓无 morph+skin 资产 | ① 合成「1 mesh + 1 skin + 1 target」夹具（2 骨骼）：CPU 侧按 `morph → skin` 逐顶点算参考值，与渲染读回的顶点差 < 1e-4；② 同一夹具 `frame_aabb` 必须等于权重 1.0 时的包围盒，且严格大于静止盒；③ `SimpleMorph`（默认 0.5）R1 取景：物体像素占比落在 5%~70%（复用 `r1_capture` 的 `aabb` → 相机口径） |
| M-10（实例表满） | 「4096 满 → 权重非零者优先；超出的实例 `morph_count=0` 并 warn 一次」 | 无 4097 实例夹具，`morph_instance_overflow` 连字段都还没有；「优先非零权重」的排序口径（等价时按什么排）未定 | ① rhai 场景生成 4097 个带形状的实例 → `morph_instance_overflow=1`、被挤掉的实例其 `morph_count=0` 且画面不动、warn 恰好一次；② 4096 个零权重 + 1 个 1.0 权重 → 后者必须有名额（`overflow=0`）；③ 全部零权重 → 4097 个里丢 1 个，且丢的是**最后登记**的那个（顺序确定，供回归比对） |
| M-11（变体侧） | 「变体切换不改形变；实例化网格的每个实例都能被 morph 驱动」 | 实例化侧已有 G-18 的修复方案，变体侧完全无资产也无断言；「切变体不改形变」目前只有代码阅读 | ① 合成「2 变体 × 2 target」夹具：切变体前后 `morph_floats`、实例 `weights[]`、`active_shapes()` 逐值不变；② 同一帧切变体前后逐像素最大差 ≤ 1；③ morph 动画播放中切变体 → 权重不被重置（时间轴连续，采样值前后衔接）；④ 交叉：`MaterialsVariantsShoe` + 脚本给同 node 挂形状，确认变体只换材质不动几何 |

> 以上 5 组共约 +14 tests，全部进 §6.1 的矩阵（`r3e-asset` / `r3e-runtime` / `r3e-render` 按归属拆分），且每条都必须在「资产缺失」时**失败或显式标记跳过并计入登记表**，不允许静默通过。

---

## 7. 外部验证资源调研（2026-12-22）

> 调研目的：把「判据」落到**具体文件**上。以下结论均为实测（本地克隆逐 JSON 解析 / GitHub tree API / 原始文件下载解析），不是检索摘要。

### 7.1 先说三个否定结论（省得下一个人再找一遍）

| 传闻来源 | 实测结论 | 依据 |
|---|---|---|
| Khronos `glTF-Asset-Generator` 有 Positive/Negative 的 **morph 组** | **不存在**。`Output/Positive` 只有 26 个模型（`Accessor_Sparse`、`Accessor_SparseType`、`Animation_Node`、`Animation_NodeMisc`、`Animation_SamplerType`、`Animation_Skin`、`Animation_SkinType`、`Instancing`、`Mesh_Primitives*`、`Node_*`、`Material*`、`Texture_Sampler`、`Compatibility` 等），`Output/Negative` 只有 2 个（`Mesh_NoPosition`、`Mesh_PrimitiveRestart`）；`main` 与 `v0.6.1` 两棵树里文件名/路径匹配 `orph` 的条目数都是 **0** | GitHub tree API + `Output/Positive/Manifest.json` |
| Khronos 有独立的 `glTF-Test-Assets` 仓放着 morph 夹具 | **公开访不到**（repo API 返回 404：不存在或已私有/改名）；公开可用的只有 `glTF-Test-Assets-Interactivity`（Interactivity 扩展，与 morph 无关，本机已克隆为 `glTF-Test-Assets-Interactivity/`） | 仓名检索 + API |
| gltfpack / gltf-transform 仓内有 morph 测试资产 | **没有**。meshoptimizer 全仓 127 个路径里唯一的 glTF 文件是 `gltf/fuzz.glb`；gltf-transform 664 个路径里没有匹配 `orph` 的资产（它的 morph 测试是代码里现场构造文档） | GitHub tree API |

> 所以「官方现成的 morph 测试清单」只有一条主线：**`glTF-Sample-Assets` 的 4 个核心样例 + 历史 `glTF-Sample-Models` 里的 2 个（`AnimatedMorphSphere` / `SuzanneMorphSparse`）+ 三方示例（three.js `facecap.glb`）**。其余缺口一律自建。

### 7.2 A 类：本机已有、可直接跑（`glTF-Sample-Assets/`，`.gitignore` 排除，不入版本库）

> 用法约定：测试按仓库根相对路径 `glTF-Sample-Assets/Models/<name>/<variant>/...` 读（与 `gltf_draco_test.rs` / `gltf_meshopt_import.rs` 一致）；本机克隆 `HEAD = e124e8d`。**这是环境资产，不是仓库资产**，所以「缺失即跳过」必须按 §6.3 的假绿规则处理。

| 资产（变体） | 覆盖能力点 | 体积（关键文件） | 许可 | 自动化 |
|---|---|---|---|---|
| `AnimatedMorphCube`（`glTF` / `glTF-Binary` / `glTF-Quantized`） | 2 目标 × `POSITION/NORMAL/TANGENT`（本机 4 个样例里唯一能验 TANGENT 增量）；LINEAR 127 键；`mesh.weights=[0,0]`；量化 × morph（基形 `5123`、增量 `5122`） | GLB 6,752 B；Quantized 4,072 B + bin 1,700 B | 模型 CC0-1.0 / 元数据 CC-BY-4.0 | 是（`r3e-asset` 导入 + R1 GIF） |
| `SimpleMorph`（`glTF` / `glTF-Embedded`） | 2 目标 POSITION-only；`mesh.weights=[0.5,0.5]`；**LINEAR 5 键 weights 动画（输出 10）** | 2,737 + 116 + 60 B（Embedded 3,000 B） | CC0-1.0 | 是（最小 weights 动画夹具，5×2 恰好穿过写死的 `×2`） |
| `MorphPrimitivesTest`（`glTF` / `glTF-Binary` / `glTF-Draco`） | 多 primitive 合并（2 prim × 1 target，顶点 21/9）；`mesh.weights=[0.5]`；Draco × morph（targets 不走 Draco） | GLB 53,656 B；Draco 5,295 + 880 B + jpg 49,535 B | CC-BY-4.0（ft-lab / Frank Galligan） | 是 |
| `MorphStressTest`（`glTF` / `glTF-Binary`） | 8 目标 × `POSITION/NORMAL`（18 属性）；3 条 LINEAR 片段（281/59/191 键）；`mesh.weights` 全 0；顶点 24/1504 | GLB 575,900 B；bin 388,084 B + PNG 178,434 B | CC-BY-4.0（AGI / Ed Mackey） | 是（导入 + 三片段各一 GIF） |
| 旁证（非 morph，用于交叉） | `SimpleSparseAccessor`（sparse 基线）、`MeshoptCubeTest`（meshopt 基线）、`SimpleInstancing` / `MaterialsVariantsShoe`（M-11 交叉侧）、`InterpolationTest`（CUBICSPLINE TRS 口径参照）、`AnimationPointerUVs` / `AnimatedColorsCube` / `CubeVisibility` / `LightVisibility` / `PotOfCoalsAnimationPointer`（pointer 已接的颜色 / UV / 可见性三类既有样例，**无一指 weights**） | 均 < 21 MB | 各自 CC0 / CC-BY-4.0 | 是 |

> **本机 `assets/` 下另有 3 个未跟踪的 morph 相关文件**（`git status` 可见；来源与许可见文档未声明，未入库，使用前须补「从哪拿」）：`vertexcolor_-_morphing_floor.glb`（704,684 B，**144 个 mesh × 每 mesh 2 目标 + 144 条 `weights` 通道** + `KHR_materials_unlit` —— 多网格多通道压测的好夹具，正好压 §5 的「每帧 morph 实例数」与「片段通道数」）、`morph_mk1.glb`（4,368,564 B，5 个 mesh、**targets 全为 0** —— 是普通网格，不是 morph 夹具，别再拿它验形变）、`morph-with-weight-gain.fbx`（FBX，不是 glTF，需先转）。

### 7.3 B 类：可下载、但仍可自动化（本机没有，需拉取一次）

| 资产 | 覆盖能力点 | 体积 / 许可 | 获取方式 | 自动化 |
|---|---|---|---|---|
| `AnimatedMorphSphere` | 2 目标 × `POSITION/NORMAL/TANGENT`；LINEAR **217 键**（长片段采样/相位对齐）；球面顶点密度高于 cube | GLB 221,004 B（bin 218,476 B）/ **CC0**（Microsoft 捐赠） | `https://raw.githubusercontent.com/KhronosGroup/glTF-Sample-Models/main/2.0/AnimatedMorphSphere/glTF-Binary/AnimatedMorphSphere.glb` | 是 |
| `SuzanneMorphSparse` | **sparse-only 的 morph 增量**：target 的 accessor `4/5` 没有 `bufferView`，`count=1968`、`sparse.count=208`；1 目标含 `POSITION+NORMAL`；`node` 无 weights → 默认 0，必须 `morph_set(...,1.0)` 才看得见 | GLB 82,568 B（bin 80,424 B）/ 来源注明「Donated by ousttrue」，**无 SPDX 声明** → 只在本地用，入库前需人工确认 | `.../glTF-Sample-Models/main/2.0/SuzanneMorphSparse/glTF-Binary/SuzanneMorphSparse.glb` | 是（但当前 raw 路径会返回空 → 这是一条**应当变红**的用例） |
| three.js `facecap.glb` | **52 目标 + `mesh.weights` 52 条**；1 条 weights 动画通道；扩展同时带 `KHR_mesh_quantization` + `EXT_meshopt_compression` + `KHR_texture_transform` + `KHR_texture_basisu` → 一个文件同时压 M-02(>32) 与 M-07(meshopt+量化) | 332,808 B；仓内**未见单独 LICENSE 声明**（three.js 示例资产）→ 许可需人工确认后才可入库/分发 | `https://raw.githubusercontent.com/mrdoob/three.js/dev/examples/models/gltf/facecap.glb` | 是（导入面）；**许可未确认前只能本机临时验证** |
| 自生成 meshopt 变体（工具链，不是资产） | meshopt × morph：规范明确「morph target deltas 可与其他顶点属性同等处理，建议用量化存储、可用更窄类型」；gltfpack 源码有 target 流（`gltf/mesh.cpp` 的 `Mesh::targets` / `compareMeshTargets`） | 产物 ≈ 源资产 KB 级 | `gltfpack -i <A 类资产>.glb -o out.glb -c`（具体开关以本机 `gltfpack -h` 为准；`-cc` 走 `EXT_meshopt_compression` 编码）；gltf-transform 可生成 `quantize` / `draco` 变体 | 是（需在 CI 镜像装 gltfpack） |

### 7.4 C 类：无公开资产，必须自建夹具（收集清单）

「收集清单」= 要验的能力点 → 资产从哪来 → 验什么。**自建一律放 `crates/r3e-asset/tests/fixtures/`**：该目录现有 26 个文件（`*.air`、`splat_*.gltf`、`reject_*.gltf` 反例，单件 2–7 KB），已证明「小件 + 反例也能入库」，morph 负向夹具照同一写法即可；大资产（Sample-Assets / facecap）不进版本库，只登记来源。

> **逐条执行细节见 [`docs/未完成/morph自建夹具清单.md`](morph自建夹具清单.md)**：11 条各自的构造参数（目标数、缺哪个通道、插值类型与关键帧间距、量化的分量类型与 `normalized`、40 目标取多少、4097 实例的构成）、字段级文件形态、制作方式（生成器 `scripts/gen_morph_fixtures.py`）、落点命名、逐值验收判据与优先级都在那里；sparse / Draco / meshopt 一类「已有现成资产」的条目在该文 §4 单列，不重复自建。本表只保留「要验什么」的一行摘要。夹具实际落 `crates/r3e-asset/tests/fixtures/morph/`（按既有 `air/`、`splat/` 子目录惯例，而非平铺）。

| # | 要验的能力点 | 资产来源 | 验什么 | 阻塞 |
|---|---|---|---|---|
| C-1 | weights 的 **CUBICSPLINE** | 自建：生成器产出 3 键 × 2 目标 + 每帧 `[in,value,out]`（`cubic_2x3.gltf`，< 4 KB） | 采样等于 Hermite 解析值（< 1e-6）；`out[i]`/`in[i+1]` 入位；缺切线 `Err` | 无 |
| C-2 | weights 的 **STEP** | 自建：同 C-1，`interpolation:"STEP"` | t 落在区间内恒取前值；端点钳制 | 无 |
| C-3 | **部分 target 缺通道**（target0 只有 NORMAL、target1 只有 POSITION、target2 只有 TANGENT） | 自建：3 目标小网格 | 缺的通道贡献为 0，且不得「借」别的 target 的法线 | 无 |
| C-4 | **同 mesh 各 primitive 目标数不一致**（负向，规范 MUST 一致） | 自建：2 primitive，1/2 targets | 告警 + `primitives_padded=1` + 形状下标顺序不乱 | 无 |
| C-5 | **weights 输出长度不符**（负向） | 自建：key 数 × 目标数 ≠ 输出 count | 只丢该通道、其它通道保留、`channels_skipped=1` | 无 |
| C-6 | **`KHR_animation_pointer` → weights** | 自建：从 `AnimationPointerUVs` 的 pointer 写法照抄，把 pointer 改成 `/nodes/0/weights/1` 与 `/meshes/0/weights/1` | 两种寻址都产出权重轨；与 TRS 同片段同名字 | 无公开夹具（Sample-Assets 的 5 个 pointer 资产分别指材质色 / UV / 节点与灯可见性 / 灯光参数等，**无一指 weights**） |
| C-7 | **morph × skin 顺序 + AABB** | 自建：2 骨骼 + 1 target（或用 Blender 导出后减面） | `morph → skin` 与 CPU 参考逐顶点一致；`frame_aabb` 含权重 1.0 包络 | 无公开 morph+skin 资产 |
| C-8 | **`EXT_mesh_gpu_instancing` × morph** | 自建：`SimpleInstancing` 的写法 + 1 target | 每个派生实例都随权重动 | 无公开交叉资产 |
| C-9 | **`KHR_materials_variants` × morph** | 自建：2 变体 × 2 target | 切变体不改形变（§6.5 M-11） | 无公开交叉资产 |
| C-10 | **>32 目标** | 优先用 `facecap.glb`（52，许可待确认）；不行则脚本生成 40 目标（每目标 1 顶点位移） | §6.5 M-02 的三段计数 | 许可 / 生成脚本 |
| C-11 | **实例表满 4097** | 脚本场景（rhai）批量 spawn，不需要资产 | §6.5 M-10 | 无 |

### 7.5 覆盖矩阵（能力点 × 现成资源）

| 能力点 | 现成资源 | 缺口处置 |
|---|---|---|
| 任意目标数 0/1/2 | `SimpleMorph`、`AnimatedMorphCube`、`MorphPrimitivesTest` | — |
| 多目标 8 | `MorphStressTest` | — |
| 多目标 >32 | `facecap.glb`（52，许可待确认） | 否则 C-10 |
| LINEAR 采样 + 长片段 | `AnimatedMorphCube`(127) / `AnimatedMorphSphere`(217) / `MorphStressTest`(281/59/191) | — |
| STEP / CUBICSPLINE | **无** | C-1 / C-2 |
| 稀疏 accessor | `SuzanneMorphSparse`（sparse-only，强用例）；`SimpleSparseAccessor`（非 morph 基线） | — |
| 量化 | `AnimatedMorphCube/glTF-Quantized` | 混合类型（POSITION f32 + NORMAL i16）→ 自建 |
| meshopt | `facecap.glb`（同时量化）；`MeshoptCubeTest`（非 morph 基线） | gltfpack 自造变体（§7.3） |
| Draco | `MorphPrimitivesTest/glTF-Draco` | — |
| morph + skin 顺序 / AABB | **无** | C-7 |
| 部分 target 缺 NORMAL/TANGENT | **无** | C-3 |
| pointer → weights | **无** | C-6 |
| 多片段独立播放 | `MorphStressTest`（3 条 + 3 条官方 GIF） | — |
| 默认权重 / node 覆盖 | `SimpleMorph`、`MorphPrimitivesTest`（mesh）、**无 node.weights 资产** | node 覆盖 → 自建 |
| 变体 / 实例化交叉 | **无** | C-8 / C-9 |
| 负向（非法资产） | **无**（Asset-Generator Negative 只有 2 个 mesh 用例） | C-4 / C-5 |

---

## 8. 分阶段实施计划

> 顺序原则：先补判据（能红）→ 再改数据模型 → 再改导入 → 再改运行时 → 最后动容量与对拍。每阶段都可独立合入并保持其余资产零迁移。

### P0 取证、判据与死代码（行为中性）

* **改动面**：`r3e-render/src/shader.wgsl`（删 `morph_offset` 死函数 + 修注释）、`crates/r3e-asset/tests/gltf_morph_import.rs`（新增 `#[ignore]` 的 8 目标 / STEP / cubic 用例）、`scripts/gif_diff.py`（新增）、`--dump-asset` 的 morph 字段。
* **验收**：`cargo test` 全绿（新用例标 `#[ignore]`，附「P2 解锁」说明）；`gif_diff.py` 能对现存 R1 产物给出 12 帧与 `distinct_frames`：`AnimatedMorphCube` 作为正对照必须 > 1，`MorphStressTest` 必须 = 1（复现缺陷；若本地无该 GIF，用一次 `--model MorphStressTest` 抓图现场产出）；`cargo xtask verify` 绿。

### P1 数据模型（core）

* **改动面**：`r3e-core/src/anim.rs`（`MorphChannel` / `MorphInterp` / `MorphClip`，删 `MorphTrack`）、`r3e-core/src/lib.rs:83`、`r3e-asset/src/air_import.rs:685-704`、`r3e-core/src/scene/anim.rs`（写回改为按片段采样后聚合）、相关测试 9 处。
* **验收**：线性路径对现有两个可用资产（`AnimatedMorphCube` / `MorphPrimitivesTest`）像素零差异；`MorphStressTest` 静态形状仍 8 个；新增 5 条 core 采样测试全绿；R1 对 `AnimatedMorphCube` 的 GIF 帧差与 P0 基线逐字节一致。

### P2 导入（asset）

* **改动面**：`gltf_anim.rs` 的 `import_morph_animations` 整体搬到 `gltf_morph_anim.rs`；新增 `gltf_morph_pointer.rs` 与 `gltf_morph_stats.rs`（§4.6 的 `MorphImportStats`）；`gltf_morph.rs`（一致性校验 + 计数）；`gltf_quantization.rs` / `gltf_f64.rs`（sparse）；`gltf_primitive.rs:274-333`（逐通道类型）；`asset_types.rs`（`morph_frame_aabb`）；`gltf_import.rs` 的调用点（只做接线，控制在 +30 行内）。
* **验收**：`MorphStressTest` 导入出 3 个片段、每片段 1 条 channel × 8 个 target；STEP/Cubic 单测通过；sparse/量化/混合类型用例通过（含 §7.3 的 `SuzanneMorphSparse` 与 `glTF-Quantized` 两条外部资产用例）；8 目标资产的 GPU 表登记成功（`morph_floats = 110016`）；`MorphImportStats::dropped() == 0` 对 4 个正资产成立；非 morph 资产导入结果逐字段不变。

### P3 运行时（runtime / core）

* **改动面**：`asset_scene.rs`（片段选择、`node_instances` 收敛）、`scene/anim.rs`（`play_anim`/`stop_anim`/`set_anim_speed`/`set_anim_looping`/`set_anim_clip` 同步 morph）、`scene/morph.rs`（必要时加反查）、`core/anim.rs`（`MorphAnimInstance` 增加 `clip_name` 与按资产节点的实例表）。
* **验收**：`MorphStressTest` 三个片段**分别**出 GIF，每个 `distinct_frames ≥ 8`；同场景内未选中的片段不再写权重（用脚本读 `morph_weight` 前后不变断言）；`EXT_mesh_gpu_instancing` 夹具 3 个实例同步形变；`AnimatedMorphCube` / `SimpleMorph` / `MorphPrimitivesTest` 画面零回归。

### P4 容量、GPU 与诊断（render / core）

* **改动面**：`mesh_cache.rs`（表容量 16 MB、按形状部分登记）、`instancing.rs`（实例表满计数与优先级）、`stats.rs`（3 个新字段）、`frame.rs`（按长度写 buffer）、`core/morph.rs`（若拍板上调 32→64 槽，同批改 `state_hash` 与常量）。
* **验收**：构造「表不够」的夹具，断言丢的是尾部形状而不是整网格，且 `morph_table_dropped_shapes` 数值正确；实例表超 4096 有计数与一次告警；`state_hash` 若不改容量则所有金标不变；若改容量，金标重冻并在文档记录（见 R-3）。

### P5 对拍收口与归档

* **改动面**：`docs/已完成/` 新归档（实施数字）、`docs/未完成/glTF剩余未接入项.md` 销 C-7、更新 `docs/README.md` 与根 `README.md` 的 morph 描述（12 → 32 槽）、`docs/ARCHITECTURE.md` §5.28 容量段、§7.3 的外部资产（`AnimatedMorphSphere` / `SuzanneMorphSparse` / `facecap`）在 `docs/ASSETS.md` 登记来源与许可。
* **验收**：四个资产的 R1 数字（GIF 帧数、`distinct_frames`、官方差）入库；`cargo xtask verify` + R1 全量自检通过；`SimpleMorph` 取景不再裁切（贴图判据：物体像素占画面比例落在 5%~70%）；`cargo xtask r1-gif`（或人工门禁）的原始输出贴在归档里。

---

## 9. 风险与回退

| # | 风险 | 触发条件 | 缓解 / 回退 |
|---|---|---|---|
| R-1 | **行为变化**：多片段不再叠加播放 | 脚本依赖「若干 weights 片段同时播放」 | P3 前全仓 grep 脚本与资产（`assets/**/*.rhai`、场景 JSON）；若有用例，保留「显式 `morph_set` 叠加」路径；回退开关：`MorphAnimInstance` 保留 `all_play` 兼容位（默认关） |
| R-2 | CUBICSPLINE 与节点 TRS 的 cubic 口径不一致（一个精确 Hermite、一个加密） | 同一节点同时有 cubic TRS 与 cubic weights | 记录差异；若对拍发现相位错位，把 weights 的 cubic 也改成「按 1/60 s 加密」，两种实现都保留测试 |
| R-3 | **上调槽容量（32→64）会换掉所有 morph 场景的 `state_hash`** | P4 拍板上调 | `mix_morph`（`state_hash.rs:576-585`）遍历整个定长数组；先在 P4 单独提交、重冻金标并在归档里写「哈希变更口径」；不改容量则零影响 |
| R-4 | 形变表 1 MB→16 MB 的显存与上传 | 低端 GPU / 大资产 | 默认仍按需增长（`morph_table` 实际长度决定 `write_buffer` 长度），容量只是上限；提供 `R3E_MORPH_TABLE_FLOATS` 环境变量覆盖（诊断用） |
| R-5 | sparse 叠加改变既有资产读数 | 自写 raw 路径此前把 sparse 当空 | 只对「带 sparse 且此前读不到」的 accessor 生效；纯 f32 常规路径不经新代码；R1 全量自检对比 |
| R-6 | 多 primitive 目标数不一致从「静默补齐」变「告警 + 补齐」 | 非法资产 | 行为值不变，只是多一条日志与计数；不影响像素 |
| R-7 | 取景改 `frame_aabb` 会让个别资产相机距离变化 | `SimpleMorph` 等带默认权重的资产 | 只影响 R1 自产图，不影响运行时；对拍以官方图为准，若官方也按静止盒取景则回退该项 |

---

## 10. 明确不做

* **每实例独立相位/权重的动画**（同一资产节点经 `EXT_mesh_gpu_instancing` 派生出的多个实例共用同一份动画权重）：若需要逐实例不同表情，走脚本 `morph_set`，不在本方案扩面。
* **morph 的 dual-quaternion / 加法混合**（glTF 未定义混合模式，参考实现也只做线性叠加）。
* **`u16` 形状序号**（>256 形状）：无资产、无需求，只保留 `u8` 上限与告警。
* **Draco 压缩 morph 增量**：扩展本身不支持，不实现。
* **变体与 morph 的联动**（如每个变体独立形状集）：`KHR_materials_variants` 不涉及几何，不实现。

---

## 11. P0 实施记录（2026-12-22）

> 本节只记**已落地的事实**与**方案前提的偏差**。判据、证据数字与提交对应关系写在这里，避免下一个人从 §8 的计划里猜「到底做没做」。

### 11.1 落地清单

| 项 | 落点 | 提交 |
|---|---|---|
| 导入期计数 `MorphImportStats`（形状截断 / primitive 补齐 / 通道丢弃 / `dropped()` / 唯一一条告警） | `crates/r3e-asset/src/gltf_morph_stats.rs`、`gltf_morph.rs`、`gltf_import.rs`、`asset_types.rs`（`AssetEntry::morph_stats`） | `feat(morph): P0 计数出口…` |
| `--dump-asset` 的 morph 段（网格 / 形状 / 通道 / 片段时长） | `gltf_morph_stats::render_section`（由 `render_dump` 调用） | 同上 |
| 探针行追加 `dropped=` | `RenderStats::morph_dropped` ← `MeshProvider::mesh_morph_dropped`（默认 0）← `MeshCache` 按 `AssetId` 去重 | 同上 |
| R1 能读权重动画时长 | `r1_modules/geom.rs::parse_anim_duration` 认「条权重轨」行 | `feat(r1): P0 证据链…` |
| `scene_json` 支持 `clip` | `r1_modules/scene.rs::scene_json` + `asset_scene_morph::register`（按片段选择） | 同上 / `fix(morph): …` |
| 按 `morph_animations` 逐片段出 GIF | `r1_capture.rs`：多条片段 → `{label}__morph_{slug}.gif`；恰好一条 → 沿用 `{label}.gif` | 同上 |
| GIF 帧差判据 | `scripts/gif_diff.py`（`distinct_frames` / phase-align / 逐帧平均绝对差 / 缺文件即非 0 退出） | 同上 |
| 目标数取网格事实（去硬编码 2） | `gltf_anim::import_morph_animations` 收 `&[MeshAsset]`，`target_count = meshes[i].morph.len()` | `fix(morph): P0 功能修复…` |
| STEP / CUBICSPLINE | `MorphInterp` + `MorphTrack::{in_tangents,out_tangents}`；`sample()` 逐段 Hermite（非均匀 Δt） | 同上 |
| 判据测试 | `crates/r3e-asset/tests/gltf_morph_anim_import.rs`（8 目标 / STEP / cubic 非均匀 / 坏通道只丢自己） | 同上 |

### 11.2 证据数字（修前 → 修后）

| 对象 | 修前 | 修后 |
|---|---|---|
| `MorphStressTest` 导入 | 3 条 weights 通道全丢（`dropped=3`，0 条片段） | 3 条片段 × 8 条轨 / 2248 关键帧，`dropped=0`，无告警 |
| `MorphStressTest` GIF | 1 张 `MorphStressTest_glTF.gif`，`distinct_frames = 0`（12 帧逐帧全同） | 3 张（Individuals / TheWave / Pulse），`distinct_frames = 11`（下限 8） |
| `AnimatedMorphCube` GIF | 基线 `efe1c59c406c2706` | **逐字节一致**（`efe1c59c406c2706`，44960 B） |
| `SimpleMorph` GIF | 12 帧 / `distinct_frames = 11` | 12 帧 / `distinct_frames = 11`（不变） |
| `MorphStressTest` 静态五视图 | 基线 PNG | 逐字节一致（首片段在该相位无位移） |

R1 产物：`_ref/r1_runs/20261222-morph-p0/R1`，已并回 `glTF-Sample-Assets/screenshot/snapshot/`；联系表 `contact_sheet.png` 已重生成（静态视图全等，故表内容不变）。

### 11.3 方案前提与代码不符（勘误，均为实测）

1. **「R1 的 GIF 帧时间恒为 0」不成立（对这三个资产）**：`gltf_anim::import_animations` 在判断 `target.property()` **之前**就执行了 `entry.times.extend(...)`（`gltf_anim.rs:303`），于是 weights-only 动画会额外造出一条**全绑定姿态的节点轨**（`MorphStressTest` 的 `animation["Individuals"]` 因此出现在「动画表」里，281 关键帧）。`parse_anim_duration` 正是从这条幻影轨读到 9.33s，所以帧时间本来就不是 0。本次没有删这条幻影轨（P0 要保持行为中性、且它牵动 `entry.animations` 的对外读数），**只把「权重动画行」也认成时长来源**，使幻影轨被移除后（建议 P1 顺手做）R1 仍然拿得到时长。此处是新发现的缺陷，建议登记为 G-11。
2. **`assemble` 的 0 目标口径**（§3 G-05 勘误）与代码仍不一致：`MorphChunk` 只在 `shape_positions` 非空时被推入，所以「有 primitive 但没有 targets」时 `prim_morphs` 为空、`.max()?` 直接返回 `None`，而不是方案说的「空集」。两种结果对 `data.morph` 等价（都为空），故未改代码，仅记录。
3. **§4.6 约定三「`RenderStats::morph_targets_truncated` 与导入期数值必须相等」在渲染层拿不到**：导入期截断到 `MAX_MORPH_TARGETS` 后，`MeshData.morph` 里已经看不到原始目标数。本次只落 `dropped`（走新增的默认方法 `MeshProvider::mesh_morph_dropped`，按 `AssetId` 去重），`targets_truncated` / `instance_overflow` / `table_dropped_shapes` 三个运行期字段留到 P4，届时归属按「导入期决定、运行期复核」写进同一张表。

### 11.4 其他实施偏差

* **细则：目标数不需要「导入网格时顺手收集」**（§8 P0 写的是收集）：`AssetEntry::meshes[i].morph.len()` 就是事实，导入后回算即可，少一个跨函数参数。
* **`MorphTrack` 没走方案 §4.1 的 `MorphChannel` 重构**：P0 只把 `step: bool` 换成 `interp: MorphInterp` 并加两条切线数组，`MorphChannel` 留到 P1 与「每帧分配」一起做（避免一次改动同时动数据模型与导入）。
* **多片段默认值改了行为**：`clip` 未声明时取**第一条**片段（与节点动画 `default_animation()` 同口径），不再是「全部登记、写回顺序撞运气」。`MorphStressTest` 的静态五视图因此与基线逐字节一致（首片段在 `0.25×周期` 处位移为 0），若按旧行为取末片段会变图。
* **`§7.4 C-1` 的「与官方 GIF 平均差 ≤4%」在本仓取景下不可达**：`AnimatedMorphCube` 实测 25.7%（官方 82 帧 / 我们 12 帧，相位对齐后仍差 65.5/255）、`MorphStressTest` 三片段 36.7% / 37.4% / 37.7%，差异来自相机与背景模板而非形变（同一资产修前修后逐字节一致，说明我们的差分本身不抖）。P0 采用的可执行判据是 `distinct_frames`（下限 8）+ 未受影响资产逐字节一致；P5 收口时要么换「同机位重渲官方」的参考，要么把阈值改写为「与基线的相对变化」，不能直接用 4%。
* **`import_animations` 里的幻影轨**（见 11.3-1）会影响 `default_animation()` 的返回值；P3 做片段选择时需要一并处理，否则节点动画与权重片段会出现同名同相位但内容不同的两套实例。
* **C-1 / C-2 的夹具没有走 `scripts/gen_morph_fixtures.py`**：`gltf_morph_anim_import.rs` 直接在测试里拼 `.glb`（8 目标 LINEAR / STEP / CUBICSPLINE 非均匀 / 坏通道），比「Python 生成器 + 落盘夹具」少一份需要同步的二进制。`gen_morph_fixtures.py` 仍留给 C-3（40 目标截断）与 C-5/C-6（实例化 × morph）—— 那几条要落盘给人工复核。
> ※ 本轮更正：C-3 实为「部分 target 缺通道」，`gen_morph_fixtures.py` 已按 P1 批次产 C-3 / C-3q / C-4 / C-5（见 §12.1）；40 目标截断是 C-10、实例化是 C-8，均属 P0/P3 之外的优先级（C-10 已由 `gltf_morph_stats` 的截断计数覆盖一部分）。

---

## 12. P1 实施记录（2026-12-22）

> 与 §11 同体例：只记**已落地的事实**与**方案前提的偏差**。

### 12.1 落地清单

| 项 | 落点 | 提交 |
|---|---|---|
| `MorphChannel`（`node/mesh/times/values[target][key]/in_tangents/out_tangents/interp`）+ `MorphClip{channels}` | 新文件 `crates/r3e-core/src/morph_anim.rs`；`lib.rs` 改导出；`anim.rs` 删 `MorphTrack` / `hermite_scalar`（`MorphAnimInstance` 保留） | `refactor(morph): P1 数据模型…` |
| 采样：线性 / STEP / 逐段 Hermite，端点钳制，形状不自洽整条跳过 | `MorphChannel::{sample, sample_into}`、`MorphClip::{sample_all, track_count, key_count, target_count}` | 同上 |
| glTF 导入按通道聚合（一行时间轴，切线按 target 行） | `gltf_anim::import_morph_animations` + `split_morph_channel` → `WeightRows` | 同上 |
| AIR 轨道按 `(mesh, times, interp)` 聚合成通道，`node = NO_NODE` | `air_morph.rs`（整文件重写） | 同上 |
| dump 文本不变（`N 条权重轨 / M 关键帧`） | `gltf_morph_stats::render_section` 走 `track_count()` / `key_count()` | 同上 |
| core 采样判据 5 条 | `crates/r3e-core/tests/morph_channel.rs` | 同上 |
| 夹具生成器（内嵌 base64 / `--check` 逐字节 / 缺文件非 0） | `scripts/gen_morph_fixtures.py` | `test(morph): P1 自建夹具…` |
| C-3 / C-3q / C-4 / C-5 夹具与判据 | `crates/r3e-asset/tests/fixtures/morph/{partial_channels_3,partial_channels_3_quant,prim_pad_1x2,mismatch_len}.gltf`；`tests/gltf_morph_targets.rs`、`tests/gltf_morph_neg.rs` | 同上 |
| 告警合并：通道丢弃明细进 `stats.notes`，只留 `warn_if_dropped` 一条 | `gltf_morph_stats::record_channel_skipped`、`gltf_anim.rs` | 同上 |
| 测试侧日志捕获（线程本地） | `crates/r3e-asset/tests/common/mod.rs` | 同上 |
| G-11：`entry.times.extend` 移进三个 TRS 分支 | `gltf_anim::import_animations` | `fix(morph): G-11 …` |
| G-11 连带：weights-only 资产不再被骨架门禁挡掉 | `asset_scene_morph::needs_skeleton` + `asset_scene.rs` 调用点 | `fix(morph): G-11 连带…` |

### 12.2 证据数字（修前 → 修后）

| 对象 | 修前 | 修后 |
|---|---|---|
| `MorphStressTest` 的 `entry.animations` | 3 条（各 1 条全绑定姿态的幻影节点轨） | 0 条；权重片段 3 条不变 |
| `MorphStressTest` 的 `morph=…` 探针 | `morph=0/110016f`（G-11 后未修连带时） | `morph=1/110016f`，`inflate=0.206` |
| R1 四个 morph 模型（AnimatedMorphCube / MorphPrimitivesTest / SimpleMorph / MorphStressTest） | `_ref/r1_runs/20261222-morph-p0/R1` | `_ref/r1_runs/20261222-morph-p1/R1`：57 个 PNG/GIF **逐字节一致**（含三份 `__morph_*.gif` 224968 / 275050 / 247239 B） |
| 通道长度不符的告警条数 | 2 条（逐通道 `log::warn!` + 末尾 `warn_if_dropped`） | **1 条**，含 `animation` / `node` / 期望 / 实际四字段 |
| 测试计数 | core 782 / asset 79 / runtime 89 | core 787 / asset 84 / runtime 90（`total` 2669→2671，按各 crate 之和口径） |

R1 复跑命令：`bash scripts/r1_regression.sh -m <Model> 20261222-morph-p1`。本次未重冻 `screenshot/snapshot/`、未重生成联系表——所有静态视图与 GIF 与 P0 基线逐字节相同，重冻不改变任何字节。
> 联系表校验现状（**本轮未触碰该文件**）：`python _ref/verify_contact_sheet.py` 目前在首列比对上报 BoomBox / BoomBoxWithAxes 的 `max/mean` 超阈（`src=screenshot.jpg`），`contact_sheet.png` 的落盘时间 18:15 早于本轮改动，属既有状态；morph 相关行不受影响。要收口需另做一次「官方截图 vs 现行取景」的对齐，不在 P1 范围。
> 已知脚本瑕疵（**非本轮引入**）：`r1_regression.sh` 的收尾核对把 manifest 的 `gif` 一律当成 `{label}.gif`，而 morph 多条片段时实际是 `{label}__morph_{片段}.gif`，于是 MorphStressTest 单模型重跑会以「成功记录的文件缺失」退出（文件本身都在）。P0 那次同样如此，归档不受影响；修脚本不在本轮范围。
> 已修（2026-12-22，`scripts/r1_regression.sh` 收尾核对）：GIF 改为按 manifest 记录的**实际文件名**核对（`{label}__morph_{片段}.gif` 也认），旧格式 manifest 无实名记录时回退 `{label}.gif`；单跑 MorphStressTest 通过，普通模型口径不变。

### 12.3 与原始请求 / 方案前提的差异

1. **P1 的边界**：§8 的 P1 是「core 数据模型」，**不含** `pointer→weights`（§8 把它放在 P2，夹具清单的 C-6 也标 P2）。本轮因此只做数据模型 + P1 优先级夹具（C-3 / C-3q / C-4 / C-5），C-6 与 G-12 未动。
2. **`MorphChannel` 落在新文件而不是 `anim.rs`**：`anim.rs` 原本 768 行、上限 800，塞不进通道聚合与 Hermite；拆成 `morph_anim.rs` 后 `anim.rs` 降到约 640 行。
3. **`MorphTrack` 直接删除、不留别名**（§4.1 的要求）：四个调用点（glTF / AIR / dump / 运行期日志）与两处测试同步改完。
4. **`sample_all` 保留 `(mesh, target, weight)` 薄包装**：`scene/anim.rs` 的写回仍按 `mesh → 节点` 映射，P3 改成按 `channel.node` 直连时才换签名；`MorphChannel::sample_into` 已把「逐帧复用缓冲」的口子留好（§11.4 的欠账）。
5. **`Cubic` 缺切线的处理比旧实现更严**：旧 `MorphTrack::sample` 逐轨退回线性，新模型判「通道不自洽」整条返回 `None`（§4.1「Cubic 缺切线视为非法」）。导入期本来就拒绝这种通道，差异只在手改数据上可见。
6. **AIR 缺 target 时补 0 行**：AIR 的轨道是逐 target 的，通道模型要求目标行连续；缺的下标补 `vec![0.0; keys]`（与 glTF「缺通道补 0」同口径）。旧模型对缺的 target 是「不写」，运行期会保留默认权重；仓内没有这种 AIR 资产，属于可接受的收窄，记录在此。
7. **G-11 是行为变化，且牵出第二个缺陷**：移走 `entry.times.extend` 后 weights-only 资产的 `animations` 变空，而 `asset_scene` 的骨架门禁只看 `animations || skins`，导致 morph 实例整条不登记（R1 三份 GIF 变静态）。已由 `needs_skeleton` 修掉并补判据；两次提交分开，便于回滚定位。
8. **C-3q 实测已绿，因此没有 `#[ignore]`**：基形 POSITION 是 f32、target 是 SHORT normalized 时，`gltf_primitive` 按基形类型落回 gltf crate reader，而 reader 对带 `KHR_mesh_quantization` 的 target accessor 反量化正确（`16384/32767 ≈ 0.500015`，断言 1e-3 通过）。清单里「C-3q 现状必红」的前提**不成立**；G-14 的风险面收窄为「基形本身量化 + target 另一种类型」等 P2 组合，届时再补夹具。

---

## 13. P2 实施记录（2026-12-22，pointer→weights）

> 与 §11 / §12 同体例：只记**已落地的事实**与**方案前提的偏差**。本轮按「先指针、后其余」推进：G-12 与 C-6 / C-6b 已落地，P2 中其余三项（sparse、逐通道类型、`morph_frame_aabb`/C-7）留待下一批，见 §13.4。

### 13.1 落地清单

| 项 | 落点 | 提交 |
|---|---|---|
| 权重动画导入整体搬出 `gltf_anim.rs`（行为中性） | 新文件 `crates/r3e-asset/src/gltf_morph_anim.rs`；`gltf_import.rs` 的 `#[path] mod` 接线 | `refactor(morph): P2 …` |
| `KHR_animation_pointer` → weights（两种寻址） | 新文件 `crates/r3e-asset/src/gltf_morph_pointer.rs`：`/nodes/{n}/weights/{t}` 单节点、`/meshes/{m}/weights/{t}` 按「每个引用该网格的节点」展开；复用 `pointer_from_extras` | `feat(morph): P2 …` |
| 逐节点聚合（`MorphChannel.values` 下标即 target） | `gltf_morph_anim::merge_node_channel`：pointer 按 target 覆盖、未被覆盖的 target 保持 `node.weights ?? mesh.weights` 默认值 | 同上 |
| pointer 优先规则 | pointer 覆盖节点全部 target → 整条 weights 通道丢弃并计入 `channels_skipped`；部分覆盖 → 合并并打一条 warn（不计数） | 同上 |
| 计数出口 | `MorphImportStats::pointer_channels` 按产出的 `(node,target)` 绑定数计；`channels_seen/kept/skipped` 仍按 glTF 通道计 | 同上 |
| C-6 / C-6b 夹具 | `crates/r3e-asset/tests/fixtures/morph/{pointer_weights,pointer_weights_dup}.gltf`；`scripts/gen_morph_fixtures.py --check` 认领 | `test(morph): P2 …` |
| 判据 | `crates/r3e-asset/tests/gltf_morph_pointer.rs`（2 条）；`tests/common/mod.rs` 增加 `infos()`（严格修复器打的是 info，`warnings()` 读不到） | 同上 |

### 13.2 证据数字（修前 → 修后）

| 对象 | 修前（纯搬迁 `31889b8`） | 修后 |
|---|---|---|
| `pointer_weights.gltf` 导入 | `morph_animations = []`、`pointer_channels = 0`、`channels_seen = 0` | 1 条片段 `Ptr` / 2 条聚合通道（node0、node1 各 2 行）/ `pointer_channels = 3` / `dropped = 0` |
| C-6 判据 1（片段数） | `left: 0, right: 1` | 绿（逐值：t=0.5 → node0 `[0.5,0.5]`、node1 `[0,0.5]`；t=1.0 → `[1,0]`、`[0,0]`） |
| `pointer_weights_dup.gltf` | 只剩 base weights 通道（`values = [[0,0],[0,0]]`） | pointer 胜：t=1.0 时 node0 `[1,0]`；`channels_seen/kept/skipped = 3/2/1`，`dropped = 1`，morph 告警恰好 1 条 |
| 严格修复日志 | 已保留 2 条（但无人消费） | 断言「保留 2 个 KHR_animation_pointer 通道」 |
| 测试计数 | `r3e-asset 84`、合计 `3579` | `r3e-asset 311`、合计 `3582` |
| 既有资产 | — | `cargo xtask verify` 全绿；权重通道输出顺序按 glTF 出现序保留，纯 weights 路径逐字段不变 |

> **渲染**：本轮不改变任何既有资产的渲染结果 —— pointer 权重通道在仓内资产中不存在（`AnimationPointerUVs` 的 pointer 全是材质 / UV），而纯 `path="weights"` 路径的通道内容、顺序与插值都保持不变。因此未跑 R1、未重生成联系表；这不是省略门禁，而是「没有渲染结果可回图」。

### 13.3 与方案 / 清单前提不符（实测）

1. **C-6 的 pointer 通道不能写 `node`**：清单写的是 `target {"node":0,"path":"pointer"}`。`gltf-json` 的 `Target.node` 是必填字段，带 `node` 时严格校验报 `path: Invalid value`（不在 `gltf_strict_repair` 的四类可回退错误里），导入直接失败；只有**省掉 `node`** 才会命中 `missing field 'node'` 的占位修复路径。官方 `AnimationPointerUVs` 与扩展规范都不写 `node`，夹具已按此生成。
2. **「3 条 morph 通道」改判为「2 条聚合通道」**：P1 落地的 `MorphChannel` 是「一个节点、共享时间轴、`values[target][key]`」，没有 target 偏移字段；pointer 逐 target 寻址，只能按节点聚合。若强行一条 pointer 一个通道，`sample_all` 会把 target1 的数值写到 target0。判据改为「2 条通道 + 逐 target 行」，`pointer_channels = 3` 仍在（按绑定数）。
3. **`MorphChannel.mesh` 是「本仓 MeshAsset 下标」不是 glTF mesh 下标**：本仓一个节点一份 `MeshAsset`，所以两个节点引用同一 glTF mesh 时，两条通道的 `mesh` 分别是 0 / 1；清单写的「每条 `mesh == 0`」不成立。运行期写回仍按 `mesh_nodes` 查表，P3 改按 `channel.node` 直连后这层差异消失。
4. **严格修复日志的数量是 2 不是 3**：修复器按 glTF 通道计数（`/nodes/0/weights/0` 与 `/meshes/0/weights/1` 共 2 条），展开后的 3 条是导入器的绑定数，两者不是同一个量。
5. **§8 P2「新增 `gltf_morph_stats.rs`」已过期**：该文件在 P0 已落地（§11.1），本轮只补 `pointer_channels` 的消费点，没有新建同义文件。
6. **优先规则的粒度**：清单写「同一 (mesh,target) 以 pointer 为准」。实现按 target 合并：pointer 覆盖该节点**全部** target 时整条 weights 通道丢弃（C-6b 的 `channels_skipped = 1`）；只覆盖一部分时保留 weights 通道的其余行，并打一条 warn。若两种写法时间轴不同，合并后按线性重采样（保留 STEP/Cubic 需要单一时间轴 + 单一插值，模型表达不了），这条路径有显式 warn，不静默。

### 13.4 P2 仍未做的部分（下一批）

| 项 | 现状 / 阻塞 | 落点 |
|---|---|---|
| sparse accessor × morph（G-13） | `gltf_quantization::read_components` 对 sparse-only 仍返回空；`gltf_f64` 仍「按空处理」。清单指定外部资产 `SuzanneMorphSparse`，本机 `glTF-Sample-Assets/Models` 下**不存在**（§7.3 的 B 类，需拉取一次），按「缺资产不许静默跳过」的约定不能先写空跑测试 | `gltf_quantization.rs` / `gltf_f64.rs` + 外部资产用例 |
| 逐通道类型判定（G-14 剩余面） | `gltf_primitive.rs:306-310` 仍只看基形 `POSITION` 的类型；基形 f32 + NORMAL/TANGENT 量化时仍落回 reader | `gltf_primitive.rs` + 一条混合类型夹具 |
| `morph_frame_aabb` / C-7 导入面 | `MeshAsset` 尚无该字段；`frame_aabb` 仍取静止盒（M-09 / G-11 的取景部分） | `asset_types.rs` / `gltf_import.rs` / `skin_morph.glb` |

> 这三项均属 §8 P2 的改动面，但都不影响 G-12 的正确性；按「先指针」的优先级本轮未动，避免在同一提交里同时改稀疏解码、类型判定与取景盒（三者各自的回归面独立）。
>
> **2026-12-22 第二批已全部落地**，实施记录与四处前提勘误见 §14。

---

## 14. P2 第二批实施记录（2026-12-22，sparse / 逐通道 / 取景盒）

三次独立提交，各自一次 `cargo xtask verify` 通过：

| 项 | 提交 | 判据（红 → 绿） |
|---|---|---|
| sparse-only 形变增量（G-13） | `5cee1dbe` | 自建夹具修前 `target.positions` 长度 0 → 修后 4 顶点逐值 ±16384/32767 |
| 逐通道类型判定（G-14 剩余面） | `0f547302` | 混合类型夹具修前 panic（`left: 12 right: 6`）→ 修后逐值反量化 |
| `morph_frame_aabb` + C-7 导入面 | `9e7df554` | 取景盒 == 手算 `(0,0,0)-(1,2,0)` 且 ≠ 静止盒；morph→skin 文本顺序断言 |

### 14.1 落地清单

| 文件 | 改动 |
|---|---|
| `gltf_quantization.rs` | `read_components` 支持「无 `bufferView` + `sparse`」：基础值补 0，再把稀疏覆盖值盖上去；抽出 `read_element` / `overlay_sparse`（越界索引跳过、字节不够即停，不 panic） |
| `gltf_f64.rs` | `Float64Accessor.view` 改 `Option<usize>`、新增 `Float64Sparse`（三组下标摊平成绝对偏移）+ `parse_sparse` / `overlay_sparse`；删掉「带 sparse 只 warn 后返回空」的分支 |
| `gltf_primitive.rs` | `read_morph_targets` 的分流条件从「只看 target POSITION」改成「POSITION / NORMAL / TANGENT 任一非 F32」 |
| `asset_types.rs` | `MeshAsset.morph_frame_aabb: Option<([f32;3],[f32;3])>`，注释写明只用于取景、剔除仍走静止盒 |
| `gltf_morph.rs` | `frame_aabb(data, weights, stats)`：按默认权重 CPU 形变求 AABB 并并进统计（放在换轴 / 蒙皮压缩之后） |
| `gltf_import.rs` | 以结构体字段表达式调用 `frame_aabb`（`gltf_import.rs` 已顶 800 行门禁，不再加局部变量） |
| `gltf_morph_stats.rs` | `frame_aabb` 字段 + `record_frame_aabb`（并集）+ dump 打「形变取景盒」两行；`Eq` 降为 `PartialEq`（含 f32） |
| `r1_modules/geom.rs` | `parse_aabb` 与「形变取景盒」**取并集**（见 14.3-4） |
| `scripts/gen_morph_fixtures.py` | 新增 `add_sparse` 与 3 个夹具：`sparse_quant_1` / `mixed_types_1` / `skin_morph`；`u16` 支持 VEC4、`_dims` 支持 MAT4 |
| `gltf_morph_sparse.rs`（新） | 自建 sparse 夹具 + `SuzanneMorphSparse` 官方资产（缺资产 **panic**，不空跑） |
| `gltf_morph_skin.rs`（新） | 取景盒手算值 / CPU 重算 / dump 行文本 |
| `gltf_morph_targets.rs` | `mixed_types_route_to_raw_decode` |
| `gltf_morph_stats.rs` 单测 | 取景盒并集、dump 行前缀 |
| `morph_shader_parity.rs` | `morph_runs_before_skin`：形变累加在蒙皮矩阵乘之前，且蒙皮吃形变后的切线 |
| `air_import.rs` / `importer.rs` / `fbx_extract.rs` / `asset_scene_tests.rs` | 新字段填 `None`（AIR / FBX 侧不产出，行为不变） |

### 14.2 证据数字（修前 → 修后）

| 对象 | 修前 | 修后 |
|---|---|---|
| `sparse_quant_1.gltf`（sparse-only + SHORT normalized） | `morph.targets[0].positions` 长度 **0**（形状在、数据全丢） | 4 顶点：x = `0 / +0.500015 / 0 / −0.500015`；法线只有 v2 是 `+0.500015`（稀疏下标互不串门） |
| `gltf_f64::parse` 的 sparse-only unit | `contains(0) == false`（parse 直接跳过）+ `read` 打 warn 返回空 | 长度 4，v1 = `(1.5,2.5,3.5)`、v3 = `(-4,5,-6)`、未覆盖项为 0 |
| `mixed_types_1.gltf`（基形 f32，target0 NORMAL、target1 TANGENT 量化） | `gltf` crate reader panic：`assertion failed: left == right (left: 12, right: 6)` | 2 形状；t0 法线 `+0.500015`、t1 切线 `+0.500015`；`targets_seen/kept = 2/2`、`dropped = 0` |
| `SuzanneMorphSparse`（1968 顶点 / `sparse.count = 208`） | 已能正确导入（走 reader，见 14.3-3） | 1 形状 / 1968 顶点 / 位移非零 132 条 / 法线覆盖 208 条 / v381、v1464 逐值 / 默认权重为空 |
| `skin_morph.gltf` | 无该字段，取景 = 静止盒 `(0,0,0)-(1,1,0)` | 取景盒 `(0,0,0)-(1,2,0)`，与 CPU `MorphSet::apply` 重算逐轴一致（1e-6） |
| `SimpleMorph` dump | 只有静止盒（max y = 0.5） | `形变取景盒 max: (1.0000, 1.5000, 0.0000)` |
| R1（4 个 morph 模型，62 个产物） | — | 38 逐字节一致、23 超差（全部是取景放大：SimpleMorph 8、MorphPrimitivesTest 15）；`MorphStressTest` / `AnimatedMorphCube` 默认权重为 0 → 逐字节不变。同 stamp 复跑 SimpleMorph：12/12 文件 SHA-256 一致 |
| 联系表 | — | `1722×28806`、153 模型、首列 153/153 逐像素一致、黑格 0、缺视图 0 → PASS |
| 测试计数 | 上一批记录 `r3e-asset 311` / 合计 `3582` | 实测 `r3e-asset 320` / `r3e-render 707` / 合计 `3592` |
| `verify` | 全绿 | 全绿（fmt / lint-size / check-tests / invariants 等） |

> `tests_baseline.json` 仍是更早的快照（`r3e-asset 84`），本次未回写：该门禁只在「低于快照」时红，当前远高于它；回写属于独立的一批（会把 18 个 crate 的数字一起改）。

### 14.3 与请求 / 方案前提不符（均实测）

1. **资产不在 `glTF-Sample-Assets`**：`api.github.com/repos/KhronosGroup/glTF-Sample-Assets/contents/Models/SuzanneMorphSparse` 返回 404。实际来源是已归档的 `KhronosGroup/glTF-Sample-Models`，路径 `2.0/SuzanneMorphSparse/glTF-Binary/SuzanneMorphSparse.glb`，**82,568 B**（与 §7.3 记录的字节数一致）。已放到 `glTF-Sample-Assets/Models/SuzanneMorphSparse/glTF-Binary/`（该目录在 `.gitignore:27`，不入库）。
2. **它没有 CC0 声明**：目录下没有 `LICENSE` / SPDX，README 只写 “Donated by ousttrue for glTF testing.”。因此只在**本机**作为验证资产使用，不随仓库分发；请求里「CC0」这一条按实测不成立。
3. **这个资产修前就已经是对的**，所以它不能当 G-13 的红→绿判据。§13.4 假设「`SuzanneMorphSparse` 会红」，实测：它的两个 target accessor 全是 F32 → 走 `gltf` crate 的 reader（reader 本身展开 sparse），修前读出 1968 顶点 / 132 非零位移 / 208 条法线覆盖，与稀疏表逐值一致。真正的缺口只存在于**自写解码**路径（量化 / float64 / 任一通道非 F32 时的整形状回退）。因此：官方资产用例保留为真实资产锚点（缺资产即 panic），判别用例改用自建 `sparse_quant_1.gltf` —— 它修前 `target.positions` 长度为 0。
4. **取景盒用并集而不是「优先取它」**：§4.2.7 / §13.4 写「`--dump-asset` 的 aabb 优先取 `frame_aabb`」。实现改为与既有口径（实例 AABB / 蒙皮 AABB / 网格 AABB）**取并集**：蒙皮 AABB 含 IBM 位移、实例 AABB 含铺开范围，整块替换会把这两侧几何裁掉；并集既满足「必须含默认权重形变后的范围」，也不改变无形状资产的像素（不产出行 → `base` 原样返回）。
5. **夹具名 `skin_morph.gltf` 而不是 `.glb`**：仓内夹具生成器只产「嵌入 base64 的 `.gltf`」，同目录 12 个夹具口径一致；为这一个夹具单开 GLB 打包路径不划算，GLB 变体在 R1 资产里另有覆盖。
6. **`lint-size` 800 行门禁的连带改动**：`gltf_import.rs` 原本 862 行（债务白名单），任何新增都会触发「债务上涨」。因此 `morph_frame_aabb` 写成结构体字段表达式（`gltf_morph::frame_aabb` 内部记 stats），并去掉该处的空行与注释，回到 862 行；`asset_scene_tests.rs` 因新字段涨到 802 行，把两处已换行的 `///` 注释合并成一行回到 800 行。两处都不改语义。
7. **`MorphImportStats` 不能再 `derive(Eq)`**：`frame_aabb` 是 f32 元组。降为 `PartialEq` 后，`assert_eq!` 等现有用法不受影响（全仓无 `Eq` 约束的消费点）。

### 14.4 基线状态（2026-12-23 重冻收口）

`_ref/r1_runs/20261222-morph-p2/merged` 的 23 张取景改善图已并入
`glTF-Sample-Assets/screenshot/snapshot/`，之后按「补齐到 HEAD」把同一批暴露出来的
旧代次与资产口径问题一并收口；基线不入库（`.gitignore:27`），只在本地口径上生效。
完整过程见 `R1全资产截图抓取方案.md` §11.7 / §11.8。

| 项 | 实测 |
|---|---|
| 并入范围（morph） | 只换 **23 项**：`SimpleMorph` 8（front/iso/top × glTF/glTF-Embedded + 2 GIF）、`MorphPrimitivesTest` 15（3 变体 × 5 视图），取自 `merged` |
| 基线规模 | 1798 → 1802（+4 来自 12-22 P0 的 `MorphStressTest` 逐片段 GIF）→ **1807 / 154**（替换 4 GIF + 18 PNG 旧代次、新增 `SuzanneMorphSparse` 5 张）→ **1827 / 158**（新增 4 个官方 Scatter 模型的 20 张） |
| 差异性质 | **取景改善，不是渲染修正**：`morph_frame_aabb` 把默认权重形变盒并进 `--dump-asset` 取景盒 → 相机反解距离变大、物体在画幅内重排；着色与几何数据未变，同批 38 项像素逐字节一致（`AnimatedMorphCube` / `MorphStressTest` 默认权重为 0，形变盒与静止盒重合） |
| 覆盖后校验 | `merged` ↔ `snapshot` 逐项 SHA-256 **1802/1802 全等**；补齐批另以 run `20261223-baseline-154` 复核，1827 项 0 不符。旧图留 `screenshot/snapshot.prev-20261223-morph-p2/`（23 张）与 `snapshot.prev-20261223-stale27/`（22 张旧代次） |
| 联系表 | 按 158 模型重生成，1722×29746；`_ref/verify_contact_sheet.py` + `_ref/models_158.txt`：首列 **158/158 逐像素一致**、黑格 0、缺视图 0 → **PASS**（与上一版共同行逐格平均差 0.0000）；`SuzanneMorphSparse` 无官方 screenshot，登记进 `NO_OFFICIAL_MODELS`，占位格仍逐像素校验 |
| 全量复跑 | run `20261223-baseline-158`（HEAD `791a05f9`）：**1827 项 = 逐字节一致 1807 / 容差内 0 / 超差 0 / 新增 0 / 缺失 0 / 错误 0 / 基线不可复现 20**；**本批 23 张全部逐字节一致**；20 项不可复现仍是 `AnimationPointerUVs` / `PotOfCoalsAnimationPointer` 的静态图（并行调度影响相位，最大差 0） |
| 中间态留档 | run `20261223-morph-p2-refreeze`（1807 项）暴露的 4 超差（`IridescentDishWithOlives` / `ScatterPlant` 的 GIF）+ 18 容差内（最大差 1）都是 12-22 14:45 两处渲染修正（`fef9d38b` / `a54b0c04`）**之前**的基线代次，14:35 的局部并入只补了 PNG；已在补齐批替换为 HEAD 产物 |
| 12-23 散射修正（非 morph） | 体积散射按 `pbr.frag:657-691` 重做后，**只换 15 张**（`ScatterAnisotropy` / `ScatterColorAndDensity` / `ScatterStrength` 各 5 视图），基线规模仍 **1827 / 158**；重冻后同 run 复比 15/15 逐字节一致，联系表重生成 PASS。详情见 `R1全资产截图抓取方案.md` §11.9 |

---

## 15. P3~P5 推荐方案与验收设计（2026-12-23）

> 本节回答的不是「还要做什么」，而是**「每项怎么证明做对了」**。§8 的分期只给了改动面与一句验收，落到可执行差三件事：哪些前提已被 P0~P2 改掉、哪些判据现在连入口都没有、无 GPU / 无官方资产时还能验什么。本节按这三件事重排 P3~P5。
>
> 放在本文件而不是单独成文：P3~P5 与 §3 的差距表、§6 的判据、§14 的基线逐条互引，拆出去会立刻产生两份「现状」。append 章节不新增文件，`docs/README.md` 的篇数与索引不用动，`cargo xtask doc-gate` 只管代码写点、不受影响。

### 15.0 一页结论

**判断一：P3 的真正入口不是「多片段叠加播放」，而是「weights-only 资产根本没有 `AnimInstance`」。**
`MorphStressTest` 一类的 `animations` 在 G-11 修完后是**空的**（§12.2），而 `set_anim_clip` / `play_anim` / `stop_anim` / `set_anim_speed` 全部只查 `Scene::animations`（`scene/anim.rs:471-520`、`:576-601`）。所以这三个片段今天既切不动、也停不下 —— 这才是 P3 必须先补的东西，而不是 §3 G-09 写的「多条片段同时写、后写者胜」。

**判断二：32→64 槽不是优先项，而且它有 §8 没写的结构性代价。**
`ShapeSlots.shape` 已是 `u8` 列表（`core/morph.rs:125-258`），所以「加槽」本身是常量事；但位图门面 `shape_mask` / `to_mask` 仍是 `u32`（`morph.rs:169-177`、`:73-99`），第 32 个以上的形状**无法经掩码 API 寻址**，脚本 `morph_mask` 的返回口径也要一起改。再加 `MorphInstance` 尺寸翻倍、`state_hash` 遍历定长数组，这一项的收益（容纳 >32 同时启用的形状）在本机没有任何合法资产能验证。**建议：默认不做；要做则必须单列、且先做「哈希域收窄」。**

**判断三：GIF 判据现在没有任何门禁入口，这比补功能更该先修。**
`scripts/gif_diff.py` 已存在且退出码语义正确（0 通过 / 1 判据不过 / 2 没跑成），但 `scripts/r1_regression.sh` 里 grep `gif_diff` **0 命中**，`cargo xtask` 也没有 `r1-gif` 子命令（`xtask/src/main.rs:48-67`），`verify` 的 11 步全是不需要 GPU 的代码门禁。也就是说 §6.2 / §6.3 定的 GIF 判据**目前只能靠人记得去跑**。

| 批次 | 内容 | 像素预期 | 能否独立验收 | 依赖 |
|---|---|---|---|---|
| **B1** | P3-1 片段选择 + 播放控制同步（含 weights-only 入口） | 零变化 | 是（core / runtime 用例全无 GPU） | 无 |
| **B2** | P3-3 `node_instances` → P3-2 按 `channel.node` 直连 + 反查表 + 去每帧分配 | 对单节点网格逐位不变；实例化资产是修复 | 是（差分 + 分配计数） | B1（同一段写回代码） |
| **B3-1** | P4-1 形变表按形状部分登记 + `morph_table_dropped_shapes` | 零变化 | 是（参数化入口，纯单测） | 无 |
| **B3-2** | P4-2 实例表溢出计数 + P4-3 每帧写裁剪 | 零变化 | 是（纯函数单测）+ 可选探针 | 无 |
| **B4**（可选） | P4-4 32→64 槽 + 哈希域收窄 | 对 ≤32 目标资产零变化 | 是（常量/哈希/72 目标夹具） | 建议先单独做哈希域收窄 |
| **B5** | P5 GIF 门禁 + 文档口径 + 归档 + 基线重冻 | — | 是（人工 + 脚本输出） | 前面全部 |

---

### 15.1 现状校准（与 §3 / §8 的说法不一致处，均为 2026-12-23 实测）

| # | §3 / §8 的说法 | 实测（含位置） | 对方案的影响 |
|---|---|---|---|
| 1 | G-09「未选中的片段仍写权重」 | 已部分修：`asset_scene_morph::pick`（`asset_scene_morph.rs:76-97`）已按 `decl.clip` 选一条、否则取**第一条**；`set_anim_time` 已同步 morph（`scene/anim.rs:526-548`） | 「叠加播放」不再是主要风险；剩下的是**切换与暂停**没接 |
| 2 | §4.3.1「`set_anim_clip` 等同步作用于 morph」 | `play_anim` / `stop_anim` / `set_anim_speed` / `set_anim_looping` / `set_anim_clip` / `set_anim_clip_fade` **只查 `Scene::animations`**（`scene/anim.rs:489-520`、`:576-601`） | B1 的主要改动面 |
| 3 | （§8 未提） | weights-only 资产的 `entry.animations` 为空（G-11 之后），`anim_instance(name)` 恒 `None` → `set_anim_clip(...)` 返回 `false`，morph 片段**无法切换**；`find_anim_clip`（`:618-639`）也依赖 `anim_instance` 存在 | 必须为 morph 单独开切换入口，不能复用 `set_anim_clip` |
| 4 | G-18「`mesh_nodes[mesh]` 只指向第一个实例」 | 准确：`mesh_nodes` 是**拍平的 spawn 序**（`asset_scene.rs:84-146` 每个实例都 push），`mesh_nodes_by_index` 取 `mesh_nodes.get(i)`（`:666-677`）把「mesh 下标」当「拍平序下标」用 | 实例化资产 3 个实例只驱动第 1 个；**每 mesh 恰好 1 节点时恰好正确** → 只拿 `MorphStressTest` 验会假绿 |
| 5 | §11.4「每帧分配留给 P3」 | `MorphClip::sample_all` 每次 `Vec::with_capacity` + 内部 `scratch`（`morph_anim.rs:213-225`）；`scene/anim.rs:201` 每帧再建 `writes`；写回对每条 write 线性扫 `self.morphs`（`:210-217`） | 每帧 ≥3 次分配 + O(片段×目标×实例) |
| 6 | §4.4「槽容量 32→64 只改常量」 | 常量之外还有：`shape_mask_bits` / `to_mask` 是 `u32`（`morph.rs:73-99`、`:169-177`）；`pack_morph_slots` 只装 32 槽（`mesh.rs:84-90`）；`init_new.rs:126/132` 硬编码 `32` / `8`；`instancing.rs:591` 硬编码 `/32` | 64 的改动面比 §4.4 写的大，且掩码是硬约束 |
| 7 | §5「表满整网格丢、实例表满静默」 | 确认：`mesh_cache.rs:442-449` 整网格丢并 warn；`instancing.rs:590-599` 无名额时 `morph_count = 0`，**无计数无日志** | B3 的判据依赖「可数」 |
| 8 | R-3「32→64 会换掉所有 morph 场景的哈希」 | `mix_morph`（`state_hash.rs:576-585`）确实遍历 `weights[32]` + `exclusive[32]`；但 6 个金标场景（`r3e-doc/tests/state_hash.rs:326-339`）里 `morph` 关键字 **0 命中** | 金标不会红；但哈希口径可以从根上收窄，见 §15.8-D |
| 9 | §6.3「新增 `cargo xtask r1-gif` 或登记人工门禁」 | 两者都没做：`gif_diff.py` 无人调用，`xtask` 无子命令 | B5 第一件事 |
| 10 | §6.4「`lint-size` 800 不得突破」 | `asset_scene.rs` 恰好 800（债务登记 813）、`instancing.rs` 875（债务 875）、`frame.rs` 903（债务 903）、`core/morph.rs` 1669（债务 1669） | 这四个文件**净增行数必须为 0**，新逻辑另起文件或等量删行 |

> 结论：**§8 里 P3/P4 的「改动面」仍成立，但优先级要换**——先补入口（B1），再收写回（B2），再让降级可数（B3），容量放最后（B4）。

---

### 15.2 P3 逐项

#### P3-1　片段选择与播放控制同步（B1）

* **目标**：同一资产前缀只保留**一个** morph 实例；该资产的其余权重片段登记为可切换；`play_anim` / `stop_anim` / `set_anim_speed` / `set_anim_looping` / `set_anim_clip` / `set_anim_clip_fade` 与节点动画**同口径**作用于它。
* **改动面**
  * `r3e-runtime/src/asset_scene_morph.rs:26-97`：`register` 改为「登记 1 条实例 + 携带该资产的片段表」；`pick` 保留（只决定默认片段）。
  * `r3e-core/src/anim.rs:442-472`：`MorphAnimInstance` 增 `clip_name: String`（运行期字段，该结构已注明不进序列化 / 不进 `state_hash`）。
  * `r3e-core/src/scene/anim.rs:489-520 / 576-601`：六个控制入口加「同前缀 morph 实例」同步；新增 `Scene::morph_clip_names(prefix)` 与 `Scene::set_morph_clip(instance, name)`。
  * `r3e-script/src/api/anim_morph.rs`：新增 `morph_clips(prefix)` / `set_morph_clip(inst, clip)`（**不要**复用 `set_anim_clip`：它经 `find_anim_clip` → `anim_instance` 解析，weights-only 资产恒 `false`，见 §15.1-3）。
  * 根 `README.md:378-388` 的脚本命令表：P5 统一登记，B1 只在代码注释里写「已实现待登记」。
* **风险**
  * 行为变化（§9 R-1）：显式依赖「多片段叠加」的脚本会只看到一条在写。缓解：`register` 保留 `all_play` 兼容位（默认关），并在文档写明「要叠加请直接 `morph_set`」。
  * 切换语义：**切换时时间归零**（与节点动画换片段同口径），必须写进方法注释，否则「切片段后第一帧跳到相位 0」会被当成回归。
  * 命名冲突：实例名保持 `{prefix}/{clip}` 不变，`set_anim_time` 的前缀同步（`:526-548`）依赖它；不要为了区分 morph 而改前缀。
* **像素影响**：**零**。默认片段仍是 `decl.clip` 或第一条，`MorphStressTest` 的三份 `__morph_*.gif` 与静态五视图应逐字节一致；新行为只在脚本显式调用 `set_morph_clip` 时发生。
* **能否独立验收**：能。全部判据在 core / runtime 层（无 GPU）。

#### P3-2　写回按 `channel.node` 直连 + 反查表 + 去每帧分配（B2 后半）

* **目标**：权重写回不再经「mesh 下标 → 节点」的二手映射；`NodeId → morph 下标` 用反查表；采样与写回复用缓冲，稳态**零分配**。
* **改动面**
  * `r3e-core/src/morph_anim.rs:213-225`：新增 `sample_nodes_into(&self, time, out: &mut Vec<(u32, u32, f32)>)`，返回 `(node, target, weight)`；`mesh` 只留给 AIR 兜底。
  * `r3e-core/src/scene/anim.rs:198-218`：改用复用缓冲 + 反查表；去掉「每条 write 线性扫 `self.morphs`」。
  * `r3e-core/src/scene.rs:305-372`：新增运行期字段（`morph_write_scratch` / `morph_index`），注释写明「不进序列化、不进 `state_hash`」；`Scene` 是 `Debug + Clone`（事务影子快照会克隆），代价可接受但要说明。
* **风险**
  * AIR 资产的 `channel.node` 是 `NO_NODE`（`air_morph.rs` 聚合时置位）→ **必须保留 mesh 兜底分支**，否则 AIR 的 morph 动画会静默停写。用仓内 AIR 夹具回归。
  * 反查表失效时机：`add_morph` / 重绑 / 热重载。最省事的做法是「每帧重建一张小表」（绑定数通常 ≪ 100），不要做增量失效——那是新的 bug 面。
* **像素影响**：对「每 mesh 恰好一个节点」的资产**逐位不变**（用差分测试锁 60 帧 `to_bits`）；实例化资产的差异属于 P3-3 的修复。
* **能否独立验收**：能（差分等价 + 分配计数 + AIR 回归）。

#### P3-3　`node_instances` 收敛（G-18 / C-8，B2 前半）

* **目标**：`EXT_mesh_gpu_instancing` 派生出的**每个**场景节点都被同一条权重动画驱动。
* **改动面**
  * `r3e-runtime/src/asset_scene.rs:84-146`：在保留 `mesh_nodes`（蒙皮 / 行为图 / pointer 的既有口径）之外，另建 `node_instances: Vec<Vec<NodeId>>`（**资产节点下标 → 全部场景节点**）。
  * `asset_scene.rs:666-677`：`mesh_nodes_by_index` 换成 `node_instances`（按 glTF 节点下标，而不是 mesh 下标）。
  * `bind_asset_skins`（`:205-208`）继续用「首个」口径，**不改**——那是蒙皮侧的既有约束（§4.3.3 已定）。
* **风险**：`mesh_nodes` 有 4 处消费者（`asset_graphs` / `asset_pointer_anims` / `bind_asset_skins` / `attach_morph_bindings`）。**不要改它的语义**，只新增一份索引，否则会连带改动 KHR_interactivity 映射与蒙皮绑定的测试。
* **像素影响**：现有 4 个官方 morph 资产无实例化 → **零变化**；`instancing_morph.gltf` 三个方块同步变宽是预期修复。
* **能否独立验收**：能（C-8 的逐节点断言全在 runtime 层，无 GPU）。

---

### 15.3 P4 逐项

#### P4-1　形变表按形状部分登记（B3-1）

* **目标**：表装不下时**丢尾部形状**，不再整网格丢；`morph_table_dropped_shapes` 可数；warn 恰好一条。
* **改动面**：`r3e-render/src/renderer/mesh_cache.rs:429-471`。
  * 拆成「逐形状 append，装不下即停」；`MeshMorph.count` = 实际装入形状数，`base/stride` 保持自洽。
  * **把容量做成参数**：`register_morph_with(data, limit)`，生产入口传 `MAX_MORPH_TABLE_FLOATS`。理由见下 §15.6：不参数化就只能造 7000+ 形状才触发，判据会变成「造不出来的用例」。
  * `RenderStats` 增 `morph_table_dropped_shapes`（`stats.rs:199-232` 段落），`frame.rs` 取 `plan` / `mesh_cache` 的合计。
* **可选**：`MAX_MORPH_TABLE_FLOATS` `1 << 18`（1 MB）→ `1 << 22`（16 MB，§4.3.4）。提容量会让「表满」在生产里几乎不再触发，**因此判据必须走参数化入口**，真实资产只当锚点。
* **风险**：部分登记最容易被写成「按前缀登记 k 个形状，但 `count` 仍写原形状数」→ 着色器 `head + stride * shape` 越界读。判据必须同时钉 `count`、`stride`、表实际长度三者关系。
* **像素影响**：零。`MorphStressTest` 占 110,016 / 262,144 = 42%，本机没有任何资产触发。
* **能否独立验收**：能（纯 CPU 单测）。

#### P4-2　实例表溢出计数与优先级（B3-2）

* **目标**：4096 满时「**权重非零**但没拿到名额」的实例可数、warn 一次；零权重实例不占名额。
* **改动面**
  * `r3e-render/src/renderer/instancing.rs:583-599`（该文件 875 行 = 债务上限，**净增必须 0**）：把「取 offset」抽成纯函数放新文件 `renderer/morph_alloc.rs`。
  * 纯函数签名建议：`reserve(used_slots: usize, capacity: usize, has_nonzero: bool) -> Reserved`（`Reserved { offset: Option<u32>, overflow: u32 }`）。
  * 零权重实例直接 `morph_count = 0`（今天也会因为权重全 0 不产生位移，像素中性）。
* **口径必须写死进注释**：`morph_instance_overflow` = 「权重非零但没拿到名额的实例数」。C-11 的 A=1 / D=0 依赖这一条；另一种口径（凡 `morph_count>0` 就占名额）会让 D 也溢出，两种只能选一。
* **风险**：零权重实例不再占 offset → 后续实例的 `morph_offset` 前移。着色器按本帧写出的 offset 索引，安全；但**跨帧的旧数据残留**要与 P4-3 一起考虑（见下）。
* **像素影响**：零。
* **能否独立验收**：能（纯函数单测）；`inst_4097.glb` 的探针是 GPU 侧复核。

#### P4-3　每帧只写有效前缀（B3-2）

* **目标**：`frame.rs:84-96` 的两次 `write_buffer` 改为按 `len` 写，而不是整缓冲。
* **改动面**：`frame.rs`（903 行 = 债务上限，**净增 0**）；建议抽一句 `morph_upload_bytes(weights_len, slots_len) -> (u64, u64)` 便于断言。
* **风险**：缓冲区尾部残留上一帧数据。安全性来自「本帧用到的 offset 全部 < 本帧列表长度」，必须写进注释，并用「上帧 3 实例、本帧 1 实例」的用例把「不读旧尾」钉住（读回第 2 个槽仍是旧值但不被引用）。
* **像素影响**：零。
* **门禁**：GPU 像素回归 + 结构契约测试（见 §15.6 的说明：GPU 内部写入范围不可直接观测，诚实的做法是「纯函数 + 文本契约」）。

#### P4-4　32→64 槽扩容（B4，**建议默认不做**）

不做或延后的三条理由（§15.1-6 已逐条给位置）：

1. **掩码门面卡在 32 位**：`shape_mask` / `set_shape_mask` / `to_mask` 是 `u32`，第 33~64 个形状无法经掩码 API 开关；`ShapeSlots::insert` 能绕开，但脚本 `morph_mask` 会说谎。要么同批把门面改 `u64`（连带脚本 `int` 口径与 `state_hash`），要么在文档明写「掩码只覆盖前 32 槽」。
2. **收益在本机不可验证**：公开资产最大 8 目标，三方最大 52（`facecap.glb`，许可未确认）。64 槽今天只能靠自建夹具验「不越界」，验不了「真实资产好用」。
3. **连带面比 §4.4 大**：`pack_morph_slots`（`mesh.rs:84-90`）只装 32 槽；`init_new.rs:126/132` 硬编码 `32` / `8`；`instancing.rs:591` 硬编码 `/32`。任一处漏改都会让着色器读到错位的槽（画面会「形变乱掉」而不是报错）。

若拍板要做，**顺序必须是**：

1. 先单独提交「哈希域收窄」（§15.8-D），让后续容量变更不再动哈希；
2. 再提交容量：`core/morph.rs:45-52`、`mesh.rs:24-31`、`shader.wgsl:356`、`init_new.rs`（硬编码换常量）、`instancing.rs`（`/MORPH_SLOT_CAPACITY`）；
3. 同批改判据：C-10 的 `forty_targets.gltf` 从「截断 8」变「截断 0」→ **新增** `seventy_two_targets.gltf`（72 目标、截断 8）并把 40 目标夹具的断言改成「全保留」；两条都写死数字，**禁止**「跟随常量」（那会让判据与实现一起错）。

* **像素影响**：对 `target_count ≤ 32` 的资产**零**（`InstanceRaw` stride 仍是 96 B —— 权重早已在 storage，不在实例属性里，`mesh.rs:99-112`）；只有 >32 目标的资产会用到新槽。

---

### 15.4 P5 逐项

#### P5-1　GIF 判据入口（B5 第一件事）

* **现状**：`scripts/gif_diff.py` 可用（`distinct_frames` / `--phase-align` / 逐帧差 / 缺文件退出 2），但**无调用方**；`xtask` 无 `r1-gif`。
* **推荐**：新增 `cargo xtask gif-diff`，内部 exec `python scripts/gif_diff.py`；参数 `--ours <file|dir>`、`--official <file>`、`--min-distinct 8`；**不进 `verify`**（`verify` 的 11 步必须无 GPU、无 Python 三方依赖，`xtask/src/main.rs:146-208`）；写进 `docs/CI_GPU_RUNNER.md` 的 GPU 作业步骤，缺产物返回 2 → 作业红。
* **备选**：不加子命令，则按 §6.3 的口径登记为**人工门禁**，归档里贴 `gif_diff` 原始输出，无输出视为未验收。
* **判据**：`xtask gif-diff` 自身要有反向自检——给一个不存在的路径必须返回 2（不是 0），给两个相同的 GIF 必须 `distinct_frames == 1` 且判据不过（返回 1）。这两条不需要 GPU。

#### P5-2　文档口径与归档

* 根 `README.md:378-388` 补脚本入口；`docs/README.md` 索引不用改（本节未新增文件）。
* **既存文档债**：`docs/ARCHITECTURE.md` §4.20/§4.21/§5.28 与根 `README` 正文仍写「12 个形状 / 三组 vec4」，代码已是 `MORPH_WEIGHT_GROUPS = 8` → 32（`core/morph.rs:45-52`）；`shader.wgsl:345` 注释也写「一致（12）」而常量是 32。**这与是否做 64 无关，P5 必须一并改。**
* `docs/未完成/glTF剩余未接入项.md`：销 C-7（导入面已落，剩画面判据）。
* `docs/ASSETS.md`：登记 `AnimatedMorphSphere` / `SuzanneMorphSparse` / `facecap` 的来源与许可状态；后两者**当前不可分发**（§7.3 / §14.3-2 已实测）。

#### P5-3　基线重冻与归档

* 新归档写 §15.6 的实测数字；`_ref/r1_runs/<stamp>` 留档。
* 重冻只换「该变的图」，逐项说明为什么变（§14.4 的 23 项就是这么裁定的）。
* `xtask/tests_baseline.json` 统一回写一批（会一次改 18 个 crate 的数字，**单独提交**；当前表远低于实测，只拦「下降」，所以每批只跑 `check-tests` 即可，回写本身不是每批必需）。

---

### 15.5 推荐顺序与分批理由

| 顺序 | 批 | 为什么这个顺序 | 能否独立合入 |
|---|---|---|---|
| 1 | **B1**（P3-1） | 无依赖、像素中性、立刻让 weights-only 资产可切片段；也是 P3 唯一用户可见产出 | 是 |
| 2 | **B2**（P3-3 → P3-2） | **必须先新增索引再改写回**。反过来会先破坏蒙皮那条 `mesh_nodes` 口径；两项可同一提交，但两个测试各自要能红 | 是 |
| 3 | **B3-1**（P4-1） | 单独一批：它改 `MeshMorph.count` 语义，最容易把「无形变」与「部分形变」混起来 | 是 |
| 4 | **B3-2**（P4-2 + P4-3） | 两项共享「溢出/裁剪」这一件事，可以并批：都不改正常路径的行为 | 是 |
| 5 | **B4**（P4-4，可选） | 必须单独：常量 + 着色器 + 缓冲区 + 哈希四处同改，混批会让「像素变了是谁的责任」说不清 | 是 |
| 6 | **B5**（P5） | 必须最后：归档要引用前面全部数字 | 是 |

**必须单独一批的**：P4-4（若做）、`tests_baseline.json` 回写、R1 基线重冻。
**不能合并的**：P4-1 与 P4-4（前者动 `count` 语义，后者动容量常量，两个判据共用一个「截断」概念，合并后失败信息会互相掩盖）。

---

### 15.6 验证矩阵（逐项：断言 / 期望值来源 / 夹具 / 门禁 / 无 GPU / 无官方资产）

> **总原则**：官方资产的数值断言只写**结构量**（片段数、轨数、关键帧数、时长）；**逐值断言一律用自建夹具**——官方资产的数值没有「第二份独立来源」可核对，自建夹具才有「生成器 `EXPECTED` + 测试各写一份」（夹具清单 §1.2 的既有约定）。

| 项 | 数值断言（期望值来源） | 夹具 | 门禁位置 | 无 GPU | 无官方资产 |
|---|---|---|---|---|---|
| P3-1a | `entry.morph_animations.len() == 3`，名字 `Individuals` / `TheWave` / `Pulse`（来源：§2.1 逐 JSON 解析） | `MorphStressTest`（A 类） | `r3e-asset` 测试 | 是 | 否（改用自建 2 片段夹具验同一断言） |
| P3-1b | spawn 后 `scene.morph_anims.len() == 1`；切换片段后**仍是 1**（来源：方案 §4.3.1「每前缀一条」） | 同上 | `r3e-runtime` | 是 | 同上 |
| P3-1c | 切片段后采样值 = 夹具语义表的端点：`t=0 → 0.0`、`t=1 → 1.0`；未切时同一时刻取另一条的值 | 新增 `two_clips.gltf`（2 片段 × 2 键，各写死端点） | `r3e-core` | 是 | 是 |
| P3-1d | 未选中片段**不写权重**：推进 1 s 后 `morph_weight(name, i)` 与推进前相等（来源：语义「只播一条」） | `two_clips.gltf` | `r3e-runtime` | 是 | 是 |
| P3-1e | `distinct_frames ≥ 8`（来源：§6.2 门槛）；相位对齐逐帧差只记录不设阈（§11.4 实测 25.7%~37.7%） | `MorphStressTest` | `xtask gif-diff` / 人工 | 否 | 否 |
| P3-2a | 连续 60 帧、全部目标权重 `to_bits` 全等（旧 mesh 映射 vs 新 node 直连，**差分测试**） | `SimpleMorph` / `MorphPrimitivesTest` | `r3e-core` | 是 | 否（可用自建 `skin_morph` 替） |
| P3-2b | AIR 资产（`node = NO_NODE`）权重仍随时间变化，端点值与 AIR 轨道表一致 | 仓内 AIR 夹具 | `r3e-asset` / `r3e-runtime` | 是 | 是 |
| P3-2c | 稳态 300 帧分配次数 `== 0`（来源：`sample_into` 已声明「逐帧不应反复分配」，`morph_anim.rs:101-103`） | 1 mesh × 8 目标 × 3 通道 | `r3e-core`（计数分配器，见 §15.8-A） | 是 | 是 |
| P3-3a | 3 个网格节点名 `IM` / `IM#1` / `IM#2`；各 1 条 morph 绑定、`target_count == 1` | `instancing_morph.gltf`（C-8） | `r3e-runtime` | 是 | 是 |
| P3-3b | `t=0.5` 三者权重都 `== 0.5`（1e-5）；`t=1.0` 都 `== 1.0` | 同上 | 同上 | 是 | 是 |
| P3-3c | （可选）`t=1` 与 `t=0` 的物件像素数比值 `> 1.15` | 同上 + `scene.json` | `r3e-app`（视觉门控） | 否 | 是 |
| P4-1a | 容量 100 floats、stride 36（4 顶点 × 9）、3 形状 → `count == 2`、表长 `72`、`dropped_shapes == 1`（**算术**：`36×2`） | 单测合成 `MeshData` | `r3e-render` | 是 | 是 |
| P4-1b | 部分登记后 `count × stride ≤` 表长，且所有 `slot < count` 的读偏移都在表内 | 同上 | 同上 | 是 | 是 |
| P4-1c | 告警恰好 1 条，含「请求形状数 / 装入数 / 丢弃数」三个数字 | 同上（日志捕获） | 同上 | 是 | 是 |
| P4-1d | 四个官方 morph 资产 `morph_table_dropped_shapes == 0`；`MorphStressTest` 的 `morph_floats == 110016`（来源：§2.1 的 1528 × 8 × 9） | A 类 | `--dump-asset` / 探针 | dump 是；探针否 | 否 |
| P4-2a | `capacity=2`、3 个非零 → 2 个 offset、`overflow == 1`；第 3 个 `offset == None` | 纯函数单测 | `r3e-render` | 是 | 是 |
| P4-2b | 4096 个零权重 + 1 个非零 → `overflow == 0`（零权重不占名额） | 同上 | 同上 | 是 | 是 |
| P4-2c | 探针 `morph=` / `overflow=`：A=4096/1、B=4096/0、C=1/0、D=0/0（C-11 的表） | `inst_4097.glb` | `r3e-app` | 否 | 是（自建） |
| P4-3a | 写入字节数 == `weights.len() × 4` / `slots.len() × 4`（结构契约） | — | `r3e-render` 契约测试 | 是 | 是 |
| P4-3b | 上帧 3 实例、本帧 1 实例：本帧只写 1 段；第 2 段旧值不被任何 `morph_offset` 引用 | 单测 | `r3e-render` | 是 | 是 |
| P4-3c | 四个 morph 资产 R1 像素逐字节一致 | A 类 | R1 | 否 | 否 |
| P4-4a | `MAX_MORPH_TARGETS == 64`、`MORPH_SLOTS == MORPH_SLOT_CAPACITY`（着色器文本 vs Rust 常量） | — | `morph_shader_parity` | 是 | 是 |
| P4-4b | 32 目标夹具：`morph.len() == 32`、`targets_truncated == 0` | `thirtytwo_targets.gltf` | `r3e-asset` | 是 | 是 |
| P4-4c | 72 目标夹具：`morph.len() == 64`、`targets_truncated == 8`、`dropped() == 8`；40 目标夹具改为「全保留、truncated 0」 | 新增 `seventy_two_targets.gltf` + `forty_targets.gltf` | `r3e-asset` | 是 | 是 |
| P4-4d | 6 个金标场景哈希逐位不变（来源：`state_hash.rs:326-339` 的冻结值）；morph 场景哈希与冻结字面值相等（容量变更时**有意**变红） | — | `r3e-doc` | 是 | 是 |
| P4-4e | 4 个 morph 资产 R1 全等（1802 项基线） | A 类 | R1 | 否 | 否 |
| P5-1a | `gif-diff` 缺文件 → 退出 2；两个相同 GIF → `distinct_frames == 1` 且退出 1 | 任意现存 GIF | `xtask` 自测 | 是 | 是 |
| P5-1b | 三个片段各自 `distinct_frames ≥ 8` 且输出原文贴归档 | `MorphStressTest` | 人工 / GPU 作业 | 否 | 否 |
| P5-2 | 文档与常量一致（`README` / `ARCHITECTURE` / `shader.wgsl` 注释三处均为 32 或均为 64） | — | 人工核对 + 归档贴 diff | 是 | 是 |
| P5-3 | 归档数字 == 实测（`morph_floats` / `distinct_frames` / R1 项数） | — | 人工 | — | — |

> **「无 GPU」一列的边界**：`cargo test` 能跑的都在这一列；`r3e-app` 的四个 morph 像素文件（`morph_deform` 2 / `morph_eight_shapes` 2 / `morph_mask` 3 / `morph_twelve_shapes` 2，共 9 条里 8 条以 `R3E_VISUAL_REGRESSION=1` 为闸门）与 R1 必须 GPU，按 §6.3 登记为「本作业不覆盖」，**不允许默认通过**。

---

### 15.7 不可自动化 / 需要人工判断的部分

| # | 事项 | 为什么不能自动化 | 人工步骤 |
|---|---|---|---|
| 1 | 形变**方向与形状**是否正确 | 官方 GIF 与本仓相机 / 背景不同源，逐帧差不可达（§11.4 实测 25.7%~37.7%）；CPU 只有 `MorphSet::apply` 的单权重参考，没有完整着色路径的参考 | ① `bash scripts/r1_regression.sh -m MorphStressTest <stamp>`；② `python scripts/gif_diff.py --ours <gif> --official <官方.gif> --phase-align` 记录数字；③ 人眼核对 t=0 / 中点 / 末帧的形变方向，结论与截图贴归档 |
| 2 | `facecap.glb` / `SuzanneMorphSparse` 的**许可** | 仓内无 SPDX 声明，属法务判断 | 确认前只在本机用、不写进测试、不入库；P5 在 `docs/ASSETS.md` 记「未入库 / 待确认」 |
| 3 | 64 槽的真实资产验证（>32 形状） | 唯一候选 `facecap.glb` 许可未确认 | 同 #2；许可解决前 C-10 只用自建 40/72 目标夹具 |
| 4 | 帧时间 / 显存验收 | 仓内无每帧计时字段（`stats.rs` 只有计数），数字依赖机器 | 按 §15.8-C 跑 `#[ignore]` 性能用例，600 帧中位数 + 显存占用贴归档；**不作门禁** |
| 5 | 变体切换在编辑器 UI 里的可见性 | 需真窗口与人工点选 | 若有 UI 入口：切 Red/Blue 观察几何不动、材质变（C-9 判据 3 的人工版） |
| 6 | R1 重冻时「哪些图该变」 | 需要判断变化是修复还是回归 | 逐项看 diff，按 §14.4 的方式记录「为什么这 23 项变、其余不变」 |

---

### 15.8 容量与性能类改动的量化口径

#### A. 每帧分配次数

* **现状**每帧至少 3 次分配：`MorphClip::sample_all` 的 `Vec::with_capacity`（`morph_anim.rs:214`）、其内部 `scratch`（`:215`）、`scene/anim.rs:201` 的 `writes`。
* **量化方法**：`r3e-core/tests/morph_alloc.rs` 用 `#[global_allocator]` 计数（只影响该测试二进制），场景为 1 mesh × 8 目标 × 3 通道；跑 300 帧，**热身后 `alloc_count` 必须为 0**。
* **期望值来源**：不是「实现说 0」，而是 `sample_into` 自己的注释口径（`morph_anim.rs:101-103`「逐帧调用不应反复分配」）。所以这条判据在 B2 之前应当是红的（≥3/帧），B2 之后绿。
* **坑**：同函数内 `material_uv_overrides.entry()`（`scene/anim.rs:250-259`）也会分配，测试场景必须不带 UV 动画，否则计数不为 0 属误报。

#### B. 容量与字节（32 vs 64 槽）

| 项 | 32 槽 | 64 槽 | 位置 / 依据 |
|---|---|---|---|
| `morph_weights` 缓冲 | 4096 × 32 × 4 = **524,288 B** | **1,048,576 B** | `init_new.rs:126`（硬编码 32） |
| `morph_slots` 缓冲 | 4096 × 8 × 4 = **131,072 B** | **262,144 B** | `init_new.rs:132`（硬编码 8） |
| `InstanceRaw` | **96 B** | **96 B** | `mesh.rs:99-112`；权重已在 storage，不进实例属性 |
| `ShapeSlots` | **33 B** | **65 B** | `morph.rs:126-130`（`[u8; cap]` + `len: u8`） |
| `MorphInstance` | **≈216 B** | **≈432 B** | `weights[cap]` 4 B + `exclusive[cap]` 1 B + `slots` |
| 形变表 | 262,144 floats = **1 MB** | 同（若提 16 MB 见 P4-1） | `mesh_cache.rs:71` |

**判据写法**：上表每个数字都落成断言（`size_of::<MorphInstance>()`、缓冲常量、`MORPH_SLOT_WORDS × 4`）。容量一改它们就红，逼着同批更新本节与归档——这是「悄悄换容量」唯一可靠的 tripwire。

#### C. 帧时间

* 仓内没有帧计时字段，**不建议**为判据新增每帧计时（会变成「统计字段自己也要验收」）。
* 方法：`#[ignore]` 的 `morph_perf` 用例，600 帧取中位数，同机同场景对比改前 / 改后。压力资产用本机未跟踪的 `assets/vertexcolor_-_morphing_floor.glb`（144 mesh × 每 mesh 2 目标 × 144 条 `weights` 通道，§7.2 已登记；来源与许可**待补**，只在本机跑）。
* 期待结论（定性，写进归档）：采样仍是 O(通道 × 目标)，但**每帧分配归零**、写回从 O(片段 × 目标 × 实例) 降到 O(节点 × 目标)；60 个实例以上时后者开始主导。
* **不入 CI**：机器依赖，只能作为归档证据。

#### D. `state_hash` 的连带影响与消解

1. **现状**：`mix_morph`（`state_hash.rs:576-585`）混入 `mesh_node`、`target_count`、`weights[32]` 全量、`exclusive[32]` 全量。
2. **先确认金标**：6 个金标场景（`r3e-doc/tests/state_hash.rs:326-339`）grep `morph` **0 命中** → 无论容量怎么改，它们**都不该变**。这是门禁级断言，B4 之前先跑一遍留底。
3. **推荐做法（一次性消掉连带）**：先单独提交「哈希域收窄」——只混 `target_count`、`weights[..target_count]`、`exclusive[..target_count]`、`slots.indices()`。效果：
   * 现有 morph 场景哈希**一次性**变化（无金标覆盖 → 代价为零）；
   * 之后 32→64 对 `target_count ≤ 32` 的场景**哈希不变**；
   * 只有 `>32` 目标的场景才会变，而那类资产本机不存在。
4. **若不做收窄**：32→64 会换掉所有带 morph 场景的哈希 → 必须按 §9 R-3 单独提交、重冻、归档写「哈希变更口径」。
5. **反向自检**：一条测试把 `size_of::<MorphInstance>()` 与槽容量写成**字面量**；容量变了它先红，避免「换了哈希却没人知道」。

---

### 15.9 本节明确不做

1. 不做「每实例变体 × morph」的 UI / 脚本入口（C-9 只做场景层防回归）。
2. 不为 GIF 判据引入软渲染替代 GPU（与真机不同源，只会造出新的假绿通道）。
3. 不用真实资产触发「形变表满」（7000+ 形状造不出来），只用参数化入口。
4. 不把 `morph_anims` 并进 `animations`：两者语义、混合规则、事件轨道都不同，合并会重演 G-09。
5. 不把 `MAX_MORPH_TARGETS` 与 `MORPH_SLOT_CAPACITY` 解耦（现在两者相等，`shader.wgsl` 与 `types.rs` 都依赖这一等式；解耦是另一次结构改造）。

---

### 15.10 实施记录：B1 / B2（2026-12-23 落地）

**已落地，两批各自一次提交**（合入前 `cargo xtask verify` 通过；判据全部在 core / runtime 层，不需要 GPU、不需要官方资产）。

| 批 | 改动面（实测行数，2026-12-23） | 判据（测试名） |
|---|---|---|
| **B1** | `scene/anim_play.rs`（新，283 行）/ `scene/anim.rs` 725 / `anim.rs` 681 / `asset_scene_morph.rs` 140 / `api/anim_morph.rs` 337 / `cmd_spec/anim.rs` +2 条 / `capabilities.json`（`commands` 443 → 445、`script_only` 351 → 353、`rpc` 92 不变） | `asset_scene_morph_tests::{weights_only_asset_exposes_switchable_clips, stop_anim_freezes_morph_weights, empty_name_never_resolves_to_morph, register_keeps_one_instance_with_all_clips}` |
| **B2** | `morph_anim.rs` 262（`MorphSample` + `sample_nodes_into`）/ `asset_mesh_nodes.rs`（`record_instances`）/ `asset_scene.rs` 810 / `scene/anim.rs` 写回段 | `morph_writeback::{air_channel_writes_through_mesh_branch, node_channel_takes_precedence_over_mesh_branch, all_instances_of_one_node_are_written}`、`asset_scene_morph_tests::{every_instanced_node_is_driven, node_writeback_is_bit_identical_to_mesh_mapping}`、`morph_alloc::steady_state_writeback_never_allocates`、`scene::anim::morph_writeback_scale_tests::writeback_cost_is_linear_in_writes_not_in_morphs` |

**与本节设计的偏差（3 条，都是「少存一份真源 / 少顶一次行数门禁」）**

1. `MorphAnimInstance` **没有**新增 `clip_name: String`：片段名就是 `clip.name`（另存一份必然漂移），读侧统一走 `MorphAnimInstance::clip_name()`。
2. 六个控制入口没有就地改在 `scene/anim.rs`（改前 692 行，离 800 只差 108；再叠 B2 的写回会顶线），整体搬到新文件 `scene/anim_play.rs`；`anim.rs` 反而降到 725 行。
3. 索引比设计多一份：除 `node_instances`（资产节点 → 场景节点）外另建 `mesh_instances`（mesh → 场景节点）。原因：AIR 的 `NO_NODE` 兜底需要一份**正确**的 mesh 映射，而原来的 `mesh_nodes.get(i)`（拍平序当下标）本身是错的 —— 实例化资产从第 2 个实例起全错位。`mesh_nodes` 的拍平序语义原样保留，4 个既有消费者（行为图 / pointer 动画 / 蒙皮 / morph 兜底）零改动。

**验收口径的两处修正**

* **B1 不用 `distinct_frames ≥ 8`**：P0 的逐片段 GIF 现在就是绿的，它对 B1 零判别力；B1 的判据全部落在行为层（上表：切片段后 `morph_weight` 按片段变化、`stop_anim` 后冻结、`set_morph_clip` 返回 true）。`MorphStressTest` 的三份 GIF 仍属「本作业不覆盖」（§15.6 注），不默认通过。
* **B2 的「写回比较次数下降」不新增统计字段**：改由两条结构量钉住 —— 反查表每帧只重建 `morphs.len()` 项、写回条数 = 采样条数（与 morph 数无关）。144 mesh 压力口径（§7.2 的 `vertexcolor_-_morphing_floor.glb`，本机未入库）实测量化为 `288 写回 × 144 morph = 41,472` 次比较/帧 → `288` 次查表/帧 + `144` 项建表；配套 60 帧 `to_bits` 逐位等价与稳态 0 分配（判定同一条写回路径）。不数 HashMap 内部探测次数：那是实现细节，换哈希器就变。

**未做（按 §15.5 顺序留给后续）**：B3-1 / B3-2 / B4 / B5。根 `README.md` 的脚本命令表与 `docs/ASSETS.md` 的命令表按 §15.2 的口径留到 P5 统一登记 —— `morph_clips` / `set_morph_clip` 目前只在 `cmd_spec/anim.rs` 与 `docs/capabilities.json` 里有登记。

### 15.11 R1 子集回图（2026-12-23，B1/B2 之后像素零变化）

§15.10 只说「判据不需要 GPU」，并**没有**验过渲染面。按 AI_WORKFLOW 的「渲染修正必须回图」，B1/B2 落库后对四个官方 morph 资产各跑一次 R1 抓图 + 与冻结基线比对（本机 GPU 可用，`bash` + `python` 齐备）：

```
bash scripts/r1_regression.sh -m MorphStressTest      # 16 项
bash scripts/r1_regression.sh -m AnimatedMorphCube    # 18 项
bash scripts/r1_regression.sh -m MorphPrimitivesTest  # 15 项
bash scripts/r1_regression.sh -m SimpleMorph          # 12 项
```

| 资产 | 基线项 | 逐字节一致 | 容差内 | **超差** | 错误 | 运行目录（`_ref/r1_runs/`） |
|---|---|---|---|---|---|---|
| MorphStressTest | 16 | 16 | 0 | **0** | 0 | `20261223-121015` |
| AnimatedMorphCube | 18 | 18 | 0 | **0** | 0 | `20261223-121223` |
| MorphPrimitivesTest | 15 | 15 | 0 | **0** | 0 | `20261223-121257` |
| SimpleMorph | 12 | 12 | 0 | **0** | 0 | `20261223-121312` |
| **合计** | **61** | **61** | 0 | **0** | 0 | — |

* 61 项**全部逐字节相等**（不止「容差内」），`基线不可复现` 0 项、`新增` 0 项、`错误` 0 项。
* 61 项里 **11 份是逐片段 GIF**（MorphStressTest 2 变体 × `morph_Individuals`/`morph_Pulse`/`morph_TheWave` = 6，AnimatedMorphCube 3 变体 × 1 = 3，SimpleMorph 2 变体 × 1 = 2；MorphPrimitivesTest 无动画，0）。GIF 逐字节相等才是 B1/B2 的真判据 —— 它走的就是「按片段采样权重 → 每帧写回」这条被改掉的路径；静态 PNG 只覆盖 `pick` 出的那一帧。
* 每次单模型运行的报告里 `缺失 1784~1790` 是**子集运行的固有噪声**（基线其余 153 个模型本轮没抓，§11.4 同一现象），对应本模型的基线项数是 `1802 - 缺失 = 16/18/15/12`，与本模型基线文件数逐一相等，即**没有漏项**。
* 结论：B1（实例字段 + 片段选择）与 B2（写回改 `channel.node` 直连 + 反查表）在四个官方 morph 资产上**像素零变化**，与 §15.10 的 60 帧 `to_bits` 逐位等价互为印证。基线**未重冻**（无需，`snapshot/` 仍是 `20261223-morph-p2` 那份）。

复现方式与上面四条命令逐字相同；单次约 1~2 分钟（含 `cargo build` 与 1802 项比对）。

## 15.12 B3 / B4 实施记录（2026-12-23）

按「B3 先、B4 后」一次做完，四次提交按语义拆开：

| 提交 | 内容 |
| --- | --- |
| `B3-1` | 形变表按形状部分登记；`RenderStats::morph_table_dropped_shapes` |
| `B3-2` | 实例表溢出计数；每帧只写本帧前缀（`morph_alloc` 纯函数 + 文本契约） |
| `B4` ① | `state_hash` 哈希域收窄（先单独提交，红/绿边界清楚） |
| `B4` ② | 槽数 32 → 64（单一常量贯穿），掩码门面 `u32` → `u64` |

### 15.12.1 B3-1：表满时按形状部分登记

`MeshCache::register_morph` 拆成薄壳 + `register_morph_with(data, limit)`。容量做成参数
不是 API 洁癖，而是让判据可写：真实资产要 7000+ 形状才触发表满，只有「容量设小值、
纯算术推数」的用例才分得清「部分登记做对了」和「只是没报错」。

口径：

* `room = (limit - 表长) / stride`，`count = min(请求数, room)`；**不足一个形状 = 装不下任何形状**（`room == 0` → 无形变）。
* `MeshMorph.count` 写 **count**（装入数）。写成请求数会让着色器 `head + stride * shape` 越过表尾读 —— 画面乱而不崩，正是最难查的一类。
* 丢弃数累计到 `morph_table_dropped_shapes`（运行期，**不按资产去重**），与导入期的 `morph_dropped` 是两个量，不得相加。
* 丢弃时一条告警，含「请求 / 装入 / 丢弃」三个数字。
* `max_displacements` 只算装进表的形状（没装进去的形状着色器读不到，给它算余量等于虚报 AABB）。

判据（`crates/r3e-render/src/renderer/tests.rs`）：

| 用例 | 数字从哪来 | 能区分什么 |
| --- | --- | --- |
| `table_capacity_registers_as_many_shapes_as_fit` | 容量 100、stride = 4×9 = 36、3 形状 → **count 2 / 表长 72 / 丢弃 1** | 写成 3 或整份拒绝都会红 |
| `table_without_room_for_one_shape_drops_the_whole_mesh` | 容量 107、已占 72、stride 36 → room 0 | 表不扩容、版本号不动、丢弃数照记 |
| `partial_registration_keeps_earlier_meshes_intact` | 首个网格 18 floats + 第二份只装 1 段 | 首段增量没被覆盖、`base` 接在后面 |

### 15.12.2 B3-2：实例表溢出计数 + 每帧写前缀

新增 `renderer/morph_alloc.rs`（纯函数 + 单测），因为 `instancing.rs` 与 `frame.rs`
都贴着行数债务上限，判据放在里面会挤掉实现的可读性。

* `reserve(used, capacity, has_nonzero)`：**零权重不占名额、不算溢出**；非零且 `used == capacity` 才 `overflow`。旧实现在表满时静默把 `morph_count` 归 0，现在进 `RenderStats::morph_instance_overflow` 并有一条 `log::warn!`（每帧最多一条）。
* `upload_words(instances)`：每帧写入量 = 实例数 × 槽数，不按缓冲容量。

**与方案不符的一处，如实记录**：P4-3 假设 `frame.rs` 的两处 `write_buffer` 写的是「整缓冲」。
实测并非如此 —— `morph_instance_weights` / `morph_instance_slots` 是每帧 `clear()` 后按实例
`extend` 的 `Vec`，`write_buffer(cast_slice(&vec))` 本来就只有前缀。所以这里没有「改成按 len 写」
可以改，改成按 `[..words]` 切片只是把口径写死。真正的价值在那条判据上：

* `third_nonzero_instance_overflows_and_gets_no_offset`（容量 2、3 个非零）；
* `zero_weight_instances_never_take_a_slot`（4096 个零权重 + 1 个非零 → 溢出 0）；
* `residual_tail_from_previous_frame_is_never_referenced`（上帧 3 实例、本帧 1 实例：写入量 = 1 段，本帧所有 offset < 本帧实例数，第 2 段旧值不可能被引用）；
* `frame_writes_only_the_used_prefix`：GPU 写入范围不可直接观测，用**文本契约**钉接线（`frame.rs` 必须出现 `upload_words(` 与 `[..weight_words]`，且不得出现整段 `cast_slice(&self.morph_instance_weights)`）。

行数：`instancing.rs` 875 → **870**，`frame.rs` 903 → **902**（白名单同步收紧），`core/morph.rs` 1669 → **1665**。

### 15.12.3 B4 ①：state_hash 哈希域收窄

`mix_morph` 从「遍历定长 32 权重 + 32 互斥组」收窄成
`mesh_node → target_count → weights[..tc] → exclusive[..tc] → slots.indices()`。

* 这是一次性口径变更：**所有带 morph 的场景哈希变一次**；之后槽容量再涨（只要 `target_count` 不变）哈希不再变。
* 6 个金标场景（`docs/未完成/state_hash_*` 那套）**实测不含 morph**，冻结值仍是 61 项逐字节一致；`cargo xtask replay` 600 帧两次运行 `final=385482eb033d2964` 完全一致（replay 不加载资产，也不受容量影响）。
* **比指令多混了 `exclusive[..tc]`**，理由：互斥组直接决定「同一组里谁压过谁」，是渲染可见状态；把它从哈希域里删掉会让「只改互斥组」的场景世界哈希不变，属于**假绿**。§15.8-D 的原意也是「收窄到前 N 个」而不是「删掉」。
* 顺带补上一个旧缺口：掩码（槽列表）以前**完全不进哈希**，改掩码不改哈希。
* `crates/r3e-core/tests/morph_capacity.rs` 把 `size_of::<MorphInstance>()` 与槽容量都钉成**字面量**（216 → 408、32 → 64），容量一改先红。

### 15.12.4 B4 ②：槽数 32 → 64，单一常量贯穿

单一真源是 `r3e_core::MORPH_WEIGHT_GROUPS = 16` → `MAX_MORPH_TARGETS = 64` →
`MORPH_SLOT_CAPACITY = 64`。下游全部由它推出来，不再有手抄数字：

| 位置 | 改法 |
| --- | --- |
| `shader.wgsl` `MORPH_SLOTS` | `32u` → `64u`（`morph_shader_parity` 逐字比对 Rust 常量，漏改直接红） |
| `mesh.rs` `MORPH_SLOT_ATTR_WORDS` | 由 `= 8` 改成 `= MORPH_SLOT_WORDS`（= 16）；B4 起它只是 storage 步长，不再是「vec4 属性占位」 |
| `MorphUpload.slots` | `[u32; MORPH_SLOT_ATTR_WORDS]` 自动跟到 16 字；`[f32; 64]` 超出数组 `Default` 的 32 上限，`Default` 改为手写 |
| `init_new.rs` | 权重缓冲 `4096 × MORPH_SLOT_CAPACITY × 4` = 1 MiB，序号缓冲 `4096 × MORPH_SLOT_ATTR_WORDS × 4` = 256 KiB |
| `instancing.rs` | `/ 32` → `/ r3e_core::MORPH_SLOT_CAPACITY`（已在 B3-2 一并落地） |
| `pack_morph_slots` | 未改逻辑，按新字数填满 16 字；单测的期望数组改成 `[0u32; 15]` / `const` 构造，不再手抄 8 个 0 |

**掩码门面的选择：扩到 `u64`，并让脚本侧「明确表达不了」而不是静默丢位。**
理由：`ShapeSlots` / `shape_mask` / `to_mask` 是公开门面，槽容量 64 时若仍用 `u32`，
第 33+ 槽经掩码永远关不掉 —— API 说谎。选 `u64` 是因为它与 64 槽**等宽**，`to_mask`
不再需要「超过 32 就丢」的分支。脚本层是 `i64`，所以：

* `morph_mask_set(name, mask)` 接受 `0..=i64::MAX`（覆盖槽 0..62）；**越界位整次拒绝**：
  出现 ≥ 实例形状数的位就报带原因的脚本错误、掩码保持原样（见 §15.12.6）；
* `morph_mask(name)` 在第 63 槽启用时返回 **-2**（明确的「超出脚本可表达范围」），
  不再与「没有绑定 = -1」混淆，也不再静默截断；
* 槽 63 的一等入口是 `morph_show` / `morph_visible`（逐形状开关，与位宽无关）。

判据（`crates/r3e-core/tests/morph_capacity.rs`）：

* `slot_capacity_is_derived_from_one_constant`：16 组 / 64 形状 / 64 槽（三个字面量）；
* `morph_instance_size_is_frozen_by_literal`：**408 B**；
* `mask_facade_addresses_slots_beyond_32`：默认掩码 = `u64::MAX`（不是 `u32::MAX`）；`1<<33 | 1<<40 | 1<<63` 写进去能原样折回、`active_shapes == [33, 40, 63]`；`ShapeSlots` 删/加第 45 槽后 `to_mask` 对应位跟着变 —— 这三条在旧 `u32` 门面下**必然红**，所以能区分「扩了」和「只是没报错」。

### 15.12.6 掩码越界：从「静默裁剪」改成「整次拒绝」（B4 修订）

初版把 `morph_mask_set("face", 2^32)` 的语义放宽成「合法位、对 2 形状网格被裁成 0」。
**这是错的**：静默裁掉高位与「门面只覆盖前 32 槽」是同一类 API 说谎 —— 调用方拿到一个
看起来成功的返回值，以为掩码写上了。改成：

* `MorphInstance::set_shape_mask(mask) -> Result<u64, MaskSetError>`：`mask & !shape_mask_bits(target_count)` 非 0 就返回
  `Err(OutOfRange { excess, shapes })`，**状态不动**；`Display` 给出「越界的是哪些位、这个实例几个形状」。
  实现与判据单独放在 `crates/r3e-core/src/morph_mask.rs`（`morph.rs` 贴着行数债务上限，`1665 → 1663`）；
* `Scene::set_morph_mask_by_name` → `Result<u64, MaskSetError>`（`NoBinding` / `OutOfRange`）；
* 脚本 `morph_mask_set` → `Result<i64, Box<EvalAltResult>>`：成功返回生效值、没有绑定返回 `-1`（旧口径），
  越界抛运行期错误 `morph_mask_set(\`face\`)：掩码越界：位 0xfffc 超出形状数 2（可用位 0..2）`；
* 其余不变：负数掩码仍返回 `-1`；第 63 槽仍走 `morph_show`；`morph_mask` 仍返回 `-2`。

判据（能区分「修对了」与「只是没报错」）：

| 层 | 用例 | 钉住什么 |
| --- | --- | --- |
| core | `mask_bits_are_clipped_to_target_count` | `u64::MAX` 写 3 形状实例 → `Err(OutOfRange{excess: !0b111, shapes: 3})`，且读回掩码等于写前 |
| core | `scene_mask_write_rejects_out_of_range_bits` | 场景层同样整次拒绝，范围内写（`0b101`）正常回显 |
| script | `script_mask_write_rejects_out_of_range_bits` | 错误文本含「掩码越界」+「形状数 2」；两次越界写后 `morph_mask` 仍是旧值 |
| script | `script_mask_rejects_bad_arguments_without_touching_scene` | `2^32` 在 2 形状实例上是**错误**（不是返回 0），场景不被污染 |
| app | `mask_write_in_range_reaches_the_device_unchanged` | 范围内的 255 一路到设备侧不变形（错误路径产生不了截图日志，越界语义由上面三条钉住） |

连带改动：`r3e-app/tests/fixtures/morph_mask/mask_clip.rhai` 由写 `65535` 改成写 `255`
（旧的写法现在会抛错、拿不到截图日志）；`README` / `ARCHITECTURE` 里「返回裁剪后生效值」的表述同步改掉。


### 15.12.5 没做的与遗留

* §15.6 的 C-10 / C-11（40 目标截断夹具、`inst_4097.glb`）**本批没做**：仓库里没有这两个夹具，
  造它们属于「先造资产再验」，与本批「改容量与降级路径」不是一件事。B3-1 / B3-2 的判据已用
  参数化入口覆盖了同样的降级分支。
* 像素判据：B3/B4 都不改「权重 → 顶点」的算术（只改容量与降级路径），R1 四个官方 morph 资产
  本批改动后重跑仍是 **61 项逐字节一致**（`_ref/r1_runs/` 下 `20261223-131215` MorphStressTest 16 /
  `20261223-131417` AnimatedMorphCube 18 / `20261223-131500` MorphPrimitivesTest 15 /
  `20261223-131113` SimpleMorph 12；超差 0、新增 0、错误 0，与 §15.11 的表逐行相同）。
* `MORPH_SLOT_CAPACITY > 64` 会把门面重新变成「部分可表达」，`mask_facade_round_trips_through_slots`
  的 `const {}` 断言会先炸 —— 届时该改用 `active_shapes()` 或位集门面，别直接把数字改大。

---

## 15.13 B5 收尾：GIF 判据进门禁、口径统一、C-10 / C-11 登记（2026-12-23）

> 对应 §15.4 的 P5-1 / P5-2。**不含 P5-3（基线重冻）**：那部分等用户确认收口口径，
> `glTF-Sample-Assets/screenshot/snapshot/` 未动，仍是 `20261223-morph-p2` 那份。

### 15.13.1 选了「新增 `cargo xtask gif-diff`」，不选「人工门禁」

三条理由，按重要性：

1. **人工门禁在这条链上已被证明失效**：`scripts/gif_diff.py` 从 P0 写到现在**零调用方**
   （`scripts/r1_regression.sh` 里 grep 不到一次），§6.3 写的「缺产物返回 2」没有任何执行点。
   再补一行「请记得手动跑」，等于把同一个缺陷原样留在原地。
2. **只有可执行入口表达得了「skip ≠ pass」**：子命令缺产物返回 **2**，能接进 GPU 作业；
   人工门禁在 CI 里不可表达，「跳过」与「通过」长得一模一样（§6.3 假绿通道第 2 条）。
3. **成本可接受**：**不进 `verify`**（那 11 步必须无 GPU、无 Python 三方依赖），只在 R1 之后加一步；
   xtask 不新增任何 Rust 依赖 —— 它 exec 的仍是 `scripts/gif_diff.py`。

行为口径（`xtask/src/gif_diff.rs`）：

* `--ours <file|dir>`：目录递归取全部 `.gif`；`--min-distinct` 默认 **8**（§6.2 门槛），传 `0` 关掉；
* `--official` 只允许配单个 `--ours`（多份时无法确定谁对谁，直接 2）；
* 退出码 `0` 通过 / `1` 判据不通过 / `2` 没跑成，与脚本同义；**目录里只要有一份读不出就整体 2**；
* `--self-test` 用 PIL 现场合成 GIF，钉住「缺文件 = 2 / 冻住 = 1 / 正常 = 0」，
  不需要 GPU、官方资产或任何仓库产物。

实测（本机 `_ref/r1_runs/20261223-*`，四个官方 morph 资产共 **11 份** GIF）：全部
`frames = 12` / `distinct_frames = 11`，11/11 过 `--min-distinct 8`；
`MorphStressTest` 一次 `--ours <模型目录>` 得到「通过 6 / 不通过 0 / 没跑成 0」。
「冻住」通道由 `--self-test` 的三帧全同 GIF 钉住（`distinct_frames = 0` → 退出 1），
「只剩一对相邻帧不同」是 `distinct_frames = 1` → 退出 1（§15.6 P5-1a 的那条）。

接线位置写进 `docs/CI_GPU_RUNNER.md` 第 8 节：GPU 作业在 R1 之后跑，缺产物拿到 2 → 作业红；
归档贴原始输出（帧数 / `distinct_frames` / 逐帧差），**没有输出视为未验收**。

### 15.13.2 文档与代码注释口径统一（实测漂移，逐处）

原则：**历史扩展段保留当时的值，当前契约一律写 64 槽 / 96 B**；两者混在一句里的补「B4 起」限定。

| 位置 | 修前（漂移） | 修后 |
|---|---|---|
| `shader.wgsl` storage 绑定注释 | 「per-instance 32 slot weights … 8 slot-index words」 | 64 槽 + 16 个序号字 |
| `shader.wgsl` `morph_accumulate` / `morph_slot_shape` 注释 | 「累加 8 个形状」「静态展开的 12 段代码」 | 按 `morph_count` 循环；「静态展开的槽代码」 |
| `shader.wgsl` `VsIn` 尾部 | 仍声明 location 12..15 的权重 / 序号（B4 已删） | 换成「权重与序号在 storage」的说明 |
| `mesh.rs` `InstanceRaw` 文档 | 「总长 = 96 + 16 × 组数 + …」→ 112 / 128 / 132 / 148 / **160** | 96 B = model64 + color16 + meta16；旧值标注为历史口径 |
| `mesh.rs` `ATTRIBUTES` 文档 | 「12 起每组权重一格」「15 = 形状序号」 | 5..=10 六条；12..=15 是历史空位 |
| `core/morph.rs` `MORPH_WEIGHT_GROUPS` | 「权重按 `vec4` 一组进顶点属性，加一组涨 16 字节」 | 权重 / 序号在 storage，`InstanceRaw` 恒 96 B |
| `instance_upload_contract.rs` | 160 B + 属性布局的旧账 | 96 B + 「B4 搬进 storage」 |
| `instance_upload.rs` / `upload_staging.rs` / `renderer/upload.rs` | `InstanceRaw` 112 B | 96 B |
| `mesh_cache.rs` | 「每实例权重是 `MORPH_WEIGHT_GROUPS` 组 `vec4`」 | 只取前 `MAX_MORPH_TARGETS` |
| `ARCHITECTURE` §4.20 / §5.1 / §5.28 / §5.29 / §6 / §11 | 12 形状、三组 `vec4`、160 B、148 B 影子 | 64 槽、96 B；§5.29 开头加 B4 对照表，历史算法保留 |
| `README` 脚本表 / §10.3 / §12 / 构建命令块 | 12 形状、`index 0..3`、148 B 影子 | 64、`0..63`、96 B；构建块登记 `cargo xtask gif-diff` |
| `ASSETS` §14 | 「每实例上限 12 个形状（三组 `vec4`）」 | 12 → 64（B4），权重 / 序号在 storage |

自查时顺带发现的同类漂移一并修了：`InstanceRaw` 的 **112 B** 在 `instance_upload.rs`、
`upload_staging.rs`、`renderer/upload.rs` 三处注释里都存在（B4 后实测 96 B），
`mesh_cache.rs` 还把「权重是 8 组 `attr`」当成现状。§5.29 的 `MORPH_SLOT_LOCATION_BASE` /
`MORPH_SLOT_OFFSET` 已随属性删除，原文加了删除标记而不是删段 —— 那份推导仍是「为什么这样设计」的证据。

### 15.13.3 B1 ~ B4 实测结论（汇总，供归档引用）

| 批 | 实测结论 | 证据 |
|---|---|---|
| B1（片段选择 + 播放控制） | 四个官方 morph 资产 R1 **61 项逐字节一致**（其中 11 份是逐片段 GIF）；weights-only 资产可切片段、`stop_anim` 冻结、空片段名不解析 | §15.10 / §15.11（`_ref/r1_runs/20261223-1210~1213`） |
| B2（写回按 `channel.node` 直连） | 60 帧全部目标权重 `to_bits` 与旧 mesh 映射**逐位等价**；144 mesh 压力口径写回从 41,472 次比较/帧降到 288 次查表 + 144 项建表；稳态 **0 分配** | §15.10、`morph_writeback::*` / `morph_alloc::steady_state_writeback_never_allocates` |
| B3-1（表满按形状部分登记） | 容量 100 / stride 36 / 3 形状 → `count 2`、表长 `72`、丢弃 `1`；容量 107 已占 72 → room 0、整网格无形变、丢弃照记 | §15.12.1（`r3e-render/renderer/tests.rs`） |
| B3-2（instance 溢出 + 每帧写前缀） | 容量 2 / 3 个非零 → `overflow 1`、第 3 个 `offset == None`；4096 个零权重 + 1 非零 → `overflow 0`；写入量 = 实例数 × 槽数 | §15.12.2（`morph_alloc`） |
| B4（32 → 64 槽） | `MORPH_WEIGHT_GROUPS 16` / `MAX_MORPH_TARGETS 64` / `MORPH_SLOT_CAPACITY 64` 三个字面量对得上；`InstanceRaw` 仍 **96 B**；`morph_weights` 缓冲 1,048,576 B、`morph_slots` 262,144 B；掩码门面 `u64` 能原样折回 `1<<33` / `1<<40` / `1<<63` 三个位；6 个金标场景哈希逐位不变 | §15.12.3 / §15.12.4 / §15.12.6（`morph_capacity`） |
| B3 + B4 回图 | 四个官方 morph 资产再跑 R1，仍是 **61 项逐字节一致**（`20261223-131215` / `131417` / `131500` / `131113`），超差 0 / 新增 0 / 错误 0 | §15.12.5 |
| B5（本轮） | GIF 判据 11/11 过 `--min-distinct 8`（12 帧 / distinct 11）；`--self-test` 5 项全过；`cargo xtask verify` 全绿 | 本节 15.13.1 / 15.13.4 |

### 15.13.4 C-10 / C-11：夹具未造，但降级路径已被参数化容量判据覆盖

两条夹具（`forty_targets.gltf` / `inst_4097.glb`）**本轮仍未造**，理由与 §15.12.5 相同：
它们是「先造资产再验」，与 B3/B4「改容量与降级路径」不是一件事。覆盖情况分开说清楚：

| 项 | 未造的部分 | 已被什么覆盖 | 剩余风险 |
|---|---|---|---|
| C-10（>32 目标截断） | 真实 40 / 72 目标资产的端到端导入 | **B3-1** 的 `register_morph_with(data, limit)`：容量 100 / 107 的纯算术用例把「装得下 k 个就装 k 个、`count` 写 k、丢弃计数」逐条钉住；**B4** 的 `morph_capacity` 把 64 槽常量与「组数 × 4」的关系钉死 | 没有资产级证据证明「72 目标的通道仍能导入、只有形状被截」——但导入期截断（`gltf_morph.rs`）与运行期登记是两条独立路径，前者已有 C-1/C-3 的通道用例覆盖 |
| C-11（实例表 4097） | 4097 实例的端到端探针（`morph=` / `overflow=` 四个脚本） | **B3-2** 的 `morph_alloc::reserve` 纯函数：容量 2 / 3 个非零 → overflow 1；4096 零权重 + 1 非零 → 0；口径「权重非零才占名额」写进文本契约 | 缺「真 4096 实例 + 第 4097 个被挤掉」的接线验证；探针字段 `RenderStats::morph_instance_overflow` 已在 B3-2 落地 |

**B4 让 C-10 的数字口径变了**（造夹具时必须按新口径写，别照抄方案 §7.4 的旧表）：

* 40 目标：B4 起 `morph.len() == 40`、`targets_truncated == 0`（旧口径的「截断 8」只适用于 32 槽时代）；
* 要验「截断」应造 **72 目标**：`morph.len() == 64`、`targets_truncated == 8`、`dropped() == 8`；
* 两条都写死数字，**禁止**「跟随 `MAX_MORPH_TARGETS`」—— 那会让判据与实现一起错。








