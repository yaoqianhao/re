# r3e 渲染层与 Khronos glTF Sample Renderer 对比

> 日期：2026-12-09
> 调查对象：`E:/re`（r3e 引擎，重点是 `crates/r3e-render`、`crates/r3e-runtime`、`crates/r3e-asset`）
> 对照对象：`E:/re/glTF-Sample-Viewer/glTF-Sample-Renderer`（Khronos 官方 WebGL2 渲染器；前端为 `E:/re/glTF-Sample-Viewer`）
> 依据：两边 `Cargo.toml` / `package.json`、源码、README、API.md、本仓 `docs/ARCHITECTURE.md`、`docs/已完成/SHADER_SYSTEM_SURVEY.md`、`docs/未完成/扩展贴图接齐_架构对照与方案.md`

## 1. 一句话定位

| 项目 | 定位 |
|---|---|
| r3e | **通用实时 3D 引擎的渲染层**：自研场景模型 + 资产管线 + 脚本/物理/编辑器协议，目标是"一个场景画出来"，强调零迁移与逐像素基线 |
| Khronos Renderer | **glTF 规范参考渲染器**：以 glTF 对象模型为唯一真源，目标是"规范里定义的材质/扩展都按同一口径渲染"，强调跨渲染器保真与一致性测试 |

两者不是同类项目的替代关系：r3e 是"引擎"，Khronos 是"规范一致性基准 + 可借鉴架构"。

---

## 2. 技术栈对比表

| 维度 | r3e（`E:/re`） | Khronos glTF Sample Renderer |
|---|---|---|
| 语言 / 模块 | Rust 2021，22 个 workspace crate；渲染层 `r3e-render` 独立 | ES Module JavaScript（Node ≥22）+ GLSL ES 3.00；monorepo 内含 viewer 前端 |
| 图形 API | **wgpu 30.0**：WebGPU 基线 limits，可协商 DX12 / Vulkan / GLES 后端（`WGPU_BACKEND`） | **WebGL2**（`GLSL ES 3.00`，`#version 300 es`），单 WebGL2 context 对应单 Canvas |
| 窗口 / 宿主 | `winit 0.30`（`ApplicationHandler`）+ `r3e-runtime` 主循环；支持 headless / 离屏 capture | 由宿主页面驱动 `requestAnimationFrame`；前端 React 19 + Vite + Tailwind 4 + Zustand |
| 数学库 | `glam 0.34`（`bytemuck` feature），矩阵零拷贝上传 | `gl-matrix ^3.2.1` |
| GPU 数据布局 | `bytemuck 1.21` 派生 `Pod/Zeroable`；`Vertex` 72 B、`InstanceRaw` 160 B、材质 `MaterialUniform` 368 B，静态布局断言 | JS 对象即 glTF 对象模型，uniform 逐字段 `updateUniform` 写入；无 Rust 式布局契约 |
| Shader 组织 | **12 个 WGSL（约 3178 行 / 38 个入口）**，`include_str!` 编译期内嵌；单 `shader.wgsl` + 单一 pipeline，靠 uniform flag 运行时分支 | GLSL 片段库（`pbr.frag` / `primitive.vert` / `material_info.glsl` / `textures.glsl` …）；按 defines **运行时生成并缓存 shader 变体** |
| 材质表达 | `SceneMaterialKey` / `MaterialData` → `MaterialUniform`（含 pbr_extras 1~4、ext_map_flags）；场景 JSON `materials[].extras` 与 AIR 双来源 | `gltf/material.js::getDefines()` 按扩展/贴图生成 `MATERIAL_*`、`HAS_*` defines；`shader_cache.js::selectShader()` 生成源码哈希，`getShaderProgram()` 缓存链接后的 program |
| 资产管线 | `r3e-asset`：`ufbx 0.11` 读 FBX、`gltf 1.4`（开 ior/transmission/volume/specular/texture_transform）读 glTF/GLB、`image 0.25` 解码 png/jpeg/tga/bmp/dds → **AIR 中间格式** → 场景 JSON 引用 | `ResourceLoader` 直接解析 `.gltf/.glb` → `FileResolver` 解析外部文件 → `ExternalAssetLoader` → `loadBuffers` → `loadImages`；对象自身持有 WebGL 资源 |
| 压缩支持 | 无 Draco / KTX2 / BasisU / WebP 解码链 | Draco、Meshopt、KTX2/BasisU（`libktx.wasm`）、`EXT_texture_webp`（`jpeg-js`、`fast-png`） |
| 动画 | 动画混合树 / 交叉淡入 / 状态机；morph 全局形变表 + 紧凑槽序号；骨骼蒙皮走 storage buffer | `AnimationTimer` + `animatable_property` dirty flags；支持 `KHR_animation_pointer`、`KHR_interactivity` GraphController |
| 物理 | `r3e-physics` 门面（Null / 内置 / Rapier feature）与脚本、粒子同步 | `PhysicsController` + PhysX WebIDL（`physx-js-webidl 2.9.1`）、`KHR_physics_rigid_bodies` / `KHR_implicit_shapes`，固定步长 1/60 + dirty flags |
| 光照 / 阴影 | 方向光 + 4 级 CSM、点/聚光及点光立方/聚光阴影、SH 环境光 + HDR 反射探针 + 平面反射 | glTF punctual lights + HDR 全景 IBL（diffuse / specular / sheen LUT）；**无阴影贴图**（renderer.js 无 shadow 相关绘制路径） |
| 后处理 / 体积 | HDR `Rgba16Float` + 4× MSAA + bloom / tonemap / FXAA；SSAO、体积雾 raymarch、God Rays、造边、froxel、Navier–Stokes 流体烟雾 | 单一 `tonemap_main.frag`（KHR_PBR_NEUTRAL 等）直出 Canvas；无 SSAO / 体积雾 / 泛光链 |
| 粒子 / 特殊几何 | CPU 粒子 billboard、GPU 粒子、trail ribbon、地形独立管线 | `KHR_gaussian_splatting` 专用 FBO + worker 排序 + splat composite |
| 文本 / UI | `text.wgsl` + `ui.wgsl`：`fontdue` CPU 栅格化、R8 图集、九宫格 / 边框 / 图片合批 | 渲染器不含文本/UI pass；由 viewer 前端承担 |
| 构建 | `cargo xtask verify` = fmt + clippy + test + lint-size + check-tests + dep-check；`cargo test --workspace` | `rolldown -c` 打包；`npm run test:unit`（vitest）；viewer 用 Vite；ESLint + Prettier + jsdoc2md |
| 回归验证 | 契约/布局测试 + naga 静态校验 + `--capture-frame` 像素基线 + `docs/已完成/基于Khronos标准仓库的回归测试方案.md` | Playwright 无头 Chromium + `pixelmatch` 截图比对；`assets.lock.json` 固定素材与 HDR 环境 commit；同机 baseline/compare |

---

## 3. 工作流水线对比

### 3.1 r3e：资产 → 场景 → GPU

```
FBX / glTF / GLB / AIR
  └─ r3e-asset：ImporterRegistry 分派 → AssetEntry（mesh/material/texture/animation）
       └─ AIR / 场景 JSON（assets/scene*.json，materials[].extras）
            └─ r3e-runtime::asset_scene / scene_material_import
                 └─ Scene（唯一真源：节点、材质、粒子、地形、雾、后处理配置）
```

每帧由 `EngineApp::step_and_render` 驱动：

1. 脚本 tick → 相机输入 → 动画混合 → 物理 step → `update_world_transforms`；
2. 粒子更新 / 空间音频 / 环境探针同步；
3. 把粒子精灵、拖尾、GPU 粒子帧推入 renderer；
4. `renderer.render_report()` → `render_to_view()`。

`render_to_view()` 的 GPU 提交顺序（`crates/r3e-render/src/renderer/frame.rs`）：

```
遮挡读回 → 暂存环 → 平面反射视图重置 → 形变表上传
→ prepare_instances：包围盒 / 视锥掩码 / 遮挡掩码 → 不透明/半透明分桶 → 脏段上传
→ prepare_materials / 地形 / 粒子 / 拖尾 / 阴影计划 / 局部光源与阴影
→ GPU 粒子模拟 → froxel 密度注入 → 流体烟雾求解（compute）
→ staging.record → 平面反射 RTT → 环境捕获
→ 级联阴影 + 局部阴影深度 pass → 单采样深度预通道（遮挡读回）
→ 透射物体背面深度 pass（R16Float 真实厚度）
→ 主 pass：4× MSAA → resolve 到 HDR；不透明段 + 地形
→ 场景快照 + mip 链（供折射采样）→ 透明/透射 pass（由远及近）+ 粒子/拖尾
→ 体积雾半分辨率 raymarch → God Rays → SSAO → 造边 → postfx composite（写 surface）
→ 文本 / UI（LoadOp::Load 叠加）→ queue.submit + present
```

### 3.2 Khronos：glTF → 对象模型 → WebGL2

加载链（`ResourceLoader`）：

```
.gltf/.glb 文件（或 dropped files）
  └─ GLB 魔数判定 / JSON 解析 → FileResolver（路径、blob、绝对/相对）
       └─ Draco / KTX2 解码器初始化 → ExternalAssetLoader（外部 glTF 实例）
            └─ buildDocument()：loadBuffers → loadImages → glTF 对象树
                 └─ GltfState.gltf（对象模型自身持有 GPU 资源）
```

每帧由 `GltfView.renderFrame()` 驱动：

1. `renderer.init(state)` → `_animate(state)`（动画应用）；
2. `resize` → `clearFrame`；
3. `graphController.simulateTick()`（KHR_interactivity）；
4. `scene.applyTransformHierarchy()`（层级变换）；
5. `physicsController.simulateStep()`（固定步长）；
6. `beforeDrawCallback` → `renderer.drawScene(state, scene)`；
7. 物理可用时 `resetAllDirtyFlags()`（暂停物理时保留脏标记）。

`drawScene()` 的提交顺序（`source/Renderer/renderer.js`）：

```
prepareScene：gatherNodes → 桶分类（opaque / transparent / transmission / scatter）
  → 同 mesh+绕序分组（EXT_mesh_gpu_instancing）
→ 相机与 letterbox 视口 → proj/view/viewProj → 可见光收集
→ 包围体剔除 → 裁剪平面 → 骨骼矩阵更新
→ scatter FBO（可选，逐 drawable 采样 ID）→ 拾取 / 悬停 1×1 FBO（异步 readPixels）
→ 透射 FBO：环境 + 不透明 + 透明 → blit → generateMipmap
→ main FBO：环境背景 → 不透明 → 透射（深度排序、采样背景图）→ 半透明（深度排序）
      └─ Gaussian splat 单独 FBO 渲染后 composite 回 main
→ debug shapes / gizmos → 拾取回读启动 → tonemapPass → Canvas
```

### 3.3 流水线关键差异

| 环节 | r3e | Khronos |
|---|---|---|
| 真源 | `Scene`（自研），资产先转 AIR 再进场景 | glTF 对象模型本身，无中间格式 |
| 动画/物理写回 | 每帧重算世界矩阵，渲染侧比较脏段上传 | 属性级 dirty flag 标记变换/缩放变化，物理与交互图共享 |
| 批处理 | 按网格种类收集实例，一次 `draw_indexed` 画完该网格全部实例；静态场景上传 0 字节 | 按 `(document, mesh, winding, primitiveIndex)` 分组做 instancing；蒙皮/morph/超限属性自动退化为逐件绘制 |
| Shader 选择 | 单一 pipeline + uniform 标志（无 pipeline 切换） | 每个 drawable 按材质 defines 选 program，`shaderCache` 缓存变体 |
| 目标格式 | 离屏 HDR → 后处理 → surface；文本/UI 最后叠加 | 线性 FBO → tonemap → Canvas |
| 拾取 | 射线/包围盒，脚本点选 | 1×1 picking FBO + 异步像素回读，支撑 KHR 节点选择/悬停 |
| 验证 | 契约单测 + naga 校验 + 固定相机截图零迁移 | 同机 baseline/candidate 像素比对 + 素材 commit 固定 |

---

## 4. 渲染特性覆盖矩阵

图例：✅ 已实现；⚠️ 部分实现；❌ 未实现 / 不适用。

| 特性 | r3e | Khronos Renderer |
|---|---|---|
| PBR Metallic-Roughness | ✅ | ✅ |
| clearcoat / sheen / anisotropy | ✅（shader 内实现） | ✅（全扩展 + 贴图 + 独立 UV） |
| transmission / volume / ior / dispersion | ✅（屏幕空间折射、背面厚度、Beer–Lambert、色散） | ✅（transmission FBO + mipmap、volume/scatter） |
| iridescence / specular-glossiness / unlit / variants | ❌ | ✅ |
| 扩展贴图：transmission / thickness / anisotropy / clearcoat | ⚠️ 4 类均解析进 AIR，但 GPU 只绑定 transmission；其余受 WebGPU 基线 16 采样器上限阻塞 | ✅ 每类独立 sampler，`#ifdef` 编译期裁剪 |
| Draco / Meshopt / KTX2 / WebP | ❌ | ✅ |
| 阴影（方向光 CSM / 局部光） | ✅ | ❌ |
| IBL / 反射探针 / 平面反射 | ✅ | ✅（HDR 全景 + diffuse/specular/sheen LUT） |
| SSAO / 体积雾 / God Rays / 流体烟雾 | ✅ | ❌ |
| 粒子 / 拖尾 | ✅ | ⚠️ Gaussian splatting |
| glTF 交互图 / 物理扩展 / 音频 | ⚠️ Rhai 脚本 + 自研物理门面（非 glTF 扩展语义） | ◐ 2026-12-12 补：`KHR_interactivity` 解析 + 运行时求值、`KHR_physics_rigid_bodies` / `KHR_implicit_shapes` 解析、`hoverable` / `selectable` 父链继承；**宿主与拾取尚未接线**（详见 `docs/未完成/glTF剩余未接入项.md` §5 D 组） |
| 文本 / UI 渲染 | ✅（引擎内独立 pass） | ❌（由前端承担） |
| 跨后端 | ✅（wgpu：DX12 / Vulkan / GLES） | ❌（仅 WebGL2） |

---

## 5. 结论与可借鉴点

1. **架构取向不同**：r3e 用"一个 shader + uniform flag"换来了最少 pipeline 切换与零迁移，但所有绑定必须同时存在，已撞到 WebGPU 基线 `max_sampled_textures_per_shader_stage = 16`；Khronos 用"defines → 变体 → 缓存"让每个 program 只保留实际使用的 sampler，代价是运行时编译与变体管理。
2. **最值得借鉴的是变体化 + 按需绑定**：详见 `docs/未完成/扩展贴图接齐_架构对照与方案.md`，可让 r3e 在不提高 device limits 的前提下接齐 thickness / anisotropy / clearcoat 三类贴图。
3. **其次是可直接采用的两个规范细节**：每个扩展贴图独立 UV 变换（`KHR_texture_transform`）、通道语义（transmission `.r` / thickness `.g` / anisotropy `.xyz` / clearcoat `.r`）。
4. **工程化差异**：r3e 的强项是 CPU 参考实现 + 测试锁死 shader、编译期嵌入、跨后端；Khronos 的强项是规范覆盖度、真实素材回归与脏标记驱动的增量更新。
5. **不应照搬的部分**：Khronos 的 WebGL2 特化实现、PhysX WebIDL、Gaussian splatting 专用 FBO 与 viewer 前端耦合；r3e 的地形、雾、体积、UI/文本、CSM 等也不会出现在参考渲染器里。
