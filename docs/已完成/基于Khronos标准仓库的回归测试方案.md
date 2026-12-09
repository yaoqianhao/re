# 基于 Khronos 标准仓库的回归测试方案

> 日期：2026-12-09
> 目标：利用 `glTF-Sample-Assets` + `glTF-Sample-Viewer/Renderer`，让引擎按标准仓库
> 通过**对比效果图**验证渲染效果。
> 性质：方案（L1/L3 已实施，见 `L1引擎自回归实施归档.md` / `L3特性覆盖回归实施归档.md`；L2 跨渲染器视觉对齐仍未实施）

## 1. 调研结论：三个仓库现成能力

### 1.1 glTF-Sample-Assets（素材 + 参考图）

- 154 模型 / 2618 文件，每模型提供 `glTF` / `glTF-Binary` / `glTF-Draco` 等变体；
- **每个模型自带 `screenshot/` 目录，共 462 张参考图**（jpg），如
  `Models/ClearCoatCarPaint/screenshot/screenshot_large.jpg`；
- 这是 Khronos 官方认可的"该模型应该长什么样"的视觉基准。

### 1.2 glTF-Sample-Renderer（官方渲染器 + 回归框架）

- WebGL2 / GLSL ES 3.00 渲染核心，支持 glTF 2.0/2.1 全扩展；
- **自带完整回归框架**（`tests/regression/`）：
  - `assets.lock.json` 把样例资产与环境贴图（`glTF-Sample-Environments` 的
    `Cannon_Exterior.hdr`）**钉到固定 commit**，避免资产更新被误判为渲染回归；
  - `run.js --baseline` / `--compare`：headless Chromium 逐模型渲染；
  - `compare.js`：用 `pixelmatch` 逐像素比（threshold=0.1，max-diff-ratio=0.001）；
  - 输出 `regression/renderings/<model>/t00000ms.{baseline,candidate,diff}.png` + `summary.json`；
  - **关键**：baseline 与 candidate 由**同机同 GPU 的同一渲染器**产出，图片不入库。

### 1.3 当前引擎（r3e）

- 已有无人值守截图：`--capture-frame <png> --capture-after <n>`，跑到第 N 帧落盘退出；
- 已支持 HDR equirect 环境贴图（`environment_map.equirect`）；
- glTF 导入链路已打通 PBR 扩展（前几轮实施成果）。

## 2. 核心设计判断：不能照搬官方的逐像素对比

官方的 baseline/compare 是**同一渲染器前后版本**的回归（WebGL2 vs WebGL2）。
我们要对比的是 **wgpu 原生引擎 vs WebGL2 官方渲染器**，两者在：
- 色彩管理（tone mapping：官方用 Khronos PBR Neutral）
- 环境光（官方 Cannon_Exterior.hdr，引擎目前是 g4_*.hdr）
- 相机（官方"fit to scene"默认视角）
- 采样/过滤/精度

上都不同，**逐像素必然不一致**。直接套 `threshold=0.1 / max-diff-ratio=0.001` 会全红。

因此方案分三层，各司其职：

| 层 | 比什么 | 基准来源 | 判定方式 |
|---|---|---|---|
| L1 引擎自回归 | 引擎当前 vs 引擎基线 | 引擎自己产出的 baseline | pixelmatch 逐像素（严格） |
| L2 跨渲染器视觉对齐 | 引擎 vs 官方参考图 | 样例自带 screenshot / 官方渲染器产物 | 结构/色彩/特征指标（宽松） |
| L3 特性覆盖 | 扩展是否真的生效 | 官方样例的模型清单 | 开关 A/B 差异检测 |

## 3. 三层方案细节

### L1：引擎自回归（严格，防回归主力）

借鉴官方 `assets.lock.json` + `run.js --baseline/--compare` 的思路，但渲染端换成引擎：

| 组件 | 实现 |
|---|---|
| 资产锁 | 新增 `tests/regression/assets.lock.json`，钉住 sample-assets 固定 commit；模型清单（先选 PBR 相关的 20~30 个） |
| 场景生成 | 从模型清单**自动生成**场景 JSON：引用 `asset:<glb路径>#0` + CLI `--asset` 预加载（前轮已验证此方式可用）；固定相机/环境/光照 |
| baseline | 跑引擎 `--capture-frame`，产出 `regression/engine/<model>.baseline.png`，入库或按 commit 缓存 |
| compare | 同机重跑产 `.candidate.png`，用 Rust 侧 PNG 解码 + 像素比（可复用官方 `pixelmatch` 算法思路，或用 `image` crate 自己做） |
| 判定 | threshold + max-diff-ratio（沿用官方默认值 0.1 / 0.001） |

**这是最有价值的一层**：能真正防住引擎自己的改动回归。

### L2：跨渲染器视觉对齐（宽松，验证"像不像"）

用样例自带 `screenshot/*.jpg`（462 张）或官方渲染器产物作为视觉基准：

| 指标 | 做法 | 意义 |
|---|---|---|
| 结构相似度 | SSIM 或下采样后 MAE（如下采样到 64×36） | 验证"形状/构图对不对" |
| 色彩分布 | 直方图 / 平均色 / 主色距离 | 验证"色调对不对" |
| 特征存在性 | 高光区域亮度、透射区背景可见度、绒感边缘亮度 | 验证"效果有没有" |

- 阈值需**逐模型校准**（先跑一轮记录基线值，作为 golden metrics）；
- 不要求逐像素一致，只要求指标在容差内；
- 可用官方渲染器现成工具**先产出同相机同环境的参考图**：用 `run.js --baseline` 得到 WebGL2 渲染结果，再让引擎对齐相机/环境（见 L2 前置）。

**L2 前置：环境对齐**。要把官方的 `Cannon_Exterior.hdr` 纳入引擎资源（首次需下载，
`assets.lock.json` 已给出精确的 glTF-Sample-Environments commit），并把引擎场景的
tone mapping 设为 Khronos PBR Neutral 或记录差异。这样跨渲染器对比才有意义。

### L3：特性覆盖与开关 A/B（验证扩展真的生效）

对每个 PBR 扩展，构造"开/关"两版场景，对比引擎自己产出的两张图：

| 扩展 | 样例模型 | A/B 开关 |
|---|---|---|
| clearcoat | ClearCoatCarPaint | `extras.clearcoat` 1 vs 0 |
| transmission | TransmissionTest | `extras.transmission` 1 vs 0 |
| anisotropy | AnisotropyBarnLamp | `extras.anisotropy` 1 vs 0 |
| sheen | SheenChair | `extras.sheen` 1 vs 0 |
| thickness+attenuation | TransmissionRoughnessTest | attenuation 白 vs 红 |

- A/B 差异像素数 > 阈值 → 特性生效；
- 这层不依赖官方渲染器，纯引擎自证，最能说明"接入是否成功"。

## 4. 工具链落地建议

### 4.1 复用 vs 自研

| 组件 | 建议 | 理由 |
|---|---|---|
| 资产 pin / 模型清单 | **直接复用**官方 `assets.lock.json` 格式与模型索引 | 稳定、已被官方验证 |
| 官方渲染器 baseline | **可复用** `run.js --baseline` 产参考图 | 省得自己实现 WebGL 渲染 |
| 引擎截图 | **用现有** `--capture-frame` | 已验证可用 |
| 像素对比 | Rust 侧用 `image` crate 实现（或复用官方 `compare.js` 作为外部工具） | Rust 侧可进 `cargo test`；外部工具灵活 |
| 场景生成 | 自研小工具（模型清单 → 场景 JSON） | 引擎场景格式特有 |

### 4.2 建议的目录结构

```
tests/regression/
  assets.lock.json          # 钉住 sample-assets / environments commit
  model_index.json          # 选入的模型 + 预期扩展 + 视觉指标基线
  scenes/<model>.json       # 自动生成的引擎场景
  run.js                    # 可选：调用官方渲染器产参考图
  baseline/<model>.png      # 引擎基线（L1）
  candidate/<model>.png     # 本次产物
  diff/<model>.png          # 差异图
  summary.json              # 汇总
```

### 4.3 执行方式

```bash
# 首次/更新基线
cargo run -p r3e-cli -- regression --baseline --models ClearCoatCarPaint,...

# 日常回归（CI）
cargo run -p r3e-cli -- regression --compare --models ClearCoatCarPaint,...
# 退出码 1 = 有任何模型失败
```

## 5. 优先级与工作量

| 层 | 价值 | 工作量 | 建议顺序 |
|---|---|---|---|
| L3 特性 A/B | 高（验证接入） | 小 | 1（先做，立即见效） |
| L1 引擎自回归 | 高（防回归） | 中 | 2 |
| L2 跨渲染器视觉对齐 | 中（对标官方） | 中高（需环境对齐 + 指标校准） | 3 |

## 6. 结论

- 三个仓库提供了**素材、参考图、官方回归框架**三件现成资产；
- 官方的逐像素 baseline/compare 只适用于同渲染器前后对比，**跨渲染器要改成三层**：
  引擎自回归（严格）、跨渲染器视觉对齐（宽松指标）、特性 A/B（自证）；
- 落地时应先做 L3（快），再做 L1（防回归主力），最后视需要做 L2（对标官方）。
