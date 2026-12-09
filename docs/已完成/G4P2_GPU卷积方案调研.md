# G4-P2 GPU compute 卷积可行性调研

> 日期：2026-12-08　｜　范围：方案原文 `docs/已完成/G4反射系统实施方案.md` §3.2 第 3 条
> 问题：方案原文要求"GPU 卷积生成 specular mip 链：compute shader 或简化片元 pass"，
> 当前 P2 实现用了 **CPU readback + 复用 CPU 卷积**。调研结论：**可以按原文实现，且技术障碍已全部排除**。

## 1. 方案原文 vs 当前实现

| 项 | 方案原文 | 当前 P2 实现 | 差异性质 |
|---|---|---|---|
| 六面 RTT | 6 面 render target，**带完整 mip 链** | 6 张独立单 mip 纹理 | 实现细节 |
| 卷积 | **GPU compute / 片元 pass** | CPU readback + `prefilter_specular` | **核心偏离** |
| 反馈防护 | 节点标记 `exclude_from_probe_capture` | 捕获时 `env_probe.x=0` 关探针采样 | 语义等价 |
| 结果去向 | 复制到 `MaterialCache.env_cube_array` 对应 layer | 同（重建 array） | 一致 |
| serde | `#[serde(tag = "kind")]` | `#[serde(untagged)]` | 当前更兼容老 JSON |

**唯一实质偏离是卷积位置**。其余差异是实现选择或更优解。

## 2. 技术验证（逐条实测，非推测）

全部用 naga 30.0.1（与 wgpu 30 内置同版本）做 `parse_str` + `Validator::validate`：

| 验证项 | 结果 |
|---|---|
| `texture_storage_2d<rgba16float, write>` | ✅ 通过 |
| cube array 采样 → storage 写入同时存在 | ✅ 通过 |
| 采样数学：`pow` / `acos` / `sin` / `cos` / `fract` / `cross` / `normalize` / `select` | ✅ 全部通过 |
| `texture_storage_cube` / `texture_storage_cube_array` | ❌ 不存在（预期） |

wgpu-types 30.0.1 源码证据：
- `texture/format.rs:991`：`Rgba16Float => (msaa_resolve | s_ro_wo, all_flags)` —— `s_ro_wo` = 支持 storage read-only / write-only。
- `texture.rs:453` `TextureViewDescriptor` 有 `base_mip_level` / `mip_level_count` / `base_array_layer` —— 可锁定单个 mip 与单个探针层。
- `binding.rs:130` `BindingType::StorageTexture { view_dimension, ... }` —— 维度可选 D2/D2Array/D3。

wgpu-core 30.0.1 约束：
- `binding_model.rs:232`：`InvalidStorageTextureMipLevelCount` —— "Storage texture bindings must have a single mip level"。**这正好符合逐 mip 写入策略**，不是障碍。
- `texture.rs:252-255`：`INCLUSIVE`（含 SAMPLE / STORAGE_READ_ONLY）与 `EXCLUSIVE`（含 STORAGE_WRITE_ONLY / COLOR_TARGET）互斥 —— **同一 pass 不能既采样又写入同一 texture 资源**（即使不同 mip）。

## 3. 可行的实现路径

### 3.1 资源布局（满足读写冲突约束）

```
源：6 张独立捕获纹理（Rgba16Float, mip 0）  ← 当前 P2 已有
目标：cube array texture（layer 0 全局 + 1..N 局部，每层 mip 链）  ← 当前 P2 已有
```

源与目标**是不同 texture 资源**，compute pass 不触发 usage 冲突。这是当前架构的天然优势。

### 3.2 卷积 shader

新增 `crates/r3e-render/src/probe_conv.wgsl`，逐字复刻 `envmap.rs:609` 的 `prefilter_level`：

```wgsl
@group(0) @binding(0) var src_cube: texture_cube_array<f32>;  // 或直接 6 张 2D
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> params: ConvParams;  // roughness, theta_power, face, ...

// 与 core::prefilter_level 同一公式：
// alpha = roughness²; exponent = 2/alpha² - 2; theta_power = 1/(exponent+1)
// u1 = (i+0.5)/32; u2 = fract(i*golden/(2π) + 0.5/32)
// θ = acos(u1^theta_power); φ = 2π*u2
// l = tangent*sinθ*cosφ + bitangent*sinθ*sinφ + n*cosθ
```

注意：cube array 采样参数是 `(t, s, dir, array_index: u32, level: f32)` —— **index 在前、lod 在后**（P1 已踩过坑）。

### 3.3 dispatch 策略

每个 `(mip level, face, probe layer)` 组合一次 dispatch：
- 为目标 cube array 创建 `base_mip_level = mip`、`base_array_layer = probe_layer*6 + face`、
  `mip_level_count = Some(1)`、`array_layer_count = Some(1)`、`dimension = D2` 的存储视图；
- `workgroup_size(8, 8)`，dispatch `ceil(size/8) × ceil(size/8)`；
- 源纹理按 face 索引采样（6 张独立 2D 纹理可用 `texture_2d_array` _bind group 统一）。

**注意**：源必须绑定为 `texture_cube_array` 或 `texture_2d_array`；因 WGSL 无 cube storage，目标只能逐面绑定 D2 视图。

### 3.4 与现有管线的接线

替换 `ProbeCapturePass::finish()`：
```
旧：submit → poll → map_async → f16 解码 → CPU prefilter_specular → 重建 array
新：在 capture encoder 内追加 compute pass → submit → 直接重建 array（无需读回）
```

`begin_capture` 保持六面 RTT 不变；只把 `finish_capture` 改为 GPU 卷积路径。

## 4. 收益与成本

**收益**：
- 消除 `device.poll(wait_indefinitely())` 的**主线程同步阻塞**（当前每次捕获都卡一帧，这是最大的实际痛点）；
- 消除 6 面 × mip 链的 f16 读回与解码；
- 卷积 32 样本 × 6 面 × mip 链完全并行，GPU 上是微秒级；
- 为更高 face_size / 更短 refresh 间隔打开空间（当前受 CPU 读回限制，建议 ≥ 4 帧）。

**成本**：
- 新增 1 个 WGSL shader + 1 条 compute pipeline + 每 mip/face 一个 storage view；
- 删除约 50 行 CPU 读回代码（`finish()`）；
- 需要 CPU/GPU 卷积的**数值等价性验证**（golden 序列、float 精度差异）；
- 预计工作量：1 个完整工作单元（含契约 + 截图验收）。

**风险**：
| 风险 | 应对 |
|---|---|
| CPU f32 与 GPU f32 的 `pow`/`acos` 精度差异 | 允许 1e-3 容差；截图对齐不要求逐字节 |
| 逐面逐 mip 的 bind group 数量（4 mip × 6 face = 24 组/探针） | 低频操作，可接受；或改 D2Array 视图减少到 4 组 |
| 读回被移除后失去"捕获内容诊断"手段 | 用 compute 输出 mip 0 的抽样读回做测试专用路径（不影响生产） |

## 5. 方案原文其余条款的可行性

| 条款 | 可行性 | 建议 |
|---|---|---|
| `#[serde(tag = "kind")]` 区分 file/capture | 可行，但**会破坏老 JSON**（老格式无 tag） | 保留当前 `untagged` —— 更优，零迁移 |
| 六面 RT "带完整 mip 链" | 可行（Rgba16Float 支持 mip） | 但 compute 卷积只需 mip 0 源；目标 array 已带 mip 链 |
| 节点标记 `exclude_from_probe_capture` | 可行（加一个 bool 字段 + groups 过滤） | 当前 `env_probe.x=0` 已防反馈；节点标记能额外避免"球自身挡住反射"，是**画质增强**，非必需 |
| `env_probe` 增加启用/刷新标志 | 已实现（`probe_meta.x` / `data[6]`） | 无需改动 |

## 6. 结论

**可以按方案原文实现 GPU compute 卷积**，所有 wgpu 30 / naga 30 技术障碍已通过实测排除。当前 CPU readback 实现是"能跑通"的务实版本，但主线程同步阻塞是真实痛点，值得升级。

建议决策：
- **要做**：把 P2 卷积升级为 GPU compute，消除同步阻塞；
- **不做**：不改 serde 方案（untagged 更优）、不强制节点排除标记（当前反馈防护已够）；
- **后续**：若 capture 频率要提高到每帧，再考虑 GPU compute + 多探针轮转。
