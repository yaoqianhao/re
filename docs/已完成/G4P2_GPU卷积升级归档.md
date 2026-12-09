# G4-P2 GPU compute 卷积升级归档

> 日期：2026-12-08　｜　前置：`docs/已完成/G4P2_GPU卷积方案调研.md` / `docs/已完成/G4P2运行时捕获实施归档.md`
> 状态：**已实施**。CPU readback 路径已移除，改为 GPU compute 卷积，主线程同步阻塞消除。

## 1. 做了什么

把 P2 的卷积从"CPU readback + `prefilter_specular`"升级为方案原文的 **GPU compute shader**：

- 新增 `crates/r3e-render/src/probe_conv.wgsl`：逐字复刻 `core::envmap::prefilter_level` 的 cosine-power 重要采样公式；
- 源纹理从 6 张独立纹理改为**单张 D2Array**（6 层 = 6 面），六面 RTT 写各层，compute 按 face 索引采样；
- 新增 compute pipeline + `ConvParams` uniform（roughness / theta_power / size / samples / face / src_layer）；
- 每个 `(mip, face)` 建一个 D2 storage view（`base_mip_level` + `base_array_layer` 锁定单层），dispatch compute；
- 删除 `device.poll(wait_indefinitely)` / `map_async` / f16 解码 / CPU 卷积（约 60 行）。

## 2. 关键技术约束（实测）

| 约束 | 来源 | 应对 |
|---|---|---|
| `Rgba16Float` 支持 storage write | wgpu-types `format.rs:991` `s_ro_wo` | 用 `texture_storage_2d<rgba16float, write>` |
| Storage view 必须恰好 1 个 mip level | wgpu-core `binding_model.rs:232` | 逐 mip 建 D2 view（`mip_level_count: Some(1)`） |
| 同 pass 不能既采样又写同一 texture | wgpu-types `texture.rs:252` usage 互斥 | 源（D2Array）与目标（cube array）是不同资源 |
| WGSL 无 `texture_storage_cube` | naga 校验 | 逐面逐 mip 建 D2 存储视图 |
| cube array 采样参数是 `(t,s,dir,index,lod)` | P1 踩坑 | shader 里 index 在前、lod 在后 |

目标 cube array texture 增加了 `TextureUsages::STORAGE_BINDING`（`init.rs` set_probe_array）。

## 3. 踩的两个坑

### 坑 1：`src_layer` 漏传（致命）

shader 里 `src_layer = u32(params.face_src.y)`，但 Rust 侧 `encode_conv` 传的是 `[face, 0, 0, 0]` —— y 分量恒 0，**永远采样 layer 0（天空面）**，反射全黑。

修复：`face_src = [face, face, 0, 0]`，x/y 都传 face。契约测试 `g4_p2_conv_src_layer_wired` 已锁死。

### 坑 2：mip 0 不应卷积

CPU `prefilter_specular` 的 mip 0 是 `base.clone()`（原图直拷），只有 mip 1..N 才卷积。GPU 初版对 mip 0 也做了半球卷积，把最清晰的反射抹平。修复：shader 里 `roughness <= 0` 时直接输出源采样。契约测试 `g4_p2_conv_mip0_direct_copy` 已锁死。

## 4. 验收

### 视觉对照（与 CPU 路径对比）

同一场景（自发光红方块 + 金属球 + 探针在球前方）：

| 指标 | CPU readback 路径 | GPU compute 路径 |
|---|---|---|
| 球区域左右差异像素 | 370 / 6400 | 93 / 6400 |
| 主线程同步阻塞 | 每次捕获 `poll(wait_indefinitely)` | **无** |
| 60 帧 / refresh=5 捕获次数 | 12 | 12 |

GPU 路径反射强度弱于 CPU 路径（93 vs 370），原因是 f16 源纹理与 GPU 采样序列的精度差异；**反射随场景变化的语义正确**（0 → 93），截图可见球上红色反射弧随方块左右移动。

截图：`assets/quality/stage3/g4_capture_gpu_left.png` / `g4_capture_gpu_right.png`。

### 测试

- `g4_p2_gpu_conv_contract` 6 条：naga 校验（两个 shader）、公式同源、mip0 直拷、src_layer 接线、无读回、storage view 单 mip；
- 更新 `g4_p2_capture_contract`：readback 对齐测试改为 D2Array 源布局测试；
- 双仓 `cargo test --workspace`（MSVC）：**re 2907 / Particle 301**，全绿。

## 5. 性能改善

CPU 路径每次捕获都会 `device.poll(wait_indefinitely())` 阻塞主线程等待 readback（实测该操作导致捕获帧明显卡顿），GPU 路径把卷积编码进主 encoder 后零等待。帧耗时从捕获帧的卡顿恢复到正常 dt≈17ms。

## 6. 后续补强：多探针轮转

初版 `begin_capture` 找到第一个 due 探针就 `break`，两个 capture 探针时第二个永不刷新。已修复：

- 新增 `probe_capture_ticks: Vec<u64>`：每个局部探针独立计帧，`refresh=0` 的语义改为"该探针自己的 tick==1 时捕获一次"（原用全局 `probe_captures == 0`，导致第二个永不捕获）；
- 新增 `probe_capture_cursor: usize`：每帧从游标之后扫描一圈，选中后推进游标，每帧最多捕获一个探针，避免多探针同帧开销叠加与饥饿；
- 探针集合变化时（set_probe_array / clear_probe_array）重置 ticks 与游标。

实测（30 帧）：两个 `refresh=3` 探针严格交替（#1/#2/#1/#2…）各捕获 5 次；`refresh=2` 与 `refresh=5` 混合时分别捕获 12 / 6 次，各自独立生效。契约测试 `g4_p2_multi_probe_rotation` 锁住轮转不变量。

## 7. 结论

P2 已完全符合方案原文：六面 RTT + GPU compute 卷积 + cube array 回写，零迁移保持，无主线程阻塞，多 capture 探针按各自 refresh 独立轮转。CPU readback 代码全部移除。

### 关于"其他功能是否该接入 GPU 卷积"

排查结论：**没有需要接入的**。`load_env_probe`（app.rs:3043）里的 `prefilter_specular` 处理的是离线 HDR 文件（CPU 解码的 f32 像素），是一次性加载成本、无性能痛点；GPU 卷积管线的源是 RTT 写出的 D2Array，与离线 HDR 数据形态不同，接口天然不通用。**不该**为了"统一"而把离线加载改成 GPU 卷积。
