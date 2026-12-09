# 透射剩余边界：复杂度评估与实施方案

> 日期：2026-12-09　｜　对应 `docs/已完成/PBR透射三项优化实施归档.md` 的剩余边界
> 性质：方案 + 复杂度评估（**已实施**，见 `PBR透射剩余边界实施归档.md`）。

## 0. 复杂度总评

| 边界 | 复杂度 | 关键难点 | 结论 |
|---|---|---|---|
| 凹物体多背面只取最近 | **中** | 需要逐片元匹配"自己的"出射点 | 用 object-id 匹配，可解 |
| 互穿物体厚度串味 | **中** | 同上 | 同一套 object-id 机制解决 |
| mip 非 separable | **低** | 两次 dispatch + 中间纹理 | 直接改，最简单 |

三项**共享一个根因**：当前 backface pass 只输出一个标量深度，无法区分"这个背面属于哪个正面"。object-id 机制同时解决前两项；separable 模糊独立。

## 1. 边界 1+2：object-id 匹配（中复杂度）

### 1.1 现状根因

`draw_group_range` 的 `draw_indexed(..., 0, 0..batch)` 每次 draw 的 `first_instance=0`，`@builtin(instance_index)` 在每批内从 0 重启——**不是全局唯一 id**。backface pass 用 `Less` 深度测试只保留最近背面，凹物体/互穿时该背面可能属于别的物体。

### 1.2 实施方案

核心：给每个实例分配全局唯一 id，backface pass 同时输出深度 + id，正面 pass 比对 id 不匹配则退回材质厚度。

| 步骤 | 内容 | 复杂度 |
|---|---|---|
| O-1 | `draw_group_range` 增加 `first_instance` 参数，从 `draw_indexed(..., range.start, 0..batch)` 传全局实例起点 | 低 |
| O-2 | `vs_main` 输出 `@location(6) instance_id: u32 = in.instance_index`；`fs_backface_depth` 用它 | 低（VsOut 只用 0..5，有空位） |
| O-3 | backface pass 颜色附件改 **RG16Float 或 R32Uint+R16Float 双附件**：R=深度，G=id（用 f32 位传递或用第二附件 R32Uint） | 中 |
| O-4 | binding 11 纹理格式从 R16Float 改 **RG16Float**（深度 + id 打包），id 用 f32 精确整数（<65536 无损） | 中 |
| O-5 | 主 shader 的 `fs_main` 用当前片元的 `in.instance_id` 与纹理里 id 比对：匹配才用真实厚度，否则退回 `material_thickness` | 低 |
| O-6 | placeholder 纹理格式同步改 RG16Float；契约更新 | 低 |

**凹物体多背面**：id 匹配后，同一物体的最近背面仍可能被选中（凹物体第一个出射点），但这比"别的物体的背面"正确得多。完全解决凹物体需要"沿视线累积多段厚度"，属更高阶（见 §4）。

**互穿物体**：id 匹配直接解决——A 的正面只认 A 的背面。

### 1.3 风险

- `first_instance` 改动影响所有 draw（opaque/transparent/terrain/粒子），需全量零迁移验证；
- RG16Float 的 id 精度：16 位浮点尾数 10 位 → 整数精确到 2048，超过会丢精度。改用 **RG32Float**（深度+id 都 f32，id 精确到 2^24）更稳。

## 2. 边界 3：separable 高斯 mip（低复杂度）

### 2.1 现状

`snapshot_mip.wgsl` 单层 5-tap（十字形），非真正 separable；`trans_lod` 采样时模糊是各向同性的十字核，不是高斯。

### 2.2 实施方案

每层两次 dispatch（水平 + 垂直），中间纹理复用：

| 步骤 | 内容 |
|---|---|
| S-1 | 新增 `mip_tmp` 纹理（同 scene_snapshot 尺寸/mip/格式，仅 STORAGE_BINDING） |
| S-2 | `snapshot_mip.wgsl` 加两个 entry：`downsample_h`（源→tmp，水平 5-tap）、`downsample_v`（tmp→dst，垂直 5-tap） |
| S-3 | `SnapshotMipPass` 每层 encode 两次 dispatch，src view 在 h pass 用源 mip，v pass 用 tmp mip |
| S-4 | 权重用标准高斯 5-tap：[0.0625, 0.25, 0.375, 0.25, 0.0625]（σ=1） |
| S-5 | CPU sigma 改为传给两个 direction，逐层递增 |

代价：dispatch 数 3→6，采样数每层 10 次，但逐层分辨率减半，可接受。

## 3. 实施顺序

1. **separable mip**（低复杂，独立，先做验证流程）
2. **object-id 匹配**（中复杂，涉及 draw 链路与格式变更）

每步独立契约 + 零迁移 + 双仓测试。

## 4. 更高阶（不在本次范围）

- 凹物体沿视线累积多段厚度：需要 raymarch backface depth texture 或用 stencil 计数进出次数；
- 真折射路径追踪：需要 BVH / SDF，远超当前前向渲染架构。
