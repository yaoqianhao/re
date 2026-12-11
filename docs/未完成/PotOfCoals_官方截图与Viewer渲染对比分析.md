# PotOfCoalsAnimationPointer：官方截图 vs glTF-Sample-Renderer vs R1 渲染对比分析

日期：2026-12-11

## 一、参考图片（官方 screenshot 目录）

`glTF-Sample-Assets/Models/PotOfCoalsAnimationPointer/screenshot/` 下有 4 个文件：

| 文件 | 内容 |
|---|---|
| `screenshot_Large.jpg` | 官方主参考：近距离特写，锅占满画面，锅口内黑石+鲜红熔岩大面积可见，绿色 glTF logo 正向，铜锅有强烈摄影棚 HDR 反射和粉色高光，玻璃罩几乎"隐形"（仅微弱反光） |
| `screenshot.jpg` | 同构图的小图 |
| `PotOfCoalsAnimationPointer.gif` | 动画（煤炭熔岩在动） |
| `specular_disabled.jpg` | 左右对照：正常 vs 关闭 KHR_materials_specular。正常时玻璃罩隐形、煤炭清晰；关闭 specular 后玻璃罩出现大片白色高光斑 |
| `thickness_and_normal.jpg` | 左右对照：thickness 贴图（黑白波纹）vs normal 贴图（蓝紫波纹）|

**关键启示**：`specular_disabled.jpg` 证明——玻璃罩之所以"隐形"，是因为
`KHR_materials_specular` 把 specularFactor 设为 0，消除了自身高光。
正常效果下观众看到的是**透过玻璃的煤炭**，不是玻璃本身。

## 二、glTF-Sample-Renderer 的渲染流程（source/Renderer/renderer.js）

Viewer 处理透射的关键步骤（与 R1 的本质差异）：

1. **独立透射 FBO**（L114-125, L1118-1200）
   - 检测到 transmission 物体时，创建 `opaqueFramebufferMSAA` + `opaqueRenderTexture`
   - 先画环境贴图（`drawEnvironmentMap`，TRANSMISSION_PASS 1）
   - 再把**所有不透明 + 透明物体**画进这张纹理（`renderpassConfiguration.transmission=true`）
   - **必须有 `state.environment`** 时才绑定透射纹理（L2476 `if (state.environment && ...)`）

2. **透射 pass 只输出 baseColor**（`shaders/pbr.frag` L183-190）
   ```glsl
   #ifdef TRANSMISSION_PASS
   g_finalColor = vec4(toneMapInverse(baseColor.rgb), baseColor.a);
   ```
   不画光照/emissive，逆转 tone mapping——保证透射纹理是线性原色。

3. **体积折射射线**（`shaders/ibl.glsl` L100-120）——最关键的算法差异
   ```glsl
   vec3 transmissionRay = getVolumeTransmissionRay(n, v, thickness, ior, modelMatrix);
   vec3 refractedRayExit = position + transmissionRay;
   vec4 ndcPos = projMatrix * viewMatrix * vec4(refractedRayExit, 1.0);
   vec2 refractionCoords = (ndcPos.xy / ndcPos.w + 1.0) / 2.0;
   // 用这个世界空间折射射线的屏幕投影做采样 UV
   ```
   **用真实 3D 折射射线投影到屏幕**，物理正确。

4. **默认渲染参数**（`GltfState/gltf_state.js`）
   - IBL 环境贴图（摄影棚 HDR）
   - `toneMap = KHR_PBR_NEUTRAL`
   - `environmentRotation = 90°`
   - `blurEnvironmentMap = true`

## 三、R1 的对应实现与差异

| 环节 | Viewer（官方） | R1（当前） | 差异影响 |
|---|---|---|---|
| 透射 FBO | 独立 1024² MSAA FBO，先画环境再画不透明/透明 | 复用主 pass HDR，drop 后 copy 到 scene_snapshot | 内容相近，但 R1 无独立环境层 |
| 环境贴图 | **必须有摄影棚 HDR IBL** | R1 抓取场景**完全没配 `environment_map`**，用程序化三段色天空 | 铜锅无 HDR 反射；玻璃罩无 IBL 折射背景 |
| Tone mapping | KHR_PBR_NEUTRAL | `pbr_noop.rhai`（直通） | 高光/红色表现不同 |
| **折射 UV 算法** | **真实 3D 折射射线投影**（projMatrix×viewMatrix×refractedRayExit） | **屏幕空间偏移 hack**：`refr_offset = refract_dir.xy * 0.06`，无投影变换、未按厚度缩放 | **决定性差异**：采样点落不到煤炭上 → 锅口黑 |
| 厚度采样 | thicknessTexture 投射光线长度 | backface depth pass 近似 | 接近 |
| specular 处理 | KHR_materials_specular 正常解析（specularFactor=0 让玻璃隐形） | PbrExtras 有 specular_factor 字段，shader 有对应项（需确认默认值） | 若未生效则玻璃罩会有错误高光 |
| 背面剔除 | 双面由 doubleSided 控制 | 导入器**不读 doubleSided**，全走 cull=Back | 单面模型可能缺面 |

## 四、根因结论

**R1 锅口黑的直接技术原因**：折射 UV 算法不同。

- Viewer 把折射射线在世界空间算出终点，再用 view/proj 矩阵投影回屏幕——
  采样点精确落到锅内的煤炭上。
- R1 把世界空间折射方向的 xy 分量直接当屏幕 UV 偏移（`* 0.06` 魔数），
  既没做矩阵投影，也没按实际厚度缩放，采样点偏离煤炭 → 采到黑背景 → 锅口黑。

**辅助因素**：
- R1 抓取场景没有 HDR 环境贴图，缺铜锅反射和玻璃 IBL 背景；
- tone mapping 不同（直通 vs KHR_PBR_NEUTRAL）。

## 五、若要对标 Viewer 的改进路径

按投入产出排序：

1. **改折射 UV 为体积射线投影**（治本，改 shader）
   - 在 shader 里按 Viewer 算法：`refractedRayExit = worldPos + refractDir * thickness`，
     再 `proj * view * vec4(refractedRayExit,1)` 转 NDC→UV。
   - 需要传递 view/proj 矩阵（uniform 已有 `view_proj`）。
   - 风险：中，需全量透射夹具回归。
2. **R1 抓取器配 HDR 环境贴图 + KHR_PBR_NEUTRAL**（改善铜锅质感/玻璃背景）
   - 已有环境贴图能力（`environment_map.equirect` + 3 张测试 HDR）。
   - 需要一张摄影棚 HDR（当前 3 张是纯色测试图，不适合）。
3. **导入器读 doubleSided**（正确性补全，对本项目非直接原因）。

## 六、附：关键源码位置
- Viewer 透射 FBO：`source/Renderer/renderer.js:114, 1118-1200`
- Viewer 透射 pass shader：`source/Renderer/shaders/pbr.frag:183`
- Viewer 折射射线：`source/Renderer/shaders/ibl.glsl:100-120`
- Viewer 默认参数：`source/GltfState/gltf_state.js:145-160`
- R1 折射 UV：`crates/r3e-render/src/shader.wgsl:1638-1672`
- R1 snapshot copy：`crates/r3e-render/src/renderer/frame.rs:385-410`
- R1 环境贴图：`crates/r3e-core/src/envmap.rs:365`


---

## 七、执行记录：折射 UV 算法已对齐（2026-12-11）

按"一件一件对齐"完成第一项：**折射 UV 算法**。

### 改动（crates/r3e-render/src/shader.wgsl）
- 新增 `refraction_uv()`：按 Viewer 的 `getVolumeTransmissionRay +
  getIBLVolumeRefraction`，沿 `refract(-v,n,1/ior)` 方向走 thickness，
  再用 `u_camera.view_proj` 投影回屏幕 UV（含 wgpu 的 Y 翻转）。
- 主路径与色散三通道路径都改用该函数；色散 spread 也对齐 Viewer
  （`dispersion * 0.025 * (ior-1)`，原为魔数 `0.02`）。
- 移除了无物理依据的屏幕空间偏移 `refr_dir.xy * 0.06 * strength`。
- 保留 g5/g6 契约钉住的字面串（`refract(-v, n, 1.0 / ior)`、
  `id_match && material_thickness <= 0.0`）——曾因改动触发两条契约失败，
  已回退那部分条件改动。

### 验证结果
- 全量测试 0 失败；lint-size ok。
- 全量 R1：345 / 313成功 / 42 GIF / 32失败（不劣化）。
- PotOfCoalsAnimationPointer 重抓：**锅口仍黑**。

### 效果边界（如实记录）
算法本身已正确对齐 Viewer，但**视觉上未改善锅口**。诊断证实：
折射采样到的 snapshot 中，锅口那块像素本身就是黑的——
煤炭几何未出现在该位置（被锅身遮挡 / 该处无几何）。
也就是说：折射 UV 算法是"对的"，但采样源没有内容。

### 后续待对齐项（按优先级）
1. **snapshot 内容**：让透射纹理真正包含锅内煤炭（Viewer 靠独立 FBO +
   特定绘制顺序实现）。这才是锅口黑的剩余根因。
2. HDR 环境贴图 + KHR_PBR_NEUTRAL tonemap（提升铜锅质感）。
3. doubleSided 导入（正确性补全）。
