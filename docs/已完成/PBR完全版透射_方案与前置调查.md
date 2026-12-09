# 完全版 transmission（B 级）方案与前置调查

> 日期：2026-12-09　｜　性质：方案 + 可行性调查（**已实施**，见 `PBR完全版透射B级实施归档.md`）
> 目标：把当前"环境近似版"传输升级为物理精确版——折射看到背后物体、双界面、色散、厚度吸收、粗糙透射。

## 1. 当前实现（B 级起点）

`shader.wgsl::fs_main` 环境段：

```wgsl
if u_material.pbr_extras.w > 0.0 {
    let ior = clamp(u_material.pbr_extras2.x, 1.0, 2.5);
    let trans = (1.0 - fresnel_ior(ndv, ior)) * u_material.pbr_extras.w;
    let refract_dir = refract(-v, n, 1.0 / ior);
    let transmitted = env_radiance(refract_dir, roughness) * albedo;
    ambient_term += transmitted * trans * (1.0 - metallic);
}
```

**缺什么**：采样的是环境 IBL，不是背后真实场景；无厚度、无双界面、无色散、无粗糙模糊、无体积吸收。

## 2. 前置调查（代码实证）

### 2.1 WebGPU bind group 已耗尽

| Group | 用途 | 已用 | 空闲 |
|---|---|---|---|
| 0 | CameraUniform | 0 | 1–15（15 个） |
| 1 | Material（uniform + 5 贴图 + 探针 + 4 平面 RTT） | 0–13（14 个） | 14–15（2 个） |
| 2 | Joint skinning + morph（**VERTEX-only**） | 0–3（4 个） | 4–15（12 个，片元不可见） |
| 3 | Shadow + LocalLights + LocalShadow | 0,1,2,4,5,6,7（7 个） | **3 + 8–15（9 个）** |

WebGPU core `max_bind_groups = 4`（shader.wgsl 注释明确），**不能新增 group 4**。
实际瓶颈不是 binding 数（每 group 默认上限 1000），而是**组数量上限 4**。
group 2 虽空 12 个槽但 visibility=VERTEX，片元着色器访问不到，不能用于折射采样。

**更正（2026-12-09 复核）**：shader 里 `@group(3) @binding(3) u_shadow_pass` 属于**独立的 shadow-pass pipeline layout**（`r3e-shadow-pass-bgl`，只有一个 binding），
主 pipeline 的 `shadow_layout` 实际占用 0,1,2,4,5,6,7，**binding 3 在主 pipeline 空闲**。
但为语义清晰、避免跨 pipeline 复用同一 group 号不同 binding 布局的混淆，**折射采样纹理仍用 binding 8/9/10**，不用 3。

### 2.2 深度纹理可用

`create_depth_target`（buffers.rs:446）：`Depth32Float`, sample_count=1, `TEXTURE_BINDING` 已声明（SSAO 用）。
→ shader 可用 `texture_depth_2d` + `textureLoad` 采样，得到屏幕空间深度。已有 `edge_pass.rs`/`god_rays.rs` 先例。

### 2.3 场景颜色纹理在 postfx 之后才可读

主 pass 写入 MSAA 4× 附件，resolve 到 `postfx.hdr_view()`（frame.rs:322）。
**MSAA resolve 完成前，该纹理不能同时被采样**（wgpu 校验：同一 pass 内既作 attachment 又作 binding 非法）。
→ 前向渲染中无法直接读"同一帧已画的背后像素"。这是 B 级的核心架构障碍。

### 2.4 透明段已存在且排序

`frame.rs:294` depth prepass（不透明）；`frame.rs:368` 半透明段，按深度排序（`prepare_instances` 里排）。
→ 透射物体可归入透明段，保证背后不透明已渲染。

### 2.5 CullMode 可切换

init.rs 有 `cull_mode: None`（transparent pipeline）与 `Back`（opaque pipeline）先例。
→ 双界面渲染（先画背面得到出射点，再画正面）可行。

## 3. 核心架构决策：如何读到"背后像素"

三种方案，按正确性/成本排序：

| 方案 | 做法 | 正确性 | 成本 | 风险 |
|---|---|---|---|---|
| **S1 双 pass（推荐）** | 主 pass 只画不透明 → 单独 transmission pass 画透射物体，采样已 resolve 的 HDR + 深度 | 高（同帧正确） | 高（新 pass） | 需要在主 pass 之后、postfx 之前插入透射 pass |
| **S2 上一帧 HDR** | 透射片元采样上一帧 HDR（ping-pong） | 中（快速移动物体有拖影） | 中 | 时序延迟伪影 |
| **S3 屏幕空间 raymarch** | 不用背后纹理，在深度图里 raymarch 求折射交点 | 高（但不处理屏幕外） | 很高 | 与 SSR 同源，独立大工程 |

**B 级选 S1**（双 pass），这是物理正确性的必要条件。

## 4. 实施分期（前置任务 → 正式实施）

### 前置任务 0：绑定与资源准备（必须先做）

| 项 | 内容 |
|---|---|
| P0-1 | group 3 加 binding 8 = `t_scene_color: texture_2d<f32>`（scene_snapshot），binding 9 = `t_scene_depth: texture_depth_2d`，binding 10 = `s_transmission: sampler`（不用 binding 3，见 §2.1 更正） |
| P0-2 | shadow bind group 构造处补这三个条目（placeholder 白图 + 零 depth + sampler） |
| P0-3 | 契约测试：group 3 binding 数量、shader 声明一致性 |
| P0-4 | 验证 max_bind_groups=4 下 group 3 加 3 个 binding 仍合法（wgpu 创建校验） |

**验收**：空场景 + 新绑定，画面逐像素不变（零迁移）。

### 前置任务 1：双 pass 拆分

| 项 | 内容 |
|---|---|
| P1-1 | 主 pass 拆分：opaque 段（现状）→ 结束 → **新增 transmission pass** → 粒子/后处理 |
| P1-2 | transmission pass 复用主 pass 的 MSAA color + 深度附件，但**不改 resolve 目标**（仍 resolve 到 hdr_view） |
| P1-3 | 透射物体从主 pass 透明段移到 transmission pass（按材质 `transmission > 0` 分类） |
| P1-4 | transmission pass 绑定 P0 的场景颜色/深度（此时 hdr_view 已被主 pass resolve 完成，但**同一 encoder 里作过 attachment 的纹理仍不能立刻作 binding**——需要中间 copy 到一张 `t_scene_snapshot`） |
| P1-5 | 新增 `scene_snapshot` 纹理（Rgba16Float, D2, COPY_DST | TEXTURE_BINDING），主 pass resolve 后 `copy_texture_to_texture` |

**关键**：P1-4/P1-5 是解决"同帧读回"的核心——`copy_texture_to_texture` 产生一份可采样快照。

**验收**：透射物体可见但用旧公式（环境近似），画面与当前版逐像素一致。

### 前置任务 2：数据模型扩展

| 项 | 内容 |
|---|---|
| P2-1 | `PbrExtras` 加 `thickness`, `attenuationColor[3]`, `attenuationDistance`, `dispersion` |
| P2-2 | pack 从两个 vec4 扩到三个 vec4（MaterialUniform 400→416B） |
| P2-3 | 更新所有硬编码 400 的契约（alpha_test / mdex_d1 / pbr_maps / g5_pbr_phase2_contract） |
| P2-4 | glTF `KHR_materials_volume` / `KHR_materials_dispersion` 语义对齐 |

### 正式实施（B 级四项）

| 项 | 做法 |
|---|---|
| **B-1 屏幕空间折射** | 透射片元用 `uv + refract_offset` 采样 `scene_snapshot`，偏移按 ior + 表面法线 + 近似厚度 |
| **B-2 双界面** | 背面 pass（cull front）渲染到厚度纹理，正面 pass 采样厚度算两次折射（进/出） |
| **B-3 Beer-Lambert 吸收** | `transmittance = exp(-thickness / attenuationDistance × (1 - attenuationColor))` |
| **B-4 色散** | RGB 三通道用三个 ior（±dispersion）分别采样，产生棱镜色散 |

### 粗糙度与 mip（B-5）

粗糙透射对 scene_snapshot 用 `textureSampleLevel` 按 roughness 选 mip（需 scene_snapshot 生成 mip 链，compute 或 blit）。

## 5. 完整数据流（目标态）

```
encoder:
  1. depth prepass (不透明)
  2. main pass (opaque) → MSAA → resolve → postfx.hdr_view
  3. copy_texture_to_texture(hdr_view → scene_snapshot)  ← 新增
  4. transmission backface pass → thickness texture      ← 新增（B-2）
  5. transmission frontface pass → 采样 scene_snapshot + depth + thickness
       → 折射 / 双界面 / 吸收 / 色散 / mip
       → resolve 到 hdr_view（同一纹理，作为 attachment 而非 binding）
  6. particles / postfx / composite
```

注意步骤 5 的纹理冲突：透射 pass 既写 hdr_view（attachment）又采样 scene_snapshot（不同纹理，OK）。

## 6. 风险与规避

| 风险 | 规避 |
|---|---|
| group 3 扩容触发 wgpu 校验失败 | P0-4 先做最小验证；失败则改用 group 1 的 binding 14-16 |
| copy_texture 开销（每帧全屏 16Float） | 只在有透射物体时执行（uniform 开关）；可用半分辨率 snapshot |
| 透射物体排序错误 | 归入 transparent 段，用现有深度排序 |
| MSAA 附件与 binding 冲突 | 严格用 snapshot 副本，绝不直接绑定 hdr_view |
| 契约连锁（硬编码 400/B） | 前置列全所有断言，一次改完 |
| 零迁移破坏 | 所有新 pass 用 `transmission > 0` 开关，无透射时 0 GPU 命令 |

## 7. 工作量估计

| 阶段 | 相对规模 |
|---|---|
| P0 前置绑定 | 小（类似 G4-P4 uniform 追加） |
| P1 双 pass 拆分 | 大（类似 G4-P3 平面反射 pass） |
| P2 数据扩展 | 中（类似 PBR-2 MaterialUniform 扩展） |
| B-1~B-5 正式实施 | 大（多项 shader + 新 pass） |

总计约等于 2 个 P3 规模的工程，建议分 3~4 个独立提交完成。

## 8. 结论

**完全版 transmission 在本引擎可行**，但前置任务比想象多：核心障碍是前向渲染架构下"同帧读回已渲染像素"——必须新增 scene_snapshot 副本 + 透射 pass。建议严格按 P0→P1→P2→B 顺序推进，每步独立验收零迁移。

若只想快速看到"折射背后物体"效果而接受拖影，可退到 S2（上一帧 HDR），成本约为 B 级的 1/3，但那是 A+ 级而非 B 级。
