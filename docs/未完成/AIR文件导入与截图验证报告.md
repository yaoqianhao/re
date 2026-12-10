# AIR 文件导入与截图验证报告

> 日期：2026-12-10
> 触发：用户提供两个 asset3d 产出的 AIR 文件，要求"尝试导入并截图，看看符不符合要求"
> 结论：**两个文件都能成功导入并渲染；tifa 完全符合，RiggedFigure 不符合（Z-up 轴向问题）**

---

## 1. 导入通道：发现并补上一个缺口

两个文件路径扩展名都是 `.air.bin`（双扩展名）。当前项目：

- 有 `AssetLibrary::load_air()` 内容嗅探入口，能读 `.air.json` / `.air.bin`
- 有 `AirImporter`，但只注册 `.air` / `.airb` 扩展名
- CLI `dump-asset` 与场景 `assets[]` 走的是 `library.load()` 按扩展名分派 → **不认 `.air.bin`**

实测两种失败：
```
r3e --dump-asset RiggedFigure.air.bin
→ 没有可处理 `bin` 的导入器；已注册：["fbx", "glb", "gltf"]
```

**修复**：`crates/r3e-runtime/src/scene_material_import.rs` 的 `load_assets()` 加 fallback：
```rust
let loaded = library
    .load(&spec.path)
    .or_else(|_| library.load_air(&spec.path));
```
常规 loader 失败后按内容嗅探重试，向后兼容（只影响原本会失败的路径）。此改动**尚未提交**。

---

## 2. 两个文件的数据

`air_probe` 读端验证：

| 文件 | 网格 | 顶点 | 三角 | UV | 材质 | 贴图 | 节点 | 骨骼 | 动画 | AABB 尺寸 |
|---|---|---|---|---|---|---|---|---|---|---|
| RiggedFigure.air.bin | 1 | 370 | 256 | 370 | 1 | 0 | 22 | 1 | 1 | (1.18, 0.33, **1.45**) |
| female_base_tifa_master_shape_attack.air.bin | 20 | 83103 | 102366 | 4573 | 20 | 13 | 112 | 1 | 1 | (1.13, **1.85**, 0.42) |

RiggedFigure 的 UV=370（**有效**），而当前项目从 glTF 导入时 UV 是"无效/全零"——AIR 版本数据更完整。

---

## 3. 截图结果

两张截图保存在 `docs/未完成/_evidence/`。

### 3.1 RiggedFigure.air.bin —— ❌ 不符合

截图：`docs/未完成/_evidence/air_RiggedFigure.png`

渲染日志显示导入链路正常：
```
资产已导入 — 1 个网格 / 256 三角形
动画实例 RiggedFigure.air/animation0：19 条轨道 / 1.25s
蒙皮 RiggedFigure.air/skin#0：19 关节 / 370 顶点，绑定到 Z_UP/Proxy
```

但画面是**俯视/无头**的（与当前项目 glTF 版修复前相同），不是 asset3d `compare.png` 里的正面站立方头形象。

尝试了 4 组相机（视线 ±y / ±z × up ±Y / ±z），结果：
- 相机沿 -y、up=-z：角色**倒立**（腿朝上）
- 相机沿 +y、up=+z：角色**正立但无头、双臂上举**（俯视角）
- 其它组合：俯视/仰视截面

**根因**：AIR 里 `Z_UP` 节点的 -90° X 旋转（把身高从 glTF 的 z 轴转到 y 轴）在当前运行时**没有被应用到顶点**，模型仍是 Z-up（身高在 z）。这与 asset3d 视口的行为不同——那边沿父链累乘节点 TRS，模型成为 Y-up，所以固定 up=+Y 相机能拍出站立角色。

详见 `asset3d与当前项目_glTF加载渲染核心区别.md`。

### 3.2 female_base_tifa_master_shape_attack.air.bin —— ✅ 符合

截图：`docs/未完成/_evidence/air_tifa.png`

- 角色**完整、姿态自然**（奔跑动作），头发/马尾飘动、贴图/肤色全部正常
- 20 个网格、102366 三角、13 张贴图、91 关节蒙皮全部正确加载
- 相机：视线沿 +z（AABB 最短轴 = 厚度 0.42），up=+Y（该模型本就是 Y-up，AABB 身高 1.85 在 y）

**说明 AIR 导入链路本身是健康的**：大文件、多网格、多贴图、蒙皮动画都能正确渲染。RiggedFigure 的问题**只出在 Z-up 模型**。

---

## 4. 符合性判定汇总

| 文件 | 导入 | 渲染 | 是否符合 |
|---|---|---|---|
| RiggedFigure.air.bin | ✅ 数据完整（UV 比 glTF 版还好） | ❌ 俯视/无头（Z-up 未转换） | **不符合** |
| female_base_tifa_master_shape_attack.air.bin | ✅ 20 网格/102k 三角/13 贴图/91 骨骼 | ✅ 姿态自然、贴图正常 | **符合** |

---

## 5. 待决事项

1. 是否提交 `scene_material_import.rs` 的 AIR fallback（让 `.air.bin` 能从场景 `assets[]` 加载）——**建议提交**，因为这是 AIR 文件进入运行时的必要通道
2. Z-up 模型的轴转换修复（方案 A：导入时把 Z-up 转 Y-up，对齐 asset3d）——这是 RiggedFigure 不符合的根本解，但牵动顶点/骨骼/动画/golden，需单独立项
3. `r1_capture.rs` 里已验证有效的相机局部修复（方案 B）——是否提交待定
