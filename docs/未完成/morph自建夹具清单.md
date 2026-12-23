# morph 自建夹具清单（C 类 11 条，可照着执行）

> 日期：2026-12-22　｜　性质：**执行清单（只写文档，不改实现代码）**
> 来源：`docs/未完成/morph能力完整化方案.md` §7.4「C 类：无公开资产，必须自建夹具」的 11 行
> 用途：把 §7.4 的「要验的能力点 → 资产来源 → 验什么」落到**可直接复现的文件、字段值、断言数字**。本清单自成一体，不读方案原文也能照着做；需要背景时再看方案 §3（差距表）与 §6.5（判据缺口）。
> 状态：C-1/C-2 走测试内拼 `.glb`（方案 §11.4），C-3 / C-3q / C-4 / C-5 已随 P1 落地（见 §6），C-6 / C-6b / **C-7** 已随 P2 两批落地（见 §6），C-8 及以后未开始。`SuzanneMorphSparse` 只作真实资产锚点，sparse 的**判别**用例改用自建 `sparse_quant_1.gltf`（原因见 §6 末两条）。
> 门禁：本批只增文档与测试夹具，**不动实现代码**；`cargo xtask doc-gate` 必须通过；新增测试按 crate 回写 `xtask/tests_baseline.json`（当前 `r3e-asset = 79`、`r3e-runtime = 89`、`r3e-app = 11`，只许增不许减）。

---

## 0. 一页速查

| # | 一句话目的 | 需求 | 缺口 | 夹具文件（`crates/r3e-asset/tests/fixtures/morph/`） | 测试落点 | 优先级 |
|---|---|---|---|---|---|---|
| C-1 | weights 的 **CUBICSPLINE** 采样等于 Hermite 解析值 | M-04 | G-03 | `cubic_2x3.gltf`（+ 坏切线子用例 `cubic_missing_tangent.gltf`） | `r3e-asset/tests/gltf_morph_interp.rs` | P0 |
| C-2 | weights 的 **STEP** 段内恒取前值 | M-04 | G-02 | `step_2x3.gltf` | `r3e-asset/tests/gltf_morph_interp.rs` | P0 |
| C-3 | 部分 target 缺 NORMAL/TANGENT 时贡献为 0，且不「借」别的 target 的通道 | M-06 | G-08（+G-14 子用例） | `partial_channels_3.gltf`、`partial_channels_3_quant.gltf` | `r3e-asset/tests/gltf_morph_targets.rs` | P1 |
| C-4 | 同 mesh 各 primitive 目标数不一致 → 告警 + 补 0 + 计数，形状下标不乱 | M-03 | G-07 | `prim_pad_1x2.gltf` | `r3e-asset/tests/gltf_morph_targets.rs` | P1 |
| C-5 | weights 输出长度不符 → 只丢该通道，别的通道照常 | M-05 | G-01/G-19 | `mismatch_len.gltf` | `r3e-asset/tests/gltf_morph_neg.rs` | P1 |
| C-6 | `KHR_animation_pointer` 的 `/nodes/N/weights/t` 与 `/meshes/M/weights/t` 都产出权重轨 | M-08 | G-12 | `pointer_weights.gltf` | `r3e-asset/tests/gltf_morph_pointer.rs` | P2 |
| C-7 | morph 在 skin **之前**；`frame_aabb` 含默认权重后的包络 | M-09 | G-11 | `skin_morph.glb` | `r3e-asset/tests/gltf_morph_skin.rs` + `r3e-app/tests/morph_skin_order.rs` | P2 |
| C-8 | `EXT_mesh_gpu_instancing` 派生出的**每个**实例都被 morph 驱动 | M-11 | G-18 | `instancing_morph.gltf` | `r3e-runtime/tests/morph_instancing.rs` | P3 |
| C-9 | 切 `KHR_materials_variants` 不改形变 | M-11 | G-17（防回归） | `variants_morph.gltf` | `r3e-runtime/tests/morph_variants.rs`（+ 可选 `r3e-app/tests/morph_variants_px.rs`） | P3 |
| C-10 | >32 目标：按形状截断到 32 + 逐分量计数，不整网格丢（B4 起上限 64，数字见 §6.1） | M-02 | G-06 | `forty_targets.gltf`、`thirtytwo_targets.gltf` | `r3e-asset/tests/gltf_morph_capacity.rs` | P0 |
| C-11 | 实例表恰好 4097：容量 4096 + 溢出 1 + 一次告警 | M-10 | G-16 | `inst_4097.glb` | `r3e-app/tests/morph_overflow.rs` | P4 |

> 优先级＝与方案 §8 分期的对应关系：P0（判据前移，能立刻把现有缺陷判红）→ P1（P2 导入改动的门）→ P2（pointer / skin）→ P3（运行时交叉）→ P4（容量与降级）。同一优先级内按表序做。

---

## 1. 通用约定（先读这一节，后面每条只写差异）

### 1.1 落在哪、叫什么

* **夹具目录**：`crates/r3e-asset/tests/fixtures/morph/`（新建子目录）。
  现有 `fixtures/` 下已有 `air/`、`splat/` 两个子目录，按**同一套子目录惯例**放，不再往 `fixtures/` 根平铺（方案 §7.4 里「26 个文件」的描述已被 `air/`、`splat/` 拆目录这件事淘汰）。
* **文件后缀**：除 C-11 用 `.glb` 外，一律 `.gltf` + **内嵌 base64 buffer**（与 `fixtures/splat/*.gltf` 一致：单文件、无外部 `.bin`、可 diff、可手工改）。
  C-11 例外用 `.glb`：4097 个实例的 TRANSLATION 是 49 KB 二进制，base64 撑到 65 KB 后 JSON 行宽与 diff 都不可读。
* **场景侧夹具**：需要真窗口像素的（C-7 / C-9 / C-11）放 `crates/r3e-app/tests/fixtures/<用例名>/`，内含 `scene.json` + 若干 `.rhai`；资产用**相对 `scene.json` 目录**的路径引用（`assets[].path` 写 `../../../../r3e-asset/tests/fixtures/morph/<file>`，`resolve_scene_path` 先试 CWD 再试场景目录），**不要复制第二份字节**。
* **测试文件名**：见 §0 表「测试落点」列；一个文件对多条时按注释里的 `C-x` 分段，**不要**一个夹具一个文件（那会把 `tests/` 顶到 `lint-size`）。

### 1.2 怎么生成：`scripts/gen_morph_fixtures.py`

照 `scripts/gen_splat_fixtures.py` 的形态新增：

* `python scripts/gen_morph_fixtures.py` 写出全部夹具；
* `python scripts/gen_morph_fixtures.py --check` 只校验磁盘上的文件与脚本产物**逐字节**一致（夹具被手改过就报错）；
* 每个夹具的**期望值表**写成脚本里的 `EXPECTED`（语义写死：多少米、多少权重），Rust 测试里**另写一份同样的数字**；两处都从语义出发，禁止从实现反推——夹具与实现不能一起错。
* `asset.generator` 一律写 `"r3e scripts/gen_morph_fixtures.py"`，便于 `--check` 认领。
* 生成器**不做**「读不到就跳过」：`--check` 缺文件即非 0 退出。

### 1.3 夹具缺失时的行为

测试侧按 `CARGO_MANIFEST_DIR/tests/fixtures/morph/<file>` 读；读不到**直接 panic**（`import_gltf` 的 `Err` 也 panic 带文件名）。
禁止沿用 `gltf_compressed_import.rs:73` 那种「样例不在就 `eprintln` 后返回」——那会让精简镜像里所有判据静默变绿（方案 §6.3 假绿通道 2）。

### 1.4 每条都要有的三件事

1. **修前应红**：夹具入库后先在当前 `HEAD` 上跑一次，把「应该失败的那条断言」与失败输出记进实施归档。红不了的夹具等于没做。
2. **修后必绿且逐值断言**：正资产 `assert_eq!(stats.dropped(), 0)`；负向资产**逐分量**断言（`targets_truncated == 8` 之类），禁止只断言总和（方案 §4.6 约定三）。
3. **不许只断言「没报错」**：每条都要有一个「错误实现会给出另一个具体数值」的对照断言（下文各条的「判别力」小节）。仅靠 `assert!(result.is_ok())` 不算判据。

### 1.5 glTF 公共形态（下面各条只写差异）

不特别说明时，夹具共用这台「基准四边形」：

| accessor | 用途 | type | componentType | count | 值 |
|---|---|---|---|---|---|
| — | POSITION | VEC3 | 5126 | 4 | `(0,0,0) (1,0,0) (1,1,0) (0,1,0)` |
| — | NORMAL | VEC3 | 5126 | 4 | `(0,0,1)` ×4 |
| — | TANGENT | VEC4 | 5126 | 4 | `(1,0,0,1)` ×4（只在目标带 TANGENT 时出现） |
| — | indices | SCALAR | 5123 | 6 | `0,1,2, 0,2,3` |

节点树一律 `scene.nodes = [0]`、`nodes[0] = {name:"M", mesh:0}`（多于一个节点时在条目里另写）。
`accessors[*].min/max` 只在 POSITION 与动画 input 上必填（gltf crate 校验会查），其余不写。

> **坐标口径**：本仓 `glb`/`gltf` 导入**不翻转 z**（既有 `crates/r3e-asset/tests/gltf_morph_import.rs` 的断言就是按「写什么读什么」写的）。下文所有期望值都按这个口径给；若将来换轴口径变了，以 `MorphSet::apply` 的 CPU 结果为准更新本表，不要各自为政。

---

## 2. 逐条清单

### C-1　weights 的 CUBICSPLINE

* **目的**：钉住 `weights` 通道的 CUBICSPLINE 求值＝逐段 Hermite 解析值（M-04 / G-03）。现状 `core/anim.rs:162-197` 的 `MorphTrack` 只有 `step: bool`，导入侧连插值枚举都没读。
* **覆盖与构造参数**
  * 目标数 **2**；时间轴 **3 键且两段不等长**（`0 / 0.2 / 1.0`，Δt = 0.2 / 0.8）——专门证伪「按均匀 Δt 假设」与「按帧号线性」两类实现。
  * 插值类型 `CUBICSPLINE`；**切线非零且不对称**（左右切线与相邻段的值不相等，见下表）。
  * 输出 accessor 布局：每个关键帧 `[in_t0, in_t1, v_t0, v_t1, out_t0, out_t1]`，`count = 3 × 3 × 2 = 18`。
  * 通道只含 `POSITION`（不掺法线/切线，避免与 C-3 重叠）。
* **文件形态**（`cubic_2x3.gltf`）

  | 元素 | 字段 | 取值 |
  |---|---|---|
  | meshes[0].primitives[0] | `attributes` | `{"POSITION":0}` |
  | 同上 | `indices` | `1` |
  | 同上 | `targets` | `[{"POSITION":2},{"POSITION":3}]` |
  | meshes[0] | `weights` | `[0.0, 0.0]` |
  | animations[0] | `name` | `"Cubic"` |
  | animations[0].channels[0] | `target` | `{"node":0,"path":"weights"}` |
  | animations[0].samplers[0] | `input` / `interpolation` | acc `4` / `"CUBICSPLINE"` |
  | animations[0].samplers[0] | `output` | acc `5` |
  | accessor 4 | SCALAR 5126 count 3 | `0.0, 0.2, 1.0`，`min:[0] max:[1]` |
  | accessor 5 | SCALAR 5126 count 18 | 见下表 |

  输出 accessor 5 的 18 个值（按关键帧顺序）：

  | key \ 分量 | in_t0 | in_t1 | v_t0 | v_t1 | out_t0 | out_t1 |
  |---|---|---|---|---|---|---|
  | 0（t=0） | 0.0 | 0.0 | **0.0** | **1.0** | **2.0** | 0.0 |
  | 1（t=0.2） | **−1.0** | 0.0 | **1.0** | **0.0** | **1.0** | 0.0 |
  | 2（t=1.0） | **−2.0** | 0.0 | **0.0** | **1.0** | 0.0 | 0.0 |

* **制作方式**：生成器新增 `cubic_2x3()` 用例（不要手工改 `SimpleMorph`：它的 buffer 是 5 键 × 2 目标密排，改键数要重算全部偏移，手工改比写生成器更容易出错）。数值按上表写死。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/cubic_2x3.gltf`。
* **验收判据**（`gltf_morph_interp.rs::cubic_matches_hermite`）

  | 采样时刻 | target0 期望 | target1 期望 | 说明 |
  |---|---|---|---|
  | t=0.0（端点钳制） | 0.0 | 1.0 | 首键值 |
  | t=0.1（第 1 段 s=0.5） | **0.575** | **0.5** | Δt=0.2；线性实现这里给 0.5 |
  | t=0.2（关键帧） | 1.0 | 0.0 | 中间键值 |
  | t=0.6（第 2 段 s=0.5） | **0.8** | **0.5** | Δt=0.8；线性实现这里也给 0.5——**两段不等长才分得开** |
  | t=1.0（端点钳制） | 0.0 | 1.0 | 末键值 |

  断言（全部 `< 1e-6`）：
  1. `tracks.len() == 2`，`channel.interp == Cubic`，`times == [0.0, 0.2, 1.0]`；
  2. 上表 10 个采样值逐项相等；
  3. `in_tangents` / `out_tangents` 与 accessor 5 的对应分量**逐位相等**（`to_bits`）——切线入位对了，求值才可能对；
  4. **反向对照**：同一夹具把 `in_t0` 与 `out_t0` 对调后（另存 `cubic_swapped_tangent.gltf`，进目录、由 `--check` 认领、不进测试），`t=0.1` 的采样值必须变成 **0.475**（≠0.575）。这条证明断言能分辨「in/out 用反了」。
  5. 子用例 `cubic_missing_tangent.gltf`：输出 count 写 **12**（3 键 × 2 目标 × 2，缺 out 切线）→ 必须 `Err` **或** `channels_skipped == 1` 且 `morph_animations[0]` 不含该通道；**禁止**按 12 字节当线性读出一组值（方案 §4.1「Cubic 缺切线视为非法」）。
* **判别力**：线性实现给 `t=0.1 → 0.5`、`t=0.6 → 0.5`；「按均匀 Δt=0.5 假设」的实现把第二段当成 `[0.5,1.0]`，`t=0.6` 取 s=0.2 → 得 **0.992**（≠0.8），越界读还会撞到末键；「只读 values 忽略切线」给 `t=0.1 → 0.5`。修前这条必红（当前插入器连 `CUBICSPLINE` 枚举都不读，`flat.len() != times.len()*2` 直接跳过整条通道 → `tracks.len() == 0`）。
* **优先级**：P0。

### C-2　weights 的 STEP

* **目的**：钉住 STEP 在区间内恒取前值、端点钳制（M-04 / G-02）。现状 `gltf_anim.rs:489` 写死 `step: false`。
* **覆盖与构造参数**：目标数 **2**；**3 键且两段不等长**（`0 / 0.2 / 1.0`，与 C-1 同轴，便于两张表对拍）；插值 `STEP`；输出 `count = 3 × 2 = 6`；末键值故意取非 0/1（`0.25 / 0.75`），用来分辨「末键钳制」与「末键归零」。
* **文件形态**（`step_2x3.gltf`）：与 C-1 同形，只改两处——`interpolation: "STEP"`、输出 accessor count 6：

  | key \ 分量 | v_t0 | v_t1 |
  |---|---|---|
  | 0（t=0） | 0.0 | 1.0 |
  | 1（t=0.2） | 1.0 | 0.0 |
  | 2（t=1.0） | **0.25** | **0.75** |

* **制作方式**：生成器 `step_2x3()`，与 C-1 共用同一份 accessor 构造代码（只换 interpolation 与输出表）。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/step_2x3.gltf`。
* **验收判据**（`gltf_morph_interp.rs::step_holds_previous_value`）

  | t | target0 | target1 | 说明 |
  |---|---|---|---|
  | 0.0 | 0.0 | 1.0 | 首键 |
  | 0.1 | **0.0** | **1.0** | 第 1 段内，取前值 |
  | 0.1999 | **0.0** | **1.0** | 紧邻下一键之前 |
  | 0.2 | **1.0** | **0.0** | 段边界归后一键 |
  | 0.9999 | **1.0** | **0.0** | 第 2 段内全程不变（跨过 0.6 也不变） |
  | 1.0 | 0.25 | 0.75 | 末键值 |
  | 5.0（端点钳制） | 0.25 | 0.75 | 不许归零 |

  全部 `< 1e-6`；另断言 `channel.interp == Step`。**禁止**用「恰好落在两实现交点」的时刻当唯一断言（上面刻意选了 0.1999 / 0.9999）。
* **判别力**：线性实现 `t=0.1 → (0.5, 0.5)`、`t=0.9999 → (0.2501, 0.7499)`，与上表全不相同；「末键归零」实现给 `t=5 → (0,0)`。修前必红（`step: false`）。
* **优先级**：P0。

### C-3　部分 target 缺 NORMAL / TANGENT

* **目的**：缺通道的 target 对该通道贡献 0，且不得「借」别的 target 的通道（M-06 / G-08；G-14 的混合类型判定用子用例钉）。
* **覆盖与构造参数**
  * 目标数 **3**，三个 target 各只带**一种**通道：`t0` 仅 `NORMAL`、`t1` 仅 `POSITION`、`t2` 仅 `TANGENT`。
  * 基形同时带 `POSITION` + `NORMAL` + `TANGENT`（TANGENT 是 VEC4，target 的 TANGENT 是 VEC3 —— 这个类型差本身就是判据）。
  * 位移幅度互不相同（0.5 / 1.0 / 0.75），避免「搬错通道但数值恰好相同」。
* **文件形态**（`partial_channels_3.gltf`）

  | 元素 | 取值 |
  |---|---|
  | `attributes` | `{"POSITION":0,"NORMAL":1,"TANGENT":2}` |
  | `targets` | `[{"NORMAL":3},{"POSITION":4},{"TANGENT":5}]` |
  | acc3（t0 NORMAL） | VEC3 5126 count 4，全 `(0,0.5,0)` |
  | acc4（t1 POSITION） | VEC3 5126 count 4，全 `(1,0,0)` |
  | acc5（t2 TANGENT） | VEC3 5126 count 4，全 `(0,0,0.75)` |
  | `meshes[0].weights` | 不写（默认全 0） |

* **制作方式**：生成器 `partial_channels_3()`。**不要**在 `morph_face.glb`（`r3e-app/tests/fixtures/morph_deform/`）上改——那份是像素基线的正资产，改了会连带改基线。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/partial_channels_3.gltf`。
* **验收判据**（`gltf_morph_targets.rs::partial_target_channels_stay_zero`）
  1. `morph.len() == 3`，名字沿用 `target0..target2`（顺序即下标）；
  2. `target0`：`positions` 全 0、`normals` 长度 4、`tangents.is_empty()`；
  3. `target1`：`positions` 全 `(1,0,0)`、`normals.is_empty()`、`tangents.is_empty()`；
  4. `target2`：`tangents` 全 `(0,0,0.75)`、`positions` 全 0、`normals.is_empty()`；
  5. CPU `MorphSet::apply`（权重只给一个 target，其余 0）：
     * 只给 t0 → 顶点位置**逐位等于**基形；`normal == (0,0.5,1.0)`（不归一，方案 §4.1 口径）；
     * 只给 t1 → 顶点位置 `base + (1,0,0)`；`normal` **逐位等于** `(0,0,1)`（出现 0.7071 即判红：说明借了 t0 的法线）；
     * 只给 t2 → `tangent == (1,0,0.75)`、手性 w 仍 1.0；`normal` 逐位等于 `(0,0,1)`。
* **子用例 C-3q（混合量化类型，钉 G-14）**：`partial_channels_3_quant.gltf`
  * 声明 `extensionsUsed/Required: ["KHR_mesh_quantization"]`；基形 `POSITION` 仍是 5126（f32）。
  * `t1` 的 `POSITION` accessor 改成 **5122（SHORT）+ `"normalized": true`**，原始值 `16384 / −16384`（对应 ±0.50001）。
  * 期望：导入**不 panic**、`morph.len() == 3`、`t1.positions` 的 x 分量为 `+0.500 / −0.500 / +0.500 / −0.500`（四个顶点的原始 SHORT 值依次 `16384 / −16384 / 16384 / −16384`；容差 `1e-3`，因 `16384/32767 = 0.50001`）；`t0/t2` 的通道判定与 C-3 完全一致。
  * 判别力：现状 `gltf_primitive.rs:306-310` **只看基形 POSITION 的类型**决定是否走自写量化解码；基形是 f32 → 落回 `gltf` crate reader → 读到极大值（≈16384）或直接失败。断言 ±0.5 与这两条都不同。
* **优先级**：P1。

### C-4　同 mesh 各 primitive 目标数不一致（负向）

* **目的**：规范要求同 mesh 所有 primitive 的 `targets` 数量与顺序 MUST 一致；不一致时**告警 + 按 max 补 0 + 计数**，形状下标不许前移（M-03 / G-07）。现状 `gltf_morph.rs:33-36` 静默取 max 补齐。
* **覆盖与构造参数**：**1 mesh × 2 primitive**，`targets` 数量 **1 / 2**；两个 primitive 顶点数相同（3）以便逐下标断言；缺 target 的那个 primitive 只缺**最后一个** target（顺序一致、数量不一致，正是规范禁止的那一类）。
* **文件形态**（`prim_pad_1x2.gltf`）

  | 元素 | 取值 |
  |---|---|
  | prim0 | 3 顶点三角形，`POSITION` 在 z=0，`targets:[{"POSITION":A0}]`（v0 位移 `(0,0.5,0)`） |
  | prim1 | 3 顶点三角形，`POSITION` 在 z=1，`targets:[{"POSITION":B0},{"POSITION":B1}]`（B0：v0 `(0,0.5,0)`；B1：三个顶点 `(0,0,0.25)`） |
  | 节点 | `nodes:[{"name":"P","mesh":0}]` |

* **制作方式**：生成器 `prim_pad_1x2()`。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/prim_pad_1x2.gltf`。
* **验收判据**（`gltf_morph_targets.rs::primitive_target_mismatch_pads_and_counts`）
  1. `morph.len() == 2`（按 max，不是 min）；
  2. 总顶点 6；`target0` 的位移落在 `[0]` 与 `[3]`（各 primitive 的 v0），`[1][2][4][5]` 全 0；
  3. `target1` 的位移在 `[0][1][2]` **全 0**（prim0 没有 target1 → 补 0），在 `[3][4][5] == (0,0,0.25)`；
  4. `stats.primitives_padded == 1`、`stats.targets_seen == 2`、`stats.targets_truncated == 0`，`stats.dropped() == 1`；
  5. 告警**恰好一条**，同时含 primitive 数与目标数两个数字（`1`、`2`），且带 mesh 名 `P`。
* **判别力**：按 min 截断的实现给 `morph.len() == 1` → 判据 1 红；「补 0 错位」的实现把 target1 的 `(0,0,0.25)` 写到 `[0]` → 判据 3 红；不计数只告警的实现 `dropped() == 0` → 判据 4 红。
* **优先级**：P1。

### C-5　weights 输出长度不符（负向）

* **目的**：一条通道的输出数量 ≠ `关键帧数 × 目标数` 时**只丢这一条通道**，同动画的其它通道照常导入，并计入 `channels_skipped`（M-05 / G-01 的长度校验 / G-19 计数）。
* **覆盖与构造参数**
  * 2 个 mesh（各 2 目标）、1 条动画、**2 条 weights 通道**：node0 的输出写坏（`count = 5`，正确应为 `2 × 2 = 4`），node1 的正确（`count = 4`）。
  * 时间轴 2 键 `0 / 1.0`（线性）。
* **文件形态**（`mismatch_len.gltf`）

  | 元素 | 取值 |
  |---|---|
  | meshes | `[{"name":"A","primitives":[1 prim, 2 targets]},{"name":"B","primitives":[1 prim, 2 targets]}]` |
  | nodes | `[{"name":"A","mesh":0},{"name":"B","mesh":1}]` |
  | animations[0].name | `"Mix"` |
  | ch0 | `target {"node":0,"path":"weights"}`，input `[0,1.0]`，output **SCALAR count 5** |
  | ch1 | `target {"node":1,"path":"weights"}`，input `[0,1.0]`，output SCALAR count 4 = `0.0, 0.1, 0.2, 0.3`（key0 `[0,0.1]`、key1 `[0.2,0.3]`） |

* **制作方式**：生成器 `mismatch_len()`；两个 mesh 共用同一份几何（省字节），只改 `targets` 的 accessor 指向。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/mismatch_len.gltf`。
* **验收判据**（`gltf_morph_neg.rs::bad_output_length_drops_only_that_channel`）
  1. `morph_animations.len() == 1`，name `"Mix"`；
  2. 该 clip `tracks.len() == 2`，且两条 track 的 `mesh == 1`（node1 的 B）；
  3. `tracks[0].weights == [0.0, 0.2]`、`tracks[1].weights == [0.1, 0.3]`（按 target 拆分正确）；
  4. `stats.channels_seen == 2`、`channels_kept == 1`、`channels_skipped == 1`、`dropped() == 1`；
  5. 告警恰好一条，**四个字段齐全**：animation 名、node 下标、期望 4、实际 5（用字符串包含断言，禁止只断言「有 warn」）。
* **判别力**：「整条动画丢弃」实现给 `morph_animations.len() == 0` → 判据 1 红；「按 2 截断/补齐」实现给 `tracks.len() == 4` → 判据 2 红。
* **优先级**：P1。

### C-6　`KHR_animation_pointer` → weights

* **目的**：`/nodes/{n}/weights/{t}` 与 `/meshes/{m}/weights/{t}` 两种寻址都产出可用权重轨，且与同动画的 TRS 通道同名同片段（M-08 / G-12）。现状 `gltf_anim.rs:327-329` 把 pointer 通道当「不支持」跳过。
* **覆盖与构造参数**
  * 目标数 **2**；**两个节点引用同一个 mesh**（node0、node1 都 `mesh:0`）——这是 `/meshes/M/weights/t` 必须按「每个引用该 mesh 的节点各产一条」的唯一证伪点。
  * 1 条动画（`"Ptr"`）× **3 条 glTF channel**：1 条 `/nodes/0/weights/0`、1 条 `/meshes/0/weights/1`（导入后按「引用了 mesh 0 的每个节点」展开成 **2 条**）、1 条 node2 的 `translation`（证明同片段里 TRS 与 weights 共存）。
  * 全部采样 2 键 `0 / 1.0`，输出 SCALAR count 2。
* **文件形态**（`pointer_weights.gltf`）

  | 元素 | 取值 |
  |---|---|
  | `extensionsUsed` | `["KHR_animation_pointer"]` |
  | meshes[0] | 1 prim，`targets:[{"POSITION":t0},{"POSITION":t1}]`，`weights:[0,0]` |
  | nodes | `[{"name":"N0","mesh":0},{"name":"N1","mesh":0},{"name":"Pivot"}]` |
  | scene.nodes | `[0,1,2]` |
  | ch0 | `target {"node":0,"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":"/nodes/0/weights/0"}}}`，input `[0,1]`，output `[0.0,1.0]` |
  | ch1 | 同上但 pointer `/meshes/0/weights/1`，output `[1.0,0.0]` |
  | ch2 | `target {"node":2,"path":"translation"}`，input `[0,1]`，output VEC3 `[0,0,0] / [0,1,0]` |

* **制作方式**：生成器 `pointer_weights()`（`path:"pointer"` 会让 `gltf-json` 严格校验失败，正好走 `gltf_strict_repair` 的占位修复路径——与 `AnimationPointerUVs` 同一条路，无需额外开关）。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/pointer_weights.gltf`。
* **验收判据**（`gltf_morph_pointer.rs::pointer_weights_both_addressing`）
  1. `morph_animations.len() == 1`，name `"Ptr"`；
  2. 该 clip 的 morph 通道 **3 条**：(node0,target0)、(node0,target1)、(node1,target1)；每条 `mesh == 0`；
  3. `entry.animations` 里同名的 `"Ptr"` **含 1 条 node2 的 track**（同片段同名字：`set_anim_clip` 一次切全）；
  4. `stats.pointer_channels == 3`、`channels_skipped == 0`、`dropped() == 0`；
  5. 采样 t=0.5：三条通道的权重都是 `0.5`；t=1.0：(node0,target0) 为 `1.0`、(node0,target1) 与 (node1,target1) 为 `0.0`（按上表 `[1.0,0.0]` 的末值）；
  6. 严格修复日志里出现「保留 3 个 KHR_animation_pointer 通道」（数量断言，防「修复器吞掉通道」）。
* **子用例 C-6b（冗余写法优先级）**：`pointer_weights_dup.gltf` —— 同一 `(node0,target0)` 同时有 `path:"weights"` 通道与 pointer。期望：**pointer 胜**，通道总数仍 3（不重复），`channels_skipped == 1`、告警恰好一条（方案 §4.2.5）。
* **判别力**：只认 `/nodes/` 的实现只产 1 条通道 → 判据 2 红；`/meshes/` 只按「第一个引用节点」展开的实现产 2 条（漏掉 (node1,target1)）→ 同样红；把扩展字段当未知扩展丢掉的实现产 0 条 → 判据 1 的 clip 也红。
* **优先级**：P2。

### C-7　morph × skin 顺序 + AABB

* **目的**：顶点路径固定为 **morph → skin**，且 `frame_aabb` 必须含默认权重形变后的包络（M-09 / G-11）。现状顺序对（`shader.wgsl:596-623`）但**无 CPU 参考**；取景盒用静止几何（`SimpleMorph` 会被裁切）。
* **覆盖与构造参数**
  * **1 个 skin、2 个关节节点**（实际只用 1 个：`skin.joints = [1]`，`inverseBindMatrices` 为单位阵，顶点权重全给 joint0）。
  * 关节节点**静态旋转 90°（绕 Z）**——这是让「morph 前 / 后」产生可区分结果的唯一手段：位移沿 +X，若先 morph 再 skin，位移被转成 +Y；若先 skin 再 morph，位移仍是 +X。
  * 1 个 target（`POSITION`，全顶点 `+X 1.0`）；`node.weights = [1.0]`（默认权重非零，用来验 `frame_aabb`）；`mesh.weights = [0.0]`（两者不同，同时锁 M-01 的覆盖语义）。
* **文件形态**（`skin_morph.glb`）

  | 元素 | 取值 |
  |---|---|
  | meshes[0] | 基准四边形（§1.5），`targets:[{"POSITION":+X 1.0 ×4}]`，`weights:[0.0]` |
  | primitives[0].attributes | `{"POSITION":0,"NORMAL":1,"JOINTS_0":8,"WEIGHTS_0":9}` |
  | acc8 JOINTS_0 | VEC4 **5123（UNSIGNED_SHORT）** count 4，全 `(0,0,0,0)` |
  | acc9 WEIGHTS_0 | VEC4 5126 count 4，全 `(1,0,0,0)` |
  | skins[0] | `{"joints":[1],"inverseBindMatrices":10}`；acc10 MAT4 5126 count 1 = 单位阵 |
  | nodes | `[{"name":"SM","mesh":0,"skin":0,"weights":[1.0]},{"name":"Joint","rotation":[0,0,0.7071068,0.7071068]}]` |
  | scene.nodes | `[0,1]` |

* **制作方式**：生成器 `skin_morph()`，输出 `.glb`（含 MAT4 与关节表时 glb 比 base64 干净）。**不要**用 Blender 手工导出：这份夹具的价值在「关节旋转 90° 且位移沿 +X」这个正交设计，DCC 里很容易被自动归一化掉。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/skin_morph.glb`。
* **验收判据**
  1. **导入面**（`gltf_morph_skin.rs::frame_aabb_includes_default_weights`）：
     * `mesh.morph.len() == 1`；
     * `frame_aabb` = `(min [1.0, 0.0, 0.0], max [2.0, 1.0, 0.0])`，逐分量 `< 1e-5`；
     * 与静止盒（`min [0,0,0] / max [1,1,0]`）比较：`frame_aabb.min[0] == 1.0 > 0.0` 且 `max[0] == 2.0 > 1.0`（严格外扩，不是相等）。
  2. **CPU 顺序参考**（同文件内纯数学，不依赖引擎蒙皮求解）：
     顶点 `(1,0,0)`、权重 1.0、关节矩阵 `Rz(90°)`（`invBind` 单位）——
     `morph→skin` 给 `(0,2,0)`；`skin→morph` 给 `(1,1,0)`。
     断言 `|x| < 1e-4`、`|y − 2| < 1e-4`；并**同时**断言 `(|x−1| + |y−1|) > 0.5`（证明另一条路确实不同，判据有分辨力）。
  3. **画面**（`r3e-app/tests/morph_skin_order.rs`，`R3E_VISUAL_REGRESSION=1` 门控，缺 GPU 退出码 2 按跳过、`R3E_VISUAL_STRICT=1` 禁止跳过）：
     夹具目录 `r3e-app/tests/fixtures/morph_skin/`：`scene.json`（相机 `(0,0,7)`、`fov 55`、背景 `[0.02,0.02,0.03,1]`、`assets:[{"path":"../../../../r3e-asset/tests/fixtures/morph/skin_morph.glb"}]`——四个 `..` 回到 `crates/`）+ `w0.rhai`（`morph_set("SM",0,0.0)`）+ `w1.rhai`（`morph_set("SM",0,1.0)`）；
     两张 640×360 截图的「物件像素重心」位移 `Δ=(Δx,Δy)` 必须满足 `|Δx| ≤ 0.15·|Δy|` 且 `|Δy| ≥ 30 px`（y 向下，故 `Δy < 0`）。
     `Δx` 用一个小的 helper 从「与背景通道差 > 6 的像素」求重心，逻辑与 `morph_eight_shapes.rs::object_pixels` 同源。
* **判别力**：若实现为 skin→morph，重心几乎只沿 +X 移动 → `|Δx|` 与 `|Δy|` 同量级，两条断言同时红。若 `frame_aabb` 仍取静止盒 → 判据 1 的 `min[0] == 1.0` 红。
* **优先级**：P2（导入面）/ P3（画面）。

### C-8　`EXT_mesh_gpu_instancing` × morph

* **目的**：实例化网格派生出的**每个**场景节点都被同一条 weights 动画驱动（M-11 / G-18）。现状 `asset_scene.rs:663-688` 的 `mesh_nodes[mesh]` 只指向第一个实例。
* **覆盖与构造参数**：1 个 mesh、**1 个 target**、1 个节点 + `EXT_mesh_gpu_instancing` 的 `TRANSLATION` **count = 3**（`x = −2 / 0 / +2`）；1 条 2 键 LINEAR weights 动画（`[0.0] → [1.0]`）。
* **文件形态**（`instancing_morph.gltf`）

  | 元素 | 取值 |
  |---|---|
  | `extensionsUsed` | `["EXT_mesh_gpu_instancing"]`（**不**写进 `extensionsRequired`，否则严格校验失败走修复路径，徒增变量） |
  | meshes[0] | 基准四边形，`targets:[{"POSITION":+X 0.5 ×4}]`，`weights:[0]`（本夹具只有 1 个 target） |
  | nodes[0] | `{"name":"IM","mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":acc6}}}}` |
  | acc6 | VEC3 5126 count 3：`(-2,0,0) (0,0,0) (2,0,0)` |
  | animations[0] | name `"Wave"`，1 条 weights 通道（node0），input `[0,1.0]`，output SCALAR count **2** = `[0.0, 1.0]` |

* **制作方式**：生成器 `instancing_morph()`（写法照 `SimpleInstancing` 扩展段，只是自建、可控）。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/instancing_morph.gltf`。
* **验收判据**
  1. **导入面**：`entry.meshes[0].instance_trs.len() == 3`，逐个 `position` 为 `(-2,0,0)/(0,0,0)/(2,0,0)`；
  2. **场景面**（`r3e-runtime/tests/morph_instancing.rs`，无 GPU）：用 `spawn_asset_nodes` 装配后
     * 场景里 3 个网格节点，名为 `"IM"`、`"IM#1"`、`"IM#2"`（`unique_name` 口径）；
     * 三个节点各有一条 morph 绑定，`target_count == 1`；
     * 播放 `"Wave"` 并推进到 `t=0.5`：三个节点的权重**都** `== 0.5`（容差 1e-5）；推进到 `t=1.0`：**都** `== 1.0`。片段实例名按现有口径 `<资产名>/Wave`；若不想依赖命名，直接 `clip.sample_all(t)` 后逐节点 `set_morph_weight_by_name` 写回，断言同样成立（但那样验不到 G-18 的绑定路径，**必须**优先用实例播放路径）。
  3. **像素（可选，`r3e-app`）**：`t=0` / `t=1` 两帧的物件像素数比值 > 1.15（三个方块各变宽才可能达到；只驱动一个约 1.04）。
* **判别力**：现状只有 `"IM"` 的权重动，`"IM#1"`/`"IM#2"` 恒为 0 → 判据 2 逐节点断言直接红，且失败信息能指出是哪一个实例没动。
* **优先级**：P3。

### C-9　`KHR_materials_variants` × morph

* **目的**：切变体只换材质，不改形变（M-11 / G-17 目前已支持，需要一条**防回归**的资产，否则以后任何变体改动都可能悄悄重置权重）。
* **覆盖与构造参数**：**2 变体 × 2 target**；两个材质只差 `baseColorFactor`（红 / 蓝），几何完全一致；两个 target 位移互相正交（`+Y 0.5` / `+X 0.5`），便于断言「哪个 target 生效」。
* **文件形态**（`variants_morph.gltf`）

  | 元素 | 取值 |
  |---|---|
  | `extensionsUsed` | `["KHR_materials_variants"]` |
  | 根 `extensions.KHR_materials_variants` | `{"variants":[{"name":"Red"},{"name":"Blue"}]}` |
  | materials | `M0 baseColorFactor [0.8,0.1,0.1,1]`、`M1 [0.1,0.1,0.8,1]`，均 `metallicFactor 0 / roughnessFactor 1` |
  | primitives[0].extensions | `{"KHR_materials_variants":{"mappings":[{"material":0,"variants":[0]},{"material":1,"variants":[1]}]}}` |
  | meshes[0] | 基准四边形，`targets:[{"POSITION":+Y 0.5 ×4},{"POSITION":+X 0.5 ×4}]`，`weights:[0,0]` |
  | nodes[0] | `{"name":"VM","mesh":0}` |

* **制作方式**：生成器 `variants_morph()`。判据主体放 `r3e-runtime/tests/morph_variants.rs`（无 GPU）：`import_gltf` 读夹具后把 `entry.id` 改成固定常量 `AssetId::from_path("test/variants_morph.gltf")`（`AssetEntry.id` 是公开字段，`asset_scene_tests.rs` 就是这么做的），再 `spawn_asset_nodes`——这样变体切换用同一常量寻址，**不受 `resolve_scene_path` 把路径拼成带 `..` 的串这件事影响**（脚本 `select_material_variant(path,name)` 收的是**资产路径**而非节点名，路径对不上就静默 false；这是本条最容易踩的坑）。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/variants_morph.gltf`。
* **验收判据**
  1. **导入面**（`gltf_morph_targets.rs` 或 `gltf_material_variants_import.rs` 旁的新文件）：`entry.material_variants` 名字为 `["Red","Blue"]`；`morph.len() == 2`；
  2. **场景面**（`r3e-runtime/tests/morph_variants.rs`，无 GPU）：
     `scene.set_morph_weight_by_name("VM",0,1.0)` → `morph_weight == 1.0`；`scene.select_material_variant(AssetId::from_path(PATH), "Blue")` → 权重仍 `1.0`、`target_count` 仍 2、`active_shapes()` 逐项不变；再切回 `"Red"` 同样不变；`selected_material_variant(PATH)` 必须分别返回 `"Blue"` / `"Red"`（证明变体**真的切了**，否则「永远 false」也会让权重断言通过）。
  3. **像素（可选，`r3e-app`）**：同一权重下 Red / Blue 两帧
     * 「物件像素包围盒」完全一致（宽高差 ≤ 1 px）——钉几何不动；
     * 物件像素的平均颜色的任一通道差 **> 20**——证明两帧材质确实不同；
     * 探针行 `morph=1/<N>f` 两帧 `N` 相同（`<N> = 4 顶点 × 9 × 2 = 72`）。
     像素侧要做变体切换，脚本里的 `select_material_variant` 必须传**解析后的资产路径**（`resolve_scene_path` 的结果，含 `..`），建议先用 `--dump-asset` 打出实际资产路径再抄进脚本；否则退回第 2 条的场景层判据即可。
* **判别力**：若切变体重建了 primitive/材质并顺手重置权重 → 权重变 0、`morph_instances` 变 0、包围盒缩回 → 逐条红。若变体选择接口返回 false（路径对不上 / 变体名不存在）→ `selected_material_variant` 不是 `"Blue"` → 判据 2 红，不会「两边都没切却通过」。
* **优先级**：P3。

### C-10　>32 目标（截断与计数）

> **B4 之后（2026-12-23）本条的数字口径已过期**：现在 `MAX_MORPH_TARGETS = 64`，40 目标**全保留**
> （`targets_truncated == 0`）；要验截断应造 **72 目标** → `morph.len() == 64` / `targets_truncated == 8`。
> 下面的 32 / 40 构造细节保留为当时的**设计记录**，实际夹具与断言以 §6.1 为准。
> 本条夹具至今未造，降级路径已由 B3-1 的参数化容量用例覆盖（见 §6.1）。

* **目的**：目标数超引擎上限（`MAX_MORPH_TARGETS = 32`）时**按形状截断并逐分量计数**，绝不整网格丢弃（M-02 / G-06）。
* **覆盖与构造参数**
  * 主夹具 **40 个 target**（超 32 八个）：每个 target 只位移 1 个顶点，幅度 `0.01 × (i+1)`，落在顶点 `i % 4` 上 —— 这样「保留的是前 32 个、且下标没前移」可以用单个数（`0.32`）钉死。
  * 1 条 weights 动画：2 键 × 40 目标 = 输出 **count 80**（首帧全 0，末帧 `0.01 × (i+1)`），用来验「通道层面对 40 目标仍能导入、只有形状被截」。
  * 边界夹具 **32 个 target**（不超限）：`targets_truncated` 必须为 0。
* **文件形态**（`forty_targets.gltf`）

  | 元素 | 取值 |
  |---|---|
  | meshes[0].primitives[0].targets | 40 项，第 i 项 = `{"POSITION": acc(10+i)}` |
  | acc(10+i) | VEC3 5126 count 4，仅顶点 `i % 4` 为 `(0, 0.01×(i+1), 0)`，其余 `(0,0,0)` |
  | meshes[0].weights | 不写 |
  | animations[0].name | `"All"` |
  | sampler | input `[0,1.0]`（acc8），LINEAR，output acc9 SCALAR **count 80** |
  | acc9 值 | key0 = 40 个 `0.0`；key1 = `0.01,0.02,…,0.40` |

* **制作方式**：生成器 `forty_targets()`（40 个 accessor 由一个循环产出；单文件约 8–10 KB）。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/forty_targets.gltf`、`thirtytwo_targets.gltf`（同生成器、`n_targets=32`、无动画）。
* **验收判据**（`gltf_morph_capacity.rs::forty_targets_are_truncated_per_shape`）
  1. `mesh.morph.len() == 32`（不是 0、也不是 40）；
  2. 名字仍是 `target0..target31`；
  3. **下标未前移**：`target30` 在顶点 `30%4=2` 上的位移 `y == 0.31`、`target31` 在顶点 `3` 上 `y == 0.32`（`1e-6`）；
  4. `stats`：`targets_seen == 40`、`targets_kept == 32`、`targets_truncated == 8`、`channels_kept == 1`、`pointer_channels == 0`、`dropped() == 8`；
  5. 告警**恰好一条**，含 mesh 名与 `40` / `32` 两个数字；
  6. 动画：`morph_animations.len() == 1`，`tracks.len() == 32`（不是 8、不是 40）；`tracks[31].weights == [0.0, 0.32]`；
  7. 边界夹具 `thirtytwo_targets.gltf`：`morph.len() == 32`、`targets_truncated == 0`、`dropped() == 0`、**零条** morph 告警。
* **判别力**：现状 `gltf_morph.rs:37-42` 已截断到 32 但**没有计数**（`dropped() == 8` 红，或字段不存在直接编译失败）；「整网格丢弃」实现给 `morph.len() == 0`；「按尾部重排」实现给 `target31` 读到 `0.32` 之外的值。边界夹具则堵「把 32 也当成超限」的 off-by-one。
* **优先级**：P0（这是 G-01 之外唯一能把「任意目标数」判红的正面判据）。
* **可选交叉验证**：`three.js/facecap.glb`（52 目标）→ `targets_truncated == 20`；**许可未确认前只在本机临时跑，不写进测试、不入库**（方案 §7.3）。

### C-11　实例表恰好 4097

* **目的**：形变实例表容量 4096 满时，**优先级为「权重非零者优先」**、溢出**计数 + 一次告警**，且不许静默（M-10 / G-16）。
* **覆盖与构造参数（「恰好 4097 个」的构成）**
  * 1 个 mesh（`"I4"`，基准四边形，2 个 target：`+X 1.0`、`+Y 1.0`），**1 个节点** + `EXT_mesh_gpu_instancing` 的 `TRANSLATION` **count = 4097**（`x = (i − 2048) × 0.002`，即 `−4.096 … +4.096`，全部在相机视野内且互不裁掉）。
  * 派生实例名依次为 `"I4"`、`"I4#1"` … `"I4#4096"`（`unique_name` 口径，序号从 1 起）——「最后登记的那个」＝ `"I4#4096"`。
  * 四个脚本（同一份 `scene.json`，只换脚本）：
    * `overflow_none.rhai`：不设任何权重；
    * `overflow_one.rhai`：只 `morph_set("I4#4096", 0, 1.0)`；
    * `overflow_all.rhai`：`morph_set("I4", 0, 1.0);` 再 `for (i in 1..4097) { morph_set("I4#" + i, 0, 1.0); }`（共 4097 个非零）；
    * `overflow_all_but_last.rhai`：同上但循环到 `1..4096`（**恰好 4096 个非零**）。
* **文件形态**（`inst_4097.glb`）

  | 元素 | 取值 |
  |---|---|
  | meshes[0] | 基准四边形，`targets:[{"POSITION":+X 1.0},{"POSITION":+Y 1.0}]`，`weights:[0,0]` |
  | nodes[0] | `{"name":"I4","mesh":0,"extensions":{"EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":acc6}}}}` |
  | acc6 | VEC3 5126 **count 4097**，`x=(i−2048)×0.002`，`y=z=0` |
  | 二进制 | 4097 × 12 B = 49,164 B（整个 `.glb` ≈ 50 KB） |

* **制作方式**：生成器 `inst_4097()`，**输出 `.glb`**（见 §1.1 的理由）。场景夹具：`r3e-app/tests/fixtures/morph_overflow/scene.json` + 上面 4 个 `.rhai`，`assets:[{"path":"../../../../r3e-asset/tests/fixtures/morph/inst_4097.glb"}]`，相机 `(0,0,7)`、`fov 55`、`window-size 640x360`、`--capture-after 4`、`--fixed-dt 0.01666667`。
* **放置与命名**：`crates/r3e-asset/tests/fixtures/morph/inst_4097.glb`；脚本与场景在 `crates/r3e-app/tests/fixtures/morph_overflow/`。
* **验收判据**（`r3e-app/tests/morph_overflow.rs`，门控同上；探针行取自 `app_capture.rs` 的 `morph={}/{}f …`，`overflow=` 为 P4 新增字段）

  | 用例 | 脚本 | `morph=` 实例数 | `overflow=` | 其它 |
  |---|---|---|---|---|
  | A | `overflow_all.rhai` | **4096** | **1** | 告警恰好 1 条，含 `4096` 与被挤掉的实例名 `I4#4096` |
  | B | `overflow_all_but_last.rhai` | **4096** | **0** | 零条溢出告警（证明容量正好 4096，不是 4095/4097） |
  | C | `overflow_one.rhai` | **1** | **0** | 画面：单个方块沿 +Y 抬起 → 物件包围盒高度比 `none` 帧增加 ≥ 30 px |
  | D | `overflow_none.rhai` | **0** | **0** | 物件像素数 ≥ 2000（夹具真被画出来了，否则 C 的「变高」无从比较） |

  * A 与 B 的对比就是「第 4097 个被挤掉」的可执行证明：多一个非零实例 → 溢出 1；少一个 → 溢出 0。
  * 若 P4 不愿在告警里带节点名，退化判据：给 `render::instancing` 的登记逻辑加一个可测的纯函数返回值（被丢弃的 `NodeId` 列表），断言其长度 1 且为 `"I4#4096"` 对应的节点。
  * **口径必须在 P4 拍板并写进代码注释**：`morph_instance_overflow` 统计的是「**权重非零**但没拿到名额的实例数」（据此 A=1、C=0）；若选择「凡是 `morph_count>0` 就占名额」，则 D 会变成 `overflow` 有值——两种口径只能选一种，测试按拍板结果写死，**不许两条都放过**。
* **判别力**：现状 `instancing.rs:592-599` 超限静默把 `morph_count` 归 0，既无 `overflow` 字段也无告警 → 判据 A 的 `overflow == 1` 与「告警恰好一条」双红；而 `morph=4096` 会**先**绿（现状也报 4096 左右），所以**只断言 `morph=` 会漏掉这个缺陷**——这正是本条必须同时断言 `overflow=` 的理由。
* **优先级**：P4。

---

## 3. 依赖顺序与门

| 顺序 | 夹具 | 因为 |
|---|---|---|
| 1 | C-10、C-1、C-2 | 判据先行：能在 P0 阶段就把 G-01/G-02/G-03 判红（用例先 `#[ignore]`，P2 解锁） |
| 2 | C-3、C-4、C-5 | P2 改导入（拆 `gltf_morph_anim.rs` / `gltf_morph_stats.rs`）时的门 |
| 3 | C-6、C-7 | pointer 新文件与 `frame_aabb` 都在 P2；C-7 的画面上到 P3 |
| 4 | C-8、C-9 | 依赖 P3 的片段选择与 `node_instances` 收敛 |
| 5 | C-11 | 依赖 P4 的 `RenderStats::morph_instance_overflow` |

* 每个夹具入库前先跑一次「修前应红」，把失败断言原文记进实施归档（方案 §6.3 的假绿登记表要求）。
* 新增测试后：`cargo xtask check-tests` → 回写 `xtask/tests_baseline.json`（`r3e-asset` 79 + 本批、`r3e-runtime` 89 + 本批、`r3e-app` 11 + 本批）→ `cargo xtask verify`。
* 夹具合计 **16 个资产文件**（14 `.gltf` + 2 `.glb`）：11 条主夹具 + 4 个子用例（`cubic_missing_tangent` / `partial_channels_3_quant` / `pointer_weights_dup` / `thirtytwo_targets`）+ 1 个只作反向对照的 `cubic_swapped_tangent`（进目录、由 `--check` 认领，不被测试用例读取）。单件最大约 50 KB（C-11），其余 3–12 KB。

---

## 4. 这些不属 C 类：已由现成资产覆盖，别重复造

写清单时最容易犯的错是「顺手把 sparse / 量化 / Draco 也自建一遍」。这三类已有确定来源，C 类不重复：

| 能力点 | 现成资产 | 要断言的具体参数 |
|---|---|---|
| sparse accessor（sparse-only 增量） | `SuzanneMorphSparse`（`glTF-Sample-Models` 2.0，82,568 B，无 SPDX 声明→仅本地；**不在** `glTF-Sample-Assets`，该仓 404） | target accessor **无 `bufferView`**、`count = 1968`、`sparse.count = 208`；默认权重 0，必须 `morph_set(...,1.0)` 才看得见。**注意**：它全 F32 → 走 `gltf` crate reader，修前即绿，只作回归锚点；自写解码的 sparse 缺口由 `sparse_quant_1.gltf`（sparse-only + SHORT）判别 |
| 量化（基形与增量异型） | `AnimatedMorphCube/glTF-Quantized` | 基形 POSITION `5123`(ushort)、增量 POSITION `5122`(short)，bin 1,700 B；与 f32 版逐值差 0 |
| 量化（混合通道类型，自写解码分支） | — | 由 **C-3q** 覆盖（见 C-3 子用例） |
| Draco × morph | `MorphPrimitivesTest/glTF-Draco` | targets 不走 Draco（指向普通 bufferView），形状仍被导入 |
| meshopt × morph | `facecap.glb`（同时带量化）或 `gltfpack -c` 自造变体 | 形状增量与未压缩版逐值相等 |
| 部分 target 缺 NORMAL/TANGENT | **无** | **C-3** |
| morph + skin | **无** | **C-7** |
| pointer → weights | **无**（Sample-Assets 的 pointer 资产分别指材质色 / UV / 可见性 / 灯光参数） | **C-6** |
| 变体 / 实例化交叉 | **无** | **C-8 / C-9** |
| >32 目标 | `facecap.glb`（52，许可待确认） | **C-10**（许可未确认前只能本机临时验证） |

---

## 5. 完成定义（这一批做完的样子）

1. `scripts/gen_morph_fixtures.py` 存在，`--check` 通过；
2. `crates/r3e-asset/tests/fixtures/morph/` 下 16 个资产文件齐全（见 §3 末条），`r3e-app` 侧场景目录至少 2 套（`morph_skin/`、`morph_overflow/`；像素版变体用例可选）齐全；
3. §2 每条列出的测试文件存在，用例与判据一一对应（文件头注释按 `C-x` 标注来源）；
4. 每条都有一份「修前应红」记录（断言原文 + 失败输出）与「修后数字」，贴在实施归档里；
5. `cargo xtask verify` 全绿、`xtask/tests_baseline.json` 已按 crate 回写、`cargo xtask doc-gate` 通过；
6. 真窗口类（C-7 画面 / C-9 像素 / C-11 全部）在 `R3E_VISUAL_STRICT=1` 下**不许跳过**，无 GPU 作业显式标注「本作业不覆盖」，不默认通过。

---

## 6. 实施状态（2026-12-22，P1 批次）

| # | 状态 | 落点 | 修前 → 修后 |
|---|---|---|---|
| C-3 | ✅ 已落地 | `gltf_morph_targets.rs::partial_target_channels_stay_zero` + `partial_channels_3.gltf` | G-08 在 P0 已支持「缺通道贡献 0」，本条**修前即绿**（回归守卫，不是缺陷判据）；新增的是「逐 target 只带一种通道 + CPU `apply` 单权重」这两层 |
| C-3q | ✅ 已落地（**无 `#[ignore]`**） | `gltf_morph_targets.rs::quantized_target_position_is_dequantized` + `partial_channels_3_quant.gltf` | 清单原判「修前必红」**不成立**：基形 f32 → 落回 gltf reader，reader 对 `KHR_mesh_quantization` 的 target accessor 反量化正确（0.500015 ± 1e-3 通过）。已转正；G-14 的剩余风险面见方案 §12.3-8 |
| C-4 | ✅ 已落地 | `gltf_morph_targets.rs::primitive_target_mismatch_pads_and_counts` + `prim_pad_1x2.gltf` | P0 的 `record_padded` 已按 max 补 0；本条把判据钉到「6 顶点 / t1 前 3 个补 0 后 3 个 0.25 / `primitives_padded==1` / 唯一一条告警含 `primitives=2`、`targets=1/2`」 |
| C-5 | ✅ 已落地 | `gltf_morph_neg.rs::bad_output_length_drops_only_that_channel` + `mismatch_len.gltf` | 告警条数 **2 → 1**（逐通道 `log::warn!` 删除，明细进 `stats.notes`，只留 `warn_if_dropped` 一条，含 animation/node/期望/实际）；通道计数 1 丢 1 留不变 |
| C-6 | ✅ 已落地（2026-12-22，P2） | `gltf_morph_pointer.rs::pointer_weights_both_addressing` + `pointer_weights.gltf` | 修前 `morph_animations=[]` / `pointer_channels=0` → 修后 1 条片段 / 2 条按节点聚合的通道（node0、node1 各 2 个 target 行）/ `pointer_channels=3`。**与清单原文的偏差**：pointer 的 target 必须省掉 `node`（写了会报 `path: Invalid value`，不进修复白名单）；`MorphChannel` 按节点聚合，故断言 2 条通道而非 3 条；`mesh` 是本仓 MeshAsset 下标（0/1），不是 glTF mesh 下标 |
| C-6b | ✅ 已落地（2026-12-22，P2） | `gltf_morph_pointer.rs::pointer_wins_over_weights_and_warns_once` + `pointer_weights_dup.gltf` | pointer 覆盖 node0 的全部 target → 整条 weights 通道丢弃：`channels_seen/kept/skipped = 3/2/1`、`dropped=1`、morph 告警恰好 1 条；t=1.0 时 node0 为 `[1,0]`（若 weights 胜出会是 `[0,0]`，判别力就在这个值） |
| C-7（导入面） | ✅ 已落地（2026-12-22，P2 第二批） | `gltf_morph_skin.rs::skin_morph_frame_aabb_matches_cpu_recompute` + `skin_morph.gltf`；画面侧顺序由 `r3e-render/tests/morph_shader_parity.rs::morph_runs_before_skin` 静态断言 | 取景盒修前不存在（取景只有静止盒 `(0,0,0)-(1,1,0)`）→ 修后 `(0,0,0)-(1,2,0)`（手算值：target 把顶点 0 抬 2.0，越过其余 y=1 的顶点），并与 CPU `MorphSet::apply` 重算逐轴一致。**偏差**：清单写 `skin_morph.glb`，实际落 `.gltf`（生成器只产嵌入 base64 的 `.gltf`）；GPU 逐顶点比对本轮不做，改为 dump 行 + CPU 重算 + 着色器文本顺序三层判据 |
| G-13 判别（不属 C 类） | ✅ 已落地（2026-12-22，P2 第二批） | `gltf_morph_sparse.rs::sparse_only_quantized_target_is_decoded` + `sparse_quant_1.gltf`；`gltf_f64.rs::sparse_only_f64_accessor_is_overlaid`（内联 JSON） | 修前 `target.positions` 长度 **0**（形状在、数据全丢）/ f64 侧 `contains(0)==false` → 修后逐值 `0 / ±16384/32767`、法线只覆盖 v2。`SuzanneMorphSparse` 的用例（缺资产 **panic**）是回归锚点：它全 F32、走 reader，**修前即绿**，做不了红→绿判据（见方案 §14.3-3） |
| G-14 判别（不属 C 类） | ✅ 已落地（2026-12-22，P2 第二批） | `gltf_morph_targets.rs::mixed_channel_types_route_to_raw_decode` + `mixed_types_1.gltf` | 修前 `gltf` crate reader panic（`assertion failed: left == right (left: 12, right: 6)`，VEC3 SHORT 按 12 字节迭代）→ 修后 t0 法线 / t1 切线各 `+0.500015`，缺的通道保持空、`dropped=0` |

生成器：`scripts/gen_morph_fixtures.py`（`--check` 逐字节、缺文件非 0、`asset.generator` 认领）。C-1 / C-2 仍按方案 §11.4 的决策留在测试里拼 `.glb`；C-6 / C-6b 已随 P2（pointer→weights）落地；C-7 及以后属 P2 剩余 / P3+，未动。

---

## 6.1 状态更新（2026-12-23，B1 ~ B5 之后）

> 本节只登记**状态变化**，逐条构造细节仍以上面 §2 为准。执行记录见方案
> `morph能力完整化方案.md` §15.10 ~ §15.13；**基线重冻未做**（等用户确认，`snapshot/` 未动）。

### B1 ~ B4 的实测结论（与夹具相关的部分）

| 批 | 结论 | 对本清单的影响 |
|---|---|---|
| B1（片段选择 + 播放控制） | 四个官方 morph 资产 R1 **61 项逐字节一致**（11 份是逐片段 GIF） | 不需要新夹具：片段语义的判据落在 `asset_scene_morph_tests::*`（weights-only 资产、`stop_anim` 冻结、空名不解析） |
| B2（写回按 `channel.node` 直连） | 60 帧全部目标权重 `to_bits` 逐位等价；稳态 **0 分配**；写回条数 = 采样条数 | `skin_morph.gltf`（C-7）仍够用；实例化语义由 `node_writeback_is_bit_identical_to_mesh_mapping` 覆盖 |
| B3-1（形变表按形状部分登记） | 容量 100 / stride 36 / 3 形状 → `count 2`、表长 `72`、丢弃 `1`；容量 107 已占 72 → room 0 | **替代了 C-10 的截断判据**：参数化容量不需要资产 |
| B3-2（实例表溢出 + 每帧写前缀） | 容量 2 / 3 个非零 → `overflow 1`；4096 零权重 + 1 非零 → `overflow 0` | **替代了 C-11 的溢出判据**：`morph_alloc::reserve` 纯函数 |
| B4（32 → 64 槽） | `MORPH_WEIGHT_GROUPS 16` / `MAX_MORPH_TARGETS 64` / 槽容量 64；`InstanceRaw` 仍 96 B；6 个金标场景哈希不变；R1 再跑仍 61 项一致 | **C-10 的期望数字作废**：40 目标不再是「截断 8」，详见下条 |

### C-10（>32 目标截断）与 C-11（实例表 4097）：未造，但已被参数化容量判据覆盖

| # | 状态 | 覆盖方式（可执行） | 仍未覆盖的部分 |
|---|---|---|---|
| C-10 | ⛔ **未造夹具**；降级路径已被覆盖 | **B3-1**：`MeshCache::register_morph_with(data, limit)` 把容量做成参数，`r3e-render` 三条用例用 100 / 107 的纯算术钉住「装得下 k 个就装 k 个、`count` 写 k、丢弃计数、表不扩容」；**B4**：`r3e-core/tests/morph_capacity.rs` 用字面量钉住 16 组 / 64 槽 / 64 上限 | 没有资产级证据证明「72 目标的通道仍能导入、只有形状被截」；但导入期截断（`gltf_morph.rs`）与运行期登记是两条独立路径，前者已由 C-1 / C-3 的通道用例覆盖 |
| C-11 | ⛔ **未造夹具**；降级路径已被覆盖 | **B3-2**：`renderer/morph_alloc.rs` 的 `reserve(used, capacity, has_nonzero)` —— 容量 2 / 3 个非零 → `overflow == 1` 且第 3 个 `offset == None`；4096 个零权重 + 1 个非零 → `overflow == 0`；口径「权重非零才占名额」写进文本契约 | 缺「真 4096 实例 + 第 4097 个被挤掉」的端到端探针（`morph=` / `overflow=` 四脚本）；字段 `RenderStats::morph_instance_overflow` 已在 B3-2 落地 |

**C-10 的数字口径已随 B4 变更，造夹具时按新口径写死，别照抄 §2 的 C-10 原文**：

* 40 目标：`morph.len() == 40`、`targets_truncated == 0`（旧文「截断到 32 / truncated 8」只适用于 32 槽时代）；
* 要验截断应造 **72 目标**：`morph.len() == 64`、`targets_truncated == 8`、`dropped() == 8`；
* 两条都写死数字，**禁止**「跟随 `MAX_MORPH_TARGETS`」——那会让判据与实现一起错（方案 §15.6 P4-4c 同一口径）。

