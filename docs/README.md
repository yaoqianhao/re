# docs/ 目录规范与索引

> 本文件是 `docs/` 的唯一入口。新增、移动、删除任何文档前先读这里，改完同步更新这里的索引与 §二 规则。

---

## 一、当前布局

```
docs/
├─ README.md                     # 本文件：目录规范 + 索引（唯一入口）
├─ ARCHITECTURE.md               # 活文档：架构总览、crate 边界、数据流、门禁
├─ ASSETS.md                     # 活文档：FBX/glTF 资产加载
├─ PHYSICS.md                    # 活文档：物理子系统
├─ PARTICLE_RENDER_CONTRACT.md   # 活文档：粒子渲染契约（引擎↔粒子库）
├─ AI_ROADMAP.md                 # 活文档：路线图、状态表、看板
├─ AI_WORKFLOW.md                # 活文档：M0 之后的标准工作流
├─ CI_GPU_RUNNER.md              # 活文档：自建 GPU runner 配置
├─ plugin-packaging.md           # 活文档：插件打包与拒装规则
├─ capabilities.json             # 机读产物：`cargo xtask gen-capabilities` 生成，路径锁定
├─ m2/
│   └─ README.md                 # M2 阶段索引（活文档；M2 未收口，保留在阶段目录）
├─ 已完成/                       # 归档：已实施/已验收/已拍板/已落地的专题与阶段文档（90 篇）
│   ├─ (PBR / FX21 / FX22 / G4 / KHRONOS 回归 / glTF 限制 等专题归档)
│   ├─ (M0S* / M1_* / M2_* 等已收口阶段文档 + norm1–3)
│   └─ glTF接入能力清单_归档_20261214.md  # glTF 已接项的证据与判据真源
└─ 未完成/                       # 待办与进行中的方案 / 计划（28 篇）
    ├─ glTF剩余未接入项.md        # glTF 还差什么（唯一待办真源）
    ├─ morph能力完整化方案.md      # morph 全量能力方案（现状核查 / 差距表 / 设计 / 分期 / 对拍判据）
    ├─ morph自建夹具清单.md        # 方案 §7.4 的 C 类 11 条自建夹具执行清单（构造参数 / 文件形态 / 判据 / 优先级）
    ├─ 全套glTF渲染对齐路线图.md   # glTF 实施顺序与算法对照
    ├─ B8_gaussian_splatting_PLAN.md
    ├─ 扩展贴图接齐_架构对照与方案.md
    ├─ M2_PLAN.md                # M2 主计划（F01 起未完成）
    ├─ M2_F_PLAN.md              # F 阶段方案（未开工）
    ├─ M2_PROPOSAL_CAPABILITY_SLOTS.md  # 提案，未采纳
    └─ (其余为 glTF 专题调查 / R1 抓图方案 / 阶段方案，见索引表)
```

> 归档于 2026-12-09（提交见 `已完成/` 各文档头部）。此前专题文档平铺在 `docs/` 根、
> 阶段文档在 `m0/` `m1/` `m2/`；现按完成状态分成 `已完成/` 与 `未完成/` 两个平铺目录。
> 被代码/OSS 工具硬编码引用的三份文档（ARCHITECTURE/ASSETS/capabilities）保持原位。

| 路径 | 归属 | 说明 |
|---|---|---|
| `docs/ARCHITECTURE.md` | 活文档 | 架构总览；§3.3 定义五道门，读架构先看这里 |
| `docs/ASSETS.md` | 活文档 | 资产加载与已知限制 |
| `docs/PHYSICS.md` | 活文档 | 物理三层开关、场景字段、脚本 API |
| `docs/PARTICLE_RENDER_CONTRACT.md` | 活文档 | 粒子渲染契约：HDR 管线/深度/混合/材质字段分工与已知缺口（阶段 2 依据） |
| `docs/已完成/SOFT_PARTICLE_ACCEPTANCE.md` | 验收报告 | 软粒子深度淡出像素级验收：方法、结果、测试用例与边界（Task #14） |
| `docs/已完成/UV_ANIMATION_ACCEPTANCE.md` | 验收报告 | UV 动画双层验收：自动 GPU 测试 + 人工窗口观察，含排查记录（Task #16） |
| `assets/quality/stage2/uv-anim/` | 验收资产 | Task #16 手动验收脚本、贴图、效果与证据截图（`verify-uv-anim.ps1`） |
| `docs/已完成/DISSOLVE_ACCEPTANCE.md` | 验收报告 | 溶解双层验收：自动 GPU 测试 + 人工窗口观察，含像素佐证（Task #17） |
| `assets/quality/stage2/dissolve/` | 验收资产 | Task #17 手动验收脚本、噪点贴图、效果与证据截图（`verify-dissolve.ps1`） |
| `docs/已完成/EDITOR_ENGINE_PARITY.md` | 对照记录 | 编辑器 vs 引擎能力矩阵、差异原因、扭曲接入状态与真实场景工作流（Task #18） |
| `docs/已完成/R3E_VS_KHRONOS_RENDERER.md` | 对照记录 | r3e 渲染层与 Khronos glTF Sample Renderer 的技术栈、工作流水线、特性覆盖对比 |
| `docs/已完成/STAGE2_FINAL_ACCEPTANCE.md` | 验收报告 | 阶段 2 总验收：实机三截图判定 + 缺资源探针 + 透明交错记录（Task #19） |
| `assets/quality/stage2/stage2-final/` | 验收资产 | Task #19 总验收脚本与运行产物说明（`verify-stage2.ps1`） |
| `assets/quality/stage2/soft-particle/` | 验收资产 | 软粒子实机验收效果（`soft_manual.ron` + 贴图） |
| `docs/AI_ROADMAP.md` | 活文档 | 阶段路线图、§0.2 状态表、§八 看板、附录 B 门禁清单 |
| `docs/AI_WORKFLOW.md` | 活文档 | 开工基线 → 改码闭环 → 判定树 → 记账 → 文档同频 |
| `docs/CI_GPU_RUNNER.md` | 活文档 | `visual-gpu` 自建 runner 配置方法 |
| `docs/plugin-packaging.md` | 活文档 | 插件打包流程与能力白名单拒装规则 |
| `docs/capabilities.json` | 机读产物 | 三源交叉生成，入版本库；**路径被代码硬编码，不要移动** |
| `docs/已完成/M0S1_RENDERER_SPLIT.md` | M0 归档 | S1 渲染层拆分方案 |
| `docs/已完成/M0S2_API_SPLIT.md` | M0 归档 | S2 脚本 API 拆分（命令表/签名口径） |
| `docs/已完成/M0S3_DOC_LAYER.md` | M0 归档 | S3 文档层（规则来源：`xtask` doc-gate） |
| `docs/已完成/M0S4_TRANSACTION.md` | M0 归档 | S4 事务层 |
| `docs/已完成/M0S5_PROTOCOL.md` | M0 归档 | S5 协议层与 Gate 0 收口（§3 counts / §13 偏差） |
| `docs/已完成/M1_PLAN.md` | M1 归档 | M1 总计划；**§5 写点台账被 doc-gate 规则 7 机读** |
| `docs/已完成/M1_S1D_SUBSTITUTION.md` | M1 归档 | S1-D 能力名替换裁决 |
| `docs/已完成/M1_S4_PLAN.md` | M1 归档 | S4 计划（§4 S4-E 三条铁律） |
| `docs/已完成/M1_S4F_PLAN.md` | M1 归档 | S4-F 收尾计划（D2=P1 等决策） |
| `docs/已完成/M1_S5_PLAN.md` | M1 归档 | S5 计划；§3.3 退出码/错误码契约（E6） |
| `docs/已完成/norm1_build.md` | M1 归档 | 范式①：构建 |
| `docs/已完成/norm2_verify.md` | M1 归档 | 范式②：验证 |
| `docs/已完成/norm3_rollback_retry.md` | M1 归档 | 范式③：回滚与重试 |
| `docs/m1/norms/scene_norms.json` | M1 夹具 | 三范式验证场景 |
| `docs/m1/norms/silent.rhai` | M1 夹具 | 三范式静默脚本 |
| `docs/m2/README.md` | M2 索引 | M2 文档入口：文件清单、状态、命名约定 |
| `docs/未完成/M2_PLAN.md` | M2 计划 | M2 主计划：七项目标判据、**45 卡**串行卡表、门禁预算（+750 tests）、单卡规程、文件占用、风险 |
| `docs/已完成/M2_DECISIONS.md` | M2 决策 | A02 决策清单 D1–D13（**已拍板 2026-11-20**，含 4 项非建议项落地约定与连锁影响） |
| `docs/已完成/M2_PERF_PLAN.md` | M2 性能 | 性能验收口径（60 秒采样、p99 ≤16.6ms、留证格式）与跨硬件测试矩阵 |
| `docs/已完成/M2_BASELINE.md` | M2 实测 | A01 基线对账：verify 11 步留证、唯一基线数字、偏差处置、债务台账 |
| `docs/已完成/M2_A03_PORT_PLAN.md` | M2 规划 | A03 物理查询端口实施规划（落点改 `crates/r3e-physics`，**已确认 2026-11-20**，四项拍板见 §15） |
| `docs/已完成/M2_A03B_HOST_PLAN.md` | M2 设计稿 | A03b `script` 绑定端口化：为何不能依赖 physics、trait 默认方法 + 函数式适配器 |
| `docs/未完成/M2_PROPOSAL_CAPABILITY_SLOTS.md` | M2 归档 | 能力槽位扩展提案（ai_ide 侧），不在 M2 执行链路内 |
| `docs/未完成/工具套件统一迁移方案.md` | 工具迁移方案 | 四个外部工具（neohuman / Particle / asset3d / anim-editor）迁入 re 的架构、独立 GUI/exe 清单、已迁面板与后续补齐项（2026-12-29） |
| `docs/未完成/glTF剩余未接入项.md` | glTF 待办真源 | 剩余未接入与未收口项：完全未接的 2 个扩展、贴图/压缩管线 5 项、材质动画细节 10 项、样本外运行时 3 组、范式边界 4 条；每条带影响面、下手点、建议顺序（2026-12-14 从清单中拆出） |
| `docs/未完成/morph能力完整化方案.md` | morph 方案 | morph 全量能力方案：需求与规范依据、20 条现状差距（含代码位置）、数据模型/导入/运行时/着色器/工具链设计、降级策略、**计数出口约定（`MorphImportStats` + 探针行 `dropped=`）**、官方样例对拍与 GIF/像素判据归属、**判据缺口（M-02/07/09/10/11）**、**外部验证资源调研（A/B/C 三类 + 自建收集清单）**、P0–P5 分期与风险回退（2026-12-22，二轮修订；**P0/P1 已落地**，实施记录见 §11 / §12） |
| `docs/未完成/morph自建夹具清单.md` | morph 夹具清单 | 方案 §7.4 的 **C 类 11 条**自建夹具执行清单：逐条给构造参数（目标数 / 缺通道 / 插值与非均匀关键帧 / 切线 / 量化类型与 normalized / 40 目标截断 / 4097 实例构成）、字段级 glTF/glb 形态、制作方式（`scripts/gen_morph_fixtures.py`）、落点命名、逐值验收判据与「修前应红」对照、优先级；另列不属 C 类、已由现成资产覆盖的 sparse/量化/Draco/meshopt（2026-12-22；**C-3 / C-3q / C-4 / C-5 已落地**，状态见 §6） |
| `docs/已完成/glTF接入能力清单_归档_20261214.md` | glTF 归档 | 已接项的证据与判据真源（P0 / P1 / B0–B8 全量交付记录、各扩展读的通道与公式、逐批 R1 数字）；文首带归档批注与 §20 坐标勘误 |

---

## 二、落点规则（2026-12-09 归档后沿用）

1. **按完成状态归档**：专题文档与已收口阶段文档一律进 `docs/已完成/`；尚未实施的方案/规划/未采纳提案进 `docs/未完成/`。**不再平铺在 `docs/` 根，也不再按 `m<N>/` 建阶段目录**。
2. **活文档留 `docs/` 根**：ARCHITECTURE / ASSETS / PHYSICS / PARTICLE_RENDER_CONTRACT / AI_ROADMAP / AI_WORKFLOW / CI_GPU_RUNNER / plugin-packaging / README 等持续更新的文档保持在根。
3. **机读产物与未收口阶段索引留根**：`docs/capabilities.json`（被 `gen_capabilities.rs` / `invariants.rs` 硬编码）、`docs/m2/README.md`（M2 未收口，索引仍在阶段目录）。
4. **被代码硬编码的文档移动须同批改常量**：`docs/已完成/M1_PLAN.md` 被 `xtask/src/doc_gate.rs` 的 `LEDGER_DOC` 引用；再次移动必须同批改常量，否则 `verify` 红。
5. **引用一律写仓库根相对全路径**：`docs/已完成/M1_PLAN.md`，禁止裸文件名（`M1_PLAN.md`），避免目录分层后指向不明。
6. **新增/移动文档后同步三处**：本文件 §一 索引、根 `README.md` §1 目录树、涉及引用的文档与代码注释。
7. **状态过时的方案先对齐再归档**：头部标"尚未实施/即将实施"但已有实施归档的，先改为"已实施，见 XX 归档"再归入 `已完成/`；判定以对应实施归档为准。

---

## 三、迁移记录（2026-11-19：按阶段分目录）

| 旧路径 | 新路径 |
|---|---|
| `docs/已完成/M0S1_RENDERER_SPLIT.md` … `docs/已完成/M0S5_PROTOCOL.md`（5 个） | `docs/m0/` 同名 |
| `docs/已完成/M1_PLAN.md`、`docs/已完成/M1_S1D_SUBSTITUTION.md`、`docs/已完成/M1_S4_PLAN.md`、`docs/已完成/M1_S4F_PLAN.md`、`docs/已完成/M1_S5_PLAN.md` | `docs/m1/` 同名 |
| `docs/已完成/norm1_build.md`、`norm2_verify.md`、`norm3_rollback_retry.md`、`scene_norms.json`、`silent.rhai` | `docs/m1/norms/` 同名 |
| `docs/未完成/M2_PROPOSAL_CAPABILITY_SLOTS.md` | `docs/m2/` 同名 |
| `docs/` 根活文档与 `capabilities.json` | 不动 |

同批完成的引用同步：全仓 86 处 `docs/M0S*` / `docs/M1_*` / `docs/norms/` / `docs/M2_PROPOSAL*` 前缀改写，覆盖 `xtask/src/doc_gate.rs`（`LEDGER_DOC` 常量 + 8 处注释）、`crates/` 注释、`.github/workflows/ci.yml` 注释等；迁移用 `git mv`，保留文件历史。

## 四、迁移记录（2026-12-09：按完成状态归档）

> 本次把平铺专题文档与 `m0/` `m1/` `m2/` 阶段文档按完成状态重分为两个平铺目录。

| 旧路径 | 新路径 |
|---|---|
| `docs/` 根 66 篇已实施/已验收/已拍板专题文档 | `docs/已完成/` 同名 |
| `docs/m0/*`（5）、`docs/m1/*`（5）、`docs/m1/norms/*.md`（3）、`docs/m2/*`（12）已收口文档 | `docs/已完成/` 同名 |
| `docs/未完成/扩展贴图接齐_架构对照与方案.md`（尚未实施） | `docs/未完成/` 同名 |
| `docs/未完成/M2_PLAN.md`、`M2_F_PLAN.md`、`M2_PROPOSAL_CAPABILITY_SLOTS.md`（进行中/未采纳） | `docs/未完成/` 同名 |
| 活文档 9 篇 + `capabilities.json` + `m2/README.md` | 原位不动 |

同批动作：

- **状态对齐**：6 份方案文档头部"尚未实施/即将实施"改为"已实施，见对应归档"（透射方案×3、glTF 限制说明、glTF 对接调研、Khronos 回归方案）。
- **引用同步**：全仓 273 处 `docs/` 路径引用批量改写（121 个文件），含 `xtask/src/doc_gate.rs` 的 `LEDGER_DOC` 常量、全部 `crates/` 注释与测试、`.github/workflows/ci.yml`。
- **断链回归**：归档后断链 4 处，均为归档前既有（已删除的 `AI_ROADMAP_EXECUTION.md` / `WRITE_SITES.md` / 跨仓的 `FX21方案C_emit_from_trail桥接设计.md` / `14-插件系统设计.md`），非本次引入。
- **移动方式**：已跟踪文件用 `git mv`（保留历史），上一轮新建的 `R3E_VS_KHRONOS_RENDERER.md` 为未跟踪文件用普通移动。

## 五、迁移记录（2026-12-14：glTF 清单拆分归档）

> `glTF 未接入能力清单` 已完成能力盘点职能（A 表「全仓无痕迹」清零到 2 项），
> 按其自身 §G 的口径拆分：**证据留归档、待办留 `未完成/`**。

| 旧路径 | 新路径 |
|---|---|
| `docs/未完成/glTF未接入能力清单.md` | `docs/已完成/glTF接入能力清单_归档_20261214.md`（`git mv`，文首加归档批注 + §20 坐标勘误） |
| —（新建） | `docs/未完成/glTF剩余未接入项.md`：剩余未接入/未收口项的唯一待办真源 |

同批动作：

- **引用同步** 5 处：`docs/未完成/全套glTF渲染对齐路线图.md`（§3 关系段 + B1–B7 行内「详见」）、
  `docs/未完成/B8_gaussian_splatting_PLAN.md`（头部相关文档）、
  `docs/已完成/R3E_VS_KHRONOS_RENDERER.md`（§A-4 指针改指新文档 §5）。
- **索引同步**：本文 §一 目录树与本表、根 `README.md` 目录树（两处篇数原先都过期：已完成 88→90、未完成 4→20）。
- **未改** 代码侧：`xtask/src/doc_gate.rs` 的 `LEDGER_DOC` 只锁 `M1_PLAN.md`，本次不涉及。
