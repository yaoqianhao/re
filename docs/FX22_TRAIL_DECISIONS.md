# FX-22 单粒子拖尾：实施前决策（阶段 3 T5）

> 依据：路线图阶段 3 第 2 条「FX-22 实施前决定死亡后尾迹行为并测试暂停、Clear、多粒子隔离」；拓扑图 RND-V5「单粒子历史位置」。
> 决策日期：2026-12-04。本文是行为契约：实现与验收都以这里的口径为准。

---

## 0. 现状盘点（决策的约束输入）

| 事实 | 对拖尾的含义 |
|---|---|
| 引擎 GPU 粒子只支持 sprite 渲染器（`only sprite renderers are supported`，`particle.rs:135`） | GPU 路径出不了「连续丝带」——除非新增 ribbon/line 渲染器（大工程） |
| CPU 路径：`ParticleSprite { position, size, color }` 逐帧推送，engine 侧画软圆点 | CPU 路径同样只有点 |
| 粒子库 `Particle` 结构**无历史位置字段**（position/velocity/color/size/age/life/alive/emitter_index/…） | 历史缓冲须新增 |
| 粒子库已有 `WeaponTrail`（**编辑器预览专用**，`the runtime does not simulate weapon trails`）：双端点采样、lifetime/sample_interval/min_distance/max_samples/width 曲线/color 渐变 | **字段设计可复用**（尤其 max_samples 预算与 width/color over life），但它是双端点条带预览，不是单粒子历史轨迹 |
| 引擎 `--time-scale` + `step_frame` + 脚本粒子控制（T2/T2b）已就绪 | 暂停/单步/循环的验收手段齐全 |

**结论：拖尾在引擎侧实现为「轨迹采样器 + sprite 化渲染」——历史位置按固定间隔采样成一系列小 sprite（宽度→size 曲线、年龄→color/alpha 渐变），用现有 GPU/CPU sprite 管线渲染。** 这是效果可验收的最短路径；真正的 ribbon/line renderer（连续三角带）留作后续增强（决策 §5）。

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

## 4. 资产 schema（新增字段，落在 emitter 级）

```ron
renderers: [(
    id: "trail", kind: "sprite", enabled: true,
    particle_trail: Some((
        enabled: true,              // 缺省 false（不改变既有效果）
        lifetime: 1.2,              // 样本寿命（秒）
        sample_interval: 0.03,      // 最小采样间隔（秒）
        min_distance: 0.05,         // 最小采样位移（世界单位）
        max_samples: 64,            // 每粒子环形缓冲上限
        width_curve: [(0.0, 1.0), (1.0, 0.15)],   // age_norm → size 倍率
        // 颜色渐变复用既有 color_gradient 结构；缺省 = 尾端 alpha→0
    )),
)],
```

## 5. 明确不做（本期边界）

- **连续 ribbon/line 渲染器**（三角带、宽度沿轨迹插值）——本期 sprite 串近似；观感差距记录在验收报告（密集采样时 sprite 串在视觉上连续）
- **GPU 路径拖尾**——GPU 模拟器无历史缓冲读回；本期拖尾为 **CPU 路径能力**（GPU 实例带拖尾字段时显式报错，不静默忽略）
- **WeaponTrail（双端点）复用**——那是编辑器预览模型，保持不动

## 6. 验收清单（实现后逐条勾）

- [ ] 单粒子直线运动 → 连续轨迹，尾部随年龄渐隐
- [ ] 转向 → 轨迹拐弯跟随（世界空间）
- [ ] 暂停（实例/全局）→ 轨迹静止；恢复 → 继续
- [ ] `step_frame` → 轨迹确定性推进
- [ ] 粒子死亡 → 停止采样，样本独立淡出至消失（决策 B）
- [ ] 实例销毁 → 轨迹立即消失
- [ ] 多粒子 → 轨迹互不连接
- [ ] `max_samples` 超限 → 环形覆盖最老样本，不崩
- [ ] GPU 实例带拖尾 → 显式报错
