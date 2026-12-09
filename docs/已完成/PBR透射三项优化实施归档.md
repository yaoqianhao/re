# 透射三项进一步优化实施归档

> 日期：2026-12-09　｜　对应 `docs/已完成/PBR透射三项进一步优化方案.md`
> 状态：三项全部实施，双仓全量 re 2954 / Particle 301 全绿。

## 1. 实施了什么

按方案建议顺序 3 → 1 → 2 实施：

| 限制 | 方案 | 实现 |
|---|---|---|
| mip box filter | 5-tap 高斯 | `snapshot_mip.wgsl` 中心 0.4 + 四邻各 0.15，CPU 每层传 `sigma = 0.5 + level × 0.5`，params buffer 16→32B |
| NDC 深度线性近似 | inv_view_proj 反投影 | `CameraUniform` +64B（1344→1408B），CPU 传 `view_projection().inverse()`，shader 复刻 `volfog::world_at`，`length(back_world - in.world_position)` |
| 重叠物体厚度串味 | backface 深度测试 | 新增 Depth32Float 附件，`depth_compare: Less`（WebGPU NDC 近=0 远=1），clear 1.0，保留最近背面 |

## 2. 关键实现细节

- **深度比较方向**：WebGPU NDC z 近平面=0、远平面=1，所以用 `Less` 保留最近背面（方案文档最初写 Greater，实施时修正）。
- **world_at 复刻**：`volfog.wgsl` 有成熟实现（ndc xy 翻转 + `inv_view_proj` 变换 + w 除法），直接照搬到 shader.wgsl，避免重复造轮子。
- **零迁移**：精确厚度仍受 `transmission > 0` 与 `material_thickness <= 0.0` 双守卫；三项都只在有透射场景执行。
- **schema/断言**：CameraUniform 长度变化更新了 `uniforms.rs` 断言、g4_p4/g5_pbr_phase1 契约；`fog_volume_shader.rs`/`scene_fog_shader.rs` 的 624B 是地形相机 uniform（不同结构），未改。

## 3. 验收

- 契约 5 条（shader 校验 / 高斯 mip / 精确厚度 / 深度测试 / 零迁移）；
- 对比截图 `trans_backface.png` 仍可见球面厚度变化；
- 双仓全量 **re 2954 / Particle 301** 全绿。

## 4. 剩余边界

- 凹物体的多个背面仍只取最近一个（深度测试的必然结果）；
- 互穿物体的精确配对仍需 object-id G-buffer（方案里的"进阶方案"，未实施）；
- mip 高斯是单层 5-tap，非 separable 双向模糊（方案里的"更优方案"，未实施）。

这三项边界属于更极端的场景，当前实现覆盖了绝大多数实际用例。
