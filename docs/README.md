# docs/ 目录规范与索引

> 本文件是 `docs/` 的唯一入口。新增、移动、删除任何文档前先读这里，改完同步更新这里的索引与 §二 规则。

---

## 一、当前布局

```
docs/
├─ README.md                     # 本文件：目录规范 + 索引
├─ ARCHITECTURE.md               # 活文档：架构总览、crate 边界、数据流、门禁
├─ ASSETS.md                     # 活文档：FBX/glTF 资产加载
├─ PHYSICS.md                    # 活文档：物理子系统
├─ PARTICLE_RENDER_CONTRACT.md   # 活文档：粒子渲染契约（引擎↔粒子库）
├─ SOFT_PARTICLE_ACCEPTANCE.md   # 验收报告：软粒子深度淡出像素级验收（Task #14）
├─ UV_ANIMATION_ACCEPTANCE.md    # 验收报告：UV 动画（sub-UV/滚动）双层验收（Task #16）
├─ DISSOLVE_ACCEPTANCE.md        # 验收报告：溶解双层验收（Task #17）
├─ EDITOR_ENGINE_PARITY.md       # 对照记录：编辑器（ash）vs 引擎（wgpu）渲染差异与扭曲接入状态（Task #18）
├─ STAGE2_FINAL_ACCEPTANCE.md    # 验收报告：阶段 2 总验收（实机 HDR/Bloom/软粒子/透明交错/缺资源）（Task #19）
├─ FX21_DESIGN_SPEC.md           # 设计规格：FX-21A/B 参考评审结论、层设计、外部参数与实施顺序（阶段 3 T1）
├─ FX22_TRAIL_DECISIONS.md      # 行为契约：FX-22 拖尾实施前决策（死亡淡出/预算/隔离/GPU 边界）（T5）
├─ FX22_MANUAL_VERIFICATION.md  # 人眼验证指南：FX-22 拖尾三 emitter 同场样例的操作与判定（T5）
├─ AI_ROADMAP.md                 # 活文档：路线图、状态表、看板
├─ AI_WORKFLOW.md                # 活文档：M0 之后的标准工作流
├─ CI_GPU_RUNNER.md              # 活文档：自建 GPU runner 配置
├─ plugin-packaging.md           # 活文档：插件打包与拒装规则
├─ capabilities.json             # 机读产物：`cargo xtask gen-capabilities` 生成，路径锁定
├─ m0/                           # M0 阶段私有文档（S0–S5）
├─ m1/                           # M1 阶段私有文档
│   └─ norms/                    # M1-S5 三范式（norm1–3）+ 夹具
└─ m2/                           # M2 阶段文档：索引 / 计划 / 决策 / 基线 / 性能计划 / A03 实施规划（入口 m2/README.md）
```

| 路径 | 归属 | 说明 |
|---|---|---|
| `docs/ARCHITECTURE.md` | 活文档 | 架构总览；§3.3 定义五道门，读架构先看这里 |
| `docs/ASSETS.md` | 活文档 | 资产加载与已知限制 |
| `docs/PHYSICS.md` | 活文档 | 物理三层开关、场景字段、脚本 API |
| `docs/PARTICLE_RENDER_CONTRACT.md` | 活文档 | 粒子渲染契约：HDR 管线/深度/混合/材质字段分工与已知缺口（阶段 2 依据） |
| `docs/SOFT_PARTICLE_ACCEPTANCE.md` | 验收报告 | 软粒子深度淡出像素级验收：方法、结果、测试用例与边界（Task #14） |
| `docs/UV_ANIMATION_ACCEPTANCE.md` | 验收报告 | UV 动画双层验收：自动 GPU 测试 + 人工窗口观察，含排查记录（Task #16） |
| `assets/quality/stage2/uv-anim/` | 验收资产 | Task #16 手动验收脚本、贴图、效果与证据截图（`verify-uv-anim.ps1`） |
| `docs/DISSOLVE_ACCEPTANCE.md` | 验收报告 | 溶解双层验收：自动 GPU 测试 + 人工窗口观察，含像素佐证（Task #17） |
| `assets/quality/stage2/dissolve/` | 验收资产 | Task #17 手动验收脚本、噪点贴图、效果与证据截图（`verify-dissolve.ps1`） |
| `docs/EDITOR_ENGINE_PARITY.md` | 对照记录 | 编辑器 vs 引擎能力矩阵、差异原因、扭曲接入状态与真实场景工作流（Task #18） |
| `docs/STAGE2_FINAL_ACCEPTANCE.md` | 验收报告 | 阶段 2 总验收：实机三截图判定 + 缺资源探针 + 透明交错记录（Task #19） |
| `assets/quality/stage2/stage2-final/` | 验收资产 | Task #19 总验收脚本与运行产物说明（`verify-stage2.ps1`） |
| `assets/quality/stage2/soft-particle/` | 验收资产 | 软粒子实机验收效果（`soft_manual.ron` + 贴图） |
| `docs/AI_ROADMAP.md` | 活文档 | 阶段路线图、§0.2 状态表、§八 看板、附录 B 门禁清单 |
| `docs/AI_WORKFLOW.md` | 活文档 | 开工基线 → 改码闭环 → 判定树 → 记账 → 文档同频 |
| `docs/CI_GPU_RUNNER.md` | 活文档 | `visual-gpu` 自建 runner 配置方法 |
| `docs/plugin-packaging.md` | 活文档 | 插件打包流程与能力白名单拒装规则 |
| `docs/capabilities.json` | 机读产物 | 三源交叉生成，入版本库；**路径被代码硬编码，不要移动** |
| `docs/m0/M0S1_RENDERER_SPLIT.md` | M0 归档 | S1 渲染层拆分方案 |
| `docs/m0/M0S2_API_SPLIT.md` | M0 归档 | S2 脚本 API 拆分（命令表/签名口径） |
| `docs/m0/M0S3_DOC_LAYER.md` | M0 归档 | S3 文档层（规则来源：`xtask` doc-gate） |
| `docs/m0/M0S4_TRANSACTION.md` | M0 归档 | S4 事务层 |
| `docs/m0/M0S5_PROTOCOL.md` | M0 归档 | S5 协议层与 Gate 0 收口（§3 counts / §13 偏差） |
| `docs/m1/M1_PLAN.md` | M1 归档 | M1 总计划；**§5 写点台账被 doc-gate 规则 7 机读** |
| `docs/m1/M1_S1D_SUBSTITUTION.md` | M1 归档 | S1-D 能力名替换裁决 |
| `docs/m1/M1_S4_PLAN.md` | M1 归档 | S4 计划（§4 S4-E 三条铁律） |
| `docs/m1/M1_S4F_PLAN.md` | M1 归档 | S4-F 收尾计划（D2=P1 等决策） |
| `docs/m1/M1_S5_PLAN.md` | M1 归档 | S5 计划；§3.3 退出码/错误码契约（E6） |
| `docs/m1/norms/norm1_build.md` | M1 归档 | 范式①：构建 |
| `docs/m1/norms/norm2_verify.md` | M1 归档 | 范式②：验证 |
| `docs/m1/norms/norm3_rollback_retry.md` | M1 归档 | 范式③：回滚与重试 |
| `docs/m1/norms/scene_norms.json` | M1 夹具 | 三范式验证场景 |
| `docs/m1/norms/silent.rhai` | M1 夹具 | 三范式静默脚本 |
| `docs/m2/README.md` | M2 索引 | M2 文档入口：文件清单、状态、命名约定 |
| `docs/m2/M2_PLAN.md` | M2 计划 | M2 主计划：七项目标判据、**45 卡**串行卡表、门禁预算（+750 tests）、单卡规程、文件占用、风险 |
| `docs/m2/M2_DECISIONS.md` | M2 决策 | A02 决策清单 D1–D13（**已拍板 2026-11-20**，含 4 项非建议项落地约定与连锁影响） |
| `docs/m2/M2_PERF_PLAN.md` | M2 性能 | 性能验收口径（60 秒采样、p99 ≤16.6ms、留证格式）与跨硬件测试矩阵 |
| `docs/m2/M2_BASELINE.md` | M2 实测 | A01 基线对账：verify 11 步留证、唯一基线数字、偏差处置、债务台账 |
| `docs/m2/M2_A03_PORT_PLAN.md` | M2 规划 | A03 物理查询端口实施规划（落点改 `crates/r3e-physics`，**已确认 2026-11-20**，四项拍板见 §15） |
| `docs/m2/M2_A03B_HOST_PLAN.md` | M2 设计稿 | A03b `script` 绑定端口化：为何不能依赖 physics、trait 默认方法 + 函数式适配器 |
| `docs/m2/M2_PROPOSAL_CAPABILITY_SLOTS.md` | M2 归档 | 能力槽位扩展提案（ai_ide 侧），不在 M2 执行链路内 |

---

## 二、落点规则（后续每个阶段沿用）

1. **阶段私有文档进 `docs/m<N>/`**：Sprint 方案、计划、收口记录、偏差登记、决策裁决（如 `M3_PLAN.md` → `docs/m3/M3_PLAN.md`），**不再平铺在 `docs/` 根**。
2. **阶段内的范式/夹具进 `docs/m<N>/norms/`**：norm 文档与其配套 json/rhai 夹具放同目录，保持相对引用有效。
3. **跨阶段活文档留 `docs/` 根**：ARCHITECTURE / ASSETS / PHYSICS / AI_ROADMAP / AI_WORKFLOW / CI_GPU_RUNNER / plugin-packaging 等持续被各阶段引用的文档**不随阶段移动**。
4. **机读产物留根且路径锁定**：`docs/capabilities.json` 被 `xtask/src/gen_capabilities.rs:94` 与 `xtask/src/invariants.rs:138` 以 `root.join(...)` 硬编码；`docs/m1/M1_PLAN.md` 被 `xtask/src/doc_gate.rs` 的 `LEDGER_DOC` 常量引用。移动前必须同批改常量，否则 `verify` 红。
5. **引用一律写仓库根相对全路径**：`docs/m1/M1_PLAN.md`，禁止裸文件名（`M1_PLAN.md`），避免目录分层后指向不明。
6. **新增目录/移动文档后同步三处**：本文件 §一 索引、根 `README.md` §1 目录树、涉及引用的文档与代码注释。
7. **历史文档内的文件树/路径树是当时快照**：如 `docs/m0/M0S5_PROTOCOL.md` 中的 `docs/` 树保持原样，不改写历史；当前位置一律以本文件 §一 为准。

---

## 三、迁移记录（2026-11-19：按阶段分目录）

| 旧路径 | 新路径 |
|---|---|
| `docs/M0S1_RENDERER_SPLIT.md` … `docs/M0S5_PROTOCOL.md`（5 个） | `docs/m0/` 同名 |
| `docs/M1_PLAN.md`、`docs/M1_S1D_SUBSTITUTION.md`、`docs/M1_S4_PLAN.md`、`docs/M1_S4F_PLAN.md`、`docs/M1_S5_PLAN.md` | `docs/m1/` 同名 |
| `docs/norms/norm1_build.md`、`norm2_verify.md`、`norm3_rollback_retry.md`、`scene_norms.json`、`silent.rhai` | `docs/m1/norms/` 同名 |
| `docs/M2_PROPOSAL_CAPABILITY_SLOTS.md` | `docs/m2/` 同名 |
| `docs/` 根活文档与 `capabilities.json` | 不动 |

同批完成的引用同步：全仓 86 处 `docs/M0S*` / `docs/M1_*` / `docs/norms/` / `docs/M2_PROPOSAL*` 前缀改写，覆盖 `xtask/src/doc_gate.rs`（`LEDGER_DOC` 常量 + 8 处注释）、`crates/` 注释、`.github/workflows/ci.yml` 注释等；迁移用 `git mv`，保留文件历史。
