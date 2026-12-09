# 完全版透射升级：snapshot mip 链 + backface 真实厚度

> 日期：2026-12-09　｜　对应 `docs/已完成/PBR完全版透射B级实施归档.md` 的限制 1/2
> 状态：两项升级完成，双仓全量 re 2949 / Particle 301 全绿。

## 1. 升级内容

### 1.1 snapshot mip 链（解决 B-5 限制）

- `scene_snapshot` 从 1 层扩到 **4 层 mip**（`SNAPSHOT_MIP_LEVELS=4`）；
- 新增 `snapshot_mip.wgsl` compute shader：2×2 box downsample，逐层从 mip N 生成 mip N+1；
- 新增 `transmission_pass.rs::SnapshotMipPass` 封装 compute pipeline / bind group / dispatch；
- copy mip 0 后在同一 encoder 里 dispatch 3 次，生成完整链；
- shader `trans_lod = roughness × 3`（mip 0..3），粗糙透射真正采样模糊背景。

### 1.2 backface 真实厚度（解决 B-2 限制）

- 新增 **backface depth pass**：`fs_backface_depth` fragment entry，cull Front 只画透射物体背面，NDC 深度写入 R16Float 纹理；
- group 3 binding 11 绑定厚度纹理；
- shader 用 `textureLoad(backface_depth_tex, pixel, 0).r - front_ndc` 得到真实厚度；
- `material_thickness <= 0.0` 时才使用真实厚度（老场景/显式厚度参数保持旧行为，零迁移）；
- **写读冲突规避**：backface pass 用专用 `backface_shadow_bind_group`（binding 11 指向 1×1 R16Float placeholder），避免同一 pass 里既写 R16Float 又采样它。

## 2. 关键实现细节

- backface pass 在 depth prepass 之后、主 pass 之前编码；
- 只画 transparent 段（透射材质已强制归入该段），非透射半透明物体也被画进厚度纹理但不被采样；
- 未覆盖区域 back_ndc=1.0（clear 值），`select` 退回材质厚度；
- wgpu 30 管线描述符需要 `multiview_mask: None`（不是 `multiview`）。

## 3. 验收

- 对比截图：`trans_backface.png`（thickness=0，真实 backface 厚度），球内折射随厚度变化；
- mip 链在 `trans_refraction` 场景运行无 validation error；
- 契约 4 条（mip 链 / backface pass / 零迁移 / shader 校验）；
- 双仓全量 **re 2949 / Particle 301** 全绿。

## 4. 剩余限制

- NDC 深度差 → 世界厚度的映射是线性近似（`ndc_delta × 10.0`），非精确射线-介质求交；
- backface pass 不写深度、不做深度测试，重叠透射物体的厚度取最后一次写入；
- snapshot mip 用 2×2 box filter，不是高斯预滤波。

至此 B 级规划的四项限制已解决两项，剩余两项属进一步优化。
