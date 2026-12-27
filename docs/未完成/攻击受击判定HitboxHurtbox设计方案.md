# 攻击受击判定 Hitbox / Hurtbox 设计方案（方案稿 v2）

- 状态：**方案稿 v2（2026-12-27，待拍板；在 v1 基础上补齐「承接碰撞频道」与「耐久 / 被击中数 / 肉质 / 克制属性」数据层）**
- 前置基线：P0.5–P4（含多视图）、C15（骨骼姿态端口 + 骨骼级接触）已收口，`cargo xtask verify` 全绿，回放金标 `385482eb033d2964` 未漂；当前只有移动碰撞接触，没有攻击命中/受击判定。
- 相关文档：[动作运动模板外部接口契约.md](动作运动模板外部接口契约.md)（C17 延后项、§6 频道模型 C20/C21/C22/C23、§7.6 骨骼姿态端口 C15）、[动作游戏运动模板模块方案.md](动作游戏运动模板模块方案.md)、[GreatSword角色控制器规范工程方案.md](GreatSword角色控制器规范工程方案.md)
- 本文档定位：给出可直接排期实施的设计，不改动 P1–P4 已冻结的 `MotionSpec` / `MotionCommand` / `MotionOutput` / `ActionMotionHost` 公开面；新增能力默认关闭（无 actor 绑定 combat 不执行任何判定），不影响既有场景与回放金标。

### v1 → v2 变更摘要（拍板时重点看这几条）

1. **频道承接**（H7 修订）：不再另建频道空间，完全复用场景 `ChannelRegistry` / `ChannelMask`；战斗命中资格**默认继承** actor 的生效频道（运动 `active_channels` → 场景节点 `Node.channels` → `"default"`），可用 `combat_channel` 或 per-hitbox/per-hurtbox `channels` 覆盖。频道切换（含规则/notify 临时频道）同帧反映到命中资格，与移动碰撞/光学视野共享同一套频道名。
2. **数据层新增**（H10–H14）：
   - **耐久度**：模板声明通用 `resources[]`（max/initial/min/regen），hitbox `cost` 在命中时消耗攻击侧资源，hurtbox `durability` 吸收/扣减目标侧资源并可自动破坏部位；引擎只做确定性数值原语，不做装备/养成系统。
   - **被击中数**：区分「攻击实例命中台账」（已有 `HitLedger` / `max_hits_per_target` / `rehit_interval`）与「目标累计统计」（`HitCounters`：总被击数、按部位/标签/伤害类型/攻击者分类、连段计数、造成命中数）。
   - **肉质（hitzone）**：hurtbox 按 `damage_type` 查倍率表，未命中键回退默认 1.0。
   - **克制属性（affinity）**：hitbox `element` 与目标克制表（actor 级 + hurtbox 可覆盖）查倍率，缺省 1.0。
   - 伤害结果以**因子分解**形式进入 `HitEvent`（`base_damage` / `hurtbox_multiplier` / `hitzone_multiplier` / `affinity_multiplier` / `outgoing_scale` / `raw_damage` / `absorbed_damage` / `damage`），公式由引擎确定性计算，玩法解释归脚本。
3. **事件扩展**：`combat_events()` 从单一 `HitEvent` 扩展为带 `kind` 的事件流：`hit`、`resource_changed`、`hurtbox_broken`、`hitbox_disabled`；同帧顺序固定。
4. **骨骼/挂点绑定**：`attach` 字段在 H0 即校验 `root | bone:<name> | socket:<name>`；H1 核心接受 `PoseSnapshot`，H2 runtime 复用 C15 `ScenePosePort` 接线；骨骼/挂点缺失时**跳过该体积并计数**，不静默退化到 root。
5. 伤害语义收紧：`normal` 明确为**击退方向**（攻击者指向目标，水平单位向量）；耐久吸收后 `damage` 才是建议扣血值。
6. 其余（帧末统一结算、扫掠、台账、确定性、默认关闭、不写 Scene/StateHash）沿用 v1。

---

## 0. 一句话

在运动模板之外新增独立的纯数据/纯计算战斗判定层 `r3e-combat`：攻击动作按时间窗激活 **Hitbox**，目标 **Hurtbox** 按部位提供可受击体积与肉质/克制表；引擎在每帧运动结算后按确定性顺序做扫掠相交检测，产出结构化战斗事件（命中、资源/耐久变化、部位破坏）。频道过滤直接承接既有碰撞频道语义（同一 `ChannelRegistry` 位空间、同频道 = 交集非空、`"*"` = ALL），默认跟随 actor 生效碰撞频道；命中后 HP、死亡、硬直、击退、动画由脚本/上层消费，判定层只负责确定性判定与通用数值原语（因子分解、耐久资源、累计被击数）。

---

## 1. 待拍板决策（建议项为推荐）

| 编号 | 决策 | 建议 | 理由 / 备选 |
|---|---|---|---|
| H1 | 代码归属 | **新建 `r3e-combat` crate**（只依赖 `r3e-core` + `glam`/`serde`/`schemars`），core 增加 `CombatHost` trait，runtime 注入实现 | 独立于运动模板，不改 P1–P4 冻结字段；不依赖 `r3e-physics`/Rapier、不依赖 render/asset；备选：塞进 `r3e-action-motion`，会让运动模板 schema 膨胀 |
| H2 | 数据来源 | **独立 `assets/combat/<id>.json`**，runtime 装配层像扫描 `assets/motion/*.json` 一样扫描注册；脚本按名字绑定 `combat_create(actor, "greatsword_hero")` | 判定帧窗、部位形状、肉质/克制/耐久与运动数值分开演进；备选：模板内嵌 `combat` 字段，需改 `MotionSpec` |
| H3 | 判定帧序 | **每帧运动步进完成后统一解析**，actor 按名字升序处理 | 同帧位置一致、与脚本调用顺序无关、可复现；备选：每个 actor `motion_step` 时立即判定，依赖步进顺序且后步进目标位置滞后一帧 |
| H4 | 连续检测 | **默认开启扫掠（swept）**：上一帧体积到当前帧体积的保守扫掠体 + 当前帧目标 Hurtbox | 防高速挥砍/冲刺漏判；可逐 Hitbox `sweep:false` 退回离散重叠；不做精确 TOI，保守且确定 |
| H5 | 绑定空间 | `attach: "root"`（默认）**或** `"bone:<name>"` / `"socket:<name>"`；H1 核心接受 `PoseSnapshot`，H2 runtime 用 C15 `ScenePosePort` 注入；缺失骨骼/挂点**跳过该体积并计数**，不回退 root | C15 已交付 `SkeletonPosePort` / `PoseSnapshot`；root 空间用 `feet + facing_deg` 与运动模板一致；骨骼/挂点用快照世界矩阵。备选：MVP 仅 root，骨骼挂点留 H4（会拖后武器判定精度） |
| H6 | 判定职责 | **引擎只产出事件**，不内置 HP、死亡、硬直、命中停顿、装备/养成系统 | 数据/表现分离；脚本用现有 `motion_push_external` / `motion_request_action` / 动画事件消费；引擎只提供因子分解、耐久资源与累计计数等通用原语 |
| H7 | 频道承接（v2 修订） | **复用 `ChannelRegistry` / `ChannelMask`，不另建频道空间；默认继承 actor 生效碰撞频道**。优先级：per-volume `channels` 显式字段 > `combat_channel` 覆盖 > 运动 `active_channels`（`MotionOutput.channels`） > 场景 `Node.channels` > `["default"]`。`"*"` = ALL；`交集非空` 才可命中 | 满足「承接之前碰撞 channel」：同一频道名在看/走/打三处一致；切频道（`motion_set_channels` / 规则 / notify）同帧改变命中资格；需要战斗独立频道时只需模板写死 `channels` 或调 `combat_channel`。备选：战斗完全独立频道（不继承，易与移动/视野脱节） |
| H8 | 事件消费时机 | 默认 runtime 在脚本 `on_update` 结束后的**帧末统一解析**，事件缓存，脚本下一帧 `combat_events()` 读取；另提供显式 `combat_resolve(dt)` 供同帧消费 | 自动模式与脚本调用顺序无关、最稳；显式模式在脚本已步进完所有 actor 后调用，同帧返回且按帧号去重 |
| H9 | 调试可视化 | 脚本可查 `combat_debug_boxes()` 返回世界空间体积快照；渲染器调试线框后续按需加，不进本期硬依赖 | 判定层不依赖 `r3e-render`；首期用单测/脚本断言与 headless 统计验证 |
| H10 | 数据层形态 | 引擎提供**通用数值原语**（资源池/耐久、累计计数、倍率表查表），不实现具体 RPG 规则；数值、公式权重、触发响应归模板 JSON + 脚本 | 避免把某款游戏规则写死进引擎；模板可被不同项目复用；后续加规则不改核心 |
| H11 | 耐久度模型 | 模板 `resources[]` 声明资源池；hitbox `cost` 命中扣攻击侧资源（可 `disable_when_depleted` 使 hitbox 失效）；hurtbox `durability { resource, mode: "absorb"\|"threshold", amount?, disable_on_depleted }` 命中扣目标侧资源，耗尽可自动禁用该 hurtbox 并发出 `hurtbox_broken` | 同时覆盖武器/装备耐久（攻击侧）与护盾/护甲/可破坏部位（目标侧）；被抑制/被聚合丢弃的候选不扣耐久，挥空不扣；脚本可用 `combat_set_resource` 注入/修复/回写存档 |
| H12 | 肉质与克制（v2 新增） | hitbox 增 `damage_type`（缺省 `"default"`）与 `element`（可空）；hurtbox 增 `hitzones: { damage_type: 倍率 }`（缺省 1.0）；`CombatSpec` 根增 `affinities: { element: 倍率 }`（hurtbox 可覆盖）。倍率由字符串查表，不设中心枚举 | 肉质常按部位（head/body/tail），克制常按种族/属性（火/冰/斩），拆成 hurtbox 级 + actor 级两级表；倍率区间 `[0, 8]`，未知键默认 1.0，可被脚本通过 `combat_state`/事件读到分解因子 |
| H13 | 被击中数（v2 新增） | 判定台账（攻击实例 `max_hits_per_target`/`rehit_interval`）保持不变；新增 actor 级 `HitCounters`：`received_total`、按 hurtbox/tag/damage_type/attacker 分类计数、`dealt_total`、`combo_hits` + `combo_timer`（`combo_window_sec` 默认 0 = 不启用连段）、`last_hit_frame`。每次有效命中更新，`target_received_total` / `target_combo_hits` 写入 `HitEvent`（含本次） | 把「一次攻击最多打几下」（判定）=「目标累计挨了几下 / 连击数」（数据统计）拆开；分类计数供 HUD/成就/受击阶段/肉盾碎裂阈值脚本使用；`combat_reset_counters` 可重置 |
| H14 | 状态与回放 | Combat 运行态（资源、累计计数、部位开关、无敌、台账）全部在 `CombatWorld` 内存中、确定性、不写 Scene/`StateHash`；提供只读查询/调试；跨场景持久化用脚本读 `combat_counters`/`combat_state` 回写上层存档，再绑定后 `combat_set_resource` 注入；快照导出/导入（`combat_export_state`/`combat_import_state`）作为 H4 可选 | 既有回放金标零影响；若未来需要战斗回放/回滚，`HitEvent`/状态为纯数据可序列化，接口已预留 |
| H15 | 判定层与物理关系 | 战斗体积**不进入物理世界**，不创建刚体/碰撞体，不阻挡移动，不参与地面/墙/传感器；只读 C15 姿态端口；物理 `collision` 门类（`solid`/`channel`/`sensor`/`none`）与战斗命中资格正交，但共享 `Node.channels` 与同一注册表 | 保持分层与确定性；`greatsword_verify` 可同时验证「切红频道后红门变阻挡 + 红目标可命中」 |

---

## 2. 概念与边界

### 2.1 定义

- **Hitbox（攻击判定体）**：归属于攻击者（attacker），只在动作的指定时间窗内生效（或脚本显式激活），描述「这一击用多大、在哪里的体积、什么伤害类型与元素、基础威力、由哪件武器/资源买单」。
- **Hurtbox（受击判定体）**：归属于目标（target），按部位（身体/头/护盾/武器等）定义若干体积、优先级、受击倍率、肉质表、可选耐久资源，描述「哪里可以被命中、不同伤害打上去倍率多少、这一层护盾还有多少耐久」。
- **命中事件 `HitEvent`**：一次 `attacker hitbox × target hurtbox` 成功判定的结果，含命中点/击退方向/因子分解/最终伤害/累计计数，是引擎交给玩法脚本的主产物。
- **资源事件 `ResourceEvent`**：耐久/资源池变化（命中消耗、命中吸收、脚本修改）；耗尽时派生 `hurtbox_broken` / `hitbox_disabled` 通知事件。
- **Hit Group（命中组）**：同一次逻辑攻击的分组 id；用于同帧多 hitbox 聚合与「每目标只命中一次 / 多段命中间隔 / 最大次数」台账。
- **Effective Channel（生效战斗频道）**：按 H7 优先级解析出的命中资格频道掩码，与移动碰撞/光学视野同一 `ChannelRegistry`。

### 2.2 明确不做的事

1. **不进入物理世界**：不创建 Rapier 刚体/碰撞体，不阻挡角色移动，不参与地面/墙/传感器/MoveOutcome；攻击判定是纯几何查询（H15）。
2. **不直接改变移动状态**：命中后击退/浮空/受击位移由脚本 `motion_push_external` 或 `motion_request_action` 完成；判定层只给命中点/击退方向/因子。
3. **不内置 HP/死亡/硬直/装备养成**：`damage` 是建议值；`payload` 不解释；耐久资源、累计计数是通用原语，是否扣血/播动画/掉装备归脚本。
4. **不解析动画资产**：体积变换只来自根姿态（`feet` + `facing_deg`）或 C15 `PoseSnapshot` 的骨骼/挂点世界矩阵。
5. **不做网络回滚/延迟补偿**：只保证单机确定性。
6. **不改既有回放金标**：无绑定 combat actor 时不执行任何判定；既有场景脚本与 `StateHash` 不变。
7. **不做跨场景存档/经济系统**：持久化由上层注入/回写（H14）。

---

## 3. 总体数据流与帧序

```
脚本 on_update(frame N)
  ├─ motion_step(attacker/target ...)      // 现有运动模板结算（含频道/动作/属性输出）
  ├─ combat_create / combat_channel / combat_activate / combat_hurtbox / combat_set_resource ...
  └─ (可选) combat_resolve(dt)             // 高级：同帧拿到本帧事件
── 脚本 on_update 结束 ──
runtime 帧末 post_update 钩子
  ├─ 按 actor 名升序收集 CombatActorSnapshot：
  │    root（feet + facing_deg）、pose（PoseSnapshot，bone/socket attach 用）
  │    active_action / action.elapsed / duration / cancelled / finished
  │    生效频道来源（combat 覆盖 → motion active_channels → node.channels → default）
  │    attributes_eff.outgoing_scale（属性模型启用时；否则 1.0）
  │    hurtbox 启用表（模板初始 + 运行期开关 + 耐久耗尽破坏）
  │    resources 当前值、HitCounters、HitLedger
  ├─ CombatWorld.resolve_frame(dt, snapshots) -> Vec<CombatEvent>
  │    1) 动作实例变更（切换/取消/结束/teleport）清命中台账与显式激活
  │    2) 每 actor：combo_timer -= dt；resource regen；构建帧初快照
  │    3) 逐 attacker 计算本帧生效 hitbox（动作时间窗 ∪ 显式激活）
  │    4) 逐目标候选 hurtbox 做 broadphase(AABB) → sweep/重叠窄相
  │    5) 自伤/频道/无敌/部位禁用/台账过滤
  │    6) 每 (attacker, target, group) 聚合选优，稳定排序
  │    7) 逐个命中：算因子分解 → 扣攻击侧 cost → 目标耐久吸收/扣减
  │       → 更新累计计数 → 写台账 → 事件入列（命中 + 资源变化 + 破坏通知）
  └─ 同步节点/渲染照旧（Combat 不改场景）
脚本 on_update(frame N+1)
  └─ events = combat_events()              // 读取上一帧事件（含 kind）
```

### 3.1 时间窗口径（必须精确实现）

- 动作绑定型 Hitbox 的时间窗 `window: [start, end)` 使用**开区间右端**（`start <= t < end`），避免在 `start/end` 相同边界重复触发；`t` 为该动作的 `elapsed`（秒，来自 `MotionOutput.action.elapsed`）。
- 若一次 `dt` 跨过整个窗口（例如 `dt=0.033`，窗口 `[0.250, 0.260)`），只要 `[prev_elapsed, curr_elapsed]` 与 `[start, end)` 有交集，仍视为本帧激活一次（命中台账保证不重复）。
- 动作结束、取消（`cancel_action` / 动作被替换）、teleport、unbind、场景重载：清空该 actor 全部命中台账与显式激活；动作切换时若 `hit_group` 相同也重置（新的攻击实例）。
- 显式激活模式（未给 `action` 的 Hitbox）：`combat_activate(actor, hitbox_id, [attack_id])` 立即生效；`combat_deactivate` 或 `deactivate_at`（秒）关闭；`combat_update(dt)` 推进显式计时。显式模式与动作绑定模式共用同一 `CombatWorld` 判定循环。
- 多段命中：`max_hits_per_target` 默认 1；`rehit_interval`（秒）> 0 时，同一 `(hitbox_id, target)` 在间隔后可再次命中；总次数达到 `max_hits_per_target` 后停止，直到动作实例重置。
- 资源/计数与时间窗的关系：只有**最终发出 `HitEvent`** 的命中才扣攻击侧 `cost`、扣目标侧耐久、递增累计计数与台账；同一 hit 在帧内有明确的顺序（见 §5.5）。

---

## 4. 数据模型（`r3e-combat`）

### 4.1 几何体

```rust
/// 局部/世界通用战斗体积形状；局部空间下由 offset + rotation 定位。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatShape {
    Sphere { radius: f32 },
    /// 任意方向线段胶囊：a/b 为局部空间两个端点，两端半径 radius
    Capsule { a: Vec3, b: Vec3, radius: f32 },
    /// 有向盒：以 offset 为中心、rotation 旋转、half_extents 为三轴半长
    Box { half_extents: Vec3 },
}
```

约束：所有分量有限；`radius > 0`、`half_extents` 每轴 `> 0`；胶囊 `a != b`；单体积最大半径/半长 ≤ 10 m（防误配）；局部偏移 `|v| ≤ 20`。

### 4.2 模板配置 `CombatSpec`

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatSpec {
    pub schema_version: u32,              // 必须 = 1
    pub id: String,                       // 模板 id（= assets/combat/<id>.json 文件名去扩展名）
    /// 克制属性表：element → 倍率；hitbox.element 命中时查表，缺省 1.0。
    #[serde(default)]
    pub affinities: BTreeMap<String, f32>,
    /// 连段统计窗口（秒）；0（默认）= 不启用连段，每次命中 combo_hits = 1。
    #[serde(default)]
    pub combo_window_sec: f32,
    #[serde(default)]
    pub resources: Vec<ResourceDef>,
    #[serde(default)]
    pub hitboxes: Vec<HitboxDef>,
    #[serde(default)]
    pub hurtboxes: Vec<HurtboxDef>,
}

/// 通用资源池（耐久/能量/架招值等），由攻击侧 cost 或受击侧 durability 消耗。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDef {
    pub id: String,                       // 模板内唯一
    pub max: f32,                         // > 0，有限；上限 ≤ 1e9
    #[serde(default)]
    pub initial: Option<f32>,             // 缺省 = max；夹紧到 [min, max]
    #[serde(default)]
    pub min: f32,                         // 默认 0；< max
    #[serde(default)]
    pub regen_per_sec: f32,               // 默认 0；>= 0 有限；每帧末恢复，不刷事件
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HitboxDef {
    pub id: String,                       // 模板内唯一
    /// 绑定的运动动作 id（来自 MotionSpec.actions 的 key）。省略 = 仅脚本显式激活。
    #[serde(default)]
    pub action: Option<String>,
    /// 动作 elapsed 秒窗口 [start, end)；action 存在时必填。
    #[serde(default)]
    pub window: Option<[f32; 2]>,
    #[serde(default)]
    pub shape: CombatShapeDef,
    #[serde(default)]
    pub offset: [f32; 3],                 // root 空间：x 右、y 上、z 前；attach 非 root 时是附着点局部空间
    #[serde(default)]
    pub rotation_deg: [f32; 3],           // Euler YXZ（yaw, pitch, roll）
    /// root（默认）/ bone:<name> / socket:<name>
    #[serde(default = "default_attach")]
    pub attach: String,
    #[serde(default = "default_true")]
    pub sweep: bool,
    #[serde(default)]
    pub hit_group: Option<String>,        // 缺省 = hitbox.id
    #[serde(default = "default_max_hits")]
    pub max_hits_per_target: u16,         // 0 = 无限
    #[serde(default)]
    pub rehit_interval: f32,
    /// 世界/阵营频道：显式给出则覆盖 actor 生效频道；省略 = 继承（H7）。
    #[serde(default)]
    pub channels: Option<Vec<String>>,
    /// 基础威力（默认 1.0；> 0 有限）。
    #[serde(default = "default_one")]
    pub base_damage: f32,
    /// 伤害类型（默认 "default"；用于目标肉质表查倍率）。
    #[serde(default = "default_damage_type")]
    pub damage_type: String,
    /// 克制属性（可空；用于目标 affinities 表查倍率）。
    #[serde(default)]
    pub element: Option<String>,
    /// 命中时对攻击侧资源的消耗：resource id → 扣减量（> 0）。
    #[serde(default)]
    pub cost: BTreeMap<String, f32>,
    /// 绑定的资源任一耗尽时是否使该 hitbox 失效（默认 false；true 时发出 hitbox_disabled）。
    #[serde(default)]
    pub disable_when_depleted: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub payload: Option<String>,          // 不透明 JSON 字符串 ≤ 512 B
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HurtboxDef {
    pub id: String,
    #[serde(default)]
    pub shape: CombatShapeDef,
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_attach")]
    pub attach: String,
    /// 受击倍率（默认 1.0；>= 0 有限）。
    #[serde(default = "default_one")]
    pub multiplier: f32,
    /// 肉质表：damage_type → 倍率；缺省键用 1.0。
    #[serde(default)]
    pub hitzones: BTreeMap<String, f32>,
    /// 可选：该 hurtbox 覆盖 actor 级 affinities（未写 key 回退 actor 表）。
    #[serde(default)]
    pub affinities: Option<BTreeMap<String, f32>>,
    /// 多 hurtbox 同时重叠时的选优优先级（大者优先；同优先级按穿透深度降序、id 升序）。
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 可选耐久：命中时消耗绑定资源。
    #[serde(default)]
    pub durability: Option<DurabilityDef>,
    /// 玩法标签（head/limb/weapon/shield 等）。
    #[serde(default)]
    pub tags: Vec<String>,
    /// 世界/阵营频道：显式给出则覆盖 actor 生效频道；省略 = 继承（H7）。
    #[serde(default)]
    pub channels: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurabilityDef {
    pub resource: String,                 // 必须引用 resources[].id
    /// absorb：资源按 damage 扣减，吸收量 = min(raw_damage, current - min)，damage = raw - absorbed；
    /// threshold：每次命中固定扣 amount（默认 1.0），不吸收伤害。
    #[serde(default = "default_durability_mode")]
    pub mode: String,                     // "absorb" | "threshold"
    #[serde(default)]
    pub amount: Option<f32>,              // threshold 模式的固定扣减；absorb 模式可作单次上限
    /// 资源耗尽时是否自动禁用该 hurtbox 并发出 hurtbox_broken（默认 true）。
    #[serde(default = "default_true")]
    pub disable_on_depleted: bool,
}
```

`CombatShapeDef` 与 `CombatShape` 成对：

```json
{"kind": "sphere", "radius": 0.35}
{"kind": "capsule", "a": [0.0, 0.0, 0.0], "b": [0.0, 0.0, 1.6], "radius": 0.25}
{"kind": "box", "half_extents": [0.4, 0.6, 0.8]}
```

### 4.3 运行态、事件与统计

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum CombatEvent {
    Hit(HitEvent),
    Resource(ResourceEvent),
    Notice(CombatNotice),
}

#[derive(Debug, Clone, PartialEq)]
pub struct HitEvent {
    pub seq: u64,                 // 本战斗世界内递增序号（确定性）
    pub frame: u64,               // CombatWorld 步进帧号
    pub attacker: String,         // actor 名
    pub target: String,           // actor 名
    pub attack_id: String,        // 逻辑攻击标识（动作 id / 显式 attack 名 / hit_group）
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub group: String,            // hit_group
    pub point: Vec3,              // 世界空间命中点
    pub normal: Vec3,             // 击退方向：攻击者中心 → 目标 hurtbox 中心（水平单位向量；退化取目标朝向反向）
    pub damage_type: String,      // hitbox.damage_type
    pub element: Option<String>,  // hitbox.element
    // ---- 因子分解（全部有限，缺省因子 = 1.0）----
    pub base_damage: f32,         // hitbox.base_damage
    pub hurtbox_multiplier: f32,  // hurtbox.multiplier
    pub hitzone_multiplier: f32,  // hurtbox.hitzones[damage_type] 或 1.0
    pub affinity_multiplier: f32, // (hurtbox.affinities ?? spec.affinities)[element] 或 1.0（无 element = 1.0）
    pub outgoing_scale: f32,      // attributes_eff.outgoing_scale 或 1.0
    pub raw_damage: f32,          // base_damage * 四个倍率
    pub absorbed_damage: f32,     // 被目标耐久吸掉的部分（无则 0）
    pub damage: f32,              // raw_damage - absorbed_damage（建议扣血值）
    // ---- 命中与累计 ----
    pub hit_index: u32,           // 当前攻击实例对该目标第几次命中（1 起）
    pub target_received_total: u32, // 目标累计被击数（含本次）
    pub target_combo_hits: u32,   // 目标当前连段命中数（含本次；未启用连段窗口时 = 1）
    pub swept: bool,              // 是否由扫掠（非纯静态重叠）产生
    pub tags: Vec<String>,        // hitbox.tags ∪ hurtbox.tags（去重保序）
    pub payload: Option<String>,  // hitbox.payload 原样透传
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResourceEvent {
    pub seq: u64,
    pub frame: u64,
    pub actor: String,
    pub resource: String,
    pub before: f32,
    pub after: f32,
    pub delta: f32,               // after - before（正=恢复/注入，负=消耗）
    pub depleted: bool,           // before > min && after <= min
    pub source: String,           // "hit_cost" | "hit_absorb" | "hit_threshold" | "script" | "bind"
    pub hit_seq: Option<u64>,     // 若由命中触发，指向对应 HitEvent.seq
    pub link: Option<String>,     // 触发方 id（hitbox id / hurtbox id）
    pub tags: Vec<String>,        // 资源 id 原样透传即可；保留扩展位
}

/// 通知事件：hurtbox_broken / hitbox_disabled（由耐久耗尽触发）。
#[derive(Debug, Clone, PartialEq)]
pub struct CombatNotice {
    pub seq: u64,
    pub frame: u64,
    pub kind: String,             // "hurtbox_broken" | "hitbox_disabled"
    pub actor: String,
    pub id: String,               // hurtbox id / hitbox id
    pub resource: String,
    pub active: bool,             // 失效为 false；脚本修复后恢复为 true 时同样通知
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HitCounters {
    pub received_total: u32,
    pub dealt_total: u32,
    pub received_by_hurtbox: BTreeMap<String, u32>,
    pub received_by_tag: BTreeMap<String, u32>,
    pub received_by_damage_type: BTreeMap<String, u32>,
    pub received_by_attacker: BTreeMap<String, u32>,
    pub combo_hits: u32,
    pub combo_timer: f32,         // 秒；每帧 -dt，<=0 归零（连段窗口 0 时恒 0）
    pub last_hit_frame: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatStats {
    pub frames: u64,
    pub active_hitboxes: u64,
    pub candidates: u64,
    pub overlaps: u64,
    pub hits: u64,
    pub suppressed_ledger: u64,
    pub suppressed_invulnerable: u64,
    pub suppressed_channel: u64,
    pub suppressed_self: u64,
    pub suppressed_disabled: u64, // 运行期禁用/耐久破坏后的 hurtbox
    pub missing_attach: u64,      // 骨骼/挂点缺失被跳过的体积
    pub rejected_inputs: u64,
}
```

运行态（每个 actor）：

- **资源表**：`resources: BTreeMap<String, f32>`（初始按 `ResourceDef.initial ?? max` 夹紧 `[min, max]`）；`regenerate(dt)` 在每帧解析开头执行，不刷 `ResourceEvent`。
- **部位启用表**：`hurtbox_enabled: BTreeMap<String, bool>`（初始取 spec，`durability` 耗尽且 `disable_on_depleted` 时置 false 并记 `hurtbox_broken`；`combat_hurtbox(actor, id, true)` 可重新启用）；**hitbox 失效表**：`hitbox_disabled: BTreeSet<String>`（`disable_when_depleted` 且绑定资源 <= min）。
- **`HitCounters`**：每个 actor 一份（H13）；`combo_timer` 每帧解析前递减。
- **`HitLedger`**：`BTreeMap<(group, hitbox_id, target), HitRecord { count, last_frame, last_time }>`；动作实例切换/取消/teleport/显式 reset 清空。
- **显式激活表**：`BTreeMap<hitbox_id, ExplicitActivation { attack_id, start_time, deactivate_at }>`。
- **事件缓存**：`last_events: Vec<CombatEvent>`（本帧按发射顺序，`seq` 全局递增；下一次 `resolve_frame` 覆盖；脚本可不清空，同帧显式 resolve 后 runtime 自动步进跳过当帧防重复）。

### 4.4 数据层原语说明（为什么这样切）

| 需求 | 引擎负责（通用、确定性） | 脚本/上层负责（玩法） |
|---|---|---|
| 武器/装备耐久 | 资源池数值、hitbox `cost` 扣减、耗尽通知、失效开关 | 做出耐久显示、维修、装备枯竭后换武器/播动画 |
| 护盾/护甲/可破坏部位 | hurtbox `durability` 吸收或阈值扣减、吸伤、自动禁用与 `hurtbox_broken` | 护盾碎裂特效、受击硬直、部位破坏后阶段切换 |
| 被击中数 | `HitCounters` 累计与分类、连段计数、写入事件、重置命令 | HUD 连击显示、成就、阶段阈值（如挨 5 下狂暴） |
| 肉质 | hurtbox `hitzones[damage_type]` 倍率查表 | 配置各怪各部位倍率、脚本用因子做提示/教学 |
| 克制属性 | `affinities[element]` 倍率查表与因子分解 | 元素强弱配置、元素反应（读事件里的因子自行实现） |
| 生命值/死亡 | 不负责（只用 `damage` 建议值） | 脚本扣 HP、判死亡、播死亡动作 |

---

## 5. 判定算法

### 5.1 局部→世界变换

1. **根矩阵**：`root = Mat4::from_translation(feet) * Mat4::from_quat(yaw_quat(facing_deg))`（`+Z` 为 0°，与 `r3e-action-motion::forward_xz` 一致；actor 未绑定 motion 时取场景节点世界变换或 `PoseSnapshot.root_world`）。
2. **附着点**（H5）：
   - `attach == "root"`：`base = root`；
   - `attach == "bone:<name>"`：`base = pose.bone_world(name)`；缺失/多义 → 跳过该体积并 `missing_attach += 1`；
   - `attach == "socket:<name>"`：`base = pose.socket_world(name)`；缺失 → 跳过 + `missing_attach += 1`；
   - 体积局部变换 `M = base * T(offset) * R_yxz(rotation_deg)`（不叠加非均匀缩放：只提取旋转/平移；根矩阵的缩放分量忽略，避免形状畸变）。
3. **形状变换**：`Sphere` 中心；`Capsule` 两端点；`Box` 中心 + 三轴（正交归一化）+ 半长。
4. **防御性校验**：任何 NaN/Inf 的输入（姿态、资源、倍率）在解析前过滤/拒绝并计 `rejected_inputs`，绝不产生 NaN 事件。

### 5.2 Broadphase

- 每个体积算世界 AABB；hitbox 扫掠时取上一帧与当前帧 AABB 并集；目标 hurtbox 取当前帧 AABB。
- 先比 AABB；不相交跳过。预期 ≤ 16 个战斗 actor、单 actor ≤ 32 hitbox / ≤ 16 hurtbox，AABB 粗筛足够；接口不排除后续替换为排序扫掠。
- 自伤：`attacker == target` 恒跳过（不提供自伤开关；环境伤害走独立后续 API）。

### 5.3 窄相与扫掠

- 纯解析、确定性基础窄相：`sphere_sphere` / `sphere_capsule` / `capsule_capsule` 用线段最近点；OBB 用「球/胶囊/OBB 到 3 轴投影 + 最近点」保守 SAT/夹紧解；退化法线取 `+Y` 或目标朝向反方向。
- 扫掠（默认 `sweep: true`）：用 hitbox 上一帧→当前帧的保守扫掠壳（球→胶囊；胶囊→双帧端点凸包近似加长胶囊；盒→双帧 AABB 并集）与目标当前 hurtbox 求交；目标上一帧→当前帧 AABB 并入 broadphase，窄相以当前帧目标形状为准，宁可保守多判不漏判。
- 扫掠命中时 `swept=true`；命中点取交叠区域沿目标中心到 hitbox 当前中心连线的最近点（退化取目标中心）；`normal` 按 §4.3 定义（攻击者→目标水平方向）；`sweep:false` 退回当前帧静态重叠，命中点取 hurtbox 中心或表面最近点。
- 不使用随机采样或帧率相关子步；`dt` 只影响时间窗、显式计时、连段计时与资源恢复，不影响几何公式。

### 5.4 过滤顺序（必须固定，以便测试与复现）

对每个 attacker（名字升序）× 每个 active hitbox（id 升序）：

1. **时间窗/激活**：不在窗口内跳过；`hitbox_disabled` 跳过（计 `suppressed_disabled`）。
2. **频道**（H7）：解析 hitbox 生效频道 `H` 与 target hurtbox 生效频道 `T`（按优先级与同一注册表编译为掩码）；`!(H ∩ T)` → 计 `suppressed_channel` 跳过。
3. **部位启用/无敌**：`hurtbox_enabled == false`（模板/脚本关闭/耐久破坏）或 actor 全局无敌 → 计 `suppressed_invulnerable`（部位禁用计入 `suppressed_disabled` 或统一 `suppressed_invulnerable`，实现时二选一并钉死，建议：禁用部位计 `suppressed_disabled`，全局无敌计 `suppressed_invulnerable`）跳过。
4. **几何**：AABB 粗筛 → 窄相；无交跳过。
5. **台账**：`(group, hitbox_id, target)` 已达 `max_hits_per_target` 或处于 `rehit_interval` 内 → 计 `suppressed_ledger` 跳过。
6. 收集 `Candidate { target, hurtbox, hitbox, depth, point, normal, swept }`。

同一 attacker 同一 `group` 对同一 target 的多个 Candidate 聚合：
- 命中部位选优：`priority` 降序 → 穿透深度降序 → `hurtbox.id` 升序；
- 合并只产生一条 `HitEvent`：`base_damage`/`damage_type`/`element`/`outgoing_scale` 取选中候选；`tags` 合并去重；`hitbox_id` 取选中候选；
- 不同 `group` 对同一目标同帧各产生一条事件；最终事件按 `(attacker, target, group, hitbox_id, hurtbox_id)` 稳定排序后顺序发射。

### 5.5 命中结算顺序（伤害、耐久、计数、事件）

按 §5.4 稳定排序后的每个最终命中，**按序**执行（前一个命中的资源变化影响后一个命中读到的资源当前值；部位启用变化从下一帧生效）：

1. **因子与伤害**：
   - `hitzone_multiplier = hurtbox.hitzones.get(hitbox.damage_type).copied().unwrap_or(1.0)`；
   - `affinity_multiplier = hitbox.element 存在时 → (hurtbox.affinities ?? spec.affinities)[element] 或 1.0；无 element = 1.0`；
   - `raw_damage = base_damage * hurtbox.multiplier * hitzone_multiplier * affinity_multiplier * outgoing_scale`；
   - 所有因子必须有限且 `>= 0`（配置校验阶段限制）；`outgoing_scale` 来自运动 `attributes_eff`，未绑定/未启用属性模型 = 1.0。
2. **攻击侧耐久**：对 hitbox `cost` 中每个 `(resource, amount)`（按 resource id 升序）：
   - `after = clamp(before - amount, min, max)`；产生 `ResourceEvent { source: "hit_cost", hit_seq, link: hitbox.id }`；
   - 若 `before > min && after <= min` 且 `disable_when_depleted` → 该 hitbox 加入 `hitbox_disabled`，追加 `CombatNotice { kind: "hitbox_disabled", active: false }`（下一帧起不再激活）；若 `disable_when_depleted == false`，仅发 `depleted=true` 的资源事件由脚本决定。
3. **目标侧耐久**（`hurtbox.durability` 存在时）：
   - `mode == "absorb"`：`absorb_cap = resource_current - min`；`absorbed = min(raw_damage, absorb_cap)`（若 `amount` 给定则再与 `amount` 取 min）；`after = clamp(current - absorbed, min, max)`；`damage = raw_damage - absorbed`；
   - `mode == "threshold"`：`cost = amount.unwrap_or(1.0)`；`after = clamp(current - cost, min, max)`；`absorbed = 0`；`damage = raw_damage`；
   - 产生 `ResourceEvent { source: "hit_absorb" / "hit_threshold", hit_seq, link: hurtbox.id }`；
   - 若 `before > min && after <= min` 且 `disable_on_depleted` → `hurtbox_enabled[id] = false`（**下一帧起**过滤生效，本帧候选已收集），追加 `CombatNotice { kind: "hurtbox_broken", active: false }`。
4. **累计计数**（H13）：
   - target：`received_total += 1`，`received_by_hurtbox[hurtbox_id] += 1`，对 `hurtbox.tags` 每个 tag（以及 hitbox/hurtbox 合并 tags？——按 **hurtbox.tags 与 hitbox.tags 并集** 分别递增，实现时钉死；建议只统计 hurtbox.tags + hitbox.damage_type，避免标签爆炸）按固定口径递增；`received_by_damage_type[damage_type] += 1`；`received_by_attacker[attacker] += 1`；
   - `combo_hits`：若 `combo_window_sec > 0` 且 `combo_timer > 0` → `combo_hits += 1`，否则 `combo_hits = 1`；`combo_timer = combo_window_sec`；`last_hit_frame = frame`；
   - attacker：`dealt_total += 1`；
   - 事件中写 `target_received_total` / `target_combo_hits`（含本次）。
5. **台账**：该 `(group, hitbox_id, target)` 计数 +1，记录 `last_frame/last_time`。
6. **发射**：`HitEvent`（`seq` 取下一个全局序号）→ 攻击侧 `ResourceEvent`（按 resource id 升序）→ 目标侧 `ResourceEvent` → 对应 `Notice`；均分配递增 `seq`，`hit_seq` 回指本条命中。下一帧 `combat_events()` 按原序返回（不再重排）。

其他：
- 被过滤/被聚合丢弃的候选**不扣耐久、不增计数、不写台账**。
- 显式脚本 `combat_set_resource` / `combat_add_resource` 也发 `ResourceEvent { source: "script", hit_seq: None }`；资源从 min 以下恢复（修复）不额外发 `notice`，但部位可用 `combat_hurtbox(actor, id, true)` 恢复并触发 `Notice { kind: "hurtbox_broken", active: true }`（便于脚本/UI 同步）。
- `combat_reset_counters(actor)` 清空该 actor 的 `HitCounters`（不影响台账与资源）；`combat_reset_hits(actor)` 只清台账（重新允许同一攻击再命中）。

---

## 6. 频道、属性与模板协作（承接既有碰撞频道）

### 6.1 频道优先级与解析（H7，核心新增）

**同一份 `ChannelRegistry`**：由场景 `Scene::channel_registry()`（节点 `Node.channels` + 灯光）生成，最多 64 个命名频道（`"default"` 固定 bit0，其余按字典序稳定分位），`"*"` 编译为 `ChannelMask::ALL`，未注册频道名编译为空掩码（空交集 = 不命中）。Combat 不维护第二份注册表；场景重载/热重载后按新注册表重新编译模板频道名。

每个 hitbox / hurtbox 的**生效频道名列表**按以下优先级取第一个存在的来源（`None`/空数组视为未提供，继续向下）：

1. **该体积的显式 `channels` 字段**（模板里给 hitbox/hurtbox 写死 `["red"]` 或 `["*"]`）；
2. **actor 战斗频道覆盖**：`combat_channel(actor, names)` / `CombatReq::SetChannels`（`[]` 或省略 = 清除覆盖，恢复继承）；
3. **绑定运动的生效碰撞频道**：`MotionOutput.channels` / `ActionMotionHost` 的 `active_channels`（含 `motion_set_channels`、规则/notify 临时频道）；
4. **场景节点频道**：actor 对应 `Node.channels`（若存在同名节点）；
5. **`["default"]`**。

判定：`hitbox_effective_mask ∩ hurtbox_effective_mask != 0` 才允许命中（与移动碰撞 §6.2/§6.5 完全同义）。

### 6.2 与移动碰撞 / 视野频道的关系

- **同源不同用**：`Node.channels` 同时进物理（`solid/channel/sensor` 碰撞/感知过滤）、渲染（`visible && channels ∩ view_channels`）与战斗（H7 继承）。一次切换生效碰撞频道（如 `greatsword_verify` 中切到 `red`）会**同帧**同时改变：红门 `Channel` 类开始阻挡移动、红目标 hurtbox 可被命中、蓝目标不可被命中；视野频道仍独立（只看 `view_channels`，不影响命中）。
- **正交性**：物理门类 `none/solid/channel/sensor` 只决定移动/感知，不决定命中；例如 `none` 可穿柱（`collision: "none"`, `channels: ["default"]`）仍然有 hurtbox 可被命中；`sensor` 踏板同样可命中可感知；`solid` 实体墙若没有 hurtbox 就不能被命中。命中也不会触发物理去穿。
- **战斗独立开关**：需要「移动在 default 世界、但只能打 red 目标」时，模板写死 hitbox `channels: ["red"]` 或调用 `combat_channel("hero", ["red"])`；移动频道不受影响。需要战斗频道与移动完全一致时什么都不写（默认继承）。
- **未知频道 / 超限**：与现有口径一致，未知合法名 = 空交集（打不中）；非法名/超 64 个由 `ChannelRegistry::from_names` 口径报错；运行期 `combat_channel` 传入非法名 → 返回 false 并计 `rejected_inputs`，不改变状态。
- **诊断**：`combat_state(actor)` 返回每个体积的生效频道名与来源（`"hitbox" | "combat_override" | "motion" | "node" | "default"`），以及本帧 `channel_switches` 统计，便于定位「没打中是不是频道不对」。

### 6.3 属性接入

- 若 actor 绑定运动模板且 `AttributeModel.enabled`，runtime 快照带 `attributes_eff.outgoing_scale`，Combat 在 `raw_damage` 中乘它（并写入事件因子）；未启用/未绑定 = 1.0。
- 基础属性 `CharacterAttributes.extra` 可后续作为肉质/克制之外的加成来源（脚本通过 `combat_set_attributes` 已等价于 `motion_set_attributes`，本期不重复造入口）。
- Combat 不直接访问 `CharacterAttributes` / `r3e-character`。

### 6.4 与动作模板、AIR notify 协作

- 模板 JSON 的 `hitboxes[].action` 对应 `assets/motion/*.json` 的 `actions` key（如 `greatsword_hero.json` 的动作 id）；runtime 收集快照时从运动宿主读 `MotionOutput.action.{id, elapsed, duration, cancelled, finished}`。动作 id 不存在不导致加载失败（可能由脚本显式激活），仅 debug 计数；给了 `action` 却没有 `window` 直接拒绝。
- 若攻击窗由 AIR `notifies[]` 驱动，脚本在动画事件回调里 `combat_activate(actor, hitbox_id)` / `combat_deactivate` 即可；Combat 不直接消费 AIR 数据，保持层间单向。
- 运动模板 `skeleton.contacts`（C15 骨骼接触）与 Combat 各自消费同一 `SkeletonPosePort`，互不写对方状态。

---

## 7. 对外接口

### 7.1 `r3e-core::host::combat`（f64 扁平 DTO，沿用 `ActionMotionHost` 模式）

`CombatHost` trait 只声明诉求/应答与默认方法；`NullCombatHost` 全部返回假/空/零，不 panic。脚本不依赖 `r3e-combat` 实现 crate。

```rust
pub enum CombatReq<'a> {
    Bind { actor: &'a str, template: &'a str },
    Unbind { actor: &'a str },
    /// actor 战斗频道覆盖；None 或 Some(&[]) 表示清除覆盖恢复继承
    SetChannels { actor: &'a str, channels: Option<&'a [String]> },
    /// 按 hurtbox 覆盖频道；None/空 = 恢复继承
    SetHurtboxChannels { actor: &'a str, hurtbox: &'a str, channels: Option<&'a [String]> },
    SetHurtboxEnabled { actor: &'a str, hurtbox: &'a str, enabled: bool },
    SetInvulnerable { actor: &'a str, enabled: bool, duration: f64 },
    Activate { actor: &'a str, hitbox: &'a str, attack_id: Option<&'a str> },
    Deactivate { actor: &'a str, hitbox: &'a str },
    ResetHits { actor: &'a str },
    ResetCounters { actor: &'a str },
    /// 资源（耐久）读写：value 夹紧 [min,max]；delta 增量；两者都不改变模板
    SetResource { actor: &'a str, resource: &'a str, value: f64 },
    AddResource { actor: &'a str, resource: &'a str, delta: f64 },
    ResetResource { actor: &'a str, resource: &'a str },
    ResolveFrame { dt: f64 },
    Events,
    State { actor: &'a str },
    Counters { actor: &'a str },
    Stats,
    DebugBoxes { actor: Option<&'a str> },
    Clear,
}

pub enum CombatRsp {
    Bool(bool),
    Events(Vec<CombatEventDto>),
    State(Box<CombatStateDto>),
    Counters(Box<HitCountersDto>),
    Stats(CombatStatsDto),
    DebugBoxes(Vec<CombatVolumeDto>),
    Unit,
}

pub trait CombatHost {
    fn execute(&self, req: CombatReq<'_>) -> CombatRsp;
    fn as_any(&self) -> &dyn Any;
    // 便捷默认方法省略（bind/unbind/channel/hurtbox/invulnerable/activate/deactivate/
    // reset_hits/reset_counters/set_resource/add_resource/reset_resource/events/state/counters/stats/debug_boxes/clear）
}
```

DTO 全部 `f64` / `[f64; N]` / `bool` / `String` / 固定枚举字符串（如 `kind: "hit" | "resource" | "notice"`、`source`、`attach_source`），不出现 `glam`、`Rc`、`serde_json::Value`；f32 转换只在 runtime 适配层。

`CombatEventDto`（扁平，脚本映射成 Rhai Map）：

```rust
pub struct CombatEventDto {
    pub kind: String,            // "hit" | "resource" | "notice"
    // 公共定位
    pub seq: u64, pub frame: u64,
    pub attacker: String, pub target: String,   // hit；resource/notice 用 actor 填合适字段
    // hit 字段（kind=="hit" 有效）
    pub attack_id: String, pub hitbox_id: String, pub hurtbox_id: String, pub group: String,
    pub point: [f64; 3], pub normal: [f64; 3],
    pub damage_type: String, pub element: Option<String>,
    pub base_damage: f64, pub hurtbox_multiplier: f64, pub hitzone_multiplier: f64,
    pub affinity_multiplier: f64, pub outgoing_scale: f64,
    pub raw_damage: f64, pub absorbed_damage: f64, pub damage: f64,
    pub hit_index: u32, pub target_received_total: u32, pub target_combo_hits: u32,
    pub swept: bool, pub tags: Vec<String>, pub payload: Option<String>,
    // resource 字段（kind=="resource" 有效）
    pub actor: String, pub resource: String, pub before: f64, pub after: f64, pub delta: f64,
    pub depleted: bool, pub source: String, pub hit_seq: Option<u64>, pub link: Option<String>,
    // notice 字段（kind=="notice" 有效）
    pub notice_kind: String, pub notice_id: String, pub notice_active: bool,
}
```

### 7.2 脚本命令（`r3e-script/src/api/combat.rs`）

与 `motion_*` 同风格（无 RPC，Domain 归入现有 `Physics` 或新增 `Combat`，按实现时 `cmd_spec` 登记）：

| 命令 | 作用 |
|---|---|
| `combat_create(actor, template)` | 按 `assets/combat/<template>.json` 绑定 actor（幂等，重复绑定重建） |
| `combat_channel(actor, channels?)` | 覆盖 actor 战斗频道；不传或 `[]` = 恢复继承（H7） |
| `combat_hurtbox_channel(actor, id, channels?)` | 覆盖单个 hurtbox 频道；不传/`[]` 恢复继承 |
| `combat_hurtbox(actor, id, enabled)` | 开关某受击部位（修复/关闭护盾） |
| `combat_invulnerable(actor, enabled, seconds)` | 无敌帧（`seconds <= 0` 且 `enabled = true` 为常驻） |
| `combat_activate(actor, hitbox, attack_id?)` | 显式开启攻击窗 |
| `combat_deactivate(actor, hitbox)` | 显式关闭 |
| `combat_reset_hits(actor)` | 清命中台账（允许同动作再命中） |
| `combat_reset_counters(actor)` | 清累计被击/连段/造成命中统计 |
| `combat_resource(actor, id)` | 读取资源当前值（未绑定/未知返回 0 或 map 空） |
| `combat_set_resource(actor, id, value)` | 设置资源值（夹紧 `[min, max]`，发 script 资源事件） |
| `combat_add_resource(actor, id, delta)` | 增减资源（正=修复，负=消耗） |
| `combat_reset_resource(actor, id)` | 恢复资源到 `initial`（并解对应 broken 状态需配合 `combat_hurtbox`） |
| `combat_counters(actor)` | 返回累计统计 map（received_total、分类计数、dealt_total、combo_hits…） |
| `combat_resolve(dt)` | 显式同帧结算并返回事件数组（带 kind） |
| `combat_events()` | 读取最近一次结算事件（默认帧末自动结算后的缓存；map 字段含 kind 与上表） |
| `combat_state(actor)` / `combat_stats()` | 只读查询（state 含生效频道及来源、资源、部位/失效表、台账摘要、累计计数） |
| `combat_debug_boxes(actor?)` | 调试体积快照（世界空间形状/变换/激活/附着点） |

脚本只做参数搬运/形状校验；状态机、HP、受击硬直、死亡、HUD 留在 `.rhai`。命令面新增后同步 `cmd_spec`、`r3e-script` 契约命令表、`capabilities.json`、基线测试计数与写点台账；不删除/修改现有命令。

### 7.3 Runtime 装配

- 新增 `crates/r3e-runtime/src/combat_host.rs`（实现 `CombatHost`）：持有 `CombatWorld` 与模板注册表，扫描 `assets/combat/*.json`（与 `assets/motion/*.json` 同生命周期，支持热重载清空）；频道使用场景 `ChannelRegistry`（与物理/渲染同一份）。
- 在脚本 `on_update` 帧末调用 post-update 钩子收集快照（actor 名单来自已绑定 combat 的 actor；绑定 motion 时读 `ActionMotionHost` 的 `action`/`channels`/`attributes_eff`，并通过 `ScenePosePort` 提供 `PoseSnapshot`）；按 actor 名升序调用 `CombatWorld::resolve_frame(dt, snapshots)`；同帧脚本已显式 `combat_resolve` 时帧末跳过。
- 注入路径沿用 P2：`terrain_host::script_host` 构造时注入 `Rc<dyn CombatHost>`；`EngineApp` 持句柄用于热重载清空；`ScriptContext.combat` 字段提供脚本绑定；编辑器/启动器可选接入（未注入 `NullCombatHost`，所有 `combat_*` 返回空/false，不 panic）。

---

## 8. 模板 JSON 示例

`assets/combat/greatsword_hero.json`（与 `assets/motion/greatsword_hero.json` 动作 key 对齐，演示频道继承、肉质、克制、武器耐久、累计统计）：

```json
{
  "schema_version": 1,
  "id": "greatsword_hero",
  "combo_window_sec": 1.5,
  "affinities": { "fire": 1.0, "ice": 1.0 },
  "resources": [
    { "id": "weapon", "max": 100.0, "initial": 100.0, "min": 0.0, "regen_per_sec": 0.0 }
  ],
  "hurtboxes": [
    {
      "id": "body",
      "shape": { "kind": "capsule", "a": [0.0, 0.25, 0.0], "b": [0.0, 1.45, 0.0], "radius": 0.42 },
      "priority": 1,
      "hitzones": { "slash": 1.0, "blunt": 1.0, "pierce": 0.8 },
      "tags": ["body"]
    },
    {
      "id": "head",
      "shape": { "kind": "sphere", "radius": 0.26 },
      "offset": [0.0, 1.72, 0.0],
      "priority": 2,
      "multiplier": 1.25,
      "hitzones": { "slash": 1.5, "blunt": 0.7, "pierce": 1.0 },
      "tags": ["head"]
    }
  ],
  "hitboxes": [
    {
      "id": "slash_1",
      "action": "greatsword_slash_1",
      "window": [0.25, 0.48],
      "shape": { "kind": "capsule", "a": [0.0, 1.1, 0.2], "b": [0.0, 1.1, 1.9], "radius": 0.45 },
      "hit_group": "greatsword_slash_1",
      "max_hits_per_target": 1,
      "base_damage": 24.0,
      "damage_type": "slash",
      "element": "fire",
      "cost": { "weapon": 1.0 },
      "disable_when_depleted": true,
      "tags": ["blade", "heavy"],
      "payload": "{\"hitstop\":0.06}"
    },
    {
      "id": "whirlwind_ring",
      "action": "greatsword_whirlwind",
      "window": [0.15, 0.90],
      "shape": { "kind": "capsule", "a": [0.0, 1.0, -1.6], "b": [0.0, 1.0, 1.6], "radius": 0.6 },
      "hit_group": "whirlwind",
      "max_hits_per_target": 3,
      "rehit_interval": 0.22,
      "base_damage": 12.0,
      "damage_type": "slash",
      "cost": { "weapon": 0.5 },
      "tags": ["blade", "aoe"]
    }
  ]
}
```

目标/木桩模板示例 `assets/combat/dummy_red.json`（演示频道显式覆盖 + 肉质 + 克制 + 护盾耐久）：

```json
{
  "schema_version": 1,
  "id": "dummy_red",
  "combo_window_sec": 2.0,
  "affinities": { "fire": 1.5, "ice": 0.5 },
  "resources": [
    { "id": "shield", "max": 60.0, "initial": 60.0, "min": 0.0 }
  ],
  "hurtboxes": [
    {
      "id": "shield",
      "shape": { "kind": "box", "half_extents": [0.5, 0.9, 0.2] },
      "offset": [0.0, 1.0, 0.5],
      "priority": 3,
      "multiplier": 1.0,
      "hitzones": { "slash": 1.0 },
      "durability": { "resource": "shield", "mode": "absorb", "disable_on_depleted": true },
      "channels": ["red"],
      "tags": ["shield"]
    },
    {
      "id": "body",
      "shape": { "kind": "capsule", "a": [0.0, 0.25, 0.0], "b": [0.0, 1.45, 0.0], "radius": 0.42 },
      "priority": 1,
      "multiplier": 1.0,
      "hitzones": { "slash": 1.2, "blunt": 0.8, "pierce": 1.0 },
      "channels": ["red"],
      "tags": ["body"]
    }
  ],
  "hitboxes": []
}
```

说明：hero 的 hitbox 未写 `channels` → 继承 hero 的生效频道（默认跟随运动 `active_channels`）；切换到 `red` 后只能命中 `dummy_red`（hurtbox 写死 `["red"]`），且物理侧红门 `Channel` 也开始阻挡。`shield` 吸收 60 点伤害后 `hurtbox_broken`，后续命中直接落到 `body`。

脚本消费示例（伪 Rhai，展示事件响应分离）：

```rhai
let events = combat_events();
for e in events {
    if e.kind == "hit" && e.target == "dummy" {
        dummy_hp -= e.damage;
        // 击退方向用 normal；强度可乘属性/质量等由脚本决定
        motion_push_external("dummy", [e.normal[0] * 0.6, 0.0, e.normal[2] * 0.6]);
        combat_invulnerable("dummy", true, 0.25);
        anim_play("dummy", "Hit_F");
        // 肉质/克制因子可用于飘字提示
        show_damage_number(e.point, e.damage, e.hitzone_multiplier, e.affinity_multiplier);
    }
    if e.kind == "resource" && e.actor == "hero" && e.resource == "weapon" && e.depleted {
        hud_notice("武器耐久耗尽");
    }
    if e.kind == "notice" && e.notice_kind == "hurtbox_broken" {
        hud_notice(e.actor + " 部位破坏: " + e.notice_id);
    }
}
let c = combat_counters("dummy");
// c.received_total / c.combo_hits / c.received_by_hurtbox ...
```

---

## 9. 校验、上限与错误口径

- **模板校验（加载期一次性失败，报出 `assets/combat/<id>.json` + 字段路径）**：
  - `schema_version == 1`、`id` 非空且与文件名一致（装配层校验）；
  - hitbox/hurtbox id 各自模板内唯一、非空、长度 ≤ 64；resource id 模板内唯一、非空 ≤ 64；`cost` / `durability.resource` 必须引用已声明资源，否则拒绝；
  - `action` 存在时 `window` 必填且 `0 <= start < end`（有限）；省略 `action` 时 `window` 必须省略（拒绝「无 action 只写 window」）；`rehit_interval >= 0` 有限；`max_hits_per_target` 合法（0..=u16::MAX）；
  - `attach` 必须是 `root`、`bone:<非空名>` 或 `socket:<非空名>`（名字 ≤ 128、无空白/控制符），其它值拒绝；
  - 形状分量有限、正尺寸、局部偏移 `|v| ≤ 20`、旋转有限；`base_damage > 0` 有限（建议 ≤ 1e6）；`multiplier ∈ [0, 8]`；`hitzones` 每个倍率 ∈ [0, 8] 有限且键 ≤ 32 字符、条目 ≤ 16；`affinities` 条目 ≤ 32、键 ≤ 32 字符、倍率 ∈ [0, 8]；`combo_window_sec ∈ [0, 60]`；
  - `damage_type` 非空 ≤ 32 字符、无空白；`element` 若存在同规则；`tags` ≤ 16 个、去重、每个 ≤ 32 字符；`payload` ≤ 512 B；
  - `channels` 若给出：按 `ChannelRegistry` 口径校验（非法名/超 64 拒绝，未知合法名允许 = 空交集），条目 ≤ 16；
  - `durability.mode` ∈ `{"absorb","threshold"}`；`amount` 若给：`> 0` 有限（threshold 缺省 1.0，absorb 缺省不设上限）；
  - 数量上限：单模板 hitboxes ≤ 32、hurtboxes ≤ 16、resources ≤ 16；
  - 资源初值：`initial ?? max` 夹紧到 `[min, max]` 后写入运行态（配置 `min < max`）。
- **运行期输入校验**：未绑定 actor / 未知 hitbox、hurtbox、resource id / 非法频道名 / 非有限参数 → 返回 `false`（或空结果），计 `rejected_inputs`，不改变状态；所有运行态数值禁止 NaN/Inf。
- **空/Null 宿主**：未注入实现时全部查询返回空/false/零统计，不 panic、不打印每次调用日志。

---

## 10. 确定性、回放与状态边界

1. 固定步长、无随机、无隐藏队列；全部集合使用 `BTreeMap`/`BTreeSet`/按名排序；候选与事件排序键固定（§5.4/§5.5），事件 `seq` 严格递增。
2. 判定使用运动步进后的当帧姿态；同帧内脚本先 step 哪个 actor 不影响结果（帧末统一按 actor 名升序处理）；显式 `combat_resolve` 同样内部按 actor 名排序，调用顺序无关；重复 `combat_resolve` 同帧按帧号去重。
3. **不新增 Scene / `StateHash` 字段**；Combat 模板是只读资产，运行态在宿主内存（资源、累计计数、部位开关、无敌、台账、事件缓存）；脚本把 HP/状态写入场景时仍按既有写入口参与哈希。重载场景/脚本 `clear()` 丢弃全部运行态。
4. 既有回放金标 `385482eb033d2964` 不变：未绑定 combat actor 的场景不执行任何判定、不增加事件、不改写场景；新增战斗验收场景单独建立夹具与确定性断言。
5. 战斗运行态本身确定（同输入逐字段一致）；若上层把 `damage`/`counter` 写进脚本 HP 并参与回放，因为事件本身确定所以可复现。未来若需要战斗快照（存档/回滚），`HitCounters`/资源/部位开关均为纯数据结构，H4 加 `combat_export_state`/`combat_import_state` 即可，不影响本期接口。
6. 跨场景持久化（装备耐久上限、养成）归上层：绑定后用 `combat_set_resource` 注入、`combat_counters` / `combat_state` 读出回写。

---

## 11. 性能预算

- 预期场景：≤ 16 个战斗 actor，单 attacker 本帧 active hitbox ≤ 8，单 target hurtbox ≤ 8；每帧候选对 ≤ 1024，AABB 粗筛后窄相 << 该值。
- 热路径不分配字符串、不 clone spec；频道名在绑定时预编译；`hitzones`/`affinities` 查找仅在最终命中时发生；事件构建才分配（命中数少）；复用缓冲 `Vec`；每帧预算远低于 0.1 ms（CPU 端）。
- 显式上限保护：单帧 active hitbox 总数 > 256 时截断并 warn/计 `rejected_inputs`。

---

## 12. 调试与可观测性

- `combat_stats()`：帧数、active hitbox、candidates、overlaps、hits、各类 suppressed（ledger/invulnerable/channel/self/disabled）、missing_attach、rejected inputs。
- `combat_state(actor)`：模板 id、绑定状态、每个 hitbox/hurtbox 的生效频道名与来源、hurtbox 启用/破坏状态、资源表当前值/min/max、hitbox 失效表、无敌剩余、当前 active hitbox/显式激活、台账摘要、累计计数摘要。
- `combat_counters(actor)`：完整 `HitCounters`。
- `combat_debug_boxes(actor?)`：世界空间 `DebugVolumeDto { kind: "hitbox"|"hurtbox", id, actor, active, attach, attach_source, shape, transform }`；脚本可据此画 HUD/日志/探针。
- 可选后续（不在本期验收硬要求）：`r3e-render` 调试线框 pass（球/胶囊/盒线框）挂 `--combat-debug`，默认关闭不影响生产渲染统计。

---

## 13. 分阶段实施计划

> 每阶段结束必须：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo xtask verify` 全绿；改动测试数刷新 `xtask/tests_baseline.json`（只增）；新增 crate/依赖登记 `xtask/dep_rules.json`；若增脚本命令同步 `cmd_spec`、`capabilities.json`、`r3e-script/tests/cmd_spec_contract.rs`、`prefab_cmd_spec` 及写点台账（无场景写入口则不改 M1_PLAN 写点）。

### H0 — 契约与纯数据层（不接 runtime/脚本）

- 拍板 H1–H15，把本方案并入契约 v4（新增 Combat 章节，注明扩展 C17，不动 P1–P4 冻结面）。
- 新建 `crates/r3e-combat/`：JSON 解析/校验、形状/变换/窄相/扫掠数学、频道掩码编译（复用 `r3e_core::channel`）、`CombatSpec`/`HitboxDef`/`HurtboxDef`/`ResourceDef`/`DurabilityDef`/`CombatShapeDef`；无 `r3e-runtime`/`r3e-script`/`r3e-asset`/`r3e-render` 依赖。
- 单测：形状重叠/变换/AABB、扫掠保守性、JSON 校验正反例（未知字段拒绝、资源引用校验、`attach` 格式、倍率/上限/NaN 拒绝、hitzones/affinities 表校验）、默认值（缺省频道 = None 继承、倍率缺省 1.0）。
- 装配：`xtask/dep_rules.json` 登记新 crate；`tests_baseline.json` 增加 crate 基线。

### H1 — 判定核心 `CombatWorld`

- 实现 `CombatWorld`：actor 绑定/解绑、姿态与动作快照输入（含 `PoseSnapshot` 与 root 矩阵）、时间窗 `[start,end)`、显式激活、频道解析优先级与过滤、无敌/部位禁用、命中台账与多段命中、同帧聚合、稳定排序、事件缓存（`Hit`/`Resource`/`Notice`，`seq` 规则）、统计。
- 数据原语：资源表（initial/min/max/regen）、攻击侧 `cost`、目标侧 `durability`（absorb/threshold、absorbed/raw/damage 拆分）、耗尽自动失效与 `hurtbox_broken`/`hitbox_disabled`；`HitCounters`（分类计数、dealt、combo_timer 递减与连段窗口、`last_hit_frame`）；`hitzones`/`affinities` 因子分解。
- `attach`：root / `bone:<name>` / `socket:<name>` 用传入 `PoseSnapshot` 解析，缺失跳过并计 `missing_attach`。
- 单测覆盖：
  - 时间窗（边界 start 含/end 不含、跨窗口 dt、取消/结束/teleport 清台账、显式激活时长）；
  - 命中聚合（同组多 hitbox、多 hurtbox 优先级/倍率/标签合并）；
  - 台账（默认一次、`max_hits` 与 `rehit_interval`、过滤/聚合丢弃不消耗、不扣耐久）；
  - 频道继承（优先级各层、显式 `channels` 覆盖、显式 `[]`/None 恢复继承、`"*"`、未知频道空交集、频道切换同帧生效、无效名拒绝）；
  - 数据（武器 cost 每次命中扣、只命中才扣；shield absorb 吸收/穿透/耗尽 broken + 下帧过滤；threshold 固定扣；耐久不参与时 absorbed=0；hitzones 查表与缺省；affinities actor 级与 hurtbox 覆盖；element 为空时 1.0；因子分解与最终 damage 数值）；
  - 计数（received_total/分类计数/dealt_total、combo 窗口内递增/超窗重置/窗口 0 时=1、reset_counters 不影响台账与资源）；
  - 骨骼挂点（bone/socket 世界矩阵变换、缺失/多义跳过 + `missing_attach`）；
  - 扫掠（高速挥砍不漏判、`sweep:false` 退回静态）；
  - 确定性（同输入两次运行事件逐字段一致、actor 插入/步进顺序无关、NaN 输入拒绝）。
- 验收：纯 CPU 测试全绿；不涉及场景/命令面。

### H2 — 宿主 DTO、Runtime 装配与脚本 API

- `r3e-core::host::combat`：`CombatHost` / `CombatReq` / `CombatRsp` / `CombatEventDto` 等 f64 DTO / `NullCombatHost`。
- `r3e-runtime`：`combat_host.rs` 模板扫描与 `CombatHost` 实现；接入 `terrain_host::script_host` 与 `EngineApp`，帧末 post-update 快照收集与自动结算；读取 `ActionMotionHost` 的 `action.elapsed/cancelled/finished`、生效频道、`attributes_eff.outgoing_scale`；注入场景 `ChannelRegistry`；注入 `ScenePosePort`（`PoseSnapshot`）支持 `bone:`/`socket:` attach；重载 clear。
- `r3e-script/src/api/combat.rs`：`combat_*` 命令与 `ScriptContext.combat`；同步 `cmd_spec`、能力清单、命令契约测试、prefab 规格计数。
- 测试：`r3e-core` DTO 默认/trait 行为；`r3e-runtime` 宿主 roundtrip、动作绑定自动窗、频道继承（切 `motion_set_channels` 后同帧影响命中）、`combat_channel` 覆盖、耐久与计数命令、事件同帧/下一帧、reload clear、骨骼/挂点 attach；`r3e-script` 脚本命令多组（创建/激活/频道/事件/无敌/耐久/计数/肉质）。
- 验收：commands 计数按新增命令更新；既有回放金标不漂。

### H3 — 样例场景、受击反馈与文档

- 新增 `assets/combat/` 示例模板：`greatsword_hero.json`、`dummy_default.json` / `dummy_red.json` / `dummy_blue.json`（频道显式覆盖）、耐力/护盾木桩（durability）、肉质头/身木桩（hitzones + affinities）。
- 扩展 `greatsword_verify` 或新增 `combat_verify` headless 场景脚本：
  - 攻击窗内命中木桩、窗外不命中；连段多段 `max_hits`/`rehit_interval`；
  - 频道承接：默认频道只命中 default 木桩；切 `red` 频道后能命中红木桩且红门同时变为移动阻挡；切蓝同理；切回恢复；视野频道切换只影响可见性不影响命中；`combat_channel` 覆盖验证移动/战斗解耦；
  - 肉质/克制：头/身倍率、火/冰克制倍率、因子分解数值断言；
  - 耐久：武器命中消耗、未命中不消耗、耗尽 hitbox 失效；护盾吸收 60 点后 `hurtbox_broken` 并后续命中落到 body；
  - 计数：累计被击数/分类计数/连段计数与重置；无敌帧挡第二击；按 `HitEvent` 扣血/推击退/播受击动画；
  - 输出 HUD 断言（命中次数/部位/倍率/最终 HP/资源/计数）并自动跑帧稳定。
- 文档：`docs/ASSETS.md` 增 Combat 资产格式与校验清单；契约 v4 §Combat（注明频道承接 H7、数据原语 H10–H14）；方案文档记录 C17 解决状态；示例/README 说明如何用脚本消费事件与注入/回写耐久/计数。
- 验收：headless 自动运行 exit 0、断言全过；测试基线刷新；`cargo xtask verify` 全绿。

### H4 — 可选后续（不阻塞 H0–H3）

- `r3e-render` 调试线框 pass 与编辑器 gizmo（挂 `--combat-debug`）。
- 战斗状态快照导出/导入（`combat_export_state`/`combat_import_state`）用于存档/回滚；环境/投射物独立判定源（无攻击者 API）；状态效果/韧性/部位破坏阶段规则；网络预测/回滚补偿。
- 若未来要「挥空也消耗耐久」或「攻击动作起始扣耐久」，用脚本在动作开始时 `combat_add_resource(actor, id, -cost)` 即可，不必改核心（或后续加模板 `action_cost`）。

---

## 14. 验收清单（总）

1. **玩法语义**：动作绑定时间窗、显式激活、同组聚合、多段重击、部位优先级/倍率/标签、无敌/禁用部位、自伤禁止、台账/计数口径全部有单测钉住。
2. **频道承接**：优先级 5 层、显式覆盖与清除恢复继承、`"*"`、未知频道空交集、与移动/视野共用同一 `ChannelRegistry`、切频道同帧生效且不触发物理去穿；`greatsword_verify` 可人眼验证「切红频道后红门阻挡 + 红目标可命中 + 蓝目标不可命中」。
3. **数据层**：攻击侧耐久消耗与失效；目标侧 absorb/threshold、吸伤、耗尽 broken 与下帧过滤、修复/重置；`hitzones` 查表与默认；`affinities` 两级表与 element 为空；`HitEvent` 因子分解与 `damage` 数值；`HitCounters` 分类/连段/重置；所有边界（0 倍率、资源不足、跨帧耗尽）有测试。
4. **确定性**：actor 顺序无关、固定输入两次运行事件逐字段一致、非法输入拒绝且不污染状态、同帧事件顺序稳定。
5. **集成**：runtime 宿主、脚本命令、资产扫描、场景重载清理、与 `motion_*` 动作时间对齐、`ScenePosePort` 骨骼/挂点 attach；`NullCombatHost` 全空不 panic。
6. **回归**：P0.5–P4 现有测试全绿、回放金标 `385482eb033d2964` 不漂；新命令/新 crate 后的基线、能力清单与 `cargo xtask verify` 全绿。
7. **可调试**：`combat_stats` / `combat_state` / `combat_counters` / `combat_debug_boxes` 能定位「没打中」属于时间窗、频道（含来源）、无敌/禁用、台账还是几何原因，以及耐久/计数的当前值与变化来源。

---

## 15. 风险与替代方案

| 风险 | 影响 | 缓解 |
|---|---|---|
| 帧末统一结算导致玩法脚本下一帧才看到命中 | 受击反馈延迟 1 帧（约 16.7ms） | 提供显式 `combat_resolve()` 同帧路径；默认自动模式保证顺序确定性；后续如需零延迟可在脚本 on_update 内显式结算 |
| 频道默认继承导致「换移动频道意外改命中」 | 玩法预期偏差 | 优先级与来源写入 `combat_state`；需要分离时模板写死 `channels` 或 `combat_channel` 覆盖；测试钉死切换行为；`greatsword_verify` 人眼验证 |
| 数据原语过度泛化/不够用 | 维护负担或需求缺口 | 只保留资源池/累计计数/查表倍率/因子分解四类通用原语；HP、死亡、装备、元素反应、韧性等由脚本消费事件实现；后续按实际需求扩展而非预埋复杂规则引擎 |
| 耐久同帧多个命中顺序歧义 | 结果依赖顺序 | §5.5 固定按稳定事件序逐个结算资源；部位 broken 下帧生效；测试钉死 |
| 骨骼挂点缺失/多义 | 武器判定丢失或误判 | H1 跳过体积并计 `missing_attach`，debug 可见；不回退 root（避免静默打偏）；H3 样例覆盖 |
| 扫掠保守体积导致擦边多判 | 偶尔命中范围略大于视觉 | 形状配置留余量；逐 hitbox 可关 `sweep`；命中点/法线取保守最近点；用测试夹具覆盖 |
| 与物理刚体/渲染层耦合 | 破坏现有分层与确定性 | `r3e-combat` 纯 `r3e-core` + glam/serde；不引用 Rapier/render；调试线框独立可选 pass；只读 `SkeletonPosePort` |
| 新脚本命令/新 crate 抬高门禁 | verify 测试基线/依赖检查失败 | 按 H0–H3 每阶段同步 dep_rules、tests_baseline、cmd_spec、capabilities、文档；每阶段跑完整 verify |
| 现有场景/金标漂移 | 回归断言失败 | 默认不绑定不执行；Combat 运行态不写 Scene；既有场景不改；新场景单独夹具 |
| 模板数据版本演进 | 字段改动破坏旧模板 | `schema_version` + `deny_unknown_fields`；新增字段一律可选带 `serde(default)`；破坏性变更升版本 |

---

## 16. 结论与建议

按推荐决策 H1–H15 实施：先做纯 `r3e-combat` 数据层与判定核心（H0/H1，零命令面、低风险），其中频道承接（H7）与数据原语（H10–H14：耐久、被击中数、肉质、克制）作为 H0 校验与 H1 核心的一等公民一起实现；再接 `CombatHost`、runtime 装配、C15 骨骼/挂点与脚本命令（H2）；最后做 `assets/combat` 样例、`greatsword_verify` 频道/耐久/肉质/计数验收与文档门禁收口（H3）；调试线框、状态快照与环境伤害源留 H4。这样既补齐 C17 的 hitbox/hurtbox 能力，又让战斗命中资格与既有碰撞频道同源、不破坏 P1–P4 冻结契约与回放金标，并为后续耐久/累计统计/肉质与克制数据留出确定性、可扩展的承载层。
