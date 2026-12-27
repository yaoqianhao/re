# 攻击受击判定 Hitbox / Hurtbox 设计方案（方案稿 v1）

- 状态：**方案稿 v1（2026-12-27，待拍板；承接契约 v3 的 C17 后续项）**
- 前置基线：P0.5–P4（含多视图）已全部收口，`cargo xtask verify` 全绿，回放金标 `385482eb033d2964` 未漂；当前只有移动碰撞接触，没有攻击命中/受击判定。
- 相关文档：[动作运动模板外部接口契约.md](动作运动模板外部接口契约.md)（C17 明确 hitbox/攻击接触源延后）、[动作游戏运动模板模块方案.md](动作游戏运动模板模块方案.md)、[GreatSword角色控制器规范工程方案.md](GreatSword角色控制器规范工程方案.md)
- 本文档定位：给出可直接排期实施的设计，不修改 P1–P4 已冻结的 `MotionSpec` / `MotionCommand` / `MotionOutput` / `ActionMotionHost` 公开面；新增能力默认关闭，不影响既有场景与回放金标。

---

## 0. 一句话

在运动模板之外新增独立的纯数据/纯计算战斗判定层 `r3e-combat`：攻击动作按时间窗激活 **Hitbox**，目标的 **Hurtbox** 按部位提供可受击体积；引擎统一在每帧运动结算后按确定性顺序做扫掠相交检测，产出结构化 `HitEvent`（谁打中谁、哪个部位、点/法线/倍率/标签/payload），伤害扣血、受击硬直、击退、无敌帧等玩法响应由脚本/上层消费，判定层自身不做 HP、不做动画、不改场景节点。

---

## 1. 待拍板决策（建议项为推荐）

| 编号 | 决策 | 建议 | 理由 / 备选 |
|---|---|---|---|
| H1 | 代码归属 | **新建 `r3e-combat` crate**（只依赖 `r3e-core` + `glam`/`serde`/`schemars`），core 增加 `CombatHost` trait，runtime 注入实现 | 独立于运动模板，不改 P1–P4 冻结字段；不依赖 `r3e-physics`/Rapier、不依赖 render；备选：塞进 `r3e-action-motion`，但会让运动模板 schema 膨胀并与骨骼/战斗解耦目标冲突 |
| H2 | 数据来源 | **独立 `assets/combat/<id>.json`**，runtime 装配层像扫描 `assets/motion/*.json` 一样扫描注册 | 攻击帧窗、部位形状与移动数值分开演进；可选在场景/脚本里按名字绑定 `combat_create(actor, "hero")`；备选：模板内嵌 `combat` 字段，需改 `MotionSpec` 且校验/版本耦合 |
| H3 | 判定帧序 | **每帧运动步进完成后统一解析**，actor 按名字升序处理 | 同帧位置一致、与脚本调用顺序无关、可复现；备选：每个 actor `motion_step` 时立即判定，会依赖步进顺序且后步进目标位置滞后一帧 |
| H4 | 连续检测 | **默认开启扫掠（swept）**：上一帧体积到当前帧体积的保守扫掠体 + 当前帧目标 Hurtbox | 防止高速挥砍/冲刺穿模漏判；可逐 Hitbox `sweep:false` 退回离散重叠；不做精确 TOI 求解，结果保守且确定 |
| H5 | 绑定空间 | **MVP 只支持 root 空间**（脚底 `feet` + 朝向 yaw + 局部偏移/旋转）；`attach` 字段预留给骨骼/挂点 | C15 已交付只读骨骼姿态查询端口（`r3e_core::skeleton::SkeletonPosePort` + `r3e_runtime::ScenePosePort`，契约 §7.6）；先满足根空间/武器挂点近似盒，骨骼/挂点绑定作为 H4 阶段直接消费同一端口，核心判定接口不存骨骼矩阵 |
| H6 | 判定职责 | **引擎只产出 `HitEvent`**，不内置 HP、死亡、硬直、击退、命中停顿 | 保持数据/表现分离；脚本用现有 `motion_push_external`/`motion_request_action`/动画事件消费；引擎只提供 `damage_scale` 与不透明 `payload` |
| H7 | 频道过滤 | 复用 `ChannelMask` 作为**世界/阵营可见性过滤**（`hitbox.channels ∩ hurtbox.channels ≠ ∅`，`"*"` 共享，缺省 `"default"`） | 与 C20/C21 同一注册表/掩码语义，分屏/多世界不串打；可与光学/碰撞频道独立配置（同一场景注册表） |
| H8 | 事件消费时机 | 默认：runtime 在脚本 `on_update` 结束后的**帧末统一解析**，事件缓存，脚本下一帧 `combat_events()` 读取；另提供显式 `combat_resolve()` 供同帧消费 | 自动模式与脚本调用顺序无关、最稳；显式模式在脚本已步进完所有 actor 后调用，结果同帧返回且带帧号去重 |
| H9 | 调试可视化 | 脚本可查 `combat_debug_boxes()` 返回世界空间体积快照；渲染器调试线框后续按需加，不进本期硬依赖 | 判定层不依赖 `r3e-render`；首期用单测/脚本断言与 headless 统计验证 |

---

## 2. 概念与边界

### 2.1 定义

- **Hitbox（攻击判定体）**：归属于攻击者（attacker），只在动作的指定时间窗内生效（或脚本显式激活），描述「这一击用多大、在哪里的体积去命中目标」。
- **Hurtbox（受击判定体）**：归属于目标（target），按部位（身体/头/武器/护盾等）定义若干体积与标签/优先级/倍率，描述「哪里可以被命中」。
- **命中事件 `HitEvent`**：一次 `attacker hitbox × target hurtbox` 的成功判定结果，是引擎交给玩法脚本的唯一产物。
- **Hit Group（命中组）**：同一次逻辑攻击的分组 id；用于同帧多 hitbox 聚合与「每目标只命中一次 / 多段命中间隔 / 最大次数」台账。

### 2.2 明确不做的事

1. **不进入物理世界**：不创建 Rapier 刚体/碰撞体，不阻挡角色移动，不参与地面/墙/传感器/MoveOutcome 接触；攻击判定是纯几何查询。
2. **不直接改变移动状态**：命中后的击退/浮空/受击位移由脚本调用 `motion_push_external`、notify cue 或 `motion_request_action` 完成；判定层只给命中点/法线/方向等数据。
3. **不内置生命值/伤害结算**：`damage_scale` 是倍率建议（Hitbox 倍率 × Hurtbox 倍率 × 攻击者 `outgoing_scale`），不解释 `payload` 内容。
4. **不解析骨骼动画**：MVP 的体积变换来自攻击者/目标的根姿态（`feet` + `facing_deg`）；骨骼/挂点绑定留给 H4，直接消费 C15 已交付的只读 `SkeletonPosePort`（`PoseSnapshot` 骨骼/挂点世界矩阵，契约 §7.6）。
5. **不做网络回滚/延迟补偿**：只保证单机确定性；联机预测/回滚另案。
6. **不改变现有回放金标**：功能默认不启用（无 actor 绑定 combat 时不执行任何判定）；既有场景脚本与 `StateHash` 不变。

---

## 3. 总体数据流与帧序

```
脚本 on_update(frame N)
  ├─ motion_step(attacker/target ...)      // 现有运动模板结算
  ├─ combat_activate/deactivate/...        // 可选：脚本显式控制受伤/攻击窗
  └─ (可选) combat_resolve()               // 高级：同帧拿到本次 HitEvent
── 脚本 on_update 结束 ──
runtime 帧末 post_update 钩子
  ├─ 按 actor 名升序收集 CombatActorSnapshot：
  │    feet / facing_deg / orientation?
  │    active_action、action.elapsed、action.duration、cancelled/finished
  │    active_channels / view_channels / attributes_eff.outgoing_scale
  │    hurtbox 启用/无敌状态、hit ledger
  ├─ CombatWorld.resolve_frame(dt, snapshots) -> Vec<HitEvent>
  │    1) 关闭/清理已结束动作的命中台账
  │    2) 逐 attacker 计算本帧生效 hitbox（动作时间窗 ∪ 显式激活）
  │    3) 逐目标候选 hurtbox 做 broadphase(AABB) → sweep/重叠窄相
  │    4) 自伤/频道/无敌/命中台账过滤
  │    5) 每目标每 hit_group 聚合选优
  │    6) 按稳定键排序输出 HitEvent，并更新 last_events
  └─ 同步节点/渲染照旧
脚本 on_update(frame N+1)
  └─ hit_events = combat_events()          // 默认下一帧读取
```

### 3.1 时间窗口径（必须精确实现）

- 动作绑定型 Hitbox 的时间窗 `window: [start, end)` 使用**开区间右端**（`start <= t < end`），避免在 `start/end` 相同边界重复触发；`t` 为该动作的 `elapsed`（秒，来自 `MotionOutput.action.elapsed`）。
- 若一次 `dt` 跨过整个窗口（例如 `dt=0.033`，窗口 `[0.250, 0.260)`），只要 `[prev_elapsed, curr_elapsed]` 与 `[start, end)` 有交集，仍视为本帧激活一次（命中台账保证不重复）。
- 动作结束、取消（`cancel_action` / 动作被替换）、teleport、unbind、场景重载：清空该 actor 全部命中台账与显式激活；动作切换时若 `hit_group` 相同也重置（新的 attack 实例）。
- 显式激活模式（未给 `action` 的 Hitbox）：`combat_activate(actor, hitbox_id, [attack_id])` 立即生效；`combat_deactivate` 或 `deactivate_at`（秒）关闭；`combat_update(dt)` 推进显式计时。显式模式与动作绑定模式共用同一 `CombatWorld` 判定循环。
- 多段命中：`max_hits_per_target` 默认 1；`rehit_interval`（秒）> 0 时，同一 `(hitbox_id, target)` 在间隔后可再次命中；总次数达到 `max_hits_per_target` 后停止，直到动作实例重置。

---

## 4. 数据模型（`r3e-combat`）

### 4.1 几何体

```rust
/// 局部/世界通用战斗体积形状；局部空间下由 offset + rotation 定位。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatShape {
    Sphere { radius: f32 },
    /// 任意方向线段胶囊：a/b 为局部空间两个端点，两端半径 radius（竖直胶囊是 a/b 同 xz 的特例）
    Capsule { a: Vec3, b: Vec3, radius: f32 },
    /// 有向盒：以 offset 为中心、rotation 旋转、half_extents 为三轴半长
    Box { half_extents: Vec3 },
}
```

约束：所有分量有限；`radius > 0`、`half_extents` 每轴 `> 0`；`a != b`（胶囊长度 > 0，退化则校验失败）；单体积最大尺寸上限防误配（如半径/半长 ≤ 10 m，局部偏移 ≤ 20 m）。

### 4.2 模板配置 `CombatSpec`

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CombatSpec {
    pub schema_version: u32,              // 必须 = 1
    pub id: String,                       // 模板 id（= assets/combat/<id>.json 文件名去扩展名）
    #[serde(default)]
    pub hitboxes: Vec<HitboxDef>,
    #[serde(default)]
    pub hurtboxes: Vec<HurtboxDef>,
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
    /// 相对 root（脚底 + 朝向 yaw）的局部偏移与 Euler YXZ 角度（yaw, pitch, roll）。
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    /// 预留：root（默认）/ bone:<name> / socket:<name>；MVP 只接受 root，其它值校验拒绝。
    #[serde(default = "default_attach")]
    pub attach: String,
    /// 是否启用扫掠连续检测，默认 true。
    #[serde(default = "default_true")]
    pub sweep: bool,
    /// 逻辑攻击组；同组多 hitbox 同帧命中同一目标合并。缺省 = hitbox.id。
    #[serde(default)]
    pub hit_group: Option<String>,
    /// 同目标最多命中次数（默认 1；0 = 无限，用于持续伤害区，需显式写 0）。
    #[serde(default = "default_max_hits")]
    pub max_hits_per_target: u16,
    /// 多段命中间隔（秒，0 = 无间隔，仅受 max_hits 限制）。
    #[serde(default)]
    pub rehit_interval: f32,
    /// 命中倍率（建议 1.0；乘到 damage_scale）。
    #[serde(default = "default_one")]
    pub damage_scale: f32,
    /// 世界/阵营频道（缺省 ["default"]；"*" 与所有频道相交）。
    #[serde(default = "default_channels")]
    pub channels: Vec<String>,
    /// 玩法标签（如 blade/heavy/projectile），供脚本筛选。
    #[serde(default)]
    pub tags: Vec<String>,
    /// 不透明附加数据（JSON 字符串，长度 ≤ 512 B；引擎不解析）。
    #[serde(default)]
    pub payload: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HurtboxDef {
    pub id: String,
    #[serde(default)]
    pub shape: CombatShapeDef,
    #[serde(default)]
    pub offset: [f32; 3],                 // root 空间：x 右、y 上、z 前（+Z 为朝向 0°）
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "default_attach")]
    pub attach: String,                   // MVP 只接受 root
    /// 受击倍率（默认 1.0；命中事件 damage_scale 乘上它）。
    #[serde(default = "default_one")]
    pub multiplier: f32,
    /// 多 hurtbox 同时重叠时的选优优先级（大者优先；同优先级按穿透深度/距离/字典序）。
    #[serde(default)]
    pub priority: i32,
    /// 默认是否启用（脚本可运行期开关，如护盾/缩身）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 部位标签（head/limb/weapon/shield 等），供脚本按部位处理。
    #[serde(default)]
    pub tags: Vec<String>,
    /// 世界/阵营频道（缺省 ["default"]；"*" 共享）。
    #[serde(default = "default_channels")]
    pub channels: Vec<String>,
}
```

`CombatShapeDef` 与 `CombatShape` 成对：

```json
{"kind": "sphere", "radius": 0.35}
{"kind": "capsule", "a": [0.0, 0.0, 0.0], "b": [0.0, 0.0, 1.6], "radius": 0.25}
{"kind": "box", "half_extents": [0.4, 0.6, 0.8]}
```

### 4.3 运行态与事件

```rust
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
    pub point: Vec3,              // 世界空间命中点（取目标 hurtbox 表面/中心折中，见 §5.3）
    pub normal: Vec3,             // 由目标 hurtbox 指向攻击者的方向（单位向量）
    pub damage_scale: f32,        // hitbox.damage_scale * hurtbox.multiplier * outgoing_scale
    pub hit_index: u32,           // 当前攻击实例对该目标第几次命中（1 起）
    pub swept: bool,              // 是否由扫掠（非纯静态重叠）产生
    pub tags: Vec<String>,        // hitbox.tags ∪ hurtbox.tags（去重保序）
    pub payload: Option<String>,  // hitbox.payload 原样透传
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CombatStats {
    pub frames: u64,
    pub active_hitboxes: u64,
    pub candidates: u64,          // broadphase 通过数
    pub overlaps: u64,            // 窄相相交数（过滤前）
    pub hits: u64,                // 最终事件数
    pub suppressed_ledger: u64,   // 被命中台账/次数上限抑制
    pub suppressed_invulnerable: u64,
    pub suppressed_channel: u64,
    pub suppressed_self: u64,
    pub rejected_inputs: u64,
}
```

运行态（每个 actor）：

- `HurtboxRuntime`：`enabled: BTreeMap<hurtbox_id, bool>`（初始取 spec）、`invulnerable_until_frame`/`invulnerable_remaining`（脚本 `combat_set_invulnerable` 设时长，按 dt 递减，确定性）、按需 `channels` 覆盖（默认跟随 actor 的 `active_channels` 或 spec 的 hurtbox channels，见 §6）。
- `HitLedger`：`BTreeMap<(group, hitbox_id, target), HitRecord { count, last_frame, last_time }>`；动作实例切换/取消/teleport/显式 reset 清空。
- 显式激活表：`BTreeMap<hitbox_id, ExplicitActivation { attack_id, start_time, deactivate_at }>`。
- 事件缓存：`last_events: Vec<HitEvent>`（按 `seq` 排序），保留最近一帧；脚本读取后可选择不清空（由下一次 `resolve_frame` 覆盖；同帧显式 resolve 后 runtime 自动步进跳过当帧，防止重复事件）。

---

## 5. 判定算法

### 5.1 局部→世界变换

1. Actor 根姿态：`root = Mat4::from_translation(feet) * Mat4::from_quat(yaw_quat(facing_deg))`（`+Z` 为 0°，与 `r3e-action-motion::forward_xz` 一致）。
2. 体积局部变换：`M = root * T(offset) * R_yxz(rotation_deg)`。
3. 形状变换：`Sphere` 中心 = M.transform_point3(ZERO)；`Capsule` 两端 = M.transform_point3(a/b)；`Box` 中心/三轴/半长 = M 变换；`scale` MVP 固定 1（不在体积上支持非均匀缩放，避免形状变形与误判）。
4. 防御性校验：任何 NaN/Inf 的 actor 姿态在 resolve 前被跳过并计 `rejected_inputs`，绝不产生 NaN 事件。

### 5.2 Broadphase

- 每个体积算世界 AABB；hitbox 扫掠时取上一帧与当前帧 AABB 并集；目标 hurtbox 取当前帧 AABB。
- 先比 AABB；不相交跳过。Actor 数量小（预期 ≤ 16 个战斗 actor，单 actor ≤ 32 hitbox / ≤ 16 hurtbox），AABB 粗筛足够；保留按需要升级为按坐标轴排序扫掠的结构，不影响接口。
- 自伤：`attacker == target` 默认跳过（恒禁，不提供自伤开关，避免误配；需要自伤/环境伤害用独立无攻击者 API 或后续另案）。

### 5.3 窄相与扫掠

- 基础窄相函数（纯解析、确定性）：
  - `sphere_sphere`：距离 vs 半径和；法线 = 中心差归一（退化取 `+Y`）；穿透 = r1 + r2 - d。
  - `sphere_capsule` / `capsule_capsule`：线段最近点；OBB 用「球/胶囊/OBB 到 3 轴投影 + 最近点」的保守 SAT/夹紧解（MVP 允许保守判定，不允许穿模漏判）。
- 扫掠策略（默认 `sweep: true`）：
  - 设 hitbox 上一帧中心/端点 `P0` 与当前 `P1`，把两帧体积包成一个**保守扫掠体积**（球：以 `P0→P1` 为轴的胶囊；胶囊：两帧端点集合的凸包近似为加长胶囊/双帧重叠并集；盒：两帧 AABB/双 OBB 并集；实现上统一可转成「双帧形状并集 + 中线胶囊」的保守壳），与目标当前 hurtbox 求交。
  - 若目标以相对速度移动，也把目标上一帧→当前帧 AABB 并入目标 broadphase；窄相以当前帧目标形状为准，宁可保守多判不发生穿透漏判。
  - 扫掠命中时 `swept=true`，命中点取交叠区域沿目标中心到 hitbox 当前中心连线的最近点（若退化取目标中心），normal 由目标指向 hitbox，穿透取保守重叠深度。
  - 可配置 `sweep:false` 退回纯当前帧重叠（命中点取 hurtbox 中心或表面上离 hitbox 最近点）。
- 不引入随机采样/帧率相关子步；`dt` 只影响时间窗和显式计时，不影响几何判定公式。

### 5.4 过滤顺序（必须固定，以便测试与复现）

对每个 attacker（名字升序）× 每个 active hitbox（id 升序）：

1. **时间窗/激活**：不在窗口内跳过。
2. **频道**：`hitbox.channels ∩ target.hurtbox.channels == ∅` → 计 `suppressed_channel` 跳过（hurtbox 自身未单独写 channels 时回退到 spec/actor 的 `default`；`"*"` 视为 ALL）。
3. **无敌/部位禁用**：`hurtbox.enabled == false` 或 actor 全局无敌（且该 hitbox 无 `ignore_invulnerable` 需求——MVP 不支持无视无敌，后续可加标签）→ 计 `suppressed_invulnerable` 跳过。
4. **几何**：AABB 粗筛 → 窄相；无交跳过。
5. **台账**：若该 `(group, hitbox_id, target)` 已达到 `max_hits_per_target` 或处于 `rehit_interval` 内 → 计 `suppressed_ledger` 跳过。
6. 收集候选交点 `Candidate { target, hurtbox, hitbox, depth, point, normal, swept }`。

同一 attacker 同一 `group` 对同一 target 的多个 Candidate 聚合：
- 命中部位选优：`priority` 降序 → 穿透深度降序 → `hurtbox.id` 升序；
- 合并后只产生一条 `HitEvent`（`damage_scale` 取该组内命中候选的最大值，`tags` 合并去重，`hitbox_id` 取选中候选；`hit_index` 按该组台账递增）。
- 不同 `group` 对同一目标可在同帧各产生一条事件（连招多段同帧生效需不同 group 或 `max_hits` 允许），事件按 `(attacker, target, group, hitbox_id, hurtbox_id)` 稳定排序，最后按 `seq` 递增。

### 5.5 命中台账更新

- 只有**最终发出 `HitEvent`** 的候选才写入台账：`count += 1`, `last_frame = frame`, `last_time = now`。
- 被过滤/被其他候选聚合掉的候选不写台账，避免「没真正命中却消耗次数」。
- 取消/结束动作、teleport、unbind、`combat_reset_hits(actor)`：清空该 actor 的攻击台账；目标自身被击倒/死亡由脚本开关 hurtbox 或无敌控制，不由引擎猜测。

---

## 6. 频道、属性与模板协作

1. **频道**：复用 `ChannelMask` 与场景 `ChannelRegistry`（见契约 v3 §6）。`CombatSpec` 解析时按场景注册表编译频道名；名称非法/超 64 → 报错；未知频道名与现有口径一致（空交集 = 不命中）。`"*"` 与所有频道相交。运行期 `combat_set_channels(actor, names)` 可覆盖该 actor 全部 hurtbox 的生效频道（用于副本/隐身/异世界），`combat_set_hurtbox_channels(actor, id, names)` 可按部位覆盖。
2. **与移动频道解耦**：`MotionRuntime.active_channels` 仍只决定移动碰撞/传感器；Combat 默认在自己的模板/脚本里显式给频道，不隐式读取运动频道（避免一次移动频道切换意外改变受击规则）；runtime 可以按项目策略把两者同步，但不写死在 Combat 内核。
3. **属性接入**：若 actor 绑定了运动模板且 `AttributeModel.enabled`，runtime 同步 `attributes_eff.outgoing_scale`；Combat 在计算 `damage_scale` 时乘上它。未启用属性模型/无运动 actor 时 outgoing_scale = 1.0。Combat 自身不访问 `CharacterAttributes`。
4. **与动作绑定**：模板 JSON 的 `hitboxes[].action` 直接对应 `assets/motion/*.json` 中的 `actions` key（如 `greatsword_hero.json` 的动作 id）；runtime 在收集快照时从运动宿主读 `MotionOutput.action.{id,elapsed,duration,cancelled,finished}`。动作 id 不存在不导致加载失败（可能是脚本显式动作），仅在 debug 日志计数；校验阶段若给了 `action` 但没有 `window` 直接拒绝。
5. **AIR notify 协作**：AIR `notifies[]` 已可映射为运动 notify cue；若攻击窗由动画 notify 驱动，脚本在动画事件回调里调用 `combat_activate(actor, hitbox_id)`/`combat_deactivate` 即可，Combat 不直接消费 AIR 数据，保持层间单向。

---

## 7. 对外接口

### 7.1 `r3e-core::host::combat`（f64 扁平 DTO，沿用 `ActionMotionHost` 模式）

`CombatHost` trait 只声明诉求/应答与默认方法；`NullCombatHost` 全部返回假/空/零，不 panic。脚本不依赖 `r3e-combat` 实现 crate。

```rust
pub enum CombatReq<'a> {
    Bind { actor: &'a str, template: &'a str },
    Unbind { actor: &'a str },
    /// 设置 actor 频道覆盖（None=恢复模板默认）
    SetChannels { actor: &'a str, channels: Option<&'a [String]> },
    SetHurtboxChannels { actor: &'a str, hurtbox: &'a str, channels: Option<&'a [String]> },
    /// 开关单个 hurtbox（护盾/缩身）
    SetHurtboxEnabled { actor: &'a str, hurtbox: &'a str, enabled: bool },
    /// 全局无敌（duration<=0 表示常驻，直到显式关闭）
    SetInvulnerable { actor: &'a str, enabled: bool, duration: f64 },
    /// 显式激活/关闭攻击窗（不依赖动作绑定）
    Activate { actor: &'a str, hitbox: &'a str, attack_id: Option<&'a str> },
    Deactivate { actor: &'a str, hitbox: &'a str },
    /// 清空命中台账（重新允许命中）
    ResetHits { actor: &'a str },
    /// 显式同帧结算（默认由 runtime 帧末自动结算）
    ResolveFrame { dt: f64 },
    /// 读取上一帧/最近一次结算事件
    Events,
    State { actor: &'a str },
    Stats,
    /// 查询调试体积快照（世界空间）
    DebugBoxes { actor: Option<&'a str> },
    Clear,
}

pub enum CombatRsp {
    Bool(bool),
    Events(Vec<HitEventDto>),
    State(Box<CombatStateDto>),
    Stats(CombatStatsDto),
    DebugBoxes(Vec<CombatVolumeDto>),
    Unit,
}

pub trait CombatHost {
    fn execute(&self, req: CombatReq<'_>) -> CombatRsp;
    fn as_any(&self) -> &dyn Any;
    // bind/unbind/set_channels/set_hurtbox_enabled/set_invulnerable/activate/deactivate/
    // reset_hits/resolve_frame/events/state/stats/debug_boxes/clear 默认方法省略...
}
```

`HitEventDto` / `CombatActorSnapshotDto` 全部使用 `f64` / `[f64; N]` / `bool` / `String` / 固定字段；不出现 `glam`、`Rc`、`serde_json::Value`。f32 转换只在 runtime 适配层。

### 7.2 脚本命令（建议命名，`r3e-script/src/api/combat.rs`）

与 `motion_*` 同风格（无 RPC，Domain 归 `Physics` 或新 `Combat`，按实现时能力清单登记）：

| 命令 | 作用 |
|---|---|
| `combat_create(actor, template)` | 按 `assets/combat/<template>.json` 绑定 actor（幂等，重复绑定重建） |
| `combat_channel(actor, channels)` | 覆盖 actor 受击/攻击频道（数组或省略=默认） |
| `combat_hurtbox(actor, id, enabled)` | 开关某受击部位 |
| `combat_invulnerable(actor, enabled, seconds)` | 无敌帧（seconds<=0 且 enabled=true 为常驻） |
| `combat_activate(actor, hitbox, attack_id?)` | 显式开启攻击窗 |
| `combat_deactivate(actor, hitbox)` | 显式关闭 |
| `combat_reset_hits(actor)` | 清命中台账 |
| `combat_resolve(dt)` | 显式同帧结算并返回事件数组 |
| `combat_events()` | 读取最近一次结算事件（默认帧末自动结算后的缓存） |
| `combat_state(actor)` / `combat_stats()` | 只读查询 |
| `combat_debug_boxes(actor?)` | 调试体积快照（世界空间形状/变换/激活） |

脚本只做参数搬运/形状校验；状态机、HP、受击硬直、无敌帧与 HUD 留在 `.rhai`。命令面新增后同步 `cmd_spec`、`r3e-script` 契约命令表、`capabilities.json`、基线测试计数与写点台账；不删除/修改现有命令。

### 7.3 Runtime 装配

- 新增 `crates/r3e-runtime/src/combat_host.rs`（实现 `CombatHost`）：持有 `CombatWorld` 与模板注册表，扫描 `assets/combat/*.json`（与 `assets/motion/*.json` 同生命周期，支持热重载清空）。
- 在脚本 `on_update` 帧末调用 post-update 钩子收集快照（actor 名单来自已绑定 combat 的 actor，若也绑定 motion 则读 `ActionMotionHost` 的动作运行态；否则 `action=None`，仅显式激活可用），按 actor 名升序调用 `CombatWorld::resolve_frame(dt, snapshots)`；同一帧若脚本已调用 `combat_resolve`，帧末跳过并沿用显式结果。
- 注入路径沿用 P2：`terrain_host::script_host` 构造时注入 `Rc<dyn CombatHost>`；`EngineApp` 持有一个句柄用于热重载清空；`ScriptContext.combat` 字段提供脚本绑定；编辑器/启动器可选按需接入（无注入时 `NullCombatHost`，所有 `combat_*` 返回空/false，不 panic）。

---

## 8. 模板 JSON 示例

`assets/combat/greatsword_hero.json`（攻击时间窗与 `assets/motion/greatsword_hero.json` 的动作 key 对齐）：

```json
{
  "schema_version": 1,
  "id": "greatsword_hero",
  "hurtboxes": [
    {
      "id": "body",
      "shape": { "kind": "capsule", "a": [0.0, 0.25, 0.0], "b": [0.0, 1.45, 0.0], "radius": 0.42 },
      "priority": 1,
      "tags": ["body"]
    },
    {
      "id": "head",
      "shape": { "kind": "sphere", "radius": 0.26 },
      "offset": [0.0, 1.72, 0.0],
      "priority": 2,
      "multiplier": 1.25,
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
      "damage_scale": 1.0,
      "tags": ["blade", "heavy"],
      "payload": "{\"damage\":24,\"hitstop\":0.06}"
    },
    {
      "id": "whirlwind_ring",
      "action": "greatsword_whirlwind",
      "window": [0.15, 0.90],
      "shape": { "kind": "capsule", "a": [0.0, 1.0, -1.6], "b": [0.0, 1.0, 1.6], "radius": 0.6 },
      "hit_group": "whirlwind",
      "max_hits_per_target": 3,
      "rehit_interval": 0.22,
      "tags": ["blade", "aoe"]
    }
  ]
}
```

脚本消费示例（伪 Rhai，展示响应分离）：

```rhai
// on_update
let events = combat_events();
for e in events {
    if e.target == "dummy" {
        let p = parse_json(e.payload);        // 脚本自行解释 payload
        dummy_hp -= p.damage * e.damage_scale;
        motion_push_external("dummy", [e.normal[0] * 0.6, 0.0, e.normal[2] * 0.6]);
        combat_invulnerable("dummy", true, 0.25);
        anim_play("dummy", "Hit_F");
    }
}
```

---

## 9. 校验、上限与错误口径

- **模板校验（加载期一次性失败，报出 `assets/combat/<id>.json` + 字段路径）**：
  - `schema_version == 1`、`id` 非空且与文件名一致（装配层校验）；
  - hitbox/hurtbox id 各自模板内唯一、非空、长度 ≤ 64；
  - `action` 存在时 `window` 必填且 `0 <= start < end`（有限数）；`action` 省略时 `window` 必须省略或忽略（建议拒绝「无 action 只写 window」避免误以为生效）；
  - `attach` MVP 必须为 `"root"`，否则明确拒绝并提示骨骼绑定后续另案；
  - 形状分量有限、正尺寸、局部偏移/旋转有限；
  - `damage_scale > 0`、`multiplier >= 0`、`max_hits...` 合理、`rehit_interval >= 0` 有限；payload ≤ 512 B；tags ≤ 16 个且去重；
  - channels 按注册表校验，≤ 64；
  - 数量上限：单模板 hitboxes ≤ 32、hurtboxes ≤ 16、每 hitbox tags ≤ 16；超限报错。
- **运行期输入校验**：未绑定的 actor / 未知 hitbox 或 hurtbox id / 非有限参数 → 返回 `false`（或空结果），计 `rejected_inputs`，不改变状态；所有运行态数值禁止 NaN/Inf。
- **空/Null 宿主**：未注入实现时全部查询返回空/false/零统计，不 panic、不打印每次调用日志。

---

## 10. 确定性、回放与状态边界

1. 固定步长、无随机、无隐藏队列；全部集合使用 `BTreeMap`/按名排序，候选与事件排序键固定（见 §5.4）。
2. 判定使用运动步进后的当帧姿态；同一帧内脚本先 step 哪个 actor 不影响结果（帧末统一按 actor 名升序处理）；显式 `combat_resolve` 同样内部按 actor 名排序，调用顺序无关。
3. **不新增 Scene / `StateHash` 字段**（Combat 模板是只读资产，运行态在宿主内存）；脚本把 HP/状态写入场景时仍按既有写入口参与哈希。重载场景/脚本 `clear()` 丢弃全部运行态。
4. 既有回放金标 `385482eb033d2964` 不变：未绑定 combat actor 的场景不执行任何判定、不增加事件、不改写场景；新增战斗验收场景单独建立夹具与确定性断言。
5. HitEvent 进入日志/调试统计可按 `seq` 重放；未来若需要录像回放事件，可直接序列化 `HitEventDto`，本期不做额外回放文件格式。

---

## 11. 性能预算

- 预期场景：≤ 16 个战斗 actor，单 attacker 本帧 active hitbox ≤ 8，单 target hurtbox ≤ 8；每帧候选对 ≤ 1024，AABB 粗筛后窄相 << 该值。
- `resolve_frame` 热路径不分配字符串、不 clone spec；事件构建才分配（命中数少）；使用复用缓冲 `Vec`；每帧预算远低于 0.1 ms（CPU 端）。
- 显式上限保护：单帧 active hitbox 总数 > 256 时截断并 warn/计 `rejected_inputs`，防止配置错误卡帧。

---

## 12. 调试与可观测性

- `combat_stats()`：帧数、active hitbox、candidates、overlaps、hits、各类 suppressed 计数、rejected inputs。
- `combat_state(actor)`：模板 id、绑定状态、hurtbox 开关/无敌剩余、当前 active hitbox/显式激活、台账摘要。
- `combat_debug_boxes(actor?)`：返回世界空间 `DebugBoxDto { kind: "hitbox"|"hurtbox", id, actor, active, shape, transform }`；脚本可据此画 HUD/日志/探针。
- 可选后续（不在本期验收硬要求）：`r3e-render` 增加调试线框 pass（球/胶囊/盒线框）挂在 `--combat-debug` 开关，仅编辑器/开发用，默认关闭且不影响生产渲染统计。

---

## 13. 分阶段实施计划

> 每阶段结束必须：`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`cargo xtask verify` 全绿；改动测试数刷新 `xtask/tests_baseline.json`（只增）；新增 crate/依赖登记 `xtask/dep_rules.json`；若增脚本命令同步 `cmd_spec`、`capabilities.json`、`r3e-script/tests/cmd_spec_contract.rs`、`prefab_cmd_spec` 及写点台账（无场景写入口则不改 M1_PLAN 写点）。

### H0 — 契约与纯数据层（不接 runtime/脚本）

- 拍板 H1–H9，把本方案并入契约 v4（新增 Combat 章节，注明扩展 C17，不动 P1–P4 冻结面）。
- 新建 `crates/r3e-combat/`：JSON 解析/校验、形状/变换/窄相/扫掠数学、`CombatSpec`/`HitboxDef`/`HurtboxDef`；无 `r3e-runtime`/`r3e-script`/`r3e-asset`/`r3e-render` 依赖。
- 单测：形状重叠/变换/AABB、扫掠保守性、JSON 校验正反例、未知字段拒绝、上限与 NaN 拒绝。
- 装配：`xtask/dep_rules.json` 登记新 crate；`tests_baseline.json` 增加 crate 基线。

### H1 — 判定核心 `CombatWorld`

- 实现 `CombatWorld`：actor 绑定/解绑、姿态与动作快照输入、时间窗 `[start,end)`、显式激活、频道/无敌/部位过滤、命中台账与多段命中、同帧聚合、稳定排序、事件缓存、统计。
- 单测覆盖：
  - 时间窗：边界 `start` 含/`end` 不含、跨窗口 dt、动作取消/结束/teleport 清台账、显式激活时长；
  - 命中：单 hit、同组多 hitbox 聚合、同目标多 hurtbox 优先级/倍率/标签合并；
  - 台账：默认只命中一次、`max_hits` 与 `rehit_interval`、被过滤不消耗次数；
  - 过滤：自伤、频道交集/`"*"`、hurtbox 禁用、全局无敌、无 actor/未知 id；
  - 扫掠：高速挥砍穿越不漏判、`sweep:false` 退回静态；
  - 确定性：同一输入两次运行事件逐字段一致、actor 插入/脚本步进顺序不影响结果。
- 验收：纯 CPU 测试全绿；不涉及场景/命令面。

### H2 — 宿主 DTO、Runtime 装配与脚本 API

- `r3e-core::host::combat`：`CombatHost` / `CombatReq` / `CombatRsp` / f64 DTO / `NullCombatHost`。
- `r3e-runtime`：`combat_host.rs` 模板扫描与 `CombatHost` 实现；接入 `terrain_host::script_host` 与 `EngineApp`，帧末 post-update 快照收集与自动结算；与 `ActionMotionHost` 读取动作 `elapsed/cancelled/finished` 和 `outgoing_scale`。
- `r3e-script/src/api/combat.rs`：`combat_*` 命令与 `ScriptContext.combat`；同步 `cmd_spec`、能力清单、命令契约测试、prefab 规格计数。
- 测试：`r3e-core` DTO 默认/trait 行为；`r3e-runtime` 宿主 roundtrip、动作绑定自动窗、Unrel resolve 同帧/下一帧、reload clear；`r3e-script` 脚本命令 4–6 条（创建/激活/事件/无敌/频道）。
- 验收：commands 计数按新增命令更新；既有回放金标不漂。

### H3 — 样例场景、受击反馈与文档

- 新增 `assets/combat/` 示例模板（如 `greatsword_hero.json` + 木桩 `dummy.json`）。
- 新增/扩展 headless 战斗验收场景脚本：攻击动作窗内命中木桩、窗外不命中、无敌帧挡住第二击、多段 `max_hits` 生效、脚本按 `HitEvent` 扣血/推击退/播受击动画；输出 HUD 断言（命中次数/部位/倍率/最终 HP）并在自动跑帧下稳定。
- 文档：`docs/ASSETS.md` 增 Combat 资产格式与校验清单；契约 v4 §Combat；方案文档记录 C17 解决状态；示例/README 说明如何用脚本消费事件。
- 验收：headless 自动运行 exit 0、断言全过；测试基线刷新；`cargo xtask verify` 全绿。

### H4 — 骨骼/挂点绑定与调试可视化（可选后续，不阻塞 H0–H3）

- 依赖 C15 已交付的骨骼姿态查询端口（`r3e_core::skeleton::SkeletonPosePort`；runtime 默认实现 `ScenePosePort`，读出 `PoseSnapshot.bones/sockets` 世界矩阵，契约 §7.6）：支持 `attach: "bone:<name>"`、`"socket:<name>"`，用骨骼/挂点世界矩阵变换局部体积；骨骼名走 `PoseSnapshot` 同一解析口径（精确路径 → 唯一短名 → 唯一后缀，多义视为缺失）；缺失骨骼名 → 校验/运行期显式报错（不静默退化）；来源为 `PoseSource::Physics`/`Constraints` 时与运动模板同一份快照，判定不写姿态。
- 可选 `r3e-render` 调试线框 pass 与编辑器 gizmo；网络预测/回滚补偿、环境/投射物独立判定源另案。

---

## 14. 验收清单（总）

1. **玩法语义**：动作绑定时间窗、显式激活、同组聚合、多段重击、部位优先级/倍率/标签、无敌/禁用部位、频道过滤、自伤禁止全部有单测钉住。
2. **确定性**：actor 顺序无关、固定输入两次运行 `HitEvent` 完全一致、非法输入拒绝且不污染状态。
3. **集成**：runtime 宿主、脚本命令、资产扫描、场景重载清理、与 `motion_*` 动作时间对齐；`NullCombatHost` 全空不 panic。
4. **回归**：P0.5–P4 现有测试全绿、回放金标 `385482eb033d2964` 不漂；新命令/新 crate 后的基线、能力清单与 `cargo xtask verify` 全绿。
5. **可调试**：`combat_stats` / `combat_state` / `combat_debug_boxes` 能定位「没打中」属于时间窗、频道、无敌、台账还是几何原因。

---

## 15. 风险与替代方案

| 风险 | 影响 | 缓解 |
|---|---|---|
| 帧末统一结算导致玩法脚本下一帧才看到命中 | 受击反馈延迟 1 帧（约 16.7ms） | 提供显式 `combat_resolve()` 同帧路径；默认自动模式保证顺序确定性；后续如需零延迟可在脚本 on_update 内显式结算 |
| 扫掠保守体积导致擦边多判 | 偶尔命中范围略大于视觉 | 形状配置留余量；逐 hitbox 可关 `sweep`；命中点/法线取保守最近点；用测试夹具覆盖 |
| 骨骼挂点缺失 | 无法精确跟随武器/头部运动 | MVP 用 root 空间近似盒/胶囊；模板字段预留 `attach` 但只接受 `root`；C15 骨骼姿态端口已落地，H4 直接消费 `SkeletonPosePort`/`PoseSnapshot` 补骨骼与挂点绑定 |
| 与物理刚体/渲染层耦合 | 破坏现有分层与确定性 | `r3e-combat` 纯 `r3e-core` + glam/serde；不引用 Rapier/render；调试线框独立可选 pass |
| 新脚本命令/新 crate 抬高门禁 | verify 测试基线/依赖检查失败 | 按 H0–H3 每阶段同步 dep_rules、tests_baseline、cmd_spec、capabilities、文档；每阶段跑完整 verify |
| 现有场景/金标漂移 | 回归断言失败 | 默认不绑定不执行；Combat 运行态不写 Scene；既有场景不改；新场景单独夹具 |

---

## 16. 结论与建议

按推荐决策 H1–H9 实施：先做纯 `r3e-combat` 数据层与判定核心（H0/H1，零命令面、低风险），再接 `CombatHost` 与脚本命令（H2），最后做样例/文档与门禁收口（H3）；骨骼挂点与调试线框留 H4 后续。这样既补齐 C17 的 hitbox/hurtbox 能力，又不改动 P1–P4 已冻结的运动模板契约、不破坏回放金标，后续可平滑叠加骨骼绑定与联机预测。
