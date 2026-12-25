# M2 计划：游戏可用最小集（串行 46 卡）

- 阶段定位：`AI_ROADMAP §3.3` M2，结构期，原估 6–8 周
- 计划形态：**严格串行**，一卡一提交，前卡 verify 全 11 步绿方可开下一卡
- 基线口径：全部数字取自 `docs/已完成/M2_BASELINE.md`（M2-A01 实测，2026-11-20）
- 当前进度：**A01 已完成**（提交 `6876995`）；**A02 已完成**（提交 `810d5ce`，D1–D13 结论见 `docs/已完成/M2_DECISIONS.md`）；**A03 已完成**（物理查询端口 trait 化 + `rapier` 转默认后端，实施记录见 `M2_A03_PORT_PLAN.md` §16：tests 1817 → **2017**、`r3e-physics/lib.rs` 1929 → **1542** 行（净减 387，判据 ≤0 满足）、`r3e-core` 零改动、verify 11 步全绿）；**A03b 已完成**（`script` 绑定端口化，能力面落 `r3e-core::host`、适配器落 physics/audio 各自 `host_adapter.rs`，实施记录见 `M2_A03B_HOST_PLAN.md` §9：tests 2017 → **2025**、`dep_debt` 清空且 `limit = 0`、`r3e-script/lib.rs` 2018 → **1979** 行、回放金标未漂移、verify 11 步全绿）；**A04 已完成**（`scene.rs` 拆域解债，实施记录见 `M2_A04_SCENE_PLAN.md` §12：`r3e-core/src/scene.rs` 3935 → **601** 行、`scene/` 子树 13 个文件全部 ≤800（最大 `tests_anim_b.rs` 577）、`size_debt` 债务 **23 → 22**、tests 2025 → **2025** 零删减、回放金标未漂移、verify 11 步全绿）；**A05 已完成**（`size_debt` 收紧，A05-D1 取**档 B**，实施记录见 `M2_A05_SIZE_PLAN.md` §12：`r3e-physics/lib.rs` 1542 → **461**（切出 `types.rs` 438 / `backend.rs` 289 / `tests.rs` 372）、`r3e-plugin/tools.rs` 1125 → **715**（测试切 `tools/tests.rs` 411）、`r3e-runtime/app.rs` 3032 → **2848** 留 base（测试切 `app/morph_bind_tests.rs` 82 + `app/key_event_tests.rs` 98），`size_debt` 债务 **22 → 20**、tests 2025 → **2025** 零删减、回放金标未漂移、verify 11 步全绿）；**B01–B05 已完成**（角色控制器，提交 `e131eab`/`c138058`/`afd4e00`/`c936a23`/`bb40589` + 收尾 `712824a`：tests 2025 → **2150**、commands 392 → **398**、rpc 62 → **68**、invariants 38 → **40**、workspace 成员 17 → **18**、`size_debt` 20 持平、回放金标 `385482eb033d2964` 未漂移；B05 人工栏已由老板真窗口回填）；**C 阶段已拍板**（2026-11-22，CD-1~CD-7 **全选推荐档**，方案见 `docs/已完成/M2_C_PLAN.md`：CD-1 档 A → C 阶段 `rpc` 预算 `+3` → **`+8`**，全局 `80` → **`85`**；CD-4 → C03 拆 `C03a`/`C03b`，C 阶段 ​7 卡 → **8 卡**，总卡数 45 → **46**）；**C01 已完成**（提交 `5f94d59`：新 crate `crates/r3e-terrain` 入 workspace（成员 18 → **19**），同卡登记 `dep_rules`（19 个 crate，`allow` 仅 `r3e-core`；`r3e-runtime` / `r3e-editor-host` 加许可）与 `tests_baseline`（2150 → **2166**）；`r3e-core` 追加 `TerrainPatch::sample_height`（从 nav 私有 `patch_height` 逐位上移，nav 实现不动，以 20 点交叉断言锁等价）；tests **+16**（块划分 6 / 采样 7 含与 nav 逐位等价 1 / LOD 枚举 3）；`size_debt` 20 持平、回放金标 `385482eb033d2964` 未漂移、verify 11 步全绿）；**C02 已完成**（提交 `c2d533b`：新增 `sample_height_lod(patches, grid, x, z, lod)` —— 块内按 `Lod::step` 跳采顶点后双线性、块边界带（= 粗档一个顶点跨度）强制回步长 1，接缝两侧逐点 `to_bits` 相等；`step == 1` 直接复用 `TerrainPatch::sample_height`；tests **+14**（`tests/lod_sample.rs`：块内误差 3 / 接缝 3 / 确定性与参数面 4 / 退化与重叠 4），r3e-terrain 16 → **30**，全局 2166 → **2180**；方案偏差：签名多收一个 `&BlockGrid`（见 `M2_C_PLAN.md` §5.4）；`size_debt` 20 持平、回放金标 `385482eb033d2964` 未漂移、verify 11 步全绿）；**C03a 已完成**（提交 `01fea8b`：新增 `block_mesh(patches, grid, index, lod, cfg) -> Option<TerrainMesh>` —— 顶点高度一律取 `sample_height_lod`、法线走网格中心差分、4 层权重按高度+坡度带 `fade` 过渡带归一化（四层全压掉时退化为层 0 = 1）；顶点密度 = patch 采样步长 × LOD 步长向上取整，三角数 L2:L1:L0 = 1:4:16；tests **+14**，r3e-terrain 30 → **44**，全局 2180 → **2194**；`size_debt` 20 持平、回放金标 `385482eb033d2964` 未漂移、verify 11 步全绿）；**C03b 已完成**（新增独立地形渲染管线，与 PBR 管线零交集：`r3e-render/src/terrain.rs`（473 行，`TerrainVertex` location 0..=3 / stride 48 / `TerrainPass` / `mix_layers` / `TerrainLayersUniform`）+ `terrain.wgsl`（4 层权重混合 lambert），装配层 `r3e-runtime/src/terrain_scene.rs`（293 行，D10 配置面 + 块计划 + LOD 重建计数）；tests **+13**（render 8 / runtime 5），`r3e-render` 316 → **324**、`r3e-runtime` 14 → **19**，全局 2194 → **2207**；方案偏差：帧序列接线推迟到 C07（`Renderer::frame` 签名改动超 `app.rs ≈ 2 行` 预算且无 GPU 不可验），LOD 重建口径改为「档位真变的块」（见 `M2_C_PLAN.md` §7.4）；`size_debt` 20 持平、回放金标 `385482eb033d2964` 未漂移、verify 11 步全绿）；**C04 已完成**（提交 `81a8889`：地形碰撞走独立通道、不进 `ColliderShape` —— `physics/heightfield.rs` 构造即校验 + `height_at` 双线性 / `normal_at` 中心差分 / `aabb` / `covers`，`terrain_query.rs` 射线按格子步进（起点在地表下报重叠）+ 胶囊重叠 + 扫掠 + `merge_ground`，`port_terrain.rs` 端口层「刚体候选 vs 地形候选」择优（已重叠优先、1e-4 内视为一次接触、同距按 node 升序保证稳定），`PhysicsBackend` 加 `set_heightfield` / `heightfield` 两个默认方法（Null 后端据此天然拒绝），builtin 只存数据、rapier 建静态 `HeightField3d`（不进 `records`，`body_count` 与能力位不变）；`sample_ground` 的地形合成放门面不放端口，否则两条路径各算一遍、日后漏改的症状是「角色调用比端口调用低一截」；tests **+26**（数据契约 6 / 装卸与切后端 4 / 双后端一致 8 组 / 地面采样 3 / 射线与胶囊 7 / 总闸 2），`r3e-physics` 239 → **265**，全局 2207 → **2233**；方案偏差：`port_impl` 一度顶穿 `lint-size`（826 > 800），把合成抽成 `port_terrain.rs` 后回到 768；`size_debt` 20 持平、回放金标 `385482eb033d2964` 未漂移、verify 11 步全绿）；**C05 已完成**（提交 `84f8b92`：生成器是纯函数，尺寸 + seed → `Vec<TerrainPatch>`，不读时钟/随机源；接缝靠「两个只看」——基高度只看世界坐标、微扰只看全局样本索引（`SplitMix64(seed ^ SplitMix64(gx<<32|gz))`，不拿坐标浮点喂噪声，否则接缝两侧 x 差 1 ulp 就裂出一条可走的缝）；采样点按整张地形统一网格定位、f64 算完落 f32，相邻块共享边界那一列样本；tests **+10**，`r3e-terrain` 44 → **54**，全局 2233 → **2243**；方案偏差：§9.3 第 10 条（`terrain.gen` 进 `TX_ONLY_METHODS`）并入 C06，因为 `args/tests.rs::tx_only_tables_are_consistent` 要求护栏名必须是已知协议方法，单卡加护栏当场变红，改为「175 米非整除尺寸仍无缝铺满」；`size_debt` 20 持平、金标未漂移、verify 11 步全绿）；**C06 已完成**（8 条 `terrain.*` 全部带 rpc（CD-1 档 A）、`Domain::Terrain`、`terrain.mesh` 挂 `Meta`；两条 invariant `weight_not_normalized`（判根因，不逐个顶点比 1）与 `block_gap`（只看格级覆盖、判 `Warn`）+ `Category::Terrain` 前后缀映射 + `layer_of` 归 `Static`；`TX_ONLY_METHODS` +4；命令面实现在 `r3e-runtime::terrain_ops`（`editor-host` allow 表不含 `r3e-terrain`），编辑器宿主与脚本宿主共用，`stats` 与 `mesh` 共用 `mesh_totals`；`app.rs` 装配改调 `crate::terrain_host`，2821 → **2816**（顺带还 5 行债）；tests **+57**（runtime 25 / editor-host 12 / script 12 / doc 5 / core 3），全局 2243 → **2300**；门禁 commands 398 → **406**、rpc 68 → **76**、`script_only` **330 不变**、domains 17 → **18**、invariants 40 → **42**；`size_debt` 20 持平、`dep_debt` 0、金标未漂移、verify 11 步全绿；偏差与取舍见 `M2_C_PLAN.md` §10.5）；**C07 已完成**（可玩性回归 2 收口——补 `terrain_draw`（绘制组帧 + 按相机裁块，11 测）/ `terrain_field`（地形→物理场地绑定，5 测）两处缺口、独立地形通道装配 `renderer/terrain_pass.rs` 落位、`tests/terrain_roam.rs` 10 条行走回归（缓坡 `grounded` 全程真、50° 陡坡推不上去、跨块不卡、坡顶高度 == `terrain.sample` <1 cm、双后端终点差 <0.5 m、同种子 `state_hash` 同）、真机首帧 uniform 越界 panic 修复（`pack_camera` 与 `CAMERA_UNIFORM_BYTES` 共用常量）、`doc-gate` 规则 4 改走 `r3e_doc::parse_scene`；tests **+30**（runtime 26 / physics 3 / render 1），`r3e-physics` 265 → **268**、`r3e-render` 324 → **325**、`r3e-runtime` 44 → **70**，全局 2300 → **2330**；命令面 406 / rpc 76 / domains 18 / invariants 42 / script_only 330 全部持平；`size_debt` 20 持平、`dep_debt` 0、金标未漂移、verify 11 步全绿；方案偏差 5 处 + 判据 #4 口径变更见 `M2_C_PLAN.md` §11.3）；**C 阶段累计：tests 2150 → 2330（+180，卡表预算 +108）**；**C 阶段 8 卡（C01 / C02 / C03a / C03b / C04 / C05 / C06 / C07）全部完成**；**D 阶段已拍板**（2026-11-24，`DD-1`~`DD-6` **全选 A 档**：格级位图 + string-pulling / 构造性一致 + 回归锁 / 二进制 `.navmesh` / 7 条命令全带 rpc（全局 `rpc` 目标 `85` → **`90`**）/ `nav.bake.empty` + `nav.backend.mismatch` / D06 headless + CLI 一键复现，结论见 `M2_DECISIONS.md` D17–D19）；**D01 已完成**（导航网格烘焙：`bake_with_field` 成唯一烘焙入口并改吃 `HeightField`、删 nav 私有 `patch_height` 锁死 `TerrainPatch::sample_height → HeightField → NavGrid.heights` 真值链、`CellClass` 与 `can_step` 共用 `step_verdict`、新增 `product.rs`（`NavProduct` + 两级摘要 + `.navmesh` 二进制 `R3NV` / 版本 1 / 尾部严格长度校验）与 `tests/product.rs` 26 测；tests 2338 → **2364**（`r3e-nav` 37 → **63**，**+26** 与 §卡表预算一致），commands 406 / rpc 76 / script_only 330 / domains 18 / invariants 42 全部持平，`size_debt` 20 持平、`dep_debt` 0、金标 `385482eb033d2964` 未漂移、verify 11 步全绿；落地口径五条 + 三处固定 eps 披露 + 三处口径订正（含 `.navmesh` 实际布局与 `D18` 字面的差异，D04 前须拍方向）+ 3 条遗留项见 `M2_D_PLAN.md` §4.1）；**D02 已完成**（A\* 寻路：**算法本体一行未重写**，只补①分类代价——`Slope` 按该边自身高差角 `1 + (deg/45°)×0.5`、`Step` 固定 `+0.15` m、`Flat`/`Blocked` 走几何长度，系数恒 ≥1 故 octile 仍可采纳、最优性不变；②失败码三子类 `NonFinite` / `OutOfBounds` / `OffMesh`，判定先 finite 后范围，`as_str` + `describe` 两条字符串面冻结并有测试钉死，`InvalidEndpoint` 仅追加 `reason` 字段、枚举与既有文面不改 → `nav.path` 兼容不破；③确定性由「靠容器顺序」升级为可断言（100 次重跑逐点 + `PathStats` 逐位相同）；tests 2370 → **2386**（`r3e-nav` 69 → **85**，**+16**＝预算 16、零删减），commands 406 / rpc 76 / script_only 330 / domains 18 / invariants 42 全部持平，`size_debt` 20 持平（**`grid.rs` 一行未改**）、`dep_debt` 0、金标 `385482eb033d2964` 未漂移、verify 11 步全绿；判据 5 实测 200×200 m 蛇形长廊展开 **142629**（上限 40 万，35.7%）、`cost` 1570.66 m；落地口径四条 + 三处实现坑 + 一处算术订正（§3.5「0.25× 上限」应为 0.4×）+ 3 条遗留（`reason` 透出交 D04 / `BudgetExceeded` 分支本卡不可触发 / `tests/path.rs` 688 行超原预算 380 的说明）见 `M2_D_PLAN.md` §5.1）；**D03 已完成**（路径平滑与代理移动：`DD-1=A` 定了导航域只到格中心折线、没有多边形轮廓与端口，故走 **string-pulling（视线剪枝 + 拐角内缩）**、**不做严格漏斗**；`smooth_path` 先二分找最远可见点剪枝、再对内部顶点沿 `-(a+b).normalize()` 内缩，三道防线（每段 `segment_ok` / 内缩点可走且离障 ≥ `agent_radius` / 总长不超剪枝前）保证「宁长不穿」；`NavAgent` 只沿折线推进、按投影纠偏、落脚不可走即 `off_path` 停住，**不做局部避障**（否则无法用「离障距离」证伪路径本身）；tests 2386 → **2402**（`r3e-nav` 85 → **101**，**+16**＝预算 16、零删减），`grid.rs`/`tests/path.rs` 均一行未改（688 行不动）、`size_debt` 20 持平、`dep_debt` 0、金标 `385482eb033d2964` 未漂移、verify 11 步全绿；实测代理 75 步到点 / 上界 113、贴地 ≤1 mm（判据 1 cm 收紧）；落地口径五条 + 口径披露三处 + 两处实现坑（内缩方向取反、到点 `seg` 必须越过最后一段）见 `M2_D_PLAN.md` §6.1）；**D04 已完成**（`nav.*` 7 条全带 rpc + `api.rs` 894 → 780 当场切分 + `nav.path` 失败 `reason` 透出；tests 2402 → 2410，`commands` 413 / `rpc` 83 / `invariants` 44 三源一致，`size_debt` 一项未加）；**D05 已完成**（1.6× 判据 + 可配置：默认 20 组 / seed 42 / 1.6× 实测最大 **1.06**、覆盖 40 组 / seed 7 / 1.4× 同方向仍成立、`cases==0` 与 `limit<=0` 及非有限阈值双入口被拒、不可达计入 `skipped` 并与 `disconnect_point` 互证；tests 2410 → **2420**，`r3e-nav` 113，零删减）；**D06 已完成**（可玩性回归 3：headless 航点跟随 + CLI 一键复现；**零 `src` 改动**，全部用既有公开 API（`NavAgent` / `smooth_path` / `path` / `disconnect_point` / `bake_with_backend` / `product` / `from_product`）拼出 60 Hz 跟随回路，新文件 `crates/r3e-nav/tests/nav_agent_follow.rs` 781 行；判据 1 逐段 5.42 / 2.73 / 8.08 / 8.72 s、误差 0.125 / 0.075 / 0.077 / 0.975 m 均在时限内（全程 26.73 s），目标中途换道后代理从当前位置续行、不回头；判据 2 全程 `walkable`（违例 0）、离障最小 2.000 m、穿墙帧 `z ∈ (6,10)`（是穿缺口不是穿墙）、山脊贴地误差 **0.000 m**；判据 3 双后端 `builtin` / `rapier` 的 `product_hex` 逐格位相等 + 终点差 **0**（比原判据的 `state_hash` 口径更紧）；判据 4 产物 **42870 B** 经文件往返后终点漂移 **0**、`path` 逐点相等（端到端 CLI 需宿主进程，边界已登记为遗留）；判据 5 目标关进封闭房间后代理停在断连边界 `(24.75, 0, 22.25)`、584 帧抵达、停断后 120 帧累计位移 ≤1 m 且最长连续静止 ≥60 帧；tests 2420 → **2426**（`r3e-nav` 113 → **119**，**+6**＝预算 6、零删减），`size_debt` **20** 一项未加、`dep_debt` 0、commands 413 / rpc 83 / script_only 330 / domains 18 / invariants 44 全部持平、金标 `385482eb033d2964` 未漂移、verify 11 步全绿；实现要点七条（含一处假红订正：用终点位置断言过程量）见 `M2_D_PLAN.md` §9.1）；**D 阶段 6 卡（D01 / D02 / D03 / D04 / D05 / D06）全部完成，D 阶段收口**（tests 2338 → **2426**）；**E 阶段已拍板**（2026-11-26，`P1`~`P6` 全采草案推荐值，`P5` 记草案 B：`prefab.spawn` + `prefab.info` 带 rpc、`prefab.define` 无 rpc，结论见 `M2_DECISIONS.md` D20，方案见 `docs/已完成/M2_E_PLAN.md`）；**E01 已完成**（提交 `feat(m2-E01)`：新建 `prefab/{mod,template,instance,diff,table}.rs` + `prefab_schema.rs` + `bin/prefab_schema_dump.rs` + `tests/prefab.rs`，落盘 `assets/prefab.schema.json` 与 `assets/prefab/prop/crate.json`；tests 2426 → **2445**，`r3e-core` 646 → **665**，**+18**＝预算 18；三态 `FieldOverride<T>` 与 12 字段 `ObjectOverride` 宏单点生成，`diff`/`revert` 归 E03；commands 413 / rpc 83 / script_only 330 / domains 18 / invariants 44 全部持平，`size_debt` 20 未动、`dep_debt` 0、金标未漂移、verify 11 步全绿；落地口径与三处差异见 `M2_E_PLAN.md` §4.5）；**E02–E05 已完成（E 阶段收口）**（2026-11-26，四个本地提交未 push：`feat(m2-E02)` 实例化与 Scene 集成（tests 2445 → **2459**，`r3e-core` 679）、`feat(m2-E03)` 覆盖只存差异与可逆（tests 2459 → **2471**，core 689 / doc 171）、`feat(m2-E04)` 命令 / rpc / `override_leak` 不变量（tests 2471 → **2483**，`commands` **419** / `rpc` **85** / `script_only` **334** / `invariants` **45**）、`feat(m2-E05)` 判据测试与文档收口（tests 2483 → **2489**，`state_hash` 实例段补齐）；E 阶段累计 tests 2426 → **2489**（+63，预算 +58），`domains` 18 / `size_debt` 20 / `dep_debt` 0 持平，金标 `385482eb033d2964` 未漂移、verify 11 步全绿；落地口径见 `M2_E_PLAN.md` §5.5 / §6.5 / §7.6 / §8.4）；**2026-12-22 复核（原「下一张卡：F01」已过时）**：F 阶段实际推进到 **F10**（2026-12-05，tests 2,623 → **2,634**）与 **F16**（四足资产接入，2026-12-02，tests 2,562 → **2,565**）。F01–F10 逐卡提交为 `513c981e`（F01）/ `d0f85fb7`（F02）/ `18674766`（F03）/ `52217b32`（F04）/ `dc64a193`（F05）/ `bc24f2d3`（F06）/ `23c3c27b`（F07 追加卡）/ `7dfdebaf`（F08）/ `fcfae40c`（F09）/ `130dcfad`（F09/B + F10），F16 为 `93323233`。`M2_F_PLAN.md` §18 的里程碑：**M3（地面位移执行层）/ M6（AABB 断言基建）已完成**、**M4（飞行专项）部分完成**（悬停软约束 / 起降过渡 / 悬停带断言已落，姿态层与真飞行角色 0.15 m 实测未做）。**剩余**：F11–F15 与 F17–F20（见 `M2_F_PLAN.md` §19 / §20）。测试口径：`xtask/tests_baseline.json` 合计 **2,660**，2026-12-22 全量实测 **3,562**（`AI_ROADMAP.md` §8 看板：快照 2,660 → 实测 3,562，各 crate 只涨不跌）。
- 拍板后果（已计入本文件全部数字）：D1/D2/D12/D13 四项选 B → 卡数 44 → **45**、tests 目标 +546 → **+750**、引擎 crate 16 → **19**、`dep_debt` 2 → **0**
- 日期：2026-11-20

---

## 0. 本目录文件

| 文件 | 作用 | 状态 |
|---|---|---|
| `M2_BASELINE.md` | M2-A01 基线对账、verify 11 步留证、债务台账现状 | 已完成（实测值，唯一权威口径） |
| `M2_PLAN.md` | 本文件：目标、46 卡串行计划、门禁预算、执行规程 | 生效中 |
| `M2_DECISIONS.md` | 决策清单 D1–D20，已全部拍板（A02 D1–D13 含 4 项非建议项落地约定；C 阶段 D14–D16；D 阶段 D17–D19；**E 阶段 D20**） | **已拍板**（无外部阻塞） |
| `M2_PERF_PLAN.md` | 性能验收口径与跨硬件测试计划（D11 附加要求），H05 按此出结论 | 生效中，M2 全程参考 |
| `M2_A03_PORT_PLAN.md` | A03 物理查询端口实施规划（落点改 `crates/r3e-physics`，2026-11-20 老板指令） | **已确认**（四项决定拍板），A03 可开工 |
| `M2_A03B_HOST_PLAN.md` | A03b `script` 绑定端口化设计稿（trait 默认方法 + 函数式适配器） | **已实施**：§9 为实施记录（5 处偏离：trait 落 `r3e-core`、适配器落各域 crate、`new` 签名改 trait 对象、match 内嵌、tests +8 而非 +56）|
| `M2_PROPOSAL_CAPABILITY_SLOTS.md` | 插件写侧能力槽位提案，提交给 `D:\ai_ide` | 对外提案，**不在 M2 执行链路内**，与本计划无依赖关系 |
| `M2_E_PLAN.md` | E 阶段（E01–E05，Prefab）详细方案：三态覆盖 / `Arc` 共享 / 逐卡判据与门禁配平 / **§14 `P1`~`P6` 全采草案推荐值** / **§4.5 E01 实施记录** | **已拍板，E01–E05 全部完成** | E01–E05 开工前必读 |

阅读顺序：`README.md` → 本文件 → `M2_DECISIONS.md` →（需要核对数字时）`M2_BASELINE.md`。

---

## 1. 目标与判据

来自 `AI_ROADMAP §3.3`，七项，后项依赖前项，**不可并行**。

| 序 | 内容 | 前置 | 判据（可自动判定） | 本计划阶段 |
|---|---|---|---|---|
| 1 | 角色控制器（胶囊/台阶/斜坡/地面吸附） | 物理端口 trait 化完成 | headless 里角色沿斜坡上行高度误差 <2cm | A03 + B |
| 2 | 地形（高度图/分块/材质混合/碰撞） | 1 | 200×200 米地形可由 CLI 生成，哈希可复现 | C |
| 3 | NavMesh + A\* | 1、2 | 给定起终点，路径可通行且长度 ≤ 直线 1.6 倍 | D |
| 4 | Prefab / 实例化 + 覆盖 | 无（排在 3 后保持串行） | 同 prefab 实例 100 个，覆盖字段只存差异 | E |
| 5 | IK + 根运动 + 动画事件 | 1 | 动画事件在固定帧触发，可断言 | F |
| 6 | 场景分块流式加载 | 2、4 | 分块切换不产生帧尖峰（<2ms） | G |
| 7 | `r3e-game` 垂直切片 | 全部 | 可走、可交互、有 NPC、有任务，60fps | H |

**铁律**：每完成 1–2 项做一次「可玩性回归」，不许 7 项做完才第一次试玩 → 落为 B05 / C07 / D06 / F06 / G05 / H05 六张回归卡。

**退出条件**：`r3e-game` 里一个 200×200 米地形场景，玩家可自由行走、NPC 能寻路追击、目标硬件稳定 60fps，且全部可由 CLI 生成与验证。

---

## 2. 基线（引自 M2_BASELINE.md，勿再手改）

| 指标 | 基线值 | 目标值 |
|---|---|---|
| `#[test]` 总数 | 1817 | ≥ 2567（+750） |
| commands | 392 | ≥ 433（+41） |
| rpc | 62 | ≥ 90（+28；D 阶段拍板 DD-4 档 A 后由 ≥85 抬至 ≥90） |
| script_only | 330 | ≤ 330（不新增仅脚本命令） |
| domains | 17 | 19（+2：terrain、game） |
| invariants | 38 | ≥ 48（+10） |
| 依赖违规 / 债务 | 0 / 2 | 违规 0；债务 **2 → 0**（A03b 偿还后 `limit` 降 0，D13=B） |
| 引擎 crate 数 | 16（+xtask 共 17 成员） | **19**（+xtask 共 20 成员；新增 `r3e-character`、`r3e-terrain`、`r3e-game`） |
| 最大文件 | `r3e-core/src/scene.rs` 3935 | ≤ 1200（A04 拆域后）｜**A04 实测：`scene.rs` 601 行，`r3e-runtime/src/app.rs` 3032 仍是最大文件（G02 处理）** |
| 次大文件 | `r3e-runtime/src/app.rs` 3028 | ≤ 1200（G02 拆域后） |
| 回放金标 | `final=385482eb033d2964` | 每卡允许推进，但必须两次运行同哈希 |

**两条硬约束**（决定了卡序设计）：

1. **依赖边口径分两段**（D13=B 后不再是"一律顶格"）：
   - **A03b 之前**：`dep_debt` 的 `limit=2` 仍顶格（`script→physics`、`script→audio`），此阶段任何新增跨层边立刻让 `dep-check --strict` 变红。A03 / A04 / A05 不得给 `r3e-script` 加任何依赖。
   - **A03b 之后**：债务清零、`limit=0`，但 `dep_rules.json` 白名单仍是硬门禁 —— 新 crate 不登记即失败（doc_gate 规则 5）。故全部新能力走 **core 契约 + 命令注册**，`r3e-script` 永远不直连新 crate（`r3e-character` / `r3e-terrain` 都不进它的 allow 表）。
2. `app.rs` 3028 行，项 1/6 都要往这里加帧驱动与流式提交，行数会继续涨。故把 app.rs 拆域提前到 **G02**，并规定：G 阶段开始前任何卡在 `app.rs` 新增超 100 行即触发提前拆分。
3. **新 crate 登记三件套**（B01 / C01 / H01 三卡各自必须同卡完成，缺一门禁必红）：`xtask/dep_rules.json`（规则 5）、`xtask/tests_baseline.json`、`workspace Cargo.toml` 成员；文件超 800 行还需 `xtask/size_debt.json`。

---

## 3. 阶段与卡片总览

| 阶段 | 卡号 | 对应项 | 卡数 | 门禁增量（tests / cmd / rpc / inv / domains） |
|---|---|---|---|---|
| A 清障与准备 | A01–A05 + **A03b** | 前置 | **6** | **+256** / 0 / 0 / 0 / 0 |
| B 角色控制器 | B01–B05 | 项 1 | 5 | **+82** / +6 / +6 / +2 / 0 |
| C 地形 | C01–C03b + C04–C07 | 项 2 | **8** | **+108** / +8 / **+8** / +2 / +1 |
| D 导航 | D01–D06 | 项 3 | 6 | **+82** / +7 / **+7** / +2 / 0 |
| E Prefab | E01–E05 | 项 4 | 5 | +58 / +6 / +2 / +1 / 0 |
| F 动画 | F01–F06 | 项 5 | 6 | +62 / +6 / +2 / +1 / 0 |
| G 流式 | G01–G05 | 项 6 | 5 | **+58** / +5 / +2 / +1 / 0 |
| H 垂直切片 | H01–H05 | 项 7 | 5 | **+44** / +3 / +1 / +1 / +1 |
| **合计** | 46 卡 | 7 项 | **46** | **+750 / +41 / +28 / +10 / +2** |

> **卡数演进**（四次变化，逐次留痕）：
> 1. 草案 42 卡 → **44 卡**：新增 `A05`（`size_debt` 收紧，来自 A01 发现）与 `G02`（`app.rs` 拆域提前）。草案引用 `scene.rs 3947` / crate 16 旧口径按 A01 实测修正为 `3935` / `16 个 r3e-* + xtask = 17 个成员`。
> 2. 44 卡 → **45 卡**（A02 拍板后）：D13=B 偿还 `dep_debt`，新插 `A03b`。
> 3. 预算 `+546` → **`+750`**：来自 4 项非建议项的连锁后果（D1 双后端、D2 新 crate、D12 新 crate、D13 偿债卡，以及 D5/D10 可配置、D11 采样脚本）。逐项差额见 `M2_DECISIONS.md`「非建议项影响总览」。
>
> 门禁目标值随之为 `tests ≥2567 / commands ≥433 / rpc ≥90（D 阶段 DD-4 档 A 后由 ≥80 经 ≥85 抬至 ≥90）/ invariants ≥48 / domains 19 / 债务 0 / crate 19`。
>
> **2026-11-20 修订（B 阶段拍板 BD-1 档 A）**：B 阶段 `rpc` 预算由 `+2` 改为 **`+6`**——6 条 `character.*` 命令全部带 rpc 才不破坏守恒规则 4（`script_only` 不增）。全局目标随之 `76` → **`80`**（+14 → +18）。理由与三档取舍见 `M2_B_PLAN.md` §9 BD-1。
> 4. 45 卡 → **46 卡**（C 阶段拍板后，2026-11-22）：C03 拆为 `C03a`（网格与 4 层权重，headless 全可判）/ `C03b`（独立渲染管线与混合着色，GPU 观感走人工）——两卡的失败原因性质不同，合成一卡会让「网格算错」与「着色错」表现相同、无法分离定位。先例为 A03 → A03b 的插入方式。
>
> **2026-11-22 修订（C 阶段拍板 CD-1 档 A）**：C 阶段 `rpc` 预算由 `+3` 改为 **`+8`**——8 条 `terrain.*` / `terrain.mesh` 命令中 7 条脚本可见、1 条入 `Meta`（共 8 条带 rpc）才不破坏守恒规则 4（`script_only` 330 不增）；若只给 3 条 rpc，`script_only` 会涨到 335，与「三者同时成立」矛盾。全局目标随之 `80` → **`85`**（+18 → +23）。理由与三档取舍见 `M2_C_PLAN.md` §12 CD-1。
>
> **2026-11-24 修订（D 阶段拍板 DD-4 档 A）**：D 阶段 `rpc` 预算由 `+2` 改为 **`+7`**——7 条 `nav.*` 命令全部带 rpc，`nav.export` / `nav.import` / `nav.stats` 才能被 `r3e-cli` 与脚本直调（`DD-6` 的「CLI 一键复现」正依赖这条；只留 2 条 rpc 时复现链断在 `export` / `stats`）。`script_only` 保持 **330**。全局目标随之 `85` → **`90`**（+23 → +28）。注意：`M2_PLAN` §4 原计划（7 条中 2 条带 rpc）本身自洽可达 433/85，档 A 是以多 5 条 rpc 换取「全命令面可脚本化」的更优解，不是唯一解——口径详见 `M2_D_PLAN.md` §10 DD-4 与 `M2_DECISIONS.md` D19。
>
> **2026-12-24 追加（粒子 RPC 补齐，非 M2 卡）**：`commands` 446 → **456**、`rpc` 100 → **106**、`script_only` 346 → **350**、`domains` 18 → **19**——新增 `particle` 域 7 条（6 条带 `particle.*`，`set_particle_dissolve_with_edge` 是脚本别名、rpc 为 `None`）+ `sim.rs` 追加仿真推进三条（`pause_simulation` / `resume_simulation` / `step_frame`，纯脚本）。这三条此前在脚本侧注册却没有命令表条目，属登记缺口，本次一并补齐。`domains` 19 与本节目标一致、未突破预算，`invariants` 48 不变；口径见 `crates/r3e-core/src/cmd_spec/particle.rs` 头注释与 `gen_capabilities.rs` 的 `EXPECTED_COMMANDS` 注释。

### 3.1 A 阶段：清障与准备（6 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| A01 | 基线对账与 verify 留证 | — | `docs/已完成/M2_BASELINE.md` | 已完成（提交 `6876995`）：11 步全绿、基线唯一、偏差清单 8 条处置 |
| A02 | 决策拍板 D1–D13 | A01 | `docs/已完成/M2_DECISIONS.md`、`M2_PERF_PLAN.md` | 已完成：13 项结论全部落盘，4 项非建议项的落地约定写明，计划与预算同步重算 |
| A03 | 物理端口 trait 化（**双后端 + `rapier` 转默认**，D1=B） | A02 | `r3e-physics`（`port.rs` / `port_impl.rs` / `builtin_backend.rs` / `rapier_backend.rs`），`r3e-core` **零改动** | **已完成**（实测见 `M2_A03_PORT_PLAN.md` §16）：capsule / raycast / heightfield 三组 trait **定义落 `crates/r3e-physics/src/port.rs`**（2026-11-20 修订，原「落 core」作废）；`r3e-physics` 两套实现并存；`default = ["rapier"]` 且 `--no-default-features` 回落 builtin 可跑；**同一套契约测试双后端各跑一遍全绿**；`lib.rs` 净增 ≤0（新代码进新文件）；`r3e-script` 不新增依赖边 |
| **A03b** | **`dep_debt` 两条偿还：`script` 绑定端口化**（D13=B） | A03 | `r3e-script`（`host.rs` 新建）、`r3e-runtime`（`script_bind.rs` 新建）、`xtask/dep_debt.json` | 形态 = **trait 默认方法 + 函数式适配器**（`PhysicsHost` / `AudioHost`，签名全脚本原生类型，统一转发到 `execute(Req)->Rsp`，闭包即适配器），见 `M2_A03B_HOST_PLAN.md`；实测范围 **69 个绑定调用点 / 706 行**（物理 24 / 340 行、音频 45 / 366 行），trait 能力面 **53 个去重方法**（物理 16 / 音频 37）；「53 个 / 704 行」与实测是两个维度，非粗估误差，详见 `M2_DECISIONS.md` D13 第 2 条口径校准；`dep_debt.json` 删两条、`limit` 2 → 0；`r3e-script` allow 表保持 3 项不变；**零行为变化**（1817 基线测试零删减、回放金标不漂移；接受 30 处 `ScriptHost::new` 的 import 改由 `r3e-runtime` 再导出）；tests **+56** → 实测 **+8**（2025 合计）｜**已完成**：trait 与 Req/Rsp 落 `r3e-core/src/host/`（`mod.rs` 158 / `physics.rs` 335 / `audio.rs` 510 行），`PhysicsFacade` / `AudioFacade` 落 `r3e-physics|r3e-audio/src/host_adapter.rs`，`ScriptHost` 构造搬 `r3e-script/src/host_wiring.rs`；偏离与理由见 `M2_A03B_HOST_PLAN.md` §9 |
| A04 | `scene.rs` 拆域解债 | A03b | `r3e-core/src/scene.rs` 3935 | 拆为 `scene/` 子模块，最大文件 ≤ 1200 行；`size_debt.json` 删 `scene.rs` 项；1817 基线测试零删减（**规划稿 `M2_A04_SCENE_PLAN.md`；A04-D1 指出「删条目」须真降到 ≤800，待拍板**）｜**已完成**：A04-D1 取「拆到 ≤800 并删条目」，实测主文件 3935 → **601** 行、`scene/` 子树 **13** 个文件（8 实现 + 5 测试，全部 ≤800，最大 `tests_anim_b.rs` 577）、`size_debt` 债务 **23 → 22**、tests 2025 → **2025**、verify 11 步全绿；3 处偏离（`find_anim_clip` 需 `pub(super)`、4 helper 全提 `pub(super)`、末块需按括号深度判界）见 `M2_A04_SCENE_PLAN.md` §12.3 |
| A05 | `size_debt` 收紧 3 项 | A04 | `xtask/size_debt.json` | `r3e-physics/lib.rs` 1929→≤1924（A03 双后端不得抬高本行数）、`r3e-plugin/tools.rs` 1405→≤1125、`r3e-runtime/app.rs` 3040→≤3028。（**规划稿 `M2_A05_SIZE_PLAN.md`；口径已过时三处全改**：A04 后实测 **1542 / 1125 / 3032**，原三目标中前两项已被 A03/A03b 提前达成、第三项仅差 4 行 → A05 重定义为「横切测试块 + 契约类型段 + 两条债务清零」，目标 `physics ≤800 删条` / `tools ≤800 删条` / `app ≤3028 条留 base 收紧`、债务 **22 → 20**；**A05-D1 待拍板：档 A（只搬测试块，债务 22→21）vs 档 B（推荐，债务 22→20）**）｜**已完成**（A05-D1 = **档 B**）：`physics/lib.rs` **461**（删条）、`plugin/tools.rs` **715**（删条）、`runtime/app.rs` **2848**（条留，base 收紧）、债务 **20**、tests 2025 持平、金标 `385482eb033d2964` 不漂、verify 11 步全绿；另修 3 处门禁接缝（`doc_gate.json` 写点路径、`architecture_guard.rs` 测试文件整文件排除、`asset_scene.rs` 承接孤儿文档注释），见 `M2_A05_SIZE_PLAN.md` §12.3 |

### 3.2 B 阶段：角色控制器（项 1，5 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| B01 | 建 `r3e-character` crate + 控制器契约 + 命令注册（**D2=B**） | A03b | `crates/r3e-character/`、workspace `Cargo.toml`、`xtask/dep_rules.json`、`xtask/tests_baseline.json`、`crates/r3e-physics/src/port.rs`、`crates/r3e-core`（`scene/character.rs` + `cmd_spec/character.rs`）、`r3e-protocol`/`r3e-script`/`r3e-editor-host`（命令面与能力清单）、`r3e-cli/src/args.rs`（`TX_ONLY_METHODS`）、`xtask/doc_gate.rs`（规则 8） | 新 crate 入 workspace（成员 17→**18**）并**同卡**登记 `dep_rules`（`allow = ["r3e-core", "r3e-physics"]`，2026-11-20 修订：原「仅 `r3e-core`」，因 A03 端口落 physics 连带放宽）与 `tests_baseline`；控制器 trait 契约落 `r3e-physics/src/port.rs`（与 A03 同处）、实现落本 crate；**同卡加守卫**：本 crate 源码出现 `r3e_physics::` 后接 `port` 以外路径即 `doc-gate` 失败（补救「物理无关」从编译期保证降为约定守卫）；`character.*` 命令入 `cmd_spec`，`capabilities.json` 生成含新命令；参数（半径/高度/坡度上限/台阶高度/吸附距离）全部可配置；`r3e-script` allow 表**不新增**本 crate；`r3e-cli` 的 `TX_ONLY_METHODS` **同卡**补 `character.create` / `character.config` / `character.teleport`（否则 `rpc` 直调会绕过事务栈）；`doc_gate` 规则 8 取**档 A**（注释与源码都算违规，不调 `strip_comments`）；tests +12 |
| B02 | 胶囊碰撞 + 地面吸附 | B01 | 同上 | headless 平面行走不下沉、不掉离地面；吸附距离内贴地；**builtin 与 rapier 双后端各验一遍** |
| B03 | 台阶与斜坡行进 | B02 | 同上 | 台阶高度内可上，超限被挡；斜坡按坡度上限判定可通过/滑落；**双后端各验一遍**（两套后端对斜坡接触判定可能不同，任一套不过即本卡不过） |
| B04 | 判据测试与不变量 | B03 | `crates/r3e-character/tests`、`xtask/invariants` | **斜坡上行高度误差 <2cm 自动断言**（多坡度采样，双后端各断言一次）；新增 2 条 invariant 且三源一致 |
| B05 | 可玩性回归 1 | B04 | `r3e-cli`、回归脚本 | CLI 起一个带斜坡/台阶的场景，脚本驱动角色走完全程，截图或路点日志留证 |

> **B 阶段详细方案见 [`M2_B_PLAN.md`](M2_B_PLAN.md)**：逐卡文件落点、命令面六处硬数字、门禁联动、BD-1~BD-5 决策（**2026-11-20 全选推荐档**）。

### 3.3 C 阶段：地形（项 2，7 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| C01 | 建 `r3e-terrain` crate + 高度图与块划分（**D12=B**） | B05 | `crates/r3e-terrain/`、workspace `Cargo.toml`、`xtask/dep_rules.json`、`xtask/tests_baseline.json` | 新 crate 入 workspace（成员 18→**19**）并**同卡**登记 `dep_rules`（`allow` 仅 `r3e-core`，不得依赖 render/asset/physics）与 `tests_baseline`；高度图存取、块划分（默认 50 米，D10 可配置）；对外**只产出 core 层数据类型**（块索引 / 高度场 / 材质权重）；tests **+12 → +16**（2026-11-22 修订：本卡承担块划分 6 / 采样 5 / 与 `r3e-nav` 等价 1 / 法线 1 / LOD 枚举 3 共 16 条，增量分配见 `M2_C_PLAN.md` §13.1） |
| C02 | 多分辨率 LOD 采样 | C01 | 同上 | 三级 LOD 高度采样误差在阈值内；LOD 切换无空洞 |
| C03a | 分块网格生成 + 4 层材质权重（**CD-4 拆分**） | C02 | `crates/r3e-terrain/`（`mesh.rs`） | 块网格三角数受控（`cols*rows*6` 索引）；4 层权重和恒为 1（含和为 0 的退化分支）；法线单位化；网格顶点高度与 `sample_lod` 同点一致（不另算一遍）；输出为裸 `Vec`，**不引入** `r3e-render` 任何类型；tests **+14** |
| C03b | 渲染通道 + 混合着色（**CD-4 拆分**） | C03a | `r3e-render/src/terrain.rs` + `terrain.wgsl`、`r3e-runtime/src/terrain_scene.rs`（装配） | **必须建独立管线**（顶点 location 仅剩 15 一格，塞进 PBR 管线会超 16 上限）；先验可自动判定面（布局不相交 / stride 48 / 权重打包 / 索引 u32 / `naga` 解析 / CPU 等价混色），观感由 C07 人工截图兜；**边界约束**：`r3e-terrain` 不依赖 `r3e-render`，装配在 runtime，`app.rs` 增量 ≈ 2 行（在 `size_debt` 内）；tests **+12** |
| C04 | 地形碰撞 | C03b | `r3e-physics` heightfield | 角色在地形上行走不穿地；`A03` 的 trait 提供 heightfield 查询；**builtin 与 rapier 双后端各验一遍** |
| C05 | CLI 生成与确定性哈希 | C04 | `r3e-cli` | `terrain.gen --size 200x200 --seed 42` 产出一致哈希；同 seed 两次运行逐字节相同 |
| C06 | 判据测试与域登记 | C05 | `r3e-core/tests`、`xtask` | **200×200 米地形可由 CLI 生成且哈希可复现**自动断言；`domains` 增加 terrain |
| C07 | 可玩性回归 2 | C06 | 回归脚本 | 地形场景内行走/爬坡/从高处落下正常，无穿地、无浮空 |

### 3.4 D 阶段：NavMesh + A*（项 3，6 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| D01 | 导航网格烘焙（**D4=A** 编辑期预烘焙；**DD-1=A** 位图形态） | C07 | `r3e-nav` | 由地形与碰撞几何烘焙出**可行走区域（格级位图 `NavGrid`）**，不做轮廓提取与多边形化；斜坡/台阶按坡度与高度分类；**双后端**（builtin / rapier）各烘一次，`product_hash` 与逐格高度**位相等**（**DD-2=A**：一致由构造保证——唯一烘焙入口吃 `HeightField`，两后端只负责 `set_heightfield` 与取回，测试锁的是「切后端不改 field + 烘焙确定」），不一致则本卡红并 dump 首个差异格。**✅ 已完成**（2026-11-25 本地提交：tests 2338 → **2364**、`r3e-nav` 37 → **63**；落地口径、容差披露与两处判据订正见 `M2_D_PLAN.md` §4.1） |
| D02 | A\* 寻路 | D01 | 同上 | 给定起终点返回可通行路径；不可达返回明确失败码而非空路径 |
| D03 | 路径平滑与代理移动 | D02 | 同上 | 路径经 **string-pulling（视线剪枝 + 拐角内缩）** 平滑，**不做严格漏斗**（**DD-1=A** 的直接后果，已登记 §7 不做清单）；代理沿路径行走不切角穿墙。**✅ 已完成**（2026-11-25 本地提交：tests 2386 → **2402**、`r3e-nav` 85 → **101**，**+16**＝预算 16；落地口径、口径披露与两处实现坑见 `M2_D_PLAN.md` §6.1） |
| D04 | 命令与能力登记 | D03 | `cmd_spec`、`capabilities.json` | `nav.*` 命令 **7 条全部带 rpc**（**DD-4=A**，全局 rpc 目标 85 → 90）、产物载体为二进制 `.navmesh`（**DD-3=A**）；`unsupported` 不残留旧条目。**✅ 已完成**（2026-11-25 本地提交：tests 2402 → **2410**，`r3e-nav` 101 → 103 / `r3e-runtime` 70 → 73 / `r3e-editor-host` 146 → 149；`commands` **413** / `rpc` **83** / `script_only` 330 / `invariants` **44** / `domains` 18；`api.rs` 894 → **780** 抽子 trait `NavApi` 切分，未加白名单；`nav.path` 失败 `reason` 已透出。落地要点见 `M2_D_PLAN.md` §7 状态块） |
| D05 | 判据测试（**D5 默认 + 可配置**） | D04 | `r3e-nav/tests` | **路径长度 ≤ 直线 1.6 倍**自动断言（默认 20 组起终点 / seed 42）；组数、seed、阈值比例抽为可覆盖参数，覆盖后仍按同方向断言；非法配置（0 组 / 阈值 ≤0）必须被拒；不可达场景有反例测试。**✅ 已完成**（2026-11-25 本地提交：tests 2410 → **2420**，`r3e-nav` 103 → **113**，**+10**＝预算 10；判据落 `r3e-nav/src/scale.rs`，默认 20 组 / seed 42 / 1.6× 实测最大 **1.06**、覆盖 40 组 / seed 7 / 1.4× 同方向成立、`cases==0` 与 `limit<=0` 及非有限阈值双入口被拒、不可达计入 `skipped` 并与 `disconnect_point` 互证；`grid.rs`/`tests/path.rs`/`api.rs` 一行未改、`size_debt` 20 持平。落地要点见 `M2_D_PLAN.md` §8 状态块） |
| D06 | 可玩性回归 3 | D05 | 回归脚本 | 地形上放一个跟随目标，代理自行绕障抵达；验收形态为 **headless 集成测试 + CLI 一键复现**（**DD-6=A**），真机仅留证不判据。**✅ 已完成**（2026-11-26 本地提交：tests 2420 → **2426**，`r3e-nav` 113 → **119**，**+6**＝预算 6；**零 `src` 改动**，新文件 `r3e-nav/tests/nav_agent_follow.rs` 781 行；判据 1 逐段 5.42 / 2.73 / 8.08 / 8.72 s、误差 ≤0.975 m，判据 2 穿缺口且贴地 0.000 m，判据 3 双后端 `product_hex` 位相等，判据 4 产物 42870 B 往返终点漂移 0，判据 5 断连边界停断不抖动；`size_debt` 20 未动、金标未漂。落地要点见 `M2_D_PLAN.md` §9.1 状态块） |

### 3.5 E 阶段：Prefab（项 4，5 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| E01 | Prefab 数据模型 | D06、D6/D7 拍板 | `r3e-core/src/prefab/` | 模板 + 实例 + 覆盖 diff（只存差异字段）三件套；序列化格式冻结。**✅ 已完成**（2026-11-26 本地提交：tests 2426 → **2445**，`r3e-core` 646 → **665**，**+18**＝预算 18；新建 `prefab/{mod,template,instance,diff,table}.rs`（142 / 142 / 303 / 47 / 141 行）+ `prefab_schema.rs`（80）+ `bin/prefab_schema_dump.rs`（62）+ `tests/prefab.rs`（581，18 条判据全覆盖）+ `assets/prefab.schema.json` + `assets/prefab/prop/crate.json`；三态 `FieldOverride<T>` 落「值 / `null` / 键缺失」三形态，`ObjectOverride` 12 字段由宏单点生成；`diff`/`revert` 留 `unimplemented!` 归 E03；`size_debt` 20 未动、`dep_debt` 0、金标 `385482eb033d2964` 未漂移。落地口径见 `M2_E_PLAN.md` §4.5） |
| E02 | 实例化与 Scene 集成 | E01 | `scene/` 子模块 | 同 prefab 生成 100 个实例，共享模板数据，内存不随实例数线性膨胀 100 倍。**✅ 已完成**（2026-11-26 本地提交：tests 2445 → **2459**，`r3e-core` 665 → **679**，**+14**＝预算 14；`scene/prefab.rs`（318 行）+ `prefab/table.rs` 实例表，`Arc` 共享模板、名字唯一化与父级挂接、序列化往返；落地口径见 `M2_E_PLAN.md` §5.5） |
| E03 | 覆盖只存差异 | E02 | 同上 | 覆盖 1 个字段的实例序列化体积 < 模板 5%；diff 合并与回退可逆。**✅ 已完成**（2026-11-26 本地提交：tests 2459 → **2471**，`r3e-core` 679 → **689**（+10）、`r3e-doc` 169 → **171**（+2），**+12**＝预算 12；`prefab/diff.rs` 覆盖 diff 与逆向前像落地，`DefinePrefab` / `SetNodePrefabOverride` 的 undo 前像接入 doc 事务；落地口径见 `M2_E_PLAN.md` §6.5） |
| E04 | 命令、能力与不变量 | E03 | `cmd_spec`、`xtask/invariants` | `prefab.*` 命令 + 1 条 invariant（覆盖字段不得写回模板）。**✅ 已完成**（2026-11-26 本地提交：tests 2471 → **2483**，core +4 / protocol +3 / editor-host +2 / doc +2，**+12**（预算 10）；`commands` 413 → **419**、`rpc` 83 → **85**、`script_only` 330 → **334**、`invariants` 44 → **45**（`prefab.override_leak`）、`domains` 18 持平、`capabilities.json` 重生成且 `--check` 绿；三处隐性白名单（`ISSUE_CODES` layer / `Category::Prefab` / `EXPECTED_COMMANDS`）全部兑现；落地口径见 `M2_E_PLAN.md` §7.6） |
| E05 | 判据测试与文档 | E04 | `r3e-core/tests`、`docs/ARCHITECTURE.md` | **100 实例覆盖只存差异**自动断言；ARCHITECTURE 补 Prefab 章节。**✅ 已完成**（2026-11-26 本地提交：tests 2483 → **2489**，core +3 / doc +3，**+6**（预算 4）；`tests/prefab_instances.rs` 3 条 + `tests/state_hash_prefab.rs` 2 条 + `tests/prefab_issues.rs` 补 1 条；`state_hash.rs` 补实例段（763 行，`size_debt` 未新增）；ARCHITECTURE **§17 Prefab 实例化层**、AI_ROADMAP §0.2、本文件 §3.5、`M2_E_PLAN` §7.6/§8.4/§15、`docs/m2/README.md` 全部回写；落地口径见 `M2_E_PLAN.md` §8.4） |

### 3.6 F 阶段：IK + 根运动 + 动画事件（项 5，6 卡）

> **2026-12-22 复核**：F01–F10 与 F16 已完成（逐卡提交、tests 与里程碑状态见文首「当前进度」）；F11–F15 / F17–F20 未做。下表保留立卡时的判据原文。

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| F01 | 动画事件轨道数据 | E05、D8 拍板 | 动画数据模块 | 事件以帧号存（整数），随片段采样 |
| F02 | 固定帧触发与确定性 | F01 | `r3e-runtime` 动画驱动 | 同一片段在固定帧触发事件，重放两次事件序列一致 |
| F03 | 根运动提取与应用 | F02 | 动画模块 | 根位移从片段提取后驱动实体，不产生滑步（位移与速度积分一致） |
| F04 | 两骨骼 IK（脚部贴地） | F03、D9 拍板 | 动画模块 | 地形起伏下双脚 IK 贴合高度误差 <2cm；与根运动叠加顺序为「先根运动后 IK」 |
| F05 | 判据测试与能力登记 | F04 | `r3e-*/tests` | **事件在固定帧触发且可断言**自动断言；1 条 invariant |
| F06 | 可玩性回归 4 | F05 | 回归脚本 | 角色在地形上行走：脚不悬空、事件驱动的脚步声在正确帧出现 |

### 3.7 G 阶段：分块流式加载（项 6，5 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| G01 | 分块数据结构与边界（**D10 默认 + 可配置**） | F06 | `r3e-core/src/streaming/` | 200×200 米按默认 50 米切 16 块；块边界对象不重复、不丢失；块尺寸 / 驻留半径 / 预取圈数抽为可配置结构（默认 50 米 / 3×3 / 1 圈），非法配置（尺寸不整除、驻留 <1）必须被拒 |
| G02 | `app.rs` 拆域 | G01 | `r3e-runtime/src/app.rs` 3028 | 拆为 `app/` 子模块，最大文件 ≤ 1200 行；`size_debt.json` 删该项 |
| G03 | 异步加载 / 提交 / 卸载 | G02 | `app/` 子模块 | 默认驻留 3×3 策略下，进出块无重复加载；卸载释放资源且不留悬空句柄；驻留半径覆盖为非默认值时行为仍自洽 |
| G04 | 帧尖峰判据 | G03 | `r3e-runtime` 打点 | **分块切换单帧开销 <2ms**（headless 打点，≥50 次切换采样，取 p99） |
| G05 | 命令、能力、测试与回归 5 | G04 | `cmd_spec`、`r3e-*/tests` | 流式相关命令入清单；判据自动断言；回归：跨块行走无卡顿、无丢块 |

### 3.8 H 阶段：`r3e-game` 垂直切片（项 7，5 卡）

| ID | 任务 | 依赖 | 主文件 | 完成判据 |
|---|---|---|---|---|
| H01 | crate 骨架与主循环 | G05、D11 拍板 | `crates/r3e-game/` | 新 crate 入 workspace，帧循环打点可读；`domains` 增加 game |
| H02 | 玩家控制与摄像机 | H01 | 同上 | 接入 B 阶段控制器，第三人称摄像机无穿墙 |
| H03 | NPC 与导航追击 | H02 | 同上 | 接入 D 阶段寻路，NPC 能追击玩家并绕过地形障碍 |
| H04 | 任务/交互最小闭环 | H03 | 同上 | 可交互物件 + 一条任务链（接取→完成→奖励提示），状态机可断言 |
| H05 | 集成 200×200 场景与 M2 收口 | H04 | `r3e-game`、`docs/`、`docs/已完成/M2_PERF_PLAN.md` | **退出条件全项验收**：可走、可交互、有 NPC、有任务、目标硬件 60fps；帧性能按 `M2_PERF_PLAN.md` 口径采样（60 秒、p99 ≤16.6ms、profile 留证），并**同卡把跨硬件矩阵的「本机」一列填实**；CLI 一条命令生成并验证整场景；M2 收口文档写入；tests 预算含采样脚本复用 +8 |

---

## 4. 门禁累加预算

预算为**阶段下限**，只增不减；每卡落地后 `check-tests` 只准上升。

| 阶段 | tests | commands | rpc | invariants | domains |
|---|---|---|---|---|---|
| 基线 | 1817 | 392 | 62 | 38 | 17 |
| A（A03 / A03b / A04 / A05） | **+256** | 0 | 0 | 0 | 0 |
| B | **+82** | +6 | **+6** | +2 | 0 |
| C | **+108** | +8 | **+8** | +2 | +1（terrain） |
| D | **+82** | +7 | **+7**（DD-4=A） | +2 | 0 |
| E | +58 | +6 | +2 | +1 | 0 |
| F | +62 | +6 | +2 | +1 | 0 |
| G | **+58** | +5 | +2 | +1 | 0 |
| H | **+44** | +3 | +1 | +1 | +1（game） |
| **目标** | **2567** | **433** | **90** | **48** | **19** |

C 阶段 +108 的构成（供核对，见 `M2_C_PLAN.md` §13.1）：C01 **+16**（块划分 6 / 采样 5 / 与 `r3e-nav` 逐位等价 1 / 法线 1 / LOD 枚举 3）、C02 **+14**、C03a **+14**、C03b **+12**、C04 **+20**（10 断言 × builtin/rapier 双后端）、C05 **+10**、C06 **+12**、C07 **+10**=+108（C03b 实测 +13 而非 +12：装配侧多 1 条「LOD 变化才重建」，故阶段实际合计 **+109**）。

D 阶段 +82 的构成（供核对，见 `M2_D_PLAN.md` §11.1）：D01 **+26**（分类 6 / 摘要与哈希 6 / 双后端 4 / 地形真值 6 / 块边界 4）——**实测落点为 26 条但分组不同**：真值链 5 / 双后端 4 / 确定性与两级摘要 6 / 序列化 6 / 分类与可走位图同源 5，原计划的「块边界 4」未落地（见 `M2_D_PLAN.md` §4.1 四.1，建议 D02 补），加 D02 **+16**、D03 **+16**、D04 **+8**（命令与清单 3 / 导出导入往返 3 / 两条不变量反例 2）、D05 **+10**、D06 **+6**（航点抵达 2 / 全程约束 2 / 双后端 + CLI 复现合并 1 / 不可达停断 1）；`tests` 落点 **2338 + 82 = 2420 → 实测 2426**（D01 收口补 6 条接缝夹具把分母抬到 +88；`M2_PLAN` 计划口径 2330 + 82 = 2412，差 8 来自 C 阶段实超，按「预算为下限」2412 是下限不是目标值）。

A 阶段 +256 的构成（供核对，不能只写总数）：A03 双后端 **+200**（原 +130，D1=B 增 +70）、A03b 端口化偿还 **+56**（D13=B）、A04/A05 各 0（零行为变化 / 纯台账收紧）。
> **实测（2026-11-20）**：A03 落 +200（1817 → 2017）与预算一致；A03b 落 **+8**（2017 → 2025）而非 +56 —— 端口化按「零行为变化」处理，69 个既有绑定测试原样保留（它们现在跑过 Facade，等于顺带覆盖适配器），新增的 8 条只测契约本身。差额不是漏做测试，而是「不重写已有断言」这一判据的必然结果，见 `M2_A03B_HOST_PLAN.md` §9.1 第 5 条。

守恒规则：

1. `tests_baseline.json` 每卡必须同步更新，且数值只升；`cargo xtask check-tests` 是唯一判据（不看 `cargo test` 块求和，差 1 的来源见 BASELINE §6）。
2. 新增命令必须同卡进 `cmd_spec` 并重生成 `capabilities.json`（生成物，禁止手改）。
3. 新增 invariant 必须三源一致：登记表 / 反例测试 / 能力清单各 1。
4. `script_only` 不得增加——任何新命令必须有 rpc 或命令表入口。

   > **2026-11-26 修订（`R1` 口径，M2-E04 同批回写）**：本阶段（E04）按 `P5=B` 落地 6 条 `prefab.*` 命令、只给 2 条 rpc（`prefab.spawn` / `prefab.info`），机械口径必然 `script_only 330 → 334`（+4）。三条处置中选定第三条：① 不削减命令（`commands +6` 是下限）；② 不给 4 条命令挂伪 rpc 抹平（会污染 `RPC_METHODS`、让 `rpc +2` 失真）；③ **本规则口径改为**——「`script_only` 不得出现**既无脚本注册点、又无 rpc** 的死条目」。E04 的 6 条命令全部有 `register_fn` 脚本注册点（`crates/r3e-script/src/api/prefab.rs`），符合新口径。后续阶段若要新增纯脚本命令，同样按此口径判定，并在本规则下追加同格式说明；B/C 阶段的「`rpc` 预算上调以避免 `script_only` 增加」做法仍为**首选**，`R1` 只在「命令数下限已定、rpc 预算不可再涨」时适用。
5. 每卡 `dep-check --strict` 违规必须为 0；债务条数 **A03b 之前保持 2，A03b 之后必须为 0 且 `limit` 降为 0**（D13=B）。
6. 新增 crate 三件套（`workspace` 成员 / `dep_rules.json` / `tests_baseline.json`）必须**同卡**完成，缺一项 verify 必红（doc_gate 规则 5）。

---

## 5. 单卡执行规程

1. 开工：`git status --short` 必须为空。非空先收尾或 stash，不在脏树上开卡。
2. 范围：一卡只改本卡「主文件」列出的文件族；需要跨界时先改计划文件登记，再动手。
3. 判据先行：先写判据测试（红），再实现（绿），最后过门禁。判据卡（B04/C06/D05/E05/F05/G04）不得省。
4. 门禁：`cargo xtask verify` **全 11 步**，退出码 0 才算过卡。
5. 提交：一卡一提交，信息格式 `feat(m2-XX): <一句话>`；`fmt`/`clippy` 修正在同提交内。
6. 回滚点：每卡提交即可回滚单元；A04、G02 两张重构卡必须保证 `git revert` 后门禁仍绿（拆域不夹带行为变更）。
7. 文档同卡：`AI_ROADMAP §0.2` 现状数字、`ARCHITECTURE.md` 对应章节、本计划「当前进度」随卡更新，不留到收尾补。
8. 失败处置：门禁红 → 就地修；修不动 → `git checkout -- .` 回滚并记录原因到本卡备注，禁止带红进入下一卡。

---

## 6. 文件占用矩阵

| 文件 / 文件族 | 独占阶段 | 约束 |
|---|---|---|
| `r3e-core/src/scene.rs` → `scene/` | A04 | 拆域后不再由其他卡整体重写，只按子模块追加 |
| `r3e-physics/src/*` | A03 | 只加 trait 与 builtin 实现，不改既有检测语义 |
| `crates/r3e-character/*` | B | 新建 crate（D2=B）；`allow` 仅 `r3e-core`；控制器 trait 契约在 core、实现在本 crate；不得依赖 `r3e-physics` |
| `crates/r3e-terrain/*` | C | 新建 crate（D12=B）；`allow` 仅 `r3e-core`；只产出 core 类型，不得依赖 render/asset/physics |
| `r3e-nav/src/*` | D | D 阶段专属；命令面实现落 `r3e-runtime/src/nav_ops.rs`（D 阶段例外，理由同 C06 的 `terrain_ops`——`editor-host` 的 `dep_rules` allow 表不含 `r3e-nav`） |
| `r3e-core/src/prefab/` | E | E 阶段专属 |
| 动画模块（片段/事件/IK） | F | F 阶段专属 |
| `r3e-core/src/streaming/`、`r3e-runtime/src/app.rs` → `app/` | G | app.rs 拆域在 G02 一次完成 |
| `crates/r3e-game/*` | H | 新 crate，H 阶段专属 |
| `xtask/tests_baseline.json`、`xtask/size_debt.json`、`xtask/dep_rules.json`、`xtask/dep_debt.json`、`docs/capabilities.json` | 全阶段 | 每卡随判据更新；`capabilities.json` 为生成物禁止手改；`dep_debt.json` 只许 A03b 删条（limit 2→0），其余卡不得动 |
| `docs/AI_ROADMAP.md §0.2` | 全阶段 | 只改现状数字，不动历史 Sprint 记录 |

---

## 7. 风险与不做清单

| # | 风险 | 触发条件 | 处置 |
|---|---|---|---|
| R1 | `dep_debt` 顶格，新跨层边即红 | 任何卡想给 `r3e-script` 加新依赖 | 走 core 契约 + 命令注册；确需新边则先开偿还卡（D13） |
| R2 | `app.rs` 行数上涨 | G 阶段前任何卡在 `app.rs` 新增 >100 行 | 立即把 G02 提前到当前卡之后执行 |
| R3 | `scene.rs` 拆域是最大不确定点（3935 行 / 625 测试） | A04 门禁红或测试丢失 | 拆域零行为变更，分批搬移 + 每批跑 verify；必要时回滚重来 |
| R4 | 串行被打破导致后期返工 | 有人并行开两项 | 前卡 verify 未绿不得开下一卡，计划层面不排并行 |
| R5 | 回放金标漂移被误判为失败 | 判据含确定性 | 金标允许随卡推进，但必须两次运行同哈希；不追旧值 |
| R6 | 回归卡被跳过 | 赶进度 | 六张回归卡（B05/C07/D06/F06/G05/H05）不可省，不做则 M2 不算完成 |
| **R7** | **双后端工作量翻倍被低估**（D1=B） | A03 超出 3 天、或 B02/B03/C04/D01 任一卡双后端结论不一致 | 双后端不一致**不糊**：先判定是 builtin 语义缺陷还是 rapier 参数不当，结论写入卡备注；A03 若显著超期，**不得**改用「先缓存 builtin 结果」之类的折中，宁可拉长 A 阶段。**D 阶段口径（DD-2=A）**：D01 的一致性由构造保证（唯一入口吃 `HeightField`），`R7` 在导航层不以「两套采样实现」形态出现；一旦 `D01` 报哈希位差，按 D-R2 处理——dump 首个差异格，八成是后端污染了 field，**不得**改判据放宽 |
| **R8** | **新 crate 边界漂移**（D2=B / D12=B） | `r3e-character` 想依赖 `r3e-physics`、`r3e-terrain` 想依赖 `r3e-render`、或 `r3e-script` allow 表被加上新 crate | 一律红线：改走 core 契约/端口注入，或把共享数据结构下沉 core；确需新边必须先改 `dep_rules.json` 并在本计划登记理由，不得在实现里偷渡 |
| **R9** | **A03b 端口化引入行为变更**（D13=B） | 1817 基线测试掉数、回放金标漂移 | 端口化按「零行为变化」重构处理：分批搬移 + 每批 verify；金标漂移必须定位到具体行为差异，不得直接改金标 |
| **R10** | 编译时间上涨影响开发节奏 | `rapier` 默认化后 `cargo test` 明显变慢 | 允许开发期用 `--no-default-features` 跑快速循环，但**提交前与 CI 必须跑默认（rapier）配置全绿** |

**M2 不做**（明确排除，避免范围蔓延）：`r3e-audio` 接 rodio、网络同步、TAA/运动模糊、编辑器 UI、`r3e-flow` 与内容管线（M3）、dedicated server / 多人联机、地形无缝 LOD 裂缝消除（只保证切换无空洞）、**真多边形 NavMesh 与严格漏斗**（`DD-1=A` 已拍板：导航形态固定为格级位图 + string-pulling，多边形化不在 M2 内）。

> 已从「不做」中移出的三项（A02 拍板后改为要做）：`rapier` 转默认 feature → **D1=B 在 A03 做**；`r3e-terrain` 独立 crate → **D12=B 在 C01 建**；`dep_debt` 偿还 → **D13=B 在 A03b 做**。

---

## 8. 下一步

1. ~~老板拍板 `M2_DECISIONS.md` D1–D13~~ ✅ 已完成（2026-11-20，13 项全定，4 项非建议项）。
2. ~~A02 落盘拍板结论 → 提交~~ ✅ 已完成（决策落盘 + 计划与预算重算 + `M2_PERF_PLAN.md` 落盘）。
3. ~~A 阶段 6 卡 / B 阶段 5 卡 / C 阶段 8 卡~~ ✅ 已完成（C07 收口 `eacf45c`，之后 H-01B 五提交至 `4ea213d`；C 末实测 tests **2338** / commands **406** / rpc **76** / `script_only` **330** / invariants **42** / domains **18**）。
4. ~~老板拍板 `DD-1`~`DD-6`~~ ✅ 已完成（2026-11-24，**六项全选 A 档**），结论落 `M2_DECISIONS.md` D17–D19；计划与预算已按拍板重算——D 行 `rpc` `+2` → **`+7`**、全局目标 `85` → **`90`**、D 阶段 `tests +82` 构成已补入 §4。
5. ~~D01 导航网格烘焙~~ ✅ 已完成（2026-11-25，本地提交未 push）。`bake_with_field` 成为唯一烘焙入口并改吃 `HeightField`、同卡删掉 nav 私有 `patch_height`（`CD-3` 的到期约定已兑付）；tests 2338 → **2370**（`r3e-nav` 37 → **69**，**+32**＝预算 26 + 收口补 6）、其余门禁持平、verify 11 步全绿。落地口径五条、三处固定 eps 披露、三处口径订正（`Ramp` → `Slope`；陡坡与超高台阶不再记 `Blocked`；`.navmesh` 实际为 `R3NV`(4 B) + 定长二进制头，与 `D18` 的「8 B magic + 头 JSON」字面不一致——**已拍 A 档订正 `D18` 文面、代码布局即准，该硬前置销项**）。**12 块拼接接缝夹具已落地**（`tests/seams.rs` 6 条，接缝边数 136 / 内侧边 69 可核对，含变异验证）；仅余「`.navmesh` 文件层读写留给 D04」1 条顺延，详见 `M2_D_PLAN.md` §4.1。
6. ~~D02 A\* 寻路~~ ✅ 已完成（2026-11-25，本地提交未 push）。**算法本体一行未重写**（8 邻 + 对角不切角 + octile 启发式 + `(f, 格索引)` 双键全保留），只补三件事：①**分类代价挂在边**（`Slope` 按该边自身高差角 `1 + (deg/45°)×0.5`、`Step` 固定 `+0.15` m、其余走几何长度；系数恒 ≥1，故 octile 仍是可采纳下界，最优性不变）；②**失败码三子类**（`NonFinite` / `OutOfBounds` / `OffMesh`，判定顺序先 finite 后范围，`as_str` 与 `describe` 两条字符串面已冻结并有测试钉死，`InvalidEndpoint` 只追加 `reason` 字段，枚举与既有文面未改 → `nav.path` 兼容性不破）；③**确定性可断言**（100 次重跑逐点 + `PathStats` 逐位相同）。tests 2370 → **2386**（`r3e-nav` 69 → **85**，**+16**＝预算 16，零删减），verify 11 步全绿，其余门禁持平、回放金标未漂。判据 5 实测：200×200 m 蛇形长廊展开 **142629**（上限 40 万，35.7%）、`cost` 1570.66 m。**`grid.rs` 一行未改**（仍 688 行，`size_debt` 20 未动）。三处实现坑（`Step` 在 0.5 m 格下为空集 / 矮盒子造不出 `Step`、须走高度场 / `Unreachable` 的 `expanded` 必须为 0 且由连通块预检保证）、一处算术订正（§3.5 的「0.25× 上限」应为 0.4×）、三项遗留（`reason` 透出交 D04 / `BudgetExceeded` 分支本卡不可触发、未加测试 / `tests/path.rs` 超原预算 380 的说明）见 `M2_D_PLAN.md` §5.1。
7. ~~D03 路径平滑与代理移动~~ ✅ 已完成（2026-11-25，本地提交未 push）。**string-pulling + 拐角内缩，不做严格漏斗**（`DD-1=A`）：剪枝复用 D02 的 `segment_ok`（只从私有提为 `pub(crate)`，逻辑未改），内缩沿 `-(a+b).normalize()` 指向弯曲内侧，三道防线（段可走 / 内缩点可走且离障 ≥ `agent_radius` / 总长不超剪枝前）让「宁长不穿」落在代码里而非测试里。`NavAgent` 故意不做局部避障——只沿折线推进 + 投影纠偏 + 落脚不可走即停，这样判据 4 的「离障距离」才能真正证伪路径。tests 2386 → **2402**（`r3e-nav` 85 → 101，**+16**＝预算 16）；`grid.rs` 与 `tests/path.rs` 一行未改，`size_debt` 20 持平。口径披露三处、实现坑两处（内缩方向取反、到点 `seg` 必须越过最后一段否则永不抵达）见 `M2_D_PLAN.md` §6.1。
8. ~~D04 命令与能力登记~~ ✅ 已完成（2026-11-25，本地提交未 push）。`nav.*` **7 条全部带 rpc**（`DD-4=A`）＋ `nav.bake` / `nav.path` 出参扩展，10 条全在 `RPC_METHODS`，`TX_ONLY_METHODS` 无 `nav.*` 残留；**`api.rs` 顶穿后当场切分**——新增 `r3e-protocol/src/api/nav.rs` 子 trait `NavApi`（十条默认实现），`api.rs` 894 → **780** 行、`EngineApi: NavApi`，**`size_debt` 一项未加**；宿主 `api/mod.rs` 把十条 `nav_*` 挪进 `impl NavApi`，`cmd_spec_contract` 改为扫双块合并（方法数 76 → **83**，`rpc == rpc_only + 36`）。**`nav.path` 失败 `reason` 已透出**（`outcome` + `reason`，`found:false` 时 `points` 为空）——D02 遗留 1 销项。`export` 路径必须显式、父目录不存在判参数错、失败不留半个文件；`import` 只读不烘。tests 2402 → **2410**（`r3e-nav` 101 → 103、`r3e-runtime` 70 → 73、`r3e-editor-host` 146 → 149，**+8**＝预算 8），`commands` **413** / `rpc` **83** / `script_only` 330 / `invariants` **44** 三源一致，verify 11 步全绿、回放金标未漂。落地要点六条见 `M2_D_PLAN.md` §7 状态块。
9. ~~D05 判据测试（1.6× 默认 + 可配置）~~ ✅ 已完成（2026-11-25，本地提交未 push）。**判据进代码、测试只判方向**：新模块 `crates/r3e-nav/src/scale.rs`（367 行）给出 `PathScale { cases, seed, limit }`（`Default` 即 20 / 42 / 1.6）、`PathScale::new` 与 `measure()` **两条入口都先 `validate()`**，输出 `ScaleReport`（逐组采样 + `skipped` + `points_digest`），断言面收成 `complete()` / `exceeded()` / `within()` / `max_ratio()` / `summary()` 五个纯函数，测试不写死任何比值。默认实测 **20 组凑满、无一超 1.6、最大 1.06**（第 14 组，跳过 4 次、点集 `75869df818df89cb`）；抽样按 SplitMix64 + 起终点至少隔 16 格（间距下限是判据的一部分：太近的点绕个 2×2 障碍就能顶到 2 以上），尝试上限 `cases × 64` 且凑不满即 `complete() == false`。**参数覆盖同方向成立**：40 组 / seed 7 / 1.4× 仍无超限且点集哈希改变；组数覆盖是**截断不是重抽**（前 N 组起终点逐位相同）、阈值**只比较不测量**（收紧到 0.5 后每组 `length` / `ratio` 逐位不变、只有 `within()` 翻面）。**非法配置双入口被拒**：`cases == 0` / `limit <= 0` / `limit` 非有限（`NaN` 与 `±inf`，单列一条因为 `NaN` 比较恒 `false` 会让判据静默恒绿），`ScaleError` 类型与文案冻结。**不可达既不计 0 也不计 `inf`**（两种都会被读成「路很好 / 很烂」的假结论），一律计入 `skipped` 后重抽并与 `disconnect_point` 非 `None` 互证；强绕行夹具（平地 + 带缺口墙）单列宽松阈值断言「长度 > 直线且逐段可走」。tests 2410 → **2420**（`r3e-nav` 103 → **113**，**+10**＝预算 10，零删减），`grid.rs`(742) / `tests/path.rs`(688) / `api.rs`(780) 一行未改、`size_debt` 20 持平、`dep_debt` 0、verify 11 步全绿、金标 `385482eb033d2964` 未漂。落地要点七条 + 遗留一条（判据尚未挂命令面，「一条命令跑 N 组并汇总」留 D06 按需加，若加需同卡重算 `rpc`）见 `M2_D_PLAN.md` §8 状态块。
10. ~~D06 可玩性回归 3（headless 跟随 + CLI 一键复现）~~ ✅ 已完成（2026-11-26，本地提交未 push）。**零 `src` 改动**——回归卡不新增库代码，`NavAgent` / `smooth_path` / `path` / `disconnect_point` / `bake_with_backend` / `product` / `from_product` 已构成完整回路，缺的只是把它们按 60 Hz 串成一段可复现的跟随这段测试侧编排（新文件 `crates/r3e-nav/tests/nav_agent_follow.rs` 781 行，`grid.rs`(742) / `tests/path.rs`(688) / `api.rs`(780) / `args.rs`(784) 一行未改）。判据 1 逐段 **5.42 / 2.73 / 8.08 / 8.72 s**、误差 **0.125 / 0.075 / 0.077 / 0.975 m**（全程 26.73 s / 1605 帧，代理走 39.96 m、目标走 40.10 m，航线 41.0 m），换道后续行且不回头；判据 2 全程 `walkable` 违例 0、离障最小 **2.000 m**（要求 ≥0.399）、**穿墙帧 `z ∈ (6,10)`**（反证「穿的是缺口」）、山脊贴地 **0.000 m**；判据 3 `builtin` / `rapier` 与本地烘焙基准的 `product_hex` 逐格位相等、`input_digest` / `cfg_digest` 全等、终点差 **0**（以逐格位相等替代 `state_hash`，属收紧；`state_hash` 的跨后端对账 C07 已做）；判据 4 产物 **42870 B** 经文件往返后终点漂移 **0**、`path` 逐点相等（`r3e-cli` 是纯 RPC 客户端、无常驻宿主，端到端 CLI 留作遗留卡）；判据 5 断连边界 `(24.75, 0, 22.25)`（离目标 2.761 m）、584 帧抵达、停断后 120 帧累计位移 ≤1 m 且最长连续静止 ≥60 帧。tests 2410 → **2420** 之后 → **2426**（`r3e-nav` 113 → **119**，**+6**＝预算 6、零删减），`size_debt` 20 一项未加、`dep_debt` 0、命令面零增量、金标 `385482eb033d2964` 未漂、verify 11 步全绿。落地要点七条（含一处假红订正：不可用终点位置去断言过程量）见 `M2_D_PLAN.md` §9.1。
11. **D 阶段收口完成**（tests 2338 → **2426**，`+88`；命令面 commands 413 / rpc 83 / script_only 330 / domains 18 / invariants 44；`size_debt` 20 / `dep_debt` 0 / crate 18 未动；金标 `385482eb033d2964` 未漂）。**下一张卡：E01 Prefab 数据模型**（依赖 D06 与 D6/D7 拍板）：模板 + 实例 + 覆盖 diff 三件套，序列化格式冻结；开工前必读 `M2_PLAN.md` §4（E 阶段预算与卡表）、§6（`r3e-core/src/prefab/` 落点）、`M2_D_PLAN.md` §11.2 末门禁存档与 §9.1（跟随类断言的停机条件教训）。E01 起算基线为 `r3e-core = 646` / 合计 `2426`。
11. D 阶段收口后进 `E01`；按 `M2_D_PLAN.md` §12 顺序，每卡一提交。
12. ~~E01 Prefab 数据模型 / E02 实例化与 Scene 集成 / E03 覆盖只存差异~~ ✅ 已完成（2026-11-26，三个本地提交未 push）。tests 2426 → **2445**（E01，`r3e-core` +19，落地口径见 `M2_E_PLAN.md` §4.5）→ **2459**（E02，`r3e-core` +14，§5.5）→ **2471**（E03，core +10 / doc +2，§6.5）。三卡判据全部落测，`size_debt` 20 未动、`dep_debt` 0、命令面零增量、金标 `385482eb033d2964` 未漂。
13. ~~E04 命令、能力与不变量~~ ✅ 已完成（2026-11-26，本地提交未 push）。6 条 `prefab.*` 命令全归 `Domain::Scene` + 2 条 rpc（`prefab.spawn` / `prefab.info`，`prefab.define` 走本地命令路径）+ 1 条 invariant `prefab.override_leak`。tests 2471 → **2483**（`+12`，预算 10；core `prefab_cmd_spec.rs` 4 / protocol `prefab_rpc.rs` 3 / editor-host `prefab_api.rs` 2 / doc `prefab_issues.rs` 3）；命令面 commands **419** / rpc **85** / script_only **334** / domains **18** / invariants **45**（三源 45 = 45 = 45）；`capabilities.json` 重生成后 `--check` 绿；`size_debt` 20 / `dep_debt` 0 / 金标未漂、verify 11 步全绿。**`script_only +4` 按本文件 §4 规则 4 的 `R1` 口径处置**（同提交已加脚注）；三处隐性白名单（`ISSUE_CODES` layer 白名单 / `Category::Prefab` / `EXPECTED_COMMANDS`）全部兑现。落地口径见 `M2_E_PLAN.md` §7.6。
14. ~~E05 判据测试与文档收口~~ ✅ 已完成（2026-11-26，本地提交未 push）。tests 2483 → **2489**（`+6`，预算 4；core `prefab_instances.rs` 3 / doc `state_hash_prefab.rs` 2 + `prefab_issues.rs` 补 1）；`r3e-doc/src/state_hash.rs` 补实例段（763 行，< 800，未新增 `size_debt`）——100 实例 × 1 覆盖字段的体积口径按「差异载荷 5% + 整段实例 20% 双阈值」落地（原判据把 `name`/`template` 身份字段算进载荷必然假红，校正理由见 §8.4）；`ARCHITECTURE.md` 新增 **§17 Prefab 实例化层**、`AI_ROADMAP.md §0.2` 门禁表、本文件 §3.5 / §4 / §8、`docs/m2/README.md` 索引同步回写。落地口径见 `M2_E_PLAN.md` §8.4。
15. **E 阶段收口完成**（2026-11-26，tests 2426 → **2489**，`+63`；命令面 commands **419** / rpc **85** / script_only **334** / domains **18** / invariants **45**；`size_debt` 20 / `dep_debt` 0 / crate 18 未动；verify 11 步全绿、金标 `385482eb033d2964` 未漂；M2 累计 13 个提交仍全在本地未 push）。**下一张卡：F01 动画事件轨道数据**（依赖 E05 与 D8 拍板）：事件以帧号存（整数）、随片段采样，判据面见 §3.6 F01 行；F01 起算基线为 `r3e-core = 696` / 合计 **2489**、commands **419** / rpc **85** / invariants **45**。开工前必读 `M2_E_PLAN.md` §7.6 / §8.4（E04/E05 落地口径）+ 本文件 §4 规则 4（含 `R1` 脚注）+ §5 单卡规程。
