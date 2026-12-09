# 阶段 A：严格校验解锁的 5 个样例 —— 出错原因详解

> 日期：2026-12-09
> 对应提交：`c067154`（A1 严格校验修复）
> 用户要求：先完成阶段 A，并详细说明因 A 通过的几个样例具体出错原因

---

## 1. 共同根因：KHR_animation_pointer 与 gltf-json 1.4 的结构冲突

### 1.1 gltf-json 的硬性要求

`gltf-json 1.4` 定义 animation channel 的目标为：

```rust
pub struct Target {
    pub extensions: Option<...>,
    pub node: Index<scene::Node>,        // ← 必需字段，无 #[serde(default)]
    pub path: Checked<Property>,         // ← 仅接受 translation/rotation/scale/weights
}
```

即：**每个动画通道必须指定一个节点（node）和一个标准属性（path）**。

### 1.2 扩展的做法

`KHR_animation_pointer` 重新定义了寻址方式——不指向节点的 TRS，而是指向**任意 JSON 路径**：

| 目标类型 | pointer 示例 |
|---|---|
| 材质颜色 | `/materials/0/pbrMetallicRoughness/baseColorFactor` |
| 纹理偏移 | `/materials/N/extensions/KHR_materials_specular/.../KHR_texture_transform/offset` |
| 节点可见性 | `/nodes/5/extensions/KHR_node_visibility/visible` |

对应 JSON：
```json
"target": {
  "extensions": {
    "KHR_animation_pointer": { "pointer": "/materials/0/.../baseColorFactor" }
  },
  "path": "pointer"     // ← 不是标准 Property；也没有 node 字段
}
```

### 1.3 两层失败

| 层 | 失败点 | 表现 |
|---|---|---|
| **反序列化** | `Target.node` 缺字段 | `missing field 'node' at line X column Y` |
| **语义校验** | `Checked<Property>` 不认 `"pointer"` | `attempted to unwrap an invalid item`（validation.rs:65） |

关键认知：`from_slice_without_validation` **只跳过第二层语义校验**，不能跳过第一层 serde 反序列化——所以仅放宽 fallback 条件（初版方案 A1 假设）无法解锁这些资产。实测证明必须做字节级修复。

---

## 2. 逐个样例详解

### 2.1 AnimatedColorsCube

| 项 | 内容 |
|---|---|
| 声明扩展 | `KHR_animation_pointer`（usage） |
| 严格校验错误 | `missing field 'node' at line 81 column 6` |
| 错误位置 | `animations[].channels[].target`，`{"path":"pointer"}` |
| pointer 通道数 | **1** |
| pointer 目标 | `/materials/0/pbrMetallicRoughness/baseColorFactor`（材质基色动画） |
| 修复 | 剔除该通道；立方体几何 + 4 材质保留 |
| 导入结果 | 4 网格 / 96 顶点 / 48 三角 / 4 材质 |
| 截图 | 105 KB + GIF 237 KB |
| 画面状态 | 立方体离相机过近、占满画面（工具相机问题，非导入错误） |

### 2.2 AnimationPointerUVs

| 项 | 内容 |
|---|---|
| 声明扩展 | 12 个材质扩展 + `KHR_animation_pointer`；required: unlit / lights_punctual |
| 严格校验错误 | `missing field 'node' at line 7412 column 11` |
| 错误位置 | 同上，第 7412 行的 `{"path":"pointer"}` |
| pointer 通道数 | **103**（全库最多） |
| pointer 目标 | `/materials/1..78` 的 specular 贴图 / texture transform offset、rotation 等 |
| 修复 | 剔除 103 个 pointer 通道；**其余 78 材质 + 7 贴图完整保留** |
| 导入结果 | 106 网格 / 178,821 顶点 / 59,607 三角 / 82 材质 / 7 贴图 |
| 截图 | 253 KB |
| 画面状态 | 可见球体阵列，但部分被裁切、UV 文字镜像（工具相机/UV 约定问题） |

### 2.3 CubeVisibility

| 项 | 内容 |
|---|---|
| 声明扩展 | `KHR_animation_pointer` + `KHR_node_visibility`（required） |
| 严格校验错误 | `missing field 'node' at line 11 column 181` |
| 错误位置 | 单行紧凑 JSON 的 `channels[0].target` |
| pointer 通道数 | **1** |
| pointer 目标 | `/nodes/5/extensions/KHR_node_visibility/visible`（节点闪烁显隐） |
| 修复 | 剔除该通道；5 个网格全部保留（静态全可见） |
| 导入结果 | 5 网格 / 120 顶点 / 60 三角 / 3 材质 |
| 截图 | 93 KB，红/绿/蓝三个立方体清晰可见，**画面正确** |

### 2.4 LightVisibility

| 项 | 内容 |
|---|---|
| 声明扩展 | `KHR_animation_pointer` + `KHR_lights_punctual` + `KHR_node_visibility`（后两者 required） |
| 严格校验错误 | `missing field 'node' at line 19 column 181` |
| 错误位置 | 单行紧凑 JSON 的 `channels[0].target` |
| pointer 通道数 | **1** |
| pointer 目标 | `/nodes/5/extensions/KHR_node_visibility/visible`（灯光闪烁显隐） |
| 修复 | 剔除该通道；几何 + 灯光数据保留 |
| 导入结果 | 1 网格 / 4 顶点 / 2 三角 |
| 截图 | 146 KB（使用背面相机 fallback，说明模型面片朝向特殊） |

### 2.5 PotOfCoalsAnimationPointer

| 项 | 内容 |
|---|---|
| 声明扩展 | `KHR_animation_pointer` + 5 个材质扩展（4 个 required） |
| 严格校验错误 | `missing field 'node' at line 195 column 11` |
| 错误位置 | 多行 JSON 的 `channels[].target` |
| pointer 通道数 | **2** |
| pointer 目标 | `/materials/2/normalTexture/extensions/KHR_texture_transform/rotation` 等（贴图旋转动画） |
| 修复 | 剔除 2 个通道；3 网格 + 9 贴图保留 |
| 导入结果 | 3 网格 / 54,933 顶点 / 18,311 三角 / 3 材质 / 9 贴图 |
| 截图 | 109 KB |

---

## 3. 修复机制的精确说明

### 3.1 保留严格校验

严格校验**始终先跑**（`Gltf::open(path)`），失败后只对三类"可恢复错误"回退：

| 错误类型 | 含义 |
|---|---|
| `Unsupported extension` | gltf-json 1.4 未实现扩展 |
| `missing field 'node'` | KHR_animation_pointer 的 target 无 node |
| `Missing data` | 扩展声明的贴图 source 缺失 |

其余错误仍按严格校验失败报错——**不放行真正的坏资产**。

### 3.2 字节级修复（针对 missing field node）

`gltf_strict_repair.rs`：

1. **文本 glTF**：解析 JSON，删除所有 `path=="pointer"` 或带 `KHR_animation_pointer` 扩展的 channel，重新序列化
2. **GLB**：解析 header + JSON chunk，修复后重新组装——**同步更新**：
   - chunk length（含 4 字节对齐 padding）
   - **GLB header total length**（offset 8）——漏掉会导致 `could not completely read the object`
3. 修复后的字节走 `from_slice_without_validation`（跳语义校验）

### 3.3 为什么"剔除通道"是正确选择

- 本引擎**不实现** animation_pointer（材质参数动画 / 节点可见性动画 / 贴图变换动画）
- 若伪造 `node: 0`，后续 `target.property().unwrap()` 仍会因 `path="pointer"` 非法而 panic
- 剔除后：全部几何、材质、贴图、标准动画（translation/rotation/scale）完整保留；静态画面正确
- 代价：pointer 驱动的动画不播放——这是**明确的能力边界**，不是数据损坏

### 3.4 画面质量的诚实说明

5 个样例的**导入**全部成功，但部分截图有相机取景问题（AnimatedColorsCube 过近、AnimationPointerUVs 裁切）。这属于 A4 工具侧范畴，不影响"资产可导入、可渲染"的结论。画面状态已逐样例记录在上表。

---

## 4. 回归数据

| 指标 | 阶段 A 前 | 阶段 A 后 |
|---|---|---|
| R1 成功 | 143 | **148** |
| R1 失败 | 10 | **5** |
| 成功率 | 93.5% | **96.7%** |
| GIF | 7 | 8 |

剩余 5 个失败：
- MeshoptCubeTest / SheenWoodLeatherSofa → 阶段 D（网格量化 / WebP 纹理）
- BoxAnimated / MetalRoughSpheresNoTextures / NodePerformanceTest → A4 工具侧截图问题

`verify` 十门全绿。


---

## 5. 阶段 A4：相机取景贴合官方 snapshot（提交 9c5c4e6）

### 5.1 根因

R1 抓取工具的 `scene_json` 只画 `asset:#0`（第一个网格），但相机按**全部网格 AABB 并集**算。
多网格资产因此画面残缺；极小尺度模型（BoomBox 0.02、MetalRoughSpheres 0.0007）
因未归一化，相机距离小于 znear=0.05 被近平面裁剪，画面空白。

### 5.2 修复

1. **场景 assets 段整体归一化 + 全网格 spawn**：`assets[].scale/position` 把资产归一到
   中心原点、最大边=1；不再只画 `asset:#0`，保留全部网格与原始相对布局
2. **相机按归一化 AABB 选视线轴**：近立方体（max/min<1.35）用经典 3/4 视角；
   扁平/细长（如圆环、球体阵列）沿最短轴俯视/侧视
3. **GIF 帧阈值按 640x360 下调** 15000→5000（静态图 1280x720 保持 25000）

### 5.3 效果

| 指标 | A4 前 | A4 后 |
|---|---|---|
| R1 成功 | 148 | **151** |
| GIF | 8 | **13** |
| 失败 | 5 | **2**（仅阶段 D 两项） |

关键样例取景：
- NodePerformanceTest：完整圆环居中俯视，与官方一致
- MetalRoughSpheresNoTextures：7×6 球阵完整居中
- AnimatedColorsCube：4 个立方体全可见
- BoomBox：标准 3/4 视角，提手/天线/网罩可辨
- CubeVisibility：红/绿/蓝三立方体清晰

与官方的剩余差异：MetalRoughSpheres 官方为正视平视，本工具为斜俯视（球阵无重叠 issue，
但角度不同）；背景色为工具统一深蓝灰，非逐模型匹配。不影响画面完整可辨的目标。
