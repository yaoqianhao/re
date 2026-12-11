# AnimatedColorsCube GIF 差异调查

> 日期：2026-12-10
> 触发：用户报告 R1 生成的 GIF 与官方 `Models/AnimatedColorsCube/screenshot/` 下的 GIF 有区别
> 结论（已解决）：差异来自颜色动画通道 `KHR_animation_pointer` 未实现；现已完整实现，R1 GIF 与官方一致（上方方块红→绿变色）。

---

## 1. 两边的 GIF 基本信息

| | 官方 screenshot.gif | 项目 R1 产物 |
|---|---|---|
| 尺寸 | 150×84（另有 screenshot-large.gif 800×450） | 640×360 |
| 帧数 | 18 | 12 |
| 色彩 | 256 色全局色表 | 全局 2 色 + 局部色表 |
| 背景 | 深灰紫 | 蓝灰 |

画幅/帧数/背景差异是 R1 工具的统一配置（与所有模型一致），**不是本次重点**。

## 2. 内容差异（核心）

逐帧对比（提取两边第 0 / 6 / 12 帧）：

| 帧 | 官方 | 项目 R1 |
|---|---|---|
| 0 | 上方红、左下红、中绿、右蓝（4 个方块） | 相同布局与颜色 |
| 6 | 上方**绿**、左下红、中绿、右蓝 | 上方仍**红**（与第 0 帧一致） |

**官方的上立方体在变色，项目的始终不变。** 其余方块颜色固定（红/绿/蓝是各自的静态材质）。

## 3. 根因：KHR_animation_pointer 未实现

源 glTF（`AnimatedColorsCube.glb`）动画通道：

```
anim[0] "Cube Animation"  channels=3
  ch0: target node=0, path=translation      ← 项目已处理
  ch1: target node=0, path=rotation         ← 项目已处理
  ch2: target.extensions.KHR_animation_pointer.pointer
       = "/materials/0/pbrMetallicRoughness/baseColorFactor"
       path="pointer"                       ← 项目跳过 ❌
```

`extensionsUsed = ["KHR_animation_pointer"]`。

`baseColorFactor` 通道有 **151 个关键帧**（t=0 ~ 2.5s，每 1/60 秒一帧），值在红 `(0.8,0.02,0.02)` → 绿 `(0.02,0.8,0.02)` → 蓝 `(0.02,0.02,0.8)` → 红之间循环。官方 renderer 正确驱动了它，所以上立方体持续变色。

### 项目侧现状

`crates/r3e-asset/src/gltf_anim.rs` 的通道匹配只处理三种：

```rust
match (target.property(), outputs) {
    (Translation, Translations(t)) => ...
    (Rotation, Rotations(r)) => ...
    (Scale, Scales(s)) => ...
    (property, _) => log::debug!("glTF: 动画通道 {property:?} 不支持，已跳过"),
}
```

`pointer` 通道落入最后一支被跳过。全仓库 grep 无 `KHR_animation_pointer` / `animation_pointer` 的任何处理代码。

### 不是"缺基础设施"，而是"没接线"

项目已有 `r3e-core/src/material_anim.rs`（`MaterialAnimations`，12 个通道：emissive / metallic / roughness / alpha / rim / tint_hue 等），`SceneMaterialDecl::animations` 字段也已存在。但：

1. `MaterialAnimations` 的通道是**波形参数**（`base/amp/speed/phase`，见 `ChannelDecl`），不是 glTF 的**关键帧序列**——语义不同，不能直接套用
2. 没有 `base_color` 通道（最接近的 `tint_hue` 是色相旋转，不等价于 RGBA 插值）
3. 模块注释明确写"只定义数据结构与纯函数，**不接线到渲染路径**（D2+ 的事）"

所以这不是打开一个开关就能修的，需要新增一条"关键帧驱动的材质颜色动画"链路。

## 4. 修复成本评估

要完整支持需要：

| 层 | 工作 |
|---|---|
| glTF 导入 | 解析 `KHR_animation_pointer` 的 JSON pointer 路径（`/materials/N/pbrMetallicRoughness/baseColorFactor`），读 VEC4 关键帧；`gltf` crate 的 channel.reader() 对 pointer 通道的 outputs 读取需验证 |
| 数据模型 | 新增材质颜色关键帧轨道（不与现有波形 `ChannelDecl` 混用） |
| 运行时 | 按 clip 时间求值 baseColorFactor，推送到场景材质（每帧更新 uniform） |
| 场景序列化 | 让 R1 场景的材质声明能携带/引用该轨道 |

相对可控的**局部方案**：在 glTF 导入时把 `baseColorFactor` 关键帧采样成一张小查找表，挂到 `MaterialInfo` 上；渲染侧每帧按动画时间取色。但同样要动运行时材质更新路径，不是纯导入侧补丁。

## 5. 其它差异说明

- **背景色**：R1 统一用 `background: [0.08,0.1,0.15]`（深蓝灰），官方用深灰紫——所有模型都这样，非本模型特例
- **尺寸**：R1 固定 640×360，官方 150×84 / 800×450——工具配置差异
- **帧数**：R1 固定 12 帧（`GIF_FRAMES`），官方 18 帧——工具配置差异
- **立方体数量/布局/位移**：两边一致，说明节点动画（translation/rotation）导入正确

---

## 6. 关键位置速查

| 内容 | 位置 |
|---|---|
| 动画通道匹配（跳过 pointer） | `crates/r3e-asset/src/gltf_anim.rs` `import_animations()` |
| 材质动画数据结构（波形，非关键帧） | `crates/r3e-core/src/material_anim.rs` |
| 场景材质 animations 字段 | `crates/r3e-core/src/scene_material.rs` L274 |
| 官方 GIF | `glTF-Sample-Assets/Models/AnimatedColorsCube/screenshot/screenshot.gif` |
| R1 GIF | `glTF-Sample-Assets/screenshot/R1/AnimatedColorsCube/AnimatedColorsCube_glTF.gif` |
| 源 glTF | `glTF-Sample-Assets/Models/AnimatedColorsCube/glTF-Binary/AnimatedColorsCube.glb` |


---

## 7. 解决状态（2026-12-10 实施）

已完整实现 KHR_animation_pointer 的 baseColorFactor 动画，分两次提交：

1. **导入侧**（`feat(asset): parse KHR_animation_pointer baseColorFactor`）
   - `r3e-core/src/color_anim.rs`：`ColorTrack`/`ColorKey`，线性 RGBA 采样
   - `gltf_color_anim.rs`：从通道 extras 读 pointer 路径，直接读 VEC4 accessor 关键帧
   - `gltf_strict_repair`：不再剔除 pointer 通道，改为占位 TRS + extras 提示
     （gltf-json 无法表示 pointer 通道；不处理会触发 VEC3/VEC4 断言 panic）
   - `AssetEntry::color_animations`；gltf 开启 `extras` feature

2. **运行时**（`feat(runtime): apply KHR_animation_pointer color tracks to mesh nodes`）
   - `ColorAnimInstance`（core/anim.rs）+ `Scene::color_anims`
   - `update_animations` 逐帧采样，除掉材质静态色后写回 `node.color`
     （渲染侧本就把 node.color 乘进 base color，除掉即得动画绝对值）
   - `asset_color_anim.rs`：按材质下标找网格节点并注册实例

**验证**：AnimatedColorsCube 导入解析 151 关键帧 / 2.5s；R1 GIF 第 0 帧上方红、
第 6 帧上方绿，与官方截图一致；全量 R1 345 变体 313 成功 / 32 GIF 无回归；
verify 十门绿 + clippy + lint-size + golden 未漂移。


---

## 8. 第二轮差异：GIF 时长/相位（2026-12-10 再修）

颜色动画实现后用户仍报告"略有区别"。逐帧分析两边 GIF：

| | 官方 screenshot.gif | 修复前 R1 | 修复后 R1 |
|---|---|---|---|
| 帧数 | 18 | 12 | 12 |
| 帧延迟 | 首帧 50cs 段 ×3 + 10cs | 全 10cs | 全 25cs |
| 总时长 | **3.0s** | **1.2s** | **3.0s** |
| 颜色轨迹 | 红→绿→蓝→绿→红 | 红→绿（截断） | 红→绿→蓝→绿→红 ✅ |

**根因**：R1 固定 `GIF_FRAMES=12`、`GIF_FRAME_STEP=4`、`GIF_DELAY_MS=100`，
只截取动画前 ~0.7s 且以 1.2s 播放，远短于 3s 动画周期——上方方块到绿就停，
看不到蓝和回红。

**修复**（`feat(r1,gif): cover full animation cycle`）：
- CLI 新增 `--fixed-dt <秒>`：抓帧相位不受墙钟负载影响
- `r1_capture` 从 dump 报告读动画时长（只认"条轨道"行，避免把颜色轨道
  的 `2.50s` 误当动画时长），据此推导帧步与 GIF 帧延迟；无时长时回退旧常量

验证：GIF 3.0s / 12 帧，颜色红→绿→蓝→绿→红完整循环，官方一致；
全量 R1 345 变体无回归。**代价**：全量耗时 17→41 分钟（长动画模型 `after`
帧数变大，每帧独立进程从头渲染）；后续可考虑给 CLI 加"直接跳到动画时间"
参数优化。


---

## 9. 优化第一层落地（2026-12-10 晚）

按"后续优化方向"第一层执行，已提交 `perf(r1): capture GIF frames by anim.time seek`：

- **做法**：每帧生成独立场景，`assets[].anim.time` 直接设为目标相位并 `play:false`
  冻结；抓帧固定 `--capture-after 3`，不再逐帧推进到越来越大的 after。
- **顺带修复**：`morph_anims` / `color_anims` 的 time/speed/looping/play 原先硬编码
  默认值、不读 `AnimDecl`，与节点动画不同步。现在 `decl` 提前定义，三类轨道
  共用同一份声明——跳相位时颜色/morph 与节点动画保持一致。

**结果**：

| 指标 | 优化前 | 优化后 |
|---|---|---|
| 全量 R1 耗时 | 41 分钟（引入 fixed-dt 后） | **14 分 53 秒** |
| 全量结果 | 345 / 313 成功 / 32 GIF / 32 失败 | 完全一致 |
| AnimatedColorsCube GIF | 3.0s / 12 帧 / 完整颜色循环 | 保持一致（相位分布更均匀） |

比引入 fixed-dt 之前的 17 分钟还快——因为连原本的 4 帧步进也省掉了。
verify / clippy / lint-size 全绿。


---

## 10. 优化第二层落地（2026-12-10 晚）

按优化方向第二层执行，提交 `perf(r1): parallel capture across variants`：

- **并行抓帧**：主循环改为 scoped threads + 工作队列，4 路并发处理 `(model, variant)`；
  CPU 侧资产导入/纹理解码可重叠，GPU 渲染串行化故并发度封顶 4。
- **日志文件名**：`run_r3e` 临时日志改用原子计数器（原先按 PID，多线程会撞名）。
- **文件拆分**：`r1_capture.rs` 拆出 `r1_modules/{parallel,geom}.rs`，满足 lint-size。
- **correctness fix**：`Scene::set_anim_time` 原先只设节点动画时间，现同步同前缀
  morph / color 轨道（加单测），跳相位时三类动画保持一致。

**结果**：全量 R1 耗时 **14分53秒 → 4分42秒**（3.2x）；345 变体 / 313 成功 /
32 GIF / 32 失败与基线完全一致，无 GPU 竞争导致的失败。verify / clippy / lint-size 全绿。


---

## 11. R1 三个视觉问题修复（2026-12-10 晚）

用户报告 SimpleSkin GIF 空白、PotOfCoals 视角异常、PotOfCoalsAnimationPointer
视角异常且无 GIF。逐个定位并修复（提交 `fix(r1): three visual regressions`）：

1. **SimpleSkin GIF 空白**：第一层用 `anim.time` 重建每帧场景时，用了主相机 `cam`，
   而静态 PNG 走了背面 fallback（平面模型正面被剔除）。修复：`gif_cam` 随
   `gif_scene_rel` 一起在 fallback 时更新，GIF 帧沿用背面相机。
   验证：GIF 首帧与静态 PNG 一致（灰白平面）。

2. **PotOfCoals 俯视**：AABB 是扁圆盘（X=Z=0.08, Y=0.049），`camera_for_model`
   把短轴当平面轴、沿 Y 正对看 → 俯视锅口。修复：新增 disc-like 判定
   （两长轴相近、第三轴明显短），与 near-cubic 共用 3/4 斜视分支。
   验证：能看到锅侧面与 logo，与官方视角类型一致。

3. **PotOfCoalsAnimationPointer 无 GIF**：metadata.json 的 screenshot 指向 jpg，
   官方动画 GIF 另存在 screenshot 目录。修复：`official_is_gif` 除 metadata
   判定外，也接受 screenshot 目录下任意 .gif（仍有 `has_animations` 守卫）。
   验证：生成 GIF。

**全量**：345 变体 / 313 成功 / 32 失败不变；GIF 数 32→42（新增 5 个有动画
但官方 GIF 另存的模型：AnimationPointerUVs / CommercialRefrigerator /
IridescentDishWithOlives / MorphStressTest / PotOfCoalsAnimationPointer）。

**遗留**：PotOfCoalsAnimationPointer 的 GIF 内容仍是静态的——它的两个
KHR_animation_pointer 通道指向 `KHR_texture_transform/rotation`（纹理旋转），
当前解析器只支持 baseColorFactor。引擎有 uv_rotation 基础设施但尚未接
pointer 动画。这属于新的能力扩展，不在本次三问题范围。


---

## 12. 遗留问题解决：texture_transform rotation 动画（2026-12-10 夜）

用户要求"接着做，解决遗留问题"——即 PotOfCoalsAnimationPointer 的
`KHR_animation_pointer` 指向 `KHR_texture_transform/rotation` 的动画。

实现（`feat(asset): support KHR_texture_transform/rotation pointer animation`）：
- `RotationTrack`/`RotationKey`（core）：SCALAR 弧度关键帧 + 插值采样
- `gltf_rotation_anim`：解析 pointer 路径（`/materials/N/.../KHR_texture_transform/rotation`）
- `MaterialInfo`/`MaterialData`：携带静态 uv_rotation；**顺带补上完全缺失的
  emissiveTexture/emissiveFactor 导入**（HotCoals 之前渲染成黑的根因）
- `Scene`：rotation_anims + material_uv_rotations；`update_animations` 不再在
  节点动画为空时提前返回（pointer-only 资产没有 TRS 片段）
- Runtime：材质动画注册独立于节点动画/skin，pointer-only 资产也能注册
- Renderer：MaterialCache 每帧从 Scene 同步 uv 旋转覆盖，命中缓存时写
  uniform offset 360（仿 D4 通道更新机制）
- R1：`parse_anim_duration` 在无节点动画时回退到材质动画时长

**验证**：旋转实例注册成功（3+2 关键帧/4s），t=2.0 采样到 π；全量
345 变体 / 313 成功 / 42 GIF / 32 失败不变，耗时 5m18s。verify/clippy/
lint-size 全绿。

**视觉说明**：GIF 帧间像素无差异——目标 HeatDome 材质（旋转其 normal /
thickness 纹理）在 R1 渲染中是纯黑色、纹理不可见，所以即使 UV 旋转
正确写入 uniform，画面也看不出变化。这是渲染能力边界（transmission /
volume 材质的纹理未显示），不是动画链路故障。emissive 导入补齐后，
HotCoals 的自发光数据已正确进入渲染管线，但官方的红色热辉光仍需要
额外的后处理/色调映射支持。


---

## 13. 透射变体 bug 修复（2026-12-10 深夜，用户选"1"）

用户选择深入修复透射路径。根因链：
- `frame.rs` 的 `has_transmission` 只看场景材质表 → glTF 资产自带
  `KHR_materials_transmission`（HeatDome）永远不触发 backface 厚度 pass
  与背景快照 → 折射采样到黑 → 玻璃罩画成黑色盖住红热煤炭。
- 直接把资产材质纳入判定后崩溃：`signed bind group layout`——backface
  深度 pass 用主 pipeline（group1 layout 0..14）却绑了变体材质的 bind
  group（含 binding 15+）。

修复（`fix(render): include asset-material transmission in backface pass`）：
- `MeshCache::has_asset_transmission`：扫描已上传网格分区的资产材质
- `frame.rs`：场景材质 OR 资产材质触发透射 pass（保留 g6 契约要求的
  源码字符串 `m.extras.transmission > 0.0`）
- backface pass 改绑**默认材质**（`keep_default_material=true`）：深度 pass
  只需要几何，不需要任何贴图；这是修复崩溃的关键

**验证**：PotOfCoalsAnimationPointer 玻璃罩变透明、能看到煤炭表面波纹；
GIF 12 帧中 30949/230400 像素有变化（之前 0）→ **动画真正可见了**。
全量 345/313/42GIF/32失败不变，耗时 5m57s。verify/clippy/lint-size 全绿。

**注意**：`cargo test --workspace` 在高并发下偶发 rustc LTO ICE
（STATUS_STACK_BUFFER_OVERRUN），用 `CARGO_BUILD_JOBS=1` 稳定通过——
这是工具链问题，与代码无关。

**剩余视觉差异**：煤炭红色仍偏暗（官方更红热）。可能来自 emissive 强度
与视角（R1 用背面相机，logo 镜像），属于进一步的调色/取景优化，非功能缺陷。


---

## 14. 引擎正确性专项：UV 镜像 + emissive 全灭（2026-12-11）

用户选"3"（两个引擎 bug 一起修）。

### 修复 1：glTF UV 水平镜像（0c819ad）
所有 glTF 资产文字反读（KHRONOS/glTF logo 镜像）。诊断：顶点 UV 的 U 方向
与采样器约定相反——贴图水平翻转后 logo 立即正向；mirror_matrix 不是根因。
修复：导入时 `uv.x = 1 - uv.x`。全量 345/313/42/32 不变。

### 修复 2：资产材质 emissive 被乘成 0（cf6f0a8）
emissiveFactor/emissiveTexture/uniform 全部正确，但 shader 的
`dyn_emissive = mdex_channel(channels[0])`——MDEX 槽 0 是 mul 语义、
base=1（core::channel_bases 明确定义）；资产材质无 SceneMaterialKey，
channels 缺省全 0 → dyn_emissive=0 → **所有 glTF 自发光被静默吃掉**。
修复：无场景声明时 channels[0][0]=1（与 channel_bases 同源，不碰显式声明）。
验证：emissiveFactor=10 可见红光；正常 factor 参与后 GIF 12/12 帧各不相同
（之前仅 5/12）。

### 剩余差异（未解决）
- 锅口内部从高位俯视仍偏黑：引擎透射 snapshot 捕获限制（已定位但需渲染核心专项）
- emissive 贴图本身偏暗（sRGB 平均 R=32）：官方鲜红需更强 emissive/色调映射
- 高位相机覆盖试过又回退：黑区更大反而更暴露缺陷，默认视角更稳妥
