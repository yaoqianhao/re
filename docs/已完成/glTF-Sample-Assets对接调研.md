# glTF-Sample-Assets 素材库对接调研

> 日期：2026-12-09　｜　素材库：`E:/re/glTF-Sample-Assets`（Khronos 官方，154 模型 / 2618 文件）
> 性质：调研 + 实证（方案 A 已实施，见 `glTF-Sample-Assets方案A实施归档.md`）

## 1. 素材库概况

Khronos 官方 glTF 样例库，每模型提供多种格式变体：`glTF`（分离 .gltf/.bin/贴图）、`glTF-Binary`（单 .glb）、`glTF-Draco`、`glTF-Quantized`，以及 `screenshot` 参考图。

**与本项目 PBR 系统高度契合的扩展测试模型**（共 30+ 个）：

| 类别 | 模型 | glb 内 `extensionsRequired` 实测 |
|---|---|---|
| clearcoat | ClearCoatCarPaint / ClearCoatTest / CompareClearcoat | `KHR_texture_transform`, `KHR_materials_clearcoat` |
| sheen | SheenChair / SheenChair / CompareSheen | `KHR_texture_transform`, `KHR_materials_sheen` |
| transmission | TransmissionTest / TransmissionRoughnessTest / CompareTransmission | `KHR_materials_transmission` |
| anisotropy | AnisotropyBarnLamp / CompareAnisotropy | `KHR_materials_anisotropy`, `KHR_materials_clearcoat`, `KHR_materials_volume` |
| ior / volume / dispersion | IORTestGrid / CompareVolume / DispersionTest | `KHR_materials_ior`, `KHR_materials_volume` |
| 基础 PBR | Avocado / MetalRoughSpheres | 无扩展 |

## 2. 实证结果（真实 glb 导入）

用 `r3e_asset::import_glb` 直接导入 5 个样例：

| 模型 | 结果 | 观察到的问题 |
|---|---|---|
| Avocado | ✅ 成功 | 基础 PBR 正常（1 mesh / 1 material / 3 texture） |
| TransmissionTest | ⚠️ 成功但丢扩展 | 14 材质只读出 metallic/roughness，**transmission 全丢** |
| AnisotropyBarnLamp | ⚠️ 成功但丢扩展 | `Lamp Metal` metallic=1 rough=1，**anisotropy/clearcoat/volume 全丢** |
| ClearCoatCarPaint | ❌ 导入失败 | `extensionsRequired` 含不支持扩展，gltf crate 直接拒绝 |
| SheenChair | ❌ 导入失败 | 同上（`KHR_texture_transform`） |

## 3. 根因分析（代码实证）

### 3.1 gltf crate feature 未开

`crates/r3e-asset/Cargo.toml`：
```toml
gltf = { version = "1.4", default-features = false, features = ["utils", "names"] }
```

gltf 1.4.1 支持的 PBR 扩展 feature（`KHR_materials_ior/transmission/volume/specular/texture_transform` 等）**全部未开启**，导致：
- `extensionsRequired` 里有这些扩展的模型直接解析失败；
- 即使能解析，`material.transmission()` / `ior()` / `volume()` 也不可用。

gltf 1.4.1 **不支持** clearcoat / sheen / anisotropy / dispersion（这些需手动解析 JSON extension 对象）。

### 3.2 AIR 材质结构无扩展字段

`crates/r3e-asset/src/lib.rs::MaterialInfo` 只有：
```
index, name, base_color, metallic, roughness,
base_color_texture, normal_texture, roughness_texture, ...
alpha_cutoff
```
**没有** PbrExtras 对应字段 → 即使 gltf 层读到了扩展，AIR 层也无处存放。

### 3.3 渲染层 extras 传递路径不经过 AIR

实证发现 `pbr.rs:386` 注释「PBR-5~8：由调用方在 build_full 之后从 MaterialData 覆盖」，但：
- `MaterialData` **没有** extras 字段；
- 真正的 extras 来源是 `MaterialUniform::build_full` 之后从 **`SceneMaterialKey`** 覆盖（`renderer/material.rs:478`）；
- `SceneMaterialKey` 来自场景 JSON 的 `materials[].extras`。

**结论**：当前 PBR-5~8 只能通过**场景 JSON 手写 extras** 配置，glTF 资产导入链路完全不通。

## 4. 对接方案

### 方案 A（推荐）：分两层打通

**第一层：让样例能导入（低~中复杂）**
| 项 | 内容 |
|---|---|
| A0 | `r3e-asset/Cargo.toml` 开 gltf features：`KHR_texture_transform`, `KHR_materials_ior`, `KHR_materials_transmission`, `KHR_materials_volume`, `KHR_materials_specular` |
| A1 | `MaterialInfo` 加 `extras: PbrExtras`（或 `pbr_extras: [f32;16]`）字段 |
| A2 | `gltf_import.rs` 用 gltf API 读 ior/transmission/volume，用 `material.extras()`/JSON 手动解析 clearcoat/sheen/anisotropy/dispersion |
| A3 | 保持缺省中性（PbrExtras::default），旧资产逐字节一致 |

**第二层：让 extras 到达 GPU（中复杂）**
| 项 | 内容 |
|---|---|
| B0 | `MaterialData` 加 `extras: PbrExtras` 字段（缺省 default） |
| B1 | `SceneMaterialDecl::to_material_data()` 把 `self.extras` 填进去 |
| B2 | `SceneMaterialKey::from_material` / overlay 路径保留 extras |
| B3 | `renderer/material.rs` 的 extras 覆盖改为**优先读 SceneMaterialKey、回退 MaterialData.extras** |
| B4 | 场景加载 glb 时，把 AIR 材质的 extras 写进自动生成的场景材质表（或直接在 key 里带） |

### 方案 B（轻量）：只做场景 JSON 桥接

不打通 AIR，写工具把 glTF 的 PBR 扩展**转换成场景 JSON 的 `materials[].extras`**，配合 `asset:xxx.glb#0` mesh 引用。优点是不动核心链路；缺点是需要为每个模型手写/生成场景 JSON，不适合批量验证。

**推荐 A**：一次打通，所有 30+ 扩展样例可直接用于回归验证。

## 5. 工作量与风险

| 阶段 | 规模 | 风险 |
|---|---|---|
| A0 features | 小 | 开 feature 后旧 glb 解析行为可能变化（需全量导入测试） |
| A1/A2 AIR 扩展 | 中 | clearcoat/sheen 需手动 JSON 解析（gltf crate 无 API） |
| B0~B4 GPU 链路 | 中 | MaterialData 加字段影响所有材质构造点（需补 default） |

## 6. 建议验收

1. 5 个代表模型全部导入成功；
2. ClearCoatCarPaint 导入后 clearcoat=1.0 能传到 shader（截图验证高光叶）；
3. TransmissionTest 导入后 transmission>0（截图验证折射）；
4. 旧资产（Avocado、现有 assets）逐像素零迁移；
5. 双仓全量测试 + 契约。
