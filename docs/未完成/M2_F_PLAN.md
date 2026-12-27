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

# M2 F 阶段方案：IK + 根运动 + 动画事件（F01–F06）与解耦 / 地形飞行适配（F07+，§18 并入 v2.0）

> 本稿为**立项取证 + 逐卡方案**，不含实现代码（2026-11-28 已随方案入库提交，仅为文档）。全部行号与计数均于 **2026-11-28** 在 `D:\rust3d-engine` 实测取得（工作树干净，`HEAD = 3998256`）；取证之后仓库另落 3 个提交，**仅动 `.gitignore` / `docs/ASSETS.md` / `xtask/tests_baseline.json`**（三提交合计未触及 `crates/`），故本文全部文件行号与计数**仍然有效**。
> 结构对齐 `docs/m2/M2_A~E_PLAN.md`：`0` 一句话 → `1` 交付映射 → `2` 开工实测真值 → `3` 总体设计 → `4–9` 逐卡（F01–F06） → `10` 判据写法 → `11` 必拍板决策项 → `12` 门禁配平 → `13` 执行顺序 → `14` 风险与回滚 → `15` 明确不做 → `16` F07 收口记录 → `17` 当前进度 → `18` 根位移与实体变换解耦及地形 / 飞行适配方案 v2.0（2026-12-02 并入，原 `根位移与实体变换解耦及地形飞行适配方案.md` 全文归档于此）。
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

> **口径说明（2026-12-02）**：F07 追加卡与方案 v2.0 的里程碑 M1–M6 **不在本表（F01–F06 卡表）范围内**，以本稿后续章节为准——F07 收口记录见 §16，根位移解耦与地形 / 飞行适配方案全文见 §18。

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

> **已被取代（2026-12-02）**：本项及其 b1 档已在方案 v2.0 中被整体放弃——根位移曲线在采样阶段**恒置零**，位置权威收敛为**实体**，不再有「runtime 直写节点平移」的累积器路线；F03 的 `RootMotionDriver` 按 §16 退役。现行口径见 **§18**（决策记录 §18.1、决策依据 §18.10）。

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

> 本节为 F01–F06 收口后的追加卡（方案见本稿 §18；原文归档于 `docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md`），只记录落地与实测，不改前文任何判据口径。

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
| 文档 | ✅ **已入库**：`docs/未完成/M2_F_PLAN.md`（2026-11-28；v1 取证稿 + 入库订正三处） |
| 拍板 | ✅ **已拍板（2026-11-28）**：`FP1`–`FP8` **八项全采方案推荐值** → `M2_DECISIONS.md` `D21` |
| 基线对齐 | ✅ `B1` 已闭合（`92734ca`）：`tests_baseline.total` = 实测 **2495** |
| F01–F06 | ✅ **6 / 6 卡**：F01 ✅（`513c981`，事件轨道数据）、F02 ✅（`d0f85fb`，固定帧触发 + 只读快照）、F03 ✅（`1867476`，根运动提取与不滑步驱动）、F04 ✅（两骨 IK 脚部贴地）、F05 ✅（动画事件与 IK 命令面及不变量）、F06 ✅（`bc24f2d`，地形行走可玩性回归：`assets/labs/anim_terrain/` + core 三条判据 + runtime 音频计数） |
| F07 追加卡 | ✅ **收口（2026-12-02）**：根位移与实体变换解耦落地，见 §16；旧动画根位移驱动路径退役，改为「实体是位置权威」+ 反向守卫测试 |
| F08–F15 补齐卡 | ✅ **8 / 8 全部收口（2026-12-25）**：F08 `7dfdeba`、F09 `fcfae40`、F10 已在前序收口；本轮按依赖顺序补齐 **F12（埋深阈值解耦 `max_penetration`）/ F14（切向滑动 + `TooSteep` 置 `blocked`）→ F11（地形与静态碰撞体支撑取最高）→ F13（点-三角面 / 点-盒几何穿透 + 蒙皮极值顶点）→ F15（`IK_FOOT_ERROR_LIMIT` 判定 + `AnimQualityHud` 三类峰值与断言）**，并用 `assets/anim` 的 GreatSword 真资产做回归（`assets/labs/anim_greatsword/`，详见 §19 F11–F15 收口记录）。 |
| F16–F20 四足适配卡 | ✅ **已拍板（2026-12-02）**：`D1=B`（F17 直接 3 骨四站点）/ `D2=B`（F19 `events_by_clip` + `set_anim_events`）/ `D3=N 段胶囊`（F18 默认 3 段 `radius≈0.24`）/ `D4=A`（F16 立刻插做）/ `D5=A`（只入声明、资产不入仓、双轨取证），见 §20 与 §20.7；门禁目标 tests **2617**、invariants **60**、commands/rpc **426/88**、`size_debt` **22** |
| 当前基线 | tests 实测 **3727**（F11–F15 收口：character +6 / core +6 / doc +2 / physics +2 / runtime +3 / launcher +1，已回写 `xtask/tests_baseline.json`；+3/+1 来自综合样例收尾的 F13 辅助骨过滤单测与启动器伴生脚本单测）、commands **456**、rpc **106**、script_only **350**、domains **19**、invariants **48**（F11–F15 均为运行时/阈值契约，未新增场景校验码，见 §19 收口记录）、写点台账 **291**（本轮新增文件均无 `.write(`）、`size_debt` **23**、`dep_debt` **0**、回放金标 `385482eb033d2964`（本轮未重跑，待正式收口核） |
| 目标基线（F 后） | ⚠️ **原计划行（2026-11-28 估算，仅作历史留痕）**：tests 2562、commands 425、rpc 87、script_only 338、domains 18、invariants 46、`size_debt` 20、`dep_debt` 0 —— 实测已全数超出（2623 / 429 / 90 / 339 / 18 / 47 / 20 / 0），门禁只增不减，故不再据此配平；后续按各卡实测回填上一行 |
| 关键路径 | 约 **10.5 人日**（含 0.5 天基线对齐与 `FP` 拍板缓冲），严格串行 |
| 方案 v2.0 里程碑 | **M1 ✅ 完成 · M2 ✅ 完成 · M3 ✅ 完成（2026-12-03：`stepOffset` / `skin width` / 外力叠加三项收口）· M6 ✅ 完成（2026-12-03：周期 AABB 偏差断言 + 峰值 HUD）· M4 ✅ 收口（2026-12-03：悬停带 / 起降过渡 / 动画通知切模式 / 开放命令面；**边界**：速度对齐 / banking / 俯仰的姿态层与真飞行角色 0.15 m 实测未做，见 §18.11）· M5 ❌ 未做**（M1/M2 见 §16 实测，M3 见 §18.5.3 落地实况，M6 见 §18.7 落地实况，M4 见 §18.6 落地实况，条目级核查见 §18.11） |
| 后续改动必读 | 本稿 §2.3（可复用件与行号）/ §3.1（每帧顺序）/ §11（FP1–FP8 与 B1–B7）/ §12（配平）/ §14（R1–R10） |

---

## 18. 根位移与实体变换解耦及地形 / 飞行适配方案（v2.0）

> 适用对象：r3e 演示台蒙皮动画管线（`crates/r3e-core`、`crates/r3e-render`）
> 参照体系：UE5 CharacterMovementComponent / AnimationWarping、Unity CharacterController / Motion Warping
> 版本：**v2.0（单一路线：实体驱动）**
> 变更摘要：**放弃根运动驱动（F03 路线）**，全链路唯一位置权威收敛为实体；根平移在采样阶段恒置零；`movement_mode` 保留但降级为"垂直方向治理策略"，不再拥有"保留根位移"分支。
>
> 来源：本节由 `docs/已完成/根位移与实体变换解耦及地形飞行适配方案.md` 全文并入（2026-12-02），原 §0–§9 与附录 A–D 依次重排为 §18.1–§18.15，条目、代码块与表格逐条保留，未作删减或概括。

---

### 18.1 决策记录（本次定稿）

| 项 | 决定 |
|---|---|
| 位置权威 | **实体（单一）**。脚本 / 位移执行层是唯一写入口 |
| 根位移曲线 | 采样时**恒置零**，不区分模式、不留开关 |
| 根运动驱动（F03） | **放弃**，不实现、不保留运行时开关 |
| 双模式共存 | **不做**（前一版讨论的可切换方案不落地） |
| `movement_mode` | 保留，语义收窄为 `Walking / Falling / Flying` 三种**垂直治理策略** |
| `anim_root_motion` | **保持关闭**；`m2f_demo_norm.json` 的 `root_motion` 不启用 |

**放弃根运动驱动的理由**（详见 §18.10）：验收可核验性、动画位移量与目标位移量不匹配、地形与外力的冲突、断言复杂度、演示台定位。

> **与 §11 FP4 的关系**：本决策整体取代 §11 FP4「根运动来源与归属」的 b1 档（runtime 直写节点局部平移 + 累积器）。FP4 及其实现（F03 `RootMotionDriver`）已按本决策退役，落地留痕见 §16。

---

### 18.2 背景与问题

当前引擎中蒙皮网格的世界变换与实体变换存在**混合驱动**：实体位置由脚本 `set_pos` 驱动，而动画根位移曲线同时在蒙皮管线中生效，两条位置来源各走各的——这正是 bug 的形态，而不是"动画没对上"的表象。

实测表现：

| 观测项 | 现象 |
|---|---|
| 组 A 实体 x 从 −5.6 → +5.0 | 黑块 bbox **恒定在 511..624 px**，画面纹丝不动 |
| 实体世界坐标 vs 蒙皮网格 AABB 中心 | 水平偏差可达 **10.6 m** 量级，且随帧累积 |

根因拆解：

1. **组装层用了"仅骨骼根世界矩阵"**，丢掉了实体变换，网格被钉在动画自带的根轨迹上。
2. **动画根位移未被处置**，既没清零、也没积分进实体，于是"动画走动画的、实体走实体的"。
3. **缺一致性断言**，导致"数据都对、画面对不上"的缺陷只能靠肉眼比对截图。

---

### 18.3 设计原则

1. **单一位置来源**：任一实体在同一帧内只允许一条位置来源。本方案选定为**实体**，根位移不参与位置计算。
2. **不做可选项**：两条路线并存会带来双份测试、双份资源、双份阈值，且混合态的复发风险随开关数量线性上升；因此**只保留一条路线**，把复杂度挡在结构之外。
3. **垂直方向按模式治理**：`movement_mode` 只决定"重力还是悬停约束"，不决定"根位移要不要采纳"。
4. **地形 / 物理是最终真相**：位置只由位移执行层结合碰撞与地形射线写出。
5. **校正分层**：位移层（实体位置）与姿态层（蒙皮姿态）职责分离，校正逻辑集中在姿态层，不侵入核心位移管线。

一句话：**水平归位移执行层、垂直归重力 / 悬停约束、姿态归 IK 与 Warping。**

---

### 18.4 总体架构

```
动画采样（姿态曲线；根平移恒置零）
        │
        ▼
┌────────────────────────────────────┐
│ 垂直治理策略 (movement_mode)         │
│  Walking / Falling：重力 + 地面射线   │
│  Flying：悬停高度弹簧 + 上下界 clamp  │
└────────────────────────────────────┘
        │
        ▼
┌────────────────────────────────────┐
│ 位移执行层（唯一位置写入口）           │
│  脚本意图(delta) + 碰撞约束 + 地形贴合 │
│  外力叠加（击退/风/传送/载具）         │
└────────────────────────────────────┘
        │ 实体世界变换
        ▼
┌────────────────────────────────────┐
│ 蒙皮组装层                           │
│  model = 实体世界矩阵 × 骨骼根世界矩阵 │
│  姿态修正（坡度贴合 / banking）        │
└────────────────────────────────────┘
        │
        ▼
渲染提交 + 一致性断言（AABB vs 实体）
```

与 v1.0 的差别只有一处，但很关键：**架构图里不再有"Flying 保留完整根位移"这一支**。`movement_mode` 从"位置裁决者"降级为"垂直治理参数"。

---

### 18.5 实施步骤

#### 18.5.1 第一步：修复混合态 bug（最小侵入，先跑通）

> **落地实况（2026-12-02 已落地）**：本节的最小侵入修复已在 F07 收口卡完成并实测——组装层改为 `skin.model_world(entity_now, node.world)`、根平移在采样阶段无条件置零、`r3e-runtime` 侧旧驱动路径整文件删除。实现落点明细、门禁读数与真窗口组 A 前后对照见本稿 **§16**，此处不再重复。与本节原文的两处差异（清零落点、夹具调整）见 §18.11。

**改动点**

- `crates/r3e-render/src/renderer/instancing.rs`：实例变换组装由"仅骨骼根世界矩阵"改为

  ```
  model = entity.world_matrix × skeleton_root.world_matrix
  ```

- `crates/r3e-core/src/scene/skin.rs`、`crates/r3e-core/src/skin.rs`：关节矩阵计算时，把动画根位移曲线在采样阶段置零，避免双重位移。

  ```rust
  // 示意：根平移无条件清零，只保留旋转与缩放
  let mut root_trs = sample_root(skeleton, clip, time);
  root_trs.translation = Vec3::ZERO;
  ```

  > v2.0 起这里**没有条件分支**。任何 `if mode == Flying { 保留根位移 }` 的写法都要删掉——这正是留给混合态的入口。

**风险**：原本依赖动画位移的走位演示会变成原地踏步，位移必须由脚本侧承担。

**验收**：组 A 复跑，实体 x 从 −5.6 到 +5.0 时黑块 bbox 整体平移（预期约 300+ px），不再恒定于 511..624。

#### 18.5.2 第二步：清理根运动残骸

放弃 F03 不是"不开启"，而是**把相关代码路径删干净**，否则半年后有人顺手打开就复发。

| 清理项 | 说明 |
|---|---|
| `anim_root_motion` 开关 | 保持关闭，并在读取处加 `warn!` / 弃用标注；或直接删除字段 |
| `m2f_demo_norm.json` 的 `root_motion` 块 | 保留数据但不解析；或显式写 `"enabled": false` 并注释"不支持" |
| 根位移积分逻辑 | 若已存在，整段删除，不留 `#[cfg]` 死代码 |
| `set_pos` 之外的位置写入路径 | 只保留位移执行层一个入口 |
| 断言守卫 | 采样后立即断言根平移为零：`debug_assert!(root_trs.translation.length() < 1e-6)` |

#### 18.5.3 第三步：位移执行层（地面单位）

位置写入收敛到单一入口，职责如下：

- **碰撞约束**：胶囊 / 体扫描，防穿墙、穿地。
- **地面检测**：向下射线或球扫取地面高度与法线；水平位移投影贴合坡面。
- **参数兜底**：
  - `slopeLimit`：可站立的坡度上限（度）。
  - `stepOffset`：台阶偏移，建议 **0.35 ~ 0.45 m**（过小会把位移切成毫米级小段、反复撞停，表现为原地踏步）。
  - `skin width`：约为碰撞半径的 **10%**（过大抖动、过小卡住）。
- **重力积分**：`Falling` 状态下的落地判定与离地判定。
- **外力叠加**：击退、风、传送、载具速度，统一在此层按 delta 相加。

**验收**：上坡 / 下坡不穿模、不被弹飞；坡面移动速度与平面一致（位移已投影到地面平面）。

> **落地实况（2026-12-03 已落地，M3 收口）**：本节五项职责全部有代码与判据，落点与口径如下。
>
> | 职责 | 落点 | 判据 |
> |---|---|---|
> | 碰撞约束（胶囊扫掠、防穿墙穿地） | `crates/r3e-physics/src/port/character.rs`（`move_horizontal` / `settle_vertical`） | `r3e-character` 的 `step_spec` / `route_spec` / `solver_spec` |
> | 地面检测（向下采样取高度与法线、水平位移贴坡） | 同上 + `r3e-physics/src/port_terrain.rs` | `ramp_accuracy` / `ramp_sampler` / `r3e-runtime` 的 `terrain_roam` |
> | `slopeLimit` | `CharacterConfig.max_slope_deg`（由 `CharacterSpec.slope_limit_deg` 注入，默认 45°） | `solver_spec` 的坡度裁决组 |
> | `stepOffset` | `CharacterConfig.step_height`（由 `CharacterSpec.step_height` 注入，默认 **0.35 m**，落在本节建议区间下沿） | `step_spec` 的台阶抬升组 |
> | `skin width` | `CharacterConfig.skin_width` + `with_skin_ratio()`；**默认 0**，宿主按 `SKIN_RATIO = 0.1`（半径 10%）在 `config_of()` 打开 | `external_force` 的 `skin_*` 三条 + `host_adapter::host_config_enables_skin_width` |
> | 重力积分（落地 / 离地判定） | `crates/r3e-character/src/step.rs` 第 ①③ 步 | `solver_spec` 起跳与落地组 |
> | 外力叠加（击退 / 风 / 载具 / 传送补正） | `MoveIntent.external` → 水平与竖直合成后走同一条扫掠；宿主入口 `CharacterRuntime::push_external` | `external_force` 十条 + `host_adapter::external_is_accumulated_consumed_once_and_dropped` |
>
> **三处实现决策（落地时才暴露、原文没写清的）**：
>
> 1. **皮肤宽度不给默认值**。`CharacterConfig::default().skin_width = 0`，只有 `r3e-character` 真宿主按 10% 打开。理由：`default()` 是几十条几何判据的公共基线，改默认会让贴墙距离、起点重合判定整体漂移 0.03 m；运行态需要这份余量，判据不需要。查询胶囊的横向收缩由圆柱段半高等量加长补偿，**总高与脚底口径不变**（`query_radius()` / `query_half_height()`），否则 Foot IK 的贴地量会跟着漂。
> 2. **外力是「位移」不是「速度」**。`MoveIntent.external` 语义为世界空间**本帧位移**（米），由上层按 `速度 × dt` 折好再交；竖直分量在 `step.rs` 里折成等效速度参与 `settle_vertical`，但**不写回** `state.velocity_y`——否则一次击退会变成永久上升速度。
> 3. **外力必须有硬上限**。新增 `EXTERNAL_MAX_STEP = 8.0 m`：超长位移截断（而不是整张地图交给一次扫掠），非有限值整体丢弃（`NaN` 一旦进扫掠会把整帧位置污染成穿地）。宿主侧 `push_external` 用「累积 + 每帧取走一次」，解绑时连同未消费外力一起丢弃，避免同名重生继承上一轮击退。
>
> **读数（2026-12-03）**：`cargo test -p r3e-character` 全绿（含新增 `external_force` 10 条 + `host_adapter` 2 条），`cargo test -p r3e-runtime` **81 passed / 0 failed**（宿主启用 10% 皮肤宽度后既有地形漫游判据未漂移）。

#### 18.5.4 第四步：姿态层（地面单位）

- 根节点对齐地面法线：沿 Y 轴向下射线取 `hit.normal`，把角色朝向对齐法线。
- **Foot IK**：每帧采样脚下真实几何，解析两骨解算（髋 + 膝）把脚落到地面。与位移层互补——位移负责把人挪过地形，Foot IK 负责把脚钉在地形上。
- **脚底口径（2026-12-04 落定）**：「脚」的唯一锚点是**脚底**，不是脚踝。IK 目标高度写作 `地表 + 脚掌厚度 + ground_offset`，厚度在**资产绑定期**按蒙皮顶点实测（`TwinSword` 实测 0.135 m，见 §19 F09 落地记录），量不到才退回骨骼末端启发式，最后退回常量 `DEFAULT_IK_GROUND_OFFSET`。厚度必须是**资产空间量**：`mesh.positions` 烘焙在资产空间，关节高度要用 `mesh_world.inverse() * joint_world` 折算后再相减，否则实例摆放高度会被算进厚度（实测会虚增到 0.310 m）。
- **判据口径（2026-12-04 订正）**：验收不得用 `anim_ik_stats.last_error` —— 它是「踝目标可达性残差」，目标算对它恒近零（3e-8 m 量级），与脚底是否入地无因果。脚底贴地的唯一判据是 `r3e_runtime::probe::log_foot_sole_probe`：把蒙皮顶点按关节矩阵变到世界，取该脚子树内权重 ≥ 0.5 的最低顶点，与其脚下地表比较，埋入 > 5 mm（`FOOT_SOLE_TOLERANCE`）即违约。
- **Motion Warping**：一套动画适配不同坡度 / 目标距离，不为地形单独出资源（UE 侧 `URootMotionModifier_Warp`，Unity 侧 General Warp / Scale Warp）。

> 角色实际位移被地形改变后，**镜头跟随与命中盒必须使用校正后的位置**，否则会出现"坡上砍到人、判定落在平面预测位置"的错位。

#### 18.5.5 第五步：表现型位移（放弃根运动后的补偿方案）

这是本决策唯一真正的代价：攻击前冲、处决位移、翻滚这些"动画自带动感"的位移，不能再靠根位移白拿。三种可选补偿，按推荐度排序：

**① 位移曲线即配置（推荐）**
把动画师调的根位移曲线**导出成 clip 元数据**，由位移执行层按时间采样成 delta 施加给实体。格式、采样与校验规则见 **§18.14 附录 C**。

- 优点：保留了动画师的手感（加速度、收招回拉），但位置权威仍归实体，且可在执行层裁剪（撞墙、被取消、距离不足）。
- 这不构成"根运动驱动"：**曲线是建议值，实体的实际位移以执行层为准**，两者冲突时以物理为准；且 `anim_root_motion` 始终关闭，曲线是**离线导出的静态数据**，运行时不读动画的根轨迹。

**② 距离匹配（Motion Warping 思路）**
只在关键帧指定"目标点"，运行时把整段位移曲线按实际距离缩放。适合"必须走到靶心"的处决、攀爬、上台阶。

**③ 纯代码缓动**
最简单：`ease_out` 曲线 + 时长 + 距离，三参数合成前冲。适用于要求不高的通用小位移。

> 用 ①/② 时务必在 clip 元数据里标注 `displacement_source: "curve"`，让日志和 HUD 能显示"这一帧的位移来自动作曲线"，否则又回到"说不清位置是谁给的"。

---

### 18.6 飞行单位专项处理

飞行单位在 v2.0 中的定位变了：**它不再是"完整根位移 + 无重力"的特例，而是"垂直不受地形约束、由悬停约束治理"的实体**。根位移（扑翼起伏、俯冲）只提供姿态，不产生位移。

**1. 悬停高度软约束**

- 垂直方向没有地形兜底，**不每帧硬写 y**，而是做高度保持：目标高度 ± 容差内用弹簧 / 阻尼贴合。
- 上下界 clamp：最小离地高度（贴地掠飞）与最大高度由地形 / 高度场采样给出。
- 扑翼的高度起伏由**姿态层**表达（骨骼上下浮动），不写成实体 y 的振荡——否则断言（AABB vs 实体）会天天报错，且摄像机跟着抖。

**2. 模式切换要有显式过渡**

- 起飞 / 降落不能一帧翻转 `movement_mode`。做法是用**动画通知**在动作起始切 `Flying`、结束切回 `Walking`，由动画节奏驱动切换时机。
- 动画携带 `mode_override` 标记，播到通知帧才真正切模式，避免"人还在地上、模式已是 Flying"导致的瞬间垂直漂移。

**3. 姿态校正目标更换**

- 地面单位对齐**地面法线**；飞行单位换成**速度向量对齐 + 转弯侧倾（banking）**：机体朝向对齐水平速度，转弯按向心加速度给滚转角，俯冲 / 爬升给俯仰角，纯程序化。
- 插在 `skin.rs` 关节矩阵计算之后、`instancing.rs` 组装之前。

**4. 断言口径差异**

- 地面单位：实体坐标 vs 蒙皮 AABB 中心，阈值 **0.05 m**。
- 飞行单位：三维偏差放宽至 **0.15 m**，并额外断言"悬停高度在目标带内"。

**验收**：扑翼循环 N 圈后实体高度漂移 **< 0.01 m**（因为位移不再由动画产生，这一项会比 F03 路线严格得多）；起飞 / 降落过程无高度跳变；转弯侧倾、俯冲俯仰自然。

**落地实况（2026-12-03，M4 收口）**

拍板回执：`P1=B`（模式走**运行时配置注入**，不进场景 schema / `state_hash` / 不变量）、`P2=A+C`（动画通知帧与脚本命令**双轨**切模式，配套起降过渡包络）、`P3=开放命令面`（悬停参数不冻结，改成可读可写的命令）。

四小项对照：

| 小项 | 状态 | 落点 | 口径 |
|---|---|---|---|
| 1 悬停高度软约束 | ✅ 完成 | `crates/r3e-character/src/config.rs`（`HoverConfig`：`target_height` / `tolerance` / `min_height` / `max_height` / `stiff` / `max_rate`）、`crates/r3e-character/src/step.rs::hover_vertical` | 目标高度 = 脚下地表采样 + `target_height`，**每帧重算**（换地形自动跟高，不写世界 y）；纯 P 控制（`stiff = 8`，约 0.125 s 时间常数），无积分项 ⇒ 稳态无误差、无累积漂移；上下界 clamp 只作用于**稳态**——过渡期目标按 `target_height × blend` 插值，否则 `min_height` 会把降落卡在半空 |
| 2 起降显式过渡 | ✅ 完成 | `MovementMode` + `CharacterConfig::mode_transition`（默认 `0.35 s`）+ `CharacterState::mode_blend`；`step.rs::step_mode_blend`（smoothstep） | 台阶能力按 `step_height × (1 − blend)` 收缩；地面吸附只在 `blend ≤ 0` **且下降**时启用；`blend > 0` 时竖直速度完全由悬停路径给出并写回 `velocity_y`——重力与悬停在过渡期**不叠加**，这是「单帧无跳变」的机制来源 |
| 3 姿态校正（速度对齐 / banking / 俯仰） | ❌ 未做 | 归 §19 F09 / F14 | 本轮只做竖直治理与模式切换，姿态层仍只有 Foot IK；飞行姿态不冒领 |
| 4 断言口径差异 | ✅ 部分完成 | `LocomotionKind::Flying` 0.15 m 档（M6 已有，切档不清零）+ `flight_spec.rs::flying_actor_holds_hover_band` | 「飞行偏差放宽到 0.15 m」的阈值档本身早已在 `skin_align.rs`；把它接到**真飞行角色**上仍受下文边界 2 限制 |

**P2 双轨（A 动画通知 / C 脚本命令）**

| 轨道 | 落点 | 约定 |
|---|---|---|
| A 动画通知帧 | `crates/r3e-core/src/anim_event.rs`（`AnimEventDecl.mode` / `FiredEvent.mode`，`Option`，省略 = 不切）、`crates/r3e-editor-host/src/host.rs::apply_event_modes` | 只在「动画实例名 == 角色控制器名」时切；切失败按「实例 + 模式」去重 warn **一次**，不逐帧刷屏；在 `EditorService::poll_one` **开头**消费，因此没有 RPC 请求的纯播放帧也会切模式（否则离线播放永远不飞） |
| C 命令 | `character_mode` / `character_hover` / `character_flight`（`Domain::Physics`，三条**都带 rpc**） | `character.mode` 收文本，由 `MovementMode::parse` 统一词表（大小写不敏感，`fly` / `flying` / `hover` / `air` 同档）；拼错回 `INVALID_PARAMS`，不兜底成 `walking` |

两条轨最终都写同一个 `CharacterConfig.movement_mode`，解算层只认这一个真值，因此**不会互相打架**：谁后写谁生效。

**P3 开放命令面**

`character_hover` 全量覆盖七个参数（6 个悬停量 + `transition` 过渡时长）并回生效值；`character_flight` 回 `mode` / `blend` / `hoverTargetY` / `hoverError` / 全量 `hover`。非法组合（容差非正、上下界倒挂、目标越窗）由 `HoverConfig::validate` **整次拒绝**，不留半生效状态。

**能力面读数**：`commands 425 → 428`、`rpc 87 → 90`（+`character.mode` / `character.hover` / `character.flight`）、`script_only 338`（不变，三条都跨进程）、`domains 18`、`invariants 46`（不变——`P1=B` 不进 schema、不进 `state_hash`，所以没有新不变量）。切模式前后 `state_hash` **必须一致**，是本卡的核心承诺。

**判据（`crates/r3e-character/tests/flight_spec.rs`，8 条全绿）**

| 判据 | 抓什么 |
|---|---|
| `flying_actor_holds_hover_band` | 稳定后脚底离地落在 `target ± tolerance` 内 |
| `flapping_loop_does_not_drift` | 扑翼第 **10 圈 vs 第 40 圈**稳态高度差 `< 0.01 m`（取两段稳态，不拿单帧比——单帧比会把起飞爬升误判成漂移） |
| `takeoff_has_no_height_jump` | 起飞过渡期单帧竖直位移 ≤ `max_rate × dt` 给出的物理上限 |
| `landing_has_no_height_jump` | 降落同样单帧受限，且终态 `grounded = true`、脚底回到地面 |
| `walking_is_unaffected_by_flight_fields` | `Walking` 下位移与 M4 之前逐帧一致（零回归） |
| `blend_returns_to_zero_after_landing` | 落地后包络回 `0`，不留残余混合 |
| `invalid_hover_window_is_rejected` | 窗口倒挂 / 目标越界被 `validate` 拒绝 |
| `movement_mode_parses_and_round_trips` | 词表解析与 `as_str` 回写一致 |

测试用**解析世界**而非真后端：这里验的是竖直控制律，解析地面能算到 1e-6，`< 0.01 m` 的紧判据不会因接触容差变成「有时绿有时红」。

**口径边界（不夸大）**

1. **姿态层没做**：速度对齐、banking、俯冲俯仰仍归 §19 F09 / F14，本轮没有一行姿态代码。
2. **飞行 0.15 m 阈值档还没接到真角色上**：`r3e-runtime` 的 `align_probe` 固定 `LocomotionKind::Ground`，因为运行时没有角色装配（角色宿主在 `r3e-editor-host`）。要有「飞行角色的 AABB 偏差实测」，得先让运行时能装角色，属后续卡。
3. **判据跑在合成配置上**：真飞鸟资产未入仓（沿用 §20 `D5=A`），悬停 / 漂移判据用的是 `CharacterConfig` + 解析世界，不是真骨骼动画的扑翼曲线。
4. **`r3e-protocol/src/api.rs` 已到 799 / 800 行**：本轮把 M4 三条的契约文档搬进 `crates/r3e-protocol/src/character.rs` 模块文档，才压回阈值内。下一条角色 RPC 进来前必须先拆子 trait（`CharacterApi`，仿 `api/{anim,nav,prefab}.rs` 的既有做法），否则 `xtask lint-size` 会直接拦。

---

### 18.7 防回归：一致性断言

- 每帧（或每 30 帧）比较"实体世界坐标"与"蒙皮网格 AABB 中心世界坐标"，偏差超阈值打 `[WARN]`、累计计数，峰值打到 HUD。
- 阈值：地面 **0.05 m**；飞行 **0.15 m** + 悬停带断言。
- **单一路线让阈值变得简单**：不需要为不同 source 分档，也不需要容忍混合过渡期的瞬时偏差——这正是放弃双模式带来的直接收益。
- **验收**：修复前计数持续增长（实测 10.6 m 量级）；修复后恒为 0，峰值低于阈值。
- 辅助调试基建：把每个动作的位移曲线数据导出（总位移、每 0.1 s 位移、最大速度、起止方向），供自动检查与动作质量评估，不依赖肉眼比对截图。

**落地实况（2026-12-03，M6 收口）**

上面三条判据已按单一路线落地，阈值取上文原值，不再分 source 档：

| 环节 | 落点 | 口径 |
|---|---|---|
| 判据本体 | `crates/r3e-core/src/skin_align.rs` | `ALIGN_GROUND_THRESHOLD = 0.05`、`ALIGN_FLYING_THRESHOLD = 0.15`、`ALIGN_SAMPLE_EVERY = 30`；`LocomotionKind::{Ground, Flying}` 只切阈值 |
| 基准量 | `AlignAnchor::from_skin` | 取**绑定姿态**那一帧的 `(网格 AABB 中心世界坐标 − 实体世界坐标)` 作 `bind_offset`，之后每帧比 `drift = (center_now − entity_now) − bind_offset`——比的是"变化量"，不要求蒙皮网格的 AABB 中心天生与实体原点重合 |
| AABB 中心 | `world_aabb_center(model, local)` | 8 角点过 `model` 后重算 AABB 再取中心；不用 `model * center` 近似（旋转下两者不等） |
| 接线 | `crates/r3e-runtime/src/probe.rs` + `EngineApp::sample_skin_align()` | 主循环在 `update_world_transforms` 之后逐帧调用，内部按 `ALIGN_SAMPLE_EVERY` 节拍采样（非采样帧计 `skipped`，不算通过） |
| 告警 | `probe::collect_and_observe` | 超阈值打 `[WARN]` 并逐条计 `violations`，记录峰值骨架名与帧号 |
| HUD | `ALIGN_HUD_EVERY = ALIGN_SAMPLE_EVERY * 10` | 每 300 帧在窗口标题追加对齐行（采样数 / 违约数 / 阈值 / 峰值 / 峰值帧），低频刷新避免每帧抖标题 |
| 跳过 | 无节点 / 无网格 / 无实体 / 空 AABB | 照实计 `skipped` 并保留原因，不把"没算成"混进"通过" |

**验收读数**：生产算式下实体平移 / 旋转任意帧漂移恒 `0`（`skin_align_runtime.rs::entity_driven_mesh_keeps_zero_drift`）；把 `model_world` 换成只认 `node.world` 的坏实现，实体走 3 m 网格不动时必产生 1 次违约、峰值约 3.0 m（`mesh_left_behind_trips_threshold_and_counts`）——即本文"修复前计数持续增长、修复后恒为 0"的判据已在测试内双向跑通。判据 13 条（core 10 + runtime 3）全部新增，零删减。

**口径边界（不夸大）**：本节的 AABB 中心偏差是**零阶位移失配指标**，只回答"实体的位移有没有带上蒙皮网格"，**不是穿模判据**——几何级穿透判据仍归 §19 F13。悬停带断言当时未随 M6 落地，已于 M4 由 `flight_spec.rs::flying_actor_holds_hover_band` 补齐（见 §18.6 落地实况）；`LocomotionKind::Flying` 的 0.15 m 阈值档仍只是**阈值档**，尚未接到真飞行角色上。

---

### 18.8 里程碑与验收汇总

| 阶段 | 内容 | 验收标准 |
|---|---|---|
| M1 | 实体 × 骨骼根组装 + 根平移恒置零 | bbox 随实体整体平移 300+ px |
| M2 | 根运动残骸清理 + 零平移守卫 | 代码中无根位移积分路径；`debug_assert` 全绿 |
| M3 | 地面位移执行层 | 上下坡不穿模、速度恒定、外力可叠加 |
| M4 | 飞行单位专项 | 悬停高度漂移 < 0.01 m，起降无跳变（**2026-12-03 ✅ 达成**，见 §18.6 落地实况） |
| M5 | 表现型位移（曲线即配置） | 导出器 + §18.14.5 校验全绿；前冲距离误差 < 0.05 m；撞墙可裁剪、可取消 |
| M6 | 断言基建 | 修复后计数恒为 0，峰值低于阈值（**2026-12-03 ✅ 达成**） |

**当前实际状态（2026-12-03）**：M1 ✅ 完成、M2 ✅ 完成、**M3 ✅ 完成（收口：`stepOffset` / `skin width` / 外力叠加三项补齐，见 §18.5.3 落地实况）**、**M6 ✅ 完成（2026-12-03 收口：周期 AABB 偏差断言 + 峰值 HUD，见 §18.7 落地实况）**、**M4 ✅ 完成（2026-12-03 收口：悬停带 / 起降过渡 / 动画通知切模式 / 开放命令面，见 §18.6 落地实况；姿态层与飞行 AABB 实测不在本轮）**、M5 ❌ 未做。条目级核查见 §18.11，进度速览同步登记在 §17。

**M6 收口的两条读数**：生产算式下漂移恒 `0`；坏实现（网格只认自己的 `node.world`）3 m 脱节必爆地面阈值并计 1 次违约、峰值约 3.0 m。判据 13 条全新增（core 10 + runtime 3），`cargo test --workspace` 2581 → 2594 passed / 0 failed。

**M3 收口的三条读数**：`cargo test -p r3e-character` 全绿（新增 12 条：`external_force` 10 + `host_adapter` 2）；`cargo test -p r3e-runtime` 81 passed / 0 failed；坡面既有判据（`ramp_accuracy` / `ramp_sampler`）在皮肤宽度 10% 下未漂移。

---

### 18.9 风险与备注

| 风险 | 说明 | 应对 |
|---|---|---|
| 表现型位移观感下降 | 根运动白拿的"动画手感"需手工补 | §18.5.5 的曲线即配置，优先于纯代码缓动 |
| 动画资源需"原地化" | 所有 clip 的根平移被清零，带位移的动作会原地踏步 | 逐条核对 clip 是否有有效水平位移；用曲线元数据接管 |
| 需求反转 | 未来若要做根运动演示，需重开 F03 | 决策点记在 §18.10；真要开时按"动作级白名单"局部实现，不做全局开关 |
| 飞行断言过宽 | 0.15 m 可能掩盖真实贴合缺陷 | 按动作类型细化阈值，叠加悬停带断言 |
| 斜坡脚滑 | 位移执行层若用固定速度，步幅对不上 | 用位移曲线（§18.5.5①）驱动 + Foot IK 兜底 |

---

### 18.10 为什么放弃根运动驱动（决策依据）

| 论据 | 说明 |
|---|---|
| 可核验性 | 演示台的核心诉求是"画面跟着数据走"、便于逐帧核对截图。根运动让位置变成动画副产物，直接破坏这一可核验性 |
| 位移量不匹配 | 组 A 需要 10.6 m 位移，动画未必带这么长的根位移；开了就得改播放速率或上 Warping，验收口径全部重写 |
| 与地形 / 外力冲突 | 斜坡投影、撞墙裁剪、击退叠加都要额外与动画打架；实体驱动下这些问题自动收敛到位移执行层 |
| 复杂度收益比差 | 双模式带来双份测试 / 资源 / 阈值，而演示台并没有"必须靠根运动才能表达"的动作 |
| 群体与过场不适用 | NPC 群走位、剧情走到标记点，根运动天然不合适 |

**保留的后门（不构成第二条路线）**：若将来确实需要，可按 §18.5.5① 的方式"只读根位移曲线、由执行层裁剪后施加"，位置权威仍归实体。这条路径**不改变架构**，也不需要重新引入 `anim_root_motion`。

---

### 18.11 落地进度核查小结（2026-12-02 初核，2026-12-03 M3 / M6 / M4 收口后订正）

> 核查口径：逐条比对本节与仓库实况。初核 `HEAD = 23c3c27` 时为 **36 个条目**、**完成 12 / 部分完成 4 / 未做 20**；2026-12-03 收口 M3 后为 **完成 13 / 部分完成 3 / 未做 20**；同日晚收口 M6 后为 **完成 14 / 部分完成 2 / 未做 20**；再收口 M4 后为 **完成 14 / 部分完成 3 / 未做 19**（18.6 由「未做」升为「部分完成」：悬停带与起降过渡已落，姿态层与飞行 AABB 实测仍未做）。本节只给条目级结论与要点，不复制完整核查报告。

**里程碑状态**

| 阶段 | 状态 | 依据 |
|---|---|---|
| M1 实体 × 骨骼根组装 + 根平移恒置零 | ✅ 完成 | §16 落地；组 A 质心右移 **486.89 px**（判据 300+ px） |
| M2 残骸清理 + 零平移守卫 | ✅ 完成 | runtime 侧驱动与夹具整文件删除；清零落在 `scene/anim.rs`，无模式分支 |
| M3 地面位移执行层 | ✅ **完成（2026-12-03）** | `stepOffset`（`CharacterSpec.step_height = 0.35` 已注入）、`skin width`（宿主按半径 10% 打开）、外力叠加（`MoveIntent.external` + `CharacterRuntime::push_external`）三项补齐；新增 12 条判据全绿，见 §18.5.3 落地实况 |
| M4 飞行单位专项 | ⏳ **部分完成（2026-12-03）** | 悬停软约束、起降过渡包络、动画通知切模式（P2=A）、脚本命令切模式（P2=C）、开放悬停命令面（P3）已落；姿态层（速度对齐 / banking / 俯仰）与真飞行角色的 0.15 m 实测未做，见 §18.6 落地实况与口径边界 |
| M5 表现型位移（曲线即配置） | ❌ 未做 | 无离线导出器、无 clip 位移元数据、无取消策略 |
| M6 断言基建（AABB vs 实体） | ✅ **完成（2026-12-03）** | `skin_align.rs` 判据本体 + `probe.rs` 接线：地面 0.05 m / 飞行 0.15 m 阈值、每 30 帧采样、超阈值 WARN 计数、每 300 帧 HUD 峰值，见 §18.7 落地实况 |

**条目级要点**

| 条目 | 状态 | 说明 |
|---|---|---|
| 18.1 决策记录 | ✅ 已定稿 | 六项决策已按 §16 落地（`anim_root_motion` 仍关闭） |
| 18.2 背景与问题三处根因 | ✅ 已闭合 | 组装层、根位移未处置、缺断言三项均已处置 |
| 18.5.1 最小侵入修复 | ✅ 完成 | 组装 `model = 实体 × 骨骼根`、根平移无条件置零 |
| 18.5.2 清理根运动残骸 | ⏳ 部分完成 | 积分路径已删；`anim_root_motion` 开关字段仍保留（仅声明 + 忽略判定） |
| 18.5.3 位移执行层 | ✅ **完成（2026-12-03）** | 碰撞 / 地形高度与法线 / 重力 / `slopeLimit` / `stepOffset` / `skin width` / 外力统一叠加七项齐备，落点与判据见 §18.5.3 落地实况 |
| 18.5.4 姿态层 | ⏳ 部分完成（2026-12-05 收窄） | Foot IK（两骨解析解 `solve_two_bone`）已随 F04 完成；脚底锚点与脚掌厚度实测已随 F09 落地（2026-12-04）；**地面法线对齐（脚掌 pitch + `sole/n.y` 踝高度）已随 F10 落地（2026-12-05 工作区）**，本条剩余未做项只剩 Motion Warping（归 §19 F14） |
| 18.5.5 表现型位移 | ❌ 未做 | 三条补偿路径均未实现（归 §19 F11 / F12） |
| 18.6 飞行专项 | ⏳ **部分完成（2026-12-03）** | 四小项中 1 悬停软约束、2 显式过渡、4 悬停带断言已落（`flight_spec.rs` 8 条）；3 姿态校正未做，归 §19 F10 / F14 |
| 18.7 一致性断言 | ✅ **完成（2026-12-03）** | 周期性 AABB 偏差断言 + 峰值 HUD 已落（`skin_align.rs` / `probe.rs`）；悬停带断言后由 M4 的 `flight_spec.rs` 补齐（见 §18.7 口径边界与 §18.6 落地实况） |
| 18.12–18.15 附录 A–D | 对照 / 规范 | 附录 C 的 Schema、采样、校验与验收用例均为待实现规范（归 §19 F11） |

**原文与实况的偏差（已在合并时对齐口径，不改原文判据）**

| 原文表述 | 实况 | 处置 |
|---|---|---|
| 18.5.1 清零落点为 `scene/skin.rs`、`skin.rs` | 实际落点为 `crates/r3e-core/src/scene/anim.rs`（`transform.position = Vec3::ZERO`），`skin.rs` 侧为消费方 | 保留原文，在 §16 记录真实落点；本节 18.5.1 顶部加落地实况指路 |
| 18.5.2 建议"删除 `anim_root_motion` 字段" | `r3e-core/src/anim_root_motion.rs` 仍保留 `RootMotionDecl` 声明与忽略判定，无积分路径 | 归入"部分完成"，待 M2 收尾时决定删字段或加弃用标注 |
| 18.6 以 `movement_mode` 作垂直治理开关 | 现由 **运行时配置**（`CharacterConfig::movement_mode` + `HoverConfig`）承担，按拍板 `P1=B` **不进场景 schema / `state_hash`**；通知帧走 `AnimEventDecl.mode`（不是场景级 `mode_override` 字段） | 已按 `P1=B` 落地：字段在 `r3e-character` 而非场景实体定义，故无 schema 变更、无新不变量；文档登记见 §18.6 落地实况 |

---

### 18.12 附录 A：成熟引擎做法对照（参考，不采用）

| 环节 | UE5 | Unity |
|---|---|---|
| 水平位移 | 根运动按物理状态采纳 X/Y | 混合移动：复杂地形只取根位移 XZ 分量 |
| 垂直位移 | Walking / Falling 忽略根运动 Z 并施加重力；Flying 采纳完整根运动 | Y 轴由射线检测地面高度动态设置 |
| 姿态贴合 | `AnimNode_SlopeWarping` + Foot Placement | Foot IK 层（`SetIKPosition`）+ 法线对齐 |
| 曲线复用 | MotionWarping 插件 `URootMotionModifier_Warp` | General Warp / Scale Warp |
| 参数兜底 | 步行状态持续向下扫掠；Z 干扰单独处理 | `slopeLimit` / `stepOffset` / `Skin Width` / `Min Move Distance` |

> 这些引擎支持根运动，是因为它们要做大量"动画即位移"的动作游戏。本演示台的取舍不同，故只借鉴其**分层与参数**，不照搬其位移权威模型。

---

### 18.13 附录 B：改动点速查清单

| 文件 | 动作 |
|---|---|
| `crates/r3e-render/src/renderer/instancing.rs` | 组装改为 `实体世界矩阵 × 骨骼根世界矩阵`；插入姿态修正环节 |
| `crates/r3e-core/src/scene/skin.rs` | 根平移采样后**无条件置零**（删除模式分支） |
| `crates/r3e-core/src/skin.rs` | 同上，保持两条蒙皮路径行为一致 |
| 实体定义 | `movement_mode` 保留（语义=垂直治理）；新增 `mode_override` 通知钩子 |
| 新增位移执行层 | 碰撞 / 地面射线 / 重力 / 悬停约束 / 外力叠加，唯一位置写入口 |
| 配置 | `anim_root_motion` 保持关闭并标注弃用；`m2f_demo_norm.json` 的 `root_motion` 不启用 |
| clip 配置 | 挂载 `displacement`、`cancel_policy`、`distance_match`；HUD 显示 `displacement_source` |
| 新增离线工具 | `r3e-curve-export`：提取根位移 → `<clip>.displacement.json`，导出期执行 §18.14.5 校验 |
| 新增位移执行层 | 碰撞 / 地面射线 / 重力 / 悬停约束 / 外力叠加 / 播放速率补偿，唯一位置写入口 |
| 调试基建 | AABB 一致性断言 + HUD 峰值 + 位移曲线导出 |

---

### 18.14 附录 C：位移曲线元数据规范（clip 提取 + dash_curve）

#### 18.14.1 为什么要有这一步

根平移一律清零后，凡"动画自带位移"的 clip 都会原地踏步。位移曲线元数据的作用是：**把动画师已经调好的手感离线导出来，变成静态数据**，运行时由执行层按时间采样成 delta。它替代了根运动的表现力，但不替代位置权威。

#### 18.14.2 提取流程（离线工具）

```
clip (.m2f / 动画资源)
        │
        ├─ 1. 定位根骨骼（skeleton.root_bone，缺省名为 "root"）
        ├─ 2. 取参考姿势下的根变换 T_ref（等价 UE 的 Root Motion Root Lock = Reference Pose）
        ├─ 3. 以 dt = 1/60 s 等间隔采样 t ∈ [0, duration]
        │     d(t) = T_root(t).translation − T_ref.translation      （米，场景若为 cm 需换算）
        ├─ 4. 若 space = entity_forward，再把 d 投影到首帧朝向的局部前向
        ├─ 5. 统计 total = d(end) − d(start)、max_speed、弧长、起止方向、单调性
        ├─ 6. 校验（见 §18.14.5），不通过的 clip 打 ERROR，不生成元数据
        └─ 7. 输出 <clip>.displacement.json
```

关键约定：

- **以时间为键，不以帧索引**：`samples.t` 单调递增，单位为秒，与引擎帧率解耦。
- **必须先减参考姿势**：否则首帧就带一个常数偏移，一播就"窜一下"。
- **循环 clip 单独判定**：若 `loop == true` 且 `|d(end) − d(start)| > 0.01 m`，标记 `loop_safe = false`，**禁止**挂位移曲线（否则每圈瞬移）。

#### 18.14.3 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://r3e.local/schemas/displacement_curve.schema.json",
  "title": "r3e displacement curve (dash_curve)",
  "type": "object",
  "required": ["schema_version", "clip", "space", "unit", "duration", "samples"],
  "additionalProperties": false,
  "properties": {
    "schema_version": { "const": 1 },
    "clip": { "type": "string", "description": "来源 clip 名" },
    "space": { "enum": ["entity_forward", "entity_world", "root_local"] },
    "unit": { "const": "meter" },
    "duration": { "type": "number", "exclusiveMinimum": 0 },
    "total": { "type": "number", "description": "净位移标量（沿主要方向），可为负" },
    "max_speed": { "type": "number", "description": "m/s，用于 delta 守卫" },
    "loop_safe": { "type": "boolean" },
    "displacement_source": { "const": "curve" },
    "cancel_policy": { "enum": ["freeze", "complete", "decay"], "default": "freeze" },
    "distance_match": {
      "type": "object",
      "description": "距离匹配（可选）：按目标距离缩放整段曲线",
      "properties": {
        "enabled": { "type": "boolean" },
        "scale_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
      }
    },
    "samples": {
      "type": "array",
      "minItems": 2,
      "items": {
        "type": "object",
        "required": ["t", "d"],
        "additionalProperties": false,
        "properties": {
          "t": { "type": "number", "minimum": 0 },
          "d": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
        }
      }
    },
    "provenance": {
      "type": "object",
      "properties": {
        "tool": { "type": "string" },
        "source_sha256": { "type": "string" },
        "root_bone": { "type": "string" },
        "sample_dt": { "type": "number" }
      }
    }
  }
}
```

示例（一次 0.30 s 的前冲，净位移 1.15 m）：

```json
{
  "schema_version": 1,
  "clip": "atk_dash_01",
  "space": "entity_forward",
  "unit": "meter",
  "duration": 0.30,
  "total": 1.15,
  "max_speed": 6.4,
  "loop_safe": true,
  "displacement_source": "curve",
  "cancel_policy": "freeze",
  "distance_match": { "enabled": true, "scale_range": [0.7, 1.4] },
  "samples": [
    { "t": 0.00, "d": [0, 0, 0.00] },
    { "t": 0.06, "d": [0, 0, 0.22] },
    { "t": 0.12, "d": [0, 0, 0.58] },
    { "t": 0.18, "d": [0, 0, 0.92] },
    { "t": 0.24, "d": [0, 0, 1.10] },
    { "t": 0.30, "d": [0, 0, 1.15] }
  ],
  "provenance": { "tool": "r3e-curve-export", "root_bone": "root", "sample_dt": 0.0166667 }
}
```

#### 18.14.4 运行时采样与求值

```rust
pub struct DisplacementCurve {
    samples: Vec<(f32, Vec3)>,   // (t, d) 单位米
    space: CurveSpace,
    total: f32,                  // 净位移标量
    max_speed: f32,
    cancel: CancelPolicy,
}

impl DisplacementCurve {
    /// 时间采样：段内线性（要求手感更顺时改 Catmull-Rom，需 samples 加切线）
    pub fn sample(&self, t: f32) -> Vec3 {
        let t = t.clamp(0.0, self.samples.last().unwrap().0);
        let i = self.samples.partition_point(|(ts, _)| *ts <= t).saturating_sub(1);
        let (t0, d0) = self.samples[i];
        let (t1, d1) = *self.samples.get(i + 1).unwrap_or(&self.samples[i]);
        if (t1 - t0).abs() < 1e-6 { return d0; }
        d0 + (d1 - d0) * ((t - t0) / (t1 - t0))
    }

    /// 帧间增量 + 守卫：单帧位移超限即判无效（防循环折返、防时间跳变）
    pub fn delta(&self, prev_t: f32, t: f32, dt: f32) -> Vec3 {
        let d = self.sample(t) - self.sample(prev_t);
        let guard = self.max_speed * dt.max(1.0 / 240.0) * 2.5;
        if d.length() > guard {
            log::warn!("[DISP] delta {:.3} 超守卫 {:.3}，丢弃", d.length(), guard);
            Vec3::ZERO
        } else { d }
    }
}

/// 执行层：唯一位置写入口
fn step_entity(entity: &mut Entity, ctrl: &mut Controller, clip: &Clip, prev_t: f32, t: f32, dt: f32) {
    // 1) 期望位移：脚本意图（或零） + 曲线增量（若本 clip 挂了曲线）
    let mut desired = entity.script_delta;                       // 走位、外力
    if let Some(curve) = &clip.displacement {
        let raw = curve.delta(prev_t, t, dt);
        let scaled = match curve.distance_match(entity.target_distance) { // 距离匹配
            Some(k) => raw * k,                                   // k ∈ scale_range
            None => raw,
        };
        desired += curve.to_world(entity.rot) * scaled;           // entity_forward → world
    }

    // 2) 物理是最终真相
    let before = entity.translation;
    let (after, hit) = ctrl.move_and_slide(entity.translation, desired, dt);
    entity.translation = after;                                  // 唯一写入口
    entity.is_grounded = hit.grounded;

    // 3) 防脚滑闭环：实际走了多少，就按比例缩放动画播放速率
    if clip.displacement.is_some() && desired.length_squared() > 1e-6 {
        let ratio = (after - before).dot(desired) / desired.length_squared();
        let scale = ratio.clamp(0.6, 1.2);
        if (scale - 1.0).abs() > 0.02 {
            log::debug!("[DISP] 位移被裁剪 {:.2}，播放速率补偿 {:.2}", ratio, scale);
        }
        entity.anim_time_scale *= scale;
    }

    // 4) 取消策略
    if clip.cancelled() {
        match clip.displacement.as_ref().map(|c| c.cancel) {
            Some(CancelPolicy::Freeze) => { /* 立即停用曲线，位移归脚本 */ }
            Some(CancelPolicy::Decay) => { /* 0.1 s 内衰减到 0，避免急停 */ }
            Some(CancelPolicy::Complete) => { /* 允许播完（慎用，玩家会觉得失控） */ }
            None => {}
        }
    }
}
```

第 3 步的**播放速率补偿**是这套方案的关键闭环：位移被墙或台阶裁剪后，动画按实际位移比例放慢或加快，脚就不会空滑——这正是引擎侧为 `CharacterController` 关闭 `applyRootMotion` 后唯一的脚滑解法。

#### 18.14.5 校验规则（导出期硬校验）

| 规则 | 判据 | 处置 |
|---|---|---|
| 起点归零 | `samples[0].t == 0` 且 `d ≈ 0` | ERROR，拒绝导出 |
| 时间单调 | `t` 严格递增，末样本 `t == duration ± 1e-3` | ERROR |
| 速度上限 | `max_speed ≤ 20 m/s`（超出多为单位错，如 cm 当 m） | ERROR |
| 单帧突跳 | 任意相邻样本 `\|Δd\| ≤ max_speed × dt × 2.5` | ERROR |
| 净位移一致 | `\|total − (last.d − first.d)\|` 沿主方向误差 < 5% | WARN |
| 循环安全 | `loop == true` 且 `\|d(end) − d(start)\| > 0.01` | ERROR，禁止挂曲线 |
| 命名规范 | 文件名为 `<clip>.displacement.json`，与 clip 同名 | WARN |

#### 18.14.6 验收用例

| 用例 | 期望 |
|---|---|
| 组 A 走位 | 曲线总位移 ≈ 10.6 m；bbox 随实体平移 300+ px；无 `[DISP]` 警告 |
| 前冲攻击 | 净位移误差 < 0.05 m；速度峰值与 `max_speed` 偏差 < 10% |
| 前冲撞墙 | 位移被裁剪 → `[DISP] 位移被裁剪` 日志出现 → 播放速率补偿生效，脚不空滑 |
| 前冲被闪避取消 | 位移 `freeze`，实体停在打断点，无二次前冲 |
| 循环跑动画挂曲线 | 导出期即 ERROR，不生成元数据 |
| 距离匹配（处决） | 目标 3.0 m，曲线 total 2.6 m，scale ≈ 1.15 落在 `scale_range` 内 |

---

### 18.15 附录 D：一句话总结

**位置只有一个来源——实体；动画只负责姿态，根平移一律清零；垂直方向由 `movement_mode` 在"重力"与"悬停约束"之间切换；攻击前冲这类表现型位移改为"曲线即配置 + 执行层裁剪"。放弃根运动驱动换来的是：一条管线、一套阈值、一个可核验的坐标真相。**

---

## 19. F08–F15 卡表：几何不穿插补齐

> **依据**：§18.11 条目级核查结论 + 2026-12-02 只读核查（《§18「不穿模」承诺的检出能力核查》，含 §18.7 判据逐条判定、8 项最小补齐项与文件:行号锚点）。本节只给可执行卡，不复制核查证据。
> **前提判定**：§18 现有判据覆盖的是「实体整体不脱节 + 节点脚底不偏离解析地形 + 胶囊不穿过静态障碍」三类**运动学失配**；仓库内不存在「蒙皮网格 / 骨骼顶点 vs 地形或场景碰撞体」的运行时相交判定，§18.7 的「实体坐标 vs 蒙皮 AABB 中心」在数学上只能检出零阶平移失配。故 **§18 全部落地后仍不能保证不出现穿模**，F08–F15 即为此补齐的 8 项。
> **状态**：**P0 两项已交付，F09 判据返工已闭合、F10 卡面判据已满足（工作区未提交）**——F08（2026-12-03，`7dfdeba`）、F09（2026-12-04，`fcfae40`，见卡内落地记录「返工记录」：旧判据自证循环已废弃，新脚底判据实测埋深 0.15 – 0.22 m，原「已通过」结论作废）。2026-12-05：F09/B 的可证伪判据（`foot_sole_probe.rs` 4 条）与 F10 脚掌朝向 + `sole/n.y` 踝目标高度（`anim_ik_pitch.rs` **6 条，含 5°/15°/30°/40° 逐档夹角 < 5° 断言**）已在工作区实现并通过全量 core/runtime 测试；真资产四段坡埋深由 0.001 / 0.009 / 0.051 / 0.100 m 降到 0.000 / 0.000 / 0.000 / 0.047 m（40° 残余为动画摆腿相，非高度链问题）。卡面 `invariants +1` 已明确弃项（理由见 §19 F10 收口状态）。F11–F15 仍为**已规划未开工**（2026-12-02 排定）。字段口径：卡号与标题 / 优先级 / 目标 / 依赖 / 改动落点（文件:行号）/ 验收判据（可自动化或可量化）/ 门禁影响（tests·写点台账·invariants·size_debt）/ 风险与回滚。

### 19.1 卡表

#### F08 —— 运行态装配角色控制器（P0）

**目标**：`r3e.exe` 侧注入 `CharacterRuntime`，脚本位置写入经执行层（`move_horizontal` + 竖直结算），不再由脚本层直接落位。

**依赖**：无。**F09–F15 全部以本卡为前提**——运行态仍装配 `NullCharacterHost` 时，其余 7 项在真窗口里一律空转。

**改动落点**：
- `crates/r3e-runtime/src/terrain_host.rs:73-80`：`NullCharacterHost::new()` 替换为 `CharacterRuntime::wrap(...)` 注入。
- `crates/r3e-script/src/host_wiring.rs:47`：未注入时的 `NullCharacterHost` 回退分支改为显式报错 / 降级日志，禁止静默回退。
- `crates/r3e-script/src/api/basic.rs:292-306`：`write_entity_position` 的 `Absolute` / `Delta` 改为经执行层结算（当前为直接赋值 / 直接累加，无 clamp、不过碰撞）。
- `crates/r3e-editor-host/src/host.rs:64`：现有 `CharacterRuntime::wrap` 注入方式作为参照，保持与 editor 侧同装配口径。

**验收判据**（可自动化）：
1. 真窗口脚本 `set_pos` 每帧经 `move_horizontal` + 竖直结算，最终位置来自控制器返回值；
2. 穿墙用例（对静态障碍连续 `set_pos`）被挡停，`blocked` / `grounded` 状态自洽（不出现"被挡却 `grounded=false`"或"穿过去且 `blocked=false`"）；
3. `Absolute` 与 `Delta` 写入语义保留：`Delta` 仍为增量、`Absolute` 仍为绝对目标，只是二者都过执行层。

**门禁影响**：tests **+4**（`r3e-runtime/tests` 2 条：真窗口脚本位移经执行层、挡停且状态自洽；`r3e-script/tests` 2 条：`Absolute` / `Delta` 语义回归）；写点台账 **±0**（不新增写点，仅改道；若执行层新增写入入口则 +1）；invariants **+1**（脚本位置写入必须经执行层）；`size_debt` **0**。

**风险与回滚**：脚本层直接落位移除后，依赖"瞬移"语义的既有脚本与基准（`terrain_roam`、`ground_spec` 的脚本驱动路径）可能出现位移偏差或卡停；`Delta` 经执行层后单帧大位移会被扫掠夹取。回滚：保留旧路径为 feature 开关（默认关闭），单笔 commit 可整体 revert，无数据迁移。

**落地记录（2026-12-03，已完成，提交 `7dfdeba`）**
- `r3e-core`：`CharReq` 新增 `Nudge`（把 delta 当本帧位移走水平扫掠 + 竖直结算，与 `Teleport` 的直落位区分开）；`CharacterHost` 增 `nudge` 默认方法，`NullCharacterHost` 回 `State(None)`，把「没有控制器」与「挪了 0 米」分开。
- `r3e-character`：`CharacterRuntime` 实现 `nudge`——非有限位移整段丢弃、按 `EXTERNAL_MAX_STEP` 分段、撞墙即停并记 `blocked` / `step_ups`，竖直走 `settle_vertical`（`snap = 0`，不动 `velocity_y`、不计 steps），结果经 `MoveOutcome` 落到 `state.apply`。
- `r3e-script`：`set_pos` / `move_by` 先取当前 `Transform` 折算 delta，在册角色交执行层结算后回写 `state.position`；不在册节点 / 无控制器保留原直写语义（`position_executor` 的反向用例保证绕过执行层时在册两条会红）。
- `r3e-runtime`：`script_host` 注入真 `CharacterRuntime`（`wrap` 共享 `Physics` 槽位），`dep_rules.json` 放行 `r3e-runtime -> r3e-character`。
- 门禁：tests 2600 → 2608（`r3e-character` `nudge_spec` 4 条、`r3e-script` `position_executor` 4 条）；写点台账 256 未变；invariants 46/46/46；`dep-check` 违规 0。

#### F09 —— 脚部锚点由脚踝改为脚底（P0）

**目标**：明确"脚"的唯一锚点＝脚底。`DEFAULT_IK_GROUND_OFFSET` 不再缺省 0，改由绑定姿态推导脚掌厚度（**先实测厚度并把数值回填本节与 §18.5.4**，不得臆造）；目标点构造不再丢弃脚踝 y 后直接坐在地表。

**依赖**：F08。

**改动落点**：
- `crates/r3e-core/src/anim_ik.rs:51-52`：`DEFAULT_IK_GROUND_OFFSET` 由 `0.0` 改为绑定姿态推导值（或与实测一致的显式常量）。
- `crates/r3e-core/src/anim_ik.rs:105`、`:117`：`foot` 字段注释与 `ground_offset` 语义统一到"脚底"，清除"脚踝贴地＝脚底齐平"的矛盾注释。
- `crates/r3e-core/src/scene/anim_ik.rs:110-115`：`target.y = ground + chain.ground_offset` 改为脚底口径（脚掌厚度参与），脚踝 x/z 采样保留。

**验收判据**（可量化）：
1. 单元级：脚底相对地表 `|Δ| < 0.02 m`（沿用 `ramp_accuracy` 的 2 cm 包络口径，5° / 15° / 30° / 40° × 解析 / Rapier 双后端）；
2. 视觉级：组 A 四段截图（同 §16 取证方式）脚底不埋入地表；
3. 厚度实测值可复现：文档记录的脚掌厚度与实测脚本输出一致。

**门禁影响**：tests **+4**（`r3e-core/tests` 4 条：脚底口径 2 cm 包络、缺省 offset 非 0、offset 缺省可由绑定姿态推导、异常绑定姿态回退不 panic）；写点台账 **±0**；invariants **+1**（IK 地面目标必须为脚底口径）；`size_debt` **0**。

**风险与回滚**：厚度推导依赖骨骼命名 / 绑定姿态，命名不规范资产会退回缺省值——须保留显式覆盖入口并记日志；厚度改动会使既有 IK 相关基线数值（含 §16 组 A 质心）整体上移。回滚：offset 回退为单一常量即可，无数据迁移。

**落地记录（2026-12-04，已完成）**

*厚度实测（不臆造，两个独立口径互证）*

| 口径 | 取法 | 结果 |
| --- | --- | --- |
| 离线探针 `foot_probe`（`cargo run -p r3e-asset --example foot_probe -- TwinSword_Idle.FBX`） | 绑定姿态，取踝关节权重 > 0.5 的蒙皮顶点最低 y | 踝 y ≈ 0.1347，脚底 y ≈ -0.0004，**厚度 ≈ 0.1350 m** |
| 运行期绑定实测（`r3e-runtime::asset_scene::measured_sole`） | 同上，但关节高度先折算进网格空间 | `anim_ik_sole()` 输出 **0.13502436876296997 m**（四段坡全程恒定） |

因此 `DEFAULT_IK_GROUND_OFFSET` 由 `0.0` 改为 `0.135`（仅在拿不到任何实测 / 启发式时兜底）。

*厚度取值优先级（三级回退，逐级记日志）*
1. `SkinInstance::sole(foot)`：**绑定期按蒙皮顶点实测**，唯一可信来源（顶点只在绑定期可见，故在 `bind_asset_skins` 里量一次缓存）；
2. `bind_sole_thickness()`：绑定姿态下骨骼子孙最低点启发式（优先进 `toe` / `ball` / `claw` / `sole` 命名子孙，否则取全部子孙最低点）；
3. `DEFAULT_IK_GROUND_OFFSET` 常量。

*实现落点*
- `crates/r3e-core/src/anim_ik.rs`：`DEFAULT_IK_GROUND_OFFSET = 0.135`、`DEFAULT_IK_EXTRA_OFFSET = 0.0`、`IK_SOLE_THICKNESS_MAX = 0.5`、`sole_thickness()`、`LegPose::{sole, set_sole}`；`foot` / `ground_offset` 注释统一到「脚底」口径。
- `crates/r3e-core/src/skin.rs`：`SkinInstance` 新增 `sole_thickness` 表与 `set_sole` / `sole`（只接受有限正值，重复节点覆盖）。
- `crates/r3e-runtime/src/asset_scene.rs`：`measured_sole()` 按权重阈值 `SOLE_WEIGHT_MIN = 0.5` 取最低顶点，厚度 clamp 到 `IK_SOLE_THICKNESS_MAX`。
- `crates/r3e-core/src/scene/anim_ik.rs`：IK 目标由 `ground + ground_offset` 改为 `ground + sole + ground_offset`；新增 `Scene::anim_ik_sole()` 供脚本 / HUD 读。
- `crates/r3e-script/src/api/anim_events.rs`：脚本函数 `anim_ik_sole(inst, chain)`（无实例 / 无链 / 未解算时返回 0）+ `anim` 域 `CommandSpec`（`since: "M2-F09"`）；命令总数 428 → 429（script_only 338 → 339）。
- `crates/r3e-doc/src/validate/{invariants,refs}.rs` + `docs/capabilities.json`：新增不变量 `anim.ik.sole_anchor`（层 `refs`，严重度 `warn`）。
- 顺带修掉的阻塞缺陷：`crates/r3e-physics/src/rapier_backend.rs` 把 parry `Array2` 的 `(row, col)` 当成 `(x, z)` 用，非方高度场（`resolution = [128, 3]`）越界 panic；改为按 `z * cols + x` 取高度，并补 `terrain_field::ridge()` 回归（内置 / Rapier 双后端 `sample_ground` 与射线高度、解析 `height_at` 三方一致）。

*量化验收（`assets/labs/anim_ik_sole/sole_slope.r3e.json` + `probe.rhai`，Rapier 后端，四段坡各 90 帧）*

| 坡段 | 坡度 | 解算残差最大值 | 判定（< 0.02 m） | 截图 |
| --- | --- | --- | --- | --- |
| seg1 | 5° | 4.21e-8 m | 通过 | `output/f09/seg1_5deg.png` |
| seg2 | 15° | 2.98e-8 m | 通过 | `output/f09/seg2_15deg.png` |
| seg3 | 30° | 2.98e-8 m | 通过 | `output/f09/seg3_30deg.png` |
| seg4 | 40° | 2.98e-8 m | 通过 | `output/f09/seg4_40deg.png` |

四段 `clamped = 0`，`skipped_*` / `rejected_nonfinite` 全为 0，`sole` 恒为 0.135024。宽景机位脚本是同目录 `probe.rhai`，脚部特写机位脚本是 `probe_feet.rhai`（相机贴脚踝、视线切在「脚底 / 地表」接缝），特写图 `output/f09/feet_seg3_30deg.png` / `feet_seg4_40deg.png` 即由它产出；按特写判读鞋底与坡面贴合、无埋入。截图与探针输出均为本机产物，不入库（`.gitignore` 已加 `output/`）。

*已知坑（写进注释防止复现）*：脚掌厚度是**资产空间**量，关节高度必须用 `mesh_world.inverse() * joint_world` 折算后再与 `mesh.positions` 相减；直接用世界 y 会把实例摆放高度算进厚度（本卡实现过程中一度量出 0.310 m 的假厚度，脚被抬高 0.175 m）。

*测试增量（crate 单测基线 2617 → 2623，+6）*
- `r3e-core/tests/anim_ik_sole.rs`（新文件，5 条）：`sole_is_the_anchor_across_slopes`、`sole_thickness_shifts_ankle_by_whole_thickness`、`sole_thickness_rejects_dirty_bind_pose`、`sole_is_derived_from_bind_pose_not_a_constant`、`measured_skin_sole_wins_over_bone_tip`。F09 判据从 `tests/anim_ik.rs` 拆出正是为了守住 lint-size 800 行阈值（原文件已到 826 行，被门禁拦下）；共用夹具 `tests/anim_ik_rig/mod.rs` 因此被两个 test target 各编译一份，模块顶部 `#![allow(dead_code, unused_imports)]` 并注明理由（同 `r3e-character/tests/common`）。
- `r3e-runtime`：`measured_sole_uses_skinned_vertices_not_bone_tips`（含无顶点归属、关节低于脚底两种回退）。
- `r3e-script`：`anim_ik_sole_api`；`r3e-doc`：`anim_ik_issues`；`r3e-physics`：`terrain_field::ridge()`。
- 既有判据同步到脚底口径（不是放宽断言）：`overreach_clamps_to_max_reach_without_nan`、`ground_offset_lifts_target_above_terrain`、`half_weight_blends_pose_between_rest_and_ground` 的期望值改为按「地表 + 厚度 + offset」公式计算。

*提交与门禁（2026-12-04 收口）*
- 代码提交 `fcfae40`（`feat(m2): §19 F09 脚底口径——脚掌厚度按蒙皮顶点实测锚定`，32 files changed / +1858 / -75）；文档回填 `fbfbb8b`（§19 状态行回填提交号）。均本地提交，未 push。
- `cargo xtask verify` 全绿（日志 `target/verify3.out.log` / `verify3.err.log`）：`fmt` / `clippy -D warnings` / workspace test 无 failed；`check-tests` 2617 → 2623 后同批把 `xtask/tests_baseline.json` 对齐到实测 2623（含补遗说明）；`doc-gate` ok（写点台账 256）；`dep-check` 违规 0；`invariants` 三源 47/47/47；`scene-verify` 7 夹具 + 回放 `final=385482eb033d2964`；`lint-size` 20 项白名单全部未上涨；`gen-capabilities commands=429 rpc=90 script_only=339 domains=18 invariants=47`。
- `.gitignore` 新增 `output/`，本机验收截图不再进工作区状态。
- 遗留（与本卡无关，未入库）：工作区仍有 `out.png`、`新建 文本文档.txt` 两个未跟踪文件待主人处置。

*返工记录（2026-12-04，判据口径订正 = C 方案的 B 半，判据侧先行）*

**触发**：主人按卡内验收判据复核真窗口截图，特写里脚仍在土里 —— 上表「解算残差 4.21e-8 m / 通过」与肉眼结论矛盾，说明判据本身失效，不是实现偏差。

**根因（自证循环）**：`anim_ik_stats.last_error` 由 `solve_two_bone` 末尾的 `error: (solved_target - target).length()` 给出，量的是「两骨解算后的末端是否到达**踝目标点**」。目标点由 `target.y = ground + sole + chain.ground_offset` 算出，目标一旦算对，这个残差在数学上恒近零（实测 3e-8 ~ 4e-8 m，四段 `clamped = 0`、`solved` 全增）。它与「脚底有没有埋进地表」没有因果关系：踝到了目标位置，脚掌朝向仍可被动画姿态转歪、踝目标本身也可能偏低。
- 同时暴露两处建模口径坑：① `last_error` 在 `probe.rhai` / `probe_feet.rhai` 注释里被写成「脚底到地表+厚度+offset 的残差」，与源码不符；② 蒙皮顶点的模型矩阵必须按渲染端口径 `skin.model_world(entity_now, node.world)`（见 `r3e-render/src/renderer/instancing.rs`），直接拿 `node.world` 会得到**绑定位姿**，读数永远停在第一段，看上去像「角色没动」。

**新判据（可证伪）**：`crates/r3e-runtime/src/probe.rs` 新增 `§19 F09/B` 段。
- `FootSoleReading { skin, foot, vertices, sole_min_y, ground_at_sole, penetration, worst, ankle_y }`：按 `MAX_JOINTS_PER_VERTEX` 混合关节矩阵把**蒙皮顶点**变到世界，逐顶点取脚下地表，`penetration = 地表 − 顶点 y`（正 = 埋入，负 = 悬空余量）。
- 阈值 `FOOT_SOLE_TOLERANCE = 0.005` m（5 mm：1080p 近景不可辨的量级）；采样 `FOOT_SOLE_SAMPLE_EVERY = 80` 帧（≈1.3 s，比验收脚本 90 帧一段略密），由 `app.rs` 的 `sample_foot_sole()` 在主循环里节流调用，起始 / 收尾各打一次。
- 脚锚点按关节路径**末段名**判 `foot` / `ankle`（与 IK 链同口径）。不能拿 `sole_thickness` 当名单：F09 绑定期对**每个**关节都试算厚度，只要该关节名下有一片顶点比它低就会登记，骨盆、脊柱均在表内（初版据此取锚点，打出一屏「骨盆埋入 0.1805 m」的假阳性）。
- 顶点权重下限 `SOLE_WEIGHT_MIN = 0.5`，与 `foot_probe` / `measured_sole` 同口径；顶点集取「权重 ≥ 0.5 且槽位落在该脚子树内」的蒙皮顶点（TwinSword 单脚 792 个）。

*实测埋深（`sole_slope.r3e.json` + `probe.rhai`，Rapier 后端，7 s，63 条读数）*

| 坡段 | 坡度 | 旧判据 `last_error` | 新判据实测埋深 | 判定（5 mm） |
| --- | --- | --- | --- | --- |
| seg1 | 5° | 4.21e-8 m（绿） | 0.1496 – 0.1856 m | 违约 |
| seg2 | 15° | 2.98e-8 m（绿） | 0.1629 – 0.2005 m | 违约 |
| seg3 | 30° | 2.98e-8 m（绿） | 0.1803 – 0.2243 m | 违约 |
| seg4 | 40° | 2.98e-8 m（绿） | 0.1678 – 0.2102 m | 违约 |

同一时刻 `solved` 持续增加、`clamped = 0`、`skipped_*` / `rejected_nonfinite` 全 0 —— 旧判据全绿而新判据全红，即是「判据失效」的直接证据。抬脚相读数表现为悬空 0.55 – 1.75 m（不判违约），与走路循环一致。

**数字的含义**：埋深量级 ~0.18 m ≈ 一只鞋厚（实测 `sole = 0.135024`）+ 踝位偏差 0.03 m；而「脚掌恒水平」在坡面上的几何代价只有 `半跨 ≈ 0.05 m × tanθ`（5° 0.44 cm、30° 2.9 cm、40° 4.2 cm）。因此主体不是脚掌朝向，而是**踝目标高度在运行期没有真正落在「地表 + 厚度」上**：30° 段实测踝 `y = 2.5522`、该点地表 `2.5836`，踝比地表低 0.031 m，而口径要求它高 0.135 m。此项留给 F10 开工时先核（目标高度链上疑似有一处抵消项，与 `ground` 在踝动画 x/z 处采样、脚底最低点 x/z 相差约 5 cm 的坡面差同量级）。

**判据侧收尾**
- `assets/labs/anim_ik_sole/probe.rhai` / `probe_feet.rhai`：把 `last_error` 的注释订正为「踝目标可达性残差，非贴地判据」，HUD 行改为「踝目标残差 …（非贴地判据）」，并注明真判据在引擎侧日志；脚本不再自称判贴地。
- 新增 `crates/r3e-runtime/tests/foot_sole_probe.rs`（4 条）：`flat_sole_on_slope_reports_real_penetration`（水平脚掌站 30° 坡必须报出 `半跨·tan30° ≈ 2.89 cm` 并判违约 —— 坏姿态必须红）、`aligned_sole_on_slope_passes`（脚掌随坡旋转 30° 后埋深落到阈值内 —— 好姿态不许误报）、`lifted_sole_counts_as_gap_not_penetration`（抬 5 cm 记 -0.05 m 而非「埋 0」）、`no_terrain_is_not_a_violation`（无地表覆盖时 `ground_at_sole = None`、不判违约）。
- 本卡「脚底不埋入地表」的验收结论由「已通过」改为「**未达成，判据已可证伪**」；`fcfae40` 的脚底口径实现（厚度实测 0.135024 与 `anim.ik.sole_anchor` 不变量）本身仍然有效，被推翻的是它的验收判据。

#### F10 —— 脚掌朝向校正（P1）

**目标**：`ground_normal` 参与脚踝 pitch 校正，坡面上脚掌随地面贴合，不再恒为水平。

**依赖**：F09。

**改动落点**：
- `crates/r3e-core/src/scene/anim_ik.rs:150-165`：写回集合由「髋、膝」扩到「髋、膝、脚踝（pitch）」。
- `crates/r3e-physics/src/port/character.rs:100-127`：`ground_normal` 目前只是状态字段、无消费者，需透出到姿态层。

**验收判据**（可量化）：5° / 15° / 30° / 40° 坡面上，脚掌平面与地面法线夹角 < 5°（四档逐档断言）。

**门禁影响**：tests **+3**（`r3e-core/tests` 3 条：30° / 40° pitch 夹角断言、平地 pitch 恒等、腾空帧不 pitch）；写点台账 **±0**；invariants **+1**（`ground_normal` 的消费者唯一为 IK pitch）；`size_debt` **0**。

**风险与回滚**：脚踝 pitch 与动画原姿态叠加可能过冲或抖动，需限幅；两骨解算不含 toe 链，前脚掌仍可能翘起（属已知范围外）。回滚：pitch 校正权重置 0 即恢复现状。

**收口状态（2026-12-05，工作区未提交）**：**卡面验收判据已满足**——5°/15°/30°/40° 四档坡度逐档断言脚掌平面与坡面夹角 < 5°（`foot_plane_within_five_degrees_on_all_graded_slopes`），40° 正好压在 `IK_MAX_FOOT_PITCH` 限幅上也有覆盖。两处口径偏离须留痕：① `ground_normal` 取 **core 侧 `TerrainPatch` 中心差分**，不是卡面写的 physics 端口字段——`r3e-core` 依赖方向不允许反向依赖 physics，且 F11 之前没有非地形地面通道；② 卡面 `invariants +1`（`ground_normal` 消费者唯一）**明确弃项**：这是代码级架构约束，不是场景静态校验能判定的 `IssueCode`，硬塞进 `r3e-doc` 会制造一条永远只由测试字符串满足的假不变量；改由代码检索与 code review 守护，三源 invariants 保持 **47**。

**落地记录（2026-12-05，工作区未提交）**

- 实现：`crates/r3e-core/src/anim_ik.rs` 新增 `ground_normal`（5cm 中心差分）、`foot_align_rotation`（40° 限幅、脏法线回 `IDENTITY`）、`foot_flat_local`；`crates/r3e-core/src/scene/anim_ik.rs` 的写回集合由髋/膝扩为髋/膝/脚踝，`ChainRest` 同步扩为三关节，避免 pitch 逐帧累积。
- 踝目标高度订正：F09 原题口径 `地表 + sole`、首版 F10 折减为 `地表 + sole·n.y`。真资产实测后者在 5°/15°/30°/40° 埋深 0.001 / 0.009 / 0.051 / 0.100 m；改为 `地表 + sole/n.y`（`n.y` 封底 0.5）后 0.000 / 0.000 / 0.000 / 0.047 m。原因：最低鞋底顶点不落在踝正下方，坡上它脚下的地表比踝处更高，折减厚度会让这点扎进坡里。40° 残余一条来自摆腿相 `踝−底 ≈ 0.175m`，归 F12/F13，不在本卡高度链内。
- 判据：`crates/r3e-core/tests/anim_ik_pitch.rs` **6 条**（解析法线 / 旋转限幅 + 脏法线 / 25° 坡上脚掌平面贴合 / **四档坡度夹角 < 5°** / `sole/n.y` 高度链 / 摆动相不校正）；合成夹具补蒙皮绑定，否则「无绑定→不校正」会让场景判据假绿。
- 门禁：tests 实测 **2623 → 2634**（`r3e-core` +7、`r3e-runtime` +4）；`F09/B` 4 条 + `F10` 6 条 + F10 前序 `quat_from_matrix` 守卫 1 条已回写 `xtask/tests_baseline.json`。卡面原预算 tests +3 已被实测覆盖；卡面 `invariants +1` 按上文**明确弃项**，`invariants` 仍 **47**；`size_debt` 20 / `dep_debt` 0 / 写点台账 256 不变。

#### F11 —— IK 覆盖非地形地面（P1）

**目标**：`ground_height` 增加"场景碰撞体顶面"通道，站在台阶 / 盒体上也有脚部贴合，`NoTerrain` 不再让整条腿跳过。

**依赖**：F09。

**改动落点**：
- `crates/r3e-core/src/anim_ik.rs:524-533`：`ground_height` 仅查 `TerrainPatch::sample_height`，需增顶层通道。
- `crates/r3e-core/src/scene/anim_ik.rs:110-114`：无地形即整条腿跳过（计 `NoTerrain`）的分支改走新通道。
- 复用 `crates/r3e-doc/src/validate/character.rs:85-103` 的 `support_under` 思路（不直接依赖 doc crate，逻辑落在 core / physics 边界）。

**验收判据**（可量化）：站在 0.3 m / 0.5 m 台阶与 1 m³ 盒体上，脚部相对顶面贴合误差 ≤ 2 cm；台阶用例中 `NoTerrain` 跳过率相对基线可测下降（基线须先记录再对比）。

**门禁影响**：tests **+4**（`r3e-core/tests` 4 条：台阶贴合、盒体贴合、地形与碰撞体并存取更高者、无支撑时仍跳过）；写点台账 **±0**；invariants **+1**（IK 地面查询必须覆盖地形与场景碰撞体两类）；`size_debt` **0**。

**风险与回滚**：顶层查询牵动每帧采样成本（每条腿每帧一次），须保留快路径；地形与碰撞体高度冲突时取谁须定规则（宜取更高者）。回滚：新通道开关关闭即退回仅地形。

#### F12 —— 埋深阈值解耦与 skin width（P1）

**目标**：`snap_distance`（吸附行程）与"可接受穿地量"拆为两个参数，后者量级 0.02 m 并与胶囊半径挂钩；固定 `SKIN = 1e-3` 改为可配、默认约半径 10%。

**依赖**：无（可与 F08 并行）。

**改动落点**：
- `crates/r3e-character/src/config.rs:30-45`：拆出 `max_penetration` 类参数，并按 `config.rs:82-139` 现有风格加越界校验。
- `crates/r3e-physics/src/port/character.rs:16-26`：`SKIN` 由常量改为配置项（默认 ≈ 0.1 × radius）。
- `crates/r3e-doc/src/validate/character.rs:63`：`depth > snap_distance` 改为 `depth > max_penetration`，不再容忍 0.1 m / 0.4 m 埋深。

**验收判据**（可量化）：0.1 m 埋深用例不再判合法（`scene-verify` 报错）；两参数分别可配且有越界校验（0 / NaN / 负值 / 超半径均被拒）。

**门禁影响**：tests **+3**（`r3e-character/tests` 2 条：0.1 m 埋深判非法、两参数独立生效；`r3e-doc/tests` 1 条：越界参数被拒）；写点台账 **±0**；invariants **+1**（吸附行程与可接受穿地量不得复用同一参数）；`size_debt` **0**。

**风险与回滚**：`SKIN` 放大一个数量级会改变扫掠贴面行为，"贴障停"距离变大、剩余间隙变大；既有 `ground_spec` 数值断言可能需同批调整。回滚：两参数回默认即恢复，属纯参数回退。

#### F13 —— 几何穿透判据（P1，工作量最大）

**目标**：新增逐帧几何穿透检测——蒙皮关键点（脚底、脚趾、膝、肘、手、武器端点）或骨骼包围体，对地形三角面 + 场景碰撞体做相交，输出命中计数。这是"不穿模"唯一真正的判据；§18.7 的 AABB 中心偏差**降级为位移失配指标**保留，不再充当穿模判据。

**依赖**：F08 + F09（无运行态装配则无真窗口样本；无脚底锚点则关键点口径不定）。

**改动落点**：
- 相交原语：复用 `crates/r3e-physics`（点-三角面、胶囊-三角面、胶囊-AABB；Rapier 后端走真窄相）。
- 检测编排：`crates/r3e-character`；物理端口代码归属 `r3e-physics`，**不塞 `r3e-core`**（`core` 只提供关键点 / 包围体数据）。
- 关节取点：`crates/r3e-core/src/skin.rs` 与 scene 侧骨骼世界位置（`crates/r3e-runtime/src/app.rs:1376-1381` 现有打印口径可复用）。

**验收判据**（可量化）：故意埋脚 / 伸手穿墙用例 ≥ 1 次命中；正常行走 600 帧命中 0 次；命中计数与 `IkStats` 同级可被测试读取。

**门禁影响**：tests **+6**（`r3e-character/tests` 4 条：埋脚命中、穿墙命中、平地正常行走 600 帧 0 命中、地形三角面接缝不误报；`r3e-physics/tests` 2 条：点-三角面与包围体原语单测）；写点台账 **±0**；invariants **+2**（穿模判据必须为几何相交、AABB 中心偏差不得作为穿模判据）；`size_debt` **+1**（新增检测编排文件，控制在 300 行内，超出须拆分）。

**风险与回滚**：误报（关键点落在网格内侧、地形三角面接缝）与性能（每帧关键点 × 三角面）是主要风险，须先包围体粗筛再精测、并限定检测频率；关键点集合直接决定"检出什么"，必须与 F09 / F10 锚点口径一致。回滚：检测器默认关闭、只上报计数，不影响位移管线；删除新增文件即可完全回退。

#### F14 —— 水平滑动与 blocked 语义（P2）

**目标**：扫掠命中后沿切向投影 slide 再前推（当前为贴障停）；太陡 / 下坡场景置 `blocked`。

**依赖**：无（可与 F08 并行）。

**改动落点**：
- `crates/r3e-physics/src/port/character.rs:225-310`：命中后用 `hit.distance - SKIN` 贴停，需补切向投影再前推（限 2~3 次迭代）。
- `crates/r3e-physics/src/port/character.rs:187-212`：坡度裁决早于扫掠，`TooSteep` 原地不走且**不报 `blocked`**，需置位。

**验收判据**（可量化）：45° 斜向贴墙行走位移 > 0 且不卡停（对照当前贴停基线）；陡坡不误报 `blocked`（`grounded` 仍为真）。

**门禁影响**：tests **+3**（`r3e-character/tests` 3 条：斜向贴墙有切向位移、正面撞墙仍停、陡坡 `blocked` 语义）；写点台账 **±0**；invariants **+1**（`TooSteep` 必须置 `blocked`）；`size_debt` **0**。

**风险与回滚**：slide 迭代会改变既有 `blocked_still_grounded`、`terrain_roam` 的停障数值，属行为变更；切向投影在凹角可能反复吸附抖动。回滚：slide 迭代次数置 0 即恢复贴停，单参数回退。

#### F15 —— 计数 → 断言 → HUD 闭环（P2）

> **前置基座已就绪（2026-12-03，§18.7 M6 收口）**：本卡要的"计数 → 断言 → HUD"骨架已在 `crates/r3e-core/src/skin_align.rs` + `crates/r3e-runtime/src/probe.rs` 跑通（阈值常量带判定消费点、采样节拍、违约计数、峰值带骨架名与帧号、每 300 帧标题栏刷新）。**开卡时不要再新建第二套 HUD / 统计基建**，把 F13 穿透计数与 `IK_FOOT_ERROR_LIMIT` 判定挂进 `AlignStats` 同一形状的统计体即可；`app.rs` 处已迁出薄封装，新增探针逻辑写 `probe.rs`，别直接往 `app.rs` 里堆（`size_debt` 上限 2782 行）。

**目标**：`IkStats.clamped` / foot error、F13 穿透计数进运行时断言与 HUD 峰值；`IK_FOOT_ERROR_LIMIT` 由死常量变为判定项。

**依赖**：F13。

**改动落点**：
- `crates/r3e-core/src/anim_ik.rs:69-70`：`IK_FOOT_ERROR_LIMIT = 0.02` 接入判定（当前无引用点）。
- `crates/r3e-core/src/anim_ik.rs:202-228`：`IkStats` 增补 foot error 与穿透命中两类峰值。
- `crates/r3e-runtime/src/app.rs:1376-1381`：`log_anim_probe` 现只打印质心与 `max_deviation`，改为进 HUD 峰值（`app.rs:1493-1502` 同批处理）。

**验收判据**（可量化）：HUD 显示三类计数与峰值；clamped / foot error / 穿透各构造 1 例，超阈值断言失败可复现。

**门禁影响**：tests **+3**（`r3e-runtime/tests` 2 条：HUD 峰值采集、超阈值断言触发；`r3e-core/tests` 1 条：`IK_FOOT_ERROR_LIMIT` 判定生效）；写点台账 **±0**（HUD 计数非命令面写点）；invariants **+1**（有限阈值常量必须至少一个判定消费点，禁止死常量）；`size_debt` **0**。

**风险与回滚**：断言过严会让既有场景在合法误差下失败，阈值须先用 F09 / F13 实测值校准；HUD 峰值统计增加每帧开销。回滚：断言降级为日志告警、HUD 字段关闭。

### 19.1.1 F11–F15 收口记录（2026-12-25）

按卡表依赖顺序 `F12 / F14 → F11 → F13 → F15` 落地，本轮**不改命令/RPC 面、不新增写点**：

- **F12**：`CharacterSpec` / `CharacterConfig` 新增独立 `max_penetration`（默认 0.02 m，校验 `(0, 半径]`，0 / NaN / 负值 / 超半径均拒）；`r3e-doc` 埋深判据由 `depth > snap_distance` 改为 `depth > max_penetration`（0.1 m 埋深必报错）；`skin_width` 沿用 M3 已落地的查询胶囊收缩（宿主默认 10% 半径）。
- **F14**：`r3e-physics/src/port/character.rs` 撞墙后把剩余位移沿障碍切平面投影再前推（最多 2 次迭代），切向比例不归一化（45° 斜撞保留约 0.707 倍速度、正面撞墙趋近 0 → 仍停住）；`TooSteep` 改为原地 + `blocked = true`（按卡面不变量与改动落点，`step_spec` 旧断言同步更新）。测试 6 条落在 `r3e-character/tests`。
- **F11**：`r3e-core` 新增 `anim_ik_support.rs`（拆文件守 800 行门禁），公开 `ground_hit` / `IK_SUPPORT_CONTACT_TOL` 从 `anim_ik` 重导出；`scene/anim_ik.rs` 每帧收集**声明了 physics 的非动态节点**静态支撑盒（动态/普通可视节点/骨骼节点不参与），与地形取最高者（等高优先地形）。`r3e-core/tests/anim_ik_support.rs` 4 条覆盖无地形盒顶、最高面主导（两个方向）、动态盒不算、高于脚底的障碍不算。
- **F13**：`r3e-physics/src/penetration.rs` 提供点-三角面实体（法线按 +Y 朝上、投影在三角形内且低于表面 > 容差才命中）与点-AABB 实体（严格盒内，返回最近面内距）原语，经 `r3e_physics::port` 重导出（守住 `r3e-character` 依赖边）；`r3e-character/src/penetration.rs` 负责粗筛、逐点归并、峰值与最近命中类别统计；`r3e-runtime/src/quality_probe.rs` 以 30 帧节流采样**关节世界位置 + 蒙皮极值顶点（最低/最远）**，地形栅格转三角面、静态碰撞体转 AABB。`r3e-physics/tests` 2 条 + `r3e-character/tests/penetration_spec.rs` 4 条（埋脚、进墙、600 帧平地 0 命中、接缝不误报）。
- **F15**：`IkStats` 增 `max_error` / `foot_error_over_limit` 并接入 `IK_FOOT_ERROR_LIMIT` 判定消费点；`r3e-runtime/src/quality_probe.rs`（从 `probe.rs` 重导出，避免大文件）提供 `AnimQualityHud`（clamped / foot error / 穿透三类计数与峰值）、`hud_line` 与 `assert_clean`；`r3e-core/tests/anim_ik_quality.rs` 1 条 + `r3e-runtime/tests/anim_quality_hud.rs` 2 条。脚本 `anim_ik_stats` 同步暴露 `max_error` / `foot_error_over_limit`。
- **门禁实测**：tests **3707 → 3727**（character 96 / core 1025 / doc 193 / physics 277 / runtime 200 / launcher 25；含样例收尾的 F13 辅助骨过滤单测与启动器伴生脚本单测），`tests_baseline.json` 已回写；`size_debt` **23** 未涨（`probe.rs` 838→拆出 `quality_probe.rs`；`anim_ik.rs` 拆出 `anim_ik_support.rs`）；`invariants` 保持 **48**（F11–F15 的卡面不变量是运行时检测/阈值消费契约，未造空场景校验码，由上述判据测试与 HUD 断言承接）。
- **真资产回归（`assets/anim` GreatSword，资产包本地未入仓）**：新增 `assets/labs/anim_greatsword/anim_greatsword.r3e.json`——无地形、0.5 m 高静态碰撞体顶面 + `GreatSword_Strafe_Walk_F.FBX` 两腿 IK。headless 180 帧实测：脚底探针 2/2 合格、`ground_hit` 不跳过（平台与平地 HUD 相对高度一致，验证 F11 非地形支撑），F13 在 `foot_l` 蒙皮最低顶点检出 0.0129 m 埋入（与脚底探针 0.0129 m 对账一致）。同时暴露真资产既有问题：该骨架/动画在 0.5 m 相对高度下 IK 出现 `clamped 15/30 帧`、foot error 峰值 **0.0504 m**、脚底穿地 **0.0129 m**（HUD 均可见），留作后续 F09/F10 资产标定输入，不属于本批 F11–F15 判据失败。
- **启动器可直接重现的综合样例（2026-12-26）**：`scenes/greatsword_course.r3e.json` + 伴生脚本 `scenes/greatsword_course.rhai`（`scenes/` 是启动器固定扫描目录，列表里显示为手写场景）。Walk（`ground_offset 0.13`）与 Run（`0.22`）两实例并行穿越 16.7° 地形坡 → 三级 0.15 m 台阶 → 3 m 无地形缺口上的静态桥面（F11 支撑盒）→ 轴对齐障碍墙斜向贴墙滑行（F14）；物理代理节点走 `character_create + move_by` 真实 CharacterPort（Rapier）做水平扫掠与滑行，资产根节点按与地形同源的烘焙高度表落位。headless 1200 帧实测：40 个采样点 **clamped 0 / foot error 峰值 0 / 穿透命中 0**、`skipped_no_terrain` 全程 0；滑墙阻挡帧 Walk 34 / Run 26（斜向被切向偏转并绕出墙端），Run 完成 2 圈、Walk 完成 1 圈。同时修掉 F13 把 `ik_foot_root` / `ik_hand_gun` 等辅助骨当作关键点的误报（`key_point_kind` 过滤 `ik_*`，`r3e-runtime` 单测 1 条）；启动器 `spawn_engine` 增补「场景同目录同名 `.rhai` 作为第二位置参数自动传入」（`r3e-launcher` 单测 1 条）。

### 19.2 优先级与依赖图

```
F08 → F09 → F10 → F11          运行态 → 脚底锚点 → 脚掌朝向 → 非地形地面
F08 ┐
    ├→ F13 → F15               几何穿透判据 → 计数 / 断言 / HUD 闭环
F09 ┘
F12  独立                       埋深阈值解耦与 skin width
F14  独立                       水平滑动与 blocked 语义
```

- **最小肉眼可验证闭环 = F08 + F09（判据侧已可判，结论未达标）**：先让真窗口脚本走执行层，再把脚部锚点从脚踝改到脚底，并把贴地判据从「踝目标残差」换成「蒙皮脚底顶点 vs 地形」。2026-12-04 实测：旧判据恒绿而新判据四段坡全红（埋深 0.15 – 0.22 m），说明「脚底不埋」必须靠 F10（脚掌朝向）+ 踝目标高度口径一起收口，不能只靠 F09。
- **P0**：F08、F09（不做则其余空转，或在错误锚点口径上施工）。
- **P1**：F10、F11、F12、F13（F13 工作量最大，其物理原语部分可提前并行）。
- **P2**：F14、F15（体验与闭环；F15 须在 F13 产出计数后才成立）。
- 串行建议：`F08 → F09`（闭环）→ `F12 / F14`（互不依赖，可并行）→ `F10 → F11` → `F13` → `F15`。

### 19.3 门禁预算合计

| 项 | 现状 | 8 卡增量 | 目标 |
|---|---|---|---|
| tests | 2562 | **+30** | **2592** |
| 写点台账 | 256 | **±0**（F08 若新增执行层写入入口则 +1） | 256–257 |
| invariants | 46 | **+9** | **55** |
| `size_debt` | 20 | **+1**（F13 检测编排文件） | **21** |
| `dep_debt` | 0 | 0 | 0 |

tests 增量按 crate 归属：`r3e-character` +13、`r3e-core` +12、`r3e-runtime` +6、`r3e-script` +2、`r3e-physics` +2、`r3e-doc` +1（用例共 36 条，其中 6 条并入既有测试文件不单列，净计 +30）。上表为规划估算，落地以实测覆盖，每卡在同批提交里回填 §17 基线行。

> **已交付实况（F08 + F09，2026-12-04 实测，取代上表"现状"列）**
> tests **2600 → 2623**（净 +23：`r3e-character` +4、`r3e-script` +4、`r3e-core` +6、`r3e-doc` +5、`r3e-physics` +1、`r3e-runtime` +1、其余持平；超规划的原因见 §19 F09「落地记录」的测试增量段与 `xtask/tests_baseline.json` 同批补遗）；invariants **46 → 47**（`anim.ik.sole_anchor` 已登记，余 8 条归 F10–F15）；写点台账 **256 不变**（F08 的 `set_pos` / `move_by` 复用既有位移执行层入口，没有新增第二处直写，故落在预算区间下界而非 257）；`size_debt` **20**、`dep_debt` **0**、回放金标 `385482eb033d2964` 均未变。

invariants 增量归属：位置写入经执行层（F08，已随 F08 落地）、IK 地面目标为脚底口径（F09，已随 F09 落地为 `anim.ik.sole_anchor`）、`ground_normal` 消费者唯一（F10）、IK 地面查询覆盖两类地面（F11）、吸附行程与穿地量不得同参（F12）、穿模判据须为几何相交（F13）、AABB 中心偏差不作穿模判据（F13）、`TooSteep` 必置 `blocked`（F14）、阈值常量必须有判定消费点（F15）。

### 19.4 明确不做（本批范围外）

| 不做项 | 理由 |
|---|---|
| **骨骼级全量物理碰撞体**（每根骨骼一个 collider 进物理世界） | 运行时开销与既有单胶囊控制器架构不兼容；F13 的关键点 / 包围体检测已能给出穿透命中计数，不必把骨骼放进物理求解。 |
| **GPU 深度剖切 / 逐像素穿模检测** | 依赖渲染管线与回读，无法作为可自动化的门禁判据；F13 的解析几何检测可进 CI，优先。 |
| **飞行单位侧向避让** | §18.6 飞行专项（悬停软约束、上下界 clamp、`mode_override`、banking）尚未开工，侧向避让属其后续；本批只解决地面单位的几何穿插。 |

---

## 20. 四足动画资产适配（Akita_IP，F16–F20）

> **依据**：2026-12-02 对 `assets/Animation/Akita_IP.fbx` 与本仓动画 / IK / 碰撞 / 事件 / 回归链路的只读核查（结构化解析 FBX 头与 Connections、逐 clip 统计曲线、逐文件:行号核对）。本节只给可执行卡与判据，不复制核查原始输出。
> **前提判定**：该资产**数据完备但完全未声明化**——全仓对 `akita` 仅命中文件名本身 1 处，无 `.r3e.json`、无骨架 / clip 声明、无场景引用。FBX 导入链路已具备（`crates/r3e-asset/src/importer.rs:32-48` 的 `FbxImporter` + ufbx 0.11.5，`lib.rs:795-873` 自动提取 88 个 clip），**不需要 FBX→glTF 转换**。真正的缺口是四处人形硬绑定：IK 固定「髋→膝→脚踝」三节点两骨、碰撞体只有竖直人形胶囊、动画事件表在 spawn 时一次写死、回归夹具双足硬编码。F16–F20 即为此补齐。
> **状态**：**已拍板，F16 已落地（2026-12-02，本地提交未 push），F17–F20 待开工**。**F16 门禁与真资产证据已于 2026-12-03 独立实跑补齐**（`cargo xtask verify` exit 0 全通过、`cargo xtask check-tests` 2565→2565、`quadruped_asset_smoke --ignored` 1 passed，根位移 clip 由 4 订正为 5），详见 §20.2 F16「落地记录补遗」。五项决策见 §20.7：`D1=B`（F17 直接 3 骨四站点）、`D2=B`（F19 走 `events_by_clip` + `set_anim_events`）、`D3=N 段胶囊`（F18 参数化，默认 3 段 `radius≈0.24`）、`D4=A`（F16 立刻插做）、`D5=A`（只入声明、资产不入仓、双轨取证）。本批卡面、判据与门禁预算已按拍板结论重算。字段口径同 §19。

### 20.1 开工实测真值（2026-12-02 只读打点，开工须用 `--dump-asset` / `--dump-anim` 复核）

> **F16 复核结论（2026-12-02）**：已用 `r3e --dump-asset assets/Animation/Akita_IP.fbx` 与 `r3e --dump-anim assets/Animation/Akita_IP.fbx` 逐项核对，下表每行标「**已实测**」（有 dump 文本直证）/「**已复核**」（无 dump 字段、以源码常量或 FBX 原始字节直证）/「**未重测**」（本卡未取到证据，沿用开工前核查）。**两处差异已就地订正**：bbox X 0.2248 → **0.2249**；体尺表述「4065 顶点 / ~4142 三角」→ 拆角后 **16202 顶点 / 7918 三角**（源 4065 顶点 / 4142 面）。口径提醒：`--dump-asset` **不打印**单位 / 轴字段，`--dump-anim` **不打印** `Root_bone` 单轨幅度（只给「位移最大轨道」），这两项不能声称「dump 实测」，只能走下列替代证据。**补充（2026-12-03）**：`Root_bone` 单轨幅度已用只读离线探针（调 `r3e-asset` 公共 API `AssetLibrary::load` + `AnimTrack.node_path/keys`）实测补齐，见「根位移」行；单位 / 轴仍为「已复核」口径不变。

| 项 | 实测值 | 影响 |
|---|---|---|
| 文件 | **已实测** 24.8 MiB（**25,981,532 B**），mtime **2026-12-02 15:46:27**（`--dump-asset` 首两行一致） | 无资产体积门禁，须在 F20 补观测 |
| 单位 | **已复核**（dump 无此字段）`UnitScaleFactor=100.0` 以 FBX 二进制 `double` 直读确认（属性名偏移 2632，类型标记后 8 字节 = 100.0）→ 厘米建模、ufbx `unit_meters=1.0`，与 `TARGET_UNIT_METERS=1.0`（`crates/r3e-asset/src/lib.rs:51`）一致；侧证：dump 的 AABB 尺寸量级为 0.22 / 0.64 / 0.97 m，若漏乘 100 会得到 22 / 64 / 97 m | **`scale` 取 `[1.0,1.0,1.0]`，禁止照抄 TwinSword 的 `scale: [0.01,0.01,0.01]`**（样板已按 1.0 落定） |
| 轴口径 | **已复核**（dump 无此字段）`+X right / +Y up / +Z front`（`crates/r3e-asset/src/lib.rs:536-550`）；侧证：dump 的 AABB 中狗身高落在 Y（0.6383 m）、体长落在 Z（0.9689 m） | 直视 +Z，与既有资产一致 |
| 骨架 | **已实测** 52 关节（`--dump-asset` 骨骼表 `#0 "Arm_Dog"  52 关节`）；节点 **55**（`--dump-anim` 首行「节点 55 / 网格 1 / 动画栈 88」）= 52 骨 + 3 个非骨节点 | 逐层建节点可复用 `spawn_asset_nodes` 的节点装配段 |
| 主干 | **已实测** FBX 原始名称逐名命中：`Root_bone`、`Spine_base`、`Spine_01`、`Spine_05`、`neck`、`head`、`tail_01`、`tail_05`；`--dump-anim` 的轨道路径亦为 `Arm_Dog/Root_bone/...` | 根唯一，符合「实体是位置权威」口径 |
| 每条腿 | **已实测** 6 站点 / 5 段骨逐名命中：`hip_f.L → thigh_f.L → leg_f.L → shin_f.L → foot_f.L → claws_f.L`（`.R` 与后腿 `_b` 同构；辅助骨 `Helper_foot_b.L/.R`、`Helper_shin_f.L/.R` 亦在 `--dump-anim` 轨道路径中出现） | 三节点两骨 IK 必然有 2 段落在覆盖外，见 F17 |
| 体尺 | **已实测（含订正）** 网格源 4065 顶点 / 4142 面（四边面）→ 导入拆角后 **16202 顶点 / 7918 三角**；AABB min `(-0.1124, -0.0034, -0.5386)`、max `(0.1124, 0.6349, 0.4303)`，尺寸 `X 0.2249 × Y 0.6383 × Z 0.9689` m（原表 X 记 0.2248，差 0.0001，属四舍五入，**已订正为 0.2249**） | 竖直胶囊表达不足，见 F18 |
| clip | **已实测** 88 个 AnimationStack，**全部** `Arm_Dog|` 前缀（88/88 无例外），每片段 53 条轨道；覆盖 `Walk_* / Trot_* / Run_* / Idle_1..5 / Attack_* / Jump_* / Death_* / Hit_* / Crouch_* / Turn_* / Swim_* / Sitting_* / Lie_* / Digging_* / Drink_* / Eat_* / Fall_* / Pissing`；F16 样板点名 `Arm_Dog|Walk_F_IP`（1.00s）/ `Arm_Dog|Trot_F_IP`（0.83s）/ `Arm_Dog|Idle_1`（4.17s）三片段时长已核对 | 全部自动注册进场景，运行期 `set_anim_clip` 可切 |
| 根位移 | **已实测（2026-12-03 离线探针补测，原记「未重测」已解除）**：`--dump-anim` 只输出每片段「位移最大轨道」、不打印 `Root_bone` 单轨幅度，故改用只读离线探针（`r3e-asset` 公共 API：`AssetLibrary::load` → `AnimClip.tracks` 中 `node_path` 末段为 `Root_bone`（实际路径 `Arm_Dog/Root_bone`，`node_index=3`）→ 逐关键帧 `position` 取各分量极差，幅度 = 极差向量长度）逐 clip 统计 88/88。实测 **5 个 clip**（非原记 4 个）`Root_bone` 平移明显非零，按幅度降序：`Arm_Dog\|Attack_trot_IP` **0.82284**（dX 0 / dY 0.00849 / dZ 0.82279，9 关键帧，1.67s）、`Arm_Dog\|Jump_trot_IP` **0.82282**（0 / 0.00632 / 0.82279，9 帧，1.88s）、`Arm_Dog\|Attack_run_IP` **0.80878**（0 / 0.01225 / 0.80869，9 帧，1.88s）、`Arm_Dog\|Jump_run_IP` **0.80870**（0 / 0.00446 / 0.80869，9 帧，1.96s）、`Arm_Dog\|Jump_place` **0.80347**（0 / 0 / 0.80347，6 帧，1.50s）；其余 **83 个 clip 幅度恒 0.00000**（各轨道仅 2 关键帧），88 个 clip 全部带 `Root_bone` 轨道（无轨数 0）。阈值不敏感：`diag > 0.001 / 0.01 / 0.05 / 0.10` 四档命中名单完全相同（均为上述 5 个）。**订正记录**：开工前只读核查漏了 `Jump_run_IP`（其 dZ 0.80869 与 `Attack_run_IP` 同量级），原「仅 4 个」表述作废，以实测 5 个为准；位移方向集中在 **+Z（体长轴，前向）**，与 `+Z front` 轴口径自洽 | 与 M2 后「根位移采样置零、实体推位移」天然一致，不构成新缺口；F20 若需门禁须补一条能打印 `Root_bone` 幅度的 dump（探针逻辑可直接并入，不需另起工具） |
| 循环标记 | **已复核** FBX 不携带循环标志（AnimationStack 无 loop 属性），`anim.looping` 纯属声明字段，需人工判定（`_loop` 后缀可作线索） | F16 样板按循环步态取 `looping=true`；其余片段逐 clip 落表留 F19 |

### 20.2 卡表

#### F16 —— 四足资产接入：打点与声明样板（P0）

**目标**：把 `Akita_IP.fbx` 变成可被场景加载的**动画数据源**——实测单位 / 轴 / 52 骨路径 / 88 clip，产出 `assets/labs/anim_quadruped/quadruped.r3e.json`（`spawn=false`，只作数据源），步态用单实例 + `set_anim_clip` 切换，不重复加载 24.8 MiB。

**依赖**：无（可立即开工）。**F17 依赖本卡产出的链路径口径**。

**改动落点**：
- `assets/labs/anim_quadruped/quadruped.r3e.json`（新建）：样板照 `assets/labs/anim_terrain/anim_terrain.r3e.json` 的 `assets[0]`（`spawn=false`，`anim.clip/looping/fps/events/ik.chains` 字段）。
- 只读参照：`crates/r3e-asset/src/lib.rs:795-873`（`extract_animations`，clip 名 = AnimationStack 名）、`crates/r3e-runtime/src/asset_scene.rs:436-457`（`set_anim_clip` / `set_anim_clip_fade`）。
- `crates/r3e-runtime/src/asset_scene.rs`（`spawn_asset_nodes`）：资产 `library.get(id)` 失败当前是静默 `continue`，**必须改显式告警**（`warn!` + 每资产一次计数，进日志与 HUD；不 panic）。这是 `D5=A`（资产不入仓）的配套前置——资产缺失时不能无声退化成「空场景」，否则 CI 与真机取证都会被误读为通过。
- **禁止**在 `crates/r3e-asset/src/lib.rs` 里加代码：该文件在 `xtask/size_debt.json` 已登记 1859 行（limit 800，只降不涨）。

**取证口径（`D5=A`）**：资产**不入仓**（`assets/Animation/` 已被 `.gitignore:17` 忽略，`git ls-files` 为 0，维持现状，不 `-f` 强加）。取证分轨：① CI / 单测只用**合成轨道**，不依赖 FBX 存在；② 真实 FBX 仅在本地人工跑，产出 `--dump-asset` / `--dump-anim` 文本与真窗口截图，路径与结论回填本节 20.1；③ 任何「已用真实资产覆盖」的表述仅在 ② 完成后才允许使用。声明文件 `quadruped.r3e.json` 入仓，资产本体不入仓，克隆即缺资产——因此缺失告警与「合成轨道兜底」两条必须同批落地。

**验收判据**（可自动化 / 可复现）：
1. `--dump-asset` / `--dump-anim` 输出与本表 20.1 逐项一致（单位、52 骨、88 clip、bbox），数值写回本节；
2. 声明加载后 88 个 clip 全部注册，`set_anim_clip` 在 `Walk_*` / `Trot_*` / `Idle_1_*` 间切换成功且不重建实例；
3. 同一场景内声明两次 `Akita_IP` 不出现 `#1` 后缀的重复实例（单实例口径成立）；
4. **资产缺失告警**：删除 / 重命名 FBX 后加载该声明，必须产生显式告警且计数为 1（不得静默 `continue`、不得 panic）；告警路径与文案写入文档。

**门禁影响**：tests **+3**（`r3e-asset/tests` 1 条：结构计数冒烟（52 骨 / 88 clip / bbox），**不进主测试流**，用 `#[ignore]` 或 feature 隔离，避免 24.8 MiB 拖慢该 crate；`r3e-runtime/tests` 2 条：单实例 + 切 clip 不重复加载、资产缺失显式告警）；写点台账 **±0**；invariants **0**；`size_debt` **0**。

**风险与回滚**：单位照抄 TwinSword 的 0.01 会让狗缩成 1 cm，是本卡最大坑，必须以 dump 实测为准；88 clip × 41976 曲线一次导入的耗时与内存当前**无任何门禁与观测**（首次导入可能数十秒）。回滚：删除 lab 目录即完全回退，无代码改动。

**落地记录（2026-12-02，F16 已交付，本地提交未 push）**

- **打点（判据①）**：`r3e --dump-asset` / `r3e --dump-anim` 双向实测完成，结论已回填 §20.1。实测值：`[AssetId] 1c274998`、容器 `fbx`、网格 1（`Plane.004`）、节点 55、骨骼表 `#0 "Arm_Dog" 52 关节`、动画栈 88、AABB `min(-0.1124,-0.0034,-0.5386) / max(0.1124,0.6349,0.4303)`、尺寸 `0.2249 × 0.6383 × 0.9689` m、源 4065 顶点 / 4142 面 → 拆角后 16202 顶点 / 7918 三角；点名片段 `Arm_Dog|Walk_F_IP` 1.00s / `Arm_Dog|Trot_F_IP` 0.83s / `Arm_Dog|Idle_1` 4.17s，均 53 轨道。**当时未重测项**只有「根位移那 4 个 clip」——`--dump-anim` 不输出 `Root_bone` 单轨幅度，当日如实标注「未重测」而非伪装成实测；该项已于 **2026-12-03 离线探针补测解除**，实测为 **5 个** clip（订正，含 `Jump_run_IP`），逐值见 §20.1「根位移」行与下方补遗。
- **声明（判据②）**：新建 `assets/labs/anim_quadruped/quadruped.r3e.json`，照 `anim_terrain.r3e.json` 的 `assets[0]` 结构：`path: "../../Animation/Akita_IP.fbx"`、`spawn: false`、`scale: [1.0,1.0,1.0]`、`position/rotation` 全 0、`anim.clip: "Arm_Dog|Walk_F_IP"`、`speed: 1.0`、`looping: true`、`time: 0.0`、`play: true`、`fps: 30`；`$comment` 记录体积、scale 依据与事件 / IK 留待后卡。用 `r3e <该声明> --save-scene` 往返验证：exit=0、`物理 0 个`、`assets[0]` 字段保真（`$comment` 被 serde 忽略不影响加载）。
- **缺资产可见性（D5=A 配套前置）**：`crates/r3e-runtime/src/asset_scene.rs` 的 `spawn_asset_nodes()` 内 `library.get(id)` 失败由静默 `continue` 改为：进程级登记簿 `MISSING_ASSETS`（`OnceLock<Mutex<Vec<MissingAsset>>>`，按 `AssetId` 每资产只登记一次）→ 首次 `log::warn!` 打印路径 / id / 恢复办法；函数尾追加一条装配期汇总 `log::warn!`（列出本次跳过条目与累计数）；对外 `missing_asset_count()` / `missing_assets()` 供 HUD 与远端日志取同一份计数。**不 panic、不改函数签名（`xtask/doc_gate.json` 白名单无需改动）、不改其它加载语义**。**口径说明**：仓库当前没有 HUD 渲染层（`ScreenText` / `Document::write` 只是基础设施），所以本卡的可见性落在 `log::warn!` 两条；计数访问器已备好，接 HUD 属于后续卡，不在本卡越界改 UI 通道。同处另加「同路径 + 同变换」声明去重（`HashSet<SpecKey>`，`f32::to_bits` 拼键），使「同一场景声明两次 Akita」落成单实例而非 `#1` 副本；同 FBX 不同变换仍保留既有 `#N` 多实例语义。
- **测试（判据③④）**：共 +3，均不改断言、不 skip。
  - `r3e-runtime`（2 条，落地在 `crates/r3e-runtime/src/asset_scene_tests.rs`（`#[cfg(test)] mod asset_scene_tests`，`lib.rs` 声明）；**不放进 `asset_scene.rs` 本体**是因为该文件 641 行、再加 200 行会被 `xtask lint-size` 的 800 行阈值判超；用合成 3 骨骨架 + 3 clip，不依赖 24.8 MiB 资产）：`asset_scene_tests::declared_twice_keeps_single_instance_and_swaps_clips`（声明两次 → 无 `#N` 副本、`library.len()==1`、clip 注册齐全，`set_anim_clip` 在 `Walk_F_IP→Trot_F_IP→Idle_1` 间切换且 `anim_names().len()==1` 证明未重建实例）；`asset_scene_tests::missing_asset_warns_once_per_asset`（空资产库 + 唯一路径连续装配两次 → 返回 0 节点、不 panic、同路径登记仅 1 条、id 与 `AssetId::from_path` 一致、`missing_asset_count() >= 1`）。
  - `r3e-asset`（1 条，`crates/r3e-asset/tests/quadruped_asset_smoke.rs::akita_quadruped_structure_counts`，`#[ignore]` 隔离、不进主测试流）：真资产结构计数 52 骨 / 55 节点 / 88 clip / 全 `Arm_Dog|` 前缀 / 三片段时长 ±0.02 / bbox ±1e-3 / 16202 顶点 / 7918 三角。手动执行命令：`cargo test -p r3e-asset --test quadruped_asset_smoke -- --ignored --nocapture`。
  - **口径说明（不粉饰）**：判据②③ 的「88 clip 全注册 + `set_anim_clip` 切换」在自动化里跑在**合成资产**上；真实资产的 88 clip 由上面那条 `#[ignore]` 用例与 `--save-scene` 往返取证。原因是 D5=A 不入仓，CI 无 24.8 MiB 资产可用，要给真资产做切换断言就必须带资产进 CI，与本卡决策冲突。
- **门禁**：`xtask/tests_baseline.json` 由 `r3e-asset 69 → 70`、`r3e-runtime 79 → 81`、`total 2562 → 2565`（+3，只增不减，`_comment` 已记更新理由）；`size_debt` 未动（`crates/r3e-asset/src/lib.rs` **零改动**，四足代码全部落在 `r3e-runtime` 与 `assets/labs/`）；命令面 / RPC / invariants 均 0 变更。

**落地记录补遗（2026-12-03 门禁与真资产实跑取证，零功能改动）**

> 目的：F16 交付当日的门禁全绿只存在于提交信息自述，本轮独立复跑取真实退出码与原始输出，并按实测订正 §20.1。除本文件外**无任何代码 / 声明 / 基线改动**。

- **命令① `cargo xtask test`（按要求实跑）：exit code `2`，子命令不存在。** 原始输出 `未知子命令：test`，`xtask` 打印的合法子命令为 `verify / lint-size / check-tests / dep-check / doc-gate / gen-capabilities / invariants / scene-verify`，末尾 `error: process didn't exit successfully: ... xtask.exe test (exit code: 2)`。**结论：本仓从来没有 `cargo xtask test` 入口，任何「xtask test 通过」表述均不成立**；不为其新增子命令（属新增功能，超出本卡范围），等价的完整取证由 ② 承担、单测数门禁由 `check-tests` 承担。
- **命令② `cargo xtask verify`：exit code `0`，末行 `[verify] 全部通过`，无失败项。** 覆盖 11 段，逐段真实统计：
  - `cargo test --workspace`：`test result:` 汇总 **2569 passed / 0 failed / 3 ignored**。其中 2565 条是 18 个 crate 的单测（与基线同数），另 4 条为 doc-tests（`r3e_doc` 2 / `r3e_nav` 1 / `r3e_terrain` 1）；3 条 ignored = `tests\quadruped_asset_smoke.rs` 1 条（本卡 `#[ignore]` 真资产冒烟）+ `xtask` 既有 2 条。
  - `check-tests`：`r3e-asset 70 -> 70`、`r3e-runtime 81 -> 81`、其余 16 个 crate 亦全部相等，合计 `2565 -> 2565`，`[check-tests] ok`。**与 `xtask/tests_baseline.json`（`total 2565` / `r3e-asset 70` / `r3e-runtime 81`）完全一致，基线无需订正。**
  - `replay`：600 帧 / 10 个采样点 / 两次运行哈希一致（`final=385482eb033d2964`）。
  - `lint-size`：扫 500 个 `.rs`，阈值 800 行，债务白名单 20 项，`ok（白名单命中 20 项，全部未上涨）` —— `crates/r3e-asset/src/lib.rs` 仍在白名单内且未上涨。
  - `doc-gate`：500 个 `.rs` / 18 crate / 8 条规则 / 白名单 15 项 / 写点台账 5 crate 256 处，`ok`。
  - `dep-check`：19 crate 规则表、扫 18 个引擎 crate，白名单 0 条（上限 0 条）、违规 0 条，`ok`。
  - `gen-capabilities`：`commands=425 rpc=87 script_only=338 domains=18 invariants=46`，清单与代码一致。
  - `invariants`：`A(登记表)=46 / B(反例测试)=46 / C(能力清单)=46`，三源一致。
  - `scene-verify`：7 个夹具全部符合期望（`overlap_bad/ok`、`floating_bad/ok`、`unreachable_bad/ok`、`character_ramp.r3e.json`）。
- **命令③ `cargo test -p r3e-asset --test quadruped_asset_smoke -- --ignored`：exit code `0`，`1 passed; 0 failed; 0 ignored`。** 原始输出行：`Akita 实测：骨 52 / 节点 55 / clip 88 / bbox [0.2249, 0.6383, 0.9689] / 顶点 16202 / 三角 7918`。前置条件已核：`assets/Animation/Akita_IP.fbx` 存在，`25,981,532 B`，mtime `2026-12-02 15:46:27`。

- **§20.1 逐项核对结论（以本轮真实输出为准）**

| §20.1 项 | 表内记录 | 本次真实输出 | 结论 |
|---|---|---|---|
| 文件 | 25,981,532 B / mtime 2026-12-02 15:46:27 | 冒烟用例读到同一文件，`25981532 B` / `2026/12/2 15:46:27` | ✅ 一致 |
| 单位 / 轴 | `UnitScaleFactor=100` → `scale=1.0`；`+X right / +Y up / +Z front` | 冒烟不读这两字段（`--dump-asset` 亦不打印），仍为「已复核」口径 | ✅ 未变，口径不升格 |
| 骨架 | 52 关节 / 节点 55（52 骨 + 3 非骨） | `骨 52`、`节点 55` | ✅ 一致 |
| clip | 88 个，全部 `Arm_Dog\|` 前缀 | `clip 88`，用例内前缀断言通过 | ✅ 一致 |
| 体尺 | bbox `0.2249 × 0.6383 × 0.9689` m；拆角后 16202 顶点 / 7918 三角 | `bbox [0.2249, 0.6383, 0.9689]`、`顶点 16202`、`三角 7918` | ✅ 一致（含此前 0.2248→0.2249 订正） |
| 主干 / 每条腿 | `Root_bone > Spine_base > Spine_01..05 > neck/head > tail_01..05`；每腿 6 站点 5 骨 | 探针在 88 个 clip 中均命中 `node_path = Arm_Dog/Root_bone`（`node_index=3`），轨道路径 `Arm_Dog/Root_bone/Helper_*` 可见 | ✅ 一致 |
| 根位移 | 原「未重测 / 4 个 clip」 | 探针实测 **5 个 clip** 非零（见下） | ⚠️ **已订正：4 → 5** |
| 循环标记 | FBX 不携带 loop，属声明字段 | 本轮未涉及（F19 范围） | — 不变 |

- **根位移实测名单（补测手段）**：`--dump-anim` 只打印「位移最大轨道」，故在仓库外写只读探针（`r3e-asset` 公共 API，零仓库改动）逐 clip 取 `Root_bone` 轨道的 `position` 极差。**非零 5 个**（降序）：`Attack_trot_IP` 0.82284、`Jump_trot_IP` 0.82282、`Attack_run_IP` 0.80878、`Jump_run_IP` 0.80870、`Jump_place` 0.80347；其余 **83 个 clip 恒 0**；阈值 0.001/0.01/0.05/0.1 四档名单相同。**原「仅 4 个」漏掉 `Jump_run_IP`，已在 §20.1 就地订正并保留订正记录。**
- **本轮结论**：F16 判据①（dump 数值）②③④（声明 / 单实例切 clip / 缺资产告警）在 `9332323` 中已落地，判据①的门禁与真资产自动化证据已于本轮补齐并通过；`tests_baseline.json`（2565 / 70 / 81）经独立实跑确认无需改动；唯一数据订正为根位移 clip 数 4→5。仓库代码 / 声明 / 基线在本轮**零改动**，`assets/Animation/` 未被触碰（`.gitignore` 仍忽略）。

#### F17 —— 四足 IK：爪底锚点与链扩展（P0）

**目标**：让四足 4 条腿的**爪底**贴地。现状三节点两骨 + 直接父子约束（`anim_ik.rs:1,105,110`、`scene/anim_ik.rs:72-74`）在 5 段腿上必然漏 2 段（`foot_*` + `claws_*`），「爪贴地」无锚点。

**拍板口径（`D1=B`）：直接上 3 骨四站点，不做 v1 折叠过渡。** 链结构一次改为「上段 / 中段 / 下段 3 段 + 爪底末端」，末端用绑定位姿推导的「`claws_*` 爪底偏移」而非硬编码 `ground_offset = 0.0`；爪底 pitch 随坡面由末端段解出。理由是折叠口径下爪面天然不随坡面，陡坡必现「爪面翘起」，属于规划期即可判定的不达标路径，先做再改会把一次改模型拆成两次。
- **回退分支（不预设实施，仅保留可退）**：若髋部限位下 3 骨出现无解 / 抖动（判据 3 连续失败），允许临时退到「`foot_*` + `claws_*` 刚性末端 + 踝→爪底偏移」的折叠解，但须在文档标注为**降级态**并登记为已知限制，不得静默替换判据。
- **不做**：完整闭式解（多解情形取「最近解 + 限位钳制」），见 §20.6。

**依赖**：F16（链路径前缀口径必须实测确认：`thigh_f.L` 还是 `Akita_IP/Root_bone/.../thigh_f.L`，`scene/anim_ik.rs:250-276` 的 `resolve_node` 不剥离前缀）；F09（脚底口径的通用化——建议 F09 就把「末端骨骼 + 偏移」做成通用形式，四足直接复用，避免二次改）。

**改动落点**：
- `crates/r3e-core/src/anim_ik.rs:1,105,110`：链结构由「三节点两骨」扩为「末端骨骼 + 末端偏移 + 可选 3 段」；`:51-52` `DEFAULT_IK_GROUND_OFFSET` 改为绑定姿态推导（人形与四足共用推导逻辑，缺省不猜）。
- `crates/r3e-core/src/scene/anim_ik.rs:72-74`（父子链校验）、`:109-115`（目标点构造）、`:151-165`（写回集合）、`:250-276`（路径解析）。
- 行数约束：`anim_ik.rs` 583 行、`scene/anim_ik.rs` 317 行，逼近 800 上限，新增解算须拆到新文件（如 `anim_ik_chain.rs`），**不得撑大既有文件**。

**验收判据**（可量化）：
1. 4 条链同时生效（`anim_ik_chains` 报 4），前腿 / 后腿按 `*_f` / `*_b` 分组统计；
2. 爪底相对地表 `|Δ| < 0.02 m`（沿用 `ramp_accuracy` 2 cm 包络），平地 + 5° / 15° / 30° / 40° 坡面逐档断言；
3. `Trot` 步态 600 帧无爪底持续入地（同足连续 3 帧 `Δ < -0.02 m` 判失败）；
4. **爪底 pitch 随坡面**（`D1=B` 的核心增益，须有断言）：15° / 30° / 40° 坡面上爪底面法线与地表法线夹角 `≤ 8°`，平地 `≤ 3°`；折叠降级态下该判据固定判失败，用于区分有没有真的升到 3 骨；
5. 链路径口径实测记录入文档：错误路径必须显式 `MissingNode`，不允许静默按前缀猜测。

**门禁影响**：tests **+6**（`r3e-core/tests` 6 条：4 链生效、平地爪底 2 cm、四档坡面、Trot 600 帧不入地、爪底 pitch 随坡面、末端偏移可由绑定位姿推导；错误路径 `MissingNode` 并入链条目）；写点台账 **±0**；invariants **+2**（IK 末端锚点必须为爪底 / 脚底口径；链路径解析不得静默回退到前缀猜测）；`size_debt` **+1**（新增链解算文件）。

**风险与回滚**：3 骨四站点在髋部限位下可能无解或解跳变（相邻帧关节角突变，肉眼表现为腿抖），解算须带「最近解 + 限位钳制 + 帧间连续性优先」，判据 3 是唯一能兜住抖动的量化口；爪底偏移由绑定位姿推导依赖 `claws_*` 相对 `foot_*` 的静态关系，若该关系随 clip 变化（爪抓地动作）则只能取首帧绑定位姿，须在文档标注近似。回滚：链声明退回三节点两骨即恢复现状；若只是 3 骨不稳，按上文回退分支退折叠降级态并登记已知限制。

#### F18 —— 四足体尺与碰撞体口径（P1）

**目标**：给四足一套**非人形**碰撞口径，不再靠「加大 radius」蒙混。量化现状代价：竖直胶囊固定 +Y 且硬约束 `height >= 2*radius`（`crates/r3e-character/src/config.rs:15,142-167`、`crates/r3e-physics/src/port/mod.rs:109-134`），要覆盖 0.9689 m 体长须 `radius ≥ 0.4845` → 被逼到 `height ≥ 0.969`，比实际身高 0.6383 m 高 **0.331 m**，横向空出 **0.372 m**（0.4845 − 0.1124）——狗身前后各露 0.165 m 可穿墙、0.7 m 宽通道进不去、贴墙到 0.37 m 就判撞墙；若改按身高取 `radius = 0.319`，则首尾各 0.165 m 落在胶囊外，穿模无判据。

**方案（`D3=N 段参数化`，不引入横向胶囊）**：新增 `body_profile` 声明（取值 `quadruped`），承载**段数 `segments`**（默认 **3**，允许 1..=8）与**段轴间距 `segment_spacing`**，沿 +Z 前后排布 N 段竖直胶囊，每段 `radius` / `height` 独立；Rapier 侧复用现有 `ParryCapsule::new_y` 实例化 N 段（`rapier_backend.rs:623,658`），`builtin_backend` 同口径循环。

Akita 实测口径（`segments=3`，`radius=0.24`，`height=0.64`，`segment_spacing=0.2445`，即段中心 Z = `-0.2445 / 0 / +0.2445`）：
- **贴墙**：`radius 0.24 − 半宽 0.1124 = 0.1276 m ≤ 0.15 m` 判据达成（对照现状单胶囊的 0.37 m）；
- **通道**：横向总宽 `2 × 0.24 = 0.48 m < 0.7 m`，0.7 m 通道可通过；
- **首尾**：末端段覆盖到 `±(0.2445 + 0.24) = ±0.4845 m` = 半体长，首尾露出 ≈ 0（判据 < 0.05 m 达成）；
- **腰缝**：相邻段中心距 `0.2445 m < 2 × radius 0.48 m`，段间恒有重叠，不漏检；
- **`height >= 2*radius`**：`0.64 ≥ 0.48` 仍成立，本口径**不需要**为高度解耦放宽该约束（双截方案之所以被逼到 `height 0.969`，是因为半径被迫承担体长；N 段把体长交给段数与间距后，该冲突自然消失）。`body_profile` 仍必须显式声明，用于表达段数与校验口径。

**依赖**：F12（`max_penetration` 与 `SKIN` 参数拆分落地后，四足参数才有挂点）。

**改动落点**：
- `crates/r3e-character/src/config.rs:15,142-167`（`body_profile`、`segments`、`segment_spacing` 与 N 段校验）、`:82-139`（越界校验风格照抄）。
- `crates/r3e-core/src/character.rs`（`CharacterSpec` 增加 profile / segments 字段）。
- `crates/r3e-physics/src/port/mod.rs:109-134`（多段胶囊的 `support_under` / 底面口径，由单段改为 N 段取最低）、`rapier_backend.rs:623,658`（N 段实例化循环）、`builtin_backend.rs:434-512`（AABB 近似同口径）。

**验收判据**（可量化）：
1. 四足声明（`segments=3`）合法通过，`segments` 越界（0 / 9）被拒；人形声明仍受 `height >= 2*radius` 约束（回归不破）；
2. 0.7 m 宽通道可通过（不误判撞墙）；贴墙间隙 ≤ 0.15 m 才判撞（对照当前 0.37 m）；
3. 首尾露出胶囊外长度 < 0.05 m（前后各测）；
4. 段间不漏检：`segments=2 / 3 / 4` 各跑一次横向 0.3 m 障碍穿越，命中均 ≥ 1 次；`segments=1` 时退化为单胶囊且判据按单段口径断言；
5. `support_under` 在 N 段下取最低段底面，台阶边缘用例不出现「翻越」。

**门禁影响**：tests **+5**（`r3e-character/tests` 3 条：四足 N 段声明合法 + 人形约束不破、`segments` 越界被拒、`segments=1` 退化单胶囊；`r3e-physics/tests` 2 条：N 段底面口径与腰缝不漏检）；写点台账 **±0**；invariants **+1**（非人形碰撞体不得复用人形 `height >= 2*radius` 约束，且段数须与声明一致）；`size_debt` **0**。

**风险与回滚**：N 段在台阶边缘可能「翻越」或抖动（各段分别判 grounded，需按最低段统一）；`support_under` 由单点变 N 点，所有依赖「单一支撑面」的既有断言需复核；段数越多扫掠开销线性上升（`segments=8` 是上限护栏，四足默认 3）；段轴间距若大于 `2*radius` 会出现腰缝漏检，校验层须强制 `segment_spacing <= 2*radius`。回滚：`body_profile` 缺省即人形单胶囊，四足退回 `segments=1` + 加大 radius 的近似口径。

#### F19 —— 四足事件与音频相位（P1）

**目标**：四足要 4 足触地事件（`sfx.paw.fl / fr / bl / br`）且**随步态变化**。现状事件结构本身够用（`{frame,name,payload}`，无枚举、无左右脚硬编码），但事件表在 spawn 时一次性拷进实例、切 clip 不动事件、且无运行期改表命令（`asset_scene.rs:484-496`、`scene/anim.rs:356-371`）——`Walk`→`Trot` 后事件仍是最初那套，落爪相位不同即音效错拍。

**路线（`D2=B`：走 ②，`events_by_clip` + `set_anim_events`）**：
- ② **clip→events 映射表（本批实施）**：`anim.events_by_clip`（键 = clip 名，值 = 该 clip 的事件表），spawn 时按初始 clip 取表；`set_anim_clip` / `set_anim_clip_fade` 切 clip 时**同步换表**，交叉淡入期间按「目标 clip 表 + 源 clip 表」双表并存到淡入结束（避免淡入窗口内事件突然断档或双触发）；新增 `set_anim_events` 命令支持运行期整表替换 / 覆盖当前 clip 表（查询复用既有幅面，不另开命令）。
- ① **声明侧按步态分实例**（零代码，**本批不采用**）：每个步态一份 `assets[]`（`spawn=false`）各自带 `events`。不采用的理由：一个步态一个声明条目 = 88 clip 里每选一个步态就要多一份声明，24.8 MiB 资产按实例重复加载的内存风险无法在文档层兜住，且 `set_anim_clip_fade` 的交叉淡入跨步态时直接失效。保留为「`events_by_clip` 落地前的临时规避手段」，不作为验收路径。

**依赖**：F16（88 clip 与步态筛选、单实例切 clip 复用成立）；`docs/capabilities.json` 三源同步与 `gen-capabilities --check`（`set_anim_events` 新增命令必过该门）。

**改动落点**：
- `crates/r3e-runtime/src/asset_scene.rs:484-496`（spawn 事件表：由「拷贝 `decl.events`」改为「按初始 clip 从 `events_by_clip` 取，缺键回退 `events`」）。
- `crates/r3e-core/src/scene/anim.rs:356-385`（`set_anim_clip` / `set_anim_clip_fade` 切 clip 时同步换表；淡入期双表并存到淡入结束）。
- `crates/r3e-core/src/cmd_spec/anim.rs:466-476`（新增 `set_anim_events` 命令：整表替换 / 按 clip 覆盖）。
- `assets/scene.schema.json:63-78`（新增 `anim.events_by_clip`：`additionalProperties` 为事件数组，键为 clip 名）。
- `docs/capabilities.json` + 生成的 capability 文档（三源一致，`cargo xtask gen-capabilities --check` 必须零漂移）。

**验收判据**（可量化）：
1. `Walk_*` 与 `Trot_*` 各自的事件相位与本步态理论拍一致（walk 4 拍 / trot 对角 2 拍），互不串用；
2. 触地事件帧号与爪底最低点帧的偏差 ≤ 2 帧（逐足统计）；
3. 摘掉 events（含 `events_by_clip` 全缺键）后播放次数为 0（沿用 `anim_audio_events.rs:282-295` 口径）；
4. `gen-capabilities --check` 无漂移，commands / rpc 各 **+1**；`set_anim_events` 落库后再次 `--dump` 可读回同表（幂等）；
5. 交叉淡入跨步态（`Walk_*` → `Trot_*`，0.2 s fade）期间事件既不断档也不双触发：淡入窗口命中次数为「双表并集」，淡入结束后仅剩目标表。

**门禁影响**：tests **+5**（`r3e-runtime/tests` 2 条：两步态相位不串、摘 events 后 0 播放；`r3e-core/tests` 2 条：切 clip 换表、`set_anim_events` 运行期改表；`r3e-doc/tests` 1 条：`events_by_clip` schema 校验）。写点台账 **±0**；invariants **+1**（事件表必须与当前 clip 匹配）；commands / rpc **各 +1**；`size_debt` **0**。

**风险与回滚**：`events_by_clip` 把「一份事件表」变成「N 份」，声明体积与校验面同步上升，缺键回退必须显式（不得静默成空表，否则音效无声且无判据）；交叉淡入双表并存容易出现同帧双触发，须按「源表仅保留未在目标表出现的 name」去重；`set_anim_events` 是运行期写入口，须限制只能改事件表、不得改 clip / 骨架（越权须显式拒绝）；命令面新增会牵动 `capabilities.json` 三源，漏同步即门禁红。回滚：删除 `events_by_clip` 字段与 `set_anim_events` 命令，退回单套事件表（现状），音效错拍记为已知限制。

#### F20 —— 四足回归夹具与门禁登记（收口）

**目标**：把四足纳入回归，阻断「能加载但一跑就穿地 / 音效错拍」的退化。含四件事：① 新 lab 场景与脚本；② core 四足判据；③ runtime 音频按足位分组计数（**`left.abs_diff(right) <= 1` 在四足不成立**，对角小跑同侧两足同相位、左右差可达 2）；④ 门禁登记与资产体积 / 导入耗时观测。

**依赖**：F16、F17、F19，以及 F08（运行态装配）、F09（脚底口径）、F11（非地形地面）、**F13（几何穿透判据）**——判据 2 的「0 穿透」必须等 F13。

**改动落点**：
- `assets/labs/anim_quadruped/scripts/quadruped_walk.rhai`（新建，照 `assets/labs/anim_terrain/scripts/walk.rhai:22-32,34-42,52-55,63-64` 改写：4 足名 `foot_f.L/R`、`foot_b.L/R`；4 事件 `sfx.paw.*`；HUD「爪底…(±1)」；4 链计数）。
- `crates/r3e-core/tests/quadruped_regression.rs`（新建，勿撑大已 618 行的 `anim_regression.rs`）：四足步态**合成轨道**（`anim_regression.rs:15` 已明确真实 FBX 轨道无法在单测导入），数据结构由 `foot_y Vec<[f32;2]>` / `for leg in 0..2` 扩为 `[f32;4]` / `0..4`（对应 `anim_regression.rs:401-405,422,479` 的双足口径）。
- `crates/r3e-runtime/tests/anim_audio_events.rs:228,242,256-280`：前缀匹配扩 `sfx.paw.`，左右差断言改为按足位分组计数。
- `xtask/tests_baseline.json`（同步登记）、`xtask/size_debt.json`（新文件不涨基数）。

**验收判据**（可自动化）：
1. 四足三判据全绿：4 足爪底相对地表 2 cm 包络、触地事件帧与爪底最低点对齐（±2 帧）、同 dt 序列逐位可复现；
2. 行走 600 帧几何穿透命中 0；故意埋爪用例命中 ≥ 1（接 F13 检测器）；
3. 音频：4 足各自计数 > 0，对角 / 同侧分组满足步态理论（trot 对角同步、walk 四拍依次），摘 events 后 0；
4. 门禁：`tests_baseline` 上调后 `cargo xtask verify`（含 `check-tests` 单测数比对）与 `gen-capabilities --check` 全绿；资产体积（25,981,532 B）与首次导入耗时进观测（**只 warn 不拦**，本批不引入新硬门禁）。**注（2026-12-03 实测）**：本仓 `xtask` **没有** `test` 子命令（`cargo xtask test` 直接 exit 2「未知子命令」），本条原文写的 `cargo xtask test` 作废，以 `cargo xtask verify` + `cargo xtask check-tests` 为准；
5. **双轨取证登记（`D5=A`）**：CI 轨 = 纯合成轨道，`assets/Animation/` 缺失时全绿（缺资产告警由 F16 判据 4 兜住）；本地轨 = 真实 FBX 人工跑 `--dump-asset` / `--dump-anim` + 真窗口截图，产物落 `docs/m2/evidence/quadruped/`（不入仓或按仓库既有证据惯例处理），路径与本轮结论回填 §20.1；两条轨的结论必须分别陈述，禁止把合成轨道绿灯表述为「真实资产已验证」。

**门禁影响**：tests **+6**（`r3e-core` 4 条四足判据 + `r3e-runtime` 2 条音频分组）；写点台账 **±0**；invariants **+1**（四足回归必须覆盖 4 足而非 2 足，防止双足夹具代跑四足）；`size_debt` **0**（`anim_regression.rs` 与 `r3e-asset/src/lib.rs` 均不碰）。

**风险与回滚**：单测无法导入真实 24.8 MiB FBX，四足判据全部基于合成轨道，真实资产的骨骼路径 / 相位差异只能靠真窗口肉眼与 `--dump` 对照——须如实标注这一证据缺口，不得宣称「已用真实资产覆盖」；合成步态规格若写错，判据全绿也无效。回滚：新 lab 与新测试文件删除即完全回退。

### 20.3 与 F08–F15 的交叉点

| 交叉 | 处置 |
|---|---|
| F09 脚底口径 vs F17 爪底口径 | **同一抽象**：统一为「末端骨骼 + 末端偏移」。F09 落地时就按通用形式实现，F17 只提供四足的偏移推导，避免二次改。 |
| F11 非地形地面查询 | 四足上下台阶是常态，F11 对四足是前置而非增强，**对四足视为 P0**（F20 判据 1 会用到）。 |
| F12 埋深阈值 / skin width | F18 的前置；参数拆分先落地，四足体尺才有挂点。 |
| F13 几何穿透判据 | F20 判据 2 的前置；四足关键点须扩 `claws_f/b`、尾尖、耳，否则狗身中段穿墙不检出。 |
| F14 水平滑动 | 四足「单点滑动体」问题更重（无支撑多边形），本批只做 slide 不做步态，沿用 F14 结论即可。 |
| F10 爪 pitch 校正 vs F17 三骨口径（`D1=B` 联动） | F10 的 pitch 校正落点必须改到**末端 `claws_*`**：3 骨链里 `foot_*` 是中间站点而非末端，若 F10 仍按「踝 / 脚踝」挂点，F17 落地后校正会打到中间关节、表现为爪面反翘。F10 开工时即按末端挂点实现。 |
| F19 命令面 vs capabilities 三源（`D2=B` 联动） | `set_anim_events` 是本批**唯一新增命令**，`docs/capabilities.json`、生成文档与 `gen-capabilities --check` 须与代码同批，漏同步即门禁红；F08–F15 批次不得预先占用该命令名。 |

### 20.4 优先级与依赖图

```
F16 ──→ F17 ──┐
  └──→ F19 ───┼→ F20
F12 ──→ F18 ──┘
F08 + F09 + F11 + F13 ──→ F20 判据前置
F10（末端挂点口径）──→ F17 不返工
```

- **排期口径（`D4=A`）**：**F16 立刻插做**（不等 F08–F15 排队），其余按依赖与前置落地顺序排队；F16 无代码依赖（只读打点 + 声明样板 + 缺失告警），是唯一可以零前置启动的卡。
- **P0**：F16、F17（不声明化无从谈起；不修爪底锚点则四足一跑即穿地）。
- **P1**：F18、F19。
- **收口**：F20（依赖 F08 / F09 / F11 / F13 全部落地）。
- 建议串行：`F16 → F17` 连续做（F17 依赖 F16 的链路径实测口径），`F18` 等 F12 后插入，`F19` 等 F16 后即可做（`D2=B` 走代码路线，不再有「纯资产提前做」的捷径），`F20` 最后收口。

### 20.5 门禁预算合计

| 项 | F08–F15 后 | 四足 5 卡增量（按拍板口径） | 目标 |
|---|---|---|---|
| tests | 2592 | **+25** | **2617** |
| 写点台账 | 256–257 | **±0** | 256–257 |
| invariants | 55 | **+5** | **60** |
| `size_debt` | 21 | **+1**（F17 链解算新文件） | **22** |
| `dep_debt` | 0 | 0 | 0 |
| commands / rpc | 428 / 90（M4 收口后实测；本节初稿按 425 / 87 估） | **+1 / +1**（`D2=B`：`set_anim_events`） | **429 / 91** |

增量构成（逐卡，已按 `D1=B` / `D2=B` / `D3=N 段` / `D5=A` 重算，相对原草案的变化：F16 2→3（补缺资产告警）、F18 4→5（补 `segments` 参数化与退化用例）、F19 由「① 2 条」改为「② 5 条」）：

| 卡 | tests | invariants | 变化原因 |
|---|---|---|---|
| F16 | +3 | 0 | 新增「资产缺失必须显式告警」（`D5=A` 配套），原静默 `continue` 不得保留 |
| F17 | +6 | +2 | 保持；判据新增「爪底 pitch 随坡面」，计入原 6 条内（`D1=B`） |
| F18 | +5 | +1 | 新增 `segments` 越界拒绝、`segments=1` 退化用例（`D3`） |
| F19 | +5 | +1 | 走 ② 而非 ①（`D2=B`），并新增淡入双表判据 |
| F20 | +6 | +1 | 保持 |
| **合计** | **+25** | **+5** | commands / rpc 各 +1 |

tests 增量按 crate 归属：`r3e-core` **+12**（F17 六 + F19 二 + F20 四）、`r3e-runtime` **+6**（F16 二 + F19 二 + F20 二）、`r3e-character` **+3**、`r3e-physics` **+2**、`r3e-asset` **+1**（隔离冒烟，不进主测试流）、`r3e-doc` **+1**（schema）。上表为规划估算，落地以实测覆盖，每卡同批回填 §17 基线行。

### 20.6 明确不做（四足批范围外）

| 不做项 | 理由 |
|---|---|
| **四足步态物理**（支撑多边形、对角小跑动力学、脚滑抑制、抓地力） | 属 locomotion 层，与本批「资产可加载、爪底贴地、事件对齐」不同层；当前执行模型是单点滑动体，做步态须重写执行层。 |
| **横向 / 定向胶囊与通用多段碰撞体**（段轴可倾斜、可随体表法线取向） | 体形表达级改造，牵动 Rapier 与 Builtin 两后端的扫掠、贴障、坡面包络全部路径；F18 的 **N 段竖直胶囊**（沿 +Z 排布、段截面仍为圆、段轴固定 +Y）已能消掉「0.7 m 通道」「贴墙 0.37 m 误判」「首尾各露 0.165 m」三个量化缺陷，**不做**段轴倾斜。 |
| **3 骨 IK 的完整闭式解** | F17 按 `D1=B` 直接做四站点解算 + 限位钳制 + 帧间连续性，多解情形取最近解；犬类前腿（肩-肘-腕）多解情形下闭式解收益不高。 |
| **四足 ragdoll / 游泳位移 / 挖掘交互** | 88 clip 中 `Swim_* / Digging_* / Drink_* / Eat_*` 只保证**数据可播**，不做水中与交互位移语义。 |
| **资产体积硬门禁** | 本批只在 F20 加观测（warn），不引入会拦 CI 的新阈值——25.98 MiB / 41976 曲线首次导入耗时尚无基线，先观测再定阈值。 |

### 20.7 决策记录（2026-12-02 拍板）

用户按编号给出结论：`D1=B; D2=B; D3=改 N 段; D4=A; D5=A`。本节为本批唯一决策权威，卡面与预算已按此重算（见 §20.5）。

| 编号 | 议题 | 可选 | **拍板** | 落回位置 | 代价 / 连带 |
|---|---|---|---|---|---|
| D1 | F17 IK 深度 | A 先折叠后升 3 骨 / B 直接 3 骨 | **B：直接 3 骨四站点** | F17 目标与判据 4、风险段 | 无 tests 增量变化（+6 不变）；须一次改 `anim_ik` 链结构，保留折叠降级分支 |
| D2 | F19 事件换表机制 | A 按步态分实例 / B `events_by_clip` + 命令 | **B** | F19 路线、改动落点、判据 4–5 | commands/rpc **+1/+1**、invariants +1、`capabilities.json` 三源同批 |
| D3 | F18 碰撞体口径 | A 双截 / B 按身高单胶囊 / 改 N 段 | **改 N 段（默认 3 段，`radius≈0.24`）** | F18 方案与实测口径 | tests 4→**5**；新增 `segments` / `segment_spacing` 字段与 `<= 2*radius` 校验 |
| D4 | 四足批次排序 | A F16 立刻插做 / B 排在 F08–F15 之后 | **A** | §20.4 排期口径 | F16 零前置启动，F17 紧随；F18 待 F12、F20 待 F08/F09/F11/F13 |
| D5 | 资产与 CI 取证等级 | A 只入声明不入资产、双轨取证 / B 资产入仓、CI 跑真资产 | **A** | F16 取证口径与判据 4、F20 判据 5 | 必须补「缺资产显式告警」；任何「真实资产已验证」表述须待本地人工取证完成 |

**拍板后的预算净变化**（相对本节初稿）：tests 2612 → **2617**（+5：F16 +1、F18 +1、F19 由 2 变 5 累计 +3）；commands/rpc 425/87 → **426/88**（该预算按本节初稿基数估；M4 收口后实测基数为 **428/90**，故 F19 落地后实际应为 **429/91**，见 §18.6 能力面读数）；invariants 60、`size_debt` 22 不变。

**遗留风险（拍板未消解，须在开工时继续盯）**：① `D1=B` 的 3 骨解在髋部限位下可能无解或抖，唯一量化兜底是 F17 判据 3（600 帧连续入地）；② `D2=B` 的淡入双表去重逻辑没有现成参照实现；③ `D3=N 段` 与 Rapier 多胶囊 `support_under` 的「最低段」口径需与既有单支撑面断言对齐；④ `D5=A` 决定 CI 永远看不到真实 FBX，真实资产的骨骼路径 / 相位差异只能靠本地人工，证据等级必须如实陈述。

*§20 为四足专项拍板稿：`D1`–`D5` 已于 2026-12-02 拍板并回填卡面与预算（§20.7）；F16 按 `D4=A` 立刻插做，后续卡按依赖排队，每卡的规划稿与代码同批本地提交、不 push。*
*（内容由AI生成，仅供参考）*
*（内容由AI生成，仅供参考）*
