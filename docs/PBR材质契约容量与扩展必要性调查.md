# PBR 材质契约容量与扩展必要性调查

> 调查日期：2026-12-07　｜　范围：`E:/re`（r3e 引擎）　｜　性质：容量评估；同日 alphaTest 已按本调查结论实施
> 配套文档：`PBR材质系统缺口与修复方案.md`、`PBR材质导入到渲染全链路梳理.md`、`SHADER_SYSTEM_SURVEY.md`
> 调查问题：uniform 保留位耗尽后，是否必须扩 uniform / 新增 bind group 槽？原 20 分量（现 96B/21 分量）与 9 槽能否承载市面常见资源？

---

## 1. 结论速览

1. **渲染契约对 glTF 2.0 核心 PBR 是够的**。核心规范只需 5 张贴图槽与十几个标量；原 80B/20 分量已覆盖核心，alphaTest 实施后扩到 96B/21 分量，`@group(1)` 仍为 9 槽，市面绝大多数通用 PBR 资产可直接落地。
2. **uniform 分量确实已用尽，但贴图内部通道没有用尽**。`roughness.A`、`occlusion.G/B/A` 恒空闲，`normal.A` 与 `baseColor.A` 在对应功能关闭时也可复用。后续多数“单标量扩展”应优先走通道打包 + 少量标志位，而不是加 bind group 槽。
3. **当前瓶颈主要是导入层贯通，不是 GPU 契约容量**。glTF / FBX / AIR 导入层仍只贯通 4 张贴图；`MaterialInfo` 没有 emissive 字段，`emissive_texture` 被硬写为 `None`，自发光贴图只有场景 JSON 能配置。`alphaMode=MASK/alphaCutoff` 已随 alphaTest 补齐；`normalScale`、`occlusionStrength`、`emissiveFactor` 仍未解析。
4. **新增 bind group 槽只在出现“塞不进现有 RGBA”的独立资源时才必要**。全套 `KHR_materials_*` 叠加可到约 20 个纹理槽，会打穿移动端/GLES 16 纹理单元上限；这不是“多开几个槽”能解决，必须靠纹理数组、图集与 shader 变体。
5. **近期扩展路径已验证**：uniform 扩到 96B 已由 alphaTest 落地（连续阈值场景）；bind group 槽保持 9 个不动。后续布尔密集能力再考虑 u32 位掩码；alphaBlend 才需要管线变体。

---

## 2. 本地契约容量审计

### 2.1 uniform：20/20 已占满

`crates/r3e-render/src/pbr.rs` 的 `MaterialUniform` 与 `shader.wgsl::Material` 严格镜像，`uv_scale` 偏移 64、总长 80 字节由契约测试锁定。

| 偏移 | vec4 | 分量占用 |
|---|---|---|
| 0 | `base_color` | RGB 染色 + A 输出 alpha |
| 16 | `params` | metallic / roughness / 有底色图 / 视差强度 |
| 32 | `emissive` | RGB 自发光 + A 遮罩开关 |
| 48 | `params2` | 法线 / 粗糙 / AO / 自发光四张贴图开关 |
| 64 | `uv_scale` | uv 倍率 XY + AO 合并 + metallic 合并 |

保留位演变：`params.w`、`emissive.a`、`params2.w`、`uv_scale.z/w` 曾为空；S4-A 吃掉 `params2.w` 并新增 `uv_scale` 第五 vec4，G1 / emissive A / AO 合并 / normal A 视差又吃掉其余四个。**现在没有保留位**。

### 2.2 bind group：9 槽固定，采样预算仍有余量

`renderer/material.rs` 的 `BindGroupLayoutDescriptor` 固定 9 个 entry，全部 `FRAGMENT` 可见：

| 槽 | 资源 | 格式 |
|---|---|---|
| b0 | `u_material` | uniform 80B |
| b1 | `t_base_color` | sRGB D2 |
| b2 | `s_base_color` | ClampToEdge 采样器 |
| b3 | `t_normal_map` | 线性 D2 |
| b4 | `t_roughness_map` | 线性 D2（G=粗糙，B=金属，R=AO 合并） |
| b5 | `t_occlusion_map` | 线性 D2 |
| b6 | `t_env_cube` | HDR Cube |
| b7 | `t_emissive_map` | sRGB D2 |
| b8 | `s_uv` | Repeat 采样器 |

片元阶段实际 sampled texture 约 8 个（上述 6 张 + `group(3)` 的 2 张阴影 depth array），采样器约 4 个（Repeat/Clamp + 2 个 comparison）。相对 WebGPU/GLES 常见的每阶段 16 单元上限，**仍有 6~8 个纹理槽的理论余量**，但这不等于应该常驻占用。

### 2.3 真正空闲的是贴图通道

| 绑定 | 已用通道 | 空闲通道 | 说明 |
|---|---|---|---|
| b1 baseColor | RGB | **A** | 当前输出 alpha 只来自顶点色 × `base_color.a`，贴图 A 被丢弃；glTF 的 cutout/透明正需要它 |
| b3 normal | RGB | A（条件性） | A 已作视差高度；`params.w=0` 时语义上空闲 |
| b4 roughness/MR | G 粗糙、B 金属、R AO（packed） | **A**；独立图时 R 也空 | 最适合塞 clearcoat 强度/粗糙度、transmission、thickness 等单标量 |
| b5 occlusion | R | **G/B/A** | 独立 AO 图时三通道全空；合并时该槽跳过采样 |
| b7 emissive | RGB + A 遮罩 | 无 | 已占满 |
| b6 env cube | RGB | 无 | 已占满 |

**判断**：如果未来只是增加“强度/厚度/粗糙度”这类标量属性，数据载体是够的，缺的是“怎么解释这些通道”的 uniform 标志位与收敛规则。

### 2.4 导入层贯通缺口（容量之外）

| 现象 | 证据 | 影响 |
|---|---|---|
| glTF 自发光贴图未导入 | `gltf_import.rs:367-404` 只登记 BaseColor / Normal / MetallicRoughness / Occlusion 四槽；`material.emissive_texture()` 从未调用 | 市面带 `emissiveTexture` 的 glTF 资产导入后不发光 |
| `MaterialInfo` 无 emissive 字段 | `r3e-asset/src/lib.rs:143-165` | 导入层无法承载该语义 |
| 装配点硬写空 | `texture_import.rs:203` `emissive_texture: None` | 资产侧恒无自发光贴图，只有场景 JSON 能补 |
| 其他 glTF 参数未解析 | `normal_scale` / `occlusion_strength` / `emissive_factor` 仍零命中；`alphaMode=MASK` / `alphaCutoff` 已随 alphaTest 解析 | 法线强度、AO 强度仍走默认；MASK 裁剪已支持，BLEND 仍属后续能力 |
| AIR `double_sided` 仅声明未使用 | `air_import.rs:350`，无后续引用 | AIR 侧双面语义丢失 |

结论：**“契约能不能承载”和“资源进不进得来”是两件事**。当前答案分别是“核心能承载”和“导入层还没完整承载”。

---

## 3. 市面资源覆盖判断

### 3.1 分层覆盖

| 档位 | 资源范围 | 纹理槽需求 | 当前引擎 |
|---|---|---|---|
| A 核心 PBR | BaseColor / MR / Normal / AO / Emissive | 4~5（ORM 打包后 4） | **完全覆盖**（但 emissive 需场景 JSON） |
| B 常用扩展 | clearcoat、transmission、volume、ior、sheen、specular、iridescence、anisotropy | 朴素做法 10~14，通道打包后 6~8 | **通道可承载，标志位不足** |
| C 全套扩展 | 上述全部 + diffuse transmission + spec-gloss 兼容 | 约 20 | **不能常驻承载**，需变体 + 纹理数组 |

 Khronos 已批准的材质扩展包括 `anisotropy`、`clearcoat`、`dispersion`、`emissive_strength`、`ior`、`iridescence`、`retroreflection`、`sheen`、`specular`、`transmission`、`unlit`、`variants`、`volume`；`diffuse_transmission` 处于 RC，`subsurface` 处于 Initial Draft。官方示例 StainedGlassLamp 同时用 clearcoat/transmission/volume/ior/variants，但把 transmission 与 clearcoat 打包进同一张图的 R/G 通道——说明**扩展资源本身也默认走通道复用**。

### 3.2 扩展按需求类型分类

| 类型 | 代表扩展 | 需要什么 | 是否要新 bind 槽 |
|---|---|---|---|
| 纯标量 | `emissive_strength`、`ior`、`dispersion`、`retroreflection`、`unlit` | uniform 位 | 否 |
| 单通道贴图 | `transmission` R、`volume.thickness` G、clearcoat 强度/粗糙度 RG、iridescence R/G、anisotropy | 空闲通道 + 解释标志 | 否 |
| 独立颜色/法线图 | clearcoatNormal、sheenColor、specularColor、diffuseTransmissionColor | 新纹理槽或图集 | 是（或复用图集） |
| 透明/裁剪 | `alphaMode=MASK/BLEND`、`alphaCutoff` | MASK 只需 baseColor.A + shader discard；BLEND 才要 blend/depth 管线变体 | 否（MASK 已实现；BLEND 需变体） |

### 3.3 仓库资产实测

扫描 `E:/re/assets` 共 83 个 JSON / 211 个 PNG / 54 个 Rhai / 43 个 RON：

- **没有** `.glb` / `.gltf` / `.fbx` / `.air` 模型资产；PBR 验收全部由程序化几何 + 场景 JSON + 生成贴图完成。
- 22 个 JSON 含 `materials[]`，共 15 条材质记录；字段覆盖：`name/metallic/roughness` 各 15，贴图槽 `metallicRoughness` 4、`albedo` 3、`normal` 3、`occlusion` 2、`emissiveMap` 2；`emissiveAlphaMask` 2、`parallaxStrength` 3（值 `0 / 0.04 / 0.1`）、非默认 `uvScale` 3。
- 5 个贴图槽在场景 JSON 中均有样例，说明**场景材质表这一路把契约用满了**；但外部模型导入这一路缺少真实资产验证，且存在 §2.4 的贯通缺口。

---

## 4. 未来需求分级

| 优先级 | 需求 | 触发场景 | 当前状态 | 建议动作 |
|---|---|---|---|---|
| 高 | `alphaTest` / MASK | 树叶、栅栏、镂空字形、电商透明贴图 | **已完成（2026-12-07）** | 解析 glTF `alphaMode/alphaCutoff`；96B `alpha.x` 存阈值；shader discard；无新 bind 槽、无新管线 |
| 高 | 导入层补 emissiveTexture | 市面 glTF/FBX 常规自发光资产 | 场景 JSON 可配，资产导入不可 | 给 `MaterialInfo` 加 emissive 字段，四导入器贯通；不改 bind group |
| 中 | clearcoat / transmission / ior / sheen / anisotropy | 车漆、玻璃、织物、拉丝金属 | 数据通道够，标志位不够 | 96B 或 u32 位掩码 + 通道打包；优先单通道属性 |
| 中 | `KHR_texture_transform` / 第二套 UV | DCC 导出的偏移旋转贴图、复杂 UV 集 | 仅全局 `uv_scale.xy`，`zw` 已被合并标志占用 | 96B 加 transform vec4；第二套 UV 另论顶点 location |
| 中低 | 动态/区域 IBL | 移动物体反射变化、多房间探针 | 单张静态 cube（b6） | 需要 texture array + storage buffer → **新增 bind 槽**才合理 |
| 低 | 全套 `KHR_materials_*` 常驻 | 通用 glTF 查看器 | 做不到 | 变体 + 纹理数组/图集；不要做 uber shader |

---

## 5. 扩展路径必要性判断

| 路径 | 触发条件 | 改动面 | 风险 / 代价 | 本次判断 |
|---|---|---|---|---|
| 扩 uniform 到 96B | 需要连续值（transform、alphaCutoff、ior、强度组合） | `pbr.rs` + `shader.wgsl::Material` + 偏移契约测试 + 上层 DTO/schema | 中；16B 对齐无额外填充，但必须两侧同步 | **已由 alphaTest 采用**，bind group 保持 9 槽 |
| u32 位掩码打包布尔 | 只需要一堆 0/1 开关 | 打包层 `bitcast` + shader 取位 + 收敛规则 | 中；可读性/调试性下降，不适合连续值 | 布尔密集时采用 |
| 新增 bind group 槽 | 出现无法塞进现有 RGBA 的独立纹理/缓冲 | BGL 9→N、shader 声明、entries、兜底资源、pipeline layout、缓存失效 | 高；移动端纹理单元上限，且需重新验收兼容性 | **暂不必要**，仅区域 IBL/新资源类型时启动 |
| 管线变体 | alphaBlend / doubleSided | blend/depth 状态、透明排序、导入层 alphaMode | 高；属于语义必需，无法用 uniform 位替代 | alphaTest 实测不需要新管线；alphaBlend 才必须做 |
| 纹理数组 / 图集 | 槽位需求 >8 或全套扩展 | 上传路径、UV/切片索引、变体 | 高 | 远期，按需求启动 |

移动端/GLES 与 WebGPU 兼容模式的典型硬限制是每阶段 16 个纹理单元。当前主 shader 约用 8 个 sampled texture，理论上有余量；但若把扩展做成“常驻全开”，10~14 个扩展纹理 + 阴影 + IBL 很快就会撞顶。外部实践建议：**单材质贴图槽超过 8 就强制打包，超过 12 就拆 shader 变体**。

---

## 6. 建议的验收与触发口径

- 任何新标志仍遵守零迁移：缺省 `0/false`，导入层不置位，旧场景逐像素一致。
- 新增 uniform 位必须有 CPU 偏移测试 + shader 通道/分支测试 + 固定相机截图；本次调查类变更不新增截图。
- 新增 bind group 槽前，先证明该数据无法复用 `roughness.A` / `occlusion.GBA` / 图集；否则优先通道打包。
- 外部资产接入前，emissiveTexture 仍待补；alphaMode=MASK 已支持，BLEND 需作为独立能力排期。否则“能承载市面资源”的结论只在场景 JSON 路径成立。

---

## 7. 归档状态

- 本文档为调查归档，**未提交**；同日 alphaTest 的实施文档与代码也未提交。`E:/re` 工作区遗留的 `crates/r3e-runtime/src/app.rs`、`assets/quality/stage3/fx21a_profile_scene.json`、`assets/quality/stage3/quality/` 保持原样，未混入本次输出。
- 调查本身无新增渲染能力；后续 alphaTest 已按 §6 口径补 `alpha_test.png` 固定相机截图与双仓库全量测试。
