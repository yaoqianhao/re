# GIF 动画修复 · 方案 C（统一节点树）备选归档

> 日期：2026-12-09
> 性质：**备选方案，未实施，暂不排期**
> 关联问题：R1 抓取输出的 13 个 GIF 中，9 个虽编码合法但 12 帧完全相同（看起来"不能播放"）
> 决策：方案 B+A 已于 2026-12-09 实施（提交 da19691），R1 GIF 正常播放 9→12；方案 C 作为装配架构正统化改造单独归档，待需要时启用

---

## 0. 为什么归档这份文档

在诊断 GIF 静止问题时，提出过三条修复路线：

| 方案 | 核心 | 处置 |
|---|---|---|
| A | 只修实例根命名冲突 | 作为辅助，随 B 一起实施 |
| B | 无蒙皮节点动画网格挂骨架树 | **已实施**（da19691，网格 TRS 归单位，动画自动跟随） |
| C | 统一节点命名与树结构 | **本文件归档**：架构最正确，但改动面大，作为独立重构备选 |

C 没有被采纳不是因为它错，而是因为它是"架构正统化"而非"修 bug"，应独立排期并带完整回归，不适合夹在"修 GIF"的需求里顺手做。

---

## 1. 问题回顾：GIF 为什么静止

### 1.1 现象

- GIF 文件本身合法：GIF89a、12 帧、`NETSCAPE2.0` 无限循环、每帧 100ms、trailer 完整。
- 逐帧解码后，`AnimatedCube`/`AnimatedColorsCube`/`BoxAnimated`/`AnimatedMorphCube`/`InterpolationTest`/`CesiumMilkTruck`/`SimpleSkin` 等的 `distinct_frames = 1`（12 帧完全相同）。
- 实测 `--capture-after` 从 3 帧加到 300 帧（~5 秒，dt 正常 16ms），截图 MD5 不变 → 不是时间太短，是动画根本没驱动可见节点。

### 1.2 两个独立根因

**根因①：动画绑定目标是隐藏骨架节点**

`spawn_asset_anim`（asset_scene.rs L617–627）把动画轨道绑定到 `ids`（骨架节点树），这些节点 `mesh: None, visible: false`（L482–494）。可见网格节点是**另一批节点**，`parent: None`（L177），与骨架树没有图关系。

- **有蒙皮**模型：骨架 → `SkinInstance` → 网格顶点变形，所以能动（BrainStem/RiggedSimple/RiggedFigure/CesiumMan 的 `distinct_frames=12`）。
- **无蒙皮**模型：骨架动、网格不动，GIF 静止。

**根因②：实例根与网格节点撞名**

- 网格节点名 = `mesh.node_path`（L135–143），AnimatedCube 的 node_path 就是 `AnimatedCube`。
- 实例根名 = `file_stem`（L412–429），也是 `AnimatedCube`。
- prefix 去重循环（L418–426）只查 `find_all("{p}/")`（带斜杠），漏掉裸名占用 → 实例根 spawn 失败（L445）→ `return None` → 动画实例压根没注册。

只有 `file_stem == node_path` 的模型中招，这解释了为什么"部分" GIF 静止。

---

## 2. 当前采用的 B+A 方案（对照基准）

- **B**：给 `spawn_asset_anim` 传 `mesh_nodes`，无蒙皮时按 `track.node_path` 匹配 `mesh.node_path`，把动画直接绑到可见网格节点；有蒙皮维持现状。
- **A**：prefix 去重循环加 `scene.find_id(p).is_none()` 判据，避开裸名冲突。

约 30 行改动，局限在 `asset_scene.rs`，不动蒙皮注册与渲染链路，不动 M1 设计假设。

---

## 3. 方案 C 详细设计：统一节点命名与树结构

### 3.1 设计哲学

让**可见网格节点成为资产节点树的子节点**，靠场景图的世界矩阵合成（`parent.world × local`，scene.rs L714）自然传递变换，而不是像 M1 那样用补偿矩阵显式计算。

### 3.2 现状结构 vs 改造后结构

**现状（两套平行体系）：**

```text
实例根 "AnimatedCube"           ← 隐藏，承载 assets[] 摆放
├── 骨架节点树 "AnimatedCube/AnimatedCube"   ← 隐藏，动画绑这里
└── (无关联)

网格节点 "AnimatedCube"         ← 可见，parent=None，带 mesh，动画碰不到
```

**改造后（单一树）：**

```text
实例根 "AnimatedCube#instance"  ← 隐藏，承载摆放，独占一层命名
└── 节点树 "AnimatedCube#instance/<node_path>"
    ├── 骨架节点（隐藏，动画绑这里，位置=节点局部 TRS）
    │   └── 可见网格子节点 mesh@<index>   ← transform=单位，渲染烘焙好的顶点
```

### 3.3 四个实施要点

**① 网格节点改挂到对应骨架节点下**

`spawn_asset_nodes` 当前在建可见网格节点时 `parent: None`（L177）。C 要求 parent 设为 `{prefix}/{mesh.node_path}` 对应的骨架节点 id。

这要求**先建骨架树、再建网格节点**——与现在顺序相反（现 L134 网格先、L196 骨架后）。需重排：

```
1. 先调 spawn_asset_anim 建骨架树 + 注册动画实例（拿到 prefix 和 ids）
2. 再建可见网格节点，parent = ids[该 mesh 的 node_index]
3. 最后 bind_asset_skins
```

**② 网格节点 transform 设为单位阵**

glTF 顶点在导入时已烘焙资产世界空间（gltf_import.rs L716 `bake_transform(&mut data, world)`）。C 下网格节点挂在骨架下会继承骨架变换，所以自身 TRS 必须清零，否则**双重变换**。摆放变换由树根（实例根）统一承载——这与 M1 的"位置唯一权威"反而更纯粹。

**③ 统一命名，消除冲突**

- 实例根：`{stem}#instance`
- 骨架节点：`{prefix}/{node_path}`
- 网格子节点：`{prefix}/{node_path}@mesh{i}`
- 骨骼可视化：`{prefix}/bone#{i}`
- clip/实例名：`{prefix}/{clip.name}`

三类名字彻底分层，根除裸名撞名。

**④ 蒙皮路径重验**

`bind_asset_skins`（asset_scene.rs L306–350）当前假设网格节点是独立根，取 `mesh_world` 作绑定基准。改造后：

- 网格节点 `world` = 骨架节点 world × 单位 = 骨架节点 world
- 绑定期取静止姿态，正好等于顶点烘焙时的 `world`（L716 同一矩阵）
- `mesh_world` 仍可作基准，但 `skin.model_world` 的 `entity_now·entity_bind⁻¹·mesh_bind` 公式需重验静止姿态下是否逐位等价

---

## 4. 与 M1 设计的对比

### 4.1 M1 当初解决什么问题

M1 设计文档（`docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md`，2026-12-02）：当时 bug 是**实体位置由脚本驱动、动画根位移同时在蒙皮管线生效**，两条位置来源打架，导致"实体 x 从 −5.6 移到 +5.0，画面 bbox 恒定不动，偏差 10.6m"。

M1 对策是**单源化**：
- 位置权威唯一收敛到实体，根位移采样恒置零（skin.rs L190）
- 网格节点保持独立根，不进骨架树
- 用显式补偿公式把实体移动传给蒙皮网格：`model = entity_now · entity_bind⁻¹ · mesh_bind`（skin.rs L196）

本质是**用数学补偿代替场景图父子关系**。

### 4.2 本质区别

| 维度 | M1（补偿矩阵） | C（节点树） |
|---|---|---|
| 变换传递 | 每帧显式算补偿矩阵 | 场景图 `parent.world × local` 自然合成 |
| 位置来源 | 唯一实体 + 公式派生 | 唯一树根（仍是实体） |
| 网格节点 | 独立根，parent=None | 骨架子节点 |
| 动画绑定 | 需区分蒙皮/无蒙皮两路 | 骨架动全网自动跟随 |
| 绑定姿态约束 | `entity_bind`/`mesh_bind` 必须同帧 | 结构即姿态，无时序约束 |
| 概念复杂度 | 高（一个特殊公式） | 低（标准场景图） |

**关键：C 并未违背 M1 的"位置唯一权威"决策**——树根仍是实体，脚本 `set_pos` 仍改树根，根平移恒置零不受影响。C 改变的是"变换如何传到网格"的**机制**，不是"谁是权威"的**决策**。

### 4.3 C 好在哪里

1. **消灭双重真相**：M1 下位置有两份表达（实体节点 + 补偿矩阵隐式算一份）；C 下只有一份 `parent.world × local`，符合场景图自然语义。
2. **无蒙皮动画问题自动消失**：网格挂在骨架下，骨架动则网格动是结构性保证，不需要 B 方案那种"按 node_path 匹配"的胶水代码。
3. **命名冲突根除**：网格纳入 `{prefix}/` 命名空间，与骨架同树，不再有"两套平行命名体系"。
4. **消除时序依赖**：M1 的 `entity_bind`/`mesh_bind` 必须同帧采集（代码反复强调），C 下绑定姿态就是树结构，少一类隐蔽 bug。

### 4.4 C 的缺点

1. **顶点空间冲突（最大技术障碍）**：顶点已烘焙世界空间，C 要求网格 TRS 清零并把 `spec` 摆放移到树根；有蒙皮模型的 `mesh_world` 基准会变，静止姿态必须逐位验证，否则 4 个蒙皮模型 L1 逐像素漂移。
2. **C3 实例化语义冲突**：`EXT_mesh_gpu_instancing` 给每个网格实例不同 TRS（L150–160）；C 下网格挂树后这些 TRS 要变成骨架子节点变换，而 glTF 实例化本意是"一个网格多个摆放"，不是"多套骨架"。需专门分支或折中。
3. **改动面大**：动装配顺序、命名、绑定基准三处，等于重写 `spawn_asset_nodes` + `spawn_asset_anim` 的契约。M1 的补偿公式虽绕但局部、可测、golden hash 全程未漂移。

---

## 5. 关系定性

M1 与 C 不是对错关系，而是 **"应急补丁" vs "正统架构"**：

- M1 是 Demonstrator 阶段在"快速修 bug"约束下的合理选择：改动小、不动已验证的蒙皮链路。
- C 把一个特殊补偿公式还原成标准场景图行为，架构更正确，但应作为**独立重构卡**排期，带完整 L1/L2 回归和 C3 实例化专项验证。

---

## 6. 启用 C 的前提条件（ checklist ）

若将来决定启用 C：

- [ ] 重排 `spawn_asset_nodes` 顺序（骨架先、网格后），统一 id 映射表
- [ ] 网格节点 transform 清零，摆放移到实例根，验证无双重变换
- [ ] 4 个蒙皮模型（BrainStem/RiggedSimple/RiggedFigure/CesiumMan）L1 逐像素零漂移
- [x] C3 实例化模型（SimpleInstancing，125 盒）专项验证 —— **已完成（2026-12-22）**：
  修后五视图在 `_ref/r1_runs/20261222-instancing-after`（125 个方块按随机朝向铺满画幅），
  修前对照在 `-before`（「一个巨方块」），对比图 `_ref/SimpleInstancing_before_after.png`
- [ ] 命名统一后回放 golden hash `385482eb033d2964` 未漂移
- [ ] `verify` 十门全绿 + 双仓验收
- [ ] B+A 的临时胶水代码移除（C 上线后不再需要）

---

## 7. 附：关键代码位置速查

| 内容 | 位置 |
|---|---|
| 网格节点命名 / parent=None | asset_scene.rs L134–192（命名 L135–143，parent L177） |
| 骨架树命名 / 隐藏节点 | asset_scene.rs L412–536（prefix L418–426，root L429，节点 L474–494） |
| 动画绑定目标 ids | asset_scene.rs L617–627 |
| 蒙皮绑定基准 mesh_world | asset_scene.rs L306–350 |
| 顶点烘焙世界空间 | gltf_import.rs L716 `bake_transform` |
| 世界矩阵合成 | scene.rs L705–718 `resolve_world` |
| 补偿公式 | skin.rs L175–199 `bind_entity` / `model_world` |
| M1 设计原文 | docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md |
