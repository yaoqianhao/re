# asset3d 与当前项目在 RiggedFigure 加载/渲染上的核心区别

> 日期：2026-12-10
> 触发：用户报告"asset3d 加载 RiggedFigure 没有出现俯视/无头的情况，比较两边核心区别"
> 结论：**差异不在相机，而在 glTF 导入的坐标空间处理**——asset3d 保留节点旋转（把 Z-up 转为 Y-up），当前项目把顶点烘焙到世界空间后仍是 Z-up。R1 的相机策略只是把这个数据差异暴露出来。

---

## 1. 现象对照（先钉事实）

| 来源 | 截图 | 角色状态 |
|---|---|---|
| 官方 `Models/RiggedFigure/screenshot/screenshot.gif` | 130×130 | 正面站立、方头可见、双臂自然 |
| **asset3d** `assets/AIR/RiggedFigure/compare.png` | source glTF 与 AIR reloaded 两栏 | **正面站立、方头可见、双臂自然**——与官方一致 |
| asset3d 自己的 R1 回归图 `screenshot/R1/RiggedFigure/RiggedFigure_glTF.png` | 1280×720 | 俯视、无头（与我方修复前相同） |
| 当前项目（本轮相机修复前） | 1280×720 | 俯视、无头 |
| 当前项目（本轮相机修复后） | 1280×720 | 正面站立、方头可见（与官方一致） |

**要点**：asset3d 的"加载正常"证据是 **AIR roundtrip 视口截图**（compare.png）；它的 R1 抓取产物同样是俯视的。两边 R1 工具用的是同一套"最短轴视线"策略，所以 R1 产物一致；真正的差异在 **GUI 视口**的加载与相机。

---

## 2. 核心区别一：顶点空间与轴向转换（根因）

### asset3d：`src/gltf.rs`

文件头明确写了两条约定：

> 1. **UV 不翻转**：glTF 的 UV 原点本来就在左上，与 AIR 一致。
> 2. **顶点留在 mesh 局部空间**：glTF 的 POSITION 本来就是 mesh 局部空间，AIR 也按节点局部空间存顶点（节点变换由 `AirNode` 的 TRS 沿父链累乘）……因此这里不预烘世界坐标，`inverseBindMatrices` 也保持文件原值直接拷贝。

- `doc.source.native_up_axis = Some("+Y")`，`units.up_axis = +Y`
- `Z_UP` 节点的旋转 `[-0.7071068, 0, 0, 0.7071068]`（绕 X 轴 -90°）**作为节点 TRS 保留**
- 渲染时沿父链累乘 → 身高从 glTF 的 z 轴转到 **y 轴** → 模型成为标准 Y-up

### 当前项目：`crates/r3e-asset/src/gltf_import.rs`

- `build_nodes()` 用 `mirror_rotation(r)` 读节点旋转
- `import_mesh()` 用 `normalize::bake_transform(&mut data, world)` 把顶点**烘焙到世界空间**
- 另有 `mirror_matrix() = diag(1,1,-1)` 做 Z 镜像

实际结果（dump 报告）：RiggedFigure 导入后 AABB = (-0.5895,-0.1950,-1.4499) ~ (0.5895,0.1309,0)，尺寸 **(1.18, 0.33, 1.45)**——身高仍在 **z 轴**，模型保持 Z-up。

### 原文件事实

`glTF/RiggedFigure.gltf` 原始顶点 AABB 尺寸 = (1.179, 0.326, **1.45**)，身高在 z；`Z_UP` 节点带 -90° X 旋转。两边读的是同一个文件，差别只在**是否让这个旋转参与最终渲染**。

---

## 3. 核心区别二：相机策略

### asset3d：`src/bin/viewport/camera.rs`

```rust
const FOV_Y: f32 = 45.0;
pub fn fit(center: Vec3, radius: f32) -> Self {
    let distance = radius / (FOV_Y.to_radians() * 0.5).tan() * 1.2;
    Self { target: center, distance,
           yaw: 0.6, pitch: 0.35, radius }   // 固定右前上方 3/4 视角
}
pub fn eye(&self) -> Vec3 {
    self.target + Vec3::new(cos_pitch*sin_yaw, sin_pitch, cos_pitch*cos_yaw) * self.distance
}
let view = Mat4::look_at_rh(self.eye(), self.target, Vec3::Y);  // up 固定 +Y
```

- 视线由**固定 yaw/pitch** 决定，与模型 AABB 的轴向无关
- up 恒为 +Y；配合上一条的 Y-up 数据 → 角色永远正立
- 距离用包围球算（`radius / tan(fov/2) * 1.2`），不是按投影面算

### 当前项目 R1：`examples/r1_modules/geom.rs camera_for_view()`（2026-12-22 更正）

> 本节原写 `examples/r1_capture.rs camera_for_model()`（按 AABB 最短轴选视线），
> 该函数已随「单相机 → 五视图固定机位」一起删除，现为 `r1_modules/geom.rs` 的
> `camera_for_view(aabb, view, fov_deg, aspect)`。下面的旧代码只作历史对照。

```rust
// 旧实现（已删）：按 AABB 最短轴选视线
let mut axis = 0;
for (i, v) in size.iter().enumerate().skip(1) { if *v < size[axis] { axis = i; } }
pos[axis] += d * sign;
// up 由 camera_up() 决定：skinned → [0,0,-1]，否则 [0,1,0]
```

旧口径（仅存档）：视线 = **AABB 最短轴**（投影面积最大）；对 Z-up 角色最短轴是 y
（厚度 0.33）→ 相机沿 y → 从头顶俯视；`up=[0,0,-1]` 只解决 lookAt 退化（不斜躺），
不改变视线轴向。

现口径：方向与资产无关，五个固定视图（`front` / `iso` / `top` / `side` / `back`），
距离由 **AABB 八角投影反解**（`D ≥ z + y/tan(half_y)`、`D ≥ z + x/tan(half_x)` 取最大值
再乘 1.04），FOV 固定 45°。喂进来的 AABB 按 **实例 AABB → 蒙皮 AABB → 网格 AABB**
三级回退（`parse_aabb`）：少了前两级，Z-up / 蒙皮 / 实例化资产都会「几何对、取景错」——
RiggedFigure 这类纯蒙皮资产靠蒙皮 AABB，`SimpleInstancing` 靠实例 AABB。

---

## 4. 核心区别三：base64 依赖

- asset3d 用 `base64` crate（`use base64::engine::general_purpose::STANDARD`）
- 当前项目本轮新增手写解码器 `gltf_data_uri.rs`（零依赖，避开 dep_rules 门禁）——两者功能等价

---

## 5. 哪个才是"正确"的修复方向

| 方案 | 改动面 | 效果 | 评价 |
|---|---|---|---|
| **A. 对齐 asset3d：导入时做 Z-up→Y-up 轴转换** | gltf_axes.rs + gltf_import | 模型进引擎即 Y-up，相机回归标准 up=+Y | **已实施**（2026-12-10）：识别轴约定矩阵并烘进蒙皮顶点，RiggedFigure 与官方一致，全量无回归 |
| **B. 保持数据 Z-up，修 R1 相机视线轴** | 仅 r1_capture | R1 截图与官方一致 | 局部解，已验证但被方案 A 取代（相机 hack 已撤销） |
| **C. 两者都做** | 全部 | 数据规范 + 截图正确 | 方案 A 已包含数据规范 + 相机回归标准，等于完成 |

**方案 A 已提交**（2026-12-10）。根因是蒙皮顶点跳过 world 变换：Z_up 资产的根节点矩阵（绕 X ±90°）没烘进顶点，而骨骼 bind_world 已含它 → 顶点 Z-up / 骨骼 Y-up 空间错位。修复只需让轴约定矩阵同样烘进蒙皮顶点（骨骼与动画本就一致），无需重写动画写回或 golden。方案 B 的相机 hack 已撤销。

---

## 6. 关键位置速查

| 内容 | 位置 |
|---|---|
| asset3d glTF 顶点/轴向约定 | `E:\asset3d\src\gltf.rs` 文件头注释 + `import()` |
| asset3d 视口相机 fit/look_at | `E:\asset3d\src\bin\viewport\camera.rs` L23-71 |
| asset3d AIR roundtrip 截图 | `E:\asset3d\assets\AIR\RiggedFigure\compare.png` |
| 当前项目 glTF 顶点烘焙 | `E:\re\crates\r3e-asset\src\gltf_import.rs` `build_nodes()` / `bake_transform` / `mirror_matrix` |
| 当前项目 R1 相机 | `E:\re\crates\r3e-asset\examples\r1_modules\geom.rs` `camera_for_view()` / `parse_aabb()` / `camera_up()`（五视图固定机位；AABB 三级回退：实例 → 蒙皮 → 网格） |
