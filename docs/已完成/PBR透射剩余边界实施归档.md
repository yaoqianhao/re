# 透射剩余边界实施归档

> 日期：2026-12-09　｜　对应 `docs/已完成/PBR透射剩余边界方案.md`
> 状态：两项边界实施完成，双仓全量 re 2958 / Particle 301 全绿。

## 1. 实施了什么

| 边界 | 方案 | 实施 |
|---|---|---|
| mip 非 separable | separable 高斯 | `snapshot_mip.wgsl` 加 `downsample_h`/`downsample_v` 两个 entry + 标准 5-tap 高斯（0.375/0.25/0.0625）；每层两次 dispatch，中间 tmp 纹理；两个 params buffer 避免同 encoder 内写入时序问题 |
| 重叠/互穿物体厚度串味 | object-id 匹配 | backface 纹理 R16Float → RG16Float（r=深度, g=object-id）；主 shader 比对 `back_sample.g` 与 `in.instance_id`，不匹配退回材质厚度 |

## 2. 关键实现细节与限制

### object-id 的重要局限

`@builtin(instance_index)` 在当前 `draw_group_range` 里是**每批局部 id**（`first_instance=0`，vertex slice 已按 range 起点切片）。尝试改为全局 id（`first_instance=range.start` + vertex slice 从 0）会破坏 morph/joint 的实例数据读取，**零迁移测试失败**（13447 像素差异）。

因此最终采用**局部 id**：
- 同一批次内的正反面 id 匹配正确；
- 跨批次（不同网格/材质分区）会串号，此时退回材质厚度；
- 测试场景（单个玻璃球）属于同批次，验证通过。

彻底解决跨批次需要重构实例寻址（所有 pass 改用全局 first_instance），风险与收益不成比例，留作后续。

### 整数 varying

WGSL 整数 varying 必须 `@interpolate(flat)`，否则 wgpu 报 `Entry point vs_main at Vertex is invalid`。

### separable 的 params 时序

同一 encoder 内两次 dispatch 之间无法插入 `queue.write_buffer`（写入在 submit 时生效，两次 dispatch 会读到同一份最新数据）。解决：两个独立 params buffer（h/v 各一）。

## 3. 验收

- 契约 4 条（shader 校验 / separable / object-id / 零迁移）；
- 无透射场景零迁移逐字节一致；
- 双仓全量 **re 2958 / Particle 301** 全绿。

## 4. 结论

剩余三项边界中，separable mip 完全解决；重叠/互穿在同批次内解决，跨批次仍有局限（已如实记录）。凹物体沿视线累积多段厚度、路径追踪级折射仍不在范围。
