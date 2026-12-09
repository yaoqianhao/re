# 粒子渲染契约（阶段 2：真实渲染与材质基础）

> 版本：0.1.0
> 状态：基于当前代码事实（引擎 `4778dd2`，粒子库 `6fba22f`，2026-12-03）。
> 文档定位：描述**两侧已实现的渲染行为**与相互约定，是阶段 2 剩余工作（Task #13/#14/#15/#16/#18）的公共依据。不描述未实现的能力。

---

## 1. 两侧分工

| 职责 | 归属 | 代码位置 |
|---|---|---|
| 场景 HDR 目标、深度、后处理、色调映射 | 引擎渲染层 | `r3e-render/src/postfx.rs`、`renderer/frame.rs` |
| 粒子模拟（CPU/Vulkan/wgpu 常驻） | 粒子库 | `particle-runtime/src/gpu/wgpu_backend.rs` 等 |
| GPU Sprite 粒子绘制（引擎 wgpu 路径） | 引擎渲染层 | `r3e-render/src/gpu_particle.rs` + `gpu_particle.wgsl` |
| CPU Sprite 粒子绘制 | 引擎渲染层 | `r3e-render/src/particle.rs` + `particle.wgsl` |
| 材质资产（贴图/tint/emissive/混合/溶解/UV/软粒子参数） | 粒子库定义 | `particle-core/src/lib.rs` `MaterialAsset` |
| 编辑器 Vulkan 预览 | 粒子库 | `particle-editor`（ash 路径，与引擎渲染器不同实现） |

**接口数据流**：粒子库只产出「活跃粒子数据 + 计算编码」（`ResidentSimulator::encode_step`），引擎侧自行实现绘制并消费 `MaterialAsset` 的渲染字段；粒子库不持有引擎设备。

## 2. HDR 颜色管线

```text
主通道(Rgba16Float 线性, MSAA 4x resolve)
  ├─ opaque(写深度) → terrain → transparent(远→近,不写深度)
  ├─ CPU 粒子（alpha 混合，不写深度）
  └─ GPU 粒子（按材质混合，不写深度）
        │
bright_pass → bloom 3级降采样/回叠
        │
composite：hdr + bloom·强度 → exposure → tonemap(clamp/Reinhard/ACES) → FXAA
        │
sRGB surface → 文本/UI（composite 之后，不受曝光/色调映射影响）
```

约定：

1. **粒子着色器输出线性 HDR 颜色**，不预编码 sRGB；发射超过 1.0 的值（如 emissive 增强）允许并会被 Bloom 拾取。
2. **贴图上传为 sRGB 格式**（`Rgba8UnormSrgb`，`gpu_particle.rs:284`），硬件解码到线性后再参与混合——资产里的贴图颜色值按 sRGB 语义解释，与编辑器预览一致。
3. **曝光与色调映射是场景级配置**（`Scene.postfx`：`exposure`、`tonemap: clamp|reinhard|aces`）。粒子材质不感知曝光，资产调色在粒子侧完成、场景调色在 composite 完成，两者叠加。
4. 数值公式的权威实现是 `r3e_core::postfx`，`postfx.wgsl` 由 `tests/shader_wgsl.rs` 常量比对锁定；修改后处理公式必须两侧同步。
5. 标杆场景（`magic_energy_scene.json`）使用 exposure 0.35 + ACES + Bloom；粒子材质的 HDR 自发光在该配置下验收。

## 3. 深度与透明

### 3.1 深度行为

| 项 | 约定 |
|---|---|
| 深度格式 | 引擎 `renderer::DEPTH_FORMAT`（Depth32Float），主通道 MSAA 深度仅供本通道测试 |
| 粒子深度测试 | `LessEqual`、**不写深度**（CPU/GPU 两条路径一致） |
| 软粒子 | GPU 路径已实现：采样场景深度 → 线性化 → `soft_fade = clamp(diff / soft_distance)`（`gpu_particle.wgsl:113-127`），由材质 `soft_distance` 控制、`depth_flags.z` 开关 |
| 软粒子输入 | 绑定主通道单采样深度视图（`depth_view`）；MSAA 深度 resolve 前的单采样深度由预通道写好 |

### 3.2 排序

- 场景半透明实例：组间「由远及近」（`instancing.rs` `pending_transparent.sort_by`），组内保持首次出现顺序。
- **粒子层**：首版排序已落地——模拟层按视深分桶（64 桶，远在前）重排 render 索引（`encode_step_with_sort_view`，引擎 `encode()` 默认启用），vertex shader 查 `sorted_indices`。桶内顺序任意（分桶粒度）。
- 粒子绘制在场景透明段之后：粒子永远叠在场景透明物体之上。这是**已知限制**，不是正确排序。
- 逐粒子排序的首版方案在 Task #15 落地；落地前此限制写入验收记录。

## 4. 混合模式

| 资产值（粒子库 `validate_material`） | 引擎 GPU 粒子 | 引擎 CPU 粒子 | 混合公式（线性空间） |
|---|---|---|---|
| `alpha` | ✅ | ✅ | `src*srcA + dst*(1-srcA)` |
| `additive` | ✅ | — | `src*srcA + dst`；alpha 通道 `srcA + dstA` |
| `premultiplied` / `premultiplied_alpha` | ✅ | — | `src + dst*(1-srcA)` |
| `multiply` / `screen` / `opaque` / `subtract` / `reverse_subtract` / `min` / `max` | ❌ 明确报错 | — | 资产校验通过但引擎渲染拒绝 |

约定：

1. 资产校验（粒子库）与渲染支持（引擎）是**两层能力**：校验通过不代表引擎可渲染；引擎遇到不支持的值必须明确报错字符串（当前行为：`GPU sprite renderer does not support blend_mode '{other}'`），不得静默回退。
2. 阶段 2 验收只覆盖 `alpha` / `additive` / `premultiplied` 三条已实现管线；其余模式保持「校验通过、渲染拒绝」的明确边界。
3. CPU Sprite 路径当前固定 `ALPHA_BLENDING`；GPU 路径按材质选择管线。

## 5. 材质渲染字段（`MaterialAsset` → 引擎消费）

| 字段 | 引擎 GPU 粒子 | 说明 |
|---|---|---|
| `tint` (RGBA) | ✅ `DrawParams.tint` | 与粒子颜色、texel 三者相乘 |
| `emissive_intensity` | ✅ `material.x` | 乘入 RGB（HDR 自发光）|
| `blend_mode` | ✅ 管线选择 | 见 §4 |
| `texture_path` | ✅ provider 解析 | **仅 png/jpg/tga/bmp**（`r3e-asset::load_texture_image`）；**DDS 不支持**（粒子库编辑器支持 DDS——两侧差异，见 §7）|
| `soft_distance` | ✅ `material.y` | 深度驱动的软粒子淡出距离 |
| `dissolve_amount` / `dissolve_edge` | ✅ `material.z/w` | 噪声遮罩溶解 + 边缘（`gpu_particle.wgsl:100-107`）；runtime 可由 `set_particle_dissolve` / `set_particle_dissolve_with_edge` 逐帧改写实例材质（下一帧 draw 生效，不重 spawn）|
| `uv_scroll` | ✅ `uv_anim.xy` | UV 滚动 |
| `sub_uv_tiles` | ✅ `uv_anim.zw` | 序列帧分格 |

CPU Sprite 路径当前只消费粒子颜色（无材质贴图/tint 传递）——材质是 GPU 路径能力。

## 6. 资源与同步约定

1. 引擎拥有设备、队列、编码器与提交；粒子库的 `ResidentSimulator` 只编码计算、不提交、不等待（`encode_step` 由引擎在帧编码器上调用）。
2. 每实例独立 `ResidentSimulator`；GPU 错误使实例 `failed` 并上报，不影响其他实例。
3. 粒子缓冲常驻 GPU；不逐粒子回读；`alive_count` 不提供同步读回。
4. 需要排列 Burst 的资产必须走 `encode_step_with_burst_events`（旧接口遇 `layout_mode` 资产明确报错）。引擎当前用旧接口 `encode_step`——引擎侧资产没有排列 Burst 时可用，接入方启用排列资产时必须切换接口。
5. 纹理缓存按路径去重（`resolve_texture`），失败只记一次并回退白色纹理；`set_texture_provider` 由引擎运行时注入 `FsUiImageProvider`。

## 7. 已知差异与缺口（阶段 2 剩余工作的依据）

| # | 差异/缺口 | 影响侧 | 对应任务 |
|---|---|---|---|
| 1 | **DDS 贴图**：粒子库编辑器支持（image crate `dds` feature），引擎 `r3e-asset` 不支持（只有 png/jpg/tga/bmp）——同一资产在编辑器可见贴图、引擎中回退白色纹理 | 引擎 | Task #13 |
| 2 | **逐粒子排序**：首版已落地——视深 64 桶计数排序（远在前）。排序 shader `particle_sort.wgsl` 位于**粒子库仓库** `Particle/crates/particle-runtime/src/shaders/`，由 `encode_step_with_sort_view` 编码；引擎侧只传视深行、消费 `sorted_indices`，不含该 shader。已知边界：桶内无序、粒子层仍在场景透明段之后（particle-last）、additive 本就与顺序无关。更高质量 OIT 留作成本评估 | 引擎+粒子库 | Task #15 ✅ |
| 3 | **CPU Sprite 无材质**：贴图/tint/emissive 仅 GPU 路径消费 | 引擎 | 记录为能力边界 |
| 4 | **编辑器预览 vs 引擎渲染器**：对照记录已完成（`docs/已完成/EDITOR_ENGINE_PARITY.md`）——模拟层共享、差异全部在绘制端（编辑器无贴图/UV 动画/溶解/排序/HDR）；**扭曲引擎未接入**（粒子库已备 wgpu 合成器 `wgpu_distortion`，引擎渲染管线无消费点），编辑器为离屏预览（测试/PNG 背景、无深度），属阶段 3 候选 | 两侧 | Task #18 ✅ |
| 5 | **混合模式值域**：资产校验范围 > 引擎渲染支持范围（§4），不支持时明确报错 | 引擎 | 已按边界原则处理，验收时记录 |
| 6 | **曝光联动**：粒子 emissive 在场景 exposure/ACES 下的最终观感需实机验收（离屏测试不等于场景通过） | 引擎 | Task #19 |

## 8. 验收口径（与 Task #19 对齐）

- 「HDR/曝光验收」= 标杆场景（exposure 0.35 + ACES）中 emissive 材质粒子的 HDR 值被正确曝光且 Bloom 响应，**在引擎窗口实机验收**。
- 「透明交错验收」= 粒子与场景半透明实例同屏，记录实际绘制顺序与视觉结果；不要求正确排序，要求行为可解释。
- 「缺资源验收」= 贴图路径不存在/格式不支持时，实例继续渲染（白纹理回退）且错误可见，不崩溃、不静默。
- 编辑器预览不等同于引擎验收；两侧差异按 §7-4 记录。
