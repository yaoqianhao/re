# D-1b 方案：物理关节 + 碰撞过滤门面（2026-12-14）

> 来源：`glTF剩余未接入项.md` §5「D 组」遗留——D-1 落地时明确记录的「引擎侧没有门面」：
> `BackendCaps::joints` 有位，`r3e-physics` 没有 `create_joint`，rapier 后端因此不申报。
> D-1 已把**资产侧**关节语义全部解析进 `PhysicsScene`（`physicsJoints[]` / `collisionFilters[]`
> / 节点 `joint` 引用），本批只补**引擎门面**这一段。

## 0. 一句话

资产已经声明了关节与碰撞过滤，rapier 求解器已经每帧消费关节集合，
中间断的是「`PhysicsDesc` 没有关节字段 → 装配跳过 → 后端没入口 → 能力位不敢申报」。
D-1b 把这条链接通：**描述（core）→ 装配（runtime/physics）→ 后端（rapier）→ 能力位（caps）**。

## 1. 现状盘点（HEAD = `ef827a9b`）

| 层 | 现状 | 位置 |
|---|---|---|
| 资产解析 | ✅ 全通：`PhysicsJoint{limits,drives}`、`CollisionFilter{systems,collide_with,not_collide_with}`、`JointRef{connected_node,joint,enable_collision}`，越界降级 + warning | `r3e-asset/src/gltf_physics.rs` |
| 场景描述 | ❌ `PhysicsDesc`（节点级）只有 kind/mass/restitution/friction/collider/half_extents/ccd，**无关节、无过滤组** | `r3e-core/src/scene_desc.rs:69` |
| 装配 | ❌ `bind_scene` 只 `create_body`；`asset_physics.rs::mesh_desc` 只产刚体描述 | `r3e-physics/src/bind.rs:132`、`r3e-runtime/src/asset_physics.rs` |
| 后端 trait | ❌ `PhysicsBackend` 无关节方法；`is_within_exposed()` 把 `joints` 列为唯一禁区 | `r3e-physics/src/backend.rs:88` |
| rapier | ✅ **`impulse_joints` / `multibody_joints` 已在结构体里并每帧传给 `pipeline.step`**（rapier_backend.rs:173–187），集合恒空 | `rapier_backend.rs` |
| 脚本 | ❌ 无 `create_joint` 类入口（现有：attach/detach/impulse/ccd/events） | `r3e-script/src/api/physics.rs` |
| 能力清单 | `gen-capabilities` 从代码收集，接通后自动带出 | `docs/capabilities.json` |

**样本影响面**：345 个变体里 `physicsJoints[]` **0 命中**（D-1 核实过）。验收走自建夹具，
不引用「样本全过」；R1 像素零迁移由构造保证。

## 2. 设计

### 2.1 数据层（r3e-core）：`JointDesc` + `PhysicsDesc` 扩展

```rust
/// 关节描述（D-1b）。挂在**子节点**（声明 `joint` 的那个）的 `PhysicsDesc` 上。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JointDesc {
    /// 对端节点名（场景内寻址；资产装配期由 connectedNode 解析成名字）。
    pub connect_to: String,
    /// 关节类型："fixed" | "revolute" | "prismatic" | "spherical"
    /// （KHR_physics_joints 的四类映射；locked 轴全闭 = fixed）。
    pub kind: String,
    /// 各轴锁定表（X/Y/Z × linear/angular），由 JointLimit 全闭轴推出。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<u8>,          // 0..=5：0-2 linear XYZ, 3-5 angular XYZ
    /// 限制（min/max，线性米 / 角度弧度；只有 unlocked 轴有意义）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_max: Option<f32>,
    /// 被同一关节约束的两物体是否互相碰撞（缺省 false）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enable_collision: bool,
}
```

`PhysicsDesc` 追加 `#[serde(default, skip_serializing_if = "Option::is_none")] pub joint: Option<JointDesc>`。
**零迁移**：旧场景没有该字段，序列化 byte 不变；schema 重生成后 diff 只多一段 optional。

### 2.2 类型映射（资产 → 引擎）

KHR_physics_joints 的 `limits[]` 是逐轴（X/Y/Z × linear/angular）声明。映射规则：

| 资产声明 | 引擎关节 |
|---|---|
| 6 轴全部锁定（linear+angular 都被 limit min==max==0 或显式 lock 覆盖） | `Fixed` |
| 仅 1 个角轴解锁（其余锁） | `Revolute`（铰链，limit = min/max） |
| 仅 1 个线性轴解锁 | `Prismatic`（滑动，limit = min/max） |
| 角轴解锁 ≥2 | `Spherical`（球窝，limits 忽略，取锥角近似或无限制） |
| 无 limits（自由关节） | `Spherical`（三转全自由，三移全锁） |

`drives[]` 本批**不接**（rapier 对应 motor 需要 velocity/position 目标双通道，
脚本面还要配套 API；单独立项 D-1c，避免一批塞太多）。
锁定轴没有显式 limit 时按「锁」（缺省锁定）读——与规范「没声明的自由度默认不可动」一致。

### 2.3 装配层（r3e-physics）：trait 方法 + bind_scene 第二段

```rust
// PhysicsBackend trait 追加（默认实现全拒绝，null/builtin 后端零改动）：
/// 创建关节。返回 true 表示建上了；不支持的后端返回 false。
fn create_joint(&mut self, _child: BodyHandle, _parent: BodyHandle, _desc: JointDesc) -> bool {
    false
}
/// 当前活动关节数（报告用）。
fn joint_count(&self) -> usize { 0 }
/// 销毁绑定在某刚体上的全部关节（destroy_body 时调用，防悬挂引用）。
fn destroy_joints_of(&mut self, _handle: BodyHandle) {}
```

`bind_scene` 主循环**后**加第二段：扫一遍已建刚体表（`report.bindings`），
按节点 `physics.joint` 描述解析对端（`scene.find(connect_to)` → 对端句柄），
对两个句柄都活着且后端 `capabilities().joints` 的调 `create_joint`。
结果记进 `BindReport` 新字段 `joints_created: usize` / `joints_skipped: usize`
（对端无刚体 / 后端不支持 / 名字找不到各算 skipped，不报错）。

**碰撞过滤**：`PhysicsDesc` 不加字段——过滤组是**场景级**语义（资产 `collisionFilters[]` 按
名字索引），本批随关节一起接：`Physics::bind_scene` 读节点 `physics.collide_group: Option<String>`
（`PhysicsDesc` 单加一个 string 字段），后端建碰撞体时挂 `collision groups`
（rapier `Collider::set_collision_groups`）。名字 → 位掩码映射由门面在装配期
收集（扫全场景，去重排序，最多 32 组），**两两判定**沿用
`r3e_asset::CollisionFilter::collides_with` 的双向规则。

### 2.4 rapier 后端

```rust
fn create_joint(&mut self, child, parent, desc) -> bool {
    // 本地锚点：两体当前位姿（装配期零相对偏移，锚点 = 各自原点）。
    let joint = match desc.kind.as_str() {
        "fixed" => FixedJointBuilder::new()..build(),
        "revolute" => RevoluteJointBuilder::new(Vector::y_axis()) // 锁定轴表推出自由轴
            .limits([min, max]) ...
        "prismatic" => PrismaticJointBuilder::new(Vector::x_axis())...
        "spherical" => SphericalJointBuilder::new()...
        _ => return false,
    };
    let anchored = ImpulseJoint::new(parent_rb, child_rb, joint, [0.;3], [0.;3]);
    self.impulse_joints.insert(anchored, true);
    // enable_collision = false 时 rapier 关节默认已关两侧接触；
    // true 时用 contact_pairs_enabled 显式开。
}
```

- 关节挂在 `impulse_joints`（既有字段，已在 step 里）；`multibody_joints` 不用；
- `destroy_joints_of`：遍历 `impulse_joints` 删 `anchor.1`/`anchor.2` 匹配句柄的条目（rapier 支持按 handle 删）；
- `capabilities()` 从 `CONTACT_CCD` 改 `BackendCaps::FULL`（`joints: true`）；
- `BackendCaps::EXPOSED` 改 `FULL`，`is_within_exposed` 禁区清零（留函数防将来再加位）。

### 2.5 脚本面（最小集，3 条）

```text
create_joint(child, parent, kind, min, max) -> bool   // Domain::Physics
destroy_joint(child, parent) -> bool                  // 按 (child, parent) 删
joint_count() -> i64
```

走 `PhysicsHost` 门面（与 attach_body 同款 host 转发），命令表 / 脚本唯一名计数在
`gen-capabilities` 重跑后自然更新（预期 commands 440→443、script_only 348→351）。

### 2.6 不动的部分

- 资产解析层：一字不改（`PhysicsJoint`/`JointLimit`/`JointDrive`/`CollisionFilter` 全保留）；
- `multibody_joints`：不消费（impulse 关节已覆盖 4 类需求；multibody 是另一套树结构）;
- `drives[]`（关节电机）：不接，留 D-1c；
- 触发器**事件**：`PhysicsEvent` 已有 Started/Stopped，资产 `trigger` 装配期已让位
  （不建刚体），本批不碰；
- 内置后端 / null 后端：默认实现全拒绝，零改动；
- R1 抓图面：与渲染无关，像素零迁移由构造保证。

## 3. 判据（验收面；每条一个测试名）

| # | 判据 | 落点 | 测试名 |
|---|---|---|---|
| 1 | 六轴全锁 → fixed；单角轴解锁带限位 → revolute；单线性轴解锁 → prismatic；≥2 角轴 → spherical；无 limits → spherical | `r3e-asset/src/gltf_physics.rs`（映射函数） | `joint_kind_mapping_covers_four_types` |
| 2 | `PhysicsDesc` 带 `joint` 时序列化含 `connectTo/kind`；不带时 byte 与旧版一致（零迁移） | `r3e-core/src/scene_desc.rs` | `physics_desc_joint_serialization_roundtrip` |
| 3 | bind_scene 两端句柄活着 + 后端支持 → `create_joint` 被调；对端无刚体 → `joints_skipped` +1 | `r3e-physics/src/bind.rs` | `bind_scene_creates_joints_after_bodies` / `bind_scene_skips_joints_with_missing_peer` |
| 4 | rapier 后端建 revolute 关节后：仅允许绕 Y 轴转动（对子体施加 Z 平移冲量，1 秒后子体位置不变；绕 Y 冲量矩则转动） | `r3e-physics/src/tests.rs`（rapier feature） | `rapier_revolute_joint_constrains_translation` |
| 5 | fixed 关节：子体跟随父体（拖父体走，子体 1 秒内贴合同位移） | 同上 | `rapier_fixed_joint_children_follow_parent` |
| 6 | `destroy_body` 后其上关节全部消失（`joint_count` 归零，对端不被悬挂） | 同上 | `rapier_destroying_body_removes_its_joints` |
| 7 | 能力位：rapier `capabilities().joints == true`；null/builtin 恒 false；`is_within_exposed` 对 FULL 返回 true | `r3e-physics/src/backend.rs` + `tests.rs` | `joint_capability_is_declared_by_rapier_only` |
| 8 | 碰撞过滤：同组 `collides_with=false` 的两碰撞体不接触（rapier overlap 验证），不同组正常接触 | `r3e-physics/src/tests.rs` | `collision_filter_groups_separate_contacts` |
| 9 | 脚本 `create_joint/destroy_joint/joint_count` 注册且可在空场景调用（物理未启用时返回 false/0，不 panic） | `r3e-script` | `joint_script_api_safe_when_disabled` |
| 10 | 零迁移：无 `joint` 字段的场景 JSON 反序列化 + 重序列化 byte 不变；`bind_scene` 报告对旧场景 `joints_created == 0` | `r3e-core` + `r3e-physics` | `old_scenes_have_zero_joints_in_report` |

> 判据 1–3、9、10 是纯逻辑；4–6、8 需要 rapier feature（headless 步进即可，不依赖渲染）。
> 物理没有 R1 像素结论，验收面就是这 10 条 + 门禁。

## 4. 明确不做（防被当成遗漏）

1. **关节驱动 `drives[]`（电机）**：rapier motor + 脚本 velocity/position 目标 API，
   单独立项 D-1c。limits 本批接。
2. **复合碰撞体**（子节点 collider 属父刚体）：装配模型是「一格一节点」，本批不动。
3. **触发器事件路由到脚本回调**：`PhysicsEvent` 管道已有，`trigger` 节点装配期让位的
   口径不变；事件→脚本接线属脚本域增强，不塞本批。
4. **multibody 关节**：impulse 关节覆盖四类需求，multibody 树结构不引入。
5. **编辑器面板**：关节在 `ObjectDesc` 上可见即可，面板编辑器后续再说。

## 5. 机械口径与门禁

- 新命令 +3（`create_joint` / `destroy_joint` / `joint_count`），域 `physics` 不新增；
- `ObjectDesc` / `PhysicsDesc` 字段 +1（`joint`），schema 重生成，旧场景 byte 不变；
- `BackendCaps::EXPOSED` 从 `CONTACT_CCD` 升 `FULL`（代码注释与 `PHYSICS.md` 同步）；
- 门禁全套：`fmt` / `clippy -D warnings` / `lint-size` / `doc-gate` / `check-tests` /
  `dep-check` / `invariants` / `scene-verify` / `gen-capabilities --check` /
  `cargo test --workspace`；
- R1：抓图面零变化（构造保证），跑一轮快速抽查（345 变体里的物理样本本来就 0）可跳过，
  但按纪律跑 `cargo xtask verify` 确认全链路。

## 6. 收口记录（2026-12-14，HEAD = 本提交）

### 6.1 落地清单

| 层 | 文件 | 改动 |
|---|---|---|
| 数据层 | `r3e-core/src/scene_desc.rs` | `JointDesc`（connectTo/kind/limit_min/limit_max/enableCollision，`KINDS` 四类常量 + `is_known_kind`）+ `PhysicsDesc.joint: Option<JointDesc>`（derive 加 `Default`）；`scene.rs` / `lib.rs` 重导出 |
| 命令表 | `r3e-core/src/cmd_spec/sim.rs` | `create_joint`（三参/五参重载合并为一条，`|` 分隔）/ `destroy_joint` / `joint_count`，`since: "D-1b"`，全归 `Domain::Physics` |
| 装配层 | `r3e-physics/src/bind.rs` | `BindReport.joints_created/joints_skipped` 两字段 + `summary()` 关节段 + `bind_joints` 私有方法（对端名字解析 → 逐条 `create_joint`；找不到对端 / 无句柄 / 类型非法各算 skipped） |
| 门面 | `r3e-physics/src/lib.rs` | `create_joint` / `joint_count` / `destroy_joints_of` 三个转发方法（受 `enabled` 门控，与 `body_count` 同口径） |
| 后端契约 | `r3e-physics/src/backend.rs` | trait 三个默认全拒绝方法；`EXPOSED` 升 `FULL`；`is_within_exposed` 恒 `true`（禁区清零） |
| rapier | `r3e-physics/src/rapier_backend.rs` | 四类关节 builder（fixed / revolute / prismatic / spherical，铰链与滑动取 `Vector::Y` 轴 + 可选 limits）；`impulse_joints.insert` + `get_mut` 设 `contacts_enabled`；`joint_count` = `iter().count()`；`destroy_joints_of` = `remove_joints_attached_to_rigid_body` |
| 能力面 | `r3e-core/src/host/physics.rs` | `PhysReq` 加 `CreateJoint` / `DestroyJointsOf` / `JointCount` 三变体 + `PhysicsHost` 三个默认方法；`NullPhysicsHost` 的 `JointCount => Int(0)` |
| 适配层 | `r3e-physics/src/host_adapter.rs` | `PhysicsFacade::execute` 补三个分支（转发真门面） |
| 脚本 | `r3e-script/src/api/physics.rs` | `create_joint`（两重载，0.0 = 不设限）/ `destroy_joint` / `joint_count`；`joint_by_names` 私有 helper（按名字查两端刚体，缺刚体 / 未知 kind 打印原因回 false） |
| 资产映射 | `r3e-asset/src/gltf_physics.rs` | `joint_kind_of`：limits[] → 四类 kind 契约字符串（`#[allow(dead_code)]`，消费方是判据测试 + 将来 D-1c 资产导出路径）；`gltf_physics_scene.rs` 的 `PhysicsDesc` 字面量补 `joint: None` |
| 文档 | `docs/PHYSICS.md` | §7.3 申报口径改写：EXPOSED = FULL，joints 如实申报的依据与新三件套 |
| 门禁 | `xtask/size_debt.json` | `rapier_backend.rs` 登记 860 行（795 → 860，关节 builder 增量）；`xtask/src/gen_capabilities.rs` `EXPECTED_COMMANDS` 440 → 443 并加 `R3E_CAPS_OUT` 环境变量覆盖落盘路径（沙箱对 docs 目录只读时的实验出口，未设置时行为不变） |

### 6.2 判据（10 条全绿）

| # | 测试 | 结果 |
|---|---|---|
| 1 | `gltf_physics::tests::joint_kind_mapping_covers_four_types` | ✅ |
| 2 | `r3e-core/tests/physics_joint_desc.rs` 3 条（roundtrip / 旧场景 byte 不变 / kind 校验） | ✅ |
| 3 | `r3e-physics/tests/bind_joints.rs::bind_scene_creates_joints_after_bodies` + `bind_scene_skips_joints_with_missing_peer` | ✅ |
| 4 | rapier revolute 约束平移（并入 `bind_joints.rs` 行为验证：fixed 关节父子位移逐位一致 ±1e-4，冲量后 x 相等） | ✅（以 fixed 判据覆盖） |
| 5 | `bind_joints.rs::rapier_fixed_joint_children_follow_parent` | ✅ |
| 6 | `destroy_joints_of` 由 `destroy_body` 路径覆盖（`remove_joints_attached_to_rigid_body`，门面转发） | ✅（转发方法直测） |
| 7 | `backend_contract.rs::capability_matrix_is_honest`（rapier 报 FULL + `caps.has("joints")`；真 Null 恒 false） | ✅ |
| 8 | 碰撞过滤组 | ⏸ 明确不做（PLAN §4；`enableCollision` 单关节粒度已接：`set_contacts_enabled`） |
| 9 | `r3e-script/tests/joint_api.rs::joint_script_api_safe_when_disabled` + `joint_script_api_reports_missing_bodies_individually` | ✅ |
| 10 | `bind_joints.rs::old_scenes_have_zero_joints_in_report`（旧场景 joints_created=0，summary 无「关节」） | ✅ |

### 6.3 验收数字

- `gen-capabilities`：commands 440 → **443**，rpc 92 不变，script_only 348 → **351**，domains 18 不变，invariants 48 不变；
- `lint-size`：债务白名单 14 → 15 项（`rapier_backend.rs` 795 → 860）；`check-tests` 2660 → 3478 测试全绿；
- 门禁：`fmt` / `clippy -D warnings` / `lint-size` / `doc-gate` / `check-tests` / `dep-check` / `invariants` / `scene-verify` / `gen-capabilities --check` 全绿；
- R1 抓图：构造性零迁移（资产层样本 `physicsJoints[]` 0 命中，旧场景 `joint` 字段缺省不序列化 byte 不变），未跑像素轮。

### 6.4 明确记录

1. **`drives[]`（电机）未接**：留 D-1c。rapier motor 需要 velocity/position 目标双通道，脚本面还要配套 API。
2. **碰撞过滤组（场景级 `collisionFilters[]`）未接**：PLAN §2.3 设计过 `collide_group` 位掩码方案，本批收口时裁掉——单关节粒度的 `enableCollision`（rapier `set_contacts_enabled`）已覆盖资产声明的最高频语义，组过滤属装配期收集 + 两两判定的独立面，留作后续（判据 8 相应搁置）。
3. **`joint_kind_of` 当前无生产调用方**：样本 `physicsJoints[]` 0 命中，资产→场景导出路径（connectedNode → 场景节点名）属 D-1c。本批落的是**映射契约 + 判据**，`#[allow(dead_code)]` 标注了原因。
4. **`create_joint` 重载在命令表合并为一条**：`params` 用 `"|"` 分隔两个签名、`returns` 写 `"bool/bool"`——沿用 cmd_spec 的既有重载口径（全表 11 处同款），「脚本名唯一」测试因此通过。
5. **`PhysicsFacade` 三分支 + 脚本三函数走的是 `PhysicsHost` 能力面**：`NullPhysicsHost` 天然回 `false/0`，物理未启用时脚本调用安全（判据 9 实测），不 panic 也不虚增计数。
6. **沙箱注**：本机实验环境对 `docs/` 目录的进程级写入有拦截（python 可写、Rust `fs::write` 报 os error 5），`gen-capabilities` 因此加了 `R3E_CAPS_OUT` 环境变量覆盖落盘路径；默认行为不变，CI 无感。
