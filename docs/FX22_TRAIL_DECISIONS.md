# FX-22 单粒子拖尾：实施前决策（阶段 3 T5）

> 依据：路线图阶段 3 第 2 条「FX-22 实施前决定死亡后尾迹行为并测试暂停、Clear、多粒子隔离」；拓扑图 RND-V5「单粒子历史位置」。
> 决策日期：2026-12-04。本文是行为契约：实现与验收都以这里的口径为准。

---

## 0. 现状盘点（决策的约束输入）

| 事实 | 对拖尾的含义 |
|---|---|
| 引擎 GPU 粒子白名单（决策时）只支持 sprite 渲染器；FX-22 落地后白名单为 sprite + trail 两种 kind，GPU 路径遇到 trail 渲染器显式报错（`GPU trail renderers are not supported`） | GPU 路径出不了「连续丝带」——除非新增 ribbon/line 渲染器（大工程）；拖尾固定走 CPU 轨迹 |
| CPU 路径：`ParticleSprite { position, size, color }` 逐帧推送，engine 侧画软圆点 | CPU 路径同样只有点 |
| 粒子库 `Particle` 结构**无历史位置字段**（position/velocity/color/size/age/life/alive/emitter_index/…） | 历史缓冲须新增 |
| 粒子库已有 `WeaponTrail`（**编辑器预览专用**，`the runtime does not simulate weapon trails`）：双端点采样、lifetime/sample_interval/min_distance/max_samples/width 曲线/color 渐变 | **字段设计可复用**（尤其 max_samples 预算与 width/color over life），但它是双端点条带预览，不是单粒子历史轨迹 |
| 引擎 `--time-scale` + `step_frame` + 脚本粒子控制（T2/T2b）已就绪 | 暂停/单步/循环的验收手段齐全 |

**结论：拖尾在引擎侧实现为「轨迹采样器 + sprite 化渲染」——历史位置按固定间隔采样成一系列小 sprite（宽度→size 曲线、年龄→color/alpha 渐变），用现有 GPU/CPU sprite 管线渲染。** 这是效果可验收的最短路径；真正的 ribbon/line renderer（连续三角带）留作后续增强（决策 §5）。

> **2026-12-06 补充（`mixed` 后端，丝雾共存）**：上表「GPU 路径遇到 trail 显式报错」的契约不变，但实例级后端不再是全局一刀切——引擎新增 `--particle-backend mixed`，按 RON 中每个 emitter 的 `track` 分流：CPU 轨道继续采样 trail 丝带，GPU 轨道只跑 sprite 软粒子（纹理 + soft_particle），两条路径在同一实例同帧更新。验收样例：`assets/quality/stage3/fx21a_mixed_filament_fog.ron`；加载命令：`bash scripts/test_particle_ron.sh <ron> -p mixed -n 330 -b`。

## 1. 决策一：粒子死亡后尾迹行为

**选项**：
- A. 立即消失——粒子死，轨迹整条随灭（实现最简，但观感突兀：移动粒子停住/死亡时轨迹「啪」地没了）
- B. **继续淡出（尾迹独立余寿）**——粒子死亡后，已采样的历史段继续按「年龄→alpha」曲线衰减，直到最老样本超龄才整条消失（标准游戏做法，视觉连续）

**决定：B（继续淡出）。** 规则细则：
1. 每个样本记录**采样时刻**（非粒子出生时刻）；样本寿命 = `trail_lifetime`（独立于粒子 life）。
2. 粒子死亡：**停止采样**，已有样本按正常年龄衰减淡出，最老样本到期后回收整条轨迹。
3. 粒子被 `destroy_particle`（实例销毁）：轨迹随实例销毁**立即消失**——实例级资源由实例拥有（暂停/Clear 口径见 §3）。
4. 尾部渐隐：最老样本 alpha→0（color 渐变的尾端），天然形成「尾巴逐渐缩短」的观感。

## 2. 决策二：空间、采样与预算

| 项 | 决定 | 理由 |
|---|---|---|
| **空间** | **世界空间**——采样的是粒子世界位置，轨迹留在世界不随粒子 emitter 变换飘移（与 FX-14 刀光同口径） | 拓扑图对拖尾类的通用要求 |
| **采样方式** | 时间间隔 + 距离双条件：距上一样本移动 ≥ `min_distance` **或** 距上次采样 ≥ `sample_interval` 才记新样本；静止不记（避免原地堆样本） | `WeaponTrail` 同款双条件 |
| **缓冲结构** | 每粒子环形缓冲（`VecDeque<Sample>`，Sample = pos + age），按序号复用 | 单粒子语义：一条轨迹一个环 |
| **点数预算** | `max_samples` 上限（缺省 64；环形覆盖最老样本）。引擎总预算 = max_samples × 拖尾粒子数，超出的粒子不拖尾并告警一次 | 防止大量拖尾粒子爆 sprite 预算 |
| **sprite 预算** | 拖尾 sprite 与普通 sprite 走同一 `ParticleSprite` 通道，计入实例 capacity 口径 | 不新增渲染通道 |
| **宽度** | 样本 size = 粒子 size × `width_over_age(age_norm)` 曲线（头宽尾细） | 参照 WeaponTrail.width |
| **颜色** | 样本 color = 粒子 color × `color_over_age(age_norm)` 渐变（尾端 alpha→0） | 参照 WeaponTrail.color |

## 3. 决策三：暂停 / Clear / 多粒子隔离（验收规则）

| 场景 | 行为 |
|---|---|
| **粒子暂停**（实例 `set_paused`） | 模拟冻结 → 不采样、样本年龄不增长（轨迹完全静止）；恢复后继续 |
| **全局暂停**（`pause_simulation`） | 同上——仿真 dt 停，轨迹静止 |
| **`step_frame` 单步** | 推进一帧：采样与老化都走一步（确定性逐帧观察） |
| **粒子死亡** | §1 决策 B：停止采样，样本独立淡出 |
| **实例销毁**（`destroy_particle`） | 轨迹随实例**立即消失** |
| **多粒子隔离** | 每粒子独立轨迹（按粒子身份=emitter_index 内的持久 `random_seed` 区分）；**轨迹互不连接**——相邻粒子的样本绝不合并成一条线 |
| **转向** | 轨迹跟随历史位置自然拐弯（世界空间采样天然正确）；急转时不平滑（忠实于历史，不做平滑——那是「假轨迹」） |
| **粒子重生**（如循环 spawn） | 新粒子 = 新轨迹（无历史继承） |

## 4. 资产 schema（trail 是一等 renderer kind）

拖尾不再是 sprite 渲染器的 `particle_trail` 附属字段，而是与 sprite/mesh/ribbon/light 并列的独立 renderer kind（`kind: "trail"`）。trail 字段组全部落在该渲染器上，缺省值与 §2 决策口径一致：

```ron
renderers: [
    (id: "comet-body", kind: "sprite", enabled: true),   // 粒子本体
    (
        id: "comet-trail", kind: "trail", enabled: true, // 拖尾：独立渲染器
        trail_lifetime: 1.4,          // 样本寿命（秒），缺省 1.2
        trail_sample_interval: 0.016, // 最小采样间隔（秒），缺省 0.03
        trail_min_distance: 0.04,     // 最小采样位移（世界单位），缺省 0.05
        trail_max_samples: 128,       // 每粒子环形缓冲上限（1..=4096），缺省 64
        trail_width_curve: (          // age_norm → size 倍率（头宽尾细）
            points: [(time: 0.0, value: 0.9), (time: 1.0, value: 0.05)],
        ),
        trail_color_gradient: (       // age_norm → RGBA（尾端 alpha→0）；absolute_channels 语义同 color_gradient
            points: [(time: 0.0, color: (1.0, 0.9, 0.5, 0.85)), (time: 1.0, color: (0.9, 0.15, 0.05, 0.0))],
            absolute_channels: true,
        ),
    ),
],
```

**旧资产兼容（只进不出）**：旧格式挂在 sprite 渲染器上的 `particle_trail: Some(...)` 仍可加载——反序列化时自动拆分为 `<sprite-id>-trail` 的独立 trail 渲染器；旧字段只进不出，永不序列化回盘（保存一次即完成迁移）。校验：`kind: "trail"` 进入渲染器 kind 白名单；trail 字段组（采样参数范围、曲线/渐变形状）保存时校验，非法值明确报错。

## 5. 明确不做（本期边界）

- **连续 ribbon/line 渲染器**（三角带、宽度沿轨迹插值）——本期 sprite 串近似；观感差距记录在验收报告（密集采样时 sprite 串在视觉上连续）
- **GPU 路径拖尾**——GPU 模拟器无历史缓冲读回；拖尾固定为 **CPU 路径能力**（GPU 白名单为 sprite + trail 两种 kind，trail 渲染器在 GPU 路径显式报错，不静默忽略）
- **WeaponTrail（双端点）复用**——那是编辑器预览模型，保持不动

## 6. 验收清单（实现后逐条勾）

- [x] 单粒子直线运动 → 连续轨迹，尾部随年龄渐隐
- [x] 转向 → 轨迹拐弯跟随（世界空间）
- [x] 暂停（实例/全局）→ 轨迹静止；恢复 → 继续
- [x] `step_frame` → 轨迹确定性推进
- [x] 粒子死亡 → 停止采样，样本独立淡出至消失（决策 B）
- [x] 实例销毁 → 轨迹立即消失
- [x] 多粒子 → 轨迹互不连接
- [x] `max_samples` 超限 → 环形覆盖最老样本，不崩
- [x] GPU 实例带 trail 渲染器 → 显式报错

验收载体：`assets/quality/stage3/fx22_trail_manual.ron` 人眼验证（流程见 `FX22_MANUAL_VERIFICATION.md`）+ 粒子库/编辑器/引擎针对性单测（particle-core 47、particle-runtime 99、编辑器 66、引擎 particle 15 全部通过，2026-12-05）。

## 7. 演进记录：从附属字段到独立 trail 渲染器 kind（2026-12-05）

决策实施首版把拖尾挂在 sprite 渲染器的 `particle_trail` 附属字段上（§4 旧 schema）。实装后复盘出两处结构问题，升级为独立 renderer kind：

1. **职责混淆**：拖尾是「渲染表现」，与 sprite 本体是并列关系而非从属属性；一个 emitter 需要本体 + 拖尾两个渲染层，附属字段表达不了多渲染层组合。
2. **复用受限**：消费端（引擎、编辑器）都要写「从 sprite 渲染器里抠拖尾字段」的特判逻辑；独立 kind 后统一走 `RendererAsset::trail_asset()`（由 trail 字段组构建采样器资产），引擎 CPU 轨迹与编辑器预览共用同一条采样路径。

落地形态：

- `RendererAsset` 新增 trail 字段组（`trail_lifetime` / `trail_sample_interval` / `trail_min_distance` / `trail_max_samples` / `trail_width_curve` / `trail_color_gradient`），全部 serde 缺省 + 默认值省略序列化；`kind: "trail"` 进入渲染器 kind 白名单。
- 编辑器 renderer kind 下拉与参数面板支持 trail：采样参数 + 宽度/RGBA 曲线编辑器，egui 状态按 renderer id 隔离；预览为逐 emitter 的 TrailWorld 推进 + 拖尾圆点分层绘制（画在本体之下）。
- 轨迹身份键为 `(emitter_index, random_seed)`，多粒子隔离与 §3 口径一致。
- 旧资产自动拆分兼容见 §4；§1–§3 行为契约不变。
- GPU 路径白名单同步为 sprite + trail，trail 渲染器显式拒绝（§5）。
