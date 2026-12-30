# 攻击受击判定 Hitbox / Hurtbox 设计方案（方案稿 v3）

- 状态：**方案稿 v3（2026-12-27，待拍板；在 v2 基础上补齐「防御/硬直/顿帧/连段修正/防御条与破防/无敌帧抑制」数据层，并统一为可配置的响应模型；2026-12-28 增补 H21「Boss 多阶段切换 hitbox/hurtbox」并完成 H0/H1 纯 CPU 实现：`crates/r3e-combat`）**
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

### v2 → v3 变更摘要（新增 H16–H20）

1. **战斗响应模型 `ResponseDef`（H16）**：补齐命中硬直 `hitstun`、防御硬直 `blockstun`、顿帧 `hitstop` / `block_hitstop`、击退建议 `knockback_speed`、格挡削减 `guard_damage`、削血比例 `chip_ratio`、可防御开关 `blockable`、顿帧作用域 `hitstop_scope`；模板根给默认值，hitbox/hurtbox 可逐字段覆盖（`Option<T>`：未写=继承）。
2. **防御状态机（H17）**：目标新增 `GuardDef` 与防御状态 `None / Guarding / HitStun / BlockStun / GuardBroken`；脚本用 `combat_guard(actor, enabled)` 进入/退出防御；格挡需 `Guarding && blockable &&（front_only 时的正面夹角）`，不可防御攻击无视格挡；被击中进入 `HitStun` 并清空防御、格挡进入 `BlockStun`、破防进入 `GuardBroken`+`guard_break_stun`。
3. **牵制与破防（H18）**：防御条复用 `resources[]` 资源池（`GuardDef.resource`，即 guard bar）；每次被格挡按 `guard_damage × 连段/抗性缩放` 扣减并发 `ResourceEvent(source="guard_block")`；归零触发 `guard_broken` 通知、可选 `reset_guard_on_break` 回满、`regen_delay_sec` 延迟恢复、`guard_break_immunity_sec` 破防保护；破防后正常受伤（无法格挡）。
4. **顿帧（H16/H19）**：`hitstop`/`block_hitstop` 乘以 `1 - hitstop_resist`，按 `hitstop_scope`（`target` 默认 / `both`）写入事件并记入 actor 的 `hitstop_remaining`；Combat 只维护确定性的计时与状态，**不直接暂停 MotionRuntime/动画**（由脚本/上层消费事件或读取 `combat_state` 实现表现层顿帧）。
5. **连段修正（H19）**：`combo_scaling` 以目标 `combo_hits` 为索引配置表（不足取最后一项）：`damage_scales` / `hitstun_scales` / `blockstun_scales` / `guard_damage_scales`；命中与格挡事件输出缩放后的数值与因子（`combo_damage_scale` / `combo_hitstun_scale` / `combo_blockstun_scale` / `combo_guard_scale`）；`combo_window_sec` 仍控制连段窗口，格挡不递增 `combo_hits`，但块事件使用 `max(combo_hits,1)` 索引。
6. **无敌帧抑制（H17）**：`combat_invulnerable` 期间命中/格挡/耐久/计数/硬直/顿帧/破防全部不生效（`suppressed_invulnerable` 计数），不写台账；`Guarding` 也不产生任何效果。`ignore_invulnerable` 预留给特殊技能（默认 false）。
7. **事件与查询扩展**：新增 `kind="block"` 的 `BlockEvent`（含削血、防御条前后值、是否破防、blockstun/hitstop、连段因子）；`HitEvent` 增 `hitstun/hitstop/combo_damage_scale/combo_hitstun_scale/guard_damage_scale`；`CombatNotice` 增 `guard_broken`/`guard_recovered`；统计增 `blocks/guard_breaks`；`HitCounters` 增 `blocked_total/guard_breaks`；`combat_state` 增 `defense` 状态与各计时器剩余秒。
8. **可配置性（H20）**：全模型分层配置——引擎内置默认值 → `CombatSpec.response` 模板默认 → hitbox/hurtbox `response` 逐字段覆盖 → 运行期命令（`combat_guard` / `combat_invulnerable` / `combat_set_resource` / `combat_set_guard`）；数值范围/表长/未知字段校验统一，默认值与旧模板兼容（不写新字段时 `hitstun/blockstun/hitstop/guard_damage/chip=0`、`blockable=true`、无 `guard` 则无法格挡、连段表缺省 `[1.0]`），不影响既有回放金标。

### v3 增补（H21：Boss 多阶段切换 hitbox）

1. **数据字段**：`CombatSpec.phases: Vec<String>`（可选声明，缺省空 = 暂不限制）；`HitboxDef.phase: Option<String>` / `HurtboxDef.phase: Option<String>`，省略 = 任意阶段常驻；给出则仅当 actor 当前阶段与之相等时生效/存在（hitbox 不参与激活与过滤，hurtbox 不参与受击判定）。
2. **运行期命令**：`CombatWorld::set_phase(actor, Option<&str>)`（脚本侧 H2 接为 `combat_phase(actor, phase?)`）。`None` = 清除阶段；切换成功时**清空该 actor 命中台账、显式激活与扫掠缓存**（新攻击实例），并追加 `CombatNotice { kind: "phase_changed", actor, id: 新阶段名(清除时为空) }`；**资源、防御条及其恢复延迟、guard_enabled、硬直/顿帧/无敌/破防计时、累计计数全部保留**。
3. **过滤顺序**：阶段过滤在时间窗/部位启用之前（act 「阶段不匹配 → 视为该体积不存在」，不写台账、不消耗资源、不计入 suppressed_*）；命中聚合/优先级/标签合并仅在当前生效体积集合内进行。
4. **校验**：`phases` ≤ 16、每个非空 ≤ 32 字符且无空白/控制符、唯一；box `phase` 同规则；若 `phases` 非空则任何 box 的 `phase` 必须已声明，否则加载期拒绝；未声明 `phases` 时允许自由命名（便于单模板内多形态）。运行期 `set_phase` 非法名/未声明阶段/未绑定 actor 返回 `false` 并计 `rejected_inputs`。
5. **测试**：hitbox 阶段过滤（None/p1/p2 常驻与专属）、hurtbox 多阶段选优（p1 core / p2 exposed 倍率差异）、`set_phase` 校验与 `phase_changed` 通知、切换清台账/显式激活且保留资源/计数/防御状态、hitbox 与 hurtbox 各自只受所属 actor 阶段约束。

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
| H16 | 战斗响应数据（v3 新增） | 模板根 `response` 给默认；hitbox/hurtbox 可用 `response`（全 `Option` 字段）逐项覆盖。字段：`hitstun`、`blockstun`、`hitstop`、`block_hitstop`、`knockback_speed`、`guard_damage`、`chip_ratio`、`blockable`、`hitstop_scope`（`target`/`both`） | 硬直/顿帧/击退/削血/可防御一次配置完；引擎只做确定性计时与数值，不驱动位移/动画；未配置时全 0 或默认不影响既有行为 |
| H17 | 防御状态与无敌帧（v3 新增） | 每 actor 防御状态：`None / Guarding / HitStun / BlockStun / GuardBroken`，由运行期计时器与 `guard_enabled` 派生；脚本 `combat_guard(actor, enabled)` 启停；格挡条件 = `Guarding && blockable && 非无敌 &&（front_only 时命中方向在正面夹角内）`；不可防御攻击 `blockable=false` 直接命中。无敌期间一律不触发命中/格挡/耐久/硬直/顿帧/计数/破防，只计 `suppressed_invulnerable`；`ignore_invulnerable`（hitbox，默认 false）预留 | 明确「防御状态」与「无敌帧」两个独立开关：无敌优先级最高；防御不清空受击硬直；`HitStun/GuardBroken` 会清除 `guard_enabled` 并要求脚本硬直结束后重新开启防御；`BlockStun` 结束回到 `Guarding`；`HitStun/BlockStun/GuardBroken` 计时取 `max(现有, 新值)` 避免弱招缩短硬直 |
| H18 | 牵制与破防：guard bar（v3 新增） | 模板 `guard: { resource, front_only, front_arc_deg, guard_break_stun, reset_guard_on_break, regen_delay_sec, guard_break_immunity_sec }`；防御条复用 `resources[]` 资源池（`guard.resource` 必须引用已声明资源）；被格挡按 `guard_damage × 连段缩放 × 目标 guard_damage_taken_scale` 扣减该资源，归零触发 `guard_broken` 通知 + `GuardBroken` 状态 + 可选回满 + `regen_delay_sec` 内暂停恢复；破防保护期内不再触发第二次破防 | 一套资源池同时承载武器耐久/护盾耐久/防御条，避免多套并行数值；破防只改变防御状态与通知，破防后的受击/倒地仍由模板状态机与脚本决定；`GuardBroken` 期间按普通命中结算（无格挡） |
| H19 | 顿帧与连段修正（v3 新增） | `hitstop_effective = max(0, hitstop × (1 - hitstop_resist))`，格挡用 `block_hitstop`；按 `hitstop_scope` 写到 target（默认）或双方 `hitstop_remaining`，事件带最终值；Combat 只维护计时与查询，不暂停 MotionRuntime/动画。`combo_scaling { damage_scales[], hitstun_scales[], blockstun_scales[], guard_damage_scales[] }` 取目标模板，索引 = 连段计数（clean hit 用本次递增后的 `combo_hits`，block 用 `max(combo_hits,1)`），越界取最后一项；`hitstun/blockstun/guard_damage` 乘对应缩放，`raw_damage` 乘 `damage` 缩放 | 连段修正完全表驱动、可逐段配置（例如 `[1.0, 0.9, 0.8, 0.7]`）；默认缺省 `[1.0]` 无缩放；顿帧作为「建议/状态」而非引擎直接停表，保持 Combat ↔ MotionRuntime 单向解耦；后续可接 runtime 顿帧钩子 |
| H21 | Boss 多阶段 hitbox/hurtbox 切换（v3 增补） | 模板可选声明 `phases: Vec<String>`；hitbox/hurtbox 增 `phase: Option<String>`（省略 = 任意阶段常驻，给出则仅 actor 当前阶段匹配时生效/存在）；新增命令 `set_phase(actor, Option<&str>)`（脚本 `combat_phase(actor, phase?)`）：校验阶段名（非空 ≤32 无空白；声明 phases 时须在表内），变化时清命中台账/显式激活/扫掠缓存并发 `phase_changed` 通知，资源/防御条/计时/计数保留；阶段过滤先于时间窗与部位启用（不匹配 = 体积不存在） | Boss 换阶段切换判定体积与受击弱点，无需重绑模板或改资产；阶段名可自由命名（未声明 phases）或显式约束；测试覆盖 p1/p2 命中与受击选优、切换清实例与状态保留 | `combat_phase` 脚本命令本身属 H2；H1 提供纯 Rust API `CombatWorld::set_phase` |
| H20 | 数据层可配置性（v3 新增） | 分层：内置默认值 → `CombatSpec.response` / `combo_scaling` / `guard` / `resources` → hitbox/hurtbox `response`（`Option` 逐项覆盖）与 `hitzones`/`affinities`/`durability` → 运行期命令（`combat_guard` / `combat_invulnerable` / `combat_set_resource` / `combat_add_resource` / `combat_reset_counters` 等）；禁止公式脚本化/表达式，只做确定性数值与表查 | 配置可读、可校验、可热重载（新增绑定生效）；所有新字段可选带默认值，旧模板零改动；数值范围/表长/未知键在加载期统一拒绝（见 §9）；后续新增字段遵循可选 + `serde(default)` + schema_version 演进 |

---

## 2. 概念与边界

### 2.1 定义

- **Hitbox（攻击判定体）**：归属于攻击者（attacker），只在动作的指定时间窗内生效（或脚本显式激活），描述「这一击用多大、在哪里的体积、什么伤害类型与元素、基础威力、由哪件武器/资源买单」。
- **Hurtbox（受击判定体）**：归属于目标（target），按部位（身体/头/护盾/武器等）定义若干体积、优先级、受击倍率、肉质表、可选耐久资源，描述「哪里可以被命中、不同伤害打上去倍率多少、这一层护盾还有多少耐久」。
- **命中事件 `HitEvent`**：一次 `attacker hitbox × target hurtbox` 成功判定的结果，含命中点/击退方向/因子分解/最终伤害/累计计数，是引擎交给玩法脚本的主产物。
- **资源事件 `ResourceEvent`**：耐久/防御条等资源池变化（命中消耗、命中吸收、格挡扣减、脚本修改）；耗尽时派生 `hurtbox_broken` / `hitbox_disabled` / `guard_broken` 通知事件。
- **格挡事件 `BlockEvent`**：一次命中被目标防御状态格挡成功的判定结果，含削血/防御条扣减/防御硬直/顿帧/是否破防，与 `HitEvent` 并列交给脚本。
- **防御状态 `DefenseState`**：`None`（正常）/ `Guarding`（脚本开启防御）/ `HitStun`（命中硬直）/ `BlockStun`（防御硬直）/ `GuardBroken`（破防僵直）；由计时器与 `guard_enabled` 确定性派生，查询 `combat_state` 可见。
- **顿帧 `hitstop`**：一次命中/格挡后建议的命中停顿秒数；随事件输出并记入 actor 的 `hitstop_remaining`，由脚本/上层决定如何暂停动画与运动。
- **无敌帧**：`combat_invulnerable` 设置的期间，任何命中/格挡/耐久/计数/硬直/顿帧/破防均不生效。
- **Hit Group（命中组）**：同一次逻辑攻击的分组 id；用于同帧多 hitbox 聚合与「每目标只命中一次 / 多段命中间隔 / 最大次数」台账。
- **Effective Channel（生效战斗频道）**：按 H7 优先级解析出的命中资格频道掩码，与移动碰撞/光学视野同一 `ChannelRegistry`。

### 2.2 明确不做的事

1. **不进入物理世界**：不创建 Rapier 刚体/碰撞体，不阻挡角色移动，不参与地面/墙/传感器/MoveOutcome；攻击判定是纯几何查询（H15）。
2. **不直接改变移动状态**：命中后击退/浮空/受击位移由脚本 `motion_push_external` 或 `motion_request_action` 完成；判定层只给命中点/击退方向/因子。
3. **不内置 HP/死亡/装备养成/动作表现**：`damage` 是建议值；`payload` 不解释；耐久资源、累计计数、硬直/顿帧计时、防御状态是通用原语，是否扣血/播受击动画/真正暂停运动仍归脚本或上层表现层（Combat 不直接暂停 MotionRuntime/动画）。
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
    /// 可选声明的阶段名表（H21 Boss 多阶段）；不空时 hitbox/hurtbox 的 phase 必须已声明。
    #[serde(default)]
    pub phases: Vec<String>,
    /// 克制属性表：element → 倍率；hitbox.element 命中时查表，缺省 1.0。
    #[serde(default)]
    pub affinities: BTreeMap<String, f32>,
    /// 连段统计窗口（秒）；0（默认）= 不启用连段，每次命中 combo_hits = 1。
    #[serde(default)]
    pub combo_window_sec: f32,
    /// 连段修正表（v3，按目标 combo_hits 索引；缺省全 [1.0]）。
    #[serde(default)]
    pub combo_scaling: ComboScalingDef,
    /// 战斗响应默认值（v3；hitbox/hurtbox 的 response 逐项覆盖它）。
    #[serde(default)]
    pub response: ResponseDef,
    /// 防御配置（v3；缺省 = 该 actor 无法格挡，所有命中按 clean hit 处理）。
    #[serde(default)]
    pub guard: Option<GuardDef>,
    #[serde(default)]
    pub resources: Vec<ResourceDef>,
    #[serde(default)]
    pub hitboxes: Vec<HitboxDef>,
    #[serde(default)]
    pub hurtboxes: Vec<HurtboxDef>,
}

/// 战斗响应默认值（v3）：控制命中/格挡时的硬直、顿帧、击退建议、削血与防御条削减。
/// 所有字段可选默认；hitbox/hurtbox 的 `response` 用同名 Option 字段逐项覆盖。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseDef {
    /// 命中硬直（秒，0 = 不进入 HitStun；>= 0 有限，<= 60）。
    #[serde(default)]
    pub hitstun: f32,
    /// 防御硬直（秒，格挡成功时进入 BlockStun；>= 0 有限，<= 60）。
    #[serde(default)]
    pub blockstun: f32,
    /// 命中顿帧（秒，作用域见 hitstop_scope；>= 0 有限，<= 2）。
    #[serde(default)]
    pub hitstop: f32,
    /// 被格挡时的顿帧（秒；>= 0 有限，<= 2）。
    #[serde(default)]
    pub block_hitstop: f32,
    /// 命中/格挡时的击退速度建议（m/s；>= 0 有限，<= 100；脚本可乘属性/换算位移）。
    #[serde(default)]
    pub knockback_speed: f32,
    /// 格挡时对防御条造成的扣减（"破防值"；>= 0 有限，<= 1e6）。
    #[serde(default)]
    pub guard_damage: f32,
    /// 被格挡时穿透的削血比例（0..=1；基于 raw_damage 乘该比例）。
    #[serde(default)]
    pub chip_ratio: f32,
    /// 是否可被防御（默认 true；false = 不可防御，无视 Guarding 直接命中）。
    #[serde(default = "default_true")]
    pub blockable: bool,
    /// 顿帧作用域："target"（默认，只记目标 hitstop_remaining）| "both"（双方都记）。
    #[serde(default = "default_hitstop_scope")]
    pub hitstop_scope: String,
}

/// 逐项覆盖（hitbox/hurtbox 用）：未写 = 继承 `CombatSpec.response`；写 null/省略同未写。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseOverride {
    #[serde(default)]
    pub hitstun: Option<f32>,
    #[serde(default)]
    pub blockstun: Option<f32>,
    #[serde(default)]
    pub hitstop: Option<f32>,
    #[serde(default)]
    pub block_hitstop: Option<f32>,
    #[serde(default)]
    pub knockback_speed: Option<f32>,
    #[serde(default)]
    pub guard_damage: Option<f32>,
    #[serde(default)]
    pub chip_ratio: Option<f32>,
    #[serde(default)]
    pub blockable: Option<bool>,
    #[serde(default)]
    pub hitstop_scope: Option<String>,
}

/// 防御配置（v3）：有 guard 才可格挡；防御条复用 resources[]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardDef {
    /// 防御条资源 id（必须引用已声明 resources[]；耗尽即破防）。
    pub resource: String,
    /// 是否只格挡正面（默认 true；按目标 facing 与命中方向夹角判定）。
    #[serde(default = "default_true")]
    pub front_only: bool,
    /// 正面半角（度，默认 60；总防御角 120°；> 0 且 <= 180）。
    #[serde(default = "default_guard_arc")]
    pub front_arc_deg: f32,
    /// 破防后硬直（秒，默认 1.0；> 0 有限，<= 60）。
    #[serde(default = "default_one")]
    pub guard_break_stun: f32,
    /// 破防时是否把防御条立即回满（默认 true）。
    #[serde(default = "default_true")]
    pub reset_guard_on_break: bool,
    /// 防御条在最近一次被格挡后延迟多少秒才开始自然恢复（默认 0；>= 0 有限，<= 60）。
    #[serde(default)]
    pub regen_delay_sec: f32,
    /// 破防后对应时间内不会被再次破防（默认 0；>= 0 有限，<= 60）。
    #[serde(default)]
    pub guard_break_immunity_sec: f32,
}

/// 连段修正表（v3）：索引 = 连段计数（clean hit 用本次递增后的 combo_hits；
/// block 事件用 max(combo_hits,1)）；不足取最后一项；缺省 [1.0]。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComboScalingDef {
    #[serde(default = "default_scale_table")]
    pub damage_scales: Vec<f32>,
    #[serde(default = "default_scale_table")]
    pub hitstun_scales: Vec<f32>,
    #[serde(default = "default_scale_table")]
    pub blockstun_scales: Vec<f32>,
    #[serde(default = "default_scale_table")]
    pub guard_damage_scales: Vec<f32>,
}

fn default_scale_table() -> Vec<f32> {
    vec![1.0]
}
fn default_hitstop_scope() -> String {
    "target".to_string()
}
fn default_guard_arc() -> f32 {
    60.0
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
    /// 反应覆盖（v3）：未写字段继承 CombatSpec.response。
    #[serde(default)]
    pub response: ResponseOverride,
    /// 被格挡时是否也消耗攻击侧 cost（默认 false；仅 clean hit 消耗）。
    #[serde(default)]
    pub cost_on_block: bool,
    /// 是否无视目标无敌帧（默认 false；预留给特殊技能，默认无敌挡掉全部效果）。
    #[serde(default)]
    pub ignore_invulnerable: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub payload: Option<String>,          // 不透明 JSON 字符串 ≤ 512 B
    /// Boss 多阶段（H21）：仅 actor 当前阶段等于该值（或省略）时生效。
    #[serde(default)]
    pub phase: Option<String>,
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
    /// 反应覆盖（v3）：未写字段继承 CombatSpec.response。
    #[serde(default)]
    pub response: ResponseOverride,
    /// 硬直抗性（0..=1，默认 0；有效 hitstun/blockstun = 反应值 × (1 - stun_resist)）。
    #[serde(default)]
    pub stun_resist: f32,
    /// 顿帧抗性（0..=1，默认 0；有效 hitstop = 反应值 × (1 - hitstop_resist)）。
    #[serde(default)]
    pub hitstop_resist: f32,
    /// 受到格挡削减的倍率（>= 0 有限，默认 1.0；乘到 guard_damage 上）。
    #[serde(default = "default_one")]
    pub guard_damage_taken_scale: f32,
    /// 玩法标签（head/limb/weapon/shield 等）。
    #[serde(default)]
    pub tags: Vec<String>,
    /// 世界/阵营频道：显式给出则覆盖 actor 生效频道；省略 = 继承（H7）。
    #[serde(default)]
    pub channels: Option<Vec<String>>,
    /// Boss 多阶段（H21）：仅 actor 当前阶段等于该值（或省略）时存在。
    #[serde(default)]
    pub phase: Option<String>,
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
    Block(BlockEvent),        // v3：被格挡成功的命中
    Resource(ResourceEvent),
    Notice(CombatNotice),
}

/// 防御状态（v3，查询与事件中的稳定字符串：none / guarding / hitstun / blockstun / guard_broken）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DefenseState {
    #[default]
    None,
    Guarding,
    HitStun,
    BlockStun,
    GuardBroken,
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
    pub raw_damage: f32,          // base_damage * 四个倍率 * combo_damage_scale
    pub absorbed_damage: f32,     // 被目标耐久吸掉的部分（无则 0）
    pub damage: f32,              // raw_damage - absorbed_damage（建议扣血值）
    // ---- 响应与连段修正（v3）----
    pub combo_damage_scale: f32,  // 连段伤害修正（目标 combo_scaling.damage_scales[idx]）
    pub combo_hitstun_scale: f32, // 连段硬直修正
    pub hitstun: f32,             // 有效命中硬直（秒）：response.hitstun * combo_hitstun_scale * (1 - stun_resist)
    pub hitstop: f32,             // 有效顿帧（秒）：response.hitstop * (1 - hitstop_resist)
    pub knockback_speed: f32,     // 击退速度建议（m/s，未乘属性；脚本可转位移）
    pub target_defense_after: String, // 本次命中后目标防御状态：none / hitstun
    // ---- 命中与累计 ----
    pub hit_index: u32,           // 当前攻击实例对该目标第几次命中（1 起）
    pub target_received_total: u32, // 目标累计被击数（含本次）
    pub target_combo_hits: u32,   // 目标当前连段命中数（含本次；未启用连段窗口时 = 1）
    pub swept: bool,              // 是否由扫掠（非纯静态重叠）产生
    pub tags: Vec<String>,        // hitbox.tags ∪ hurtbox.tags（去重保序）
    pub payload: Option<String>,  // hitbox.payload 原样透传
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockEvent {
    pub seq: u64,
    pub frame: u64,
    pub attacker: String,
    pub target: String,
    pub attack_id: String,
    pub hitbox_id: String,
    pub hurtbox_id: String,
    pub group: String,
    pub point: Vec3,
    pub normal: Vec3,
    pub damage_type: String,
    pub element: Option<String>,
    pub raw_damage: f32,          // 与 HitEvent 同口径（已乘 combo_damage_scale）
    pub chip_damage: f32,         // raw_damage * chip_ratio（削血建议值）
    pub guard_damage: f32,        // guard_damage * combo_guard_scale * guard_damage_taken_scale
    pub guard_before: f32,        // 格挡前防御条资源当前值
    pub guard_after: f32,         // 格挡后防御条资源当前值
    pub guard_broken: bool,       // 本次格挡是否触发破防
    pub combo_guard_scale: f32,
    pub combo_blockstun_scale: f32,
    pub blockstun: f32,           // 有效防御硬直（秒）：response.blockstun * combo_blockstun_scale * (1 - stun_resist)
    pub hitstop: f32,             // response.block_hitstop * (1 - hitstop_resist)
    pub knockback_speed: f32,
    pub target_defense_after: String, // blockstun / guard_broken
    pub hit_index: u32,           // 攻击实例对该目标第几次接触（含格挡；与台账一致）
    pub target_blocked_total: u32, // 目标累计格挡数（含本次）
    pub swept: bool,
    pub tags: Vec<String>,
    pub payload: Option<String>,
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
    pub source: String,           // "hit_cost" | "hit_absorb" | "hit_threshold" | "guard_block" | "guard_break_reset" | "script" | "bind"
    pub hit_seq: Option<u64>,     // 若由命中/格挡触发，指向对应 HitEvent.seq / BlockEvent.seq
    pub link: Option<String>,     // 触发方 id（hitbox id / hurtbox id）
    pub tags: Vec<String>,        // 资源 id 原样透传即可；保留扩展位
}

/// 通知事件：hurtbox_broken / hitbox_disabled / guard_broken / guard_recovered。
#[derive(Debug, Clone, PartialEq)]
pub struct CombatNotice {
    pub seq: u64,
    pub frame: u64,
    pub kind: String,             // "hurtbox_broken" | "hitbox_disabled" | "guard_broken" | "guard_recovered"
    pub actor: String,
    pub id: String,               // hurtbox id / hitbox id / guard（破防时为 "guard"）
    pub resource: String,
    pub active: bool,             // 失效为 false；恢复/修复为 true 时同样通知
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
    pub blocked_total: u32,       // v3：目标累计格挡数（含本次）
    pub blocked_by_hurtbox: BTreeMap<String, u32>,
    pub guard_breaks: u32,        // v3：目标累计被破防次数
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatStats {
    pub frames: u64,
    pub active_hitboxes: u64,
    pub candidates: u64,
    pub overlaps: u64,
    pub hits: u64,
    pub blocks: u64,              // v3：成功格挡数
    pub guard_breaks: u64,        // v3：破防数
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
- **防御运行态（v3）**：`guard_enabled: bool`（脚本 `combat_guard` 设置）、`hitstun_remaining`、`blockstun_remaining`、`hitstop_remaining`、`guard_break_remaining`、`guard_break_immunity_remaining`、`guard_regen_delay_remaining`、`invulnerable_remaining`（`combat_invulnerable`；`enabled=false` 立即清零，`duration<=0 && enabled` 为常驻，用一个 `bool` 或 `f64::INFINITY` 表示）；每帧解析开头按 `dt` 递减至 0（`guarding` 不受计时器递减影响）。`defense_state()` 派生优先级：`guard_break_remaining > 0` → `GuardBroken`；`hitstun_remaining > 0` → `HitStun`；`blockstun_remaining > 0` → `BlockStun`；`guard_enabled` → `Guarding`；否则 `None`。`CombatStateDto` 输出 `defense` 字符串、各 remaining、`guard_enabled`、`invulnerable_remaining`。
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
| 命中硬直 / 防御硬直 | 根据 `response.hitstun/blockstun`、`stun_resist`、连段修正计算并写入事件/状态计时器 | 进入受击/防御动画，硬直期间禁止输入（读 `combat_state` 或事件） |
| 顿帧 | 根据 `hitstop/block_hitstop`、`hitstop_resist`、`hitstop_scope` 计算并写入事件与 `hitstop_remaining` | 表现层暂停/缩放动画与运动（Combat 不改 MotionRuntime） |
| 防御状态 / 防御条 / 破防 | `Guarding` 状态机、格挡判定、`guard_damage` 扣防御条（复用 resources）、破防状态/通知/保护期、格挡计数 | 防御键输入、盾牌/架势动画、破防演出与惩罚窗口 |
| 连段修正 | 按目标 `combo_hits` 查表缩放伤害/硬直/防御条削减并输出因子 | 配置各连段难度曲线、伤害跳字/提示 |
| 无敌帧 | 维护剩余时间；期间不产生任何命中/格挡/耐久/计数/硬直/顿帧/破防效果 | 闪避/技能 i-frame 调 `combat_invulnerable`、播无敌表现 |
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

0. **阶段过滤（H21）**：hitbox 的 `phase` 与 attacker 当前阶段不匹配 → 视为不生效跳过；target hurtbox 的 `phase` 与 target 当前阶段不匹配 → 视为不存在跳过（均不写台账、不消耗资源、不计入 `suppressed_*`）。
1. **时间窗/激活**：不在窗口内跳过；`hitbox_disabled` 跳过（计 `suppressed_disabled`）。
2. **频道**（H7）：解析 hitbox 生效频道 `H` 与 target hurtbox 生效频道 `T`（按优先级与同一注册表编译为掩码）；`!(H ∩ T)` → 计 `suppressed_channel` 跳过。
3. **部位启用/无敌**：`hurtbox_enabled == false`（模板/脚本关闭/耐久破坏）→ 计 `suppressed_disabled` 跳过；actor 处于无敌帧（`invulnerable_remaining > 0` 或常驻）且 `hitbox.ignore_invulnerable == false` → 计 `suppressed_invulnerable` 跳过（**命中、格挡、耐久、计数、硬直、顿帧、破防全部不触发，也不写台账**；无敌在候选收集前即拦截）。
4. **几何**：AABB 粗筛 → 窄相；无交跳过。
5. **台账**：`(group, hitbox_id, target)` 已达 `max_hits_per_target` 或处于 `rehit_interval` 内 → 计 `suppressed_ledger` 跳过。
6. 收集 `Candidate { target, hurtbox, hitbox, depth, point, normal, swept }`。

同一 attacker 同一 `group` 对同一 target 的多个 Candidate 聚合：
- 命中部位选优：`priority` 降序 → 穿透深度降序 → `hurtbox.id` 升序；
- 合并只产生一条事件（命中分支 `HitEvent` / 格挡分支 `BlockEvent`）：`base_damage`/`damage_type`/`element`/`outgoing_scale`/`response` 取选中候选；`tags` 合并去重；`hitbox_id` 取选中候选；
- 不同 `group` 对同一目标同帧各产生一条事件；最终事件按 `(attacker, target, group, hitbox_id, hurtbox_id)` 稳定排序后顺序发射。

### 5.5 命中/格挡结算顺序（伤害、反应、耐久、防御条、计数、事件）

每帧解析开头（§3 第 2 步）先执行计时器推进：各 actor 的 `hitstun/blockstun/hitstop/guard_break/guard_break_immunity/guard_regen_delay/invulnerable` 剩余秒数按 `dt` 递减至 0（常驻无敌除外）；`combo_timer` 按 `dt` 递减至 0；资源按 `ResourceDef.regen_per_sec` 恢复（防御条资源在 `guard_regen_delay_remaining > 0` 时暂停恢复）。

按 §5.4 稳定排序后的每个最终接触，**按序**执行。先依据**帧初/当前防御状态**判定分支：
- 目标处于 `Guarding`、`guard` 模板存在、`response.blockable == true`、且（`guard.front_only == false`，或攻击者相对目标位于 `guard.front_arc_deg` 正面半角内）→ **格挡分支**（BlockEvent）。若目标已因本帧较早事件进入 `GuardBroken`，则后续接触按 clean hit 处理。
- 其余情况（`None`、`HitStun`、`BlockStun`、`GuardBroken`、未防御/不可防御/攻击来自背后）→ **命中分支**（HitEvent）。

**通用准备**：
- 有效响应 `resp = 合并(CombatSpec.response, hitbox.response, hurtbox.response)`（hitbox 覆盖 hurtbox 覆盖 spec）；`hitstop_scope` 取合并结果。
- 连段修正：对 clean hit 先计算本次命中后的 `next_combo`（`combo_window_sec > 0 && combo_timer > 0 ? combo_hits + 1 : 1`），对格挡用 `idx = max(combo_hits, 1)`；查目标模板 `ComboScalingDef`：`table[min(idx-1, len-1)]`，得到 `combo_damage_scale` / `combo_hitstun_scale` / `combo_blockstun_scale` / `combo_guard_scale`。
- 伤害因子：`hitzone_multiplier`（`hitzones[damage_type]` 或 1.0）、`affinity_multiplier`（`affinities[element]` 或 1.0，无 element = 1.0）、`raw_base = base_damage * hurtbox.multiplier * hitzone_multiplier * affinity_multiplier * outgoing_scale`（`outgoing_scale` 未启用属性 = 1.0）。
- 硬直抗性：`stun_factor = 1.0 - hurtbox.stun_resist.clamp(0, 1)`；顿帧抗性：`hitstop_factor = 1.0 - hurtbox.hitstop_resist.clamp(0, 1)`。

**A. 命中分支（clean hit）**：
1. **伤害与连段**：`raw_damage = raw_base * combo_damage_scale`；`hitstun = max(0, (resp.hitstun * combo_hitstun_scale) * stun_factor)`；`hitstop = max(0, resp.hitstop * hitstop_factor)`；`knockback_speed = resp.knockback_speed`。
2. **攻击侧耐久**：对 hitbox `cost` 中每个 `(resource, amount)`（按 resource id 升序）：
   - `after = clamp(before - amount, min, max)`；产生 `ResourceEvent { source: "hit_cost", hit_seq, link: hitbox.id }`；
   - 若 `before > min && after <= min` 且 `disable_when_depleted` → 该 hitbox 加入 `hitbox_disabled`，追加 `CombatNotice { kind: "hitbox_disabled", active: false }`（下一帧起不再激活）；若 `disable_when_depleted == false`，仅发 `depleted=true` 的资源事件由脚本决定。
   - 若该资源同时是目标防御条资源不相关（攻击者与目标各自资源表独立）；若 actor 自身 `guard.resource` 被 cost 扣减，按普通资源事件处理（不触发破防，破防仅由被格挡触发）。
3. **目标侧耐久**（`hurtbox.durability` 存在时）：
   - `mode == "absorb"`：`absorb_cap = resource_current - min`；`absorbed = min(raw_damage, absorb_cap)`（若 `amount` 给定则再与 `amount` 取 min）；`after = clamp(current - absorbed, min, max)`；`damage = raw_damage - absorbed`；
   - `mode == "threshold"`：`cost = amount.unwrap_or(1.0)`；`after = clamp(current - cost, min, max)`；`absorbed = 0`；`damage = raw_damage`；
   - 产生 `ResourceEvent { source: "hit_absorb" / "hit_threshold", hit_seq, link: hurtbox.id }`；
   - 若 `before > min && after <= min` 且 `disable_on_depleted` → `hurtbox_enabled[id] = false`（**下一帧起**过滤生效，本帧候选已收集），追加 `CombatNotice { kind: "hurtbox_broken", active: false }`。
4. **反应与防御状态**：
   - 目标 `hitstun_remaining = max(hitstun_remaining, hitstun)`；若 `hitstun > 0` → 清空 `guard_enabled`（防御被打断，硬直结束后脚本需重新 `combat_guard(true)`）；本次 `target_defense_after = "hitstun"`（`hitstun == 0` 时若原状态为 None 则 "none"）；
   - 顿帧：`hitstop > 0` 时目标 `hitstop_remaining = max(hitstop_remaining, hitstop)`；`hitstop_scope == "both"` 时攻击者同样取 `max`；Combat 不暂停运动/动画，仅维护计时供脚本/上层读取；
   - `guard_regen_delay_remaining` 不因 clean hit 重置（只由格挡触发，见 B.3）。
5. **累计计数**（H13）：
   - target：`received_total += 1`，`received_by_hurtbox[hurtbox_id] += 1`，对 `hurtbox.tags` 与 `hitbox.tags` 并集（去重、按字典序或合并保序——实现钉死：按 `BTreeSet` 字典序）各递增 `received_by_tag`；`received_by_damage_type[damage_type] += 1`；`received_by_attacker[attacker] += 1`；
   - `combo_hits = next_combo`；`combo_timer = combo_window_sec`；`last_hit_frame = frame`；
   - attacker：`dealt_total += 1`；
   - 事件中写 `target_received_total` / `target_combo_hits`（含本次）。
6. **台账**：该 `(group, hitbox_id, target)` 计数 +1，记录 `last_frame/last_time`。
7. **发射**：`HitEvent`（`seq` 取下一个全局序号）→ 攻击侧 `ResourceEvent`（按 resource id 升序）→ 目标侧 `ResourceEvent` → 对应 `Notice`；均分配递增 `seq`，`hit_seq` 回指本条命中。下一帧 `combat_events()` 按原序返回（不再重排）。

**B. 格挡分支（blocked hit）**：
1. **伤害与削血**：`raw_damage = raw_base * combo_damage_scale`；`chip_damage = raw_damage * resp.chip_ratio.clamp(0, 1)`（削血是建议值，引擎不直接扣 HP/耐久）；`guard_damage = max(0, resp.guard_damage * combo_guard_scale * hurtbox.guard_damage_taken_scale)`；`blockstun = max(0, (resp.blockstun * combo_blockstun_scale) * stun_factor)`；`hitstop = max(0, resp.block_hitstop * hitstop_factor)`；`knockback_speed = resp.knockback_speed`。格挡**不走目标 hurtbox 耐久**（盾/护甲耐久只在 clean hit 消耗）。
2. **攻击侧耐久**：仅当 `hitbox.cost_on_block == true` 时按 A.2 同规则扣减（`source: "hit_cost"`，`hit_seq` 指向 BlockEvent.seq）；否则不扣。
3. **防御条（guard bar）与破防**（`guard.resource` 为已声明资源）：
   - `guard_before = resources[guard.resource]`；`guard_after = clamp(guard_before - guard_damage, min, max)`；产生 `ResourceEvent { source: "guard_block", hit_seq, link: "guard" }`；
   - `guard_regen_delay_remaining = guard.regen_delay_sec`；
   - `guard_broken = false`；若 `guard_before > min && guard_after <= min` 且 `guard_break_immunity_remaining <= 0`：
     - `guard_broken = true`；`guard_break_remaining = max(guard_break_remaining, guard.guard_break_stun)`；`guard_break_immunity_remaining = guard.guard_break_immunity_sec`；清空 `guard_enabled`；
     - 若 `guard.reset_guard_on_break == true` → 资源置回 `max` 并追加 `ResourceEvent { source: "guard_break_reset" }`（`guard_after` 事件字段仍记录破防瞬间值，另在 `ResourceEvent.before/after` 体现回满）；
     - 追加 `CombatNotice { kind: "guard_broken", actor: target, id: "guard", resource: guard.resource, active: false }`；`stats.guard_breaks += 1`；`target.guard_breaks += 1`；
     - 破防瞬间 `target_defense_after = "guard_broken"`（覆盖 BlockStun 优先级：状态派生按 `GuardBroken > HitStun > BlockStun > Guarding`；`blockstun_remaining` 仍按规则写入但因优先级不显示，`GuardBroken` 结束且 `guard_enabled=false` 后落回 `None`）。
4. **防御硬直与顿帧**：
   - 若未破防：`blockstun_remaining = max(blockstun_remaining, blockstun)`；`target_defense_after = blockstun > 0 ? "blockstun" : "guarding"`；`guard_enabled` 保持（BlockStun 结束自动回到 Guarding）；
   - 顿帧同 A.4：目标 `hitstop_remaining = max(..., hitstop)`，`hitstop_scope=="both"` 时攻击者同样；
   - `combo_hits` 不递增、`combo_timer` 不重置；`blocked_total += 1`；`blocked_by_hurtbox[hurtbox.id] += 1`。
5. **台账**：与命中分支共用 `(group, hitbox_id, target)` 台账（计数 +1，记录接触时间；`max_hits_per_target`/`rehit_interval` 限制的是接触次数，不区分命中/格挡）。
6. **发射**：`BlockEvent` → 攻击侧 `ResourceEvent`（仅 cost_on_block 时）→ 防御条 `ResourceEvent`（`guard_block`，若破防回满再追加 `guard_break_reset`）→ `CombatNotice(guard_broken)`；均分配递增 `seq`，`hit_seq` 回指本条 BlockEvent。

其他：
- 被过滤/被聚合丢弃的候选**不扣耐久/防御条、不增计数、不写台账、不触发硬直/顿帧/破防**。
- 显式脚本 `combat_set_resource` / `combat_add_resource` 也发 `ResourceEvent { source: "script", hit_seq: None }`；资源从 min 以下恢复（修复）不额外发 `notice`，但部位可用 `combat_hurtbox(actor, id, true)` 恢复并触发 `Notice { kind: "hurtbox_broken", active: true }`（便于脚本/UI 同步）。
- `combat_reset_counters(actor)` 清空该 actor 的 `HitCounters`（不影响台账与资源）；`combat_reset_hits(actor)` 只清台账（重新允许同一攻击再命中）；`combat_guard(actor, enabled)` 在 `HitStun`/`GuardBroken` 期间置 true 被忽略（返回 false、计 `rejected_inputs`），`false` 始终生效；`combat_invulnerable(actor, true, duration)` 不清除现有硬直状态但期间所有命中/格挡尝试被抑制；无敌结束时清除 `invulnerable_remaining`。
- 顿帧/硬直期间脚本仍可调用 `combat_resolve`/`combat_events`；Combat 不阻止上层推进运动模板（是否冻结/减速动画与位移由上层消费 `combat_state`/事件决定）。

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
    /// v3：开启/关闭防御（Guarding）；HitStun/GuardBroken 期间置 true 返回 false
    SetGuard { actor: &'a str, enabled: bool },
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
    // 便捷默认方法省略（bind/unbind/channel/hurtbox/invulnerable/guard/activate/deactivate/
    // reset_hits/reset_counters/set_resource/add_resource/reset_resource/events/state/counters/stats/debug_boxes/clear）
}
```

DTO 全部 `f64` / `[f64; N]` / `bool` / `String` / 固定枚举字符串（如 `kind: "hit" | "block" | "resource" | "notice"`、`source`、`attach_source`、`defense`、`target_defense_after`），不出现 `glam`、`Rc`、`serde_json::Value`；f32 转换只在 runtime 适配层。`CombatEventDto` 在 v2 字段基础上补充：`block` 的 `raw_damage/chip_damage/guard_damage/guard_before/guard_after/guard_broken/combo_guard_scale/combo_blockstun_scale/blockstun/hitstop/knockback_speed/target_defense_after/target_blocked_total`；`hit` 的 `combo_damage_scale/combo_hitstun_scale/hitstun/hitstop/knockback_speed/target_defense_after`；`resource.source` 增 `guard_block/guard_break_reset`；`notice.notice_kind` 增 `guard_broken/guard_recovered`。`CombatStateDto` 增 `defense` 字符串、`hitstun_remaining/blockstun_remaining/hitstop_remaining/guard_break_remaining/guard_break_immunity_remaining/guard_regen_delay_remaining/invulnerable_remaining/guard_enabled`。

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
| `combat_phase(actor, phase?)` | 切换 Boss 阶段（H21；不传 = 清除）；校验阶段名，变化时清命中台账/显式激活并发 `phase_changed` 通知，资源/防御/计时/计数保留（H2 接线；H1 API `CombatWorld::set_phase`） |
| `combat_guard(actor, enabled)` | 开启/关闭防御状态（Guarding）；进入 HitStun/GuardBroken 会清空防御，硬直后需重新开启；期间置 true 返回 false |
| `combat_invulnerable(actor, enabled, seconds)` | 无敌帧（`seconds <= 0` 且 `enabled = true` 为常驻；期间无法触发任何命中/格挡/硬直/顿帧/耐久/计数/破防效果） |
| `combat_activate(actor, hitbox, attack_id?)` | 显式开启攻击窗 |
| `combat_deactivate(actor, hitbox)` | 显式关闭 |
| `combat_reset_hits(actor)` | 清命中台账（允许同动作再命中） |
| `combat_reset_counters(actor)` | 清累计被击/连段/造成命中统计 |
| `combat_resource(actor, id)` | 读取资源当前值（未绑定/未知返回 0 或 map 空） |
| `combat_set_resource(actor, id, value)` | 设置资源值（夹紧 `[min, max]`，发 script 资源事件） |
| `combat_add_resource(actor, id, delta)` | 增减资源（正=修复，负=消耗） |
| `combat_reset_resource(actor, id)` | 恢复资源到 `initial`（并解对应 broken 状态需配合 `combat_hurtbox`） |
| `combat_counters(actor)` | 返回累计统计 map（received_total、分类计数、dealt_total、combo_hits、blocked_total、guard_breaks…） |
| `combat_resolve(dt)` | 显式同帧结算并返回事件数组（带 kind） |
| `combat_events()` | 读取最近一次结算事件（默认帧末自动结算后的缓存；map 字段含 kind 与上表） |
| `combat_state(actor)` / `combat_stats()` | 只读查询（state 含生效频道及来源、资源、部位/失效表、台账摘要、累计计数、防御状态与全部剩余计时/无敌剩余；stats 增 blocks/guard_breaks） |
| `combat_debug_boxes(actor?)` | 调试体积快照（世界空间形状/变换/激活/附着点） |

脚本只做参数搬运/形状校验；状态机、HP、受击硬直、死亡、HUD 留在 `.rhai`。命令面新增后同步 `cmd_spec`、`r3e-script` 契约命令表、`capabilities.json`、基线测试计数与写点台账；不删除/修改现有命令。

### 7.3 Runtime 装配

- 新增 `crates/r3e-runtime/src/combat_host.rs`（实现 `CombatHost`）：持有 `CombatWorld` 与模板注册表，扫描 `assets/combat/*.json`（与 `assets/motion/*.json` 同生命周期，支持热重载清空）；频道使用场景 `ChannelRegistry`（与物理/渲染同一份）。
- 在脚本 `on_update` 帧末调用 post-update 钩子收集快照（actor 名单来自已绑定 combat 的 actor；绑定 motion 时读 `ActionMotionHost` 的 `action`/`channels`/`attributes_eff`，并通过 `ScenePosePort` 提供 `PoseSnapshot`）；按 actor 名升序调用 `CombatWorld::resolve_frame(dt, snapshots)`；同帧脚本已显式 `combat_resolve` 时帧末跳过。
- 注入路径沿用 P2：`terrain_host::script_host` 构造时注入 `Rc<dyn CombatHost>`；`EngineApp` 持句柄用于热重载清空；`ScriptContext.combat` 字段提供脚本绑定；编辑器/启动器可选接入（未注入 `NullCombatHost`，所有 `combat_*` 返回空/false，不 panic）。
- v3 衔接说明：`HitStun/BlockStun/GuardBroken/hitstop/skill invulnerable` 的计时与状态全部在 `CombatWorld` 内按 `dt` 确定性推进；runtime 不在帧末自动改脚本运动输入或暂停 MotionRuntime/动画（表现层由脚本读 `combat_state` / 事件自行处理：如硬直期间屏蔽输入、按 `hitstop` 暂停动画/位移）。后续若引入运行时级顿帧/硬直冻结，只需在 runtime 消费 `hitstop_remaining`/`defense` 驱动 motion/animation，不改变 Combat 契约。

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

### 8.1 v3 响应/防御/连段修正配置示例

在 `CombatSpec` 根追加（片段，省略其它字段）：

```json
{
  "schema_version": 1,
  "id": "dummy_red",
  "combo_window_sec": 2.0,
  "combo_scaling": {
    "damage_scales": [1.0, 0.9, 0.8, 0.7, 0.6],
    "hitstun_scales": [1.0, 0.95, 0.9, 0.85],
    "blockstun_scales": [1.0],
    "guard_damage_scales": [1.0, 0.8, 0.6]
  },
  "response": {
    "hitstun": 0.35,
    "blockstun": 0.20,
    "hitstop": 0.06,
    "block_hitstop": 0.04,
    "knockback_speed": 3.0,
    "guard_damage": 12.0,
    "chip_ratio": 0.15,
    "blockable": true,
    "hitstop_scope": "both"
  },
  "guard": {
    "resource": "guard_bar",
    "front_only": true,
    "front_arc_deg": 60.0,
    "guard_break_stun": 1.2,
    "reset_guard_on_break": true,
    "regen_delay_sec": 1.0,
    "guard_break_immunity_sec": 0.5
  },
  "resources": [
    { "id": "shield", "max": 60.0, "initial": 60.0, "min": 0.0 },
    { "id": "guard_bar", "max": 100.0, "initial": 100.0, "min": 0.0, "regen_per_sec": 25.0 }
  ],
  "hurtboxes": [
    {
      "id": "body",
      "shape": { "kind": "capsule", "a": [0.0, 0.25, 0.0], "b": [0.0, 1.45, 0.0], "radius": 0.42 },
      "stun_resist": 0.1,
      "hitstop_resist": 0.0,
      "guard_damage_taken_scale": 1.0
    }
  ],
  "hitboxes": [
    {
      "id": "heavy_swing",
      "shape": { "kind": "capsule", "a": [0.0, 1.1, 0.2], "b": [0.0, 1.1, 1.9], "radius": 0.45 },
      "base_damage": 30.0,
      "response": { "hitstun": 0.5, "hitstop": 0.10, "guard_damage": 30.0, "blockable": true },
      "payload": "unused"
    },
    {
      "id": "unblockable_grab",
      "shape": { "kind": "sphere", "radius": 0.5 },
      "base_damage": 40.0,
      "response": { "blockable": false, "hitstun": 0.8, "hitstop": 0.12 }
    }
  ]
}
```

示例脚本消费（硬直/顿帧/破防/连段修正）：

```rhai
for e in combat_events() {
    if e.kind == "hit" {
        target_hp -= e.damage;
        show_number(e.damage, e.combo_damage_scale, e.hitzone_multiplier, e.affinity_multiplier);
        // 表现层：硬直动画/顿帧由脚本或上层用事件值与 state 决定
        set_anim("target", "Hit_F", e.hitstun);
        if e.hitstop > 0.0 { apply_visual_hitstop(e.hitstop); }
    }
    if e.kind == "block" {
        show_number(e.chip_damage, 1.0, 1.0, 1.0); // 削血建议值
        if e.guard_broken { set_anim("target", "GuardBreak", 1.2); }
    }
    if e.kind == "notice" && e.notice_kind == "guard_broken" {
        hud_notice("破防!");
    }
}
if combat_state("target").defense == "hitstun" {
    // 硬直期间脚本屏蔽输入/让状态机停留在受击态
}
```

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
  - H21 阶段：`phases` ≤ 16、每个非空 ≤ 32 字符且无空白/控制符、唯一；hitbox/hurtbox `phase` 同规则；若 `phases` 非空则 box 的 `phase` 必须已在 `phases` 中声明，否则拒绝；`phases` 为空时允许自由命名；
  - `durability.mode` ∈ `{"absorb","threshold"}`；`amount` 若给：`> 0` 有限（threshold 缺省 1.0，absorb 缺省不设上限）；
  - v3 响应字段：`response`（根与覆盖）所有数值有限；`hitstun/blockstun ∈ [0, 60]`，`hitstop/block_hitstop ∈ [0, 2]`，`knockback_speed ∈ [0, 100]`，`guard_damage ∈ [0, 1e6]`，`chip_ratio ∈ [0, 1]`，`hitstop_scope ∈ {"target","both"}`；
  - v3 防御字段：`hurtbox.stun_resist ∈ [0,1]`、`hitstop_resist ∈ [0,1]`、`guard_damage_taken_scale ∈ [0, 16]`；`guard` 存在时 `guard.resource` 必须引用已声明资源，`front_arc_deg ∈ (0,180]`，`guard_break_stun ∈ (0,60]`，`regen_delay_sec/guard_break_immunity_sec ∈ [0,60]`；`guard` 最多一个；
  - v3 连段修正：四张表均非空（长度 1..=64）、每项有限且 `∈ [0, 2]`（建议 ≤1）；`combo_window_sec` 沿用 `[0,60]`；表缺省 `[1.0]`；
  - v3 运行期限制：无敌帧与 `ignore_invulnerable` 同为配置/命令输入；`ignore_invulnerable` 默认 false（需显式声明）；`cost_on_block` 默认 false；
  - 数量上限：单模板 hitboxes ≤ 32、hurtboxes ≤ 16、resources ≤ 16；
  - 资源初值：`initial ?? max` 夹紧到 `[min, max]` 后写入运行态（配置 `min < max`）。
- **运行期输入校验**：未绑定 actor / 未知 hitbox、hurtbox、resource id / 非法频道名 / 非有限参数 → 返回 `false`（或空结果），计 `rejected_inputs`，不改变状态；所有运行态数值禁止 NaN/Inf。
- **空/Null 宿主**：未注入实现时全部查询返回空/false/零统计，不 panic、不打印每次调用日志。

---

## 10. 确定性、回放与状态边界

1. 固定步长、无随机、无隐藏队列；全部集合使用 `BTreeMap`/`BTreeSet`/按名排序；候选与事件排序键固定（§5.4/§5.5），事件 `seq` 严格递增。
2. 判定使用运动步进后的当帧姿态；同帧内脚本先 step 哪个 actor 不影响结果（帧末统一按 actor 名升序处理）；显式 `combat_resolve` 同样内部按 actor 名排序，调用顺序无关；重复 `combat_resolve` 同帧按帧号去重。
3. **不新增 Scene / `StateHash` 字段**；Combat 模板是只读资产，运行态在宿主内存（资源、累计计数、部位开关、无敌、台账、防御状态与计时器、事件缓存）；脚本把 HP/状态写入场景时仍按既有写入口参与哈希。重载场景/脚本 `clear()` 丢弃全部运行态（含 `guard_enabled`、无敌、硬直/顿帧/破防计时与 `combo_scaling` 进度）。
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

- `combat_stats()`：帧数、active hitbox、candidates、overlaps、hits、blocks、guard_breaks、各类 suppressed（ledger/invulnerable/channel/self/disabled）、missing_attach、rejected inputs。
- `combat_state(actor)`：模板 id、绑定状态、每个 hitbox/hurtbox 的生效频道名与来源、hurtbox 启用/破坏状态、资源表当前值/min/max、hitbox 失效表、无敌剩余、当前 active hitbox/显式激活、台账摘要、累计计数摘要，以及 v3 的 `defense`（none/guarding/hitstun/blockstun/guard_broken）、`guard_enabled`、`hitstun_remaining/blockstun_remaining/hitstop_remaining/guard_break_remaining/guard_break_immunity_remaining/guard_regen_delay_remaining/invulnerable_remaining`。
- `combat_counters(actor)`：完整 `HitCounters`。
- `combat_debug_boxes(actor?)`：世界空间 `DebugVolumeDto { kind: "hitbox"|"hurtbox", id, actor, active, attach, attach_source, shape, transform }`；脚本可据此画 HUD/日志/探针。
- 可选后续（不在本期验收硬要求）：`r3e-render` 调试线框 pass（球/胶囊/盒线框）挂 `--combat-debug`，默认关闭不影响生产渲染统计。

---

## 13. 分阶段实施计划

> 每阶段结束必须：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo xtask verify` 全绿；改动测试数刷新 `xtask/tests_baseline.json`（只增）；新增 crate/依赖登记 `xtask/dep_rules.json`；若增脚本命令同步 `cmd_spec`、`capabilities.json`、`r3e-script/tests/cmd_spec_contract.rs`、`prefab_cmd_spec` 及写点台账（无场景写入口则不改 M1_PLAN 写点）。

> **实施进度（2026-12-28）**：H0、H1、H2、H3 与命中表现 H4（模板 `fx_profiles` + `CombatFxHost` 能力面 + runtime 执行器）均已完成。
> - **H0/H1**：`crates/r3e-combat`（`schema`/`validate`/`shape`/`state`/`world`/`resolve`/`resolve_frame`）落地；含 H21 阶段切换与 `debug_boxes` 世界体积缓存（结算后刷新 active，供高亮可视化）；纯 CPU 集成测试全绿（新增 2 条 `debug_boxes` 用例）；`xtask/dep_rules.json` 登记 `allow:["r3e-core"]`。
> - **H2**：`r3e-core::host::combat`（`CombatReq`/`CombatRsp`/全量 f64 DTO/`NullCombatHost`/闭包适配，含 `SetPhase`/`DebugBoxes`）；`r3e-runtime::combat_host`（`assets/combat/*.json` 扫描、id 与文件名一致性校验、motion/场景双快照源、`ScenePosePort` 挂点、显式结算同帧去重、`frame_end` 自动结算、重载 clear 保留模板），已接入 `terrain_host::script_host` 与 `EngineApp`（`app_init`/`app_frame`）；`dep_rules` 为 `r3e-runtime` 放开 `r3e-combat`；`r3e-script::api::combat` 二十一条唯一命令 / 二十六次注册，同步 `cmd_spec`、`docs/capabilities.json`（483）、`cmd_spec_contract`（433/453）、`prefab_cmd_spec`（483）；`r3e-runtime/tests/combat_host.rs` 9 条集成测试覆盖动作绑定窗、频道继承/切换同帧/覆盖、肉质/克制/耐久吸收/破盾、防御/格挡/防御条/破防/硬直/顿帧/连段修正、无敌抑制、Boss 阶段切换、显式同帧去重、重载 clear、骨骼缺失计数与模板扫描；`r3e-script/tests/combat_commands.rs` 覆盖命令搬运、DTO Map 固定键与 Null 降级；`r3e-core` 补 DTO/Null/闭包单测。
> - **H3**：`assets/combat/{greatsword_hero,dummy_default,dummy_red,dummy_blue,dummy_guard,dummy_phase}.json` 落地；`scenes/combat_verify.r3e.json` + `scenes/combat_verify.rhai` 人眼验证场景（**hitbox 亮橙红/暗红、hurtbox 亮青绿/暗青，每帧按 `combat_debug_boxes()` 以自发光调试体积实时画出**；球/盒/胶囊分别用 sphere/cube/cylinder；HUD 显示事件、状态、计时、资源与计数；键位见场景说明与 `docs/ASSETS.md` §29）；**测试样例角色改为 AIR 资产 GreatSword 小人 `WeaponMaster_GreatSword`，脚本通过 Rhai 模块导入复用 `scenes/greatsword_controller.rhai` 控制器驱动移动/连招/旋风/相机**，`greatsword_hero` 模板的 `slash_1/slash_2/slash_3/whirlwind_ring` 分别绑定控制器动作 `combo_01/combo_02/combo_03/whirl_start` 的时间窗自动生效（`ScriptHost::load_file` 新增同目录 `FileModuleResolver`）；`docs/ASSETS.md` 补 Combat 资产格式与校验清单。人眼场景已用 `--headless-frames` 冒烟并实测控制器连招 `combo_01 → slash_1` 命中木桩；自动化断言在 runtime/script 测试中，不依赖窗口。

### H0 — 契约与纯数据层（不接 runtime/脚本）

- 拍板 H1–H20，把本方案并入契约 v4（新增 Combat 章节，注明扩展 C17，不动 P1–P4 冻结面）。
- 新建 `crates/r3e-combat/`：JSON 解析/校验、形状/变换/窄相/扫掠数学、频道掩码编译（复用 `r3e_core::channel`）、`CombatSpec`/`HitboxDef`/`HurtboxDef`/`ResourceDef`/`DurabilityDef`/`CombatShapeDef` 及 v3 的 `ResponseDef`/`ResponseOverride`/`GuardDef`/`ComboScalingDef`；无 `r3e-runtime`/`r3e-script`/`r3e-asset`/`r3e-render` 依赖。
- 单测：形状重叠/变换/AABB、扫掠保守性、JSON 校验正反例（未知字段拒绝、资源引用校验、`attach` 格式、倍率/上限/NaN 拒绝、hitzones/affinities 表校验、`guard.resource` 引用、`combo_scaling` 表长/范围、`hitstop_scope` 枚举、H21 `phases`/`phase` 声明与引用校验）、默认值（缺省频道 = None 继承、倍率缺省 1.0、响应缺省全 0/`blockable=true`/无 guard 不可格挡/连段表 `[1.0]`、阶段缺省 None 常驻）。
- 装配：`xtask/dep_rules.json` 登记新 crate；`tests_baseline.json` 增加 crate 基线。

### H1 — 判定核心 `CombatWorld`

- 实现 `CombatWorld`：actor 绑定/解绑、姿态与动作快照输入（含 `PoseSnapshot` 与 root 矩阵）、时间窗 `[start,end)`、显式激活、频道解析优先级与过滤、无敌/部位禁用、命中台账与多段命中、同帧聚合、稳定排序、事件缓存（`Hit`/`Block`/`Resource`/`Notice`，`seq` 规则）、统计。
- 数据原语：资源表（initial/min/max/regen）、攻击侧 `cost`（含 `cost_on_block`）、目标侧 `durability`（absorb/threshold、absorbed/raw/damage 拆分）、耗尽自动失效与 `hurtbox_broken`/`hitbox_disabled`；`HitCounters`（分类计数、dealt、combo_timer 递减与连段窗口、`last_hit_frame`、`blocked_total/guard_breaks`）；`hitzones`/`affinities` 因子分解。
- v3 战斗状态与响应：防御状态机（`None/Guarding/HitStun/BlockStun/GuardBroken` 派生）、`combat_guard`、正面夹角格挡/不可防御、无敌抑制/`ignore_invulnerable`、`ResponseDef/Override` 合并与 `stun_resist/hitstop_resist`、混合硬直/顿帧计时器（取 max）、`hitstop_scope`、防御条复用资源与 `guard_damage`/`chip_ratio`/破防/破防保护期/`reset_guard_on_break`/`regen_delay_sec`、`combo_scaling` 四张表按目标 `combo_hits` 查表并输出因子；`target_defense_after` 与 `BlockEvent`。
- `attach`：root / `bone:<name>` / `socket:<name>` 用传入 `PoseSnapshot` 解析，缺失跳过并计 `missing_attach`。
- 单测覆盖：
  - 时间窗（边界 start 含/end 不含、跨窗口 dt、取消/结束/teleport 清台账、显式激活时长）；
  - 命中聚合（同组多 hitbox、多 hurtbox 优先级/倍率/标签合并）；
  - 台账（默认一次、`max_hits` 与 `rehit_interval`、过滤/聚合丢弃不消耗、不扣耐久）；
  - 频道继承（优先级各层、显式 `channels` 覆盖、显式 `[]`/None 恢复继承、`"*"`、未知频道空交集、频道切换同帧生效、无效名拒绝）；
  - 数据（武器 cost 每次命中扣、只命中才扣；shield absorb 吸收/穿透/耗尽 broken + 下帧过滤；threshold 固定扣；耐久不参与时 absorbed=0；hitzones 查表与缺省；affinities actor 级与 hurtbox 覆盖；element 为空时 1.0；因子分解与最终 damage 数值）；
  - 计数（received_total/分类计数/dealt_total、combo 窗口内递增/超窗重置/窗口 0 时=1、reset_counters 不影响台账与资源、被格挡只增 blocked_total 不增 combo_hits）；
  - v3 响应/防御/连段修正：
    - `ResponseDef` 合并（根→hitbox→hurtbox 覆盖、缺省值）；`hitstun/blockstun/hitstop/block_hitstop` 数值与 `stun_resist/hitstop_resist`；
    - 防御分支：`Guarding` 且 `blockable` 且正面夹角内才格挡；背后/不可防御/未防御/`HitStun`/`BlockStun`/`GuardBroken` 按 clean hit；`front_only=false` 全向格挡；
    - 防御条：`guard_damage` 按 `combo_guard_scale × guard_damage_taken_scale` 扣资源，`guard_before/after` 正确；归零破防 → `GuardBroken` 状态 + `guard_broken` 通知 + 破防硬直 + 可选 `guard_break_reset` 回满 + 保护期防二次破防 + `regen_delay_sec` 暂停恢复；破防期间后续命中按 clean hit；破防后 `blockstun` 优先级让位 `GuardBroken`；
    - 防御状态转换：`combat_guard(true/false)`、straight hit 清 `guard_enabled`、`BlockStun` 结束回 `Guarding`、硬直/破防中置 true 被拒绝且计 `rejected_inputs`、计时取 max；
    - 顿帧/硬直计时：每帧按 dt 递减至 0、递增不覆盖大值、`hitstop_scope=target|both`、Combat 不暂停运动；
    - 无敌：`combat_invulnerable` 期间命中/格挡/耐久/计数/硬直/顿帧/破防全抑制且不写台账，`ignore_invulnerable` 可穿透；无敌到期恢复；
    - 连段修正：四张表按 `combo_hits` 索引（不足取末项）、clean hit 用递增后计数、block 用 `max(combo_hits,1)`、零/越界表校验；`raw_damage`/`hitstun`/`blockstun`/`guard_damage` 数值与因子断言；`chip_damage = raw_damage × chip_ratio`；
    - 事件顺序：`Hit/Block` → 攻击侧资源 → 目标耐久/防御条资源（破防时再加 `guard_break_reset`）→ `Notice`，`hit_seq` 回指，`seq` 递增；`target_blocked_total`/`target_received_total`/`target_combo_hits` 正确；
  - H21 阶段：hitbox/hurtbox 阶段过滤与常驻规则、p1/p2 受击部位选优与倍率差异、`set_phase` 合法/非法输入与 `rejected_inputs`、`phase_changed` 通知、切换清台账/显式激活且保留资源/计数/防御状态、hitbox 与 hurtbox 各自只受所属 actor 阶段约束；
  - 骨骼挂点（bone/socket 世界矩阵变换、缺失/多义跳过 + `missing_attach`）；
  - 扫掠（高速挥砍不漏判、`sweep:false` 退回静态）；
  - 确定性（同输入两次运行事件逐字段一致、actor 插入/步进顺序无关、NaN 输入拒绝）。
- 验收：纯 CPU 测试全绿；不涉及场景/命令面。

### H2 — 宿主 DTO、Runtime 装配与脚本 API

- `r3e-core::host::combat`：`CombatHost` / `CombatReq` / `CombatRsp` / `CombatEventDto` 等 f64 DTO / `NullCombatHost`。
- `r3e-runtime`：`combat_host.rs` 模板扫描与 `CombatHost` 实现；接入 `terrain_host::script_host` 与 `EngineApp`，帧末 post-update 快照收集与自动结算；读取 `ActionMotionHost` 的 `action.elapsed/cancelled/finished`、生效频道、`attributes_eff.outgoing_scale`；注入场景 `ChannelRegistry`；注入 `ScenePosePort`（`PoseSnapshot`）支持 `bone:`/`socket:` attach；重载 clear（含 v3 防御/无敌/硬直计时与 `guard_enabled` 重置）。
- `r3e-script/src/api/combat.rs`：`combat_*` 命令（含 v3 `combat_guard`）与 `ScriptContext.combat`；`combat_state`/`combat_counters`/events map 透出 v3 字段（`defense`、各计时、`block` 事件、连段因子、破防通知）；同步 `cmd_spec`、能力清单、命令契约测试、prefab 规格计数。
- 测试：`r3e-core` DTO 默认/trait 行为；`r3e-runtime` 宿主 roundtrip、动作绑定自动窗、频道继承（切 `motion_set_channels` 后同帧影响命中）、`combat_channel` 覆盖、耐久与计数命令、事件同帧/下一帧、reload clear、骨骼/挂点 attach；`r3e-script` 脚本命令多组（创建/激活/频道/事件/无敌/耐久/计数/肉质/防御/格挡/破防/硬直/顿帧/连段修正/`combat_guard` 状态转换）。
- 验收：commands 计数按新增命令更新；既有回放金标不漂。

### H3 — 样例场景、受击反馈与文档

- 新增 `assets/combat/` 示例模板：`greatsword_hero.json`、`dummy_default.json` / `dummy_red.json` / `dummy_blue.json`（频道显式覆盖）、耐力/护盾木桩（durability）、肉质头/身木桩（hitzones + affinities）。
- 扩展 `greatsword_verify` 或新增 `combat_verify` headless 场景脚本：
  - 攻击窗内命中木桩、窗外不命中；连段多段 `max_hits`/`rehit_interval`；
  - 频道承接：默认频道只命中 default 木桩；切 `red` 频道后能命中红木桩且红门同时变为移动阻挡；切蓝同理；切回恢复；视野频道切换只影响可见性不影响命中；`combat_channel` 覆盖验证移动/战斗解耦；
  - 肉质/克制：头/身倍率、火/冰克制倍率、因子分解数值断言；
  - 耐久：武器命中消耗、未命中不消耗、耗尽 hitbox 失效；护盾吸收 60 点后 `hurtbox_broken` 并后续命中落到 body；
  - 计数：累计被击数/分类计数/连段计数与重置；无敌帧挡第二击；按 `HitEvent` 扣血/推击退/播受击动画；
  - v3 响应：默认木桩+防御配置木桩；开启防御后同招产生 `block` 事件、防御条下降/破防/破防硬直与保护期/防御条回满与延迟恢复；正面/背后/`blockable=false`；命中与格挡的 `hitstun/blockstun/hitstop` 值与计时递减；`hitstop_scope=both`；连段 3 连击按 `combo_scaling` 表驱动验证伤害/硬直/防御条削减递减；`combat_guard` 在硬直中拒绝；无敌帧期间命中/格挡/耐久/计数/硬直/顿帧/破防全部不触发；
  - 输出 HUD 断言（命中次数/部位/倍率/最终 HP/资源/计数/防御状态/硬直与顿帧剩余）并自动跑帧稳定。
- 文档：`docs/ASSETS.md` 增 Combat 资产格式与校验清单；契约 v4 §Combat（注明频道承接 H7、数据原语 H10–H14、响应/防御/破防/顿帧/连段修正/无敌 H16–H20）；方案文档记录 C17 解决状态；示例/README 说明如何用脚本消费事件与注入/回写耐久/计数/防御条。
- 验收：headless 自动运行 exit 0、断言全过；测试基线刷新；`cargo xtask verify` 全绿。

> **H4 发行说明（2026-12-28，命中时特效：接触点粒子 / 音效 / 镜头震动 / 手柄震动）**：
> - 契约：`r3e-combat` 的 `CombatSpec` 增 `fx_profiles`（≤32 档；`vfx`/`sfx`/`camera_shake`/`rumble` 可选但至少一块）与 `HitboxDef.fx`（`hit`/`block`/`guard_break`/`crit` → 档 id，引用校验）；`r3e-core::host::combat_fx` 新增 `FxCueDto`/`FxProfileDto`/`CombatFxReq`/`CombatFxRsp`/`CombatFxStatsDto`/`CombatFxHost`/`NullCombatFxHost`/闭包适配；`CombatHost::resolve_frame` 后按原生命中/格挡事件编译描述符入共享队列（命中 `crit` 优先 `hit`、格挡 `guard_break` 优先 `block`），不经脚本 Map。
> - 运行时：`combat_fx::CombatFxRuntime`（自动描述符消费、音效冷却/槽位轮转、通道/总开关抑制、确定性 `trauma²` 伪噪声震屏采样与叠加恢复、统计与 `fx_stats` 探针）；`combat_fx_pool::FxParticlePool`（粒子资产 `Arc` 缓存、同 key `max_active` LRU 淘汰、全局 24 上限、TTL 销毁、重载清空）；`app/combat_fx_drive`（世界坐标直生粒子、3D 音频 key 池、`gilrs::ff` 双马达震动、渲染前震屏/渲染后恢复）；CLI/无头/无设备环境静默降级但统计照常。
> - 脚本：`r3e-script::api::combat_fx` 11 条唯一命令 / 12 次注册（`fx_shake`×2、`fx_rumble`、`fx_particle`/`_ex`、`fx_sound`/`_ex`、`fx_enabled`/`fx_set_enabled`/`fx_set_channel`、`fx_stats`、`fx_clear`），同步 `cmd_spec`（494）、`docs/capabilities.json`（494）、`cmd_spec_contract`（444/465）、`prefab_cmd_spec`（494）；重载钩子调用 `combat_fx.clear()`。
> - 资产/场景：`assets/combat/fx/{hit_spark,block_spark}.ron`；`greatsword_hero.json` 增 6 个表现档并接入四个 hitbox 的 `fx`；`combat_verify` 增 HUD `FX` 行与 `X` 手动命中演示 / `Y` 总开关。
> - 测试：`r3e-combat/tests/fx_profiles.rs` 4 条、`r3e-core` `host/combat_fx.rs` 2 条、`r3e-runtime` `combat_fx.rs` 4 条 + `combat_fx_pool.rs` 2 条 + `combat_fx_drive.rs` 2 条 + `combat_fx_e2e_tests.rs` 1 条 + `tests/combat_host.rs` 1 条、`r3e-script/tests/combat_fx_commands.rs` 2 条；无头端到端实测命中 → 描述符 → 粒子真资产生成 → 音频/震屏/手柄统计 → TTL 回收。

> **元素属性组合特效扩展（2026-12-29，hit/hurt 双方按属性组合各自出特效）**：
> - 契约：`CombatSpec` 增 `element_fx`（`element → {hit_profile, hurt_profile}`）与 `fx_reactions`（`hit_element × hurt_element × trigger` 规则：可覆盖两侧档、乘算 `hit_scale`/`hurt_scale`、追加 `reaction_profile`+`reaction_scale`、携带 `relation`/`priority`）；`HurtboxDef` 增可选 `element`；`FxCueDto` 增 `side`/`hurt_element`/`relation`/`fx_scale`；逻辑在 `r3e-combat::fx_combo`。
> - 运行时：命中且 `spec.has_combo_fx()` 时按 hit/hurt 双方元素分别产出 cue（旧模板无组合配置仍走原单条 `hitbox.fx`；格挡/破防不变），倍率对各通道 `vfx.scale`/`sfx.volume`/`camera_shake.trauma`/`fov_punch`/`rumble.low|high` 缩放夹紧；`none × none` 无 cue，任一有属性至少产出基础侧 cue，相克/相生放大并追加反应档，抵消样例不产出反应档且两侧基础档按 0.5x 削弱。
> - 样例与测试：`assets/combat/element_matrix.json`（hitbox[无/火/水/雷] × hurtbox[无/火/水/雷]）；`r3e-combat/tests/element_combo_fx.rs` 5 条、`r3e-runtime/tests/combat_combo_fx.rs` 2 条；默认模板数 7→8，基线 `r3e-combat` 45→50、`r3e-runtime` 247→249、合计 4042→4049。
> - 展示场景（2026-12-29）：`scenes/element_combo.r3e.json` + `scenes/element_combo.rhai` 可经启动器场景列表 `element_combo` 启动，复用 `greatsword_controller.rhai` 演出，默认自动循环 7 组代表组合（无×无、基础双侧/单侧、相克放大、相生放大、抵消），HUD 显示 hit/hurt/reaction 明细与 `fx_stats` 本击 cues 增量；键位 Q/E 切 hit/hurt 元素、T 自动演示、U 攻击、L 调试体积。
> - Hitbox 贴合与贴脸漏判修复（2026-12-29）：`assets/combat/greatsword_hero.json` 的 `slash_1/2/3` 由 `offset=[1.10,0,0]`、`half_extents=[0.95,0.045,0.145]` 改为 `offset=[0.728,0,0]`、`half_extents=[1.324,0.034,0.138]`，完整覆盖 AIR `ik_hand_r` 局部刀身包围盒 `X[-0.596,2.052] Y±0.034 Z±0.138`（原盒漏掉刀柄/下段约 0.746m）；`assets/motion/greatsword_hero.json` 通过 `character_rules` 对攻击动作开启 `keep_action_progress_on_block=true`，避免连招前冲撞到木桩/墙体时运动动作被取消导致 hitbox 窗口消失（贴脸时窗口开启前即取消，远距离 2.5m 不撞障碍才命中）；新增 `r3e-combat/tests/core.rs::greatsword_hitboxes_cover_full_weapon_local_bounds` 并将基线 `r3e-combat` 50→51、合计 4049→4050。

### H4 计划原文 — 可选后续（不阻塞 H0–H3）

- `r3e-render` 调试线框 pass 与编辑器 gizmo（挂 `--combat-debug`）。
- 战斗状态快照导出/导入（`combat_export_state`/`combat_import_state`）用于存档/回滚；环境/投射物独立判定源（无攻击者 API）；状态效果/韧性/部位破坏阶段规则；网络预测/回滚补偿。
- 若未来要「挥空也消耗耐久」或「攻击动作起始扣耐久」，用脚本在动作开始时 `combat_add_resource(actor, id, -cost)` 即可，不必改核心（或后续加模板 `action_cost`）。

---

## 14. 验收清单（总）

1. **玩法语义**：动作绑定时间窗、显式激活、同组聚合、多段重击、部位优先级/倍率/标签、无敌/禁用部位、自伤禁止、台账/计数口径全部有单测钉住。
2. **频道承接**：优先级 5 层、显式覆盖与清除恢复继承、`"*"`、未知频道空交集、与移动/视野共用同一 `ChannelRegistry`、切频道同帧生效且不触发物理去穿；`greatsword_verify` 可人眼验证「切红频道后红门阻挡 + 红目标可命中 + 蓝目标不可命中」。
3. **数据层**：攻击侧耐久消耗与失效；目标侧 absorb/threshold、吸伤、耗尽 broken 与下帧过滤、修复/重置；`hitzones` 查表与默认；`affinities` 两级表与 element 为空；`HitEvent` 因子分解与 `damage` 数值；`HitCounters` 分类/连段/重置；所有边界（0 倍率、资源不足、跨帧耗尽）有测试。
3b. **响应/防御/连段修正（v3）**：`ResponseDef` 根与覆盖合并、硬直/顿帧/击退/削血/防御条削减/可防御开关；防御状态机（`Guarding/HitStun/BlockStun/GuardBroken`）与转换规则、正面夹角、不可防御；防御条 guard bar（资源复用、扣减/破防/回满/保护期/延迟恢复）与 `guard_broken` 通知；顿帧/硬直计时递减与 `hitstop_scope`（Combat 不驱动运动/动画）；`combo_scaling` 四张表按连段索引生效并输出因子；无敌帧完全抑制命中/格挡/耐久/计数/硬直/顿帧/破防（`ignore_invulnerable` 例外）；`BlockEvent`/资源事件/通知/统计/计数（`blocks/guard_breaks/blocked_total`）与查询 `defense`/各 remaining；模板与运行时字段可配置（分层覆盖、默认兼容旧模板）。
3c. **Boss 多阶段（H21）**：hitbox/hurtbox `phase` 声明与校验、阶段过滤先于时间窗/部位启用、`set_phase` 切换清攻击实例并发 `phase_changed` 通知、资源/防御条/计时/计数保留；单测钉住 p1→p2→None 的体积切换与受击选优。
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
| 防御/硬直/顿帧配置项过多、默认行为不清 | 配错导致无格挡/无硬直/数值异常 | 所有字段有明确默认（旧模板行为不变）；`merge` 规则与字段表写入契约/ASSETS，加载期范围校验；H3 样例模板给出完整可读配置 |
| 硬直/顿帧只做计时不驱动动画与位移，表现层未消费时观感无变化 | 验收时误以为功能未生效 | 事件与 `combat_state` 明确输出所有建议值/状态/剩余秒；文档说明边界；H3 场景 HUD 显示 `defense` 与计时，脚本示例示范如何屏蔽输入/暂停表现 |
| 防御条与武器/护盾共用资源池导致串扰 | 配置混用产生非预期扣减 | `guard.resource` 必须显式引用；不同用途建议分开资源 id；校验与测试覆盖；`guard_block` 只扣 guard 资源 |
| 同帧多事件中防御状态变化（一帧内多次格挡/破防）不确定 | 结果依赖顺序 | §5.5 固定：按稳定事件序逐个结算；格挡分支使用当前防御状态，首个格挡破防后的同帧后续接触按 clean hit；测试钉死 |
| 连段修正表配置错误/空表/负值 | 除零或负伤害 | 表长 `1..=64`、每项 `[0,2]` 有限且缺省 `[1.0]`；加载期拒绝；按 `combo_hits` 索引截断末项；测试覆盖 |
| 骨骼挂点缺失/多义 | 武器判定丢失或误判 | H1 跳过体积并计 `missing_attach`，debug 可见；不回退 root（避免静默打偏）；H3 样例覆盖 |
| 扫掠保守体积导致擦边多判 | 偶尔命中范围略大于视觉 | 形状配置留余量；逐 hitbox 可关 `sweep`；命中点/法线取保守最近点；用测试夹具覆盖 |
| 与物理刚体/渲染层耦合 | 破坏现有分层与确定性 | `r3e-combat` 纯 `r3e-core` + glam/serde；不引用 Rapier/render；调试线框独立可选 pass；只读 `SkeletonPosePort` |
| 新脚本命令/新 crate 抬高门禁 | verify 测试基线/依赖检查失败 | 按 H0–H3 每阶段同步 dep_rules、tests_baseline、cmd_spec、capabilities、文档；每阶段跑完整 verify |
| 现有场景/金标漂移 | 回归断言失败 | 默认不绑定不执行；Combat 运行态不写 Scene；既有场景不改；新场景单独夹具 |
| 模板数据版本演进 | 字段改动破坏旧模板 | `schema_version` + `deny_unknown_fields`；新增字段一律可选带 `serde(default)`；破坏性变更升版本 |

---

## 16. 结论与建议

按推荐决策 H1–H21 实施：先做纯 `r3e-combat` 数据层与判定核心（H0/H1，零命令面、低风险），其中频道承接（H7）与数据原语（H10–H14：耐久、被击中数、肉质、克制）及 v3 响应层（H16–H20：硬直/防御硬直/顿帧、防御状态机、防御条与破防、连段修正、无敌帧抑制与分层可配置）作为 H0 校验与 H1 核心的一等公民一起实现；再接 `CombatHost`、runtime 装配、C15 骨骼/挂点与脚本命令（H2）；最后做 `assets/combat` 样例、`greatsword_verify`/战斗验收场景的频道/耐久/肉质/计数/防御破防/硬直顿帧/连段修正/无敌验证及文档门禁收口（H3）；调试线框、状态快照与环境伤害源留 H4。这样既补齐 C17 的 hitbox/hurtbox 能力，又让战斗命中资格与既有碰撞频道同源、不破坏 P1–P4 冻结契约与回放金标，并为后续耐久/累计统计/肉质与克制/硬直与顿帧/防御破防等玩法数据留出确定性、可配置、可扩展的承载层。
