# 透射三项进一步优化：方案

> 日期：2026-12-09　｜　对应 `docs/已完成/PBR透射升级_mip链与真实厚度归档.md` 的剩余限制
> 性质：方案（**已实施**，见 `PBR透射三项优化实施归档.md`），每项独立分期、零迁移。

## 限制 1：NDC 深度差 → 世界厚度是线性近似

### 现状

`shader.wgsl` 约 1590 行：
```wgsl
let ndc_delta = clamp(back_ndc - front_ndc, 0.0, 1.0);
let real_thickness = select(material_thickness, ndc_delta * 10.0,
    back_ndc < 0.999 && material_thickness <= 0.0);
```
`ndc_delta × 10.0` 是硬编码线性映射，与真实世界厚度无关；透视投影下 NDC 深度非线性（near 处精度高、far 处压缩），误差随距离放大。

### 方案 A（推荐）：逆投影重建世界坐标求真实距离

原理：屏幕 uv + NDC 深度 → 用 `inv_view_proj` 反投影得到世界位置，前后两点相减取长度。

前置改动：
| 项 | 内容 |
|---|---|
| A0-1 | `CameraUniform` 加 `inv_view_proj: mat4x4<f32>`（+64B，1344→1408B）；CPU 侧 `Camera::view_projection().inverse()` 上传 |
| A0-2 | 所有硬编码 `CAMERA_UNIFORM_BYTES` 的契约更新（scene_fog_shader / terrain_pass 等） |
| A0-3 | shader 加 `fn world_at(uv: vec2<f32>, depth: f32) -> vec3<f32>`，照搬 `volfog.wgsl::world_at`（已有成熟实现，DirectX 风格 NDC 0..1） |
| A0-4 | backface pass 的 fragment 已输出 `clip_position.z / w`（NDC 深度），格式不变 |

正式实现：
```wgsl
let back_world = world_at(screen_uv, back_ndc);
let front_world = in.world_position; // 精确，无需反投影
let real_thickness = length(back_world - front_world);
```
- 这是**沿视线方向的世界空间距离**，比 NDC 差线性映射准确得多；
- 若需要"沿折射方向厚度"，再乘 `1 / dot(refract_dir, -n)` 做斜距修正。

验收：不同距离（近/远）同一球用材质 thickness=0 渲染，厚度估计应与几何直径一致（误差 <5%）。

### 方案 B（轻量备选）：解析深度线性化

不新增矩阵，用 near/far 把 NDC 转线性视深：
```wgsl
// z_ndc ∈ [0,1] → 视空间线性深度
fn linear_depth(z_ndc: f32, near: f32, far: f32) -> f32 {
    return near * far / (far - z_ndc * (far - near));
}
let t = linear_depth(back_ndc, near, far) - linear_depth(front_ndc, near, far);
```
- 需要 near/far：`fog_params.xy` 是**雾的** near/far（3/60），不是相机的（0.05/500），必须新增相机 near/far 到 uniform（用 `frame_time.zw` 已占视口尺寸，需另找保留位或加 vec4）。
- 精度优于线性 NDC 差，但仍是视深而非世界距离（斜视时有 cos 误差）。

**推荐 A**：复用 volfog 现成 `world_at`，精度最高；B 作为不想动 uniform 布局时的退路。

## 限制 2：重叠透射物体的厚度取最后一次写入

### 现状

`frame.rs` backface pass：
```rust
depth_stencil_attachment: None,  // 无深度测试
```
且 `backface_pipeline` 的 `depth_stencil: None`。多个透射物体重叠时，R16Float 厚度纹理的值是**最后绘制的背面**，与当前正面片元可能不属于同一物体。

### 方案：backface pass 加深度附件 + 反向深度测试

原理：给 backface pass 一个 Depth32Float 附件，用 `CompareFunction::Greater`（或反向深度 + Less），保留**离相机最近的背面**——对当前正面片元而言，最近的背面就是它自己的出射点（前提：物体凸）。

改动：
| 项 | 内容 |
|---|---|
| B-1 | 新增 `backface_depth_target: wgpu::Texture`（Depth32Float, 全屏, RENDER_ATTACHMENT），`create_view` |
| B-2 | backface pass 的 `depth_stencil_attachment` 挂该 view，`depth_ops: Clear(0.0) / Store` |
| B-3 | `backface_pipeline` 的 `depth_stencil: Some(DepthStencilState { format: Depth32Float, depth_write_enabled: true, depth_compare: Greater, ... })` |
| B-4 | Clear 值用 0.0（Greater 测试下，初始 0 表示"无写入"；未覆盖像素 R16Float 仍为 1.0） |
| B-5 | 透射段已是 back-to-front 排序（`transparency::back_to_front`），与 Greater 测试配合：近处背面覆盖远处背面 |

**凹物体与互穿**：单个凸物体正确；凹物体有多个背面，Greater 只取最近的一个——对厚度估计而言这是合理近似。真正的"逐物体配对"需要 object-id buffer（见下）。

### 进阶方案（可选）：object-id G-buffer

若要对重叠/互穿完全正确：
- backface pass 同时输出 `object_id`（R32Uint 第二附件）与背面深度；
- 正面 pass 用当前实例的 `instance_id` 比对 object_id，不匹配时退回材质 thickness；
- 代价：多一张全屏纹理 + shader 读实例 id + 一次比较分支。

**推荐先做 B-1~B-5**（覆盖绝大多数场景），object-id 留作后续。

## 限制 3：mip 用 box filter 而非高斯预滤波

### 现状

`snapshot_mip.wgsl` 一次线性采样等效 2×2 box：
```wgsl
let uv = (vec2<f32>(gid.xy) + 0.5) / vec2<f32>(f32(dw), f32(dh));
let c = textureSampleLevel(t_src, s_linear, uv, 0.0).rgb;
```
粗糙透射（roughness 高）的模糊是均匀盒状，与 GGX 粗糙度不匹配，视觉上生硬。

### 方案：按 mip 层做可变半径高斯 downsample

原理：GGX 粗糙度 → 模糊半径随 mip 层增长；每层用 5-tap 高斯核（中心 + 4 邻域），半径 = 该层纹素大小 × sigma。

改动：
| 项 | 内容 |
|---|---|
| C-1 | `MipParams` 加 `sigma`（第 2 个 vec4 或复用 `src_dst.w` 的保留位） |
| C-2 | `snapshot_mip.wgsl` 改 5-tap：中心权重 0.4，四邻各 0.15，采样偏移 = `sigma / vec2(src_w, src_h)` |
| C-3 | CPU 侧每层传不同 sigma：`sigma = 0.5 + level * 0.5`（mip1=0.5, mip2=1.0, mip3=1.5） |
| C-4 | 采样用 `textureSampleLevel(t_src, s_linear, uv + offset, 0.0)`， sampler 已是 Linear，5 次采样 |
| C-5 | 保持 `dispatch_workgroups` 与逐层结构不变 |

代价：5× 采样量（全屏 3 层 = 15 次采样/像素），但只在有透射场景执行，且分辨率逐层减半，实际开销约为 mip0 的 1.25×。

### 更优方案（可选）：Karis 平均 downsample + 双向模糊

- 先做 4-tap box（抗闪烁），再横/纵各一次 3-tap 高斯（ separable）；
- 需要额外两张临时纹理与 2 次 dispatch/层；
- 质量最好但复杂度高。

**推荐 C-1~C-5**：单层 5-tap，改动小、效果明显。

## 4. 实施顺序与依赖

| 阶段 | 前置 | 规模 | 独立验收 |
|---|---|---|---|
| 限制 1 方案 A | A0-1~A0-4（CameraUniform +64B + 契约更新） | 中 | 同上 |
| 限制 2 方案 B | B-1~B-5（新 depth target + pipeline 改） | 中 | 两球重叠截图：前者厚度不串 |
| 限制 3 方案 C | C-1~C-5（shader + CPU sigma） | 小 | 高 roughness 玻璃模糊更柔和 |

三项**无相互依赖**，可任意顺序；建议按 3 → 1 → 2 做（小改先验证流程，中改随后）。

## 5. 统一约束

- 每项独立开关，零迁移（无透射场景零 GPU 命令）；
- 改 CameraUniform 必须重跑 `scene_schema_dump`（若影响 schema）并更新全部硬编码字节断言；
- shader 改动必须过 naga parse+validate 与现有 g6 系列契约；
- 每阶段双仓全量测试 + 对比截图归档。
