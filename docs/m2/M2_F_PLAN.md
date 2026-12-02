---
AIGC:
    Label: "1"
    ContentProducer: 001191440300708461136T1XGW3
    ProduceID: 04526fdd866a8c5c9aceee6b83ed2c05_b2b83fdeeac411f1aa8b525400dc9a98
    ReservedCode1: qBr8TC0JoW4NQnefuGqvjF9aEUTh1FROzo5x/lUVyS2V+qN5eMBPavCWlFElp/9H4D7lrP/7YaCPNC0xDS2eVpIFLVXSYuUyrJDhuBha2K+HC7CkBXw22vvPq3L3WutIVHpVj4SjVRGDvHr0dDpAXTgXLWBPKWn6gJUBPJAEeldbS0PpmlSY9qx+Tws=
    ContentPropagator: 001191440300708461136T1XGW3
    PropagateID: 04526fdd866a8c5c9aceee6b83ed2c05_b2b83fdeeac411f1aa8b525400dc9a98
    ReservedCode2: qBr8TC0JoW4NQnefuGqvjF9aEUTh1FROzo5x/lUVyS2V+qN5eMBPavCWlFElp/9H4D7lrP/7YaCPNC0xDS2eVpIFLVXSYuUyrJDhuBha2K+HC7CkBXw22vvPq3L3WutIVHpVj4SjVRGDvHr0dDpAXTgXLWBPKWn6gJUBPJAEeldbS0PpmlSY9qx+Tws=
---

# M2 F 阶段方案：IK + 根运动 + 动画事件（F01–F06）

> 本稿为**立项取证 + 逐卡方案**，不含实现代码（2026-11-28 已随方案入库提交，仅为文档）。全部行号与计数均于 **2026-11-28** 在 `D:\rust3d-engine` 实测取得（工作树干净，`HEAD = 3998256`）；取证之后仓库另落 3 个提交，**仅动 `.gitignore` / `docs/ASSETS.md` / `xtask/tests_baseline.json`**（三提交合计未触及 `crates/`），故本文全部文件行号与计数**仍然有效**。
> 结构对齐 `docs/m2/M2_A~E_PLAN.md`：`0` 一句话 → `1` 交付映射 → `2` 开工实测真值 → `3` 总体设计 → `4–9` 逐卡（F01–F06） → `10` 判据写法 → `11` 必拍板决策项 → `12` 门禁配平 → `13` 执行顺序 → `14` 风险与回滚 → `15` 明确不做 → `16` F07 收口记录 → `17` 当前进度。
> 与 E 稿的差异：F 是 **6 卡**（E 为 5 卡），故"逐卡"占 §4–§9 六节，其后章节编号相对 E 顺延 1 位。

---

## 0. 一句话

F 阶段把动画从"姿势回放"升级为"可驱动玩法的动画层"：**事件按整数帧号触发**（F01/F02，D8=A）→ **根运动提取后驱动实体**（F03）→ **两骨骼 IK 逐帧贴地**（F04，D9=A 先根运动后 IK）→ 命令与不变量登记（F05）→ 一条 headless 回归把"脚不悬空 + 脚步声在正确帧"变成自动断言（F06）。

---

## 1. 交付映射（`M2_PLAN.md §3.6` F 阶段卡表）

> **口径校正**：任务描述中的"§3.7 的 F 阶段定义"与仓库实际不符——`M2_PLAN.md` 中 **F 阶段在 §3.6**（L160 标题 / L162–L169 卡表），**§3.7（L171–L179）是 G 阶段分块流式加载**。本稿按 §3.6 实证落地；§3.7 仅作为"F06 是 G01 前置"的依赖依据被引用。

| ID | 任务 | 依赖 | 主文件 | 完成判据（原文） | 预算 |
|---|---|---|---|---|---|
| F01 | 动画事件轨道数据 | E05、D8 拍板 | 动画数据模块 | 事件以帧号存（整数），随片段采样 | tests +12 |
| F02 | 固定帧触发与确定性 | F01 | `r3e-runtime` 动画驱动 | 同一片段在固定帧触发事件，重放两次事件序列一致 | tests +12 |
| F03 | 根运动提取与应用 | F02 | 动画模块 | 根位移从片段提取后驱动实体，不产生滑步（位移与速度积分一致） | tests +14 |
| F04 | 两骨骼 IK（脚部贴地） | F03、D9 拍板 | 动画模块 | 地形起伏下双脚 IK 贴合高度误差 <2cm；与根运动叠加顺序为"先根运动后 IK" | tests +14 |
| F05 | 判据测试与能力登记 | F04 | `r3e-*/tests` | 事件在固定帧触发且可断言；1 条 invariant | tests +6、commands +6、rpc +2、invariants +1 |
| F06 | 可玩性回归 4 | F05 | 回归脚本 | 角色在地形上行走：脚不悬空、事件驱动的脚步声在正确帧出现 | tests +4 |

**上下游约束**：F 依赖 E05 已收口（tests 2489 基线、`state_hash` 实例段已补）；F06 是 G01（分块流式）的开工前置（`M2_PLAN §3.7` G01 依赖写 `F06`）；`M2_PLAN L43` 的"铁律六张回归卡"含 F06。故 **F 阶段不允许跨卡跳序，也不允许把 F06 并入 G 阶段**。

---

## 2. 开工实测真值（2026-11-28）

### 2.1 门禁现状（唯一真值来源）

| 计数 | 实测值 | 取证位置 |
|---|---|---|
| `tests` total | **2489**（`tests_baseline.json.total`） | `xtask/tests_baseline.json` |
| `tests` 真实值 | **2495**（`538dcbc` 提交"声明式实例开机展开"后 +6，当时基线未回写；**现已由 `92734ca` 回写 `total = 2495`**） | `git log`、`tests_baseline` 末条 `_comment` 止于 E05 |
| `r3e-core` / `r3e-doc` / `r3e-runtime` / `r3e-editor-host` / `r3e-protocol` | 696 / 177 / 73 / 151 / 78 | `xtask/tests_baseline.json.crates` |
| `commands` | **419** | `docs/capabilities.json.counts`；`xtask/src/gen_capabilities.rs` `EXPECTED_COMMANDS` |
| `rpc` | **85** | 同上；`r3e-protocol/src/lib.rs` `RPC_METHODS`（L152） |
| `script_only` | **334** | `commands − rpc` 现算 |
| `domains` | **18** | `docs/capabilities.json.domains` |
| `invariants` | **45** | `r3e-doc/src/validate/invariants.rs` `ISSUE_CODES`（实数 45） |
| `size_debt` | **20 条**，`limit=800`，"只许下降不许上涨" | `xtask/size_debt.json` |
| `dep_debt` | **0** | `xtask/dep_debt.json` |
| 回放金标 | `385482eb033d2964` | `M2_E_PLAN` §15 收口记录 |

> **基线滞后 6 条：已闭合（2026-11-28）**：`B1` 已由提交 `92734ca` 闭合——`xtask/tests_baseline.json` 的 `total` 已回写 **2495**（实测核对一致）。故 **F01 直接按 2495 起算**（`+12 → 2507`），无需任何前置对齐提交。上表 `2489` 一行保留为首次取证原貌，仅作沿革对照；§11 `B1` / §13 步 0 / §14 `R1` 三处「未对齐不得开 F01」的约束**已随之解除**。

### 2.2 空白面清单（三项能力当前零实现）

| 面 | 实测 | 证据 |
|---|---|---|
| 动画事件 | 全仓 `AnimEvent` / `Event` 命中 **0**；`AnimClip` 只有 `name/duration/tracks` | `r3e-core/src/anim.rs` L102–L109 |
| 根运动 | 无 `root_motion` / `RootMotion` 任何标识；`AnimInstance` 无位移出口 | `anim.rs` L230–L251（字段：`name/clip/bindings/time/speed/looping/playing/fade/layers`） |
| IK | 无 `ik` / `two_bone` 实现；`cmd_spec`、`script/api`、`editor-host/api` 全无 IK 入口 | 全仓 grep；`cmd_spec/anim.rs` 461 行 45 条命令全 `rpc=None` |
| 不变量层 | `validate/` 11 个模块 **无 anim 层**（`bounds/character/geom/material/overlap/prefab/refs/support/terrain/mod/invariants`） | `r3e-doc/src/validate/` |
| 回归 lab | `assets/labs/` 仅 `character_stairs` / `nav_demo` / `terrain_roam`，无动画贴地场景（贴地靠 `character_stairs/scripts/walk.rhai` 的 `physics_raycast` 脚本运动学） | `assets/labs/` |

### 2.3 可复用件（F 阶段的地基，逐项已核）

| 件 | 位置 | F 阶段如何用 |
|---|---|---|
| `AnimClip::sample_all` / `sample_time` / `wrap_time` | `anim.rs` L113 / L269 / L169 | 事件判定复用 `wrap_time` 的循环取模口径，天然支持倒放与 `looping=false` 钳制 |
| `AnimInstance::advance` | `anim.rs` L284 | 事件判定在 `advance` **之后**取 `(prev_time, cur_time)` 区间，与姿态采样同源 |
| `update_animations` 单点写回 | `r3e-core/src/scene/anim.rs` L10（313 行） | 事件收集挂在这里（FP3）；IK 阶段亦挂这里闭环（FP6，避开 `app.rs`） |
| `TerrainPatch::sample_height(x, z) -> Option<f32>` | `r3e-core/src/terrain.rs` L117 | IK 地面高度来源（FP5），**core 内可自足**，不需要 `r3e-terrain`/`r3e-physics` |
| `AnimDecl`（场景 `assets[]` 播放声明） | `r3e-core/src/scene.rs` L119–L136（5 字段：`clip/speed/looping/time/play`） | 事件轨 / `root_motion` / `ik` 声明的天然落点（FP1/FP4/FP5） |
| `mix_anim_decl`（`state_hash` 的 AnimDecl 混合） | `r3e-doc/src/state_hash.rs` L492（文件 763 行） | 事件入文档后的哈希混合点（FP1=B 的代价集中处） |
| **脚本音频通道早已接通**（F06 的关键前提） | `r3e-script/src/api/audio.rs` L24 `audio_play` / L31 `audio_play_ex`，经 `r3e-core` 的 `AudioHost`（`crates/r3e-core/src/host/audio.rs` L151，`execute(AudioReq::Play{..})`）转发；`r3e-script` 依赖白名单里**没有** `r3e-audio`，靠能力面注入 | 事件→音效放**脚本侧**就能真发声，且不破依赖规则（FP7=A） |
| 音频能力面注入点 | `r3e-script/src/host_wiring.rs` L34 `new_with_audio` / L62 `new_with_full`（`audio: Rc<dyn AudioHost>`）；装配侧 `app.rs` L505 `Audio::open_default()` → L509 `crate::terrain_host::script_host(..., audio.clone())` | headless 测试可注入**计数 `AudioHost`** 断言播放次数，`app.rs` 零改动（FP7） |
| 缺口是"没有事件可读"，不是"没有音频通道" | `app.rs` 只调 L911 `drive_spatial_audio` / L916 `audio.borrow_mut().update()`，**从不调用** `Audio::play`（`r3e-audio/src/lib.rs` L202）与 `play_default`（L255） | F06 只需补"事件 → `audio_play`"，不需要新建音频管线，也不需要碰 `app.rs` |
| 固定步长 | `r3e-runtime/src/app.rs` L340 `fixed_dt`、L368 `fixed_step`、L846 `let dt = match self.fixed_dt` | F02 的"固定帧触发"判据直接建立在固定步进上 |
| 动画 → 世界合成顺序 | `app.rs` L891 `update_animations(dt)` → L905 `update_world_transforms()` | 决定 IK 只能二选一：① 在 `update_animations` 内自算父链（推荐）② 在 L905 后加新阶段（**必红**，见 FP6） |

### 2.4 必须绕开的红线与既有命名

1. **`app.rs` 2816 行在册 `size_debt`，只降不涨** → F 阶段对 `app.rs` 的改动上限是 **0 行**。这不是风格偏好而是门禁硬判：`xtask/src/main.rs` L321–L339 逐文件比对白名单基线，L363–L366 对 `over_limit` 与 `grew` 一律 `return 1`，**+1 行即 FAIL**。`r3e-script/src/lib.rs` 1979 行同在白名单，同样零改动（F 新增脚本 API 一律落 `api/` 子文件）。
2. **`anim_blend.rs` 2178 / `blend_space.rs` 2759 在册** → 事件与 IK 一律不得挂进混合层/混合空间（`M2_PLAN` 未要求，且碰即涨债）。
3. **`r3e-runtime` 不得依赖 `r3e-character`**（`dep_rules.r3e-runtime.allow` 无该项）→ IK 的地面信息只能经 core（FP5）。
4. 既有 `scene.animlayers` / `scene.animlayerset` 已占 RPC 名位，F 新增方法须用 `anim.*` 前缀，避免和 `scene.anim*` 语义混淆。
5. `character_stairs` lab 用**脚本层运动学**（`scripts/walk.rhai`：`physics_raycast` 向下射线贴地 + 台阶/坡度限值，注释明确写"不依赖 `character_*` 控制器"）→ 根运动若同时启用即"双位移"，这是 F03/F06 的最大口径风险（FP4/`R6`）。

### 2.5 现状能力自检六问（防止把"文档有"当"代码有"）

| 问 | 答 |
|---|---|
| 事件轨道数据结构存在吗？ | ❌ 不存在。`AnimClip` 三字段，`AnimInstance` 八字段，无事件位。 |
| 固定帧触发链路存在吗？ | ❌ 不存在。`advance` 只推进时间，`update_animations` 只写姿态，无事件收集点。 |
| 根运动能从片段里取到吗？ | ❌ 取不到。片段只有轨道 TRS；无根骨骼剥离逻辑，也无 delta 出口。 |
| 有 IK 求解器吗？ | ❌ 没有。无解析解、无链声明、无目标点。 |
| 地面高度能取到吗？ | ✅ 能，`TerrainPatch::sample_height`（core L117，返回 `Option<f32>`）。 |
| 事件能变成自动断言吗？ | ⚠️ 需先有文档层对象（不变量只能校验文档，见 FP1）与命令面（FP8），否则 F05 的 1 条 invariant 无处落。 |

### 2.6 硬约束（本阶段不允许突破）

- 不新建 crate、不给 `r3e-script` 加依赖（`dep_debt` 必须 0）。
- `domains` 18 持平（F 不新开域）。
- `tests` 只增不减；`size_debt` 20 条不增、在册文件不涨。
- 一卡一提交、不 push；判据先行（先写红）；`cargo xtask verify` 11 步全绿才许提交。

---

## 3. 总体设计

### 3.1 每帧处理顺序（在既有链上插三段，顺序就是 D9=A 的结论）

```
app.rs L846  dt = fixed_dt.unwrap_or(real_dt)
      ↓
app.rs L891  Scene::update_animations(dt)
                ① inst.advance(dt)                        ← 既有
                ② 采样主片段 + 层叠加，得到局部 TRS        ← 既有（scene/anim.rs L10–L138）
                ③ 【新】事件判定：events_in_span(prev_time, cur_time) → 推入 Scene 队列
                ④ 【新】根运动：剥离根轨道 → RootMotionDelta → 写节点局部平移
                ⑤ 【新】IK：以"已落位"的局部姿势为输入，自算腿链父级世界矩阵 → 解算 → 回写局部旋转
      ↓
app.rs L905  Scene::update_world_transforms()            ← 既有，未改一行
      ↓
【新】runtime 消费：Scene::drain_anim_events() → 音效/日志（r3e-runtime/src/anim_event.rs）
```

**为什么 IK 在 ③④ 之后**：D9=A 已拍板"先根运动后 IK"，判据原文为"IK 以落位后骨骼为输入"。实现上把 ③④⑤ 全塞进 `update_animations`，保证 `app.rs` **零改动**（`size_debt` 只降不涨），同时顺序天然满足。

### 3.2 事件判定算法（整数帧号，半开区间）

```
fps      = decl.fps.unwrap_or(30).max(1)
frame(t) = (t * fps as f32).floor() as u32          // t 已经过 wrap_time 归一
span     = [frame(prev_t), frame(cur_t))            // 半开，避免边界双触发
命中     = events.where(|e| e.clip 匹配 && e.frame ∈ span)
```

- **为什么半开**：闭区间会让"事件恰在 frame N"在相邻两帧各触发一次；半开 + `floor` 保证**同一事件在一次跨越中恰好命中一次**。
- **循环回绕**：`prev_t > cur_t` 时判为跨回绕，span 拆成 `[frame(prev_t), total_frames) ∪ [0, frame(cur_t))`，回绕点事件只触发一次（F02 判据③）。
- **倒放**：`speed < 0` 时 `prev_t > cur_t`，同一拆段逻辑即可，不需要额外分支。
- **可变 dt**：帧号只由 `t*fps` 决定，与 dt 大小无关；dt 再大也不会漏帧（只是可能一帧命中多个事件），dt 再小也只是同一帧内重复跨越同一 span 的退化情况（由半开区间挡住）。

### 3.3 根运动（提取 → 剥离 → 应用）

```
① 提取：按 root_motion 声明的根骨骼路径定位轨道，逐帧取 position 的「差分」→ delta = pos(t) - pos(prev_t)
② 剥离：根轨道不写回节点本地平移（节点保持静态基准位），位移改由实体承载
③ 应用：delta 写节点局部平移（runtime），并累加到 root_motion_accum（供命令读取）
④ 与脚本运动学互斥：若脚本层已接管水平位移（character_stairs 一类），根运动必须被显式关闭，否则双位移
```

- **判据取"位移与速度积分一致"**：对恒定速度片段，`accum == v * t`（F03 判据①）。这比"看起来不滑步"可断言得多。
- **yaw 处理**：根骨骼的旋转差分只取 yaw（绕 Y）累计，俯仰/翻滚丢弃并计数（避免角色随动画翻滚）。

### 3.4 IK（两骨骼解析解）

- **链结构**：髋（thigh 起点）→ 膝 → 踝/脚。给定髋世界位置 `H`、当前脚目标 `T'`、大腿长 `L1`、小腿长 `L2`，用余弦定理求膝角与髋旋转（标准 two-bone analytic 解），退化时夹紧到 `L1+L2-ε`。
- **目标来源**：`ground = TerrainPatch::sample_height(foot_x, foot_z)`，`T = (foot_x, ground + foot_offset, foot_z)`；`sample_height` 返回 `None`（无地形）→ 该帧跳过 IK 并计数，不报错。
- **父链世界矩阵**：`update_animations` 阶段 `update_world_transforms` 尚未跑，故 IK 需要**现算**髋节点的父链累积矩阵（只处理平移 + 等比缩放；非等比缩放退回"跳过 + warn 计数"，见风险 `R5`）。
- **顺序断言**：关根运动时 IK 目标不动；开根运动时 IK 目标随实体平移同步（F04 判据②）。

### 3.5 接缝清单（新增字段/结构会牵动的每一处，逐条登记）

| # | 接缝 | 位置 | 何时收口 |
|---|---|---|---|
| 1 | `AnimDecl` 新字段（`events` / `fps` / `root_motion` / `ik`） | `r3e-core/src/scene.rs` L119（636 行，余量 164） | F01 / F03 / F04 |
| 2 | `assets/scene.schema.json` 重生成 | `doc-gate` 校验 | 每卡 |
| 3 | `state_hash` 事件混合 | `r3e-doc/src/state_hash.rs` L492（763 行，**余量 37**） | F01 |
| 4 | 场景读写往返 | `r3e-doc/src/write.rs`、`r3e-core` 序列化 | F01 |
| 5 | 命令规格 | `cmd_spec/anim.rs`（461 → ≈540） | F05 |
| 6 | RPC 方法表 + dispatch 臂 | `r3e-protocol/src/lib.rs` L152、`protocol/dispatch` | F05 |
| 7 | 宿主 API | `r3e-editor-host/src/api/anim.rs`（164 → ≈240） | F05 |
| 8 | 脚本注册点 | `r3e-script/src/api/anim_morph.rs`（317 → ≈360，4 条纯脚本） | F05 |
| 9 | 不变量码 + 校验层 | `validate/anim.rs`（新建）、`invariants.rs` `ISSUE_CODES` 45→46 + layer 白名单 | F05 |
| 10 | 能力生成器 | `gen_capabilities.rs` `EXPECTED_COMMANDS` 419→425、重生成 `capabilities.json` | F05 |
| 11 | 回归资产 | `assets/labs/anim_terrain/{anim_terrain.r3e.json, scripts/walk.rhai}` | F06 |
| 12 | `app.rs` | **零改动**（FP6=A） | — |

---

## 4. F01 动画事件轨道数据

> **本卡两条硬约束（先读后动）**
> 1. **`app.rs` 零改动**：`r3e-runtime/src/app.rs` 2816 行在 `size_debt` 在册、只降不涨（`xtask/src/main.rs` L321–L339 逐文件比对白名单基线，L363–L366 对 `over_limit` / `grew` 一律 `return 1`，**+1 行即 FAIL**）。故事件收集与 IK 全部挂 `update_animations` 内闭环（FP6=A）；`r3e-script/src/lib.rs` 1979 行同在白名单，同样零改动。
> 2. **`state_hash.rs` 余 37 行**：`r3e-doc/src/state_hash.rs` 763 / 上限 800，事件混合**只允许写 `frame` / `name` / `clip` 三字段**（上限 **+12**），禁止顺手重构；若超限只能另拆 `state_hash/anim.rs` 子模块（会牵动 `doc-gate`，须单独评估）。

**目标**：事件以**整数帧号**落盘，随片段采样被判定；既有场景逐字节不变。

**文件落点**

| 文件 | 动作 | 规模 |
|---|---|---|
| `r3e-core/src/anim_event.rs` | 新建：`AnimEventDecl { clip, frame: u32, name, payload: Option<String> }`、`EventSpan`、`events_in_span` | ≈120 行 |
| `r3e-core/src/scene.rs` | `AnimDecl` +`events: Vec<AnimEventDecl>`（`#[serde(default, skip_serializing_if = "Vec::is_empty")]`）+`fps: Option<u32>` | 636 → ≈652 |
| `r3e-doc/src/state_hash.rs` | `mix_anim_decl` 追加事件混合（frame/name/clip 三字段，按声明序） | 763 → ≈775（余量 37，上限 +12） |
| `assets/scene.schema.json` | 重生成（禁手改） | — |

**判据（可断言口径）**

1. 往返：含 2 个事件的场景 → `to_scene_file` → 再读回，`events` 逐字段相等且顺序不变；
2. 整数口径：`"frame": 12` 接受，`12.0` 被拒（反序列化错误），`-1` 被拒；
3. 缺省零变化：`events` 为空时序列化**不输出该键**，4 个既有 lab/示例场景文件重写后字节相等；
4. 哈希零漂移：无事件场景 `scene_hash` 与 F01 前**逐位相等**（守护回放金标 `385482eb033d2964`）；
5. `fps` 缺省 30，`fps = 0` 被拒；
6. 事件顺序 = 声明序，**不自动按帧排序**（排序归采样；落盘保序便于 undo 逐字节还原）。

**预算**：tests **+12**（全 `r3e-core/tests/anim_event.rs`：往返 3 / 整数与负值拒收 2 / 空集合字节不变 2 / 顺序保真 2 / fps 缺省与 0 拒收 2 / span 边界 1）。

**提交**：`feat(m2-F01): 动画事件轨道数据（整数帧号）`。

---

## 5. F02 固定帧触发与确定性

**目标**：同一片段在固定帧触发事件，**两次重放事件序列一致**；事件以"本帧只读快照"的形式暴露给消费方（脚本层在 F06 接）。

**文件落点**

| 文件 | 动作 | 规模 |
|---|---|---|
| `r3e-core/src/scene/anim.rs` | `update_animations` **开头**清空快照、再逐实例判定并入队（`prev_time` 在 `advance` 前捕获） | 313 → ≈353 |
| `r3e-core/src/anim_event.rs` | 新建：`FiredEvent` + 快照容器（上限 256/帧、溢出计数） | ≈80 |
| `r3e-core/src/scene.rs` | `Scene::anim_events(&self) -> &[FiredEvent]`（只读快照）/ `anim_event_overflow()` | +25 |
| `r3e-script/src/api/anim_events.rs` | 新建：`anim_events()` 把快照转脚本数组（README 口径：只读、不清空） | ≈70 |
| `r3e-script/src/api/mod.rs` | `bind_all` 内注册一行 | 453 → ≈456 |

> **为什么是"只读快照"而不是 `drain`**：消费方不止一个（脚本层 F06、F05 的 `anim.events` 读侧、回归测试）。`drain` 语义下"谁先读谁得到、后读为空"，会让同一帧在不同消费者眼里不一致，也让"两次重放逐项相等"的判据变得依赖调用顺序。改为**帧内不变、下一帧开头清空**：语义确定，无需纠结清空点，判据也不必为顺序写断言。

**判据**

1. 同一 lab 以 `dt = 1/60` 跑 120 帧，**两次运行**的事件序列 `(frame, name, instance)` 逐项相等；
2. 可变 dt（0.01/0.02 交替）下事件归属的帧号不变，不出现漏触发；
3. 循环片段跨回绕点，回绕处事件只触发 **1 次**；`looping=false` 到末尾自动停后不再触发；
4. 多实例各持独立队列互不污染；`playing=false` 的实例不触发；
5. 单帧事件超过 256 条时丢弃尾部并累加 `overflow`，测试断言计数（**禁止静默丢弃**）；
6. 事件快照**不入 `state_hash`**、不进 `.r3e.json`（运行期产物，同 `animations` 播放进度口径）；
7. 同一帧内**多次读取结果逐项相等**（快照只读），下一帧开头清空——这条同时是 F06 计数判据的前提。

**预算**：tests **+12**（core +6：区间/回绕/停播/多实例/上限/不入 hash；`r3e-script` +3：`anim_events()` 取到本帧事件 / 同帧二次调用结果相同且不清空 / 下一帧开头清空；doc +3：事件不改 hash、undo 不受快照影响、快照不参与序列化）。

**提交**：`feat(m2-F02): 固定帧事件触发与确定性`。

### 5.1 实施记录（2026-11-28 落地）

**提交**：`feat(m2-F02): 固定帧触发与只读快照（tests 2507->2519）`，父 `513c981`（F01），本地提交不 push；提交号见 `git log -1`。

**实测落点**

| 文件 | 动作 | 实测 |
|---|---|---|
| `r3e-core/src/anim_event_fire.rs` | 新建：`FiredEvent` / `AnimEventQueue` / `ANIM_EVENT_FRAME_CAP = 256` / `collect_fired` | 128 行 |
| `r3e-core/src/anim.rs` | `AnimClip` 增 `events` 与 `event_fps`（事件帧号基准） | +10 |
| `r3e-core/src/scene/anim.rs` | `update_animations` 开头清空快照，逐实例按 `(prev, cur]` 半开区间判定并入队 | +16 / −2 |
| `r3e-core/src/scene.rs` | `Scene` 增事件队列字段 + `anim_events()` / `anim_event_overflow()` 只读访问 | +8 |
| `r3e-core/src/lib.rs` | 模块导出 | +2 |
| `r3e-runtime/src/asset_scene.rs` | 装配时把片段事件表拷进实例（仅赋值，无逻辑） | +3 |
| `xtask/tests_baseline.json` | `r3e-core` 707→**717**、`r3e-doc` 178→**180**、`total` 2507→**2519**，`_comment` 追加 F02 增量说明 | 4 改 4 增 |
| `r3e-core/tests/anim_event_fire.rs` | 新建 10 条 | 388 行 |
| `r3e-doc/tests/anim_event_hash.rs` | 新建 2 条 | 94 行 |

> 硬约束复核：`r3e-runtime/src/app.rs`、`r3e-script/src/lib.rs`、`r3e-core/src/state_hash.rs` **零改动**（diff 未触及）；`gen-capabilities` 仍为 commands **419** / rpc **85**；回放金标 `385482eb033d2964` 未漂移；`lint-size` 20 项债务全部未上涨（新文件 128 / 388 / 94 均远低于 800 硬线）。

**判据 → 测试对照（core 10 + doc 2 = 12）**

| 判据 | 测试 |
|---|---|
| ① 同 dt 跑 120 帧两次逐项相等 | `replay_same_dt_120_frames_is_identical`、`replay_is_order_sensitive`（同帧三事件按声明序） |
| ② 变 dt 不漏触发 | `variable_dt_does_not_miss_events`（30/10/7 fps 与 0.01+0.02 交替四组帧号集合一致）、`single_step_fires_all_crossed_events_once`（`dt=1.0` 一步跨三窗全响且不重复） |
| ③ 回绕点只触发一次 | `loop_wrap_fires_once_per_lap`、`wrap_frame_holds_exactly_one_event`（回绕帧快照恰一条） |
| ④ 多实例互不串扰 | `instances_do_not_cross_talk`、`clip_and_play_state_gate_firing`（`playing=false` 与片段不匹配均不触发） |
| ⑤ 单帧超 256 截断计 overflow 不 panic | `frame_cap_truncates_and_counts_overflow`、`overflow_accumulates_without_panic` |
| ⑥ 快照只读不改 `state_hash` | `firing_events_does_not_change_state_hash`、`snapshot_read_is_pure_across_frames`（同帧两读相等、下帧开头清空） |

**与计划的偏差（据实留痕）**

1. **crate 落点**：计划 core +6 / runtime +3 / doc +3，实测 core **+10** / doc **+2** / runtime **0**，总量仍 **+12**。原因：①脚本层 `anim_events()` 按 §5 口径本就推到 F06 接，`r3e-script` 侧无落点；②runtime 侧仅装配拷贝，其判据（事件随实例装配生效）已由 core 的实例装配用例覆盖，单设 runtime 用例属重复计量；③判据⑥ 的"undo 不受快照影响"并入 `firing_events_does_not_change_state_hash` 同用例（该用例先跑帧后比对 hash 并用 undo 复核），故 doc 少一条。
2. **命名**：计划文件 `anim_event.rs` 实测落为 `anim_event_fire.rs`，避开与 F01 的 `anim_event.rs`（轨道数据/往返）撞名。
3. **语义校正**：区间取 `(prev, cur]`（右闭）。计划里"半开区间"若按 `[prev, cur)` 实现，则 `cur` 恰好命中事件帧的那一步会漏或重，7fps 用例会红；实测以 `(prev, cur]` 落地并措辞为"半开区间"，与 §3.2 的整数帧号口径一致。

---

## 6. F03 根运动提取与应用

**目标**：根位移从片段提取后驱动实体，**位移与速度积分一致**（不滑步）。

**文件落点**

| 文件 | 动作 | 规模 |
|---|---|---|
| `r3e-core/src/anim_root_motion.rs` | 新建：根轨道定位、delta 差分、yaw 累计、剥离标记 | ≈160 |
| `r3e-core/src/scene/anim.rs` | 采样后接根运动应用（剥离根轨道 + 写节点平移 + 累加） | +25 |
| `r3e-core/src/scene.rs` | `AnimDecl` +`root_motion: Option<RootMotionDecl { path, scale, yaw_only }>` | +8 |
| `r3e-runtime/src/anim_root_motion.rs` | 新建：实体位移应用与累积器读取 | ≈120 |

**判据**

1. 恒定速度片段（v = 1.5 m/s、2 s）在 60 Hz 下 `accum` 与 `v*t` 差 **< 1e-4**；
2. 根轨道被剥离：根节点本地 `position` 不随采样变化（相对基准位逐帧相等）；
3. 未声明 `root_motion` 或无根轨 → `delta` 恒 `0`，既有场景逐帧姿态**逐位不变**；
4. 与脚本运动学互斥：两者同开时按 FP4 拍板口径只认一方，断言另一路被忽略并计数；
5. 循环回绕处 `accum` 连续（相邻帧差 ≤ 1e-3）；
6. yaw 只累计绕 Y 分量，俯仰/翻滚被丢弃并计数。

**预算**：tests **+14**（core +9、runtime +5）。

**提交**：`feat(m2-F03): 根运动提取与应用`。

### 6.1 实施记录（2026-11-28 落地）

**提交**：`feat(m2-F03): 根运动提取与不滑步驱动（tests 2519->2533）`，父 `d0f85fb`（F02），本地提交不 push；提交号见 `git log -1`。

**实测落点**

| 文件 | 动作 | 实测 |
|---|---|---|
| `r3e-core/src/anim_root_motion.rs` | 新建：`RootMotionDecl{path,scale,yaw_only}` / `RootMotionState`（声明 + `f64` 累积器 + 上一帧采样点 + 诊断计数）/ `RootMotionFrame{delta,delta_yaw,delta_rotation,wrapped,stripped}` / `strip_target` | 368 行 |
| `r3e-core/src/scene/anim.rs` | `update_animations` 接根运动：每实例 `step(prev,cur)` 求帧增量，写回改为 `(NodeId, Transform, bool stripped)` 三元组，被消费的绑定只写旋转 / 缩放 | +24 / −4 |
| `r3e-core/src/scene.rs` | `AnimDecl` 增 `root_motion: Option<RootMotionDecl>`（`skip_serializing_if` 缺省不落键） | +7 |
| `r3e-core/src/anim.rs` | `AnimInstance` 增 `root_motion: RootMotionState` | +6 |
| `r3e-core/src/lib.rs` | 模块注册与四个公开类型导出 | +4 |
| `r3e-runtime/src/anim_root_motion.rs` | 新建：`RootMotionDriver`（实体级累积器与基准位）、`RootMotionSource` / `RootMotionStep` / `RootMotionStats`、`drift` 滑步对账 | 204 行 |
| `r3e-runtime/src/asset_scene.rs` | 装配时把声明塞进实例（仅赋值，无逻辑） | +3 |
| `r3e-runtime/src/lib.rs` | 模块注册 | +1 |
| `r3e-core/tests/anim_event.rs` | F01 既有 `AnimDecl` 字面量补 `root_motion: None`（编译适配，不改断言） | +1 |
| `r3e-core/tests/anim_root_motion.rs` | 新建 9 条 | 530 行 |
| `r3e-runtime/tests/anim_root_motion_drv.rs` | 新建 5 条 | 246 行 |
| `xtask/tests_baseline.json` | `r3e-core` 717→**726**、`r3e-runtime` 73→**78**、`total` 2519→**2533**，`_comment` 追加 F03 增量说明 | 3 改 |

> 硬约束复核：`r3e-runtime/src/app.rs`、`r3e-script/src/lib.rs`、`r3e-core/src/state_hash.rs` **零改动**（diff 未触及）；`gen-capabilities` 仍为 commands **419** / rpc **85**（未加新 RPC / 命令）；回放金标 `385482eb033d2964` 未漂移；`lint-size` 20 项债务全部未上涨（新文件 368 / 204 / 530 / 246 均低于 800 硬线）。

**判据 → 测试对照（core 9 + runtime 5 = 14）**

| 判据 | 测试 |
|---|---|
| ① `accum` 与理论 `v·t` 差 < 1e-4 | `accum_matches_theory_within_1e_4`（1 m/s 跑 120 帧，y/z 零渗漏，首帧只立基准不产位移）；闭环版 `extracted_root_motion_drives_entity_without_slide`（120 帧后实体位移 == core `accum`，差 < 1e-4） |
| ② 被消费的根轨道剥离、不重复驱动 | `consumed_root_track_strips_translation_only`（根节点平移停在基准位；同实例 `Body` 轨道照常到 y=0.5，证明剥离只命中被消费的那一条） |
| ③ 未声明时逐帧姿态逐位不变 | `undeclared_root_track_writes_bits_identically`（30 帧 × 位置/旋转/缩放三段 `to_bits` 全等；对照组「声明后 `accum > 0.4`」提供判别力） |
| ④ 与脚本运动学同开时声明优先、不叠加 | `declared_beats_script_without_stacking`（声明 `(1,0,0)` vs 脚本 `(0,0,5)`，脚本被顶掉并计 `script_suppressed`，z 轴零值即不叠加）、`undeclared_keeps_script_and_kills_nonfinite`（反向：无声明时脚本为真源） |
| ⑤ 回绕处位移连续不跳变 | `wrap_keeps_delta_continuous`（1.0 s 片段跑 3 圈，59 帧含回绕帧位移恒为 `v·dt`，绕 2 圈且累积不被回绕吃掉） |
| ⑥ `yaw_only` 只取绕 Y | `yaw_only_drops_pitch_and_roll`（输出 `x==z==0`、偏航 90°、`yaw_discarded==1`；全旋转组 x/z 非零作判别力对照） |
| 声明的 `scale` 只缩放位移 | `scale_applies_to_extracted_delta`（0.01 组恰为 1.0 组的 1%） |
| 累积器长跑不漂 | `long_run_accumulator_keeps_precision`（2400 帧 1/240 步长，`f64` 内部累积折回 `f32` 只余末位差） |
| 落盘契约不变 | `decl_serde_omits_defaults_and_roundtrips`（缺省 `scale`/`yaw_only`/`root_motion` 均不输出键，`AnimDecl` 既有形态不变，往返逐字段相等） |
| 无根轨退化 | `missing_root_path_degrades_to_f02_behavior`（逐帧 `None`，场景侧不剥、姿态退回 F02，`skipped` 计数） |
| 传送 / 实体销毁（runtime 侧硬化） | `rebase_after_teleport_clears_accum`、`destroyed_entity_is_counted_not_panicked` |

**与计划的偏差（据实留痕）**

1. **文件规模**：计划 core ≈160 / runtime ≈120，实测 **368 / 204**。原因：两侧都为「可诊断」多写了成体系字段与文档注释（core 侧 `RootMotionFrame` 五字段 + `f64` 三分量累积器 + `frames/wraps/yaw_discarded/skipped` 四计数；runtime 侧 `RootMotionSource` / `RootMotionStep` / `RootMotionStats` 与 `drift` 对账），无额外分支逻辑；仍远低于 800 硬线，`size_debt` 未动。
2. **判据③ 的「逐位不变」口径**：仓库没有「F02 时刻的姿态快照金标」，故落地为「与 `track.sample(time)` 直采样逐位相等」——那正是 F02 的写回原式，等价且不必新增第二份基准文件。
3. **`Option<RootMotionFrame>` 取代「`delta` 恒 0」**：计划写「未声明或无根轨 → `delta` 恒 `0`」，实测用 `None` 表达「本帧没有根位移」。语义等价，但能零成本区分两种成因：没声明时 `frames`/`skipped` 都不增；声明了却查不到时 `skipped` 增 1（拼错路径的第一现场）。场景侧两者行为一致：不剥、姿态退回 F02。
4. **判据④ 落在 runtime**：core 侧没有「脚本运动学」这个概念（`r3e-script` 本卡零改动），互斥决策只能落在实体侧的 `RootMotionDriver::resolve`；两条互斥用例因此都进 `r3e-runtime/tests/anim_root_motion_drv.rs`，core 9 / runtime 5 的分配与判据编号不完全一一对齐，总量仍 **+14**。
5. **判据⑤ 收紧**：计划写「相邻帧差 ≤ 1e-3」，实测断言「每帧 `delta` 与 `v·dt` 差 < 1e-4」——比「相邻帧差」更严（前者允许整体漂移，后者钉住每帧绝对值），也更能抓「回绕帧只算一段」的缺陷（漏一段会差 −0.95，量级差四个数量级）。
6. **剥离的职责分界**：计划写「采样后接根运动应用（剥离根轨道 + 写节点平移 + 累加）」，实测把「哪条绑定该被剥」放进 core 的 `RootMotionFrame.stripped`（`Option<u32>`，指向 `AnimInstance::bindings` 下标），真正「跳过平移」由 `scene::anim` 写回处按三元组第三位执行。core 不需认识「实体」，runtime 不需认识「绑定表」。
7. **`state_hash` 不入哈希并说明**：累积器与上一帧采样点是**运行期求值产物**，与 `animations` 播放进度、F02 事件快照同性质。`state_hash.rs` 在 F01/F02 后只剩 1 行额度，装不下 `path + scale + yaw_only` 三字段混合；硬塞一行会让哈希覆盖变成半截口径（只哈希 `path` 而不哈希 `scale`，改 `scale` 检测不到），比不入哈希更危险。故按 F02 先例**不入哈希**，`state_hash.rs` 保持零改动。

---

## 7. F04 两骨骼 IK（脚部贴地）

**目标**：地形起伏下双脚 IK 贴合高度误差 **< 2 cm**，且顺序为"先根运动后 IK"。

**文件落点**

| 文件 | 动作 | 规模 |
|---|---|---|
| `r3e-core/src/anim_ik.rs` | 新建：两骨骼解析解 + 夹紧 + 退化计数 | ≈150 |
| `r3e-core/src/scene/anim_ik.rs` | 新建：链定位、父链世界矩阵现算、逐帧解算与回写 | ≈180 |
| `r3e-core/src/scene.rs` | `AnimDecl` +`ik: Option<IkDecl { chains: Vec<IkChainDecl{ hip, knee, foot, ground_offset, weight }> }>` | +10 |
| `r3e-core/src/scene/anim.rs` | `update_animations` 尾部调用 IK 阶段（顺序：③④⑤） | +6 |

**判据**

1. 地形含台阶 0.15 m 与 25° 坡时，双脚 `|foot_world_y − (ground + offset)|` 逐帧最大 **< 2 cm**（600 帧全采样，最大值断言）；
2. 顺序：关根运动时 IK 目标不变；开根运动时 IK 目标随实体平移同步（差值 = 根位移）；
3. 超伸/腿长不足夹紧到 `L1+L2−ε` 并计数，全程无 `NaN`（断言 `is_finite`）；
4. 未声明 `ik` → 既有场景逐帧姿态**逐位不变**（零变化守护）；
5. 无地形（`sample_height` 返回 `None`）→ 该帧跳过 IK 并计数，不报错、不 panic；
6. 非等比缩放父链 → 跳过该腿并 warn 计数（不做近似解）。

**预算**：tests **+14**（core +11、editor-host +3）。

**提交**：`feat(m2-F04): 两骨骼脚部 IK 贴地`。

### 7.1 实施记录（2026-11-29 落地）

**提交**：`feat(m2-F04): 两骨 IK 脚部贴地（tests 2533->2547）`，父 `1867476`（F03），本地提交不 push；提交号见 `git log -1`。

**实测落点**（12 文件，+1801 / −6）

| 文件 | 动作 | 实测 |
|---|---|---|
| `r3e-core/src/anim_ik.rs` | 新建：`IkDecl` / `IkChainDecl{hip,knee,foot,ground_offset,weight}` / `IkState`（八计数：`frames/solved/clamped/skipped_no_terrain/skipped_nonuniform_scale/skipped_missing_node/skipped_degenerate/rejected_nonfinite`）/ `solve_two_bone`（夹紧到 `L1+L2−IK_REACH_EPS`，`acos` 入参 `clamp(-1,1)`）/ `ground_height` / `is_uniform_scale` | 539 行 |
| `r3e-core/src/scene/anim_ik.rs` | 新建：`Scene::apply_foot_ik`——链定位、父链世界矩阵**现算**（不读上一帧 `node.world`，带帧内缓存）、`world_now` 就地求值、`blend_rotation` 按 `weight` 混合、判据④⑤⑥的跳过与计数 | 249 行 |
| `r3e-core/src/scene.rs` | `AnimDecl` 增 `ik: Option<IkDecl>`（`skip_serializing_if`，缺省不落键） | +8 |
| `r3e-core/src/scene/anim.rs` | `update_animations` 尾部接 `apply_foot_ik()`（D21 FP6=A：③采样 ④写回 ⑤IK 闭环）；同时去掉 `writes.is_empty()` 早退 | +4 / −3 |
| `r3e-core/src/anim.rs` | `AnimInstance` 增 `pub ik: IkState` | +6 |
| `r3e-core/src/lib.rs` | `pub mod anim_ik;` 模块注册 | +1 |
| `r3e-runtime/src/asset_scene.rs` | 装配时 `inst.ik.set_decl(decl.ik.clone())`（仅赋值，无逻辑） | +2 |
| `r3e-core/tests/anim_event.rs` | F01 既有 `AnimDecl` 字面量补 `ik: None`（编译适配，不改断言） | +1 |
| `r3e-core/tests/anim_ik.rs` | 新建 14 条 | 583 行 |
| `r3e-core/tests/anim_ik_rig/mod.rs` | 新建：夹具（spawn 双链髋-膝-脚、`flat`/`wide_flat`/`step_terrain`/`slope_terrain`/`far_terrain`、位模式采样与误差探针） | 349 行 |
| `assets/scene.schema.json` | `scene_schema_dump` 重生成：仅新增 `IkDecl` / `IkChainDecl` 定义与 `anim.ik` 属性 | +57 |
| `xtask/tests_baseline.json` | `r3e-core` 726→**740**、`total` 2533→**2547**，`_comment` 追加 F04 增量与「不入 `state_hash`」理由 | 3 改 |

> 硬约束复核：`r3e-runtime/src/app.rs`、`r3e-script/src/lib.rs`、`r3e-core/src/state_hash.rs` **零改动**（diff 未触及）；`gen-capabilities` 仍为 commands **419** / rpc **85** / script_only **334** / domains **18** / invariants **45**（未加 RPC / 命令 / 不变量）；回放金标 `385482eb033d2964` 未漂移（verify 第 4 步 `[replay] 600 帧 / 10 个采样点 / 两次运行哈希完全一致`）；`lint-size` 扫描 490 个 `.rs`，`size_debt` **20 项全部未上涨**；`dep-check` 违规 **0**。`cargo xtask verify` **11 步全绿**。

**判据 → 测试对照（core 14）**

| 判据 | 测试 |
|---|---|
| ① 0.15 m 台阶 600 帧双脚误差 < 2 cm | `step_terrain_keeps_both_feet_on_ground_for_600_frames`（实测最大 **0.0008 m**） |
| ① 25° 坡 600 帧双脚误差 < 2 cm | `slope_terrain_keeps_both_feet_on_ground_for_600_frames`（实测最大 **0.0011 m**） |
| ② 开根运动时目标随实体平移 | `ik_target_follows_root_motion_instead_of_standing_still`（1 m/s 跑 600 帧：实体 9.85 m、脚踝同量级同步、相对实体偏移恒定，容差 `3·dt·v`；「原地不动」的实现会让脚踝位移掉到 0） |
| ③ 超伸夹紧、无 NaN/Inf | `overreach_clamps_to_max_reach_without_nan`（地面压到 −1 m，60 帧 ×2 链全被夹紧，`last_reach ≤ L1+L2`，逐帧 `all_finite`）、`solve_two_bone_puts_foot_exactly_on_reachable_target`（可达目标回代 FK 落点等于目标） |
| ④ 未声明 `ik` 逐帧逐位不变 | `undeclared_ik_leaves_pose_bit_identical`（300 帧位置/旋转/缩放三段 `to_bits` 全等） |
| ⑤ 无地形 / 点落块外跳过并计数 | `missing_terrain_and_outside_patch_are_counted_as_skips`（两种成因都计 `skipped_no_terrain`，不 panic） |
| ⑥ 非等比缩放放弃并计数 | `nonuniform_scale_leg_is_skipped_not_approximated`（计 `skipped_nonuniform_scale`，姿态保持不复算） |
| `ground_offset` 抬升目标 | `ground_offset_lifts_target_above_terrain` |
| `weight` 语义（补） | `zero_weight_chain_keeps_pose_but_still_solves`、`half_weight_blends_pose_between_rest_and_ground` |
| 缺关节路径不 panic | `missing_joint_path_counts_and_never_panics`（计 `skipped_missing_node`） |
| 跨帧幂等（写回不得成为下一帧输入） | `ik_is_idempotent_across_frames_without_anim_tracks`（无轨道输入时第 2 帧起姿态逐位不动） |
| 落盘契约不变 | `ik_decl_serializes_without_default_keys_and_roundtrips`（缺省 `chains`/`weight`/`ground_offset`/`ik` 均不输出键，往返逐字段相等） |

**与计划的偏差（据实留痕）**

1. **测试分配**：计划 core **+11** / editor-host **+3**，实测 core **+14** / editor-host **+0**。原因：`app.rs` 硬约束零改动后，editor-host 没有新的 IK 入口可断言；IK 阶段挂在 core 的 `update_animations` 尾部（FP6=A），六条判据全部可在 core 侧用 `Scene` + `TerrainPatch` 直接构造，比跨 crate 绕一圈更贴判据本身。`r3e-editor-host` 计数 151→151，总量仍 **+14**。
2. **文件规模**：计划 core ≈150 / `scene/anim_ik.rs` ≈180，实测 **539 / 249**。原因同 F03——为「可诊断」写足了八类计数与模块级文档（含「为什么不进 `state_hash`」整节），以及父链世界矩阵现算 + 帧内缓存、`blend_rotation` 与旋转混合的边界处理。
3. **测试文件触发 `lint-size`**：`tests/anim_ik.rs` 一度到 890 行（阈值 800），故把夹具与探针整体抽到 `tests/anim_ik_rig/mod.rs`（349 行，主文件 583 行）；`size_debt` 未新增条目。
4. **`update_animations` 去掉 `writes.is_empty()` 早退**：IK 挂在写回之后，若沿用早退，「本帧没有轨道写回」的实例（例如只绑了 IK 的静态角色）就永远不跑 IK。实测改为始终进入尾部阶段——无实例声明 `ik` 时 `apply_foot_ik` 首次扫描即返回、零写入，判据④ 的逐位测试兜住这条路径。这是本卡唯一触及既有时序的地方。
5. **判据② 的一帧先后**：根运动在采样阶段提取、由实体在 `update_animations` 之后写平移，IK 读到的位置比「本帧位移已落地」早一步（D9 的形状）。故断言取「脚踝与实体位移之差 < `3·dt·v`」，而不是严格相等；同时用「相对实体偏移恒定」把「目标留在出生点」的实现钉死。
6. **schema 由工具重生成**：`AnimDecl.ik` 是落盘字段，`assets/scene.schema.json` 用 `scene_schema_dump` 重生成，手改被禁（+57 全为新增定义与 `anim.ik` 属性）。
7. **verify 两次红于链接器**：`cargo test --workspace` 报 `undefined reference to core::ptr::drop_glue::<[String]>`（增量缓存损坏，F03 同症）。`cargo clean -p r3e-core` + `CARGO_INCREMENTAL=0` 后 11 步全绿；这是环境问题，与代码无关，留痕备查。

---

## 8. F05 判据测试与能力登记

**目标**：事件与 IK 变成可被 CLI/脚本断言的**命令面**，并登记 1 条文档层不变量。

**文件落点**

| 文件 | 动作 |
|---|---|
| `cmd_spec/anim.rs` | +6 条命令（461 → ≈540） |
| `r3e-protocol/src/lib.rs` L152 + `dispatch` | `RPC_METHODS` +2（85 → 87） |
| `r3e-editor-host/src/api/anim.rs` | +2 读侧方法（164 → ≈240） |
| `r3e-script/src/api/anim_morph.rs` | +4 条 `register_fn`（317 → ≈360） |
| `r3e-doc/src/validate/anim.rs` | 新建校验层（≈90），报 `anim.event_frame_out_of_range` |
| `r3e-doc/src/validate/invariants.rs` | `ISSUE_CODES` 45 → 46；layer 白名单 +`anim` |
| `xtask/src/gen_capabilities.rs` | `EXPECTED_COMMANDS` 419 → 425；重生成 `docs/capabilities.json` |

**命令面（6 条，全部 `Domain::Anim`）**

| 命令 | 形态 | 说明 |
|---|---|---|
| `anim_events(inst)` | 纯脚本 | 读本帧排队事件（frame/name） |
| `set_anim_events_enabled(inst, enabled)` | 纯脚本 | 事件开关（默认开） |
| `anim_root_motion(inst)` | 纯脚本 | 读累积位移 `(x, y, z, yaw)` |
| `set_anim_root_motion(inst, enabled, scale)` | 纯脚本 | 根运动开关与缩放 |
| `anim_foot_ik(inst)` | **rpc `anim.foot_ik`** | 读每脚目标/当前高度/误差（CLI 可断言 <2cm） |
| `set_anim_foot_ik(inst, enabled, weight, ground_offset)` | 纯脚本 | IK 开关与参数 |

另 `anim.events`（**rpc**）作为只读序列通道（CLI `rpc --method anim.events` 取事件序列做 F02/F06 断言）。

**判据**

1. `anim.event_frame_out_of_range`：帧号 ≥ `ceil(duration*fps)` 的场景报出该码、合法场景静默；
2. 6 条命令入 `cmd_spec`，其中 2 条带 rpc；`commands 419 → 425`、`rpc 85 → 87`、`domains 18 持平`；
3. `script_only` 334 → **338**（+6 命令、+2 rpc → 4 条无 rpc，按 E 阶段 §11.2 已回写的口径：**只禁"无脚本注册点且无 rpc 的死条目"，不禁止有注册点的纯脚本命令**）；
4. 三源一致绿（`cmd_spec` / `RPC_METHODS` / `capabilities.json`），`gen-capabilities --check` 通过；
5. 4 条纯脚本命令均有真实 `register_fn`（不得挂空注册点）。

**预算**：tests **+6**（doc +2：不变量正反例；protocol +1：方法表与 dispatch 臂对齐；editor-host +2：读侧投影；core +1：`cmd_spec` 计数守卫）。

**提交**：`feat(m2-F05): 动画事件/根运动/IK 命令与 event_frame 不变量`。

---

## 9. F06 可玩性回归 4

**目标**：角色在地形上行走——**脚不悬空**、**事件驱动的脚步声在正确帧出现**，且自动断言。

**文件落点**

| 文件 | 动作 |
|---|---|
| `assets/labs/anim_terrain/anim_terrain.r3e.json` | 新建：地形块（台阶 + 坡）+ 角色骨架节点树 + `assets[]` 带 `events` / `root_motion` / `ik` 声明（命名对齐既有 `stairs_lab.r3e.json` / `terrain_roam.r3e.json`） |
| `assets/labs/anim_terrain/scripts/walk.rhai` | 新建：脚本运动学**关闭**（不调 `physics_raycast` 贴地）、仅脚 IK 与事件驱动，避免与根运动双位移 |
| `r3e-core/tests/anim_regression.rs` | 新建 ≈220：headless 固定步进 600 帧回归 |

**判据**

1. **脚不悬空**：600 帧内双脚 `|foot_y − (ground + offset)|` 最大值 < 2 cm，且"悬空帧（>2cm）占比 = 0"；
2. **脚步声在正确帧**：事件帧序列与足部触地帧序列（`foot_y` 由下降转上升的极值帧）逐项对齐，容差 ≤ 1 帧；runtime 音频调用计数 = 事件数；
3. **确定性**：两次运行的事件序列与 `foot_y` 轨迹逐位相等；
4. **零变化反向判据**：同一 lab 去掉 `events` 声明后，音频调用计数 = 0（证明脚步声确由事件驱动，而非脚本硬播）。

**预算**：tests **+4**（core +3：贴地/帧对齐/确定性；runtime +1：音频调用计数）。

> **为什么不做成"真跑 GUI"**：`r3e-cli` 无 lab 运行子命令（`args.rs` 共 15 个子命令：`apply / begin / commit / describe / find / help / intent / preview / query / replay / rollback / rpc / stats / tx / verify`，无 `lab`），`scene-verify` 只扫 `assets/verify`（不扫 `labs`）。故 F06 的可玩性回归只能在 headless 测试里跑固定步进 + 手工 `r3e-app` 目视复核（§14 `R8`）。

**提交**：`feat(m2-F06): 动画贴地可玩性回归`。

---

## 10. 判据写法与测量口径

| 判据类型 | 写法要求 | 反例（禁止的写法） |
|---|---|---|
| 事件触发 | 断言 `(frame, name, instance)` **序列逐项相等** | ❌ 只断言 `fired == true` |
| 确定性 | 同 dt 跑两次、逐位比较；两次运行在**同一进程内独立 Scene** | ❌ 只跑一次 |
| 根运动 | `accum` 与 `v*t` 数值差 < 1e-4 | ❌ 只看"位置变了" |
| IK 贴地 | 逐帧取 `|foot_y − ground|` 的**最大值** < 0.02 | ❌ 取平均或抽查 3 帧 |
| 零变化 | 未声明新字段时，姿态/hash/字节**逐位相等** | ❌ "看起来一样" |
| 溢出/退化 | 断言**计数字段**，不允许静默丢弃 | ❌ `let _ = queue.pop_back()` |
| 顺序（先根后 IK） | 开关根运动后比较 IK 目标位移量 | ❌ 只读代码注释 |

---

## 11. 必拍板决策项（FP1–FP8）与阻塞点

> 编号用 `FP`，与 E 阶段 `P1`–`P6` 区分。回写口径：`M2_DECISIONS.md` 现存 **D1–D20（已全部拍板）**——其中 `D20` 已于 2026-11-26 由 E 阶段 `P1`–`P6` 占用并回写；**F 阶段新写 `D21`**（`FP1`–`FP8` 八项全采结论，2026-11-28 已回写）。编号无撞号风险，**F01 不再需要补写 `D20`**。每项给出推荐档、代价与阻塞卡。

### FP1 事件载体与哈希口径 —— **阻塞 F01**

| 档 | 方案 | 代价 | 评价 |
|---|---|---|---|
| A | 片段级：`AnimClip.events`（资产） | 最贴 F01 判据字面"随片段采样"；但事件**不进文档** → F05 的 1 条不变量**无对象**（`validate` 只校验文档）；编辑器不可编辑 | 不推荐，卡死 F05 |
| **B** | **场景级：`AnimDecl.events`（文档）** | 动 `scene.rs` +8、`state_hash` +12、schema 重生成 | **推荐**：不变量有对象、命令有写路径、可 undo、CLI 可复现、`default` 空 → 既有场景金标不漂 |
| C | 双层：片段内嵌事件 + 场景侧"事件名→音效"映射 | 双数据源 + 两处校验，工作量最大（预算外） | M3 再议 |

**推荐 B**，并保留一句兜底：`AnimDecl.events` 的 `clip` 字段限定生效片段（换片段则事件不匹配而跳过），语义上仍满足"随片段采样"。
**阻塞点**：FP1 未定 → F01 无法开工（数据结构冻结不了）。

### FP2 帧号判定与 fps 基准 —— **阻塞 F01/F02**

| 档 | 方案 | 评价 |
|---|---|---|
| **A** | **`frame: u32` + `AnimDecl.fps`（缺省 30），判定用 `floor(t*fps)` 与半开区间** | **推荐**：纯整数语义、与 dt 解耦、循环/倒放统一 |
| B | 全局 60 Hz 逻辑帧（与 `fixed_dt` 绑死） | 变 dt 下解码错位，且把动画绑死在物理帧率上 |
| C | 浮点秒 | 违 D8=A（重放逐帧一致的前提是整数口径） |

**注意**：`fps` 必须在**声明侧**可覆盖（30 是缺省，不是常量）——行走循环 24 fps 的资产直接用 30 会漂。

### FP3 事件分发形态与队列上限 —— **阻塞 F02**

| 档 | 方案 | 评价 |
|---|---|---|
| **A** | **core 排队列 + `drain_anim_events()` 拉取，上限 256/帧，溢出计数** | **推荐**：core 零依赖不破；runtime 已 allow `r3e-audio`，消费在 runtime |
| B | core 定义回调 trait（push） | core 要引宿主抽象，破坏"零引擎依赖" |
| C | 两者并存 | 双通路 = 双份判据，M2 不需要 |

### FP4 根运动来源与归属 —— **阻塞 F03/F06**

| 子项 | 档 | 方案 | 评价 |
|---|---|---|---|
| 来源 | A | 按根骨骼命名约定自动识别 | 依赖命名，一键即错 |
| 来源 | **B** | **`AnimDecl.root_motion { path, scale, yaw_only }` 显式声明** | **推荐**：可被 schema/doc-gate 管住，无猜测 |
| 来源 | C | `AnimBinding` 扩展标注 | 绑定是运行期表，不落盘，不可编辑 |
| 归属 | **b1** | **runtime 直写节点局部平移 + 累积器** | **推荐**：不改 `app.rs`，命令可读累积量 |
| 归属 | b2 | 交脚本层做位移 | `M2_PLAN` 只要求"驱动实体"，脚本层已有一套运动学，叠加即双位移 |
| 归属 | b3 | 只产 delta 不应用 | 判据"驱动实体"无法断言 |

**必须同时拍板互斥口径**：`root_motion` 与脚本运动学**同开时以哪一路为准**（推荐：显式声明 `root_motion` 优先，脚本侧 `walk.rhai` 关闭贴地；`character_stairs` 现有 lab 保持不变，避免既有回归红）。

### FP5 IK 数据与目标来源 —— **阻塞 F04**

| 子项 | 档 | 方案 | 评价 |
|---|---|---|---|
| 链声明 | A | 命名后缀扫描（`_thigh/_shin/_foot`） | 对资产命名强依赖 |
| 链声明 | **B** | **`AnimDecl.ik.chains[{hip,knee,foot,ground_offset,weight}]` 显式声明** | **推荐**：与 FP1/FP4 同侧，schema 可管 |
| 目标来源 | **a** | **`TerrainPatch::sample_height`（core L117）** | **推荐**：core 自足，headless 可断言 <2cm，不破依赖规则 |
| 目标来源 | b | physics 射线 | 脚本层确有 `physics_raycast`（`assets/labs/character_stairs/scripts/walk.rhai` 正在用），但 **core 侧取不到**（依赖方向反了），headless 一致性也差 |
| 目标来源 | c | 混合（有物理用射线，无则地形） | 双路径双判据，M2 不做 |

### FP6 IK 执行阶段挂点 —— **阻塞 F04（与 `size_debt` 硬冲突）**

| 档 | 方案 | 评价 |
|---|---|---|
| **A** | **挂在 `update_animations` 尾部闭环（自算父链世界矩阵）** | **推荐**：`app.rs` **零改动**，`size_debt` 只降不涨的红线不破 |
| B | 在 `app.rs` L905 之后加新阶段 | **必红**：`app.rs` 2816 在册，+1 行即门禁失败 |
| C | 挂 `editor-host` | 只有编辑器有 IK，headless 无法自动断言 → F04/F06 判据落不了地 |

### FP7 事件→音效接线 —— **阻塞 F06**

| 档 | 方案 | 评价 |
|---|---|---|
| **A** | **runtime 消费队列 + lab 脚本给定"事件名→音效键"映射，调 `r3e-audio::play`** | **推荐**：`r3e-runtime.allow` 已含 `r3e-audio`，零新依赖；headless 用计数断言 |
| B | 只计数不发声 | 判据"脚步声"退化成"事件有触发"，说服力不足 |
| C | 场景新增"事件→音效"字段 | 多一处序列化接缝（+schema/hash/validate），预算外 |

### FP8 命令面、域归属与不变量选型 —— **阻塞 F05**

| 子项 | 档 | 方案 | 评价 |
|---|---|---|---|
| 域 | **A** | **全部归 `Domain::Anim`** | **推荐**：`domains` 18 持平（预算 0） |
| 域 | B | 新开 `Domain::AnimEvent` | 破预算，且 `Domain` 枚举一动即 3 处白名单 |
| 不变量 | **A** | **`anim.event_frame_out_of_range`（新 `anim` 校验层）** | **推荐**：唯一能挂在"文档字段"上的错，且 FP1=B 后必有对象 |
| 不变量 | B | `anim.ik_chain_invalid`（链节点不存在/腿长为 0） | 也可，但属"引用错"，与 `refs` 层语义重叠 |
| 不变量 | C | `anim.root_track_missing` | 只在运行期可判（轨道来自导入资产，不在文档）→ 落不了地 |

### 阻塞点清单（非决策类，需在对应卡开工前处理）

| # | 阻塞点 | 影响 | 处置 |
|---|---|---|---|
| **B1** | `tests_baseline.total = 2489` → 实测 **2495**（`062d18d` 未回写）；**✅ 已闭合（`92734ca`）** | F01 起算错位 6 条，五卡预算连锁漂移 | **已执行（`92734ca`）**：`crates` 与 `total` 已回写 2495（原计划为 F01 提交内对齐，`_comment` 记明"E 收口后 `062d18d` 增 6 条"），该 6 条**不计入 F 的 +62** |
| **B2** | `app.rs` 2816 在册，只降不涨 | IK/事件无处挂 | FP6 = A（`update_animations` 内闭环） |
| **B3** | `state_hash.rs` 763 / 上限 800，余量 **37 行** | 事件混合最多 +12，超则只能先拆模块（会牵动 `doc-gate`/三源门） | 事件混合只写 `frame/name/clip` 三字段，禁止顺手重构 |
| **B4** | `validate/` 无 `anim` 层 | 新增层要同步 `ISSUE_CODES` + layer 白名单 + `capabilities.json` 重生成 | 集中在 F05 一卡收口，三源一致门必跑 |
| **B5** | `assets/labs` 无动画回归场景；`scene-verify` 不扫 `labs`；`r3e-cli` 无 lab 子命令 | F06"可玩性回归"无法 CLI 直跑 | 回归落成 `r3e-core/tests/anim_regression.rs` headless 固定步进；lab 仅作人工目视 + 资产真源 |
| **B6** | `r3e-runtime` 不得依赖 `r3e-character` | IK 拿不到角色胶囊/射线 | FP5 = a（core `sample_height`） |
| **B7** | 回放金标 `385482eb033d2964` | 事件入文档后若默认值处理不当即漂移 | F01 判据④（无事件场景 hash 逐位相等）作为硬门 |

---

## 12. 门禁配平

### 12.1 tests +62 的六卡分配

| 卡 | 增量 | crate 落点 |
|---|---|---|
| F01 | **+12** | core `tests/anim_event.rs`（往返 3 / 整数与负值 2 / 空集合字节不变 2 / 顺序保真 2 / fps 2 / span 边界 1） |
| F02 | **+12**（实测 core **+10** / doc **+2**，见 §5.1 偏差①） | 计划 core +6（区间 / 回绕 / 停播 / 多实例 / 上限 / 不入 hash）+ runtime +3 + doc +3 |
| F03 | **+14** | core **+9**（积分一致 / 剥离 / 零变化 / 互斥 / 回绕连续 / yaw / 缩放 / 无根轨 / 累积器）+ runtime **+5** |
| F04 | **+14** | core **+11**（贴地 / 顺序 / 夹紧 / NaN / 零变化 / 无地形 / 非等比跳过 / 权重 / 偏移 / 多链 / 帧率无关）+ editor-host **+3** |
| F05 | **+6** | doc **+2**（不变量正反例）+ protocol **+1**（方法表/臂对齐）+ editor-host **+2**（读侧投影）+ core **+1**（命令计数守卫） |
| F06 | **+4** | core **+3**（贴地 / 帧对齐 / 确定性）+ runtime **+1**（音频计数） |
| 合计 | **+62** | 按 crate：core **+42**（696→**738**）、runtime **+9**（73→**82**）、doc **+5**（177→**182**）、editor-host **+5**（151→**156**）、protocol **+1**（78→**79**） |

> 落点自检：`42+9+5+5+1 = 62` ✓
> 全局口径：以**计划基线 2489** 起算 → **2551**；以**实测 2495** 起算 → **2557**。`B1` 已闭合（`92734ca`，`tests_baseline.total` 实测即 2495），F 阶段**一律按实测 2495 起算**，最终数写 **2557**（多出的 6 条不是 F 的加测，是 E 收口后 `062d18d` 未回写基线的历史滞后）。
> **与 `M2_PLAN §4` 目标值 2567 的关系**：2567 = 基线 1817 + 各阶段预算下限（+256/+82/+108/+82/+58/+62/+58/+44）的理论累加值。因 A03b 实测比预算少 48 条（+8 而非 +56，端口化按零行为变化处理）、E 实测比预算多 5 条等多重偏差，**实测到 E 收口已是 2489，F 收口 2557 本身已超过 2567**。故本阶段不追平 2567，仍按"只增不减"如实记账；`AI_ROADMAP §0.2` 的目标值在 M2 收口（H05）时按实测重算回写。

### 12.2 其他门禁

| 计数 | 现 | F 后 | 落点 |
|---|---|---|---|
| `commands` | 419 | **425** | `cmd_spec/anim.rs` +6；`EXPECTED_COMMANDS` 同卡改 |
| `rpc` | 85 | **87** | `RPC_METHODS` +2（`anim.events` / `anim.foot_ik`） |
| `script_only` | 334 | **338** | 由 `commands − rpc` 现算；+4 为 `FP8=A`（全归 `Domain::Anim`、不新开 `Domain::AnimEvent`）下 `commands − rpc` 的机械结果，按 §14 `R7` 在 F05 提交内追加第二处脚注留痕 |
| `domains` | 18 | **18** | 全归 `Domain::Anim`（FP8=A） |
| `invariants` | 45 | **46** | `ISSUE_CODES` +1（`anim.event_frame_out_of_range`，新 `anim` 层） |
| `size_debt` | 20 条 | **20 条** | 新增文件均 <800；`scene.rs` 636→≈676、`cmd_spec/anim.rs` 461→≈540、`scene/anim.rs` 313→≈384 全部有余量；`state_hash.rs` 763→≈775（余量 22）；`app.rs` **零改动** |
| `dep_debt` | 0 | **0** | 不新建 crate；`r3e-runtime` 复用既有 `r3e-audio` 边 |

### 12.3 拍板后需回写的文档（各卡落地时随卡完成）

| 文档 | 内容 | 何时 |
|---|---|---|
| `M2_DECISIONS.md` | ✅ **已完成（2026-11-28）**：追加 **D21**（F 阶段 `FP1`–`FP8` 八项全采）；`D20`（E 阶段 `P1`–`P6`）此前已回写，无需补写 | 已随入库提交完成 |
| `M2_PLAN.md` | §3.6 F 行状态更新；§4 规则 4 追加第二处 `script_only` 脚注（`334 → 338`，与 E04 的 `R1` 脚注并列）；§8 当前进度 | F01 / F05 / F06 |
| `docs/m2/README.md` | 索引登记 `M2_F_PLAN.md`（未拍板 → 已拍板） | F01 |
| `AI_ROADMAP.md §0.2` | F 阶段状态与判据进度；把 tests 数字从 2489 校正为实测口径 | F06 |
| `docs/ARCHITECTURE.md` | 新增"动画事件 / 根运动 / 脚部 IK"章节（顺序、口径、零变化保证） | F06 |
| `docs/capabilities.json` | 生成物重生成（禁手改） | F05 |
| `xtask/tests_baseline.json` | 每卡 crate 数与 `total` + `_comment`；`B1` 已闭合（`92734ca`），F01 直接按 2495 起算 | 每卡 |

---

## 13. 执行顺序

| 步 | 卡 | 起算基线（tests / commands / rpc / invariants） | 产出 | 验收点 |
|---|---|---|---|---|
| 0 | **B1 对齐**（✅ 已完成 `92734ca`） | 2495 / 419 / 85 / 45 | 仅 `tests_baseline.json`（2489 → 2495，**已回写**） | 该 6 条**不计入 F 增量**；**F01 可直接开工，无需再执行本步** |
| 1 | **F01** | 2495 / 419 / 85 / 45 | `anim_event.rs` + `AnimDecl.events`/`fps` + schema | **2507**；无事件场景 hash 与字节不变；金标未漂 |
| 2 | **F02** | 2507 / 419 / 85 / 45 | 事件判定 + 队列 + runtime 消费骨架 | **2519**；两次重放事件序列逐项相等 |
| 3 | **F03** | 2519 / 419 / 85 / 45 | `anim_root_motion.rs` ×2 + `root_motion` 声明 | **2533**；`accum` 与 `v*t` 差 <1e-4 |
| 4 | **F04** | 2533 / 419 / 85 / 45 | `anim_ik.rs` + `scene/anim_ik.rs` + `ik` 声明 | **2547**；贴地误差 <2cm；`app.rs` 零改动 |
| 5 | **F05** | 2547 / 419 / 85 / 45 | 6 命令 + 2 rpc + `anim` 校验层 + 重生成能力表 | **2553** / **425** / **87** / **46**；三源一致绿 |
| 6 | **F06** | 2553 / 425 / 87 / 46 | `assets/labs/anim_terrain/` + `tests/anim_regression.rs` | **2557**；`cargo xtask verify` 11 步全绿 |

> **等臂校验**：`2495 +12+12+14+14+6+4 = 2557` ✓
> **每卡通用规程**（`M2_PLAN §5`）：① 开工 `git status --short` 为空；② 一卡只改本卡文件族；③ 判据先行（先写红）；④ `cargo xtask verify` 11 步全绿；⑤ 一卡一提交 `feat(m2-F0X): …`，**不 push**；⑥ 文档与基线同卡回写；⑦ 失败就地修，禁止带红进下一卡。
> **关键路径估算**：F01 1.5 / F02 2.0 / F03 2.0 / F04 2.5 / F05 1.5 / F06 1.0 ≈ **10.5 人日**，严格串行（F02–F06 逐卡硬依赖）。

---

## 14. 风险与回滚

| # | 风险 | 处置 |
|---|---|---|
| `R1` | 基线滞后 6 条（2489 vs 2495）致预算连锁漂移 | ✅ **已闭合（`92734ca`）**：`total` 已回写 2495，§13 步 0 无需再执行，F01 按 2495 起算 |
| `R2` | `app.rs` 2816 在册只降不涨，IK 无处挂 | FP6=A：IK 在 `update_animations` 尾部闭环；任何"顺手在 `app.rs` 加一行"都会红 |
| `R3` | `anim_blend.rs` 2178 / `blend_space.rs` 2759 在册 | 事件与 IK **不得**挂层/挂混合空间；判据也只针对主片段与腿链 |
| `R4` | `state_hash.rs` 余量 37 行 | 事件混合限 +12 行；若超，只能新建 `state_hash/anim.rs` 子模块（会牵动 `doc-gate`，需单独评估） |
| `R5` | IK 需自算父链世界矩阵；非等比缩放父链会退化 | 只处理平移+等比缩放；非等比跳过该腿并 warn 计数（F04 判据⑥） |
| `R6` | 根运动 vs 脚本运动学双位移 | FP4 互斥开关 + F06 判据①（脚不悬空）兜底；`character_stairs` 现有 lab 保持零改动 |
| `R7` | `script_only 334 → 338` 与 `M2_PLAN §4` 规则 4 字面冲突 | 复用 E04 已建口径：规则 4 已于 2026-11-26 挂"无死条目"脚注（`R1`，随 E04 回写）。F05 提交内**追加第二处脚注**（记 `script_only 334 → 338` 为 `FP8` 下机械结果、4 条均有真实 `register_fn`）；脚注未落**不得**提交 F05 |
| `R8` | F06 无法 CLI 直跑（无 lab 子命令、`scene-verify` 不扫 `labs`） | 回归落 headless 测试；lab 作为资产真源 + 人工 `r3e-app` 目视；**不得**为此改 `scene-verify` 扫描范围（会牵动全部 lab） |
| `R9` | 事件队列溢出静默丢事件 | 上限 256/帧 + `overflow` 计数 + 判据断言；禁止 `let _ = pop` |
| `R10` | 帧号越界事件（资产 fps 与声明 fps 不一致）在运行期才暴露 | F05 的 `anim.event_frame_out_of_range` 前置拦截 + F01 判据③ 的越界边界测试 |

**回滚点（统一口径）**：每卡一个提交，回滚 = `git reset --hard HEAD~1`。

| 卡 | 回滚注意 |
|---|---|
| B1 | 已闭合（`92734ca`）；只动 `tests_baseline.json`，回滚无损 |
| F01 | 动 schema 与 `state_hash`，回滚必须与 `assets/scene.schema.json` 同批还原，否则 `doc-gate` 残留红 |
| F02 | 依赖 F01 数据结构 → 回滚须在 F03 开工前 |
| F03 | 根运动改动含 `AnimDecl` 字段，回滚后 F04 起算无效 |
| F04 | `scene/anim.rs` 尾部新增 IK 阶段；回滚须与 `scene/anim_ik.rs` 同批删除 |
| F05 | `capabilities.json` 为生成物，与 `EXPECTED_COMMANDS` 同批还原；`ISSUE_CODES` 与 layer 白名单必须同退 |
| F06 | 只新增资产与测试文件，回滚干净（lab 目录随之删除） |

**降级/止损条款**：若某卡连续 2 次 `cargo xtask verify` 仍红且定位不到单点，**允许**拆成两提交（先结构后判据），但必须在提交信息写明原因，**不得**降低判据口径（如把 2cm 改 5cm）、**不得**把红测试 `#[ignore]`。

---

## 15. 明确不做

| # | 不做 | 归属 / 理由 |
|---|---|---|
| 1 | 动画事件→音频的**资产级**绑定（`.ogg` 路径写进片段） | 属音频资产管线，M2 不含；F06 用 lab 脚本映射 |
| 2 | 混合层 / 混合空间内的事件与 IK | `anim_blend.rs` 2178 / `blend_space.rs` 2759 在册，碰即涨债（`R3`） |
| 3 | 全身 IK / 手臂 IK / 多人 IK 解算器 | 只做两骨骼脚部（F04 原文） |
| 4 | 物理射线取地面高度 | FP5=a 已否决（headless 一致性与依赖成本） |
| 5 | 新建 `Domain::AnimEvent` | `domains` 预算 0（FP8） |
| 6 | 在 `app.rs` 里加 IK/事件阶段 | `size_debt` 只降不涨（FP6/R2） |
| 7 | 给 `r3e-runtime` 加 `r3e-character` 依赖 | `dep_rules` 禁止；角色求解留在 editor-host/脚本层 |
| 8 | 改 `scene-verify` 扫描 `assets/labs` | 会牵动全部既有 lab 的期望文件，属 G 阶段精力 |
| 9 | 给 `r3e-cli` 加 `lab` 子命令 | CLI 面变更超 F 预算；F06 走 headless |
| 10 | 根运动的俯仰/翻滚分量应用 | 只取 yaw（F03 判据⑥）；全身随动画翻滚属渲染/物理域 |
| 11 | 事件去重、按帧自动排序 | 落盘保序（F01 判据⑥），去重是编辑行为不是加载行为 |
| 12 | 新增 crate / 给 `r3e-script` 加依赖 | `dep_debt` 必须 0 |

---

## 16. F07 收口记录：根位移与实体变换解耦（2026-12-02）

> 本节为 F01–F06 收口后的追加卡（方案见 `docs/m2/根位移与实体变换解耦及地形飞行适配方案.md`），只记录落地与实测，不改前文任何判据口径。

**背景**：F03 的根运动把「动画根轨道」当作位移真源，与 M1 的「实体是位置权威」冲突，并直接导致真窗口画面异常——实体 `set_pos` 不驱动蒙皮网格，角色黑块恒定停在旧位置、循环回绕时整块瞬移。判据层暴露为 `undeclared_ik_leaves_pose_bit_identical` 失败（期望根位置 `(0,0,0)`，实际 `(10.00002,0,0)`）。

**实现落点**

| 文件 | 动作 |
|---|---|
| `r3e-core/src/scene/anim.rs` | 删除 `resolve_anim_root_nodes()` 中 `roots.len() == binds.len()` 的「扁平摆放即非骨架」跳过分支：单绑定、多根互不为父子一律按根处理并置零 |
| `r3e-core/src/anim_root_motion.rs` / `scene/skin.rs` / `skin.rs` | 根平移在采样阶段无条件置零（`root_trs.translation = Vec3::ZERO`），不留「Flying 保留根位移」的分支 |
| `r3e-render/src/renderer/instancing.rs` | 蒙皮绘制改走 `skin.model_world(entity_now, node.world)`；包围盒、morph cull inflate、`InstanceRaw.model`、半透明排序 depth 全部吃同一 `model_matrix` |
| `r3e-runtime/src/anim_root_motion.rs`（整文件删除）、`tests/anim_root_motion_drv.rs`（整文件删除） | 旧「提取→驱动实体」路径退役，改由实体变换反向守卫 |
| `crates/r3e-core/tests/anim_entity_drive.rs`、`crates/r3e-runtime/tests/entity_drive_skinning.rs` | 新增：矩阵级 + 脚本入口级双向钉死「实体为位置权威」 |
| `crates/r3e-script/tests/{anim_layers,blend_space,clip_playback,layer_sync,layer_sync_group}_api.rs` | 5 个夹具把 `arm/leg` 由无父节点改为「静止 root + 子骨骼 + `root_nodes`」，与新根语义一致（不改断言口径） |

**判据如实性**：`undeclared_ik_leaves_pose_bit_identical` 的断言**未改、未跳过、未 `#[ignore]`**，失败是由实现修正消除的（`cargo test -p r3e-core --test anim_ik undeclared_ik_leaves_pose_bit_identical` → `1 passed; 0 failed`）。

**门禁读数（`cargo xtask verify` 全绿）**

| 计数 | F06 后 | F07 后 | 说明 |
|---|---|---|---|
| `tests`（台账） | 2557 | **2562** | core 744→**749**、runtime 79 持平（新增 +12、删除 −11 后净 +5，见 `tests_baseline.json` `_comment`） |
| `verify` 内实测通过数 | — | **2567 passed / 0 failed** | 191 个测试二进制累计（含 bin 目标），台账按 crate 归集，口径不同 |
| `commands` / `rpc` / `script_only` / `domains` | 425 / 87 / 338 / 18 | 425 / 87 / 338 / 18 | 未加命令面 |
| `invariants` | 46 | 46 | 三源一致 |
| 写点台账 | 253 | **256** | runtime +1（新夹具借 `doc.write` 调 `Scene::update_world_transforms`） |
| `size_debt` / `dep_debt` | 20 / 0 | 20 / 0 | 未上涨 / 违规 0 |
| 回放金标 | `385482eb033d2964` | `385482eb033d2964` | 未漂移 |

**真窗口验收（组 A，`--capture` 960×600，暗像素口径 `max(R,G,B) < 60`）**

| 段 | 实体 x / ground_y | 修复前 bbox（质心 cx） | 修复后 bbox（质心 cx） |
|---|---|---|---|
| f=25 | −5.6 / 0.0 | (201,277,237,323) cx=217.06 | (222,266,256,320) cx=236.89 |
| f=60 | −2.0 / 0.5 | (201,277,237,323) cx=216.96 | (383,243,419,296) cx=400.83 |
| f=100 | +2.0 / 1.665770 | (201,277,237,322) cx=217.44 | (566,188,605,248) cx=586.07 |
| f=125 | +5.0 / 1.032895 | (201,277,237,323) cx=217.14 | (702,218,743,277) cx=723.78 |

- **横移**：修复后 bbox 左/右边界右移 480 / 487 px、质心右移 **486.89 px**（判据 300+ px 满足）；修复前四段质心差 < 0.5 px（画面与实体脱钩）。
- **不埋地形**：修复后质心 `cy` 随 `ground_y` 抬升而上移（292.06 → 268.72 → 216.20 → 245.43，f=100 最高拱起对应 `ground_y=1.66577`），高度与地形相关；修复前 `cy` 恒在 301.81–302.35，与 `ground_y` 无关，即角色被地面切割穿模。
- **循环回绕**：播放态（不冻结）跨回绕帧 f=962/970/978/986，修复前质心 `210.00→209.58→237.20→236.85`（跨回绕 Δcx **+27.62 px**，bbox 从 (190,281,233,325) 跳到 (218,267,258,319)）；修复后 `492.88→492.97→493.00→493.17`（Δcx **+0.17 px**，bbox 恒定 474/475,220,510/511,282），黑块瞬移消失。
- 证据图：`output\pairA_before_x_*.png` / `output\pairA_after_x_*.png` / `output\pairB~E_*.png`，拼图 `output\M1M2_组A及回绕_前后对照.png`。

**偏差留痕**：F03（§6.1）的 runtime 侧 `RootMotionDriver` 与 5 条互斥/累积判据随本卡整体删除；这些判据的前提（动画根位移驱动实体）已被 M1 方案否决，故以反向守卫（`anim_entity_drive.rs` + `entity_drive_skinning.rs`）替代，删除量与新增量同 crate 内配平后 core +5、runtime 持平。

---

## 17. 当前进度（速览）

| 项 | 状态 |
|---|---|
| 文档 | ✅ **已入库**：`docs/m2/M2_F_PLAN.md`（2026-11-28；v1 取证稿 + 入库订正三处） |
| 拍板 | ✅ **已拍板（2026-11-28）**：`FP1`–`FP8` **八项全采方案推荐值** → `M2_DECISIONS.md` `D21` |
| 基线对齐 | ✅ `B1` 已闭合（`92734ca`）：`tests_baseline.total` = 实测 **2495** |
| F01–F06 | ✅ **6 / 6 卡**：F01 ✅（`513c981`，事件轨道数据）、F02 ✅（`d0f85fb`，固定帧触发 + 只读快照）、F03 ✅（`1867476`，根运动提取与不滑步驱动）、F04 ✅（两骨 IK 脚部贴地）、F05 ✅（动画事件与 IK 命令面及不变量）、F06 ✅（`bc24f2d`，地形行走可玩性回归：`assets/labs/anim_terrain/` + core 三条判据 + runtime 音频计数） |
| F07 追加卡 | ✅ **收口（2026-12-02）**：根位移与实体变换解耦落地，见 §16；旧动画根位移驱动路径退役，改为「实体是位置权威」+ 反向守卫测试 |
| 当前基线 | tests 实测 **2562**（F01 +12 后 2507，F02 +12 后 2519，F03 +14 后 2533，F04 +14 后 2547，F05 +6 后 2553，F06 +4 后 2557，F07 净 +5 后 2562）、commands **425**、rpc **87**、script_only **338**、domains **18**、invariants **46**、写点台账 **256**、`size_debt` **20**、`dep_debt` **0**、回放金标 `385482eb033d2964` |
| 目标基线（F 后） | tests **2562**、commands **425**、rpc **87**、script_only **338**、domains **18**、invariants **46**、`size_debt` 20、`dep_debt` 0 |
| 关键路径 | 约 **10.5 人日**（含 0.5 天基线对齐与 `FP` 拍板缓冲），严格串行 |
| 后续改动必读 | 本稿 §2.3（可复用件与行号）/ §3.1（每帧顺序）/ §11（FP1–FP8 与 B1–B7）/ §12（配平）/ §14（R1–R10） |

---

*§1–§15 为立项取证稿（未修改任何代码、未改仓库、未提交）；拍板 `FP1`–`FP8` 后按 §13 逐卡落地，每卡的规划稿与代码同批本地提交、不 push。*
*（内容由AI生成，仅供参考）*
*（内容由AI生成，仅供参考）*
